use std::path::{Path, PathBuf};

use gio::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FolderMode {
    #[default]
    TopLevel,
    DrillDown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryConfig {
    pub id: String,
    pub name: String,
    pub root: PathBuf,
    #[serde(default)]
    pub folder_mode: FolderMode,
    #[serde(default)]
    pub last_folder: Option<PathBuf>,
    #[serde(default)]
    pub ignored_folders: Vec<PathBuf>,
    /// Roots added after the first (D41). Left out of the stored record while
    /// empty, so a one-root library is saved as before and older builds still
    /// read `root`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_roots: Vec<PathBuf>,
}

impl LibraryConfig {
    fn new(name: String, root: PathBuf, folder_mode: FolderMode) -> Self {
        Self {
            id: new_library_id(),
            name,
            root,
            folder_mode,
            last_folder: None,
            ignored_folders: Vec::new(),
            extra_roots: Vec::new(),
        }
    }

    /// Every root of the library, the first one first. This is the one list
    /// of roots: walks, filters and (later) file watching all take it.
    pub fn roots(&self) -> Vec<PathBuf> {
        std::iter::once(self.root.clone())
            .chain(self.extra_roots.iter().cloned())
            .collect()
    }

    /// Whether `path` is one of the roots or lies below one.
    pub fn contains(&self, path: &Path) -> bool {
        path.starts_with(&self.root) || self.extra_roots.iter().any(|root| path.starts_with(root))
    }
}

pub const SIDEBAR_WIDTH_MIN: i32 = 180;
pub const SIDEBAR_WIDTH_MAX: i32 = 420;
pub const SIDEBAR_WIDTH_DEFAULT: i32 = 230;

/// Application settings persisted via `gio::Settings`.
#[derive(Clone)]
pub struct AppSettings {
    /// Last folder the user had open.
    pub last_folder: Option<PathBuf>,
    /// Whether the metadata overlay is visible by default.
    pub metadata_visible: bool,
    /// Whether visual-search indexing may use the graphics card.
    pub visual_search_gpu: bool,
    /// Restored main window width in logical pixels.
    pub window_width: i32,
    /// Restored main window height in logical pixels.
    pub window_height: i32,
    /// Restored left Library sidebar width in logical pixels.
    pub sidebar_width: i32,
    /// Legacy single-library root kept for migration compatibility.
    pub library_root: Option<PathBuf>,
    /// Persisted library definitions.
    pub libraries: Vec<LibraryConfig>,
    /// Active library id.
    pub active_library_id: Option<String>,
    /// Optional custom folder for resized copies.
    pub resize_output_dir: Option<PathBuf>,
    /// Remembered export choices; legacy WebP keys stay compatible (D47).
    pub webp_export: WebpExportSettings,
    /// Maximum thumbnail entries to retain in memory.
    pub thumbnail_cache_max: i32,
    settings: gio::Settings,
}

fn settings_for_app() -> gio::Settings {
    if gio::SettingsSchemaSource::default()
        .as_ref()
        .and_then(|source| source.lookup("io.github.hebbihebb.Sharpr", true))
        .is_some()
    {
        return gio::Settings::new("io.github.hebbihebb.Sharpr");
    }

    let data_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data");
    if let Ok(source) = gio::SettingsSchemaSource::from_directory(
        &data_dir,
        gio::SettingsSchemaSource::default().as_ref(),
        false,
    ) {
        if let Some(schema) = source.lookup("io.github.hebbihebb.Sharpr", true) {
            return gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None::<&str>);
        }
    }

    gio::Settings::new("io.github.hebbihebb.Sharpr")
}

impl std::fmt::Debug for AppSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppSettings")
            .field("last_folder", &self.last_folder)
            .field("metadata_visible", &self.metadata_visible)
            .field("visual_search_gpu", &self.visual_search_gpu)
            .field("window_width", &self.window_width)
            .field("window_height", &self.window_height)
            .field("sidebar_width", &self.sidebar_width)
            .field("library_root", &self.library_root)
            .field("libraries", &self.libraries)
            .field("active_library_id", &self.active_library_id)
            .field("resize_output_dir", &self.resize_output_dir)
            .field("thumbnail_cache_max", &self.thumbnail_cache_max)
            .finish()
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        let root = default_library_root();
        let name = default_library_name(&root);
        let library = LibraryConfig::new(name, root, FolderMode::TopLevel);
        Self {
            last_folder: None,
            metadata_visible: true,
            visual_search_gpu: true,
            window_width: 1400,
            window_height: 900,
            sidebar_width: SIDEBAR_WIDTH_DEFAULT,
            library_root: None,
            active_library_id: Some(library.id.clone()),
            libraries: vec![library],
            resize_output_dir: None,
            webp_export: WebpExportSettings::default(),
            thumbnail_cache_max: 500,
            settings: settings_for_app(),
        }
    }
}

