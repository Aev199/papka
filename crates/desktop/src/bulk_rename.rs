use crate::*;
use filemanager_core::bulk_rename::RenamePreview;

pub(crate) struct BulkRenameDialog {
    sources: Arc<Vec<browser::Entry>>,
    pub(crate) preview: Option<Arc<RenamePreview>>,
    pub(crate) loading: bool,
    pub(crate) error: Option<String>,
}

// Completion belongs to the tab and selection that started the rename.
// Marked::drag_snapshot shares immutable storage with the current listing.
pub(super) struct RenameFocus {
    tab: u64,
    cursor: Option<PathBuf>,
    marked: Arc<Vec<PathBuf>>,
    anchor: Option<PathBuf>,
}

impl RenameFocus {
    pub(super) fn capture(ui: &Explorer) -> Self {
        Self {
            tab: ui.browser.active_tab().id(),
            cursor: ui.selected.clone(),
            marked: ui.marked.drag_snapshot(),
            anchor: ui.anchor.clone(),
        }
    }

    pub(super) fn complete(self, ui: &mut Explorer, destination: Option<PathBuf>) {
        // If the whole group failed, keep the selection for correction.
        let Some(dest) = destination else { return };
        if ui.browser.active_tab().id() != self.tab || ui.search.active
            || ui.selected != self.cursor || *ui.marked != *self.marked || ui.anchor != self.anchor
            || dest.parent() != Some(ui.pane_path(ui.active_side()).as_path())
        {
            return;
        }
        ui.marked.clear();
        ui.anchor = Some(dest.clone());
        ui.selected = Some(dest);
    }
}

impl Explorer {
    pub(crate) fn begin_bulk_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.transfers.edit_busy() {
            self.status = "Дождитесь завершения текущей операции".into();
            cx.notify();
            return;
        }
        let paths = self.selection();
        if paths.is_empty() {
            return;
        }
        if paths.len() > filemanager_core::bulk_rename::MAX_GROUP {
            self.status = messages::bulk_rename_error("Select between 1 and 1000 items");
            cx.notify();
            return;
        }
        let Some(sources) = self.listed_sources(&paths) else {
            self.status = "Список изменился. Обновите папку и выберите элементы заново.".into();
            cx.notify();
            return;
        };
        if sources.iter().any(|entry| entry.origin.is_none()) {
            self.status = archives::READ_ONLY.into();
            cx.notify();
            return;
        }
        self.context_menu = None;
        self.bulk_rename_errors = Arc::default();
        self.renaming = None;
        self.bulk_rename = Some(BulkRenameDialog {
            sources: Arc::new(sources),
            preview: None,
            loading: true,
            error: None,
        });
        self.bulk_template_input.update(cx, |input, cx| {
            input.set_value("{stem} ({n}){ext}", window, cx);
            input.select_all(window, cx);
        });
        window.focus(&self.bulk_template_input.focus_handle(cx), cx);
        self.schedule_bulk_preview(cx);
    }

    pub(crate) fn schedule_bulk_preview(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.bulk_rename.as_mut() else {
            return;
        };
        dialog.preview = None;
        dialog.error = None;
        dialog.loading = true;
        self.bulk_rename_generation = self.bulk_rename_generation.wrapping_add(1);
        let generation = self.bulk_rename_generation;
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            let request = weak
                .update(cx, |this, cx| {
                    if this.bulk_rename_generation != generation {
                        return None;
                    }
                    this.bulk_rename.as_ref().map(|dialog| {
                        (
                            Arc::clone(&dialog.sources),
                            this.bulk_template_input.read(cx).value().to_string(),
                        )
                    })
                })
                .ok()
                .flatten();
            let Some((sources, template)) = request else {
                return;
            };
            let result = cx
                .background_spawn(async move {
                    filemanager_core::bulk_rename::preview_listed(&sources, &template)
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.bulk_rename_generation != generation {
                    return;
                }
                let Some(dialog) = this.bulk_rename.as_mut() else {
                    return;
                };
                dialog.loading = false;
                match result {
                    Ok(preview) => dialog.preview = Some(Arc::new(preview)),
                    Err(error) => dialog.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn apply_bulk_rename(
        &mut self,
        shown: &std::sync::Weak<RenamePreview>,
        template: &str,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        if self.transfers.edit_busy() {
            return;
        }
        let Some(preview) = self.bulk_rename.as_ref().filter(|d| !d.loading).and_then(|d| d.preview.as_ref()) else {
            cx.notify();
            return;
        };
        if !shown.ptr_eq(&Arc::downgrade(preview)) || !preview.can_apply()
            || &*self.bulk_template_input.read(cx).value() != template
        {
            cx.notify();
            return;
        }
        let paths: Vec<_> = preview.entries.iter()
            .flat_map(|row| [row.source.clone(), row.destination.clone()]).collect();
        if self.transfers.deletion_conflicts(&paths) {
            self.status = "Один из путей занят передачей".into();
            cx.notify();
            return;
        }
        let Some(audit) = self.transfers.parallel.clone().or_else(|| self.operation_journal.clone()) else {
            self.status = "Журнал операций недоступен".into();
            cx.notify();
            return;
        };
        let Some(preview) = self.bulk_rename.take().and_then(|dialog| dialog.preview) else {
            return;
        };
        window.focus(&self.focus_handle, cx);
        let mut queue = match Arc::unwrap_or_clone(preview).into_queue() {
            Ok(queue) => queue,
            Err(error) => {
                self.status = error.to_string();
                cx.notify();
                return;
            }
        };
        self.bulk_rename_generation = self.bulk_rename_generation.wrapping_add(1);
        self.transfers.busy = true;
        let standalone = self.transfers.running.is_empty();
        let control = Arc::new(CopyControl::default());
        if standalone {
            self.transfers.copying = true;
            self.transfers.control = Some(Arc::clone(&control));
        }
        let focus = RenameFocus::capture(self);
        let folder = self.browser.active().active().path.clone();
        if standalone { self.start_transfer_progress("Переименование", folder, cx); }
        let task = cx.background_spawn(async move { queue.run_all_audited(&control, &audit) });
        cx.spawn(async move |weak, cx| {
            let results = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.transfers.busy = false;
                if standalone { this.transfers.refresh_running(); }
                this.start_queued(cx);
                for (plan, _) in &results {
                    this.refresh_parent_of(&plan.source, cx);
                }
                let report = filemanager_core::bulk_rename::RenameReport::from_results(results);
                let receipts = report.receipts;
                let total = report.total;
                this.bulk_rename_errors = Arc::new(report.errors);
                let done = receipts.len();
                let last = crate::normalized(receipts.last().and_then(|receipt| receipt.destination.clone()));
                focus.complete(this, last);
                this.status = match this.bulk_rename_errors.first() {
                    Some(error) => format!("Переименовано {done}/{total}. {error}. Завершённые действия можно отменить Ctrl+Z."),
                    None => format!("Переименовано: {done}. Ctrl+Z — отменить группу."),
                };
                if !receipts.is_empty() { this.push_undo(receipts, format!("переименование группы ({done})"), cx); }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }
}
