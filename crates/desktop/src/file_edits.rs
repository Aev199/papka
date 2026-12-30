//! Create folder/file, inline rename, undo stack, and Recycle Bin deletion workflows.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use filemanager_core::browser;
use filemanager_core::operations::{Action, CopyControl, OperationQueue, Plan, Receipt};
use gpui::{AppContext, Context, Focusable, Window};

use crate::{
    DeleteIssue, DeleteRequest, Explorer, InlineRename, PendingDelete, UNDO_LIMIT, Undo,
    archives, messages, motion, normalized,
};

impl Explorer {
    pub(crate) fn report_creation_problem(&mut self, message: String, cx: &mut Context<Self>) {
        if self.creating_folder {
            self.creation_error = Some(messages::localize(&message));
            self.interface_focus_pending = true;
        } else {
            // A submitted request can be hidden while the filesystem responds.
            self.status = messages::localize(&message);
        }
        cx.notify();
    }

    pub(crate) fn create_folder(&mut self, cx: &mut Context<Self>) {
        if !self.creating_folder || self.creation_pending { return; }
        if self.transfers.edit_busy() {
            self.report_creation_problem("Дождитесь завершения текущей операции".into(),cx);
            return;
        }
        let file = self.creating_file;
        let what = if file { "файл" } else { "папку" };
        let name = self.folder_input.read(cx).value().to_string();
        if let Err(error) = filemanager_core::operations::validate_leaf_name(name.trim()) {
            self.report_creation_problem(if name.trim().is_empty() { "Введите имя".into() } else { error.to_string() },cx);
            return;
        }
        let parent = self.creation_parent.clone().unwrap_or_else(|| self.pane_path(self.active_side()));
        let destination = parent.join(name.trim());
        if self.transfers.deletion_conflicts(std::slice::from_ref(&destination)) {
            self.report_creation_problem("Этот путь занят передачей. Выберите другое имя или папку".into(), cx);
            return;
        }
        let template = self.creation_template.clone();
        let origin = (self.browser.active_tab().id(), self.selected.clone(), self.marked.drag_snapshot());
        let action = if file { Action::CreateFile } else { Action::CreateFolder };
        self.transfers.busy = true;
        let Some(audit) = self.transfers.parallel.clone().or_else(|| self.operation_journal.clone()) else {
            self.transfers.busy = false;
            self.start_queued(cx);
            self.report_creation_problem("Операция отклонена: журнал SQLite недоступен".into(),cx);
            return;
        };
        self.creation_error = None;
        self.creation_pending = true;
        cx.notify();
        let task = cx.background_spawn(async move {
            let plan = if let Some(template) = template {
                Plan::prepare_new_document(&parent, &destination, template.bytes()?)?
            } else { Plan::prepare(action, &parent, Some(&destination))? };
            let mut queue = OperationQueue::default();
            queue.submit(plan);
            queue.run_all_audited(&CopyControl::default(), &audit).remove(0).1
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.transfers.busy = false;
                this.creation_pending = false;
                this.start_queued(cx);
                match result {
                    Ok(receipt) => {
                        if this.creating_folder { this.interface_focus_pending = true; }
                        this.creating_folder = false;
                        this.creation_parent = None;
                        this.creation_template = None;
                        if let Some(ref dest) = receipt.destination {
                            this.refresh_parent_of(dest, cx);
                        }
                        this.status = if file { "Файл создан" } else { "Папка создана" }.into();
                        this.motion.flash(receipt.destination.clone());
                        if let Some(dest) = receipt.destination.clone() {
                            let label = format!("создание {} «{}»", if file { "файла" } else { "папки" }, browser::display_name(&dest));
                            this.push_undo(vec![receipt.clone()], label, cx);
                        }
                        let selected = normalized(receipt.destination);
                        if this.browser.active_tab().id() == origin.0 && !this.search.active
                            && this.selected == origin.1 && *origin.2 == *this.marked
                            && selected.as_ref().and_then(|p| p.parent()) == Some(this.pane_path(this.active_side()).as_path()) {
                            this.selected = selected;
                            this.marked.clear();
                            this.anchor = this.selected.clone();
                        }
                    }
                    Err(error) => this.report_creation_problem(if error.kind() == std::io::ErrorKind::AlreadyExists {
                        "Файл или папка с таким именем уже существует. Выберите другое имя.".into()
                    } else { format!("Не удалось создать {what}: {error}") },cx),
                }
                cx.notify();
            });
        }).detach();
    }

    pub(crate) fn rename_pending(&self) -> bool {
        self.renaming.as_ref().is_some_and(|edit| edit.submitted)
    }

    // PressEnter is delivered after the current UI update. A different
    // selection must never inherit an editor or its queued confirmation.
    pub(crate) fn dismiss_stale_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = &self.renaming else { return };
        if self.browser.active_tab().id() == edit.tab && !self.search.active
            && self.selected.as_ref() == Some(&edit.source.path)
            && (self.marked.is_empty() || (self.marked.len() == 1 && self.marked.contains(&edit.source.path))) { return; }
        self.renaming = None;
        if self.rename_input.focus_handle(cx).is_focused(window) {
            window.focus(&self.focus_handle,cx);
        }
    }

    pub(crate) fn listed_sources(&self, paths: &[PathBuf]) -> Option<Vec<browser::Entry>> {
        // Keep display order for {n}. Scan each cached listing at most once;
        // never read the filesystem or keep a whole large listing alive here.
        let mut wanted: HashMap<_,_> = paths.iter().enumerate().map(|(i,p)|(p,i)).collect();
        let mut entries = vec![None; paths.len()];
        let folders: HashSet<_> = paths.iter().filter_map(|path| path.parent()).collect();
        for folder in folders {
            let Some(listing) = self.dirs.cache.get(folder) else { continue };
            for entry in &listing.entries {
                if let Some(i) = wanted.remove(&entry.path) {
                    entries[i] = Some(entry.clone());
                    if wanted.is_empty() { break; }
                }
            }
        }
        entries.into_iter().collect()
    }

    pub(crate) fn begin_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.transfers.edit_busy() {
            self.status = "Дождитесь завершения текущей операции".into();
            cx.notify();
            return;
        }
        if self.selection().len() > 1 { self.begin_bulk_rename(window, cx); return; }
        self.context_menu = None;
        let Some(path) = &self.selected else {
            self.status = "Сначала выберите файл или папку".into();
            cx.notify();
            return;
        };
        let current = browser::display_name(path);
        // As Explorer: a file's name is selected without its extension.
        let Some(source) = self.dirs.cache.get(path.parent().unwrap_or(path))
            .and_then(|listing| listing.entries.iter().find(|e| &e.path == path)).cloned() else {
            self.status = "Элемент не найден в списке. Обновите папку.".into();
            cx.notify();
            return;
        };
        if source.origin.is_none() {
            self.status = archives::READ_ONLY.into();
            cx.notify();
            return;
        }
        let stem = current.rfind('.').filter(|dot| !source.is_directory && *dot > 0);
        self.rename_input.update(cx, |input, cx| {
            input.set_value(current.clone(), window, cx);
            match stem {
                Some(dot) => input.set_selected_range(0..dot, cx),
                None => input.select_all(window, cx),
            }
        });
        self.renaming = Some(InlineRename { tab:self.browser.active_tab().id(), source, submitted:false, issue:None });
        let focus = self.rename_input.focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(crate) fn show_rename_issue(&mut self, message: &str) {
        self.status = messages::localize(message);
        if let Some(edit) = &mut self.renaming { edit.issue = Some(self.status.clone()); }
    }

    pub(crate) fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_stale_rename(window,cx);
        let Some(edit) = &self.renaming else { cx.notify(); return };
        if edit.submitted { return; }
        if self.transfers.edit_busy() {
            self.status = "Дождитесь завершения текущей операции".into();
            cx.notify();
            return;
        }
        let listed = edit.source.clone();
        let source = listed.path.clone();
        let origin = edit.tab;
        let name = self.rename_input.read(cx).value().to_string();
        // Accept the original spelling without creating a job or consuming
        // an undo slot. Case-only renames must still reach Windows.
        if source.file_name().and_then(|part| part.to_str()) == Some(name.as_str()) {
            self.renaming = None;
            self.status.clear();
            window.focus(&self.focus_handle,cx);
            cx.notify();
            return;
        }
        let name = name.trim();
        if let Err(error) = filemanager_core::operations::validate_leaf_name(name) {
            self.show_rename_issue(&error.to_string());
            cx.notify();
            return;
        }
        let dest = source.with_file_name(name);
        if self.transfers.deletion_conflicts(&[source.clone(), dest.clone()]) {
            self.show_rename_issue("Исходный или новый путь занят передачей");
            cx.notify();
            return;
        }
        let Some(audit) = self.transfers.parallel.clone().or_else(|| self.operation_journal.clone()) else {
            self.show_rename_issue("Операция отклонена: журнал SQLite недоступен");
            cx.notify();
            return;
        };
        self.transfers.busy = true;
        self.status = "Переименование…".into();
        if let Some(edit) = &mut self.renaming { edit.submitted = true; edit.issue = None; }
        cx.notify();
        let task = cx.background_spawn(async move {
            // Includes metadata and canonicalization; the source may be on SMB.
            let Some(plan) = Plan::prepare_listed_rename(&listed, &dest)? else { return Ok(None) };
            let mut queue = OperationQueue::default();
            queue.submit(plan);
            queue.run_all_audited(&CopyControl::default(), &audit).remove(0).1.map(Some)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.transfers.busy = false;
                this.start_queued(cx);
                let pending = this.rename_pending();
                if pending {
                    if result.is_ok() {
                        this.renaming = None;
                        this.interface_focus_pending = true;
                    } else if let Some(edit) = &mut this.renaming {
                        edit.submitted = false;
                    }
                }
                match result {
                    Ok(None) => {
                        this.refresh_parent_of(&source,cx);
                        if pending && this.browser.active_tab().id()==origin && !this.search.active
                            && this.selected.as_ref()==Some(&source) && this.marked.len()<=1 {
                            this.selected=None;
                            this.marked.clear();
                            this.anchor=None;
                        }
                        this.status = "Элемент изменился. Переименование отменено, выберите его заново.".into();
                    }
                    Ok(Some(receipt)) => {
                        // A rename has one parent, hence a single refresh. A
                        // watcher echo must not repeat the relocation.
                        this.refresh_parent_of(&receipt.source, cx);
                        if let Some(dest) = normalized(receipt.destination.clone()) {
                            this.motion.renamed = Some((source.clone(), dest.clone()));
                            if this.browser.active_tab().id() == origin && !this.search.active
                                && this.selected.as_ref() == Some(&source) && this.marked.len() <= 1
                                && source.parent() == Some(this.pane_path(this.active_side()).as_path()) {
                                this.selected = Some(dest.clone());
                                this.anchor = Some(dest);
                                this.marked.clear();
                            }
                        }
                        this.motion.flash(receipt.destination.clone());
                        let label = format!("переименование «{}»", browser::display_name(&receipt.source));
                        this.status = "Переименовано. Ctrl+Z — отменить.".into();
                        this.push_undo(vec![receipt], label, cx);
                    }
                    Err(error) => {
                        if pending {
                            // The name is already in the editor. Lead with
                            // the reason, not a clipped copy of the path.
                            this.show_rename_issue(&error.to_string());
                        } else {
                            this.status = messages::localize(&format!("Переименование «{}» отклонено: {error}",browser::display_name(&source)));
                        }
                        this.motion.flash_as(motion::Flash::Failed, [source]);
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    pub(crate) fn push_undo(&mut self, receipts: Vec<Receipt>, label: String, cx: &mut Context<Self>) {
        self.follow_labels(&receipts, false, cx);
        let total = receipts.len();
        let manual_recycle = receipts.iter().any(|r| r.action == Action::Recycle && !r.can_undo());
        let receipts: Vec<_> = receipts.into_iter().filter(Receipt::can_undo).collect();
        let unavailable = receipts.len() < total;
        if unavailable {
            self.status = self.status.replace(". Ctrl+Z — отменить.", ".").replace(". Ctrl+Z — восстановить.", ".");
            if receipts.is_empty() {
                self.status.push_str(" Безопасная отмена недоступна.");
            } else {
                self.status.push_str(&format!(" Ctrl+Z: можно отменить {} из {total}.",receipts.len()));
            }
            if manual_recycle { self.status.push_str(" Проверьте Корзину Windows вручную."); }
        }
        // Do not silently skip an operation without a safe Undo receipt.
        self.record_undo(Undo { receipts, label, unavailable });
    }

    pub(crate) fn record_undo(&mut self, undo: Undo) {
        self.undo_stack.push(undo);
        if self.undo_stack.len() > UNDO_LIMIT {
            self.undo_stack.remove(0);
        }
    }

    /// Ctrl+Z: reverses the newest action. Moves go back through the
    /// audited queue (refused if anything changed since), copies and new
    /// folders go to the Recycle Bin, deletions come back from it.
    pub(crate) fn undo_last(&mut self, cx: &mut Context<Self>) {
        if self.transfers.copying || self.transfers.busy {
            self.status = "Дождитесь завершения текущей операции".into();
            cx.notify();
            return;
        }
        let Some(undo) = self.undo_stack.pop() else {
            self.status = "Нечего отменять".into();
            cx.notify();
            return;
        };
        if undo.receipts.is_empty() && undo.unavailable {
            self.status = format!("Безопасная отмена недоступна: {}. Проверьте результат вручную.", undo.label);
            self.undo_stack.push(undo);
            cx.notify();
            return;
        }
        let Some(audit) = self.operation_journal.as_ref().cloned() else {
            self.undo_stack.push(undo);
            self.status = "Отмена отклонена: журнал операций недоступен".into();
            cx.notify();
            return;
        };
        self.transfers.busy = true;
        self.status = format!("Отмена: {}…", undo.label);
        let label = undo.label.clone();
        let task = cx.background_spawn(async move {
            let mut touched: Vec<PathBuf> = Vec::new();
            let mut errors: Vec<String> = Vec::new();
            let mut warnings: Vec<String> = Vec::new();
            let queue = OperationQueue::default();
            let mut remaining = Vec::new();
            let mut undone = Vec::new();
            let mut blocked_folders = Vec::<PathBuf>::new();
            for receipt in undo.receipts.iter().rev() {
                // A new object may have taken the original directory name.
                // Never restore children into an unrelated tree on partial undo.
                if blocked_folders.iter().any(|dir| receipt.source.starts_with(dir)) {
                    remaining.push(receipt.clone());
                    continue;
                }
                match queue.undo_completed_audited(receipt, &audit) {
                    Ok(outcome) => {
                        undone.push(receipt.clone());
                        touched.push(receipt.source.clone());
                        touched.extend(receipt.destination.clone());
                        touched.extend(outcome.restored_path);
                        warnings.extend(outcome.warning);
                    }
                    Err(error) => {
                        if receipt.merged_directory() { blocked_folders.push(receipt.source.clone()); }
                        let affected = receipt.destination.as_ref().filter(|_| !receipt.merged_directory())
                            .unwrap_or(&receipt.source);
                        errors.push(format!("{}: {}", filemanager_core::path_utils::normalize_extended_path(affected).display(),
                            messages::localize(&error.to_string())));
                        remaining.push(receipt.clone());
                    }
                }
            }
            // Original order, so another Ctrl+Z retries only failed items,
            // in reverse execution order. Successful items are never replayed.
            remaining.reverse();
            (touched, errors, remaining, warnings, undo.unavailable, undone)
        });
        cx.spawn(async move |weak, cx| {
            let (touched, errors, remaining, warnings, unavailable, undone) = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.transfers.busy = false;
                this.start_queued(cx);
                this.follow_labels(&undone, true, cx);
                let removed = |path: &std::path::Path| undone.iter().any(|receipt| {
                    !receipt.merged_directory() && matches!(receipt.action, Action::Copy | Action::Move | Action::Rename | Action::CreateFile | Action::CreateFolder)
                        && receipt.destination.as_ref().is_some_and(|destination|
                            filemanager_core::path_utils::same_path(path, destination)
                            || filemanager_core::path_utils::is_inside(path, destination))
                });
                if this.selected.as_deref().is_some_and(&removed) { this.selected = None; this.selected_history_event = None; }
                if this.anchor.as_deref().is_some_and(&removed) { this.anchor = None; }
                this.marked.retain(|path| !removed(path));
                // What came back (a move or rename undone, a deletion
                // restored) lights up where it is again.
                this.motion.flash(undone.iter()
                    .filter(|receipt| matches!(receipt.action, Action::Move | Action::Rename | Action::Recycle | Action::Delete))
                    .map(|receipt| receipt.source.clone()));
                for path in &touched {
                    this.refresh_parent_of(path, cx);
                }
                if !remaining.is_empty() || unavailable {
                    this.undo_stack.push(Undo { receipts: remaining, label: label.clone(), unavailable });
                }
                this.status = match errors.first() {
                    None if unavailable => format!("Отменено частично: {label}"),
                    None => format!("Отменено: {label}"),
                    Some(error) => format!("Отмена выполнена не полностью ({label}): {error}"),
                };
                if let Some(warning) = warnings.first() {
                    this.status.push_str(&format!(". {warning}"));
                }
                if unavailable {
                    this.status.push_str(". Для части файлов безопасная отмена недоступна — проверьте их вручную.");
                }
                cx.notify();
            });
        }).detach();
    }

    pub(crate) fn recycle(&mut self, cx: &mut Context<Self>) {
        // Request and approval are separate commands. Repeated Delete,
        // including keyboard auto-repeat, must never approve its own prompt.
        if self.confirm_recycle.is_some() { return; }
        if self.transfers.busy {
            self.status = "Дождитесь завершения текущей операции".into();
            cx.notify();
            return;
        }
        let paths = self.selection();
        if paths.is_empty() {
            self.status = "Выберите файл".into();
            cx.notify();
            return;
        }

        if self.transfers.deletion_conflicts(&paths) {
            self.confirm_recycle = None;
            self.status = "Удаление невозможно: эти файлы или папки используются текущей или ожидающей передачей".into();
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
        let tab = self.browser.active_tab().id();
        let request = Arc::new(());
        let identity = Arc::downgrade(&request);
        self.confirm_recycle = Some(DeleteRequest::Checking { count:sources.len(), request });
        let worker = identity.clone();
        let task = cx.background_spawn(async move { PendingDelete::prepare(tab,sources,worker) });
        cx.spawn(async move |weak,cx| {
            let Some(result) = task.await else { return };
            let _ = weak.update(cx, |this,cx| {
                if !matches!(this.confirm_recycle.as_ref(),
                    Some(DeleteRequest::Checking{request,..}) if identity.ptr_eq(&Arc::downgrade(request)))
                {
                    return;
                }
                this.confirm_recycle = None;
                if this.search.active || this.browser.active_tab().id()!=tab || this.selection()!=paths {
                    this.status = "Выделение изменилось. Удаление отменено.".into();
                } else if this.transfers.busy || this.transfers.deletion_conflicts(&paths) {
                    this.status = "Удаление отменено. Дождитесь завершения передачи.".into();
                } else {
                    match result {
                        Ok(pending) => {
                            this.status = if pending.permanent != 0 {
                                "Подтвердите безвозвратное удаление"
                            } else {
                                "Подтвердите удаление в Корзину"
                            }.into();
                            this.confirm_recycle = Some(DeleteRequest::Confirm(pending));
                        }
                        Err(DeleteIssue::Changed(entry)) => {
                            this.selected = None;
                            this.marked.clear();
                            this.anchor = None;
                            this.refresh_parent_of(&entry.path,cx);
                            this.status = format!("Элемент «{}» изменился. Удаление отменено, выберите заново.",entry.name);
                        }
                        Err(DeleteIssue::Unavailable(message)) => this.status = message,
                    }
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    pub(crate) fn approve_delete(&mut self, cx: &mut Context<Self>) {
        let Some(DeleteRequest::Confirm(pending)) = self.confirm_recycle.take() else { return };
        if self.search.active || pending.tab != self.browser.active_tab().id()
            || !pending.plans.iter().map(|(path,_)|path).eq(self.selection().iter()) {
            self.status = "Выделение изменилось. Удаление отменено.".into();
            cx.notify();
            return;
        }
        // Keep the original preflight and file stamps, never build a new
        // plan for whatever happens to be under the cursor now.
        self.run_recycle(pending.plans,cx);
    }

    /// Deletes what `plans` name, already confirmed: to the Recycle Bin
    /// where there is one, through the journal, undone with Ctrl+Z.
    pub(crate) fn run_recycle(&mut self, plans: Vec<(PathBuf, Plan)>, cx: &mut Context<Self>) {
        if self.transfers.busy {
            self.status = "Дождитесь завершения текущей операции".into();
            cx.notify();
            return;
        }
        let paths: Vec<_> = plans.iter().map(|(_, plan)| plan.source.clone()).collect();
        if self.transfers.deletion_conflicts(&paths) {
            self.status = "Удаление невозможно: эти файлы или папки используются текущей или ожидающей передачей".into();
            cx.notify();
            return;
        }
        let audit = match self.parallel_transfer_audit() {
            Ok(audit) => audit,
            Err(error) => {
                self.status = format!("Удаление невозможно: {error}");
                cx.notify();
                return;
            }
        };
        self.transfers.busy = true;
        self.status = "Удаление…".into();
        let task = cx.background_spawn(async move {
            let mut queue = OperationQueue::default();
            for (_, plan) in plans {
                queue.submit(plan);
            }
            queue.run_all_audited(&CopyControl::default(), &audit)
        });
        cx.spawn(async move |weak, cx| {
            let results = task.await;
            let _ = weak.update(cx, |this, cx| {
                // Release an otherwise idle session so Undo and other windows
                // can acquire the OS gate after this deletion completes.
                if this.transfers.running.is_empty() { this.transfers.parallel = None; }
                this.transfers.busy = false;
                this.start_queued(cx);
                this.report_deletion(&results,cx);
                // A deleted inbox entry leaves the card at once.
                this.project_card_registry_changed(cx);
                cx.notify();
            });
        }).detach();
    }

    pub(crate) fn report_deletion(&mut self, results: &[(Plan, std::io::Result<Receipt>)], cx: &mut Context<Self>) {
        let mut done = 0;
        let mut deleted = 0;
        let mut first_error = None;
        let mut completed = Vec::new();
        for (plan, result) in results {
            match result {
                Ok(receipt) => {
                    if receipt.action == Action::Delete { deleted += 1; } else { done += 1; }
                    // Even permanent deletion is a completed operation. It
                    // must block Ctrl+Z from crossing into an earlier job.
                    completed.push(receipt.clone());
                    self.refresh_parent_of(&receipt.source, cx);
                }
                Err(error) => {
                    first_error.get_or_insert(format!("{}: {error}", plan.source.display()));
                }
            }
        }
        self.status = match (first_error, deleted) {
            (None, 0) if done == 1 => "Перемещено в Корзину. Ctrl+Z — восстановить.".into(),
            (None, 0) => format!("Перемещено в Корзину: {done}"),
            (None, _) if done == 0 => format!("Удалено безвозвратно: {deleted}"),
            (None, _) => format!("В Корзину: {done}, удалено безвозвратно: {deleted}"),
            (Some(error), 0) => format!("В Корзину: {done}, ошибка: {error}"),
            (Some(error), _) => format!("В Корзину: {done}, удалено безвозвратно: {deleted}, ошибка: {error}"),
        };
        if !completed.is_empty() {
            let label = if completed.len() == 1 {
                format!("удаление «{}»", browser::display_name(&completed[0].source))
            } else {
                format!("удаление ({})", completed.len())
            };
            self.push_undo(completed, label, cx);
        }
    }

}