impl AppSettings {
    pub fn last_bucket(&self) -> Option<i64> {
        let (library, bucket): (String, i64) =
            serde_json::from_str(self.settings.string("last-bucket").as_str()).ok()?;
        (self.active_library_id.as_deref() == Some(library.as_str())).then_some(bucket)
    }

    pub fn remember_bucket(&self, id: i64) {
        if let Some(library) = self.active_library_id.as_ref() {
            if let Ok(value) = serde_json::to_string(&(library, id)) {
                let _ = self.settings.set_string("last-bucket", &value);
            }
        }
    }

    pub fn load() -> Self {
        Self::load_from_settings(settings_for_app())
    }

    fn load_from_settings(settings: gio::Settings) -> Self {
        let last_folder = string_path(&settings, "last-folder");
        let library_root = string_path(&settings, "library-root");
        let mut libraries = parse_libraries_json(settings.string("libraries-json").as_str());
        if libraries.is_empty() {
            libraries = migrate_legacy_library(library_root.clone(), last_folder.clone());
        }
        sanitize_libraries(&mut libraries);
        let active_library_id =
            resolve_active_library_id(settings.string("active-library-id").as_str(), &libraries);
        let active_last_folder = active_library_id
            .as_ref()
            .and_then(|id| library_by_id(&libraries, id))
            .and_then(|library| {
                library
                    .last_folder
                    .as_ref()
                    .or(last_folder.as_ref())
                    .filter(|folder| library.contains(folder))
                    .cloned()
            });

        Self {
            last_folder: active_last_folder,
            metadata_visible: settings.boolean("metadata-visible"),
            visual_search_gpu: settings.boolean("visual-search-gpu"),
            window_width: settings.int("window-width").clamp(400, 7680),
            window_height: settings.int("window-height").clamp(300, 4320),
            sidebar_width: settings
                .int("sidebar-width")
                .clamp(SIDEBAR_WIDTH_MIN, SIDEBAR_WIDTH_MAX),
            library_root,
            libraries,
            active_library_id,
            resize_output_dir: string_path(&settings, "resize-output-dir"),
            webp_export: WebpExportSettings {
                dir: string_path(&settings, "webp-export-dir"),
                format: crate::export::OutputFormat::from_key(
                    &settings.string("export-output-format"),
                ),
                lossless: settings.boolean("webp-export-lossless"),
                quality: settings.int("webp-export-quality").clamp(1, 100) as u8,
                fit: settings.boolean("webp-export-fit"),
                fit_width: settings.int("webp-export-fit-width").clamp(16, 100_000) as u32,
                fit_height: settings.int("webp-export-fit-height").clamp(16, 100_000) as u32,
            },
            thumbnail_cache_max: settings.int("thumbnail-cache-max").clamp(100, 2000),
            settings,
        }
    }

