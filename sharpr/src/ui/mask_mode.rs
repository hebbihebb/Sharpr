//! Mask Mode overlay for mask-requiring ComfyUI presets (D59).
//!
//! Follows the exact darkroom restraint of `crop_mode`: replaces only the
//! viewer's top bar with `CLEAN`, a `Box | Brush` toggle, `Undo`, `Clear`,
//! `Cancel Esc`, and `Run Enter`. Stores vector boxes/brush strokes in full
//! image pixel coordinates so zoom & pan stay razor-sharp, then rasterizes an
//! exact full-resolution grayscale mask when Run is triggered.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::subclass::prelude::*;

use crate::comfy::Preset;
use crate::ui::crop_mode::PREVIEW_EDGE;
use crate::ui::crop_view::CropView;
use crate::ui::guide_layer::GuideLayer;
use crate::ui::window::SharprWindow;

const ZOOM_STEP: f64 = 1.1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskTool {
    Box,
    Brush,
}

/// One user masking stroke in full-resolution image pixel coordinates.
#[derive(Clone, Debug, PartialEq)]
pub enum MaskOp {
    Rect {
        x0: f64,
        y0: f64,
        x1: f64,
        y1: f64,
    },
    Brush {
        radius: f64,
        points: Vec<(f64, f64)>,
    },
}

#[derive(Clone)]
enum ActiveDrag {
    Rect {
        start: (f64, f64),
        current: (f64, f64),
    },
    Brush {
        radius: f64,
        points: Vec<(f64, f64)>,
    },
    Pan(CropView),
}

struct MaskState {
    dims: (u32, u32),
    tool: Cell<MaskTool>,
    brush_radius: Cell<f64>,
    ops: RefCell<Vec<MaskOp>>,
    drag: RefCell<Option<ActiveDrag>>,
    view: Cell<CropView>,
    image: RefCell<gdk4::Paintable>,
    pointer: Cell<Option<(f64, f64)>>,
}

impl MaskState {
    fn view(&self, size: (f64, f64)) -> CropView {
        if size.0 <= 0.0 || size.1 <= 0.0 {
            return self.view.get();
        }
        let v = self.view.get().clamped(self.dims, size);
        self.view.set(v);
        v
    }

    fn screen_to_image(&self, size: (f64, f64), sx: f64, sy: f64) -> (f64, f64) {
        let (ox, oy, scale) = self.view(size).placement(self.dims, size);
        if scale <= 0.0 {
            return (0.0, 0.0);
        }
        let ix = ((sx - ox) / scale).clamp(0.0, f64::from(self.dims.0));
        let iy = ((sy - oy) / scale).clamp(0.0, f64::from(self.dims.1));
        (ix, iy)
    }
}

/// Handle stored on `SharprWindow` while Mask Mode is open.
#[derive(Clone)]
pub struct MaskSession {
    close: Rc<dyn Fn()>,
    run: Rc<dyn Fn()>,
    undo: Rc<dyn Fn()>,
    set_tool: Rc<dyn Fn(MaskTool)>,
    adjust_radius: Rc<dyn Fn(f64)>,
}

impl MaskSession {
    pub fn close(&self) {
        (self.close)();
    }
    pub fn run(&self) {
        (self.run)();
    }
    pub fn undo(&self) {
        (self.undo)();
    }
    pub fn set_tool(&self, tool: MaskTool) {
        (self.set_tool)(tool);
    }
    pub fn adjust_radius(&self, delta: f64) {
        (self.adjust_radius)(delta);
    }
}

