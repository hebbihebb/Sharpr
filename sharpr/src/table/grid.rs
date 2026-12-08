//! A uniform spatial hash grid: constant-time updates while a card is
//! dragged and fast viewport queries, with no new dependency
//! (canvas-design.md §7.3).

use std::collections::HashMap;

use super::geom::Rect;

/// World units per grid cell: a little over two cards wide.
pub const CELL: f64 = 512.0;

#[derive(Default)]
pub struct SpatialGrid {
    cells: HashMap<(i32, i32), Vec<u32>>,
    /// The cell range each item is filed under, so moves touch only it.
    spans: HashMap<u32, (i32, i32, i32, i32)>,
}

fn span(r: &Rect) -> (i32, i32, i32, i32) {
    let c = |v: f64| (v / CELL).floor() as i32;
    (c(r.x), c(r.y), c(r.right()), c(r.bottom()))
}

impl SpatialGrid {
    pub fn insert(&mut self, id: u32, rect: &Rect) {
        let s = span(rect);
        if let Some(old) = self.spans.insert(id, s) {
            if old == s {
                return;
            }
            self.unfile(id, old);
        }
        for cx in s.0..=s.2 {
            for cy in s.1..=s.3 {
                self.cells.entry((cx, cy)).or_default().push(id);
            }
        }
    }

    /// For cards whose files are deleted outside (D54).
    #[allow(dead_code)]
    pub fn remove(&mut self, id: u32) {
        if let Some(old) = self.spans.remove(&id) {
            self.unfile(id, old);
        }
    }

    fn unfile(&mut self, id: u32, (x0, y0, x1, y1): (i32, i32, i32, i32)) {
        for cx in x0..=x1 {
            for cy in y0..=y1 {
                if let Some(cell) = self.cells.get_mut(&(cx, cy)) {
                    cell.retain(|&other| other != id);
                    if cell.is_empty() {
                        self.cells.remove(&(cx, cy));
                    }
                }
            }
        }
    }

    /// Items filed in a cell `area` touches, each once, in no set order.
    /// Callers still test the item's own rectangle.
    pub fn query(&self, area: &Rect, out: &mut Vec<u32>) {
        out.clear();
        let (x0, y0, x1, y1) = span(area);
        // A huge area (the whole board at 5%) is cheaper to answer from the
        // item list than cell by cell.
        let cells = (i64::from(x1 - x0) + 1) * (i64::from(y1 - y0) + 1);
        if cells as usize > self.cells.len() {
            for (&(cx, cy), ids) in &self.cells {
                if (x0..=x1).contains(&cx) && (y0..=y1).contains(&cy) {
                    out.extend_from_slice(ids);
                }
            }
        } else {
            for cx in x0..=x1 {
                for cy in y0..=y1 {
                    if let Some(ids) = self.cells.get(&(cx, cy)) {
                        out.extend_from_slice(ids);
                    }
                }
            }
        }
        out.sort_unstable();
        out.dedup();
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.spans.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_find_items_after_moves_and_removals() {
        let mut grid = SpatialGrid::default();
        grid.insert(1, &Rect::new(10.0, 10.0, 200.0, 100.0));
        grid.insert(2, &Rect::new(2000.0, 2000.0, 200.0, 100.0));
        // Spans four cells.
        grid.insert(3, &Rect::new(500.0, 500.0, 40.0, 40.0));
        let mut out = Vec::new();
        grid.query(&Rect::new(0.0, 0.0, 600.0, 600.0), &mut out);
        assert_eq!(out, vec![1, 3]);

        grid.insert(1, &Rect::new(2100.0, 2050.0, 200.0, 100.0));
        grid.query(&Rect::new(0.0, 0.0, 600.0, 600.0), &mut out);
        assert_eq!(out, vec![3]);
        grid.query(&Rect::new(1900.0, 1900.0, 600.0, 600.0), &mut out);
        assert_eq!(out, vec![1, 2]);

        grid.remove(2);
        grid.query(&Rect::new(-1e6, -1e6, 2e6, 2e6), &mut out);
        assert_eq!(out, vec![1, 3]);
        assert_eq!(grid.len(), 2);
    }

    #[test]
    fn negative_coordinates_land_in_their_own_cells() {
        let mut grid = SpatialGrid::default();
        grid.insert(7, &Rect::new(-300.0, -40.0, 20.0, 20.0));
        let mut out = Vec::new();
        grid.query(&Rect::new(0.0, 0.0, 100.0, 100.0), &mut out);
        assert!(out.is_empty());
        grid.query(&Rect::new(-310.0, -50.0, 30.0, 30.0), &mut out);
        assert_eq!(out, vec![7]);
    }
}
