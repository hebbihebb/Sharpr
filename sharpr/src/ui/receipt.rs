//! The receipt line (D46, D58): one sharp monospace line at the foot of the
//! viewer that says what an action did, with up to two keyed actions and,
//! while an Undo is live, how long it stays:
//!
//! `Sent 3 files to Work/Vestrahorn   Open Ctrl+⇧O   Undo Ctrl+Z   ·12s`
//!
//! Plain GTK4 receipt notice. Only the newest live receipt shows; an
//! older one still live (a running export, say) comes back when it goes.
//! Expired or dismissed receipts are gone: there is no job history, so
//! Ctrl+Z in Browse only ever undoes what is on screen. Progress receipts
//! (`ReceiptLine::progress`) are tied to their job's lifetime and can never
//! outlive it.
use crate::ui::keys;
use gtk4::{glib, prelude::*};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

/// The gap under the line.
const FOOT: i32 = 12;
/// Seconds a receipt stays when nobody says otherwise.
const DEFAULT_SECONDS: u32 = 5;

/// A keyed receipt action, answered by the window while its receipt shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiptKey {
    /// Ctrl+Z in Browse.
    Undo,
    /// Ctrl+Shift+O in Browse.
    Open,
}

impl ReceiptKey {
    pub fn cap(self) -> String {
        keys::cap_of(match self {
            ReceiptKey::Undo => "receipt.undo",
            ReceiptKey::Open => "receipt.open",
        })
    }
}

struct Action {
    label: String,
    key: Option<ReceiptKey>,
    run: Rc<dyn Fn()>,
}

struct Inner {
    title: RefCell<String>,
    seconds: Cell<Option<u32>>,
    actions: RefCell<Vec<Action>>,
    deadline: Cell<Option<Instant>>,
    gone: Cell<bool>,
    line: RefCell<Weak<LineInner>>,
}

/// One receipt. Cloning shares it.
#[derive(Clone)]
pub struct Receipt(Rc<Inner>);

impl Receipt {
    pub fn new(title: &str) -> Self {
        Self(Rc::new(Inner {
            title: RefCell::new(title.to_string()),
            seconds: Cell::new(None),
            actions: RefCell::new(Vec::new()),
            deadline: Cell::new(None),
            gone: Cell::new(false),
            line: RefCell::new(Weak::new()),
        }))
    }

    /// How long it stays, in seconds; 0 keeps it until dismissed.
    pub fn set_timeout(&self, seconds: u32) {
        self.0.seconds.set(Some(seconds));
    }

    /// Adds an action (at most two). Choosing it runs `run` and dismisses
    /// the receipt, except Open, which only navigates: the receipt (and its
    /// Undo) stays.
    pub fn add_action(&self, label: &str, key: Option<ReceiptKey>, run: impl Fn() + 'static) {
        let mut actions = self.0.actions.borrow_mut();
        debug_assert!(actions.len() < 2, "a receipt has at most two actions");
        if actions.len() < 2 {
            actions.push(Action {
                label: label.to_string(),
                key,
                run: Rc::new(run),
            });
        }
        drop(actions);
        self.changed();
    }

    /// Whether it has an action already; two is the most.
    pub fn has_action(&self) -> bool {
        !self.0.actions.borrow().is_empty()
    }

    pub fn set_title(&self, title: &str) {
        *self.0.title.borrow_mut() = title.to_string();
        self.changed();
    }

    pub fn title(&self) -> String {
        self.0.title.borrow().clone()
    }

    /// Removes it from the line for good.
    pub fn dismiss(&self) {
        if self.0.gone.replace(true) {
            return;
        }
        if let Some(line) = self.0.line.borrow().upgrade() {
            ReceiptLine(line).forget(self);
        }
    }

    /// Still on the line (shown or waiting behind a newer one).
    pub fn is_live(&self) -> bool {
        !self.0.gone.get() && self.0.line.borrow().upgrade().is_some()
    }

    /// Runs the action keyed `key`, if it has one.
    fn activate(&self, key: ReceiptKey) -> bool {
        let run = self
            .0
            .actions
            .borrow()
            .iter()
            .find(|action| action.key == Some(key))
            .map(|action| action.run.clone());
        match run {
            Some(run) => {
                if key != ReceiptKey::Open {
                    self.dismiss();
                }
                run();
                true
            }
            None => false,
        }
    }

    fn has_undo(&self) -> bool {
        self.0
            .actions
            .borrow()
            .iter()
            .any(|action| action.key == Some(ReceiptKey::Undo))
    }

    fn changed(&self) {
        if let Some(line) = self.0.line.borrow().upgrade() {
            ReceiptLine(line).render();
        }
    }

