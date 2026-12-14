//! The application stylesheet with its user-colour rules, pure-GTK4 dark & high-contrast
//! handling, and validated user-colour rules (D46, D58).
use gtk4::{gdk, prelude::*};
use std::cell::RefCell;
use std::collections::BTreeMap;

struct Style {
    /// User-colour rules only, so a new colour never reparses the stylesheet.
    colors: gtk4::CssProvider,
    rules: BTreeMap<String, String>,
    /// Above zero inside `batch_colors`; new rules then load once at its end.
    batches: u32,
    changed: bool,
    loads: StyleLoads,
}

/// How often each provider has parsed its CSS.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StyleLoads {
    pub base: u32,
    pub colors: u32,
}

impl Style {
    fn load_colors(&mut self) {
        if self.batches > 0 || !std::mem::take(&mut self.changed) {
            return;
        }
        let css: Vec<&str> = self.rules.values().map(String::as_str).collect();
        self.colors.load_from_string(&css.join("\n"));
        self.loads.colors += 1;
    }
}

thread_local! { static STYLE: RefCell<Option<Style>> = const { RefCell::new(None) }; }

fn with_style<T>(run: impl FnOnce(&mut Style) -> T) -> Option<T> {
    STYLE.with(|state| {
        let mut state = state.borrow_mut();
        if state.is_none() {
            let display = gdk::Display::default()?;
            let base = gtk4::CssProvider::new();
            base.load_from_resource("/io/github/hebbihebb/Sharpr/style.css");
            let colors = gtk4::CssProvider::new();
            let priority = gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 10;
            // GTK ranks providers before selectors: the stylesheet still wins
            // wherever it sets a property a user colour also sets.
            gtk4::style_context_add_provider_for_display(&display, &colors, priority - 1);
            gtk4::style_context_add_provider_for_display(&display, &base, priority);
            *state = Some(Style {
                colors,
                rules: BTreeMap::new(),
                batches: 0,
                changed: false,
                loads: StyleLoads { base: 1, colors: 0 },
            });
        }
        state.as_mut().map(run)
    })
}

/// Collects the colours `run` registers into one load of the colour rules.
pub fn batch_colors<T>(run: impl FnOnce() -> T) -> T {
    with_style(|style| style.batches += 1);
    let result = run();
    with_style(|style| {
        style.batches = style.batches.saturating_sub(1);
        style.load_colors();
    });
    result
}

pub fn style_loads() -> StyleLoads {
    with_style(|style| style.loads).unwrap_or_default()
}

/// Registers a persisted colour without allowing arbitrary CSS into the sheet.
/// The filmstrip class spelling is stable for existing badge checks.
pub fn color_class(color: &str, pill: bool) -> String {
    let Ok(rgba) = gdk::RGBA::parse(color) else {
        return "sharpr-invalid-color".into();
    };
    let mut key = format!(
        "{:02x}{:02x}{:02x}",
        (rgba.red() * 255.0).round() as u8,
        (rgba.green() * 255.0).round() as u8,
        (rgba.blue() * 255.0).round() as u8
    );
    if rgba.alpha() < 1.0 {
        key.push_str(&format!("{:02x}", (rgba.alpha() * 255.0).round() as u8));
    }
    let class = format!(
        "{}-{key}",
        if pill {
            "filmstrip-pill-color"
        } else {
            "sharpr-icon-color"
        }
    );
    with_style(|style| {
        if style.rules.contains_key(&class) {
            return;
        }
        let rule = if pill {
            format!(".{class} {{ background-color: alpha({rgba}, 0.92); }}")
        } else {
            format!(".{class} {{ color: {rgba}; }}")
        };
        style.rules.insert(class.clone(), rule);
        style.changed = true;
        style.load_colors();
    });
    class
}

pub fn gdk_color((r, g, b, a): crate::palette::Ink) -> gdk::RGBA {
    gdk::RGBA::new(r as f32, g as f32, b as f32, a as f32)
}

pub const HIGH_CONTRAST_CLASS: &str = "sharpr-high-contrast";

