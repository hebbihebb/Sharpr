use super::*;
use crate::edit::{format, mask::Mask};
use crate::ui::compare_item::CompareCandidate;
use std::sync::atomic::AtomicBool;

impl Edit {
    pub(super) fn active_stage(&self) -> Option<StagedCandidate> {
        let doc = self.doc()?;
        let Shown::Staged(id) = doc.shown.borrow().clone() else {
            return None;
        };
        let mut c = self.staging.borrow().as_ref()?.get(&id)?.clone();
        c.recipe = doc.recipe();
        Some(c)
    }

    pub(super) fn ask_ai(self: &Rc<Self>, preset: &str, label: &str, mask: Option<Mask>) -> bool {
        let (Some(doc), Some(win), Some(dir)) = (
            self.editable(),
            self.window.upgrade(),
            crate::comfy::presets_dir(),
        ) else {
            return false;
        };
        let path = self.path();
        if self.pending.borrow().is_some()
            || !win.ai_ready()
            || !win.allow_file_paths([path.as_path()])
        {
            return false;
        }
        let state = win.app_state();
        let url = state.borrow().settings.workbench_bridge_url();
        let guard = crate::comfy::RunGuard {
            disabled_folders: state.borrow().disabled_folders.clone(),
            expected_stamp: None,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new(String::from("starting")));
        let progress = win.receipt_line().map(|line| {
            let (stop, status, title) = (cancel.clone(), status.clone(), label.to_owned());
            line.progress(
                label,
                move || stop.store(true, Ordering::Release),
                move || Some(format!("{title} · {}", status.lock().ok()?)),
            )
        });
        let opened = doc.opened.borrow().clone();
        let original = opened
            .record
            .as_ref()
            .map_or_else(|| path.clone(), |r| self.vault.file(r, &r.original));
        let active = self.active_stage();
        let recipe = doc.recipe();
        let stack = self.staging.borrow().clone();
        let first = stack.is_none();
        let request = self.request.load(Ordering::Acquire);
        let source = path.clone();
        let id = preset.to_owned();
        let stop = cancel.clone();
        let (tx, rx) = async_channel::bounded(1);
        self.busy.set(true);
        self.staged_busy.replace(Some(cancel.clone()));
        self.sync();
        std::thread::spawn(move || {
            let work = || -> Result<_, String> {
                let preset = crate::comfy::discover_presets(&dir)
                    .into_iter()
                    .flatten()
                    .find(|p| p.id == id)
                    .ok_or("Preset unavailable")?;
                let read = |p: &Path| {
                    guard.check_not_disabled(p).map_err(|e| e.to_string())?;
                    StagedBuffer::from_existing_file(
                        p,
                        crate::ui::compare_item::compare_asset_format(p),
                    )
                };
                let mut stack = match stack {
                    Some(s) => s,
                    None => StagingStack::new(path, read(&original)?),
                };
                if let Some(c) = active {
                    stack.select(&c.id);
                } else if opened.base_hash == stack.original().buffer.hash {
                    stack.select("original");
                } else {
                    let buffer = read(&opened.base)?;
                    if buffer.hash != opened.base_hash {
                        return Err("Picture changed while editing".into());
                    }
                    stack.select_disk(buffer, "Previous".into());
                }
                let next = stack
                    .run_ai_preset(
                        &url,
                        &preset,
                        Some(&recipe),
                        mask.as_ref(),
                        &guard,
                        &stop,
                        |event| {
                            if let Ok(mut s) = status.lock() {
                                *s = crate::ui::window::ai_queue::step(&event);
                            }
                        },
                    )
                    .map_err(|e| e.to_string())?;
                let pixels = preview(
                    format::decode(&stack.active().buffer.read_bytes()?)?,
                    PREVIEW_EDGE,
                );
                let original = first
                    .then(|| {
                        format::decode(&stack.original().buffer.read_bytes()?)
                            .map(|image| preview(image, PREVIEW_EDGE))
                    })
                    .transpose()?;
                Ok((stack, next, pixels, original))
            };
            let _ = tx.send_blocking(work());
        });
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("AI worker stopped".into()));
            drop(progress);
            let Some(edit) = weak.upgrade() else { return };
            edit.busy.set(false);
            edit.staged_busy.take();
            if cancel.load(Ordering::Acquire) {
                edit.say("Cancelled");
            } else if !edit.closed.get()
                && edit.request.load(Ordering::Acquire) == request
                && edit.path() == source
                && edit.doc().is_some_and(|d| Rc::ptr_eq(&d, &doc))
            {
                match result {
                    Ok((stack, id, pixels, original)) => {
                        let Some(id) = edit.append_result(&stack, &id, first) else {
                            edit.sync();
                            return;
                        };
                        if let Some(pixels) = original {
                            edit.previews
                                .borrow_mut()
                                .insert("original".into(), texture(pixels).downcast().unwrap());
                        }
                        edit.previews
                            .borrow_mut()
                            .insert(id.clone(), texture(pixels).downcast().unwrap());

                        edit.show_version(Shown::Staged(id));
                    }
                    Err(e) => edit.say(&e),
                }
            }
            edit.sync();
            let next = edit.pending.borrow().clone();
            if let Some(next) = next.filter(|_| !edit.unsaved()) {
                edit.go(next);
            }
        });
        true
    }

    fn append_result(&self, worker: &StagingStack, id: &str, first: bool) -> Option<String> {
        let result = worker.get(id)?;
        let parent = worker.previous_of(id)?;
        let mut staging = self.staging.borrow_mut();
        if first && staging.is_none() {
            *staging = Some(StagingStack::new(
                self.path(),
                worker.original().buffer.clone(),
            ));
        }
        let live = staging.as_mut()?;
        if parent.is_disk_backed && live.get(&parent.id).is_none() {
            live.select_disk(parent.buffer.clone(), parent.provenance.badge());
        }
        Some(live.stage(&parent.id, result.provenance.clone(), result.buffer.clone()))
    }
    pub(super) fn drop_stage(&self, id: &str) -> Shown {
        self.previews.borrow_mut().remove(id);
        let mut staging = self.staging.borrow_mut();
        let Some(stack) = staging.as_mut() else {
            return Shown::Original;
        };
        let parent = stack
            .previous_of(id)
            .filter(|p| !p.is_disk_backed)
            .map(|c| Shown::Staged(c.id.clone()))
            .unwrap_or(Shown::Original);
        stack.discard(id);
        if !stack.has_staged() {
            self.previews.borrow_mut().clear();
            *staging = None;
        }
        parent
    }
}
impl EditSession {
    pub(crate) fn can_compare(&self) -> bool {
        if self.0.busy.get() {
            self.0.say("Wait for the current run to finish first");
            return false;
        }
        true
    }
    pub(crate) fn staged_items(&self) -> Vec<CompareCandidate> {
        let mut items: Vec<_> = self
            .0
            .staging
            .borrow()
            .iter()
            .flat_map(|s| s.candidates())
            .filter(|c| !c.is_disk_backed)
            .cloned()
            .collect();
        if let Some(active) = self.0.active_stage() {
            if let Some(c) = items.iter_mut().find(|c| c.id == active.id) {
                *c = active;
            }
        }
        CompareCandidate::from_staged(&self.path(), &items)
    }
}

