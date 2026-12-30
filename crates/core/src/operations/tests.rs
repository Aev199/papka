    use super::*;
    use super::drop_zone::{BatchNames, plan_merge};

    #[test]
    fn retry_preserves_missing_paths_and_staged_directory_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("folder");
        let missing = temp.path().join("offline");
        fs::create_dir(&dir).unwrap();
        let inputs = vec![dir.clone(), missing.clone(), dir.clone()];
        assert!(DropZone::prepare_retry(inputs.clone(), || true).is_none());
        let (zone, failed) = DropZone::prepare_retry(inputs, || false).unwrap();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0, missing);
        assert_eq!(zone.items().len(), 1);
        fs::remove_dir(dir).unwrap();
        let staged = zone.subset(zone.items());
        assert!(staged.is_folder(&zone.items()[0]));
    }

    #[test]
    fn retry_a_failed_merged_leaf_after_new_siblings_appear() {
        for action in [Action::Copy, Action::Move] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("project");
            let nested = root.join("nested");
            let target = tmp.path().join("out");
            let out = target.join("project/nested");
            fs::create_dir_all(&nested).unwrap();
            fs::create_dir_all(&out).unwrap();
            for name in ["A", "B", "C"] { fs::write(nested.join(name), name).unwrap(); }
            fs::write(out.join("C"), b"keep").unwrap();
            let db = tmp.path().join("journal.db");
            let journal = crate::operation_journal::OperationJournal::open(&db).unwrap();
            // Refuse exactly one audit intent, after the whole tree has been planned.
            rusqlite::Connection::open(&db).unwrap().execute_batch(
                "CREATE TRIGGER refuse_b BEFORE INSERT ON operation_jobs
                 WHEN substr(NEW.source,-1) = 'B' BEGIN SELECT RAISE(ABORT,'offline'); END;"
            ).unwrap();
            let mut zone = DropZone::from_paths(&[root]).unwrap();
            let control = CopyControl::default();
            let reviewed = zone.conflict_details(&target, usize::MAX);
            let (results, skipped) = zone.transfer_new_only_audited(action, &target, &control, &journal, &reviewed);
            assert_eq!(skipped, 1);
            assert_eq!(results.iter().filter(|(_, r)| r.is_err()).count(), 1);
            assert_eq!(fs::read(out.join("A")).unwrap(), b"A");
            fs::write(out.join("A"), b"already copied").unwrap();
            fs::write(nested.join("D"), b"late").unwrap();
            rusqlite::Connection::open(&db).unwrap().execute_batch("DROP TRIGGER refuse_b;").unwrap();
            let steps = control.take_failed_steps();
            assert_eq!(steps.len(), 1);
            let FailedStep::Item { source, parent, folder: false } = steps.into_values().next().unwrap()
                else { panic!("expected just the failed file") };
            assert_eq!(parent, crate::path_utils::canonical(&out).unwrap());
            assert_eq!(source, crate::path_utils::canonical(&nested.join("B")).unwrap());
            let (mut retry, missing) = DropZone::prepare_retry(vec![source], || false).unwrap();
            assert!(missing.is_empty());
            let reviewed = retry.conflict_details(&parent, usize::MAX);
            let (done, skipped) = retry.transfer_new_only_audited(action, &parent,
                &CopyControl::default(), &journal, &reviewed);
            assert_eq!((done.len(), skipped), (1, 0));
            assert!(done[0].1.is_ok());
            assert_eq!(fs::read(out.join("A")).unwrap(), b"already copied");
            assert_eq!(fs::read(out.join("B")).unwrap(), b"B");
            assert_eq!(fs::read(out.join("C")).unwrap(), b"keep");
            assert!(!out.join("D").exists());
            assert_eq!(nested.join("B").exists(), action == Action::Copy);
            assert!(nested.join("C").exists() && nested.join("D").exists());
        }
    }

    #[test]
    fn new_only_merges_without_replacing_or_removing_skipped_entries() {
        for action in [Action::Copy, Action::Move] {
            let temp = tempfile::tempdir().unwrap();
            let source = temp.path().join("folder");
            let target = temp.path().join("out");
            fs::create_dir_all(source.join("nested")).unwrap();
            fs::create_dir_all(target.join("folder/nested")).unwrap();
            fs::write(source.join("nested/old"), b"incoming").unwrap();
            fs::write(source.join("nested/new"), b"new").unwrap();
            fs::write(target.join("folder/nested/old"), b"existing").unwrap();
            let journal = crate::operation_journal::OperationJournal::open(temp.path().join("audit")).unwrap();
            let mut zone = DropZone::default();
            zone.add(&source).unwrap();
            let reviewed = zone.conflict_details(&target, usize::MAX);
            let (results, skipped) = zone.transfer_new_only_audited(action, &target, &CopyControl::default(), &journal, &reviewed);
            assert_eq!(skipped, 1);
            assert_eq!(results.len(), 1);
            assert!(results.iter().all(|(_, result)| result.is_ok()), "{results:?}");
            assert_eq!(fs::read(target.join("folder/nested/old")).unwrap(), b"existing");
            assert_eq!(fs::read(target.join("folder/nested/new")).unwrap(), b"new");
            assert_eq!(fs::read(source.join("nested/old")).unwrap(), b"incoming");
            assert_eq!(source.join("nested/new").exists(), action == Action::Copy);
            assert_eq!(zone.items().len(), 1);
        }
    }

    #[test]
    fn new_only_duplicate_roots_merge_in_staging_order() {
        for action in [Action::Copy, Action::Move] {
            for reverse in [false, true] {
                for existing_root in [false, true] {
                    let temp = tempfile::tempdir().unwrap();
                    let a = temp.path().join("a/folder");
                    let b = temp.path().join("b/folder");
                    let target = temp.path().join("out");
                    fs::create_dir_all(a.join("nested/deep")).unwrap();
                    fs::create_dir_all(b.join("nested/deep")).unwrap();
                    fs::create_dir_all(&target).unwrap();
                    if existing_root { fs::create_dir(target.join("folder")).unwrap(); }
                    for (root, label) in [(&a, "a"), (&b, "b")] {
                        fs::write(root.join(format!("{label}.txt")), label).unwrap();
                        fs::write(root.join(format!("nested/{label}.txt")), label).unwrap();
                        fs::write(root.join(format!("nested/deep/{label}.txt")), label).unwrap();
                        fs::write(root.join("nested/deep/shared.txt"), label).unwrap();
                    }
                    let journal = crate::operation_journal::OperationJournal::open(temp.path().join("audit")).unwrap();
                    let mut zone = DropZone::default();
                    let (first, second) = if reverse { (&b, &a) } else { (&a, &b) };
                    zone.add(first).unwrap();
                    zone.add(second).unwrap();
                    let reviewed = zone.conflict_details(&target, usize::MAX);
                    let control = CopyControl::default();
                    let (results, skipped) = zone.transfer_new_only_audited(
                        action, &target, &control, &journal, &reviewed);
                    assert!(results.iter().all(|(_, result)| result.is_ok()), "{results:?}");
                    assert_eq!(skipped, 1, "{results:?}");
                    if action == Action::Copy {
                        assert_eq!(control.progress().batch_total_bytes, 7);
                        assert_eq!(control.progress().batch_bytes, 7, "{results:?}");
                    }
                    let out = target.join("folder");
                    for label in ["a", "b"] {
                        for relative in [format!("{label}.txt"), format!("nested/{label}.txt"), format!("nested/deep/{label}.txt")] {
                            assert_eq!(fs::read(out.join(relative)).unwrap(), label.as_bytes());
                        }
                    }
                    let first_label = if reverse { "b" } else { "a" };
                    assert_eq!(fs::read(out.join("nested/deep/shared.txt")).unwrap(), first_label.as_bytes());
                    assert!(second.join("nested/deep/shared.txt").exists());
                    assert_eq!(first.exists(), action == Action::Copy);
                    assert_eq!(zone.items(), &[crate::path_utils::canonical(second).unwrap()]);
                }
            }
        }
    }

    #[test]
    fn new_only_duplicate_roots_merge_existing_nested_directories() {
        for action in [Action::Copy, Action::Move] {
            for reverse in [false, true] {
                let temp = tempfile::tempdir().unwrap();
                let a = temp.path().join("a/folder");
                let b = temp.path().join("b/folder");
                let target = temp.path().join("out");
                for root in [&a, &b, &target.join("folder")] {
                    fs::create_dir_all(root.join("nested")).unwrap();
                }
                fs::write(a.join("nested/a"), b"a").unwrap();
                fs::write(b.join("nested/b"), b"b").unwrap();
                fs::write(a.join("nested/shared"), b"a").unwrap();
                fs::write(b.join("nested/shared"), b"b").unwrap();
                fs::write(target.join("folder/nested/existing"), b"existing").unwrap();
                let journal = crate::operation_journal::OperationJournal::open(temp.path().join("audit")).unwrap();
                let mut zone = DropZone::default();
                let (first, second) = if reverse { (&b, &a) } else { (&a, &b) };
                zone.add(first).unwrap();
                zone.add(second).unwrap();
                let reviewed = zone.conflict_details(&target, usize::MAX);
                let (results, skipped) = zone.transfer_new_only_audited(
                    action, &target, &CopyControl::default(), &journal, &reviewed);
                assert!(results.iter().all(|(_, result)| result.is_ok()), "{results:?}");
                assert_eq!(skipped, 1);
                let out = target.join("folder/nested");
                assert_eq!(fs::read(out.join("a")).unwrap(), b"a");
                assert_eq!(fs::read(out.join("b")).unwrap(), b"b");
                assert_eq!(fs::read(out.join("existing")).unwrap(), b"existing");
                assert_eq!(fs::read(out.join("shared")).unwrap(), if reverse { b"b" } else { b"a" });
                assert!(second.join("nested/shared").exists());
            }
        }
    }

    #[test]
    fn new_only_never_enters_unreviewed_directory() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("folder");
        let target = temp.path().join("out");
        fs::create_dir_all(source.join("nested")).unwrap();
        fs::create_dir_all(target.join("folder/nested")).unwrap();
        fs::write(source.join("nested/new"), b"new").unwrap();
        let journal = crate::operation_journal::OperationJournal::open(temp.path().join("audit")).unwrap();
        let mut zone = DropZone::default();
        zone.add(&source).unwrap();
        let mut reviewed = zone.conflict_details(&target, usize::MAX);
        reviewed.retain(|row| row.source.file_name() != Some(std::ffi::OsStr::new("nested")));
        let (results, skipped) = zone.transfer_new_only_audited(Action::Move, &target, &CopyControl::default(), &journal, &reviewed);
        assert_eq!(skipped, 1);
        assert!(results.is_empty());
        assert!(source.join("nested/new").exists());
        assert!(!target.join("folder/nested/new").exists());
    }

    #[test]
    fn new_only_rejects_changed_reviewed_directory() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("folder");
        let target = temp.path().join("out");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(target.join("folder")).unwrap();
        fs::write(source.join("new"), b"new").unwrap();
        let journal = crate::operation_journal::OperationJournal::open(temp.path().join("audit")).unwrap();
        let mut zone = DropZone::default();
        zone.add(&source).unwrap();
        let reviewed = zone.conflict_details(&target, usize::MAX);
        fs::rename(target.join("folder"), target.join("previous")).unwrap();
        fs::create_dir(target.join("folder")).unwrap();
        let (results, _) = zone.transfer_new_only_audited(Action::Copy, &target, &CopyControl::default(), &journal, &reviewed);
        assert!(results.iter().any(|(_, result)| result.is_err()));
        assert!(!target.join("folder/new").exists());
    }

    #[test]
    fn cancelled_batch_keeps_all_sources_and_does_not_queue_intents() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("out");
        fs::create_dir(&target).unwrap();
        let mut zone = DropZone::default();
        for index in 0..10 {
            let source = temp.path().join(format!("{index}.txt"));
            fs::write(&source, b"data").unwrap();
            zone.add(&source).unwrap();
        }
        let originals = zone.items().to_vec();
        let journal = crate::operation_journal::OperationJournal::open(temp.path().join("audit")).unwrap();
        let control = CopyControl::default();
        control.cancel();
        let results = zone.copy_to_audited(&target, &control, &journal);
        assert_eq!(results.len(), originals.len());
        assert!(results.iter().all(|(_, result)| result.as_ref().err().is_some_and(|e| e.kind() == io::ErrorKind::Interrupted)));
        assert_eq!(zone.items(), originals);
        assert!(journal.recent(100).unwrap().is_empty());
    }

    #[test]
    fn batch_numbering_reserves_literal_names_and_advances_per_name() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path();
        let mut sources: Vec<_> = (0..100).map(|n| PathBuf::from(format!("{n}/a.txt"))).collect();
        sources.push(PathBuf::from("other/a (2).txt"));
        let mut names = BatchNames::new(target, &sources);
        for (index, source) in sources.iter().take(100).enumerate() {
            let (destination, _) = names.allocate(target, source, true, &CopyControl::default()).unwrap();
            let expected = if index == 0 { "a.txt".to_owned() } else { format!("a ({}).txt", index + 2) };
            assert_eq!(destination, target.join(expected));
        }
        assert_eq!(names.allocate(target, &sources[100], true, &CopyControl::default()).unwrap().0, target.join("a (2).txt"));
    }

    #[test]
    fn prune_leaves_out_nested_items_and_moves_in_place() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("a");
        fs::create_dir_all(folder.join("inner")).unwrap();
        fs::write(folder.join("inner/x.txt"), b"x").unwrap();
        let target = temp.path().join("t");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("here.txt"), b"h").unwrap();
        let mut zone = DropZone::default();
        zone.add(&folder.join("inner/x.txt")).unwrap();
        zone.add(&folder).unwrap();
        zone.add(&target.join("here.txt")).unwrap();
        let target = crate::path_utils::canonical(&target).unwrap();
        let mut batch = zone.items().to_vec();
        batch.push(folder.clone());
        let stopped = DropZone::prepare_paths(&batch, || true).unwrap_err();
        assert_eq!(stopped.1.kind(), io::ErrorKind::Interrupted);
        assert!(DropZone::prepare_staging(&batch, || true).is_none());
        let (staged, error) = DropZone::prepare_staging(&batch, || false).unwrap();
        assert!(error.is_none());
        assert_eq!(staged.items(), zone.items());
        assert!(staged.is_folder(&zone.items()[1]));
        assert!(DropZone::prepare_staging(&[folder.clone(), temp.path().join("missing")], || false).is_none());
        let mut copying = DropZone::from_paths(&batch).unwrap();
        assert_eq!(copying.items(), zone.items());
        assert!(copying.scan_conflicts(&target, usize::MAX, || true).is_none());
        let mut restored = DropZone::default();
        restored.restore(copying.clone());
        restored.restore(copying.clone());
        assert_eq!(restored.items(), copying.items());
        assert!(restored.is_folder(&restored.items()[1]));
        let pruned = zone.prune_for(&target, true);
        assert_eq!(pruned.nested.len(), 1);
        assert!(pruned.nested[0].ends_with("x.txt"));
        assert_eq!(pruned.in_place.len(), 1);
        assert_eq!(zone.items().len(), 1);
        assert!(zone.is_folder(&zone.items()[0]));
        // A copy into the same folder keeps the file: it gets a numbered copy.
        let pruned = copying.prune_for(&target, false);
        assert!(pruned.in_place.is_empty());
        assert_eq!(copying.items().len(), 2);
    }

    #[test]
    fn numbered_copy_fits_the_component_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let name = format!("{}.txt", "a".repeat(251));
        let full = tmp.path().join(&name);
        let numbered = free_destination(tmp.path(), Path::new(&name), &[full]);
        assert_eq!(numbered, tmp.path().join(format!("{} (2).txt", "a".repeat(247))));
    }

    #[test]
    fn duplicate_batch_names_preserve_both_sources_and_literal_numbered_names() {
        for existing in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let out = tmp.path().join("out");
            fs::create_dir(&out).unwrap();
            let mut zone = DropZone::default();
            for (dir, name) in [("first","a.txt"), ("second","a.txt"), ("third","a (2).txt")] {
                let parent = tmp.path().join(dir);
                fs::create_dir(&parent).unwrap();
                let file = parent.join(name);
                fs::write(&file, dir).unwrap();
                zone.add(&file).unwrap();
            }
            let journal = crate::operation_journal::OperationJournal::open(tmp.path().join("audit")).unwrap();
            let control = CopyControl::default();
            let results = if existing {
                fs::write(out.join("a.txt"), "original").unwrap();
                let review = zone.conflict_details(&out, usize::MAX);
                zone.transfer_with_replacements(Action::Copy, &out, &control, &journal, Some(&review))
            } else {
                zone.copy_to_audited(&out, &control, &journal)
            };
            assert_eq!(results.len(), 3);
            assert!(results.iter().all(|(_, r)| r.is_ok()), "{results:?}");
            for (name, data) in [("a.txt","first"), ("a (2).txt","third"), ("a (3).txt","second")] {
                assert_eq!(fs::read_to_string(out.join(name)).unwrap(), data);
            }
            for (_, result) in results.into_iter().rev() { result.unwrap().undo().unwrap(); }
            if existing { assert_eq!(fs::read(out.join("a.txt")).unwrap(), b"original"); }
            assert_eq!(fs::read_dir(&out).unwrap().count(), usize::from(existing));
        }
    }

    #[test]
    fn reviewed_nested_file_replacement_survives_repeat_and_undo() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("app");
        let out = tmp.path().join("out");
        let dest = out.join("app");
        fs::create_dir_all(src.join("nested")).unwrap();
        fs::create_dir_all(dest.join("nested")).unwrap();
        let name = "nested/смета.txt";
        fs::write(src.join(name), b"new").unwrap();
        fs::write(dest.join(name), b"old").unwrap();
        let journal = crate::operation_journal::OperationJournal::open(tmp.path().join("audit")).unwrap();
        let mut undo = Vec::new();
        for _ in 0..2 {
            let mut zone = DropZone::default();
            zone.add(&src).unwrap();
            let review = zone.conflict_details(&out, usize::MAX);
            let control = CopyControl::default();
            let results = zone.transfer_with_replacements(Action::Copy, &out, &control, &journal, Some(&review));
            let progress = control.progress();
            assert_eq!((progress.processed, progress.total), (1, 1));
            assert_eq!((progress.batch_bytes, progress.batch_total_bytes), (3, 3));
            for (_, result) in results {
                let receipt = result.unwrap();
                if !receipt.merged_directory() { undo.push(receipt); }
            }
            assert_eq!(fs::read(dest.join(name)).unwrap(), b"new");
        }
        assert_eq!(undo.len(), 2);
        undo.pop().unwrap().undo().unwrap();
        assert_eq!(fs::read(dest.join(name)).unwrap(), b"new");
        undo.pop().unwrap().undo().unwrap();
        assert_eq!(fs::read(dest.join(name)).unwrap(), b"old");
    }

    #[test]
    fn reviewed_folder_merge_preserves_destination_and_supports_undo() {
        for action in [Action::Copy, Action::Move] {
            let tmp = tempfile::tempdir().unwrap();
            let src = tmp.path().join("app");
            let dest = tmp.path().join("out");
            let app = dest.join("app");
            fs::create_dir_all(src.join("nested")).unwrap();
            fs::create_dir_all(app.join("nested")).unwrap();
            fs::write(src.join("nested/new"), b"new").unwrap();
            fs::write(app.join("nested/keep"), b"keep").unwrap();
            let journal = crate::operation_journal::OperationJournal::open(tmp.path().join("audit")).unwrap();
            let mut zone = DropZone::default();
            zone.add(&src).unwrap();
            let review = zone.conflict_details(&dest,usize::MAX);
            let results = zone.transfer_with_replacements(action,&dest,&CopyControl::default(),&journal,Some(&review));
            assert!(results.iter().all(|(_,r)| r.is_ok()), "{results:?}");
            assert!(zone.items().is_empty());
            assert_eq!(src.exists(), action==Action::Copy);
            assert_eq!(fs::read(app.join("nested/new")).unwrap(), b"new");
            assert_eq!(fs::read(app.join("nested/keep")).unwrap(), b"keep");
            for (_,result) in results.into_iter().rev() {
                let receipt = result.unwrap();
                if receipt.can_undo() { receipt.undo().unwrap(); }
            }
            assert_eq!(fs::read(src.join("nested/new")).unwrap(), b"new");
            assert_eq!(fs::read(app.join("nested/keep")).unwrap(), b"keep");
            assert!(!app.join("nested/new").exists());
        }
    }

    #[test]
    fn changed_nested_collision_stops_merge_before_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("app");
        let dest = tmp.path().join("out");
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(dest.join("app")).unwrap();
        fs::write(src.join("file"), "new").unwrap();
        fs::write(src.join("other"), "other").unwrap();
        let occupied = dest.join("app/file");
        fs::write(&occupied, "old").unwrap();
        let journal = crate::operation_journal::OperationJournal::open(tmp.path().join("audit")).unwrap();
        let mut zone = DropZone::default();
        zone.add(&src).unwrap();
        let review = zone.conflict_details(&dest,usize::MAX);
        assert_eq!(review.len(), 2);
        fs::write(&occupied, "changed after review").unwrap();
        let results = zone.transfer_with_replacements(Action::Move,&dest,&CopyControl::default(),&journal,Some(&review));
        assert!(results[0].1.is_err());
        assert_eq!(fs::read(&occupied).unwrap(), b"changed after review");
        assert!(src.join("other").exists() && !dest.join("app/other").exists());
        assert_eq!(zone.items(), &[fs::canonicalize(src).unwrap()]);
    }

    #[test]
    fn replacement_only_targets_the_collisions_that_were_reviewed() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("target");
        fs::create_dir(&target).unwrap();
        let journal = crate::operation_journal::OperationJournal::open(temp.path().join("audit")).unwrap();
        let mut zone = DropZone::default();
        for index in 0..7 {
            let name = format!("{index}.txt");
            let source = temp.path().join(&name);
            fs::write(&source,"incoming").unwrap();
            zone.add(&source).unwrap();
            if index < 5 { fs::write(target.join(&name),"old").unwrap(); }
        }
        let reviewed = zone.conflict_details(&target,usize::MAX);
        assert!(reviewed.iter().all(|c| c.source_size.is_some()));
        assert_eq!(reviewed.len(),5);
        // 0 is unchanged, 1–4 changed (including the fifth, collapsed row),
        // 5 appeared late, 6 is a new file. Only 0 and 6 may be planned.
        fs::write(&reviewed[4].source,"edited incoming file after review").unwrap();
        for index in [1,2,3,5] {
            fs::write(target.join(format!("{index}.txt")),"someone else's edit").unwrap();
        }
        // Inspect preflight without performing any replacements.
        let approved: std::collections::HashMap<_, _> =
            reviewed.iter().map(|row| (row.source.as_path(), row)).collect();
        for source in zone.items() {
            let destination = target.join(source.file_name().unwrap());
            let mut plans = Vec::new();
            let result = plan_merge(Action::Copy, source, &destination, Some(&approved),
                &CopyControl::default(), &mut plans, 0);
            let name = source.file_name().unwrap().to_string_lossy();
            assert_eq!(result.is_ok(), name == "0.txt" || name == "6.txt", "{name}");
        }
        assert!(journal.recent(10).unwrap().is_empty());
        assert_eq!(zone.items().len(),7);
        assert_eq!(fs::read_to_string(target.join("0.txt")).unwrap(),"old");
        assert!(!target.join("6.txt").exists());
        assert_eq!(fs::read_to_string(target.join("4.txt")).unwrap(),"old");
    }

    #[test]
    fn conflict_details_compare_sizes_and_dates() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("new.txt");
        let target = temp.path().join("t");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("new.txt"), b"old").unwrap();
        fs::write(&source, b"newer text").unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        fs::File::options().write(true).open(target.join("new.txt")).unwrap().set_modified(old).unwrap();
        let mut zone = DropZone::default();
        zone.add(&source).unwrap();
        let details = zone.conflict_details(&target, 4);
        assert_eq!(details.len(), 1);
        assert_eq!(details[0].source_size, Some(10));
        assert_eq!(details[0].existing_size, Some(3));
        assert_eq!(details[0].incoming_newer(), Some(true));
    }

    #[test]
    fn audited_queue_reports_processed_items_and_current_path() {
        let temp = tempfile::tempdir().unwrap();
        let journal = crate::operation_journal::OperationJournal::open(temp.path().join("jobs.sqlite")).unwrap();
        let mut queue = OperationQueue::default();
        let mut last = PathBuf::new();
        for name in ["a", "b"] {
            let source = temp.path().join(name);
            let destination = temp.path().join(format!("copy-{name}"));
            fs::write(&source, b"data").unwrap();
            queue.submit(Plan::prepare(Action::Copy, &source, Some(&destination)).unwrap());
            last = source;
        }
        let control = CopyControl::default();
        assert!(queue.run_all_audited(&control, &journal).iter().all(|(_, r)| r.is_ok()));
        let progress = control.progress();
        assert_eq!(progress.processed, 2);
        assert_eq!(progress.total, 2);
        assert!(crate::path_utils::same_place(progress.source.as_ref().unwrap(), &last));
        assert_eq!(control.fraction(), Some(1.0));
    }

    #[test]
    fn batch_byte_progress_includes_completed_and_current_items() {
        let control = CopyControl::default();
        const MIB: u64 = 1 << 20;
        control.begin_batch(13);
        control.set_batch_total_bytes(5288 * MIB);
        for size in [2400, 2300] {
            control.set_total_bytes(size * MIB);
            control.add_copied_bytes(size * MIB);
            control.finish_item();
        }
        let between = control.progress();
        assert_eq!((between.item_bytes, between.item_total), (0, 0));
        control.set_total_bytes(588 * MIB);
        control.add_copied_bytes(441 * MIB);
        let third = control.progress();
        assert_eq!((third.processed, third.total), (2, 13));
        assert_eq!((third.item_bytes, third.item_total), (441 * MIB, 588 * MIB));
        assert_eq!(third.batch_bytes, 5141 * MIB);
        assert_eq!(third.batch_total_bytes, 5288 * MIB);
        assert_eq!(third.fraction(), Some(5141. / 5288.));
        assert_eq!(control.bytes_copied(), 5141 * MIB);
        control.begin_archive(Path::new("next.zip"), 100);
        control.add_copied_bytes(10);
        assert_eq!(control.progress().item_bytes, 10);
        assert_eq!(control.fraction(), Some(0.1));
    }

    #[test]
    fn repeated_mixed_batches_reset_progress_and_preserve_sources() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("данные");
        fs::create_dir(&src).unwrap();
        let single = temp.path().join("single");
        fs::write(&single, b"abc").unwrap();
        let control = CopyControl::default();
        let mut queue = OperationQueue::default();
        let mut total = 3u64;
        for round in 1..=4 {
            for i in 0..32 {
                let bytes = vec![i as u8; round * i];
                total += bytes.len() as u64;
                fs::write(src.join(format!("{round}-{i}")), bytes).unwrap();
            }
            let out = temp.path().join(format!("out-{round}"));
            let file = temp.path().join(format!("file-{round}"));
            queue.submit(Plan::prepare(Action::Copy, &src, Some(&out)).unwrap());
            queue.submit(Plan::prepare(Action::Copy, &single, Some(&file)).unwrap());
            let results = queue.run_all_with_control(&control);
            assert_eq!(results.len(), 2);
            for (_, result) in results { result.unwrap(); }
            let progress = control.progress();
            assert_eq!((progress.batch_bytes, progress.batch_total_bytes), (total, total));
            assert_eq!(fs::read(file).unwrap(), b"abc");
            assert_eq!(fs::read(&single).unwrap(), b"abc");
            for entry in fs::read_dir(&src).unwrap() {
                let entry = entry.unwrap();
                assert_eq!(fs::read(out.join(entry.file_name())).unwrap(), fs::read(entry.path()).unwrap());
            }
            assert_eq!(fs::read_dir(out).unwrap().count(), round * 32);
        }
    }

    #[test]
    fn mixed_file_and_folder_batch_has_one_cumulative_byte_total() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("folder");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("inside"), b"12345").unwrap();
        let file = temp.path().join("single");
        fs::write(&file, b"123").unwrap();
        let mut queue = OperationQueue::default();
        queue.submit(Plan::prepare(Action::Copy, &file, Some(&temp.path().join("copy-single"))).unwrap());
        queue.submit(Plan::prepare(Action::Copy, &dir, Some(&temp.path().join("copy-folder"))).unwrap());
        let control = CopyControl::default();
        assert!(queue.run_all_with_control(&control).iter().all(|(_, result)| result.is_ok()));
        let progress = control.progress();
        assert_eq!(progress.batch_bytes, 8);
        assert_eq!(progress.batch_total_bytes, 8);
        assert_eq!(progress.fraction(), Some(1.0));
    }

    #[test]
    fn fraction_weighs_finished_items_and_the_current_bytes() {
        let control = CopyControl::default();
        assert_eq!(control.fraction(), None);
        control.begin_batch(4);
        control.finish_item();
        control.item_start.store(control.bytes_copied(), Ordering::Relaxed);
        control.set_total_bytes(100);
        control.copied_bytes.fetch_add(50, Ordering::Relaxed);
        // One of four done, half of the second: 1.5 / 4.
        assert_eq!(control.fraction(), Some(0.375));
    }

    #[test]
    fn finishing_an_item_never_counts_its_bytes_twice() {
        let control = CopyControl::default();
        control.begin_batch(2);
        control.set_total_bytes(100);
        control.add_copied_bytes(100);
        assert_eq!(control.fraction(), Some(0.5));
        control.finish_item();
        assert_eq!(control.fraction(), Some(0.5));
        control.begin_batch(2);
        assert_eq!(control.fraction(), Some(0.0));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "set PAPKA_TEST_OTHER_VOLUME to a temporary folder on a second drive"]
    fn cross_drive_file_requires_verified_transfer() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir_in(std::env::var_os("PAPKA_TEST_OTHER_VOLUME").unwrap()).unwrap();
        let source = first.path().join("source.txt");
        let dest = second.path().join("dest.txt");
        fs::write(&source, b"original").unwrap();
        let error = safe_rename(&source, &dest).unwrap_err();
        assert!(is_cross_volume_error(&error), "{error}");
        assert_eq!(fs::read(source).unwrap(), b"original");
        assert!(!dest.exists());
    }

    #[test]
    fn cross_volume_fallback_requires_windows_error_17() {
        assert_eq!(super::is_cross_volume_error(&io::Error::from_raw_os_error(17)), cfg!(windows));
        for code in [5, 18, 32, 80, 183] {
            assert!(!super::is_cross_volume_error(&io::Error::from_raw_os_error(code)));
        }
    }
    #[test]
    fn recycle_undo_requires_executor_lock_and_a_valid_journal_then_can_retry() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("report.txt");
        fs::write(&path, b"original").unwrap();
        let receipt = Plan::prepare(Action::Recycle, &path, None).unwrap().execute().unwrap();
        assert!(receipt.can_undo());
        let db = temp.path().join("jobs.sqlite");
        let journal = crate::operation_journal::OperationJournal::open(&db).unwrap();
        let other_window = crate::operation_journal::OperationJournal::open(&db).unwrap();
        let guard = other_window.lock_executor().unwrap();
        let queue = OperationQueue::default();
        assert!(queue.undo_completed_audited(&receipt, &journal).is_err());
        assert!(!path.exists());
        drop(guard);
        fs::write(&db, b"corrupt sqlite").unwrap();
        assert!(queue.undo_completed_audited(&receipt, &journal).is_err());
        assert!(!path.exists());
        fs::remove_file(&db).unwrap();
        let journal = crate::operation_journal::OperationJournal::open(&db).unwrap();
        let outcome = queue.undo_completed_audited(&receipt, &journal).unwrap();
        assert!(crate::path_utils::same_place(outcome.restored_path.as_ref().unwrap(), &path));
        assert_eq!(fs::read(&path).unwrap(), b"original");
        let conn = rusqlite::Connection::open(db).unwrap();
        let (action, status, source, destination): (String, String, String, String) = conn.query_row(
            "SELECT action,status,source,destination FROM operation_jobs ORDER BY id DESC LIMIT 1", [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        ).unwrap();
        assert_eq!(action, "undo_recycle");
        assert_eq!(status, "done");
        assert!(crate::path_utils::same_place(Path::new(&destination), &receipt.source));
        assert!(!source.is_empty());
    }

    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn copied_folder_undo_refuses_new_children() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let target = temp.path().join("copy");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("file.txt"), b"original").unwrap();
        let receipt = Plan::prepare(Action::Copy, &source, Some(&target)).unwrap().execute().unwrap();
        fs::write(target.join("new work.txt"), b"preserve").unwrap();
        assert!(receipt.undo().is_err());
        assert_eq!(fs::read(target.join("new work.txt")).unwrap(), b"preserve");
    }

    #[test]
    fn unchanged_copy_can_be_undone_through_audited_queue() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("source.txt");
        let dst = temp.path().join("copy.txt");
        fs::write(&src, b"original").unwrap();
        let journal = crate::operation_journal::OperationJournal::open(temp.path().join("jobs.sqlite")).unwrap();
        let mut queue = OperationQueue::default();
        queue.submit(Plan::prepare(Action::Copy, &src, Some(&dst)).unwrap());
        let receipt = queue.run_all_audited(&CopyControl::default(), &journal).remove(0).1.unwrap();
        OperationQueue::default().undo_completed_audited(&receipt, &journal).unwrap();
        assert!(!dst.exists());
        assert_eq!(fs::read(src).unwrap(), b"original");
    }

    #[test]
    fn undo_copy_refuses_external_edit() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("source.txt");
        let dst = temp.path().join("copy.txt");
        fs::write(&src, b"original").unwrap();
        let receipt = Plan::prepare(Action::Copy, &src, Some(&dst)).unwrap().execute().unwrap();
        fs::write(&dst, b"new work must survive").unwrap();
        assert!(receipt.undo().is_err());
        assert_eq!(fs::read(dst).unwrap(), b"new work must survive");
    }

    #[test]
    fn unchanged_new_folder_can_be_undone() {
        let temp = tempfile::tempdir().unwrap();
        let dst = temp.path().join("new folder");
        let receipt = Plan::prepare(Action::CreateFolder, temp.path(), Some(&dst)).unwrap().execute().unwrap();
        receipt.undo().unwrap();
        assert!(!dst.exists());
    }

    #[test]
    fn undo_new_folder_refuses_new_children() {
        let temp = tempfile::tempdir().unwrap();
        let dst = temp.path().join("new folder");
        let receipt = Plan::prepare(Action::CreateFolder, temp.path(), Some(&dst)).unwrap().execute().unwrap();
        fs::write(dst.join("new document.txt"), b"new work").unwrap();
        assert!(receipt.undo().is_err());
        assert_eq!(fs::read(dst.join("new document.txt")).unwrap(), b"new work");
    }

    #[test]
    fn recycle_receipt_restores_exact_original_not_newest_path() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("report.txt");
        fs::write(&src, b"old report").unwrap();
        let original = Plan::prepare(Action::Recycle, &src, None).unwrap().execute().unwrap();
        fs::write(&src, b"new report").unwrap();
        let newer = Plan::prepare(Action::Recycle, &src, None).unwrap().execute().unwrap();
        original.undo().unwrap();
        assert_eq!(fs::read(&src).unwrap(), b"old report");
        fs::remove_file(&src).unwrap();
        newer.undo().unwrap();
        assert_eq!(fs::read(&src).unwrap(), b"new report");
    }

    #[test]
    fn zone_remembers_which_items_are_folders() {
        let dir = tempfile::tempdir().unwrap();
        let (folder, file) = (dir.path().join("d"), dir.path().join("f.txt"));
        fs::create_dir(&folder).unwrap();
        fs::write(&file, b"x").unwrap();
        let mut zone = DropZone::default();
        zone.add(&folder).unwrap();
        zone.add(&file).unwrap();
        assert!(zone.is_folder(&zone.items()[0]));
        assert!(!zone.is_folder(&zone.items()[1]));
        zone.clear();
        assert!(!zone.is_folder(&crate::path_utils::canonical(&folder).unwrap()));
    }

    #[test]
    fn zone_reports_and_drops_conflicts() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("src");
        let target = tmp.path().join("dst");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(&target).unwrap();
        fs::write(source.join("a.txt"), b"a").unwrap();
        fs::write(source.join("b.txt"), b"b").unwrap();
        fs::write(target.join("a.txt"), b"old").unwrap();
        let mut zone = DropZone::default();
        zone.add(&source.join("a.txt")).unwrap();
        zone.add(&source.join("b.txt")).unwrap();
        let conflicts = zone.conflicts_in(&target);
        assert_eq!(conflicts.len(), 1);
        assert!(conflicts[0].ends_with("a.txt"));
        zone.remove(&conflicts);
        assert_eq!(zone.items().len(), 1);
        assert!(zone.items()[0].ends_with("b.txt"));
    }

    #[test]
    fn free_destination_numbers_copies() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("отчёт.pdf"), b"1").unwrap();
        fs::write(tmp.path().join("отчёт (2).pdf"), b"2").unwrap();
        assert_eq!(free_destination(tmp.path(), Path::new("отчёт.pdf"), &[]), tmp.path().join("отчёт (3).pdf"));
        assert_eq!(free_destination(tmp.path(), Path::new("новый.txt"), &[]), tmp.path().join("новый.txt"));
        let reserved = vec![tmp.path().join("отчёт (3).pdf")];
        assert_eq!(free_destination(tmp.path(), Path::new("отчёт.pdf"), &reserved), tmp.path().join("отчёт (4).pdf"));
        fs::create_dir(tmp.path().join("Папка")).unwrap();
        assert_eq!(free_destination(tmp.path(), Path::new("Папка"), &[]), tmp.path().join("Папка (2)"));
    }

    #[test]
    fn new_directory_is_queued_and_never_overwrites() {
        let temp = tempfile::tempdir().unwrap();
        let new_folder = temp.path().join("Проект_01");
        let plan = Plan::prepare(Action::CreateFolder, temp.path(), Some(&new_folder)).unwrap();
        let mut queue = OperationQueue::default();
        queue.submit(plan);
        assert!(queue.run_all()[0].1.is_ok());
        assert!(new_folder.is_dir());
        assert!(Plan::prepare(Action::CreateFolder, temp.path(), Some(&new_folder)).is_err());
    }

    #[test]
    fn new_document_keeps_template_bytes_and_never_replaces() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("new.docx");
        let data: Arc<[u8]> = Arc::from([1, 2, 3, 255]);
        let plan = Plan::prepare_new_document(temp.path(), &file, data.clone()).unwrap();
        let receipt = plan.execute().unwrap();
        assert_eq!(fs::read(&file).unwrap(), &*data);
        assert!(receipt.can_undo());
        assert!(Plan::prepare_new_document(temp.path(), &file, data).is_err());
    }

    #[test]
    fn new_file_is_created_empty_and_undone_while_unchanged() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("Новый документ.txt");
        let receipt = Plan::prepare(Action::CreateFile, temp.path(), Some(&file)).unwrap().execute().unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"");
        assert!(receipt.can_undo());
        assert!(Plan::prepare(Action::CreateFile, temp.path(), Some(&file)).is_err());
        fs::write(&file, b"typed").unwrap();
        assert!(receipt.undo().is_err());
        assert!(file.exists());
        assert!(validate_leaf_name("CON.txt").is_err());
        assert!(validate_leaf_name("bad/name").is_err());
        assert!(validate_leaf_name("bad\\\\name").is_err());
        assert!(validate_leaf_name("Новая папка").is_ok());
    }

    #[test]
    fn copy_never_overwrites_existing_file() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        fs::write(&a, b"source").unwrap();
        fs::write(&b, b"existing").unwrap();
        assert!(Plan::prepare(Action::Copy, &a, Some(&b)).is_err());
        assert_eq!(fs::read(&b).unwrap(), b"existing");
    }
    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn move_and_undo() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        fs::write(&a, b"content").unwrap();
        let receipt = Plan::prepare(Action::Move, &a, Some(&b)).unwrap().execute().unwrap();
        assert!(b.exists());
        OperationQueue::default().undo_completed(&receipt).unwrap();
        assert!(a.exists());
        assert!(!b.exists());
    }
    #[test]
    fn cannot_move_directory_into_itself() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("d")).unwrap();
        fs::create_dir(tmp.path().join("d").join("sub")).unwrap();
        assert!(Plan::prepare(Action::Move, &tmp.path().join("d"), Some(&tmp.path().join("d").join("sub").join("nested"))).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn symlink_source_is_rejected_before_canonicalization() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let original = tmp.path().join("original");
        let link = tmp.path().join("link");
        fs::write(&original, b"preserve").unwrap();
        symlink(&original, &link).unwrap();
        assert!(Plan::prepare(Action::Recycle, &link, None).is_err());
        assert_eq!(fs::read(&original).unwrap(), b"preserve");
    }

    #[test]
    fn copying_can_be_cancelled_before_publishing() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("source.bin");
        let dst = temp.path().join("destination.bin");
        fs::write(&src, vec![42; 1024]).unwrap();
        let plan = Plan::prepare(Action::Copy, &src, Some(&dst)).unwrap();
        let control = CopyControl::default();
        control.cancel();
        assert!(plan.execute_with_control(&control).is_err());
        assert!(!dst.exists());
        assert!(src.exists());
    }

    #[test]
    fn copy_creates_complete_file_with_original_modified_time() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("original.bin");
        let dest = tmp.path().join("copied.bin");
        fs::write(&source, b"full original contents").unwrap();
        let time = fs::metadata(&source).unwrap().modified().unwrap();
        let receipt = Plan::prepare(Action::Copy, &source, Some(&dest))
            .unwrap().execute().unwrap();
        assert_eq!(receipt.action, Action::Copy);
        assert!(!receipt.content_verified);
        assert_eq!(fs::read(&dest).unwrap(), b"full original contents");
        assert_eq!(fs::metadata(&dest).unwrap().modified().unwrap(), time);
        let left = fs::read_dir(tmp.path()).unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
            .collect::<Vec<_>>();
        assert_eq!(left.len(), 2, "No temporary copies should be left behind");
    }

    #[test]
    fn copy_collision_at_publish_time_leaves_existing_destination_intact() {
        // The real copy is atomically published by persist_noclobber; this
        // test verifies that the same primitive refuses to replace a file.
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("owned.txt");
        fs::write(&dest, b"keep me").unwrap();
        let mut staging = Builder::new().prefix(".filemanager-copy-")
            .suffix(".fm-partial").tempfile_in(tmp.path()).unwrap();
        staging.as_file_mut().write_all(b"new text").unwrap();
        assert!(staging.persist_noclobber(&dest).is_err());
        assert_eq!(fs::read(dest).unwrap(), b"keep me");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn undo_refuses_target_modified_after_rename() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("first.txt");
        let target = temp.path().join("second.txt");
        fs::write(&source, b"before").unwrap();
        let receipt = Plan::prepare(Action::Rename, &source, Some(&target))
            .unwrap().execute().unwrap();
        fs::write(&target, b"modified content with different length").unwrap();
        let queue = OperationQueue::default();
        assert!(queue.undo_completed(&receipt).is_err());
        assert!(!source.exists());
        assert!(target.exists());
    }

    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn audited_undo_records_reversal_without_replaying_or_overwriting() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("old.txt");
        let dest = temp.path().join("new.txt");
        fs::write(&src, b"original").unwrap();
        let journal = crate::operation_journal::OperationJournal::open(
            temp.path().join("operation-queue.sqlite3")
        ).unwrap();
        let mut queue = OperationQueue::default();
        queue.submit(Plan::prepare(Action::Rename, &src, Some(&dest)).unwrap());
        let receipt = queue.run_all_audited(&CopyControl::default(), &journal)
            .remove(0).1.unwrap();
        assert!(dest.exists());
        OperationQueue::default().undo_completed_audited(&receipt, &journal).unwrap();
        assert!(src.exists());
        assert!(!dest.exists());
        assert!(journal.unresolved(10).unwrap().is_empty());
    }

    #[test]
    fn competing_audited_executor_refuses_mutation_until_lock_is_released() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("jobs.sqlite3");
        let journal = crate::operation_journal::OperationJournal::open(&db).unwrap();
        let second_window = crate::operation_journal::OperationJournal::open(&db).unwrap();
        let src = tmp.path().join("document.txt");
        let dst = tmp.path().join("copy.txt");
        fs::write(&src, b"keep original").unwrap();

        // Simulate a running operation in another window or process.
        let first_guard = journal.lock_executor().unwrap();
        let mut queue = OperationQueue::default();
        queue.submit(Plan::prepare(Action::Copy, &src, Some(&dst)).unwrap());
        let blocked = queue.run_all_audited(&CopyControl::default(), &second_window);
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].1.as_ref().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        assert!(!dst.exists(), "No filesystem changes while another executor is active");
        assert_eq!(fs::read(&src).unwrap(), b"keep original");
        drop(first_guard);

        // A fresh user action may be submitted after a lock is released;
        // interrupted jobs are never silently replayed.
        let mut next_queue = OperationQueue::default();
        next_queue.submit(Plan::prepare(Action::Copy, &src, Some(&dst)).unwrap());
        assert!(next_queue.run_all_audited(&CopyControl::default(), &second_window)[0].1.is_ok());
        assert_eq!(fs::read(dst).unwrap(), b"keep original");
    }

    #[test]
    fn journal_failure_never_starts_file_mutation() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("a.txt");
        let destination = temp.path().join("b.txt");
        fs::write(&source, b"must stay untouched").unwrap();
        let db = temp.path().join("audit.sqlite");
        let journal = crate::operation_journal::OperationJournal::open(&db).unwrap();
        // Simulate corrupt SQLite storage before the operation begins.
        fs::remove_file(&db).unwrap();
        fs::write(&db, b"not a sqlite database").unwrap();
        let mut queue = OperationQueue::default();
        queue.submit(Plan::prepare(Action::Copy, &source, Some(&destination)).unwrap());
        let outcome = queue.run_all_audited(&CopyControl::default(), &journal);
        assert!(outcome[0].1.is_err());
        assert_eq!(fs::read(&source).unwrap(), b"must stay untouched");
        assert!(!destination.exists());
    }

    #[test]
    fn audited_queue_records_copy_and_writes_no_previous_versions() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.txt");
        let dest = temp.path().join("copy.txt");
        fs::write(&source, b"recorded bytes").unwrap();
        let journal_path = temp.path().join("audit.sqlite");
        let journal = crate::operation_journal::OperationJournal::open(&journal_path).unwrap();
        let plan = Plan::prepare(Action::Copy, &source, Some(&dest)).unwrap();
        let mut queue = OperationQueue::default();
        queue.submit(plan);
        assert!(queue.run_all_audited(&CopyControl::default(), &journal)[0].1.is_ok());
        assert_eq!(fs::read(&dest).unwrap(), b"recorded bytes");
        assert_eq!(journal.mark_interrupted().unwrap(), 0);
    }

    #[test]
    fn changed_directory_cannot_be_approved_from_an_old_row() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("РД");
        fs::create_dir(&path).unwrap();
        let mut listed = crate::browser::scan_directory(root.path(), 8).unwrap().entries.remove(0);
        assert!(Plan::prepare_listed_removal(&listed).unwrap().is_some());
        listed.modified = Some(std::time::UNIX_EPOCH);
        assert!(Plan::prepare_listed_removal(&listed).unwrap().is_none());
        assert!(Plan::prepare_listed_rename(&listed, &root.path().join("new")).unwrap().is_none());
    }

    #[test]
    fn delete_preflight_is_bound_to_the_selected_row() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("A.dwg");
        fs::write(&path, "original").unwrap();
        let listed = crate::browser::scan_directory(dir.path(), 2).unwrap().entries.remove(0);
        let initial = Plan::prepare_listed_removal(&listed).unwrap().unwrap();
        assert!(matches!(initial.action, Action::Delete | Action::Recycle));
        let mut stale = listed.clone();
        stale.modified = None;
        assert!(listed.modified.is_some());
        assert!(Plan::prepare_listed_removal(&stale).unwrap().is_none());
        fs::write(&path, "different contents").unwrap();
        assert!(Plan::prepare_listed_removal(&listed).unwrap().is_none());
        assert_eq!(fs::read_to_string(&path).unwrap(), "different contents");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn inline_rename_preflight_rejects_a_change_since_the_listing() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("Ведомость.dwg");
        let dest = tmp.path().join("Архив.dwg");
        fs::write(&path,"old").unwrap();
        let listed = crate::browser::scan_directory(tmp.path(),10).unwrap().entries.remove(0);
        assert!(Plan::prepare_listed_rename(&listed,&dest).unwrap().is_some());
        // Simulate a same-size edit without relying on filesystem time granularity.
        let mut older = listed.clone();
        older.modified = Some(std::time::UNIX_EPOCH);
        assert!(Plan::prepare_listed_rename(&older,&dest).unwrap().is_none());
        fs::write(&path,"replacement").unwrap();
        assert!(Plan::prepare_listed_rename(&listed,&dest).unwrap().is_none());
        fs::rename(&path,tmp.path().join("second.dwg")).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(Plan::prepare_listed_rename(&listed,&dest).unwrap().is_none());
        let now = crate::browser::scan_directory(tmp.path(),10).unwrap();
        let folder = now.entries.iter().find(|e| e.is_directory).unwrap();
        assert!(Plan::prepare_listed_rename(folder,&dest).unwrap().is_some());
        assert!(path.is_dir() && !dest.exists());
    }

    #[test]
    fn queue_refuses_source_replaced_after_preparation() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source.txt");
        let dest = tmp.path().join("dest.txt");
        fs::write(&source, b"old contents").unwrap();
        let original_plan = Plan::prepare(Action::Copy, &source, Some(&dest)).unwrap();

        fs::remove_file(&source).unwrap();
        fs::write(&source, b"replacement with different length").unwrap();

        let mut queue = OperationQueue::default();
        queue.submit(original_plan);
        let results = queue.run_all();
        assert!(results[0].1.is_err());
        assert!(!dest.exists());
        assert_eq!(fs::read(source).unwrap(), b"replacement with different length");
    }

    #[test]
    fn queued_recycle_rejects_changed_source() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("disposable.txt");
        fs::write(&source, b"before").unwrap();
        let queued = Plan::prepare(Action::Recycle, &source, None).unwrap();
        fs::write(&source, b"new content to protect").unwrap();
        let mut queue = OperationQueue::default();
        queue.submit(queued);
        assert!(queue.run_all()[0].1.is_err());
        assert!(source.exists());
    }

    #[test]
    fn collision_between_preparation_and_execution_is_safe() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("source.txt");
        let dst = tmp.path().join("destination.txt");
        fs::write(&src, b"original contents").unwrap();
        let mut queue = OperationQueue::default();
        queue.submit(Plan::prepare(Action::Copy, &src, Some(&dst)).unwrap());
        // An external program creates the destination after our preflight.
        fs::write(&dst, b"another user's file").unwrap();
        let result = queue.run_all();
        assert!(result[0].1.is_err());
        assert_eq!(fs::read(&dst).unwrap(), b"another user's file");
        assert_eq!(fs::read(&src).unwrap(), b"original contents");
    }

    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn move_never_replaces_destination_created_after_preflight() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("a.txt");
        let dst = tmp.path().join("b.txt");
        fs::write(&src, b"original").unwrap();
        let mut queue = OperationQueue::default();
        queue.submit(Plan::prepare(Action::Move, &src, Some(&dst)).unwrap());
        fs::write(&dst, b"existing").unwrap();
        let result = queue.run_all();
        assert!(result[0].1.is_err());
        assert_eq!(fs::read(&dst).unwrap(), b"existing");
        assert_eq!(fs::read(&src).unwrap(), b"original");
    }

    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn drop_zone_move_is_audited_and_one_item_can_be_undone() {
        let tmp = tempfile::tempdir().unwrap();
        let source_dir = tmp.path().join("source");
        let target_dir = tmp.path().join("target");
        fs::create_dir(&source_dir).unwrap();
        fs::create_dir(&target_dir).unwrap();
        let original = source_dir.join("project.txt");
        let target = target_dir.join("project.txt");
        fs::write(&original, b"preserve this document").unwrap();
        let journal = crate::operation_journal::OperationJournal::open(
            tmp.path().join("jobs.sqlite3")
        ).unwrap();
        let mut zone = DropZone::default();
        zone.add(&original).unwrap();

        let mut outcomes = zone.move_to_audited(&target_dir, &CopyControl::default(), &journal);
        let receipt = outcomes.remove(0).1.unwrap();
        assert_eq!(receipt.action, Action::Move);
        assert_eq!(fs::read(&target).unwrap(), b"preserve this document");
        assert!(!original.exists());
        assert!(zone.items().is_empty());
        assert!(journal.unresolved(10).unwrap().is_empty());

        OperationQueue::default().undo_completed_audited(&receipt, &journal).unwrap();
        assert_eq!(fs::read(&original).unwrap(), b"preserve this document");
        assert!(!target.exists());
        assert!(journal.unresolved(10).unwrap().is_empty());
    }

    #[test]
    fn staged_move_collision_preserves_both_files_and_keeps_failed_item() {
        let tmp = tempfile::tempdir().unwrap();
        let source_dir = tmp.path().join("source");
        let target_dir = tmp.path().join("target");
        fs::create_dir(&source_dir).unwrap();
        fs::create_dir(&target_dir).unwrap();
        let original = source_dir.join("same.txt");
        let target = target_dir.join("same.txt");
        fs::write(&original, b"original").unwrap();
        fs::write(&target, b"do not overwrite").unwrap();
        let journal = crate::operation_journal::OperationJournal::open(
            tmp.path().join("jobs.sqlite3")
        ).unwrap();
        let mut zone = DropZone::default();
        zone.add(&original).unwrap();
        let result = zone.move_to_audited(&target_dir, &CopyControl::default(), &journal);
        assert!(result[0].1.is_err());
        assert_eq!(fs::read(&original).unwrap(), b"original");
        assert_eq!(fs::read(&target).unwrap(), b"do not overwrite");
        assert_eq!(zone.items(), &[fs::canonicalize(&original).unwrap()]);
    }

    #[test]
    fn staged_move_refuses_to_run_without_writable_journal() {
        let tmp = tempfile::tempdir().unwrap();
        let original = tmp.path().join("source.txt");
        let target_dir = tmp.path().join("target");
        fs::create_dir(&target_dir).unwrap();
        fs::write(&original, b"safe").unwrap();
        let db = tmp.path().join("jobs.sqlite3");
        let journal = crate::operation_journal::OperationJournal::open(&db).unwrap();
        fs::remove_file(&db).unwrap();
        fs::write(&db, b"invalid sqlite bytes").unwrap();
        let mut zone = DropZone::default();
        zone.add(&original).unwrap();
        let results = zone.move_to_audited(&target_dir, &CopyControl::default(), &journal);
        assert!(results[0].1.is_err());
        assert_eq!(fs::read(&original).unwrap(), b"safe");
        assert!(!target_dir.join("source.txt").exists());
        assert_eq!(zone.items().len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn drop_zone_refuses_symlinks_without_following_the_target() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let original = tmp.path().join("real.txt");
        let link = tmp.path().join("shortcut.txt");
        fs::write(&original, b"important").unwrap();
        symlink(&original, &link).unwrap();

        let mut zone = DropZone::default();
        assert!(zone.add(&link).is_err());
        assert!(zone.items().is_empty());
        assert_eq!(fs::read(original).unwrap(), b"important");
    }

    #[test]
    fn copy_source_handle_must_match_original_preflight_stamp() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source.txt");
        let destination = tmp.path().join("destination.txt");
        fs::write(&source, b"initial contents").unwrap();
        let original = Plan::prepare(Action::Copy, &source, Some(&destination)).unwrap();
        fs::write(&source, b"external edit with new size").unwrap();
        let opened = fs::File::open(&source).unwrap();
        assert_ne!(SourceStamp::read(&opened.metadata().unwrap()), original.stamp);
        assert!(original.execute().is_err());
        assert!(!destination.exists());
    }

    #[test]
    fn drop_zone_does_not_erase_on_copy_error() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a");
        fs::write(&path, b"a").unwrap();
        let mut zone = DropZone::default();
        zone.add(&path).unwrap();
        let results = zone.copy_to(tmp.path());
        assert!(results[0].1.is_err());
        assert_eq!(zone.items().len(), 1);
    }

    #[test]
    fn drop_zone_partial_copy_failure_preserves_sources_and_successful_output() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("target");
        fs::create_dir(&target).unwrap();
        let blocked = tmp.path().join("blocked.txt");
        let copied = tmp.path().join("copied.txt");
        fs::write(&blocked, b"source blocked").unwrap();
        fs::write(&copied, b"copy me").unwrap();
        fs::write(target.join("blocked.txt"), b"keep existing").unwrap();

        let mut zone = DropZone::default();
        zone.add(&blocked).unwrap();
        zone.add(&copied).unwrap();
        // DropZone stores canonical source names (verbatim paths on Windows).
        let blocked = fs::canonicalize(blocked).unwrap();
        let copied = fs::canonicalize(copied).unwrap();
        let results = zone.copy_to(&target);

        assert_eq!(results.len(), 2);
        assert!(results.iter().find(|(path, _)| path == &blocked).unwrap().1.is_err());
        assert!(results.iter().find(|(path, _)| path == &copied).unwrap().1.is_ok());
        assert_eq!(fs::read(target.join("blocked.txt")).unwrap(), b"keep existing");
        assert_eq!(fs::read(target.join("copied.txt")).unwrap(), b"copy me");
        assert_eq!(zone.items(), std::slice::from_ref(&blocked));
        assert_eq!(fs::read(&blocked).unwrap(), b"source blocked");
        assert_eq!(fs::read(&copied).unwrap(), b"copy me");

        // Resolve the conflict without overwriting the existing destination.
        fs::rename(target.join("blocked.txt"), target.join("kept.txt")).unwrap();
        let retry = zone.copy_to(&target);
        assert_eq!(retry.len(), 1);
        assert_eq!(retry[0].0, blocked);
        assert!(retry[0].1.is_ok());
        assert!(zone.items().is_empty());
        assert_eq!(fs::read(target.join("blocked.txt")).unwrap(), b"source blocked");
        assert_eq!(fs::read(target.join("kept.txt")).unwrap(), b"keep existing");
        assert_eq!(fs::read(target.join("copied.txt")).unwrap(), b"copy me");
    }

    #[test]
    fn permanent_delete_removes_files_and_folders_without_undo() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("report.docx");
        let folder = tmp.path().join("old");
        fs::write(&file, b"x").unwrap();
        fs::create_dir_all(folder.join("inner")).unwrap();
        fs::write(folder.join("inner/a.txt"), b"a").unwrap();
        for path in [&file, &folder] {
            let receipt = Plan::prepare(Action::Delete, path, None).unwrap().execute().unwrap();
            assert!(!path.exists());
            assert!(!receipt.can_undo());
        }
        assert!(Plan::prepare(Action::Delete, &file, Some(&folder)).is_err());
    }

    #[test]
    fn permanent_delete_refuses_a_file_changed_after_confirmation() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("report.docx");
        fs::write(&file, b"x").unwrap();
        let plan = Plan::prepare(Action::Delete, &file, None).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&file, b"changed content").unwrap();
        assert!(plan.execute().is_err());
        assert!(file.exists());
    }

    #[test]
    fn pause_holds_the_copy_until_resumed_or_cancelled() {
        let control = std::sync::Arc::new(CopyControl::default());
        control.set_paused(true);
        let worker = std::sync::Arc::clone(&control);
        let started = std::time::Instant::now();
        let handle = std::thread::spawn(move || worker.check());
        std::thread::sleep(std::time::Duration::from_millis(250));
        assert!(!handle.is_finished());
        control.set_paused(false);
        assert!(handle.join().unwrap().is_ok());
        assert!(started.elapsed() >= std::time::Duration::from_millis(250));
        control.set_paused(true);
        control.cancel();
        assert!(control.check().is_err());
    }

