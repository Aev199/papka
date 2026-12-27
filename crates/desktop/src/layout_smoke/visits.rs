//! Returning to a visit must revalidate paths before making them actionable.
use super::*;
use std::path::Path;

pub(super) fn drawings(root: &Path, name: &str) -> (PathBuf, [PathBuf; 3]) {
    let folder = root.join(name);
    std::fs::create_dir(&folder).unwrap();
    let paths = ["A.dwg", "B.dwg", "C.dwg"].map(|name| folder.join(name));
    for path in &paths { std::fs::write(path, "fixture").unwrap(); }
    (folder, paths)
}

// A forced read during an existing scan must ignore the pre-return result.
pub(super) fn finish_refresh(ui: &mut Explorer, folder: &Path, request: u64, old: Result<browser::Listing,String>) {
    let visible = [folder.to_owned()].into_iter().collect();
    assert_eq!(ui.dirs.finish(folder,request,old,&visible), directories::Finished::Reload);
    let refresh = ui.dirs.begin(folder,true).unwrap();
    let read = browser::scan_directory(folder,100).unwrap();
    assert_eq!(ui.dirs.finish(folder,refresh,Ok(read),&visible), directories::Finished::Stored);
}

pub(super) fn check_reopen_visit(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>, root: &Path) {
    let (folder,[first,middle,last]) = drawings(root,"reopen");
    entity.update(cx, |ui,_| {
        ui.transfers = Default::default();
        ui.browser.new_tab(ui.active_side(),&folder).unwrap();
        ui.initialize_new_tab_view();
        ui.dirs.cache.insert(folder.clone(),Arc::new(browser::scan_directory(&folder,100).unwrap()));
    });
    win.focus(&entity.read(cx).focus_handle.clone(),cx);
    let anchor = entity.read(cx).browser.active_pane().path.clone();
    entity.update(cx, |ui,cx| {
        let side = ui.active_side();
        let index = ui.browser.active_group().active_tab;
        ui.browser.toggle_pin(side,index);
        ui.navigate_side(side,root,None,cx);
        assert_ne!(ui.browser.active_pane().path,anchor);
    });
    draw(win,cx);
    send_key(win,cx,"alt-home");
    entity.update(cx, |ui,_| {
        assert_eq!(ui.browser.active_pane().path,anchor);
        assert_eq!(ui.browser.active_tab().pin_path.as_ref(),Some(&anchor));
        let index = ui.browser.active_group().active_tab;
        ui.browser.toggle_pin(ui.active_side(),index);
        assert!(ui.browser.active_tab().pin_path.is_none());
    });
    draw(win,cx);
    for key in ["ctrl-1", "home", "shift-down", "shift-down"] { send_key(win,cx,key); }
    assert_eq!(entity.read(cx).selection(), [first.clone(), middle.clone(), last.clone()]);
    send_key(win,cx,"ctrl-w");
    assert_eq!(entity.read(cx).browser.tab_count(), 1);
    // A delayed watch event for a now hidden folder must retire the read
    // without replacing an unrelated message.
    entity.update(cx, |ui,cx| {
        let snapshot = browser::scan_directory(&folder,100).unwrap();
        let request = ui.dirs.begin(&folder,true).unwrap();
        ui.dirs.start_refresh([folder.clone()]);
        ui.status = "Скопировано".into();
        let parked = root.join("hidden-B.dwg");
        std::fs::rename(&middle,&parked).unwrap();
        ui.invalidate_hidden_directory(&folder,cx);
        assert_eq!(ui.dirs.finish(&folder,request,Ok(snapshot),&Default::default()),directories::Finished::Stale);
        assert!(!ui.dirs.cache.contains_key(&folder));
        assert_eq!(ui.status,"Скопировано");
        assert_eq!(ui.dirs.refresh_ended(&folder),None);
        std::fs::rename(parked,&middle).unwrap();
    });
    let stale = entity.update(cx, |ui,_| ui.dirs.begin(&folder,true).unwrap());
    let old = browser::scan_directory(&folder,100).unwrap();
    std::fs::remove_file(middle).unwrap();
    send_key(win,cx,"ctrl-shift-t");
    entity.update(cx, |ui,_| {
        assert_eq!(ui.browser.tab_count(), 2);
        assert!(ui.selection().is_empty(), "never act on a stale folder");
        assert!(ui.browser.active_pane().pending_view().is_some());
        finish_refresh(ui,&folder,stale,Ok(old));
    });
    draw(win,cx);
    let ui = entity.read(cx);
    assert_eq!(ui.selection(), [first.clone(), last.clone()]);
    assert_eq!(ui.selected.as_ref(), Some(&last));
    assert_eq!(ui.anchor.as_ref(), Some(&first));
    send_key(win,cx,"shift-up");
    assert_eq!(entity.read(cx).selection(), [first]);

    // The listing can fail while individual files are still reachable.
    // A stale mark must not open a destructive prompt on the error surface.
    let replace = |cx:&mut App,path:&Path,listing| entity.update(cx,|ui,_| {
        let request = ui.dirs.begin(path,true).unwrap();
        assert_eq!(ui.dirs.finish(path,request,listing,&[folder.clone()].into_iter().collect()),directories::Finished::Stored);
        ui.listing_replaced(path);
    });
    send_key(win,cx,"ctrl-a");
    let both = entity.read(cx).selection();
    assert_eq!(both.len(),2);
    replace(cx,&root.join("elsewhere"),Err("other folder".into()));
    assert_eq!(entity.read(cx).selection(),both,"late failure in another pane stole selection");
    for state in ["list","confirm","menu","rename"] {
        match state {
            "confirm" => {
                send_key(win,cx,"delete");
                assert!(entity.read(cx).confirm_recycle.is_some());
            }
            "menu" => {
                entity.update(cx,|ui,cx|ui.open_menu(gpui::point(px(20.),px(24.)),MenuTarget::Entry(both[0].clone()),cx));
                draw(win,cx);
                assert!(entity.read(cx).context_menu.is_some());
            }
            "rename" => {
                send_key(win,cx,"f2");
                assert!(entity.read(cx).renaming.is_some());
            }
            _ => {}
        }
        replace(cx,&folder,Err("access denied".into()));
        draw(win,cx);
        if state=="list" { send_key(win,cx,"delete"); }
        let ui = entity.read(cx);
        assert!(ui.confirm_recycle.is_none(),"failed listing left an actionable Delete prompt");
        assert!(ui.selection().is_empty() && ui.anchor.is_none() && ui.selected.is_none());
        assert!(ui.dirs.errors.contains_key(&folder));
        assert!(ui.context_menu.is_none() && ui.renaming.is_none());
        if state=="confirm" { assert!(ui.status.contains("Удаление отменено")); }
        replace(cx,&folder,Ok(browser::scan_directory(&folder,100).unwrap()));
        draw(win,cx);
        assert!(entity.read(cx).selection().is_empty(),"retry must not re-arm a hidden command");
        send_key(win,cx,"home");
        assert_eq!(entity.read(cx).selection(),[both[0].clone()]);
        assert!(both.iter().all(|path|std::fs::read_to_string(path).unwrap()=="fixture"));
    }

    // Sorted views must not pin every visited listing after cache eviction.
    entity.update(cx, |ui,_| {
        let visible = ui.visible_directories().into_iter().collect();
        let mut visits = Vec::new();
        for n in 0..24 {
            let (path, _) = drawings(root, &format!("cache-{n}"));
            let request = ui.dirs.begin(&path, false).unwrap();
            let listing = browser::scan_directory(&path, 100).unwrap();
            assert_eq!(ui.dirs.finish(&path,request,Ok(listing),&visible),directories::Finished::Stored);
            ui.listing_replaced(&path);
            let (listing, _) = ui.folder_view(ui.active_side(), &path).unwrap();
            visits.push((path, Arc::downgrade(&listing)));
        }
        assert!(ui.dirs.cache.contains_key(&folder), "the visible folder must survive");
        assert!(!ui.dirs.cache.contains_key(&visits[0].0));
        for (path, listing) in visits {
            assert_eq!(listing.upgrade().is_some(), ui.dirs.cache.contains_key(&path),
                "an evicted snapshot is still held by its sorted view");
        }
    });
}

