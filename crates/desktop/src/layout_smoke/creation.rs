//! Dispatch real new-item commands and let the audited worker finish.
use super::*;
use std::time::Duration;

#[test]
#[ignore = "tools/ui-smoke/layout-linux.sh supplies an isolated second profile"]
fn new_items() {
    assert!(filemanager_core::path_utils::TEST_PROFILE);
    let root = PathBuf::from(std::env::var_os("PAPKA_LAYOUT_TEST").unwrap());
    assert_eq!(filemanager_core::path_utils::app_data_dir(), root.join("profile/Papka-Test"));
    let files = root.join("files");
    assert_eq!(std::env::var_os("USERPROFILE").unwrap(), files.as_os_str());
    assert_eq!(std::fs::read_dir(&files).unwrap().count(),0);
    let existing = files.join("Занято.txt");
    std::fs::write(&existing,"original").unwrap();
    gpui_platform::headless().with_assets(assets::Assets).run(move |cx| {
        gpui_component::init(cx);
        Theme::change(ThemeMode::Dark,None,cx);
        view::apply_component_theme(cx);
        keys::bind(cx);
        let bounds = Bounds {origin:Default::default(),size:size(px(1060.),px(720.))};
        let mut explorer = None;
        let options = WindowOptions {window_bounds:Some(WindowBounds::Windowed(bounds)),..Default::default()};
        let handle = cx.open_window(options,|win,cx| {
            let entity = cx.new(|cx| Explorer::new(win,cx));
            entity.update(cx,|ui,cx| {
                ui.tour = None;
                theme::set_animations(false);
                assert_eq!(ui.pane_path(ui.active_side()),files);
                assert!(ui.operation_journal.is_some());
                win.focus(&ui.focus_handle,cx);
            });
            explorer = Some(entity.clone());
            cx.new(|cx|Root::new(entity,win,cx))
        }).unwrap();
        let entity = explorer.unwrap();
        let input = entity.read(cx).folder_input.clone();
        cx.spawn(async move |cx| {
            check_compact_setting(cx,handle.into(),&entity).await;
            check_settings_commit(cx,handle.into(),&entity).await;
            for (key,name) in [("ctrl-shift-n","Этап"),("ctrl-n","Пояснение.txt")] {
                cx.update_window(handle.into(),|_,win,cx| {
                    draw(win,cx);
                    send_key(win,cx,key);
                    assert!(input.focus_handle(cx).is_focused(win));
                    send_key(win,cx,"escape");
                    assert!(!entity.read(cx).creating_folder && !entity.read(cx).creation_pending);
                    assert_eq!(entity.read(cx).operation_journal.as_ref().unwrap().recent(5).unwrap().len(),if key=="ctrl-n" {1} else {0});
                    send_key(win,cx,key);
                }).unwrap();
                for (text,click_ok) in [("bad/name",false),("Занято.txt",true),(name,false)] {
                    cx.update_window(handle.into(),|_,win,cx| {
                        input.update(cx,|edit,cx| edit.replace_all(text.to_owned(),win,cx));
                    }).unwrap();
                    cx.update_window(handle.into(),|_,win,cx| {
                        draw(win,cx);
                        assert!(entity.read(cx).creation_error.is_none());
                        if click_ok || (key=="ctrl-n" && text==name) {
                            click("dialog-confirm",win,cx);
                            assert!(entity.read(cx).creation_pending);
                            if text==name {
                                // The audit worker has been submitted. Hiding its progress is not cancellation.
                                send_key(win,cx,"escape");
                                let ui = entity.read(cx);
                                assert!(!ui.creating_folder && ui.status.contains("продолжается"));
                            }
                        } else { send_key(win,cx,"enter"); }
                    }).unwrap();
                    wait_for_operation(cx,&entity).await;
                    cx.update_window(handle.into(),|_,win,cx| {
                        draw(win,cx);
                        let ui = entity.read(cx);
                        assert!(!ui.transfers.busy);
                        assert_eq!(std::fs::read_to_string(&existing).unwrap(),"original");
                        if text == name {
                            assert!(!ui.creating_folder && ui.focus_handle.is_focused(win),"{}",ui.status);
                            let path = files.join(name);
                            assert!(if key=="ctrl-n" {path.is_file()} else {path.is_dir()});
                            let recent = ui.operation_journal.as_ref().unwrap().recent(5).unwrap();
                            assert_eq!(recent.len(),if key=="ctrl-n" {2} else {1});
                            assert!(recent.iter().any(|job|job.destination.as_ref()==Some(&path) && job.status=="done"));
                        } else {
                            assert!(ui.creating_folder && input.focus_handle(cx).is_focused(win),"{text}: lost input after {}",ui.status);
                            assert_eq!(input.read(cx).value().as_ref(),text);
                            let reason = if click_ok { "уже существует" } else { "Недопустимое имя" };
                            assert!(ui.creation_error.as_deref().is_some_and(|error|error.contains(reason)),"{:?}",ui.creation_error);
                            send_key(win,cx,"ctrl-t");
                            assert_eq!(entity.read(cx).browser.tab_count(),1);
                        }
                    }).unwrap();
                }
            }
            check_rename(cx,handle.into(),&entity,&files).await;
            cx.update_window(handle.into(),|_,win,cx|check_bulk_approval(win,cx,&entity,&files)).unwrap();
            check_bulk_snapshot(cx,handle.into(),&entity,&files).await;
            check_delete_keys(cx,handle.into(),&entity,&files).await;
            cx.update_window(handle.into(),|_,win,cx|check_review(win,cx,&entity,&files)).unwrap();
            check_journal_feedback(cx,handle.into(),&entity,&root).await;
            check_bulk_completion(cx,handle.into(),&entity,&files).await;
            transfer_workflows::check_retry(cx,handle.into(),&entity,&root).await;
            transfer_workflows::check_missing_retry(cx,handle.into(),&entity,&root).await;
            transfer_workflows::check_replacement(cx,handle.into(),&entity,&root).await;
            transfer_workflows::check_sync(cx,handle.into(),&entity,&root).await;
            check_archive_undo(cx,handle.into(),&entity,&root).await;
            workspaces::check_card_visits(cx,handle.into(),&entity,&root).await;
            cx.update(|cx|cx.quit());
        }).detach();
    });
}

