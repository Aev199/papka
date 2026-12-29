//! Linux GPUI headless: real layout, text metrics and hit testing; no compositor.
//! The wrapper creates a disposable Papka-Test profile and an empty home.
use super::*;
use filemanager_core::{kinds::Kind, labels::Label, places::PlaceKind};
use gpui::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput};

mod visual;
mod tracks;
mod surfaces;
mod visits;
mod workspaces;
mod creation;
mod transfer_workflows;
mod address;
mod preview;
mod versions;
use visits::{check_reopen_visit, check_search_return};

type Rect = Bounds<Pixels>;
thread_local! {
    static RECTS: std::cell::RefCell<HashMap<&'static str, Vec<Rect>>> = Default::default();
}

pub(crate) fn probe(key: &'static str) -> impl IntoElement {
    gpui::canvas(move |bounds, _, _| {
        RECTS.with_borrow_mut(|r| r.entry(key).or_default().push(bounds));
    }, |_,_,_,_| {}).absolute().inset_0()
}

pub(crate) fn button_probe(button: gpui::Stateful<gpui::Div>, id: &gpui::ElementId) -> gpui::Stateful<gpui::Div> {
    if let gpui::ElementId::Name(name) = id {
        for key in ["empty-action","dialog-cancel","dialog-confirm","card-add","card-cancel","card-save","transfer-copy-errors","transfer-retry","conflict-keep","conflict-replace","conflict-cancel","comparison-left","comparison-right",
                    "comparison-cancel","comparison-overwrite","comparison-close","comparison-again","bulk-apply","bulk-cancel",
                    "group-stage","group-paths","group-rename","cancel-settings"] {
            if name.as_ref() == key { return button.child(probe(key)); }
        }
    }
    button
}

fn has_rect(key: &str) -> bool {
    RECTS.with_borrow(|r| r.get(key).is_some_and(|rects| !rects.is_empty()))
}

fn rect(key: &str) -> Rect {
    RECTS.with_borrow(|r| *r.get(key).unwrap_or_else(|| panic!("missing {key}")).last().unwrap())
}

fn draw(window: &mut Window, cx: &mut App) {
    RECTS.with_borrow_mut(|r| r.clear());
    window.refresh();
    window.draw(cx).clear(cx);
}

fn press_at(window: &mut Window, cx: &mut App, button: MouseButton, position: gpui::Point<Pixels>) {
    window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
        button, position, click_count:1, ..Default::default()
    }), cx);
    window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
        button, position, click_count:1, ..Default::default()
    }), cx);
    draw(window, cx);
}

fn click(key: &str, window: &mut Window, cx: &mut App) {
    press_at(window,cx,MouseButton::Left,rect(key).center());
}

const FILTER: &str = "Пример-длинного-имени-для-проверки";

fn configure(ui: &mut Explorer, win: &mut Window, cx: &mut Context<Explorer>, light: bool) {
    ui.tour = None; // The disposable profile would otherwise intercept list shortcuts.
    theme::set_animations(false);
    theme::set_light(light);
    Theme::change(if light { ThemeMode::Light } else { ThemeMode::Dark }, Some(win), cx);
    view::apply_component_theme(cx);
    ui.show_inspector = true;
    ui.show_sidebar = true;
    ui.stack_versions = false;
    let folder = ui.pane_path(ui.active_side());
    let listing = browser::scan_directory(&folder, 100).unwrap();
    let tagged: Vec<_> = listing.entries.iter().filter(|e| !e.name.starts_with("untagged"))
        .map(|e| e.path.clone()).collect();
    ui.dirs.cache.insert(folder.clone(), Arc::new(listing));
    ui.set_label(tagged, Some(Label::Obsolete), cx);
    ui.set_label_filter(Some(Label::Obsolete), cx);
    ui.set_kind_filter(Some(Kind::Drawings), cx);
    ui.search_input.update(cx, |input,cx| input.set_value(FILTER, win, cx));
    ui.filter = FILTER.into();
    ui.search.query = FILTER.into();
    ui.filter_open = false;
    let file = folder.join(format!("1-{FILTER}.dwg"));
    ui.selected = Some(file.clone());
    ui.zone.add(&file).unwrap();
    // Install live transfer controls without copying any bytes.
    for n in 1..=2 {
        ui.transfers.start_job("Копирование", &ui.zone, folder.join(format!("copy-{n}")), true, false, None, None);
    }
    ui.transfers.panel_hidden = true;
    ui.status = "Проверка очень длинного уведомления в правой части строки состояния".into();
    ui.places = vec![Place { label:"Домашняя папка".into(), path:folder, kind:PlaceKind::Home }];
    ui.favorites.clear();
    ui.workspace_names.clear();
    ui.recent.clear();
    ui.collapsed.clear();
}

// GUI #45 frame 49-window-640: minimum client width 760, sidebar
// visible, an 84px field and only three letters typed. Check the actual
// editable viewport, not the outer width which includes both icons.
fn check_short_filter(win:&mut Window, cx:&mut App, entity:&Entity<Explorer>, light:bool) {
    for query in ["out","РД1"] {
        entity.update(cx,|ui,cx| {
            ui.transfers=Default::default();
            ui.filter_open=true;
            ui.filter=query.into();
            ui.search_input.update(cx,|input,cx|input.set_value(query,win,cx));
            win.focus(&ui.search_input.focus_handle(cx),cx);
            cx.notify();
        });
        draw(win,cx);
        send_key(win,cx,"end");
        draw(win,cx);
        let field = rect("filter-field");
        let input = entity.read(cx).search_input.read(cx);
        assert_eq!(&*input.value(),query);
        let text = input.text_bounds().unwrap();
        let ink = input.range_to_bounds(&(0..query.len())).unwrap();
        let offset = input.scroll_offset().x;
        println!("quick input light={light} {query}: field={:?} text={:?} needed={:?} x={offset:?}",field.size.width,text.size.width,ink.size.width);
        assert!(field.right() <= rect("kind-filter").left());
        assert!(ink.size.width <= text.size.width && offset==px(0.), "short filter clipped: {query}");
    }
}