#[cfg(test)]
impl EditSession {
    pub fn append_late_take(&self) {
        let edit = &self.0;
        let mut worker = edit.staging.borrow().clone().unwrap();
        let image = image::RgbImage::new(3000, 300);
        let bytes = crate::edit::format::tests::png(&image);
        let pixels = preview(format::decode(&bytes).unwrap(), PREVIEW_EDGE);
        let buffer = StagedBuffer::from_bytes(bytes, "PNG").unwrap();
        let next = worker.stage("original", Provenance::ShapeEdit, buffer.clone());
        // Another take appeared after the worker took its snapshot.
        let other = edit.staging.borrow_mut().as_mut().unwrap().stage(
            "original",
            Provenance::ShapeEdit,
            buffer.clone(),
        );
        let id = edit.append_result(&worker, &next, false).unwrap();
        assert_ne!(id, other);
        assert_eq!(edit.staging.borrow().as_ref().unwrap().staged_count(), 3);
        edit.drop_stage(&other);

        edit.previews
            .borrow_mut()
            .insert(id.clone(), texture(pixels).downcast().unwrap());
        edit.show_version(Shown::Staged(id));
        assert_eq!(self.image_width(), PREVIEW_EDGE as i32);
        edit.set_zoom(true);
    }

    pub fn image_width(&self) -> i32 {
        self.0.doc().unwrap().image.borrow().intrinsic_width()
    }
    pub fn copy_take(&self, path: PathBuf) {
        self.0.write_copy(path);
    }
}
