//! Explicit file replacement. Old data is recycled, never overwritten.
use crate::{
    operations::{CopyControl, Plan, Receipt, UndoOutcome, safe_rename},
    recycle_bin::RecycleToken,
    undo_snapshot::Snapshot,
};
use std::{
    io,
    path::{Path, PathBuf},
    sync::Mutex,
};

// The checkpoint contains native path units so even non-Unicode names survive
// a crash without lossy conversion. The journal stores it alongside the phase.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct BackupRecord {
    units: Vec<u16>,
    target_units: Vec<u16>,
    pub(crate) identity: (u64, u64),
}

impl BackupRecord {
    pub(crate) fn new(path: &Path, target: &Path, identity: (u64, u64)) -> Self {
        fn encode(path: &Path) -> Vec<u16> {
            #[cfg(windows)]
            {
                use std::os::windows::ffi::OsStrExt;
                path.as_os_str().encode_wide().collect()
            }
            #[cfg(unix)]
            {
                use std::os::unix::ffi::OsStrExt;
                path.as_os_str().as_bytes().iter().map(|b| *b as u16).collect()
            }
            #[cfg(not(any(windows, unix)))]
            { path.to_string_lossy().encode_utf16().collect() }
        }
        Self { units: encode(path), target_units: encode(target), identity }
    }

    pub(crate) fn path(&self) -> PathBuf {
        Self::decode(&self.units)
    }

    pub(crate) fn target(&self) -> PathBuf {
        Self::decode(&self.target_units)
    }

    fn decode(units: &[u16]) -> PathBuf {
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            std::ffi::OsString::from_wide(units).into()
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            std::ffi::OsString::from_vec(units.iter().map(|u| *u as u8).collect()).into()
        }
        #[cfg(not(any(windows, unix)))]
        { String::from_utf16_lossy(units).into() }
    }
}

pub(crate) const BACKUP_CHECKPOINT: &str = "replace_backup_record:";

#[derive(Debug)]
pub(crate) struct RecoveryError {
    pub(crate) incoming: Option<UndoOutcome>,
    old: Option<RecycleToken>,
    target: PathBuf,
    detail: String,
}
impl std::fmt::Display for RecoveryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} Previous file {} was sent to Recycle Bin.",
            self.detail,
            self.target.display()
        )?;
        if let Some(old) = &self.old {
            write!(f, " Recycle identity: {}.", old.id.to_string_lossy())?;
        }
        if let Some(incoming) = &self.incoming {
            if let Some(path) = &incoming.restored_path {
                write!(f, " Incoming restored at {}.", path.display())?;
            }
            if let Some(warning) = &incoming.warning {
                write!(f, " {warning}")?;
            }
        }
        f.write_str(" Verify paths manually; no automatic retry.")
    }
}
impl std::error::Error for RecoveryError {}

pub(crate) fn recovery(error: &io::Error) -> Option<&RecoveryError> {
    error.get_ref()?.downcast_ref()
}

#[derive(Clone, Debug)]
pub(crate) struct Guard {
    source: Snapshot,
    target: Snapshot,
}
impl Guard {
    pub(crate) fn matches_review(&self, shown: &crate::operations::Conflict) -> bool {
        shown.existing_size.is_some_and(|size| self.target.matches_file(size,shown.existing_modified,shown.existing_identity))
            && shown.source_size.is_some_and(|size| self.source.matches_file(size,shown.source_modified,shown.source_identity))
    }

    pub(crate) fn prepare(source: &Path, target: &Path) -> io::Result<Self> {
        crate::folder_copy::reject_link(source)?;
        crate::folder_copy::reject_link(target)?;
        if !source.is_file() || !target.is_file() {
            return Err(io::Error::other(
                "Для замены нужны два файла. Для папок выберите объединение",
            ));
        }
        let source = Snapshot::capture(source)?;
        let target = Snapshot::capture(target)?;
        if source == target {
            return Err(io::Error::other("Cannot replace a file with itself"));
        }
        Ok(Self { source, target })
    }
}

#[derive(Debug)]
pub(crate) struct UndoState {
    incoming: Receipt,
    old: RecycleToken,
    incoming_undone: Mutex<Option<UndoOutcome>>,
}