fn check_status(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>, width: usize, light: bool) {
    draw(win,cx);
    assert_eq!(rect("status-bar").size.width, px(width as f32));
    // With the name already in the inspector, a compact bar lends its
    // single-selection slot to the notice. Closing the inspector restores
    // the name without shifting any filter, transfer or command controls.
    if width < 850 {
        let ui = entity.read(cx);
        assert!(ui.show_inspector && !ui.operation_review && !ui.status.is_empty());
        assert_eq!(ui.selection().len(),1);
        assert!(!RECTS.with_borrow(|r|r.contains_key("status-selection")));
        let notice = rect("status-message");
        assert!(notice.size.width > px(0.));
        let pinned = ["quick-filter-chip","kind-filter","kind-filter-clear","label-filter-clear",
            "status-count","transfer-status","pause-copy","cancel-copy","bar-new-folder","bar-manual-order"];
        let with_inspector = pinned.map(rect);
        entity.update(cx,|ui,cx| { ui.show_inspector=false; cx.notify(); });
        draw(win,cx);
        assert_eq!(pinned.map(rect),with_inspector);
        assert_eq!(rect("status-selection").left(),notice.left());
    }
    let controls = ["quick-filter-chip", "kind-filter", "kind-filter-clear", "label-filter-clear",
        "status-count", "status-selection", "transfer-status", "pause-copy", "cancel-copy",
        "bar-new-folder", "bar-manual-order"];
    let before = controls.map(rect);
    // Compare with the same filters and no transfer to occupy the right
    // lane (Windows GUI frame 55). A toast must not move a reset button.
    let busy = entity.update(cx, |ui,_| std::mem::take(&mut ui.transfers));
    draw(win,cx);
    let fixed = ["kind-filter-clear","label-filter-clear","status-count","bar-new-folder","bar-manual-order"];
    let idle = fixed.map(rect);
    assert!(idle.windows(2).all(|p|p[0].right()<=p[1].left()));
    assert_eq!(&idle[3..], &before[9..]);
    if width>=804 {
        for (chip,button,name,prefix) in [
            ("kind-filter-chip","kind-filter-clear",Kind::Drawings.name(),4.),
            ("label-filter","label-filter-clear",Label::Obsolete.name(),16.),
        ] {
            let run = gpui::TextRun {len:name.len(),font:win.text_style().font(),color:gpui::black(),
                background_color:None,underline:None,strikethrough:None,letter_spacing:None};
            let needed = win.text_system().shape_line(name.into(),px(ui_tokens::SECONDARY_TEXT),&[run],None).width;
            let shown = rect(button).left()-rect(chip).left()-px(prefix);
            println!("filter {width} {name}: space {shown:?} text {needed:?}");
            assert!(shown+px(1.)>=needed,"status caption is unnecessarily clipped");
        }
    }
    let message = entity.update(cx,|ui,_|std::mem::take(&mut ui.status));
    draw(win,cx);
    assert_eq!(fixed.map(rect),idle);
    entity.update(cx,|ui,_| {ui.transfers=busy;ui.status=message;});
    draw(win,cx);
    assert_eq!(controls.map(rect),before);
    let info = rect("status-information");
    for r in &before[..6] {
        assert!(r.left() >= info.left() && r.size.width > px(0.) && r.right() <= info.right(), "{r:?} vs {info:?}");
    }
    assert!(before.windows(2).all(|pair| pair[0].right() <= pair[1].left()), "{before:?}");
    visual::check_status_divider(width);
    assert!(before.last().unwrap().right() <= rect("status-bar").right());
    println!("D {width} light={light} quick={:?} count={:?} selected={:?} cancel={:?}",
        before[0].size.width, before[4].size.width, before[5].size.width, before[8].origin.x);
    entity.update(cx, |ui,cx| {
        ui.status.clear();
        ui.show_inspector = true;
        ui.transfers.fraction = Some(1.);
        cx.notify();
    });
    draw(win,cx);
    assert_eq!(before, controls.map(rect), "a notification moved a control");
    visual::check_status_divider(width);
    entity.update(cx, |ui,cx| {
        ui.filter_open = true;
        let folder = ui.pane_path(ui.active_side());
        let (listing, indices) = ui.folder_view(ui.active_side(), &folder).unwrap();
        assert_eq!(indices.len(), 3);
        ui.marked.extend(indices.iter().map(|i| listing.entries[*i].path.clone()));
        cx.notify();
    });
    draw(win,cx);
    let group = ["filter-field","kind-filter","kind-filter-clear","label-filter-clear","status-count","status-selection","transfer-status"].map(rect);
    visual::check_status_divider(width);
    assert!(group.iter().all(|r| r.size.width > px(0.)) && group.windows(2).all(|p| p[0].right() <= p[1].left()), "{group:?}");
    assert_eq!(rect("cancel-copy"), before[8]);
    click("pause-copy",win,cx);
    assert!(entity.read(cx).transfers.all_paused());
    assert_eq!(rect("cancel-copy"), before[8]);
    if light {
        click("cancel-copy",win,cx);
        assert!(entity.read(cx).transfers.running.iter().all(|j| j.control.is_cancelled()));
    }
    entity.update(cx, |ui,cx| { ui.filter_open = false; cx.notify(); });
    draw(win,cx);
    // Windows frame 55: all three filters, a marked group, and actual
    // Ctrl+C feedback. Also exercise the harder case with transfer controls.
    let mut jobs = Default::default();
    for copying in [false,true] {
        entity.update(cx,|ui,_|std::mem::swap(&mut jobs,&mut ui.transfers));
        win.focus(&entity.read(cx).focus_handle.clone(),cx);
        draw(win,cx);
        let keys = ["quick-filter-chip","kind-filter-clear","label-filter-clear","status-count",
            "status-selection","status-message","status-indicators","bar-new-folder"];
        let baseline = keys.map(rect);
        send_key(win,cx,"ctrl-c");
        assert_eq!(clipboard::read_files().unwrap().unwrap().paths.len(),3);
        let label = entity.read(cx).status.clone();
        assert!(label.contains("буфер") && label.ends_with(": 3"),"{label}");
        let run = gpui::TextRun {len:label.len(),font:win.text_style().font(),color:gpui::black(),
            background_color:None,underline:None,strikethrough:None,letter_spacing:None};
        let needed = win.text_system().shape_line(label.into(),px(ui_tokens::SECONDARY_TEXT),&[run],None).width;
        let notice = rect("status-message");
        let selected = rect("status-selection");
        println!("notice {width} copying={copying} bytes={:?} message={:?}/{needed:?} indicators={:?}",
            selected.size.width,notice.size.width,rect("status-indicators").size.width);
        assert!(notice.size.width+px(1.) >= needed, "clipboard notice is clipped");
        assert!(notice.left()-selected.right() >= px(8.));
        assert_eq!(keys.map(rect),baseline);
        if copying { assert_eq!(rect("cancel-copy"),before[8]); }
        entity.update(cx,|ui,_|ui.status.clear());
        draw(win,cx);
        assert_eq!(keys.map(rect),baseline);
    }
    let mut clear = ["quick-filter-chip", "kind-filter-clear", "label-filter-clear"];
    if light { clear.reverse(); }
    for (i, &key) in clear.iter().enumerate() {
        click(key,win,cx);
        entity.update(cx, |ui,_| {
            let group = ui.active_side();
            let folder = ui.pane_path(group);
            let removed = &clear[..=i];
            assert_eq!(ui.filter.is_empty(), removed.contains(&"quick-filter-chip"));
            assert_eq!(ui.search.query.is_empty(), ui.filter.is_empty());
            assert_eq!(ui.kinds.get(group).is_none(), removed.contains(&"kind-filter-clear"));
            assert_eq!(ui.label_filter(group).is_none(), removed.contains(&"label-filter-clear"));
            assert_eq!(ui.folder_view(group, &folder).unwrap().1.len(), 4+i);
        });
    }
    if !light {
        assert_eq!(rect("cancel-copy"), before[8]);
        click("cancel-copy",win,cx);
        assert!(entity.read(cx).transfers.running.iter().all(|j| j.control.is_cancelled()));
    }
    let menu_x = f32::from(rect("kind-filter").center().x);
    assert!((menu_x - 264.).abs() <= 2., "Тип: {menu_x}");
}

/// A filter changes the scope of a batch, not just its displayed counter.
fn check_filter_targets(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>, target: &std::path::Path) {
    let files = entity.read(cx).pane_path(entity.read(cx).active_side());
    let plans = ["1","2","3"].map(|n| files.join(format!("{n}-{FILTER}.dwg")));
    win.focus(&entity.read(cx).focus_handle.clone(), cx);
    draw(win,cx);
    for (key, text) in [("ctrl-a", None), ("п", Some("п"))] {
        let mut keystroke = gpui::Keystroke::parse(key).unwrap();
        keystroke.key_char = text.map(String::from);
        win.dispatch_event(PlatformInput::KeyDown(gpui::KeyDownEvent {
            keystroke, is_held:false, prefer_character_input:false,
        }),cx);
        draw(win,cx);
        let ui = entity.read(cx);
        assert_eq!(ui.selected.as_ref(), Some(&plans[0]));
        assert_eq!(ui.filter, text.unwrap_or_default());
        let visible = entity.update(cx, |ui,_| ui.folder_view(ui.active_side(), &files).unwrap().1.len());
        assert_eq!(visible, if text.is_some() { 5 } else { 6 });
        assert_eq!(entity.read(cx).selection().len(), visible);
    }
    entity.update(cx, |ui,cx| {
        ui.set_kind_filter(Some(Kind::Drawings),cx);
        assert_eq!(ui.selection().len(), 4);
        ui.set_label_filter(Some(Label::Obsolete),cx);
        assert_eq!(ui.selection(), plans);

        ui.begin_right_press(ui.active_side(), &files, &plans[0], Default::default());
        assert_eq!(ui.right_drag.take().unwrap().paths.as_slice(), plans);
        let mut zone = ui.zone_of(&ui.selection(),cx).unwrap();
        let copied = zone.copy_to(target);
        assert_eq!(copied.len(), 3);
        assert!(copied.iter().all(|(_,result)| result.is_ok()));
        assert_eq!(std::fs::read_dir(target).unwrap().count(), 3);
        for path in &plans {
            assert_eq!(std::fs::read(target.join(path.file_name().unwrap())).unwrap(), b"fixture");
        }

        // Clearing a filter must not silently put hidden files back into the batch.
        ui.key_dismiss(&keys::DismissOverlay,win,cx);
        assert!(ui.filter.is_empty());
        ui.set_kind_filter(None,cx);
        assert_eq!(ui.selection(), plans);
        ui.set_label(vec![plans[0].clone()], Some(Label::Work),cx);
        assert_eq!(ui.selection(), &plans[1..]);
        assert_eq!(ui.selected.as_ref(), Some(&plans[2]));
        assert_eq!(ui.anchor, ui.selected);
        ui.set_kind_filter(Some(Kind::Sheets),cx);
        assert!(ui.selection().is_empty());
        assert!(ui.anchor.is_none());
        ui.set_label_filter(None,cx);
        ui.set_kind_filter(None,cx);
        assert!(ui.selection().is_empty());

        // Filtering is not viewport clipping: offscreen rows are legitimate targets.
        let many = target.with_file_name("offscreen");
        std::fs::create_dir(&many).unwrap();
        for n in 0..80 { std::fs::write(many.join(format!("{n:02}.dwg")), "plan").unwrap(); }
        std::fs::write(many.join(".hidden.dwg"), "private").unwrap();
        std::fs::write(many.join("sheet.xlsx"), "sheet").unwrap();
        ui.dirs.cache.insert(many.clone(), Arc::new(browser::scan_directory(&many, 100).unwrap()));
        ui.navigate_side(ui.active_side(), &many, None, cx);
        if !ui.show_hidden { ui.toggle_hidden_files(cx); }
        ui.key_select_all(&keys::SelectAll,win,cx);
        assert_eq!(ui.selection().len(), 82);
        ui.set_kind_filter(Some(Kind::Drawings),cx);
        assert_eq!(ui.selection().len(), 81);
        ui.toggle_hidden_files(cx);
        assert_eq!(ui.selection(), (0..80).map(|n| many.join(format!("{n:02}.dwg"))).collect::<Vec<_>>());
        assert!(ui.marked.contains(ui.selected.as_ref().unwrap()));
        assert!(ui.marked.contains(ui.anchor.as_ref().unwrap()));
    });
}