fn check_review(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>,files:&std::path::Path) {
    // Only queue rows in a disposable database. Never execute their plans.
    let journal=OperationJournal::open(files.parent().unwrap().join("review-test.sqlite")).unwrap();
    let marker=files.join("Занято.txt");
    let other=files.join("Пояснение.txt");
    for (action,file) in [(Action::Delete,&marker),(Action::Recycle,&other)] {
        journal.queue(&Plan::prepare(action,file,None).unwrap()).unwrap();
    }
    let entries=journal.recent(30).unwrap();
    assert_eq!(entries.len(),2);
    let permanent=crate::messages::operation_labels(&entries[1]);
    let recycle=crate::messages::operation_labels(&entries[0]);
    assert_eq!(permanent.1,None,"a permanent delete must not claim it goes to the Recycle Bin");
    assert!(permanent.0.contains("Безвозврат") && permanent.0.contains("в очереди"),"{}",permanent.0);
    assert!(recycle.0.contains("Корзин") && recycle.0.contains("в очереди"),"{}",recycle.0);
    let visible=entity.update(cx,|ui,_|{
        let old=ui.show_inspector;
        ui.show_inspector=true;
        ui.operation_review=true;
        ui.operation_alerts=Some(Ok(entries));
        old
    });
    draw(win,cx);
    let shell=rect("inspector-shell");
    RECTS.with_borrow(|r|{
        let rows=&r["review-entry"];
        assert_eq!(rows.len(),2);
        assert!(rows.iter().all(|row|row.left()>=shell.left() && row.right()<=shell.right()));
        assert!(rows[0].bottom() < rows[1].top() && rows[1].bottom()<=shell.bottom());
        println!("operation review {:?}: {:?} / {:?}",shell.size,rows[0].size,rows[1].size);
    });
    entity.update(cx,|ui,_| {
        ui.operation_review=false; ui.operation_alerts=None; ui.show_inspector=visible;
    });
    draw(win,cx);
    assert_eq!(std::fs::read_to_string(marker).unwrap(),"original");
    assert_eq!(std::fs::read_to_string(other).unwrap(),"");
}

async fn check_journal_feedback(cx:&mut gpui::AsyncApp,handle:gpui::AnyWindowHandle,entity:&Entity<Explorer>,root:&std::path::Path) {
    async fn wait_for(cx:&mut gpui::AsyncApp,handle:gpui::AnyWindowHandle,key:&'static str) {
        for _ in 0..60 {
            cx.background_executor().timer(Duration::from_millis(80)).await;
            if cx.update_window(handle,|_,win,cx|{
                draw(win,cx);
                RECTS.with_borrow(|r|r.contains_key(key))
            }).unwrap() {return;}
        }
        panic!("journal did not show {key}");
    }
    // A private database is temporarily unavailable and then returns empty.
    let database=root.join("journal-feedback.sqlite");
    let saved=root.join("journal-feedback-saved.sqlite");
    let scratch=OperationJournal::open(&database).unwrap();
    std::fs::rename(&database,&saved).unwrap();
    std::fs::create_dir(&database).unwrap();
    let previous=cx.update_window(handle,|_,win,cx| {
        let previous=entity.update(cx,|ui,cx| {
            let previous=ui.operation_journal.replace(Arc::new(scratch));
            ui.status="Уже скопировано: 2".into();
            ui.toggle_operation_review(cx);
            previous
        });
        draw(win,cx);
        assert!(RECTS.with_borrow(|r|r.contains_key("review-loading") && !r.contains_key("review-empty")),
            "initial journal read presented as an empty result");
        previous
    }).unwrap();
    wait_for(cx,handle,"review-problem").await;
    assert!(RECTS.with_borrow(|r|!r.contains_key("review-empty")));
    assert_eq!(cx.update(|cx|entity.read(cx).status.clone()),"Уже скопировано: 2");
    std::fs::rename(&database,root.join("journal-feedback-blocker")).unwrap();
    std::fs::rename(&saved,&database).unwrap();
    wait_for(cx,handle,"review-empty").await;
    assert!(RECTS.with_borrow(|r|!r.contains_key("review-problem") && !r.contains_key("review-loading")));
    cx.update_window(handle,|_,win,cx| {
        entity.update(cx,|ui,cx| {
            assert_eq!(ui.status,"Уже скопировано: 2");
            ui.toggle_operation_review(cx);
            ui.operation_journal=previous;
        });
        draw(win,cx);
    }).unwrap();
}

async fn wait_for_operation(cx: &gpui::AsyncApp, entity: &Entity<Explorer>) {
    for _ in 0..400 {
        if !cx.update(|cx|entity.read(cx).transfers.busy) { return; }
        cx.background_executor().timer(Duration::from_millis(20)).await;
    }
    panic!("file operation timed out");
}

