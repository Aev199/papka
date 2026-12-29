//! Left sidebar navigation: places, favorites, projects, drives, network shares, recent folders, and drop zone.

use std::path::{Path, PathBuf};

use filemanager_core::browser;
use filemanager_core::format::format_size;
use filemanager_core::panes::tab_titles;
use filemanager_core::places::{containing_place, Place, PlaceKind};
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ExternalPaths, MouseButton, MouseDownEvent,
    SharedString, Stateful, Window, div, prelude::*, px, svg,
};
use gpui_component::scroll::ScrollableElement;
use gpui_component::tooltip::Tooltip;

use crate::projects::{FavoriteDrag, PlaceDrag};
use crate::theme::*;
use crate::ui_tokens as ui;
use crate::view::{
    ButtonKind, bar_button, chrome_control, focus_mark, icon, icon_button, item_overlays,
    small_icon, text_button,
};
use crate::{Explorer, FileDragInfo, FileDragPreview, MenuTarget};

const SIDEBAR_WIDTH: f32 = ui::SIDEBAR_WIDTH;

fn place_icon(kind: PlaceKind) -> &'static str {
    match kind {
        PlaceKind::Home => "fm/sidebar-home.svg",
        PlaceKind::Desktop => "fm/sidebar-monitor.svg",
        PlaceKind::Documents => "fm/sidebar-document.svg",
        PlaceKind::Downloads => "fm/sidebar-download.svg",
        PlaceKind::Pictures => "fm/sidebar-picture.svg",
        PlaceKind::Music => "fm/sidebar-music.svg",
        PlaceKind::Videos => "fm/sidebar-video.svg",
        PlaceKind::Drive => "fm/sidebar-drive.svg",
        PlaceKind::RemovableDrive => "fm/sidebar-usb.svg",
        PlaceKind::NetworkDrive => "fm/sidebar-server.svg",
    }
}

/// Shared sidebar row state. Keep dimensions and text contrast stable; active
/// rows retain their accent on hover and all actionable rows have press feedback.
fn sidebar_row_style(row: Stateful<Div>, active: bool) -> Stateful<Div> {
    #[cfg(all(test, target_os = "linux"))]
    let row = row.child(crate::layout_smoke::probe("location"));
    row.relative().rounded(px(ui::CONTROL_RADIUS)).cursor_pointer()
        .text_color(rgb(if active { TEXT } else { TEXT_MUTED }))
        .when(active, |row| row.bg(rgb(ACCENT_SOFT)).child(focus_mark()))
        .when(!active, |row| row.hover(|style| style.bg(rgb(HOVER)).text_color(rgb(TEXT))))
        .active(|style| style.bg(rgb(PRESSED)).text_color(rgb(TEXT)))
}

/// Use the same distinguishing parent as the tabs. Keep room for the
/// actual folder at the end, even when the project name is very long.
fn sidebar_destination(path: &Path, title: String) -> Div {
    let label = div().flex_1().min_w_0().truncate();
    let leaf = browser::display_name(path);
    let Some(context) = title.strip_suffix(&leaf).and_then(|s| s.strip_suffix(" · ")) else {
        return label.child(title);
    };
    let context = div().min_w_0().truncate().text_size(px(ui::SECONDARY_TEXT)).child(context.to_owned());
    #[cfg(all(test, target_os = "linux"))]
    let context = context.relative().child(crate::layout_smoke::probe("sidebar-context"));
    label.flex().items_center().gap_1().child(context)
        .child(div().flex_none().max_w(px(88.)).truncate().child(format!("· {leaf}")))
}