/// Same grid geometry for moving a cursor and extending a Shift range.
fn check_tile_ranges(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>) -> (usize,Vec<PathBuf>) {
    // Reuse the 80 drawings in the filtered folder, not its hidden drawing or sheet.
    let paths = entity.update(cx, |ui,_| {
        let side = ui.active_side();
        let (listing,order) = ui.folder_view(side,&ui.pane_path(side)).unwrap();
        order.iter().map(|&i| listing.entries[i].path.clone()).collect::<Vec<_>>()
    });
    assert_eq!(paths.len(), 80);
    win.focus(&entity.read(cx).focus_handle.clone(),cx);
    draw(win,cx);
    send_key(win,cx,"ctrl-3");
    send_key(win,cx,"home");
    let ui = entity.read(cx);
    let columns = ui.thumb_columns[&ui.active_side()];
    assert!(columns > 1 && columns < paths.len());
    send_key(win,cx,"down");
    assert_eq!(entity.read(cx).selected.as_ref(), Some(&paths[columns]));
    send_key(win,cx,"home");
    for (key,endpoint) in [("shift-down",columns), ("shift-right",columns+1), ("shift-up",1), ("shift-left",0)] {
        send_key(win,cx,key);
        let ui = entity.read(cx);
        assert_eq!(ui.selected.as_ref(), Some(&paths[endpoint]), "{key}, columns={columns}");
        assert_eq!(ui.anchor.as_ref(), Some(&paths[0]));
        assert_eq!(ui.selection(), paths[..=endpoint]);
    }
    send_key(win,cx,"end");
    send_key(win,cx,"shift-up");
    assert_eq!(entity.read(cx).selection(), paths[paths.len()-1-columns..]);
    send_key(win,cx,"ctrl-f");
    for key in ["shift-left", "shift-home", "shift-end", "shift-pageup", "shift-pagedown"] { send_key(win,cx,key); }
    assert!(entity.read(cx).search_input.focus_handle(cx).is_focused(win));
    assert_eq!(entity.read(cx).selection(), paths[paths.len()-1-columns..]);
    send_key(win,cx,"escape");
    send_key(win,cx,"ctrl-i");
    assert!(!entity.read(cx).show_inspector);
    (columns,paths)
}

// GPUI commits measured pane bounds after the previous window update returns.
fn check_tile_reflow(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>, columns: usize, paths: &[PathBuf]) {
    draw(win,cx);
    send_key(win,cx,"home");
    let ui = entity.read(cx);
    let wider = ui.thumb_columns[&ui.active_side()];
    println!("tile range columns: {columns} -> {wider}");
    assert!(wider > columns, "closing the inspector must reflow the fixture");
    send_key(win,cx,"shift-down");
    assert_eq!(entity.read(cx).selection(), paths[..=wider]);
    for mode in ["ctrl-1","ctrl-2"] {
        send_key(win,cx,mode);
        send_key(win,cx,"home");
        send_key(win,cx,"shift-down");
        assert_eq!(entity.read(cx).selection(), paths[..2]);
    }
    check_page_ranges(win,cx,entity,paths);
}

/// Closing tabs around a quick filter must leave the command source alone.
fn check_page_ranges(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>, paths: &[PathBuf]) {
    for mode in ["ctrl-1", "ctrl-2", "ctrl-3"] {
        for key in [mode,"home","pagedown"] { send_key(win,cx,key); }
        let target = entity.read(cx).selected.as_ref().unwrap();
        let page = paths.iter().position(|p| p == target).unwrap();
        assert!((1..paths.len()-1).contains(&page), "{mode}: page {page}");
        for key in ["home","shift-pagedown"] { send_key(win,cx,key); }
        assert_eq!(entity.read(cx).selection(), paths[..=page], "{mode}: Shift+PgDn");
        send_key(win,cx,"shift-pageup");
        assert_eq!(entity.read(cx).selection(), paths[..1], "{mode}: Shift+PgUp");
        let ui = entity.read(cx);
        let anchor = if mode == "ctrl-3" { ui.thumb_columns[&ui.active_side()] } else { 1 };
        for key in ["down","shift-end"] { send_key(win,cx,key); }
        assert_eq!(entity.read(cx).selection(), paths[anchor..], "{mode}: Shift+End");
        send_key(win,cx,"shift-home");
        let ui = entity.read(cx);
        assert_eq!(ui.selection(), paths[..=anchor], "{mode}: Shift+Home across anchor");
        assert_eq!(ui.selected.as_ref(), paths.first());
        assert_eq!(ui.anchor.as_ref(), Some(&paths[anchor]));

        // No starting row: land on the requested edge without marking the folder.
        entity.update(cx, |ui,_| { ui.marked.clear(); ui.selected = None; ui.anchor = None; });
        send_key(win,cx,"shift-end");
        assert_eq!(entity.read(cx).selection(), paths[paths.len()-1..]);
        send_key(win,cx,"shift-home");
        assert_eq!(entity.read(cx).selection(), paths);
    }
}

fn check_background_close(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>, other: &std::path::Path) {
    let (source, peer, tab, paths, anchor) = entity.update(cx, |ui,cx| {
        ui.show_inspector = false;
        ui.dirs.cache.insert(other.into(), Arc::new(browser::scan_directory(other, 100).unwrap()));
        let source = ui.active_side();
        let folder = ui.pane_path(source);
        let peer = ui.browser.split(source, Edge::Right, None).unwrap();
        ui.browser.new_tab(peer, other).unwrap();
        ui.browser.new_tab(peer, other).unwrap(); // Same folder, distinct visits.
        ui.browser.new_tab(source, other).unwrap();
        ui.browser.new_tab(source, &folder).unwrap();
        ui.key_select_all(&keys::SelectAll,win,cx);
        ui.type_to_filter("п",win,cx);
        (source, peer, ui.browser.active_tab().id(), ui.selection(), ui.anchor.clone())
    });
    assert_eq!(paths.len(), 5);
    let check = |win: &Window, cx: &App| {
        let ui = entity.read(cx);
        assert_eq!(ui.active_side(), source);
        assert_eq!(ui.browser.active_tab().id(), tab);
        assert_eq!(ui.filter, "п");
        assert!(ui.filter_open && ui.search_input.focus_handle(cx).is_focused(win));
        assert_eq!(ui.selection(), paths);
        assert_eq!(ui.anchor, anchor);
        assert!(!ui.dirs.is_loading(&ui.pane_path(source)));
    };
    draw(win,cx);
    check(win,cx);
    for (group,index,button) in [
        (source,0,MouseButton::Middle), (peer,0,MouseButton::Middle),
        (peer,1,MouseButton::Left), (peer,0,MouseButton::Left),
    ] {
        let ui = entity.read(cx);
        let count = ui.browser.tab_count();
        let bounds = ui.tab_scroll[&group].bounds_for_item(index).unwrap();
        let mut position = bounds.center();
        if button == MouseButton::Left { position.x = bounds.right() - px(14.); }
        press_at(win,cx,button,position);
        assert_eq!(entity.read(cx).browser.tab_count(), count-1);
        check(win,cx);
    }
    entity.update(cx, |ui,cx| ui.close_other_tabs(ui.browser.active_group().active_tab,cx));
    draw(win,cx);
    assert_eq!(entity.read(cx).browser.tab_count(), 1);
    check(win,cx);

    // Closing the source itself still leaves a clean replacement tab.
    entity.update(cx, |ui,cx| {
        ui.browser.new_tab(source,other).unwrap();
        ui.browser.active_group_mut().active_tab = 0;
        ui.key_close_tab(&keys::CloseTab,win,cx);
    });
    draw(win,cx);
    let ui = entity.read(cx);
    assert_eq!(ui.pane_path(source), other);
    assert!(ui.filter.is_empty() && !ui.filter_open && ui.selection().is_empty());
}

fn send_key(win: &mut Window, cx: &mut App, key: &str) {
    win.dispatch_event(PlatformInput::KeyDown(gpui::KeyDownEvent {
        keystroke:gpui::Keystroke::parse(key).unwrap(), is_held:false, prefer_character_input:false,
    }),cx);
    draw(win,cx);
}

fn drag_preview_text(win: &mut Window, cx: &mut App, from: gpui::Point<Pixels>, to: gpui::Point<Pixels>) {
    let button = MouseButton::Left;
    win.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
        button, position:from, click_count:1, ..Default::default()
    }),cx);
    draw(win,cx);
    win.dispatch_event(PlatformInput::MouseMove(gpui::MouseMoveEvent {
        pressed_button:Some(button),position:to,..Default::default()
    }),cx);
    draw(win,cx);
    win.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
        button,position:to,click_count:1,..Default::default()
    }),cx);
    draw(win,cx);
}

