//! Compare (Phase 8, decision D8): the selection, up to four at a time, and back
//! to browsing with the survivors selected.
use super::*;
use crate::ui::compare_item::{CompareCandidate, CompareSource};

#[derive(PartialEq)]
pub(super) struct BrowseTicket {
    scope: ViewScope,
    folder: u64,
    bucket: u64,
    search: u64,
    roots: Vec<PathBuf>,
    disabled: Vec<PathBuf>,
}

impl SharprWindow {
    pub(super) fn browse_ticket(&self) -> BrowseTicket {
        let imp = self.imp();
        let state = imp.state.borrow();
        BrowseTicket {
            scope: state.scope.clone(),
            folder: state.library.load_token(),
            bucket: imp.bucket_open_generation.get(),
            search: imp.inline_search_generation.get(),
            roots: state.settings.library_roots(),
            disabled: state.disabled_folders.clone(),
        }
    }

    pub(super) fn browse_reply_is_current(&self, ticket: &BrowseTicket) -> bool {
        self.browse_live() && &self.browse_ticket() == ticket
    }

    /// A dialog, an in-window sheet (D58) or a modal window is in front;
    /// every mode and shortcut gate checks this.
    pub(crate) fn has_modal_sheet(&self) -> bool {
        self.sheet_host().is_some_and(|host| host.is_open())
            || gtk4::Window::list_toplevels()
                .into_iter()
                .filter_map(|widget| widget.downcast::<gtk4::Window>().ok())
                .any(|window| {
                    window.is_visible()
                        && window.is_modal()
                        && window.transient_for().as_ref() == Some(self.upcast_ref())
                })
    }

    pub(crate) fn browse_live(&self) -> bool {
        !self.has_modal_sheet()
            && !file_actions_blocked(self.upcast_ref())
            && self
                .imp()
                .content_stack
                .borrow()
                .as_ref()
                .is_some_and(|stack| {
                    matches!(
                        stack.visible_child_name().as_deref(),
                        Some("viewer" | "welcome")
                    )
                })
    }

    pub(crate) fn browse_shortcut_allowed(&self) -> bool {
        if !self.browse_live()
            || text_input_has_focus(self.upcast_ref())
            || self.search_overlay_has_focus()
        {
            return false;
        }
        let mut focus = gtk4::prelude::GtkWindowExt::focus(self);
        while let Some(widget) = focus {
            if widget.is::<gtk4::Popover>() {
                return false;
            }
            focus = widget.parent();
        }
        true
    }

    pub(crate) fn compare_from_edit(&self, paths: Vec<PathBuf>) -> bool {
        let Some(edit) = self.edit_session() else {
            return false;
        };
        if !edit.can_compare()
            || !edit_compare_allowed(
                paths.len(),
                self.has_modal_sheet(),
                is_comparing(self.upcast_ref()),
            )
        {
            return false;
        }
        let include = paths.contains(&edit.path());
        let mut items = CompareCandidate::from_paths(paths);
        if include {
            items.extend(edit.staged_items());
        }
        self.enter_compare_candidates(items, true);
        true
    }

    pub(crate) fn compare_selected(&self) -> bool {
        let selection = crate::ui::state::resolve_targets(&self.imp().state.borrow(), None);
        if self.edit_session().is_some() {
            return self.compare_from_edit(selection);
        }
        if !self.browse_live() || selection.len() < 2 {
            return false;
        }
        self.enter_compare_mode(selection);
        true
    }

