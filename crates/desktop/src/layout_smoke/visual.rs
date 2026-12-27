//! Actual GPUI layout and resolved palette. No screenshot or compositor.
use super::*;

pub(super) fn check_pane_chrome(cx:&mut App) {
    for (width,height) in [(760,480),(860,720),(1024,720),(1420,720)] {
        for light in [false,true] {
            let bounds = Bounds { origin:Default::default(), size:size(px(width as f32),px(height as f32)) };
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
                super::surfaces::check(win,cx,&entity);
                super::preview::check_pager(win,cx,&entity,width);
                super::preview::check_sheets(win,cx,&entity,width);
                // The additional minimum-window case covers the inspector and
                // modal. Keep the four-pane comparisons on the 720 px baseline.
                if height==480 { return; }
                check_disclosures(win,cx,&entity);
                check_name_header(win,cx,&entity);
                if width==860 { check_modified_column(win,cx,&entity); }
                check_navigation_buttons(win,cx,&entity);
                if width==1024 { check_inspector_path(win,cx,&entity); }
                check_path_strip(win,cx,&entity);
                check_sidebar_homonyms(win,cx,&entity);
                let first = entity.read(cx).active_side();
                let single = entity.read(cx).pane_chrome(first);
                assert_eq!(single.header,theme::themed(theme::SURFACE));
                if width == 1024 { check_density(win,cx,&entity,1); }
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
                    if width == 1024 { check_density(win,cx,&entity,count); }
                    check_compact_path(win,cx,&entity);
                    check_empty_list(win,cx,&entity);
                    check_pane_zoom(win,cx,&entity);
                    if count==2 { check_tab_resize(win,cx,&entity); }
                    check_project_focus(win,cx,&entity);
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
    for button in [plus,rect("favorite-add")] {
        assert_eq!(button.size,size(px(24.),px(24.)));
    }
    if entity.read(cx).favorites.is_empty() && entity.read(cx).workspace_names.is_empty() {
        let span = rect("Диски").top()-rect("Избранное").top();
        assert_eq!(span,px(48.),"empty sections still consume full destination rows");
    }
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

/// Windows #43, frame 55: the Inspector leaves ~340 px for the table.
/// The name stays in place; no fraction of the year should touch the edge.
fn check_modified_column(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>) {
    use filemanager_core::sort::SortKey;
    let side = entity.read(cx).active_side();
    let widths = crate::layout::LIST_DEFAULT;
    // Double-click fit writes the previous fixture's width into this
    // profile. Reproduce frame 55 first, then a hand-resized pair.
    let original = entity.update(cx,|ui,_|ui.pane_list_widths.insert(side,widths));
    let initial = entity.read(cx).motion.layout.inspector_width;
    let name_x = rect("list-entry-name").left();
    for inspector in [300.,340.,220.,300.] {
        entity.update(cx,|ui,_| {
            ui.show_inspector=true;
            ui.motion.layout.inspector_width=inspector;
        });
        draw(win,cx);
        let pane = rect("focused-nav");
        entity.update(cx,|ui,_| { ui.pane_measured_widths.insert(side, f32::from(pane.size.width)); });
        draw(win,cx);
        let title = rect("sort-modified");
        let date = rect("modified-text");
        println!("modified at {:?}: title={title:?} date={date:?} viewport={:?}",pane.size.width,pane.right());
        assert_eq!(rect("list-entry-name").left(),name_x);
        assert_eq!(entity.read(cx).list_widths_for(side),widths);
        if inspector==340. {
            assert!(title.left()>=pane.right() && date.left()>=pane.right());
            // Keep the entire column available by scrolling the actual table.
            let scroll = entity.read(cx).list_scroll_handles[&side].clone();
            scroll.set_offset(gpui::point(px(-170.),px(0.)));
            draw(win,cx);
            assert!(rect("modified-text").right()<pane.right());
            scroll.set_offset(Default::default());
            draw(win,cx);
        } else {
            assert!(title.right()<=pane.right() && date.right()<=pane.right(),"partially visible date");
            if inspector==300. { assert!((px(40.)..=px(54.)).contains(&date.size.width)); }
            else { assert!(date.size.width>=px(80.)); }
            let before = entity.read(cx).sort_for(side);
            click("sort-modified",win,cx);
            assert_eq!(entity.read(cx).sort_for(side),before.toggled(SortKey::Modified));
            assert_eq!(rect("list-entry-name").left(),name_x);
        }
    }
    let manual = [214.,80.,110.,90.];
    entity.update(cx,|ui,_| {ui.pane_list_widths.insert(side,manual);});
    draw(win,cx);
    assert_eq!(entity.read(cx).list_widths_for(side),manual);
    assert_eq!(rect("list-entry-name").left(),name_x);
    assert_eq!(rect("sort-modified").left(),rect("modified-text").left());
    assert!(rect("modified-text").right()<rect("focused-nav").right());
    entity.update(cx,|ui,_| {
        ui.pane_list_widths.remove(&side);
        if let Some(saved)=original {ui.pane_list_widths.insert(side,saved);}
        ui.show_inspector=false;
        ui.motion.layout.inspector_width=initial;
        ui.pane_measured_widths.remove(&side);
    });
    draw(win,cx);
}

// Windows 55-light-804: beside the inspector, _temp turned into a second
// bare ellipsis, indistinguishable from the leading hidden-ancestors menu.
fn check_inspector_path(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>) {
    let parent = PathBuf::from(std::env::var_os("PAPKA_LAYOUT_TEST").unwrap()).join("a/_temp");
    let path = parent.join("Papka-Review-27a0b9c2-b8c4-453c-9a43-26dfdfbef943/status");
    std::fs::create_dir_all(&path).unwrap();
    let (side,initial,width) = entity.update(cx,|ui,cx| {
        let side=ui.active_side();
        let initial=ui.pane_path(side);
        ui.show_inspector=true;
        let width=std::mem::replace(&mut ui.motion.layout.inspector_width,300.);
        ui.navigate_side(side,&path,None,cx);
        (side,initial,width)
    });
    draw(win,cx);
    let pane=rect("focused-nav");
    entity.update(cx,|ui,_|{ ui.pane_measured_widths.insert(side,f32::from(pane.size.width)); });
    draw(win,cx);
    let ancestors=RECTS.with_borrow(|r|r["path-ancestor"].clone());
    assert_eq!(ancestors.len(),3);
    let prefix="_t…";
    let run=gpui::TextRun {len:prefix.len(),font:win.text_style().font(),color:gpui::black(),
        background_color:None,underline:None,strikethrough:None,letter_spacing:None};
    let needed=win.text_system().shape_line(prefix.into(),px(ui_tokens::BODY_TEXT),&[run],None).width+px(12.);
    let middle=ancestors[1];
    let leaf=rect("path-leaf");
    println!("path inspector={:?} parents={:?} needed={needed:?} leaf={:?}",pane.size.width,
        ancestors.iter().map(|r|r.size.width).collect::<Vec<_>>(),leaf.size.width);
    assert!(middle.size.width+px(1.)>=needed,"parent collapsed into another bare ellipsis");
    assert!(ancestors[2].right()<leaf.left() && leaf.right()+px(20.)<=rect("path-strip").right());
    press_at(win,cx,MouseButton::Left,middle.center());
    assert_eq!(entity.read(cx).pane_path(side),parent);
    entity.update(cx,|ui,cx| {
        ui.show_inspector=false;
        ui.motion.layout.inspector_width=width;
        ui.pane_measured_widths.remove(&side);
        ui.navigate_side(side,&initial,None,cx);
    });
    draw(win,cx);
}

fn check_path_strip(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>) {
    let path = PathBuf::from(std::env::var_os("PAPKA_LAYOUT_TEST").unwrap())
        .join("a/_temp/Papka-UI-01234567-1234-1234-1234-123456789123/Грозный/РД/Чертежи");
    std::fs::create_dir_all(&path).unwrap();
    draw(win,cx);
    let pane = f32::from(rect("focused-nav").size.width);
    let (side, initial) = entity.update(cx,|ui,cx| {
        let side = ui.active_side();
        let initial = ui.pane_path(side);
        ui.pane_measured_widths.insert(side,pane);
        ui.navigate_side(side,&path,None,cx);
        (side,initial)
    });
    draw(win,cx);
    let parents = RECTS.with_borrow(|r|r["path-ancestor"].clone());
    let leaf = rect("path-leaf");
    let strip = rect("path-strip");
    println!("path pane={pane} parents={:?} leaf={:?} spare={:?}",
        parents.iter().map(|r|r.size.width).collect::<Vec<_>>(),leaf.size.width,strip.right()-leaf.right()-px(20.));
    assert_eq!(parents.len(),5);
    assert!(leaf.right()+px(20.) <= strip.right());
    assert!(parents.iter().all(|r|r.size.width>=px(19.) && r.size.width<=px(220.)));
    if pane > 790. {
        assert!(parents[2].size.width >= px(215.), "long project name clipped early");
        assert!(parents[3].size.width >= px(60.), "city name clipped early");
    }
    click("path-ancestor",win,cx);
    assert_eq!(entity.read(cx).pane_path(side),path.parent().unwrap());
    assert_eq!(entity.read(cx).selected.as_ref(),Some(&path));
    click("path-leaf",win,cx);
    assert_eq!(entity.read(cx).address_editing,Some(side));
    send_key(win,cx,"escape");
    assert_eq!(entity.read(cx).address_editing,None);
    click("path-leaf",win,cx);
    click("focused-tab",win,cx);
    assert!(entity.read(cx).focus_handle.is_focused(win));
    entity.update(cx,|ui,cx|ui.navigate_side(side,&initial,None,cx));
}

fn check_compact_path(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>) {
    let path = PathBuf::from(std::env::var_os("PAPKA_LAYOUT_TEST").unwrap())
        .join("a/_temp/Длинное имя проекта/Грозный/РД/Очень длинное имя текущей папки с чертежами");
    std::fs::create_dir_all(&path).unwrap();
    let pane = rect("focused-nav");
    let (side,initial) = entity.update(cx,|ui,cx| {
        let side = ui.active_side();
        let initial = ui.pane_path(side);
        ui.pane_measured_widths.insert(side,f32::from(pane.size.width));
        ui.navigate_side(side,&path,None,cx);
        (side,initial)
    });
    draw(win,cx);
    let strip = rect("path-strip");
    let leaf = rect("path-leaf");
    println!("path split={:?} leaf={:?}",pane.size.width,leaf.size.width);
    assert!(strip.left()>=pane.left() && strip.right()<=pane.right());
    assert!(leaf.left()>=strip.left() && leaf.right()+px(20.)<=strip.right());
    assert!(leaf.size.width>=px(64.) && leaf.size.width<=px(220.));
    if pane.size.width==px(400.) {
        // 318 px already fits 98 px of this exact name. A short parent
        // must not make it substantially less legible in the wider pane.
        let parent = rect("path-ancestor");
        assert!(parent.size.width>=px(28.) && parent.right()<leaf.left());
        assert!(leaf.size.width>=px(100.),"the current folder shrank to {:?}",leaf.size.width);
    }
    click("path-leaf",win,cx);
    assert_eq!(entity.read(cx).address_editing,Some(side));
    send_key(win,cx,"escape");
    entity.update(cx,|ui,cx|ui.navigate_side(side,&initial,None,cx));
}

/// Exercise the arrows at their real centres. Pending requests are backed
/// only by the local fixture; no UNC connection or network timeout needed.
fn check_navigation_buttons(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>) {
    draw(win,cx);
    let bar = rect("focused-nav");
    let press = |i:usize,win:&mut Window,cx:&mut App| {
        let nav = crate::ui_tokens::navigation_bar(f32::from(bar.size.width));
        let x = nav.inset + nav.button/2. + (nav.button+nav.gap)*i as f32;
        let pos = gpui::point(bar.left()+px(x),bar.center().y);
        press_at(win,cx,MouseButton::Left,pos);
        assert_eq!(rect("focused-nav"),bar);
    };
    let side = entity.read(cx).active_side();
    let from = entity.read(cx).pane_path(side);
    let pane = entity.read(cx).browser.active_pane();
    assert!(!pane.can_go_back() && !pane.can_go_forward());
    for index in 0..=1 {
        entity.update(cx,|ui,cx| assert!(ui.open_network_location(from.clone(),cx)));
        press(index,win,cx);
        entity.update(cx,|ui,cx| ui.go_back(index==1,cx)); // Same command from the keyboard.
        assert_eq!(entity.read(cx).pane_path(side),from);
        entity.update(cx,|ui,_| assert!(ui.network.cancel_open(), "disabled arrow cancelled pending visit"));
    }
    press(2,win,cx);
    assert_eq!(entity.read(cx).pane_path(side),from.parent().unwrap());
    press(0,win,cx);
    assert_eq!(entity.read(cx).pane_path(side),from);
    press(1,win,cx);
    assert_eq!(entity.read(cx).pane_path(side),from.parent().unwrap());
    press(0,win,cx);
    assert_eq!(entity.read(cx).pane_path(side),from);
}

/// The action must belong to the visible pane, not the full-width table.
fn check_empty_list(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>) {
    let side = entity.read(cx).active_side();
    let folder = entity.read(cx).pane_path(side);
    let normal = entity.read(cx).list_widths_for(side);
    entity.update(cx,|ui,cx| {
        ui.set_view(false,false,cx);
        ui.dirs.cache.insert(folder.clone(),Arc::new(browser::scan_directory(&folder,100).unwrap()));
        let mut wide = normal;
        wide[0] = 920.;
        ui.pane_list_widths.insert(side,wide);
        ui.filter = "заведомо-нет-совпадений".into();
        assert!(ui.folder_view(side,&folder).unwrap().1.is_empty());
    });
    draw(win,cx);
    let pane = rect("focused-nav");
    let scroll = entity.read(cx).list_scroll_handles[&side].clone();
    for x in [0.,-160.,-500.] {
        scroll.set_offset(gpui::point(px(x),px(0.)));
        draw(win,cx);
        assert_eq!(scroll.offset().x,px(x));
        let action = rect("empty-action");
        println!("empty pane={:?} x={x} centre={:?} reset={:?}",pane.size.width,pane.center().x,action.center().x);
        assert!(action.left()>=pane.left() && action.right()<=pane.right());
        assert!(f32::from(action.center().x - pane.center().x).abs()<=1.);
    }
    // Paste a long name, with spaces where an unbounded label could wrap.
    let reset = rect("empty-action");
    entity.update(cx,|ui,cx| {
        ui.filter = "План ограждения котлована. Сечение 01. ".repeat(6);
        cx.notify();
    });
    draw(win,cx);
    println!("filter details: pane={:?} reset y={:?}->{:?}",pane.size.width,reset.center().y,rect("empty-action").center().y);
    assert_eq!(rect("empty-action"), reset, "a long query moved the filter reset");
    entity.update(cx,|ui,cx| {
        ui.set_kind_filter(Some(Kind::Drawings),cx);
        ui.set_label_filter(Some(Label::Obsolete),cx);
    });
    draw(win,cx);
    let detail = rect("empty-detail");
    assert!(detail.left()>=pane.left()+px(6.) && detail.right()<=pane.right()-px(6.));
    assert!(detail.size.height<=px(22.) && detail.bottom()<reset.top());
    assert_eq!(rect("empty-action"),reset);
    click("empty-action",win,cx);
    entity.update(cx,|ui,cx| {
        assert_eq!(ui.pane_path(side),folder);
        assert!(ui.filter.is_empty() && ui.kinds.get(side).is_none() && ui.label_filter(side).is_none());
        assert!(!ui.folder_view(side,&folder).unwrap().1.is_empty());
        ui.pane_list_widths.insert(side,normal);
        cx.notify();
    });
    scroll.set_offset(Default::default());
    draw(win,cx);
}

fn check_pane_zoom(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>) {
    let side = entity.read(cx).active_side();
    let groups = entity.read(cx).browser.leaves();
    let phase = entity.update(cx,|ui,cx|{
        let folder = ui.pane_path(side);
        let (listing,order) = ui.folder_view(side,&folder).unwrap();
        let file = listing.entries[order[0]].path.clone();
        ui.click_entry(side,&folder,file,Default::default(),cx);
        win.focus(&ui.focus_handle,cx);
        // Exercise the narrow title with the existing update indicator present.
        let phase = ui.updates.phase.clone();
        if groups.len() == 4 { ui.updates.phase = crate::updates::Phase::RolledBack; }
        phase
    });
    draw(win,cx);
    let files = entity.read(cx).selection();
    assert_eq!(files.len(),1);
    let drag = rect("title-drag");
    assert!(!RECTS.with_borrow(|r|r.contains_key("restore-layout")));
    send_key(win,cx,"f11");
    assert_eq!(entity.read(cx).expanded_pane,Some(side));
    let control = rect("restore-layout");
    let reduced = rect("title-drag");
    println!("zoom panes={} action={:?} drag={:?}",groups.len(),control.size,reduced.size.width);
    assert!(reduced.right()<=control.left() && reduced.size.width>=px(100.));
    assert!(control.right()<win.viewport_size().width && control.bottom()<=drag.bottom());
    click("restore-layout",win,cx);
    let ui = entity.read(cx);
    assert!(ui.expanded_pane.is_none());
    assert_eq!(ui.active_side(),side);
    assert_eq!(ui.browser.leaves(),groups);
    assert_eq!(ui.selection(),files);
    assert_eq!(rect("title-drag"),drag);
    assert!(!RECTS.with_borrow(|r|r.contains_key("restore-layout")));
    entity.update(cx,|ui,_|ui.updates.phase=phase);
}

fn check_sidebar_homonyms(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>) {
    let root = PathBuf::from(std::env::var_os("PAPKA_LAYOUT_TEST").unwrap()).join("cities");
    let pinned = ["Омск/РД/Чертежи","Иркутск/РД/Чертежи","Пояснения · Этап"].map(|n|root.join(n));
    let visits = ["Тула/РД/Сметы","Нижний Новгород/РД/Сметы","Письма"].map(|n|root.join(n));
    for path in pinned.iter().chain(&visits) { std::fs::create_dir_all(path).unwrap(); }
    let (side,initial,favorites,recent) = entity.update(cx,|ui,cx| {
        let side = ui.active_side();
        let favorites = std::mem::replace(&mut ui.favorites,pinned.to_vec());
        let recent = std::mem::replace(&mut ui.recent,visits.to_vec());
        cx.notify();
        (side,ui.pane_path(side),favorites,recent)
    });
    draw(win,cx);
    let contexts = RECTS.with_borrow(|r|r.get("sidebar-context").cloned().unwrap_or_default());
    println!("sidebar contexts={:?}",contexts.iter().map(|r|r.size.width).collect::<Vec<_>>());
    assert_eq!(contexts.len(),4, "only duplicate names need their project");
    assert!(contexts.iter().all(|r|r.left()==px(40.) && r.size.width>px(20.)));
    assert!(contexts[0].size.width<contexts[1].size.width);
    assert!(contexts[2].size.width<contexts[3].size.width);
    // The disambiguating project label belongs to the entire row. Both
    // quick-open gestures must leave the original visit intact and focused
    // for keyboard navigation as soon as the new tab is closed.
    let tabs = entity.read(cx).browser.tab_count();
    for (index, folder) in [(1, &pinned[1]), (3, &visits[1])] {
        let position = contexts[index].center();
        for button in [MouseButton::Middle, MouseButton::Left] {
            let modifiers = gpui::Modifiers { control:button==MouseButton::Left, ..Default::default() };
            win.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
                button, position, modifiers, click_count:1, ..Default::default()
            }), cx);
            win.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
                button, position, modifiers, click_count:1
            }), cx);
            draw(win,cx);
            let ui = entity.read(cx);
            assert_eq!(ui.browser.tab_count(),tabs+1,"{button:?} on {folder:?}");
            if button == MouseButton::Middle {
                assert_eq!(ui.pane_path(side),initial);
                assert_eq!(ui.browser.active_group().tabs.last().unwrap().active().path,*folder);
                assert!(ui.focus_handle.is_focused(win));
                send_key(win,cx,"ctrl-shift-tab");
            }
            let ui = entity.read(cx);
            assert_eq!(ui.pane_path(side),*folder);
            assert!(ui.focus_handle.is_focused(win));
            send_key(win,cx,"ctrl-w");
            assert_eq!(entity.read(cx).browser.tab_count(),tabs);
            assert_eq!(entity.read(cx).pane_path(side),initial);
        }
    }
    press_at(win,cx,MouseButton::Left,contexts[1].center());
    assert_eq!(entity.read(cx).pane_path(side),pinned[1]);
    click("sidebar-context",win,cx);
    assert_eq!(entity.read(cx).pane_path(side),visits[1]);
    assert_eq!(entity.read(cx).browser.tab_count(),tabs);
    entity.update(cx,|ui,cx| {
        assert_eq!(ui.favorites,pinned);
        ui.navigate_side(side,&initial,None,cx);
        ui.favorites=favorites;
        ui.recent=recent;
    });
}

