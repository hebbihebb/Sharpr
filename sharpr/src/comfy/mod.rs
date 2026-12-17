//! Zero-UI ComfyUI API Workbench Bridge (D59).
//!
//! GTK-free module implementing:
//! - Opt-in LAN-only ComfyUI API client (`client.rs`, `ws.rs`, zero new crates)
//! - API-format workflow preset discovery & 3-tier node patching (`preset.rs`)
//! - Native 1:1 ROI cropping & CIE-Lab Laplacian pyramid stitching (`roi.rs`)
//! - Atomic non-destructive Workbench publication via `export::Pending`

pub mod client;
pub mod preset;
pub mod roi;
pub mod ws;

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use image::{DynamicImage, ImageFormat, RgbImage};
use serde_json::{json, Value};

use crate::export::{decode_oriented, OutputFormat, Pending};

pub use client::{ComfyError, Endpoint};
pub use preset::{discover_presets, Preset, PresetMode};

const WS_IDLE_TIMEOUT: Duration = Duration::from_secs(600);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);

/// Summary returned by `test_connection` (`GET /system_stats`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerInfo {
    pub comfyui_version: String,
    pub device_name: String,
    pub vram_total_mib: u64,
}

/// Progress updates emitted while running a ComfyUI preset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProgressEvent {
    Uploading,
    Queued { prompt_id: String },
    Executing { node: String },
    Step { node: String, value: u32, max: u32 },
    Downloading,
    Stitching,
    Finished { output: PathBuf },
}

/// Default directory for user-exported ComfyUI API-format workflow presets:
/// `~/.config/sharpr/comfy-workflows/`.
pub fn presets_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("sharpr").join("comfy-workflows"))
}

