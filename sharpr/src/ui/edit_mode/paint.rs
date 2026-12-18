//! Painting over what an AI preset should change, on Edit mode's canvas.

use super::*;
use crate::edit::mask::{Mask, MaskOp};
use crate::ui::guide_layer as layer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Brush {
    Box,
    Brush,
}

/// Strokes in pixels of the turned picture, like the selection.
pub(super) struct Paint {
    pub preset: String,
    pub label: String,
    pub brush: Brush,
    pub radius: f64,
    pub ops: Vec<MaskOp>,
    pub drawing: Option<MaskOp>,
}

impl Edit {
    pub(super) fn start_paint(self: &Rc<Self>, preset: &str, label: &str) {
        let Some(doc) = self.editable() else { return };
        let (w, h) = doc.base;
        self.paint.replace(Some(Paint {
            preset: preset.into(),
            label: label.into(),
            brush: Brush::Box,
            radius: (f64::from(w.max(h)) * 0.012).clamp(16.0, 64.0),
            ops: Vec::new(),
            drawing: None,
        }));
        self.sync();
        self.canvas.queue_draw();
        self.root.grab_focus();
    }

    pub(super) fn stop_paint(self: &Rc<Self>) {
        if self.paint.take().is_some() {
            self.sync();
            self.canvas.queue_draw();
        }
    }

    pub(super) fn paint_with(&self, change: impl FnOnce(&mut Paint)) {
        if let Some(paint) = self.paint.borrow_mut().as_mut() {
            change(paint);
        }
        self.sync_paint();
        self.canvas.queue_draw();
    }

    /// The part of the picture that will be sent, which can be painted on.
    fn paper(&self, doc: &Doc) -> CropRect {
        let (w, h) = doc.shape.get().dims(doc.base);
        doc.frame().unwrap_or(CropRect {
            x: 0,
            y: 0,
            width: w,
            height: h,
        })
    }

    fn at(&self, doc: &Doc, (px, py): (f64, f64)) -> Option<(f64, f64)> {
        let dims = doc.shape.get().dims(doc.base);
        let (ox, oy, scale) = self.view(doc).placement(dims, canvas_size(&self.canvas));
        if scale <= 0.0 {
            return None;
        }
        let paper = self.paper(doc);
        let (x, y) = (f64::from(paper.x), f64::from(paper.y));
        Some((
            ((px - ox) / scale).clamp(x, x + f64::from(paper.width)),
            ((py - oy) / scale).clamp(y, y + f64::from(paper.height)),
        ))
    }

    pub(super) fn paint_begin(&self, at: (f64, f64)) {
        let Some(doc) = self.editable() else { return };
        let Some((x, y)) = self.at(&doc, at) else {
            return;
        };
        self.drag.set(Some(Drag::Paint(at)));
        self.paint_with(|paint| {
            paint.drawing = Some(match paint.brush {
                Brush::Box => MaskOp::Rect {
                    x0: x,
                    y0: y,
                    x1: x,
                    y1: y,
                },
                Brush::Brush => MaskOp::Brush {
                    radius: paint.radius,
                    points: vec![(x, y)],
                },
            });
        });
    }

    pub(super) fn paint_to(&self, at: (f64, f64)) {
        let Some(doc) = self.editable() else { return };
        let Some(to) = self.at(&doc, at) else { return };
        if let Some(paint) = self.paint.borrow_mut().as_mut() {
            match paint.drawing.as_mut() {
                Some(MaskOp::Rect { x1, y1, .. }) => (*x1, *y1) = to,
                Some(MaskOp::Brush { radius, points }) => {
                    let last = *points.last().unwrap_or(&to);
                    let (dx, dy) = (to.0 - last.0, to.1 - last.1);
                    let step = (*radius * 0.35).max(2.0);
                    let steps = (dx.hypot(dy) / step).floor() as usize;
                    for i in 1..=steps {
                        let t = i as f64 / steps as f64;
                        points.push((last.0 + dx * t, last.1 + dy * t));
                    }
                }
                None => {}
            }
        }
        self.canvas.queue_draw();
    }