    fn same(&self, other: &Receipt) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

struct LineInner {
    bar: gtk4::Box,
    message: gtk4::Label,
    actions: gtk4::Box,
    countdown: gtk4::Label,
    /// Live receipts, newest last; the last one shows.
    live: RefCell<Vec<Receipt>>,
    /// Which receipt the buttons were built for.
    rendered: RefCell<Option<Receipt>>,
    ticker: RefCell<Option<glib::SourceId>>,
}

impl Drop for LineInner {
    fn drop(&mut self) {
        if let Some(ticker) = self.ticker.take() {
            ticker.remove();
        }
    }
}

/// The line itself. Cloning shares it.
#[derive(Clone)]
pub struct ReceiptLine(Rc<LineInner>);

impl Default for ReceiptLine {
    fn default() -> Self {
        Self::new()
    }
}

impl ReceiptLine {
    pub fn new() -> Self {
        let bar: gtk4::Box = glib::Object::builder()
            .property("orientation", gtk4::Orientation::Horizontal)
            .property("spacing", 10)
            .property("accessible-role", gtk4::AccessibleRole::Status)
            .build();
        bar.add_css_class("sharpr-receipt");
        bar.set_halign(gtk4::Align::Center);
        bar.set_valign(gtk4::Align::End);
        bar.set_margin_bottom(FOOT);
        bar.set_margin_start(16);
        bar.set_margin_end(16);
        bar.set_visible(false);
        let message = gtk4::Label::new(None);
        message.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
        message.set_max_width_chars(56);
        message.set_xalign(0.0);
        bar.append(&message);
        let actions = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        bar.append(&actions);
        let countdown = gtk4::Label::new(None);
        countdown.add_css_class("sharpr-receipt-countdown");
        countdown.add_css_class("numeric");
        bar.append(&countdown);
        let close = gtk4::Button::with_label("×");
        close.add_css_class("flat");
        close.add_css_class("sharpr-receipt-close");
        close.set_tooltip_text(Some("Dismiss"));
        close.update_property(&[gtk4::accessible::Property::Label("Dismiss")]);
        bar.append(&close);
        let line = Self(Rc::new(LineInner {
            bar,
            message,
            actions,
            countdown,
            live: RefCell::new(Vec::new()),
            rendered: RefCell::new(None),
            ticker: RefCell::new(None),
        }));
        let weak = Rc::downgrade(&line.0);
        close.connect_clicked(move |_| {
            if let Some(line) = weak.upgrade() {
                if let Some(shown) = ReceiptLine(line).shown() {
                    shown.dismiss();
                }
            }
        });
        line
    }

    /// The overlay child to place over the bottom of the viewer.
    pub fn widget(&self) -> &gtk4::Box {
        &self.0.bar
    }

    /// Keeps the line clear of `height` pixels of controls at the foot.
    pub fn lift(&self, height: i32) {
        self.0.bar.set_margin_bottom(FOOT + height);
    }

    /// Shows `receipt` above any older live one.
    pub fn add_receipt(&self, receipt: Receipt) {
        if receipt.0.gone.get() {
            return;
        }
        let seconds = receipt.0.seconds.get().unwrap_or(DEFAULT_SECONDS);
        receipt
            .0
            .deadline
            .set((seconds > 0).then(|| Instant::now() + Duration::from_secs(seconds.into())));
        *receipt.0.line.borrow_mut() = Rc::downgrade(&self.0);
        self.0.live.borrow_mut().push(receipt);
        self.render();
        self.ensure_ticker();
    }

    /// A receipt for a running job: `title` with a Cancel action, retitled
    /// by `poll` every 250 ms. Dropping the returned guard (however the job
    /// ends, worker crash included) stops the polling and dismisses it.
    pub fn progress(
        &self,
        title: &str,
        cancel: impl Fn() + 'static,
        poll: impl Fn() -> Option<String> + 'static,
    ) -> Progress {
        let receipt = Receipt::new(title);
        receipt.set_timeout(0);
        receipt.add_action("Cancel", None, cancel);
        self.add_receipt(receipt.clone());
        let finished = Rc::new(Cell::new(false));
        {
            let receipt = receipt.clone();
            let finished = finished.clone();
            glib::timeout_add_local(Duration::from_millis(250), move || {
                if finished.get() || !receipt.is_live() {
                    return glib::ControlFlow::Break;
                }
                if let Some(title) = poll() {
                    receipt.set_title(&title);
                }
                glib::ControlFlow::Continue
            });
        }
        Progress { receipt, finished }
    }

    /// The receipt on screen.
    pub fn shown(&self) -> Option<Receipt> {
        self.0.live.borrow().last().cloned()
    }

    /// Runs the shown receipt's action keyed `key` (Browse's Ctrl+Z and
    /// Ctrl+Shift+O). Receipts behind it never answer.
    pub fn activate_key(&self, key: ReceiptKey) -> bool {
        self.shown().is_some_and(|receipt| receipt.activate(key))
    }