fn check_search_keys(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>) {
    // Fixed stream snapshot, real window and dispatch. The folder underneath
    // has six entries and uses a tile grid, not the search results' row size.
    let folder = entity.update(cx, |ui,cx| {
        ui.transfers = Default::default();
        let folder = ui.pane_path(ui.active_side()).with_file_name("search");
        std::fs::create_dir_all(folder.join("rd")).unwrap();
        for n in 0..5 { std::fs::write(folder.join(format!("sheet-{n}.xlsx")), "sheet").unwrap(); }
        for n in 0..80 {
            std::fs::write(folder.join(format!("rd/plan-{n:02}.dwg")), format!("plan{n}")).unwrap();
        }
        ui.dirs.cache.insert(folder.clone(), Arc::new(browser::scan_directory(&folder, 100).unwrap()));
        ui.navigate_side(ui.active_side(),&folder,None,cx);
        ui.set_view(false,true,cx);
        ui.search.query = "plan".into();
        ui.start_full_search(cx);
        ui.stop_search();
        ui.search.clear_results();
        ui.search.hits = (0..80).map(|n| filemanager_core::find::Hit {
            path:folder.join(format!("rd/plan-{n:02}.dwg")), is_dir:false,
            size:5, modified:None, by_content:false,
        }).collect();
        ui.search.select_row(1);
        win.focus(&ui.focus_handle,cx);
        folder
    });
    draw(win,cx);
    let check = |cx: &App, key: &str, index: usize| {
        let ui = entity.read(cx);
        assert!(ui.search.active);
        assert_eq!(ui.pane_path(ui.active_side()), folder);
        assert!(ui.marked.is_empty() && ui.selected.is_none() && ui.anchor.is_none(),
            "{key}: hidden folder acquired {} paths", ui.selection().len());
        assert_eq!(ui.search.selected, Some(index), "{key}");
    };
    check(cx, "entry", 1);
    // Dispatch over real scrollable search results. A modal must own the wheel
    // even when its content has reached the end or cannot scroll at all.
    let hits = entity.read(cx).search.scroll.0.borrow().base_handle.clone();
    let original = hits.offset();
    let wheel = |win: &mut Window, cx: &mut App| {
        win.dispatch_event(PlatformInput::ScrollWheel(gpui::ScrollWheelEvent {
            position: hits.bounds().center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.),px(-5000.))),
            ..Default::default()
        }),cx);
        draw(win,cx);
        assert_eq!(hits.offset(), original, "wheel reached search behind overlay");
    };
    send_key(win,cx,"f1");
    assert!(!has_rect("settings-general-only"), "F1 appended general settings to shortcut help");
    let last = rect("shortcut-row");
    wheel(win,cx);
    let end = rect("shortcut-row");
    assert!(end.top() < last.top() && end.bottom() <= win.viewport_size().height);
    wheel(win,cx);
    assert_eq!(rect("shortcut-row"), end);
    send_key(win,cx,"home");
    assert_eq!(rect("shortcut-row"), last);
    send_key(win,cx,"down");
    let line = rect("shortcut-row");
    assert!(line.top() < last.top());
    send_key(win,cx,"up");
    assert_eq!(rect("shortcut-row"), last);
    send_key(win,cx,"pagedown");
    assert!(rect("shortcut-row").top() < line.top() && rect("shortcut-row").top() > end.top());
    send_key(win,cx,"pageup");
    assert_eq!(rect("shortcut-row"), last);
    send_key(win,cx,"end");
    assert_eq!(rect("shortcut-row"), end);

    // F1 is a standalone help window. Only full settings own the three tabs.
    send_key(win,cx,"ctrl-tab");
    assert!(entity.read(cx).settings.as_ref().unwrap().help_only);
    assert_eq!(rect("shortcut-row"), end);
    send_key(win,cx,"escape");
    check(cx,"close F1",1);
    send_key(win,cx,"ctrl-,");
    send_key(win,cx,"ctrl-shift-tab");
    send_key(win,cx,"end");
    assert!(!has_rect("settings-general-only"), "shortcut tab appended general settings");
    let settings_end = rect("shortcut-row");
    send_key(win,cx,"ctrl-tab");
    let first = rect("setting-focus");
    entity.update(cx, |ui,cx| ui.open_version_rules(win,cx));
    draw(win,cx);
    wheel(win,cx);
    assert_eq!(rect("setting-focus"), first, "nested dialog scrolled the settings behind it");
    send_key(win,cx,"escape");
    assert!(entity.read(cx).settings.as_ref().unwrap().focus.is_focused(win));
    for expected in [10,1,2,9,3,4,5,6,8,7] {
        send_key(win,cx,"down");
        assert_eq!(entity.read(cx).settings.as_ref().unwrap().selected, expected);
        assert!(rect("setting-focus").bottom() < rect("cancel-settings").top(), "hidden flag {expected}");
    }
    send_key(win,cx,"ctrl-shift-tab");
    assert_eq!(rect("shortcut-row"), settings_end, "tab lost its scroll position");
    send_key(win,cx,"escape");
    assert!(entity.read(cx).focus_handle.is_focused(win));
    check(cx,"close shortcut help",1);
    for overlay in ["dialog", "about", "update", "bulk"] {
        entity.update(cx, |ui,cx| {
            match overlay {
                "dialog" => ui.close_error = Some("test".into()),
                "about" => ui.about_open = true,
                "update" => {
                    ui.updates.dialog = true;
                    ui.updates.phase = crate::updates::Phase::Failed("test".into());
                }
                "bulk" => ui.bulk_rename_errors = Arc::new(vec!["test".into()]),
                _ => unreachable!(),
            }
            cx.notify();
        });
        draw(win,cx);
        wheel(win,cx);
        send_key(win,cx,"down");
        check(cx,overlay,1);
        if overlay == "update" {
            send_key(win,cx,"tab");
            assert_eq!(entity.read(cx).updates.dialog_focus, Some(crate::updates::UpdateAction::Retry));
            send_key(win,cx,"shift-tab");
            assert_eq!(entity.read(cx).updates.dialog_focus, Some(crate::updates::UpdateAction::Close));
        }
        send_key(win,cx,"escape");
        assert!(!entity.read(cx).interface_modal(), "Esc did not dismiss {overlay}");
        if overlay == "update" {
            assert_eq!(entity.read(cx).updates.dialog_focus, None);
        }
    }
    entity.update(cx, |ui, cx| ui.open_version_rules(win, cx));
    draw(win, cx);
    let builtin_before = entity.read(cx).version_editing.as_ref().unwrap().builtin;
    assert_eq!(entity.read(cx).version_editing.as_ref().unwrap().focus, crate::version_rules::Focus::Input);
    send_key(win, cx, "tab");
    assert_eq!(entity.read(cx).version_editing.as_ref().unwrap().focus, crate::version_rules::Focus::Builtin);
    send_key(win, cx, "space");
    assert_eq!(entity.read(cx).version_editing.as_ref().unwrap().builtin, !builtin_before);
    send_key(win, cx, "tab");
    assert_eq!(entity.read(cx).version_editing.as_ref().unwrap().focus, crate::version_rules::Focus::Cancel);
    send_key(win, cx, "tab");
    assert_eq!(entity.read(cx).version_editing.as_ref().unwrap().focus, crate::version_rules::Focus::Save);
    send_key(win, cx, "shift-tab");
    assert_eq!(entity.read(cx).version_editing.as_ref().unwrap().focus, crate::version_rules::Focus::Cancel);
    send_key(win, cx, "escape");
    assert!(entity.read(cx).version_editing.is_none());
    assert!(entity.read(cx).focus_handle.is_focused(win));
    // A second document of the same kind must not inherit the first one's
    // scroll position. Read the visible text with a real selection gesture.
    let text = || crate::quick_look::QuickContent::text(std::path::Path::new("sample.txt"), "FIRST\n".repeat(12)+&"LAST\n".repeat(100));
    entity.update(cx,|ui,cx| {
        ui.quick_look = Some(crate::quick_look::QuickLook::new(ui.search.hits[1].path.clone(), text()));
        cx.notify();
    });
    draw(win,cx);
    let select_line = |win:&mut Window,cx:&mut App| {
        let start = rect("selectable-text").origin + gpui::point(px(14.),px(25.));
        drag_preview_text(win,cx,start,start+gpui::point(px(100.),px(0.)));
        entity.read(cx).quick_look.as_ref().unwrap().selection.selected()
    };
    assert_eq!(select_line(win,cx).as_deref(), Some("FIRST"));
    wheel(win,cx);
    assert_eq!(select_line(win,cx).as_deref(), Some("LAST"));
    entity.update(cx,|ui,cx| {
        ui.search.select_row(2);
        let look = ui.quick_look.as_mut().unwrap();
        look.path = ui.search.hits[2].path.clone();
        look.stage(text());
        cx.notify();
    });
    draw(win,cx);
    assert_eq!(select_line(win,cx).as_deref(), Some("FIRST"));
    send_key(win,cx,"escape");
    send_key(win,cx,"up");
    check(cx,"return from preview",1);
    // Select backwards across formatted blocks, including multi-byte characters.
    let raw = "# Начало\n\n**Конец**";
    entity.update(cx, |ui,cx| {
        let path = ui.search.hits[1].path.clone();
        let doc = crate::markdown_preview::Document::parse(raw.into(), false);
        ui.quick_look = Some(crate::quick_look::QuickLook::new(path,
            crate::quick_look::QuickContent::Markdown(Arc::new(doc))));
        cx.notify();
    });
    draw(win,cx);
    let area = rect("selectable-text");
    let start = area.origin + gpui::point(px(6.),px(26.));
    let end = area.origin + gpui::point(px(200.),px(80.));
    let button = MouseButton::Left;
    drag_preview_text(win,cx,end,start);
    let selected = |cx:&App| entity.read(cx).quick_look.as_ref().unwrap().selection.selected();
    assert_eq!(selected(cx).as_deref(),Some("Начало\nКонец"));
    send_key(win,cx,"ctrl-c");
    check(cx,"copy text",1);
    press_at(win,cx,button,start);
    assert_eq!(selected(cx),None);
    send_key(win,cx,"ctrl-a");
    assert_eq!(selected(cx).as_deref(),Some("Начало\nКонец"));
    send_key(win,cx,"escape");
    // The native expanded PDF owns Ctrl+A and discards text on page change.
    entity.update(cx, |ui,cx| {
        let path=ui.search.hits[1].path.clone();
        let image=PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/app/icon.png");
        let mut look=crate::quick_look::QuickLook::new(path.clone(),
            crate::quick_look::QuickContent::Pdf {image,page:0,pages:2});
        look.pdf.page=Some(Arc::new(filemanager_core::pdf_text::Page{
            text:"Лист".into(),aspect:1.,glyphs:vec![filemanager_core::pdf_text::Glyph{
                rect:[0.1,0.2,0.3,0.25],start:0,end:"Лист".len()
            }]
        }));
        look.pdf.started=true;
        look.pdf.finished=true;
        ui.quick_look=Some(look);
        ui.expand_pdf(&path,cx);
    });
    draw(win,cx);
    send_key(win,cx,"ctrl-a");
    assert_eq!(entity.read(cx).quick_look.as_ref().unwrap().pdf.selected().as_deref(),Some("Лист"));
    entity.update(cx,|ui,cx|ui.quick_look_page(1,cx));
    assert!(entity.read(cx).quick_look.as_ref().unwrap().pdf.selected().is_none());
    send_key(win,cx,"escape");
    // The preview follows the cursor, never a hidden folder selection.
    for (key,index) in [("space",1), ("down",2), ("up",1)] {
        send_key(win,cx,key);
        check(cx,key,index);
        let ui = entity.read(cx);
        assert_eq!(ui.quick_look.as_ref().map(|look| &look.path), Some(&ui.search.hits[index].path));
    }
    wheel(win,cx);
    send_key(win,cx,"escape");
    check(cx,"close only the preview",1);
    assert!(entity.read(cx).quick_look.is_none());
    for open in [true,false] {
        send_key(win,cx,"space");
        assert_eq!(entity.read(cx).quick_look.is_some(), open);
        win.dispatch_event(PlatformInput::KeyDown(gpui::KeyDownEvent {
            keystroke:gpui::Keystroke::parse("space").unwrap(), is_held:true, prefer_character_input:false,
        }),cx);
        draw(win,cx);
        assert_eq!(entity.read(cx).quick_look.is_some(), open, "auto-repeat toggled preview");
        check(cx,"space toggle",1);
    }
    for key in ["shift-home","shift-end","shift-pagedown","shift-pageup"] {
        send_key(win,cx,key);
        check(cx,key,1);
    }
    for key in ["ctrl-a","shift-down","shift-up","right","left"] {
        send_key(win,cx,key);
        check(cx,key,1);
    }
    let height = f32::from(entity.read(cx).search.scroll.0.borrow().base_handle.bounds().size.height);
    let page = (height / layout::row_height()).floor() as usize - 1;
    assert!((2..78).contains(&page));
    for (key,index) in [("end",79), ("home",0), ("pagedown",page), ("pageup",0), ("down",1)] {
        send_key(win,cx,key);
        check(cx,key,index);
    }
    // Mouse and keyboard must identify the same hit even when the query
    // editor had the keyboard. File clipboard uses the process-local Linux backend.
    let first = folder.join("rd/plan-00.dwg");
    clipboard::write_files(std::slice::from_ref(&folder), true).unwrap();
    send_key(win,cx,"ctrl-shift-c");
    assert_eq!(entity.read(cx).status, format!("Путь скопирован: {}", folder.join("rd/plan-01.dwg").display()));
    entity.update(cx, |ui,cx| {
        ui.search_mode = true;
        ui.filter_open = true;
        win.focus(&ui.search_input.focus_handle(cx),cx);
        cx.notify();
    });
    draw(win,cx);
    send_key(win,cx,"space");
    assert!(entity.read(cx).quick_look.is_none(), "space in the query belongs to the editor");
    let bounds = entity.read(cx).search.scroll.0.borrow().base_handle.bounds();
    let position = gpui::point(bounds.center().x, bounds.top() + px(layout::row_height() * 0.5));
    press_at(win,cx,MouseButton::Left,position);
    check(cx,"click",0);
    assert!(entity.read(cx).focus_handle.is_focused(win));
    send_key(win,cx,"ctrl-c");
    let files = clipboard::read_files().unwrap().unwrap();
    assert!(!files.cut);
    assert_eq!(files.paths.as_slice(), std::slice::from_ref(&first));
    assert_eq!(std::fs::read(&files.paths[0]).unwrap(), b"plan0");
    send_key(win,cx,"ctrl-x");
    assert!(!clipboard::read_files().unwrap().unwrap().cut);
    send_key(win,cx,"ctrl-v");
    assert!(!entity.read(cx).transfers.copying);
    assert!(!folder.join("plan-00.dwg").exists());
    assert!(entity.read(cx).status.contains("папку назначения"));
    win.focus(&entity.read(cx).search_input.focus_handle(cx),cx);
    draw(win,cx);
    let second = gpui::point(position.x, position.y + px(layout::row_height()));
    press_at(win,cx,MouseButton::Right,second);
    assert!(entity.read(cx).focus_handle.is_focused(win));
    check(cx,"right click",1);

    send_key(win,cx,"space");
    assert!(entity.read(cx).quick_look.is_some());
    entity.update(cx, |ui,_| { ui.search.generation += 1; ui.status.clear(); });
    draw(win,cx);
    assert!(entity.read(cx).quick_look.is_none(), "outdated results must close their preview");
    send_key(win,cx,"space");
    assert!(entity.read(cx).quick_look.is_none());
    send_key(win,cx,"ctrl-c");
    send_key(win,cx,"ctrl-shift-c");
    assert_eq!(clipboard::read_files().unwrap().unwrap().paths, [first]);
    assert!(!entity.read(cx).status.starts_with("Путь скопирован:"));
    for key in ["end","pagedown","ctrl-a","down"] {
        send_key(win,cx,key);
        check(cx,key,1);
    }
    entity.update(cx, |ui,_| ui.search.clear_results());
    for key in ["home","end","pageup","ctrl-a","ctrl-c","ctrl-shift-c"] {
        send_key(win,cx,key);
        let ui = entity.read(cx);
        assert!(ui.search.selected.is_none() && ui.selection().is_empty(), "{key}");
    }
    send_key(win,cx,"ctrl-f");
    assert!(entity.read(cx).search_input.focus_handle(cx).is_focused(win));
    entity.update(cx, |ui,_| ui.status.clear());
    send_key(win,cx,"ctrl-a");
    assert!(entity.read(cx).status.is_empty(), "Ctrl+A in the input belongs to the text editor");
    send_key(win,cx,"escape");
    let ui = entity.read(cx);
    assert!(!ui.search.active && ui.selection().is_empty());
    send_key(win,cx,"ctrl-shift-c");
    assert_eq!(entity.read(cx).status, format!("Путь скопирован: {}", folder.display()));
}

