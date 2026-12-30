//! Transfer planning, conflict resolution, parallel execution, progress polling, pause/cancel, and retry.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use filemanager_core::browser;
use filemanager_core::operations::{Action, DropZone, Receipt, TransferPhase};
use gpui::{AppContext, Context};

use crate::motion;
use crate::transfers::{self, Transfer};
use crate::{ConflictChoice, Explorer, messages};

impl Explorer {
    /// Validated transfer list for external paths (clipboard, drops).
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn zone_of(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) -> Option<DropZone> {
        DropZone::from_paths(paths).map_err(|(path,error)| {
            self.status = format!("Нельзя перенести «{}»: {error}", browser::display_name(&path));
            cx.notify();
        }).ok()
    }

    pub(crate) fn stage(&mut self, cx: &mut Context<Self>) {
        let paths = self.selection();
        self.stage_paths(&paths, cx);
    }

    /// Drop Zone → focused pane, copying.
    pub(crate) fn paste(&mut self, cx: &mut Context<Self>) {
        self.transfer_staged(true, cx);
    }

    /// Drop Zone → focused pane, moving within one volume.
    pub(crate) fn move_staged(&mut self, cx: &mut Context<Self>) {
        self.transfer_staged(false, cx);
    }

    pub(crate) fn transfer_staged(&mut self, copy: bool, cx: &mut Context<Self>) {
        if self.stage_preparing.is_some() {
            self.status = "Дождитесь добавления файлов или отмените его через Esc".into();
            cx.notify();
            return;
        }
        if self.zone.items().is_empty() {
            self.status = "Нет файлов для переноса".into();
            cx.notify();
            return;
        }
        let zone = std::mem::take(&mut self.zone);
        let target = self.browser.active().active().path.clone();
        self.request_transfer(Transfer { cut: None, zone, target, copy, keep_both: false, new_only: false, reviewed: Vec::new(), restore_failed: true, import:None }, cx);
    }

    /// Checks a transfer before running it: copying into the items' own
    /// folder makes numbered copies (as Explorer does); occupied names
    /// elsewhere require explicit confirmation before replacement.
    pub(crate) fn request_transfer(&mut self,transfer:Transfer,cx:&mut Context<Self>) {
        self.prepare_transfer(transfer,false,cx);
    }

    pub(crate) fn prepare_transfer(&mut self,mut transfer:Transfer,from_queue:bool,cx:&mut Context<Self>) {
        if self.refuse_in_archive(&transfer.target.clone(), cx) {
            self.return_to_staging(&transfer);
            return;
        }
        let items = transfer.zone.items().to_vec();
        let target_plain = filemanager_core::path_utils::normalize_extended_path(&transfer.target);
        if items.iter().any(|path| target_plain.starts_with(filemanager_core::path_utils::normalize_extended_path(path))) {
            self.status = "Нельзя переместить или скопировать папку внутрь самой себя".into();
            self.return_to_staging(&transfer);
            cx.notify();
            return;
        }
        // A folder and something inside it: the folder brings it along.
        // A move into the folder the item is in: nothing to do for it.
        let staged = transfer.restore_failed.then(|| transfer.zone.clone());
        let pruned = transfer.zone.prune_for(&transfer.target, !transfer.copy);
        let skipped = crate::transfers::pruned_note(&pruned);
        if transfer.zone.items().is_empty() {
            self.status = if pruned.nested.is_empty() { "Объекты уже находятся в этой папке".into() } else { skipped };
            if let Some(staged) = staged { self.zone.restore(staged); }
            cx.notify();
            return;
        }
        // Left-out items of the Drop Zone stay staged; the note is repeated
        // when the transfer ends (its progress replaces the status).
        if let Some(staged) = staged.filter(|_| !pruned.in_place.is_empty()) { self.zone.restore(staged.subset(&pruned.in_place)); }
        let items = transfer.zone.items().to_vec();
        // Staged paths are canonical (\\?\C:\…), the pane's are not.
        if items.iter().all(|path| path.parent().is_some_and(|parent| filemanager_core::path_utils::same_path(parent, &transfer.target))) {
            if !transfer.copy {
                self.status = "Объекты уже находятся в этой папке".into();
                self.return_to_staging(&transfer);
                cx.notify();
                return;
            }
            transfer.keep_both = true;
        }
        if !from_queue && self.transfers.must_wait(&transfer) {
            self.transfers.queue.push_back(transfer);
            self.status=format!("В очереди: {} · ожидание диска, сети или освобождения путей",self.transfers.queue.len());
            cx.notify();return;
        }
        self.transfers.skipped_note=(!skipped.is_empty()).then(||skipped.clone());
        if !skipped.is_empty(){self.status=skipped;}
        // An explicit sync has already been confirmed in the comparison view.
        if transfer.keep_both || !transfer.reviewed.is_empty() {
            self.execute_transfer(transfer,cx);
            return;
        }
        // Even one local collision may need to open two handles for identity checks.
        let zone = transfer.zone.clone();
        let target = transfer.target.clone();
        self.status = format!("Проверка совпадений · {} · Esc отменить", zone.items().len());
        let request = self.transfers.checking.named(transfer, &self.status);
        cx.notify();
        let worker = request.clone();
        let task = cx.background_spawn(async move {
            zone.scan_conflicts(&target, usize::MAX, || worker.strong_count() == 0)
                .and_then(|rows| transfers::Review::prepare(rows, || worker.strong_count() == 0))
                .and_then(|mut review| {
                    if !review.conflicts.is_empty() {
                        review.recycle = filemanager_core::path_utils::has_recycle_bin(&target);
                    }
                    if review.summary.folders > 0 {
                        review.summary.overlaps = zone.merge_overlaps(|| worker.strong_count() == 0).ok();
                    }
                    (worker.strong_count() > 0).then_some(review)
                })
        });
        cx.spawn(async move |weak,cx| {
            let Some(conflicts) = task.await else { return };
            let _ = weak.update(cx, |this,cx| {
                let Some(transfer) = this.transfers.checking.finish(&request) else { return };
                this.confirm_or_start(transfer,conflicts,cx);
                this.start_queued(cx);
            });
        }).detach();
    }

