use super::*;

#[derive(Clone, Copy, PartialEq, Default)]
pub(super) enum InlineCompare {
    #[default]
    Single,
    Split,
    SideBySide,
}
#[derive(Clone, Copy, PartialEq, Default)]
pub(super) enum CompareRef {
    #[default]
    Original,
    Previous,
}

#[derive(Default)]
pub(super) struct Inspection {
    pub mode: Cell<InlineCompare>,
    pub split: Cell<f64>,
    reference: Cell<CompareRef>,
    pub space: Cell<bool>,
    allocation: Cell<(i32, i32)>,
    pub pan: gtk4::ToggleButton,
    zoom: gtk4::Label,
    fit: gtk4::Button,
    actual: gtk4::Button,
    modes: gtk4::Box,
    buttons: Vec<gtk4::ToggleButton>,
    previous: gtk4::ToggleButton,
    compare: gtk4::Button,
    compare_label: gtk4::Label,
    pub(super) hint: gtk4::Label,
    left: gtk4::Label,
    right: gtk4::Label,
}
pub(super) fn pan_button() -> gtk4::ToggleButton {
    let pan = gtk4::ToggleButton::with_label("Pan");
    pan.set_widget_name("edit-pan-toggle");
    pan.set_focus_on_click(false);
    pan.set_tooltip_text(Some("Drag to pan (hold Space or middle-drag)"));
    pan
}
impl Inspection {
    pub fn new(controls: &ModeControls, canvas: &GuideLayer, row: &versions::Row) -> Self {
        let stage = canvas
            .parent()
            .unwrap()
            .downcast::<gtk4::Overlay>()
            .unwrap();
        let pill = |align, valign| {
            let l = gtk4::Label::new(None);
            l.set_can_target(false);
            l.set_halign(align);
            l.set_valign(valign);
            l.set_margin_top(10);
            l.set_margin_bottom(10);
            l.set_margin_start(10);
            l.set_margin_end(10);
            l.set_wrap(true);
            l.add_css_class("sharpr-keys");
            l.add_css_class("sharpr-keys-osd");
            stage.add_overlay(&l);
            l
        };
        let (compare, compare_label, _) = labelled("Compare", &crate::ui::keys::cap("<Shift>c"));
        let mut i = Self {
            pan: pan_button(),
            split: Cell::new(0.5),
            fit: plain_button("Fit", "Fit (0)"),
            actual: plain_button("100%", "Actual size (1)"),
            compare,
            compare_label,
            hint: pill(gtk4::Align::Center, gtk4::Align::End),
            left: pill(gtk4::Align::Start, gtk4::Align::Start),
            right: pill(gtk4::Align::End, gtk4::Align::Start),
            ..Default::default()
        };
        i.hint.set_visible(false);
        i.hint.set_widget_name("edit-pan-hint");
        i.modes.add_css_class("linked");
        for (name, text) in [
            ("single", "Single"),
            ("split", "Split"),
            ("sbs", "Side by Side"),
        ] {
            let b = gtk4::ToggleButton::with_label(text);
            b.set_widget_name(&format!("edit-inline-{name}"));
            b.set_focus_on_click(false);
            b.set_group(i.buttons.first());
            b.set_tooltip_text(Some(text));
            i.modes.append(&b);
            i.buttons.push(b);
        }
        i.previous.set_widget_name("edit-inline-ref");
        i.previous.set_focus_on_click(false);
        i.previous
            .set_tooltip_text(Some("Switch between the original and the previous step"));
        let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        bar.add_css_class("sharpr-edit-inspect");
        bar.append(&i.modes);
        bar.append(&i.previous);
        i.modes.set_hexpand(true);
        i.modes.set_halign(gtk4::Align::Start);
        i.modes
            .bind_property("visible", &bar, "visible")
            .sync_create()
            .build();
        let column = row.bar.parent().unwrap().downcast::<gtk4::Box>().unwrap();
        column.prepend(&bar);
        let zoom = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        zoom.add_css_class("linked");
        zoom.append(&i.pan);
        zoom.append(&i.fit);
        zoom.append(&i.actual);
        controls.center.append(&zoom);
        controls.center.append(&i.zoom);
        i.compare.set_widget_name("edit-compare-versions");
        i.compare
            .set_tooltip_text(Some("Compare versions (Shift+C)"));
        i.compare.set_focus_on_click(false);
        row.bar
            .parent()
            .unwrap()
            .downcast::<gtk4::Box>()
            .unwrap()
            .append(&i.compare);
        i
    }
}
impl Edit {
    pub(super) fn connect_inspection(self: &Rc<Self>) {
        let i = &self.inspect;
        for (button, actual) in [(&i.fit, false), (&i.actual, true)] {
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(e) = weak.upgrade() {
                    e.set_zoom(actual)
                }
            });
        }
        let weak = Rc::downgrade(self);
        i.compare.connect_clicked(move |_| {
            if let Some(e) = weak.upgrade() {
                e.compare_versions()
            }
        });
        for (button, mode) in i.buttons.iter().zip([
            InlineCompare::Single,
            InlineCompare::Split,
            InlineCompare::SideBySide,
        ]) {
            let weak = Rc::downgrade(self);
            button.connect_toggled(move |b| {
                if let Some(e) = weak.upgrade().filter(|e| b.is_active() && !e.syncing.get()) {
                    e.inspect.mode.set(mode);
                    e.sync();
                    e.canvas.queue_draw();
                }
            });
        }
        let weak = Rc::downgrade(self);
        i.previous.connect_toggled(move |b| {
            if let Some(e) = weak.upgrade().filter(|e| !e.syncing.get()) {
                e.inspect.reference.set(if b.is_active() {
                    CompareRef::Previous
                } else {
                    CompareRef::Original
                });
                e.sync();
                e.canvas.queue_draw();
            }
        });
        i.pan
            .bind_property("active", &self.tools.pan, "active")
            .bidirectional()
            .build();
        let weak = Rc::downgrade(self);
        i.pan.connect_toggled(move |_| {
            if let Some(e) = weak.upgrade() {
                e.cursor();
                e.canvas.queue_draw();
            }
        });
    }
    // A resize also changes Fit and the effective zoom. Update widgets
    // after allocation, outside the snapshot that noticed the change.
    pub(super) fn observe_size(self: &Rc<Self>) {
        let size = (self.canvas.width(), self.canvas.height());
        if self.inspect.allocation.replace(size) == size {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            let Some(edit) = weak.upgrade().filter(|e| !e.closed.get()) else {
                return;
            };
            if edit.window.upgrade().is_some_and(|w| w.height() < 760)
                && edit.tools.ai.body.is_visible()
            {
                if let Some(shape) = named(edit.root.upcast_ref(), "edit-group-shape")
                    .and_downcast::<gtk4::ToggleButton>()
                {
                    shape.set_active(false);
                }
            }
            edit.sync_inspection();
        });
    }
    pub(super) fn pane(&self) -> (f64, f64) {
        let (w, h) = canvas_size(&self.canvas);
        (
            if self.inspect.mode.get() == InlineCompare::SideBySide {
                w / 2.
            } else {
                w
            },
            h,
        )
    }
    pub(super) fn offset(&self) -> f64 {
        canvas_size(&self.canvas).0 - self.pane().0
    }
    pub(super) fn placement(&self, doc: &Doc) -> (f64, f64, f64) {
        let (x, y, s) = self
            .view(doc)
            .placement(doc.shape.get().dims(doc.base), self.pane());
        (x + self.offset(), y, s)
    }
    pub(super) fn set_zoom(&self, actual: bool) {
        let Some(d) = self.doc() else { return };
        let dims = d.shape.get().dims(d.base);
        self.opening.set(None);
        self.view.set(if actual {
            CropView::from_scale(1., (0.5, 0.5), dims, self.pane())
        } else {
            CropView::fit(dims)
        });
        self.sync_inspection();
        self.canvas.queue_draw();
    }
    fn previous(&self) -> Option<(gdk4::Paintable, String, (u32, u32))> {
        let c = self.active_stage()?;
        let stack = self.staging.borrow();
        let prev = stack.as_ref()?.previous_of(&c.id)?;
        if prev.provenance == Provenance::Original {
            return None;
        }
        Some((
            self.previews.borrow().get(&prev.id)?.clone().upcast(),
            prev.provenance.badge(),
            prev.buffer.dimensions,
        ))
    }
    pub(super) fn reference(&self, d: &Doc) -> (gdk4::Paintable, (u32, u32)) {
        if self.inspect.reference.get() == CompareRef::Previous {
            if let Some((p, _, size)) = self.previous() {
                return (p, size);
            }
        }
        d.original
            .borrow()
            .as_ref()
            .cloned()
            .unwrap_or_else(|| (d.image.borrow().clone(), d.base))
    }
    pub(super) fn sync_inspection(&self) {
        let i = &self.inspect;
        let n = self.row.listed.borrow().len();
        let doc = self.doc();
        let visible = doc.as_ref().is_some_and(|d| {
            d.changed() || n > 1 || d.differs() || d.opened.borrow().record.is_some()
        });
        i.compare.set_visible(n >= 2 && doc.is_some());
        i.compare.set_sensitive(!self.busy.get());
        let compare_text = format!("Compare {n}");
        i.compare_label.set_text(&compare_text);
        i.compare
            .update_property(&[gtk4::accessible::Property::Label(&compare_text)]);
        i.modes.set_visible(visible);

        if !visible {
            i.mode.set(InlineCompare::Single);
        }
        let prev = self.previous();
        if prev.is_none() {
            i.reference.set(CompareRef::Original);
        }
        let previous = i.reference.get() == CompareRef::Previous;
        let was = self.syncing.replace(true);
        i.buttons[i.mode.get() as usize].set_active(true);
        i.previous.set_visible(prev.is_some());
        i.previous.set_active(previous);
        i.previous.set_label(if previous {
            "vs Previous"
        } else {
            "vs Original"
        });
        self.syncing.set(was);
        let label = prev
            .filter(|_| previous)
            .map(|(_, label, _)| label)
            .unwrap_or_else(|| "Original".into());
        i.left.set_text(&label);
        self.panel.tag.set_text(&label);
        let active = self
            .active_stage()
            .map(|c| c.provenance.badge())
            .or_else(|| {
                let d = doc.as_ref()?;
                self.row
                    .listed
                    .borrow()
                    .iter()
                    .find(|c| c.shown == *d.shown.borrow())
                    .map(|c| c.label.clone())
            })
            .unwrap_or_else(|| "Edited".into());
        i.right.set_text(&active);
        for pill in [&i.left, &i.right] {
            pill.set_visible(i.mode.get() != InlineCompare::Single && !self.peek.get());
        }
        let painting = self.paint.borrow().is_some();
        if let Some(d) = doc {
            let view = self.view(&d);
            let percent = view.scale(d.shape.get().dims(d.base), self.pane()) * 100.;
            i.zoom.set_text(&format!("{percent:.0}%"));
            i.hint.set_visible(painting || view.zoom > 1.01);
            let hint = if painting {
                "Hold Space + drag or middle-drag to pan · [ ] brush size · Scroll to zoom · Enter run"
            } else {
                "Hold Space + drag or middle-drag to pan · Scroll to zoom · 0 Fit · 1 100%"
            };
            i.hint.set_text(hint);
        }
        self.cursor();
    }
    pub(super) fn near_split(&self, x: f64) -> bool {
        self.inspect.mode.get() == InlineCompare::Split
            && (x - self.inspect.split.get() * canvas_size(&self.canvas).0).abs() <= 14.
    }
    pub(super) fn panning(&self) -> bool {
        self.inspect.space.get() || self.inspect.pan.is_active()
    }
    pub(super) fn cursor(&self) {
        let cursor = || {
            if matches!(self.drag.get(), Some(Drag::Pan(_))) {
                return Some("grabbing");
            }
            if self.panning() {
                return Some("grab");
            }
            let (px, py) = self.pointer.get().unwrap_or((-100., -100.));
            if self.near_split(px) || matches!(self.drag.get(), Some(Drag::Divider(_))) {
                return Some("col-resize");
            }
            if self.paint.borrow().is_some() {
                return Some("crosshair");
            }
            let d = self.doc()?;
            if let Some(rect) = d.shape.get().rect {
                let (x, y, w, h) = self.on_canvas(&d, rect);
                let near =
                    |cx: f64, cy: f64| (px - cx).abs() <= HANDLE && (py - cy).abs() <= HANDLE;
                if near(x, y) || near(x + w, y + h) {
                    return Some("nwse-resize");
                }
                if near(x + w, y) || near(x, y + h) {
                    return Some("nesw-resize");
                }
                if (x..=x + w).contains(&px) && (y..=y + h).contains(&py) {
                    return Some("move");
                }
            }
            (self.view.get().zoom > 1.01).then_some("grab")
        };
        self.canvas.set_cursor_from_name(cursor());
    }
}

pub(super) fn fit_reference(frame: (f64, f64, f64, f64), size: (u32, u32)) -> (f64, f64, f64, f64) {
    let (x, y, w, h) = frame;
    let (rw, rh) = (f64::from(size.0), f64::from(size.1));
    let scale = (w / rw).min(h / rh);
    let (width, height) = (rw * scale, rh * scale);
    (x + (w - width) / 2., y + (h - height) / 2., width, height)
}

#[test]
fn reference_preserves_aspect_and_pan() {
    let frame = (-52., 13., 1280., 960.);
    assert_eq!(fit_reference(frame, (640, 480)), frame);
    assert_eq!(
        fit_reference((0., 0., 480., 640.), (640, 480)),
        (0., 140., 480., 360.)
    );
    assert_eq!(
        fit_reference((0., 0., 1950., 900.), (1600, 900)),
        (175., 0., 1600., 900.)
    );
}