fn check_search_reveal(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>, root: &std::path::Path) {
    let folder = root.join("reveal");
    std::fs::create_dir(&folder).unwrap();
    let plan = folder.join("План_v1.dwg");
    let sheet = folder.join("Сводка.xlsx");
    for file in ["План_v1.dwg","План_v2.dwg","Узел_v1.dwg","Узел_v2.dwg","Сводка.xlsx",".hidden.dwg"] {
        std::fs::write(folder.join(file), "fixture").unwrap();
    }
    entity.update(cx, |ui,cx| {
        ui.set_stack_versions(true);
        ui.set_kind_filter(Some(Kind::Sheets),cx);
        ui.set_label_filter(Some(Label::Important),cx);
        ui.dirs.cache.insert(folder.clone(),Arc::new(browser::scan_directory(&folder,100).unwrap()));
    });
    let reveal = |cx: &mut App, path: &std::path::Path, interrupt: bool| {
        entity.update(cx, |ui,cx| {
            let request = ui.dirs.begin(&folder,true).unwrap();
            ui.search.active = true;
            ui.reveal_search_hit(path.to_owned(),false,cx);
            assert!(ui.selection().is_empty(), "cached rows must not authorize an operation");
            if interrupt {
                ui.click_entry(ui.active_side(),&folder,sheet.clone(),Default::default(),cx);
            }
            let read = browser::scan_directory(&folder,100).unwrap();
            ui.dirs.finish(&folder,request,Ok(read),&[folder.clone()].into_iter().collect());
        });
    };
    reveal(cx,&plan,false);
    draw(win,cx);
    entity.update(cx, |ui,cx| {
        let side = ui.active_side();
        assert_eq!(ui.selection(), [plan.clone()]);
        let (listing,order) = ui.folder_view(side,&folder).unwrap();
        assert!(order.iter().any(|&i| listing.entries[i].path == plan));
        assert!(!order.iter().any(|&i| listing.entries[i].name == "Узел_v1.dwg"));
        assert!(ui.kinds.get(side).is_none() && ui.label_filter(side).is_none());
        ui.set_label(vec![sheet.clone()],Some(Label::Important),cx);
        ui.set_label_filter(Some(Label::Important),cx);
        ui.set_kind_filter(Some(Kind::Sheets),cx);
    });
    reveal(cx,&sheet,false);
    draw(win,cx);
    let ui = entity.read(cx);
    assert_eq!(ui.selection(), [sheet.clone()]);
    assert_eq!(ui.kinds.get(ui.active_side()), Some(Kind::Sheets));
    assert_eq!(ui.label_filter(ui.active_side()), Some(Label::Important));

    reveal(cx,&folder.join(".hidden.dwg"),false);
    draw(win,cx);
    assert!(!entity.read(cx).show_hidden && entity.read(cx).selection().is_empty());
    assert!(entity.read(cx).status.contains("Ctrl+H"));
    reveal(cx,&folder.join("removed.dwg"),false);
    draw(win,cx);
    assert!(entity.read(cx).selection().is_empty());
    reveal(cx,&plan,true);
    draw(win,cx);
    assert_eq!(entity.read(cx).selection(), [sheet.clone()]);

    // Only the incompatible chip is removed. The other remains usable.
    entity.update(cx, |ui,cx| ui.set_label(vec![plan.clone()],Some(Label::Important),cx));
    reveal(cx,&plan,false);
    draw(win,cx);
    let ui = entity.read(cx);
    assert_eq!(ui.selection(), [plan.clone()]);
    assert_eq!(ui.label_filter(ui.active_side()), Some(Label::Important));
    assert!(ui.kinds.get(ui.active_side()).is_none());
    entity.update(cx, |ui,cx| {
        ui.set_label_filter(Some(Label::Work),cx);
        ui.set_kind_filter(Some(Kind::Drawings),cx);
    });
    reveal(cx,&plan,false);
    draw(win,cx);
    let ui = entity.read(cx);
    assert_eq!(ui.selection(), [plan]);
    assert!(ui.label_filter(ui.active_side()).is_none());
    assert_eq!(ui.kinds.get(ui.active_side()), Some(Kind::Drawings));
}