    pub fn save(&self) {
        let path_string = |path: Option<&PathBuf>| {
            path.map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let _ = self
            .settings
            .set_string("last-folder", &path_string(self.last_folder.as_ref()));
        let _ = self
            .settings
            .set_boolean("metadata-visible", self.metadata_visible);
        let _ = self
            .settings
            .set_int("window-width", self.window_width.clamp(400, 7680));
        let _ = self
            .settings
            .set_int("window-height", self.window_height.clamp(300, 4320));
        let _ = self.settings.set_int(
            "sidebar-width",
            self.sidebar_width
                .clamp(SIDEBAR_WIDTH_MIN, SIDEBAR_WIDTH_MAX),
        );
        let _ = self
            .settings
            .set_string("library-root", &path_string(self.library_root.as_ref()));
        let _ = self
            .settings
            .set_string("libraries-json", &libraries_json(&self.libraries));
        let _ = self.settings.set_string(
            "active-library-id",
            self.active_library_id.as_deref().unwrap_or_default(),
        );
        let _ = self.settings.set_string(
            "resize-output-dir",
            &path_string(self.resize_output_dir.as_ref()),
        );
        let _ = self.settings.set_int(
            "thumbnail-cache-max",
            self.thumbnail_cache_max.clamp(100, 2000),
        );
    }

    pub fn set_sidebar_width(&mut self, width: i32) {
        let clamped = width.clamp(SIDEBAR_WIDTH_MIN, SIDEBAR_WIDTH_MAX);
        self.sidebar_width = clamped;
        let _ = self.settings.set_int("sidebar-width", clamped);
    }

    pub fn active_library(&self) -> Option<&LibraryConfig> {
        self.active_library_id
            .as_deref()
            .and_then(|id| library_by_id(&self.libraries, id))
            .or_else(|| self.libraries.first())
    }

    pub fn active_library_mut(&mut self) -> Option<&mut LibraryConfig> {
        let id = self.active_library_id.clone()?;
        self.libraries.iter_mut().find(|library| library.id == id)
    }

    pub fn add_library(
        &mut self,
        name: &str,
        root: PathBuf,
        folder_mode: FolderMode,
    ) -> Result<String, String> {
        validate_library_fields(name, &root)?;
        validate_no_root_overlap(&self.libraries, &root, None)?;
        let library = LibraryConfig::new(name.trim().to_string(), root.clone(), folder_mode);
        let id = library.id.clone();
        self.library_root.get_or_insert(root);
        self.active_library_id = Some(id.clone());
        self.last_folder = None;
        self.libraries.push(library);
        self.save();
        Ok(id)
    }

    /// Changes the root of the one active library without replacing its
    /// identity, inactive configurations, legacy folder mode or exclusions.
    /// Directory existence is checked on the caller's worker thread.
    pub fn set_single_library_root(&mut self, root: PathBuf) -> Result<(), String> {
        if !root.is_absolute()
            || root
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err("Choose an absolute library folder".into());
        }
        let library = self.active_library_mut().ok_or("Library not found")?;
        if let Some(other) = library
            .extra_roots
            .iter()
            .find(|other| roots_overlap(other, &root))
        {
            return Err(overlap_message(other));
        }
        library.root = root.clone();
        if library
            .last_folder
            .as_ref()
            .is_none_or(|path| !library.contains(path))
        {
            library.last_folder = Some(root);
        }
        self.last_folder = library.last_folder.clone();
        self.save();
        Ok(())
    }

    /// The active library's roots, or none when there is no library.
    pub fn library_roots(&self) -> Vec<PathBuf> {
        self.active_library()
            .map(LibraryConfig::roots)
            .unwrap_or_default()
    }

