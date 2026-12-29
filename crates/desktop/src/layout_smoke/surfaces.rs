//! The colour rail must stay put when its clear action appears.
use super::*;

pub(super) fn check(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>) {
    let side = entity.read(cx).active_side();
    let folder = entity.read(cx).pane_path(side);
    let files = [1,2].map(|n|folder.join(format!("{n}-{FILTER}.dwg")));
    let previous = entity.update(cx,|ui,cx| {
        let previous = ui.motion.layout.inspector_width;
        ui.dirs.cache.insert(folder.clone(),Arc::new(browser::scan_directory(&folder,100).unwrap()));
        ui.show_inspector = true;
        ui.set_view(false,true,cx);
        ui.set_label(files.to_vec(),None,cx);
        ui.click_entry(side,&folder,files[0].clone(),Default::default(),cx);
        win.focus(&ui.focus_handle,cx);
        previous
    });
    for n in [1,2] {
        if n==2 {
            entity.update(cx,|ui,cx| ui.click_entry(side,&folder,files[1].clone(),
                gpui::Modifiers { control:true,..Default::default() },cx));
        }
        for width in [300.,244.,220.] {
            entity.update(cx,|ui,cx| { ui.motion.layout.inspector_width=width; cx.notify(); });
            draw(win,cx);
            assert!(entity.read(cx).thumbs_view(side));
            let shell = rect("inspector-shell");
            assert_eq!(shell.size.width,px(width));
            if n == 2 {
                let value=rect("group-size");
                assert!(value.left() >= shell.left()+px(8.) && value.right() <= shell.right()-px(8.));
                assert!(value.size.height <= px(24.),"the size of two files should fit on one line");
                assert!(value.bottom() < rect("choose-label").top());
            }
            let dots = RECTS.with_borrow(|r|r["choose-label"].clone());
            assert_eq!(dots.len(),Label::ALL.len());
            assert!(dots.windows(2).all(|pair|pair[0].right()<pair[1].left()));
            assert!(dots[0].left()>=shell.left() && dots.last().unwrap().right()<=shell.right());
            click("choose-label",win,cx);
            let clear = rect("remove-label");
            println!("inspector {width}, selected={n}, clear gutter={:?}",shell.right()-clear.right());
            assert!(clear.left()>dots.last().unwrap().right() && clear.right()<=shell.right()-px(8.));
            assert!(clear.top()>=shell.top() && clear.bottom()<=shell.bottom());
            assert_eq!(clear.size,size(px(18.),px(18.)));
            RECTS.with_borrow(|r|assert_eq!(r["choose-label"],dots));
            assert!(files[..n].iter().all(|f|entity.read(cx).label_of(f)==Some(Label::Important)));
            click("remove-label",win,cx);
            assert!(files.iter().all(|f|entity.read(cx).label_of(f).is_none()));
            assert_eq!(entity.read(cx).selection(),files[..n]);
            RECTS.with_borrow(|r|assert_eq!(r["choose-label"],dots));
        }
    }
    check_inspector_target(win,cx,entity,&files);
    // A modal above the selected tiles owns its commands, not the inspector.
    send_key(win,cx,"ctrl-shift-n");
    let cancel = rect("dialog-cancel");
    let ok = rect("dialog-confirm");
    assert!(cancel.right()<ok.left() && cancel.top()==ok.top());
    assert!(cancel.left()>=px(0.) && ok.right()<=win.viewport_size().width);
    assert!(cancel.top()>=px(0.) && ok.bottom()<=win.viewport_size().height);
    assert!(entity.read(cx).folder_input.focus_handle(cx).is_focused(win));
    click("dialog-cancel",win,cx);
    assert!(!entity.read(cx).creating_folder);
    assert_eq!(entity.read(cx).selection(),files);
    entity.update(cx,|ui,cx| {
        ui.motion.layout.inspector_width=previous;
        ui.show_inspector=false;
        ui.click_entry(side,&folder,files[0].clone(),Default::default(),cx);
    });
    draw(win,cx);
    check_menu_focus(win,cx,entity);
}

// A new selection can arrive before the inspector is painted again.
// A late click must neither target the new pair nor relabel the old one.
fn check_inspector_target(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>,files:&[PathBuf;2]) {
    let third=files[0].parent().unwrap().join(format!("3-{FILTER}.dwg"));
    let other=[files[1].clone(),third];
    let select=|cx:&mut App,paths:&[PathBuf]| entity.update(cx,|ui,_| {
        ui.marked=paths.to_vec().into();
        ui.selected=paths.last().cloned();
    });
    for action in ["group-stage","choose-label","group-paths","group-rename"] {
        select(cx,files);
        draw(win,cx);
        let hit=rect(action).center();
        select(cx,&other);
        press_at(win,cx,MouseButton::Left,hit);
        let ui=entity.read(cx);
        assert!(ui.zone.items().is_empty(),"old inspector staged the replacement group");
        assert!(files.iter().chain(other.iter()).all(|path|ui.label_of(path).is_none()),"stale label changed a file");
        assert!(ui.confirm_recycle.is_none() && ui.bulk_rename.is_none(),"{action} switched its target");
        assert_eq!(ui.selection(),other);
    }
    click("group-stage",win,cx);
    assert_eq!(entity.read(cx).zone.items(),other);
    entity.update(cx,|ui,_|ui.zone=Default::default());
    select(cx,files);
    draw(win,cx);
}

