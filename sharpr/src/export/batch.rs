//! Batch export (D47): PNG, WebP or each source format in one folder,
//! PNG by default, optionally fitted
//! within a box that only ever shrinks images.
//!
//! Originals are only read. Each output gets a new, unique name
//! (`name.webp`, then `name-1.webp`, …) that is claimed exclusively before
//! anything is written, the data goes to a hidden partial file first, and a
//! cancelled or failed image leaves nothing behind.

use std::path::{Path, PathBuf};

use image::imageops::FilterType;

use super::{decode_oriented, OutputFormat, Pending, WEBP_MAX_DIMENSION};

#[derive(Clone, Debug, PartialEq)]
pub struct ExportOptions {
    pub format: OutputFormat,
    pub destination: PathBuf,
    /// For explicit WebP: lossless preserves decoded 8-bit pixels; otherwise quality applies.
    pub lossless: bool,
    pub quality: u8,
    /// Shrink to fit within this width × height, keeping the aspect ratio.
    /// Smaller images are never enlarged.
    pub fit: Option<(u32, u32)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BatchReport {
    pub written: Vec<PathBuf>,
    /// The source of each `written` file, in the same order.
    pub written_from: Vec<PathBuf>,
    /// Each source that failed, with the reason.
    pub failed: Vec<(PathBuf, String)>,
    pub canceled: bool,
}

/// The size `width`×`height` takes when fitted within `bounds`: the same
/// aspect ratio, never larger than it was.
pub fn fit_within((width, height): (u32, u32), (max_w, max_h): (u32, u32)) -> (u32, u32) {
    if width <= max_w && height <= max_h {
        return (width, height);
    }
    let scale = (f64::from(max_w) / f64::from(width)).min(f64::from(max_h) / f64::from(height));
    (
        ((f64::from(width) * scale).round() as u32).clamp(1, max_w),
        ((f64::from(height) * scale).round() as u32).clamp(1, max_h),
    )
}

/// Exports `sources` one after another. `progress(done, total)` follows
/// each image; `canceled` is checked between images and before an image's
/// output is kept, so cancelling never leaves a partial file.
#[cfg(test)]
pub fn export_images(
    sources: &[PathBuf],
    options: &ExportOptions,
    canceled: &dyn Fn() -> bool,
    progress: &dyn Fn(usize, usize),
) -> BatchReport {
    export_images_checked(sources, options, canceled, progress, &|_| Ok(()))
}

pub(crate) fn export_images_checked(
    sources: &[PathBuf],
    options: &ExportOptions,
    canceled: &dyn Fn() -> bool,
    progress: &dyn Fn(usize, usize),
    check: &dyn Fn(Option<&Path>) -> Result<(), String>,
) -> BatchReport {
    let mut report = BatchReport::default();
    // A relative folder would land wherever Sharpr was started from.
    let absolute = || {
        if options.destination.is_absolute() {
            Ok(())
        } else {
            Err(format!(
                "“{}” is not a full folder path",
                options.destination.display()
            ))
        }
    };
    if let Err(error) = absolute()
        .and_then(|()| check(None))
        .and_then(|()| std::fs::create_dir_all(&options.destination).map_err(|e| e.to_string()))
    {
        for source in sources {
            report.failed.push((source.clone(), error.clone()));
        }
        return report;
    }
    if sources.len() <= 1 {
        for (i, source) in sources.iter().enumerate() {
            if canceled() {
                report.canceled = true;
                break;
            }
            match export_one(source, options, canceled, &|| check(Some(source))) {
                Ok(Some(output)) => {
                    report.written.push(output);
                    report.written_from.push(source.clone());
                }
                Ok(None) => {
                    report.canceled = true;
                    break;
                }
                Err(error) => report.failed.push((source.clone(), error)),
            }
            progress(i + 1, sources.len());
        }
    } else {
        export_images_parallel(sources, options, canceled, progress, check, &mut report);
    }
    crate::bench_event!(
        "export.batch",
        serde_json::json!({
            "sources": sources.len(),
            "written": report.written.len(),
            "failed": report.failed.len(),
            "canceled": report.canceled,
            "lossless": options.lossless,
            "format": options.format.key(),
        }),
    );
    report
}

struct PreparedExport {
    extension: String,
    encoded: Vec<u8>,
}

fn prepare_export_bytes(source: &Path, options: &ExportOptions) -> Result<PreparedExport, String> {
    let format = options.format.resolve(source).map_err(|e| e.to_string())?;
    let extension = format.extension(source).to_string();
    let image = decode_oriented(source).map_err(|e| e.to_string())?;
    let size = (image.width(), image.height());
    let target = options
        .fit
        .map(|bounds| fit_within(size, bounds))
        .unwrap_or(size);
    if extension == "webp" && (target.0 > WEBP_MAX_DIMENSION || target.1 > WEBP_MAX_DIMENSION) {
        return Err(format!(
            "{}×{} is larger than WebP allows ({WEBP_MAX_DIMENSION} pixels per side); \
             export it with Fit Within",
            target.0, target.1
        ));
    }
    let image = if target == size {
        image
    } else {
        image.resize_exact(target.0, target.1, FilterType::Lanczos3)
    };
    let encoded = options
        .format
        .encode(source, &image, options.lossless, options.quality)
        .map_err(|e| e.to_string())?;
    Ok(PreparedExport { extension, encoded })
}

fn publish_prepared(
    source: &Path,
    options: &ExportOptions,
    prepared: PreparedExport,
    canceled: &dyn Fn() -> bool,
    check: &dyn Fn() -> Result<(), String>,
) -> Result<Option<PathBuf>, String> {
    let stem = source
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("image")
        .to_string();
    let extension = prepared.extension;
    let destination = options.destination.clone();
    check()?;
    let mut pending = Pending::reserve(move |suffix| {
        destination.join(if suffix == 0 {
            format!("{stem}.{extension}")
        } else {
            format!("{stem}-{suffix}.{extension}")
        })
    })
    .map_err(|e| e.to_string())?;
    pending
        .write(&prepared.encoded)
        .map_err(|e| e.to_string())?;
    // Cancelled: dropping the pending file removes it.
    if canceled() {
        return Ok(None);
    }
    check()?;
    let output = pending.publish().map_err(|e| e.to_string())?;
    Ok(Some(output))
}

/// Lets export workers start a source only while it is close to the next one
/// to be published, so one slow image cannot leave a whole batch of finished
/// outputs waiting in memory.
struct ExportWindow {
    /// The next source index to publish, and whether the export has stopped.
    state: std::sync::Mutex<(usize, bool)>,
    moved: std::sync::Condvar,
    size: usize,
}

impl ExportWindow {
    fn new(size: usize) -> Self {
        Self {
            state: std::sync::Mutex::new((0, false)),
            moved: std::sync::Condvar::new(),
            size,
        }
    }

