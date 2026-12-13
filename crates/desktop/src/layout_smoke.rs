//! Linux GPUI headless: real layout, text metrics and hit testing; no compositor.
//! The wrapper creates a disposable Papka-Test profile and an empty home.
use super::*;
use filemanager_core::{kinds::Kind, labels::Label, places::PlaceKind};
use gpui::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput};

type Rect = Bounds<Pixels>;
thread_local! {
    static RECTS: std::cell::RefCell<HashMap<&'static str, Vec<Rect>>> = Default::default();
}

pub(crate) fn probe(key: &'static str) -> impl IntoElement {
    gpui::canvas(move |bounds, _, _| {
        RECTS.with_borrow_mut(|r| r.entry(key).or_default().push(bounds));
    }, |_,_,_,_| {}).absolute().inset_0()
}

fn rect(key: &str) -> Rect {
    RECTS.with_borrow(|r| *r.get(key).unwrap_or_else(|| panic!("missing {key}")).last().unwrap())
}

fn draw(window: &mut Window, cx: &mut App) {
    RECTS.with_borrow_mut(|r| r.clear());
    window.refresh();
    window.draw(cx).clear(cx);
}

fn click(key: &str, window: &mut Window, cx: &mut App) {
    let position = rect(key).center();
    window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
        button:MouseButton::Left, position, click_count:1, ..Default::default()
    }), cx);
    window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
        button:MouseButton::Left, position, click_count:1, ..Default::default()
    }), cx);
    draw(window, cx);
}

const FILTER: &str = "Пример-длинного-имени-для-проверки";

fn configure(ui: &mut Explorer, win: &mut Window, cx: &mut Context<Explorer>, light: bool) {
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

fn check_status(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>, width: usize, light: bool) {
    draw(win,cx);
    assert_eq!(rect("status-bar").size.width, px(width as f32));
    let controls = ["quick-filter-chip", "kind-filter", "kind-filter-clear", "label-filter-clear",
        "status-count", "status-selection", "transfer-status", "pause-copy", "cancel-copy",
        "bar-new-folder", "bar-manual-order"];
    let before = controls.map(rect);
    let info = rect("status-information");
    for r in &before[..6] {
        assert!(r.left() >= info.left() && r.size.width > px(0.) && r.right() <= info.right(), "{r:?} vs {info:?}");
    }
    assert!(before.windows(2).all(|pair| pair[0].right() <= pair[1].left()), "{before:?}");
    assert!(before.last().unwrap().right() <= rect("status-bar").right());
    println!("D {width} light={light} quick={:?} count={:?} selected={:?} cancel={:?}",
        before[0].size.width, before[4].size.width, before[5].size.width, before[8].origin.x);
    entity.update(cx, |ui,cx| { ui.status.clear(); ui.transfers.fraction = Some(1.); cx.notify(); });
    draw(win,cx);
    assert_eq!(before, controls.map(rect), "a notification moved a control");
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

fn check_sidebar(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>, height: usize, other: &std::path::Path) {
    entity.update(cx, |ui,cx| { ui.zone.clear(); ui.transfers = Default::default(); cx.notify(); });
    draw(win,cx);
    assert_eq!(rect("save-workspace").center().y, px(130.));
    entity.update(cx, |ui,cx| { ui.collapsed.insert("Места".into()); cx.notify(); });
    draw(win,cx);
    assert_eq!(rect("save-workspace").center().y, px(102.));
    entity.update(cx, |ui,cx| { ui.collapsed.remove("Места"); cx.notify(); });
    draw(win,cx);
    click("favorite-add",win,cx);
    assert_eq!(entity.read(cx).favorites.len(),1);
    click("operation-review",win,cx);
    assert!(entity.read(cx).operation_review);
    click("operation-review",win,cx);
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
        for (width, height) in [(640,720), (804,720), (1200,720), (804,1080)] {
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
                cx.update_window(handle.into(), |_,win,cx| {
                    check_status(win,cx,&entity,width,light);
                    if width == 804 && !light { check_sidebar(win,cx,&entity,height,&root.join("other")); }
                }).unwrap();
            }
        }
        cx.spawn(async |cx| cx.update(|cx| cx.quit())).detach();
    });
}
