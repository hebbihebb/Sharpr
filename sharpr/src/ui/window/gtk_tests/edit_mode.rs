//! Edit mode: pictures saved in place with their original kept, and nothing
//! the user did lost on the way.
use super::*;
use crate::edit::vault::Vault;
use crate::export::CropRect;
use crate::ui::crop_mode::CropPreset;
use crate::ui::edit_mode::{EditSession, Primary};
use std::sync::Arc;

struct Fixture {
    window: SharprWindow,
    root: PathBuf,
    paths: Vec<PathBuf>,
}

/// Three pictures in a library, with originals kept inside the fixture.
fn fixture(name: &str) -> Fixture {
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
    settings
        .set_workbench_root(&library.join("Sharpr Edits"))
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

    fn receipt(&self) -> String {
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

    fn shot(&self, name: &str) {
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

    // WebP can't be saved in place yet; a copy can.
    f.choose(&f.paths[3]);
    f.wait(&edit, || edit.path() == f.paths[3]);
    f.press(gdk4::Key::d);
    assert_eq!(edit.primary(), Primary::Copy);
    assert!(!edit.note().is_empty());
    f.shot("1440-webp");
    edit.click("edit-reset");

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

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn parked_originals_are_put_back_from_the_startup_offer() {
    let f = fixture("edit-parked");
    let a = &f.paths[0];
    let original = std::fs::read(a).unwrap();
    f.window.select_path(a);
    assert!(window_shortcut(&f.window, "<Control><Shift>w"));
    pump_until(|| !a.exists());
    let index = {
        let state = f.window.app_state();
        let index = state.borrow().library_index.clone();
        index.unwrap()
    };
    let scope = f.window.workbench_scope();
    let parked = || crate::workbench::parked_originals(&index, &scope).unwrap();
    pump_until(|| parked().len() == 1);
    pump_until(|| f.window.imp().file_jobs_pending.borrow().is_empty());
    let settled = || {
        let state = f.window.app_state();
        let settled = state.borrow().settings.parked_originals_settled();
        settled
    };
    assert!(!settled());

    f.window.offer_parked_home(parked());
    let line = f.window.receipt_line().unwrap();
    assert!(f.receipt().starts_with("1 original is still"));
    line.buttons()
        .into_iter()
        .find(|b| button_text(b) == "Put back")
        .unwrap()
        .emit_clicked();
    pump_until(|| f.window.imp().file_jobs_pending.borrow().is_empty());
    let said = f.receipt();
    assert!(
        said.starts_with("1 original is back in its folder"),
        "{said}"
    );
    assert_eq!(std::fs::read(a).unwrap(), original);
    assert!(parked().is_empty() && settled());
    f.window.close();
}