    pub(crate) fn confirm_or_start(&mut self, mut transfer: Transfer, review: transfers::Review, cx: &mut Context<Self>) {
        if transfer.new_only {
            // A retry may see new collisions. Never promote a skip to replacement.
            transfer.reviewed = review.conflicts;
            if transfer.copy { self.run_copy(transfer, true, cx); }
            else { self.run_move(transfer, true, cx); }
        } else if review.conflicts.is_empty() {
            self.execute_transfer(transfer,cx);
        } else {
            self.transfers.show_review(transfer, review);
            cx.notify();
        }
    }

    /// Answer from the name-conflict dialog.
    pub(crate) fn resolve_transfer(&mut self, id: u64, choice: ConflictChoice, cx: &mut Context<Self>) {
        if !self.transfers.pending.as_ref().is_some_and(|prompt| prompt.id == id
            && (!matches!(choice, ConflictChoice::Replace) || prompt.summary.action(prompt.recycle).is_some())) { return; }
        let Some(transfers::ConflictPrompt { mut transfer, conflicts, .. }) = self.transfers.pending.take() else { return };
        match choice {
            ConflictChoice::Cancel => {
                self.transfers.skipped_note = None;
                self.return_to_staging(&transfer);
                self.status = "Отменено, файлы не изменены".into();
            }
            ConflictChoice::Skip if conflicts.iter().any(|c| c.source_size.is_none() && c.existing_size.is_none()) => {
                // A matching directory is a container. Only skip occupied leaves.
                transfer.reviewed = conflicts;
                if transfer.copy { self.run_copy(transfer, true, cx); }
                else { self.run_move(transfer, true, cx); }
            }
            ConflictChoice::Skip => {
                let selected: std::collections::HashSet<_> = transfer.zone.items().iter().collect();
                let conflicts: Vec<PathBuf> = conflicts.into_iter().map(|c| c.source)
                    .filter(|path| selected.contains(path)).collect();
                if transfer.restore_failed { self.zone.restore(transfer.zone.subset(&conflicts)); }
                transfer.zone.remove(&conflicts);
                if transfer.zone.items().is_empty() {
                    self.transfers.skipped_note = None;
                    self.status = "Все объекты пропущены".into();
                } else {
                    self.execute_transfer(transfer,cx);
                }
            }
            ConflictChoice::KeepBoth => {
                transfer.keep_both = true;
                self.execute_transfer(transfer,cx);
            }
            ConflictChoice::Replace => {
                transfer.reviewed = conflicts;
                self.execute_transfer(transfer,cx);
            }
        }
        // Nothing started (cancelled, all skipped): the queue moves on.
        self.start_queued(cx);
        cx.notify();
    }

