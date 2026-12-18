use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;

use crate::palette::BUCKETS as SWATCH_PALETTE;
use crate::ui::sheet_host::Sheet;
use crate::ui::sheets::{self, Tone};
use crate::ui::state::{AppState, ViewScope};
use crate::ui::window::SharprWindow;

pub(super) fn run_collection_write<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
    complete: impl FnOnce(Result<T, String>) + 'static,
) {
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = tx.send_blocking(work());
    });
    glib::MainContext::default().spawn_local(async move {
        if let Ok(result) = rx.recv().await {
            complete(result);
        }
    });
}

pub(super) fn build_color_swatch_row(
    selected: Option<&str>,
) -> (gtk4::Widget, Rc<RefCell<Option<String>>>) {
    let selected_color = Rc::new(RefCell::new(selected.map(str::to_string)));
    let flowbox = gtk4::FlowBox::new();
    flowbox.set_max_children_per_line(8);
    flowbox.set_row_spacing(4);
    flowbox.set_column_spacing(4);
    flowbox.set_selection_mode(gtk4::SelectionMode::None);
    flowbox.set_halign(gtk4::Align::Start);
    type SwatchButtons = Rc<RefCell<Vec<(String, glib::WeakRef<gtk4::Button>)>>>;
    let buttons: SwatchButtons = Rc::default();

    for &color in SWATCH_PALETTE {
        let dot = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        dot.add_css_class("sharpr-swatch-dot");
        dot.add_css_class(&super::look::color_class(color, true));
        let button = gtk4::Button::new();
        button.add_css_class("sharpr-swatch");
        button.set_child(Some(&dot));
        button.update_property(&[gtk4::accessible::Property::Label(&format!("Color {color}"))]);
        if selected == Some(color) {
            button.add_css_class("selected");
        }
        let selected_for_click = selected_color.clone();
        let all = buttons.clone();
        let c = color.to_string();
        button.connect_clicked(move |_| {
            *selected_for_click.borrow_mut() = Some(c.clone());
            for (item_color, btn_weak) in all.borrow().iter() {
                if let Some(btn) = btn_weak.upgrade() {
                    if item_color == &c {
                        btn.add_css_class("selected");
                    } else {
                        btn.remove_css_class("selected");
                    }
                }
            }
        });
        buttons
            .borrow_mut()
            .push((color.to_string(), button.downgrade()));
        flowbox.insert(&button, -1);
    }
    (flowbox.upcast(), selected_color)
}

pub(super) fn show_new_collection_dialog<F>(
    window: gtk4::Window,
    initial_name: String,
    state: Rc<RefCell<AppState>>,
    receipt_line: crate::ui::receipt::ReceiptLine,
    refresh: F,
) where
    F: Fn() + Clone + 'static,
{
    let Ok(win) = window.downcast::<SharprWindow>() else {
        return;
    };
    let (root, body) = sheets::card(&win, "New Bench", 380);
    let name_entry = gtk4::Entry::builder()
        .placeholder_text("Bench name")
        .text(&initial_name)
        .activates_default(true)
        .build();
    let (swatches, selected_color) = build_color_swatch_row(None);
    body.append(&name_entry);
    body.append(&swatches);

    let (foot, _, create) = sheets::footer(&win, "Cancel", Some(("Create", Tone::Suggested)));
    let create = create.unwrap();
    root.append(&foot);

    let weak = win.downgrade();
    let name_clone = name_entry.clone();
    create.connect_clicked(move |_| {
        if let Some(w) = weak.upgrade() {
            w.close_sheet();
        }
        let name = name_clone.text().to_string();
        let color = selected_color.borrow().clone();
        let Some(idx) = state.borrow().library_index.clone() else {
            return;
        };
        let library_id = state
            .borrow()
            .settings
            .active_library_id
            .clone()
            .unwrap_or_default();
        let refresh = refresh.clone();
        let receipt = receipt_line.clone();
        run_collection_write(
            move || {
                idx.create_collection(&library_id, None, &name, &[], color.as_deref(), None)
                    .map_err(|e| e.to_string())
            },
            move |result| match result {
                Ok(collection) => {
                    crate::bench_event!(
                        "collection.create",
                        serde_json::json!({"id":collection.id})
                    );
                    refresh();
                    receipt.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                        "Created the bench {}",
                        collection.name
                    )));
                }
                Err(error) => receipt.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                    "Could not create the bench: {error}"
                ))),
            },
        );
    });

    let mut sheet = Sheet::new("new-bench", "New Bench", &root);
    sheet.initial_focus = Some(name_entry.upcast());
    sheet.default_button = Some(create);
    win.present_sheet(sheet);
}

