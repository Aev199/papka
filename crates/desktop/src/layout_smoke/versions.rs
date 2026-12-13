//! Version grouping must never leave a folded file in the command selection.
use super::*;
use std::path::Path;

pub(super) fn check_collapse(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>, root: &Path) {
    let folder = root.join("versions");
    std::fs::create_dir(&folder).unwrap();
    let [old, active, newest, other] = ["A_v1.dwg","A_v2.dwg","A_v3.dwg","B.dwg"].map(|n| folder.join(n));
    for path in [&old,&active,&newest,&other] { std::fs::write(path, "fixture").unwrap(); }
    let side = entity.update(cx, |ui,cx| {
        ui.show_sidebar = false;
        ui.show_inspector = false;
        ui.dirs.cache.insert(folder.clone(),Arc::new(browser::scan_directory(&folder,100).unwrap()));
        ui.navigate_side(ui.active_side(),&folder,None,cx);
        ui.set_stack_versions(true);
        ui.set_view(true,false,cx);
        win.focus(&ui.focus_handle,cx);
        ui.active_side()
    });
    draw(win,cx);
    let selected = |cx: &mut App| entity.update(cx, |ui,_| {
        let (listing,order) = ui.folder_view(ui.active_side(),&folder).unwrap();
        let targets = ui.selection();
        for path in &targets {
            assert!(order.iter().any(|&row| listing.entries[row].path == *path), "hidden target {path:?}");
        }
        targets
    });
    click("stack-toggle",win,cx);
    entity.update(cx, |ui,cx| {
        assert!(ui.miller(side));
        assert_eq!(ui.folder_view(side,&folder).unwrap().1.len(),4);
        ui.click_entry(side,&folder,old.clone(),Default::default(),cx);
    });
    draw(win,cx);
    assert_eq!(selected(cx), [old.clone()]);
    click("stack-toggle",win,cx);
    assert_eq!(selected(cx), [newest.clone()]);
    assert_eq!(entity.read(cx).anchor.as_ref(), Some(&newest));

    // The same document is still folded in thumbnails. Its button must not
    // cover the two-line title or steal a click intended for the tile.
    entity.update(cx, |ui,cx| ui.set_view(false,true,cx));
    let size = thumbs::size();
    let original = theme::is_light();
    for light in [!original, original] {
        theme::set_light(light);
        Theme::change(if light { ThemeMode::Light } else { ThemeMode::Dark }, Some(win), cx);
        view::apply_component_theme(cx);
        for n in 0..thumbs::SIZES.len() {
            thumbs::set_size(n);
            entity.update(cx, |ui,cx| ui.click_entry(side,&folder,other.clone(),Default::default(),cx));
            draw(win,cx);
            let button = rect("stack-toggle");
            let tile = rect("stack-tile");
            assert!(button.size.width >= px(24.) && button.size.height >= px(20.));
            assert!(button.top() >= tile.top() && button.right() <= tile.right() && button.left() >= tile.left());
            assert!(button.bottom() < tile.top() + px(thumbs::picture()));
            click("stack-toggle",win,cx);
            assert_eq!(selected(cx), [other.clone()]);
            press_at(win,cx,MouseButton::Left,tile.center());
            assert_eq!(selected(cx), [newest.clone()]);
            entity.update(cx, |ui,cx| {
                assert_eq!(ui.folder_view(side,&folder).unwrap().1.len(),4);
                ui.click_entry(side,&folder,old.clone(),Default::default(),cx);
            });
            draw(win,cx);
            assert_eq!(rect("stack-toggle"),button, "tile button moved on expansion");
            click("stack-toggle",win,cx);
            assert_eq!(selected(cx), [newest.clone()]);
        }
    }
    thumbs::set_size(size);
    entity.update(cx, |ui,_| ui.set_stack_versions(false));
    draw(win,cx);
    assert!(RECTS.with_borrow(|r| !r.contains_key("stack-toggle")));
    entity.update(cx, |ui,_| ui.set_stack_versions(true));

    // The first pane sees v3. In the active pane the matching head is v2.
    let key = filemanager_core::versions::family_key("A_v1.dwg");
    entity.update(cx, |ui,cx| {
        ui.set_view(false,false,cx);
        ui.remember_navigation_view();
        let peer = ui.browser.split(side,Edge::Right,None).unwrap();
        ui.request_navigation_restore();
        ui.set_label(vec![old.clone(),active.clone(),other.clone()],Some(Label::Work),cx);
        ui.set_label_filter(Some(Label::Work),cx);
        ui.toggle_stack(&folder,&key,cx);
        assert_eq!(ui.active_side(),peer);
        assert_eq!(ui.folder_view(peer,&folder).unwrap().1.len(),3);
        ui.click_entry(peer,&folder,other.clone(),Default::default(),cx);
        ui.click_entry(peer,&folder,old.clone(),gpui::Modifiers { control:true, ..Default::default() },cx);
        ui.toggle_stack(&folder,&key,cx);
    });
    assert_eq!(selected(cx), [active.clone(),other.clone()]);
    let ui = entity.read(cx);
    assert_eq!(ui.selected.as_ref(), Some(&active));
    assert_eq!(ui.anchor.as_ref(), Some(&active));
    assert_eq!(ui.label_filter(ui.active_side()), Some(Label::Work));
    send_key(win,cx,"ctrl-c");
    assert_eq!(clipboard::read_files().unwrap().unwrap().paths, [active,other]);
}

