//! Sharpr's keys, declared once (D58). The Keys Sheet lists them, key caps
//! on controls take their text from them, and a test checks that every
//! shortcut the window registers is here. Notation is Linux's: compact caps
//! read `Ctrl+⇧C`, prose reads `Ctrl+Shift+C`; there is no `⌃`.

/// Where a key belongs on the Keys Sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Group {
    Modes,
    Browse,
    Work,
    Table,
    Peek,
    Compare,
    Replace,
    Edit,
    Crop,
    Paint,
    Review,
}

impl Group {
    pub const ALL: [Group; 11] = [
        Group::Modes,
        Group::Browse,
        Group::Work,
        Group::Table,
        Group::Peek,
        Group::Compare,
        Group::Replace,
        Group::Edit,
        Group::Crop,
        Group::Paint,
        Group::Review,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Group::Modes => "Modes",
            Group::Browse => "Browse",
            Group::Work => "Edit Bench",
            Group::Table => "Table",
            Group::Peek => "Peek",
            Group::Compare => "Compare",
            Group::Replace => "Replace",
            Group::Edit => "Edit",
            Group::Crop => "Crop",
            Group::Paint => "Painting for the AI, in Edit",
            Group::Review => "Review",
        }
    }
}

/// Where the user is when the Keys Sheet opens; its sections come first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Browse,
    Table,
    Compare,
    Replace,
    Edit,
    Crop,
    Review,
}

/// The sheet's section order for `mode`: the mode's own sections first,
/// then the rest in their usual order.
pub fn order(mode: Mode) -> Vec<Group> {
    let first: &[Group] = match mode {
        Mode::Browse => &[Group::Modes, Group::Browse, Group::Work],
        Mode::Table => &[Group::Table, Group::Peek],
        Mode::Compare => &[Group::Compare],
        Mode::Replace => &[Group::Replace],
        Mode::Edit => &[Group::Edit, Group::Paint],
        Mode::Crop => &[Group::Crop],
        Mode::Review => &[Group::Review],
    };
    let mut order = first.to_vec();
    order.extend(Group::ALL.iter().filter(|group| !first.contains(group)));
    order
}

/// One key: what it does, where, and how GTK spells its trigger.
/// Alternatives are separated by `|`, as in GTK trigger strings.
#[derive(Debug)]
pub struct Key {
    pub id: &'static str,
    pub trigger: &'static str,
    pub group: Group,
    pub label: &'static str,
    pub note: Option<&'static str>,
}

impl Key {
    /// The compact cap: `Ctrl+⇧C`, `Alt+T`, `Esc`.
    pub fn keycap(&self) -> String {
        cap(self.trigger)
    }

    /// The spelled-out form: `Ctrl+Shift+C`.
    pub fn prose(&self) -> String {
        prose(self.trigger)
    }

    /// Whether every word of `filter` appears in the label, the key (either
    /// form), the group or the note.
    pub fn matches(&self, filter: &str) -> bool {
        let haystack = format!(
            "{} {} {} {} {}",
            self.label,
            self.keycap(),
            self.prose(),
            self.group.title(),
            self.note.unwrap_or("")
        )
        .to_lowercase();
        filter
            .to_lowercase()
            .split_whitespace()
            .all(|word| haystack.contains(word))
    }
}

macro_rules! key {
    ($id:literal, $trigger:literal, $group:ident, $label:literal) => {
        Key {
            id: $id,
            trigger: $trigger,
            group: Group::$group,
            label: $label,
            note: None,
        }
    };
    ($id:literal, $trigger:literal, $group:ident, $label:literal, $note:literal) => {
        Key {
            id: $id,
            trigger: $trigger,
            group: Group::$group,
            label: $label,
            note: Some($note),
        }
    };
}

