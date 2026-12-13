//! Quick-look actions must agree with the cursor the user can see.
use super::*;

pub(super) fn check_open(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>, root: &std::path::Path) {
    let folder = root.join("preview");
    let child = folder.join("drawings");
    std::fs::create_dir_all(&child).unwrap();
    entity.update(cx, |ui,cx| {
        for path in [&folder,&child] {
            ui.dirs.cache.insert(path.to_owned(),Arc::new(browser::scan_directory(path,100).unwrap()));
        }
        ui.navigate_side(ui.active_side(),&folder,None,cx);
        win.focus(&ui.focus_handle,cx);
    });
    // Only disposable directory targets; this never launches an external application.
    let results = |cx: &mut App| entity.update(cx, |ui,_| {
        ui.search.active = true;
        ui.search.clear_results();
        ui.search.hits.push(filemanager_core::find::Hit {
            path:child.clone(), is_dir:true, size:0, modified:None, by_content:false,
        });
        ui.search.select_row(0);
    });
    results(cx);
    draw(win,cx);
    send_key(win,cx,"space");
    assert_eq!(entity.read(cx).quick_look.as_ref().unwrap().path,child);
    // The previous frame's Open button is still on screen for one event.
    entity.update(cx, |ui,_| ui.search.generation += 1);
    click("quick-look-open",win,cx);
    let ui = entity.read(cx);
    assert_eq!(ui.pane_path(ui.active_side()),folder, "stale search action navigated away");
    assert!(ui.search.active && ui.quick_look.is_none());

    results(cx);
    draw(win,cx);
    send_key(win,cx,"space");
    click("quick-look-open",win,cx);
    let ui = entity.read(cx);
    assert_eq!(ui.pane_path(ui.active_side()),child);
    assert!(!ui.search.active && ui.quick_look.is_none());

    for keyboard in [false,true] {
        entity.update(cx, |ui,cx| ui.navigate_side(ui.active_side(),&folder,Some(child.clone()),cx));
        draw(win,cx);
        send_key(win,cx,"space");
        if keyboard { send_key(win,cx,"enter"); } else { click("quick-look-open",win,cx); }
        let ui = entity.read(cx);
        assert_eq!(ui.pane_path(ui.active_side()),child);
        assert!(ui.quick_look.is_none());
    }
}

/// Deterministic page metadata; this checks the real keyboard route, not
/// the Windows PDF renderer. No document is sent to a desktop application.
pub(super) fn check_pager(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>,width:usize) {
    use crate::quick_look::{QuickContent,QuickLook};
    let image = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/app/icon.png");
    let path = PathBuf::from(std::env::var_os("PAPKA_LAYOUT_TEST").unwrap()).join("Стадия РД.pdf");
    let previous = entity.update(cx,|ui,_| {
        let old = ui.selected.replace(path.clone());
        ui.quick_look = Some(QuickLook::new(path.clone(),QuickContent::Pdf {image,page:27,pages:134}));
        old
    });
    draw(win,cx);
    let caption = "Страница 28 из 134";
    let run = gpui::TextRun {len:caption.len(),font:win.text_style().font(),color:gpui::black(),
        background_color:None,underline:None,strikethrough:None,letter_spacing:None};
    let needed = win.text_system().shape_line(caption.into(),px(ui_tokens::CAPTION_TEXT),&[run],None).width;
    let buttons = ["quick-look-prev","quick-look-next"];
    let before = buttons.map(rect);
    for loading in [false,true] {
        if loading { click("quick-look-next",win,cx); }
        let [prev,next] = buttons.map(rect);
        let help = rect("quick-look-hint");
        let room = next.left()-prev.right()-px(16.);
        println!("PDF {width} loading={loading} caption={room:?}/{needed:?} right gap={:?}",help.left()-next.right());
        assert!(room+px(1.)>=needed,"PDF page caption cannot fit between the arrows");
        assert!(next.right()+px(12.)<=help.left());
        if loading {
            let progress = rect("quick-look-loading");
            assert!(next.right()+px(12.)<=progress.left());
            assert!(progress.right()+px(12.)<=help.left());
        }
        assert_eq!([prev,next],before);
        assert_eq!(entity.read(cx).quick_look.as_ref().unwrap().path,path);
        entity.update(cx,|ui,_|assert_eq!(ui.quick_look.as_mut().unwrap().sample(std::time::Instant::now(),false).2,loading));
    }
    entity.update(cx,|ui,_|{ui.quick_look=None;ui.selected=previous;});
    draw(win,cx);
}

