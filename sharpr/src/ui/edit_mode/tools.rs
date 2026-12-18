//! The groups of Edit mode's panel that work elsewhere: presets on the AI
//! server and other programs. What comes back is a version in the row.

use super::paint::Brush;
use super::*;
use crate::edit::format;
use crate::edit::mask::Mask;
use crate::edit::queue::Job;

/// A titled part of the panel that folds away.
#[derive(Clone)]
pub(super) struct Group {
    pub root: gtk4::Box,
    pub body: gtk4::Box,
    head: gtk4::ToggleButton,
}

impl Group {
    pub fn new(title: &str, name: &str, open: bool) -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        root.add_css_class("sharpr-edit-section");
        let head = gtk4::ToggleButton::new();
        head.add_css_class("flat");
        head.add_css_class("sharpr-edit-head");
        head.set_widget_name(name);
        head.set_focus_on_click(false);
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let label = gtk4::Label::new(Some(title));
        label.add_css_class("heading");
        label.set_xalign(0.0);
        label.set_hexpand(true);
        let arrow = gtk4::Image::from_icon_name("pan-end-symbolic");
        row.append(&label);
        row.append(&arrow);
        head.set_child(Some(&row));
        head.update_property(&[gtk4::accessible::Property::Label(title)]);
        let body = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        body.add_css_class("sharpr-edit-group");
        root.append(&head);
        root.append(&body);
        let shown = body.clone();
        let show = move |head: &gtk4::ToggleButton| {
            shown.set_visible(head.is_active());
            arrow.set_icon_name(Some(if head.is_active() {
                "pan-down-symbolic"
            } else {
                "pan-end-symbolic"
            }));
        };
        head.set_active(open);
        show(&head);
        head.connect_toggled(show);
        Self { root, body, head }
    }

    pub fn set_open(&self, open: bool) {
        self.head.set_active(open);
    }
}

/// In a short window only one group is open, so nothing has to be scrolled.
pub(super) fn one_at_a_time(groups: &[Group], column: &gtk4::Box) {
    for (i, group) in groups.iter().enumerate() {
        let others: Vec<_> = groups
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .map(|(_, other)| other.head.downgrade())
            .collect();
        let column = column.downgrade();
        group.head.connect_toggled(move |head| {
            let short = column
                .upgrade()
                .is_some_and(|column| column.height() > 0 && column.height() < 760);
            if head.is_active() && short {
                for other in others.iter().filter_map(|other| other.upgrade()) {
                    other.set_active(false);
                }
            }
        });
    }
}

/// What the two groups consist of.
pub(super) struct Tools {
    pub ai: Group,
    pub programs: Group,
    presets: gtk4::Box,
    listed: RefCell<Vec<(String, String, bool)>>,
    on_way: gtk4::Label,
    painting: gtk4::Box,
    paint_title: gtk4::Label,
    tools: [gtk4::ToggleButton; 2],
    size: gtk4::Label,
    paint_undo: gtk4::Button,
    paint_run: gtk4::Button,
    paint_run_label: gtk4::Label,
    open_note: gtk4::Label,
    open_end: gtk4::Button,
}

fn small_note(text: &str) -> gtk4::Label {
    let note = gtk4::Label::new(Some(text));
    note.add_css_class("sharpr-edit-note");
    note.set_wrap(true);
    note.set_xalign(0.0);
    note.set_max_width_chars(30);
    note.set_width_chars(20);
    note
}

fn wide(text: &str) -> gtk4::Button {
    let button = gtk4::Button::with_label(text);
    button.set_focus_on_click(false);
    button
}

