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

/// An actual workbook decoded by the production reader at two column limits.
pub(super) fn check_sheets(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>,width:usize) {
    use crate::quick_look::{QuickContent,QuickLook};
    let path = PathBuf::from(std::env::var_os("PAPKA_LAYOUT_TEST").unwrap()).join("Ведомость.xlsx");
    let data = filemanager_core::table::read(&path,0,100,10).unwrap();
    assert_eq!(data.sheets.len(),12);
    assert_eq!(data.rows[0][1],"1");
    let tail = filemanager_core::table::read(&path,11,100,10).unwrap();
    assert_eq!(tail.rows[0][1],"12");
    let partial = filemanager_core::table::read(&path,11,100,2).unwrap();
    assert!(partial.cut && !tail.cut);
    assert_eq!(partial.rows[0],tail.rows[0][..2]);
    assert_eq!(&tail.rows[0][2..],["4,75e-13","-3,125e-14"]);
    let previous = entity.update(cx,|ui,_| {
        let old = ui.selected.replace(path.clone());
        ui.quick_look = Some(QuickLook::new(path.clone(),QuickContent::Table(Arc::new(crate::quick_look::PreparedTable::new(data)))));
        old
    });
    draw(win,cx);
    let strip = rect("quick-sheet-strip");
    let pending = |cx: &mut App| entity.update(cx,|ui,_|ui.quick_look.as_mut().unwrap()
        .sample(std::time::Instant::now(),false).2);
    click("quick-sheet-prev",win,cx);
    assert!(!pending(cx),"previous on the first sheet should not reload");
    let tabs = || RECTS.with_borrow(|r|r["quick-sheet-tab"].clone());
    let original = tabs();
    assert_eq!(original.len(),12);
    let wheel = |x,y,win:&mut Window,cx:&mut App| {
        win.dispatch_event(PlatformInput::ScrollWheel(gpui::ScrollWheelEvent {
            position:strip.center(),delta:gpui::ScrollDelta::Pixels(gpui::point(px(x),px(y))),..Default::default()
        }),cx);
        draw(win,cx);
        assert_eq!(rect("quick-sheet-strip"),strip);
        assert_eq!(entity.read(cx).selected.as_ref(),Some(&path));
    };
    wheel(0.,-5000.,win,cx);
    let last = tabs()[11];
    println!("XLSX {width} strip={:?} last={:?} overflow={:?}",strip.size.width,last.size.width,last.right()-strip.right());
    assert!(last.left()>=strip.left() && last.right()<=strip.right(),"last sheet is unreachable");
    wheel(5000.,0.,win,cx);
    assert_eq!(tabs(),original);
    wheel(0.,-5000.,win,cx);
    press_at(win,cx,MouseButton::Left,last.center());
    entity.update(cx,|ui,_| {
        let look = ui.quick_look.as_mut().unwrap();
        assert_eq!(look.path,path);
        assert!(look.sample(std::time::Instant::now(),false).2,"click did not request a sheet");
        // Deliver independently decoded data at the real worker boundary.
        // Switching sheets keeps this preview's existing scroll handle.
        look.stage(QuickContent::Table(Arc::new(crate::quick_look::PreparedTable::new(tail))));
    });
    draw(win,cx);
    let shown = tabs()[11];
    assert!(shown.left()>=strip.left() && shown.right()<=strip.right(),"selected last sheet hidden");
    let commands=["quick-sheet-prev","quick-sheet-strip","quick-sheet-next"];
    let standard = commands.map(rect);
    let has_warning = || RECTS.with_borrow(|r|r.contains_key("quick-look-cut"));
    assert!(!has_warning());
    entity.update(cx,|ui,_|ui.quick_look.as_mut().unwrap().stage(QuickContent::Table(Arc::new(crate::quick_look::PreparedTable::new(partial)))));
    draw(win,cx);
    assert!(has_warning(),"multi-sheet workbook hides the partial data notice");
    let warning = rect("quick-look-cut");
    let caption = "Показано начало листа";
    let mut font = win.text_style().font();
    font.weight = gpui::FontWeight::SEMIBOLD;
    let run = gpui::TextRun {len:caption.len(),font,color:gpui::black(),
        background_color:None,underline:None,strikethrough:None,letter_spacing:None};
    let needed = win.text_system().shape_line(caption.into(),px(ui_tokens::CAPTION_TEXT),&[run],None).width;
    println!("XLSX {width} notice={:?}/{needed:?}",warning.size.width);
    assert!(warning.size.width+px(1.)>=needed);
    assert!(warning.left()>=rect("quick-sheet-next").right()+px(12.));
    assert_eq!(commands.map(rect),standard);
    click("quick-sheet-next",win,cx);
    assert!(!pending(cx),"next on the last sheet should not reload");
    click("quick-sheet-prev",win,cx);
    assert!(pending(cx),"previous sheet button did not request a sheet");
    draw(win,cx);
    assert_eq!(commands.map(rect),standard);
    let progress=rect("quick-look-loading");
    assert!(progress.left()>=rect("quick-sheet-next").right()+px(12.));
    assert!(progress.right()+px(12.)<=rect("quick-look-cut").left());
    let back = filemanager_core::table::read(&path,10,100,10).unwrap();
    assert_eq!(back.rows[0][1],"11");
    entity.update(cx,|ui,_|ui.quick_look.as_mut().unwrap().stage(QuickContent::Table(Arc::new(crate::quick_look::PreparedTable::new(back)))));
    draw(win,cx);
    assert!(!has_warning(),"previous sheet inherited a stale partial data notice");
    assert_eq!(commands.map(rect),standard);
    let previous_tab = tabs()[10];
    assert!(previous_tab.left()>=strip.left() && previous_tab.right()<=strip.right(),"arrow selected an offscreen sheet");

    // An empty intermediate sheet must not strand the user without tabs.
    click("quick-sheet-prev",win,cx);
    assert!(pending(cx));
    let empty = crate::quick_look::table(&path,9);
    assert!(matches!(&empty, QuickContent::Table(book) if book.rows.is_empty() && book.sheet==9),
        "blank worksheet discarded the workbook and all its sibling tabs");
    entity.update(cx,|ui,_|ui.quick_look.as_mut().unwrap().stage(empty));
    draw(win,cx);
    assert_eq!(commands.map(rect),standard);
    assert_eq!(tabs().len(),12);
    assert!(rect("quick-empty-sheet").bottom()<strip.top());
    assert!(!has_warning());
    click("quick-sheet-next",win,cx);
    assert!(pending(cx),"cannot leave an empty worksheet");
    let filled = crate::quick_look::table(&path,10);
    assert!(matches!(&filled, QuickContent::Table(book) if book.rows[0][1]=="11"));
    entity.update(cx,|ui,_|ui.quick_look.as_mut().unwrap().stage(filled));
    draw(win,cx);
    assert_eq!(commands.map(rect),standard);
    assert_eq!(entity.read(cx).selected.as_ref(),Some(&path));
    entity.update(cx,|ui,_| {
        ui.quick_look = None;
        ui.selected = previous;
    });
    draw(win,cx);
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
    draw(win,cx);
    send_key(win,cx,"space");
    assert!(entity.read(cx).quick_look.as_ref().unwrap().pdf.expanded);
    send_key(win,cx,"down");
    assert!(!entity.read(cx).quick_look.as_ref().unwrap().pdf.expanded);
    send_key(win,cx,"up");
    assert!(entity.read(cx).quick_look.as_ref().unwrap().pdf.expanded);
    send_key(win,cx,"space");
    assert!(entity.read(cx).current_preview_path().is_none());
    entity.update(cx, |ui,cx| {
        ui.expand_pdf(&document,cx);
        assert!(ui.quick_look.as_ref().unwrap().pdf.expanded);
        ui.expand_pdf(&document,cx);
        assert!(!ui.quick_look.as_ref().unwrap().pdf.expanded);
    });
    send_key(win,cx,"escape");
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

    // Headless GPUI discards text clipboard writes. Check the real text
    // source and separately ensure Ctrl+C cannot reach files during the fade.
    send_key(win,cx,"space");
    entity.update(cx,|ui,_| ui.quick_look.as_mut().unwrap()
        .stage(crate::quick_look::QuickContent::text(std::path::Path::new("sample.txt"), "preview B".into())));
    draw(win,cx);
    send_key(win,cx,"ctrl-a");
    assert_eq!(entity.read(cx).selected_text_for_copy().as_deref(),Some("preview B"));
    clipboard::write_files(std::slice::from_ref(&c),false).unwrap();
    theme::set_animations(true);
    send_key(win,cx,"escape");
    assert!(entity.read(cx).quick_look.is_some());
    assert!(entity.read(cx).selected_text_for_copy().is_none());
    send_key(win,cx,"ctrl-c");
    assert_eq!(clipboard::read_files().unwrap().unwrap().paths,[c.clone()]);
    theme::set_animations(false);
    draw(win,cx);
    assert!(entity.read(cx).quick_look.is_none());
    send_key(win,cx,"ctrl-c");
    assert_eq!(clipboard::read_files().unwrap().unwrap().paths, [a.clone(),b.clone()]);
    send_key(win,cx,"ctrl-a");
    assert_eq!(entity.read(cx).selection(),[a,b,c]);
}