/// Whether high contrast is requested by the desktop (GTK4 interface-contrast
/// or HighContrast theme) or by `SHARPR_HIGH_CONTRAST=1` for off-screen tests.
pub fn is_high_contrast() -> bool {
    if std::env::var("SHARPR_HIGH_CONTRAST").as_deref() == Ok("1") {
        return true;
    }
    let Some(settings) = gtk4::Settings::default() else {
        return false;
    };
    if settings.gtk_interface_contrast() == gtk4::InterfaceContrast::More {
        return true;
    }
    settings
        .gtk_theme_name()
        .is_some_and(|name| name.to_ascii_lowercase().contains("highcontrast"))
}

/// The desktop's window buttons, start side then end side, each a
/// comma-separated list. Either side may be empty.
pub fn window_controls() -> (String, String) {
    let layout = gtk4::Settings::default().and_then(|s| s.gtk_decoration_layout());
    split_window_controls(layout.as_deref())
}

/// Keeps the buttons Sharpr can show. A desktop that says nothing gets all
/// three at the end; one that asks for none gets none.
fn split_window_controls(layout: Option<&str>) -> (String, String) {
    let buttons = |side: &str| {
        side.split(',')
            .map(str::trim)
            .filter(|name| matches!(*name, "minimize" | "maximize" | "close"))
            .collect::<Vec<_>>()
            .join(",")
    };
    let layout = layout.unwrap_or(":minimize,maximize,close");
    let (start, end) = layout.split_once(':').unwrap_or((layout, ""));
    (buttons(start), buttons(end))
}