#[cfg(test)]
mod parallel_transfer_tests {
    use super::*;
    #[test]
    fn independent_move_and_delete_finish_while_copy_is_paused_and_cancel_is_local() {
        let temp=tempfile::tempdir().unwrap();
        let a=temp.path().join("a.txt");let b=temp.path().join("b.txt");
        fs::write(&a,b"first").unwrap();fs::write(&b,b"second").unwrap();
        let out=temp.path().join("out");fs::create_dir(&out).unwrap();
        let journal=crate::operation_journal::OperationJournal::open(temp.path().join("audit.sqlite")).unwrap();
        let session=Arc::new(journal.parallel_session().unwrap());
        let control=Arc::new(CopyControl::default());control.set_paused(true);
        let worker_session=session.clone();let worker_control=control.clone();
        let plan=Plan::prepare(Action::Copy,&a,Some(&out.join("a.txt"))).unwrap();
        let worker=std::thread::spawn(move||{
            let mut queue=OperationQueue::default();queue.submit(plan);
            queue.run_all_audited(&worker_control,&worker_session)
        });
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(5);
        while control.progress().source.is_none() && std::time::Instant::now()<deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let started=control.progress().source.is_some();
        let mut conflict=OperationQueue::default();
        conflict.submit(Plan::prepare(Action::Move,&a,Some(&out.join("other.txt"))).unwrap());
        let blocked=conflict.run_all_audited(&CopyControl::default(),&session);
        let mut edits = OperationQueue::default();
        let sibling = out.join("notes");
        edits.submit(Plan::prepare(Action::CreateFolder, &out, Some(&sibling)).unwrap());
        edits.submit(Plan::prepare(Action::CreateFile, &out, Some(&out.join("draft"))).unwrap());
        let edit_results = edits.run_all_audited(&CopyControl::default(), &session);
        let mut rename = OperationQueue::default();
        rename.submit(Plan::prepare(Action::Rename, &out.join("draft"), Some(&out.join("final"))).unwrap());
        let renamed = rename.run_all_audited(&CopyControl::default(), &session);
        let mut reserved = OperationQueue::default();
        reserved.submit(Plan::prepare(Action::Rename, &a, Some(&out.join("forbidden"))).unwrap());
        let rejected = reserved.run_all_audited(&CopyControl::default(), &session);
        assert!(rejected[0].1.is_err() && a.exists());
        assert!(edit_results.iter().all(|(_,r)|r.is_ok()) && sibling.is_dir());
        assert!(renamed[0].1.is_ok() && out.join("final").is_file());
        let mut independent=OperationQueue::default();
        independent.submit(Plan::prepare(Action::Move,&b,Some(&out.join("b.txt"))).unwrap());
        let moved=independent.run_all_audited(&CopyControl::default(),&session);
        let disposable=temp.path().join("disposable.txt");
        fs::write(&disposable,b"unrelated to either transfer").unwrap();
        let mut deletion=OperationQueue::default();
        deletion.submit(Plan::prepare(Action::Delete,&disposable,None).unwrap());
        let removed=deletion.run_all_audited(&CopyControl::default(),&session);
        let still_paused=control.is_paused() && !control.is_cancelled();
        let external_blocked=journal.lock_executor().is_err();
        control.cancel();control.set_paused(false);
        let copied=worker.join().unwrap();
        assert!(started,"paused copy must acquire its lease before the second task");
        assert_eq!(blocked[0].1.as_ref().unwrap_err().kind(),io::ErrorKind::WouldBlock);
        assert!(moved[0].1.is_ok(),"{:?}",moved[0].1);
        assert!(removed[0].1.is_ok(),"{:?}",removed[0].1);
        assert!(!disposable.exists());
        assert!(still_paused,"deletion must not pause, resume or cancel the copy");
        assert_eq!(fs::read(out.join("b.txt")).unwrap(),b"second");assert!(!b.exists());
        assert!(copied[0].1.is_err());assert!(a.exists());assert!(!out.join("a.txt").exists());
        assert!(external_blocked,"other windows and Undo must retain the OS gate");
        drop(session);
        assert!(journal.lock_executor().is_ok());
    }