/// Starts Mask Mode for `source` and dispatches `preset` once the user confirms.
pub fn start(
    window: &SharprWindow,
    preset: Preset,
    source: PathBuf,
    workbench_dir: PathBuf,
    workbench_id: Option<i64>,
    outside_workbench: bool,
) {
    if !window.allow_file_paths([source.as_path()]) {
        return;
    }
    let Some(viewer) = window.imp_viewer() else {
        return;
    };
    let shown = (viewer.current_path().as_ref() == Some(&source))
        .then(|| viewer.imp().picture.paintable())
        .flatten();
    let need_preview = shown.is_none();
    let request = window.imp().mask_request.get().wrapping_add(1);
    window.imp().mask_request.set(request);
    let viewing = viewer.current_path();

    type Prepared = ((u32, u32), (u64, i64), Option<gdk4::Texture>);
    let (tx, rx) = async_channel::bounded::<Result<Prepared, String>>(1);
    let source_worker = source.clone();
    std::thread::spawn(move || {
        let result = (|| {
            let stamp = std::fs::metadata(&source_worker)
                .map(|m| crate::fingerprint::file_stamp(&m))
                .map_err(|e| e.to_string())?;
            let dims = crate::export::oriented_source_dimensions(&source_worker)
                .map_err(|e| e.to_string())?;
            let preview = if need_preview {
                let img =
                    crate::export::decode_oriented(&source_worker).map_err(|e| e.to_string())?;
                let resized = if img.width().max(img.height()) > PREVIEW_EDGE {
                    img.thumbnail(PREVIEW_EDGE, PREVIEW_EDGE)
                } else {
                    img
                };
                let rgba = resized.to_rgba8();
                let (w, h) = rgba.dimensions();
                let bytes = gtk4::glib::Bytes::from_owned(rgba.into_raw());
                Some(gdk4::MemoryTexture::new(
                    w as i32,
                    h as i32,
                    gdk4::MemoryFormat::R8g8b8a8,
                    &bytes,
                    (w * 4) as usize,
                ))
            } else {
                None
            };
            Ok((dims, stamp, preview.map(|t| t.upcast::<gdk4::Texture>())))
        })();
        let _ = tx.send_blocking(result);
    });

    let weak_win = window.downgrade();
    gtk4::glib::MainContext::default().spawn_local(async move {
        let Ok(res) = rx.recv().await else { return };
        let Some(win) = weak_win.upgrade() else {
            return;
        };
        if win.imp().mask_request.get() != request {
            return;
        }
        let moved_on = win.imp_viewer().is_none_or(|v| v.current_path() != viewing);
        if moved_on || win.mask_session().is_some() || win.crop_session().is_some() {
            return;
        }
        match res {
            Ok((dims, stamp, tex)) => {
                let paintable: gdk4::Paintable = if let Some(t) = tex {
                    t.upcast()
                } else if let Some(p) = shown {
                    p
                } else {
                    return;
                };
                open(
                    &win,
                    preset,
                    source,
                    stamp,
                    workbench_dir,
                    workbench_id,
                    outside_workbench,
                    dims,
                    paintable,
                );
            }
            Err(err) => {
                let receipt = crate::ui::receipt::Receipt::new(&format!(
                    "Could not open image for masking: {err}"
                ));
                if let Some(line) = win.imp().receipt_line.borrow().as_ref() {
                    line.add_receipt(receipt);
                }
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn open(
    window: &SharprWindow,
    preset: Preset,
    source: PathBuf,
    source_stamp: (u64, i64),
    workbench_dir: PathBuf,
    workbench_id: Option<i64>,
    outside_workbench: bool,
    dims: (u32, u32),
    paintable: gdk4::Paintable,
) {
    let Some(viewer) = window.imp_viewer() else {
        return;
    };

    let state = Rc::new(MaskState {
        dims,
        tool: Cell::new(MaskTool::Box),
        brush_radius: Cell::new((f64::from(dims.0.max(dims.1)) * 0.012).clamp(16.0, 64.0)),
        ops: RefCell::new(Vec::new()),
        drag: RefCell::new(None),
        view: Cell::new(CropView::fit(dims)),
        image: RefCell::new(paintable),
        pointer: Cell::new(None),
    });

    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    root.add_css_class("background");
    root.set_focusable(true);

    let stage = gtk4::Overlay::new();
    stage.set_vexpand(true);
    stage.add_css_class("sharpr-canvas");
    let canvas = GuideLayer::default();
    stage.set_child(Some(&canvas));
    root.append(&stage);

    let controls = crate::ui::window::mode_header::ModeControls::new();
    controls.start.append(&crate::ui::look::mode_word("CLEAN"));

    let tools = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    tools.add_css_class("linked");
    let box_btn = gtk4::ToggleButton::with_label("Box");
    let brush_btn = gtk4::ToggleButton::with_label("Brush");
    brush_btn.set_group(Some(&box_btn));
    box_btn.set_active(true);
    box_btn.set_tooltip_text(Some("Drag a rectangle mask (R)"));
    brush_btn.set_tooltip_text(Some("Paint freehand mask strokes (B)"));
    tools.append(&box_btn);
    tools.append(&brush_btn);
    controls.start.append(&tools);

    let status_lbl = gtk4::Label::new(Some(&preset.label));
    status_lbl.add_css_class("dim-label");
    status_lbl.add_css_class("numeric");
    controls.center.append(&status_lbl);

    let undo_btn = gtk4::Button::with_label("Undo");
    undo_btn.add_css_class("flat");
    undo_btn.set_sensitive(false);
    undo_btn.set_tooltip_text(Some("Undo last mask stroke (Ctrl+Z)"));
    controls.end.append(&undo_btn);

    let clear_btn = gtk4::Button::with_label("Clear");
    clear_btn.add_css_class("flat");
    clear_btn.set_sensitive(false);
    controls.end.append(&clear_btn);

    let cancel_btn = crate::ui::look::key_button("Cancel", "Esc");
    cancel_btn.add_css_class("flat");
    controls.end.append(&cancel_btn);

    let run_btn = crate::ui::look::key_button("Run", "Enter");
    run_btn.add_css_class("suggested-action");
    run_btn.set_sensitive(false);
    run_btn.set_tooltip_text(Some("Draw a mask over the logo or text first"));
    controls.end.append(&run_btn);

    let hints = gtk4::Label::new(None);
    hints.set_markup(
        "drag to mask · middle-drag to pan · scroll to zoom   <b>R</b> box · <b>B</b> brush · <b>[ ]</b> size · <b>Ctrl+Z</b> undo",
    );
    hints.add_css_class("sharpr-keys");
    hints.add_css_class("sharpr-keys-osd");
    hints.set_halign(gtk4::Align::Center);
    hints.set_valign(gtk4::Align::End);
    hints.set_margin_bottom(12);
    hints.set_can_target(false);
    stage.add_overlay(&hints);

    let sync_ui: Rc<dyn Fn()> = {
        let state = state.clone();
        let undo_btn = undo_btn.clone();
        let clear_btn = clear_btn.clone();
        let run_btn = run_btn.clone();
        let status_lbl = status_lbl.clone();
        let preset_label = preset.label.clone();
        Rc::new(move || {
            let count = state.ops.borrow().len();
            let has_mask = count > 0;
            undo_btn.set_sensitive(has_mask);
            clear_btn.set_sensitive(has_mask);
            run_btn.set_sensitive(has_mask);
            if has_mask {
                run_btn.set_tooltip_text(Some("Run ComfyUI removal on masked region (Enter)"));
            } else {
                run_btn.set_tooltip_text(Some("Draw a mask over the logo or text first"));
            }
            let tool_text = match state.tool.get() {
                MaskTool::Box => "Box".to_string(),
                MaskTool::Brush => format!("Brush {}px", state.brush_radius.get().round() as u32),
            };
            status_lbl.set_text(&format!("{preset_label} · {tool_text} · {count} region(s)"));
        })
    };
    sync_ui();

    // Draw image + red translucent mask strokes + active brush cursor preview.
    {
        let state = state.clone();
        let canvas_draw = canvas.clone();
        canvas.set_draw(move |snapshot| {
            let w = f64::from(canvas_draw.width());
            let h = f64::from(canvas_draw.height());
            if w <= 0.0 || h <= 0.0 {
                return;
            }
            let size = (w, h);
            let (ox, oy, scale) = state.view(size).placement(state.dims, size);
            let iw = f64::from(state.dims.0) * scale;
            let ih = f64::from(state.dims.1) * scale;

            snapshot.save();
            snapshot.translate(&gtk4::graphene::Point::new(ox as f32, oy as f32));
            state.image.borrow().snapshot(snapshot, iw, ih);
            snapshot.restore();

            let fill = gdk4::RGBA::new(0.92, 0.25, 0.25, 0.42);
            let stroke = gdk4::RGBA::new(1.0, 0.55, 0.55, 0.85);

            let draw_op = |op: &MaskOp| match op {
                MaskOp::Rect { x0, y0, x1, y1 } => {
                    let rx = ox + x0.min(*x1) * scale;
                    let ry = oy + y0.min(*y1) * scale;
                    let rw = (x1 - x0).abs() * scale;
                    let rh = (y1 - y0).abs() * scale;
                    if rw >= 1.0 && rh >= 1.0 {
                        let rect =
                            gtk4::graphene::Rect::new(rx as f32, ry as f32, rw as f32, rh as f32);
                        snapshot.append_color(&fill, &rect);
                        let rounded = gtk4::gsk::RoundedRect::from_rect(rect, 0.0);
                        snapshot.append_border(&rounded, &[1.0; 4], &[stroke; 4]);
                    }
                }
                MaskOp::Brush { radius, points } => {
                    let r_scr = (radius * scale).max(2.0) as f32;
                    for &(px, py) in points {
                        let cx = (ox + px * scale) as f32;
                        let cy = (oy + py * scale) as f32;
                        let rect = gtk4::graphene::Rect::new(
                            cx - r_scr,
                            cy - r_scr,
                            r_scr * 2.0,
                            r_scr * 2.0,
                        );
                        let rounded = gtk4::gsk::RoundedRect::from_rect(rect, r_scr);
                        snapshot.push_rounded_clip(&rounded);
                        snapshot.append_color(&fill, &rect);
                        snapshot.pop();
                    }
                }
            };

            for op in state.ops.borrow().iter() {
                draw_op(op);
            }
            if let Some(drag) = state.drag.borrow().as_ref() {
                match drag {
                    ActiveDrag::Rect { start, current } => {
                        draw_op(&MaskOp::Rect {
                            x0: start.0,
                            y0: start.1,
                            x1: current.0,
                            y1: current.1,
                        });
                    }
                    ActiveDrag::Brush { radius, points } => {
                        draw_op(&MaskOp::Brush {
                            radius: *radius,
                            points: points.clone(),
                        });
                    }
                    ActiveDrag::Pan(_) => {}
                }
            }

            if state.tool.get() == MaskTool::Brush {
                if let Some((px, py)) = state.pointer.get() {
                    let r_scr = (state.brush_radius.get() * scale).max(2.0) as f32;
                    let rect = gtk4::graphene::Rect::new(
                        px as f32 - r_scr,
                        py as f32 - r_scr,
                        r_scr * 2.0,
                        r_scr * 2.0,
                    );
                    let rounded = gtk4::gsk::RoundedRect::from_rect(rect, r_scr);
                    snapshot.append_border(&rounded, &[1.5; 4], &[stroke; 4]);
                }
            }
        });
    }

    // Motion tracker for pointer-anchored zoom & brush cursor ring
    let motion = gtk4::EventControllerMotion::new();
    {
        let state = state.clone();
        let canvas = canvas.clone();
        motion.connect_motion(move |_, x, y| {
            state.pointer.set(Some((x, y)));
            if state.tool.get() == MaskTool::Brush {
                canvas.queue_draw();
            }
        });
    }
    {
        let state = state.clone();
        let canvas = canvas.clone();
        motion.connect_leave(move |_| {
            state.pointer.set(None);
            if state.tool.get() == MaskTool::Brush {
                canvas.queue_draw();
            }
        });
    }
    canvas.add_controller(motion);

    // Primary drag: Box or Brush drawing
    let draw_drag = gtk4::GestureDrag::new();
    draw_drag.set_button(1);
    {
        let state = state.clone();
        let canvas = canvas.clone();
        draw_drag.connect_drag_begin(move |_, sx, sy| {
            let size = (f64::from(canvas.width()), f64::from(canvas.height()));
            let pt = state.screen_to_image(size, sx, sy);
            let drag = match state.tool.get() {
                MaskTool::Box => ActiveDrag::Rect {
                    start: pt,
                    current: pt,
                },
                MaskTool::Brush => ActiveDrag::Brush {
                    radius: state.brush_radius.get(),
                    points: vec![pt],
                },
            };
            *state.drag.borrow_mut() = Some(drag);
            canvas.queue_draw();
        });
    }
    {
        let state = state.clone();
        let canvas = canvas.clone();
        draw_drag.connect_drag_update(move |gesture, ox, oy| {
            let Some((sx, sy)) = gesture.start_point() else {
                return;
            };
            let size = (f64::from(canvas.width()), f64::from(canvas.height()));
            let pt = state.screen_to_image(size, sx + ox, sy + oy);
            if let Some(drag) = state.drag.borrow_mut().as_mut() {
                match drag {
                    ActiveDrag::Rect { current, .. } => *current = pt,
                    ActiveDrag::Brush { radius, points } => {
                        if let Some(&last) = points.last() {
                            let dx = pt.0 - last.0;
                            let dy = pt.1 - last.1;
                            let dist = dx.hypot(dy);
                            let step = (*radius * 0.35).max(2.0);
                            if dist >= step {
                                let steps = (dist / step).ceil() as usize;
                                for i in 1..=steps {
                                    let t = i as f64 / steps as f64;
                                    points.push((last.0 + dx * t, last.1 + dy * t));
                                }
                            }
                        } else {
                            points.push(pt);
                        }
                    }
                    ActiveDrag::Pan(_) => {}
                }
            }
            canvas.queue_draw();
        });
    }
    {
        let state = state.clone();
        let canvas = canvas.clone();
        let sync_ui = sync_ui.clone();
        draw_drag.connect_drag_end(move |_, _, _| {
            let finished = state.drag.borrow_mut().take();
            match finished {
                Some(ActiveDrag::Rect { start, current }) => {
                    if (current.0 - start.0).abs() >= 3.0 && (current.1 - start.1).abs() >= 3.0 {
                        state.ops.borrow_mut().push(MaskOp::Rect {
                            x0: start.0.min(current.0),
                            y0: start.1.min(current.1),
                            x1: start.0.max(current.0),
                            y1: start.1.max(current.1),
                        });
                    }
                }
                Some(ActiveDrag::Brush { radius, points }) if !points.is_empty() => {
                    state
                        .ops
                        .borrow_mut()
                        .push(MaskOp::Brush { radius, points });
                }
                _ => {}
            }
            sync_ui();
            canvas.queue_draw();
        });
    }
    canvas.add_controller(draw_drag);

    // Middle-button drag: pan
    let pan_drag = gtk4::GestureDrag::new();
    pan_drag.set_button(2);
    {
        let state = state.clone();
        let canvas = canvas.clone();
        pan_drag.connect_drag_begin(move |_, _, _| {
            let size = (f64::from(canvas.width()), f64::from(canvas.height()));
            *state.drag.borrow_mut() = Some(ActiveDrag::Pan(state.view(size)));
        });
    }
    {
        let state = state.clone();
        let canvas = canvas.clone();
        pan_drag.connect_drag_update(move |_, dx, dy| {
            let size = (f64::from(canvas.width()), f64::from(canvas.height()));
            if let Some(ActiveDrag::Pan(start_view)) = *state.drag.borrow() {
                state.view.set(start_view.panned(dx, dy, state.dims, size));
                canvas.queue_draw();
            }
        });
    }
    {
        let state = state.clone();
        pan_drag.connect_drag_end(move |_, _, _| {
            *state.drag.borrow_mut() = None;
        });
    }
    canvas.add_controller(pan_drag);

    // Scroll to zoom at pointer
    let scroll = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
    {
        let state = state.clone();
        let canvas = canvas.clone();
        scroll.connect_scroll(move |_, _, dy| {
            let size = (f64::from(canvas.width()), f64::from(canvas.height()));
            let at = state.pointer.get().unwrap_or((size.0 / 2.0, size.1 / 2.0));
            let factor = if dy < 0.0 { ZOOM_STEP } else { 1.0 / ZOOM_STEP };
            let next = state.view(size).zoomed_at(factor, at, state.dims, size);
            state.view.set(next);
            canvas.queue_draw();
            gtk4::glib::Propagation::Stop
        });
    }
    canvas.add_controller(scroll);

    // Panel hide / restore (identical to crop_mode)
    let from_table = window.table_active();
    let panels = (!from_table).then(|| window.hide_side_panels());
    if from_table {
        window.show_table_crop();
    }

    let close: Rc<dyn Fn()> = {
        let window = window.downgrade();
        let root = root.clone();
        let viewer = viewer.clone();
        Rc::new(move || {
            if root.parent().is_none() {
                return;
            }
            viewer.set_crop_open(false);
            viewer.imp().overlay.remove_overlay(&root);
            if let Some(win) = window.upgrade() {
                win.set_mask_session(None);
                if let Some(panels) = panels {
                    win.set_mode_header(None);
                    win.restore_side_panels(panels);
                } else {
                    win.return_from_table_crop();
                }
            }
        })
    };

    let run: Rc<dyn Fn()> = {
        let window = window.downgrade();
        let state = state.clone();
        let close = close.clone();
        let preset = preset.clone();
        let source = source.clone();
        let workbench_dir = workbench_dir.clone();
        Rc::new(move || {
            let ops = state.ops.borrow().clone();
            if ops.is_empty() {
                return;
            }
            let dims = state.dims;
            close();
            if let Some(win) = window.upgrade() {
                win.dispatch_comfy_job(
                    preset.clone(),
                    source.clone(),
                    Some(crate::ui::window::comfy_controller::PendingMask {
                        ops,
                        dims,
                        source_stamp,
                    }),
                    workbench_dir.clone(),
                    workbench_id,
                    outside_workbench,
                );
            }
        })
    };

    let undo: Rc<dyn Fn()> = {
        let state = state.clone();
        let canvas = canvas.clone();
        let sync_ui = sync_ui.clone();
        Rc::new(move || {
            state.ops.borrow_mut().pop();
            sync_ui();
            canvas.queue_draw();
        })
    };

    let set_tool: Rc<dyn Fn(MaskTool)> = {
        let box_btn = box_btn.clone();
        let brush_btn = brush_btn.clone();
        Rc::new(move |tool| match tool {
            MaskTool::Box => box_btn.set_active(true),
            MaskTool::Brush => brush_btn.set_active(true),
        })
    };

    let adjust_radius: Rc<dyn Fn(f64)> = {
        let state = state.clone();
        let canvas = canvas.clone();
        let sync_ui = sync_ui.clone();
        Rc::new(move |delta| {
            let next = (state.brush_radius.get() + delta).clamp(8.0, 200.0);
            state.brush_radius.set(next);
            sync_ui();
            canvas.queue_draw();
        })
    };

    {
        let state = state.clone();
        let canvas = canvas.clone();
        let sync_ui = sync_ui.clone();
        box_btn.connect_toggled(move |b| {
            if b.is_active() {
                state.tool.set(MaskTool::Box);
                sync_ui();
                canvas.queue_draw();
            }
        });
    }
    {
        let state = state.clone();
        let canvas = canvas.clone();
        let sync_ui = sync_ui.clone();
        brush_btn.connect_toggled(move |b| {
            if b.is_active() {
                state.tool.set(MaskTool::Brush);
                sync_ui();
                canvas.queue_draw();
            }
        });
    }
    {
        let undo = undo.clone();
        undo_btn.connect_clicked(move |_| undo());
    }
    {
        let state = state.clone();
        let canvas = canvas.clone();
        let sync_ui = sync_ui.clone();
        clear_btn.connect_clicked(move |_| {
            state.ops.borrow_mut().clear();
            sync_ui();
            canvas.queue_draw();
        });
    }
    {
        let close = close.clone();
        cancel_btn.connect_clicked(move |_| close());
    }
    {
        let run = run.clone();
        run_btn.connect_clicked(move |_| run());
    }

    viewer.set_crop_open(true);
    viewer.imp().overlay.add_overlay(&root);
    window.set_mode_header(Some(&controls));
    window.set_mask_session(Some(MaskSession {
        close,
        run,
        undo,
        set_tool,
        adjust_radius,
    }));
    root.grab_focus();
}

/// Rasterizes vector mask operations into a full-resolution grayscale mask
/// (`0` = untouched, `255` = remove).
pub fn rasterize_mask(ops: &[MaskOp], width: u32, height: u32) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let mut mask = vec![0u8; w.saturating_mul(h)];
    for op in ops {
        match op {
            MaskOp::Rect { x0, y0, x1, y1 } => {
                let lx = (x0.min(*x1).floor().max(0.0) as usize).min(w);
                let rx = (x0.max(*x1).ceil().max(0.0) as usize).min(w);
                let ty = (y0.min(*y1).floor().max(0.0) as usize).min(h);
                let by = (y0.max(*y1).ceil().max(0.0) as usize).min(h);
                for y in ty..by {
                    mask[y * w + lx..y * w + rx].fill(255);
                }
            }
            MaskOp::Brush { radius, points } => {
                let r = radius.max(1.0);
                let r2 = r * r;
                let ri = r.ceil() as isize;
                for &(px, py) in points {
                    let cx = px.round() as isize;
                    let cy = py.round() as isize;
                    let ty = (cy - ri).max(0) as usize;
                    let by = ((cy + ri + 1) as usize).min(h);
                    let lx = (cx - ri).max(0) as usize;
                    let rx = ((cx + ri + 1) as usize).min(w);
                    for y in ty..by {
                        let dy = y as f64 - py;
                        let dy2 = dy * dy;
                        let row = &mut mask[y * w..(y + 1) * w];
                        for (x, cell) in row.iter_mut().enumerate().take(rx).skip(lx) {
                            let dx = x as f64 - px;
                            if dx * dx + dy2 <= r2 {
                                *cell = 255;
                            }
                        }
                    }
                }
            }
        }
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rasterize_mask_handles_box_and_brush_ops_accurately() {
        let ops = vec![
            MaskOp::Rect {
                x0: 10.0,
                y0: 20.0,
                x1: 30.0,
                y1: 40.0,
            },
            MaskOp::Brush {
                radius: 5.0,
                points: vec![(50.0, 50.0)],
            },
        ];
        let mask = rasterize_mask(&ops, 100, 100);
        assert_eq!(mask[25 * 100 + 15], 255);
        assert_eq!(mask[50 * 100 + 50], 255);
        assert_eq!(mask[0], 0);
        assert_eq!(mask[99 * 100 + 99], 0);
    }
}