fn check_sidebar(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>, height: usize, other: &std::path::Path) {
    let db = other.with_file_name(format!("sidebar-{height}.sqlite"));
    let store = WorkspaceStore::open(&db).unwrap();
    entity.update(cx, |ui,cx| {
        ui.workspaces = Some(WorkspaceStore::open(&db).unwrap());
        ui.zone.clear(); ui.transfers = Default::default(); cx.notify();
    });
    draw(win,cx);
    // The old 96-DPI command points must still dispatch to the same
    // target with Places open or folded; no change to the Windows script.
    for (folded,old_y,center_y) in [(false,130.,124.),(true,102.,96.)] {
        if folded {
            entity.update(cx, |ui,cx| { ui.collapsed.insert("Места".into()); cx.notify(); });
            draw(win,cx);
        }
        let plus = rect("save-workspace");
        assert_eq!(plus.center().y,px(center_y));
        let point = gpui::point(px(195.),px(old_y));
        assert!(plus.contains(&point));
        press_at(win,cx,MouseButton::Left,point);
        assert!(entity.read(cx).saving_workspace);
        send_key(win,cx,"escape");
        assert!(!entity.read(cx).saving_workspace);
    }
    entity.update(cx, |ui,cx| { ui.workspace_names = vec!["Alpha".into(),"Beta".into()]; cx.notify(); });
    draw(win,cx);
    assert_eq!(rect("save-workspace").center().y,px(96.));
    RECTS.with_borrow(|r| {
        for (row,y) in r["location"][..2].iter().zip([130.,158.]) {
            assert_eq!(row.size.height,px(28.));
            assert!(row.contains(&gpui::point(px(62.),px(y))),"{row:?} y={y}");
        }
    });
    entity.update(cx, |ui,cx| { ui.workspace_names.clear(); ui.collapsed.remove("Места"); cx.notify(); });
    draw(win,cx);
    press_at(win,cx,MouseButton::Left,gpui::point(px(195.),px(102.)));
    assert_eq!(entity.read(cx).favorites.len(),1);
    let current = entity.read(cx).favorites[0].clone();
    assert_eq!(store.favorites().unwrap(),[current.clone()]);
    // Another window added a pin since this sidebar rendered. The stale
    // remove must not wipe the other pin or silently apply a new order.
    let third = other.with_file_name("third");
    let changed = [other.to_owned(),current.clone(),third.clone()];
    store.save_favorites(&changed).unwrap();
    entity.update(cx,|ui,cx|ui.toggle_favorite(&current,cx));
    assert_eq!(store.favorites().unwrap(),changed,"lost an unseen favorite");
    assert_eq!(entity.read(cx).favorites,changed);
    assert!(entity.read(cx).status.contains("Избранное изменилось"));
    // The refreshed sidebar can be edited immediately. Order alone matters.
    let reordered = [current.clone(),third.clone(),other.to_owned()];
    store.save_favorites(&reordered).unwrap();
    entity.update(cx,|ui,cx|ui.move_favorite(0,1,cx));
    assert_eq!(entity.read(cx).favorites,reordered);
    assert_eq!(store.favorites().unwrap(),entity.read(cx).favorites);
    entity.update(cx,|ui,cx|ui.toggle_favorite(other,cx));
    assert_eq!(store.favorites().unwrap(),[current,third]);
    assert!(!entity.read(cx).status.contains("Избранное изменилось"));
    let visible = entity.update(cx,|ui,cx| {
        let old = ui.show_inspector;
        ui.show_inspector=false;
        win.focus(&ui.focus_handle,cx);
        old
    });
    draw(win,cx);
    assert!(RECTS.with_borrow(|r|!r.contains_key("inspector-shell")));
    click("operation-review",win,cx);
    assert!(entity.read(cx).operation_review);
    assert!(RECTS.with_borrow(|r|r.contains_key("inspector-shell")),"operation journal is polling behind a hidden inspector");
    assert!(rect("inspector-shell").size.width>px(120.));
    let epoch=entity.read(cx).operation_review_epoch;
    send_key(win,cx,"ctrl-i");
    assert!(!entity.read(cx).operation_review && entity.read(cx).operation_review_epoch!=epoch);
    assert!(RECTS.with_borrow(|r|!r.contains_key("inspector-shell")));
    click("operation-review",win,cx);
    click("operation-review",win,cx);
    assert!(!entity.read(cx).operation_review && !entity.read(cx).show_inspector);
    assert!(RECTS.with_borrow(|r|!r.contains_key("inspector-shell")));
    send_key(win,cx,"ctrl-i");
    assert!(entity.read(cx).show_inspector && !entity.read(cx).operation_review);
    click("operation-review",win,cx);
    assert!(entity.read(cx).operation_review);
    click("operation-review",win,cx);
    assert!(entity.read(cx).show_inspector && !entity.read(cx).operation_review);
    assert!(rect("inspector-shell").size.width>px(120.));
    entity.update(cx,|ui,_|ui.show_inspector=visible);
    draw(win,cx);
    click("save-workspace",win,cx);
    assert!(entity.read(cx).saving_workspace);
    entity.update(cx, |ui,cx| {
        ui.saving_workspace = false;
        ui.places = (0..7).map(|n| Place {
            label:format!("Папка {n}"), path:other.join(format!("place-{n}")), kind:PlaceKind::Home,
        }).collect();
        cx.notify();
    });
    let journal = rect("operation-review");
    for n in [1usize,4,8] {
        for filled in [false, true] {
            entity.update(cx, |ui,cx| {
                ui.drives.clear();
                ui.drive_space.clear();
                for i in 0..n {
                    let path = PathBuf::from(format!("{}:\\", (b'C' + i as u8) as char));
                    ui.drives.push(Place { path:path.clone(), label:format!("Локальный диск {i}"), kind:PlaceKind::Drive });
                    ui.drive_space.insert(path, ((if i == 0 { 5 } else { 80 }) << 30, 100 << 30));
                }
                ui.recent = (0..8).map(|i|other.join(i.to_string())).collect();
                ui.favorites = (0..if filled {4} else {0}).map(|i|other.join(format!("fav-{i}"))).collect();
                ui.workspace_names = (0..if filled {2} else {0}).map(|i|format!("Проект {i}")).collect();
                cx.notify();
            });
            draw(win,cx);
            assert_eq!(rect("operation-review"), journal);
            let pinned = 7 + if filled {6} else {0};
            let rows = RECTS.with_borrow(|r| r["location"].clone());
            let visible = rows.iter().filter(|r| r.bottom() <= journal.top() && r.top() >= px(32.)).count();
            println!("E {height} drives={n} filled={filled} visible={visible}");
            assert!(visible >= pinned+n, "{rows:?}");
            let drives = &rows[pinned..pinned+n];
            assert!(drives.iter().all(|r| r.size.width >= px(90.) && r.size.height == px(ui_tokens::SIDEBAR_ROW_HEIGHT)));
            assert!(drives.windows(2).all(|p| p[0].bottom() <= p[1].top() || p[0].right() <= p[1].left()));
            let add = rect("save-workspace");
            entity.update(cx,|ui,cx| { ui.drive_space.clear(); ui.recent.clear(); cx.notify(); });
            draw(win,cx);
            assert_eq!(rect("save-workspace"), add);
            RECTS.with_borrow(|r| assert_eq!(&r["location"][..pinned+n], &rows[..pinned+n]));
        }
    }
    let add = rect("save-workspace");
    entity.update(cx, |ui,cx| { ui.navigate_side(ui.active_side(), other, None, cx); });
    draw(win,cx);
    assert_eq!(rect("save-workspace"), add);
    assert_eq!(rect("operation-review"), journal);
}

