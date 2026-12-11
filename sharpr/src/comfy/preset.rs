//! Zero-UI ComfyUI API-format preset discovery, validation, and 3-tier node patching.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Map, Value};

use super::client::{random_u64, ComfyError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PresetMode {
    #[default]
    FullImage,
    RoiInpaint,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeBindings {
    pub image_node: String,
    pub mask_node: Option<String>,
    pub output_node: String,
    pub seed_nodes: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Preset {
    pub id: String,
    pub label: String,
    pub output_subfolder: String,
    pub mode: PresetMode,
    pub requires_mask: bool,
    pub roi_pad: u32,
    pub roi_max_side: u32,
    pub feather_px: u32,
    pub randomize_seeds: bool,
    pub bindings: NodeBindings,
    pub prompt_template: Map<String, Value>,
}

#[derive(Debug, Default, Deserialize)]
struct SidecarManifest {
    label: Option<String>,
    output_subfolder: Option<String>,
    mode: Option<String>,
    image_node: Option<String>,
    mask_node: Option<String>,
    output_node: Option<String>,
    seed_nodes: Option<Vec<String>>,
    roi_pad: Option<u32>,
    roi_max_side: Option<u32>,
    feather_px: Option<u32>,
    randomize_seeds: Option<bool>,
}

/// Scans `dir` for API-format workflow presets (`*.json`, excluding `*.preset.json`).
pub fn discover_presets(dir: &Path) -> Vec<Result<Preset, (PathBuf, ComfyError)>> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                && !p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|n| n.ends_with(".preset.json"))
        })
        .collect();
    paths.sort();

    paths
        .into_iter()
        .map(|p| load_preset(&p).map_err(|e| (p, e)))
        .collect()
}

/// Loads and validates a single ComfyUI API-format workflow JSON and optional
/// sibling `<stem>.preset.json` sidecar manifest.
pub fn load_preset(path: &Path) -> Result<Preset, ComfyError> {
    let raw_text = std::fs::read_to_string(path)
        .map_err(|e| ComfyError::Preset(format!("Cannot read {}: {e}", path.display())))?;
    let val: Value = serde_json::from_str(&raw_text)
        .map_err(|e| ComfyError::Preset(format!("Invalid JSON in {}: {e}", path.display())))?;
    let obj = val.as_object().ok_or_else(|| {
        ComfyError::Preset(format!(
            "{} must be a JSON object of ComfyUI API nodes",
            path.display()
        ))
    })?;

    // Explicitly reject ComfyUI UI-format workflow saves.
    if obj.contains_key("nodes") && obj.contains_key("links") {
        return Err(ComfyError::Preset(format!(
            "{} is a ComfyUI UI workflow, not API format. In ComfyUI, export via Workflow -> Export (API) (JSON).",
            path.file_name().and_then(|s| s.to_str()).unwrap_or("workflow")
        )));
    }

    let sidecar_path = sidecar_path_for(path);
    let manifest = if sidecar_path.exists() {
        let s = std::fs::read_to_string(&sidecar_path).map_err(|e| {
            ComfyError::Preset(format!("Cannot read {}: {e}", sidecar_path.display()))
        })?;
        serde_json::from_str::<SidecarManifest>(&s).map_err(|e| {
            ComfyError::Preset(format!("Invalid sidecar {}: {e}", sidecar_path.display()))
        })?
    } else {
        SidecarManifest::default()
    };

    let stem = preset_stem(path);
    let bindings = resolve_bindings(obj, &manifest)?;
    let mode = match manifest.mode.as_deref() {
        Some("roi_inpaint") => PresetMode::RoiInpaint,
        Some("full_image") | None => PresetMode::FullImage,
        Some(other) => {
            return Err(ComfyError::Preset(format!(
                "Unsupported preset mode {other:?} (expected \"full_image\" or \"roi_inpaint\")"
            )))
        }
    };
    let requires_mask = bindings.mask_node.is_some() || mode == PresetMode::RoiInpaint;
    if mode == PresetMode::RoiInpaint && bindings.mask_node.is_none() {
        return Err(ComfyError::Preset(
            "mode \"roi_inpaint\" requires a mask input node (LoadImageMask or title SHARPR_MASK)"
                .into(),
        ));
    }

    let output_subfolder =
        sanitize_subfolder(manifest.output_subfolder.as_deref().unwrap_or(&stem));
    let label = manifest
        .label
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| prettify_label(&stem));

    let randomize_seeds = manifest
        .randomize_seeds
        .unwrap_or(!bindings.seed_nodes.is_empty());

    Ok(Preset {
        id: stem,
        label,
        output_subfolder,
        mode,
        requires_mask,
        roi_pad: manifest.roi_pad.unwrap_or(256).clamp(64, 512),
        roi_max_side: manifest.roi_max_side.unwrap_or(1280).clamp(512, 2048),
        feather_px: manifest.feather_px.unwrap_or(14).clamp(2, 48),
        randomize_seeds,
        bindings,
        prompt_template: obj.clone(),
    })
}