pub(super) fn check_pages(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>, root: &std::path::Path) {
    use crate::quick_look::{QuickContent,QuickLook};
    let folder = root.join("pages");
    std::fs::create_dir(&folder).unwrap();
    let document = folder.join("B.pdf");
    for path in ["A.txt","B.pdf","C.txt"] { std::fs::write(folder.join(path),"fixture").unwrap(); }
    entity.update(cx, |ui,cx| {
        ui.dirs.cache.insert(folder.clone(),Arc::new(browser::scan_directory(&folder,100).unwrap()));
        ui.navigate_side(ui.active_side(),&folder,Some(document.clone()),cx);
        ui.set_view(true,false,cx);
        win.focus(&ui.focus_handle,cx);
    });
    let set_page = |cx: &mut App, page: u32| entity.update(cx, |ui,_| {
        let image = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/app/icon.png");
        ui.quick_look = Some(QuickLook::new(document.clone(),QuickContent::Pdf { image, page, pages:3 }));
    });
    let check = |cx: &App, key: &str| {
        let ui = entity.read(cx);
        assert_eq!(ui.pane_path(ui.active_side()),folder,"{key} navigated the folder underneath");
        assert_eq!(ui.selected.as_ref(),Some(&document),"{key} changed the file underneath");
        assert_eq!(ui.quick_look.as_ref().map(|look| &look.path),Some(&document));
    };
    for (page,key) in [(0,"pageup"),(2,"pagedown"),(0,"left"),(2,"right")] {
        set_page(cx,page);
        draw(win,cx);
        send_key(win,cx,key);
        check(cx,key);
        entity.update(cx, |ui,_| {
            let loading = ui.quick_look.as_mut().unwrap().sample(std::time::Instant::now(),false).2;
            assert!(!loading, "{key}: boundary cannot start another load");
        });
    }
    entity.update(cx, |ui,_| ui.quick_look = Some(QuickLook::new(document.clone(),QuickContent::Loading)));
    draw(win,cx);
    for key in ["left","right","pageup","pagedown"] {
        send_key(win,cx,key);
        check(cx,key);
    }
    // Remove the disposable placeholder: no real decoder or viewer is needed.
    std::fs::remove_file(&document).unwrap();
    for key in ["pagedown","pageup"] {
        set_page(cx,1);
        draw(win,cx);
        send_key(win,cx,key);
        check(cx,key);
        entity.update(cx, |ui,_| {
            let loading = ui.quick_look.as_mut().unwrap().sample(std::time::Instant::now(),false).2;
            assert!(loading, "{key}: page change was not requested");
        });
        send_key(win,cx,"left");
        check(cx,"second key while the next page is loading");
    }
    send_key(win,cx,"escape");
    assert!(entity.read(cx).quick_look.is_none());
    send_key(win,cx,"pagedown");
    assert_eq!(entity.read(cx).selected,Some(folder.join("C.txt")));
}

pub(super) fn check_key_scope(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>, root: &std::path::Path) {
    let folder = root.join("preview-keys");
    std::fs::create_dir(&folder).unwrap();
    let [a,b,c] = ["A.txt","B.txt","C.txt"].map(|name| folder.join(name));
    for path in [&a,&b,&c] { std::fs::write(path,"fixture").unwrap(); }
    entity.update(cx, |ui,cx| {
        ui.dirs.cache.insert(folder.clone(),Arc::new(browser::scan_directory(&folder,100).unwrap()));
        ui.navigate_side(ui.active_side(),&folder,None,cx);
        ui.set_view(true,false,cx);
        win.focus(&ui.focus_handle,cx);
    });
    draw(win,cx);
    for key in ["home","shift-down","space"] { send_key(win,cx,key); }
    let check = |cx: &App, key: &str| {
        let ui = entity.read(cx);
        assert_eq!(ui.selection(), [a.clone(),b.clone()], "{key}: changed marks behind preview");
        assert_eq!(ui.quick_look.as_ref().map(|look| &look.path),Some(&b));
        assert_eq!(ui.anchor.as_ref(),Some(&a));
        assert_eq!(ui.pane_path(ui.active_side()),folder);
        assert!(ui.renaming.is_none() && !ui.creating_folder && ui.bulk_rename.is_none() && ui.confirm_recycle.is_none());
    };
    check(cx,"space");
    for key in ["ctrl-a","shift-down","shift-end","left","backspace","f2","ctrl-shift-n","delete"] {
        send_key(win,cx,key);
        check(cx,key);
    }
    clipboard::write_files(std::slice::from_ref(&c),false).unwrap();
    send_key(win,cx,"ctrl-x");
    assert_eq!(clipboard::read_files().unwrap().unwrap().paths, [c.clone()]);
    send_key(win,cx,"ctrl-c");
    assert_eq!(clipboard::read_files().unwrap().unwrap().paths, [b.clone()]);
    send_key(win,cx,"ctrl-shift-c");
    assert_eq!(entity.read(cx).status,format!("Путь скопирован: {}",b.display()));
    check(cx,"copy");
    send_key(win,cx,"escape");
    assert!(entity.read(cx).quick_look.is_none());
    send_key(win,cx,"ctrl-c");
    assert_eq!(clipboard::read_files().unwrap().unwrap().paths, [a.clone(),b.clone()]);
    send_key(win,cx,"ctrl-a");
    assert_eq!(entity.read(cx).selection(),[a,b,c]);
}