/// Every key Sharpr answers to.
pub static KEYS: &[Key] = &[
    // Modes: getting in and out, from anywhere.
    key!("help.keys", "<Control>question", Modes, "Keys (this sheet)"),
    key!(
        "table.open",
        "<Alt>t",
        Modes,
        "Table: the folder, bucket, Edit Bench, search or selection"
    ),
    key!(
        "compare.open",
        "<Control><Shift>c",
        Modes,
        "Compare the selection (2–50 images)"
    ),
    key!(
        "crop.open",
        "<Control><Shift>g",
        Modes,
        "Edit with a 16:9 crop (starts on the guide when shown)",
        "on the Edit Bench: Crop Copy"
    ),
    key!(
        "crop.phone",
        "<Control><Alt>g",
        Modes,
        "Edit with a phone crop (Galaxy S25, 19.5:9)",
        "on the Edit Bench: Crop for Phone"
    ),
    key!("edit.open", "<Control>e", Modes, "Edit the picture"),
    key!(
        "search.focus",
        "<Control>f",
        Modes,
        "Search: describe images, or filters such as 4k png 16:9",
        "press / or start typing anywhere to open the search overlay"
    ),
    key!(
        "go.to",
        "<Control>l",
        Modes,
        "Go to a folder, bucket or Workbench by name"
    ),
    key!(
        "view.sidebar",
        "F9",
        Modes,
        "Show or hide the Library sidebar",
        "with the focus on its edge, ← and → resize it and Enter resets it"
    ),
    key!("view.fullscreen", "F11", Modes, "Fullscreen presentation"),
    key!(
        "browse.escape",
        "Escape",
        Modes,
        "Back out: Info, search, selection, then fullscreen"
    ),
    // Browse.
    key!("browse.previous", "<Alt>Left", Browse, "Previous image"),
    key!("browse.next", "<Alt>Right", Browse, "Next image"),
    key!(
        "go.back",
        "<Alt><Shift>Left",
        Browse,
        "Back to the last place, as you left it",
        "or the mouse's back button"
    ),
    key!(
        "go.forward",
        "<Alt><Shift>Right",
        Browse,
        "Forward again",
        "or the mouse's forward button"
    ),
    key!(
        "browse.fit",
        "<Control>0",
        Browse,
        "Fit the image to the viewer"
    ),
    key!(
        "browse.select-all",
        "<Control>a",
        Browse,
        "Select all images shown"
    ),
    key!(
        "browse.extend",
        "<Shift>Up|<Shift>Down",
        Browse,
        "Extend or shrink the selection",
        "also with Page Up/Down, Home/End, or Ctrl+Shift to add"
    ),
    key!(
        "browse.focus-move",
        "<Control>Up|<Control>Down",
        Browse,
        "Move focus without changing the selection"
    ),
    key!(
        "browse.toggle-focus",
        "<Control>space",
        Browse,
        "Toggle the focused image in the selection"
    ),
    key!("browse.bucket", "<Control>b", Browse, "Add to a bucket…"),
    key!(
        "browse.bucket-again",
        "<Control><Shift>b",
        Browse,
        "Add to the last bucket again"
    ),
    key!(
        "browse.copy",
        "<Control>c",
        Browse,
        "Copy the image to the clipboard"
    ),
    key!("browse.copy-files", "<Control><Alt>c", Browse, "Copy files"),
    key!(
        "browse.cut-files",
        "<Control>x",
        Browse,
        "Cut files for a move in Sharpr"
    ),
    key!(
        "browse.paste-files",
        "<Control>v",
        Browse,
        "Paste files here"
    ),
    key!(
        "browse.duplicate",
        "<Control>d",
        Browse,
        "Duplicate the image"
    ),
    key!("browse.export", "<Control><Shift>e", Browse, "Export…"),
    key!("browse.info", "<Control>i", Browse, "Info: pin the readout"),
    key!(
        "browse.guide",
        "<Control>g",
        Browse,
        "Show or hide the 16:9 guide"
    ),
    key!(
        "browse.similar",
        "<Control><Shift>s",
        Browse,
        "Show Similar"
    ),
    key!("browse.rename", "F2", Browse, "Rename…"),
    key!("browse.trash", "Delete", Browse, "Move to the trash"),
    key!(
        "browse.open-default",
        "Return",
        Browse,
        "Open in the default viewer"
    ),
    key!(
        "browse.menu",
        "<Shift>F10|Menu",
        Browse,
        "Image or sidebar row menu"
    ),
    key!(
        "receipt.undo",
        "<Control>z",
        Browse,
        "Undo the action on the receipt line",
        "only while its receipt is showing"
    ),
    key!(
        "present.step",
        "Left|Right|Up|Down",
        Browse,
        "Previous / next image in fullscreen"
    ),
    key!(
        "present.jump",
        "Page_Up|Page_Down",
        Browse,
        "Five images back / on in fullscreen"
    ),
    key!(
        "present.ends",
        "Home|End",
        Browse,
        "First / last image in fullscreen"
    ),
    // Edit Bench.
    key!("work.send", "<Control><Shift>w", Work, "Send to Edit Bench"),
    key!(
        "work.home",
        "<Control><Shift>p",
        Work,
        "Copy Winner Home… (one image on the Edit Bench)"
    ),
    key!(
        "work.open",
        "<Control><Shift>o",
        Work,
        "Open the image on the Edit Bench",
        "or the bench a receipt names"
    ),
    // Table.
    key!("table.done", "Escape", Table, "Done: back to Browse"),
    key!("table.pile", "g", Table, "Make a pile from the selection"),
    key!(
        "table.explode",
        "<Shift>g",
        Table,
        "Explode the focused pile"
    ),
    key!("table.auto-group", "a", Table, "Auto-group loose cards"),
    key!("table.tidy", "t", Table, "Tidy"),
    key!("table.fit", "0", Table, "Fit all"),
    key!("table.zoom-to", "f", Table, "Zoom to the selection or pile"),
    key!("table.zoom", "plus|minus", Table, "Zoom in / out"),
    key!("table.map", "m", Table, "Map"),
    key!("table.fold", "c", Table, "Fold or unfold the pile"),
    key!(
        "table.focus",
        "Left|Right|Up|Down",
        Table,
        "Move between cards and pile heads"
    ),
    key!(
        "table.extend",
        "<Shift>Left|<Shift>Right|<Shift>Up|<Shift>Down",
        Table,
        "Extend the selection"
    ),
    key!("table.select-all", "<Control>a", Table, "Select every card"),
    key!(
        "table.undo",
        "<Control>z",
        Table,
        "Undo a layout change",
        "layout only: file actions undo on their receipt"
    ),
    key!(
        "table.redo",
        "<Control><Shift>z",
        Table,
        "Redo a layout change"
    ),
    key!("table.peek", "space", Table, "Peek at the focused card"),
    key!(
        "table.compare",
        "<Control><Shift>c",
        Table,
        "Compare the selected cards"
    ),
    key!(
        "table.bucket",
        "<Control>b",
        Table,
        "Add cards to a bucket…",
        "on a pile head: Save Pile as Bucket…"
    ),
    key!(
        "table.trash",
        "Delete",
        Table,
        "Move the selected cards to the trash",
        "cards only; Shift+G explodes a pile"
    ),
    key!("table.rename", "F2", Table, "Rename the card or pile…"),
    key!("table.similar", "<Control><Shift>s", Table, "Show Similar"),
    key!("table.crop", "<Control><Shift>g", Table, "Crop Copy…"),
    key!(
        "table.crop-phone",
        "<Control><Alt>g",
        Table,
        "Crop for Phone…"
    ),
    key!(
        "table.home",
        "<Control><Shift>p",
        Table,
        "Copy Winner Home… (one card on the Edit Bench)"
    ),
    key!(
        "table.menu",
        "<Shift>F10|Menu",
        Table,
        "Card, pile or canvas menu"
    ),
    // Peek.
    key!("peek.close", "space|Escape", Peek, "Close Peek"),
    key!("peek.fit", "0", Peek, "Fit"),
    key!("peek.100", "1", Peek, "100%"),
    key!("peek.200", "2", Peek, "200%"),
    key!("peek.400", "4", Peek, "400%"),
    key!("peek.step", "Left|Right", Peek, "Previous / next card"),
    // Compare.
    key!("compare.keep-left", "Left", Compare, "Keep Left"),
    key!("compare.keep-right", "Right", Compare, "Keep Right"),
    key!("compare.flip", "space", Compare, "Flip between the pair"),
    key!(
        "compare.choose",
        "l|r",
        Compare,
        "Show the focused thumbnail left / right"
    ),
    key!(
        "compare.choose-right",
        "Return",
        Compare,
        "Show the focused thumbnail right"
    ),
    key!(
        "compare.undo",
        "<Control>z",
        Compare,
        "Undo the last choice"
    ),
    key!("compare.done", "Escape", Compare, "Done"),
    // Replace.
    key!("replace.replace", "r", Replace, "Replace the original"),
    key!("replace.skip", "s", Replace, "Skip, leave both"),
    key!("replace.both", "b", Replace, "Keep both"),
    key!("replace.undo", "<Control>z", Replace, "Back one image"),
    key!("replace.done", "Escape", Replace, "Done: end the review"),
    // Edit.
    key!(
        "edit.save",
        "<Control>s",
        Edit,
        "Save, or what the big button says",
        "the original is always kept"
    ),
    key!(
        "edit.save-next",
        "<Control>Return",
        Edit,
        "Save, then edit the next picture with the same shape"
    ),
    key!("edit.copy", "<Control><Shift>e", Edit, "Save copy…"),
    key!("edit.done", "Escape|<Control>e", Edit, "Done"),
    key!("edit.original", "m", Edit, "Hold to see the original"),
    key!(
        "edit.step",
        "Page_Up|Page_Down",
        Edit,
        "Edit the previous / next picture"
    ),
    key!("edit.wide", "d", Edit, "Desktop: 16:9"),
    key!("edit.phone", "p", Edit, "Phone: Galaxy S25, 19.5:9"),
    key!("edit.free", "f", Edit, "Free shape"),
    key!("edit.turn", "x", Edit, "Selection: portrait or landscape"),
    key!("edit.center", "c", Edit, "Centre the selection"),
    key!(
        "edit.rotate",
        "bracketleft|bracketright",
        Edit,
        "Turn the picture left / right"
    ),
    key!("edit.flip", "h", Edit, "Flip the picture"),
    key!(
        "edit.move",
        "Left|Right|Up|Down",
        Edit,
        "Move the selection",
        "with Shift to resize, with Alt ten steps; with no selection, Up and Down change the picture"
    ),
    key!(
        "edit.undo",
        "<Control>z",
        Edit,
        "Undo a change, or the last save while its receipt shows"
    ),
    key!("edit.redo", "<Control><Shift>z", Edit, "Redo"),
    // Crop.
    key!("crop.save", "Return", Crop, "Save Copy"),
    key!("crop.cancel", "Escape", Crop, "Cancel"),
    key!("crop.wide", "d", Crop, "Desktop: 16:9"),
    key!("crop.to-phone", "p", Crop, "Phone: Galaxy S25, 19.5:9"),
    key!("crop.free", "f", Crop, "Free shape"),
    key!("crop.turn", "x", Crop, "Turn: portrait or landscape"),
    key!(
        "crop.move",
        "Left|Right|Up|Down",
        Crop,
        "Move the selection"
    ),
    key!(
        "crop.resize",
        "<Shift>Left|<Shift>Right|<Shift>Up|<Shift>Down",
        Crop,
        "Resize from the corner"
    ),
    key!(
        "crop.big-step",
        "<Alt>Left|<Alt>Right|<Alt>Up|<Alt>Down",
        Crop,
        "Ten steps at a time",
        "with Shift too to resize"
    ),
    key!("crop.center", "c", Crop, "Centre the selection"),
    key!("edit.version", "v", Edit, "The next version", "Shift+V goes back"),
    key!("paint.run", "Return", Paint, "Send it"),
    key!("paint.cancel", "Escape", Paint, "Stop painting"),
    key!("paint.box", "r", Paint, "Box"),
    key!("paint.brush", "b", Paint, "Brush"),
    key!(
        "paint.size",
        "bracketleft|bracketright",
        Paint,
        "Smaller / larger brush"
    ),
    key!("paint.undo", "<Control>z", Paint, "Undo the last stroke"),
    key!("review.keep", "k", Review, "Keep, and on to the next"),
    key!("review.drop", "x|Delete", Review, "Drop, and on to the next"),
    key!("review.step", "Left|Right", Review, "Previous / next"),
    key!("review.view", "s", Review, "Split or side by side"),
    key!("review.zoom", "z", Review, "Whole picture or 100%"),
    key!("review.save", "<Control>s", Review, "Save what is kept"),
    key!("review.done", "Escape", Review, "Done; the answers stay"),
];