fn sidecar_path_for(workflow_path: &Path) -> PathBuf {
    let stem = workflow_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("preset");
    let stripped = stem.strip_suffix(".api").unwrap_or(stem);
    let primary = workflow_path.with_file_name(format!("{stripped}.preset.json"));
    if primary.exists() {
        return primary;
    }
    workflow_path.with_file_name(format!("{stem}.preset.json"))
}

fn preset_stem(path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("preset");
    stem.strip_suffix(".api").unwrap_or(stem).to_string()
}

fn sanitize_subfolder(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ' ') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "comfyui".to_string()
    } else {
        trimmed.to_string()
    }
}

fn prettify_label(stem: &str) -> String {
    let mut out = String::with_capacity(stem.len());
    for (i, part) in stem.split(['-', '_']).filter(|p| !p.is_empty()).enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    if out.is_empty() {
        "ComfyUI Preset".to_string()
    } else {
        out
    }
}

fn find_by_titles(graph: &Map<String, Value>, targets: &[&str]) -> Vec<String> {
    let mut hits = Vec::new();
    for (id, node) in graph {
        let Some(title) = node
            .get("_meta")
            .and_then(|m| m.get("title"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let upper = title.trim().to_ascii_uppercase();
        if targets.iter().any(|t| upper == *t) {
            hits.push(id.clone());
        }
    }
    hits.sort();
    hits
}

fn find_by_classes(graph: &Map<String, Value>, classes: &[&str]) -> Vec<String> {
    let mut hits = Vec::new();
    for (id, node) in graph {
        let Some(cls) = node.get("class_type").and_then(Value::as_str) else {
            continue;
        };
        if classes.contains(&cls) {
            hits.push(id.clone());
        }
    }
    hits.sort();
    hits
}

fn verify_node_exists(
    graph: &Map<String, Value>,
    id: &str,
    role: &str,
) -> Result<String, ComfyError> {
    if graph.get(id).and_then(Value::as_object).is_some() {
        Ok(id.to_string())
    } else {
        Err(ComfyError::Preset(format!(
            "Sidecar {role} node {id:?} was not found in workflow JSON"
        )))
    }
}

fn resolve_bindings(
    graph: &Map<String, Value>,
    manifest: &SidecarManifest,
) -> Result<NodeBindings, ComfyError> {
    // 1. Image input node
    let image_node = if let Some(ref id) = manifest.image_node {
        verify_node_exists(graph, id, "image_node")?
    } else {
        let titled = find_by_titles(graph, &["SHARPR_INPUT", "SHARPR_IMAGE"]);
        match titled.len() {
            1 => titled[0].clone(),
            n if n > 1 => {
                return Err(ComfyError::Preset(format!(
                    "Ambiguous SHARPR_INPUT titles on nodes {titled:?}; keep only one"
                )));
            }
            _ => {
                let loaders = find_by_classes(graph, &["LoadImage"]);
                match loaders.len() {
                    1 => loaders[0].clone(),
                    0 => {
                        return Err(ComfyError::Preset(
                            "No LoadImage node found; add one or title the input node SHARPR_INPUT"
                                .into(),
                        ));
                    }
                    _ => {
                        return Err(ComfyError::Preset(format!(
                            "Multiple LoadImage nodes ({loaders:?}); title the target input node SHARPR_INPUT in ComfyUI"
                        )));
                    }
                }
            }
        }
    };

    // 2. Mask input node (optional)
    let mask_node = if let Some(ref id) = manifest.mask_node {
        Some(verify_node_exists(graph, id, "mask_node")?)
    } else {
        let titled = find_by_titles(graph, &["SHARPR_MASK"]);
        match titled.len() {
            1 => Some(titled[0].clone()),
            n if n > 1 => {
                return Err(ComfyError::Preset(format!(
                    "Ambiguous SHARPR_MASK titles on nodes {titled:?}; keep only one"
                )));
            }
            _ => {
                let mloaders = find_by_classes(graph, &["LoadImageMask"]);
                match mloaders.len() {
                    1 => Some(mloaders[0].clone()),
                    0 => None,
                    _ => {
                        return Err(ComfyError::Preset(format!(
                            "Multiple LoadImageMask nodes ({mloaders:?}); title the target mask node SHARPR_MASK"
                        )));
                    }
                }
            }
        }
    };

    // 3. Output node
    let output_node = if let Some(ref id) = manifest.output_node {
        verify_node_exists(graph, id, "output_node")?
    } else {
        let titled = find_by_titles(graph, &["SHARPR_OUTPUT"]);
        match titled.len() {
            1 => titled[0].clone(),
            n if n > 1 => {
                return Err(ComfyError::Preset(format!(
                    "Ambiguous SHARPR_OUTPUT titles on nodes {titled:?}; keep only one"
                )));
            }
            _ => {
                let savers = find_by_classes(graph, &["SaveImage", "SaveImageWebsocket"]);
                match savers.len() {
                    1 => savers[0].clone(),
                    0 => {
                        return Err(ComfyError::Preset(
                            "No SaveImage node found; add one or title the output node SHARPR_OUTPUT"
                                .into(),
                        ));
                    }
                    _ => {
                        return Err(ComfyError::Preset(format!(
                            "Multiple SaveImage nodes ({savers:?}); title the authoritative output node SHARPR_OUTPUT"
                        )));
                    }
                }
            }
        }
    };

    // 4. Optional seed nodes
    let seed_nodes = if let Some(ref ids) = manifest.seed_nodes {
        let mut verified = Vec::with_capacity(ids.len());
        for id in ids {
            verified.push(verify_node_exists(graph, id, "seed_nodes")?);
        }
        verified
    } else {
        find_by_titles(graph, &["SHARPR_SEED"])
    };

    Ok(NodeBindings {
        image_node,
        mask_node,
        output_node,
        seed_nodes,
    })
}

/// Clones the preset prompt graph and patches uploaded image, optional mask,
/// and optional fresh random seeds.
pub(crate) fn patch_prompt(
    preset: &Preset,
    uploaded_image: &str,
    uploaded_mask: Option<&str>,
) -> Result<Value, ComfyError> {
    let mut graph = preset.prompt_template.clone();

    set_node_input_str(
        &mut graph,
        &preset.bindings.image_node,
        "image",
        uploaded_image,
    )?;
    if let Some(ref mask_node) = preset.bindings.mask_node {
        let mask_name = uploaded_mask.ok_or_else(|| {
            ComfyError::Preset("This preset requires a mask, but none was provided".into())
        })?;
        set_node_input_str(&mut graph, mask_node, "image", mask_name)?;
        // Sharpr uploads an RGB grayscale mask (white = masked, black = keep).
        // Force `LoadImageMask` to read `red` so a template left on `alpha`
        // never silently produces an all-zero mask.
        if graph
            .get(mask_node)
            .and_then(|n| n.get("class_type"))
            .and_then(Value::as_str)
            == Some("LoadImageMask")
        {
            set_node_input_str(&mut graph, mask_node, "channel", "red")?;
        }
    }

    if preset.randomize_seeds {
        // Cap to 53-bit integer so JSON/JS frontends and ComfyUI handle it cleanly.
        let seed = random_u64() & ((1u64 << 53) - 1);
        for node_id in &preset.bindings.seed_nodes {
            if let Some(inputs) = graph
                .get_mut(node_id)
                .and_then(Value::as_object_mut)
                .and_then(|n| n.get_mut("inputs"))
                .and_then(Value::as_object_mut)
            {
                if inputs.contains_key("noise_seed") {
                    inputs.insert("noise_seed".into(), Value::from(seed));
                } else {
                    inputs.insert("seed".into(), Value::from(seed));
                }
            }
        }
    }

    Ok(Value::Object(graph))
}

fn set_node_input_str(
    graph: &mut Map<String, Value>,
    node_id: &str,
    key: &str,
    value: &str,
) -> Result<(), ComfyError> {
    let node = graph
        .get_mut(node_id)
        .and_then(Value::as_object_mut)
        .ok_or_else(|| ComfyError::Preset(format!("Target node {node_id:?} missing in prompt")))?;
    let inputs = node
        .entry("inputs")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| {
            ComfyError::Preset(format!("Node {node_id:?} has non-object inputs field"))
        })?;
    inputs.insert(key.to_string(), Value::String(value.to_string()));
    Ok(())
}