impl Tools {
    pub fn new() -> Self {
        let ai = Group::new("AI on your server", "edit-group-ai", false);
        let presets = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        ai.body.append(&presets);
        let painting = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        painting.set_visible(false);
        let paint_title = small_note("");
        painting.append(&paint_title);
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let pair = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        pair.add_css_class("linked");
        let tools =
            [("Box", "Drag boxes (R)"), ("Brush", "Paint freely (B)")].map(|(text, tip)| {
                let button = gtk4::ToggleButton::with_label(text);
                button.set_focus_on_click(false);
                button.set_tooltip_text(Some(tip));
                pair.append(&button);
                button
            });
        tools[1].set_group(Some(&tools[0]));
        let size = gtk4::Label::new(None);
        size.add_css_class("sharpr-edit-note");
        size.add_css_class("numeric");
        size.set_hexpand(true);
        size.set_xalign(1.0);
        row.append(&pair);
        row.append(&size);
        painting.append(&row);
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        row.set_homogeneous(true);
        let paint_undo = wide("Undo");
        paint_undo.set_widget_name("edit-paint-undo");
        let cancel = wide("Cancel");
        cancel.set_widget_name("edit-paint-cancel");
        row.append(&paint_undo);
        row.append(&cancel);
        painting.append(&row);
        let (paint_run, paint_run_label, _) = labelled("Run", "Enter");
        paint_run.add_css_class("suggested-action");
        paint_run.set_widget_name("edit-paint-run");
        painting.append(&paint_run);
        ai.body.append(&painting);
        let on_way = small_note("");
        on_way.set_visible(false);
        ai.body.append(&on_way);

        let programs = Group::new("Another program", "edit-group-programs", false);
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        row.set_homogeneous(true);
        let mut others = Vec::new();
        for app in gio::AppInfo::all_for_type("image/png") {
            let id = app.id().unwrap_or_default().to_lowercase();
            if id.contains("sharpr") {
                continue;
            }
            let favourite = ["krita", "gimp"].iter().any(|name| id.contains(name));
            if favourite && row.observe_children().n_items() < 2 {
                let button = wide(
                    &app.display_name()
                        .split(' ')
                        .next()
                        .unwrap_or("Open")
                        .to_string(),
                );
                button.set_tooltip_text(Some(&format!("Open a copy in {}", app.display_name())));
                button.set_action_name(Some("edit.open-in"));
                button.set_action_target_value(Some(&app.id().unwrap_or_default().to_variant()));
                row.append(&button);
            } else {
                others.push(app);
            }
        }
        let menu = gio::Menu::new();
        for app in others {
            let item = gio::MenuItem::new(Some(&app.display_name()), None);
            let id = app.id().unwrap_or_default();
            item.set_action_and_target_value(Some("edit.open-in"), Some(&id.to_variant()));
            menu.append_item(&item);
        }
        let more = gtk4::MenuButton::new();
        more.set_label("Other");
        more.set_focus_on_click(false);
        more.set_menu_model(Some(&menu));
        if let Some(popover) = more.popover() {
            popover.set_has_arrow(false);
        }
        more.set_visible(menu.n_items() > 0);
        row.append(&more);
        programs.body.append(&row);
        let open_note = small_note("");
        programs.body.append(&open_note);
        let open_end = wide("Done with it");
        open_end.set_widget_name("edit-open-end");
        open_end.set_tooltip_text(Some("Stop waiting for that program. Its versions stay"));
        open_end.set_visible(false);
        programs.body.append(&open_end);
        let add = wide("Add a file…");
        add.set_widget_name("edit-add-file");
        add.set_tooltip_text(Some("A picture made elsewhere, as a version of this one"));
        programs.body.append(&add);
        Self {
            ai,
            programs,
            presets,
            listed: RefCell::default(),
            on_way,
            painting,
            paint_title,
            tools,
            size,
            paint_undo,
            paint_run,
            paint_run_label,
            open_note,
            open_end,
        }
    }
}