    pub(super) fn paint_end(&self) {
        self.paint_with(|paint| match paint.drawing.take() {
            // A click isn't a box.
            Some(MaskOp::Rect { x0, y0, x1, y1 })
                if (x1 - x0).abs() < 3.0 || (y1 - y0).abs() < 3.0 => {}
            Some(op) => paint.ops.push(op),
            None => {}
        });
    }

    pub(super) fn draw_paint(&self, snapshot: &gtk4::Snapshot, doc: &Doc) {
        let paint = self.paint.borrow();
        let Some(paint) = paint.as_ref() else { return };
        let dims = doc.shape.get().dims(doc.base);
        let (ox, oy, scale) = self.view(doc).placement(dims, canvas_size(&self.canvas));
        let fill = gdk4::RGBA::new(0.92, 0.25, 0.25, 0.42);
        let edge = gdk4::RGBA::new(1.0, 0.55, 0.55, 0.9);
        let round = |x: f64, y: f64, r: f64| {
            let rect = layer::graphene((x - r, y - r, r * 2.0, r * 2.0));
            gtk4::gsk::RoundedRect::from_rect(rect, r as f32)
        };
        for op in paint.ops.iter().chain(&paint.drawing) {
            match op {
                MaskOp::Rect { x0, y0, x1, y1 } => {
                    let rect = layer::graphene((
                        ox + x0.min(*x1) * scale,
                        oy + y0.min(*y1) * scale,
                        (x1 - x0).abs() * scale,
                        (y1 - y0).abs() * scale,
                    ));
                    snapshot.append_color(&fill, &rect);
                    let border = gtk4::gsk::RoundedRect::from_rect(rect, 0.0);
                    snapshot.append_border(&border, &[1.0; 4], &[edge; 4]);
                }
                MaskOp::Brush { radius, points } => {
                    // One path, so overlapping dabs aren't darker.
                    let path = gtk4::gsk::PathBuilder::new();
                    let point =
                        |(x, y): (f64, f64)| ((ox + x * scale) as f32, (oy + y * scale) as f32);
                    let first = point(points[0]);
                    path.move_to(first.0, first.1);
                    path.line_to(first.0 + 0.01, first.1);
                    for &at in &points[1..] {
                        let (x, y) = point(at);
                        path.line_to(x, y);
                    }
                    let stroke = gtk4::gsk::Stroke::new((radius * scale * 2.0).max(2.0) as f32);
                    stroke.set_line_cap(gtk4::gsk::LineCap::Round);
                    stroke.set_line_join(gtk4::gsk::LineJoin::Round);
                    snapshot.append_stroke(&path.to_path(), &stroke, &fill);
                }
            }
        }
        if let Some((x, y)) = self.pointer.get().filter(|_| paint.brush == Brush::Brush) {
            let ring = round(x, y, (paint.radius * scale).max(2.0));
            snapshot.append_border(&ring, &[1.5; 4], &[edge; 4]);
        }
    }

    /// Sends what the canvas shows with what is painted over it.
    pub(super) fn run_paint(self: &Rc<Self>) {
        let Some(doc) = self.editable() else { return };
        let Some((preset, label, mut ops)) = self
            .paint
            .borrow()
            .as_ref()
            .filter(|paint| !paint.ops.is_empty())
            .map(|p| (p.preset.clone(), p.label.clone(), p.ops.clone()))
        else {
            self.say("Paint over what should change first");
            return;
        };
        // What is sent begins at the corner of the crop.
        let (dx, dy, width, height) = doc.recipe().pixels(doc.base);
        for op in &mut ops {
            match op {
                MaskOp::Rect { x0, y0, x1, y1 } => {
                    *x0 -= dx;
                    *x1 -= dx;
                    *y0 -= dy;
                    *y1 -= dy;
                }
                MaskOp::Brush { points, .. } => {
                    for (x, y) in points {
                        *x -= dx;
                        *y -= dy;
                    }
                }
            }
        }
        let mask = Mask {
            ops,
            size: (width, height),
        };
        if self.ask_ai(&preset, &label, Some(mask)) {
            self.stop_paint();
        }
    }
}
