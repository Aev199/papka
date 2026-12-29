use filemanager_core::{
    operation_journal::OperationJournal,
    operations::{Action, CopyControl, DropZone, OperationQueue, Plan},
};
use std::fs;

#[test]
fn undo_protects_external_edits_at_every_depth() {
    for action in [Action::Move, Action::Rename, Action::Copy] {
        for depth in ["", "Sheets", "Sheets/Revision"] {
            for change in ["add", "edit", "remove", "replace"] {
                let tmp = tempfile::tempdir().unwrap();
                let root = tmp.path();
                let src = root.join("Project");
                let dest = root.join("Final");
                fs::create_dir_all(src.join("Sheets/Revision")).unwrap();
                fs::write(src.join(depth).join("plan.dwg"), b"original").unwrap();
                let journal = OperationJournal::open(root.join("jobs.db")).unwrap();
                let mut queue = OperationQueue::default();
                queue.submit(Plan::prepare(action, &src, Some(&dest)).unwrap());
                let receipt = queue
                    .run_all_audited(&CopyControl::default(), &journal)
                    .remove(0)
                    .1
                    .unwrap();
                assert!(receipt.can_undo());
                let file = dest.join(depth).join("plan.dwg");
                let extra = dest.join(depth).join("late.dwg");
                match change {
                    "add" => fs::write(&extra, b"late").unwrap(),
                    "edit" => fs::write(&file, b"external edit").unwrap(),
                    "remove" => fs::remove_file(&file).unwrap(),
                    _ => {
                        let time = fs::metadata(&file).unwrap().modified().unwrap();
                        fs::rename(&file, root.join("saved")).unwrap();
                        fs::write(&file, b"new data").unwrap();
                        fs::File::options()
                            .write(true)
                            .open(&file)
                            .unwrap()
                            .set_modified(time)
                            .unwrap();
                    }
                }
                let expected = fs::read(&file).ok();
                assert!(
                    queue.undo_completed_audited(&receipt, &journal).is_err(),
                    "{action:?} {depth} {change}"
                );
                assert_eq!(fs::read(&file).ok(), expected);
                assert_eq!(src.exists(), action == Action::Copy);
                if change == "add" {
                    assert_eq!(fs::read(extra).unwrap(), b"late");
                }
            }
        }
    }
}

#[test]
fn single_merge_does_not_sweep_new_nested_work_back_into_source() {
    let t = tempfile::tempdir().unwrap();
    let src = t.path().join("Project");
    let out = t.path().join("out");
    fs::create_dir_all(src.join("Plan/Sheets")).unwrap();
    fs::create_dir_all(out.join("Project")).unwrap();
    fs::write(src.join("Plan/Sheets/base"), "base").unwrap();
    let mut zone = DropZone::from_paths(&[src]).unwrap();
    let review = zone.conflict_details(&out, usize::MAX);
    let journal = OperationJournal::open(t.path().join("jobs.db")).unwrap();
    let (done, skips) = zone.transfer_new_only_audited(
        Action::Move,
        &out,
        &CopyControl::default(),
        &journal,
        &review,
    );
    assert_eq!(skips, 0);
    let late = out.join("Project/Plan/Sheets/late");
    fs::write(&late, "other").unwrap();
    let mut refused = 0;
    for (_, r) in done.into_iter().rev() {
        if OperationQueue::default()
            .undo_completed_audited(&r.unwrap(), &journal)
            .is_err()
        {
            refused += 1;
        }
    }
    assert_eq!(refused, 1);
    assert_eq!(fs::read(late).unwrap(), b"other");
}

#[test]
fn disconnected_target_is_not_replayed_on_reconnect() {
    let t = tempfile::tempdir().unwrap();
    let src = t.path().join("plan.dwg");
    let share = t.path().join("share");
    let offline = t.path().join("offline");
    fs::create_dir(&share).unwrap();
    fs::write(&src, b"source").unwrap();
    let dest = share.join("plan.dwg");
    let journal = OperationJournal::open(t.path().join("jobs.db")).unwrap();
    let mut queue = OperationQueue::default();
    queue.submit(Plan::prepare(Action::Move, &src, Some(&dest)).unwrap());
    fs::rename(&share, &offline).unwrap();
    assert!(
        queue
            .run_all_audited(&CopyControl::default(), &journal)
            .remove(0)
            .1
            .is_err()
    );
    fs::write(offline.join("plan.dwg"), b"late writer").unwrap();
    fs::rename(&offline, &share).unwrap();
    assert_eq!(journal.mark_interrupted().unwrap(), 0);
    assert!(
        queue
            .run_all_audited(&CopyControl::default(), &journal)
            .is_empty()
    );
    assert_eq!(fs::read(src).unwrap(), b"source");
    assert_eq!(fs::read(dest).unwrap(), b"late writer");
}