async fn check_rename(cx: &mut gpui::AsyncApp, handle: gpui::AnyWindowHandle, entity: &Entity<Explorer>, files: &std::path::Path) {
    let input = cx.update(|cx|entity.read(cx).rename_input.clone());
    let path = files.join("Пояснение.txt");
    for view in ["ctrl-1","ctrl-2","ctrl-3"] {
        cx.update_window(handle,|_,win,cx| {
            entity.update(cx,|ui,_| {
                ui.dirs.cache.insert(files.to_owned(),Arc::new(browser::scan_directory(files,100).unwrap()));
            });
            draw(win,cx);
            send_key(win,cx,view);
            send_key(win,cx,"end");
            assert_eq!(entity.read(cx).selected.as_ref(),Some(&path));
            send_key(win,cx,"f2");
            assert_eq!(input.read(cx).selected_value().as_ref(),"Пояснение");
        }).unwrap();
        for text in ["bad/name","CON.txt","Занято.txt","Пояснение.txt"] {
            cx.update_window(handle,|_,win,cx| {
                draw(win,cx);
                assert!(RECTS.with_borrow(|r|!r.contains_key("rename-warning")),"a corrected name kept a stale error marker");
                input.update(cx,|edit,cx| edit.replace_all(text.to_owned(),win,cx));
                send_key(win,cx,"enter");
            }).unwrap();
            // Before yielding to the worker, the disk check must be pending,
            // not already run on the event thread.
            assert_eq!(cx.update(|cx|entity.read(cx).transfers.busy),text=="Занято.txt");
            wait_for_operation(cx,entity).await;
            cx.update_window(handle,|_,win,cx| {
                draw(win,cx);
                let ui = entity.read(cx);
                assert_eq!(ui.selected.as_ref(),Some(&path));
                assert!(!ui.transfers.busy,"unchanged name must not queue a rename");
                if text == "Пояснение.txt" {
                    assert!(ui.renaming.is_none() && ui.focus_handle.is_focused(win));
                    assert_eq!(ui.operation_journal.as_ref().unwrap().recent(5).unwrap().len(),2);
                } else {
                    assert!(ui.renaming.is_some() && input.focus_handle(cx).is_focused(win),"{view} {text}: editor lost");
                    assert_eq!(input.read(cx).value().as_ref(),text);
                    let expected = match text { "bad/name"=>"Недопустимое", "CON.txt"=>"Зарезервированное", _=>"уже существует" };
                    assert!(ui.status.contains(expected),"{}",ui.status);
                    assert!(RECTS.with_borrow(|r|r.contains_key("rename-warning")),"{view}: no error at the F2 field");
                    let warning=rect("rename-warning");
                    assert_eq!(warning.size.height,px(2.));
                    assert!(warning.size.width>px(20.));
                    let notice=rect("status-message");
                    assert!(warning.bottom()<=notice.top());
                    assert!(RECTS.with_borrow(|r|!r.contains_key("status-selection")),"the old file name is taking space from the error");
                    let message=ui.status.clone();
                    let run=gpui::TextRun {len:message.len(),font:win.text_style().font(),color:gpui::black(),
                        background_color:None,underline:None,strikethrough:None,letter_spacing:None};
                    let needed=win.text_system().shape_line(message.into(),px(ui_tokens::SECONDARY_TEXT),&[run],None).width;
                    println!("F2 issue {view}: field={:?} available={:?} needed={needed:?}",warning.size,notice.size.width);
                    assert!(needed<=notice.size.width+px(1.),"error did not fit");
                    send_key(win,cx,"ctrl-t");
                    assert_eq!(entity.read(cx).browser.tab_count(),1);
                    assert!(win.dispatch_keystroke(gpui::Keystroke::parse("x").unwrap(),cx));
                }
            }).unwrap();
        }
    }
    // A list refresh or a click can move the cursor while PressEnter is
    // queued. The new file must never inherit the old edit.
    cx.update_window(handle,|_,win,cx| {
        send_key(win,cx,"f2");
        input.update(cx,|edit,cx|edit.replace_all("Цель.txt",win,cx));
        send_key(win,cx,"enter");
        entity.update(cx,|ui,_|ui.selected=Some(files.join("Занято.txt")));
    }).unwrap();
    cx.update_window(handle,|_,win,cx| {
        draw(win,cx);
        let ui = entity.read(cx);
        assert!(!ui.transfers.busy, "submitted the edit for a different file");
        assert!(ui.renaming.is_none());
        assert_eq!(ui.selected.as_ref(),Some(&files.join("Занято.txt")));
        assert_eq!(ui.operation_journal.as_ref().unwrap().recent(5).unwrap().len(),2);
        assert!(!files.join("Цель.txt").exists());
    }).unwrap();
    // A submitted collision is different from a local cancellation. A late
    // rejection must not reopen the editor over the address field.
    cx.update_window(handle,|_,win,cx| {
        send_key(win,cx,"f2");
        input.update(cx,|edit,cx|edit.replace_all("Пояснение.txt",win,cx));
        send_key(win,cx,"enter");
    }).unwrap();
    cx.update_window(handle,|_,win,cx| {
        draw(win,cx);
        assert!(entity.read(cx).rename_pending());
        send_key(win,cx,"escape");
        assert!(entity.read(cx).status.contains("продолжается"));
        send_key(win,cx,"ctrl-l");
    }).unwrap();
    wait_for_operation(cx,entity).await;
    cx.update_window(handle,|_,win,cx| {
        draw(win,cx);
        let ui = entity.read(cx);
        assert!(ui.renaming.is_none() && ui.address_input.focus_handle(cx).is_focused(win));
        assert!(ui.status.contains("Занято.txt") && ui.status.contains("уже существует"));
        assert_eq!(ui.operation_journal.as_ref().unwrap().recent(5).unwrap().len(),2);
        send_key(win,cx,"escape");
    }).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(),"");
    let marker = files.join("Занято.txt");
    assert_eq!(std::fs::read_to_string(&marker).unwrap(),"original");

    // Submit before any refreshed listing is delivered. The filesystem
    // under the same path now contains another file, not the F2 source.
    let parked = files.parent().unwrap().join("rename-original.txt");
    let replacement = files.parent().unwrap().join("rename-new.txt");
    let dest = files.join("Цель-подмены.txt");
    cx.update_window(handle,|_,win,cx| {
        assert_eq!(entity.read(cx).selected.as_ref(),Some(&marker));
        send_key(win,cx,"f2");
        assert!(input.focus_handle(cx).is_focused(win));
        input.update(cx,|edit,cx|edit.replace_all("Цель-подмены.txt",win,cx));
        std::fs::rename(&marker,&parked).unwrap();
        std::fs::write(&marker,"new drawing at same path").unwrap();
        send_key(win,cx,"enter");
    }).unwrap();
    assert!(cx.update(|cx|entity.read(cx).transfers.busy));
    wait_for_operation(cx,entity).await;
    cx.update_window(handle,|_,win,cx| {
        draw(win,cx);
        let ui=entity.read(cx);
        assert!(ui.status.contains("изменился"),"same-path replacement reached the operation queue: {}",ui.status);
        assert!(ui.renaming.is_none() && ui.selection().is_empty());
        assert_eq!(ui.operation_journal.as_ref().unwrap().recent(5).unwrap().len(),2);
        assert!(!dest.exists());
        assert_eq!(std::fs::read_to_string(&marker).unwrap(),"new drawing at same path");
        assert_eq!(std::fs::read_to_string(&parked).unwrap(),"original");
        std::fs::rename(&marker,&replacement).unwrap();
        std::fs::rename(&parked,&marker).unwrap();
        entity.update(cx,|ui,cx|{
            ui.dirs.cache.insert(files.to_owned(),Arc::new(browser::scan_directory(files,100).unwrap()));
            ui.click_entry(ui.active_side(),files,marker.clone(),Default::default(),cx);
        });
    }).unwrap();
}

