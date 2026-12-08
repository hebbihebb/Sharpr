//! A bin that shows the widest of its children that fits (D58). Bars drop a
//! key cap or shorten a label as their column narrows. The choice is made
//! while allocating, from the size GTK actually gives the bin, so nothing
//! outside it reflows and no property is watched or set while drawing.

use std::cell::{Cell, RefCell};

use gtk4::glib;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct AdaptiveBin {
        /// Widest first; the last is shown when nothing wider fits.
        pub children: RefCell<Vec<gtk4::Widget>>,
        pub shown: Cell<usize>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for AdaptiveBin {
        const NAME: &'static str = "SharprAdaptiveBin";
        type Type = super::AdaptiveBin;
        type ParentType = gtk4::Widget;
    }

    impl ObjectImpl for AdaptiveBin {
        fn dispose(&self) {
            for child in self.children.take() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for AdaptiveBin {
        fn request_mode(&self) -> gtk4::SizeRequestMode {
            gtk4::SizeRequestMode::ConstantSize
        }

        fn measure(&self, orientation: gtk4::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let children = self.children.borrow();
            let sizes: Vec<(i32, i32)> = children
                .iter()
                .filter(|child| child.is_visible())
                .map(|child| {
                    let (min, nat, _, _) = child.measure(orientation, -1);
                    (min, nat)
                })
                .collect();
            if sizes.is_empty() {
                return (0, 0, -1, -1);
            }
            if orientation == gtk4::Orientation::Horizontal {
                // As narrow as the narrowest variant, as wide as the widest.
                let min = sizes.iter().map(|(min, _)| *min).min().unwrap_or(0);
                let nat = sizes[0].1.max(min);
                (min, nat, -1, -1)
            } else {
                let min = sizes.iter().map(|(min, _)| *min).max().unwrap_or(0);
                let nat = sizes.iter().map(|(_, nat)| *nat).max().unwrap_or(0);
                (min, nat.max(min), -1, -1)
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let children = self.children.borrow();
            let visible: Vec<usize> = (0..children.len())
                .filter(|&i| children[i].is_visible())
                .collect();
            let Some(&last) = visible.last() else { return };
            let pick = visible
                .iter()
                .copied()
                .find(|&i| children[i].measure(gtk4::Orientation::Horizontal, height).0 <= width)
                .unwrap_or(last);
            for (i, child) in children.iter().enumerate() {
                let show = i == pick;
                if child.is_child_visible() != show {
                    child.set_child_visible(show);
                }
            }
            self.shown.set(pick);
            children[pick].allocate(width, height, baseline, None);
        }
    }
}

glib::wrapper! {
    pub struct AdaptiveBin(ObjectSubclass<imp::AdaptiveBin>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl AdaptiveBin {
    /// `variants` widest first.
    pub fn new(variants: &[gtk4::Widget]) -> Self {
        let bin: Self = glib::Object::new();
        for (i, child) in variants.iter().enumerate() {
            child.set_parent(&bin);
            child.set_child_visible(i == 0);
        }
        bin.imp().children.replace(variants.to_vec());
        bin
    }

    /// Which variant the last allocation showed (0 is the widest).
    #[cfg_attr(not(test), allow(dead_code))] // The GTK tests read it.
    pub fn shown(&self) -> usize {
        self.imp().shown.get()
    }

    /// The variant on screen.
    #[cfg_attr(not(test), allow(dead_code))] // The GTK tests read it.
    pub fn shown_child(&self) -> Option<gtk4::Widget> {
        self.imp().children.borrow().get(self.shown()).cloned()
    }
}