    #[test]
    fn deletion_cannot_touch_transfer_sources_destinations_or_ancestor_trees() {
        let temp=tempfile::tempdir().unwrap();
        let source_dir=temp.path().join("source");let out=temp.path().join("out");
        fs::create_dir(&source_dir).unwrap();fs::create_dir(&out).unwrap();
        let source=source_dir.join("data.txt");fs::write(&source,b"keep").unwrap();
        let journal=crate::operation_journal::OperationJournal::open(temp.path().join("audit.sqlite")).unwrap();
        let session=journal.parallel_session().unwrap();
        let copy=Plan::prepare(Action::Copy,&source,Some(&out.join("data.txt"))).unwrap();
        let lease=session.lock_batch(std::iter::once(&copy)).unwrap();
        // The destination file does not exist yet: deleting its parent must
        // still be rejected before any audit intent or filesystem mutation.
        for path in [&source,&source_dir,&out] {
            for action in [Action::Delete,Action::Recycle] {
                let mut queue=OperationQueue::default();
                queue.submit(Plan::prepare(action,path,None).unwrap());
                let result=queue.run_all_audited(&CopyControl::default(),&session);
                assert_eq!(result[0].1.as_ref().unwrap_err().kind(),io::ErrorKind::WouldBlock);
            }
        }
        assert_eq!(fs::read(&source).unwrap(),b"keep");assert!(out.is_dir());
        assert!(journal.recent(100).unwrap().is_empty());
        // Disjoint Recycle and Delete plans both share the session gate.
        let independent=temp.path().join("independent.txt");fs::write(&independent,b"x").unwrap();
        let recycle=Plan::prepare(Action::Recycle,&independent,None).unwrap();
        drop(session.lock_batch(std::iter::once(&recycle)).unwrap());
        drop(lease);drop(session);
        assert!(journal.lock_executor().is_ok());
    }