fn check_bulk_approval(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>,files:&std::path::Path) {
    let paths = vec![files.join("Занято.txt"),files.join("Пояснение.txt")];
    let first = Arc::new(filemanager_core::bulk_rename::preview(&paths,"{stem} ({n}){ext}").unwrap());
    let second = Arc::new(filemanager_core::bulk_rename::preview(&paths,"РД-{n}{ext}").unwrap());
    assert!(first.can_apply() && second.can_apply());
    assert_ne!(first.entries[0].destination,second.entries[0].destination);
    // Prevent any filesystem work even if an old click reaches Apply.
    let journal = entity.update(cx,|ui,_| {
        ui.marked=paths.clone().into();
        ui.selected=Some(paths[0].clone());
        ui.operation_journal.take().unwrap()
    });
    draw(win,cx);
    send_key(win,cx,"f2");
    let stage = |cx:&mut App,preview|entity.update(cx,|ui,_| {
        let dialog=ui.bulk_rename.as_mut().unwrap();
        dialog.preview=Some(preview);
        dialog.loading=false;
        ui.status.clear();
    });
    stage(cx,first);
    draw(win,cx);
    let old_button=rect("bulk-apply");
    let input=entity.read(cx).bulk_template_input.clone();
    input.update(cx,|edit,cx|edit.replace_all("РД-{n}{ext}",win,cx));
    // Deliver a newer result before the next frame. The rendered button
    // still belongs to the old preview and must not submit the new group.
    stage(cx,second.clone());
    assert!(Arc::ptr_eq(entity.read(cx).bulk_rename.as_ref().unwrap().preview.as_ref().unwrap(), &second));
    press_at(win,cx,MouseButton::Left,old_button.center());
    let ui=entity.read(cx);
    assert!(!ui.status.contains("Журнал операций недоступен"),"an old click tried to approve an unseen group");
    assert!(ui.bulk_rename.is_some() && !ui.transfers.busy);
    stage(cx,second);
    draw(win,cx);
    click("bulk-apply",win,cx);
    assert!(entity.read(cx).status.contains("Журнал операций недоступен"),"the visible group did not reach the approval gate");
    // Use the actual core preview for no-op, invalid and colliding names.
    for (pattern,key) in [("{stem}{ext}","bulk-no-change"),("CON.{n}","bulk-errors"),("РД{ext}","bulk-errors")] {
        input.update(cx,|edit,cx|edit.replace_all(pattern,win,cx));
        let preview = filemanager_core::bulk_rename::preview(&paths,pattern).unwrap();
        assert!(!preview.can_apply());
        assert_eq!(preview.entries.iter().filter(|e|e.error.is_some()).count(),if key=="bulk-errors"{2}else{0});
        stage(cx,Arc::new(preview));
        draw(win,cx);
        let notice=rect(key);
        assert!(notice.size.width > px(20.) && notice.left() >= rect("bulk-cancel").right());
        assert!(RECTS.with_borrow(|r|!r.contains_key("bulk-apply")));
        println!("bulk blocked {pattern}: {key} {:?}",notice.size);
    }
    input.update(cx,|edit,cx|edit.replace_all("{unknown}",win,cx));
    let error=filemanager_core::bulk_rename::preview(&paths,"{unknown}").unwrap_err();
    entity.update(cx,|ui,_| {
        let dialog=ui.bulk_rename.as_mut().unwrap();
        dialog.loading=false;
        dialog.preview=None;
        dialog.error=Some(error.to_string());
    });
    draw(win,cx);
    assert!(rect("bulk-template-problem").bottom() <= rect("bulk-cancel").top());
    assert!(RECTS.with_borrow(|r|!r.contains_key("bulk-apply")));
    click("bulk-cancel",win,cx);
    assert!(entity.read(cx).bulk_rename.is_none());
    entity.update(cx,|ui,cx| {
        ui.operation_journal=Some(journal);
        ui.click_entry(ui.active_side(),files,paths[0].clone(),Default::default(),cx);
    });
    assert_eq!(std::fs::read_to_string(&paths[0]).unwrap(),"original");
    assert_eq!(std::fs::read_to_string(&paths[1]).unwrap(),"");
}

async fn bulk_preview_ready(cx:&gpui::AsyncApp,entity:&Entity<Explorer>) {
    for _ in 0..250 {
        if cx.update(|cx|!entity.read(cx).bulk_rename.as_ref().unwrap().loading) { return; }
        cx.background_executor().timer(Duration::from_millis(20)).await;
    }
    panic!("group preview timed out");
}

async fn check_bulk_completion(cx:&mut gpui::AsyncApp,handle:gpui::AnyWindowHandle,entity:&Entity<Explorer>,files:&std::path::Path) {
    for scenario in ["new-selection","new-tab","original"] {
        let paths = vec![files.join(format!("{scenario}-A.txt")),files.join(format!("{scenario}-B.txt"))];
        for (i,path) in paths.iter().enumerate() { std::fs::write(path,format!("fixture {i}")).unwrap(); }
        let marker = files.join("Занято.txt");
        let other = files.join("Пояснение.txt");
        // Closing the previous tab triggers a real rescan. Use that same
        // pipeline, never inject a synthetic listing ahead of its response.
        cx.update(|cx|entity.update(cx,|ui,cx|ui.load_directory(files.to_owned(),true,cx)));
        for _ in 0..250 {
            if cx.update(|cx| !entity.read(cx).dirs.is_loading(files)) { break; }
            cx.background_executor().timer(Duration::from_millis(20)).await;
        }
        cx.update_window(handle,|_,win,cx| {
            entity.update(cx,|ui,cx| {
                assert!(!ui.dirs.is_loading(files));
                assert!(paths.iter().all(|p|ui.dirs.cache[files].entries.iter().any(|row|&row.path==p)));
                // Explicit clicks also supersede pending tab restoration.
                ui.click_entry(ui.active_side(),files,paths[0].clone(),Default::default(),cx);
                ui.click_entry(ui.active_side(),files,paths[1].clone(),gpui::Modifiers { control:true,..Default::default() },cx);
                assert_eq!(ui.selection(),paths);
            });
            draw(win,cx);
            send_key(win,cx,"f2");
        }).unwrap();
        bulk_preview_ready(cx,entity).await;
        let (destinations,tab,depth,focus) = cx.update_window(handle,|_,win,cx| {
            draw(win,cx);
            let ui=entity.read(cx);
            let initial=ui.browser.active_tab().id();
            let focus=crate::bulk_rename::RenameFocus::capture(ui);
            let depth=ui.undo_stack.len();
            let shown=ui.bulk_rename.as_ref().unwrap().preview.as_ref().unwrap();
            assert!(shown.can_apply());
            assert_eq!(ui.selection(),paths);
            assert!(shown.entries.iter().map(|row|&row.source).eq(paths.iter()));
            let targets:Vec<_>=shown.entries.iter().map(|e|e.destination.clone()).collect();
            // Both destinations become occupied after preview. This tests
            // the real, audited refusal on any OS, not a substitute move.
            for path in &targets { std::fs::write(path,"occupied").unwrap(); }
            click("bulk-apply",win,cx);
            assert!(entity.read(cx).transfers.busy);
            // Still in one UI callback: the worker cannot report yet.
            if scenario=="new-tab" {
                send_key(win,cx,"ctrl-t");
                assert_ne!(entity.read(cx).browser.active_tab().id(),initial);
            }
            if scenario!="original" {
                entity.update(cx,|ui,cx| {
                    ui.click_entry(ui.active_side(),files,marker.clone(),Default::default(),cx);
                    ui.click_entry(ui.active_side(),files,other.clone(),gpui::Modifiers { control:true,..Default::default() },cx);
                });
                assert_eq!(entity.read(cx).selection(),[marker.clone(),other.clone()]);
            }
            (targets,entity.read(cx).browser.active_tab().id(),depth,focus)
        }).unwrap();
        wait_for_operation(cx,entity).await;
        cx.update_window(handle,|_,win,cx| {
            draw(win,cx);
            let ui=entity.read(cx);
            assert_eq!(ui.browser.active_tab().id(),tab);
            assert_eq!(ui.undo_stack.len(),depth);
            assert_eq!(ui.bulk_rename_errors.len(),2,"{}",ui.status);
            for (i,dest) in destinations.iter().enumerate() {
                assert_eq!(std::fs::read_to_string(dest).unwrap(),"occupied");
                assert_eq!(std::fs::read_to_string(&paths[i]).unwrap(),format!("fixture {i}"));
            }
            send_key(win,cx,"escape");
            let ui=entity.read(cx);
            assert!(ui.bulk_rename_errors.is_empty());
            if scenario=="original" {
                assert_eq!(ui.selection(),paths);
            } else {
                assert_eq!(ui.selection(),[marker.clone(),other.clone()],"{scenario}: rename replaced the new selection");
            }
            // In isolation, exercise the same UI completion with a last
            // destination. No successful MoveFileW or receipt is simulated.
            entity.update(cx,|ui,_|focus.complete(ui,destinations.last().cloned()));
            let ui=entity.read(cx);
            if scenario=="original" {
                assert_eq!(ui.selected.as_ref(),destinations.last());
                assert_eq!(ui.anchor.as_ref(),destinations.last());
                assert!(ui.marked.is_empty());
            } else {
                assert_eq!(ui.selection(),[marker.clone(),other.clone()]);
                assert_eq!(ui.selected.as_ref(),Some(&other));
                assert_eq!(ui.anchor.as_ref(),Some(&other));
                send_key(win,cx,"ctrl-c");
                assert_eq!(clipboard::read_files().unwrap().unwrap().paths,[marker.clone(),other.clone()]);
                if scenario=="new-tab" { send_key(win,cx,"ctrl-w"); }
            }
        }).unwrap();
    }
}