// Use separate mouse down and up: a directory notification can land between
// them. A plain right press should not navigate until the original row is
// known to still exist in this pane.
pub(super) fn check_entry_release(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>,root:&Path) {
    let (folder,[first,middle,last]) = drawings(root,"right-release");
    let last_row = || RECTS.with_borrow(|r| r["list-entry-name"].iter()
        .max_by(|a,b|a.bottom().partial_cmp(&b.bottom()).unwrap()).unwrap().center());
    let parked = root.join("outside.dwg");
    let refresh = |cx:&mut App| refresh_drawings(cx,entity,&folder);
    refresh(cx);
    entity.update(cx,|ui,cx|ui.navigate_side(ui.active_side(),&folder,None,cx));
    draw(win,cx);
    for action in ["remove","filter","offline","keep"] {
        send_key(win,cx,"home");
        assert_eq!(entity.read(cx).selection(),[first.clone()]);
        let position = last_row();
        win.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
            button:MouseButton::Right,position,click_count:1,..Default::default()
        }),cx);
        assert_eq!(entity.read(cx).right_drag.as_ref().unwrap().clicked,last);
        match action {
            "remove" => { std::fs::rename(&last,&parked).unwrap(); refresh(cx); }
            "filter" => entity.update(cx,|ui,cx|ui.set_kind_filter(Some(Kind::Sheets),cx)),
            "offline" => entity.update(cx,|ui,_| {
                let request = ui.dirs.begin(&folder,true).unwrap();
                let visible = [folder.clone()].into_iter().collect();
                assert_eq!(ui.dirs.finish(&folder,request,Err("offline".into()),&visible),directories::Finished::Stored);
                ui.listing_replaced(&folder);
            }),
            _ => refresh(cx),
        }
        draw(win,cx);
        let before = entity.read(cx).selection();
        win.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
            button:MouseButton::Right,position,click_count:1,..Default::default()
        }),cx);
        draw(win,cx);
        let ui = entity.read(cx);
        assert!(ui.right_drag.is_none());
        if action=="keep" {
            assert!(matches!(ui.context_menu.as_ref().map(|m|&m.target),Some(MenuTarget::Entry(path)) if path==&last));
            assert_eq!(ui.selection(),[last.clone()]);
            send_key(win,cx,"escape");
        } else {
            assert!(ui.context_menu.is_none(),"{action}: stale row reopened its menu");
            assert_eq!(ui.selection(),before);
            if action=="remove" { std::fs::rename(&parked,&last).unwrap(); refresh(cx); }
            else if action=="offline" { refresh(cx); }
            else { entity.update(cx,|ui,cx|ui.set_kind_filter(None,cx)); }
            draw(win,cx);
        }
    }

    // Once the menu is open it belongs to its original batch, never to
    // the neighbour the list picks after an external rename. "Copy" uses
    // the Linux process-local clipboard, not a Windows shell handler.
    for changed in ["last","member","none"] {
        send_key(win,cx,if changed=="member" {"ctrl-a"} else {"home"});
        let position = last_row();
        press_at(win,cx,MouseButton::Right,position);
        entity.update(cx,|ui,_| {
            let menu = ui.context_menu.as_mut().unwrap();
            assert!(matches!(&menu.target,MenuTarget::Entry(path) if path==&last));
            menu.keyboard.focused=Some("m-copy".into());
        });
        draw(win,cx);
        clipboard::write_files(std::slice::from_ref(&folder),false).unwrap();
        let moved = if changed=="member" {&first} else {&last};
        if changed!="none" { std::fs::rename(moved,&parked).unwrap(); }
        refresh(cx);
        draw(win,cx);
        if let Some(menu) = entity.read(cx).context_menu.as_ref() {
            assert_eq!(menu.keyboard.selected().unwrap().key,"m-copy");
            send_key(win,cx,"enter");
        }
        let files = clipboard::read_files().unwrap().unwrap();
        if changed=="none" {
            assert_eq!(files.paths,[last.clone()],"valid menu was dismissed");
        } else {
            assert_eq!(files.paths,[folder.clone()],"{changed}: old menu copied a different selection");
            let expected = if changed=="member" {vec![middle.clone(),last.clone()]} else {vec![middle.clone()]};
            assert_eq!(entity.read(cx).selection(),expected);
            std::fs::rename(&parked,moved).unwrap();
            refresh(cx);
            draw(win,cx);
        }
    }
}

