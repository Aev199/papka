//! Transfer decisions use real disposable source and destination folders.
use super::*;

pub(super) async fn check_retry(cx: &mut gpui::AsyncApp, handle: gpui::AnyWindowHandle, entity: &Entity<Explorer>, root: &std::path::Path) {
    let from = root.join("retry-from");
    let target = root.join("retry-target");
    std::fs::create_dir(&from).unwrap();
    std::fs::create_dir(&target).unwrap();
    let source = from.join("Обмеры.txt");
    let occupied = target.join("Обмеры.txt");
    std::fs::write(&source,"source").unwrap();
    cx.update(|cx|entity.update(cx,|ui,cx| {
        ui.transfers = Default::default();
        ui.stage_paths(&vec![source.clone(); 17], cx);
        let pending = ui.stage_preparing.ticket().unwrap();
        assert!(!ui.prepare_window_close(cx));
        ui.clear_staging();
        assert!(ui.stage_preparing.finish(&pending).is_none());
        assert!(ui.zone.items().is_empty());
        let request = ui.paste_preparing.start(());
        assert!(!ui.prepare_window_close(cx));
        assert!(ui.paste_preparing.finish(&request).is_some());
        let mut zone = DropZone::default();
        zone.add(&source).unwrap();
        let id = ui.transfers.start_job("Копирование", &zone, target.clone(), true, false, None, None);
        let control = ui.transfers.control.clone().unwrap();
        control.set_paused(true);
        assert!(!ui.prepare_window_close(cx));
        assert!(control.is_paused() && !control.is_cancelled());
        control.cancel();
        assert!(!ui.prepare_window_close(cx), "must wait until the worker returns");
        ui.transfers.complete_job(id);
        ui.transfers.busy = true;
        assert!(!ui.prepare_window_close(cx));
        ui.transfers.busy = false;
        assert!(ui.prepare_window_close(cx));
    }));
    let journal = cx.update(|cx|entity.update(cx,|ui,_| {
        ui.transfers = Default::default();
        ui.transfers.retries.push(transfers::Retry {
            items:vec![source.clone()],target:target.clone(),copy:true,
            keep_both: false, new_only: false, folder: false,replace:true,import:None,
        });
        ui.transfers.finish("Ошибка копирования".into(),target.clone(),
            vec![transfers::Failure {route:transfers::failure_route("Копирование",&target),path:source.clone(),error:"нет доступа".into()}]);
        ui.operation_journal.take().unwrap()
    }));
    // A different file is now at the occupied path. An old Replace choice
    // cannot authorize another overwrite. No journal until this is checked.
    std::fs::write(&occupied,"new revision").unwrap();
    cx.update_window(handle,|_,win,cx| {
        draw(win,cx);
        entity.update(cx,|ui,cx| {
            let stale = ui.transfers.report.as_ref().unwrap().id.wrapping_sub(1);
            ui.retry_failed(stale,cx);
            assert_eq!(ui.transfers.retry_count(),1);
            assert!(ui.transfers.pending.is_none());
        });
        click("transfer-copy-errors",win,cx);
        assert_eq!(entity.read(cx).status,"Текст ошибок скопирован");
        click("transfer-retry",win,cx);
        assert!(entity.read(cx).retry_preparing.is_some());
        assert!(!entity.update(cx,|ui,cx|ui.prepare_window_close(cx)));
        assert!(entity.update(cx,|ui,cx|ui.cancel_preparation(cx)));
        assert_eq!(entity.read(cx).transfers.retry_count(), 1);
        click("transfer-retry",win,cx);
    }).unwrap();
    for _ in 0..400 {
        if cx.update(|cx|entity.read(cx).transfers.pending.is_some()) { break; }
        cx.background_executor().timer(std::time::Duration::from_millis(20)).await;
    }
    cx.update_window(handle,|_,win,cx| {
        draw(win,cx);
        send_key(win,cx,"enter");
        assert!(entity.read(cx).transfers.pending.is_some());
        send_key(win,cx,"tab");
        assert_eq!(entity.read(cx).transfers.pending.as_ref().unwrap().focus,Some(ConflictChoice::KeepBoth));
        assert!(!entity.update(cx,|ui,cx|ui.prepare_window_close(cx)));
        let ui = entity.read(cx);
        let prompt = ui.transfers.pending.as_ref().expect("retry reused destructive permission");
        let (transfer,conflicts) = (&prompt.transfer,&prompt.conflicts);
        assert!(transfer.copy && transfer.reviewed.is_empty());
        assert_eq!(transfer.target,target);
        assert_eq!(conflicts.len(),1);
        assert_eq!(conflicts[0].source,source);
        assert_eq!(std::fs::read_to_string(&occupied).unwrap(),"new revision");
        entity.update(cx,|ui,_|ui.operation_journal=Some(journal));
        click("conflict-keep",win,cx);
    }).unwrap();
    for _ in 0..400 {
        if !cx.update(|cx|entity.read(cx).transfers.occupied()) { break; }
        cx.background_executor().timer(std::time::Duration::from_millis(20)).await;
    }
    cx.update(|cx| assert!(!entity.read(cx).transfers.occupied()));
    assert_eq!(std::fs::read_to_string(&source).unwrap(),"source");
    assert_eq!(std::fs::read_to_string(&occupied).unwrap(),"new revision");
    let other = std::fs::read_dir(&target).unwrap().map(|e|e.unwrap().path()).filter(|p|p!=&occupied).collect::<Vec<_>>();
    assert_eq!(other.len(),1);
    assert_eq!(std::fs::read_to_string(&other[0]).unwrap(),"source");
    let journal = cx.update_window(handle,|_,win,cx| {
        let journal = entity.update(cx,|ui,_| {
            let audit = ui.operation_journal.take().unwrap();
            assert!(audit.recent(8).unwrap().iter().any(|job|job.destination.as_ref()==Some(&other[0]) && job.status=="done"));
            ui.transfers = Default::default();
            ui.transfers.retries.push(transfers::Retry {
                items:vec![source.clone()],target:target.clone(),copy:false,
                keep_both: false, new_only: false, folder: false,replace:true,import:None,
            });
            ui.transfers.finish("Ошибка перемещения".into(),target.clone(),
                vec![transfers::Failure {route:transfers::failure_route("Перемещение",&target),path:source.clone(),error:"нет доступа".into()}]);
            ui.transfers.panel_hidden=true;
            audit
        });
        draw(win,cx);
        click("retry-copy",win,cx);
        journal
    }).unwrap();
    for _ in 0..400 {
        if cx.update(|cx|entity.read(cx).transfers.pending.is_some()) { break; }
        cx.background_executor().timer(std::time::Duration::from_millis(20)).await;
    }
    let (old_id, first_frame, second, file) = cx.update_window(handle,|_,win,cx| {
        draw(win,cx);
        let prompt = entity.read(cx).transfers.pending.as_ref().unwrap();
        let old_id = prompt.id;
        let first_frame = entity.read(cx).motion.surfaces.conflict.last().unwrap().clone();
        assert_eq!(first_frame.target,target.display().to_string(),"conflict display lost the project path");
        assert_eq!(first_frame.title,"Перемещение · совпадений: 1");
        assert_eq!(first_frame.lines[0].1,source);
        let job = &prompt.transfer;
        assert!(!job.copy && job.reviewed.is_empty());
        let tab = entity.read(cx).browser.active_tab().id();
        let folder = entity.read(cx).pane_path(entity.read(cx).active_side());
        for key in ["ctrl-t","backspace","ctrl-l","ctrl-a","down"] {
            send_key(win,cx,key);
            let ui = entity.read(cx);
            assert_eq!(ui.browser.active_tab().id(),tab,"{key} changed the tab behind the conflict");
            assert_eq!(ui.pane_path(ui.active_side()),folder);
            assert!(ui.address_editing.is_none() && ui.transfers.pending.is_some(),"{key} escaped the conflict");
        }
        // Same source and same leaf folder name, but a different job.
        let second = root.join("second/retry-target");
        std::fs::create_dir_all(&second).unwrap();
        let file = second.join("Обмеры.txt");
        std::fs::write(&file,"other revision").unwrap();
        entity.update(cx,|ui,cx| {
            let mut zone = DropZone::default();
            zone.add(&source).unwrap();
            ui.request_transfer(Transfer {
                cut: None, zone,target:second.clone(),copy:true,keep_both: false, new_only: false,reviewed:Vec::new(),restore_failed:false,import:None,
            },cx);
            assert_eq!(ui.transfers.queue.len(),1);
        });
        send_key(win,cx,"escape");
        (old_id, first_frame, second, file)
    }).unwrap();
    for _ in 0..400 {
        if cx.update(|cx|entity.read(cx).transfers.pending.is_some()) { break; }
        cx.background_executor().timer(std::time::Duration::from_millis(20)).await;
    }
    cx.update_window(handle,|_,win,cx| {
        draw(win,cx);
        let next = entity.read(cx).transfers.pending.as_ref().unwrap();
        assert_ne!(next.id,old_id);
        assert_eq!(next.transfer.target,second);
        let second_frame = entity.read(cx).motion.surfaces.conflict.last().unwrap();
        assert_eq!(second_frame.target,second.display().to_string());
        assert_ne!(first_frame.target,second_frame.target);
        assert_eq!(second_frame.title,"Копирование · совпадений: 1");
        assert_eq!(second_frame.lines[0].1,source);
        win.dispatch_event(PlatformInput::KeyDown(gpui::KeyDownEvent {
            keystroke:gpui::Keystroke::parse("escape").unwrap(), is_held:true, prefer_character_input:false,
        }),cx);
        entity.update(cx,|ui,cx|ui.resolve_transfer(old_id,ConflictChoice::Replace,cx));
        draw(win,cx);
        assert_eq!(entity.read(cx).transfers.pending.as_ref().unwrap().transfer.target,second);
        click("conflict-cancel",win,cx);
        assert_eq!(std::fs::read_to_string(file).unwrap(),"other revision");
        assert!(entity.read(cx).transfers.pending.is_none());
        entity.update(cx,|ui,_|ui.operation_journal=Some(journal));
    }).unwrap();
    assert_eq!(std::fs::read_to_string(&source).unwrap(),"source");
    assert_eq!(std::fs::read_to_string(&occupied).unwrap(),"new revision");
}

