// Integration tests for crates/core/tests/papka_merge_undo.rs
// cargo test --locked -p filemanager-core --test papka_merge_undo
// Uses disposable directories only. Copy undo may send a test file to the OS trash.
use filemanager_core::{
    operation_journal::OperationJournal,
    operations::{Action, CopyControl, DropZone, OperationQueue},
};
use std::{fs, path::PathBuf};

fn exercise(action: Action, subfolder: &str, edit_second: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let a = root.join("A/Project");
    let b = root.join("B/Project");
    let out = root.join("out");
    let dest = out.join("Project");
    fs::create_dir_all(&dest).unwrap();
    fs::write(dest.join("keep.txt"), b"unrelated").unwrap();
    for (project, name) in [(&a, "a.dwg"), (&b, "b.dwg")] {
        fs::create_dir_all(project.join(subfolder)).unwrap();
        fs::write(project.join(subfolder).join(name), name).unwrap();
    }

    let mut zone = DropZone::from_paths(&[a.clone(), b.clone()]).unwrap();
    let journal = OperationJournal::open(root.join("ops.db")).unwrap();
    let reviewed = zone.conflict_details(&out, usize::MAX);
    let (done, skipped) =
        zone.transfer_new_only_audited(action, &out, &CopyControl::default(), &journal, &reviewed);
    assert_eq!(skipped, 0);
    let receipts: Vec<_> = done
        .into_iter()
        .map(|(_, r)| r.unwrap())
        .filter(|r| r.can_undo())
        .collect();
    let dest_a = dest.join(subfolder).join("a.dwg");
    let dest_b = dest.join(subfolder).join("b.dwg");
    assert_eq!(fs::read(&dest_a).unwrap(), b"a.dwg");
    assert_eq!(fs::read(&dest_b).unwrap(), b"b.dwg");
    let revision = b"edited after merge";
    if edit_second {
        fs::write(&dest_b, revision).unwrap();
    }

    // Mirror desktop undo_last: reverse order and stop restoring children
    // if their original directory could not be recreated.
    let queue = OperationQueue::default();
    let mut errors = Vec::new();
    let mut blocked: Vec<PathBuf> = Vec::new();
    for r in receipts.iter().rev() {
        if blocked.iter().any(|p| r.source.starts_with(p)) {
            continue;
        }
        if let Err(e) = queue.undo_completed_audited(r, &journal) {
            if r.merged_directory() {
                blocked.push(r.source.clone());
            }
            errors.push((r.source.clone(), e.to_string()));
        }
    }
    assert_eq!(fs::read(dest.join("keep.txt")).unwrap(), b"unrelated");
    if edit_second {
        assert!(
            !a.join(subfolder).join("b.dwg").exists(),
            "An edited B file was moved into A. Undo errors: {errors:?}"
        );
        assert_eq!(fs::read(&dest_b).unwrap(), revision);
        assert!(!errors.is_empty(), "A refused step must be reported");
    } else {
        assert!(
            errors.is_empty(),
            "Partial undo with no outside edits: {errors:?}"
        );
        assert_eq!(fs::read(a.join(subfolder).join("a.dwg")).unwrap(), b"a.dwg");
        assert_eq!(fs::read(b.join(subfolder).join("b.dwg")).unwrap(), b"b.dwg");
        assert!(!dest.join("Drawings").exists());
    }
}

#[test]
fn copy_undo_restores_preexisting_destination() {
    exercise(Action::Copy, "Drawings", false);
}

#[test]
fn move_undo_restores_both_projects() {
    exercise(Action::Move, "Drawings", false);
}

#[test]
fn nested_move_undo_without_external_edits() {
    exercise(Action::Move, "Drawings/Sheets", false);
}

#[test]
fn nested_move_undo_keeps_edited_b_file_out_of_a() {
    exercise(Action::Move, "Drawings/Sheets", true);
}

#[test]
fn preview_counts_intersections_even_before_the_target_exists() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("A/Project");
    let b = tmp.path().join("B/Project");
    for p in [&a, &b] {
        fs::create_dir_all(p.join("Drawings")).unwrap();
        fs::write(p.join("Drawings/shared.dwg"), b"one").unwrap();
    }
    fs::write(a.join("Drawings/unique.dwg"), b"two").unwrap();
    for paths in [[a.clone(), b.clone()], [b, a]] {
        let zone = DropZone::from_paths(&paths).unwrap();
        assert_eq!(zone.merge_overlaps(|| false).unwrap(), 1);
        assert!(zone.merge_overlaps(|| true).is_err());
    }
}

#[test]
fn history_exposes_quarantined_database_once() {
    use filemanager_core::history::Journal;
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("history.sqlite3");
    let damaged = b"broken header with old comment";
    fs::write(&db, damaged).unwrap();
    let journal = Journal::open(&db).unwrap();
    assert_eq!(
        fs::read(journal.recovered_from().unwrap()).unwrap(),
        damaged
    );
    assert!(Journal::open(&db).unwrap().recovered_from().is_none());
}

#[test]
fn sync_batch_keeps_order_and_skips_only_missing_and_repeated_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    fs::write(&a, b"a").unwrap();
    fs::write(&b, b"b").unwrap();
    let mut zone = DropZone::default();
    let mut seen = std::collections::HashSet::new();
    zone.add_to_batch(&a, &mut seen).unwrap();
    assert!(
        zone.add_to_batch(&tmp.path().join("missing"), &mut seen)
            .is_err()
    );
    zone.add_to_batch(&a, &mut seen).unwrap();
    zone.add_to_batch(&b, &mut seen).unwrap();
    assert_eq!(zone.items(), DropZone::from_paths(&[a, b]).unwrap().items());
}

#[test]
fn undo_does_not_move_an_unrelated_new_file_into_either_project() {
    for reverse in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let mut roots = [tmp.path().join("A/Project"), tmp.path().join("B/Project")];
        if reverse {
            roots.reverse();
        }
        let out = tmp.path().join("out");
        fs::create_dir_all(out.join("Project")).unwrap();
        for (index, root) in roots.iter().enumerate() {
            fs::create_dir_all(root.join("Drawings/Sheets")).unwrap();
            fs::write(root.join(format!("Drawings/Sheets/{index}.dwg")), b"x").unwrap();
        }
        let mut zone = DropZone::from_paths(&roots).unwrap();
        let journal = OperationJournal::open(tmp.path().join("ops.db")).unwrap();
        let rows = zone.conflict_details(&out, usize::MAX);
        let (results, skipped) = zone.transfer_new_only_audited(
            Action::Move,
            &out,
            &CopyControl::default(),
            &journal,
            &rows,
        );
        assert_eq!(skipped, 0);
        let extra = out.join("Project/Drawings/Sheets/external.dwg");
        fs::write(&extra, b"external").unwrap();
        let queue = OperationQueue::default();
        let mut refused = false;
        for (_, result) in results.into_iter().rev() {
            refused |= queue
                .undo_completed_audited(&result.unwrap(), &journal)
                .is_err();
        }
        assert!(refused);
        assert_eq!(fs::read(extra).unwrap(), b"external");
    }
}
