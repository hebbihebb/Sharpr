//! Edit mode: pictures saved in place with their original kept, and nothing
//! the user did lost on the way.
use super::*;
use crate::edit::vault::Vault;
use crate::export::CropRect;
use crate::ui::crop_mode::CropPreset;
use crate::ui::edit_mode::{EditSession, Primary};
use std::sync::Arc;

pub(super) struct Fixture {
    pub(super) window: SharprWindow,
    pub(super) root: PathBuf,
    pub(super) paths: Vec<PathBuf>,
}

/// Three pictures in a library, with originals kept inside the fixture.
pub(super) fn fixture(name: &str) -> Fixture {
    let root = isolated_fixture(name);
    let library = root.join("library");
    std::fs::create_dir_all(&library).unwrap();
    let paths: Vec<_> = ["a.png", "b.jpg", "c.png", "d.webp"]
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let path = library.join(name);
            image::RgbImage::from_fn(640, 480, |x, y| {
                // Something to find, right of the middle.
                let busy = (400..560).contains(&x) && (120..360).contains(&y);
                let lift = if busy && (x / 8 + y / 8) % 2 == 0 {
                    120
                } else {
                    0
                };
                image::Rgb([40 + lift, 70 + (i as u8) * 40, (x / 4) as u8])
            })
            .save(&path)
            .unwrap();
            // The strip shows the newest first.
            let age = std::time::Duration::from_secs(3600 * (i as u64 + 1));
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(std::time::SystemTime::now() - age)
                .unwrap();
            path
        })
        .collect();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", library.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_phone_copy_dir(&root.join("Wallpapers for Phone"));
    settings.set_active_library_last_folder(Some(library));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    assert!(
        window.app_state().borrow().originals.is_none(),
        "a test never reaches the real originals"
    );
    let vault = Vault::new(root.join("Pictures/Sharpr Originals"));
    window.app_state().borrow_mut().originals = Some(Arc::new(vault));
    window.set_default_size(1440, 900);
    window.present();
    pump_until(|| window.is_mapped() && window.app_state().borrow().library.image_count() == 4);
    Fixture {
        window,
        root,
        paths,
    }
}

impl Fixture {
    fn open(&self, path: &Path) -> EditSession {
        let viewer = self.window.imp_viewer().unwrap();
        self.window.select_path(path);
        pump_until(|| viewer.current_path().as_deref() == Some(path));
        assert!(window_shortcut(&self.window, "<Control>e"));
        let edit = self.window.edit_session().unwrap();
        pump_until(|| edit.ready());
        settle(200);
        edit
    }

    fn key(&self, key: gdk4::Key, modifiers: gdk4::ModifierType) {
        assert_eq!(
            self.window.handle_mode_key(key, modifiers),
            glib::Propagation::Stop,
            "{key:?}"
        );
    }

    fn press(&self, key: gdk4::Key) {
        self.key(key, gdk4::ModifierType::empty());
    }

    fn ctrl(&self, key: gdk4::Key) {
        self.key(key, gdk4::ModifierType::CONTROL_MASK);
    }

    /// Clicks a row of the strip.
    fn choose(&self, path: &Path) {
        let index = self.window.app_state().borrow().library.index_of_path(path);
        let strip = self.window.imp().filmstrip.borrow().clone().unwrap();
        strip.navigate_to(index.unwrap());
    }

    fn selected(&self) -> PathBuf {
        let state = self.window.app_state();
        let state = state.borrow();
        let index = state.library.selected_index.unwrap();
        state.library.entry_at(index).unwrap().path()
    }

    pub(super) fn receipt(&self) -> String {
        let line = self.window.receipt_line().unwrap();
        line.shown().map(|r| r.title()).unwrap_or_default()
    }

    /// Waits for `done`, and says what the receipt line says if it isn't.
    #[track_caller]
    fn wait(&self, edit: &EditSession, done: impl Fn() -> bool) {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        pump_until(|| (edit.ready() && done()) || std::time::Instant::now() > end);
        assert!(
            edit.ready() && done(),
            "still waiting; receipt: {:?}, note: {:?}",
            self.receipt(),
            edit.note()
        );
    }

    pub(super) fn shot(&self, name: &str) {
        settle(350);
        screenshot(
            &self.window,
            &self.root.parent().unwrap().join(format!("edit-{name}.png")),
        );
    }
}