fn refresh_drawings(cx:&mut App,entity:&Entity<Explorer>,folder:&Path) {
    entity.update(cx,|ui,_| {
        let request = ui.dirs.begin(folder,true).unwrap();
        let read = browser::scan_directory(folder,100).unwrap();
        let visible = [folder.to_owned()].into_iter().collect();
        assert_eq!(ui.dirs.finish(folder,request,Ok(read),&visible),directories::Finished::Stored);
        ui.listing_replaced(folder);
    });
}

/// A bounded scan can omit a real, still accessible file. Unlike an
/// offscreen virtual row, it is not part of this listing at all.
pub(super) fn check_partial_refresh(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>,root:&Path) {
    let (folder,all) = drawings(root,"partial-refresh");
    let refresh = |cx:&mut App| refresh_drawings(cx,entity,&folder);
    refresh(cx);
    entity.update(cx,|ui,cx|ui.navigate_side(ui.active_side(),&folder,None,cx));
    draw(win,cx);
    for mode in ["ctrl-1","ctrl-2","ctrl-3"] {
        send_key(win,cx,mode);
        assert_eq!(entity.read(cx).visible_directories().first(), Some(&folder),
            "the watch budget must prioritize the current folder over its ancestors");
        for action in ["group","single","rename"] {
            let group = action=="group";
            let partial = browser::scan_directory(&folder,2).unwrap();
            assert!(partial.truncated);
            let shown: Vec<_> = partial.entries.iter().map(|e|e.path.clone()).collect();
            let omitted = all.iter().find(|p|!shown.contains(p)).unwrap();
            if group {
                send_key(win,cx,"ctrl-a");
                assert_eq!(entity.read(cx).selection(),all);
            } else {
                entity.update(cx,|ui,cx|ui.click_entry(ui.active_side(),&folder,omitted.clone(),Default::default(),cx));
                draw(win,cx);
                assert_eq!(entity.read(cx).selection(),[omitted.clone()]);
            }
            if action=="rename" {
                send_key(win,cx,"f2");
                let input = entity.read(cx).rename_input.clone();
                input.update(cx,|edit,cx|edit.replace_all("Правка.dwg",win,cx));
                assert!(input.focus_handle(cx).is_focused(win));
            } else {
                send_key(win,cx,"delete");
                assert!(entity.read(cx).confirm_recycle.is_some());
            }
            entity.update(cx,|ui,_| {
                let request = ui.dirs.begin(&folder,true).unwrap();
                let visible = [folder.clone()].into_iter().collect();
                assert_eq!(ui.dirs.finish(&folder,request,Ok(partial),&visible),directories::Finished::Stored);
                ui.listing_replaced(&folder);
            });
            draw(win,cx);
            let expected = if group { shown } else { Vec::new() };
            if action=="rename" {
                let ui = entity.read(cx);
                assert!(ui.renaming.is_none(),"{mode}: unseen F2 still owns an omitted file");
                assert!(ui.focus_handle.is_focused(win) && ui.status.contains("не полностью"));
                entity.update(cx,|ui,cx|ui.commit_rename(win,cx));
                assert!(!entity.read(cx).transfers.busy);
            }
            assert_eq!(entity.read(cx).selection(),expected,"{mode}: a partial scan left hidden targets");
            assert!(entity.read(cx).confirm_recycle.is_none());
            assert_ne!(entity.read(cx).anchor.as_ref(),Some(omitted));
            clipboard::write_files(std::slice::from_ref(&folder),false).unwrap();
            send_key(win,cx,"ctrl-c");
            let actual = clipboard::read_files().unwrap().unwrap().paths;
            if group { assert_eq!(actual,expected); } else { assert_eq!(actual,[folder.clone()]); }
            refresh(cx);
            draw(win,cx);
            assert_eq!(entity.read(cx).selection(),expected,"a retry re-armed a hidden target");
            assert!(all.iter().all(|p|std::fs::read_to_string(p).unwrap()=="fixture"));
        }
        send_key(win,cx,"home");
        assert_eq!(entity.read(cx).selection(),[all[0].clone()]);
    }
}