// Sample the actual GPUI rectangles, including the stationary endpoints.
// A clipped or missing rail cannot pass by producing the correct target index.
fn check_selection_rail(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>,root:&std::path::Path) {
    let folder=root.join("rail");
    std::fs::create_dir(&folder).unwrap();
    for n in 3..=8 {std::fs::write(folder.join(format!("REVIEW_0_3_{n}_RU.md")),"fixture").unwrap();}
    entity.update(cx,|ui,cx|{
        ui.dirs.cache.insert(folder.clone(), Arc::new(browser::scan_directory(&folder,100).unwrap()));
        ui.navigate_side(ui.active_side(),&folder,Some(folder.join("REVIEW_0_3_5_RU.md")),cx);
        ui.set_view(false,false,cx);
        win.focus(&ui.focus_handle,cx);
    });
    let initial=layout::row_height();
    for density in 0..layout::DENSITIES.len() {
        layout::set_density(density);
        check_rail_density(win,cx,entity);
    }
    layout::set_density(layout::DENSITIES.iter().position(|&h|h==initial).unwrap());

    // A list scrolling by one row must not pull the rail backwards and
    // then make it chase the new target on screen.
    let many = root.join("tree/project/stage/plans/rail-scroll");
    std::fs::create_dir_all(&many).unwrap();
    for n in 0..80 { std::fs::write(many.join(format!("{n:02}.txt")), "fixture").unwrap(); }
    entity.update(cx, |ui,cx| {
        ui.dirs.cache.insert(many.clone(), Arc::new(browser::scan_directory(&many, 100).unwrap()));
        ui.navigate_side(ui.active_side(), &many, Some(many.join("40.txt")), cx);
        ui.motion.plate_elapsed = Some(std::time::Duration::ZERO);
    });
    draw(win,cx);
    let pinned = rect("selection-rail");
    theme::set_animations(true);
    for n in 41..=44 {
        send_key(win,cx,"down");
        assert_eq!(entity.read(cx).selected, Some(many.join(format!("{n:02}.txt"))));
        assert_eq!(rect("selection-rail"), pinned, "scrolled to row {n}");
    }
    theme::set_animations(false);
    entity.update(cx,|ui,_|ui.motion.plate_elapsed=None);
}

fn check_rail_density(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>) {
    draw(win,cx);
    let original=rect("selection-rail");
    let labels=|| RECTS.with_borrow(|r|r["list-entry-name"].clone());
    let names=labels();
    assert_eq!(names.len(),6);
    let h=px(layout::row_height());
    assert_eq!(original.size,gpui::size(px(2.),h));
    theme::set_animations(true);
    for mouse in [true,false] {
        entity.update(cx,|ui,_|ui.motion.plate_elapsed=Some(std::time::Duration::ZERO));
        if mouse {press_at(win,cx,MouseButton::Left,names[3].center());}
        else {send_key(win,cx,"up");}
        let mut previous = if mouse {original.top()} else {original.top()+h};
        for ms in [0,17,33,50,67,83,100,117,133,150,167] {
            entity.update(cx,|ui,_|ui.motion.plate_elapsed=Some(std::time::Duration::from_millis(ms)));
            draw(win,cx);
            let mut parts=RECTS.with_borrow(|r|r["selection-rail"].clone());
            parts.sort_by_key(|p|p.top());
            let top=parts[0].top();
            assert!(parts.iter().all(|p|p.left()==original.left() && p.size.width==px(2.)));
            assert!(parts.windows(2).all(|pair|pair[0].bottom()==pair[1].top()));
            assert_eq!(parts.last().unwrap().bottom()-top,h);
            assert_eq!(labels(),names);
            let delta=if mouse {top-previous} else {previous-top};
            assert!(delta>=px(0.) && delta<=h*0.25,"mouse={mouse}, t={ms}, delta={delta:?}");
            previous=top;
        }
        assert_eq!(previous,if mouse {original.top()+h} else {original.top()});
    }
    // A range is actionable on the very first frame, even mid-slide.
    entity.update(cx,|ui,_|ui.motion.plate_elapsed=Some(std::time::Duration::from_millis(50)));
    for (key,count,offset) in [("shift-down",2,2_f32),("ctrl-a",6,-2_f32)] {
        theme::set_animations(true);
        send_key(win,cx,"down");
        assert_eq!(RECTS.with_borrow(|r| r["selection-rail"].len()), 2);
        send_key(win,cx,key);
        assert_eq!(entity.read(cx).selection().len(), count);
        let rails = RECTS.with_borrow(|r| r["selection-rail"].clone());
        assert_eq!(rails.len(), 1, "{key}: stale single-row transition");
        assert_eq!(rails[0].top(), original.top() + h * offset);
        assert_eq!(rails[0].size, original.size);
        theme::set_animations(false);
        for reset in ["home","down","down"] { send_key(win,cx,reset); }
        assert_eq!(rect("selection-rail"), original);
    }
    // A cursor restored without a key step must not reuse the old row index.
    let selected = entity.read(cx).selected.clone();
    theme::set_animations(true);
    send_key(win,cx,"down");
    entity.update(cx,|ui,cx| {
        let side = ui.active_side();
        ui.navigate_side(side, &ui.pane_path(side), selected, cx);
    });
    draw(win,cx);
    assert_eq!(rect("selection-rail"), original);
    theme::set_animations(false);
    entity.update(cx,|ui,_|ui.motion.plate_elapsed=None);
}

