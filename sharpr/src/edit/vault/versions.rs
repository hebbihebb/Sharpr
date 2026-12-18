//! Other takes on a picture: a crop put aside, an upscale, a file back from
//! another program, or a picture elsewhere the user linked. They live beside
//! the kept original and never change the folder by themselves.

use super::*;

/// What a version's recipe applies to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Source {
    Kept(Kept),
    /// Another picture, left where it is.
    Linked(PathBuf),
}

/// The user's answer in a review, kept so it can be finished another day.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mark {
    #[default]
    None,
    Keep,
    Drop,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Standing {
    /// Nothing to choose: used once, or put aside on purpose.
    #[default]
    Decided,
    /// New, and the user hasn't said what becomes of it.
    Undecided,
    /// From a batch, waiting in the review.
    Review(Mark),
    /// Dropped by the user; its file goes at the next start, so Undo can
    /// still bring it back.
    Dropped,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Version {
    pub id: String,
    pub label: String,
    pub source: Source,
    #[serde(default)]
    pub recipe: Recipe,
    /// Seconds since 1970.
    pub made: i64,
    #[serde(default)]
    pub standing: Standing,
    /// Its pixels were made by something that can't be replayed, so what an
    /// earlier crop cut off isn't in it.
    #[serde(default)]
    pub baked: bool,
}

impl Version {
    pub fn kept(&self) -> Option<&Kept> {
        match &self.source {
            Source::Kept(kept) => Some(kept),
            Source::Linked(_) => None,
        }
    }

    pub fn link(&self) -> Option<&PathBuf> {
        match &self.source {
            Source::Linked(path) => Some(path),
            Source::Kept(_) => None,
        }
    }

    pub fn is_undecided(&self) -> bool {
        self.standing == Standing::Undecided
    }

    pub fn is_shown(&self) -> bool {
        self.standing != Standing::Dropped
    }
}

impl Record {
    pub(super) fn new_version(
        &self,
        label: &str,
        source: Source,
        recipe: Recipe,
        standing: Standing,
    ) -> Version {
        Version {
            id: unique(&self.id),
            label: label.into(),
            source,
            recipe,
            made: std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64),
            standing,
            baked: false,
        }
    }

    pub fn version(&self, id: &str) -> Option<&Version> {
        self.versions.iter().find(|v| v.id == id)
    }

    /// The versions to show, oldest first.
    pub fn shown(&self) -> impl Iterator<Item = &Version> {
        self.versions.iter().filter(|v| v.is_shown())
    }

    pub fn undecided(&self) -> impl Iterator<Item = &Version> {
        self.versions.iter().filter(|v| v.is_undecided())
    }

    /// The version that is in the folder now, if it is one.
    pub fn in_folder(&self) -> Option<&Version> {
        self.shown().find(|v| {
            v.kept().is_some_and(|k| k.hash == self.head.base.hash) && v.recipe == self.head.recipe
        })
    }

    /// The user put `next` in the folder. What was there stays as a version
    /// unless `next` is only another crop of the same picture.
    pub(super) fn settle_versions(&mut self, next: &State) {
        let other = next.base.hash != self.head.base.hash || next.recipe.is_identity();
        if other && !self.is_original() && self.in_folder().is_none() {
            let version = self.new_version(
                "Edited",
                Source::Kept(self.head.base.clone()),
                self.head.recipe.clone(),
                Standing::Decided,
            );
            self.versions.push(version);
        }
        for version in &mut self.versions {
            let used = version.kept().is_some_and(|k| k.hash == next.base.hash)
                && version.recipe == next.recipe
                && matches!(version.standing, Standing::Review(_));
            if version.is_undecided() || used {
                version.standing = Standing::Decided;
            }
        }
    }

    pub(super) fn reopen_versions(&mut self, ids: &[String]) {
        for version in &mut self.versions {
            if ids.contains(&version.id) && version.standing == Standing::Decided {
                version.standing = Standing::Undecided;
            }
        }
    }
}

impl Vault {
    /// The record of the picture at `path`, made now if it has none, so
    /// versions can be added to it while it stays untouched.
    pub fn begin(&self, path: &Path) -> Result<Record> {
        let mounts = Mounts::read()?;
        let mut guard = self.records();
        let records = guard.as_mut().unwrap();
        self.settle(records, path, &mounts)?;
        let live = open_live(path, &mounts)?;
        let found = self.find(records, path, &live.hash);
        let (folder, record) = self.prepare(found, path, &live, &mounts)?;
        Self::write_record(&folder, records, &record)?;
        Ok(record)
    }