pub(crate) fn execute(
    plan: &Plan,
    guard: &Guard,
    control: &CopyControl,
    checkpoint: &dyn Fn(&str) -> io::Result<()>,
) -> io::Result<Receipt> {
    let target = plan
        .destination
        .as_ref()
        .ok_or_else(|| io::Error::other("Missing replacement path"))?;
    control.check()?;
    guard.source.verify(&plan.source)?;
    guard.target.verify(target)?;
    if !crate::path_utils::has_recycle_bin(target) {
        return replace_in_place(plan, guard, target, control, checkpoint);
    }

    // Only release the destination name once the copy has been verified.
    // Keep the exact Shell receipt if publication subsequently fails.
    let recycled = std::cell::RefCell::new(None);
    let release_name = || -> io::Result<()> {
        checkpoint("replace_recycling_old")?;
        guard.source.verify(&plan.source)?;
        guard.target.verify(target)?;
        control.check()?;
        let old = crate::recycle_bin::recycle(target)?;
        let captured = old.is_some();
        recycled.replace(Some(old));
        if !captured {
            return Err(io::Error::other("Exact old-file recycle identity unavailable; replacement refused"));
        }
        checkpoint("replace_incoming")?;
        control.check()
    };
    let incoming = plan.without_replacement();
    let copying = plan.action == crate::operations::Action::Copy;
    let result = if copying {
        incoming.execute_with_copy_check(control, checkpoint, &|staged| {
            checkpoint("replace_verifying_copy")?;
            control.set_phase(crate::operations::TransferPhase::Verifying);
            let copied = Snapshot::capture(staged)?;
            crate::copy_verification::verify(&plan.source, staged, control)?;
            copied.verify(staged)?;
            release_name()
        }).map(|mut receipt| { receipt.content_verified = true; receipt })
    } else {
        release_name().and_then(|()| {
            guard.source.verify(&plan.source)?;
            incoming.execute_with_checkpoint(control, checkpoint)
        })
    };
    let Some(old) = recycled.into_inner() else { return result };
    match result {
        Ok(incoming) => Ok(incoming.clone().with_replacement(UndoState {
            incoming,
            old: old.expect("release_name requires a recycle receipt"),
            incoming_undone: Mutex::new(None),
        })),
        Err(error) => {
            // restore() refuses an occupied name. Never touch a late writer.
            if copying && old.as_ref().is_some_and(|token| crate::recycle_bin::restore(token).is_ok()) {
                return Err(error);
            }
            Err(io::Error::other(RecoveryError {
                incoming: None,
                old,
                target: target.clone(),
                detail: format!("Replacement did not complete; source {}. {error}.", plan.source.display()),
            }))
        }
    }
}

/// Replacement where nothing can be recycled. The old file waits under a
/// hidden name beside the target until the new one is in place and
/// verified. Restore it on failure only if that name is still free.
/// Like Explorer's, such a replacement cannot be undone.
fn replace_in_place(
    plan: &Plan,
    guard: &Guard,
    target: &Path,
    control: &CopyControl,
    checkpoint: &dyn Fn(&str) -> io::Result<()>,
) -> io::Result<Receipt> {
    let name = target.file_name().ok_or_else(|| io::Error::other("Missing replacement name"))?;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let backup_name = format!(".papka-replacing-{}-{n}-{}", std::process::id(), name.to_string_lossy());
    // A valid leaf may already use the entire filesystem component limit.
    let backup = if backup_name.len() > 255 {
        target.with_file_name(format!(".papka-replacing-{}-{n}.tmp", std::process::id()))
    } else {
        target.with_file_name(backup_name)
    };
    let record = BackupRecord::new(&std::path::absolute(&backup)?, &std::path::absolute(target)?,
        guard.target.root_identity());
    let encoded = serde_json::to_string(&record).map_err(io::Error::other)?;
    checkpoint(&format!("{BACKUP_CHECKPOINT}{encoded}"))?;
    checkpoint("replace_setting_old_aside")?;
    control.check()?;
    guard.target.verify(target)?;
    safe_rename(target, &backup)?;
    let incoming = (|| {
        guard.target.republished(&backup)?;
        checkpoint("replace_incoming")?;
        control.check()?;
        guard.source.verify(&plan.source)?;
        plan.without_replacement().execute_with_copy_check(control, checkpoint, &|staged| {
            checkpoint("replace_verifying_copy")?;
            control.set_phase(crate::operations::TransferPhase::Verifying);
            crate::copy_verification::verify(&plan.source, staged, control)?;
            guard.source.verify(&plan.source)
        })
    })();
    match incoming {
        Ok(mut incoming) => {
            // Copy replacements always passed the staged byte check above.
            incoming.content_verified |= plan.action == crate::operations::Action::Copy;
            // Keep the persisted intent if cleanup fails or the backup has
            // changed. The journal can then show the surviving file.
            if checkpoint("replace_cleaning_backup").is_ok()
                && guard.target.republished(&backup).is_ok()
                && crate::path_utils::remove_permanently(&backup).is_ok()
            {
                let _ = checkpoint("replace_backup_removed");
            }
            Ok(incoming.without_undo())
        }
        Err(error) => {
            // A late writer or a partially completed cross-volume move may own
            // the final name. Never unlink it, even when the user cancels.
            let restore = guard.target.republished(&backup).and_then(|_| safe_rename(&backup, target));
            match restore {
                Ok(()) => {
                    let _ = checkpoint("replace_rolled_back");
                    Err(io::Error::new(error.kind(),
                        format!("Замена не выполнена (прежний файл на месте): {error}")))
                }
                Err(reason) => Err(io::Error::other(format!(
                    "Не удалось вернуть прежний файл. Проверьте {} и {}. Причина: {reason}. Замена прервана: {error}",
                    backup.display(), target.display()
                ))),
            }
        }
    }
}

