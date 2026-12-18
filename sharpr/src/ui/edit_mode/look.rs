//! The panel's "Light and colour" group and its live preview. The sliders
//! change the edit's `Shape::look`; the preview is made on a worker from the
//! pixels on the canvas, one at a time, always for the newest values.

use super::tools::Group;
use super::*;
use crate::edit::look::Look;

type Slot = fn(&mut Look) -> &mut i8;

/// Name, words, what it does, where its number is, and its lowest value.
const SLIDERS: [(&str, &str, &str, Slot, i8); 7] = [
    (
        "brightness",
        "Brightness",
        "Darker or brighter",
        |l| &mut l.brightness,
        -100,
    ),
    (
        "contrast",
        "Contrast",
        "Flatter or stronger",
        |l| &mut l.contrast,
        -100,
    ),
    (
        "highlights",
        "Highlights",
        "Only the bright parts",
        |l| &mut l.highlights,
        -100,
    ),
    (
        "shadows",
        "Shadows",
        "Only the dark parts",
        |l| &mut l.shadows,
        -100,
    ),
    (
        "warmth",
        "Warmth",
        "Bluer or warmer",
        |l| &mut l.warmth,
        -100,
    ),
    (
        "saturation",
        "Colour",
        "Greyer or more vivid",
        |l| &mut l.saturation,
        -100,
    ),
    ("sharpen", "Sharpen", "Crisper edges", |l| &mut l.sharpen, 0),
];
/// Once the sliders rest this long, a larger picture is done in full.
const REST: Duration = Duration::from_millis(250);

pub(super) struct Tones {
    pub group: Group,
    sliders: Vec<(gtk4::Scale, gtk4::Label)>,
    copy: gtk4::Button,
    paste: gtk4::Button,
    reset: gtk4::Button,
}

impl Tones {
    pub fn new() -> Self {
        let group = Group::new("Light and colour", "edit-group-look", false);
        let rows = gtk4::Grid::new();
        rows.set_row_spacing(6);
        rows.set_column_spacing(8);
        let mut sliders = Vec::new();
        for (i, (name, text, tip, _, low)) in SLIDERS.into_iter().enumerate() {
            let word = gtk4::Label::new(Some(text));
            word.set_xalign(0.0);
            word.set_widget_name(&format!("edit-look-{name}-word"));
            word.set_tooltip_text(Some(&format!("{tip}. Double-click to set it back to 0")));
            let scale =
                gtk4::Scale::with_range(gtk4::Orientation::Horizontal, f64::from(low), 100.0, 1.0);
            scale.set_widget_name(&format!("edit-look-{name}"));
            scale.set_hexpand(true);
            scale.set_draw_value(false);
            scale.set_has_origin(false);
            scale.update_property(&[gtk4::accessible::Property::Label(text)]);
            let value = gtk4::Label::new(Some("0"));
            value.add_css_class("numeric");
            value.set_width_chars(4);
            value.set_xalign(1.0);
            let row = i as i32;
            rows.attach(&word, 0, row, 1, 1);
            rows.attach(&scale, 1, row, 1, 1);
            rows.attach(&value, 2, row, 1, 1);
            sliders.push((scale, value));
        }
        group.body.append(&rows);
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        row.set_homogeneous(true);
        let button = |text: &str, name: &str, tip: &str| {
            let button = plain_button(text, tip);
            button.set_widget_name(name);
            row.append(&button);
            button
        };
        let copy = button(
            "Copy",
            "edit-look-copy",
            "Remember these settings for other pictures (Ctrl+Shift+C)",
        );
        let paste = button(
            "Paste",
            "edit-look-paste",
            "Use the remembered settings here (Ctrl+Shift+V)",
        );
        let reset = button("Reset", "edit-look-reset", "Set every slider back to 0");
        group.body.append(&row);
        Self {
            group,
            sliders,
            copy,
            paste,
            reset,
        }
    }
}

/// What the preview needs to remember about one picture.
#[derive(Default)]
pub(super) struct Toned {
    /// The canvas picture at preview size, and what it was made from.
    small: RefCell<Option<(gdk4::Texture, Arc<image::DynamicImage>)>>,
    shown: RefCell<Option<Preview>>,
    running: Cell<bool>,
    rested: Cell<Option<Instant>>,
}

