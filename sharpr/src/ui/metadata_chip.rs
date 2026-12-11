use std::path::Path;

use gtk4::prelude::*;
use gtk4::subclass::prelude::*;

use crate::metadata::ImageMetadata;
use crate::quality::QualityScore;

// ---------------------------------------------------------------------------
// MetadataChip — the quiet bottom-right OSD chip (decision D18): resolution,
// format, a below-4K hint and the image's buckets. Everything else lives in
// the expanded Info card, opened by clicking the chip, Ctrl+I or right-click → Info.
// ---------------------------------------------------------------------------

/// Long × short edge of 4K, the user's wallpaper target.
const FOUR_K: (u32, u32) = (3840, 2160);

mod imp {
    use super::*;

    pub struct MetadataChip {
        pub card: gtk4::Box,
        pub metadata_label: gtk4::Label,
        pub below_4k_label: gtk4::Label,
        pub buckets_label: gtk4::Label,
        /// Linked Workbench readout (`↗ Work/<name> · N images`, D52, D58).
        pub work_link_button: gtk4::Button,
        pub work_link_label: gtk4::Label,
        /// Its key, shown while Info is open.
        pub work_link_key: gtk4::Label,
        pub linked_workbench_id: std::cell::Cell<Option<i64>>,
        pub details: gtk4::Box,
        pub pinned: std::cell::Cell<bool>,
        pub hover_token: std::cell::Cell<u64>,
        pub info_title: gtk4::Label,
        pub info_location: gtk4::Label,
        pub info_file: gtk4::Label,
        pub info_camera: gtk4::Label,
        /// Real detail (D48), in plain words.
        pub info_detail: gtk4::Label,
        /// Bars/borders content readout (D63), shown only when bordered.
        pub info_look: gtk4::Label,
        pub quality_row: gtk4::Box,
        pub quality_score_label: gtk4::Label,
        pub quality_class_label: gtk4::Label,
        pub quality_segments: [gtk4::Box; 5],
        pub popover_collections_label: gtk4::Label,
        pub popover_duplicates_label: gtk4::Label,
        pub duplicate_count: std::cell::Cell<usize>,
        /// "6 close images" (item 29): opens Show Similar at Close.
        pub close_button: gtk4::Button,
        pub enabled: std::cell::Cell<bool>,
        pub has_metadata: std::cell::Cell<bool>,
    }

    fn info_label(css: Option<&str>) -> gtk4::Label {
        let label = gtk4::Label::new(None);
        label.set_halign(gtk4::Align::Start);
        label.set_xalign(0.0);
        label.set_wrap(true);
        label.set_max_width_chars(44);
        if let Some(css) = css {
            label.add_css_class(css);
        }
        label
    }

    impl Default for MetadataChip {
        fn default() -> Self {
            let card = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
            card.add_css_class("osd");
            card.add_css_class("metadata-osd");
            card.set_valign(gtk4::Align::End);
            card.set_margin_top(12);
            card.set_margin_bottom(12);
            card.set_margin_start(12);
            card.set_margin_end(12);
            card.set_visible(false);
            // Hover already expands Info; a tooltip would cover the card.
            card.update_property(&[gtk4::accessible::Property::Label("Image info (Ctrl+I)")]);

            let metadata_label = gtk4::Label::new(None);
            metadata_label.set_halign(gtk4::Align::Start);
            metadata_label.set_xalign(0.0);
            metadata_label.add_css_class("metadata-osd-meta");
            metadata_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            metadata_label.set_max_width_chars(36);

            let below_4k_label = gtk4::Label::new(Some("Below 4K"));
            below_4k_label.add_css_class("metadata-osd-below");
            below_4k_label.set_visible(false);

            let first_line = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            first_line.append(&metadata_label);
            first_line.append(&below_4k_label);

            let buckets_label = gtk4::Label::new(None);
            buckets_label.set_halign(gtk4::Align::Start);
            buckets_label.set_xalign(0.0);
            buckets_label.add_css_class("caption");
            buckets_label.add_css_class("metadata-osd-buckets");
            buckets_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            buckets_label.set_max_width_chars(36);
            buckets_label.set_visible(false);

            let work_link_label = gtk4::Label::new(None);
            work_link_label.set_xalign(0.0);
            work_link_label.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
            // As wide as the resolution line, never wider.
            work_link_label.set_max_width_chars(32);
            let work_link_key = crate::ui::look::keycap(&crate::ui::keys::cap_of("work.open"));
            work_link_key.set_visible(false);
            let work_link_content = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
            work_link_content.append(&work_link_label);
            work_link_content.append(&work_link_key);
            let work_link_button = gtk4::Button::new();
            work_link_button.add_css_class("flat");
            work_link_button.add_css_class("sharpr-work-link");
            work_link_button.set_child(Some(&work_link_content));
            work_link_button.set_halign(gtk4::Align::Start);
            work_link_button.set_focus_on_click(false);
            work_link_button.set_visible(false);

            card.append(&first_line);
            card.append(&buckets_label);
            card.append(&work_link_button);

            // Details expand within this same card.
            let quality_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
            quality_row.set_halign(gtk4::Align::Start);
            let quality_score_label = gtk4::Label::new(Some("Res --"));
            quality_score_label.add_css_class("metadata-osd-quality-score");
            let separator = gtk4::Label::new(Some("·"));
            separator.add_css_class("dim-label");
            let quality_class_label = gtk4::Label::new(None);
            quality_class_label.add_css_class("metadata-osd-quality-class");
            let segment_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 3);
            segment_row.set_valign(gtk4::Align::Center);
            let quality_segments = std::array::from_fn(|_| {
                let segment = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
                segment.add_css_class("metadata-osd-segment");
                segment
            });
            for segment in &quality_segments {
                segment_row.append(segment);
            }
            quality_row.append(&quality_score_label);
            quality_row.append(&separator);
            quality_row.append(&quality_class_label);
            quality_row.append(&segment_row);
            quality_row.set_visible(false);