async fn check_bulk_snapshot(cx:&mut gpui::AsyncApp,handle:gpui::AnyWindowHandle,entity:&Entity<Explorer>,files:&std::path::Path) {

    let old=files.join("Занято.txt");
    let other=files.join("Пояснение.txt");
    let parked=files.parent().unwrap().join("group-original.txt");
    let replacement=files.parent().unwrap().join("group-new.txt");
    cx.update_window(handle,|_,win,cx| {
        entity.update(cx,|ui,_| {
            ui.dirs.cache.insert(files.to_owned(),Arc::new(browser::scan_directory(files,100).unwrap()));
            ui.marked=vec![other.clone(),old.clone()].into();
            ui.selected=Some(other.clone());
        });
        draw(win,cx);
        send_key(win,cx,"f2");
    }).unwrap();
    bulk_preview_ready(cx,entity).await;
    cx.update_window(handle,|_,win,cx| {
        draw(win,cx);
        let ui=entity.read(cx);
        let first=ui.bulk_rename.as_ref().unwrap().preview.as_ref().unwrap();
        assert!(first.can_apply());
        assert_eq!(first.entries[0].source,other);
        assert_eq!(first.entries[1].source,old);
        let input=ui.bulk_template_input.clone();
        // Replace the second file *after* the first successful preview.
        // Even a refreshed listing must not silently enrol the replacement.
        std::fs::rename(&old,&parked).unwrap();
        std::fs::write(&old,"new drawing at same path").unwrap();
        entity.update(cx,|ui,_|{
            ui.dirs.cache.insert(files.to_owned(),Arc::new(browser::scan_directory(files,100).unwrap()));
        });
        input.update(cx,|edit,cx|edit.replace_all("РД-{n}{ext}",win,cx));
    }).unwrap();
    bulk_preview_ready(cx,entity).await;
    cx.update_window(handle,|_,win,cx| {
        draw(win,cx);
        let ui=entity.read(cx);
        let second=ui.bulk_rename.as_ref().unwrap().preview.as_ref().unwrap();
        assert_eq!(second.entries[0].destination,files.join("РД-1.txt"));
        assert!(second.entries[0].error.is_none());
        assert!(!second.can_apply(),"template edit silently accepted a replacement file in the group");
        let message=crate::messages::bulk_rename_error(second.entries[1].error.as_ref().unwrap());
        assert!(message.contains("изменился") && message.contains("заново"),"{message}");
        assert!(RECTS.with_borrow(|r|r.contains_key("bulk-errors") && !r.contains_key("bulk-apply")));
        assert_eq!(ui.operation_journal.as_ref().unwrap().recent(5).unwrap().len(),2);
        assert_eq!(std::fs::read_to_string(&other).unwrap(),"");
        assert_eq!(std::fs::read_to_string(&old).unwrap(),"new drawing at same path");
        assert_eq!(std::fs::read_to_string(&parked).unwrap(),"original");
        assert!(!files.join("РД-1.txt").exists() && !files.join("РД-2.txt").exists());
        click("bulk-cancel",win,cx);
        std::fs::rename(&old,&replacement).unwrap();
        std::fs::rename(&parked,&old).unwrap();
        entity.update(cx,|ui,cx| {
            ui.dirs.cache.insert(files.to_owned(),Arc::new(browser::scan_directory(files,100).unwrap()));
            ui.click_entry(ui.active_side(),files,old.clone(),Default::default(),cx);
        });
    }).unwrap();
}