fn check_project_focus(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>) {
    let side = entity.read(cx).active_side();
    let peer = entity.read(cx).browser.leaves().into_iter().find(|g|*g!=side).unwrap();
    let pane_width = f32::from(rect("focused-nav").size.width);
    let folder = PathBuf::from(std::env::var_os("PAPKA_LAYOUT_TEST").unwrap())
        .join("cities/Иркутск/РД/Расчётные схемы и чертежи ограждения котлована");
    std::fs::create_dir_all(&folder).unwrap();
    let names = ["Ограждение котлована жилого комплекса · Этап I",
        "Ограждение котлована жилого комплекса · Этап II","Проект в архиве"].map(str::to_owned);
    let original = entity.update(cx,|ui,cx| {
        let saved = std::mem::replace(&mut ui.workspace_names,names.to_vec());
        ui.browser.start_project(side,&names[0]).unwrap();
        ui.browser.start_project(peer,&names[1]).unwrap();
        // This headless callback has not yet yielded to deferred pane measurement.
        for group in [side,peer] { ui.pane_measured_widths.insert(group,pane_width); }
        ui.navigate_side(side,&folder,None,cx);
        cx.notify();
        saved
    });
    draw(win,cx);
    let rows = RECTS.with_borrow(|r|r["workspace-row"].clone());
    assert_eq!(rows.len(),3);
    for (index,group) in [(0,side),(1,peer),(0,side)] {
        if entity.read(cx).active_side()!=group {
            press_at(win,cx,MouseButton::Left,rows[index].center());
        }
        assert_eq!(entity.read(cx).active_side(),group);
        assert_eq!(RECTS.with_borrow(|r|r["focused-project"].clone()),[rows[index]]);
        assert_eq!(RECTS.with_borrow(|r|r["workspace-row"].clone()),rows);
        let strip = entity.read(cx).tab_scroll[&group].bounds();
        let tab = rect("focused-tab");
        println!("project pane={pane_width} strip={:?} tab={:?}",strip.size.width,tab.size.width);
        assert!(tab.left()>=strip.left() && tab.right()<=strip.right(),
            "the project label clips the active folder or its close button: {tab:?} vs {strip:?}");
        assert!(tab.size.width>=px(96.));
    }
    // The active tab still has a reachable close target after adding a
    // second long name. Do not close the project or the neighbouring pane.
    let initial = entity.read(cx).browser.active_group().tabs.len();
    entity.update(cx,|ui,cx|ui.add_tab(cx));
    draw(win,cx);
    draw(win,cx);
    assert_eq!(entity.read(cx).browser.active_group().tabs.len(),initial+1);
    let tab = rect("focused-tab");
    let position = gpui::point(tab.right()-px(14.),tab.center().y);
    assert!(entity.read(cx).tab_scroll[&side].bounds().contains(&position));
    win.dispatch_event(PlatformInput::MouseMove(gpui::MouseMoveEvent {
        position, pressed_button: None, ..Default::default()
    }),cx);
    draw(win,cx);
    press_at(win,cx,MouseButton::Left,position);
    assert_eq!(entity.read(cx).browser.active_group().tabs.len(),initial);
    assert_eq!(entity.read(cx).browser.project_group(&names[0]),Some(side));
    assert_eq!(entity.read(cx).browser.project_group(&names[1]),Some(peer));
    entity.update(cx,|ui,cx| {
        ui.browser.close_project(side).unwrap();
        ui.browser.close_project(peer).unwrap();
        ui.workspace_names = original;
        cx.notify();
    });
    draw(win,cx);
}