pub(super) async fn check_replacement(cx: &mut gpui::AsyncApp, handle: gpui::AnyWindowHandle, entity: &Entity<Explorer>, root: &std::path::Path) {
    let from = root.join("review-source");
    let target = root.join("review-target");
    std::fs::create_dir(&from).unwrap();
    std::fs::create_dir(&target).unwrap();
    let mut zone = DropZone::default();
    for name in ["A.txt","B.txt"] {
        std::fs::write(from.join(name),"source").unwrap();
        zone.add(&from.join(name)).unwrap();
    }
    std::fs::write(target.join("A.txt"),"old").unwrap();
    // Preflight should refuse both before calling the executor. Backstop:
    // make its disposable audit DB unavailable, so it cannot delete even
    // a test file if the guard regresses.
    let db = root.join("guard.sqlite");
    let audit = OperationJournal::open(&db).unwrap();
    std::fs::rename(&db,root.join("guard-saved.sqlite")).unwrap();
    std::fs::create_dir(&db).unwrap();
    cx.update_window(handle,|_,_win,cx| {
        entity.update(cx,|ui,cx| {
            ui.transfers = Default::default();
            ui.transfers.parallel=Some(Arc::new(audit));
            ui.request_transfer(Transfer {
                cut: None, zone,target:target.clone(),copy:true,keep_both: false, new_only: false,reviewed:Vec::new(),restore_failed:false,import:None,
            },cx);
        });
    }).unwrap();
    for _ in 0..400 {
        if cx.update(|cx|entity.read(cx).transfers.pending.is_some()) { break; }
        cx.background_executor().timer(std::time::Duration::from_millis(20)).await;
    }
    cx.update_window(handle,|_,win,cx| {
        draw(win,cx);
        assert_eq!(entity.read(cx).transfers.pending.as_ref().unwrap().conflicts.len(),1);
        for name in ["A.txt","B.txt"] { std::fs::write(target.join(name),"new revision").unwrap(); }
        click("conflict-replace",win,cx);
    }).unwrap();
    for _ in 0..400 {
        if !cx.update(|cx|entity.read(cx).transfers.occupied()) { break; }
        cx.background_executor().timer(std::time::Duration::from_millis(20)).await;
    }
    entity.update(cx,|ui,_| {
        let failures = &ui.transfers.report.as_ref().unwrap().failures;
        assert_eq!(failures.len(),2);
        assert!(failures.iter().any(|failure| failure.error.contains("изменился")));
        assert!(failures.iter().any(|failure| failure.error.contains("уже существует")));
        assert_eq!(ui.transfers.retry_count(),2);
        ui.transfers = Default::default();
    });
    for name in ["A.txt","B.txt"] {
        assert_eq!(std::fs::read_to_string(target.join(name)).unwrap(),"new revision");
        assert_eq!(std::fs::read_to_string(from.join(name)).unwrap(),"source");
    }
}