struct Preview {
    look: Look,
    from: gdk4::Texture,
    /// As sharp as what it was made from.
    full: bool,
    image: gdk4::Paintable,
}

/// The texture's pixels, read on a worker.
fn pixels_of(texture: &gdk4::Texture) -> Option<image::DynamicImage> {
    let mut downloader = gdk4::TextureDownloader::new(texture);
    downloader.set_format(gdk4::MemoryFormat::R8g8b8a8);
    let (bytes, stride) = downloader.download_bytes();
    let (width, height) = (texture.width() as usize, texture.height() as usize);
    let row = width * 4;
    let data = if stride == row {
        bytes.to_vec()
    } else {
        bytes
            .chunks(stride)
            .take(height)
            .flat_map(|line| &line[..row])
            .copied()
            .collect()
    };
    image::RgbaImage::from_raw(width as u32, height as u32, data).map(Into::into)
}

impl Edit {
    pub(super) fn connect_look(self: &Rc<Self>) {
        for (i, (scale, _)) in self.tones.sliders.iter().enumerate() {
            let weak = Rc::downgrade(self);
            scale.connect_value_changed(move |scale| {
                if let Some(edit) = weak.upgrade().filter(|e| !e.syncing.get()) {
                    edit.slide(i, scale.value());
                }
            });
            let double = gtk4::GestureClick::new();
            let weak = Rc::downgrade(self);
            double.connect_pressed(move |_, presses, _, _| {
                if let Some(edit) = weak.upgrade().filter(|_| presses == 2) {
                    edit.slide(i, 0.0);
                }
            });
            let word = format!("edit-look-{}-word", SLIDERS[i].0);
            if let Some(word) = named(self.root.upcast_ref(), &word) {
                word.add_controller(double);
            }
        }
        let click = |button: &gtk4::Button, run: fn(&Edit)| {
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(edit) = weak.upgrade() {
                    run(&edit);
                }
            });
        };
        click(&self.tones.copy, |e| e.copy_look());
        click(&self.tones.paste, |e| e.paste_look());
        click(&self.tones.reset, |e| {
            e.set_look(Look::default(), Change::Once)
        });
    }

    fn slide(&self, slider: usize, value: f64) {
        let Some(doc) = self.shapeable() else { return };
        let mut look = doc.shape.get().look;
        *SLIDERS[slider].3(&mut look) = value.round().clamp(-100.0, 100.0) as i8;
        self.set_look(look, Change::Look(slider));
    }

    fn set_look(&self, look: Look, change: Change) {
        let Some(doc) = self.shapeable() else { return };
        let shape = doc.shape.get();
        if shape.look == look {
            return;
        }
        // A selection Sharpr placed is still Sharpr's to move.
        let untouched = doc.untouched.get();
        self.before(&doc, change);
        doc.untouched.set(untouched);
        doc.by_hand.set(true);
        self.apply(&doc, Shape { look, ..shape });
    }

    pub(super) fn copy_look(&self) {
        let (Some(doc), Some(window)) = (self.shapeable(), self.window.upgrade()) else {
            return;
        };
        let look = doc.shape.get().look;
        if look.is_untouched() {
            self.say("There is no light or colour change to copy yet");
            return;
        }
        window.imp().copied_look.set(Some(look));
        self.say("Copied. Paste it on other pictures here or from their right-click menu");
        self.sync();
    }

    pub(super) fn paste_look(&self) {
        let copied = self
            .window
            .upgrade()
            .and_then(|w| w.imp().copied_look.get());
        match copied {
            Some(look) => self.set_look(look, Change::Once),
            None => self.say("Copy the light and colour of a picture first"),
        }
    }

    /// Called while the panel is being brought in line with the edit.
    pub(super) fn sync_look(&self, ready: bool) {
        let tones = &self.tones;
        tones.group.body.set_sensitive(ready);
        let mut look = self.doc().map(|d| d.shape.get().look).unwrap_or_default();
        let untouched = look.is_untouched();
        for ((scale, label), (.., slot, _)) in tones.sliders.iter().zip(SLIDERS) {
            let value = *slot(&mut look);
            scale.set_value(f64::from(value));
            label.set_text(&match value {
                0 => "0".to_string(),
                value => format!("{value:+}"),
            });
        }
        tones.copy.set_sensitive(!untouched);
        tones.reset.set_sensitive(!untouched);
        let copied = self
            .window
            .upgrade()
            .and_then(|w| w.imp().copied_look.get());
        tones.paste.set_sensitive(copied.is_some());
    }

    /// The picture with its light and colour, or the last one made while the
    /// right one is on its way.
    pub(super) fn toned(self: &Rc<Self>, doc: &Rc<Doc>) -> gdk4::Paintable {
        let plain = doc.image.borrow().clone();
        let look = doc.shape.get().look;
        let Some(from) = plain.downcast_ref::<gdk4::Texture>() else {
            return plain;
        };
        if look.is_untouched() {
            return plain;
        }
        self.tone(doc, look, from);
        let shown = doc.toned.shown.borrow();
        shown.as_ref().map_or(plain, |shown| shown.image.clone())
    }

    fn tone(self: &Rc<Self>, doc: &Rc<Doc>, look: Look, from: &gdk4::Texture) {
        let toned = &doc.toned;
        if toned.running.get() {
            return;
        }
        let large = from.width().max(from.height()) as u32 > PREVIEW_EDGE;
        let full = {
            let shown = toned.shown.borrow();
            match shown.as_ref() {
                Some(shown) if shown.look == look && shown.from == *from => {
                    if shown.full {
                        return;
                    }
                    let rest = toned.rested.get().map_or(REST, |at| at.elapsed());
                    if rest < REST {
                        let canvas = self.canvas.downgrade();
                        glib::timeout_add_local_once(REST - rest, move || {
                            if let Some(canvas) = canvas.upgrade() {
                                canvas.queue_draw();
                            }
                        });
                        return;
                    }
                    true
                }
                _ => !large,
            }
        };
        toned.running.set(true);
        let known = {
            let small = toned.small.borrow();
            let known = small.as_ref().filter(|(of, _)| of == from);
            known.map(|(_, pixels)| pixels.clone())
        };
        let source = from.clone();
        let edge = doc.base.0.max(doc.base.1);
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let made = (|| {
                if full && large {
                    let image = pixels_of(&source)?;
                    let shown = look.apply(image, edge).ok()?;
                    return Some((None, preview(shown, u32::MAX)));
                }
                let pixels = match known {
                    Some(pixels) => pixels,
                    None => {
                        let (w, h, data) = preview(pixels_of(&source)?, PREVIEW_EDGE);
                        Arc::new(image::RgbaImage::from_raw(w, h, data)?.into())
                    }
                };
                // Sharpening follows the size shown, as it will look saved.
                let edge = pixels.width().max(pixels.height());
                let shown = look.apply((*pixels).clone(), edge).ok()?;
                Some((Some(pixels), preview(shown, u32::MAX)))
            })();
            let _ = tx.send_blocking(made);
        });
        let (weak, doc, from) = (Rc::downgrade(self), Rc::downgrade(doc), from.clone());
        glib::MainContext::default().spawn_local(async move {
            let made = rx.recv().await.ok().flatten();
            let (Some(edit), Some(doc)) = (weak.upgrade(), doc.upgrade()) else {
                return;
            };
            doc.toned.running.set(false);
            // Without a result the picture is shown plain, not tried again.
            let (small, image) = match made {
                Some((small, pixels)) => (small, texture(pixels)),
                None => (None, from.clone().upcast()),
            };
            if let Some(small) = small {
                doc.toned.small.replace(Some((from.clone(), small)));
                doc.toned.rested.set(Some(Instant::now()));
            }
            doc.toned.shown.replace(Some(Preview {
                look,
                from,
                full,
                image,
            }));
            edit.canvas.queue_draw();
        });
    }
}

#[cfg(test)]
impl EditSession {
    /// Moves a slider, as dragging it does.
    pub fn slide(&self, name: &str, value: f64) {
        let at = SLIDERS.iter().position(|slider| slider.0 == name);
        self.0.tones.sliders[at.expect("a slider")]
            .0
            .set_value(value);
    }

    /// Whether the canvas shows the light and colour as they are set.
    pub fn look_is_shown(&self) -> bool {
        self.0.doc().is_some_and(|doc| {
            let look = doc.shape.get().look;
            let shown = doc.toned.shown.borrow();
            look.is_untouched() || shown.as_ref().is_some_and(|s| s.look == look && s.full)
        })
    }
}
