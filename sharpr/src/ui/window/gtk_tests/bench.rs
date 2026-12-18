//! Benches and Saved Searches (D70): lists of pictures that never move one.
use super::edit_mode::{fixture, Fixture};
use super::*;
use crate::ui::sidebar::CollectionRow;

impl Fixture {
    fn names(&self) -> Vec<String> {
        let state = self.window.app_state();
        let state = state.borrow();
        (0..state.library.image_count())
            .filter_map(|i| state.library.entry_at(i))
            .map(|entry| {
                let path = entry.path();
                path.file_name().unwrap().to_string_lossy().into_owned()
            })
            .collect()
    }

    fn select(&self, paths: &[PathBuf]) {
        let state = self.window.app_state();
        {
            let mut state = state.borrow_mut();
            let crate::ui::state::AppState {
                ref library,
                ref mut selection,
                ..
            } = *state;
            selection.set_explicit_paths(library, paths.iter().cloned());
        }
        let strip = self.window.imp().filmstrip.borrow().clone().unwrap();
        strip.refresh_multi_selection_visuals();
        strip.take_focus();
        settle(100);
    }

    /// A receipt's button.
    fn answer(&self, label: &str) {
        let line = self.window.receipt_line().unwrap();
        pump_until(|| line.buttons().iter().any(|b| button_text(b) == label));
        let button = line.buttons().into_iter().find(|b| button_text(b) == label);
        button.unwrap().emit_clicked();
    }

    /// The sidebar's bench rows: name and count.
    fn bench_rows(&self) -> Vec<(i64, String)> {
        let sidebar = self.window.imp().sidebar.borrow().clone().unwrap();
        find_widgets::<CollectionRow>(sidebar.upcast_ref())
            .into_iter()
            .map(|row| {
                let words = find_widgets::<gtk4::Label>(row.upcast_ref())
                    .iter()
                    .map(|label| label.text().to_string())
                    .collect::<Vec<_>>();
                (row.collection_id(), words.join(" "))
            })
            .collect()
    }

    fn open_bench(&self, id: i64, count: usize) {
        let sidebar = self.window.imp().sidebar.borrow().clone().unwrap();
        sidebar.emit_collection_selected(id);
        self.wait_for(id, count);
    }

    #[track_caller]
    fn wait_for(&self, id: i64, count: usize) {
        pump_until(|| {
            self.window.app_state().borrow().scope == ViewScope::Collection(id)
                && self.window.imp().bucket_open_pending.get().is_none()
                && self.names().len() == count
        });
    }
}

fn read_all(paths: &[PathBuf]) -> Vec<Vec<u8>> {
    paths.iter().map(|p| std::fs::read(p).unwrap()).collect()
}

/// A named bench: Delete takes a picture off it and Undo puts it back, its
/// Table layout is remembered, a picture edited from it comes back to it,
/// and no file moves. Undecided fills and empties by itself.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn a_bench_lists_pictures_and_never_moves_them() {
    let f = fixture("benches");
    let before = read_all(&f.paths);
    let state = f.window.app_state();
    pump_until(|| !state.borrow().bucket_migration_pending);
    f.window
        .create_collection_with_paths("Posters".into(), Vec::new(), f.paths[..3].to_vec());
    pump_until(|| f.bench_rows().len() == 1);
    let id = f.bench_rows()[0].0;
    f.open_bench(id, 3);
    f.shot("bench");

    f.select(&f.paths[..1]);
    assert!(window_shortcut(&f.window, "Delete"));
    f.wait_for(id, 2);
    assert!(f.paths[0].is_file());
    f.answer("Undo");
    f.wait_for(id, 3);

    // The Table remembers where the cards were, per bench.
    let stack = f.window.imp().content_stack.borrow().clone().unwrap();
    let on_table = |count: usize| {
        assert!(window_shortcut(&f.window, "<Alt>t"));
        let table = f.window.table().unwrap();
        pump_until(|| {
            f.window.table_active()
                && table.persist.borrow().as_ref().is_some_and(|p| p.ready)
                && table.page.canvas.with_board(|b| b.len()) == Some(count)
        });
        table
    };
    let table = on_table(3);
    let canvas = table.page.canvas.clone();
    let place = || {
        canvas.with_board(|board| {
            let id = board
                .live_cards()
                .find(|id| board.card(*id).path == f.paths[1])
                .unwrap();
            let rect = board.card(id).rect;
            (id, rect.x.round(), rect.y.round())
        })
    };
    let (card, ..) = place().unwrap();
    canvas.select_paths(&f.paths[1..2], Some(&f.paths[1]));
    canvas.with_board(|board| board.move_cards(&[card], 400.0, 260.0));
    let moved = place().map(|p| (p.1, p.2));
    f.shot("bench-table");
    f.window.exit_table();
    pump_until(|| stack.visible_child_name().as_deref() == Some("viewer"));
    on_table(3);
    assert_eq!(
        place().map(|p| (p.1, p.2)),
        moved,
        "the layout is as it was left"
    );
    f.window.exit_table();
    pump_until(|| stack.visible_child_name().as_deref() == Some("viewer"));

    // A picture stays on Undecided while one of its versions is.
    assert!(!f
        .bench_rows()
        .iter()
        .any(|row| row.0 == crate::buckets::UNDECIDED));
    f.window
        .link_version(f.paths[0].clone(), f.paths[2].clone());
    pump_until(|| f.receipt().contains("is a version of"));
    let vault = state.borrow().originals.clone().unwrap();
    let record = vault
        .all()
        .into_iter()
        .find(|record| record.path == f.paths[0])
        .unwrap();
    let made: Vec<_> = record.shown().map(|v| v.id.clone()).collect();
    assert_eq!(made.len(), 1);
    f.window.set_version_standing(
        f.paths[0].clone(),
        record.id.clone(),
        made,
        crate::edit::vault::Standing::Undecided,
    );
    pump_until(|| vault.undecided() == f.paths[..1]);
    let undecided = crate::buckets::UNDECIDED;
    pump_until(|| f.bench_rows().iter().any(|row| row.0 == undecided));
    f.open_bench(undecided, 1);
    f.shot("undecided");
    f.select(&f.paths[..1]);
    assert!(window_shortcut(&f.window, "Delete"));
    pump_until(|| vault.undecided().is_empty() && f.names().is_empty());
    f.answer("Undo");
    pump_until(|| vault.undecided() == f.paths[..1]);

    assert_eq!(read_all(&f.paths), before, "no file changed or moved");
    f.window.close();
}