/// A successful refresh can remove the very row hosting the F2 input.
/// Ordinary refreshes must preserve the text and focus instead.
pub(super) fn check_rename_source(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>,root:&Path) {
    let (folder,[_,_,last]) = drawings(root,"rename-source");
    let parked = root.join("moved-away.dwg");
    let input = entity.read(cx).rename_input.clone();
    let refresh = |cx:&mut App| refresh_drawings(cx,entity,&folder);
    refresh(cx);
    entity.update(cx,|ui,cx|ui.navigate_side(ui.active_side(),&folder,None,cx));
    draw(win,cx);
    for mode in ["ctrl-1","ctrl-2","ctrl-3"] {
        send_key(win,cx,mode);
        send_key(win,cx,"end");
        assert_eq!(entity.read(cx).selected.as_ref(),Some(&last));
        send_key(win,cx,"f2");
        input.update(cx,|edit,cx|edit.replace_all("Правка.dwg",win,cx));
        refresh(cx);
        draw(win,cx);
        assert!(input.focus_handle(cx).is_focused(win));
        assert_eq!(input.read(cx).value().as_ref(),"Правка.dwg");
        std::fs::rename(&last,&parked).unwrap();
        // A watcher may also see our own submitted rename before its
        // receipt. Exercise that guard without running a second job.
        entity.update(cx,|ui,_|ui.renaming.as_mut().unwrap().submitted=true);
        refresh(cx);
        entity.update(cx,|ui,_| {
            assert_eq!(ui.selected.as_ref(),Some(&last));
            ui.renaming.as_mut().unwrap().submitted=false;
        });
        refresh(cx);
        draw(win,cx);
        let ui=entity.read(cx);
        assert!(ui.renaming.is_none(),"{mode}: invisible rename input still owns the keyboard");
        assert!(ui.focus_handle.is_focused(win) && ui.selection().is_empty());
        assert!(ui.status.contains("Переименование отменено"));
        std::fs::rename(&parked,&last).unwrap();
        refresh(cx);
        draw(win,cx);
        // A delayed PressEnter cannot rename a file that has returned.
        entity.update(cx,|ui,cx|ui.commit_rename(win,cx));
        assert!(!entity.read(cx).transfers.busy && !folder.join("Правка.dwg").exists());
        assert_eq!(std::fs::read_to_string(&last).unwrap(),"fixture");
        send_key(win,cx,"home");
        assert_eq!(entity.read(cx).selection(),[folder.join("A.dwg")]);
    }
    send_key(win,cx,"ctrl-1");
}