pub(super) fn show_rename_collection_dialog<F>(
    window: gtk4::Window,
    id: i64,
    state: Rc<RefCell<AppState>>,
    receipt_line: crate::ui::receipt::ReceiptLine,
    refresh: F,
) where
    F: Fn() + Clone + 'static,
{
    let Ok(win) = window.downcast::<SharprWindow>() else {
        return;
    };
    let Some(idx) = state.borrow().library_index.clone() else {
        return;
    };
    let Some(collection) = idx.collection(id).ok().flatten() else {
        return;
    };

    let (root, body) = sheets::card(&win, "Rename Bench", 380);
    let name_entry = gtk4::Entry::builder()
        .text(&collection.name)
        .activates_default(true)
        .build();
    body.append(&name_entry);

    let (foot, _, save) = sheets::footer(&win, "Cancel", Some(("Save", Tone::Suggested)));
    let save = save.unwrap();
    root.append(&foot);

    let weak = win.downgrade();
    let name_clone = name_entry.clone();
    save.connect_clicked(move |_| {
        if let Some(w) = weak.upgrade() {
            w.close_sheet();
        }
        let (index, library_id) = {
            let st = state.borrow();
            (
                st.library_index.clone(),
                st.settings.active_library_id.clone(),
            )
        };
        let Some(index) = index else { return };
        let new_name = name_clone.text().to_string();
        let state_c = state.clone();
        let receipt = receipt_line.clone();
        let refresh = refresh.clone();
        let weak_win = weak.clone();
        run_collection_write(
            move || {
                crate::buckets::rename_bucket(&index, id, &new_name)?;
                crate::bench_event!("collection.rename.finish", serde_json::json!({"id":id}));
                Ok(())
            },
            move |result| match result {
                Ok(()) => {
                    refresh();
                    let active = {
                        let st = state_c.borrow();
                        st.scope == ViewScope::Collection(id)
                            && st.settings.active_library_id == library_id
                    };
                    if active {
                        if let Some(w) = weak_win.upgrade() {
                            w.refresh_current_bucket(id);
                        }
                    }
                }
                Err(error) => receipt.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                    "Could not rename the bench: {error}"
                ))),
            },
        );
    });

    let mut sheet = Sheet::new("rename-bench", "Rename Bench", &root);
    sheet.initial_focus = Some(name_entry.clone().upcast());
    sheet.default_button = Some(save);
    win.present_sheet(sheet);
    name_entry.select_region(0, -1);
}

pub(super) fn show_change_color_dialog<F>(
    window: gtk4::Window,
    id: i64,
    state: Rc<RefCell<AppState>>,
    receipt_line: crate::ui::receipt::ReceiptLine,
    refresh: F,
) where
    F: Fn() + Clone + 'static,
{
    let Ok(win) = window.downcast::<SharprWindow>() else {
        return;
    };
    let Some(idx) = state.borrow().library_index.clone() else {
        return;
    };
    let Some(collection) = idx.collection(id).ok().flatten() else {
        return;
    };

    let (root, body) = sheets::card(&win, "Change Bench Color", 360);
    let (swatches, selected_color) = build_color_swatch_row(collection.color.as_deref());
    body.append(&swatches);

    let (foot, _, save) = sheets::footer(&win, "Cancel", Some(("Save", Tone::Suggested)));
    let save = save.unwrap();
    root.append(&foot);

    let weak = win.downgrade();
    save.connect_clicked(move |_| {
        if let Some(w) = weak.upgrade() {
            w.close_sheet();
        }
        let Some(idx) = state.borrow().library_index.clone() else {
            return;
        };
        let color = selected_color.borrow().clone();
        let refresh = refresh.clone();
        let receipt = receipt_line.clone();
        run_collection_write(
            move || {
                let before = idx
                    .collection(id)
                    .map_err(|e| e.to_string())?
                    .ok_or("The bench no longer exists")?;
                idx.update_collection(
                    id,
                    &before.name,
                    &before.extra_tags,
                    color.as_deref(),
                    before.icon_name.as_deref(),
                )
                .map_err(|e| e.to_string())
            },
            move |result| match result {
                Ok(()) => {
                    crate::bench_event!("collection.color", serde_json::json!({"id":id}));
                    refresh();
                }
                Err(error) => receipt.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                    "Could not change bench color: {error}"
                ))),
            },
        );
    });

    let mut sheet = Sheet::new("bench-color", "Change Bench Color", &root);
    sheet.initial_focus = Some(save.clone().upcast());
    sheet.default_button = Some(save);
    win.present_sheet(sheet);
}