/// A search kept from the search box: it opens over the whole library,
/// marks its row, is renamed and deleted, and Undo brings it back.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn a_search_is_kept_and_opened_again() {
    let f = fixture("saved-searches");
    let state = f.window.app_state();
    pump_until(|| !state.borrow().bucket_migration_pending);
    let sidebar = f.window.imp().sidebar.borrow().clone().unwrap();
    let list = sidebar.imp().search_list.clone();
    let rows = || {
        find_widgets::<gtk4::Label>(list.upcast_ref())
            .iter()
            .map(|l| l.text().to_string())
            .collect::<Vec<_>>()
    };
    assert!(!sidebar.imp().search_box.is_visible());

    f.window.show_inline_search();
    let entry = f.window.imp().inline_search_entry.borrow().clone().unwrap();
    let save = || {
        find_widgets::<gtk4::Button>(f.window.upcast_ref())
            .into_iter()
            .find(|b| b.label().as_deref() == Some("Save…"))
            .unwrap()
    };
    assert!(!save().is_visible());
    entry.set_text("png ");
    pump_until(|| f.names() == ["a.png", "c.png"] && save().is_visible());
    f.shot("search-save");
    save().emit_clicked();
    pump_until(|| f.window.has_modal_sheet());
    let sheet = active_sheet(&f.window).unwrap();
    let name = find_widgets::<gtk4::Entry>(sheet.upcast_ref()).remove(0);
    assert_eq!(name.text(), "png");
    name.set_text("Screenshots");
    sheet_button(sheet.upcast_ref(), "Save").emit_clicked();
    pump_until(|| rows() == ["Screenshots"] && !save().is_visible());
    f.window.close_browse_search();
    pump_until(|| f.names().len() == 4);
    assert!(list.selected_row().is_none());

    list.emit_by_name::<()>("row-activated", &[&list.row_at_index(0).unwrap()]);
    pump_until(|| f.names() == ["a.png", "c.png"] && list.selected_row().is_some());
    f.shot("search-saved");
    f.window.close_browse_search();
    pump_until(|| f.names().len() == 4 && list.selected_row().is_none());

    f.window
        .delete_saved_search(f.window.saved_search_at(0).unwrap());
    pump_until(|| rows().is_empty());
    assert!(!sidebar.imp().search_box.is_visible());
    f.answer("Undo");
    pump_until(|| rows() == ["Screenshots"]);
    f.window.close();
}

/// The bar under the filmstrip for several pictures.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn the_selection_bar_exports_and_compares() {
    let f = fixture("selection-bar");
    f.window.set_default_size(1024, 600);
    f.select(&f.paths[..3]);
    let strip = f.window.imp().filmstrip.borrow().clone().unwrap();
    let bar = strip.selection_strip().unwrap();
    pump_until(|| bar.root.is_mapped());
    let [upscale, export, compare, _] = bar.shown_buttons();
    assert!(!upscale.is_visible(), "there is no server to ask");
    f.shot("selection-bar");
    export.emit_clicked();
    pump_until(|| f.window.has_modal_sheet());
    f.shot("selection-export");
    f.window.close_sheet();
    pump_until(|| !f.window.has_modal_sheet());
    compare.emit_clicked();
    let page = f.window.imp().compare_page.borrow().clone().unwrap();
    pump_until(|| page.survivors().len() == 3);
    page.close();
    f.window.close();
}