pub(super) async fn check_sync(cx: &mut gpui::AsyncApp, handle: gpui::AnyWindowHandle, entity: &Entity<Explorer>, root: &std::path::Path) {
    use std::{fs, time::{Duration,SystemTime}};
    let left = root.join("sync-left");
    let right = root.join("sync-right");
    for path in [&left,&right] { fs::create_dir(path).unwrap(); }
    fs::create_dir(left.join("Чертежи")).unwrap();
    fs::write(right.join("Чертежи"),"file").unwrap();
    fs::create_dir(right.join("Исходные")).unwrap();
    fs::write(left.join("Исходные"),"file").unwrap();
    let db = root.join("sync.sqlite");
    let audit = OperationJournal::open(&db).unwrap();
    fs::rename(&db,root.join("sync-saved.sqlite")).unwrap();
    fs::create_dir(&db).unwrap(); // No physical replacements, even on regression.
    entity.update(cx,|ui,cx| {
        let first = ui.active_side();
        ui.navigate_side(first,&left,None,cx);
        let other = ui.browser.split(first,Edge::Right,None).unwrap();
        ui.navigate_side(other,&right,None,cx);
        ui.transfers.parallel=Some(Arc::new(audit));
    });
    // Drive all three exit paths before the async result can be delivered.
    cx.update_window(handle,|_,win,cx| {
        use std::sync::atomic::Ordering::Relaxed;
        entity.update(cx,|ui,cx|ui.open_comparison(cx));
        draw(win,cx);
        let old = entity.read(cx).comparison.clone().unwrap();
        assert!(old.rows.is_none());
        click("comparison-again",win,cx);
        let current = entity.read(cx).comparison.clone().unwrap();
        assert!(old.cancelled.load(Relaxed));
        assert!(!current.cancelled.load(Relaxed));
        entity.update(cx,|ui,cx|ui.close_comparison(old.request_id,cx));
        assert_eq!(entity.read(cx).comparison.as_ref().unwrap().request_id,current.request_id);
        send_key(win,cx,"escape");
        assert!(current.cancelled.load(Relaxed));
        assert!(entity.read(cx).comparison.is_none());
        entity.update(cx,|ui,cx|ui.open_comparison(cx));
        draw(win,cx);
        let next = entity.read(cx).comparison.clone().unwrap();
        click("comparison-close",win,cx);
        assert!(next.cancelled.load(Relaxed));
        assert!(entity.read(cx).comparison.is_none());
    }).unwrap();
    let stamp = |path:&std::path::Path, age| {
        fs::File::options().write(true).open(path).unwrap()
            .set_modified(SystemTime::now()-Duration::from_secs(age)).unwrap();
    };
    for (from,to,key) in [(&left,&right,"comparison-right"),(&right,&left,"comparison-left")] {
        for name in ["A.txt","B.txt","C.txt"] {
            fs::write(from.join(name),"updated").unwrap();
            fs::write(to.join(name),"initial").unwrap();
            stamp(&to.join(name),120);
        }
        entity.update(cx,|ui,cx| ui.open_comparison(cx));
        for _ in 0..400 {
            if cx.update(|cx|entity.read(cx).comparison.as_ref().unwrap().rows.is_some()) { break; }
            cx.background_executor().timer(Duration::from_millis(20)).await;
        }
        cx.update_window(handle,|_,win,cx| {
            draw(win,cx);
            let view = entity.read(cx).comparison.as_ref().unwrap();
            assert_eq!(view.count(from==&left),3);
            assert_eq!(view.count(from!=&left),0);
            let rows = view.rows.as_ref().unwrap().as_ref().unwrap();
            let labels = |name:&str| crate::compare::side_labels(
                rows.iter().find(|row|row.relative == std::path::Path::new(name)).unwrap());
            assert_eq!(labels("Чертежи"),("папка".into(),"файл · 4 Б".into()));
            assert_eq!(labels("Исходные"),("файл · 4 Б".into(),"папка".into()));
            // Destination edited while the comparison was on screen.
            fs::write(to.join("A.txt"),"colleague edit").unwrap();
            entity.update(cx,|ui,_|ui.transfers.busy=true);
            if to==&left {
                // Only the drive classification is simulated. Scan, request,
                // clicks, queue, metadata checks and worker are all real.
                entity.update(cx,|ui,_|ui.comparison.as_mut().unwrap().recycle_left=false);
                let mut stale = None;
                for answer in ["enter","escape","cancel","approve"] {
                    let before = rect(key).center();
                    click(key,win,cx);
                    let ui = entity.read(cx);
                    assert!(ui.transfers.queue.is_empty());
                    let approval = ui.comparison.as_ref().unwrap().approval.unwrap();
                    assert_eq!(approval.replacements,3);
                    assert!(!approval.to_right);
                    assert!(!rect("comparison-overwrite").contains(&before),"double-click would also approve");
                    if let Some(old) = stale {
                        entity.update(cx,|ui,cx| ui.answer_sync(old,true,cx));
                        assert!(entity.read(cx).transfers.queue.is_empty());
                    }
                    stale = Some(approval.token);
                    match answer {
                        "approve" => click("comparison-overwrite",win,cx),
                        "cancel" => click("comparison-cancel",win,cx),
                        _ => send_key(win,cx,answer),
                    }
                    if answer!="approve" {
                        let ui = entity.read(cx);
                        assert!(ui.comparison.as_ref().unwrap().approval.is_none());
                        assert!(ui.transfers.queue.is_empty());
                    }
                }
            } else { click(key,win,cx); }
        }).unwrap();
        for _ in 0..400 {
            if cx.update(|cx| {
                let ui = entity.read(cx);
                ui.comparison.is_none() && !ui.transfers.queue.is_empty()
            }) { break; }
            cx.background_executor().timer(Duration::from_millis(20)).await;
        }
        cx.update_window(handle,|_,_,cx| {
            let ui = entity.read(cx);
            assert_eq!(ui.transfers.queue.len(),1);
            assert_eq!(&ui.transfers.queue[0].target,to);
            // Source changed while queued: same size, different timestamp.
            stamp(&from.join("B.txt"),60);
            // A vanished target must not be silently brought back either.
            fs::rename(to.join("C.txt"),to.join("moved.txt")).unwrap();
            entity.update(cx,|ui,cx| { ui.transfers.busy=false; ui.start_queued(cx); });
        }).unwrap();
        for _ in 0..400 {
            if !cx.update(|cx|entity.read(cx).transfers.occupied()) { break; }
            cx.background_executor().timer(Duration::from_millis(20)).await;
        }
        entity.update(cx,|ui,_| {
            let failures = &ui.transfers.report.as_ref().unwrap().failures;
            assert_eq!(failures.len(),3);
            for failure in failures {
                assert_eq!(failure.route,transfers::failure_route("Копирование",to));
            }
            assert!(failures.iter().all(|failure| failure.error.contains("изменился")),"{key}: {failures:?}");
            ui.transfers.report=None;
            ui.transfers.retries.clear();
        });
        assert_eq!(fs::read_to_string(to.join("A.txt")).unwrap(),"colleague edit");
        assert_eq!(fs::read_to_string(to.join("B.txt")).unwrap(),"initial");
        assert!(left.join("Чертежи").is_dir() && right.join("Исходные").is_dir());
        assert_eq!(fs::read_to_string(right.join("Чертежи")).unwrap(),"file");
        assert_eq!(fs::read_to_string(left.join("Исходные")).unwrap(),"file");
        assert!(!to.join("C.txt").exists());
        assert_eq!(fs::read_to_string(to.join("moved.txt")).unwrap(),"initial");
        fs::rename(to.join("moved.txt"),to.join("C.txt")).unwrap();
        for name in ["A.txt","B.txt","C.txt"] { assert_eq!(fs::read_to_string(from.join(name)).unwrap(),"updated"); }
    }
    // All differences are included in the operation, including those beyond
    // the old 2,000-row cutoff. Inspect both ends without scheduling a copy.
    for i in 0..2051 { fs::write(left.join(format!("План-{i:04}.dwg")),b"x").unwrap(); }
    entity.update(cx,|ui,cx|ui.open_comparison(cx));
    for _ in 0..400 {
        if cx.update(|cx|entity.read(cx).comparison.as_ref().unwrap().rows.is_some()) { break; }
        cx.background_executor().timer(Duration::from_millis(20)).await;
    }
    cx.update_window(handle,|_,win,cx| {
        draw(win,cx);
        let view = entity.read(cx).comparison.as_ref().unwrap();
        let rows = view.rows.as_ref().unwrap().as_ref().unwrap();
        assert!(rows.len() > 2051);
        assert!(view.count(true) >= 2051);
        let first = rect("comparison-first");
        assert!(first.size.height > px(0.));
        assert!(!RECTS.with_borrow(|r|r.contains_key("comparison-last")));
        view.scroll.scroll_to_item(rows.len()-1,gpui::ScrollStrategy::Nearest);
        draw(win,cx);
        draw(win,cx);
        let last = rect("comparison-last");
        assert!(last.top() > first.top() && last.bottom() <= rect("comparison-close").top());
        assert!(RECTS.with_borrow(|r|r["comparison-row"].len()) < 100);
        click("comparison-close",win,cx);
        assert!(!entity.read(cx).transfers.occupied());
    }).unwrap();
    // Even with other valid differences, a case collision must not offer
    // a partial sync, in either direction.
    fs::write(left.join("Отчёт.dwg"),"a").unwrap();
    fs::write(left.join("отчёт.dwg"),"b").unwrap();
    entity.update(cx,|ui,cx| ui.open_comparison(cx));
    for _ in 0..400 {
        if cx.update(|cx|entity.read(cx).comparison.as_ref().unwrap().rows.is_some()) { break; }
        cx.background_executor().timer(Duration::from_millis(20)).await;
    }
    cx.update_window(handle,|_,win,cx| {
        draw(win,cx);
        let view = entity.read(cx).comparison.as_ref().unwrap();
        let error = view.rows.as_ref().unwrap().as_ref().unwrap_err();
        for label in ["sync-left","Отчёт.dwg","отчёт.dwg"] { assert!(error.contains(label),"{error}"); }
        assert_eq!((view.count(true),view.count(false)),(0,0));
        for key in ["comparison-left","comparison-right"] {
            click(key,win,cx);
            let ui = entity.read(cx);
            assert!(ui.comparison.as_ref().unwrap().approval.is_none());
            assert!(!ui.transfers.occupied());
        }
        click("comparison-close",win,cx);
    }).unwrap();
    entity.update(cx,|ui,_| ui.transfers=Default::default());
}