/// The one line telling the two kinds of Undo apart.
pub const UNDO_NOTE: &str = "Ctrl+Z on the Table undoes layout only. A file action's Undo Ctrl+Z is on its receipt line, at the foot of the viewer.";

/// The key declared as `id`.
pub fn get(id: &str) -> Option<&'static Key> {
    KEYS.iter().find(|key| key.id == id)
}

/// The compact cap of the key declared as `id`. Panics on an unknown id,
/// so a typo fails every test that builds the control.
pub fn cap_of(id: &str) -> String {
    get(id)
        .unwrap_or_else(|| panic!("{id} is not in keys.rs"))
        .keycap()
}

struct Parsed<'a> {
    control: bool,
    shift: bool,
    alt: bool,
    super_: bool,
    name: &'a str,
}

fn parse(trigger: &str) -> Parsed<'_> {
    let mut parsed = Parsed {
        control: false,
        shift: false,
        alt: false,
        super_: false,
        name: trigger,
    };
    while let Some(rest) = parsed.name.strip_prefix('<') {
        let Some(end) = rest.find('>') else { break };
        match &rest[..end] {
            "Control" | "Primary" | "Ctrl" => parsed.control = true,
            "Shift" => parsed.shift = true,
            "Alt" => parsed.alt = true,
            "Super" => parsed.super_ = true,
            _ => {}
        }
        parsed.name = &rest[end + 1..];
    }
    parsed
}