    /// Waits until source `index` may start; false when the export stopped.
    fn wait_for(&self, index: usize) -> bool {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let state = self
            .moved
            .wait_while(state, |(next, stopped)| {
                !*stopped && index >= *next + self.size
            })
            .unwrap_or_else(|e| e.into_inner());
        !state.1
    }

    fn published(&self, next: usize) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).0 = next;
        self.moved.notify_all();
    }

    fn stop(&self) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).1 = true;
        self.moved.notify_all();
    }
}

/// Releases waiting workers however the publishing loop ends, panics included.
struct StopOnDrop<'a>(&'a ExportWindow);

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// Decodes, resizes, and encodes up to 4 images in parallel (bounded window so
/// memory stays capped) while reserving and publishing output files in exact
/// source order on the caller thread.
fn export_images_parallel(
    sources: &[PathBuf],
    options: &ExportOptions,
    canceled: &dyn Fn() -> bool,
    progress: &dyn Fn(usize, usize),
    check: &dyn Fn(Option<&Path>) -> Result<(), String>,
    report: &mut BatchReport,
) {
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(2, 4)
        .min(sources.len());

    // Pre-check permissions/scope on the caller thread so invalid sources
    // never even start decoding on workers.
    let precheck: Vec<Result<(), String>> = sources.iter().map(|s| check(Some(s))).collect();
    let next_idx = AtomicUsize::new(0);
    let window = ExportWindow::new(workers * 2);
    let (tx, rx) =
        std::sync::mpsc::sync_channel::<(usize, Result<PreparedExport, String>)>(workers * 2);

    std::thread::scope(|scope| {
        let _release = StopOnDrop(&window);
        for _ in 0..workers {
            let tx = tx.clone();
            let next_idx = &next_idx;
            let window = &window;
            let precheck = &precheck;
            scope.spawn(move || {
                loop {
                    let i = next_idx.fetch_add(1, Ordering::Relaxed);
                    if i >= sources.len() || !window.wait_for(i) {
                        break;
                    }
                    let outcome = match &precheck[i] {
                        // A decoder that panics must still answer for its
                        // image, or every later one would wait for it.
                        Ok(()) => std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            prepare_export_bytes(&sources[i], options)
                        }))
                        .unwrap_or_else(|_| Err("This image could not be decoded".into())),
                        Err(e) => Err(e.clone()),
                    };
                    if tx.send((i, outcome)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);

        let mut ready: BTreeMap<usize, Result<PreparedExport, String>> = BTreeMap::new();
        let mut expected = 0usize;
        while expected < sources.len() {
            if canceled() {
                report.canceled = true;
                break;
            }
            if let Some(outcome) = ready.remove(&expected) {
                let source = &sources[expected];
                match outcome {
                    Ok(prepared) => {
                        match publish_prepared(source, options, prepared, canceled, &|| {
                            check(Some(source))
                        }) {
                            Ok(Some(output)) => {
                                report.written.push(output);
                                report.written_from.push(source.clone());
                            }
                            Ok(None) => {
                                report.canceled = true;
                                break;
                            }
                            Err(error) => report.failed.push((source.clone(), error)),
                        }
                    }
                    Err(error) => report.failed.push((source.clone(), error)),
                }
                expected += 1;
                window.published(expected);
                progress(expected, sources.len());
                continue;
            }
            match rx.recv() {
                Ok((idx, outcome)) => {
                    ready.insert(idx, outcome);
                }
                Err(_) => break,
            }
        }
        window.stop();
        // Drain receiver while workers wind down so no sender blocks.
        while rx.try_recv().is_ok() {}
    });
}

/// One image; `Ok(None)` when cancelled before its output was kept.
fn export_one(
    source: &Path,
    options: &ExportOptions,
    canceled: &dyn Fn() -> bool,
    check: &dyn Fn() -> Result<(), String>,
) -> Result<Option<PathBuf>, String> {
    check()?;
    let prepared = prepare_export_bytes(source, options)?;
    publish_prepared(source, options, prepared, canceled, check)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_window_holds_back_sources_until_earlier_ones_are_published() {
        let window = ExportWindow::new(2);
        assert!(window.wait_for(0) && window.wait_for(1));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let _release = StopOnDrop(&window);
            for index in [2, 9] {
                let (tx, window) = (tx.clone(), &window);
                scope.spawn(move || tx.send((index, window.wait_for(index))).unwrap());
            }
            let short = std::time::Duration::from_millis(50);
            assert!(rx.recv_timeout(short).is_err(), "nothing is published yet");
            window.published(1);
            let wait = std::time::Duration::from_secs(10);
            assert_eq!(rx.recv_timeout(wait), Ok((2, true)));
            assert!(rx.recv_timeout(short).is_err(), "9 is still too far ahead");
            window.stop();
            assert_eq!(rx.recv_timeout(wait), Ok((9, false)));
        });
    }

    #[test]
    fn png_crop_and_export_preserve_sixteen_bit_gradient_alpha_and_icc() {
        use image::{ImageDecoder, ImageEncoder};
        let dir = temp_dir("png-depth-profile");
        let source = dir.join("gradient.png");
        let pixels = image::RgbaImage::from_fn(96, 54, |x, y| {
            image::Rgba([x as u8, y as u8, (x + y) as u8, 255])
        });
        let pixels = image::DynamicImage::ImageRgba8(pixels).to_rgba16();
        let pixels = image::ImageBuffer::from_fn(96, 54, |x, y| {
            let mut p = *pixels.get_pixel(x, y);
            p.0[0] += (x % 255) as u16;
            p.0[3] = (x * 500 + y * 100) as u16;
            p
        });
        let icc = include_bytes!("../../tests/assets/srgb.icc").to_vec();
        let mut encoder =
            image::codecs::png::PngEncoder::new(std::fs::File::create(&source).unwrap());
        encoder.set_icc_profile(icc.clone()).unwrap();
        image::DynamicImage::ImageRgba16(pixels.clone())
            .write_with_encoder(encoder)
            .unwrap();
        let before = std::fs::read(&source).unwrap();
        let out = dir.join("out");
        let mut opts = options(&out);
        opts.format = OutputFormat::default();
        opts.lossless = false; // A legacy lossy WebP setting must not affect PNG.
        let report = export_images(std::slice::from_ref(&source), &opts, &|| false, &|_, _| {});
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(report.written, vec![out.join("gradient.png")]);
        let rect = super::super::CropRect {
            x: 7,
            y: 5,
            width: 64,
            height: 36,
        };
        let crop = super::super::tests::crop_copy(&super::super::tests::CropConfig {
            source: source.clone(),
            destination_dir: out.clone(),
            rectangle: rect,
            format: OutputFormat::Png,
        })
        .unwrap()
        .output;
        for (path, expected) in [
            (&report.written[0], pixels.clone()),
            (
                &crop,
                image::imageops::crop_imm(&pixels, 7, 5, 64, 36).to_image(),
            ),
        ] {
            let actual = image::open(path).unwrap();
            assert_eq!(actual.color(), image::ColorType::Rgba16);
            assert_eq!(actual.to_rgba16(), expected);
            let mut decoder = image::ImageReader::open(path)
                .unwrap()
                .into_decoder()
                .unwrap();
            assert_eq!(decoder.icc_profile().unwrap(), Some(icc.clone()));
            assert_eq!(
                decoder.orientation().unwrap(),
                image::metadata::Orientation::NoTransforms
            );
        }
        assert_eq!(std::fs::read(&source).unwrap(), before);
        // Keep this fixture only when explicitly requested for an independent decoder check.
        if let Some(destination) = std::env::var_os("SHARPR_OUTPUT_ORACLE") {
            std::fs::create_dir_all(&destination).unwrap();
            std::fs::copy(&source, Path::new(&destination).join("source.png")).unwrap();
            std::fs::copy(&crop, Path::new(&destination).join("crop.png")).unwrap();
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn formats_handle_mixed_sources_names_failures_and_original_bytes() {
        let dir = temp_dir("format-matrix");
        let sources: Vec<_> = ["png", "jpg", "webp", "tiff", "bmp"]
            .iter()
            .map(|ext| {
                let path = dir.join(format!("source.{ext}"));
                pattern(64, 40).save(&path).unwrap();
                path
            })
            .collect();
        let before: Vec<_> = sources.iter().map(|p| std::fs::read(p).unwrap()).collect();
        for format in [
            OutputFormat::Png,
            OutputFormat::Webp,
            OutputFormat::Original,
        ] {
            let out = dir.join(format.key());
            let mut opts = options(&out);
            opts.format = format;
            let report = export_images(&sources, &opts, &|| false, &|_, _| {});
            assert!(report.failed.is_empty(), "{:?}", report.failed);
            assert_eq!(report.written.len(), sources.len());
            for (src, output) in sources.iter().zip(&report.written) {
                let extension = if format == OutputFormat::Original {
                    src.extension().unwrap().to_str().unwrap()
                } else {
                    format.key()
                };
                assert_eq!(output.extension().unwrap(), extension);
                if extension != "jpg" {
                    assert_eq!(
                        image::open(output).unwrap().to_rgba8(),
                        image::open(src).unwrap().to_rgba8()
                    );
                }
                let crop = super::super::tests::crop_copy(&super::super::tests::CropConfig {
                    source: src.clone(),
                    destination_dir: out.clone(),
                    format,
                    rectangle: super::super::CropRect {
                        x: 4,
                        y: 3,
                        width: 32,
                        height: 18,
                    },
                })
                .unwrap()
                .output;
                assert_eq!(crop.extension().unwrap(), extension);
                assert_eq!(image::image_dimensions(crop).unwrap(), (32, 18));
            }
            let repeated = export_images(&sources, &opts, &|| false, &|_, _| {});
            assert!(repeated.written.iter().all(|p| !report.written.contains(p)));
        }
        for (source, before) in sources.iter().zip(before) {
            assert_eq!(std::fs::read(source).unwrap(), before);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn png_has_no_webp_limit_and_float_png_fails_without_partial_outputs() {
        let dir = temp_dir("png-limits");
        let wide = dir.join("wide.png");
        pattern(WEBP_MAX_DIMENSION + 1, 1).save(&wide).unwrap();
        let out = dir.join("out");
        let mut opts = options(&out);
        opts.format = OutputFormat::Png;
        let report = export_images(std::slice::from_ref(&wide), &opts, &|| false, &|_, _| {});
        assert_eq!(report.written.len(), 1);
        opts.format = OutputFormat::Webp;
        assert_eq!(
            export_images(&[wide], &opts, &|| false, &|_, _| {})
                .failed
                .len(),
            1
        );
        let source = dir.join("float.tiff");
        image::DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(
            32,
            18,
            image::Rgb([0.123, 1.4, 0.8]),
        ))
        .save(&source)
        .unwrap();
        let before = std::fs::read(&source).unwrap();
        opts.format = OutputFormat::Png;
        let report = export_images(std::slice::from_ref(&source), &opts, &|| false, &|_, _| {});
        assert!(report.written.is_empty());
        assert!(report.failed[0].1.contains("floating-point/HDR"));
        assert_eq!(
            std::fs::read_dir(&out).unwrap().count(),
            1,
            "only earlier wide PNG remains"
        );
        assert_eq!(std::fs::read(source).unwrap(), before);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn every_format_cleans_cancelled_partials_and_original_batches_keep_successes() {
        let dir = temp_dir("format-cancel");
        let source = dir.join("image.png");
        pattern(32, 18).save(&source).unwrap();
        for format in [
            OutputFormat::Png,
            OutputFormat::Webp,
            OutputFormat::Original,
        ] {
            let out = dir.join(format.key());
            let mut opts = options(&out);
            opts.format = format;
            // Allow the loop's initial check, cancel after encoding/writing.
            let checks = std::cell::Cell::new(0);
            let report = export_images(
                std::slice::from_ref(&source),
                &opts,
                &|| {
                    checks.set(checks.get() + 1);
                    checks.get() > 1
                },
                &|_, _| {},
            );
            assert!(report.canceled);
            assert!(report.written.is_empty());
            assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0);
        }
        let unsupported = dir.join("unsupported.ppm");
        std::fs::write(&unsupported, b"P6\n1 1\n255\n\x00\x00\x00").unwrap();
        let mut opts = options(&dir.join("mixed"));
        opts.format = OutputFormat::Original;
        let report = export_images(&[unsupported.clone(), source], &opts, &|| false, &|_, _| {});
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].0, unsupported);
        assert_eq!(report.written.len(), 1);
        assert_eq!(std::fs::read_dir(&opts.destination).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "sharpr-batch-{}-{}-{name}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn pattern(width: u32, height: u32) -> image::RgbImage {
        image::RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([(x % 251) as u8, (y % 241) as u8, ((x + y) % 239) as u8])
        })
    }

    fn options(destination: &Path) -> ExportOptions {
        ExportOptions {
            format: OutputFormat::Webp,
            destination: destination.to_path_buf(),
            lossless: true,
            quality: 90,
            fit: None,
        }
    }

    #[test]
    fn a_relative_export_folder_is_refused_and_nothing_is_written() {
        let dir = temp_dir("relative");
        let source = dir.join("photo.png");
        pattern(16, 9).save(&source).unwrap();
        let relative = Path::new("sharpr-relative-export-test");
        let report = export_images(
            std::slice::from_ref(&source),
            &options(relative),
            &|| false,
            &|_, _| {},
        );
        assert!(report.written.is_empty());
        assert_eq!(report.failed.len(), 1);
        assert!(report.failed[0].1.contains("not a full folder path"));
        assert!(!relative.exists());
    }

    #[test]
    fn fitting_only_shrinks_and_keeps_the_aspect_ratio() {
        assert_eq!(fit_within((7680, 4320), (3840, 2160)), (3840, 2160));
        assert_eq!(fit_within((4000, 2000), (3840, 2160)), (3840, 1920));
        assert_eq!(fit_within((3000, 6000), (3840, 2160)), (1080, 2160));
        assert_eq!(fit_within((1920, 1080), (3840, 2160)), (1920, 1080));
    }

    #[test]
    fn lossless_export_keeps_every_pixel_and_never_touches_the_original() {
        let dir = temp_dir("lossless");
        let source = dir.join("photo.png");
        pattern(64, 40).save(&source).unwrap();
        let before = std::fs::read(&source).unwrap();
        let out = dir.join("out");
        let report = export_images(
            std::slice::from_ref(&source),
            &options(&out),
            &|| false,
            &|_, _| {},
        );
        assert_eq!(report.written, vec![out.join("photo.webp")]);
        let exported = image::open(&report.written[0]).unwrap().to_rgb8();
        assert_eq!(exported, pattern(64, 40), "lossless");
        assert_eq!(
            std::fs::read(&source).unwrap(),
            before,
            "original untouched"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn exports_fit_get_unique_names_and_report_failures() {
        let dir = temp_dir("names");
        let big = dir.join("big.png");
        pattern(400, 200).save(&big).unwrap();
        let broken = dir.join("broken.png");
        std::fs::write(&broken, b"not an image").unwrap();
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("big.webp"), b"someone else's file").unwrap();
        let mut opts = options(&out);
        opts.fit = Some((100, 100));
        opts.lossless = false;
        let report = export_images(&[big.clone(), broken.clone()], &opts, &|| false, &|_, _| {});
        assert_eq!(
            report.written,
            vec![out.join("big-1.webp")],
            "never overwrites"
        );
        assert_eq!(
            std::fs::read(out.join("big.webp")).unwrap(),
            b"someone else's file"
        );
        let exported = image::open(out.join("big-1.webp")).unwrap();
        assert_eq!((exported.width(), exported.height()), (100, 50));
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].0, broken);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cancelling_keeps_finished_images_and_leaves_no_partial_files() {
        let dir = temp_dir("cancel");
        let sources: Vec<PathBuf> = (0..3)
            .map(|i| {
                let path = dir.join(format!("{i}.png"));
                pattern(32, 32).save(&path).unwrap();
                path
            })
            .collect();
        let out = dir.join("out");
        let done = std::cell::Cell::new(0);
        let report = export_images(
            &sources,
            &options(&out),
            &|| done.get() >= 1,
            &|finished, _| done.set(finished),
        );
        assert!(report.canceled);
        assert_eq!(report.written, vec![out.join("0.webp")]);
        let names: Vec<String> = std::fs::read_dir(&out)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            vec!["0.webp".to_string()],
            "no partial or empty files"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
