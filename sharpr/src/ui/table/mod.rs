//! Table Mode's widget side (D53): the `TableCanvas` snapshot widget, its
//! decode lane with the level-of-detail texture budget, and the item 45
//! spike harness. The GTK-free model is in `crate::table`.

pub mod canvas;
pub mod decode;
pub mod lane;
pub mod spike;