    /// Starts queued transfers once nothing else changes files. One that is
    /// refused (its target is gone, say) does not hold up those behind it.
    pub(crate) fn start_queued(&mut self, cx: &mut Context<Self>) {
        while let Some(next) = self.transfers.next() {
            let said = std::mem::take(&mut self.status);
            self.prepare_transfer(next,true,cx);
            // The result of what just ended stays readable beside the new start.
            if !said.is_empty() && !self.transfers.occupied() { self.status = format!("{said} · {}", self.status); }
        }
    }

    /// A cancelled Drop Zone transfer keeps its items staged.
    pub(crate) fn return_to_staging(&mut self, transfer: &Transfer) {
        if transfer.restore_failed {
            self.zone.restore(transfer.zone.clone());
        }
    }

    pub(crate) fn execute_transfer(&mut self, transfer: Transfer, cx: &mut Context<Self>) {
        if transfer.copy { self.run_copy(transfer,false,cx); }
        else { self.run_move(transfer,false,cx); }
    }

    pub(crate) fn parallel_transfer_audit(&mut self)->std::io::Result<Arc<filemanager_core::operation_journal::OperationJournal>> {
        if let Some(journal)=&self.transfers.parallel {return Ok(journal.clone());}
        let original=self.operation_journal.as_ref().ok_or_else(||std::io::Error::other("Журнал операций недоступен"))?;
        let journal=Arc::new(original.parallel_session()?);
        self.transfers.parallel=Some(journal.clone());
        Ok(journal)
    }