    /// Adds another root to the active library (D41). It may not be, contain
    /// or lie inside one of the library's roots; stored inactive library
    /// configurations do not count. Directory existence is checked on the
    /// caller's worker thread.
    pub fn add_library_root(&mut self, root: PathBuf) -> Result<(), String> {
        if !root.is_absolute()
            || root
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err("Choose an absolute library folder".into());
        }
        let library = self.active_library_mut().ok_or("Library not found")?;
        if let Some(other) = library
            .roots()
            .iter()
            .find(|other| roots_overlap(other, &root))
        {
            return Err(overlap_message(other));
        }
        library.extra_roots.push(root);
        self.save();
        Ok(())
    }

    /// Forgets one root of the active library. Nothing on disk or in the
    /// databases changes; the last root cannot be removed. Removing the first
    /// root makes the next one first.
    pub fn remove_library_root(&mut self, root: &Path) -> Result<(), String> {
        let library = self.active_library_mut().ok_or("Library not found")?;
        if library.extra_roots.is_empty() {
            return Err("A library needs at least one root".into());
        }
        if library.root == root {
            library.root = library.extra_roots.remove(0);
        } else if let Some(index) = library.extra_roots.iter().position(|r| r == root) {
            library.extra_roots.remove(index);
        } else {
            return Err("That folder is not a library root".into());
        }
        if library
            .last_folder
            .as_ref()
            .is_none_or(|path| !library.contains(path))
        {
            library.last_folder = Some(library.root.clone());
        }
        self.last_folder = library.last_folder.clone();
        self.save();
        Ok(())
    }

    pub fn set_active_library_last_folder(&mut self, folder: Option<PathBuf>) {
        self.set_active_library_last_folder_deferred(folder);
        self.save();
    }

    /// Updates `last_folder` in memory without an immediate synchronous
    /// `GSettings` write/fsync; callers debounce persistence and flush on close.
    pub fn set_active_library_last_folder_deferred(&mut self, folder: Option<PathBuf>) {
        if let Some(library) = self.active_library_mut() {
            library.last_folder = folder.clone();
        }
        self.last_folder = folder;
    }

    pub fn set_active_library_ignored_folders(&mut self, ignored_folders: Vec<PathBuf>) {
        if let Some(library) = self.active_library_mut() {
            library.ignored_folders = ignored_folders;
        }
        self.save();
    }

    pub fn set_metadata_visible(&mut self, visible: bool) {
        self.metadata_visible = visible;
        let _ = self.settings.set_boolean("metadata-visible", visible);
    }

    pub fn set_visual_search_gpu(&mut self, enabled: bool) {
        self.visual_search_gpu = enabled;
        let _ = self.settings.set_boolean("visual-search-gpu", enabled);
    }

    /// The Edit Bench's folder: the chosen one, or `Pictures/Sharpr Edits`
    /// (D66; before it, the default was `Pictures/Work`).
    pub fn workbench_root(&self) -> PathBuf {
        string_path(&self.settings, "workbench-root")
            .unwrap_or_else(|| pictures_dir().join(DEFAULT_EDIT_FOLDER))
    }

    /// The default Work folder from before D66, when the user never chose a
    /// folder and it exists: its workspaces and Edit Bench keep working
    /// where they are. Nothing in it is moved.
    pub fn legacy_work_root(&self) -> Option<PathBuf> {
        if string_path(&self.settings, "workbench-root").is_some() {
            return None;
        }
        let old = pictures_dir().join("Work");
        old.is_dir().then_some(old)
    }

    pub(crate) fn connect_workbench_root_changed(&self, changed: impl Fn() + 'static) {
        self.settings
            .connect_changed(Some("workbench-root"), move |_, _| changed());
    }

    pub fn set_workbench_root(&self, root: &Path) -> Result<(), String> {
        let root = root
            .to_str()
            .ok_or("Use a folder with a valid UTF-8 name")?;
        self.settings
            .set_string("workbench-root", root)
            .map_err(|error| error.to_string())
    }

    pub fn workbench_bridge_enabled(&self) -> bool {
        self.settings.boolean("workbench-bridge-enabled")
    }

    pub fn set_workbench_bridge_enabled(&self, enabled: bool) {
        let _ = self
            .settings
            .set_boolean("workbench-bridge-enabled", enabled);
    }

    pub fn workbench_bridge_url(&self) -> String {
        self.settings.string("workbench-bridge-url").to_string()
    }

    pub fn set_workbench_bridge_url(&self, url: &str) {
        let _ = self.settings.set_string("workbench-bridge-url", url.trim());
    }

    pub fn set_library_root(&mut self, path: Option<PathBuf>) {
        self.library_root = path;
        let value = self
            .library_root
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        let _ = self.settings.set_string("library-root", &value);
    }

    pub fn set_thumbnail_cache_max(&mut self, value: i32) {
        self.thumbnail_cache_max = value.clamp(100, 2000);
        let _ = self
            .settings
            .set_int("thumbnail-cache-max", self.thumbnail_cache_max);
    }

    /// Where phone copies go: the folder last chosen for one, or
    /// `~/Pictures/Wallpapers for Phone`.
    pub fn phone_copy_dir(&self) -> PathBuf {
        string_path(&self.settings, "phone-copy-dir")
            .unwrap_or_else(|| pictures_dir().join("Wallpapers for Phone"))
    }

    pub fn set_phone_copy_dir(&self, dir: &Path) {
        let _ = self
            .settings
            .set_string("phone-copy-dir", &dir.to_string_lossy());
    }

    /// Whether the originals parked on the Edit Bench before Edit mode have
    /// been brought home; what is put there since is there on purpose.
    pub fn parked_originals_settled(&self) -> bool {
        self.settings.boolean("parked-originals-settled")
    }

    pub fn set_parked_originals_settled(&self) {
        let _ = self.settings.set_boolean("parked-originals-settled", true);
    }

    /// `~/Pictures/Sharpr Originals`: in plain sight, so the originals can be
    /// found and backed up without Sharpr.
    pub fn originals_dir() -> PathBuf {
        pictures_dir().join(crate::edit::vault::FOLDER)
    }

    pub fn crop_output_format(&self) -> crate::export::OutputFormat {
        crate::export::OutputFormat::from_key(&self.settings.string("crop-output-format"))
    }

    pub fn set_crop_output_format(&self, format: crate::export::OutputFormat) {
        let _ = self.settings.set_string("crop-output-format", format.key());
    }

    pub fn set_webp_export(&mut self, export: WebpExportSettings) {
        let _ = self
            .settings
            .set_string("export-output-format", export.format.key());
        let dir = export
            .dir
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        let _ = self.settings.set_string("webp-export-dir", &dir);
        let _ = self
            .settings
            .set_boolean("webp-export-lossless", export.lossless);
        let _ = self
            .settings
            .set_int("webp-export-quality", i32::from(export.quality));
        let _ = self.settings.set_boolean("webp-export-fit", export.fit);
        let _ = self
            .settings
            .set_int("webp-export-fit-width", export.fit_width as i32);
        let _ = self
            .settings
            .set_int("webp-export-fit-height", export.fit_height as i32);
        self.webp_export = export;
    }

    pub fn set_resize_output_dir(&mut self, path: Option<PathBuf>) {
        self.resize_output_dir = path;
        let value = self
            .resize_output_dir
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        let _ = self.settings.set_string("resize-output-dir", &value);
    }
}

