//! What an image's menu offers for making versions (D66), shared by Browse
//! and the Table so the two never drift apart: outside a workspace only
//! **Edit**, **Export** and the two that connect an edit made in another
//! program to its original (D67); inside one every tool, flat, with no submenu.

/// One edit entry; each menu maps it to its own action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EditEntry {
    /// Moves the images into fresh workspaces on the Edit Bench.
    Edit,
    Crop,
    CropPhone,
    Duplicate,
    /// A ComfyUI preset: its id and its label (with `…` when it asks for a
    /// mask first).
    Preset {
        id: String,
        label: String,
    },
    /// The image was edited elsewhere: connect it to its original (D67).
    AsEditOf,
    /// Bring in a version of the image made in another program (D67).
    AddEdit,
    Export,
}

/// Presets beyond this many get a titled section of their own.
pub(crate) const FLAT_PRESETS: usize = 8;

/// The edit entries for `count` images: `in_workspace` when every one is in
/// a workspace already, `can_edit` when at least one can go into one.
/// `presets` are `(id, label, asks for a mask)`.
pub(crate) fn edit_entries(
    count: usize,
    in_workspace: bool,
    can_edit: bool,
    presets: &[(String, String, bool)],
) -> Vec<EditEntry> {
    let mut entries = Vec::new();
    if !in_workspace {
        if can_edit {
            entries.push(EditEntry::Edit);
        }
        if count == 1 {
            entries.extend([EditEntry::AsEditOf, EditEntry::AddEdit]);
        }
        entries.push(EditEntry::Export);
        return entries;
    }
    if count == 1 {
        entries.push(EditEntry::Crop);
        entries.push(EditEntry::CropPhone);
        entries.push(EditEntry::Duplicate);
        entries.extend(presets.iter().map(|(id, label, mask)| EditEntry::Preset {
            id: id.clone(),
            label: if *mask {
                format!("{label}…")
            } else {
                label.clone()
            },
        }));
        entries.extend([EditEntry::AsEditOf, EditEntry::AddEdit]);
    }
    entries.push(EditEntry::Export);
    entries
}

/// The entry's label for `count` images.
pub(crate) fn label(entry: &EditEntry, count: usize) -> String {
    match entry {
        EditEntry::Edit if count > 1 => format!("Edit {count}"),
        EditEntry::Edit => "Edit".into(),
        EditEntry::Crop => "Crop Copy…".into(),
        EditEntry::CropPhone => "Crop for Phone…".into(),
        EditEntry::Duplicate => "Duplicate".into(),
        EditEntry::Preset { label, .. } => label.clone(),
        EditEntry::AsEditOf => "Add as Edit of…".into(),
        EditEntry::AddEdit => "Add External Edit…".into(),
        EditEntry::Export if count > 1 => format!("Export {count}…"),
        EditEntry::Export => "Export…".into(),
    }
}

/// The keyboard shortcut shown beside the entry.
pub(crate) fn accel(entry: &EditEntry) -> Option<&'static str> {
    match entry {
        EditEntry::Edit => Some("<Control><Shift>w"),
        EditEntry::Crop => Some("<Control><Shift>g"),
        EditEntry::CropPhone => Some("<Control><Alt>g"),
        EditEntry::Duplicate => Some("<Control>d"),
        EditEntry::Export => Some("<Control>e"),
        EditEntry::Preset { .. } | EditEntry::AsEditOf | EditEntry::AddEdit => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn presets() -> Vec<(String, String, bool)> {
        vec![
            ("up".into(), "Upscale 4K".into(), false),
            ("fix".into(), "Clean Up".into(), true),
        ]
    }

    #[test]
    fn outside_a_workspace_only_edit_connecting_and_export_are_offered() {
        let entries = edit_entries(1, false, true, &presets());
        assert_eq!(
            entries,
            [
                EditEntry::Edit,
                EditEntry::AsEditOf,
                EditEntry::AddEdit,
                EditEntry::Export
            ]
        );
        assert_eq!(label(&entries[0], 3), "Edit 3");
        // Nothing left to move: only Export.
        assert_eq!(edit_entries(2, false, false, &[]), [EditEntry::Export]);
    }

    #[test]
    fn inside_a_workspace_every_tool_is_flat() {
        let entries = edit_entries(1, true, false, &presets());
        let labels: Vec<_> = entries.iter().map(|entry| label(entry, 1)).collect();
        assert_eq!(
            labels,
            [
                "Crop Copy…",
                "Crop for Phone…",
                "Duplicate",
                "Upscale 4K",
                "Clean Up…",
                "Add as Edit of…",
                "Add External Edit…",
                "Export…"
            ]
        );
        // Several images: what works on several.
        assert_eq!(
            edit_entries(2, true, false, &presets()),
            [EditEntry::Export]
        );
    }
}