/// Exercise the same folder menu path as native frames 25 and 26.
fn check_menu_focus(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>) {
    let before = entity.read(cx).selection();
    let mark = || RECTS.with_borrow(|r| {
        let all = r.get("menu-target").map(Vec::as_slice).unwrap_or_default();
        assert_eq!(all.len(),1,"only the command receiving Enter should have a focus rail");
        all[0]
    });
    entity.update(cx,|ui,cx| {
        let folder = ui.pane_path(ui.active_side());
        win.focus(&ui.focus_handle,cx);
        ui.open_menu(gpui::point(px(108.),px(72.)), MenuTarget::Folder(folder),cx);
    });
    draw(win,cx);
    send_key(win,cx,"home");
    let first = mark();
    send_key(win,cx,"down");
    let parent = mark();
    let arrow = |row:Rect, width:f32| RECTS.with_borrow(|r| {
        let signs = r.get("menu-cascade-arrow").map(Vec::as_slice).unwrap_or_default();
        let aligned: Vec<_> = signs.iter().filter(|sign|
            sign.center().y==row.center().y && sign.right()==row.left()+px(width-8.)).collect();
        assert_eq!(aligned.len(),1,"no arrow beside {row:?} in {signs:?}");
        assert_eq!(aligned[0].size,size(px(14.),px(14.)));
    });
    arrow(parent,290.);
    assert_eq!(parent.left(),first.left());
    assert!(parent.top()>first.top());
    send_key(win,cx,"right");
    let child = mark();
    assert!(child.left()>parent.left()+px(300.));
    send_key(win,cx,"down");
    assert_eq!(mark().top()-child.top(),px(ui_tokens::MENU_ROW_HEIGHT));
    send_key(win,cx,"home");
    assert_eq!(mark(),child);
    send_key(win,cx,"escape");
    assert_eq!(mark(),parent);
    send_key(win,cx,"down");
    let paste = mark();
    send_key(win,cx,"down"); // Skip disabled empty staging area.
    assert!(mark().top()-paste.top()>=px(2.*ui_tokens::MENU_ROW_HEIGHT));
    send_key(win,cx,"escape");
    assert!(entity.read(cx).context_menu.is_none());
    assert!(RECTS.with_borrow(|r| !r.contains_key("menu-target")));
    assert_eq!(entity.read(cx).selection(),before);

    let current = entity.read(cx).browser.active_tab().id();
    entity.update(cx,|ui,cx| {
        ui.open_menu(gpui::point(px(24.),px(20.)),MenuTarget::TabList(ui.active_side()),cx);
    });
    draw(win,cx);
    let selected = entity.read(cx).context_menu.as_ref().unwrap().keyboard.selected().unwrap();
    assert_eq!(selected.key,format!("all-tab-{current}"));
    send_key(win,cx,"enter");
    assert!(entity.read(cx).context_menu.is_none());
    assert_eq!(entity.read(cx).browser.active_tab().id(),current);
    assert_eq!(entity.read(cx).selection(),before);

    // A snapshot of a nested shell menu: exercise Papka's renderer and keys
    // without asking Explorer to discover or execute an extension.
    if win.viewport_size().width>=px(1024.) {
        use filemanager_core::shell_items::Item;
        entity.update(cx,|ui,cx| {
            let file = before[0].clone();
            ui.open_menu(gpui::point(px(24.),px(20.)),MenuTarget::Entry(file.clone()),cx);
            let mut inner = Item::submenu("Раздел",vec![Item::command("Элемент",1)]);
            inner.checked=true; // A check on the left must not suppress the disclosure on the right.
            ui.context_menu.as_mut().unwrap().shell = crate::shell_actions::ShellActions::Ready {
                token:std::sync::Arc::new(crate::shell_actions::ShellToken::new(1)), paths:vec![file], items:vec![Item::submenu("Группа",vec![inner])], loading:Default::default(),
            };
        });
        draw(win,cx);
        send_key(win,cx,"end");
        assert_eq!(entity.read(cx).context_menu.as_ref().unwrap().keyboard.selected().unwrap().key, "shell-toggle");
        send_key(win,cx,"enter");
        send_key(win,cx,"end");
        let outer = mark();
        send_key(win,cx,"right");
        let middle = mark();
        arrow(middle,235.);
        send_key(win,cx,"right");
        assert!(mark().left()>middle.left() && middle.left()>outer.left());
        send_key(win,cx,"left");
        assert_eq!(mark(),middle);
        send_key(win,cx,"escape");
        assert_eq!(mark(),outer);
        send_key(win,cx,"escape");
        assert!(entity.read(cx).context_menu.is_none());
        assert_eq!(entity.read(cx).selection(),before);
    }
}