fn library_by_id<'a>(libraries: &'a [LibraryConfig], id: &str) -> Option<&'a LibraryConfig> {
    libraries.iter().find(|library| library.id == id)
}

/// Export choices; the legacy name and storage keys are retained (D47).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebpExportSettings {
    /// `None` means the Wallpapers folder.
    pub dir: Option<PathBuf>,
    pub format: crate::export::OutputFormat,
    pub lossless: bool,
    pub quality: u8,
    pub fit: bool,
    pub fit_width: u32,
    pub fit_height: u32,
}

impl Default for WebpExportSettings {
    fn default() -> Self {
        Self {
            dir: None,
            format: crate::export::OutputFormat::Png,
            lossless: true,
            quality: 90,
            fit: false,
            fit_width: 3840,
            fit_height: 2160,
        }
    }
}

/// The name of the Edit Bench's default folder in Pictures (D66).
pub const DEFAULT_EDIT_FOLDER: &str = "Sharpr Edits";

/// The Pictures folder, always a full path.
fn pictures_dir() -> PathBuf {
    dirs::picture_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join("Pictures")))
        .unwrap_or_else(|| PathBuf::from("/tmp/Pictures"))
}

/// `~/Pictures/Wallpapers`, the default home of exports and crop copies.
pub fn wallpapers_dir() -> PathBuf {
    pictures_dir().join("Wallpapers")
}

fn string_path(settings: &gio::Settings, key: &str) -> Option<PathBuf> {
    // A relative path would resolve against wherever Sharpr was started.
    Some(PathBuf::from(settings.string(key).as_str())).filter(|path| path.is_absolute())
}

fn parse_libraries_json(raw: &str) -> Vec<LibraryConfig> {
    serde_json::from_str::<Vec<LibraryConfig>>(raw).unwrap_or_default()
}

fn libraries_json(libraries: &[LibraryConfig]) -> String {
    serde_json::to_string(libraries).unwrap_or_else(|_| "[]".to_string())
}

fn sanitize_libraries(libraries: &mut Vec<LibraryConfig>) {
    let mut out = Vec::new();
    for mut library in libraries.drain(..) {
        if library.id.trim().is_empty() {
            library.id = new_library_id();
        }
        library.name = library.name.trim().to_string();
        if library.name.is_empty() {
            library.name = default_library_name(&library.root);
        }
        // Old records and exclusions outside today's root remain stored.
        // Widening the root must recover them, even if it overlaps a retired
        // library configuration.
        out.push(library);
    }
    if out.is_empty() {
        let root = default_library_root();
        out.push(LibraryConfig::new(
            default_library_name(&root),
            root,
            FolderMode::TopLevel,
        ));
    }
    *libraries = out;
}