fn key_name(name: &str, compact: bool) -> String {
    let fixed = match name {
        "Escape" => Some("Esc"),
        "Return" | "KP_Enter" => Some("Enter"),
        "Delete" => Some(if compact { "Del" } else { "Delete" }),
        "space" => Some("Space"),
        "question" => Some("?"),
        "plus" => Some("+"),
        "minus" => Some("-"),
        "equal" => Some("="),
        "bracketleft" => Some("["),
        "bracketright" => Some("]"),
        "Left" => Some(if compact { "←" } else { "Left" }),
        "Right" => Some(if compact { "→" } else { "Right" }),
        "Up" => Some(if compact { "↑" } else { "Up" }),
        "Down" => Some(if compact { "↓" } else { "Down" }),
        "Page_Up" => Some(if compact { "PgUp" } else { "Page Up" }),
        "Page_Down" => Some(if compact { "PgDn" } else { "Page Down" }),
        _ => None,
    };
    match fixed {
        Some(text) => text.to_string(),
        None if name.chars().count() == 1 => name.to_uppercase(),
        None => name.to_string(),
    }
}

fn one(trigger: &str, compact: bool) -> String {
    let parsed = parse(trigger);
    let mut text = String::new();
    if parsed.super_ {
        text.push_str("Super+");
    }
    if parsed.control {
        text.push_str("Ctrl+");
    }
    if parsed.alt {
        text.push_str("Alt+");
    }
    if parsed.shift {
        text.push_str(if compact { "⇧" } else { "Shift+" });
    }
    text.push_str(&key_name(parsed.name, compact));
    text
}