impl Edit {
    pub(super) fn connect_tools(self: &Rc<Self>) {
        let tools = &self.tools;
        let button = |name: &str| {
            named(self.root.upcast_ref(), name)
                .and_downcast::<gtk4::Button>()
                .expect("the panel has this button")
        };
        let click = |button: &gtk4::Button, run: fn(&Rc<Edit>)| {
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(edit) = weak.upgrade() {
                    run(&edit);
                }
            });
        };
        click(&tools.paint_undo, |e| {
            e.paint_with(|paint| drop(paint.ops.pop()));
        });
        click(&button("edit-paint-cancel"), |e| e.stop_paint());
        click(&tools.paint_run, |e| e.run_paint());
        click(&button("edit-add-file"), |e| e.choose_file());
        click(&tools.open_end, |e| e.end_open());
        for (toggle, brush) in tools.tools.iter().zip([Brush::Box, Brush::Brush]) {
            let weak = Rc::downgrade(self);
            toggle.connect_toggled(move |toggle| {
                let edit = weak.upgrade().filter(|e| !e.syncing.get());
                if let Some(edit) = edit.filter(|_| toggle.is_active()) {
                    edit.paint_with(|paint| paint.brush = brush);
                }
            });
        }
        let drop = gtk4::DropTarget::new(gdk4::FileList::static_type(), gdk4::DragAction::COPY);
        let weak = Rc::downgrade(self);
        drop.connect_drop(move |_, value, _, _| {
            let (Some(edit), Ok(files)) = (weak.upgrade(), value.get::<gdk4::FileList>()) else {
                return false;
            };
            if edit.editable().is_none() {
                return false;
            }
            edit.add_files(files.files().iter().filter_map(|f| f.path()).collect());
            true
        });
        self.root.add_controller(drop);
    }

    pub(super) fn sync_tools(self: &Rc<Self>) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let presets = window.comfy_presets_shown();
        if *self.tools.listed.borrow() != presets || self.tools.presets.first_child().is_none() {
            self.list_presets(presets);
        }
        let ready = self.editable().is_some();
        let painting = self.paint.borrow().is_some();
        self.tools.presets.set_sensitive(ready);
        self.tools.presets.set_visible(!painting);
        self.tools.programs.body.set_sensitive(ready && !painting);
        let jobs = window.ai_jobs_of(&self.path());
        self.tools.on_way.set_visible(!jobs.is_empty());
        self.tools.on_way.set_text(&match jobs.as_slice() {
            [one] => format!("{one} is on its way. You can go on meanwhile."),
            many => format!("{} results are on their way.", many.len()),
        });
        let open = self.doc().and_then(|doc| {
            let opened = doc.opened.borrow();
            let record = opened.record.as_ref()?;
            record.handoffs.last().map(|h| h.program.clone())
        });
        self.tools.open_end.set_visible(open.is_some());
        self.tools.open_note.set_text(&match open {
            Some(program) => format!(
                "Open in {program}. Save or export it there as PNG over the same file and it \
                 becomes a version here. A file can also be dropped here."
            ),
            None => "Opens a copy. What you save there becomes a version here.".into(),
        });
        self.sync_paint();
    }

    fn list_presets(self: &Rc<Self>, presets: Vec<(String, String, bool)>) {
        let list = &self.tools.presets;
        while let Some(old) = list.first_child() {
            list.remove(&old);
        }
        if presets.is_empty() {
            list.append(&small_note(
                "No presets yet. Set up the AI server in Preferences.",
            ));
        }
        for (id, label, paints) in &presets {
            let text = if *paints {
                format!("{label}…")
            } else {
                label.clone()
            };
            let button = wide(&text);
            button.set_widget_name(&format!("edit-ai-{id}"));
            let (weak, id, label, paints) =
                (Rc::downgrade(self), id.clone(), label.clone(), *paints);
            button.connect_clicked(move |_| {
                let Some(edit) = weak.upgrade() else { return };
                if paints {
                    edit.start_paint(&id, &label);
                } else {
                    edit.ask_ai(&id, &label, None);
                }
            });
            list.append(&button);
        }
        self.tools.listed.replace(presets);
    }

    pub(super) fn sync_paint(&self) {
        let tools = &self.tools;
        let paint = self.paint.borrow();
        tools.painting.set_visible(paint.is_some());
        let Some(paint) = paint.as_ref() else { return };
        let was = self.syncing.replace(true);
        tools
            .paint_title
            .set_text(&format!("{}: paint over what should change.", paint.label));
        let brush = paint.brush == Brush::Brush;
        tools.tools[usize::from(brush)].set_active(true);
        tools.size.set_text(&if brush {
            format!("Size {}  [ ]", paint.radius.round())
        } else {
            String::new()
        });
        tools.paint_undo.set_sensitive(!paint.ops.is_empty());
        tools.paint_run.set_sensitive(!paint.ops.is_empty());
        tools.paint_run_label.set_text(&paint.label);
        self.syncing.set(was);
    }

    /// Queues `preset` for what the canvas shows.
    pub(super) fn ask_ai(self: &Rc<Self>, preset: &str, label: &str, mask: Option<Mask>) -> bool {
        let (Some(doc), Some(window)) = (self.editable(), self.window.upgrade()) else {
            return false;
        };
        let job = Job {
            id: 0,
            path: self.path(),
            preset: preset.into(),
            label: label.into(),
            canvas: Some((doc.opened.borrow().base_hash.clone(), doc.recipe())),
            mask,
            batch: None,
        };
        let added = window.queue_ai(vec![job]) > 0;
        self.sync();
        added
    }

    /// Opens a copy of what the canvas shows in the program `id`.
    pub(super) fn open_in(self: &Rc<Self>, id: &str) {
        let Some(doc) = self.editable() else { return };
        let app = gio::AppInfo::all_for_type("image/png")
            .into_iter()
            .find(|app| app.id().is_some_and(|known| known == id));
        let Some(app) = app else {
            self.say("That program isn't installed any more");
            return;
        };
        let program = app.display_name().to_string();
        let (base, hash) = {
            let opened = doc.opened.borrow();
            (opened.base.clone(), opened.base_hash.clone())
        };
        let recipe = doc.recipe();
        let target = Arc::new(Mutex::new(None));
        let made = target.clone();
        self.change_versions(
            move |vault, path| {
                let source = std::fs::read(&base)?;
                if crate::edit::vault::hash_bytes(&source) != hash {
                    return Err(SaveError::Changed);
                }
                let image = recipe.render(&format::decode(&source)?)?;
                let png = format::png_like(&source, &image)?;
                let copy = vault.hand_off(path, &program, &png)?;
                *made.lock().unwrap_or_else(|e| e.into_inner()) = Some(copy);
                vault.begin(path)
            },
            move |edit, record| {
                edit.take_record(record);
                let copy = target.lock().unwrap_or_else(|e| e.into_inner()).take();
                let (Some(copy), Some(window)) = (copy, edit.window.upgrade()) else {
                    return;
                };
                window.watch_open_copies();
                let file = gio::File::for_path(copy);
                if let Err(error) = app.launch(&[file], gio::AppLaunchContext::NONE) {
                    edit.say(&format!("{} didn't start: {error}", app.display_name()));
                }
            },
        );
    }

    fn end_open(self: &Rc<Self>) {
        let record = self
            .doc()
            .and_then(|doc| doc.opened.borrow().record.as_ref().map(|r| r.id.clone()));
        let Some(id) = record else { return };
        self.change_versions(
            move |vault, _| vault.end_handoffs(&id),
            |edit, record| edit.take_record(record),
        );
    }

    fn choose_file(self: &Rc<Self>) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let images = gtk4::FileFilter::new();
        images.set_name(Some("Pictures"));
        images.add_mime_type("image/*");
        let filters = gio::ListStore::new::<gtk4::FileFilter>();
        filters.append(&images);
        let chooser = gtk4::FileDialog::builder()
            .title(format!("Add a version of {}", file_name(&self.path())))
            .accept_label("Add")
            .modal(true)
            .filters(&filters)
            .build();
        if let Some(folder) = glib::user_special_dir(glib::UserDirectory::Downloads) {
            chooser.set_initial_folder(Some(&gio::File::for_path(folder)));
        }
        let (weak, asked) = (Rc::downgrade(self), self.path());
        chooser.open(Some(&window), None::<&gio::Cancellable>, move |result| {
            let Some(edit) = weak.upgrade().filter(|e| !e.closed.get()) else {
                return;
            };
            let Some(file) = result.ok().and_then(|file| file.path()) else {
                return;
            };
            if edit.path() == asked && edit.editable().is_some() {
                edit.add_files(vec![file]);
            }
        });
    }
}

impl EditSession {
    /// The list of presets may have changed, or what is in the queue.
    pub fn sync(&self) {
        if !self.0.closed.get() {
            self.0.sync();
        }
    }

    /// Opens the painting for `preset` once the picture is there.
    pub fn paint(&self, preset: &str, label: &str) {
        let edit = &self.0;
        edit.tools.ai.set_open(true);
        if edit.doc().is_some() {
            edit.start_paint(preset, label);
        } else {
            edit.paint_next.replace(Some((preset.into(), label.into())));
        }
    }
}