    pub(super) fn install_compare_shortcut(&self) {
        let shortcuts = gtk4::ShortcutController::new();
        shortcuts.set_name(Some("sharpr-compare"));
        shortcuts.set_scope(gtk4::ShortcutScope::Managed);
        shortcuts.add_shortcut(gtk4::Shortcut::new(
            Some(gtk4::ShortcutTrigger::parse_string("<Control><Shift>c").unwrap()),
            Some(gtk4::CallbackAction::new(|widget, _| {
                let Some(window) = widget.downcast_ref::<SharprWindow>() else {
                    return glib::Propagation::Proceed;
                };
                if window.browse_shortcut_allowed() && window.compare_selected() {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            })),
        ));
        self.add_controller(shortcuts);
    }

    /// Compares `paths` (at least two) in this order.
    pub fn enter_compare_mode(&self, paths: Vec<PathBuf>) {
        self.show_compare(move |page| page.start(paths));
    }

    pub fn enter_compare_candidates(
        &self,
        candidates: Vec<CompareCandidate>,
        return_to_edit: bool,
    ) {
        if candidates.len() < 2 {
            return;
        }
        self.open_compare(
            return_to_edit && self.edit_session().is_some(),
            move |page| page.start_candidates(candidates),
        );
    }
    /// Switches to Compare, letting `begin` start the page (a comparison,
    /// or the replace review of D49).
    pub(super) fn show_compare(&self, begin: impl FnOnce(&crate::ui::compare_page::ComparePage)) {
        self.open_compare(false, begin);
    }
    fn open_compare(
        &self,
        return_to_edit: bool,
        begin: impl FnOnce(&crate::ui::compare_page::ComparePage),
    ) {
        let target = {
            let state_rc = self.app_state();
            let mut state = state_rc.borrow_mut();
            if state.scope != ViewScope::Compare {
                state.previous_scope = Some(state.scope.clone());
                state.compare_return_target = if return_to_edit {
                    CompareReturnTarget::Edit
                } else if state.scope == ViewScope::Table {
                    CompareReturnTarget::Table
                } else {
                    CompareReturnTarget::Viewer
                };
            }
            state.scope = ViewScope::Compare;
            state.compare_return_target
        };
        let page = self.imp().compare_page.borrow().clone();
        if let Some(page) = page {
            begin(&page);
            // Done and Undo name the real way back (D58).
            let (done, undo) = if page.reviewing() {
                (
                    "Finish the review; images not reached are skipped, and nothing is replaced until you confirm (Esc)",
                    "Back to the previous image, forgetting its choice (Ctrl+Z)",
                )
            } else if self.imp().compare_done.borrow().is_some() {
                (
                    "Back to Find Copies with the remaining images (Esc)",
                    "Bring back the last dismissed image (Ctrl+Z)",
                )
            } else if target == CompareReturnTarget::Edit {
                ("Back to Edit (Esc)", "Undo the last choice (Ctrl+Z)")
            } else if target == CompareReturnTarget::Table {
                (
                    "Back to Table, survivors selected (Esc)",
                    "Bring back the last dismissed image (Ctrl+Z)",
                )
            } else {
                (
                    "Back to Browse, survivors selected (Esc)",
                    "Bring back the last dismissed image (Ctrl+Z)",
                )
            };
            page.set_exit_hints(done, undo);
            page.set_winner_actions_enabled(
                !page.reviewing()
                    && self.imp().compare_done.borrow().is_none()
                    && target != CompareReturnTarget::Table,
            );
            self.set_mode_header(Some(&page.header()));
        }
        // The side panels make way, which also keeps the filmstrip's file
        // actions out of reach.
        if target != CompareReturnTarget::Table && self.imp().review_panels.get().is_none() {
            self.imp().review_panels.set(Some(self.hide_side_panels()));
        }
        if let Some(stack) = self.imp().content_stack.borrow().as_ref() {
            stack.set_transition_type(match target {
                CompareReturnTarget::Viewer => gtk4::StackTransitionType::SlideLeft,
                CompareReturnTarget::Edit | CompareReturnTarget::Table => {
                    gtk4::StackTransitionType::None
                }
            });
            stack.set_visible_child_name("compare");
        }
        // Only now visible, the page can take the focus from the filmstrip.
        if let Some(page) = self.imp().compare_page.borrow().as_ref() {
            page.view().grab_focus();
        }
    }

    /// Compares `paths` for someone else, such as Find Copies: `done` gets
    /// the survivors, and the browsing selection is left alone.
    pub fn compare_then(&self, paths: Vec<PathBuf>, done: impl FnOnce(Vec<PathBuf>) + 'static) {
        *self.imp().compare_done.borrow_mut() = Some(Box::new(done));
        self.enter_compare_mode(paths);
    }

    /// Back to browsing, with `survivors` selected and the first one shown,
    /// or handed to whoever opened Compare (`compare_then`).
    pub fn exit_compare_mode(&self, survivors: Vec<PathBuf>) {
        let target = {
            let mut state = self.imp().state.borrow_mut();
            let target = std::mem::take(&mut state.compare_return_target);
            if state.scope == ViewScope::Compare {
                state.scope = state.previous_scope.take().unwrap_or_default();
            }
            target
        };
        if target == CompareReturnTarget::Edit {
            if let Some(stack) = self.imp().content_stack.borrow().as_ref() {
                stack.set_visible_child_name("viewer");
            }
            if let Some(saved) = self.imp().review_panels.take() {
                self.restore_side_panels(saved);
                if let Some(outer) = self.imp().presentation_outer_split.borrow().as_ref() {
                    outer.suspend();
                }
            }
            if let Some(edit) = self.edit_session() {
                edit.resume_after_compare(self);
            }
            return;
        }
        let done = self.imp().compare_done.take();
        if target == CompareReturnTarget::Table {
            if done.is_some() {
                self.back_to_table_page();
            } else {
                self.return_from_table_compare(survivors.clone());
            }
            if let Some(done) = done {
                done(survivors);
            }
            return;
        }
        self.set_mode_header(None);
        if done.is_none() {
            let mut state = self.imp().state.borrow_mut();
            let AppState {
                ref library,
                ref mut selection,
                ..
            } = *state;
            selection.set_explicit_paths(library, survivors.iter().cloned());
        }
        if let Some(stack) = self.imp().content_stack.borrow().as_ref() {
            stack.set_transition_type(gtk4::StackTransitionType::SlideRight);
            stack.set_visible_child_name("viewer");
        }
        if let Some(panels) = self.imp().review_panels.take() {
            self.restore_side_panels(panels);
        }
        if let Some(done) = done {
            done(survivors);
            return;
        }
        let first = survivors
            .first()
            .and_then(|path| self.imp().state.borrow().library.index_of_path(path));
        if let Some(filmstrip) = self.imp().filmstrip.borrow().as_ref() {
            if let Some(index) = first {
                filmstrip.navigate_to(index);
            }
            filmstrip.refresh_multi_selection_visuals();
            filmstrip.take_focus();
        }
    }

    pub(super) fn run_compare_winner_action(
        &self,
        winner: CompareCandidate,
        action: crate::ui::compare_page::WinnerAction,
    ) {
        use crate::ui::compare_page::WinnerAction;
        let path = winner.source.origin_path().to_owned();
        if let CompareSource::Staged { candidate, .. } = winner.source {
            match action {
                WinnerAction::SaveToFolder => self.route_staged_to_folder_prompt(
                    path,
                    (*candidate).clone(),
                    "Save Winner to Folder",
                ),
                WinnerAction::UseAsOriginal(expected) => {
                    if candidate.is_disk_backed && candidate.recipe.is_identity() {
                        return;
                    }
                    let Some(hash) = self
                        .edit_session()
                        .and_then(|edit| edit.compare_expected_hash(&path))
                        .or(expected)
                    else {
                        self.add_receipt(crate::ui::receipt::Receipt::new(
                            "Cannot verify the original. Reopen it in Edit before saving.",
                        ));
                        return;
                    };
                    let id = candidate.id.clone();
                    let winner_hash = candidate.buffer.hash.clone();
                    self.write_picture(
                        path.clone(),
                        move |vault, path| {
                            vault.save_staged_bytes(
                                path,
                                &hash,
                                &candidate.buffer.read_bytes()?,
                                Some(&candidate.recipe),
                                &candidate.provenance.badge(),
                            )
                        },
                        move |window, result| match result {
                            Ok(saved) => {
                                window.saved_receipt("Winner saved. Original kept", &path, &saved);
                                if let Some(edit) = window.edit_session() {
                                    edit.winner_saved(&path, &id, &winner_hash)
                                }
                            }
                            Err(err) => {
                                window.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                                    "Save failed: {err}"
                                )));
                            }
                        },
                    );
                }
                _ => {}
            }
            return;
        }
        match action {
            WinnerAction::SaveToFolder | WinnerAction::UseAsOriginal(_) => {}
            WinnerAction::CopyFiles => {
                let _ = self.copy_files_direct(vec![path], false);
            }
            WinnerAction::CopyToFolder | WinnerAction::MoveToFolder => {
                let moving = matches!(action, WinnerAction::MoveToFolder);
                if let Some(edit) = self.edit_session() {
                    edit.transfer_winner(path, moving);
                } else {
                    self.prompt_transfer_to_folder(vec![path], moving);
                }
            }
            WinnerAction::AddToBench => {
                if let Some(strip) = self.imp().filmstrip.borrow().as_ref() {
                    strip.request_add_paths_to_bench(vec![path]);
                }
            }
            WinnerAction::Reveal => crate::ui::filmstrip::reveal_in_file_manager(&path),
        }
    }
}

/// Whether Compare is open.
pub(super) fn is_comparing(widget: &gtk4::Widget) -> bool {
    widget
        .downcast_ref::<SharprWindow>()
        .is_some_and(|win| win.app_state().borrow().scope == ViewScope::Compare)
}

/// Compare never changes files and Edit works on one picture, so the
/// shortcuts and menus that change files are off during either.
pub(crate) fn file_actions_blocked(widget: &gtk4::Widget) -> bool {
    is_comparing(widget)
        || widget.downcast_ref::<SharprWindow>().is_some_and(|win| {
            win.imp()
                .state
                .try_borrow()
                .map_or(true, |state| state.bucket_migration_pending)
                || win.table_active()
                || win.imp().edit_session.borrow().is_some()
                || win.imp().review_session.borrow().is_some()
        })
}

pub(crate) fn edit_compare_allowed(count: usize, modal: bool, comparing: bool) -> bool {
    count >= 2 && !modal && !comparing
}