/// Probes a configured LAN ComfyUI server (`GET /system_stats`).
pub fn test_connection(server_url: &str) -> Result<ServerInfo, ComfyError> {
    let endpoint = Endpoint::parse_lan(server_url)?;
    let val = client::get_json(&endpoint, "/system_stats")?;
    let comfyui_version = val
        .get("system")
        .and_then(|s| s.get("comfyui_version"))
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let dev = val
        .get("devices")
        .and_then(Value::as_array)
        .and_then(|a| a.first());
    let device_name = dev
        .and_then(|d| d.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("GPU")
        .to_string();
    let vram_total_mib = dev
        .and_then(|d| d.get("vram_total"))
        .and_then(Value::as_u64)
        .map(|b| b / (1024 * 1024))
        .unwrap_or(0);
    Ok(ServerInfo {
        comfyui_version,
        device_name,
        vram_total_mib,
    })
}

/// Requests immediate cancellation of a queued or running ComfyUI prompt.
/// Only interrupts active execution if our prompt was actually running, and
/// passes `prompt_id` so another user's ComfyUI job is never aborted.
pub fn cancel_remote(endpoint: &Endpoint, prompt_id: &str, was_executing: bool) {
    let _ = client::post_json(endpoint, "/queue", &json!({ "delete": [prompt_id] }));
    if was_executing {
        let _ = client::post_json(endpoint, "/interrupt", &json!({ "prompt_id": prompt_id }));
    }
}

/// Optional safety guard checked before upload and right before publish.
#[derive(Debug, Default, Clone)]
pub struct RunGuard {
    pub disabled_folders: Vec<PathBuf>,
    pub expected_stamp: Option<(u64, i64)>,
}

impl RunGuard {
    fn check_not_disabled(&self, path: &Path) -> Result<(), ComfyError> {
        if self.disabled_folders.iter().any(|d| path.starts_with(d)) {
            return Err(ComfyError::Io(format!(
                "Folder is disabled: {}",
                path.display()
            )));
        }
        Ok(())
    }

    fn check_source_stamp(&self, source: &Path) -> Result<(), ComfyError> {
        let Some(expected) = self.expected_stamp else {
            return Ok(());
        };
        let meta = std::fs::metadata(source)
            .map_err(|e| ComfyError::Io(format!("Cannot inspect {}: {e}", source.display())))?;
        if crate::fingerprint::file_stamp(&meta) != expected {
            return Err(ComfyError::Io(
                "Source image changed on disk since Mask Mode opened; run cancelled".into(),
            ));
        }
        Ok(())
    }
}

/// Dispatches `source_path` (and optional full-resolution grayscale `mask_luma`)
/// to a configured LAN ComfyUI preset and publishes the resulting PNG atomically
/// into `<workbench_dir>/<preset.output_subfolder>/` via `export::Pending`.
///
/// Originals are strictly read-only and never modified.
#[cfg(test)]
pub fn run_preset(
    server_url: &str,
    preset: &Preset,
    source_path: &Path,
    mask_luma: Option<(&[u8], u32, u32)>,
    workbench_dir: &Path,
    cancel: &Arc<AtomicBool>,
    on_progress: impl FnMut(ProgressEvent),
) -> Result<PathBuf, ComfyError> {
    run_preset_guarded(
        server_url,
        preset,
        source_path,
        mask_luma,
        workbench_dir,
        &RunGuard::default(),
        cancel,
        on_progress,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn run_preset_guarded(
    server_url: &str,
    preset: &Preset,
    source_path: &Path,
    mask_luma: Option<(&[u8], u32, u32)>,
    workbench_dir: &Path,
    guard: &RunGuard,
    cancel: &Arc<AtomicBool>,
    mut on_progress: impl FnMut(ProgressEvent),
) -> Result<PathBuf, ComfyError> {
    let endpoint = Endpoint::parse_lan(server_url)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(ComfyError::Cancelled);
    }
    guard.check_not_disabled(source_path)?;
    guard.check_not_disabled(workbench_dir)?;
    guard.check_source_stamp(source_path)?;

    on_progress(ProgressEvent::Uploading);

    let token = format!("{:08x}", client::random_u64() as u32);
    let stem = source_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("image");

    let (full_decoded_for_stitch, roi_box, uploaded_image, uploaded_mask) = match preset.mode {
        PresetMode::FullImage => {
            let img_bytes = prepare_upload_png_bytes(source_path)?;
            let up_img = client::upload_image_png(
                &endpoint,
                &format!("sharpr_{token}_{stem}.png"),
                &img_bytes,
            )?;
            let up_mask = if preset.bindings.mask_node.is_some() {
                let (m_bytes, mw, mh) = mask_luma
                    .ok_or_else(|| ComfyError::Preset("This preset requires a mask".into()))?;
                let mut m_rgb = RgbImage::new(mw, mh);
                for y in 0..mh {
                    for x in 0..mw {
                        let v = m_bytes[(y as usize) * (mw as usize) + (x as usize)];
                        m_rgb.put_pixel(x, y, image::Rgb([v, v, v]));
                    }
                }
                let png = encode_rgb_png(&m_rgb)?;
                Some(client::upload_image_png(
                    &endpoint,
                    &format!("sharpr_{token}_{stem}_mask.png"),
                    &png,
                )?)
            } else {
                None
            };
            (None, None, up_img, up_mask)
        }
        PresetMode::RoiInpaint => {
            let (m_bytes, mw, mh) = mask_luma
                .ok_or_else(|| ComfyError::Preset("ROI inpaint preset requires a mask".into()))?;
            let decoded = decode_oriented(source_path).map_err(|e| {
                ComfyError::Io(format!("Failed decoding {}: {e}", source_path.display()))
            })?;
            if decoded.width() != mw || decoded.height() != mh {
                return Err(ComfyError::Preset(format!(
                    "Mask size ({mw}x{mh}) does not match image size ({}x{})",
                    decoded.width(),
                    decoded.height()
                )));
            }
            let full_rgb = decoded.to_rgb8();
            let rbox = roi::compute_roi(m_bytes, mw, mh, preset.roi_pad, preset.roi_max_side)?;
            let (roi_img, roi_mask) = roi::extract_roi_pair(&full_rgb, m_bytes, rbox);
            let roi_png = encode_rgb_png(&roi_img)?;
            let mask_png = encode_rgb_png(&roi_mask)?;
            let up_img = client::upload_image_png(
                &endpoint,
                &format!("sharpr_{token}_{stem}_roi.png"),
                &roi_png,
            )?;
            let up_mask = client::upload_image_png(
                &endpoint,
                &format!("sharpr_{token}_{stem}_mask.png"),
                &mask_png,
            )?;
            (Some((decoded, full_rgb)), Some(rbox), up_img, Some(up_mask))
        }
    };

    if cancel.load(Ordering::Relaxed) {
        return Err(ComfyError::Cancelled);
    }

    let patched = preset::patch_prompt(preset, &uploaded_image, uploaded_mask.as_deref())?;
    let client_id = client::random_uuid_v4();

    // Connect WebSocket BEFORE POST /prompt to avoid missing completion events.
    let mut socket = ws::MiniWs::connect(&endpoint, &format!("/ws?clientId={client_id}"))?;
    let queue_resp = match client::post_json(
        &endpoint,
        "/prompt",
        &json!({ "prompt": patched, "client_id": client_id }),
    ) {
        Err(ComfyError::Http { status: 400, body }) => {
            let reply = serde_json::from_str(&body).unwrap_or(Value::Null);
            return Err(ComfyError::Execution(describe_rejection(&reply, &body)));
        }
        other => other?,
    };
    // ComfyUI queues a prompt whose other outputs are valid and skips the
    // broken ones; a skipped output means no result, so treat it as rejected.
    if queue_resp
        .get("node_errors")
        .and_then(Value::as_object)
        .is_some_and(|errors| !errors.is_empty())
    {
        return Err(ComfyError::Execution(describe_rejection(&queue_resp, "")));
    }
    let prompt_id = queue_resp
        .get("prompt_id")
        .and_then(Value::as_str)
        .ok_or_else(|| ComfyError::Protocol("ComfyUI /prompt missing prompt_id".into()))?
        .to_string();

    on_progress(ProgressEvent::Queued {
        prompt_id: prompt_id.clone(),
    });

    // Stream execution events until our prompt_id completes (`executing` with node == null).
    // Also capture ComfyUI `SaveImageWebsocket` binary image frames (8-byte header + image).
    let mut saw_executing = false;
    let mut ws_output_image: Option<Vec<u8>> = None;
    loop {
        let msg = match socket.recv_message(cancel, WS_IDLE_TIMEOUT) {
            Ok(Some(ws::WsMessage::Text(m))) => m,
            Ok(Some(ws::WsMessage::Binary(bin))) => {
                if saw_executing && bin.len() > 8 {
                    let ev_kind = u32::from_be_bytes([bin[0], bin[1], bin[2], bin[3]]);
                    if ev_kind == 1 {
                        ws_output_image = Some(bin[8..].to_vec());
                    }
                }
                continue;
            }
            Ok(None) => {
                return Err(ComfyError::Unreachable(
                    "ComfyUI closed WebSocket before job finished".into(),
                ));
            }
            Err(ComfyError::Cancelled) => {
                cancel_remote(&endpoint, &prompt_id, saw_executing);
                return Err(ComfyError::Cancelled);
            }
            Err(e) => return Err(e),
        };

        let Ok(ev) = serde_json::from_str::<Value>(&msg) else {
            continue;
        };
        let ev_type = ev.get("type").and_then(Value::as_str).unwrap_or("");
        let data = ev.get("data");
        let ev_pid = data
            .and_then(|d| d.get("prompt_id"))
            .and_then(Value::as_str);

        match ev_type {
            "progress" if ev_pid == Some(prompt_id.as_str()) || ev_pid.is_none() => {
                if ev_pid == Some(prompt_id.as_str()) {
                    saw_executing = true;
                }
                if let Some(d) = data {
                    let value = d.get("value").and_then(Value::as_u64).unwrap_or(0) as u32;
                    let max = d.get("max").and_then(Value::as_u64).unwrap_or(0) as u32;
                    let node = d
                        .get("node")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if max > 0 {
                        on_progress(ProgressEvent::Step { node, value, max });
                    }
                }
            }
            "executing" if ev_pid == Some(prompt_id.as_str()) => {
                let node = data.and_then(|d| d.get("node")).and_then(Value::as_str);
                match node {
                    None => break,
                    Some(n) => {
                        saw_executing = true;
                        on_progress(ProgressEvent::Executing {
                            node: n.to_string(),
                        });
                    }
                }
            }
            "execution_error" if ev_pid == Some(prompt_id.as_str()) => {
                let msg = data
                    .and_then(|d| d.get("exception_message"))
                    .and_then(Value::as_str)
                    .unwrap_or("ComfyUI execution failed");
                return Err(ComfyError::Execution(msg.to_string()));
            }
            "execution_interrupted" if ev_pid == Some(prompt_id.as_str()) => {
                return Err(ComfyError::Cancelled);
            }
            _ => {}
        }
    }

    if cancel.load(Ordering::Relaxed) {
        return Err(ComfyError::Cancelled);
    }

    on_progress(ProgressEvent::Downloading);
    let img_bytes = match fetch_output_image(&endpoint, &prompt_id, &preset.bindings.output_node) {
        Ok(bytes) => bytes,
        Err(err) => ws_output_image.ok_or(err)?,
    };

    if cancel.load(Ordering::Relaxed) {
        return Err(ComfyError::Cancelled);
    }

    let final_png_bytes = match (preset.mode, full_decoded_for_stitch, roi_box) {
        (PresetMode::RoiInpaint, Some((decoded, full_rgb)), Some(rbox)) => {
            on_progress(ProgressEvent::Stitching);
            let roi_out = image::load_from_memory(&img_bytes)
                .map_err(|e| {
                    ComfyError::Protocol(format!("Invalid output image from ComfyUI: {e}"))
                })?
                .to_rgb8();
            let (m_bytes, _, _) = mask_luma.expect("checked above");
            let stitched =
                roi::stitch_roi_seamless(&full_rgb, &roi_out, m_bytes, rbox, preset.feather_px);
            let dyn_img = if decoded.color().has_alpha() {
                let mut rgba = decoded.to_rgba8();
                for (y, row) in stitched.rows().enumerate() {
                    for (x, rgb) in row.enumerate() {
                        let px = rgba.get_pixel_mut(x as u32, y as u32);
                        px.0[0] = rgb.0[0];
                        px.0[1] = rgb.0[1];
                        px.0[2] = rgb.0[2];
                    }
                }
                DynamicImage::ImageRgba8(rgba)
            } else {
                DynamicImage::ImageRgb8(stitched)
            };
            // Reuse Sharpr's D47 PNG encoder to preserve source ICC/cICP/gamma chunks!
            OutputFormat::Png
                .encode(source_path, &dyn_img, true, 100)
                .map_err(|e| ComfyError::Io(format!("Failed encoding stitched PNG: {e}")))?
        }
        _ => {
            // Validate output image bytes; if ComfyUI returned non-PNG (e.g. JPEG/WebP),
            // decode and re-encode cleanly as PNG so the `.png` extension is honest.
            if img_bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                image::load_from_memory_with_format(&img_bytes, ImageFormat::Png).map_err(|e| {
                    ComfyError::Protocol(format!("Corrupt PNG output from ComfyUI: {e}"))
                })?;
                img_bytes
            } else {
                let decoded = image::load_from_memory(&img_bytes).map_err(|e| {
                    ComfyError::Protocol(format!("Invalid output image from ComfyUI: {e}"))
                })?;
                OutputFormat::Png
                    .encode(source_path, &decoded, true, 100)
                    .map_err(|e| ComfyError::Io(format!("Failed encoding output PNG: {e}")))?
            }
        }
    };

    if cancel.load(Ordering::Relaxed) {
        return Err(ComfyError::Cancelled);
    }

    let dest_dir = workbench_dir.join(&preset.output_subfolder);
    guard.check_not_disabled(&dest_dir)?;
    std::fs::create_dir_all(&dest_dir)
        .map_err(|e| ComfyError::Io(format!("Cannot create {}: {e}", dest_dir.display())))?;

    let stem_owned = stem.to_string();
    let suffix_owned = preset.output_subfolder.clone();
    let dir_owned = dest_dir.clone();
    let mut pending = Pending::reserve(move |n| {
        let name = if n == 0 {
            format!("{stem_owned}-{suffix_owned}.png")
        } else {
            format!("{stem_owned}-{suffix_owned} ({}).png", n + 1)
        };
        dir_owned.join(name)
    })
    .map_err(|e| ComfyError::Io(e.to_string()))?;

    pending
        .write(&final_png_bytes)
        .map_err(|e| ComfyError::Io(e.to_string()))?;
    let output = pending
        .publish()
        .map_err(|e| ComfyError::Io(e.to_string()))?;

    on_progress(ProgressEvent::Finished {
        output: output.clone(),
    });
    Ok(output)
}

/// One readable line from ComfyUI's `/prompt` rejection: the top-level message
/// (with the class of a missing node), then each failing node's class, message
/// and details, such as which model file is not installed. `raw` is the reply
/// as sent, shown when it is not ComfyUI's error JSON.
fn describe_rejection(reply: &Value, raw: &str) -> String {
    let text = |v: Option<&Value>| v.and_then(Value::as_str).unwrap_or("").trim().to_string();
    let clip = |s: &str| s.chars().take(240).collect::<String>();
    let mut parts = Vec::new();
    let top = text(reply.pointer("/error/message"));
    let missing_class = text(reply.pointer("/error/extra_info/class_type"));
    if !missing_class.is_empty() && !top.contains(&missing_class) {
        parts.push(format!("{top} ({missing_class})"));
    } else if !top.is_empty() {
        parts.push(top);
    }
    if let Some(nodes) = reply.get("node_errors").and_then(Value::as_object) {
        for (id, node) in nodes {
            let class = text(node.get("class_type"));
            for err in node
                .get("errors")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                // `details` is sometimes the whole story (which model is
                // missing) and sometimes only the input's name.
                let what = match (text(err.get("message")), text(err.get("details"))) {
                    (m, d) if d.is_empty() => m,
                    (m, d) if m.is_empty() => d,
                    (m, d) => format!("{m}: {d}"),
                };
                parts.push(format!("{class} (node {id}): {}", clip(&what)));
            }
        }
    }
    match (parts.is_empty(), raw.trim()) {
        (false, _) => format!("ComfyUI rejected the workflow: {}", parts.join("; ")),
        (true, "") => "ComfyUI rejected the workflow".into(),
        (true, raw) => format!("ComfyUI rejected the workflow: {}", clip(raw)),
    }
}