    pub(crate) fn start_job_progress(&mut self,id:u64,cx:&mut Context<Self>) {
        let Some(job)=self.transfers.running.iter().find(|job|job.id==id)else{return;};
        let progress=job.control.clone();
        cx.spawn(async move|weak,cx|{
            let mut active=Duration::ZERO;let mut last=std::time::Instant::now();
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let now=std::time::Instant::now();
                if !progress.is_paused(){active+=now-last;}last=now;
                let keep=weak.update(cx,|this,cx|{
                    let Some(job)=this.transfers.running.iter_mut().find(|job|job.id==id)else{return false;};
                    let detail=progress.progress();let fraction=detail.fraction().unwrap_or(0.);
                    job.fraction=fraction;
                    job.live.phase=if progress.is_paused(){"На паузе".into()}else{match progress.phase(){
                        TransferPhase::Verifying=>"Проверка копии…".into(),
                        TransferPhase::Recycling=>"Завершение переноса…".into(),
                        TransferPhase::Copying=>String::new(),
                    }};
                    job.live.processed=detail.processed;job.live.total=detail.total;
                    job.live.bytes=detail.batch_bytes;job.live.total_bytes=detail.batch_total_bytes;
                    job.live.current=detail.source;
                    job.live.left=(fraction>0.02 && fraction<1. && active.as_secs()>=3 && !progress.is_paused())
                        .then(||remaining(active.as_secs_f64()*(1.-fraction)/fraction));
                    this.transfers.refresh_running();
                    // Progress has its own lane. Preserve feedback from a rename,
                    // creation or other command performed during the transfer.
                    cx.notify();true
                }).unwrap_or(false);
                if !keep {break;}
            }
        }).detach();
        cx.notify();
    }

    pub(crate) fn start_transfer_progress(&mut self, action: &'static str, target: PathBuf, cx: &mut Context<Self>) {
        let Some(progress) = self.transfers.control.clone() else { return };
        self.transfers.fraction = Some(0.0);
        self.transfers.begin(action, target);
        cx.spawn(async move |weak, cx| {
            // Time spent copying, without pauses: the basis for "осталось".
            let mut active = Duration::ZERO;
            let mut last = std::time::Instant::now();
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let now = std::time::Instant::now();
                if !progress.is_paused() { active += now - last; }
                last = now;
                let keep_going = weak.update(cx, |this, cx| {
                    if !this.transfers.copying || !this.transfers.control.as_ref()
                        .is_some_and(|active| Arc::ptr_eq(active, &progress)) { return false; }
                    let detail = progress.progress();
                    let fraction = detail.fraction().unwrap_or(0.0);
                    this.transfers.fraction = Some(fraction);
                    let phase: String = if progress.is_paused() { "На паузе".into() } else { match progress.phase() {
                        TransferPhase::Verifying => "Проверка копии…".into(),
                        TransferPhase::Recycling => "Завершение переноса…".into(),
                        TransferPhase::Copying => String::new(),
                    } };
                    // An estimate only once there is something to go by.
                    let left = (fraction > 0.02 && fraction < 1. && active.as_secs() >= 3 && !progress.is_paused())
                        .then(|| remaining(active.as_secs_f64() * (1.0 - fraction) / fraction));
                    // The line below stays short; the panel has the rest.
                    this.status = format!("{}… {}/{}{}", if phase.is_empty() { action } else { phase.trim_end_matches('…') },
                        detail.processed, detail.total, this.transfers.queue_note());
                    if let Some(live) = &mut this.transfers.live {
                        live.phase = phase;
                        live.processed = detail.processed;
                        live.total = detail.total;
                        live.bytes = detail.batch_bytes;
                        live.total_bytes = detail.batch_total_bytes;
                        live.left = left;
                        live.current = detail.source.clone();
                    }
                    cx.notify();
                    true
                }).unwrap_or(false);
                if !keep_going { break; }
            }
        }).detach();
    }

    /// A copy or move ended: one short line below, and the panel with
    /// every error in full. A clean result leaves the screen by itself.
    pub(crate) fn finish_transfer(&mut self, done: &'static str, receipts: &[Receipt], cancelled: usize, target: PathBuf,
        failures: Vec<transfers::Failure>, skipped_note:Option<String>, cx: &mut Context<Self>) {
        let ok = receipts.len();
        let title = transfers::report_title(done, ok, failures.len(), cancelled);
        // Items that did not get through flash red where they still are.
        self.motion.flash_as(motion::Flash::Failed, failures.iter().map(|failure| failure.path.clone()).collect::<Vec<_>>());
        self.status = if !failures.is_empty() {
            format!("{title}. Ошибки — в окне переноса справа внизу.")
        } else if ok > 0 {
            format!("{title}. Ctrl+Z — отменить.")
        } else {
            format!("{title}.")
        };
        let mut title = title;
        if let Some(note) = skipped_note {
            self.status = format!("{} {note}.", self.status);
            title.push_str(&format!(" · {note}"));
        }
        if ok > 0 {
            let verified = receipts.iter().filter(|r| r.content_verified).count();
            let undoable = receipts.iter().filter(|r| r.can_undo()).count();
            title.push_str(&format!("\nСверено побайтово: {verified} из {ok} · Отменяемых шагов: {undoable} из {ok}"));
        }
        if let Some(id) = self.transfers.finish(title, target, failures) {
            cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(Duration::from_secs(6)).await;
                let _ = weak.update(cx, |this, cx| { this.transfers.dismiss(id); cx.notify(); });
            }).detach();
        }
    }

    pub(crate) fn run_copy(&mut self, transfer: Transfer, new_only: bool, cx: &mut Context<Self>) {
        let Transfer { mut zone,target,keep_both,reviewed,restore_failed,import,.. } = transfer;
        let replace = !new_only && !reviewed.is_empty();
        let audit=match self.parallel_transfer_audit() {
            Ok(audit)=>audit,Err(error)=>{
                if restore_failed { self.zone.restore(zone); }
                self.transfers.skipped_note=None;
                self.status=format!("Копирование отклонено: {error}");cx.notify();return;
            }
        };
        let skipped=self.transfers.skipped_note.take();
        let id=self.transfers.start_job("Копирование",&zone,target.clone(),true,keep_both,skipped,import);
        let Some(control)=self.transfers.job_control(id) else { return };
        self.status="Копирование…".into();
        self.start_job_progress(id,cx);
        let task = cx.background_spawn(async move {
            let (results, skipped_count) = if new_only {
                zone.transfer_new_only_audited(Action::Copy, &target, &control, &audit, &reviewed)
            } else { (if replace {
                zone.transfer_with_replacements(Action::Copy, &target, &control, &audit,Some(&reviewed))
            } else if keep_both {
                zone.copy_to_audited_keep_both(&target, &control, &audit)
            } else {
                zone.copy_to_audited(&target, &control, &audit)
            }, 0) };
            let (mut failures, cancelled) = transfer_failures(&results, control.is_cancelled(), "Копирование", &target);
            let created: Vec<Receipt> = results.iter()
                .filter_map(|(_, result)| result.as_ref().ok().filter(|r| !r.merged_directory()).cloned())
                .collect();
            let retry_items = transfers::retry_groups(&zone, &mut failures, &target, control.take_failed_steps());
            (zone, target, skipped_count, retry_items, failures, cancelled, created)
        });
        cx.spawn(async move |weak, cx| {
            let (zone, target, skipped_count, retry_items, failures, cancelled, created) = task.await;
            let _ = weak.update(cx, |this, cx| {
                // Failed Drop Zone items stay staged; staging done meanwhile is kept.
                if restore_failed { this.zone.restore(zone); }
                let import=this.transfers.import_for(id);
                let skipped_note=this.transfers.complete_job(id);
                let skipped_note = if skipped_count > 0 {
                    Some(format!("Пропущено совпадений: {skipped_count}"))
                } else { skipped_note };
                for (target, folder, items) in retry_items {
                    this.transfers.retries.push(transfers::Retry {
                        items, target, folder, copy: true, keep_both, new_only, replace, import: import.clone(),
                    });
                }
                this.refresh_transfer_paths(&target, &[], &created, cx);
                this.finish_transfer("Скопировано", &created, cancelled, target, failures, skipped_note, cx);
                if !created.is_empty() {
                    this.motion.flash(created.iter().filter_map(|receipt| receipt.destination.clone()));
                    let label = format!("копирование ({})", created.len());
                    this.push_undo(created, label, cx);
                }
                this.start_queued(cx);
                cx.notify();
            });
        }).detach();
    }

    /// Same-volume rename or verified cross-volume transfer. Each item is prepared again and
    /// journaled before any disk change.
    pub(crate) fn run_move(&mut self, transfer: Transfer, new_only: bool, cx: &mut Context<Self>) {
        let Transfer { cut,mut zone,target,keep_both,reviewed,restore_failed,import,.. } = transfer;
        let replace = !new_only && !reviewed.is_empty();
        let audit=match self.parallel_transfer_audit() {
            Ok(audit)=>audit,Err(error)=>{
                if restore_failed { self.zone.restore(zone); }
                self.transfers.skipped_note=None;
                self.status=format!("Перемещение отклонено: {error}");cx.notify();return;
            }
        };
        let skipped=self.transfers.skipped_note.take();
        let id=self.transfers.start_job("Перемещение",&zone,target.clone(),false,keep_both,skipped,import);
        let Some(control)=self.transfers.job_control(id) else { return };
        self.start_job_progress(id,cx);
        self.status="Перемещение…".into();
        let task = cx.background_spawn(async move {
            let (results, skipped_count) = if new_only {
                zone.transfer_new_only_audited(Action::Move, &target, &control, &audit, &reviewed)
            } else { (if replace {
                zone.transfer_with_replacements(Action::Move, &target, &control, &audit,Some(&reviewed))
            } else if keep_both {
                zone.move_to_audited_keep_both(&target, &control, &audit)
            } else {
                zone.move_to_audited(&target, &control, &audit)
            }, 0) };
            let moved = results.iter().filter(|(_, result)| result.is_ok()).count();
            let (mut failures, cancelled) = transfer_failures(&results, control.is_cancelled(), "Перемещение", &target);
            let sources = results.iter()
                .filter(|(_, result)| result.is_ok())
                .map(|(path, _)| path.clone())
                .collect::<Vec<_>>();
            // Every completed move can be reversed, newest first.
            let receipts: Vec<Receipt> = results.iter()
                .filter_map(|(_, result)| result.as_ref().ok().cloned())
                .collect();
            let cut_error = cut.filter(|_| moved > 0).and_then(|batch| batch.finish(&sources).err());
            let retry_items = transfers::retry_groups(&zone, &mut failures, &target, control.take_failed_steps());
            (zone, target, skipped_count, moved, retry_items, failures, cancelled, sources, receipts, cut_error)
        });
        cx.spawn(async move |weak, cx| {
            let (zone, target, skipped_count, moved, retry_items, failures, cancelled, sources, receipts, cut_error) = task.await;
            let _ = weak.update(cx, |this, cx| {
                if restore_failed { this.zone.restore(zone); }
                let import=this.transfers.import_for(id);
                let skipped_note=this.transfers.complete_job(id);
                let skipped_note = if skipped_count > 0 {
                    Some(format!("Пропущено совпадений: {skipped_count}"))
                } else { skipped_note };
                for (target, folder, items) in retry_items {
                    this.transfers.retries.push(transfers::Retry {
                        items, target, folder, copy: false, keep_both, new_only, replace, import: import.clone(),
                    });
                }
                this.refresh_transfer_paths(&target, &sources, &receipts, cx);
                this.finish_transfer("Перемещено", &receipts, cancelled, target, failures, skipped_note, cx);
                if moved > 0 {
                    this.motion.flash(receipts.iter().filter_map(|receipt| receipt.destination.clone()));
                    // The user may already be working in the destination.
                    // The completion flash never replaces that selection.
                    let label = if moved == 1 {
                        format!("перенос «{}»", browser::display_name(&receipts[0].source))
                    } else {
                        format!("перенос ({moved})")
                    };
                    this.push_undo(receipts, label, cx);
                }
                if let Some(error) = cut_error {
                    this.status.push_str(&format!(" Не удалось обновить буфер: {error}"));
                }
                this.start_queued(cx);
                cx.notify();
            });
        }).detach();
    }


    pub(crate) fn toggle_transfer_pause(&mut self,id:u64,cx:&mut Context<Self>) {
        if id==0 {self.toggle_copy_pause(cx);return;}
        if let Some(job)=self.transfers.running.iter().find(|job|job.id==id) {
            job.control.set_paused(!job.control.is_paused());
        }
        cx.notify();
    }

    pub(crate) fn cancel_transfer(&mut self,id:u64,cx:&mut Context<Self>) {
        if id==0 {
            if self.transfers.live.as_ref().is_some_and(|live| matches!(live.action, "Распаковка" | "Упаковка")) {
                if let Some(control) = &self.transfers.control {
                    control.set_paused(false);
                    control.cancel();
                    self.status = "Запрошена отмена операции с архивом…".into();
                }
                cx.notify();
            } else { self.cancel_copy(cx); }
            return;
        }
        if let Some(job)=self.transfers.running.iter().find(|job|job.id==id) {
            job.control.set_paused(false);job.control.cancel();
            self.status=format!("Отмена передачи #{id} запрошена. Остальные продолжаются.");
        }
        cx.notify();
    }

    pub(crate) fn toggle_copy_pause(&mut self,cx:&mut Context<Self>) {
        let paused=!self.transfers.all_paused();
        if self.transfers.running.is_empty() {
            if let Some(control)=&self.transfers.control {control.set_paused(paused);}
        }else{
            for job in &self.transfers.running {job.control.set_paused(paused);}
        }
        self.status=if paused {"Передачи на паузе".into()}else{"Передачи продолжаются…".into()};
        cx.notify();
    }

    /// Runs the items that failed last time again, through the same safe
    /// copy or move; items that already arrived are not touched.
    pub(crate) fn retry_failed(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.transfers.busy || self.transfers.pending.is_some() || self.retry_preparing.is_some()
            || self.transfers.report.as_ref().is_none_or(|report| report.id != id)
            || self.transfers.retries.is_empty() { return; }
        // Keep the report and its retries intact until preparation succeeds.
        let retries = self.transfers.retries.clone();
        self.status = "Проверка источников для повтора · Esc отменить".into();
        let request = self.retry_preparing.named(id, &self.status);
        let worker = request.clone();
        let task = cx.background_spawn(async move {
            let mut prepared = Vec::new();
            for mut retry in retries {
                let (mut zone, mut errors) = DropZone::prepare_retry(std::mem::take(&mut retry.items),
                    || worker.strong_count() == 0)?;
                // A file replaced with a directory must never expand a retry.
                let changed: Vec<_> = zone.items().iter().filter(|p| zone.is_folder(p) != retry.folder).cloned().collect();
                zone.remove(&changed);
                errors.extend(changed.into_iter().map(|p| (p, std::io::Error::other("Тип объекта изменился"))));
                let action = if retry.copy { "Копирование" } else { "Перемещение" };
                let route = transfers::failure_route(action, &retry.target);
                let mut failures = Vec::with_capacity(errors.len());
                for (path, error) in errors {
                    failures.push(transfers::Failure {
                        route: route.clone(),
                        path: filemanager_core::path_utils::normalize_extended_path(&path),
                        error: format!("Источник недоступен: {}", messages::localize(&error.to_string())),
                    });
                    retry.items.push(path);
                }
                prepared.push((retry, zone, failures));
            }
            Some(prepared)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                let Some(id) = this.retry_preparing.finish(&request) else { return };
                let Some(prepared) = result else { return };
                if this.transfers.busy || this.transfers.pending.is_some()
                    || this.transfers.report.as_ref().is_none_or(|report| report.id != id) {
                    this.status = "Отчёт изменился. Повторите операцию из текущего отчёта".into();
                    cx.notify();
                    return;
                }
                let retries = this.transfers.take_retries(id);
                if retries.is_empty() { cx.notify(); return; }
                let mut missing = 0;
                for (retry, zone, failures) in prepared {
                    if !failures.is_empty() {
                        missing += failures.len();
                        this.transfers.finish(format!("Недоступно источников: {}", failures.len()), retry.target.clone(), failures);
                    }
                    // Previous permission to replace does not authorize a new replacement.
                    if !zone.items().is_empty() {
                        this.request_transfer(Transfer { cut: None, zone, target: retry.target.clone(), copy: retry.copy,
                            keep_both: retry.keep_both, new_only: retry.new_only, reviewed: Vec::new(), restore_failed: false, import: retry.import.clone() }, cx);
                    }
                    if !retry.items.is_empty() { this.transfers.retries.push(retry); }
                }
                if missing > 0 { this.status = format!("Недоступно источников: {missing}. Повторите после подключения."); }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    pub(crate) fn cancel_copy(&mut self, cx: &mut Context<Self>) {
        // «Отмена» stops everything asked for, not only the running item.
        let queued = self.transfers.drain();
        for transfer in &queued { self.return_to_staging(transfer); }
        for job in &self.transfers.running {job.control.set_paused(false);job.control.cancel();}
        if let Some(control) = &self.transfers.control {
            control.set_paused(false);
            control.cancel();
            self.status = if queued.is_empty() { "Отмена запрошена. Уже завершённые действия сохраняются.".into() }
                else { format!("Отмена запрошена, из очереди снято: {}. Уже завершённые действия сохраняются.", queued.len()) };
        } else if !queued.is_empty() {
            self.status = format!("Из очереди снято: {}", queued.len());
        } else {
            self.status = "Копирование не выполняется".into();
        }
        cx.notify();
    }

}

/// "осталось" for a transfer: rounded the way people say it.
/// Every item of a transfer that failed, with its whole error text, and
/// how many were cancelled. Every planned item has a result (the queue
/// answers the rest with `Interrupted` once cancelled), so the counts add
/// up; cancelled items are counted, not listed as errors.
pub(crate) fn transfer_failures(results: &[(PathBuf, std::io::Result<Receipt>)], cancelled: bool,
    action: &str, target: &std::path::Path,
) -> (Vec<transfers::Failure>, usize) {
    let route = transfers::failure_route(action,target);
    let mut failures = Vec::new();
    let mut stopped = 0;
    for (path, result) in results {
        let Err(error) = result else { continue };
        if cancelled && transfers::is_cancellation(error) { stopped += 1; continue; }
        failures.push(transfers::Failure {
            route: route.clone(),
            path: filemanager_core::path_utils::normalize_extended_path(path),
            error: messages::localize(&error.to_string()),
        });
    }
    (failures, stopped)
}

pub(crate) fn remaining(seconds: f64) -> String {
    let seconds = seconds.round() as u64;
    match seconds {
        0..=9 => "несколько секунд".into(),
        10..=59 => format!("{} с", seconds.div_ceil(5) * 5),
        60..=3599 => format!("{} мин", seconds.div_ceil(60)),
        _ => format!("{} ч {} мин", seconds / 3600, (seconds % 3600) / 60),
    }
}