async fn check_delete_keys(cx:&mut gpui::AsyncApp,handle:gpui::AnyWindowHandle,entity:&Entity<Explorer>,files:&std::path::Path) {
    async fn checked(cx:&gpui::AsyncApp,entity:&Entity<Explorer>) {
        for _ in 0..250 {
            if cx.update(|cx| !matches!(entity.read(cx).confirm_recycle,Some(DeleteRequest::Checking{..}))) { return; }
            cx.background_executor().timer(Duration::from_millis(20)).await;
        }
        panic!("delete preparation timed out");
    }
    // Disable both journal routes. No probe below may execute a deletion.
    let journal = cx.update(|cx|entity.update(cx,|ui,_| {
        ui.transfers.parallel = None;
        ui.operation_journal.take().unwrap()
    }));
    let marker=files.join("Занято.txt");
    let other=files.join("Пояснение.txt");
    cx.update_window(handle,|_,win,cx| {
        draw(win,cx);
        assert_eq!(entity.read(cx).selection(),[marker.clone()]);
        // The update below cannot receive any worker result before it returns.
        // Neither a held key nor a previous choice can skip the preparation phase.
        send_key(win,cx,"delete");
        assert!(entity.read(cx).confirm_recycle.is_some());
        assert!(RECTS.with_borrow(|r|r.contains_key("dialog-cancel") && !r.contains_key("dialog-confirm")),
            "Delete synchronously prepared and armed confirmation on the window thread");
        send_key(win,cx,"tab");
        send_key(win,cx,"enter");
        assert!(entity.read(cx).confirm_recycle.is_some() && !entity.read(cx).transfers.busy);
        send_key(win,cx,"escape");
        assert!(entity.read(cx).confirm_recycle.is_none());
        // Start another check before the previous worker can return.
        send_key(win,cx,"delete");
        entity.update(cx,|ui,_|ui.selected=Some(other.clone()));
    }).unwrap();
    checked(cx,entity).await;
    cx.update(|cx| {
        let ui=entity.read(cx);
        assert!(ui.confirm_recycle.is_none() && ui.status.contains("Выделение изменилось"),"{}",ui.status);
        assert_eq!(ui.selected.as_ref(),Some(&other));
    });
    let original=files.parent().unwrap().join("delete-original.txt");
    for group in [false,true] {
        let replacement=files.parent().unwrap().join(format!("delete-replacement-{group}.txt"));
        cx.update_window(handle,|_,win,cx| {
            entity.update(cx,|ui,_| {
                ui.dirs.cache.insert(files.to_owned(),Arc::new(browser::scan_directory(files,100).unwrap()));
                ui.marked=if group {vec![other.clone(),marker.clone()].into()} else {Default::default()};
                ui.selected=Some(marker.clone());
            });
            draw(win,cx);
            std::fs::rename(&marker,&original).unwrap();
            std::fs::write(&marker,"different drawing at the selected path").unwrap();
            send_key(win,cx,"delete");
            assert!(matches!(entity.read(cx).confirm_recycle,Some(DeleteRequest::Checking{..})));
        }).unwrap();
        checked(cx,entity).await;
        cx.update(|cx| {
            let ui=entity.read(cx);
            assert!(ui.confirm_recycle.is_none(),"armed a delete for a file that replaced the selection");
            assert!(ui.status.contains("изменил") && !ui.transfers.busy,"{}",ui.status);
            assert_eq!(std::fs::read_to_string(&marker).unwrap(),"different drawing at the selected path");
            assert_eq!(std::fs::read_to_string(&original).unwrap(),"original");
            assert_eq!(std::fs::read_to_string(&other).unwrap(),"");
            std::fs::rename(&marker,&replacement).unwrap();
            std::fs::rename(&original,&marker).unwrap();
        });
    }
    cx.update_window(handle,|_,win,cx| {
        entity.update(cx,|ui,cx| {
            ui.dirs.cache.insert(files.to_owned(),Arc::new(browser::scan_directory(files,100).unwrap()));
            ui.click_entry(ui.active_side(),files,marker.clone(),Default::default(),cx);
        });
        draw(win,cx);
        send_key(win,cx,"delete");
    }).unwrap();
    checked(cx,entity).await;
    cx.update_window(handle,|_,win,cx| {
        draw(win,cx);
        assert!(entity.read(cx).confirm_recycle.is_some());
        let origin=rect("delete-origin");
        assert!(origin.bottom()<rect("dialog-cancel").top());
        assert!(origin.left()>=px(0.) && origin.right()<=win.viewport_size().width);
        win.dispatch_event(PlatformInput::KeyDown(gpui::KeyDownEvent {
            keystroke:gpui::Keystroke::parse("delete").unwrap(), is_held:true, prefer_character_input:false,
        }),cx);
        draw(win,cx);
        assert!(entity.read(cx).confirm_recycle.is_some(),"held Delete approved its own prompt");
        for key in ["delete","ctrl-t","ctrl-a","home"] { send_key(win,cx,key); }
        assert_eq!(entity.read(cx).browser.tab_count(),1);
        assert_eq!(entity.read(cx).selection(),[marker.clone()]);
        assert!(entity.read(cx).confirm_recycle.is_some());
        send_key(win,cx,"escape");
        assert!(entity.read(cx).confirm_recycle.is_none());
        // Plain Recycle keeps its established Enter action.
        send_key(win,cx,"delete");
    }).unwrap();
    checked(cx,entity).await;
    cx.update_window(handle,|_,win,cx| {
        draw(win,cx);
        send_key(win,cx,"enter");
        assert!(entity.read(cx).status.contains("Журнал операций недоступен"));
        check_delete_choices(win,cx,entity,files,&journal);
        entity.update(cx,|ui,_|ui.operation_journal=Some(journal));
    }).unwrap();
}