impl UndoState {
    pub(crate) fn can_undo(&self) -> bool {
        self.incoming.can_undo()
    }
    pub(crate) fn undo(
        &self,
        checkpoint: &dyn Fn(&str) -> io::Result<()>,
    ) -> io::Result<UndoOutcome> {
        let mut undone = self
            .incoming_undone
            .lock()
            .map_err(|_| io::Error::other("Replacement Undo state unavailable"))?;
        if undone.is_none() {
            checkpoint("undo_replacement_incoming")?;
            let outcome = self
                .incoming
                .undo_with_checkpoint(checkpoint)
                .map_err(|error| {
                    let incoming = error
                        .get_ref()
                        .and_then(|inner| {
                            inner.downcast_ref::<crate::cross_volume_move::PartialUndoError>()
                        })
                        .map(|partial| UndoOutcome {
                            restored_path: Some(partial.restored_path.clone()),
                            warning: None,
                        });
                    io::Error::new(
                        error.kind(),
                        RecoveryError {
                            incoming,
                            old: Some(self.old.clone()),
                            target: self.old.original.clone(),
                            detail: format!(
                                "Replacement Undo stopped during incoming action. {error}."
                            ),
                        },
                    )
                })?;
            *undone = Some(outcome);
        }
        let restored = (|| {
            checkpoint("undo_replacement_restore_old")?;
            crate::recycle_bin::restore(&self.old)
        })().map_err(|error| io::Error::new(error.kind(), RecoveryError {
            incoming: undone.clone(), old: Some(self.old.clone()), target: self.old.original.clone(),
            detail: format!("Replacement Undo partially completed; incoming action already undone. {error}. Retry restores only the previous file."),
        }))?;
        let renamed = crate::path_utils::normalize_extended_path(&restored)
            != crate::path_utils::normalize_extended_path(&self.old.original);
        let mut warnings = undone
            .as_ref()
            .unwrap()
            .warning
            .clone()
            .into_iter()
            .collect::<Vec<_>>();
        if renamed {
            warnings.push(format!(
                "Прежний файл восстановлен под другим именем: {}",
                restored.display()
            ));
        }
        Ok(UndoOutcome {
            warning: (!warnings.is_empty()).then(|| warnings.join("; ")),
            restored_path: Some(restored),
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::operations::{Action, CopyControl, OperationQueue, Plan};
    use std::{fs, io};

    #[test]
    fn worker_exit_at_each_in_place_copy_phase_preserves_expected_versions() {
        use crate::operation_journal::{OperationJournal, ReviewCache, BackupState};
        const ROOT: &str = "PAPKA_TEST_PHASE_ROOT";
        const STOP: &str = "PAPKA_TEST_PHASE_STOP";
        if let (Some(root), Ok(stop)) = (std::env::var_os(ROOT), std::env::var(STOP)) {
            let dir = std::path::PathBuf::from(root);
            let target = dir.join("target");
            let source = dir.join("source");
            let journal = OperationJournal::open(dir.join("jobs.db")).unwrap();
            let plan = Plan::prepare_replace(Action::Copy, &source, &target).unwrap();
            let guard = super::Guard::prepare(&source, &target).unwrap();
            let id = journal.queue(&plan).unwrap();
            journal.start(id).unwrap();
            super::replace_in_place(&plan, &guard, &target, &CopyControl::default(), &|phase| {
                journal.checkpoint(id, phase)?;
                if phase == stop { std::process::exit(42); }
                Ok(())
            }).unwrap();
            panic!("missing checkpoint {stop}");
        }
        for (phase, expected) in [
            ("replace_setting_old_aside", Some(BackupState::OriginalAtTarget)),
            ("replace_incoming", Some(BackupState::Available)),
            ("replace_verifying_copy", Some(BackupState::Available)),
            ("replace_cleaning_backup", Some(BackupState::BothVersions)),
            ("replace_backup_removed", None),
        ] {
            let t = tempfile::tempdir().unwrap();
            let source = t.path().join("source");
            let target = t.path().join("target");
            fs::write(&source, b"new").unwrap();
            fs::write(&target, b"old").unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("--exact").arg("replacement::tests::worker_exit_at_each_in_place_copy_phase_preserves_expected_versions")
                .env(ROOT, t.path()).env(STOP, phase).status().unwrap();
            assert_eq!(status.code(), Some(42), "{phase}");
            let journal = OperationJournal::open(t.path().join("jobs.db")).unwrap();
            assert_eq!(journal.mark_interrupted().unwrap(), 1);
            assert_eq!(journal.mark_interrupted().unwrap(), 0);
            let row = journal.review(30, &mut ReviewCache::default()).unwrap().remove(0);
            assert_eq!(row.backup_state, expected, "{phase}");
            if expected == Some(BackupState::Available) {
                assert!(!target.exists());
                journal.restore_replacement_backup(row.id).unwrap();
            } else if expected == Some(BackupState::BothVersions) {
                assert_eq!(fs::read(row.backup_path.unwrap()).unwrap(), b"old");
            }
            assert!(journal.restore_replacement_backup(row.id).is_err());
            assert_eq!(fs::read(&source).unwrap(), b"new");
            let published = matches!(expected, Some(BackupState::BothVersions) | None);
            assert_eq!(fs::read(&target).unwrap(), if published { b"new" } else { b"old" });
        }
    }

    #[test]
    fn lost_worker_after_rename_can_restore_long_unicode_name() {
        use crate::operation_journal::OperationJournal;
        // Run the real in-place path in a child. Immediate process exit bypasses
        // rollback and destructors, just like losing a worker during replacement.
        const CHILD: &str = "PAPKA_TEST_REPLACEMENT_CHILD";
        if let Some(root) = std::env::var_os(CHILD) {
            let root = std::path::PathBuf::from(root);
            let target = root.join(format!("{}.dwg", "План".repeat(30)));
            let source = root.join("new.dwg");
            fs::write(&target, b"original").unwrap();
            fs::write(&source, b"new").unwrap();
            let journal = OperationJournal::open(root.join("jobs.db")).unwrap();
            let plan = Plan::prepare_replace(Action::Copy, &source, &target).unwrap();
            let guard = super::Guard::prepare(&source, &target).unwrap();
            let id = journal.queue(&plan).unwrap();
            journal.start(id).unwrap();
            let _ = super::replace_in_place(&plan, &guard, &target, &CopyControl::default(), &|phase| {
                if phase == "replace_incoming" { std::process::exit(39); }
                journal.checkpoint(id, phase)
            });
            panic!("child did not reach the post-rename checkpoint");
        }
        let temp = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact").arg("replacement::tests::lost_worker_after_rename_can_restore_long_unicode_name")
            .env(CHILD, temp.path()).status().unwrap();
        assert_eq!(status.code(), Some(39));
        let journal = OperationJournal::open(temp.path().join("jobs.db")).unwrap();
        assert_eq!(journal.mark_interrupted().unwrap(), 1);
        let entry = journal.unresolved(1).unwrap().remove(0);
        let path = entry.backup_path.unwrap();
        assert_eq!(path.extension().unwrap(), "tmp");
        assert_eq!(fs::read(&path).unwrap(), b"original");
        journal.restore_replacement_backup(entry.id).unwrap();
        assert_eq!(fs::read(temp.path().join(format!("{}.dwg", "План".repeat(30)))).unwrap(), b"original");
    }

    #[test]
    fn in_place_replacement_swaps_contents_and_cannot_be_undone() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("in").join("calc.lir");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, b"new model").unwrap();
        let target = temp.path().join("calc.lir");
        fs::write(&target, b"old").unwrap();
        let plan = Plan::prepare_replace(Action::Copy, &source, &target).unwrap();
        let guard = super::Guard::prepare(&source, &target).unwrap();
        let receipt = super::replace_in_place(&plan, &guard, &target, &CopyControl::default(), &|_| Ok(())).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new model");
        assert!(!receipt.can_undo());
        assert!(receipt.content_verified);
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 2, "no backup left behind");
    }

