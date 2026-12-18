//! A copy of a picture opened in another program. It lies in a folder of its
//! own inside the picture's, and every save there becomes a version here,
//! also one made while Sharpr was closed.

use super::*;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Handoff {
    tag: String,
    pub program: String,
    /// The copy the program was given.
    pub file: String,
    /// What has been taken over already, by file name.
    seen: Vec<Kept>,
    /// The version the program's saves go to.
    pub version: Option<String>,
}

/// Files other programs write that Sharpr can show as a picture.
const READS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];

impl Handoff {
    pub(super) fn is_sound(&self) -> bool {
        is_tag(&self.tag) && Path::new(&self.file).file_name() == Some(self.file.as_ref())
    }

    fn folder(&self) -> String {
        format!("open-{}", self.tag)
    }
}

/// What came of looking at the open copies.
#[derive(Debug, Default, PartialEq)]
pub struct Returned {
    /// `(picture, program)` whose version is new or updated.
    pub updated: Vec<(PathBuf, String)>,
    /// `(program, file name)` saved in the program's own format, which
    /// Sharpr can't show.
    pub own_format: Vec<(String, String)>,
}

impl Vault {
    /// Puts `png` beside the picture for `program` to open. Returns its path.
    pub fn hand_off(&self, path: &Path, program: &str, png: &[u8]) -> Result<PathBuf> {
        let record = self.begin(path)?;
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let file = format!("{stem}.png");
        let (_, target) = self.amend(&record.id, |folder, record| {
            let handoff = Handoff {
                tag: unique(&record.id),
                program: program.into(),
                seen: vec![Kept {
                    file: file.clone(),
                    hash: hash_bytes(png),
                }],
                file,
                version: None,
            };
            let name = handoff.folder();
            folder.mkdir(Path::new(&name))?;
            let inside = folder.child(Path::new(&name))?;
            write_verified(&inside, Path::new(&handoff.file), png, None)?;
            let target = self.root.join(&record.id).join(&name).join(&handoff.file);
            record.handoffs.push(handoff);
            Ok(target)
        })?;
        Ok(target)
    }

    pub fn has_handoffs(&self) -> bool {
        let records = self.records();
        let records = records.as_ref().unwrap();
        records.values().any(|r| !r.handoffs.is_empty())
    }

    /// Takes over what the programs have saved since the last look. Cheap
    /// when nothing has changed.
    pub fn collect_handoffs(&self) -> Returned {
        let mut returned = Returned::default();
        for record in self.all() {
            for handoff in &record.handoffs {
                let folder = self.root.join(&record.id).join(handoff.folder());
                let Ok(entries) = std::fs::read_dir(&folder) else {
                    continue;
                };
                let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
                files.sort();
                for file in files {
                    self.collect_one(&record.id, handoff, &file, &mut returned);
                }
            }
        }
        returned
    }

    fn collect_one(&self, id: &str, handoff: &Handoff, file: &Path, returned: &mut Returned) {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let ending = extension(file);
        let seen = |hash: &str| {
            handoff
                .seen
                .iter()
                .any(|seen| seen.file == *name && seen.hash == hash)
        };
        // A program may still be writing it; the next look gets it.
        let Ok(open) = File::open(file) else { return };
        if being_written(&open).unwrap_or(false) {
            return;
        }
        let readable = READS.contains(&ending.as_str());
        if !readable && !matches!(ending.as_str(), "kra" | "xcf" | "ora" | "psd") {
            return;
        }
        let Ok(hash) = hash_open_file(open) else {
            return;
        };
        if seen(&hash) {
            return;
        }
        let bytes = if readable {
            match std::fs::read(file) {
                Ok(bytes) if hash_bytes(&bytes) == hash && format::decode(&bytes).is_ok() => bytes,
                _ => return,
            }
        } else {
            Vec::new()
        };
        let done = self.amend(id, |folder, record| {
            let version;
            if readable {
                let kept = Self::keep_bytes(folder, "version", ending.as_str(), &bytes)?;
                // Later saves replace the version, unless it is in use.
                let used = record.in_folder().map(|v| v.id.clone());
                let current = record.handoffs.iter().find(|h| h.tag == handoff.tag);
                let current = current
                    .and_then(|h| h.version.clone())
                    .filter(|id| used.as_ref() != Some(id));
                let existing = record
                    .versions
                    .iter_mut()
                    .find(|v| v.is_shown() && Some(&v.id) == current.as_ref());
                match existing {
                    Some(existing) => {
                        let old = existing.kept().cloned();
                        existing.source = Source::Kept(kept);
                        existing.standing = Standing::Undecided;
                        version = Some(existing.id.clone());
                        // The program's own folder has what follows it.
                        if let Some(old) = old.filter(|old| record.kept(&old.hash).is_none()) {
                            let name = Path::new(&old.file);
                            if hash_in(folder, name)?.as_ref() == Some(&old.hash) {
                                folder.unlink(name)?;
                            }
                        }
                    }
                    None => {
                        let mut new = record.new_version(
                            &format!("From {}", handoff.program),
                            Source::Kept(kept),
                            Recipe::default(),
                            Standing::Undecided,
                        );
                        new.baked = true;
                        version = Some(new.id.clone());
                        record.versions.push(new);
                    }
                }
            } else {
                version = None;
            }
            if let Some(open) = record.handoffs.iter_mut().find(|h| h.tag == handoff.tag) {
                open.seen.retain(|seen| seen.file != *name);
                open.seen.push(Kept {
                    file: name.to_string(),
                    hash,
                });
                if version.is_some() {
                    open.version = version;
                }
            }
            Ok(())
        });
        match done {
            Ok((record, ())) if readable => {
                returned
                    .updated
                    .push((record.path, handoff.program.clone()));
            }
            Ok(_) => returned
                .own_format
                .push((handoff.program.clone(), name.to_string())),
            Err(error) => eprintln!("[edit] {}: {error}", file.display()),
        }
    }

    /// Stops watching the copies of this picture. A copy nobody changed goes;
    /// anything a program saved beside it stays.
    pub fn end_handoffs(&self, id: &str) -> Result<Record> {
        let (record, ()) = self.amend(id, |folder, record| {
            for handoff in std::mem::take(&mut record.handoffs) {
                let Ok(inside) = folder.child(Path::new(&handoff.folder())) else {
                    continue;
                };
                for seen in &handoff.seen {
                    let name = Path::new(&seen.file);
                    if READS.contains(&extension(name).as_str())
                        && hash_in(&inside, name)?.as_ref() == Some(&seen.hash)
                    {
                        inside.unlink(name)?;
                    }
                }
                folder.remove_empty(&inside);
            }
            Ok(())
        })?;
        Ok(record)
    }
}