    /// Dismisses every receipt.
    pub fn dismiss_all(&self) {
        let live = self.0.live.take();
        for receipt in live {
            receipt.0.gone.set(true);
        }
        self.render();
    }

    /// The shown receipt's action buttons (tests and accessibility checks).
    pub fn buttons(&self) -> Vec<gtk4::Button> {
        let mut buttons = Vec::new();
        let mut child = self.0.actions.first_child();
        while let Some(current) = child {
            if let Ok(button) = current.clone().downcast::<gtk4::Button>() {
                buttons.push(button);
            }
            child = current.next_sibling();
        }
        buttons
    }

    /// The countdown text, empty when none shows.
    pub fn countdown(&self) -> String {
        if self.0.countdown.is_visible() {
            self.0.countdown.text().to_string()
        } else {
            String::new()
        }
    }

    fn forget(&self, receipt: &Receipt) {
        self.0.live.borrow_mut().retain(|live| !live.same(receipt));
        self.render();
    }

    fn render(&self) {
        let shown = self.shown();
        let inner = &self.0;
        inner.bar.set_visible(shown.is_some());
        let Some(shown) = shown else {
            inner.rendered.replace(None);
            while let Some(child) = inner.actions.first_child() {
                inner.actions.remove(&child);
            }
            return;
        };
        let title = shown.title();
        if inner.message.text() != title {
            inner.message.set_text(&title);
            inner.message.set_tooltip_text(Some(&title));
            inner
                .bar
                .update_property(&[gtk4::accessible::Property::Label(&title)]);
        }
        let rebuilt = inner
            .rendered
            .borrow()
            .as_ref()
            .is_some_and(|rendered| rendered.same(&shown))
            && self.buttons().len() == shown.0.actions.borrow().len();
        if !rebuilt {
            while let Some(child) = inner.actions.first_child() {
                inner.actions.remove(&child);
            }
            for action in shown.0.actions.borrow().iter() {
                let button = match action.key {
                    Some(key) => {
                        let cap = key.cap();
                        let button = crate::ui::look::key_button(&action.label, &cap);
                        button.set_tooltip_text(Some(&format!(
                            "{} ({})",
                            action.label,
                            keys::prose(match key {
                                ReceiptKey::Undo => "<Control>z",
                                ReceiptKey::Open => "<Control><Shift>o",
                            })
                        )));
                        button
                    }
                    None => {
                        let button = gtk4::Button::with_label(&action.label);
                        button.add_css_class("flat");
                        button
                    }
                };
                let receipt = Rc::downgrade(&shown.0);
                let run = action.run.clone();
                let navigates = action.key == Some(ReceiptKey::Open);
                button.connect_clicked(move |_| {
                    if let Some(receipt) = receipt.upgrade().filter(|_| !navigates) {
                        Receipt(receipt).dismiss();
                    }
                    run();
                });
                inner.actions.append(&button);
            }
            inner.rendered.replace(Some(shown.clone()));
        }
        self.render_countdown(&shown);
    }

    fn render_countdown(&self, shown: &Receipt) {
        let left = shown
            .0
            .deadline
            .get()
            .filter(|_| shown.has_undo())
            .map(|deadline| deadline.saturating_duration_since(Instant::now()));
        let countdown = &self.0.countdown;
        match left {
            Some(left) => {
                countdown.set_text(&format!("·{}s", left.as_secs_f64().ceil() as u64));
                countdown.set_visible(true);
            }
            None => countdown.set_visible(false),
        }
    }

    /// Expires receipts past their time; runs only while one is timed.
    fn ensure_ticker(&self) {
        if self.0.ticker.borrow().is_some() {
            return;
        }
        let weak = Rc::downgrade(&self.0);
        let id = glib::timeout_add_local(Duration::from_millis(250), move || {
            let Some(inner) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let line = ReceiptLine(inner);
            let now = Instant::now();
            let expired: Vec<Receipt> = line
                .0
                .live
                .borrow()
                .iter()
                .filter(|receipt| receipt.0.deadline.get().is_some_and(|d| d <= now))
                .cloned()
                .collect();
            for receipt in expired {
                receipt.dismiss();
            }
            if let Some(shown) = line.shown() {
                line.render_countdown(&shown);
            }
            let timed = line
                .0
                .live
                .borrow()
                .iter()
                .any(|receipt| receipt.0.deadline.get().is_some());
            if timed {
                glib::ControlFlow::Continue
            } else {
                line.0.ticker.replace(None);
                glib::ControlFlow::Break
            }
        });
        self.0.ticker.replace(Some(id));
    }
}

/// A running job's receipt; see `ReceiptLine::progress`.
pub struct Progress {
    receipt: Receipt,
    finished: Rc<Cell<bool>>,
}

impl Progress {
    pub fn receipt(&self) -> &Receipt {
        &self.receipt
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        self.finished.set(true);
        self.receipt.dismiss();
    }
}