    pub fn record(&self, id: &str) -> Option<Record> {
        self.records().as_ref().unwrap().get(id).cloned()
    }

    /// Changes the notes about a picture, never the picture.
    pub(super) fn amend<T>(
        &self,
        id: &str,
        change: impl FnOnce(&Directory, &mut Record) -> Result<T>,
    ) -> Result<(Record, T)> {
        let mounts = Mounts::read()?;
        let mut guard = self.records();
        let records = guard.as_mut().unwrap();
        let mut record = records.get(id).cloned().ok_or_else(|| {
            SaveError::Failed("The kept original of this picture is missing".into())
        })?;
        let folder = self.open_folder(id, &mounts)?;
        let result = change(&folder, &mut record)?;
        Self::write_record(&folder, records, &record)?;
        Ok((record, result))
    }

    /// Keep the staged base and replay any remaining edits through the usual
    /// undoable swap. The caller supplies the hash seen when editing began.
    pub fn save_staged_bytes(
        &self,
        path: &Path,
        expected: &str,
        bytes: &[u8],
        recipe: Option<&Recipe>,
        label: &str,
    ) -> Result<Saved> {
        let record = self.begin(path)?;
        if record.head.hash != expected {
            return Err(SaveError::Changed);
        }
        self.add_version(&record.id, label, bytes, Standing::Decided)?;
        self.save(
            path,
            expected,
            &hash_bytes(bytes),
            recipe.unwrap_or(&Recipe::default()),
        )
    }

    /// Adds a finished picture as a version. Returns the version's id.
    pub fn add_version(
        &self,
        id: &str,
        label: &str,
        bytes: &[u8],
        standing: Standing,
    ) -> Result<(Record, String)> {
        // Nothing goes in that can't be opened again.
        format::decode(bytes)?;
        self.amend(id, |folder, record| {
            let kept = Self::keep_bytes(folder, "version", ending(bytes), bytes)?;
            if let Some(same) = record
                .shown()
                .find(|v| v.kept() == Some(&kept) && v.recipe.is_identity())
            {
                return Ok(same.id.clone());
            }
            let mut version =
                record.new_version(label, Source::Kept(kept), Recipe::default(), standing);
            version.baked = true;
            record.versions.push(version.clone());
            Ok(version.id)
        })
    }

    /// Puts what the canvas shows aside as a version. The folder stays as it
    /// is. `base` is the hash the recipe applies to.
    pub fn keep_version(&self, path: &Path, base: &str, recipe: &Recipe) -> Result<Record> {
        let record = self.begin(path)?;
        let (record, ()) = self.amend(&record.id, |folder, record| {
            let source = match record.kept(base).cloned() {
                Some(kept) => kept,
                None => {
                    let link = record
                        .versions
                        .iter()
                        .filter_map(Version::link)
                        .find_map(|p| std::fs::read(p).ok().filter(|b| hash_bytes(b) == base));
                    let bytes = link.ok_or(SaveError::Changed)?;
                    Self::keep_bytes(folder, "base", ending(&bytes), &bytes)?
                }
            };
            let same = record
                .shown()
                .any(|v| v.kept() == Some(&source) && v.recipe == *recipe);
            if same {
                return Err(SaveError::Unchanged);
            }
            let baked = record.shown().any(|v| v.baked && v.kept() == Some(&source));
            let mut version = record.new_version(
                "Put aside",
                Source::Kept(source),
                recipe.clone(),
                Standing::Decided,
            );
            version.baked = baked;
            record.versions.push(version);
            Ok(())
        })?;
        Ok(record)
    }

    /// Says that another picture is a version of the one at `path`. Neither
    /// file is touched.
    pub fn link_version(&self, path: &Path, other: &Path) -> Result<Record> {
        if path == other {
            return Err(SaveError::Failed("That is the same picture".into()));
        }
        let record = self.begin(path)?;
        let (record, ()) = self.amend(&record.id, |_, record| {
            if record.shown().any(|v| v.link().is_some_and(|l| l == other)) {
                return Err(SaveError::Failed("It is a version of it already".into()));
            }
            let label = other.file_name().unwrap_or_default().to_string_lossy();
            let version = record.new_version(
                &label,
                Source::Linked(other.into()),
                Recipe::default(),
                Standing::Decided,
            );
            record.versions.push(version);
            Ok(())
        })?;
        Ok(record)
    }

