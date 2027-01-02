//! Context menus, cascading submenus, keyboard filtering, and menu item builders.

use std::path::PathBuf;
use std::time::Duration;

use filemanager_core::browser;
use filemanager_core::interface::CommandId;
use filemanager_core::labels::Label;
use filemanager_core::panes::Edge;
use gpui::{
    AnyElement, Context, Div, ElementId, MouseButton, SharedString, Stateful,
    Window, anchored, deferred, div, prelude::*, px,
};
use gpui_component::ElementExt;
use gpui_component::tooltip::Tooltip;

use crate::cascade_menu::{self, Kind as CascadeKind};
use crate::menu_keyboard::MenuRow;
use crate::tabs_view::tab_identity;
use crate::theme::*;
use crate::ui_tokens as ui;
use crate::view::{mark_menu_target, small_icon};
use crate::{ContextMenu, Explorer, MenuTarget, TabDrag};

impl Explorer {
    pub(crate) fn open_menu(&mut self, position: gpui::Point<gpui::Pixels>, target: MenuTarget, cx: &mut Context<Self>) {
        self.menu_serial = self.menu_serial.wrapping_add(1);
        let shell = match &target {
            MenuTarget::Entry(path) => self.shell_actions_for(path),
            _ => crate::shell_actions::ShellActions::None,
        };
        let load = matches!(shell, crate::shell_actions::ShellActions::Loading(_));
        let folder_menu = matches!(&target, MenuTarget::Folder(folder) if !filemanager_core::archive::is_inside(folder));
        let mut keyboard = crate::menu_keyboard::Keyboard::default();
        if let MenuTarget::TabList(side) = &target && let Some(group) = self.browser.group(*side) {
            keyboard.focused = Some(format!("all-tab-{}",group.tabs[group.active_tab].id()));
            keyboard.scroll.scroll_to_item(group.active_tab);
        }
        // Never ask a mapped drive for its type on every paint. This is a
        // hint only; the confirmation checks each selected path independently.
        if let MenuTarget::Entry(path) = &target {
            let path = path.clone();
            let serial = self.menu_serial;
            let task = cx.background_spawn(async move { filemanager_core::path_utils::has_recycle_bin(&path) });
            cx.spawn(async move |weak, cx| {
                let hint = task.await;
                let _ = weak.update(cx, |this, cx| {
                    if let Some(menu) = this.context_menu.as_mut().filter(|m| m.serial == serial) {
                        menu.recycle_hint = Some(hint);
                        cx.notify();
                    }
                });
            }).detach();
        }
        self.context_menu = Some(ContextMenu { recycle_hint: None, position, target, serial: self.menu_serial, shell, cascade: Default::default(), keyboard });
        if folder_menu { self.load_shell_new(cx); }
        if load { self.load_shell_actions(self.menu_serial, cx); }
        cx.notify();
    }

    pub(crate) fn copy_menu_paths(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(MenuTarget::Entry(path)) = self.context_menu.as_ref().map(|menu| &menu.target) else { return };
        let paths = if self.is_selected(path) { self.selection() } else { vec![path.clone()] };
        self.copy_paths(&paths, crate::CopyAs::Path, cx);
    }

    fn menu_item(
        id: impl Into<ElementId>,
        icon_path: &'static str,
        label: impl Into<SharedString>,
        shortcut: &'static str,
        danger: bool,
        enabled: bool,
    ) -> Stateful<Div> {
        Self::menu_row(id,icon_path,label,danger,enabled)
            .when(!shortcut.is_empty(), |row| row.child(crate::view::kbd_chip(shortcut)))
    }