/// Sidebar reflow changes the strip, not the active tab identity.
fn check_tab_resize(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>) {
    let side = entity.read(cx).active_side();
    let folder = PathBuf::from(std::env::var_os("PAPKA_LAYOUT_TEST").unwrap())
        .join("cities/Тула/РД/Продольные сечения и расчётные схемы");
    std::fs::create_dir_all(&folder).unwrap();
    let previous = entity.update(cx,|ui,cx| {
        let previous = ui.browser.clone();
        ui.show_sidebar = false;
        for _ in 0..3 { ui.browser.new_tab(side,&folder).unwrap(); }
        cx.notify();
        previous
    });
    let scroll = entity.read(cx).tab_scroll[&side].clone();
    let tab_id = entity.read(cx).browser.active_tab().id();
    for show in [false,true] {
        entity.update(cx,|ui,cx| { ui.show_sidebar = show; cx.notify(); });
        draw(win,cx);
        draw(win,cx);
        let strip = scroll.bounds();
        let tab = rect("focused-tab");
        println!("strip sidebar={show} width={:?} tab overflow={:?}",strip.size.width,tab.right()-strip.right());
        assert_eq!(entity.read(cx).browser.active_tab().id(),tab_id);
        assert!(tab.left()>=strip.left() && tab.right()<=strip.right(), "current tab disappeared during resize");
    }
    // An intentional scroll toward an earlier tab must not snap back.
    scroll.set_offset(Default::default());
    draw(win,cx);
    draw(win,cx);
    assert_eq!(scroll.offset().x,px(0.));
    assert!(rect("focused-tab").right()>scroll.bounds().right());
    for show in [false,true] {
        entity.update(cx,|ui,cx| { ui.show_sidebar = show; cx.notify(); });
        draw(win,cx);
        draw(win,cx);
        assert_eq!(scroll.offset().x,px(0.));
    }
    entity.update(cx,|ui,cx| { ui.browser=previous; cx.notify(); });
    draw(win,cx);
}