/// Sharpr is dark only (D46, D58): one theme, designed and tested once.
/// A light desktop preference, or anything else asking for another scheme,
/// is turned back to dark; high contrast still follows the desktop.
pub fn force_dark() {
    let Some(settings) = gtk4::Settings::default() else {
        return;
    };
    if settings.gtk_interface_color_scheme() != gtk4::InterfaceColorScheme::Dark {
        settings.set_gtk_interface_color_scheme(gtk4::InterfaceColorScheme::Dark);
    }
    thread_local! { static HELD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    if HELD.with(|held| held.replace(true)) {
        return;
    }
    settings.connect_gtk_interface_color_scheme_notify(|settings| {
        if settings.gtk_interface_color_scheme() != gtk4::InterfaceColorScheme::Dark {
            settings.set_gtk_interface_color_scheme(gtk4::InterfaceColorScheme::Dark);
        }
    });
}

pub fn install(widget: &impl IsA<gtk4::Widget>) {
    super::fonts::install(widget);
    with_style(|_| {});
    force_dark();
    let update = |widget: &gtk4::Widget, high: bool| {
        if high {
            widget.add_css_class(HIGH_CONTRAST_CLASS);
        } else {
            widget.remove_css_class(HIGH_CONTRAST_CLASS);
        }
    };
    update(widget.as_ref(), is_high_contrast());
    if let Some(settings) = gtk4::Settings::default() {
        let weak = widget.as_ref().downgrade();
        settings.connect_gtk_interface_contrast_notify(move |_| {
            if let Some(widget) = weak.upgrade() {
                update(&widget, is_high_contrast());
            }
        });
        let weak = widget.as_ref().downgrade();
        settings.connect_gtk_theme_name_notify(move |_| {
            if let Some(widget) = weak.upgrade() {
                update(&widget, is_high_contrast());
            }
        });
    }
    if let Some(display) = gdk::Display::default() {
        gtk4::IconTheme::for_display(&display)
            .add_resource_path("/io/github/hebbihebb/Sharpr/icons");
    }
}

/// Style empty thumbnail pictures using GTK-supported state. Paintable changes
/// include factory rebinds and async completions; no scheduler state is touched.
pub fn thumbnail_feedback(picture: &gtk4::Picture) {
    fn update(picture: &gtk4::Picture) {
        if picture.paintable().is_none() {
            picture.add_css_class("sharpr-thumbnail-loading");
        } else {
            picture.remove_css_class("sharpr-thumbnail-loading");
        }
    }
    update(picture);
    picture.connect_paintable_notify(update);
}

/// A key shown on the control it triggers (`design.md`, "Key cap").
pub fn keycap(key: &str) -> gtk4::Label {
    let label = gtk4::Label::new(Some(key));
    label.add_css_class("sharpr-keycap");
    label.set_valign(gtk4::Align::Center);
    label
}

/// A label followed by its key cap, the content of an action with its key.
pub fn key_label(text: &str, key: &str) -> gtk4::Box {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    row.append(&gtk4::Label::new(Some(text)));
    row.append(&keycap(key));
    row
}

/// A flat bar button showing `text` and its key; the accessible name is
/// the text alone.
pub fn key_button(text: &str, key: &str) -> gtk4::Button {
    let button = gtk4::Button::new();
    button.add_css_class("flat");
    button.set_child(Some(&key_label(text, key)));
    button.update_property(&[gtk4::accessible::Property::Label(text)]);
    button
}

/// The dim 11 px word that names a mode at the start of its bar (D58).
pub fn mode_word(text: &str) -> gtk4::Label {
    let label = gtk4::Label::new(Some(text));
    label.add_css_class("sharpr-mode-word");
    label.set_valign(gtk4::Align::Center);
    label
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_controls_follow_the_desktop_on_both_sides() {
        let split = |layout| {
            let (start, end) = split_window_controls(layout);
            format!("{start}|{end}")
        };
        assert_eq!(split(None), "|minimize,maximize,close");
        assert_eq!(split(Some("appmenu:close")), "|close");
        assert_eq!(
            split(Some("close,minimize,maximize:")),
            "close,minimize,maximize|"
        );
        assert_eq!(split(Some("close")), "close|");
        assert_eq!(
            split(Some("menu,close : minimize, maximize")),
            "close|minimize,maximize"
        );
        assert_eq!(split(Some(":")), "|");
    }

    /// The raw value of a token in the block that starts with `selector {`,
    /// falling back to the normal block and following `var(...)`.
    fn token(css: &str, selector: &str, name: &str) -> String {
        let read = |selector: &str| {
            let block = css.split_once(&format!("\n{selector} {{"))?.1;
            let block = block.split_once("\n}")?.0;
            let value = block.split_once(&format!("{name}:"))?.1;
            Some(value.split_once(';')?.0.trim().to_owned())
        };
        let value = read(selector).or_else(|| read("window.sharpr")).unwrap();
        match value.strip_prefix("var(").and_then(|v| v.strip_suffix(')')) {
            Some(next) => token(css, selector, next),
            None => value,
        }
    }

    fn contrast(a: &str, b: &str) -> f64 {
        let luminance = |hex: &str| {
            let channel = |at: usize| {
                let value = u8::from_str_radix(&hex[at..at + 2], 16).unwrap() as f64 / 255.0;
                if value <= 0.04045 {
                    value / 12.92
                } else {
                    ((value + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(1) + 0.7152 * channel(3) + 0.0722 * channel(5)
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn filled_actions_are_readable_in_both_contrast_settings() {
        let css = include_str!("../../data/style.css");
        for selector in ["window.sharpr", "window.sharpr.sharpr-high-contrast"] {
            for (text, fill) in [
                ("--sharpr-action-fg", "--sharpr-action-bg"),
                ("--sharpr-action-fg", "--sharpr-action-hover"),
                ("--sharpr-error-fg", "--sharpr-error-bg"),
                ("--sharpr-error-fg", "--sharpr-error-hover"),
            ] {
                let ratio = contrast(&token(css, selector, text), &token(css, selector, fill));
                assert!(ratio >= 4.5, "{selector} {text} on {fill}: {ratio:.2}");
            }
        }
        for rule in [
            "window.sharpr selection {",
            "window.sharpr button.suggested-action {",
            "window.sharpr .compare-side {",
            "window.sharpr .compare-half:hover {",
        ] {
            let body = css.split_once(rule).unwrap().1.split_once('}').unwrap().0;
            assert!(
                body.contains("var(--sharpr-action-bg)")
                    && body.contains("var(--sharpr-action-fg)"),
                "{rule} uses the filled-action pair"
            );
        }
    }
}