    /// The pictures with versions the user hasn't decided about, newest first.
    pub fn undecided(&self) -> Vec<PathBuf> {
        let mut undecided: Vec<(i64, PathBuf)> = self
            .all()
            .into_iter()
            .filter_map(|record| {
                let newest = record.undecided().map(|v| v.made).max()?;
                Some((newest, record.path))
            })
            .filter(|(_, path)| path.is_file())
            .collect();
        undecided.sort_by(|a, b| b.cmp(a));
        undecided.dedup_by(|a, b| a.1 == b.1);
        undecided.into_iter().map(|(_, path)| path).collect()
    }

    /// What batches brought back and still waits for an answer, as `(picture's
    /// record, version, answer)`. Pictures that are gone or in a `disabled`
    /// folder wait unseen.
    pub fn in_review(&self, disabled: &[PathBuf]) -> Vec<(Record, Version, Mark)> {
        let mut waiting = Vec::new();
        for record in self.all() {
            let hidden = disabled
                .iter()
                .any(|folder| record.path.starts_with(folder));
            let of = |v: &Version| match v.standing {
                Standing::Review(mark) => Some((record.clone(), v.clone(), mark)),
                _ => None,
            };
            let found: Vec<_> = record.versions.iter().filter_map(of).collect();
            if !hidden && !found.is_empty() && record.path.is_file() {
                waiting.extend(found);
            }
        }
        waiting
    }

    /// Nothing about the pictures at `paths` is left to decide. Returns the
    /// records and the versions that were open, for `reopen`.
    pub fn decide(&self, paths: &[PathBuf]) -> Result<Vec<(String, Vec<String>)>> {
        let mut decided = Vec::new();
        for record in self.all() {
            if !paths.contains(&record.path) {
                continue;
            }
            let open: Vec<String> = record.undecided().map(|v| v.id.clone()).collect();
            if !open.is_empty() {
                self.set_standing(&record.id, &open, Standing::Decided)?;
                decided.push((record.id, open));
            }
        }
        Ok(decided)
    }