pub(super) fn check_search_return(handle: gpui::AnyWindowHandle, cx: &mut App, entity: &Entity<Explorer>, root: &Path) {
    let (folder,[first,middle,last]) = drawings(root,"search-return");
    cx.update_window(handle, |_,win,cx| {
        entity.update(cx, |ui,cx| {
            ui.transfers = Default::default();
            ui.dirs.cache.insert(folder.clone(),Arc::new(browser::scan_directory(&folder,100).unwrap()));
            ui.navigate_side(ui.active_side(),&folder,None,cx);
            win.focus(&ui.focus_handle,cx);
        });
        draw(win,cx);
        for key in ["ctrl-1", "home", "shift-down", "shift-down"] { send_key(win,cx,key); }
        assert_eq!(entity.read(cx).selection(), [first.clone(), middle.clone(), last.clone()]);
    }).unwrap();
    for clear in [false, true] {
        let input = entity.read(cx).search_input.clone();
        cx.update_window(handle, |_,win,cx| {
            send_key(win,cx,"ctrl-f");
            input.update(cx, |input,cx| input.replace_all("dwg",win,cx));
        }).unwrap();
        let pending = cx.update_window(handle, |_,win,cx| {
            assert_eq!(entity.read(cx).search.query, "dwg");
            draw(win,cx);
            send_key(win,cx,"enter");
            assert!(entity.read(cx).search.active);
            send_key(win,cx,"shift-enter"); // restart: don't capture the empty result selection
            assert!(entity.read(cx).selection().is_empty());
            let request = entity.update(cx, |ui,_| ui.dirs.begin(&folder,true).unwrap());
            if clear {
                input.update(cx, |input,cx| input.replace_all("",win,cx));
            } else {
                std::fs::remove_file(&middle).unwrap();
                send_key(win,cx,"escape");
            }
            request
        }).unwrap();
        entity.update(cx, |ui,_| {
            assert!(!ui.search.active && ui.selection().is_empty());
            assert!(ui.browser.active_pane().pending_view().is_some(), "search lost the folder selection");
            finish_refresh(ui,&folder,pending,Err("stale".into()));
        });
        cx.update_window(handle, |_,win,cx| {
            draw(win,cx);
            let ui = entity.read(cx);
            assert_eq!(ui.selection(), [first.clone(), last.clone()]);
            assert_eq!(ui.selected.as_ref(), Some(&last));
            assert_eq!(ui.anchor.as_ref(), Some(&first));
            assert_eq!(ui.search_input.focus_handle(cx).is_focused(win),clear);
        }).unwrap();
    }
    // Following a result in the same folder wins over the parked selection.
    cx.update_window(handle, |_,win,cx| {
        entity.update(cx, |ui,cx| {
            ui.search.query = "dwg".into();
            ui.start_full_search(cx);
            let request = ui.dirs.begin(&folder,true).unwrap();
            ui.reveal_search_hit(first.clone(),false,cx);
            let read = browser::scan_directory(&folder,100).unwrap();
            let visible = [folder.clone()].into_iter().collect();
            assert_eq!(ui.dirs.finish(&folder,request,Ok(read),&visible), directories::Finished::Stored);
        });
        draw(win,cx);
        assert_eq!(entity.read(cx).selection(), [first]);
    }).unwrap();
}