fn check_delete_choices(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>,files:&std::path::Path,journal:&OperationJournal) {
    let marker=files.join("Занято.txt");
    // A simulated non-recyclable destination uses the safe default. Only a
    // deliberate Tab+Enter or matching click can reach the absent journal.
    for action in ["enter","tab","click","retarget"] {
        entity.update(cx,|ui,_| {
            let plan = Plan::prepare(Action::Delete,&marker,None).unwrap();
            ui.confirm_recycle = Some(DeleteRequest::Confirm(PendingDelete::new(ui.browser.active_tab().id(),vec![(marker.clone(),plan)])));
        });
        draw(win,cx);
        assert!(matches!(&entity.read(cx).confirm_recycle,Some(DeleteRequest::Confirm(pending)) if !pending.approve));
        assert!(rect("delete-origin").bottom()<rect("dialog-confirm").top());
        send_key(win,cx,"delete");
        match action {
            "click" => click("dialog-confirm",win,cx),
            "retarget" => {
                entity.update(cx,|ui,_|ui.selected=Some(files.join("Пояснение.txt")));
                click("dialog-confirm",win,cx);
            }
            _ => {
                if action == "tab" { send_key(win,cx,"tab"); }
                send_key(win,cx,"enter");
            }
        }
        let ui = entity.read(cx);
        let reason = match action { "enter"=>"Удаление отменено", "retarget"=>"Выделение изменилось", _=>"Журнал операций недоступен" };
        assert!(ui.confirm_recycle.is_none() && ui.status.contains(reason),"{action}: {}",ui.status);
        assert!(!ui.transfers.busy);
    }
    // A successful permanent deletion must not let Ctrl+Z undo an unrelated
    // file creation. Model only its returned receipt, with both journal
    // routes still disabled. The plan is never submitted or executed.
    let depth = entity.update(cx,|ui,cx| {
        let depth = ui.undo_stack.len();
        let mut receipt = ui.undo_stack.last().unwrap().receipts[0].clone();
        assert!(receipt.can_undo());
        receipt.action = Action::Delete;
        receipt.source = marker.clone();
        receipt.destination = None;
        assert!(!receipt.can_undo());
        let plan = Plan::prepare(Action::Delete,&marker,None).unwrap();
        ui.report_deletion(&[(plan,Ok(receipt))],cx);
        assert!(ui.status.contains("Удалено безвозвратно: 1"));
        assert!(!ui.status.contains("Корзин") && !ui.status.contains("Ctrl+Z"));
        assert_eq!(ui.undo_stack.last().unwrap().command_label(),None);
        depth
    });
    send_key(win,cx,"ctrl-z");
    let ui = entity.read(cx);
    assert!(ui.status.contains("Безопасная отмена недоступна"),"Ctrl+Z reached an earlier action: {}",ui.status);
    assert_eq!(ui.undo_stack.len(),depth+1);
    assert!(ui.undo_stack.last().unwrap().receipts.is_empty());
    assert!(!ui.transfers.busy);
    entity.update(cx,|ui,cx| {
        ui.undo_stack.truncate(depth);
        let previous = ui.undo_stack.last().unwrap().receipts[0].clone();
        let label = ui.undo_stack.last().unwrap().command_label().unwrap();
        // No successful deletion: there should be no new barrier.
        let plan = Plan::prepare(Action::Delete,&marker,None).unwrap();
        ui.report_deletion(&[(plan,Err(std::io::Error::other("отказ")))],cx);
        assert_eq!(ui.undo_stack.len(),depth);
        assert_eq!(ui.undo_stack.last().unwrap().command_label(),Some(label));
        // Exercise presentation of a mixed batch with one reversible receipt.
        let mut permanent = previous.clone();
        permanent.action = Action::Delete;
        ui.status = "Готово. Ctrl+Z — отменить.".into();
        ui.push_undo(vec![previous,permanent],"группа".into(), cx);
        assert!(ui.status.contains("1 из 2") && !ui.status.contains("Корзин"));
        assert_eq!(ui.undo_stack.last().unwrap().command_label().as_deref(),Some("Отменить частично: группа"));
        ui.undo_stack.truncate(depth);
    });
    assert_eq!(journal.recent(10).unwrap().len(),2);
    assert_eq!(std::fs::read_to_string(marker).unwrap(),"original");
}

async fn check_archive_undo(cx: &mut gpui::AsyncApp, handle: gpui::AnyWindowHandle, entity: &Entity<Explorer>, root:&std::path::Path) {
    let marker = root.join("zip-check/plan.txt");
    let invalid = root.join("invalid.zip");
    std::fs::write(&invalid,"invalid").unwrap();
    let before = cx.update(|cx| {
        let ui = entity.read(cx);
        assert!(ui.undo_stack.last().unwrap().command_label().is_some());
        ui.undo_stack.len()
    });
    entity.update(cx,|ui,cx|ui.extract_archive_here(invalid,cx));
    wait_for_operation(cx,entity).await;
    entity.update(cx,|ui,cx| {
        assert_eq!(ui.undo_stack.len(),before);
        assert!(!ui.transfers.report.as_ref().unwrap().failures.is_empty());
        ui.extract_archive_here(root.join("zip-check.zip"),cx);
    });
    wait_for_operation(cx,entity).await;
    assert_eq!(std::fs::read_to_string(&marker).unwrap(),"isolated");
    cx.update_window(handle,|_,win,cx| {
        // Shield the older file operation in case a regression lets Undo through.
        let journal = entity.update(cx,|ui,_| {
            assert!(ui.status.contains("Отмена недоступна"),"{}",ui.status);
            assert!(ui.transfers.report.as_ref().unwrap().failures[0].route.label.starts_with("Распаковка →"));
            ui.operation_journal.take().unwrap()
        });
        draw(win,cx);
        send_key(win,cx,"ctrl-z");
        let ui = entity.read(cx);
        assert!(ui.status.contains("распаковк") && ui.status.contains("недоступна"),
            "Ctrl+Z skipped the extracted archive: {}",ui.status);
        assert_eq!(ui.undo_stack.len(),before+1);
        assert!(ui.undo_stack.last().unwrap().command_label().is_none());
        entity.update(cx,|ui,_|ui.operation_journal=Some(journal));
    }).unwrap();
    assert_eq!(std::fs::read_to_string(marker).unwrap(),"isolated");

    // A separate transfer fails while the extraction error is still unread.
    // Retry only that transfer, not the ZIP. The unread error must survive.
    let source = root.join("retry-after-zip.txt");
    let target = root.join("retry-after-zip");
    let parked = root.join("retry-after-zip.offline");
    std::fs::create_dir(&target).unwrap();
    std::fs::write(&source,"recovered").unwrap();
    let mut zone = DropZone::default();
    zone.add(&source).unwrap();
    std::fs::rename(&source,&parked).unwrap();
    let original = entity.update(cx,|ui,cx|{
        let original = ui.transfers.report.as_ref().unwrap().failures[0].clone();
        ui.request_transfer(Transfer {
            cut: None, zone,target:target.clone(),copy:true,keep_both: false, new_only: false,reviewed:Vec::new(),restore_failed:false,import:None,
        },cx);
        original
    });
    for _ in 0..400 {
        if !cx.update(|cx|entity.read(cx).transfers.occupied()) { break; }
        cx.background_executor().timer(Duration::from_millis(20)).await;
    }
    std::fs::rename(&parked,&source).unwrap();
    let mixed = cx.update_window(handle,|_,win,cx|{
        draw(win,cx);
        let ui = entity.read(cx);
        let report = ui.transfers.report.as_ref().unwrap();
        assert_eq!(report.failures.len(),2);
        assert_eq!(ui.transfers.retry_count(),1);
        let id = report.id;
        click("transfer-retry",win,cx);
        id
    }).unwrap();
    for _ in 0..400 {
        if !cx.update(|cx| {
            let ui = entity.read(cx);
            ui.retry_preparing.is_some() || ui.transfers.occupied()
        }) { break; }
        cx.background_executor().timer(Duration::from_millis(20)).await;
    }
    assert_eq!(std::fs::read_to_string(target.join("retry-after-zip.txt")).unwrap(),"recovered");
    entity.update(cx,|ui,_| {
        assert!(!ui.transfers.occupied());
        assert_eq!(ui.transfers.retry_count(),0);
        ui.transfers.dismiss(mixed);
        let remaining = ui.transfers.report.as_ref().expect("unrelated error lost");
        assert_eq!(remaining.failures,[original]);
        assert_eq!(remaining.targets,[root.to_owned()]);
        let id=remaining.id;
        ui.transfers.dismiss(id);
        assert!(ui.transfers.report.is_none());
    });
}