    /// Undoes `decide`.
    pub fn reopen(&self, decided: &[(String, Vec<String>)]) -> Result<()> {
        for (record, versions) in decided {
            self.amend(record, |_, record| {
                record.reopen_versions(versions);
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Sharpr moved or renamed these pictures itself: their records and the
    /// links to them follow. Returns whether any did.
    pub fn moved(&self, moves: &[(PathBuf, PathBuf)]) -> bool {
        let to = |path: &Path| moves.iter().find(|(from, _)| from == path);
        let touched: Vec<String> = self
            .all()
            .into_iter()
            // An unfinished save still has to find the picture where it was.
            .filter(|record| record.pending.is_none())
            .filter(|record| {
                let links = record.versions.iter().filter_map(Version::link);
                links.chain([&record.path]).any(|path| to(path).is_some())
            })
            .map(|record| record.id)
            .collect();
        for id in &touched {
            let followed = self.amend(id, |_, record| {
                if let Some((_, new)) = to(&record.path) {
                    record.path = new.clone();
                }
                for version in &mut record.versions {
                    if let Source::Linked(path) = &mut version.source {
                        if let Some((_, new)) = to(path) {
                            *path = new.clone();
                        }
                    }
                }
                Ok(())
            });
            if let Err(error) = followed {
                eprintln!("[edit] couldn't follow a moved picture: {error}");
            }
        }
        !touched.is_empty()
    }

    pub fn set_standing(
        &self,
        id: &str,
        versions: &[String],
        standing: Standing,
    ) -> Result<Record> {
        let (record, ()) = self.amend(id, |_, record| {
            for version in &mut record.versions {
                if versions.contains(&version.id) {
                    version.standing = standing;
                }
            }
            Ok(())
        })?;
        Ok(record)
    }

    /// Where a version's picture is, its hash and its recipe, to open it.
    pub fn open_version(&self, id: &str, version: &str) -> Result<(PathBuf, String, Recipe)> {
        let record = self.record(id);
        let found = record
            .as_ref()
            .and_then(|r| r.version(version).map(|v| (r, v)));
        let (record, version) =
            found.ok_or_else(|| SaveError::Failed("This version is gone".into()))?;
        let path = match &version.source {
            Source::Kept(kept) => self.file(record, kept),
            Source::Linked(path) => path.clone(),
        };
        let hash = crate::fingerprint::hash_file(&path)
            .map_err(|_| SaveError::Failed("The file of this version is missing".into()))?;
        Ok((path, hash, version.recipe.clone()))
    }

    /// Sends the files of versions dropped before this start to the trash.
    pub fn clear_dropped(&self) {
        for record in self.all() {
            if record.versions.iter().all(Version::is_shown) {
                continue;
            }
            let _ = self.amend(&record.id, |folder, record| {
                let (dropped, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut record.versions)
                    .into_iter()
                    .partition(|v| !v.is_shown());
                record.versions = kept;
                for version in dropped {
                    let Some(file) = version.kept() else { continue };
                    let name = Path::new(&file.file);
                    if record.kept(&file.hash).is_some()
                        || !file.file.starts_with("version-")
                        || hash_in(folder, name)?.as_ref() != Some(&file.hash)
                    {
                        continue;
                    }
                    let path = self.root.join(&record.id).join(name);
                    if let Err(error) = trash(&path) {
                        eprintln!("[edit] {} stays: {error}", path.display());
                        record.versions.push(version);
                    }
                }
                Ok(())
            });
        }
    }
}

#[cfg(not(test))]
fn trash(path: &Path) -> std::io::Result<()> {
    use gtk4::{gio, prelude::FileExt};
    gio::File::for_path(path)
        .trash(gio::Cancellable::NONE)
        .map_err(std::io::Error::other)
}

/// Tests never reach the user's trash.
#[cfg(test)]
fn trash(path: &Path) -> std::io::Result<()> {
    std::fs::remove_file(path)
}

#[cfg(test)]
mod tests {
    use super::super::format::tests::{jpeg, pixels, png};
    use super::super::tests::{crop, hash, Place};
    use super::*;

    fn size(path: &Path) -> (u32, u32) {
        image::image_dimensions(path).unwrap()
    }

    #[test]
    fn a_version_goes_into_the_folder_and_what_was_there_stays_one() {
        let place = Place::new("versions");
        let original = jpeg(&pixels(80, 40), 1);
        let path = place.picture("lake.jpg", &original);
        let vault = place.vault();
        vault.save_now(&path, &hash(&path), &crop(0.2)).unwrap();
        let cropped = std::fs::read(&path).unwrap();

        // An upscale arrives while the picture is as the user left it.
        let record = vault.begin(&path).unwrap();
        let big = png(&pixels(160, 160));
        let (record, upscale) = vault
            .add_version(&record.id, "Upscale to 4K", &big, Standing::Undecided)
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), cropped);
        assert_eq!(record.undecided().count(), 1);

        // Used: a JPEG in the folder, the full-quality PNG kept.
        let (file, base, recipe) = vault.open_version(&record.id, &upscale).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), big);
        let saved = vault.save(&path, &hash(&path), &base, &recipe).unwrap();
        assert_eq!(size(&path), (160, 160));
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(format::inspect(&bytes), Ok(format::Kind::Jpeg));
        let record = saved.record;
        assert_eq!(record.in_folder().unwrap().id, upscale);
        assert_eq!(record.undecided().count(), 0);
        let labels: Vec<_> = record.shown().map(|v| v.label.as_str()).collect();
        assert_eq!(labels, ["Upscale to 4K", "Edited"]);

        // Undo brings the crop back and opens the question again.
        let undone = vault.undo(&path, &hash(&path), record.generation).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), cropped);
        assert_eq!(undone.record.undecided().count(), 1);

        // Cropping the upscale starts from the upscale, not the original.
        vault.save(&path, &hash(&path), &base, &crop(0.1)).unwrap();
        assert_eq!(size(&path), (80, 160));
        let opened = vault.open(&path).unwrap();
        assert_eq!((opened.base, opened.recipe), (file, crop(0.1)));
        // From the original again, by its own hash.
        let kept = vault.record(&record.id).unwrap().original.hash;
        vault.save(&path, &hash(&path), &kept, &crop(0.3)).unwrap();
        assert_eq!(size(&path), (40, 40));
        vault.restore(&path, &hash(&path)).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert!(vault.record(&record.id).unwrap().shown().count() >= 3);
    }

    #[test]
    fn versions_leave_an_unedited_picture_alone() {
        let place = Place::new("aside");
        let original = png(&pixels(60, 30));
        let path = place.picture("lake.png", &original);
        let vault = place.vault();
        let now = hash(&path);
        let record = vault.keep_version(&path, &now, &crop(0.2)).unwrap();
        assert_eq!(
            vault.keep_version(&path, &now, &crop(0.2)).unwrap_err(),
            SaveError::Unchanged
        );
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert!(record.is_original() && record.undecided().count() == 0);

        // A linked picture is neither moved nor copied until it is used.
        let other = place.picture("other.png", &png(&pixels(90, 90)));
        let record = vault.link_version(&path, &other).unwrap();
        assert!(vault.link_version(&path, &other).is_err());
        assert!(vault.link_version(&path, &path).is_err());
        let link = record.versions.last().unwrap().id.clone();
        let (file, base, recipe) = vault.open_version(&record.id, &link).unwrap();
        assert_eq!(file, other);
        vault.save(&path, &now, &base, &recipe).unwrap();
        assert_eq!(hash(&path), hash(&other));
        std::fs::remove_file(&other).unwrap();
        let opened = vault.open(&path).unwrap();
        assert!(opened.refusal.is_none() && opened.base.is_file());
        vault.restore(&path, &hash(&path)).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }

    #[test]
    fn a_dropped_version_goes_at_the_next_start_unless_it_is_in_use() {
        let place = Place::new("dropped-versions");
        let path = place.picture("lake.png", &png(&pixels(60, 30)));
        let vault = place.vault();
        let id = vault.begin(&path).unwrap().id;
        let add = |n: u32| {
            let bytes = png(&pixels(n, n));
            vault
                .add_version(&id, "AI", &bytes, Standing::Undecided)
                .unwrap()
                .1
        };
        let (used, loose) = (add(70), add(71));
        assert_eq!(add(71), loose, "the same result is one version");
        let (_, base, recipe) = vault.open_version(&id, &used).unwrap();
        vault.save(&path, &hash(&path), &base, &recipe).unwrap();
        let both = [used, loose.clone()];
        let record = vault.set_standing(&id, &both, Standing::Dropped).unwrap();
        let file = |version: &str| {
            let record = record.clone();
            vault.file(&record, record.version(version).unwrap().kept().unwrap())
        };
        assert_eq!(record.shown().count(), 0);
        assert!(file(&loose).exists(), "Undo can still bring it back");
        let vault = place.vault();
        vault.clear_dropped();
        assert!(!file(&loose).exists());
        assert!(file(&both[0]).exists(), "the folder's picture needs it");
        assert!(vault.record(&id).unwrap().versions.is_empty());
        vault.restore(&path, &hash(&path)).unwrap();
    }

    #[test]
    fn the_review_leaves_out_pictures_that_are_gone_or_disabled() {
        let place = Place::new("in-review");
        let vault = place.vault();
        let paths = ["a.png", "b.png"].map(|name| {
            let path = place.picture(name, &png(&pixels(40, 30)));
            let id = vault.begin(&path).unwrap().id;
            let big = png(&pixels(80, 60));
            vault
                .add_version(&id, "AI", &big, Standing::Review(Mark::None))
                .unwrap();
            path
        });
        assert_eq!(vault.in_review(&[]).len(), 2);
        let folder = paths[0].parent().unwrap().to_path_buf();
        assert!(vault.in_review(&[folder]).is_empty());
        std::fs::remove_file(&paths[0]).unwrap();
        let left = vault.in_review(&[]);
        assert_eq!((left.len(), &left[0].0.path), (1, &paths[1]));
    }

    #[test]
    fn what_another_program_saves_becomes_one_version() {
        let place = Place::new("handoff");
        let original = png(&pixels(60, 30));
        let path = place.picture("lake.png", &original);
        let vault = place.vault();
        let copy = vault.hand_off(&path, "Krita", &original).unwrap();
        assert_eq!(
            vault.collect_handoffs(),
            crate::edit::vault::handoff::Returned::default()
        );

        std::fs::write(&copy, png(&pixels(61, 30))).unwrap();
        // Also after Sharpr was closed meanwhile.
        let vault = place.vault();
        let came = vault.collect_handoffs();
        assert_eq!(came.updated, [(path.clone(), "Krita".to_string())]);
        assert_eq!(
            vault.collect_handoffs(),
            crate::edit::vault::handoff::Returned::default()
        );
        std::fs::write(&copy, png(&pixels(62, 30))).unwrap();
        std::fs::write(copy.with_file_name("again.webp"), b"half").unwrap();
        std::fs::write(copy.with_extension("kra"), b"layers").unwrap();
        let came = vault.collect_handoffs();
        assert_eq!((came.updated.len(), came.own_format.len()), (1, 1));
        let record = vault.all().pop().unwrap();
        assert_eq!(record.undecided().count(), 1);
        let (file, _, _) = vault
            .open_version(&record.id, &record.versions[0].id)
            .unwrap();
        assert_eq!(size(&file), (62, 30));
        assert_eq!(std::fs::read(&path).unwrap(), original);

        // Done with it: the program's own file is never removed.
        let record = vault.end_handoffs(&record.id).unwrap();
        assert!(!copy.exists() && copy.with_extension("kra").exists());
        assert!(record.handoffs.is_empty() && record.versions.len() == 1);
    }
}
