//! What an image's menu offers for making and connecting versions (D70),
//! shared by Browse and the Table so the two never drift apart.

/// One edit entry; each menu maps it to its own action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EditEntry {
    /// Edits the picture where it is, in Edit mode.
    Edit,
    /// An AI preset: its id and its label (with `…` when it asks for painting
    /// first).
    Preset {
        id: String,
        label: String,
    },
    /// The image was edited elsewhere: connect it to its original (D70).
    LinkVersion,
    /// Light and colour copied in Edit.
    PasteLook,
    Export,
}

/// Presets beyond this many get a titled section of their own.
pub(crate) const FLAT_PRESETS: usize = 8;

/// The edit entries for `count` images. `presets` are `(id, label, asks for
/// painting)`; those that need painting work on one image only. `look` says
/// whether light and colour were copied.
pub(crate) fn edit_entries(
    count: usize,
    presets: &[(String, String, bool)],
    look: bool,
) -> Vec<EditEntry> {
    let single = count == 1;
    let mut entries = Vec::new();
    if single {
        entries.push(EditEntry::Edit);
    }
    entries.extend(
        presets
            .iter()
            .filter(|(_, _, paints)| single || !paints)
            .map(|(id, label, paints)| EditEntry::Preset {
                id: id.clone(),
                label: match paints {
                    true => format!("{label}…"),
                    false if !single => format!("{label} · {count}"),
                    false => label.clone(),
                },
            }),
    );
    if look {
        entries.push(EditEntry::PasteLook);
    }
    if single {
        entries.push(EditEntry::LinkVersion);
    }
    entries.push(EditEntry::Export);
    entries
}

/// The entry's label for `count` images.
pub(crate) fn label(entry: &EditEntry, count: usize) -> String {
    match entry {
        EditEntry::Edit => "Edit".into(),
        EditEntry::Preset { label, .. } => label.clone(),
        EditEntry::LinkVersion => "Link as Version of…".into(),
        EditEntry::PasteLook if count > 1 => format!("Paste Light and Colour · {count}"),
        EditEntry::PasteLook => "Paste Light and Colour".into(),
        EditEntry::Export if count > 1 => format!("Export {count}…"),
        EditEntry::Export => "Export…".into(),
    }
}

/// The keyboard shortcut shown beside the entry.
pub(crate) fn accel(entry: &EditEntry) -> Option<&'static str> {
    match entry {
        EditEntry::Edit => Some("<Control>e"),
        EditEntry::Export => Some("<Control><Shift>e"),
        EditEntry::Preset { .. } | EditEntry::LinkVersion | EditEntry::PasteLook => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_image_gets_every_tool_and_several_what_works_on_several() {
        let presets = [
            ("up".into(), "Upscale 4K".into(), false),
            ("fix".into(), "Clean Up".into(), true),
        ];
        let labels = |count| -> Vec<String> {
            edit_entries(count, &presets, false)
                .iter()
                .map(|entry| label(entry, count))
                .collect()
        };
        assert_eq!(
            labels(1),
            [
                "Edit",
                "Upscale 4K",
                "Clean Up…",
                "Link as Version of…",
                "Export…"
            ]
        );
        assert_eq!(labels(3), ["Upscale 4K · 3", "Export 3…"]);
        assert_eq!(
            edit_entries(3, &[], true),
            [EditEntry::PasteLook, EditEntry::Export]
        );
    }
}