pub(super) fn check_regroup(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>, root: &Path) {
    let folder = root.join("regroup");
    std::fs::create_dir(&folder).unwrap();
    let [old, latest, peer, peer_latest, note] = ["A_v1.dwg", "A_v2.dwg", "B_v1.dwg", "B_v2.dwg", "C.txt"].map(|n| folder.join(n));
    for path in [&old,&latest,&peer,&peer_latest,&note] { std::fs::write(path, "fixture").unwrap(); }
    let key = filemanager_core::versions::family_key("A_v1.dwg");
    let side = entity.update(cx, |ui,cx| {
        ui.dirs.cache.insert(folder.clone(),Arc::new(browser::scan_directory(&folder,100).unwrap()));
        ui.navigate_side(ui.active_side(),&folder,None,cx);
        ui.set_view(false,false,cx);
        ui.set_stack_versions(true);
        ui.type_to_filter("A_v1",win,cx);
        ui.active_side()
    });
    draw(win,cx);
    assert_eq!(entity.read(cx).selection(), [old.clone()]);
    send_key(win,cx,"escape");
    let verify = |cx: &mut App, target: &Path| entity.update(cx, |ui,_| {
        let (listing,order) = ui.folder_view(side,&folder).unwrap();
        let visible = |p: &Path| order.iter().any(|&i| listing.entries[i].path == p);
        assert!(visible(target), "automatic grouping hid {target:?}");
        assert!(visible(&peer_latest) && !visible(&peer), "unrelated family must stay folded");
        assert_eq!(ui.selected.as_deref(),Some(target));
    });
    verify(cx,&old);
    send_key(win,cx,"ctrl-c");
    assert_eq!(clipboard::read_files().unwrap().unwrap().paths, [old.clone()]);
    entity.update(cx, |ui,cx| {
        ui.toggle_stack(&folder,&key,cx);
        assert_eq!(ui.selection(), [latest.clone()]);
        ui.set_label(vec![old.clone(), note.clone()], Some(Label::Work),cx);
        ui.set_label_filter(Some(Label::Work),cx);
        ui.click_entry(side,&folder,old.clone(),Default::default(),cx);
        ui.click_entry(side,&folder,note.clone(),gpui::Modifiers { control:true, ..Default::default() },cx);
        ui.set_label_filter(None,cx);
    });
    draw(win,cx);
    verify(cx,&note);
    assert_eq!(entity.read(cx).selection(), [old.clone(),note]);
    assert!(entity.read(cx).stack_role(side,&folder,&old).is_some());
    entity.update(cx, |ui,cx| {
        ui.toggle_stack(&folder,&key,cx);
        ui.click_entry(side,&folder,latest.clone(),Default::default(),cx);
        // A colleague saving v3 must not change the target from v2 to v3.
        std::fs::write(folder.join("A_v3.dwg"),"new revision").unwrap();
        ui.dirs.cache.insert(folder.clone(),Arc::new(browser::scan_directory(&folder,100).unwrap()));
        ui.listing_replaced(&folder);
    });
    draw(win,cx);
    verify(cx,&latest);
    for manual in [false, true] {
        entity.update(cx, |ui,cx| {
            ui.toggle_stack(&folder,&key,cx);
            if manual { ui.set_manual_order(side,true,cx); } else { ui.set_stack_versions(false); }
            assert_eq!(ui.folder_view(side,&folder).unwrap().1.len(),6);
            ui.click_entry(side,&folder,old.clone(),Default::default(),cx);
            if manual { ui.set_manual_order(side,false,cx); } else { ui.set_stack_versions(true); }
        });
        draw(win,cx);
        verify(cx,&old);
    }
}