fn prepare_upload_png_bytes(source_path: &Path) -> Result<Vec<u8>, ComfyError> {
    let ext = source_path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp") {
        return std::fs::read(source_path)
            .map_err(|e| ComfyError::Io(format!("Cannot read {}: {e}", source_path.display())));
    }
    let decoded = decode_oriented(source_path)
        .map_err(|e| ComfyError::Io(format!("Cannot decode {}: {e}", source_path.display())))?;
    encode_rgb_png(&decoded.to_rgb8())
}

fn encode_rgb_png(img: &RgbImage) -> Result<Vec<u8>, ComfyError> {
    let mut out = Vec::new();
    DynamicImage::ImageRgb8(img.clone())
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .map_err(|e| ComfyError::Io(format!("PNG encode failed: {e}")))?;
    Ok(out)
}

fn fetch_output_image(
    endpoint: &Endpoint,
    prompt_id: &str,
    output_node: &str,
) -> Result<Vec<u8>, ComfyError> {
    let hist = client::get_json(endpoint, &format!("/history/{prompt_id}"))?;
    let outputs = hist
        .get(prompt_id)
        .and_then(|h| h.get("outputs"))
        .and_then(Value::as_object)
        .ok_or_else(|| ComfyError::Protocol("ComfyUI /history missing outputs".into()))?;
    let images = outputs
        .get(output_node)
        .and_then(|n| n.get("images"))
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .ok_or_else(|| {
            ComfyError::Protocol(format!(
                "ComfyUI output node {output_node:?} produced no images"
            ))
        })?;
    let first = &images[0];
    let filename = first
        .get("filename")
        .and_then(Value::as_str)
        .ok_or_else(|| ComfyError::Protocol("Output image missing filename".into()))?;
    let subfolder = first.get("subfolder").and_then(Value::as_str).unwrap_or("");
    let img_type = first
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("output");
    let query = format!(
        "/view?filename={}&subfolder={}&type={}",
        client::url_encode_component(filename),
        client::url_encode_component(subfolder),
        client::url_encode_component(img_type)
    );
    let resp = client::http_request(endpoint, "GET", &query, &[], &[], DOWNLOAD_TIMEOUT)?;
    if resp.status != 200 {
        return Err(ComfyError::Http {
            status: resp.status,
            body: String::from_utf8_lossy(&resp.body).into_owned(),
        });
    }
    Ok(resp.body)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::preset::load_preset;
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn lan_url_guard_allows_private_and_rejects_public_or_https() {
        assert!(Endpoint::parse_lan("http://127.0.0.1:8188").is_ok());
        assert!(Endpoint::parse_lan("http://192.168.8.104:8188").is_ok());
        assert!(Endpoint::parse_lan("http://10.0.0.5:8188").is_ok());
        assert!(Endpoint::parse_lan("http://localhost:8188").is_ok());
        assert!(Endpoint::parse_lan("http://gigabyte.local:8188").is_ok());

        assert!(Endpoint::parse_lan("https://192.168.8.104:8188").is_err());
        assert!(Endpoint::parse_lan("http://8.8.8.8:8188").is_err());
        assert!(Endpoint::parse_lan("https://api.openai.com/v1").is_err());
        assert!(Endpoint::parse_lan("http://example.com:8188").is_err());
    }

    #[test]
    fn preset_loader_rejects_ui_format_and_resolves_3_tier_bindings() {
        let dir = std::env::temp_dir().join(format!("sharpr-comfy-test-{}", client::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();

        // 1. UI format rejected
        let ui_file = dir.join("bad_ui.json");
        std::fs::write(&ui_file, r#"{"nodes": [], "links": []}"#).unwrap();
        let err = load_preset(&ui_file).unwrap_err();
        assert!(err.to_string().contains("Export (API)"));

        // 2. Auto-detect single LoadImage + SaveImage (ignoring PreviewAny)
        let simple = dir.join("seedvr2-4k.json");
        std::fs::write(
            &simple,
            r#"{
                "24": {"class_type": "LoadImage", "inputs": {"image": "x.png"}},
                "56": {"class_type": "PreviewAny", "inputs": {"source": ["24", 0]}},
                "45": {"class_type": "SaveImage", "inputs": {"images": ["24", 0]}}
            }"#,
        )
        .unwrap();
        let p = load_preset(&simple).unwrap();
        assert_eq!(p.bindings.image_node, "24");
        assert_eq!(p.bindings.output_node, "45");
        assert!(!p.requires_mask);
        assert_eq!(p.output_subfolder, "seedvr2-4k");

        // 3. Ambiguous LoadImage rejected unless titled SHARPR_INPUT
        let ambig = dir.join("ambig.json");
        std::fs::write(
            &ambig,
            r#"{
                "1": {"class_type": "LoadImage", "inputs": {"image": "a.png"}},
                "2": {"class_type": "LoadImage", "inputs": {"image": "b.png"}},
                "3": {"class_type": "SaveImage", "inputs": {"images": ["1", 0]}}
            }"#,
        )
        .unwrap();
        assert!(load_preset(&ambig).is_err());

        // 4. _meta.title markers + sidecar override
        let titled = dir.join("logo-clean.api.json");
        std::fs::write(
            &titled,
            r#"{
                "1": {"class_type": "LoadImage", "inputs": {"image": "a.png"}, "_meta": {"title": "SHARPR_INPUT"}},
                "2": {"class_type": "LoadImageMask", "inputs": {"image": "m.png"}, "_meta": {"title": "SHARPR_MASK"}},
                "9": {"class_type": "KSampler", "inputs": {"seed": 1}, "_meta": {"title": "SHARPR_SEED"}},
                "10": {"class_type": "SaveImage", "inputs": {"images": ["1", 0]}, "_meta": {"title": "SHARPR_OUTPUT"}}
            }"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("logo-clean.preset.json"),
            r#"{"label": "Clean Logo", "output_subfolder": "cleaned", "mode": "roi_inpaint"}"#,
        )
        .unwrap();
        let p2 = load_preset(&titled).unwrap();
        assert_eq!(p2.label, "Clean Logo");
        assert_eq!(p2.output_subfolder, "cleaned");
        assert_eq!(p2.mode, PresetMode::RoiInpaint);
        assert!(p2.requires_mask);
        assert_eq!(p2.bindings.mask_node.as_deref(), Some("2"));
        assert_eq!(p2.bindings.seed_nodes, vec!["9".to_string()]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn roi_extract_and_stitch_preserves_untouched_pixels_bit_for_bit() {
        let (w, h) = (1600u32, 1200u32);
        let mut orig = RgbImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                orig.put_pixel(
                    x,
                    y,
                    image::Rgb([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8]),
                );
            }
        }
        let mut mask = vec![0u8; (w * h) as usize];
        for y in 500..580 {
            for x in 600..760 {
                mask[(y * w + x) as usize] = 255;
            }
        }
        let rbox = roi::compute_roi(&mask, w, h, 256, 1280).unwrap();
        assert!(rbox.is_native_scale());
        assert_eq!(rbox.width % 64, 0);
        assert_eq!(rbox.height % 64, 0);

        let (crop, _) = roi::extract_roi_pair(&orig, &mask, rbox);
        // Simulate a slight +4 luminance VAE shift on the inpainted ROI
        let mut fake_out = crop.clone();
        for p in fake_out.pixels_mut() {
            p.0[0] = p.0[0].saturating_add(4);
            p.0[1] = p.0[1].saturating_add(4);
            p.0[2] = p.0[2].saturating_add(4);
        }
        let stitched = roi::stitch_roi_seamless(&orig, &fake_out, &mask, rbox, 12);

        // Verify bit-for-bit identity outside dilated mask margin (40px away from mask box)
        let mut untouched_max_diff = 0i16;
        for y in 0..h {
            for x in 0..w {
                let far = !(550..=810).contains(&x) || !(450..=630).contains(&y);
                if far {
                    let a = orig.get_pixel(x, y).0;
                    let b = stitched.get_pixel(x, y).0;
                    for c in 0..3 {
                        untouched_max_diff =
                            untouched_max_diff.max((i16::from(a[c]) - i16::from(b[c])).abs());
                    }
                }
            }
        }
        assert_eq!(untouched_max_diff, 0);
    }

    #[test]
    fn mock_comfy_server_end_to_end_full_image_and_atomic_publish() {
        // Spin up a tiny local mock ComfyUI HTTP + WebSocket server on 127.0.0.1:0.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let out_png =
            encode_rgb_png(&RgbImage::from_pixel(32, 32, image::Rgb([10, 120, 220]))).unwrap();
        let out_png_srv = out_png.clone();

        let server = std::thread::spawn(move || {
            let mut ws_stream: Option<std::net::TcpStream> = None;
            for _ in 0..6 {
                let Ok((mut s, _)) = listener.accept() else {
                    break;
                };
                let mut req = Vec::new();
                let mut buf = [0u8; 4096];
                let mut content_len = 0usize;
                let mut header_end = None;
                loop {
                    let n = s.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    req.extend_from_slice(&buf[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = Some(pos + 4);
                            let h = String::from_utf8_lossy(&req[..pos]);
                            for line in h.lines() {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.eq_ignore_ascii_case("content-length") {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(he) = header_end {
                        if req.len() >= he + content_len {
                            break;
                        }
                    }
                }
                let head = String::from_utf8_lossy(&req[..header_end.unwrap_or(req.len())]);
                let first = head.lines().next().unwrap_or("");
                if first.starts_with("POST /upload/image") {
                    let body = br#"{"name":"uploaded.png","subfolder":""}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes());
                    let _ = s.write_all(body);
                } else if first.starts_with("GET /ws") {
                    let resp = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: dummy\r\n\r\n";
                    let _ = s.write_all(resp.as_bytes());
                    ws_stream = Some(s);
                } else if first.starts_with("POST /prompt") {
                    let body = br#"{"prompt_id":"pid-1"}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes());
                    let _ = s.write_all(body);
                    // Send progress + executing(null) frames over WS
                    if let Some(ref mut ws) = ws_stream {
                        for msg in [
                            r#"{"type":"progress","data":{"prompt_id":"pid-1","node":"2","value":1,"max":2}}"#,
                            r#"{"type":"executing","data":{"prompt_id":"pid-1","node":null}}"#,
                        ] {
                            let b = msg.as_bytes();
                            let _ = ws.write_all(&[0x81, b.len() as u8]);
                            let _ = ws.write_all(b);
                        }
                    }
                } else if first.starts_with("GET /history/pid-1") {
                    let body = br#"{"pid-1":{"outputs":{"45":{"images":[{"filename":"out.png","subfolder":"","type":"output"}]}}}}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes());
                    let _ = s.write_all(body);
                } else if first.starts_with("GET /view?") {
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        out_png_srv.len()
                    );
                    let _ = s.write_all(resp.as_bytes());
                    let _ = s.write_all(&out_png_srv);
                    break;
                }
            }
        });

        let dir = std::env::temp_dir().join(format!("sharpr-comfy-e2e-{}", client::random_u64()));
        std::fs::create_dir_all(dir.join("work/originals")).unwrap();
        let src = dir.join("work/originals/sample.png");
        let src_bytes =
            encode_rgb_png(&RgbImage::from_pixel(16, 16, image::Rgb([5, 5, 5]))).unwrap();
        std::fs::write(&src, &src_bytes).unwrap();

        let preset_path = dir.join("upscale.json");
        std::fs::write(
            &preset_path,
            r#"{
                "24": {"class_type": "LoadImage", "inputs": {"image": "x.png"}},
                "45": {"class_type": "SaveImage", "inputs": {"images": ["24", 0]}}
            }"#,
        )
        .unwrap();
        let preset = load_preset(&preset_path).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut saw_step = false;
        let out = run_preset(
            &format!("http://127.0.0.1:{port}"),
            &preset,
            &src,
            None,
            &dir.join("work"),
            &cancel,
            |ev| {
                if matches!(
                    ev,
                    ProgressEvent::Step {
                        value: 1,
                        max: 2,
                        ..
                    }
                ) {
                    saw_step = true;
                }
            },
        )
        .unwrap();

        assert!(saw_step);
        assert_eq!(out, dir.join("work/upscale/sample-upscale.png"));
        assert_eq!(std::fs::read(&out).unwrap(), out_png);
        // Original untouched
        assert_eq!(std::fs::read(&src).unwrap(), src_bytes);

        let _ = server.join();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The 4K contract every `upscaled` preset meets, as SeedVR2 computes
    /// it: short edge min(2160, short * 3840 / long) rounded down to even (at
    /// least 16), long edge following the aspect ratio rounded down to even,
    /// and both scaled to fit 3840 (rounded, then down to even) when that long
    /// edge passes it, which only strips beyond 240:1 do.
    pub(crate) fn target_4k(w: u32, h: u32) -> (u32, u32) {
        let (short, long) = (u64::from(w.min(h)), u64::from(w.max(h)));
        let s = ((2160 * long).min(short * 3840) / long / 2 * 2).max(16);
        let l = (long * s / short) / 2 * 2;
        let (tw, th) = if w >= h { (l, s) } else { (s, l) };
        let fit = |v: u64| {
            let scaled = (v as f64 * 3840.0 / tw.max(th).max(3840) as f64).round_ties_even();
            scaled as u32 / 2 * 2
        };
        (fit(tw), fit(th))
    }

    #[test]
    fn rejection_names_the_missing_model_or_node() {
        // Shapes as ComfyUI 0.18 returns them from POST /prompt (HTTP 400).
        let missing_model = json!({
            "error": {"type": "prompt_outputs_failed_validation", "message": "Prompt outputs failed validation", "details": ""},
            "node_errors": {"14": {"class_type": "KandinskySRModelLoader", "errors": [{
                "type": "value_not_in_list", "message": "Value not in list",
                "details": "model_name: 'kandinsky_imagesr_2.0.safetensors' not in []"}]}}
        });
        assert_eq!(
            describe_rejection(&missing_model, ""),
            "ComfyUI rejected the workflow: Prompt outputs failed validation; \
             KandinskySRModelLoader (node 14): Value not in list: \
             model_name: 'kandinsky_imagesr_2.0.safetensors' not in []"
        );
        // Range errors keep the number in `message` and only the input name in `details`.
        let too_small = json!({"node_errors": {"27": {"class_type": "SeedVR2VideoUpscaler", "errors": [{
            "message": "Value 0 smaller than min of 16", "details": "resolution"}]}}});
        assert_eq!(
            describe_rejection(&too_small, ""),
            "ComfyUI rejected the workflow: SeedVR2VideoUpscaler (node 27): \
             Value 0 smaller than min of 16: resolution"
        );
        // A missing node is reported by its title; name its class as well.
        let missing_node = json!({
            "error": {"type": "missing_node_type",
                      "message": "Node 'Kandinsky x4' not found. The custom node may not be installed.",
                      "extra_info": {"class_type": "KandinskySRUpscale"}},
            "node_errors": {}
        });
        let text = describe_rejection(&missing_node, "");
        assert!(
            text.contains("'Kandinsky x4' not found") && text.contains("(KandinskySRUpscale)"),
            "{text}"
        );
        // Anything else is shown as sent.
        assert_eq!(
            describe_rejection(&Value::Null, "Bad Request: invalid JSON"),
            "ComfyUI rejected the workflow: Bad Request: invalid JSON"
        );
        assert_eq!(
            describe_rejection(&Value::Null, ""),
            "ComfyUI rejected the workflow"
        );
    }

    #[test]
    fn target_4k_matches_the_seedvr2_baseline() {
        assert_eq!(target_4k(512, 512), (2160, 2160));
        assert_eq!(target_4k(1280, 720), (3840, 2160));
        assert_eq!(target_4k(900, 1600), (2160, 3840));
        assert_eq!(target_4k(3600, 2400), (3240, 2160));
        // Strips past 240:1, measured on SeedVR2 at gigabyte.
        assert_eq!(target_4k(4000, 16), (3840, 14));
        assert_eq!(target_4k(4000, 10), (3840, 10));
        assert_eq!(target_4k(3842, 16), (3840, 16));
        assert_eq!(target_4k(3000, 200), (3840, 256));
    }

    /// Runs every preset in `SHARPR_COMFY_TEST_PRESETS` (default: the repo's
    /// `tools/comfy-workflows`) on `SHARPR_COMFY_TEST_IMAGE` through the real bridge, and
    /// checks that a broken preset and an unreachable server fail cleanly.
    #[test]
    #[ignore = "Live LAN test against a ComfyUI server; set SHARPR_COMFY_TEST_IMAGE"]
    fn live_comfy_presets_end_to_end() {
        let url = std::env::var("SHARPR_COMFY_TEST_URL")
            .unwrap_or_else(|_| "http://192.168.8.104:8188".into());
        let image = PathBuf::from(
            std::env::var("SHARPR_COMFY_TEST_IMAGE").expect("set SHARPR_COMFY_TEST_IMAGE"),
        );
        let presets = std::env::var("SHARPR_COMFY_TEST_PRESETS")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../tools/comfy-workflows")
            });
        let (w, h) = image::image_dimensions(&image).unwrap();
        let mut mask = vec![0u8; (w * h) as usize];
        let (bw, bh) = ((w / 4).min(400), (h / 6).min(200));
        for y in h / 2 - bh / 2..h / 2 + bh / 2 {
            for x in w / 2 - bw / 2..w / 2 + bw / 2 {
                mask[(y * w + x) as usize] = 255;
            }
        }
        let work = std::env::temp_dir().join(format!("sharpr-comfy-live-{}", client::random_u64()));
        std::fs::create_dir_all(&work).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut ran = 0;
        for preset in discover_presets(&presets).into_iter().map(Result::unwrap) {
            let started = std::time::Instant::now();
            let mask_arg = preset.requires_mask.then_some((mask.as_slice(), w, h));
            let out = run_preset(&url, &preset, &image, mask_arg, &work, &cancel, |_| {})
                .unwrap_or_else(|e| panic!("{}: {e}", preset.label));
            let dims = image::image_dimensions(&out).unwrap();
            let want = if preset.output_subfolder == "upscaled" {
                target_4k(w, h)
            } else {
                (w, h)
            };
            println!(
                "{}: {w}x{h} -> {}x{} in {:.1} s",
                preset.label,
                dims.0,
                dims.1,
                started.elapsed().as_secs_f64()
            );
            assert_eq!(dims, want, "{}", preset.label);
            ran += 1;
        }
        assert!(ran > 0, "no presets in {}", presets.display());

        // A workflow naming a model the server lacks fails before running, and
        // says which model it was.
        let broken = work.join("broken.api.json");
        std::fs::write(
            &broken,
            r#"{"1": {"class_type": "LoadImage", "inputs": {"image": "x.png"}},
                "2": {"class_type": "VAELoader", "inputs": {"vae_name": "no-such-vae.safetensors"}},
                "3": {"class_type": "VAEEncode", "inputs": {"pixels": ["1", 0], "vae": ["2", 0]}},
                "4": {"class_type": "VAEDecode", "inputs": {"samples": ["3", 0], "vae": ["2", 0]}},
                "5": {"class_type": "SaveImage", "inputs": {"images": ["4", 0], "filename_prefix": "x"}}}"#,
        )
        .unwrap();
        let err = run_preset(
            &url,
            &preset::load_preset(&broken).unwrap(),
            &image,
            None,
            &work,
            &cancel,
            |_| {},
        )
        .unwrap_err()
        .to_string();
        println!("broken preset: {err}");
        assert!(err.contains("no-such-vae.safetensors"), "{err}");

        // A missing node class is named too.
        std::fs::write(
            &broken,
            r#"{"1": {"class_type": "LoadImage", "inputs": {"image": "x.png"}},
                "2": {"class_type": "NoSuchUpscaler", "inputs": {"image": ["1", 0]}},
                "3": {"class_type": "SaveImage", "inputs": {"images": ["2", 0], "filename_prefix": "x"}}}"#,
        )
        .unwrap();
        let err = run_preset(
            &url,
            &preset::load_preset(&broken).unwrap(),
            &image,
            None,
            &work,
            &cancel,
            |_| {},
        )
        .unwrap_err()
        .to_string();
        println!("missing node: {err}");
        assert!(err.contains("NoSuchUpscaler"), "{err}");

        // Nothing listening: a quick, clear failure instead of a hang.
        let started = std::time::Instant::now();
        let preset = discover_presets(&presets)
            .into_iter()
            .map(Result::unwrap)
            .find(|p| !p.requires_mask)
            .expect("a preset without a mask");
        let err = run_preset(
            "http://127.0.0.1:9",
            &preset,
            &image,
            None,
            &work,
            &cancel,
            |_| {},
        )
        .unwrap_err();
        println!(
            "unreachable: {err} after {:.1} s",
            started.elapsed().as_secs_f64()
        );
        assert!(matches!(err, ComfyError::Unreachable(_)), "{err}");
        assert!(started.elapsed() < Duration::from_secs(10));

        let _ = std::fs::remove_dir_all(&work);
    }
}