fn size(path: &Path) -> (u32, u32) {
    image::image_dimensions(path).unwrap()
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn edit_saves_in_place_and_the_original_comes_back() {
    let f = fixture("edit-save");
    let path = &f.paths[0];
    let original = std::fs::read(path).unwrap();
    let outer = f
        .window
        .imp()
        .presentation_outer_split
        .borrow()
        .clone()
        .unwrap();
    let strip = f.window.imp().filmstrip.borrow().clone().unwrap();
    let edit = f.open(path);
    assert!(!outer.shows_sidebar() || outer.is_collapsed());
    assert!(strip.is_mapped(), "the filmstrip stays");
    assert_eq!(edit.primary(), Primary::Nothing);
    f.shot("1440-open");

    // D crops to 16:9 and Ctrl+S saves it, in the same file.
    f.press(gdk4::Key::d);
    let rect = edit.shape().rect.unwrap();
    assert_eq!(rect.width * 9, rect.height * 16);
    assert_eq!(edit.primary(), Primary::Save);
    f.shot("1440-wide");
    f.ctrl(gdk4::Key::s);
    f.wait(&edit, || f.receipt().starts_with("Saved a.png"));
    assert_eq!(size(path), (rect.width, rect.height));
    assert_eq!(edit.primary(), Primary::Nothing);
    assert!(edit.shows("edit-restore"));
    let vault = f.window.app_state().borrow().originals.clone().unwrap();
    let record = vault.all().remove(0);
    let kept = vault.file(&record, &record.original);
    assert_eq!(
        std::fs::read(&kept).unwrap(),
        original,
        "the original is kept"
    );
    f.shot("1440-saved");

    // Ctrl+Z takes the save back while its receipt shows.
    f.ctrl(gdk4::Key::z);
    f.wait(&edit, || f.receipt().contains("back as it was"));
    assert_eq!(std::fs::read(path).unwrap(), original);
    assert_eq!(edit.shape(), Default::default());

    // Saved again and opened another time, the crop can still be changed:
    // the whole picture is there around it.
    f.press(gdk4::Key::d);
    f.ctrl(gdk4::Key::s);
    f.wait(&edit, || size(path) == (rect.width, rect.height));
    f.press(gdk4::Key::Escape);
    assert!(f.window.edit_session().is_none());
    settle(200);
    let edit = f.open(path);
    assert_eq!(edit.shape().rect, Some(rect));
    assert_eq!(edit.primary(), Primary::Nothing);
    f.shot("1440-reopened");
    f.press(gdk4::Key::Up);
    assert!(edit.shape().rect.unwrap().y < rect.y || rect.y == 0);
    f.ctrl(gdk4::Key::z);
    assert_eq!(edit.shape().rect, Some(rect));

    // And the original comes back, byte for byte.
    edit.click("edit-restore");
    f.wait(&edit, || std::fs::read(path).unwrap() == original);
    assert_eq!(edit.primary(), Primary::Nothing);
    assert_eq!(edit.shape(), Default::default());
    f.ctrl(gdk4::Key::e);
    assert!(f.window.edit_session().is_none());
    settle(300);
    // The other pictures were never written to.
    assert_eq!(vault.all().len(), 1);
    f.window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn edit_asks_before_unsaved_changes_are_left() {
    let f = fixture("edit-unsaved");
    let [a, b, c, _] = &f.paths[..] else { panic!() };
    let before: Vec<_> = f.paths.iter().map(|p| std::fs::read(p).unwrap()).collect();
    let edit = f.open(a);

    // Nothing changed: the strip goes where it is told.
    f.choose(b);
    f.wait(&edit, || edit.path() == *b);
    assert!(!edit.asking());

    // Turned, it asks, and the strip stays with the picture being edited.
    f.press(gdk4::Key::bracketright);
    assert_eq!(edit.shape().turns, 1);
    f.choose(c);
    settle(200);
    assert!(edit.asking());
    assert_eq!((edit.path(), f.selected()), (b.clone(), b.clone()));
    f.shot("1440-unsaved");
    edit.click("edit-unsaved-keep");
    assert!(!edit.asking());
    assert_eq!(edit.shape().turns, 1);
    // Closing Edit or the window asks as well.
    f.press(gdk4::Key::Escape);
    assert!(edit.asking() && f.window.edit_session().is_some());
    f.press(gdk4::Key::Escape);
    assert!(!edit.asking() && f.window.edit_session().is_some());
    f.window.close();
    settle(100);
    assert!(edit.asking() && f.window.is_visible());
    f.press(gdk4::Key::Escape);

    // Discard goes on to the picture that was chosen.
    f.choose(c);
    edit.click("edit-unsaved-discard");
    f.wait(&edit, || edit.path() == *c);
    assert_eq!(f.selected(), *c);
    assert_eq!(std::fs::read(b).unwrap(), before[1]);

    // Page Up with changes, and Save in the line: saved, then moved on.
    f.press(gdk4::Key::h);
    f.press(gdk4::Key::Page_Up);
    assert!(edit.asking());
    edit.click("edit-unsaved-save");
    f.wait(&edit, || edit.path() == *b);
    assert_ne!(std::fs::read(c).unwrap(), before[2]);
    assert_eq!(f.selected(), *b);

    // Ctrl+Enter saves and carries the shape on to the next picture. There
    // it is only a suggestion, so leaving asks nothing.
    f.press(gdk4::Key::d);
    f.ctrl(gdk4::Key::Return);
    f.wait(&edit, || edit.path() == *c);
    assert_ne!(std::fs::read(b).unwrap(), before[1]);
    f.press(gdk4::Key::Page_Up);
    f.wait(&edit, || edit.path() == *b);
    f.press(gdk4::Key::Page_Up);
    f.wait(&edit, || edit.path() == *a);
    f.press(gdk4::Key::Escape);
    assert!(f.window.edit_session().is_none());
    assert_eq!(std::fs::read(a).unwrap(), before[0]);

    // Delete, Enter and the browse keys do nothing to files in Edit.
    let edit = f.open(a);
    f.press(gdk4::Key::Delete);
    f.press(gdk4::Key::Return);
    assert!(!window_shortcut(&f.window, "<Control>d"));
    settle(200);
    assert!(a.exists() && edit.ready());

    // Ctrl+S with nothing to save does nothing.
    f.ctrl(gdk4::Key::s);
    assert!(edit.ready() && !edit.asking());

    // A ratio chosen after turning doesn't make the turn a suggestion.
    f.press(gdk4::Key::bracketright);
    f.press(gdk4::Key::d);
    f.press(gdk4::Key::Escape);
    assert!(edit.asking() && f.window.edit_session().is_some());
    edit.click("edit-unsaved-save");
    pump_until(|| f.window.edit_session().is_none());
    assert_ne!(std::fs::read(a).unwrap(), before[0]);

    // Undo of a save under newer changes keeps them, also while the picture
    // is being read again.
    let edit = f.open(b);
    f.press(gdk4::Key::h);
    f.ctrl(gdk4::Key::s);
    f.wait(&edit, || f.receipt().starts_with("Saved b.jpg"));
    let saved = std::fs::read(b).unwrap();
    f.press(gdk4::Key::bracketright);
    let turned = edit.shape();
    let line = f.window.receipt_line().unwrap();
    assert!(line.activate_key(crate::ui::receipt::ReceiptKey::Undo));
    pump_until(|| std::fs::read(b).unwrap() != saved);
    f.choose(c);
    assert!(edit.asking());
    edit.click("edit-unsaved-keep");
    f.wait(&edit, || f.receipt().contains("back as it was"));
    assert_eq!((edit.path(), edit.shape()), (b.clone(), turned));

    // Changed by another program: nothing is saved over it, the shape stays,
    // and the next Save works on the picture as it is now.
    let other = std::fs::read(a).unwrap();
    let stranger = image::RgbImage::from_pixel(640, 480, image::Rgb([9, 99, 9]));
    stranger.save(b).unwrap();
    let outside = std::fs::read(b).unwrap();
    f.ctrl(gdk4::Key::s);
    f.wait(&edit, || f.receipt().contains("changed by something else"));
    assert_eq!(std::fs::read(b).unwrap(), outside);
    assert_eq!(edit.shape(), turned);
    f.ctrl(gdk4::Key::s);
    f.wait(&edit, || f.receipt().starts_with("Saved b.jpg"));
    assert_eq!(std::fs::read(a).unwrap(), other);
    f.press(gdk4::Key::Escape);
    f.window.close();
    pump_until(|| !f.window.is_visible());
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn edit_shapes_phone_copies_and_unsupported_pictures() {
    let f = fixture("edit-shapes");
    let a = &f.paths[0];
    let original = std::fs::read(a).unwrap();
    let edit = f.open(a);

    // A phone crop makes a new file and leaves the picture alone.
    f.press(gdk4::Key::p);
    assert_eq!(edit.primary(), Primary::PhoneCopy);
    assert!(edit.shows("edit-replace"));
    let rect = edit.shape().rect.unwrap();
    assert_eq!(rect.width * 13, rect.height * 6);
    f.shot("1440-phone");
    f.ctrl(gdk4::Key::s);
    let folder = f.root.join("Wallpapers for Phone");
    let copy = folder.join(format!("a-phone-{}x{}.png", rect.width, rect.height));
    f.wait(&edit, || copy.exists());
    assert_eq!(size(&copy), (rect.width, rect.height));
    assert_eq!(std::fs::read(a).unwrap(), original);
    // It is saved, so leaving asks nothing.
    assert_eq!(edit.primary(), Primary::Nothing);

    // Straightening takes the biggest clean rectangle; dragging moves a
    // selection; Reset brings the whole picture back.
    edit.click("edit-reset");
    edit.straighten(4.0);
    assert_eq!(edit.shape().angle, 4.0);
    assert!(edit.shape().rect.is_none() && edit.selection_on_canvas().is_some());
    f.shot("1440-straighten");
    f.press(gdk4::Key::d);
    let before = edit.shape().rect.unwrap();
    edit.drag((0.0, 0.0), (0.0, 0.0));
    let (x, y, w, h) = edit.selection_on_canvas().unwrap();
    edit.drag((x + w, y + h), (-w / 3.0, -h / 3.0));
    let smaller = edit.shape().rect.unwrap();
    assert!(smaller.width < before.width && smaller.width * 9 == smaller.height * 16);
    f.press(gdk4::Key::bracketleft);
    assert_eq!(edit.shape().turns, 3);
    f.shot("1440-turned");
    f.ctrl(gdk4::Key::z);
    f.ctrl(gdk4::Key::z);
    assert_eq!(edit.shape().rect, Some(before), "one drag is one step");
    edit.click("edit-reset");
    assert_eq!(edit.shape(), Default::default());

    // Holding M shows the original.
    f.press(gdk4::Key::h);
    f.press(gdk4::Key::m);
    f.shot("1440-hold");
    edit.key_released(gdk4::Key::m);
    edit.click("edit-reset");

    // A WebP is saved in place like the others.
    f.choose(&f.paths[3]);
    f.wait(&edit, || edit.path() == f.paths[3]);
    f.press(gdk4::Key::d);
    assert_eq!(edit.primary(), Primary::Save);
    let rect = edit.shape().rect.unwrap();
    f.ctrl(gdk4::Key::s);
    f.wait(&edit, || size(&f.paths[3]) == (rect.width, rect.height));
    edit.click("edit-restore");
    f.wait(&edit, || size(&f.paths[3]) == (640, 480));

    // It fits a small window, where the strip may be folded away.
    f.window.set_default_size(1024, 600);
    settle(400);
    f.press(gdk4::Key::d);
    f.shot("1024-wide");
    let panel = find_widgets::<gtk4::Button>(f.window.upcast_ref())
        .into_iter()
        .find(|b| b.widget_name() == "edit-save")
        .unwrap();
    let bounds = panel.compute_bounds(&f.window).unwrap();
    assert!(
        bounds.width() < 270.0,
        "the panel keeps its width: {bounds:?}"
    );
    assert!(bounds.x() + bounds.width() <= 1024.0 && bounds.y() + bounds.height() <= 600.0);
    f.window.add_css_class("sharpr-high-contrast");
    f.shot("1024-contrast");
    f.window.remove_css_class("sharpr-high-contrast");
    edit.click("edit-unsaved-keep");
    edit.click("edit-reset");
    f.press(gdk4::Key::Escape);

    // The guide still starts a 16:9 crop where it lies.
    let viewer = f.window.imp_viewer().unwrap();
    f.window.select_path(a);
    pump_until(|| viewer.current_path().as_ref() == Some(a));
    settle(300);
    assert!(window_shortcut(&f.window, "<Control>g"));
    settle(150);
    let frame = viewer.guide_frame().unwrap();
    assert!(window_shortcut(&f.window, "<Control><Shift>g"));
    let edit = f.window.edit_session().unwrap();
    pump_until(|| edit.ready());
    assert_eq!(
        edit.shape().rect,
        Some(CropRect::framed((640, 480), frame, Some((16, 9))))
    );
    edit.choose(CropPreset::Phone);
    f.press(gdk4::Key::Escape);
    drop(edit);
    f.window.close();
}

/// Light and colour: a live preview, one undo step per drag, saved from the
/// original each time, and pasted on other pictures with one Undo.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn edit_light_and_colour_is_shown_saved_and_pasted() {
    let f = fixture("edit-look");
    let before: Vec<_> = f.paths.iter().map(|p| std::fs::read(p).unwrap()).collect();
    let read = |path: &Path| image::open(path).unwrap().into_rgb8();
    let edit = f.open(&f.paths[0]);
    edit.click("edit-group-shape");
    edit.click("edit-group-look");
    f.shot("look-plain");
    for value in [10.0, 25.0, 60.0] {
        edit.slide("brightness", value);
    }
    edit.slide("warmth", 40.0);
    edit.slide("sharpen", 50.0);
    pump_until(|| edit.look_is_shown());
    assert_eq!(edit.primary(), Primary::Save);
    f.shot("look-set");
    for _ in 0..3 {
        f.ctrl(gdk4::Key::z);
    }
    assert!(edit.shape().look.is_untouched(), "three drags, three steps");
    assert_eq!(edit.primary(), Primary::Nothing);

    edit.slide("brightness", 60.0);
    let shift = gdk4::ModifierType::CONTROL_MASK | gdk4::ModifierType::SHIFT_MASK;
    f.key(gdk4::Key::c, shift);
    f.press(gdk4::Key::d);
    f.ctrl(gdk4::Key::s);
    f.wait(&edit, || f.receipt().starts_with("Saved a.png"));
    assert_eq!(edit.shape().look.brightness, 60);
    let saved = read(&f.paths[0]);
    assert_eq!(saved.width() * 9, saved.height() * 16);
    f.press(gdk4::Key::Escape);
    settle(200);

    let others = f.paths[1..].to_vec();
    f.window.paste_look_on(others.clone());
    pump_until(|| f.receipt().starts_with("Pasted light and colour on 3"));
    for (path, old) in others.iter().zip(&before[1..]) {
        let old = image::load_from_memory(old).unwrap().into_rgb8();
        assert!(read(path)[(20, 20)][1] > old[(20, 20)][1] + 15, "{path:?}");
    }
    f.shot("look-pasted");
    // It is the same edit as one made by hand, from the kept original.
    let edit = f.open(&f.paths[1]);
    assert_eq!(edit.shape().look.brightness, 60);
    assert_eq!(edit.primary(), Primary::Nothing);
    f.press(gdk4::Key::Escape);
    settle(200);
    let line = f.window.receipt_line().unwrap();
    let undo = line
        .buttons()
        .into_iter()
        .find(|b| button_text(b) == "Undo");
    undo.unwrap().emit_clicked();
    pump_until(|| f.receipt().contains("as before"));
    for (path, old) in others.iter().zip(&before[1..]) {
        assert_eq!(&std::fs::read(path).unwrap(), old);
    }
    f.window.close();
}

/// A server that doubles pictures, with one preset that runs on its own and
/// one that is painted on first.
fn ai_server(f: &Fixture) -> crate::comfy::tests::FakeServer {
    let server = crate::comfy::tests::FakeServer::start();
    let presets = crate::comfy::presets_dir().unwrap();
    std::fs::create_dir_all(&presets).unwrap();
    std::fs::write(
        presets.join("upscale.json"),
        r#"{"24": {"class_type": "LoadImage", "inputs": {"image": "x.png"}},
            "45": {"class_type": "SaveImage", "inputs": {"images": ["24", 0]}}}"#,
    )
    .unwrap();
    std::fs::write(
        presets.join("logo.json"),
        r#"{"1": {"class_type": "LoadImage", "inputs": {"image": "a.png"}, "_meta": {"title": "SHARPR_INPUT"}},
            "2": {"class_type": "LoadImageMask", "inputs": {"image": "m.png"}, "_meta": {"title": "SHARPR_MASK"}},
            "45": {"class_type": "SaveImage", "inputs": {"images": ["1", 0]}, "_meta": {"title": "SHARPR_OUTPUT"}}}"#,
    )
    .unwrap();
    {
        let state = f.window.app_state();
        let state = state.borrow();
        state.settings.set_workbench_bridge_enabled(true);
        state.settings.set_workbench_bridge_url(&server.url);
    }
    f.window.refresh_comfy_presets_async();
    pump_until(|| f.window.comfy_presets_shown().len() == 2);
    server
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn edit_versions_come_from_the_ai_files_and_other_programs() {
    let f = fixture("edit-versions");
    let server = ai_server(&f);
    let [a, b, ..] = &f.paths[..] else { panic!() };
    let original = std::fs::read(a).unwrap();
    let vault = f.window.app_state().borrow().originals.clone().unwrap();
    let edit = f.open(a);
    assert!(!edit.shows("edit-versions"), "one picture has no row");

    // An upscale of what the canvas shows is a version; the folder waits.
    f.press(gdk4::Key::d);
    let rect = edit.shape().rect.unwrap();
    let (cw, ch) = (rect.width, rect.height);
    f.ctrl(gdk4::Key::s);
    f.wait(&edit, || size(a) == (cw, ch));
    let cropped = std::fs::read(a).unwrap();

    edit.click("edit-ai-upscale");
    f.wait(&edit, || edit.primary() == Primary::Use);
    assert_eq!(std::fs::read(a).unwrap(), cropped);
    assert_eq!(server.received.lock().unwrap()[0].dimensions(), (cw, ch));
    assert!(edit.shows("edit-versions"));
    let record = || vault.all().into_iter().find(|r| r.path == *a).unwrap();
    assert_eq!(record().undecided().count(), 0);
    f.shot("1440-versions");
    // Cropping it says what that means.
    f.press(gdk4::Key::f);
    f.press(gdk4::Key::m);
    f.shot("1440-version-hold");
    edit.key_released(gdk4::Key::m);
    edit.click("edit-reset");

    // Used, it is in the folder, and what was there is in the row.
    f.ctrl(gdk4::Key::s);
    f.wait(&edit, || size(a) == (cw * 2, ch * 2));
    assert_eq!(edit.primary(), Primary::Nothing);
    assert_eq!(record().undecided().count(), 0);
    assert_eq!(record().shown().count(), 2);
    f.ctrl(gdk4::Key::z);
    f.wait(&edit, || std::fs::read(a).unwrap() == cropped);
    assert_eq!(record().undecided().count(), 0);

    // V goes through them; unsaved changes are asked about first.
    f.press(gdk4::Key::v);
    f.wait(&edit, || edit.primary() != Primary::Nothing);
    f.press(gdk4::Key::h);
    f.press(gdk4::Key::v);
    assert!(edit.asking());
    edit.click("edit-unsaved-keep");
    // Kept aside instead of saved.
    let before = record().shown().count();
    edit.click("edit-keep-version");
    f.wait(&edit, || record().shown().count() == before + 1);
    assert!(!edit.asking() && edit.shows("edit-remove-version"));
    assert_eq!(std::fs::read(a).unwrap(), cropped);
    edit.click("edit-remove-version");
    f.wait(&edit, || {
        record().shown().count() == before && edit.primary() == Primary::Nothing
    });

    // Painted over, only what is in the crop is sent, with its mask.
    let sent = server.received.lock().unwrap().len();
    f.press(gdk4::Key::h);
    edit.click("edit-ai-logo");
    let (x, y, w, h) = edit.selection_on_canvas().unwrap();
    edit.paint_stroke((x + w / 4.0, y + h / 4.0), (w / 4.0, h / 4.0));
    f.press(gdk4::Key::b);
    edit.paint_stroke((x + w * 0.7, y + h * 0.7), (w * 0.1, 0.0));
    f.shot("1440-paint");
    f.press(gdk4::Key::Return);
    f.wait(&edit, || {
        edit.staged_items().len() == 1 && edit.primary() == Primary::Use
    });
    edit.click("edit-keep-version");
    f.wait(&edit, || edit.staged_items().is_empty());
    {
        let received = server.received.lock().unwrap();
        let (image, mask) = (&received[sent], &received[sent + 1]);
        assert_eq!(image.dimensions(), (cw, ch));
        assert_eq!(mask.dimensions(), (cw, ch));
        assert_eq!(mask.get_pixel(cw * 3 / 8, ch * 3 / 8).0, [255; 3]);
        assert_eq!(mask.get_pixel(20, 20).0, [0; 3]);
        assert_eq!(mask.get_pixel(cw * 3 / 4, ch * 7 / 10).0, [255; 3]);
    }

    // A picture of the library is linked, any other file copied.
    let outside = f.root.join("from-phone.png");
    image::RgbImage::from_pixel(100, 80, image::Rgb([200, 30, 30]))
        .save(&outside)
        .unwrap();
    let before = record().shown().count();
    edit.add_files(vec![b.clone(), outside.clone()]);
    f.wait(&edit, || record().shown().count() == before + 2);
    let record_now = record();
    let links: Vec<_> = record_now.shown().filter_map(|v| v.link()).collect();
    assert_eq!(links, [b]);
    std::fs::remove_file(&outside).unwrap();
    f.shot("1440-many-versions");

    // What another program saves turns up by itself.
    let copy = vault.hand_off(a, "Krita", &original).unwrap();
    f.window.watch_open_copies();
    image::RgbImage::from_pixel(90, 90, image::Rgb([30, 200, 30]))
        .save(&copy)
        .unwrap();
    f.wait(&edit, || f.receipt().starts_with("Krita saved"));
    f.wait(&edit, || edit.shows("edit-group-programs"));
    edit.click("edit-group-programs");
    f.shot("1440-programs");
    assert!(b.exists() && std::fs::read(a).unwrap() == cropped);
    f.press(gdk4::Key::Escape);

    // It is still all there another time, and the original too.
    let edit = f.open(a);
    assert!(edit.shows("edit-versions"));
    edit.click("edit-restore");
    f.wait(&edit, || std::fs::read(a).unwrap() == original);
    f.window.set_default_size(1024, 600);
    settle(300);
    f.shot("1024-versions");
    f.press(gdk4::Key::Escape);
    f.window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn a_batch_waits_in_the_review_until_it_is_saved() {
    let f = fixture("edit-batch");
    let server = ai_server(&f);
    let before: Vec<_> = f.paths.iter().map(|p| std::fs::read(p).unwrap()).collect();
    let vault = f.window.app_state().borrow().originals.clone().unwrap();
    pump_until(|| {
        f.window
            .request_run_comfy_preset("upscale", f.paths.clone());
        true
    });
    let waiting = || {
        let all = vault.all();
        let versions = all.iter().flat_map(|r| &r.versions);
        versions
            .filter(|v| matches!(v.standing, crate::edit::vault::Standing::Review(_)))
            .count()
    };
    pump_until(|| waiting() == 4);
    pump_until(|| f.receipt().contains("4 pictures ready"));
    assert_eq!(server.received.lock().unwrap().len(), 4);
    for (path, bytes) in f.paths.iter().zip(&before) {
        assert_eq!(&std::fs::read(path).unwrap(), bytes);
    }
    settle(300);
    f.shot("1440-review-line");

    f.window.open_version_review();
    pump_until(|| f.window.review_session().is_some_and(|r| r.ready()));
    let review = f.window.review_session().unwrap();
    assert_eq!(review.counts(), (0, 4));
    f.shot("1440-review");
    f.press(gdk4::Key::k);
    f.press(gdk4::Key::x);
    f.press(gdk4::Key::k);
    assert_eq!(review.counts(), (3, 4));
    // The answers stay for another day.
    f.press(gdk4::Key::Escape);
    assert!(f.window.review_session().is_none() && f.window.browse_live());
    settle(300);
    f.window.open_version_review();
    pump_until(|| f.window.review_session().is_some_and(|r| r.ready()));
    let review = f.window.review_session().unwrap();
    assert_eq!(review.counts(), (3, 4));
    f.shot("1440-review-answered");
    f.ctrl(gdk4::Key::s);
    pump_until(|| review.counts().1 == 1 && review.ready());
    let grown = || f.paths.iter().filter(|p| size(p) == (1280, 960)).count();
    assert_eq!((grown(), waiting()), (2, 1));
    f.press(gdk4::Key::Escape);

    // Undo takes all of it back, files and answers.
    let line = f.window.receipt_line().unwrap();
    assert!(line.activate_key(crate::ui::receipt::ReceiptKey::Undo));
    pump_until(|| waiting() == 4);
    for (path, bytes) in f.paths.iter().zip(&before) {
        assert_eq!(&std::fs::read(path).unwrap(), bytes);
    }

    // A server that is off keeps the queue.
    {
        let state = f.window.app_state();
        let state = state.borrow();
        state
            .settings
            .set_workbench_bridge_url("http://127.0.0.1:9");
    }
    let two = f.paths[..2].to_vec();
    f.window.request_run_comfy_preset("upscale", two);
    pump_until(|| f.receipt().contains("doesn't answer. 2 pictures waiting"));
    let queue = || crate::edit::queue::Queue::load(vault.root()).jobs.len();
    pump_until(|| queue() == 2);
    f.shot("1440-queue-waits");
    f.window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn edit_first_drag_pans_before_and_during_upscale() {
    let f = fixture("first-pan");
    let _server = ai_server(&f);
    let edit = f.open(&f.paths[0]);
    edit.check_first_pan(false);
    edit.click("edit-ai-upscale");
    edit.check_first_pan(true);
    f.wait(&edit, || edit.primary() == Primary::Use);
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn workflow_end_to_end_edit_stage_pan_compare_and_route() {
    use crate::ui::image_menu::{edit_entries, EditEntry};
    use gdk4::{Key as K, ModifierType as Mod};
    let f = fixture("workflow");
    let server = ai_server(&f);
    let dir = crate::comfy::presets_dir().unwrap();
    std::fs::rename(dir.join("upscale.json"), dir.join("kandinsky.json")).unwrap();
    f.window.refresh_comfy_presets_async();
    pump_until(|| {
        f.window
            .comfy_presets_shown()
            .iter()
            .any(|p| p.0 == "kandinsky")
    });
    let presets = f.window.comfy_presets_shown();
    assert_eq!(
        edit_entries(1, &presets, false),
        [EditEntry::Edit, EditEntry::LinkVersion, EditEntry::Export]
    );
    let a = &f.paths[0];
    let original = std::fs::read(a).unwrap();
    let clean = || {
        assert_eq!(std::fs::read(a).unwrap(), original);
        assert_eq!(std::fs::read_dir(a.parent().unwrap()).unwrap().count(), 4);
        assert!(!f.root.join("Pictures/Sharpr Originals").exists());
    };
    let edit = f.open(a);
    edit.click("edit-ai-kandinsky");
    f.wait(&edit, || edit.primary() == Primary::Use);
    clean();
    edit.click("edit-inline-split");
    edit.check_split();
    f.shot("workflow-1440-split");
    edit.click("edit-inline-sbs");
    f.shot("workflow-1440-pair");
    assert!(find_widgets::<gtk4::ToggleButton>(f.window.upcast_ref())
        .iter()
        .any(|b| b.widget_name() == "edit-inline-sbs" && b.is_active()));
    edit.click("edit-ai-logo");
    edit.check_paint_pan();
    f.shot("workflow-1440-mask");
    f.press(K::Return);
    f.wait(&edit, || edit.ready() && edit.staged_items().len() == 2);
    clean();
    let items = edit.staged_items();
    let winner = items[1].source.staged_candidate().unwrap();
    assert_eq!(winner.parent_id.as_deref(), Some("staged-1"));
    assert_eq!(server.received.lock().unwrap()[1].dimensions(), (1280, 960));
    edit.click("edit-inline-split");
    edit.click("edit-inline-ref");
    f.window.set_default_size(1024, 600);
    f.shot("workflow-1024-split");
    assert_eq!((f.window.width(), f.window.height()), (1024, 600));
    f.window.add_css_class("sharpr-high-contrast");
    f.shot("workflow-1024-contrast");
    f.window.remove_css_class("sharpr-high-contrast");
    f.window.set_default_size(1440, 900);
    edit.click("edit-compare-versions");
    let page = f.window.imp().compare_page.borrow().clone().unwrap();
    pump_until(|| (0..3).all(|i| page.view().texture_size(i).is_some()));
    assert_eq!(page.view().mode(), crate::ui::compare_view::Mode::Grid);
    for (i, label) in ["Original", "Upscaled · Kandinsky", "Logo Removed"]
        .into_iter()
        .enumerate()
    {
        assert_eq!(page.imp().captions[i].badge.text(), label);
    }
    f.shot("workflow-1440-grid");
    f.window.add_css_class("sharpr-high-contrast");
    f.shot("workflow-1440-contrast");
    f.window.remove_css_class("sharpr-high-contrast");
    page.view().set_zoom(Some(2.));
    assert!(page.view().locked() && page.view().views()[..3].iter().all(|v| v.zoom == Some(2.)));
    f.press(K::_3);
    let dest = a.parent().unwrap().join("Winners");
    std::fs::create_dir(&dest).unwrap();
    f.window.record_recent_folder(&dest);
    find_widgets::<gtk4::Button>(page.imp().staged_actions.upcast_ref())
        .into_iter()
        .find(|b| button_text(b) == "Save Winner to Folder…")
        .unwrap()
        .emit_clicked();
    let picker = find_widgets::<gtk4::ListBox>(f.window.upcast_ref())
        .into_iter()
        .find(|l| l.has_css_class("sharpr-folder-picker"))
        .unwrap();
    let first = picker.row_at_index(0).unwrap();
    picker.emit_by_name::<()>("row-activated", &[&first]);
    pump_until(|| {
        std::fs::read_dir(&dest).unwrap().any(|p| {
            std::fs::read(p.unwrap().path())
                .is_ok_and(|bytes| crate::edit::vault::hash_bytes(&bytes) == winner.buffer.hash)
        })
    });
    assert_eq!(std::fs::read(a).unwrap(), original);
    let strip = f.window.imp().filmstrip.borrow().clone().unwrap();
    strip.set_action_selection_to_path(a);
    strip.apply_pointer_click(1, &f.paths[1], Mod::CONTROL_MASK);
    assert_eq!(edit.path(), *a);
    f.key(K::c, Mod::CONTROL_MASK | Mod::SHIFT_MASK);
    assert_eq!(page.survivors().len(), 4);
    f.press(K::Escape);
    f.press(K::Escape);
    assert!(edit.asking());
    edit.click("edit-unsaved-keep");
    edit.click("edit-remove-version");
    assert_eq!(edit.staged_items().len(), 1);
    assert_eq!(edit.primary(), Primary::Use);
    edit.click("edit-ai-kandinsky");
    let bar = find_widgets::<gtk4::Box>(f.window.upcast_ref())
        .into_iter()
        .find(|b| b.has_css_class("sharpr-receipt"))
        .unwrap();
    find_widgets::<gtk4::Button>(bar.upcast_ref())
        .into_iter()
        .find(|b| button_text(b) == "Cancel")
        .unwrap()
        .emit_clicked();
    f.wait(&edit, || edit.primary() == Primary::Use);
    assert_eq!(edit.staged_items().len(), 1);
    f.press(K::Escape);
    edit.click("edit-unsaved-discard");
    assert!(edit.staged_items().is_empty());
    f.window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn edit_late_take_zoom_save_and_copy_preserve_siblings() {
    let f = fixture("edit-live-stack");
    let _server = ai_server(&f);
    let a = &f.paths[0];
    let edit = f.open(a);
    edit.click("edit-ai-upscale");
    assert!(!f.window.compare_from_edit(f.paths[..2].to_vec()));
    f.wait(&edit, || edit.staged_items().len() == 1);
    edit.append_late_take();
    f.wait(&edit, || edit.image_width() == 3000);
    assert!(f.window.compare_from_edit(f.paths[..2].to_vec()));
    f.window.close();
    pump_until(|| edit.asking() && f.window.app_state().borrow().scope != ViewScope::Compare);
    edit.click("edit-unsaved-save");
    f.wait(&edit, || edit.asking() && edit.staged_items().len() == 1);
    assert_eq!(size(a), (3000, 300));
    edit.click("edit-unsaved-save");
    assert_eq!(edit.primary(), Primary::Use);
    let target = f.root.join("copy.png");
    edit.copy_take(target.clone());
    pump_until(|| f.window.edit_session().is_none());
    assert_eq!(size(&target), (1280, 960));
    assert_eq!(size(a), (3000, 300));
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn edit_steps_clear_explicit_marks() {
    use gdk4::Key as K;
    let f = fixture("edit-steps");
    let edit = f.open(&f.paths[0]);
    let strip = f.window.imp().filmstrip.borrow().clone().unwrap();
    let mark = || {
        strip.select_all();
        assert!(strip.selected_paths_for_action().len() > 1);
    };
    mark();
    f.press(K::Page_Down);
    f.wait(&edit, || edit.path() == f.paths[1]);
    mark();
    f.press(K::bracketright);
    f.ctrl(K::Return);
    f.wait(&edit, || edit.path() == f.paths[2]);
    mark();
    f.press(K::bracketright);
    f.press(K::Page_Down);
    edit.click("edit-unsaved-discard");
    f.wait(&edit, || edit.path() == f.paths[3]);
    f.window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn edit_folder_picker_preserves_tree_and_skips_section_headers() {
    use super::super::location::Place;
    let f = fixture("folder-picker");
    let root = f.root.join("library");
    let deep = root.join("Art/2024/Sketches");
    for dir in [
        deep.clone(),
        root.join("Cars"),
        root.join("Wallpapers/Abstract"),
    ]
    .into_iter()
    .chain((0..53).map(|i| root.join(format!("Z{i:02}"))))
    {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::hard_link(&f.paths[0], dir.join("a.png")).unwrap();
    }
    let window = &f.window;
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    sidebar.rescan_folders(window.app_state());
    pump_until(|| sidebar.listed_folders().contains(&deep));
    window.go_to(&Place::Folder(deep.clone()));
    pump_until(|| {
        window
            .recent_places()
            .contains(&Place::Folder(root.clone()))
    });
    assert!(!window.recent_routing_folders().contains(&root));
    window.record_recent_folder(&root.join("Cars"));
    window.prompt_folder_for("Save to Folder…", "Save Here", Some(deep), |_| {});
    settle(350);
    let picker = find_widgets::<gtk4::ListBox>(window.upcast_ref())
        .into_iter()
        .find(|l| l.has_css_class("sharpr-folder-picker"))
        .unwrap();
    assert!(picker.row_at_index(50).is_some());
    for i in [0, 1] {
        let row = picker.row_at_index(i).unwrap();
        assert!(row.is_selectable() && row.header().is_some());
    }
    assert_eq!(
        picker
            .row_at_index(4)
            .unwrap()
            .child()
            .unwrap()
            .margin_start(),
        36
    );
    for (width, height) in [(1440, 900), (1024, 600)] {
        window.set_default_size(width, height);
        settle(400);
        screenshot(
            window,
            &f.root
                .parent()
                .unwrap()
                .join(format!("folder-picker-{width}.png")),
        );
    }
    use glib::translate::IntoGlib;
    let sheet = active_sheet(window).unwrap();
    let entry = find_widgets::<gtk4::SearchEntry>(sheet.upcast_ref()).remove(0);
    let controllers = entry.observe_controllers();
    let keys = (0..controllers.n_items())
        .filter_map(|i| {
            controllers
                .item(i)
                .and_downcast::<gtk4::EventControllerKey>()
        })
        .find(|c| c.name().as_deref() == Some("folder-picker-navigation"))
        .unwrap();
    use gdk4::Key as K;
    for (key, index) in [
        (K::Down, 1),
        (K::Up, 0),
        (K::Page_Down, 10),
        (K::Page_Up, 0),
    ] {
        assert!(keys.emit_by_name::<bool>(
            "key-pressed",
            &[&key.into_glib(), &0u32, &gdk4::ModifierType::empty()]
        ));
        assert_eq!(picker.selected_row().unwrap().index(), index);
    }
    entry.set_text("cars");
    assert!(picker.row_at_index(1).is_none());
    assert!(picker.row_at_index(0).unwrap().header().is_none());
    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn edit_save_then_switch_sibling_take_keeps_original_and_hash_fresh() {
    let f = fixture("edit-sibling-save-switch");
    let _server = ai_server(&f);
    let a = &f.paths[0];
    let original = std::fs::read(a).unwrap();
    let edit = f.open(a);

    // Stage two sibling takes on a never-saved picture: A (first) and B (second).
    edit.click("edit-ai-upscale");
    f.wait(&edit, || edit.primary() == Primary::Use);
    f.press(gdk4::Key::v);
    f.wait(&edit, || edit.primary() == Primary::Nothing);
    edit.click("edit-ai-upscale");
    f.wait(&edit, || edit.primary() == Primary::Use);

    // Edit the active staged take (B), switch back to sibling staged take (A) via Shift+V,
    // and click Save in the unsaved bar.
    f.press(gdk4::Key::h);
    f.key(gdk4::Key::v, gdk4::ModifierType::SHIFT_MASK);
    assert!(edit.asking(), "switching away from edited take must ask");
    edit.click("edit-unsaved-save");
    f.wait(&edit, || {
        !edit.asking() && edit.primary() == Primary::Use && std::fs::read(a).unwrap() != original
    });

    // Saving sibling take A next must succeed immediately (fresh opened.hash,
    // and original still readable from the vault).
    f.ctrl(gdk4::Key::s);
    f.wait(&edit, || edit.primary() == Primary::Nothing);
    assert_eq!(size(a), (1280, 960));
    edit.click("edit-restore");
    f.wait(&edit, || std::fs::read(a).unwrap() == original);
    f.press(gdk4::Key::Escape);
    f.window.close();
}