fn migrate_legacy_library(
    legacy_root: Option<PathBuf>,
    legacy_last_folder: Option<PathBuf>,
) -> Vec<LibraryConfig> {
    let root = legacy_root.unwrap_or_else(default_library_root);
    let mut library = LibraryConfig::new(
        default_library_name(&root),
        root.clone(),
        FolderMode::TopLevel,
    );
    library.last_folder = legacy_last_folder.filter(|path| path.starts_with(&root));
    vec![library]
}

fn default_library_root() -> PathBuf {
    dirs::picture_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn default_library_name(root: &Path) -> String {
    root.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Library".to_string())
}

fn resolve_active_library_id(raw: &str, libraries: &[LibraryConfig]) -> Option<String> {
    if libraries.is_empty() {
        return None;
    }
    if libraries.iter().any(|library| library.id == raw) {
        Some(raw.to_string())
    } else {
        Some(libraries[0].id.clone())
    }
}

fn new_library_id() -> String {
    let micros = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_micros())
        .unwrap_or(0);
    format!("library-{micros}")
}

fn validate_library_fields(name: &str, root: &Path) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("Library name is required".into());
    }
    if !root.is_dir() {
        return Err("Library root must be an existing folder".into());
    }
    Ok(())
}

fn validate_no_root_overlap(
    libraries: &[LibraryConfig],
    root: &Path,
    skip_id: Option<&str>,
) -> Result<(), String> {
    for library in libraries {
        if skip_id == Some(library.id.as_str()) {
            continue;
        }
        if roots_overlap(library.root.as_path(), root) {
            return Err(format!(
                "Library root overlaps with existing library “{}”",
                library.name
            ));
        }
    }
    Ok(())
}

fn overlap_message(root: &Path) -> String {
    format!("That folder overlaps the library root “{}”", root.display())
}