fn check_density(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>, count: usize) {
    let side = entity.read(cx).active_side();
    let path = entity.read(cx).pane_path(side);
    let widths = entity.update(cx, |ui,cx| {
        ui.set_view(false,false,cx);
        ui.pane_list_widths.insert(side, layout::LIST_DEFAULT)
    });
    let selected = entity.read(cx).selected.clone();
    let mut heights = Vec::new();
    for compact in [false,true,false] {
        entity.update(cx,|ui,_| ui.compact_panels = compact);
        draw(win,cx);
        draw(win,cx);
        let ui = entity.read(cx);
        let metrics = ui_tokens::panels(compact);
        let tab = rect("focused-tab");
        let nav = rect("focused-nav");
        assert_eq!(tab.bottom(),nav.top());
        assert_eq!(nav.size.height + px(1.),px(metrics.nav));
        assert_eq!(tab.size.height,px(metrics.tabs-2.));
        assert_eq!(rect("operation-review").size.height,px(metrics.sidebar));
        assert_eq!(ui.selected,selected);
        assert_eq!(ui.list_widths_for(side),layout::LIST_DEFAULT);
        let rows = ui.scroll_handles[&(side,path.clone())].0.borrow().base_handle.bounds();
        let h = f32::from(rows.size.height);
        println!("density panes={count} compact={compact} viewport={h} rows24={} rows22={}",
            (h/24.).floor(),(h/22.).floor());
        heights.push(h);
    }
    assert_eq!(heights[0],heights[2]);
    assert!(heights[1]-heights[0]>=16.);
    entity.update(cx,|ui,_| {
        ui.pane_list_widths.remove(&side);
        if let Some(old) = widths { ui.pane_list_widths.insert(side,old); }
    });
}