    #[test]
    fn in_place_cleanup_failure_keeps_a_discoverable_backup() {
        use crate::operation_journal::{BackupState, OperationJournal, ReviewCache};
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source");
        let target = tmp.path().join("target");
        fs::write(&source, b"new").unwrap();
        fs::write(&target, b"old").unwrap();
        let plan = Plan::prepare_replace(Action::Copy, &source, &target).unwrap();
        let guard = super::Guard::prepare(&source, &target).unwrap();
        let journal = OperationJournal::open(tmp.path().join("jobs.db")).unwrap();
        let id = journal.queue(&plan).unwrap();
        journal.start(id).unwrap();
        let result = super::replace_in_place(&plan, &guard, &target, &CopyControl::default(), &|phase| {
            if phase == "replace_cleaning_backup" {
                return Err(io::Error::other("cleanup unavailable"));
            }
            journal.checkpoint(id, phase)
        });
        assert!(result.is_ok());
        journal.finish(id, &result).unwrap();
        let rows = journal.review(30, &mut ReviewCache::default()).unwrap();
        let row = rows.iter().find(|row| row.id == id).unwrap();
        assert_eq!(row.backup_state, Some(BackupState::BothVersions));
        assert_eq!(fs::read(row.backup_path.as_ref().unwrap()).unwrap(), b"old");
        assert_eq!(fs::read(&target).unwrap(), b"new");
        assert!(journal.restore_replacement_backup(id).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"new");
    }

