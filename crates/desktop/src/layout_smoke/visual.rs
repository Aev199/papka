//! Actual GPUI layout and resolved palette. No screenshot or compositor.
use super::*;

pub(super) fn check_pane_chrome(cx:&mut App) {
    for width in [860,1024,1420] {
        for light in [false,true] {
            let bounds = Bounds { origin:Default::default(), size:size(px(width as f32),px(720.)) };
            let mut explorer = None;
            let options = WindowOptions { window_bounds:Some(WindowBounds::Windowed(bounds)), ..Default::default() };
            let handle = cx.open_window(options,|win,cx| {
                let entity = cx.new(|cx| Explorer::new(win,cx));
                entity.update(cx,|ui,cx| {
                    ui.tour = None;
                    ui.show_inspector = false;
                    ui.show_sidebar = true;
                    theme::set_animations(false);
                    theme::set_light(light);
                    Theme::change(if light {ThemeMode::Light} else {ThemeMode::Dark},Some(win),cx);
                    view::apply_component_theme(cx);
                });
                explorer = Some(entity.clone());
                cx.new(|cx|Root::new(entity,win,cx))
            }).unwrap();
            let entity = explorer.unwrap();
            cx.update_window(handle.into(),|_,win,cx| {
                check_disclosures(win,cx,&entity);
                check_name_header(win,cx,&entity);
                let first = entity.read(cx).active_side();
                let single = entity.read(cx).pane_chrome(first);
                assert_eq!(single.header,theme::themed(theme::SURFACE));
                let right = entity.update(cx,|ui,_|ui.browser.split(first,Edge::Right,None).unwrap());
                for count in [2,4] {
                    if count == 4 {
                        entity.update(cx,|ui,_| {
                            ui.browser.split(first,Edge::Bottom,None).unwrap();
                            ui.browser.split(right,Edge::Bottom,None).unwrap();
                        });
                    }
                    let mut origins = Vec::new();
                    let mut shape = None;
                    for side in entity.read(cx).browser.leaves() {
                        entity.update(cx,|ui,cx|ui.focus_group(side,cx));
                        draw(win,cx);
                        let ui = entity.read(cx);
                        assert_eq!(ui.active_side(),side);
                        let active = ui.pane_chrome(side);
                        let header = rect("focused-nav");
                        let tab = rect("focused-tab");
                        assert_eq!(RECTS.with_borrow(|r|r["focused-nav"].len()),1);
                        assert_eq!(RECTS.with_borrow(|r|r["other-nav"].len()),count-1);
                        // The canvas measures the fill inside the 1 px lower border.
                        assert_eq!(header.size.height+px(1.),px(crate::ui_tokens::NAV_BAR_HEIGHT));
                        assert_eq!(tab.bottom(),header.top());
                        assert!(!origins.contains(&header.origin));
                        origins.push(header.origin);
                        assert_eq!(*shape.get_or_insert(header.size),header.size);
                        for peer in ui.browser.leaves().into_iter().filter(|id|*id!=side) {
                            let passive = ui.pane_chrome(peer);
                            assert_eq!(passive.header,theme::themed(theme::PANEL));
                            assert_eq!(passive.frame,single.frame);
                            assert_ne!(active.frame,passive.frame);
                            assert_ne!(active.header,passive.header);
                        }
                    }
                    let hot = entity.read(cx).pane_chrome(entity.read(cx).active_side());
                    println!("chrome width={width} light={light} panes={count} nav={shape:?} fill={:06x} frame={:06x}",hot.header,hot.frame);
                }
            }).unwrap();
        }
    }
}

/// The disclosure rail must not move under the add button as the eye or
/// pointer travels down the sidebar. Keep the established command target.
fn check_disclosures(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>) {
    draw(win,cx);
    let keys = ["Места","Избранное","Проекты","Диски"];
    let rail = keys.map(|key|rect(key).center().x);
    let plus = rect("save-workspace");
    println!("sidebar turns={rail:?} plus={:?}",plus.center().x);
    assert_eq!(rail,[px(24.);4]);
    assert!(RECTS.with_borrow(|r| r["section-label"].iter().all(|text|
        text.left()==px(40.) && text.size.width>=px(110.))));
    assert!(plus.contains(&gpui::point(px(195.),plus.center().y)));
    assert_eq!(plus.center().x,rect("favorite-add").center().x);
    for key in ["Избранное","Проекты"] {
        let before = rect(key);
        click(key,win,cx);
        assert!(entity.read(cx).collapsed.contains(key));
        assert_eq!(rect(key),before);
        assert!(!entity.read(cx).saving_workspace);
        click(key,win,cx);
        assert!(!entity.read(cx).collapsed.contains(key));
    }
    assert_eq!(rect("save-workspace"),plus);
}

pub(super) fn check_status_divider(width:usize) {
    let count = rect("status-count");
    let selected = rect("status-selection");
    let gap = selected.left()-count.right();
    println!("status width={width} count-to-selection={gap:?}");
    assert!(gap >= px(9.),"adjacent captions appear as one");
    let line = rect("status-divider");
    assert_eq!(line.size,size(px(1.),px(12.)));
    assert_eq!(line.left()-count.right(),selected.left()-line.right());
    assert!(f32::from(line.center().y - count.center().y).abs() <= 1.);
}

/// Compare the text origins, not the left edges of the interactive cells.
fn check_name_header(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>) {
    use filemanager_core::sort::SortKey;
    let side = entity.update(cx,|ui,cx| {
        let side = ui.active_side();
        let folder = ui.pane_path(side);
        ui.dirs.cache.insert(folder.clone(), Arc::new(browser::scan_directory(&folder,100).unwrap()));
        ui.set_view(false,false,cx);
        side
    });
    let widths = entity.read(cx).list_widths_for(side);
    for width in [260., 108., crate::layout::LIST_MIN] {
        entity.update(cx, |ui,_| {
            let mut test = widths;
            test[0] = width;
            ui.pane_list_widths.insert(side, test);
        });
        draw(win,cx);
        let heading = rect("sort-name");
        let first = rect("list-entry-name");
        println!("list width={width} title={:?} text={:?}",heading.left(),first.left());
        if width >= 108. {
            assert_eq!(heading.left(),first.left());
        } else {
            assert!(heading.left()<first.left(), "keep room for the sort arrow");
        }
        assert_eq!(rect("sort-modified").left(),first.left()+px(width-8.));
        let sort = entity.read(cx).sort_for(side);
        click("sort-name",win,cx);
        assert_eq!(entity.read(cx).sort_for(side),sort.toggled(SortKey::Name));
        assert_eq!(rect("sort-name").left(),heading.left());
        assert_eq!(rect("list-entry-name").left(),first.left());
    }
    // The right-edge grip stays at the same coordinate. Double-clicking
    // from the minimum width must fit names, not sort again or resize dates.
    let position = gpui::point(rect("sort-modified").left()-px(12.),rect("sort-name").center().y);
    let sort = entity.read(cx).sort_for(side);
    win.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
        button:MouseButton::Left, position, click_count:2, ..Default::default()
    }),cx);
    win.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
        button:MouseButton::Left, position, click_count:2, ..Default::default()
    }),cx);
    draw(win,cx);
    let fitted = entity.read(cx).list_widths_for(side);
    assert!(fitted[0] > 108.);
    assert_eq!(fitted[1..],widths[1..]);
    assert_eq!(entity.read(cx).sort_for(side),sort);
    assert_eq!(rect("sort-name").left(), rect("list-entry-name").left());
    entity.update(cx,|ui,_| { ui.pane_list_widths.insert(side,widths); });
}