    fn menu_row(
        id: impl Into<ElementId>,
        icon_path: &'static str,
        label: impl Into<SharedString>,
        danger: bool,
        enabled: bool,
    ) -> Stateful<Div> {
        let color = if !enabled { TEXT_DIM } else if danger { DANGER } else { TEXT };
        let label: SharedString = label.into();
        let tip = label.clone();
        // Long labels end in "…" with the full text in a tooltip; the
        // shortcut keeps its place inside the menu.
        div().id(id).h(px(ui::MENU_ROW_HEIGHT)).flex_none().px_2().flex().items_center().gap_2().rounded(px(ui::CONTROL_RADIUS))
            .text_size(px(ui::BODY_TEXT)).text_color(rgb(color))
            .when(enabled, |this| this.cursor_pointer().hover(|style| style.bg(rgb(if danger { DANGER_SOFT } else { HOVER }))))
            .when(tip.chars().nth(22).is_some(), |this| this.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)))
            .child(small_icon(icon_path, if !enabled { ICON_DISABLED } else if danger { DANGER } else { TEXT_MUTED }))
            .child(div().flex_1().min_w_0().truncate().child(label))
    }

    fn menu_arrow(enabled:bool) -> Div {
        let arrow = div().flex_none().relative()
            .child(small_icon("fm/chevron-right.svg", if enabled { TEXT_MUTED } else { TEXT_DIM }));
        #[cfg(all(test, target_os = "linux"))]
        let arrow = arrow.child(crate::layout_smoke::probe("menu-cascade-arrow"));
        arrow
    }

    fn load_shell_new(&mut self, cx: &mut Context<Self>) {
        if self.shell_new_loading || self.shell_new_types.is_some() { return; }
        self.shell_new_loading = true;
        let task = cx.background_spawn(async { filemanager_core::shell_new::discover() });
        cx.spawn(async move |weak, cx| {
            let types = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.shell_new_loading = false;
                this.shell_new_types = Some(std::sync::Arc::new(types));
                cx.notify();
            });
        }).detach();
    }

    pub(crate) fn cascade_trigger(menu: &ContextMenu, kind: CascadeKind, id: impl Into<ElementId>, glyph: &'static str,
        label: impl Into<SharedString>, enabled: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let serial = menu.serial;
        let anchors = menu.cascade.anchors.clone();
        let active = menu.cascade.open.as_ref().is_some_and(|open| open.kind == kind)
            || menu.cascade.focused == Some(kind);
        Self::menu_row(id, glyph, label, false, enabled).child(Self::menu_arrow(enabled))
            .when(active, |row| row.bg(rgb(HOVER)))
            .on_prepaint(move |bounds, _, _| {
                anchors.borrow_mut().insert(kind, cascade_menu::Rect {
                    x: f32::from(bounds.origin.x), y: f32::from(bounds.origin.y),
                    w: f32::from(bounds.size.width), h: f32::from(bounds.size.height),
                });
            })
            .when(enabled, |row| row
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    let Some(menu) = this.context_menu.as_mut().filter(|menu| menu.serial == serial) else { return };
                    if !*hovered { menu.cascade.leave(kind); return; }
                    if menu.cascade.open.as_ref().is_some_and(|open| open.kind == kind) { return; }
                    let ticket = menu.cascade.schedule(kind);
                    cx.spawn(async move |weak, cx| {
                        cx.background_executor().timer(Duration::from_millis(150)).await;
                        let _ = weak.update(cx, |this, cx| {
                            let Some(menu) = this.context_menu.as_mut().filter(|menu| menu.serial == serial) else { return };
                            if menu.cascade.ticket == ticket && menu.cascade.pending == Some(kind) {
                                this.show_cascade(serial, kind, cx);
                            }
                        });
                    }).detach();
                }))
                .menu_action(menu, format!("cascade-{kind:?}"), true, Some(kind), cx, move |this, _, _, cx| {
                    this.show_cascade(serial, kind, cx);
                }))
    }

    fn show_cascade(&mut self, serial: u64, kind: CascadeKind, cx: &mut Context<Self>) {
        let Some(menu) = self.context_menu.as_ref().filter(|menu| menu.serial == serial) else { return };
        let matched = if menu.keyboard.filter_active() {
            menu.keyboard.matched_child(&self.cascade_items(menu, kind))
        } else { None };
        let Some(menu) = self.context_menu.as_mut() else { return };
        let already_open = menu.cascade.nested.as_ref().or(menu.cascade.open.as_ref())
            .is_some_and(|open|open.kind==kind);
        menu.cascade.show(kind);
        if !already_open {
            let scroll = menu.keyboard.child_scroll(kind);
            scroll.set_offset(Default::default());
            if let Some(index) = matched {
                let cascade = &mut menu.cascade;
                if let Some(open) = cascade.nested.as_mut().or(cascade.open.as_mut()).filter(|open|open.kind == kind) {
                    open.selected = index;
                    scroll.scroll_to_item(index);
                }
            }
        }
        if !matches!(kind, CascadeKind::ShellChild(..)) {
            menu.keyboard.focused = Some(format!("cascade-{kind:?}"));
        }
        match kind {
            CascadeKind::Shell(top) => self.expand_shell_cascade(serial, (top, None), cx),
            CascadeKind::ShellChild(top, child) => self.expand_shell_cascade(serial, (top, Some(child)), cx),
            _ => {}
        }
        cx.notify();
    }

    fn shell_cascade_rows<'a>(menu: &'a ContextMenu, kind: CascadeKind) -> Option<&'a [filemanager_core::shell_items::Item]> {
        let crate::shell_actions::ShellActions::Ready { items, .. } = &menu.shell else { return None };
        match kind {
            CascadeKind::Shell(top) => Some(&items.get(top)?.children),
            CascadeKind::ShellChild(top, child) => Some(&items.get(top)?.children.get(child)?.children),
            _ => None,
        }
    }

    /// Each submenu has a single ordered action list, used by mouse and
    /// keyboard alike. The entry target is the original right-clicked path.
    fn cascade_items(&self, menu: &ContextMenu, kind: CascadeKind) -> Vec<(&'static str, String, bool)> {
        if let Some(items) = Self::shell_cascade_rows(menu, kind) {
            if items.is_empty() { return vec![("fm/loader.svg", "Читается…".into(), false)]; }
            return items.iter().map(|item| {
                let folds = !item.children.is_empty() || item.submenu.is_some();
                let can_fold = matches!(kind, CascadeKind::Shell(_)) && folds;
                let glyph = if item.checked { "fm/check.svg" } else { "fm/command.svg" };
                let label = if item.separator { String::new() } else if folds && !can_fold {
                    format!("{} (в меню Проводника)", item.label)
                } else { item.label.clone() };
                (glyph, label, !item.separator && item.enabled && (can_fold || (!folds && item.command.is_some())))
            }).collect();
        }
        match (&menu.target, kind) {
            (MenuTarget::Folder(folder), CascadeKind::Create) => {
                let enabled = !filemanager_core::archive::is_inside(folder);
                let mut rows = vec![("fm/folder-plus.svg", "Новая папка".into(), enabled),
                    ("fm/file-plus.svg", "Текстовый документ".into(), enabled)];
                if let Some(types) = &self.shell_new_types {
                    rows.extend(types.iter().map(|ty| ("fm/file-plus.svg", format!("{} ({})", ty.label, ty.extension), enabled)));
                } else if self.shell_new_loading { rows.push(("fm/loader.svg", "Читаем типы Windows…".into(), false)); }
                rows
            }
            (MenuTarget::Folder(_), CascadeKind::Staged) => vec![
                ("fm/copy.svg", "Копировать сюда".into(), !self.zone.items().is_empty()),
                ("fm/move.svg", "Переместить сюда".into(), !self.zone.items().is_empty())],
            (MenuTarget::Entry(path), CascadeKind::CopyAs) => vec![
                ("fm/server.svg", "Сетевой путь".into(), filemanager_core::path_utils::is_network_path(path)),
                ("fm/file-text.svg", "Имя файла или папки".into(), true)],
            (MenuTarget::Entry(_), CascadeKind::Labels) => {
                let mut rows: Vec<_> = Label::ALL.into_iter().map(|label| ("fm/tag.svg", label.name().to_string(), true)).collect();
                rows.push(("fm/x.svg", "Снять метку".into(), true));
                rows
            }
            _ => Vec::new(),
        }
    }

    fn execute_cascade(&mut self, serial: u64, kind: CascadeKind, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.context_menu.as_ref().filter(|menu| menu.serial == serial
            && (menu.cascade.open.as_ref().is_some_and(|open| open.kind == kind)
                || menu.cascade.nested.as_ref().is_some_and(|open| open.kind == kind))) else { return };
        if !self.cascade_items(menu, kind).get(index).is_some_and(|row| row.2) { return; }
        if let Some(items) = Self::shell_cascade_rows(menu, kind) {
            let Some(item) = items.get(index) else { return };
            if let CascadeKind::Shell(top) = kind {
                if !item.children.is_empty() || item.submenu.is_some() {
                    self.show_cascade(serial, CascadeKind::ShellChild(top, index), cx);
                    return;
                }
            }
            let Some(command) = item.command else { return };
            let label = item.label.clone();
            if let crate::shell_actions::ShellActions::Ready { token, paths, .. } = &menu.shell {
                let (token, paths) = (token.clone(), paths.clone());
                self.run_shell_action(token, command, label, paths, cx);
            }
            return;
        }
        let target = menu.target.clone();
        self.context_menu = None;
        match (target, kind) {
            (MenuTarget::Folder(folder), CascadeKind::Create) => {
                self.enter_folder(&folder, cx);
                if self.pane_path(self.active_side()) != folder { return; }
                match index {
                    0 => self.begin_new_folder(window, cx),
                    1 => self.begin_new_file(window, cx),
                    index => if let Some(template) = self.shell_new_types.as_ref().and_then(|types| types.get(index-2)).cloned() {
                        self.begin_new_document(template, window, cx);
                    },
                }
            }
            (MenuTarget::Folder(folder), CascadeKind::Staged) => {
                self.enter_folder(&folder, cx);
                if self.pane_path(self.active_side()) != folder { return; }
                if index == 0 { self.paste(cx); } else { self.move_staged(cx); }
            }
            (MenuTarget::Entry(path), kind) => {
                let paths = if self.is_selected(&path) { self.selection() } else { vec![path] };
                match kind {
                    CascadeKind::CopyAs => {
                        let mode = [crate::CopyAs::Network, crate::CopyAs::Name][index];
                        self.copy_paths(&paths, mode, cx);
                    }
                    CascadeKind::Labels => self.set_label(paths, Label::ALL.get(index).copied(), cx),
                    _ => {}
                }
            }
            _ => {}
        }
        cx.notify();
    }

    pub(crate) fn cascade_key(&mut self, key: &str, key_char: Option<&str>, control: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(menu) = self.context_menu.as_ref() else { return false };
        if control && !matches!(&menu.target,MenuTarget::Ancestors(..)|MenuTarget::Children(..)) {
            return false;
        }
        let serial = menu.serial;
        // A key burst may arrive before GPUI paints the changed filter.
        // Register actions from the same list builder used for painting.
        if menu.keyboard.needs_rows() && matches!(key, "enter" | "right" | "home" | "end" | "up" | "down") {
            drop(self.context_menu_list(menu, window, cx));
        }
        if let Some(open) = menu.cascade.nested.as_ref().or(menu.cascade.open.as_ref()) {
            let kind = open.kind;
            let rows = self.cascade_items(menu, kind);
            let selected = cascade_menu::focus_index(&rows,open.selected,|row|row.2).unwrap_or(0);
            match key {
                "escape" | "left" => {
                    if let Some(menu) = self.context_menu.as_mut() {
                        if menu.cascade.nested.is_some() { menu.cascade.close_nested(); } else { menu.cascade.close(); }
                    }
                    cx.notify(); true
                }
                "up" | "down" | "home" | "end" => {
                    let count = rows.len();
                    if count > 0 {
                        let next = (1..=count).map(|step| match key {
                            "home" => step - 1,
                            "end" => count - step,
                            "down" => (selected + step) % count,
                            _ => (selected + count - (step % count)) % count,
                        })
                            .find(|&index| rows[index].2).unwrap_or(selected);
                        if let Some(menu) = self.context_menu.as_mut() {
                            let open = if menu.cascade.nested.is_some() { menu.cascade.nested.as_mut() } else { menu.cascade.open.as_mut() };
                            if let Some(open) = open { open.selected = next; }
                            menu.keyboard.child_scroll(kind).scroll_to_item(next);
                        }
                        cx.notify();
                    }
                    true
                }
                "enter" => { self.execute_cascade(serial, kind, selected, window, cx); true }
                "right" => {
                    if let CascadeKind::Shell(top) = kind {
                        if Self::shell_cascade_rows(menu, kind).and_then(|rows| rows.get(selected))
                            .is_some_and(|item| item.enabled && (!item.children.is_empty() || item.submenu.is_some())) {
                            self.show_cascade(serial, CascadeKind::ShellChild(top, selected), cx);
                        }
                    }
                    true
                },
                _ => false,
            }
        } else {
            match key {
                "escape" => {
                    if let Some(menu) = self.context_menu.as_mut() && menu.keyboard.clear_filter() {
                        menu.cascade.close();
                        menu.cascade.focused = None;
                        cx.notify();
                        return true;
                    }
                    self.context_menu = None;
                    cx.notify();
                    true
                }
                "backspace" => {
                    if let Some(menu) = self.context_menu.as_mut() && menu.keyboard.pop_filter() {
                        menu.cascade.close();
                        menu.cascade.focused = None;
                        cx.notify();
                    }
                    true
                }
                "up" | "down" | "home" | "end" => {
                    let row = match key {
                        "home" | "end" => menu.keyboard.edge(key == "end"),
                        _ => menu.keyboard.choose(if key == "up" { -1 } else { 1 }),
                    };
                    if let Some(row) = row {
                        if let Some(menu) = self.context_menu.as_mut() {
                            menu.cascade.close();
                            menu.cascade.focused = row.kind;
                            menu.keyboard.focused = Some(row.key.clone());
                            menu.keyboard.reveal(&row);
                        }
                        cx.notify();
                    }
                    true
                }
                "enter" | "right" => {
                    let row = menu.keyboard.selected();
                    if let Some(row) = row.filter(|row| key == "enter" || row.kind.is_some()) {
                        row.invoke(self, control, window, cx);
                    }
                    true
                }
                "left" => true,
                _ => {
                    if !control
                        && let Some(text) = key_char.filter(|t| {
                            !t.is_empty() && t.chars().all(|c| !c.is_control())
                                && (menu.keyboard.filter_active() || !t.trim().is_empty())
                        })
                    {
                        if let Some(menu) = self.context_menu.as_mut() {
                            menu.cascade.close();
                            menu.cascade.focused = None;
                            if menu.keyboard.push_filter(text) { cx.notify(); }
                        }
                        return true;
                    }
                    false
                }
            }
        }
    }

    fn cascade_panel(&self, menu: &ContextMenu, open: &cascade_menu::Open, phase: crate::popup_motion::Phase,
        window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let kind = open.kind;
        let serial = menu.serial;
        let rows = self.cascade_items(menu, kind);
        if rows.is_empty() { return None; }
        let row = *menu.cascade.anchors.borrow().get(&kind)?;
        let viewport = (f32::from(window.viewport_size().width), f32::from(window.viewport_size().height));
        let width = 245f32.min((viewport.0 - 16.).max(1.));
        let shell = Self::shell_cascade_rows(menu,kind);
        let separator = |i:usize| shell.and_then(|items|items.get(i)).is_some_and(|item|item.separator);
        let content_height: f32 = (0..rows.len()).map(|i|if separator(i) {9.} else {ui::MENU_ROW_HEIGHT}).sum();
        let height = (content_height + 10.).min((viewport.1 - 16.).max(1.));
        let (x, y) = cascade_menu::placement(row, width, height, viewport);
        let alpha = if crate::theme::animations() { (open.opened.elapsed().as_secs_f32() / 0.12).clamp(0., 1.) } else { 1. };
        if alpha < 1. && !phase.closing { self.motion.late_frame.set(true); }
        let level = if matches!(kind, CascadeKind::ShellChild(..)) { 2 } else { 1 };
        let scroll = menu.keyboard.child_scroll(kind);
        let receives_enter = menu.cascade.nested.as_ref().or(menu.cascade.open.as_ref())
            .is_some_and(|current| current.kind == kind);
        let mut panel = div().id(("cascade-menu", serial as usize * 3 + level)).occlude().w(px(width)).max_h(px(height))
            .overflow_y_scroll().track_scroll(&scroll).p_1().flex().flex_col().rounded(px(ui::OVERLAY_RADIUS))
            .border_1().border_color(rgb(BORDER_STRONG));
        let focus=cascade_menu::focus_index(&rows,open.selected,|row|row.2);
        for (index, (glyph, label, enabled)) in rows.into_iter().enumerate() {
            if separator(index) {
                // Keep a child slot for scroll_to_item and shell command indices.
                panel=panel.child(Self::separator());
                continue;
            }
            let chosen = focus == Some(index);
            let tip = label.clone();
            let mut item = div().id(("cascade-row", index)).h(px(ui::MENU_ROW_HEIGHT)).flex_none().px_2()
                .flex().items_center().gap_2().rounded(px(ui::CONTROL_RADIUS))
                .text_size(px(ui::BODY_TEXT)).text_color(rgb(if enabled { TEXT } else { TEXT_DIM }))
                .when(chosen && enabled, |row| row.bg(rgb(HOVER)))
                .when(chosen && enabled && receives_enter, mark_menu_target)
                .when(enabled, |row| row.cursor_pointer().hover(|row| row.bg(rgb(HOVER))))
                .when(tip.chars().nth(22).is_some(), |row|row.tooltip(move |window,cx|Tooltip::new(tip.clone()).build(window,cx)))
                .child(small_icon(glyph, if enabled { TEXT_MUTED } else { ICON_DISABLED }))
                .child(div().flex_1().min_w_0().truncate().child(label));
            if kind == CascadeKind::Labels {
                if let Some(label) = Label::ALL.get(index) {
                    item = item.child(div().size(px(12.)).rounded_full().bg(gpui::rgb(crate::labels::color(*label))));
                }
            }
            let branch = if let CascadeKind::Shell(top) = kind {
                Self::shell_cascade_rows(menu, kind).and_then(|rows| rows.get(index))
                    .filter(|item| !item.children.is_empty() || item.submenu.is_some())
                    .map(|_| CascadeKind::ShellChild(top, index))
            } else { None };
            if branch.is_some() { item = item.child(Self::menu_arrow(enabled)); }
            let child_kind = branch.filter(|_| enabled);
            if let Some(child) = child_kind {
                let anchors = menu.cascade.anchors.clone();
                item = item.on_prepaint(move |bounds, _, _| {
                    anchors.borrow_mut().insert(child, cascade_menu::Rect {
                        x: f32::from(bounds.origin.x), y: f32::from(bounds.origin.y),
                        w: f32::from(bounds.size.width), h: f32::from(bounds.size.height),
                    });
                });
            }
            if enabled {
                item = item.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    let Some(menu) = this.context_menu.as_mut().filter(|menu| menu.serial == serial) else { return };
                    if !*hovered {
                        if let Some(child) = child_kind { menu.cascade.leave(child); }
                        return;
                    }
                    let open = if matches!(kind, CascadeKind::ShellChild(..)) { menu.cascade.nested.as_mut() } else { menu.cascade.open.as_mut() };
                    if let Some(open) = open.filter(|open| open.kind == kind) { open.selected = index; }
                    if let Some(child) = child_kind {
                        if menu.cascade.nested.as_ref().is_none_or(|open| open.kind != child) {
                            let ticket = menu.cascade.schedule(child);
                            cx.spawn(async move |weak, cx| {
                                cx.background_executor().timer(Duration::from_millis(150)).await;
                                let _ = weak.update(cx, |this, cx| {
                                    if this.context_menu.as_ref().is_some_and(|menu| menu.serial == serial
                                        && menu.cascade.ticket == ticket && menu.cascade.pending == Some(child)) {
                                        this.show_cascade(serial, child, cx);
                                    }
                                });
                            }).detach();
                        }
                    } else if matches!(kind, CascadeKind::Shell(_)) {
                        menu.cascade.close_nested();
                    }
                    cx.notify();
                })).on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.execute_cascade(serial, kind, index, window, cx);
                }));
            }
            panel = panel.child(item);
        }
        let panel = self.window_material.menu_surface(panel, px(width)).shadow(overlay_shadow(false))
            .opacity(alpha * phase.alpha)
            .when(phase.closing, |panel| panel.child(crate::popup_motion::shield()));
        Some(deferred(anchored().position(gpui::point(px(x), px(y))).snap_to_window_with_margin(px(8.)).child(panel))
            .with_priority(if level == 2 { 3 } else { 2 }).into_any_element())
    }

    fn separator() -> Div {
        div().flex_none().mx_2().my_1().h(px(1.)).bg(rgb(BORDER))
    }


    fn menu_width(target: &MenuTarget) -> f32 {
        match target {
            MenuTarget::TabList(_) => 440.,
            MenuTarget::Tab(_, _) => 354.,
            MenuTarget::WorkspaceLayout => 340.,
            _ => 324.,
        }
    }

    fn context_menu_list(&self, menu: &ContextMenu, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        // Never taller than the window: a long menu scrolls instead of
        // running past the bottom edge.
        let max_height = (window.viewport_size().height - px(ui::POPUP_MARGIN*2.)).max(px(0.));
        let max_width = (window.viewport_size().width - px(ui::POPUP_MARGIN*2.)).max(px(0.));
        let serial = menu.serial;
        menu.keyboard.begin_render();
        let mut list = div().id(("context-menu", menu.serial as usize)).occlude().w(px(Self::menu_width(&menu.target)).min(max_width)).max_h(max_height)
            .overflow_y_scroll().track_scroll(&menu.keyboard.scroll).p_1().flex().flex_col()
            .rounded(px(ui::OVERLAY_RADIUS)).border_1().border_color(rgb(BORDER_STRONG))
            .on_scroll_wheel(cx.listener(move |this,_,_,cx| {
                let Some(menu)=this.context_menu.as_mut().filter(|m|m.serial==serial) else { return };
                if menu.cascade.open.is_some() || menu.cascade.pending.is_some() {
                    menu.cascade.close();
                    menu.cascade.focused=None;
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                let Some(menu) = this.context_menu.as_mut().filter(|menu| menu.serial == serial) else { return };
                if menu.cascade.open.is_none() && menu.cascade.focused.is_none() { return; }
                let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
                let over_trigger = menu.cascade.anchors.borrow().values().any(|row|
                    x >= row.x && x <= row.x+row.w && y >= row.y && y <= row.y+row.h);
                if !over_trigger {
                    menu.cascade.close();
                    menu.cascade.focused = None;
                    cx.notify();
                }
            }));
        let staged = self.zone.items().len();
        let filtering = menu.keyboard.filter_active();
        let accepts = |label: &str| menu.keyboard.accepts(label);
        let accepts_cascade = |kind: CascadeKind, label: &str| {
            !filtering || accepts(label) || menu.keyboard.matched_child(&self.cascade_items(menu, kind)).is_some()
        };
        let sep = |list: Stateful<Div>| if filtering { list } else { list.child(Self::separator()) };
        if filtering {
            list = list.child(
                div().mx_0p5().mb_1().h(px(26.)).px_2().flex_none().flex().items_center().gap_1p5()
                    .rounded(px(ui::CONTROL_RADIUS)).bg(rgb(SURFACE)).border_1().border_color(rgb(ACCENT))
                    .text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT))
                    .child(small_icon("fm/search.svg", ACCENT))
                    .child(div().flex_1().min_w_0().truncate().child(menu.keyboard.filter.clone()))
                    .child(div().id("menu-filter-clear").flex_none().size(px(18.)).rounded_sm()
                        .flex().items_center().justify_center().cursor_pointer().hover(|s| s.bg(rgb(HOVER)))
                        .child(small_icon("fm/x.svg", TEXT_MUTED))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(m) = this.context_menu.as_mut().filter(|m| m.serial == serial) && m.keyboard.clear_filter() {
                                m.cascade.close();
                                m.cascade.focused = None;
                                cx.notify();
                            }
                        })))
            );
        }
        match &menu.target {
            MenuTarget::WorkspaceLayout => {
                list = list.w(px(340.).min(max_width));
                let can_split = self.browser.groups.len() < filemanager_core::panes::MAX_GROUPS
                    && self.browser.tab_count() < filemanager_core::panes::MAX_TABS;
                for (key, title, shortcut, edge) in [
                    ("layout-right", "Разделить вправо", "Ctrl+Shift+S", Edge::Right),
                    ("layout-down", "Разделить вниз", "Ctrl+Alt+S", Edge::Bottom),
                ] {
                    if !accepts(title) { continue; }
                    list = list.child(Self::menu_item(key, "fm/split.svg", title, shortcut, false, can_split)
                        .menu_action(menu, key, can_split, None, cx, move |this, _, window, cx| {
                            this.context_menu = None;
                            this.split_group(this.browser.active, edge, None, window, cx);
                        }));
                }
                let zoom = if self.expanded_pane.is_some() { "Вернуть раскладку" } else { "Развернуть активную панель" };
                for (key, icon, label, shortcut, command) in [
                    ("layout-expand", "fm/panel-right.svg", zoom, "F11", CommandId::ExpandPane),
                    ("layout-balance", "fm/grid.svg", "Выровнять панели", "Ctrl+Shift+E", CommandId::BalancePanes),
                    ("layout-restore", "fm/undo.svg", "Вернуть закрытую панель", "Ctrl+Shift+R", CommandId::RestorePane),
                    ("layout-close", "fm/x.svg", "Закрыть активную панель", "Ctrl+Shift+W", CommandId::ClosePane),
                ] {
                    if !accepts(label) { continue; }
                    let enabled = self.layout_enabled(command);
                    list = list.child(Self::menu_item(key, icon, label, shortcut, false, enabled)
                        .menu_action(menu, key, enabled, None, cx, move |this, _, window, cx|
                            this.layout_command(command, window, cx)));
                }
            }
            MenuTarget::PathSegment(group, path) => {
                let side = *group;
                let open = path.clone();
                let copy = path.clone();
                let network = path.clone();
                list = list
                    .when(accepts("Открыть в новой вкладке"), |l| l.child(Self::menu_item("segment-open", "fm/plus.svg", "Открыть в новой вкладке", "", false, true)
                        .menu_action(menu, "segment-open", true, None, cx, move |this, _, window, cx| {
                            this.context_menu = None;
                            this.focus_group(side, cx);
                            this.open_in_new_tab(&open, cx);
                            window.focus(&this.focus_handle, cx);
                        })))
                    .when(accepts("Копировать путь"), |l| l.child(Self::menu_item("segment-path", "fm/copy.svg", "Копировать путь", "", false, true)
                        .menu_action(menu, "segment-path", true, None, cx, move |this, _, _, cx| {
                            this.context_menu = None;
                            this.copy_path(&copy, cx);
                        })))
                    .when(accepts("Копировать сетевой путь"), |l| l.child(Self::menu_item("segment-network", "fm/sidebar-server.svg", "Копировать сетевой путь", "", false, true)
                        .menu_action(menu, "segment-network", true, None, cx, move |this, _, _, cx| {
                            this.context_menu = None;
                            this.copy_paths(std::slice::from_ref(&network), crate::CopyAs::Network, cx);
                        })));
            }
            MenuTarget::Ancestors(group, paths) => {
                let side = *group;
                for (index, path) in paths.iter().enumerate().rev() {
                    let name = browser::display_name(path);
                    if !accepts(&name) { continue; }
                    let target = path.clone();
                    let full = path.display().to_string();
                    list = list.child(Self::menu_item(("ancestor", index), "fm/folder-fill.svg",
                            name, "", false, true)
                        .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
                        .menu_action(menu, format!("ancestor-{index}"), true, None, cx, move |this, ctrl, window, cx| {
                            this.context_menu = None;
                            this.focus_group(side, cx);
                            if ctrl { this.open_in_new_tab(&target, cx); }
                            else { this.open_ancestor(side, &target, cx); }
                            window.focus(&this.focus_handle, cx);
                        }));
                }
            }
            MenuTarget::Children(side, parent, next) => {
                list = self.crumb_children(menu, *side, parent, next.as_deref(), list, cx);
            }
            MenuTarget::Kinds => {
                let chosen = self.kinds.get(self.browser.active);
                let here = self.kinds_here();
                if !filtering && here.is_empty() && chosen.is_none() {
                    list = list.child(div().h(px(28.)).px_2().flex().items_center().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM))
                        .child("Нет файлов известных типов"));
                }
                for (index, (kind, count)) in here.into_iter().enumerate() {
                    let title = self.kinds.title(kind);
                    if !accepts(&title) { continue; }
                    let current = chosen == Some(kind);
                    list = list.child(div().id(("kind", index)).h(px(28.)).flex_none().px_2().flex().items_center().gap_2().rounded(px(ui::CONTROL_RADIUS))
                        .text_size(px(ui::BODY_TEXT)).text_color(rgb(TEXT)).cursor_pointer().hover(|style| style.bg(rgb(HOVER)))
                        .when(current, |row| row.bg(rgb(ACCENT_SOFT)))
                        .child(small_icon(if current { "fm/check.svg" } else { "fm/filter.svg" }, if current { ACCENT } else { TEXT_MUTED }))
                        .child(div().flex_1().min_w_0().truncate().child(title))
                        .child(div().flex_none().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM)).child(count.to_string()))
                        .menu_action(menu, format!("kind-{index}"), true, None, cx, move |this, _, _, cx| this.set_kind_filter((!current).then_some(kind), cx)));
                }
                if accepts("Настроить фильтры…") {
                    list = sep(list).child(
                        Self::menu_item("kind-settings", "fm/settings.svg", "Настроить фильтры…", "", false, true)
                            .menu_action(menu, "kind-settings", true, None, cx, |this, _, window, cx| {
                                this.context_menu = None;
                                this.open_settings(window, cx);
                                if let Some(settings) = &mut this.settings { settings.page = 1; }
                            }));
                }
                // End + Enter clears the active type, even with custom groups.
                if chosen.is_some() && accepts("Все типы") {
                    list = sep(list).child(Self::menu_item("kind-all", "fm/x.svg", "Все типы", "", false, true)
                        .menu_action(menu, "kind-all", true, None, cx, |this, _, _, cx| this.set_kind_filter(None, cx)));
                }
            }
            MenuTarget::Recent(path) => {
                let (open, tab, forget, star) = (path.clone(), path.clone(), path.clone(), path.clone());
                list = list
                    .when(accepts("Открыть"), |l| l.child(Self::menu_item("recent-open","fm/folder-fill.svg","Открыть","",false,true)
                        .menu_action(menu, "recent-open", true, None, cx, move |this,_,_,cx| {this.context_menu=None;this.navigate_side(this.active_side(),&open,None,cx);})))
                    .when(accepts("Открыть в новой вкладке"), |l| l.child(Self::menu_item("recent-tab","fm/plus.svg","Открыть в новой вкладке","",false,true)
                        .menu_action(menu, "recent-tab", true, None, cx, move |this,_,_,cx| {this.context_menu=None;this.open_in_new_tab(&tab,cx);})))
                    .when(accepts("Добавить в избранное"), |l| l.child(Self::menu_item("recent-star","fm/star.svg","Добавить в избранное","",false,true)
                        .menu_action(menu, "recent-star", true, None, cx, move |this,_,_,cx|this.toggle_favorite(&star,cx))));
                list = sep(list)
                    .when(accepts("Убрать из недавних"), |l| l.child(Self::menu_item("recent-forget","fm/x.svg","Убрать из недавних","",false,true)
                        .menu_action(menu, "recent-forget", true, None, cx, move |this,_,_,cx|this.forget_recent(Some(&forget),cx))))
                    .when(accepts("Очистить недавние"), |l| l.child(Self::menu_item("recent-clear","fm/trash.svg","Очистить недавние","",false,true)
                        .menu_action(menu, "recent-clear", true, None, cx, |this,_,_,cx|this.forget_recent(None,cx))));
            }
            MenuTarget::Place(index) => {
                let hidden = self.hidden_places();
                if let Some(index) = *index {
                    list = list
                        .when(accepts("Скрыть из «Мест»"), |l| l.child(Self::menu_item("place-hide","fm/eye-off.svg","Скрыть из «Мест»","",false,true)
                            .menu_action(menu, "place-hide", true, None, cx, move |this,_,_,cx|this.hide_place(index,cx))))
                        .when(accepts("Выше"), |l| l.child(Self::menu_item("place-up","fm/arrow-up.svg","Выше","",false,index>0)
                            .menu_action(menu, "place-up", index>0, None, cx, move |this,_,_,cx|this.move_place(index,index.saturating_sub(1),cx))))
                        .when(accepts("Ниже"), |l| l.child(Self::menu_item("place-down","fm/chevron-down.svg","Ниже","",false,index+1<self.places.len())
                            .menu_action(menu, "place-down", index+1<self.places.len(), None, cx, move |this,_,_,cx|this.move_place(index,index+1,cx))));
                    list = sep(list);
                }
                let show_label = if hidden > 0 { format!("Вернуть скрытые места ({hidden})") } else { "Скрытых мест нет".into() };
                if accepts(&show_label) {
                    list = list.child(Self::menu_item("places-show",  "fm/eye.svg", show_label, "", false, hidden > 0)
                        .when(hidden > 0, |item| item.menu_action(menu, "places-show", true, None, cx, |this,_,_,cx|this.show_all_places(cx))));
                }
            }
            MenuTarget::Favorite(index) => {
                if let Some(path)=self.favorites.get(*index) {
                    let path=path.clone();let index=*index;
                    list=list
                        .when(accepts("Убрать из избранного"), |l| l.child(Self::menu_item("favorite-remove","fm/x.svg","Убрать из избранного","",false,true)
                            .menu_action(menu, "favorite-remove", true, None, cx, move |this,_,_,cx|this.toggle_favorite(&path,cx))))
                        .when(accepts("Выше"), |l| l.child(Self::menu_item("favorite-up","fm/arrow-up.svg","Выше","",false,index>0)
                            .menu_action(menu, "favorite-up", index>0, None, cx, move |this,_,_,cx|this.move_favorite(index,index.saturating_sub(1),cx))))
                        .when(accepts("Ниже"), |l| l.child(Self::menu_item("favorite-down","fm/chevron-down.svg","Ниже","",false,index+1<self.favorites.len())
                            .menu_action(menu, "favorite-down", index+1<self.favorites.len(), None, cx, move |this,_,_,cx|this.move_favorite(index,index+1,cx))));
                }
            }
            MenuTarget::Entry(path) => {
                let is_dir = self.dirs.cache.get(path.parent().unwrap_or(path))
                    .and_then(|listing| crate::keys::entry_at(listing, path).map(|e| e.is_directory))
                    .unwrap_or(false);
                let open_path = path.clone();
                if accepts("Открыть") {
                    list = list.child(Self::menu_item("m-open", if is_dir { "fm/folder-fill.svg" } else { "fm/external.svg" },
                            "Открыть", "Enter", false, true)
                        .menu_action(menu, "m-open", true, None, cx, move |this, _, _, cx| {
                            this.context_menu = None;
                            let side = this.active_side();
                            this.open_entry(open_path.clone(), is_dir, side, cx);
                        }));
                }
                if is_dir {
                    let favorite_path=path.clone();
                    let fav_label = if self.favorites.contains(path) {"Убрать из избранного"} else {"Добавить в избранное"};
                    if accepts(fav_label) {
                        list=list.child(Self::menu_item("m-favorite","fm/star.svg", fav_label,"",false,true)
                            .menu_action(menu, "m-favorite", true, None, cx, move |this,_,_,cx|this.toggle_favorite(&favorite_path,cx)));
                    }
                    let tab_path = path.clone();
                    let other_path = path.clone();
                    list = list
                        .when(accepts("Открыть в новой вкладке"), |l| l.child(Self::menu_item("m-open-tab", "fm/plus.svg", "Открыть в новой вкладке", "", false, true)
                            .menu_action(menu, "m-open-tab", true, None, cx, move |this, _, _, cx| {
                                this.context_menu = None;
                                this.open_in_new_tab(&tab_path, cx);
                            })))
                        .when(accepts("Открыть в другой панели"), |l| l.child(Self::menu_item("m-open-other", "fm/split.svg", "Открыть в другой панели", "", false, true)
                            .menu_action(menu, "m-open-other", true, None, cx, move |this, _, _, cx| {
                                this.context_menu = None;
                                this.open_in_other_pane(&other_path, cx);
                            })));
                    // The pane shows a project: the folder can join its list.
                    let project = self.browser.active_group().project.as_ref().map(|project| project.name.clone());
                    if let Some(project) = project.filter(|_| !filemanager_core::archive::is_inside(path)) {
                        let label = format!("В папки проекта «{project}»");
                        if accepts(&label) {
                            let keep = path.clone();
                            list = list.child(Self::menu_item("m-project-folder", "fm/layers.svg", label, "", false, true)
                                .menu_action(menu, "m-project-folder", true, None, cx, move |this, _, _, cx| {
                                    this.context_menu = None;
                                    this.add_folder_to_project(&project, keep.clone(), cx);
                                }));
                        }
                    }
                }
                // Archives: the whole one next to it, or what is chosen inside
                // one into the other pane.
                let in_archive = filemanager_core::archive::is_inside(path);
                if !in_archive && !is_dir && filemanager_core::archive::is_archive_name(path) {
                    let whole = path.clone();
                    let stem = path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
                    let extract_label = format!("Извлечь в папку «{stem}»");
                    let program = path.clone();
                    list = list
                        .when(accepts(&extract_label), |l| l.child(Self::menu_item("m-extract-here", "fm/archive.svg", extract_label.clone(), "", false, true)
                            .menu_action(menu, "m-extract-here", true, None, cx, move |this, _, _, cx| {
                                this.context_menu = None;
                                this.extract_archive_here(whole.clone(), cx);
                            })))
                        .when(accepts("Открыть в архиваторе"), |l| l.child(Self::menu_item("m-open-archiver", "fm/external.svg", "Открыть в архиваторе", "", false, true)
                            .menu_action(menu, "m-open-archiver", true, None, cx, move |this, _, _, cx| {
                                this.context_menu = None;
                                if let Err(error) = open::that(&program) { this.status = format!("Не удалось открыть: {error}"); }
                                cx.notify();
                            })));
                }
                if !in_archive && accepts("Упаковать в ZIP") {
                    let chosen = if self.is_selected(path) { self.selection() } else { vec![path.clone()] };
                    let one_parent = chosen.first().and_then(|p| p.parent())
                        .is_some_and(|parent| chosen.iter().all(|p| p.parent() == Some(parent)));
                    let can_zip = one_parent && !Self::any_in_archive(&chosen);
                    if can_zip {
                        list = list.child(Self::menu_item("m-create-zip", "fm/archive.svg", "Упаковать в ZIP", "", false, true)
                            .menu_action(menu, "m-create-zip", true, None, cx, move |this, _, _, cx| {
                                this.context_menu = None;
                                this.create_zip_from(chosen.clone(), cx);
                            }));
                    }
                }
                if in_archive {
                    let other = self.browser.other_group(self.browser.active).map(|group| self.pane_path(group))
                        .filter(|folder| !filemanager_core::archive::is_inside(folder) && filemanager_core::archive::split(folder).is_none());
                    let chosen = if self.is_selected(path) { self.selection() } else { vec![path.clone()] };
                    let extract_other = match &other {
                        Some(folder) => format!("Извлечь в «{}»", browser::display_name(folder)),
                        None => "Извлечь: откройте папку во второй панели".into(),
                    };
                    if accepts(&extract_other) {
                        list = list.child(Self::menu_item("m-extract-other", "fm/archive.svg", extract_other, "", false, other.is_some())
                            .when_some(other, |item, folder| item.menu_action(menu, "m-extract-other", true, None, cx, move |this, _, _, cx| {
                                this.context_menu = None;
                                this.extract_into(chosen.clone(), folder.clone(), cx);
                            })));
                    }
                }
                let stage_target = self.selection();
                let explorer_target = stage_target.clone();
                let copy_paths = if stage_target.contains(path) { stage_target.clone() } else { vec![path.clone()] };
                let count = stage_target.len();
                let destination = self.browser.other_group(self.browser.active).map(|group| self.pane_path(group));
                let has_other = destination.is_some();
                let destination_label = |action: &str| match destination.as_deref() {
                    Some(folder) => format!("{action} → {}", crate::drag_feedback::destination_label(&copy_paths, folder)),
                    None => format!("{action} во вторую панель"),
                };
                let copy_other_label = destination_label("Копировать");
                let move_other_label = destination_label("Переместить");
                let copy_as_label = if count > 1 { format!("Копировать как ({count})") } else { "Копировать как".into() };
                let labels_label = if count > 1 { format!("Метка ({count})") } else { "Метка".into() };
                let stage_label = if count > 1 { format!("Отложить для переноса ({count})") } else { "Отложить для переноса".into() };
                let explorer_label = if count > 1 { format!("Системное меню Проводника ({count})") } else { "Системное меню Проводника".into() };
                let recycle_label: String = match (menu.recycle_hint, count > 1) {
                    (None, true) => format!("Удалить ({count})…"),
                    (None, false) => "Удалить…".into(),
                    (Some(true), true) => format!("Удалить в Корзину ({count})"),
                    (Some(true), false) => "Удалить в Корзину".into(),
                    (Some(false), true) => format!("Удалить безвозвратно ({count})"),
                    (Some(false), false) => "Удалить безвозвратно".into(),
                };
                list = sep(list)
                    .when(accepts("Копировать"), |l| l.child(Self::menu_item("m-copy", "fm/copy.svg", "Копировать", "Ctrl+C", false, true)
                        .menu_action(menu, "m-copy", true, None, cx, |this, _, _, cx| {
                            this.context_menu = None;
                            this.clipboard_put(false, cx);
                        })))
                    .when(accepts("Вырезать"), |l| l.child(Self::menu_item("m-cut", "fm/cut.svg", "Вырезать", "Ctrl+X", false, true)
                        .menu_action(menu, "m-cut", true, None, cx, |this, _, _, cx| {
                            this.context_menu = None;
                            this.clipboard_put(true, cx);
                        })))
                    .when(accepts("Копировать путь"), |l| l.child(Self::menu_item("m-copy-path", "fm/clipboard.svg", "Копировать путь", "Ctrl+Shift+C", false, true)
                        .menu_action(menu, "m-copy-path", true, None, cx, |this, _, window, cx| {
                            this.copy_menu_paths(window, cx);
                        })))
                    .when(accepts(&copy_other_label), |l| l.child(Self::menu_item("m-copy-other", "fm/copy.svg", copy_other_label.clone(), "Alt+C", false, has_other)
                        .when_some(destination.clone(), |item, folder| item.tooltip(move |window,cx| {
                            Tooltip::new(filemanager_core::path_utils::normalize_extended_path(&folder).display().to_string()).build(window,cx)
                        }))
                        .when(has_other, |item| item.menu_action(menu, "m-copy-other", true, None, cx, |this, _, _, cx| {
                            this.context_menu = None;
                            this.transfer_to_other(true, cx);
                        }))))
                    .when(accepts(&move_other_label), |l| l.child(Self::menu_item("m-move-other", "fm/move.svg", move_other_label.clone(), "Alt+M", false, has_other)
                        .when_some(destination.clone(), |item, folder| item.tooltip(move |window,cx| {
                            Tooltip::new(filemanager_core::path_utils::normalize_extended_path(&folder).display().to_string()).build(window,cx)
                        }))
                        .when(has_other, |item| item.menu_action(menu, "m-move-other", true, None, cx, |this, _, _, cx| {
                            this.context_menu = None;
                            this.transfer_to_other(false, cx);
                        }))))
                    .when(accepts("Переименовать"), |l| l.child(Self::menu_item("m-rename", "fm/pencil.svg", "Переименовать", "F2", false, true)
                        .menu_action(menu, "m-rename", true, None, cx, |this, _, window, cx| this.begin_rename(window, cx))))
                    .when(accepts_cascade(CascadeKind::CopyAs, &copy_as_label), |l| l.child(
                        Self::cascade_trigger(menu, CascadeKind::CopyAs, "m-copy-as", "fm/clipboard.svg", copy_as_label.clone(), true, cx)))
                    .when(is_dir || copy_paths.len() > 1, |list| {
                        // From the listing, not the disk: menus redraw every frame.
                        // Folder names per listing, once: the selection may be thousands.
                        let mut folder_names: std::collections::HashMap<PathBuf, std::collections::HashSet<&str>> = Default::default();
                        let folders: Vec<PathBuf> = copy_paths.iter().filter(|p| {
                            let parent = p.parent().unwrap_or(p);
                            let Some(listing) = self.dirs.cache.get(parent) else { return false };
                            let names = folder_names.entry(parent.to_path_buf()).or_insert_with(|| listing.entries.iter()
                                .filter(|e| e.is_directory).map(|e| e.name.as_str()).collect());
                            crate::keys::listing_name(p).is_some_and(|name| names.contains(name.as_str()))
                        }).cloned().collect();
                        let n = folders.len();
                        let label = if n > 1 { format!("Посчитать размер ({n})") } else { "Посчитать размер".into() };
                        list.when(accepts(&label), |l| l.child(Self::menu_item("m-measure", "fm/drive.svg", label.clone(), "Shift+Пробел", false, n > 0)
                            .when(n > 0, |item| item.menu_action(menu, "m-measure", true, None, cx, move |this, _, _, cx| this.measure_folders(folders.clone(), cx)))))
                    })
                    .when(accepts_cascade(CascadeKind::Labels, &labels_label), |l| l.child(
                        Self::cascade_trigger(menu, CascadeKind::Labels, "m-labels", "fm/tag.svg", labels_label.clone(), true, cx)))
                    .when_some(self.label_of(path), |list, label| {
                        let text = format!("Показать только «{}»", label.name());
                        list.when(accepts(&text), |l| l.child(Self::menu_item("m-label-filter", "fm/eye.svg", text.clone(), "", false, true)
                            .menu_action(menu, "m-label-filter", true, None, cx, move |this, _, _, cx| {
                                this.context_menu = None;
                                this.set_label_filter(Some(label), cx);
                            })))
                    })
                    .when(accepts(&stage_label), |l| l.child(Self::menu_item("m-stage", "fm/inbox.svg", stage_label.clone(), "Ctrl+Shift+D", false, true)
                        .menu_action(menu, "m-stage", true, None, cx, move |this, _, _, cx| {
                            this.context_menu = None;
                            this.stage_paths(&stage_target, cx);
                        })))
                    .when(accepts(&explorer_label), |l| l.child(Self::menu_item("m-explorer", "fm/command.svg", explorer_label.clone(), "Shift+ПКМ", false, true)
                        .menu_action(menu, "m-explorer", true, None, cx, {
                            let clicked = path.clone();
                            move |this, _, window, cx| {
                                let paths = crate::shell_actions::menu_paths(&clicked, &explorer_target);
                                this.explorer_menu(paths, true, window, cx);
                            }
                        })));
                list = sep(list)
                    .when(accepts(&recycle_label), |l| l.child(Self::menu_item("m-recycle", "fm/trash.svg", recycle_label.clone(), "Del", true, true)
                        .menu_action(menu, "m-recycle", true, None, cx, |this, _, _, cx| {
                            this.context_menu = None;
                            this.recycle(cx);
                        })));
                list = self.shell_section(list, menu, cx);
            }
            MenuTarget::Folder(folder) => {
                let copy_target = folder.clone();
                let tab_target = folder.clone();
                let (f2, f6) = (folder.clone(), folder.clone());
                let explorer_folder = folder.clone();
                if let Some(label) = self.undo_stack.last().and_then(crate::Undo::command_label) {
                    if accepts(&label) {
                        list = list.child(Self::menu_item("m-undo", "fm/undo.svg", label, "Ctrl+Z", false, true)
                            .menu_action(menu, "m-undo", true, None, cx, |this, _, _, cx| {
                                this.context_menu = None;
                                this.undo_last(cx);
                            }));
                        list = sep(list);
                    }
                }
                // The pane shows a project: this folder can join its list.
                let project = self.browser.active_group().project.as_ref().map(|project| project.name.clone());
                if let Some(project) = project.filter(|_| !filemanager_core::archive::is_inside(folder)) {
                    let label = format!("Эту папку — в папки проекта «{project}»");
                    if accepts(&label) {
                        let keep = folder.clone();
                        list = list.child(Self::menu_item("m-project-here", "fm/layers.svg", label, "", false, true)
                            .menu_action(menu, "m-project-here", true, None, cx, move |this, _, _, cx| {
                                this.context_menu = None;
                                this.add_folder_to_project(&project, keep.clone(), cx);
                            }));
                        list = sep(list);
                    }
                }
                let staged_label = format!("Отложенные файлы ({staged})");
                let hidden_label = if self.show_hidden { "Скрыть скрытые файлы и папки" } else { "Показать скрытые файлы и папки" };
                list = list
                    .when(accepts("Меню Проводника для папки"), |l| l.child(Self::menu_item("m-explorer-folder", "fm/command.svg", "Меню Проводника для папки", "Shift+ПКМ", false, true)
                        .menu_action(menu, "m-explorer-folder", true, None, cx, move |this, _, window, cx| this.explorer_folder_menu(explorer_folder.clone(), window, cx))));
                list = sep(list)
                    .when(accepts_cascade(CascadeKind::Create, "Создать"), |l| l.child(Self::cascade_trigger(menu, CascadeKind::Create, "m-create", "fm/file-plus.svg", "Создать",
                        !filemanager_core::archive::is_inside(folder), cx)))
                    .when(accepts("Вставить"), |l| l.child(Self::menu_item("m-clipboard-paste", "fm/clipboard.svg", "Вставить", "Ctrl+V", false, true)
                        .menu_action(menu, "m-clipboard-paste", true, None, cx, move |this, _, _, cx| {
                            this.enter_folder(&f2, cx);
                            if this.pane_path(this.active_side()) == f2 { this.clipboard_paste(cx); }
                        })))
                    .when(accepts_cascade(CascadeKind::Staged, &staged_label), |l| l.child(Self::cascade_trigger(menu, CascadeKind::Staged, "m-staged", "fm/inbox.svg",
                        staged_label.clone(), staged > 0, cx)));
                list = sep(list)
                    .when(accepts("Терминал здесь"), |l| l.child(Self::menu_item("m-terminal", "fm/terminal.svg", "Терминал здесь", "F10", false, true)
                        .menu_action(menu, "m-terminal", true, None, cx, move |this, _, _, cx| {
                            this.enter_folder(&f6, cx);
                            this.context_menu = None;
                            if this.pane_path(this.active_side()) == f6 { this.open_terminal(false, cx); }
                        })))
                    .when(accepts("Обновить"), |l| l.child(Self::menu_item("m-refresh", "fm/refresh.svg", "Обновить", "F5", false, true)
                        .menu_action(menu, "m-refresh", true, None, cx, |this, _, _, cx| {
                            this.context_menu = None;
                            this.refresh_visible_directories(cx);
                        })))
                    .when(accepts(hidden_label), |l| l.child(Self::menu_item("m-hidden", if self.show_hidden { "fm/eye-off.svg" } else { "fm/eye.svg" },
                        hidden_label, "Ctrl+H", false, true)
                        .menu_action(menu, "m-hidden", true, None, cx, |this, _, _, cx| {
                            this.context_menu = None;
                            this.toggle_hidden_files(cx);
                        })))
                    .when(accepts("Открыть в новой вкладке"), |l| l.child(Self::menu_item("m-folder-tab", "fm/plus.svg", "Открыть в новой вкладке", "", false, true)
                        .menu_action(menu, "m-folder-tab", true, None, cx, move |this, _, _, cx| {
                            this.context_menu = None;
                            this.open_in_new_tab(&tab_target, cx);
                        })))
                    .when(accepts("Копировать путь папки"), |l| l.child(Self::menu_item("m-folder-path", "fm/copy.svg", "Копировать путь папки", "", false, true)
                        .menu_action(menu, "m-folder-path", true, None, cx, move |this, _, _, cx| {
                            this.context_menu = None;
                            this.copy_path(&copy_target, cx);
                        })))
                    .when(self.browser.groups.len() > 1 && accepts("Сравнить с соседней панелью"), |list| list.child(Self::menu_item("m-folder-compare", "fm/split.svg", "Сравнить с соседней панелью", "", false, true)
                        .menu_action(menu, "m-folder-compare", true, None, cx, |this, _, _, cx| this.open_comparison(cx))))
                    .when(accepts("Посчитать размер папки"), |l| l.child(Self::menu_item("m-folder-measure", "fm/drive.svg", "Посчитать размер папки", "", false, true)
                        .menu_action(menu, "m-folder-measure", true, None, cx, { let target = vec![folder.clone()]; move |this, _, _, cx| this.measure_folders(target.clone(), cx) })))
                    .when(filemanager_core::path_utils::is_network_path(folder) && !folder.to_string_lossy().starts_with(r"\\") && accepts("Копировать сетевой путь папки"), |list| {
                        let target = vec![folder.clone()];
                        list.child(Self::menu_item("m-folder-unc", "fm/server.svg", "Копировать сетевой путь папки", "", false, true)
                            .menu_action(menu, "m-folder-unc", true, None, cx, move |this, _, _, cx| this.copy_paths(&target, crate::CopyAs::Network, cx)))
                    });
            }
            MenuTarget::Drop { paths, folder, extract } => {
                let label = crate::drag_feedback::destination_label(paths, folder);
                list = list.child(div().px_2().py_1().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM)).truncate()
                    .child(format!("{} → {label}", paths.len())));
                let choices: &[(&str, &str, &str, bool)] = if *extract {
                    &[("m-drop-extract", "fm/archive.svg", "Извлечь сюда", true)]
                } else {
                    &[("m-drop-copy", "fm/copy.svg", "Копировать сюда", true),
                      ("m-drop-move", "fm/move.svg", "Переместить сюда", false)]
                };
                for &(id, icon_path, label, copy) in choices {
                    if !accepts(label) { continue; }
                    let (paths, folder) = (paths.clone(), folder.clone());
                    list = list.child(Self::menu_item(id, icon_path, label, "", false, true)
                        .menu_action(menu, id, true, None, cx, move |this, _, _, cx| {
                            this.context_menu = None;
                            this.drop_into(&paths, folder.clone(), copy, cx);
                        }));
                }
                if accepts("Отмена") {
                    list = sep(list)
                        .child(Self::menu_item("m-drop-cancel", "fm/x.svg", "Отмена", "Esc", false, true)
                            .menu_action(menu, "m-drop-cancel", true, None, cx, |this, _, _, cx| { this.context_menu = None; cx.notify(); }));
                }
            }
            MenuTarget::TabList(group) => {
                let group=*group;
                list=list.w(px(440.).min(max_width)).max_h(px(420.).min(max_height)).overflow_y_scroll();
                if let Some(g)=self.browser.group(group) {
                    let titles=self.pane_tab_titles(group);
                    for (index,tab) in g.tabs.iter().enumerate() {
                        let path_text = tab.pane.path.display().to_string();
                        if filtering && !accepts(&titles[index]) && !accepts(&path_text) { continue; }
                        let (id,tip) = tab_identity(tab);
                        let current = index == g.active_tab;
                        let tab_id = tab.id();
                        list=list.child(div().id(id).px_2().py_1p5().flex_none().flex().items_center().gap_2()
                            .cursor_pointer().rounded(px(ui::CONTROL_RADIUS))
                            .when(current,|item|item.bg(rgb(ACCENT_SOFT)))
                            .hover(|style|style.bg(rgb(HOVER)))
                            .tooltip(move|window,cx|Tooltip::new(tip.clone()).build(window,cx))
                            .child(small_icon(if tab.pinned {"fm/home.svg"} else {"fm/folder-fill.svg"},
                                if current {ACCENT} else {TEXT_MUTED}))
                            .child(div().min_w_0().flex_1().flex().flex_col()
                                .child(div().truncate().text_size(px(ui::BODY_TEXT)).text_color(rgb(TEXT))
                                    .when(current,|title|title.font_weight(gpui::FontWeight::SEMIBOLD)).child(titles[index].clone()))
                                .child(div().truncate().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_MUTED))
                                    .child(path_text)))
                            .when(current,|item|item.child(small_icon("fm/check.svg",ACCENT)))
                            .menu_action(menu, format!("all-tab-{tab_id}"), true, None, cx, move |this,_,window,cx| {
                                this.context_menu = None;
                                if let Some(slot) = this.browser.group(group).and_then(|g|g.tabs.iter().position(|t|t.id()==tab_id)) {
                                    this.switch_group_tab(group,slot,cx);
                                    window.focus(&this.focus_handle,cx);
                                }
                                cx.notify();
                            }));
                    }
                }
            }
            MenuTarget::Tab(group, index) => {
                let group = *group;
                let index = *index;
                let Some(tabs) = self.browser.group(group).map(|g| &g.tabs) else { return list; };
                if index >= tabs.len() { return list; }
                let many = tabs.len() > 1;
                let closable = (many || self.browser.groups.len() > 1) && !tabs[index].pinned;
                let can_add = self.browser.tab_count() < filemanager_core::panes::MAX_TABS;
                let can_split = self.browser.groups.len() < filemanager_core::panes::MAX_GROUPS
                    && (many || can_add) && self.motion.layout.closing.is_none();
                let close_others = tabs.iter().enumerate().any(|(i,t)|i!=index && !t.pinned);
                let reopen = self.browser.can_reopen_tab();
                let restore = self.browser.can_restore_pane();
                let away = tabs[index].pin_path.as_ref().is_some_and(|p| p != &tabs[index].pane.path);
                let pin_label = if tabs[index].pinned { "Открепить вкладку" } else { "Закрепить вкладку" };
                list = list.w(px(354.).min(max_width))
                    .when(accepts("Новая вкладка"), |l| l.child(Self::menu_item("m-tab-new", "fm/plus.svg", "Новая вкладка", "Ctrl+T", false, can_add)
                        .menu_action(menu, "m-tab-new", can_add, None, cx, |this, _, _, cx| {
                            this.context_menu = None;
                            this.add_tab(cx);
                        })))
                    .when(accepts("Дублировать"), |l| l.child(Self::menu_item("m-tab-duplicate", "fm/copy.svg", "Дублировать", "", false, can_add)
                        .menu_action(menu, "m-tab-duplicate", can_add, None, cx, move |this, _, _, cx| {
                            this.context_menu = None;
                            if let Some(path) = this.browser.group(group).and_then(|g|g.tabs.get(index)).map(|tab| tab.active().path.clone()) {
                                this.open_in_new_tab(&path, cx);
                            }
                        })))
                    .when(accepts(pin_label), |l| l.child(Self::menu_item("m-tab-pin", "fm/folder-fill.svg", pin_label, "", false, true)
                        .menu_action(menu, "m-tab-pin", true, None, cx, move |this,_,_,cx| { this.browser.toggle_pin(group, index); this.context_menu=None; cx.notify(); })))
                    .when(tabs[index].pinned && accepts("К закреплённой папке"), |list| list.child(
                        Self::menu_item("m-tab-home", "fm/home.svg", "К закреплённой папке", "Alt+Home", false, away)
                            .menu_action(menu, "m-tab-home", away, None, cx, move |this,_,_,cx| this.return_to_pin(group,index,cx))));
                list = sep(list)
                    .when(accepts("Закрыть"), |l| l.child(Self::menu_item("m-tab-close", "fm/x.svg", "Закрыть", "Ctrl+W", false, closable)
                        .when(closable, |this| this.menu_action(menu, "m-tab-close", true, None, cx, move |this, _, _, cx| { this.focus_group(group,cx); this.close_tab_at(index, cx); }))))
                    .when(accepts("Переместить в другую панель"), |l| l.child(Self::menu_item("m-tab-move","fm/split.svg","Переместить в другую панель","",false,self.browser.groups.len()>1)
                        .menu_action(menu, "m-tab-move", self.browser.groups.len()>1, None, cx, move |this,_,_,cx| {
                            if let Some(target)=this.browser.other_group(group) {
                                this.move_tab_to(&TabDrag {group,index,title:String::new()},target,usize::MAX,cx);
                            }
                        })))
                    .when(accepts("Разделить вправо"), |l| l.child(Self::menu_item("m-tab-split-right","fm/split.svg","Разделить вправо","Ctrl+Shift+S",false,can_split)
                        .menu_action(menu, "m-tab-split-right", can_split, None, cx, move |this,_,window,cx|this.split_group(group,Edge::Right,if this.browser.group(group).is_some_and(|g|g.tabs.len()>1) {Some((group,index))} else {None},window,cx))))
                    .when(accepts("Разделить вниз"), |l| l.child(Self::menu_item("m-tab-split-down","fm/split.svg","Разделить вниз","Ctrl+Alt+S",false,can_split)
                        .menu_action(menu, "m-tab-split-down", can_split, None, cx, move |this,_,window,cx|this.split_group(group,Edge::Bottom,if this.browser.group(group).is_some_and(|g|g.tabs.len()>1) {Some((group,index))} else {None},window,cx))))
                    .when(accepts("Закрыть другие"), |l| l.child(Self::menu_item("m-tab-close-others", "fm/x.svg", "Закрыть другие", "", false, close_others)
                        .when(close_others, |this| this.menu_action(menu, "m-tab-close-others", close_others, None, cx, move |this, _, _, cx| {
                            this.context_menu = None;
                            this.focus_group(group,cx); this.close_other_tabs(index, cx);
                        }))));
                list = sep(list)
                    .when(accepts("Вернуть закрытую вкладку"), |l| l.child(Self::menu_item("m-reopen-tab", "fm/undo.svg", "Вернуть закрытую вкладку", "Ctrl+Shift+T", false, reopen)
                        .menu_action(menu, "m-reopen-tab", reopen, None, cx, |this,_,_,cx| this.reopen_tab(cx))))
                    .when(accepts("Вернуть закрытую панель"), |l| l.child(Self::menu_item("m-reopen-pane", "fm/undo.svg", "Вернуть закрытую панель", "Ctrl+Shift+R", false, restore)
                        .menu_action(menu, "m-reopen-pane", restore, None, cx, |this,_,window,cx| {
                            this.context_menu = None;
                            this.layout_command(CommandId::RestorePane,window,cx);
                        })))
                    .when(accepts("Вернуть закрытое окно"), |l| l.child(Self::menu_item("m-reopen-window", "fm/undo.svg", "Вернуть закрытое окно", "Ctrl+Alt+W", false, true)
                        .menu_action(menu, "m-reopen-window", true, None, cx, |this,_,_,cx| this.reopen_window(cx))));
            }
        }
        if filtering && menu.keyboard.row_count() == 0 {
            list = list.child(div().h(px(ui::MENU_ROW_HEIGHT)).px_2().flex().items_center()
                .text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM)).child("Ничего не найдено"));
        }
        list
    }

    pub(crate) fn context_menu_view(&self, menu: &ContextMenu, phase:crate::popup_motion::Phase, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let list = self.context_menu_list(menu, window, cx);
        let width = px(Self::menu_width(&menu.target)).min((window.viewport_size().width - px(ui::POPUP_MARGIN*2.)).max(px(0.)));
        let animated=self.window_material.menu_surface(list, width).shadow(overlay_shadow(false))
            .opacity(phase.alpha).mt(px(-6.*(1.-phase.alpha)))
            .when(phase.closing,|list|list.child(crate::popup_motion::shield()));
        let main = deferred(anchored().position(menu.position).snap_to_window_with_margin(px(8.)).child(animated))
            .with_priority(1);
        // One outside-click layer for both panels: clicking a submenu must
        // not trigger the parent's former on_mouse_down_out callback.
        let serial = menu.serial;
        let backdrop = div().id(("context-backdrop", serial as usize)).absolute().inset_0().occlude()
            .on_scroll_wheel(|_,_,cx|cx.stop_propagation())
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                if this.context_menu.as_ref().is_some_and(|menu| menu.serial == serial) {
                    this.context_menu = None; cx.notify();
                }
                cx.stop_propagation();
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| {
                if this.context_menu.as_ref().is_some_and(|menu| menu.serial == serial) {
                    this.context_menu = None; cx.notify();
                }
                cx.stop_propagation();
            }));
        div().absolute().inset_0().child(backdrop).child(main)
            .children(menu.cascade.open.as_ref().and_then(|open| self.cascade_panel(menu, open, phase, window, cx)))
            .children(menu.cascade.nested.as_ref().and_then(|open| self.cascade_panel(menu, open, phase, window, cx)))
            .into_any_element()
    }
}