    #[test]
    fn shared_copy_readers_are_allowed_but_destinations_remain_exclusive() {
        let temp=tempfile::tempdir().unwrap();let src=temp.path().join("source");
        fs::write(&src,b"data").unwrap();
        let journal=crate::operation_journal::OperationJournal::open(temp.path().join("audit.sqlite")).unwrap();
        let session=journal.parallel_session().unwrap();
        let a=Plan::prepare(Action::Copy,&src,Some(&temp.path().join("a"))).unwrap();
        let b=Plan::prepare(Action::Copy,&src,Some(&temp.path().join("b"))).unwrap();
        let lease=session.lock_batch(std::iter::once(&a)).unwrap();
        let reader=session.lock_batch(std::iter::once(&b)).unwrap();
        assert!(session.lock_batch(std::iter::once(&a)).is_err());
        drop(lease);
        assert!(session.lock_batch(std::iter::once(&a)).is_ok());
        drop(reader);
    }
}

#[cfg(test)]
mod reviewed_identity_tests {
    use super::*;

    #[test]
    fn replacements_reject_same_size_and_time_substitution_on_either_side() {
        for comparison in [false, true] {
            for replace_source in [false, true] {
                let temp = tempfile::tempdir().unwrap();
                let left = temp.path().join("left");
                let right = temp.path().join("right");
                fs::create_dir(&left).unwrap();
                fs::create_dir(&right).unwrap();
                let source = left.join("plan.dwg");
                let target = right.join("plan.dwg");
                fs::write(&source, b"first").unwrap();
                fs::write(&target, b"older").unwrap();
                let old_time = filetime::FileTime::from_unix_time(1_600_000_000, 0);
                let new_time = filetime::FileTime::from_unix_time(1_600_000_100, 0);
                filetime::set_file_mtime(&source, new_time).unwrap();
                filetime::set_file_mtime(&target, old_time).unwrap();
                let review = if comparison {
                    let rows = crate::folder_compare::compare(&left, &right,
                        &std::sync::atomic::AtomicBool::new(false)).unwrap();
                    let row = &rows[0];
                    assert_eq!(row.difference, crate::folder_compare::Difference::LeftNewer);
                    let incoming = row.left.as_ref().unwrap();
                    let existing = row.right.as_ref().unwrap();
                    Conflict {
                        source: source.clone(), source_origin: None, existing_origin: None,
                        source_identity: incoming.identity, existing_identity: existing.identity,
                        source_size: Some(incoming.size), existing_size: Some(existing.size),
                        source_modified: incoming.modified, existing_modified: existing.modified,
                    }
                } else {
                    let mut zone = DropZone::default();
                    zone.add(&source).unwrap();
                    zone.conflict_details(&right, usize::MAX).remove(0)
                };
                assert!(review.source_identity.is_some() && review.existing_identity.is_some());
                let changed = if replace_source { &source } else { &target };
                let saved_time = if replace_source { new_time } else { old_time };
                // Keep the old file alive so its identity cannot be reused.
                fs::rename(changed, temp.path().join("saved.dwg")).unwrap();
                fs::write(changed, b"other").unwrap();
                filetime::set_file_mtime(changed, saved_time).unwrap();
                let approved: std::collections::HashMap<_, _> =
                    [(review.source.as_path(), &review)].into_iter().collect();
                let mut plans = Vec::new();
                assert!(plan_merge(Action::Copy, &source, &target, Some(&approved),
                    &CopyControl::default(), &mut plans, 0).is_err());
                assert!(plans.is_empty());
                assert_eq!(fs::read(changed).unwrap(), b"other");
                assert!(temp.path().join("saved.dwg").exists());
            }
        }
    }

    #[test]
    fn missing_review_identity_refuses_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let target = temp.path().join("target");
        fs::write(&source, b"new").unwrap();
        fs::write(&target, b"old").unwrap();
        let mut review = Conflict::read(&source, &target);
        let guard = crate::replacement::Guard::prepare(&source, &target).unwrap();
        assert!(guard.matches_review(&review));
        let source_identity = review.source_identity;
        review.source_identity = None;
        assert!(!guard.matches_review(&review));
        review.source_identity = source_identity;
        review.existing_identity = None;
        assert!(!guard.matches_review(&review));
    }
}