/// A GTK trigger as a compact key cap: `<Control><Shift>c` → `Ctrl+⇧C`.
pub fn cap(trigger: &str) -> String {
    trigger
        .split('|')
        .map(|part| one(part, true))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A GTK trigger in prose: `<Control><Shift>c` → `Ctrl+Shift+C`.
pub fn prose(trigger: &str) -> String {
    trigger
        .split('|')
        .map(|part| one(part, false))
        .collect::<Vec<_>>()
        .join(" or ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notation_is_linux() {
        assert_eq!(cap("<Control><Shift>c"), "Ctrl+⇧C");
        assert_eq!(prose("<Control><Shift>c"), "Ctrl+Shift+C");
        assert_eq!(cap("<Alt>t"), "Alt+T");
        assert_eq!(cap("Escape"), "Esc");
        assert_eq!(cap("<Control>question"), "Ctrl+?");
        assert_eq!(cap("<Shift>g"), "⇧G");
        assert_eq!(prose("<Shift>F10|Menu"), "Shift+F10 or Menu");
        assert_eq!(cap("<Control><Shift>o"), "Ctrl+⇧O");
        assert_eq!(cap("<Control>z"), "Ctrl+Z");
        for key in KEYS {
            for text in [key.keycap(), key.prose(), key.label.to_string()] {
                assert!(!text.contains('⌃'), "{}: {text}", key.id);
                assert!(!text.contains('⌘'), "{}: {text}", key.id);
            }
        }
    }

    #[test]
    fn every_group_is_populated_and_ids_are_unique() {
        for group in Group::ALL {
            assert!(
                KEYS.iter().filter(|key| key.group == group).count() >= 3,
                "{group:?} has keys"
            );
        }
        let mut ids: Vec<_> = KEYS.iter().map(|key| key.id).collect();
        ids.sort_unstable();
        let before = ids.len();
        ids.dedup();
        assert_eq!(before, ids.len(), "ids are unique");
        // A trigger is in one place per group.
        for group in Group::ALL {
            let mut triggers: Vec<_> = KEYS
                .iter()
                .filter(|key| key.group == group)
                .flat_map(|key| key.trigger.split('|'))
                .collect();
            triggers.sort_unstable();
            let before = triggers.len();
            triggers.dedup();
            assert_eq!(before, triggers.len(), "{group:?} repeats a trigger");
        }
    }

    #[test]
    fn the_active_mode_comes_first() {
        assert_eq!(&order(Mode::Table)[..2], &[Group::Table, Group::Peek]);
        assert_eq!(order(Mode::Compare)[0], Group::Compare);
        assert_eq!(order(Mode::Replace)[0], Group::Replace);
        assert_eq!(order(Mode::Edit)[0], Group::Edit);
        assert_eq!(order(Mode::Crop)[0], Group::Crop);
        assert_eq!(order(Mode::Review)[0], Group::Review);
        assert_eq!(
            &order(Mode::Browse)[..3],
            &[Group::Modes, Group::Browse, Group::Work]
        );
        for mode in [
            Mode::Browse,
            Mode::Table,
            Mode::Compare,
            Mode::Replace,
            Mode::Edit,
            Mode::Crop,
            Mode::Review,
        ] {
            let mut groups = order(mode);
            groups.sort();
            assert_eq!(groups, Group::ALL.to_vec());
        }
    }

    #[test]
    fn filters_match_label_key_and_group() {
        let compare = get("compare.open").unwrap();
        assert!(compare.matches("compare"));
        assert!(compare.matches("ctrl+⇧c"));
        assert!(compare.matches("ctrl+shift+c"));
        assert!(compare.matches("modes sel"));
        assert!(!compare.matches("crop"));
        assert!(get("table.undo").unwrap().matches("receipt"));
        assert_eq!(cap_of("table.open"), "Alt+T");
    }
}