fn roots_overlap(a: &Path, b: &Path) -> bool {
    a == b || a.starts_with(b) || b.starts_with(a)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, OnceLock};

    #[test]
    fn png_defaults_preserve_legacy_export_options_and_explicit_choices() {
        use crate::export::OutputFormat;
        let backend = test_settings();
        backend
            .set_string("webp-export-dir", "/tmp/chosen-output")
            .unwrap();
        backend.set_boolean("webp-export-lossless", false).unwrap();
        backend.set_int("webp-export-quality", 83).unwrap();
        backend.set_boolean("webp-export-fit", true).unwrap();
        let mut settings = AppSettings::load_from_settings(backend.clone());
        assert_eq!(settings.webp_export.format, OutputFormat::Png);
        assert_eq!(settings.crop_output_format(), OutputFormat::Png);
        assert_eq!(
            settings.webp_export.dir,
            Some(PathBuf::from("/tmp/chosen-output"))
        );
        assert!(!settings.webp_export.lossless);
        assert_eq!(settings.webp_export.quality, 83);
        assert!(settings.webp_export.fit);
        let mut export = settings.webp_export.clone();
        export.format = OutputFormat::Original;
        settings.set_webp_export(export);
        settings.set_crop_output_format(OutputFormat::Webp);
        let reopened = AppSettings::load_from_settings(backend.clone());
        assert_eq!(reopened.webp_export.format, OutputFormat::Original);
        assert_eq!(reopened.crop_output_format(), OutputFormat::Webp);
        backend
            .set_string("export-output-format", "unknown-future-format")
            .unwrap();
        assert_eq!(
            AppSettings::load_from_settings(backend).webp_export.format,
            OutputFormat::Png
        );
    }

    fn settings_test_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    fn test_settings() -> gio::Settings {
        let _guard = settings_test_lock().lock().unwrap();
        let data_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data");
        let source = gio::SettingsSchemaSource::from_directory(
            &data_dir,
            gio::SettingsSchemaSource::default().as_ref(),
            false,
        )
        .expect("compiled test schema should be available");
        let schema = source
            .lookup("io.github.hebbihebb.Sharpr", true)
            .expect("Sharpr schema should be loadable for tests");
        let backend = gio::memory_settings_backend_new();
        gio::Settings::new_full(&schema, Some(&backend), None::<&str>)
    }

    #[test]
    fn save_clamps_and_normalizes_persisted_values() {
        let settings = test_settings();
        let library = LibraryConfig {
            id: "library-1".into(),
            name: "Primary".into(),
            root: PathBuf::from("/tmp/library"),
            folder_mode: FolderMode::DrillDown,
            last_folder: Some(PathBuf::from("/tmp/library/Art")),
            ignored_folders: vec![PathBuf::from("/tmp/library/Ignore")],
            extra_roots: Vec::new(),
        };
        let app = AppSettings {
            last_folder: Some(PathBuf::from("/tmp/library/Art")),
            metadata_visible: false,
            visual_search_gpu: true,
            window_width: 10,
            window_height: 50000,
            sidebar_width: 999,
            library_root: Some(PathBuf::from("/tmp/library")),
            libraries: vec![library],
            active_library_id: Some("library-1".into()),
            resize_output_dir: Some(PathBuf::from("/tmp/resized")),
            webp_export: WebpExportSettings::default(),
            thumbnail_cache_max: -5,
            settings: settings.clone(),
        };

        app.save();

        assert_eq!(settings.string("last-folder").as_str(), "/tmp/library/Art");
        assert!(!settings.boolean("metadata-visible"));
        assert_eq!(settings.int("window-width"), 400);
        assert_eq!(settings.int("window-height"), 4320);
        assert_eq!(settings.int("sidebar-width"), SIDEBAR_WIDTH_MAX);
        assert_eq!(settings.string("library-root").as_str(), "/tmp/library");
        assert_eq!(settings.string("active-library-id").as_str(), "library-1");
        assert!(settings.string("libraries-json").contains("\"Primary\""));
        assert_eq!(
            settings.string("resize-output-dir").as_str(),
            "/tmp/resized"
        );
        assert_eq!(settings.int("thumbnail-cache-max"), 100);
    }

    #[test]
    fn last_bucket_survives_reload_and_is_scoped_to_its_library() {
        let backend = test_settings();
        let mut settings = AppSettings::load_from_settings(backend.clone());
        assert_eq!(settings.last_bucket(), None);
        settings.remember_bucket(42);
        assert_eq!(settings.last_bucket(), Some(42));
        let original = settings.active_library_id.clone();
        settings.active_library_id = Some("another-library".into());
        assert_eq!(settings.last_bucket(), None);
        settings.active_library_id = original;
        settings.save();
        assert_eq!(
            AppSettings::load_from_settings(backend).last_bucket(),
            Some(42)
        );
    }

    #[test]
    fn add_library_rejects_overlapping_roots() {
        let settings = test_settings();
        let mut app = AppSettings::load_from_settings(settings);
        app.libraries = vec![LibraryConfig::new(
            "Primary".into(),
            PathBuf::from("/tmp/photos"),
            FolderMode::TopLevel,
        )];
        app.active_library_id = Some(app.libraries[0].id.clone());

        let result = app.add_library(
            "Nested",
            PathBuf::from("/tmp/photos/child"),
            FolderMode::TopLevel,
        );

        assert!(result.is_err());
    }
    #[test]
    fn narrowed_root_reload_preserves_exclusions_and_inactive_libraries() {
        let backend = test_settings();
        let mut app = AppSettings::load_from_settings(backend.clone());
        let mut active =
            LibraryConfig::new("Active".into(), "/tmp/root".into(), FolderMode::TopLevel);
        active.ignored_folders = vec!["/tmp/root/disabled".into()];
        let inactive = LibraryConfig::new(
            "Stored".into(),
            "/tmp/root/narrow/stored".into(),
            FolderMode::TopLevel,
        );
        app.active_library_id = Some(active.id.clone());
        // The active root can later overlap an old inactive config. Both
        // records, their identities and legacy options must survive reload.
        active.root = "/tmp/root/narrow".into();
        app.libraries = vec![active.clone(), inactive.clone()];
        app.save();
        let loaded = AppSettings::load_from_settings(backend);
        assert_eq!(loaded.libraries, vec![active, inactive]);
        assert_eq!(loaded.active_library_id, app.active_library_id);
    }

    fn one_root_app(backend: gio::Settings, root: &str) -> AppSettings {
        let mut app = AppSettings::load_from_settings(backend);
        let library = LibraryConfig::new("Pictures".into(), root.into(), FolderMode::TopLevel);
        app.active_library_id = Some(library.id.clone());
        app.libraries = vec![library];
        app
    }

    #[test]
    fn a_stored_one_root_library_loads_and_saves_unchanged() {
        // A record written before D41 has no extra roots and must read back
        // as one root, and saving it must not add the new field.
        let raw = r#"[{"id":"library-1","name":"Pictures","root":"/tmp/pics","folder_mode":"top_level","last_folder":"/tmp/pics/Art","ignored_folders":[]}]"#;
        let backend = test_settings();
        backend.set_string("libraries-json", raw).unwrap();
        backend
            .set_string("active-library-id", "library-1")
            .unwrap();
        let app = AppSettings::load_from_settings(backend.clone());
        assert_eq!(app.library_roots(), vec![PathBuf::from("/tmp/pics")]);
        assert_eq!(app.last_folder, Some(PathBuf::from("/tmp/pics/Art")));
        app.save();
        assert_eq!(backend.string("libraries-json").as_str(), raw);
    }

    #[test]
    fn added_roots_survive_reload_and_keep_the_library_identity() {
        let backend = test_settings();
        let mut app = one_root_app(backend.clone(), "/tmp/pics");
        let id = app.active_library_id.clone();
        app.add_library_root("/tmp/downloads".into()).unwrap();
        let loaded = AppSettings::load_from_settings(backend);
        assert_eq!(loaded.active_library_id, id);
        assert_eq!(loaded.libraries.len(), 1);
        assert_eq!(
            loaded.library_roots(),
            vec![PathBuf::from("/tmp/pics"), PathBuf::from("/tmp/downloads")]
        );
        let library = loaded.active_library().unwrap();
        assert!(library.contains(Path::new("/tmp/downloads/a/b.png")));
        assert!(library.contains(Path::new("/tmp/pics/c.png")));
        assert!(!library.contains(Path::new("/tmp/elsewhere/c.png")));
    }

    #[test]
    fn overlapping_roots_are_rejected_with_the_root_named() {
        let mut app = one_root_app(test_settings(), "/tmp/pics");
        app.add_library_root("/tmp/downloads".into()).unwrap();
        for root in ["/tmp/pics", "/tmp/pics/Art", "/tmp", "/tmp/downloads/x"] {
            let error = app.add_library_root(root.into()).unwrap_err();
            assert!(error.contains("overlaps"), "{root}: {error}");
        }
        assert!(app.add_library_root("relative".into()).is_err());
        // Changing the first root cannot swallow an added one either.
        assert!(app
            .set_single_library_root("/tmp".into())
            .unwrap_err()
            .contains("/tmp/downloads"));
        // A stored inactive library does not block a root.
        app.libraries.push(LibraryConfig::new(
            "Old".into(),
            "/tmp/old".into(),
            FolderMode::TopLevel,
        ));
        app.add_library_root("/tmp/old".into()).unwrap();
        assert_eq!(app.library_roots().len(), 3);
    }

    #[test]
    fn removing_a_root_only_forgets_it_and_never_the_last() {
        let mut app = one_root_app(test_settings(), "/tmp/pics");
        assert!(app.remove_library_root(Path::new("/tmp/pics")).is_err());
        app.add_library_root("/tmp/downloads".into()).unwrap();
        app.set_active_library_last_folder(Some("/tmp/downloads/sub".into()));
        app.remove_library_root(Path::new("/tmp/downloads"))
            .unwrap();
        assert_eq!(app.library_roots(), vec![PathBuf::from("/tmp/pics")]);
        // The last folder was under the forgotten root, so it falls back.
        assert_eq!(app.last_folder, Some(PathBuf::from("/tmp/pics")));
        // Removing the first root promotes the next one.
        app.add_library_root("/tmp/downloads".into()).unwrap();
        app.remove_library_root(Path::new("/tmp/pics")).unwrap();
        assert_eq!(app.library_roots(), vec![PathBuf::from("/tmp/downloads")]);
        assert!(app.remove_library_root(Path::new("/tmp/nowhere")).is_err());
    }
}