/// Local stand-in for missing inputs, not a remote SMB interruption.
pub(super) async fn check_missing_retry(cx:&mut gpui::AsyncApp,handle:gpui::AnyWindowHandle,entity:&Entity<Explorer>,root:&std::path::Path) {
    use std::fs;
    let source = root.join("retry-batch");
    let target = root.join("retry-project/РД");
    let parked = root.join("temporarily-away");
    for directory in [&source,&target,&parked] { fs::create_dir_all(directory).unwrap(); }
    let mut zone = DropZone::default();
    for name in ["A.bin","B.bin","C.bin"] {
        let path = source.join(name);
        fs::write(&path,format!("contents of {name}")).unwrap();
        zone.add(&path).unwrap();
        if name!="A.bin" { fs::rename(&path,parked.join(name)).unwrap(); }
    }
    entity.update(cx,|ui,cx| {
        ui.transfers=Default::default();
        ui.request_transfer(Transfer {
            cut: None, zone,target:target.clone(),copy:true,keep_both: false, new_only: false,reviewed:Vec::new(),restore_failed:false,import:None,
        },cx);
    });
    // Original request; both missing on retry; then C and finally B recover.
    for (step,missing) in [(None,2),(Some(""),2),(Some("C.bin"),1),(Some("B.bin"),0)] {
        if let Some(name) = step {
            if !name.is_empty() { fs::rename(parked.join(name),source.join(name)).unwrap(); }
            cx.update_window(handle,|_,win,cx| { draw(win,cx); click("transfer-retry",win,cx); }).unwrap();
        }
        for _ in 0..400 {
            if !cx.update(|cx| {
                let ui = entity.read(cx);
                ui.retry_preparing.is_some() || ui.transfers.occupied()
            }) { break; }
            cx.background_executor().timer(std::time::Duration::from_millis(20)).await;
        }
        cx.update(|cx| {
            let ui=entity.read(cx);
            assert!(!ui.transfers.occupied() && !ui.retry_preparing.is_some());
            assert_eq!(ui.transfers.retry_count(),missing,"unavailable paths lost at {step:?}");
            let report = ui.transfers.report.as_ref().unwrap();
            assert_eq!(report.failures.len(),missing);
            assert!(report.failures.iter().all(|f|f.route==transfers::failure_route("Копирование",&target)));
            if missing==1 {
                assert_eq!(report.failures[0].path,source.join("B.bin"));
                assert_eq!(ui.transfers.retries[0].items,[source.join("B.bin")]);
            }
        });
        assert_eq!(fs::read_dir(&target).unwrap().count(),3-missing);
        assert_eq!(fs::read_to_string(target.join("A.bin")).unwrap(),"contents of A.bin");
    }
    for name in ["A.bin","B.bin","C.bin"] {
        assert_eq!(fs::read(source.join(name)).unwrap(),fs::read(target.join(name)).unwrap());
    }
    cx.update(|cx| {
        let history = entity.read(cx).operation_journal.as_ref().unwrap().recent(20).unwrap();
        let published = history.iter().filter(|row| row.destination.as_ref().and_then(|p|p.parent())==Some(&target))
            .collect::<Vec<_>>();
        assert_eq!(published.len(),3,"already completed items were retried");
        assert!(published.iter().all(|row| row.status=="done"));
    });
}
