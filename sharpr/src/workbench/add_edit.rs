//! An image edited in another program joins its original's workspace (D67):
//! copied into `edited/` there and recorded as made from it, so Compare and
//! Send Home know the two belong together. The edit's own file is only read.
use super::*;

/// The stage folder edits from other programs go to.
pub const EDITED: &str = "edited";
/// What their rows say.
const LABEL: &str = "External edit";

/// What an edit is added to.
#[derive(Clone, Debug)]
pub enum EditTarget {
    /// The image it was made from, in a workspace or not.
    Original(PathBuf),
    /// A workspace: its original, when it has exactly one.
    Workspace(Workbench),
}

#[derive(Debug)]
pub struct AddedEdit {
    pub workbench: Workbench,
    /// Where the edit is now; its own path if it already was in the workspace.
    pub edit: PathBuf,
    /// The image it was made from, where it is now.
    pub original: Option<PathBuf>,
    /// The original, if it moved into a workspace for this.
    pub moved: Option<Sent>,
}

/// A refused edit. `stuck` is an original that moved and could not go back.
#[derive(Debug)]
pub struct Refused {
    pub error: String,
    pub stuck: Option<Box<(Sent, Workbench)>>,
}

impl From<String> for Refused {
    fn from(error: String) -> Self {
        Self { error, stuck: None }
    }
}

/// Adds `edit` to `target`. `copy` copies a file into a folder under a free
/// name and returns its path.
pub fn add_edit(
    index: &LibraryIndex,
    tags: &crate::tags::TagDatabase,
    scope: &Scope,
    edit: &Path,
    target: &EditTarget,
    copy: &dyn Fn(&Path, &Path) -> Result<PathBuf, String>,
) -> Result<AddedEdit, Refused> {
    if !crate::model::LibraryManager::is_image(edit) || !edit.is_file() {
        return Err("Choose an image file".to_string().into());
    }
    if in_disabled(scope, edit)? {
        return Err(format!("{} is inside a disabled folder", edit.display()).into());
    }
    let original = match target {
        EditTarget::Original(path) => Some(path.clone()),
        EditTarget::Workspace(bench) => sole_original(index, bench)?,
    };
    let Some(original) = original else {
        let EditTarget::Workspace(bench) = target else {
            unreachable!("an original was named");
        };
        let dir = ensure_stage_dir(&scope.at(&bench.folder.path), bench, EDITED)?;
        return Ok(AddedEdit {
            workbench: bench.clone(),
            edit: copy(edit, &dir)?,
            original: None,
            moved: None,
        });
    };
    if !crate::model::LibraryManager::is_image(&original) {
        return Err("Choose an image file as the original".to_string().into());
    }
    scope
        .library_root(&original)
        .and_then(|_| really_in_library(scope, &original))
        .map_err(|_| "Choose an original in an enabled library folder".to_string())?;
    if same_file(edit, &original)? {
        return Err("An image cannot be an edit of itself".to_string().into());
    }
    let lineage = index.edit_lineage_for_output(&original).map_err(text)?;
    if lineage.is_some_and(|made| made.root_original_path == edit || made.parent_path == edit) {
        return Err("That image was made from this one".to_string().into());
    }

    // Both in one workspace already: only the connection is missing. An image
    // that is an original itself, or already belongs to another image, is
    // copied like any other: it would otherwise become one of this original's
    // drafts, which go to the trash when the original is returned.
    if let Some(bench) = owning_bench(index, scope, &original)? {
        if owning_bench(index, scope, edit)?.is_some_and(|other| other.id == bench.id)
            && index.edit_lineage_for_output(edit).map_err(text)?.is_none()
            && !is_original(index, &bench, edit)?
        {
            let root = index.edit_lineage_for_output(&original).map_err(text)?;
            let root = root.map_or_else(|| original.clone(), |made| made.root_original_path);
            index
                .assign_edit_lineage(edit, &root, bench.id)
                .map_err(text)?;
            return Ok(AddedEdit {
                workbench: bench,
                edit: edit.to_path_buf(),
                original: Some(original),
                moved: None,
            });
        }
    }

    let staged = stage_for_edit(index, tags, scope, &original, EDITED)?;
    let added = copy(edit, &staged.stage_dir).and_then(|placed| {
        match index.record_edit_lineage(
            &placed,
            &staged.staged_source,
            None,
            staged.workbench.id,
            LABEL,
        ) {
            Ok(_) => Ok(placed),
            Err(error) => {
                // Our own fresh copy; the edit itself is where it was.
                let _ = std::fs::remove_file(&placed);
                Err(error.to_string())
            }
        }
    });
    match added {
        Ok(placed) => Ok(AddedEdit {
            workbench: staged.workbench,
            edit: placed,
            original: Some(staged.staged_source),
            moved: staged.moved,
        }),
        Err(error) => {
            if let Some(sent) = staged.moved {
                if let Err(stuck) = undo_send_to_work(index, tags, scope, &sent) {
                    return Err(Refused {
                        error: format!("{error}. The original stays on the Edit Bench: {stuck}"),
                        stuck: Some(Box::new((sent, staged.workbench))),
                    });
                }
            }
            prune_workspace(scope, &staged.workbench);
            Err(error.into())
        }
    }
}

/// Whether `bench` holds `path` as an original, whatever folder it is in.
fn is_original(index: &LibraryIndex, bench: &Workbench, path: &Path) -> Result<bool, String> {
    let origins = index.workbench_origins(bench.id).map_err(text)?;
    Ok(path.starts_with(bench.folder.path.join("originals"))
        || origins
            .iter()
            .any(|origin| bench.folder.path.join(&origin.relative_path) == path))
}

/// Whether `path`, or the file a symlink there leads to, is in a disabled
/// folder.
fn in_disabled(scope: &Scope, path: &Path) -> Result<bool, String> {
    let real = path.canonicalize().map_err(text)?;
    Ok(scope.disabled.iter().any(|folder| {
        path.starts_with(folder)
            || folder
                .canonicalize()
                .is_ok_and(|folder| real.starts_with(folder))
    }))
}

/// Refuses a path that only looks like it is in the library: a symlink out
/// of it, or into a disabled folder.
fn really_in_library(scope: &Scope, path: &Path) -> Result<(), String> {
    let real = path.canonicalize().map_err(text)?;
    let inside = scope
        .library_roots
        .iter()
        .filter_map(|root| root.canonicalize().ok())
        .any(|root| real.starts_with(root));
    if inside && !in_disabled(scope, path)? {
        Ok(())
    } else {
        Err(format!("{} is outside the library", path.display()))
    }
}

fn same_file(a: &Path, b: &Path) -> Result<bool, String> {
    let read = |path: &Path| {
        std::fs::metadata(path)
            .map(|meta| (meta.dev(), meta.ino()))
            .map_err(|error| format!("{}: {error}", path.display()))
    };
    Ok(read(a)? == read(b)?)
}

/// The one original `bench` holds; `None` if it has none, or several, so
/// nothing is guessed.
fn sole_original(index: &LibraryIndex, bench: &Workbench) -> Result<Option<PathBuf>, String> {
    let mut held = index
        .workbench_origins(bench.id)
        .map_err(text)?
        .into_iter()
        .map(|origin| bench.folder.path.join(origin.relative_path))
        .filter(|path| path.is_file());
    let first = held.next();
    Ok(first.filter(|_| held.next().is_none()))
}