    #[test]
    fn failed_in_place_replacement_brings_the_old_file_back() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("in").join("calc.lir");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, b"new model").unwrap();
        let target = temp.path().join("calc.lir");
        fs::write(&target, b"old").unwrap();
        let plan = Plan::prepare_replace(Action::Copy, &source, &target).unwrap();
        let guard = super::Guard::prepare(&source, &target).unwrap();
        let fail = |step: &str| if step == "replace_incoming" { Err(io::Error::other("interrupted")) } else { Ok(()) };
        let error = super::replace_in_place(&plan, &guard, &target, &CopyControl::default(), &fail).unwrap_err();
        assert!(error.to_string().contains("прежний файл на месте"));
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 2);
    }

    #[test]
    fn in_place_rollback_preserves_a_late_writer_and_reports_the_backup() {
        for (action, stage) in [(Action::Copy, "replace_incoming"),
                                (Action::Move, "replace_incoming"),
                                (Action::Copy, "replace_verifying_copy")] {
            let tmp = tempfile::tempdir().unwrap();
            let source = tmp.path().join("source");
            let target = tmp.path().join("target");
            fs::write(&source, b"incoming").unwrap();
            fs::write(&target, b"old").unwrap();
            let plan = Plan::prepare_replace(action, &source, &target).unwrap();
            let guard = super::Guard::prepare(&source, &target).unwrap();
            let control = CopyControl::default();
            let backup_path = std::cell::RefCell::new(None);
            let error = super::replace_in_place(&plan, &guard, &target, &control, &|phase| {
                if let Some(json) = phase.strip_prefix(super::BACKUP_CHECKPOINT) {
                    let record: super::BackupRecord = serde_json::from_str(json).unwrap();
                    *backup_path.borrow_mut() = Some(record.path());
                }
                if phase == stage {
                    fs::write(&target, b"another writer")?;
                    control.cancel();
                }
                Ok(())
            }).unwrap_err();
            assert_eq!(fs::read(&target).unwrap(), b"another writer", "{action:?} at {stage}");
            assert_eq!(fs::read(&source).unwrap(), b"incoming");
            let backup = backup_path.into_inner().expect("backup checkpoint");
            assert_eq!(fs::read(&backup).unwrap(), b"old");
            assert!(crate::path_utils::mentions(&error.to_string(), &backup));
            // An ordinary cancellation is hidden by the transfer panel.
            assert_ne!(error.kind(), io::ErrorKind::Interrupted);
        }
    }

    #[test]
    fn in_place_replacement_never_overwrites_a_late_backup_collision() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source");
        let target = tmp.path().join("target");
        fs::write(&source, b"incoming").unwrap();
        fs::write(&target, b"old").unwrap();
        let plan = Plan::prepare_replace(Action::Copy, &source, &target).unwrap();
        let guard = super::Guard::prepare(&source, &target).unwrap();
        let backup_path = std::cell::RefCell::new(None);
        let result = super::replace_in_place(&plan, &guard, &target, &CopyControl::default(), &|phase| {
            if let Some(json) = phase.strip_prefix(super::BACKUP_CHECKPOINT) {
                let record: super::BackupRecord = serde_json::from_str(json).unwrap();
                *backup_path.borrow_mut() = Some(record.path());
            }
            if phase == "replace_setting_old_aside" {
                fs::write(backup_path.borrow().as_ref().unwrap(), b"another writer")?;
            }
            Ok(())
        });
        assert!(result.is_err());
        let backup = backup_path.into_inner().expect("backup checkpoint");
        assert_eq!(fs::read(&backup).unwrap(), b"another writer");
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert_eq!(fs::read(&source).unwrap(), b"incoming");
    }

    #[test]
    fn repeated_in_place_replacement_ignores_orphaned_backup_from_earlier_attempt() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source");
        let target = tmp.path().join("target");
        fs::write(&source, b"incoming-1").unwrap();
        fs::write(&target, b"old").unwrap();
        let plan1 = Plan::prepare_replace(Action::Copy, &source, &target).unwrap();
        let guard1 = super::Guard::prepare(&source, &target).unwrap();
        let control = CopyControl::default();
        let orphaned = std::cell::RefCell::new(None);
        let err = super::replace_in_place(&plan1, &guard1, &target, &control, &|phase| {
            if let Some(json) = phase.strip_prefix(super::BACKUP_CHECKPOINT) {
                let record: super::BackupRecord = serde_json::from_str(json).unwrap();
                *orphaned.borrow_mut() = Some(record.path());
            }
            if phase == "replace_incoming" {
                fs::write(&target, b"late-writer")?;
                control.cancel();
            }
            Ok(())
        }).unwrap_err();
        let orphaned = orphaned.into_inner().expect("backup checkpoint");
        assert!(orphaned.exists(), "expected orphaned backup after error: {err}");

        fs::write(&source, b"incoming-2").unwrap();
        let plan2 = Plan::prepare_replace(Action::Copy, &source, &target).unwrap();
        let guard2 = super::Guard::prepare(&source, &target).unwrap();
        super::replace_in_place(&plan2, &guard2, &target, &CopyControl::default(), &|_| Ok(())).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"incoming-2");
        assert_eq!(fs::read(&orphaned).unwrap(), b"old");
    }

    #[test]
    fn in_place_copy_is_not_public_until_verified_and_cancel_restores_old() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source");
        let target = tmp.path().join("target");
        fs::write(&source, b"incoming").unwrap();
        fs::write(&target, b"old").unwrap();
        let plan = Plan::prepare_replace(Action::Copy, &source, &target).unwrap();
        let guard = super::Guard::prepare(&source, &target).unwrap();
        let control = CopyControl::default();
        let error = super::replace_in_place(&plan, &guard, &target, &control, &|phase| {
            if phase == "replace_verifying_copy" {
                assert!(!target.exists(), "unverified data must remain private");
                control.cancel();
            }
            Ok(())
        }).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert_eq!(fs::read(&source).unwrap(), b"incoming");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
    }

    #[test]
    fn replacement_partial_undo_reports_previous_incoming_outcome() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let target = temp.path().join("target");
        let restored_source = temp.path().join("source-restored-under-another-name");
        fs::write(&source, b"new").unwrap();
        fs::write(&target, b"old").unwrap();
        let old = crate::recycle_bin::recycle(&target).unwrap().unwrap();
        let incoming = Plan::prepare(Action::Copy, &source, Some(&target))
            .unwrap()
            .execute()
            .unwrap();
        crate::recycle_bin::recycle(&target).unwrap();
        fs::write(&restored_source, b"new").unwrap();
        // A completed incoming restoration, as supplied by the Shell helper.
        // This tests reporting/retry of saved state, not Windows collision runtime.
        let state = super::UndoState {
            incoming: incoming.clone(),
            old,
            incoming_undone: std::sync::Mutex::new(Some(crate::operations::UndoOutcome {
                restored_path: Some(restored_source.clone()),
                warning: Some("late collision warning".into()),
            })),
        };
        let receipt = incoming.with_replacement(state);
        let error = receipt
            .undo_with_checkpoint(&|phase| {
                if phase == "undo_replacement_restore_old" {
                    Err(io::Error::other("journal unavailable"))
                } else {
                    Ok(())
                }
            })
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&restored_source.display().to_string())
        );
        assert!(error.to_string().contains("late collision warning"));
        let journal =
            crate::operation_journal::OperationJournal::open(temp.path().join("jobs.sqlite"))
                .unwrap();
        let id = journal.queue_undo(&receipt).unwrap();
        journal.start(id).unwrap();
        journal
            .checkpoint(id, "undo_replacement_restore_old")
            .unwrap();
        journal.finish_undo(id, &Err(error)).unwrap();
        assert_eq!(
            journal.recent(1).unwrap()[0].destination.as_ref(),
            Some(&restored_source)
        );
    }

    #[test]
    fn replacement_partial_undo_never_deletes_late_collision() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let target = temp.path().join("target");
        fs::write(&source, b"new").unwrap();
        fs::write(&target, b"old").unwrap();
        let receipt = Plan::prepare_replace(Action::Copy, &source, &target)
            .unwrap()
            .execute()
            .unwrap();
        assert!(
            receipt
                .undo_with_checkpoint(&|phase| {
                    if phase == "undo_replacement_restore_old" {
                        fs::write(&target, b"external work")?;
                    }
                    Ok(())
                })
                .is_err()
        );
        assert!(
            OperationQueue::default()
                .undo_completed(&receipt.clone())
                .is_err()
        );
        assert_eq!(fs::read(&target).unwrap(), b"external work");
        fs::rename(&target, temp.path().join("keep-external")).unwrap();
        OperationQueue::default().undo_completed(&receipt).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"old");
    }

    #[test]
    fn replacement_rechecks_target_after_checkpoint() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let target = temp.path().join("target");
        fs::write(&source, b"new").unwrap();
        fs::write(&target, b"old").unwrap();
        let plan = Plan::prepare_replace(Action::Copy, &source, &target).unwrap();
        assert!(
            plan.execute_with_checkpoint(&CopyControl::default(), &|phase| {
                if phase == "replace_recycling_old" {
                    fs::write(&target, b"external work")?;
                }
                Ok(())
            })
            .is_err()
        );
        assert_eq!(fs::read(target).unwrap(), b"external work");
        assert_eq!(fs::read(source).unwrap(), b"new");
    }

    #[test]
    fn replacement_copy_and_undo_restore_old_target() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let target = temp.path().join("target");
        fs::write(&source, b"new document").unwrap();
        fs::write(&target, b"old document").unwrap();
        let plan = Plan::prepare_replace(Action::Copy, &source, &target).unwrap();
        let receipt = plan.execute().unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new document");
        assert_eq!(fs::read(&source).unwrap(), b"new document");
        assert!(receipt.can_undo());
        OperationQueue::default().undo_completed(&receipt).unwrap();
        assert_eq!(fs::read(target).unwrap(), b"old document");
        assert_eq!(fs::read(source).unwrap(), b"new document");
    }

    #[test]
    fn replacement_old_target_edit_refuses_before_mutation() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let target = temp.path().join("target");
        fs::write(&source, b"new").unwrap();
        fs::write(&target, b"old").unwrap();
        let plan = Plan::prepare_replace(Action::Copy, &source, &target).unwrap();
        fs::write(&target, b"external new work").unwrap();
        assert!(plan.execute().is_err());
        assert_eq!(fs::read(target).unwrap(), b"external new work");
        assert_eq!(fs::read(source).unwrap(), b"new");
    }

    #[test]
    fn replacement_source_edit_refuses_before_recycling_old_target() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let target = temp.path().join("target");
        fs::write(&source, b"new").unwrap();
        fs::write(&target, b"old").unwrap();
        let plan = Plan::prepare_replace(Action::Copy, &source, &target).unwrap();
        fs::write(&source, b"external new work").unwrap();
        assert!(plan.execute().is_err());
        assert_eq!(fs::read(target).unwrap(), b"old");
    }

    #[test]
    fn replacement_refuses_folders_and_self() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let target = temp.path().join("target");
        fs::write(&source, b"new").unwrap();
        fs::create_dir(&target).unwrap();
        assert!(Plan::prepare_replace(Action::Copy, &source, &target).is_err());
        assert!(Plan::prepare_replace(Action::Copy, &source, &source).is_err());
    }

    #[test]
    fn replacement_partial_undo_retries_only_restoration() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let target = temp.path().join("target");
        fs::write(&source, b"new").unwrap();
        fs::write(&target, b"old").unwrap();
        let receipt = Plan::prepare_replace(Action::Copy, &source, &target)
            .unwrap()
            .execute()
            .unwrap();
        let error = receipt
            .undo_with_checkpoint(&|phase| {
                if phase == "undo_replacement_restore_old" {
                    Err(io::Error::other("database unavailable"))
                } else {
                    Ok(())
                }
            })
            .unwrap_err();
        assert!(crate::path_utils::mentions(&error.to_string(), &target));
        assert!(!target.exists());
        OperationQueue::default()
            .undo_completed(&receipt.clone())
            .unwrap();
        assert_eq!(fs::read(target).unwrap(), b"old");
        assert_eq!(fs::read(source).unwrap(), b"new");
    }

    #[test]
    fn copy_keeps_old_target_until_verified_and_restores_on_cancel() {
        for stop in ["replace_verifying_copy", "replace_incoming"] {
            let temp = tempfile::tempdir().unwrap();
            let source = temp.path().join("source");
            let target = temp.path().join("target");
            fs::write(&source, b"new").unwrap();
            fs::write(&target, b"old").unwrap();
            let control = CopyControl::default();
            let plan = Plan::prepare_replace(Action::Copy, &source, &target).unwrap();
            let error = plan.execute_with_checkpoint(&control, &|phase| {
                if phase == "replace_verifying_copy" {
                    assert_eq!(fs::read(&target)?, b"old");
                }
                if phase == stop { control.cancel(); }
                Ok(())
            }).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::Interrupted, "{error}");
            assert_eq!(fs::read(&target).unwrap(), b"old");
            assert_eq!(fs::read(&source).unwrap(), b"new");
        }
    }

    #[test]
    fn long_name_can_be_replaced_without_a_recycle_bin() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source");
        let target = tmp.path().join("x".repeat(246));
        fs::write(&source, b"new").unwrap();
        fs::write(&target, b"old").unwrap();
        let plan = Plan::prepare_replace(Action::Copy, &source, &target).unwrap();
        let guard = super::Guard::prepare(&source, &target).unwrap();
        super::replace_in_place(&plan, &guard, &target, &CopyControl::default(), &|_| Ok(())).unwrap();
        assert_eq!(fs::read(target).unwrap(), b"new");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
    }

    #[test]
    fn move_cancellation_after_old_recycle_keeps_source() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let target = temp.path().join("target");
        fs::write(&source, b"new").unwrap();
        fs::write(&target, b"old").unwrap();
        let control = CopyControl::default();
        let plan = Plan::prepare_replace(Action::Move, &source, &target).unwrap();
        let error = plan
            .execute_with_checkpoint(&control, &|phase| {
                if phase == "replace_incoming" {
                    control.cancel();
                }
                Ok(())
            })
            .unwrap_err();
        assert_eq!(fs::read(source).unwrap(), b"new");
        assert!(error.to_string().contains("Recycle Bin"));
        assert!(error.to_string().contains("Recycle identity:"));
        assert_ne!(error.kind(), io::ErrorKind::Interrupted, "show recovery details even when cancelled");
        let identity = super::recovery(&error)
            .unwrap()
            .old
            .as_ref()
            .unwrap()
            .id
            .to_string_lossy()
            .into_owned();
        let journal =
            crate::operation_journal::OperationJournal::open(temp.path().join("jobs.sqlite"))
                .unwrap();
        let id = journal.queue(&plan).unwrap();
        journal.start(id).unwrap();
        journal.checkpoint(id, "replace_incoming").unwrap();
        journal.finish(id, &Err(error)).unwrap();
        let records = journal.recent(1).unwrap();
        assert!(records[0].recovery.as_ref().unwrap().contains(&identity));
        assert!(!target.exists());
    }
}