            let info_title = info_label(Some("heading"));
            let info_location = info_label(Some("dim-label"));
            info_location.add_css_class("caption");
            info_location.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
            let info_file = info_label(None);
            let info_detail = info_label(None);
            info_detail.set_visible(false);
            info_detail.set_tooltip_text(Some(
                "How much detail the image really holds, as a resolution. Looks upscaled: clearly less than its pixels. AI upscalers that invent fine detail aren't caught.",
            ));
            let info_look = info_label(Some("dim-label"));
            info_look.set_visible(false);
            let info_camera = info_label(Some("dim-label"));
            info_camera.set_visible(false);
            let popover_collections_label = info_label(None);
            popover_collections_label.set_text("In no buckets");
            let popover_duplicates_label = info_label(None);
            popover_duplicates_label.set_visible(false);
            let close_button = gtk4::Button::new();
            close_button.add_css_class("flat");
            close_button.set_halign(gtk4::Align::Start);
            close_button.set_tooltip_text(Some("Show them, from the whole library"));
            close_button.set_action_name(Some("win.show-close-images"));
            // The card collapses under it; a focused button would hand the
            // focus on to the sidebar's folder list, which opens a folder.
            close_button.set_focus_on_click(false);
            close_button.set_visible(false);

            let details = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
            details.set_margin_top(12);
            details.set_margin_bottom(12);
            details.set_margin_start(12);
            details.set_margin_end(12);
            for widget in [
                info_title.upcast_ref::<gtk4::Widget>(),
                info_location.upcast_ref(),
                info_file.upcast_ref(),
                info_detail.upcast_ref(),
                info_look.upcast_ref(),
                info_camera.upcast_ref(),
                quality_row.upcast_ref(),
                popover_collections_label.upcast_ref(),
                popover_duplicates_label.upcast_ref(),
                close_button.upcast_ref(),
            ] {
                details.append(widget);
            }

            details.set_margin_start(0);
            details.set_margin_end(0);
            details.set_margin_bottom(0);
            details.set_visible(false);
            details.add_css_class("metadata-details");
            card.append(&details);
            // The link's key shows while Info is open (D58).
            let key = work_link_key.clone();
            details.connect_visible_notify(move |details| key.set_visible(details.is_visible()));

            Self {
                card,
                metadata_label,
                below_4k_label,
                buckets_label,
                work_link_button,
                work_link_label,
                work_link_key,
                linked_workbench_id: std::cell::Cell::new(None),
                details,
                pinned: std::cell::Cell::new(false),
                hover_token: std::cell::Cell::new(0),
                info_title,
                info_location,
                info_file,
                info_detail,
                info_look,
                info_camera,
                quality_row,
                quality_score_label,
                quality_class_label,
                quality_segments,
                popover_collections_label,
                popover_duplicates_label,
                duplicate_count: std::cell::Cell::new(0),
                close_button,
                enabled: std::cell::Cell::new(true),
                has_metadata: std::cell::Cell::new(false),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MetadataChip {
        const NAME: &'static str = "SharprMetadataChip";
        type Type = super::MetadataChip;
        type ParentType = gtk4::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_layout_manager_type::<gtk4::BinLayout>();
        }
    }

