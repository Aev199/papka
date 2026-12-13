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
    draw(win,cx);
    for key in ["ctrl-1", "home", "shift-down", "shift-down"] { send_key(win,cx,key); }
    assert_eq!(entity.read(cx).selection(), [first.clone(), middle.clone(), last.clone()]);
    send_key(win,cx,"ctrl-w");
    assert_eq!(entity.read(cx).browser.tab_count(), 1);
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
