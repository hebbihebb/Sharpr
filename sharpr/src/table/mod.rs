//! The sorting canvas's model (Table Mode, D53/D54): camera, layout,
//! spatial index, piles, selection, layout Undo and the level-of-detail
//! budget. Independent of GTK so it is unit-tested on its own; the widget
//! lives in `ui/table/`.

pub mod board;
pub mod camera;
pub mod geom;
pub mod grid;
pub mod grouping;
pub mod layout;
pub mod lod;
pub mod persist;
