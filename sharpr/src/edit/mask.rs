//! What the user painted over a picture for an AI preset: boxes and strokes in
//! whole-picture pixels, turned into a black-and-white mask when it is sent.

use serde::{Deserialize, Serialize};

/// The strokes, and the size of the picture they were painted on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mask {
    pub ops: Vec<MaskOp>,
    pub size: (u32, u32),
}

/// One user masking stroke in full-resolution image pixel coordinates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