    impl ObjectImpl for MetadataChip {
        fn dispose(&self) {
            self.card.unparent();
        }
    }

    impl WidgetImpl for MetadataChip {}
}

glib::wrapper! {
    pub struct MetadataChip(ObjectSubclass<imp::MetadataChip>)
        @extends gtk4::Widget,
                 @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

/// "1 image", "12 images".
fn images(count: usize) -> String {
    if count == 1 {
        "1 image".into()
    } else {
        format!("{count} images")
    }
}

/// The readout's Workbench line (D58): `↗ Work/<name> · N images`.
pub(super) fn work_link_text(name: &str, count: usize) -> String {
    format!("↗ Work/{name} · {}", images(count))
}

/// True when an image of `(w, h)` reaches 4K in either orientation.
pub(super) fn reaches_4k((w, h): (u32, u32)) -> bool {
    w.max(h) >= FOUR_K.0 && w.min(h) >= FOUR_K.1
}

impl MetadataChip {
    pub fn new() -> Self {
        let widget: Self = glib::Object::new();
        widget.imp().card.set_parent(&widget);
        let weak = widget.downgrade();
        let motion = gtk4::EventControllerMotion::new();
        motion.connect_enter(move |_, _, _| {
            if let Some(chip) = weak.upgrade() {
                chip.set_hovered(true);
            }
        });
        let weak = widget.downgrade();
        motion.connect_leave(move |_| {
            if let Some(chip) = weak.upgrade() {
                chip.set_hovered(false);
            }
        });
        widget.add_controller(motion);
        let weak = widget.downgrade();
        let click = gtk4::GestureClick::new();
        click.connect_pressed(move |_, _, x, y| {
            if let Some(chip) = weak.upgrade() {
                // A button in the card handles its own click.
                let on_button = chip
                    .pick(x, y, gtk4::PickFlags::DEFAULT)
                    .and_then(|w| w.ancestor(gtk4::Button::static_type()))
                    .is_some();
                if on_button {
                    return;
                }
                if chip.imp().pinned.get() {
                    chip.hide_info();
                } else {
                    chip.show_info();
                }
            }
        });
        widget.add_controller(click);
        widget
    }

    pub fn update_metadata(&self, meta: &ImageMetadata) {
        let imp = self.imp();
        let mut chip = Vec::new();
        if let Some(dimensions) = meta.dimensions_display() {
            chip.push(dimensions.replace(" × ", "×"));
        }
        if !meta.format.is_empty() {
            chip.push(meta.format.clone());
        }
        let chip_text = chip.join(" · ");
        imp.metadata_label.set_text(&chip_text);
        let known = meta.width > 0 && meta.height > 0;
        imp.below_4k_label
            .set_visible(known && !reaches_4k((meta.width, meta.height)));

        imp.info_title.set_text(&meta.filename);
        let mut file = chip.clone();
        let megapixels = meta.width as f64 * meta.height as f64 / 1_000_000.0;
        if megapixels >= 0.1 {
            if let Some(mp) = meta.megapixels_display() {
                file.insert(1.min(file.len()), mp);
            }
        }
        let size = meta.file_size_display();
        if !size.is_empty() {
            file.push(size);
        }
        imp.info_file.set_text(&file.join(" · "));
        let camera: Vec<&str> = [
            &meta.camera,
            &meta.lens,
            &meta.focal_length,
            &meta.aperture,
            &meta.shutter_speed,
            &meta.iso,
            &meta.color_space,
        ]
        .into_iter()
        .filter_map(|value| value.as_deref())
        .collect();
        imp.info_camera.set_text(&camera.join(" · "));
        imp.info_camera.set_visible(!camera.is_empty());

        let has_metadata = !chip_text.is_empty();
        imp.has_metadata.set(has_metadata);
        imp.metadata_label.set_visible(has_metadata);
        self.sync_visibility();
    }

    /// The folder shown in the expanded Info card.
    pub fn update_location(&self, path: &Path) {
        let folder = path
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        self.imp().info_location.set_text(&folder);
    }

    /// Opens the expanded Info card (Ctrl+I, right-click → Info, or a click).
    /// Returns false while no image info is loaded yet.
    pub fn show_info(&self) -> bool {
        let imp = self.imp();
        if !imp.card.is_visible() {
            return false;
        }
        imp.pinned.set(true);
        imp.details.set_visible(true);
        true
    }

    pub fn is_info_open(&self) -> bool {
        self.imp().details.is_visible()
    }

    pub fn hide_info(&self) -> bool {
        let imp = self.imp();
        let was_open = self.is_info_open();
        imp.pinned.set(false);
        imp.hover_token.set(imp.hover_token.get().wrapping_add(1));
        imp.details.set_visible(false);
        was_open
    }

    pub fn set_hovered(&self, hovered: bool) {
        let imp = self.imp();
        let token = imp.hover_token.get().wrapping_add(1);
        imp.hover_token.set(token);
        let weak = self.downgrade();
        glib::timeout_add_local_once(std::time::Duration::from_millis(200), move || {
            let Some(chip) = weak.upgrade() else { return };
            let imp = chip.imp();
            if imp.hover_token.get() == token && !imp.pinned.get() && imp.card.is_visible() {
                imp.details.set_visible(hovered);
            }
        });
    }

    pub fn set_enabled(&self, enabled: bool) {
        if !enabled {
            self.hide_info();
        }
        self.imp().enabled.set(enabled);
        self.sync_visibility();
    }

    pub fn update_quality(&self, quality: Option<&QualityScore>) {
        let imp = self.imp();
        for class_name in ["success", "warning", "error"] {
            imp.quality_class_label.remove_css_class(class_name);
        }
        let Some(quality) = quality else {
            imp.quality_score_label.set_text("Res --");
            imp.quality_class_label.set_text("");
            imp.quality_row.set_visible(false);
            for segment in &imp.quality_segments {
                segment.remove_css_class("active");
            }
            return;
        };
        imp.quality_score_label.set_text("Res");
        imp.quality_class_label.set_text(quality.class.label());
        imp.quality_class_label
            .set_tooltip_text(Some(&quality.tooltip()));
        imp.quality_row
            .set_tooltip_text(Some(&format!("Resolution score {} / 100", quality.score)));
        imp.quality_row.set_visible(true);
        match quality.class {
            crate::quality::QualityClass::Excellent | crate::quality::QualityClass::Good => {
                imp.quality_class_label.add_css_class("success");
            }
            crate::quality::QualityClass::Fair => {
                imp.quality_class_label.add_css_class("warning");
            }
            crate::quality::QualityClass::Poor | crate::quality::QualityClass::NeedsUpscale => {
                imp.quality_class_label.add_css_class("error");
            }
        }
        let active_segments = (quality.score as usize).div_ceil(20);
        for (index, segment) in imp.quality_segments.iter().enumerate() {
            if index < active_segments {
                segment.add_css_class("active");
            } else {
                segment.remove_css_class("active");
            }
        }
    }

    /// Buckets the image belongs to: always visible on the chip (D18).
    pub fn update_collections(&self, names: &[String]) {
        let imp = self.imp();
        if names.is_empty() {
            imp.popover_collections_label.set_text("In no buckets");
            imp.buckets_label.set_text("");
            imp.buckets_label.set_visible(false);
        } else {
            let list = names.join(", ");
            imp.popover_collections_label
                .set_text(&format!("Buckets: {list}"));
            imp.buckets_label.set_text(&format!("In {list}"));
            imp.buckets_label.set_visible(true);
        }
    }

    pub fn update_duplicate_count(&self, count: usize) {
        let imp = self.imp();
        imp.duplicate_count.set(count);
        if count == 0 {
            imp.popover_duplicates_label.set_text("");
            imp.popover_duplicates_label.set_visible(false);
        } else {
            let copies = if count == 1 { "copy" } else { "copies" };
            imp.popover_duplicates_label
                .set_text(&format!("{count} identical {copies} elsewhere"));
            imp.popover_duplicates_label.set_visible(true);
        }
    }

    /// The close-images count for the image at `path` (item 29); nothing
    /// shows for `None` or none.
    pub fn update_close_count(&self, path: &Path, count: Option<usize>) {
        let button = &self.imp().close_button;
        match count {
            Some(count) if count > 0 => {
                let images = if count == 1 { "image" } else { "images" };
                button.set_label(&format!("{count} close {images}"));
                button.set_action_target_value(Some(&path.to_string_lossy().to_variant()));
                button.set_visible(true);
            }
            _ => self.clear_close_count(),
        }
    }

    /// Linked Workbench readout (`↗ Work/<name> · N images`, D52, D58);
    /// `None` hides it.
    pub fn update_workbench_link(&self, link: Option<(i64, String, usize)>) {
        let imp = self.imp();
        match link {
            Some((id, name, count)) => {
                imp.linked_workbench_id.set(Some(id));
                let text = work_link_text(&name, count);
                imp.work_link_label.set_text(&text);
                imp.work_link_button
                    .set_tooltip_text(Some(&format!("Open Work/{name} (Ctrl+Shift+O)")));
                imp.work_link_button
                    .update_property(&[gtk4::accessible::Property::Label(&format!(
                        "Open Work/{name}, {}",
                        images(count)
                    ))]);
                imp.work_link_button
                    .set_action_target_value(Some(&id.to_variant()));
                imp.work_link_button
                    .set_action_name(Some("win.open-linked-workbench"));
                imp.work_link_button.set_visible(true);
            }
            None => {
                imp.linked_workbench_id.set(None);
                imp.work_link_button.set_action_name(None);
                imp.work_link_label.set_text("");
                imp.work_link_button.set_tooltip_text(None);
                imp.work_link_button.set_visible(false);
            }
        }
    }

    /// The link line as shown, for tests.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn work_link_text(&self) -> Option<String> {
        let imp = self.imp();
        imp.work_link_button
            .is_visible()
            .then(|| imp.work_link_label.text().to_string())
    }

    /// Whether the link's key cap shows, for tests.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn work_link_key_shown(&self) -> bool {
        self.imp().work_link_key.is_visible()
    }