// After filtering and entering a folder the next Backspace must navigate,
// even when two tabs have the same leaf and the UI is compact.
pub(super) fn check_filter_return(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>, root: &Path) {
    for (index, mode) in ["ctrl-1","ctrl-2","ctrl-3"].into_iter().enumerate() {
        let parent = root.join(format!("filter-{index}")).join("РД");
        let child = parent.join("Чертежи");
        std::fs::create_dir_all(&child).unwrap();
        entity.update(cx, |ui,cx| {
            ui.compact_panels = true;
            ui.browser.new_tab(ui.active_side(),&parent).unwrap();
            ui.initialize_new_tab_view();
            for folder in [&parent,&child] {
                ui.dirs.cache.insert(folder.clone(),Arc::new(browser::scan_directory(folder,100).unwrap()));
            }
            win.focus(&ui.focus_handle,cx);
        });
        draw(win,cx);
        send_key(win,cx,mode);
        entity.update(cx, |ui,cx| ui.type_to_filter("черт",win,cx));
        draw(win,cx);
        let ui = entity.read(cx);
        assert!(ui.search_input.focus_handle(cx).is_focused(win));
        assert_eq!(ui.selected.as_ref(),Some(&child));
        send_key(win,cx,"enter");
        let ui = entity.read(cx);
        assert_eq!(ui.pane_path(ui.active_side()),child);
        assert!(ui.focus_handle.is_focused(win) && !ui.filter_open && ui.filter.is_empty());
        send_key(win,cx,"backspace");
        let ui = entity.read(cx);
        assert_eq!(ui.pane_path(ui.active_side()),parent);
    }
}