// Exercise the actual settings draft, keyboard route and background commit.
async fn check_compact_setting(cx: &mut gpui::AsyncApp, handle: gpui::AnyWindowHandle, entity: &Entity<Explorer>) {
    for (save, expected) in [(false,false), (true,true), (true,false)] {
        cx.update_window(handle, |_,win,cx| {
            draw(win,cx);
            let initial = entity.read(cx).compact_panels;
            send_key(win,cx,"ctrl-,");
            for _ in 0..4 { send_key(win,cx,"down"); }
            send_key(win,cx,"space");
            let ui = entity.read(cx);
            assert_eq!(ui.compact_panels, initial);
            assert_eq!(ui.settings.as_ref().unwrap().compact_panels, !initial);
            send_key(win,cx,if save { "enter" } else { "escape" });
        }).unwrap();
        for _ in 0..250 {
            if cx.update(|cx| entity.read(cx).settings.is_none()) { break; }
            cx.background_executor().timer(Duration::from_millis(20)).await;
        }
        cx.update_window(handle, |_,win,cx| {
            draw(win,cx);
            let ui = entity.read(cx);
            assert!(ui.settings.is_none(), "settings did not close");
            assert_eq!(ui.compact_panels,expected);
            assert_eq!(layout::row_height(),24.);
            let store = ui.workspaces.as_ref().unwrap();
            let value = store.value(crate::appearance::COMPACT_KEY).unwrap();
            let persisted = if save { Some(if expected { "1" } else { "0" }) } else { None };
            assert_eq!(value.as_deref(), persisted);
            if save {
                assert_eq!(store.value(crate::appearance::DENSITY_KEY).unwrap().as_deref(),Some("1"));
            }
        }).unwrap();
    }
}

// A late failure in the last settings value must not silently save the
// earlier values or apply them to the live app. Retry the same draft.
async fn check_settings_commit(cx: &mut gpui::AsyncApp, handle: gpui::AnyWindowHandle, entity: &Entity<Explorer>) {
    use filemanager_core::{update::Channel, workspace::WorkspaceStore};
    let db = WorkspaceStore::default_path();
    let store = WorkspaceStore::open(&db).unwrap();
    let original = [crate::updates::CHANNEL_KEY, crate::icons::ENABLED_KEY, crate::STACK_VERSIONS, crate::FAVORITE_STARS]
        .map(|key| store.value(key).unwrap().unwrap());
    let original_prefs = store.load_preferences().unwrap();
    let sql = rusqlite::Connection::open(&db).unwrap();
    sql.execute_batch("CREATE TRIGGER reject_setting BEFORE INSERT ON app_values
        WHEN NEW.name='favorite_stars' BEGIN SELECT RAISE(ABORT,'test save failure'); END;").unwrap();
    cx.update_window(handle, |_,win,cx| {
        draw(win,cx);
        send_key(win,cx,"ctrl-,");
        entity.update(cx,|ui,cx| {
            let s = ui.settings.as_mut().unwrap();
            s.system_theme = true;
            cx.notify();
        });
        send_key(win,cx,"space");
        assert!(!entity.read(cx).settings.as_ref().unwrap().system_theme);
        entity.update(cx, |ui,cx| {
            let s = ui.settings.as_mut().unwrap();
            s.draft = original_prefs;
            s.draft.show_hidden = !original_prefs.show_hidden;
            s.update_channel = Channel::Beta;
            s.system_icons = original[1] != "1";
            s.stack_versions = original[2] != "1";
            s.favorite_stars = original[3] != "1";
            cx.notify();
        });
        send_key(win,cx,"enter");
    }).unwrap();
    for _ in 0..250 {
        if cx.update(|cx| entity.read(cx).settings.as_ref().is_some_and(|s| !s.saving && s.error.is_some())) { break; }
        cx.background_executor().timer(Duration::from_millis(20)).await;
    }
    cx.update(|cx| {
        let ui = entity.read(cx);
        let s = ui.settings.as_ref().unwrap();
        assert!(s.error.is_some() && !s.saving);
        assert_eq!(ui.show_hidden, original_prefs.show_hidden);
        assert_eq!(ui.updates.channel.key(), original[0]);
        assert_eq!(ui.icons.enabled, original[1]=="1");
        assert_eq!(ui.stack_versions, original[2]=="1");
        assert_eq!(ui.favorite_stars, original[3]=="1");
    });
    assert_eq!(store.load_preferences().unwrap(),original_prefs);
    assert_eq!([crate::updates::CHANNEL_KEY, crate::icons::ENABLED_KEY, crate::STACK_VERSIONS, crate::FAVORITE_STARS]
        .map(|key| store.value(key).unwrap().unwrap()), original);
    sql.execute_batch("DROP TRIGGER reject_setting").unwrap();
    for restore in [false,true] {
        cx.update_window(handle, |_,win,cx| {
            draw(win,cx);
            if restore {
                send_key(win,cx,"ctrl-,");
                entity.update(cx, |ui,cx| {
                    let s=ui.settings.as_mut().unwrap();
                    s.draft=original_prefs;
                    s.update_channel=Channel::from_key(&original[0]);
                    s.system_icons=original[1]=="1";
                    s.stack_versions=original[2]=="1";
                    s.favorite_stars=original[3]=="1";
                    cx.notify();
                });
            }
            send_key(win,cx,"enter");
        }).unwrap();
        for _ in 0..250 {
            if cx.update(|cx| entity.read(cx).settings.is_none()) { break; }
            cx.background_executor().timer(Duration::from_millis(20)).await;
        }
        cx.update(|cx| assert!(entity.read(cx).settings.is_none()));
        let expected = if restore { original.clone() } else {
            ["beta".into(), if original[1]=="1" {"0".into()} else {"1".into()},
             if original[2]=="1" {"0".into()} else {"1".into()}, if original[3]=="1" {"0".into()} else {"1".into()}]
        };
        assert_eq!([crate::updates::CHANNEL_KEY, crate::icons::ENABLED_KEY, crate::STACK_VERSIONS, crate::FAVORITE_STARS]
            .map(|key| store.value(key).unwrap().unwrap()),expected);
        assert_eq!(store.load_preferences().unwrap().show_hidden, if restore {original_prefs.show_hidden} else {!original_prefs.show_hidden});
    }
}