    pub fn linked_workbench_id(&self) -> Option<i64> {
        self.imp().linked_workbench_id.get()
    }

    /// The real-detail line (D48); `None` hides it.
    pub fn update_detail(&self, words: Option<&str>) {
        let label = &self.imp().info_detail;
        label.set_text(words.unwrap_or_default());
        label.set_visible(words.is_some());
    }

    /// The borders/content line (D63); `None` hides it.
    pub fn update_look(&self, words: Option<&str>) {
        let label = &self.imp().info_look;
        label.set_text(words.unwrap_or_default());
        label.set_visible(words.is_some());
    }

    pub fn clear_close_count(&self) {
        self.imp().close_button.set_visible(false);
    }

    /// Runs `f` whenever the expanded Info card opens.
    pub fn connect_info_opened(&self, f: impl Fn() + 'static) {
        self.imp().details.connect_visible_notify(move |details| {
            if details.is_visible() {
                f();
            }
        });
    }

    /// Hide and clear all labels (e.g. before a new image loads).
    pub fn clear(&self) {
        self.hide_info();
        let imp = self.imp();
        imp.metadata_label.set_text("");
        imp.has_metadata.set(false);
        imp.metadata_label.set_visible(false);
        imp.below_4k_label.set_visible(false);
        imp.info_title.set_text("");
        imp.info_location.set_text("");
        imp.info_file.set_text("");
        imp.info_camera.set_visible(false);
        self.update_quality(None);
        self.update_collections(&[]);
        self.update_duplicate_count(0);
        self.clear_close_count();
        self.update_workbench_link(None);
        self.update_detail(None);
        self.update_look(None);
        imp.card.set_visible(false);
    }

    fn sync_visibility(&self) {
        let imp = self.imp();
        imp.card
            .set_visible(imp.enabled.get() && imp.has_metadata.get());
    }
}

impl Default for MetadataChip {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_k_counts_either_orientation() {
        assert!(reaches_4k((3840, 2160)));
        assert!(reaches_4k((2160, 3840)));
        assert!(!reaches_4k((3840, 1600)));
        assert!(!reaches_4k((2560, 1440)));
    }

    #[test]
    fn work_link_names_the_bench_and_counts_exactly() {
        assert_eq!(
            work_link_text("Vestrahorn", 1),
            "↗ Work/Vestrahorn · 1 image"
        );
        assert_eq!(
            work_link_text("Vestrahorn", 23),
            "↗ Work/Vestrahorn · 23 images"
        );
    }
}