impl Explorer {
    /// Folder links use the same gestures as the path bar. Return keyboard
    /// focus to the file list even when a text input had it before the click.
    fn sidebar_folder(row: Stateful<Div>, path: PathBuf, cx: &mut Context<Self>) -> Stateful<Div> {
        let middle = path.clone();
        row.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            if event.modifiers().control { this.open_in_new_tab(&path, cx); }
            else { this.navigate_side(this.active_side(), &path, None, cx); }
            window.focus(&this.focus_handle, cx);
        }))
        .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.background_tab(this.active_side(), &middle, cx);
        }))
    }

    /// Free-space updates must not resize the row or introduce a second hit area.
    fn place_row(&self, id: &'static str, place: &Place, active: bool, ancestor: bool, paired: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let path = place.path.clone();
        let spring=path.clone();
        let fill = self.spring_fill(&crate::spring::SpringTarget::Folder(self.active_side(), path.clone()));
        let drive = matches!(place.kind, PlaceKind::Drive | PlaceKind::NetworkDrive | PlaceKind::RemovableDrive);
        let space = self.drive_space.get(&path).copied().filter(|&(_, total)| drive && total > 0);
        let root = path.display().to_string();
        let short = root.trim_end_matches('\\');
        let name = self.drive_names.get(&path).filter(|_| drive);
        let caption = name.map(|n| format!("{short} {n}")).unwrap_or_else(|| place.label.clone());
        let tip = match space {
            Some((free, total)) => format!("{} · свободно {} из {}", caption, format_size(free), format_size(total)),
            None if drive => caption.clone(),
            None => root.clone(),
        };
        sidebar_row_style(div().id(SharedString::from(format!("{id}-{root}")))
            .overflow_hidden().h(px(ui::panels(self.compact_panels).sidebar)).flex().items_center()
            .when_else(paired, |row| row.px_1().gap_1(), |row| row.mx_2().px_2().gap_2()), active)
            .children(item_overlays(None, fill))
            .when(active, |row| row.font_weight(gpui::FontWeight::SEMIBOLD))
            .when(ancestor, |row| row.text_color(rgb(TEXT)))
            .child(icon(place_icon(place.kind), if active || ancestor { ACCENT } else { TEXT_MUTED }))
            // In the paired layout keep the name and usage bar. Exact sizes
            // remain in the tooltip when a name takes the available width.
            .when(drive && short.ends_with(':'), |row| row.child(div().flex_none().child(short.to_owned())))
            .child(div().flex_1().min_w_0().truncate().child(if drive && short.ends_with(':') {
                name.cloned().unwrap_or_default()
            } else { place.label.clone() }))
            .when_some(space, |row, (free, total)| {
                let (used, warning) = ui::drive_usage(free, total);
                let color = if warning { DANGER } else if active { ACCENT } else { TEXT_DIM };
                row.when(!paired || name.is_none(), |row| row.child(div().flex_none().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(color))
                    .child(format_size(free))))
                    .child(div().absolute().left(px(if paired { 4. } else { 32. })).right(px(if paired { 4. } else { 8. })).bottom(px(1.)).h(px(3.)).rounded_full().bg(rgb(BORDER))
                        .child(div().h_full().rounded_full().bg(rgb(color)).w(gpui::relative(used))))
            })
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .map(|row| Self::sidebar_folder(row, path, cx))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                // Released here, files are put aside in «Файлы для переноса».
                this.drag_over(crate::DropAt::Stage, cx);
                let side = this.active_side();
                this.spring_hover(crate::spring::SpringTarget::Folder(side, spring.clone()), cx);
            }))
            .on_drop(cx.listener(|this, data: &FileDragInfo, _, cx| this.stage_paths(&data.paths, cx)))
    }

    /// A sidebar section title; a click folds the section away or back.
    fn section(&self, key: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        let folded = self.collapsed.contains(key);
        // Category headers follow the actual + / disclosure hit target, not
        // the larger destination row. Keep the rhythm as entries come and go.
        div().id(SharedString::from(format!("section-{key}"))).mx_1().px_2().h(px(ui::STATUS_BUTTON_SIZE)).flex_none().flex().items_center().gap_1()
            .rounded_sm().cursor_pointer().group("section")
            .text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(if folded { TEXT_MUTED } else { TEXT })).font_weight(gpui::FontWeight::SEMIBOLD)
            .hover(|style| style.bg(rgb(HOVER)).text_color(rgb(TEXT)))
            // Align turns with place icons and labels with place names.
            // The optional + stays in its own, stable command column.
            .child(chrome_control(key).relative().flex_none().size(px(ui::STATUS_BUTTON_SIZE)).flex().items_center().justify_center()
                .child(crate::disclosure_motion::chevron(SharedString::from(format!("section-turn-{key}")).into(), !folded,
                    svg().path("fm/chevron-right.svg").size(px(12.)).text_color(rgb(TEXT_DIM)))))
            .child(chrome_control("section-label").relative().flex_1().min_w_0().truncate().child(key))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_section(key, cx)))
    }

    pub(crate) fn sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.pane_path(self.active_side());
        let all: Vec<Place> = self.places.iter().chain(self.drives.iter()).cloned().collect();
        let active_place = containing_place(&all, &current).map(|place| place.path.clone());
        let row_height = ui::panels(self.compact_panels).sidebar;
        let mut side = div().id("sidebar").flex_1().min_h_0().flex().flex_col().pt_1().pb_3()
            .overflow_y_scrollbar().text_size(px(ui::BODY_TEXT))
            .child(self.section("Места", cx)
                .on_mouse_down(MouseButton::Right,cx.listener(|this,event: &MouseDownEvent,_,cx|this.open_menu(event.position,MenuTarget::Place(None),cx))));
        let open = |key: &str| !self.collapsed.contains(key);
        let height = row_height * self.places.len().max(1) as f32;
        let mut body = div().flex_none().flex().flex_col();
        // Places are edited like favourites: right click hides, dragging reorders.
        for (index, place) in self.places.iter().enumerate() {
            let active = filemanager_core::path_utils::same_path(&current, &place.path);
            let ancestor = !active && active_place.as_ref() == Some(&place.path);
            let drag_name = place.label.clone();
            body = body.child(self.place_row("place", place, active, ancestor, false, cx)
                .on_mouse_down(MouseButton::Right,cx.listener(move |this,event: &MouseDownEvent,_,cx|this.open_menu(event.position,MenuTarget::Place(Some(index)),cx)))
                .on_drag(PlaceDrag {index},move |_: &PlaceDrag,position,_,cx|cx.new(|_|FileDragPreview::new(drag_name.clone(),position,None)))
                .drag_over::<PlaceDrag>(|style,_,_,_|style.border_t_1().border_color(rgb(ACCENT)))
                .on_drop(cx.listener(move |this,data: &PlaceDrag,_,cx|this.move_place(data.index,index,cx))));
        }
        if self.places.is_empty() {
            body = body.child(self.sidebar_action("places-restore","fm/plus.svg","Вернуть стандартные места",
                cx.listener(|this,_,_,cx|this.show_all_places(cx))));
        }
        side = side.child(crate::disclosure_motion::reveal("sidebar-body-Места".into(), open("Места"), height, body.into_any_element()));
        side = side.child(self.section("Избранное", cx)
            .child(bar_button("favorite-add", "fm/plus.svg", "Добавить текущую папку в избранное", false)
                    .when(self.favorites.contains(&current), |button| button.invisible())
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        let path = this.pane_path(this.active_side());
                        this.toggle_favorite(&path, cx);
                    }))));
        let height = row_height * self.favorites.len() as f32;
        let mut body = div().flex_none().flex().flex_col();
        // A changing recent list must never relabel pinned destinations.
        for (index,(path,name)) in self.favorites.iter().zip(tab_titles(&self.favorites)).enumerate() {
            let tip=path.display().to_string();let drag_name=name.clone();
            let active = path == &current;
            body=body.child(sidebar_row_style(div().id(SharedString::from(format!("favorite-{}", path.display())))
                .mx_2().h(px(row_height)).px_2().flex().items_center().gap_2(), active)
                .child(icon("fm/sidebar-folder.svg", if active { ACCENT } else { FOLDER }))
                .child(sidebar_destination(path,name))
                .tooltip(move |window,cx|Tooltip::new(tip.clone()).build(window,cx))
                .map(|row| Self::sidebar_folder(row, path.clone(), cx))
                .on_mouse_down(MouseButton::Right,cx.listener(move |this,event: &MouseDownEvent,_,cx|this.open_menu(event.position,MenuTarget::Favorite(index),cx)))
                .on_drag(FavoriteDrag {index},move |_: &FavoriteDrag,position,_,cx|cx.new(|_|FileDragPreview::new(drag_name.clone(),position,None)))
                .drag_over::<FavoriteDrag>(|style,_,_,_|style.border_t_1().border_color(rgb(ACCENT)))
                .on_drop(cx.listener(move |this,data: &FavoriteDrag,_,cx|this.move_favorite(data.index,index,cx))));
        }
        side = side.child(crate::disclosure_motion::reveal("sidebar-body-Избранное".into(), open("Избранное"), height, body.into_any_element()));
        // Keep pinned destinations above the changing list of recent folders.
        side = side.child(self.section("Проекты", cx).child(
            bar_button("save-workspace", "fm/plus.svg", "Создать проект", false)
                .on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.begin_save_workspace(window, cx);
                }))));
        let height = row_height * self.workspace_names.len() as f32;
        let mut body = div().flex_none().flex().flex_col();
        for (index, name) in self.workspace_names.iter().enumerate() {
            let open_name = name.clone();
            let delete_name = name.clone();
            let owner = self.browser.project_group(name);
            let focused = owner == Some(self.active_side());
            let hint = if focused { "Текущий проект" }
                else if owner.is_some() { "Перейти к открытой панели проекта" }
                else { "Открыть проект" };
            let row = sidebar_row_style(div().id(SharedString::from(format!("workspace-{name}")))
                .group("workspace").mx_2().h(px(row_height)).px_2().flex().items_center().gap_2(),
                focused);
            #[cfg(all(test, target_os = "linux"))]
            let row = row.child(crate::layout_smoke::probe("workspace-row"))
                .when(focused, |row| row.child(crate::layout_smoke::probe("focused-project")));
            body = body.child(
                // An accent icon means open somewhere; only the active pane
                // owns the selection rail. Keep the delete target separate.
                row.child(icon("fm/sidebar-project.svg", if owner.is_some() { ACCENT } else { TEXT_MUTED }))
                    .child(div().id(hint).flex_1().min_w_0().truncate().child(name.clone())
                        .tooltip({ let name = name.clone(); move |window,cx|
                            Tooltip::new(format!("{hint} «{name}»")).build(window,cx) }))
                    .child(div().id(("workspace-delete", index)).size(px(20.)).rounded_sm().flex()
                        .items_center().justify_center().invisible().group_hover("workspace", |style| style.visible())
                        .hover(|style| style.bg(rgb(PRESSED)))
                        .child(small_icon("fm/trash.svg", TEXT_DIM))
                        .tooltip(|window, cx| Tooltip::new("Удалить проект из Papka…").build(window, cx))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.begin_delete_workspace(&delete_name, window, cx);
                        })))
                    .on_click(cx.listener(move |this, _, _, cx| this.restore_workspace(&open_name, cx)))
            );
        }
        side = side.child(crate::disclosure_motion::reveal("sidebar-body-Проекты".into(), open("Проекты"), height, body.into_any_element()));
        side = side.child(self.section("Диски", cx));
        let columns = ui::drive_columns(self.drives.len());
        let height = self.drives.len().div_ceil(columns) as f32 * row_height;
        let mut body = div().flex_none().flex().when_else(columns == 2,
            |list| list.flex_wrap().px_1(), |list| list.flex_col());
        for place in &self.drives {
            let active = filemanager_core::path_utils::same_path(&current, &place.path);
            let ancestor = !active && active_place.as_ref() == Some(&place.path);
            let row = self.place_row("drive", place, active, ancestor, columns == 2, cx);
            body = if columns == 2 {
                body.child(div().w(gpui::relative(0.5)).px_1().child(row))
            } else { body.child(row) };
        }
        side = side.child(crate::disclosure_motion::reveal("sidebar-body-Диски".into(), open("Диски"), height, body.into_any_element()));
        #[cfg(windows)]
        {
            side = side.child(self.section("Сеть",cx));
            let mut body=div().flex_none().flex().flex_col()
                .child(self.sidebar_action("network-connect","fm/sidebar-server.svg","Подключиться по адресу…",
                    cx.listener(|this,_,window,cx|this.connect_network_address(window,cx))))
                .child(self.sidebar_action("network-scan","fm/refresh.svg",
                    if self.network.scanning.is_some() {"Остановить поиск"} else {"Найти ресурсы"},
                    cx.listener(|this,_,_,cx|this.discover_network(cx))));
            let mut height=2.*row_height;
            if self.network.scanned && (self.network.shares.is_empty() || self.network.limited || !self.network.errors.is_empty()) {
                height+=36.;
                body=body.child(div().mx_2().px_2().h(px(36.)).text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_DIM))
                    .child(if self.network.shares.is_empty() {"Ресурсы не найдены. Введите адрес вручную."} else {"Список может быть неполным."}));
            }
            for share in &self.network.shares {
                height+=row_height;
                let target=share.path.clone();
                let tip=share.label.clone();
                let active=filemanager_core::path_utils::same_path(&current,&target) || filemanager_core::path_utils::is_inside(&current,&target);
                body=body.child(sidebar_row_style(div().id(SharedString::from(format!("network-{}",share.label)))
                    .mx_2().h(px(row_height)).px_2().flex().items_center().gap_2(),active)
                    .child(icon("fm/sidebar-server.svg",if active {ACCENT}else{TEXT_MUTED}))
                    .child(div().flex_1().min_w_0().truncate().child(share.label.clone()))
                    .tooltip(move |window,cx|Tooltip::new(tip.clone()).build(window,cx))
                    .on_click(cx.listener(move |this,_,_,cx| { this.open_network_location(target.clone(),cx); })));
            }
            side=side.child(crate::disclosure_motion::reveal("sidebar-body-Сеть".into(),open("Сеть"),height,body.into_any_element()));
        }
        side = side.child(div().mt_1().flex_none().child(self.drop_zone(cx)));
        let recent = self.recent_rows();
        if !recent.is_empty() {
            side = side.child(self.section("Недавние", cx));
            let height = row_height * recent.len() as f32;
            let mut body = div().flex_none().flex().flex_col();
            let titles = tab_titles(&recent);
            for (path,title) in recent.into_iter().zip(titles) {
                let tip = path.display().to_string(); let menu_path = path.clone();
                let active = path == current;
                body = body.child(sidebar_row_style(div().id(SharedString::from(format!("recent-{}", path.display())))
                    .mx_2().h(px(row_height)).px_2().flex().items_center().gap_2(), active)
                    .child(icon("fm/sidebar-history.svg", if active { ACCENT } else { TEXT_MUTED }))
                    .child(sidebar_destination(&path,title))
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .map(|row| Self::sidebar_folder(row, path, cx))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, event: &MouseDownEvent, _, cx|
                        this.open_menu(event.position, MenuTarget::Recent(menu_path.clone()), cx))));
            }
            side = side.child(crate::disclosure_motion::reveal("sidebar-body-Недавние".into(), open("Недавние"), height, body.into_any_element()));
        }
        // Full window height like Atlas; its header also drags the window.
        div().w(px(SIDEBAR_WIDTH)).flex_none().h_full().flex().flex_col().bg(self.window_material.sidebar_bg())
            .border_r_1().border_color(rgb(BORDER))
            .child(div().h(px(32.)).flex_none().pl_3().pr_2().flex().items_center().gap_2()
                .when(cfg!(target_os="macos"),|bar|bar.pl(px(80.)))
                .child(div().flex_1().min_w_0().h_full().flex().items_center().truncate().text_size(px(ui::BODY_TEXT)).text_color(rgb(TEXT)).font_weight(gpui::FontWeight::SEMIBOLD)
                    .window_control_area(gpui::WindowControlArea::Drag)
                    .on_mouse_down(MouseButton::Left,|_,window,_| {if cfg!(any(target_os="linux",target_os="macos")) {window.start_window_move();}})
                    .child("Papka"))
                .child(icon_button("toggle-sidebar", "fm/panel-left.svg", "Скрыть боковую панель (Ctrl+B)", false, true)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_sidebar = false;
                        cx.notify();
                    }))))
            .child(side)
            .child(self.sidebar_action("operation-review", "fm/sidebar-history.svg", "Журнал операций",
                cx.listener(|this, _, _, cx| this.toggle_operation_review(cx))))
            .into_any_element()
    }

    fn sidebar_action(
        &self,
        id: &'static str,
        icon_path: &'static str,
        label: &'static str,
        click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        sidebar_row_style(chrome_control(id).mx_2().h(px(ui::panels(self.compact_panels).sidebar)).flex_none().px_2().flex().items_center().gap_2(), false)
            .child(icon(icon_path, TEXT_MUTED))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
            .on_click(click)
    }

    fn drop_zone(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.zone.items();
        let mut zone = div().id("drop-zone").mx_2().p_2().rounded(px(ui::CONTROL_RADIUS)).flex().flex_col().gap_1()
            .when(!items.is_empty(), |zone| zone.border_1().border_color(rgb(BORDER)).bg(rgb(SURFACE)))
            .drag_over::<FileDragInfo>(|style, _, _, _| style.border_color(rgb(ACCENT)).bg(rgb(ACCENT_SOFT)))
            .on_drop(cx.listener(|this, data: &FileDragInfo, _, cx| this.stage_paths(&data.paths, cx)))
            .drag_over::<ExternalPaths>(|style, _, _, _| style.border_color(rgb(ACCENT)).bg(rgb(ACCENT_SOFT)))
            .on_drop(cx.listener(|this, data: &ExternalPaths, _, cx| this.stage_paths(data.paths(), cx)))
            .on_mouse_move(cx.listener(|this, _, _, cx| this.drag_over(crate::DropAt::Stage, cx)));
        if items.is_empty() {
            zone = zone.child(
                div().flex().items_center().gap_2().text_color(rgb(TEXT_MUTED))
                    .text_size(px(ui::SECONDARY_TEXT))
                    .child(icon("fm/sidebar-inbox.svg", TEXT_MUTED))
                    .child(div().flex_1().min_w_0().truncate().child("Файлы для переноса"))
            );
            return zone.tooltip(|window, cx| Tooltip::new("Перетащите сюда файлы, затем откройте папку назначения. Файлы не изменятся до команды копирования или переноса.").build(window, cx));
        }
        // Staged items are dragged out like files: the header carries all,
        // a row carries one, into any folder, pane or program.
        let preview = |target: crate::DragTargetCell| move |info: &FileDragInfo, position, _: &mut Window, cx: &mut App| {
            cx.new(|_| FileDragPreview::files(info, position, &target))
        };
        zone = zone.child(div().id("zone-all").flex().items_center().gap_1().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED))
            .cursor_grab().rounded_sm().hover(|style| style.bg(rgb(HOVER)))
            .child(div().flex_1().child(format!("Для переноса: {}", items.len())))
            .child(div().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_DIM)).child("тяните"))
            .tooltip(|window, cx| Tooltip::new("Перетащите в папку или панель: тот же диск — перенос, другой — копия; Ctrl — копия, Shift — перенос").build(window, cx))
            .on_drag(FileDragInfo { paths: items.to_vec().into(), source: None }, preview(self.drag_target.clone())));
        for (index, path) in items.iter().take(5).enumerate() {
            zone = zone.child(
                div().id(("zone-item", index)).flex().items_center().gap_2().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT))
                    .cursor_grab().rounded_sm().hover(|style| style.bg(rgb(HOVER)))
                    .child(small_icon(if self.zone.is_folder(path) { "fm/folder-fill.svg" } else { "fm/file.svg" },
                        if self.zone.is_folder(path) { FOLDER } else { TEXT_MUTED }))
                    .child(div().flex_1().min_w_0().truncate().child(browser::display_name(path)))
                    .on_drag(FileDragInfo { paths: vec![path.clone()].into(), source: None }, preview(self.drag_target.clone()))
            );
        }
        if items.len() > 5 {
            zone = zone.child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM))
                .child(format!("и ещё {}", items.len() - 5)));
        }
        zone.child(
            div().pt_1().flex().flex_col().gap_1()
                .child(text_button("zone-copy", "Копировать сюда", ButtonKind::Primary).w_full().text_size(px(ui::SECONDARY_TEXT))
                    .on_click(cx.listener(|this, _, _, cx| this.paste(cx))))
                .child(text_button("zone-move", "Переместить сюда", ButtonKind::Ghost).w_full().text_size(px(ui::SECONDARY_TEXT))
                    .on_click(cx.listener(|this, _, _, cx| this.move_staged(cx))))
        ).child(
            div().id("zone-clear").text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM)).cursor_pointer()
                .hover(|style| style.text_color(rgb(TEXT)))
                .child("Очистить")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.clear_staging();
                    this.status = "Отложенные файлы убраны; сами файлы не изменены".into();
                    cx.notify();
                }))
        )
    }

}