#[test]
#[ignore = "tools/ui-smoke/layout-linux.sh supplies a disposable Papka-Test profile"]
fn overlay_scroll() {
    assert!(filemanager_core::path_utils::TEST_PROFILE);
    let root = PathBuf::from(std::env::var_os("PAPKA_LAYOUT_TEST").unwrap());
    assert_eq!(filemanager_core::path_utils::app_data_dir(), root.join("profile/Papka-Test"));
    assert_eq!(std::env::var_os("USERPROFILE").unwrap(), root.join("files").as_os_str());
    assert_eq!(std::fs::read_dir(root.join("files")).unwrap().count(), 0);
    gpui_platform::headless().with_assets(assets::Assets).run(move |cx| {
        gpui_component::init(cx);
        Theme::change(ThemeMode::Dark,None,cx);
        view::apply_component_theme(cx);
        keys::bind(cx);
        let bounds = Bounds { origin:Default::default(), size:size(px(1024.),px(680.)) };
        let mut explorer = None;
        let options = WindowOptions { window_bounds:Some(WindowBounds::Windowed(bounds)), ..Default::default() };
        let handle = cx.open_window(options, |win,cx| {
            let entity = cx.new(|cx| Explorer::new(win,cx));
            entity.update(cx,|ui,_| {
                ui.tour = None;
                theme::set_animations(false);
                ui.show_inspector = false;
            });
            explorer = Some(entity.clone());
            cx.new(|cx| Root::new(entity,win,cx))
        }).unwrap();
        let entity = explorer.unwrap();
        cx.update_window(handle.into(), |_,win,cx| {
            draw(win,cx);
            check_selection_rail(win,cx,&entity,&root);
            for compact in [false, true] {
                entity.update(cx, |ui,_| ui.compact_panels = compact);
                tracks::check(win,cx,&entity);
                send_key(win,cx,"ctrl-l");
                draw(win,cx);
                let nav = rect("focused-nav");
                let frame = rect("address-frame");
                assert!(frame.top() >= nav.top()+px(1.) && frame.bottom() <= nav.bottom()-px(1.),
                    "compact={compact} address={frame:?} nav={nav:?}");
                assert!(frame.size.height >= px(24.));
                send_key(win,cx,"escape");
                draw(win,cx);
            }
            entity.update(cx, |ui,_| ui.compact_panels = false);
            check_search_keys(win,cx,&entity);
            visits::check_filter_return(win,cx,&entity,&root);
            let mixed = root.join("mixed-selection");
            let sub = mixed.join("РД");
            std::fs::create_dir_all(&sub).unwrap();
            std::fs::write(sub.join("a"), b"12345").unwrap();
            std::fs::write(mixed.join("b"), b"123").unwrap();
            entity.update(cx, |ui,cx| {
                ui.dirs.cache.insert(mixed.clone(), Arc::new(browser::scan_directory(&mixed,100).unwrap()));
                // Columns do not automatically schedule folder sizes.
                ui.set_view(true,false,cx);
                ui.navigate_side(ui.active_side(), &mixed, None, cx);
                ui.sizes.known.insert(sub.clone(), Some(filemanager_core::folder_size::measure(
                    &sub, &std::sync::atomic::AtomicBool::new(false))));
                win.focus(&ui.focus_handle,cx);
            });
            draw(win,cx);
            send_key(win,cx,"ctrl-a");
            draw(win,cx);
            entity.update(cx, |ui,cx| {
                assert_eq!(ui.marked.len(), 2);
                assert_eq!(ui.selection_volume(true,cx).as_deref(), Some("8 Б"));
            });
            assert!(rect("status-selection").size.width > px(0.));
            entity.update(cx, |ui,cx| ui.click_entry(ui.active_side(), &mixed, mixed.join("b"), Default::default(),cx));
            draw(win,cx);
            assert_eq!(entity.read(cx).folder_size_label(&sub), "5 Б");
            send_key(win,cx,"ctrl-a");
            draw(win,cx);
            entity.update(cx, |ui,cx| {
                assert_eq!(ui.selection_volume(true,cx).as_deref(), Some("8 Б"));
                ui.set_view(false,false,cx);
            });
            draw(win,cx);
            send_key(win,cx,"shift-space");
            assert_eq!(entity.read(cx).marked.len(),2);
            assert!(entity.read(cx).sizes.known[&sub].is_none());
            entity.update(cx, |ui,cx| ui.click_entry(ui.active_side(), &mixed, mixed.join("b"), Default::default(),cx));
            send_key(win,cx,"shift-space");
            assert!(entity.read(cx).status.contains("3 Б"));
            send_key(win,cx,"space");
            let back = MouseButton::Navigate(gpui::NavigationDirection::Back);
            press_at(win,cx,back,rect("focused-nav").center());
            assert_eq!(entity.read(cx).pane_path(entity.read(cx).active_side()),mixed);
            assert!(entity.read(cx).current_preview_path().is_none());
            entity.update(cx, |ui,cx| ui.click_entry(ui.active_side(), &mixed, sub.clone(), Default::default(),cx));
            send_key(win,cx,"shift-space");
            assert!(entity.read(cx).status.starts_with("Считаем размер папки"));
            let first = entity.read(cx).active_side();
            let (right, lower) = entity.update(cx, |ui,cx| {
                let r = ui.browser.split(first, Edge::Right, None).unwrap();
                let b = ui.browser.split(r, Edge::Bottom, None).unwrap();
                ui.focus_group(first,cx);
                (r,b)
            });
            draw(win,cx);
            send_key(win,cx,"f11");
            for old in ["alt-d","alt-в","alt-shift-right"] {
                send_key(win,cx,old);
                assert_eq!(entity.read(cx).active_side(),first,"{old}");
            }
            send_key(win,cx,"ctrl-l");
            assert!(entity.read(cx).address_input.focus_handle(cx).is_focused(win));
            entity.update(cx, |ui,cx| ui.address_input.update(cx, |input,cx| {
                input.set_value("alpha beta",win,cx);
            }));
            send_key(win,cx,"end");
            send_key(win,cx,"ctrl-shift-left");
            assert_eq!(&*entity.read(cx).address_input.read(cx).selected_value(),"beta");
            send_key(win,cx,"ctrl-shift-right");
            assert_eq!(entity.read(cx).active_side(),first);
            assert!(entity.read(cx).address_input.focus_handle(cx).is_focused(win));
            send_key(win,cx,"escape");
            for (key, expected) in [("ctrl-shift-right",right),("ctrl-shift-down",lower),
                ("ctrl-shift-up",right),("ctrl-shift-left",first),("tab",right),("shift-tab",first)] {
                send_key(win,cx,key);
                assert_eq!(entity.read(cx).active_side(),expected,"{key}");
                assert_eq!(entity.read(cx).expanded_pane,Some(expected),"{key}");
            }
            send_key(win,cx,"f11");
            assert!(entity.read(cx).expanded_pane.is_none());
            entity.update(cx,|ui,cx| {
                ui.set_view(false,false,cx);
                ui.navigate_side(first,&mixed,Some(mixed.join("b")),cx);
            });
            draw(win,cx);
            let rows = RECTS.with_borrow(|r| r["list-entry-name"].clone());
            let before = entity.read(cx).browser.active_tab().id();
            let count = entity.read(cx).browser.active_group().tabs.len();
            let row = rows.iter().min_by(|a,b| a.top().partial_cmp(&b.top()).unwrap()).unwrap();
            press_at(win,cx,MouseButton::Middle,row.center());
            let ui = entity.read(cx);
            assert_eq!(ui.browser.active_tab().id(),before);
            assert_eq!(ui.browser.active_group().tabs.len(),count+1);
            assert_eq!(ui.browser.active_group().tabs.last().unwrap().active().path,sub);
            assert_eq!(ui.selection(),[mixed.join("b")]);
            let wheel = |win:&mut Window,cx:&mut App,dy:f32| {
                win.dispatch_event(PlatformInput::ScrollWheel(gpui::ScrollWheelEvent {
                    position: rect("focused-tab").center(),
                    delta: gpui::ScrollDelta::Lines(gpui::point(0.,dy)),
                    ..Default::default()
                }),cx);
                draw(win,cx);
            };
            wheel(win,cx,-1.);
            assert_eq!(entity.read(cx).pane_path(first),sub);
            wheel(win,cx,1.);
            assert_eq!(entity.read(cx).pane_path(first),mixed);
            let bounds = entity.read(cx).scroll_handles[&(first,mixed.clone())].0.borrow().base_handle.bounds();
            let position = gpui::point(bounds.left()+px(40.),bounds.bottom()-px(25.));
            for click_count in [1,2] {
                win.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left, position, click_count, ..Default::default()
                }),cx);
                win.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left, position, click_count, ..Default::default()
                }),cx);
                draw(win,cx);
            }
            assert_eq!(entity.read(cx).pane_path(first),mixed.parent().unwrap());
            assert_eq!(entity.read(cx).selection(),[mixed]);
        }).unwrap();
        cx.spawn(async |cx| cx.update(|cx| cx.quit())).detach();
    });
}

#[test]
#[ignore = "tools/ui-smoke/layout-linux.sh supplies a disposable Papka-Test profile"]
fn status_and_sidebar() {
    assert!(filemanager_core::path_utils::TEST_PROFILE);
    let root = PathBuf::from(std::env::var_os("PAPKA_LAYOUT_TEST").unwrap());
    assert_eq!(filemanager_core::path_utils::app_data_dir(), root.join("profile/Papka-Test"));
    let files = root.join("files");
    assert_eq!(std::env::var_os("USERPROFILE").unwrap(), files.as_os_str());
    assert_eq!(std::fs::read_dir(&files).unwrap().count(), 0);
    for id in ["1","2","3","untagged"] {
        std::fs::write(files.join(format!("{id}-{FILTER}.dwg")), "fixture").unwrap();
    }
    std::fs::write(files.join(format!("4-{FILTER}.xlsx")), "fixture").unwrap();
    std::fs::write(files.join("5-other.dwg"), "fixture").unwrap();
    gpui_platform::headless().with_assets(assets::Assets).run(move |cx| {
        gpui_component::init(cx);
        Theme::change(ThemeMode::Dark,None,cx);
        view::apply_component_theme(cx);
        keys::bind(cx);
        visual::check_pane_chrome(cx);
        for (width, height) in [(540,680), (640,720), (804,720), (1200,720), (804,1080)] {
            for light in [false,true] {
                let bounds = Bounds { origin:Default::default(), size:size(px((width+220) as f32),px(height as f32)) };
                let mut explorer = None;
                let options = WindowOptions { window_bounds:Some(WindowBounds::Windowed(bounds)), ..Default::default() };
                let handle = cx.open_window(options, |win,cx| {
                    let entity = cx.new(|cx| Explorer::new(win,cx));
                    entity.update(cx,|ui,cx| configure(ui,win,cx,light));
                    explorer = Some(entity.clone());
                    cx.new(|cx| Root::new(entity,win,cx))
                }).unwrap();
                let entity = explorer.unwrap();
                let mut reflow = None;
                cx.update_window(handle.into(), |_,win,cx| {
                    if width == 540 {
                        check_short_filter(win,cx,&entity,light);
                        return;
                    }
                    check_status(win,cx,&entity,width,light);
                    if width == 640 && !light {
                        check_reopen_visit(win,cx,&entity,&root);
                        visits::check_entry_release(win,cx,&entity,&root);
                        visits::check_rename_source(win,cx,&entity,&root);
                        visits::check_partial_refresh(win,cx,&entity,&root);
                    }
                    if width == 640 && light { check_search_reveal(win,cx,&entity,&root); }
                    if width == 1200 && !light {
                        check_search_keys(win,cx,&entity);
                        preview::check_open(win,cx,&entity,&root);
                        preview::check_pages(win,cx,&entity,&root);
                        preview::check_key_scope(win,cx,&entity,&root);
                        versions::check_collapse(win,cx,&entity,&root);
                    }
                    if width == 1200 && light { check_background_close(win,cx,&entity,&root.join("other")); }
                    if height == 1080 && light {
                        let target = root.join("filtered-copy");
                        std::fs::create_dir(&target).unwrap();
                        check_filter_targets(win,cx,&entity,&target);
                        reflow = Some(check_tile_ranges(win,cx,&entity));
                    }
                    if width == 804 && !light { check_sidebar(win,cx,&entity,height,&root.join("other")); }
                }).unwrap();
                if width == 640 && !light { address::check_address(handle.into(),cx,&entity,&root); }
                if width == 804 && height == 720 && !light {
                    cx.update_window(handle.into(), |_,win,cx| workspaces::check_return(win,cx,&entity,&root)).unwrap();
                    cx.update_window(handle.into(), |_,win,cx| workspaces::check_delete(win,cx,&entity,&root)).unwrap();
                    cx.update_window(handle.into(), |_,win,cx| workspaces::check_active_removal(win,cx,&entity,&root)).unwrap();
                    workspaces::check_creation(handle.into(),cx,&entity,&root);
                }
                if width == 804 && height == 720 && light {
                    check_search_return(handle.into(),cx,&entity,&root);
                    cx.update_window(handle.into(), |_,win,cx| versions::check_regroup(win,cx,&entity,&root)).unwrap();
                }
                if let Some((columns,paths)) = reflow {
                    cx.update_window(handle.into(), |_,win,cx| check_tile_reflow(win,cx,&entity,columns,&paths)).unwrap();
                }
            }
        }
        cx.spawn(async |cx| cx.update(|cx| cx.quit())).detach();
    });
}
