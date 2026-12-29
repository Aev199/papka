//! Explorer's own commands for the chosen files — "Open with", "Send to",
//! archivers, "Properties" and whatever is installed on the computer —
//! listed in Papka's context menu, below its own commands.

use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use filemanager_core::shell_items::Item;
use gpui::{Context, ElementId, SharedString, Stateful, Div, div, prelude::*, px};
use gpui_component::tooltip::Tooltip;

use crate::{ContextMenu, Explorer};
use crate::cascade_menu::Kind as CascadeKind;
use crate::menu_keyboard::MenuRow;
use crate::theme::*;
use crate::view::small_icon;

/// RAII guard for a Windows Shell `IContextMenu` session held on the STA worker.
/// Dropping the last `Arc<ShellToken>` sends a non-blocking `release_if(id)`.
#[derive(Debug)]
pub(crate) struct ShellToken(u64);

impl ShellToken {
    pub(crate) fn new(id: u64) -> Self { Self(id) }
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn id(&self) -> u64 { self.0 }
}

impl Drop for ShellToken {
    fn drop(&mut self) {
        #[cfg(windows)]
        if self.0 != 0 {
            filemanager_core::shell_menu::release_if(self.0);
        }
    }
}

/// The Explorer part of an open context menu.
#[derive(Clone, Default)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) enum ShellActions {
    /// Not for this menu (a tab, a place, a file inside an archive).
    #[default]
    None,
    /// Read on request: asking Explorer about a network file can take
    /// seconds, and the menu must not wait for that every time.
    Offer(Vec<PathBuf>),
    Loading(Vec<PathBuf>),
    Ready {
        token: Arc<ShellToken>,
        paths: Vec<PathBuf>,
        items: Vec<Item>,
        loading: std::collections::HashSet<(usize, Option<usize>)>,
    },
    Failed(String),
}

/// Reading Explorer's menu took long once (many shell extensions): from then
/// on, in this run, it is read only when asked for, as on network folders.
#[cfg(windows)]
static SLOW: AtomicBool = AtomicBool::new(false);
/// Longer than this and the menu is treated as slow.
#[cfg_attr(not(windows), allow(dead_code))]
const SLOW_LOAD: Duration = Duration::from_millis(500);

/// Whether a load that took `took` makes the menu "read on request".
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn too_slow(took: Duration) -> bool { took > SLOW_LOAD }

/// The files Explorer is asked about: the selection when the clicked item
/// belongs to it and it lies in one folder, otherwise the item alone.
pub(crate) fn menu_paths(clicked: &Path, selection: &[PathBuf]) -> Vec<PathBuf> {
    let together = selection.iter().any(|path| path == clicked)
        && selection.iter().all(|path| path.parent() == clicked.parent());
    if together { selection.to_vec() } else { vec![clicked.to_path_buf()] }
}

/// A menu to look at where there is no Explorer (Linux screenshots).
#[cfg(not(windows))]
fn sample() -> Vec<Item> {
    vec![
        Item::command("Изменить", 1),
        Item::submenu("Открыть с помощью", vec![Item::command("Блокнот", 2), Item::command("Microsoft Excel", 3), Item::separator(),
            Item::command("Выбрать другое приложение", 4)]),
        Item::submenu("7-Zip", vec![Item::command("Добавить к архиву…", 5), Item::command("Сжать и отправить по e-mail…", 6)]),
        Item::separator(),
        Item::submenu("Отправить", vec![Item::command("Рабочий стол (создать ярлык)", 7), Item::command("Сжатая ZIP-папка", 8)]),
        Item::separator(),
        Item::command("Создать ярлык", 9),
        Item { enabled: false, ..Item::command("Восстановить прежнюю версию", 10) },
        Item::command("Свойства", 11),
    ]
}

impl Explorer {
    /// What the menu of `clicked` starts with in its Explorer part.
    pub(crate) fn shell_actions_for(&self, clicked: &Path) -> ShellActions {
        if filemanager_core::archive::is_inside(clicked) { return ShellActions::None; }
        let paths = menu_paths(clicked, &self.selection());
        #[cfg(windows)]
        {
            if self.hwnd.is_none() { return ShellActions::None; }
            if filemanager_core::path_utils::is_network_path(clicked) || SLOW.load(Ordering::Relaxed) { ShellActions::Offer(paths) }
            else { ShellActions::Loading(paths) }
        }
        #[cfg(not(windows))]
        {
            if std::env::var_os("PAPKA_SAMPLE_SHELL_MENU").is_some() {
                ShellActions::Ready { token: Arc::new(ShellToken::new(0)), paths, items: sample(), loading: Default::default() }
            } else {
                ShellActions::None
            }
        }
    }

    /// Asks Explorer for the commands once the menu is on screen. The
    /// answer goes to the menu that asked, if it is still the open one.
    pub(crate) fn load_shell_actions(&mut self, serial: u64, cx: &mut Context<Self>) {
        let Some(menu) = self.context_menu.as_mut().filter(|menu| menu.serial == serial) else { return };
        let paths = match std::mem::take(&mut menu.shell) {
            ShellActions::Offer(paths) | ShellActions::Loading(paths) => paths,
            other => { menu.shell = other; return; }
        };
        if menu.keyboard.focused.as_deref() == Some("shell-offer") {
            menu.keyboard.focused = Some("shell-toggle".into());
        }
        menu.keyboard.invalidate();
        menu.shell = ShellActions::Loading(paths.clone());
        cx.notify();
        #[cfg(windows)]
        {
            let Some(hwnd) = self.hwnd else { return };
            cx.spawn(async move |this, cx| {
                // Papka's own commands are drawn first; Explorer's handlers
                // load on the dedicated Shell STA worker without blocking UI.
                cx.background_executor().timer(std::time::Duration::from_millis(80)).await;
                let wanted = this.update(cx, |this, _| this.context_menu.as_ref().is_some_and(|menu| menu.serial == serial)).unwrap_or(false);
                if !wanted { return; }
                let paths_for_load = paths.clone();
                let (result, took) = cx.background_spawn(async move {
                    let started = std::time::Instant::now();
                    let result = filemanager_core::shell_menu::load(hwnd, &paths_for_load, false);
                    (result, started.elapsed())
                }).await;
                let interrupted = matches!(&result, Err(error) if error.kind() == std::io::ErrorKind::Interrupted);
                if !interrupted && too_slow(took) { SLOW.store(true, Ordering::Relaxed); }
                let ready = result.map(|(token, items)| (Arc::new(ShellToken::new(token)), items));
                let _ = this.update(cx, |this, cx| {
                    let Some(menu) = this.context_menu.as_mut().filter(|menu| menu.serial == serial) else {
                        return;
                    };
                    menu.keyboard.invalidate();
                    menu.shell = match ready {
                        Ok((token, items)) => ShellActions::Ready { token, paths, items, loading: Default::default() },
                        Err(error) => ShellActions::Failed(error.to_string()),
                    };
                    cx.notify();
                });
            }).detach();
        }
    }

    /// Unfolds or folds a submenu of the Explorer part; `path` is its index
    /// at the top and, for one inside it, its index there. A submenu not
    /// read yet is read now: only what the user opens costs time.
    pub(crate) fn expand_shell_cascade(&mut self, serial: u64, path: (usize, Option<usize>), cx: &mut Context<Self>) {
        let Some(crate::ContextMenu { shell: ShellActions::Ready { loading, items, token, .. }, .. }) =
            self.context_menu.as_mut().filter(|menu| menu.serial == serial) else { return };
        if loading.contains(&path) { return; }
        let (top, inner) = path;
        let item = match inner {
            None => items.get_mut(top),
            Some(inner) => items.get_mut(top).and_then(|item| item.children.get_mut(inner)),
        };
        let Some(number) = item.filter(|item| item.children.is_empty()).and_then(|item| item.submenu) else { cx.notify(); return };
        let token = token.clone();
        loading.insert(path);
        cx.notify();
        #[cfg(windows)]
        cx.spawn(async move |this, cx| {
            let token_for_expand = token.clone();
            let id = token_for_expand.id();
            let result = cx.background_spawn(async move {
                let result = filemanager_core::shell_menu::expand(id, number);
                drop(token_for_expand);
                result
            }).await;
            let _ = this.update(cx, |this, cx| {
                let Some(crate::ContextMenu { shell: ShellActions::Ready { items, loading, token: active, .. }, .. }) =
                    this.context_menu.as_mut().filter(|menu| menu.serial == serial) else { return };
                if active.id() != token.id() { return; }
                loading.remove(&path);
                let item = match inner {
                    None => items.get_mut(top),
                    Some(inner) => items.get_mut(top).and_then(|item| item.children.get_mut(inner)),
                };
                match (item, result) {
                    (Some(item), Ok(children)) => {
                        item.submenu = None;
                        item.children = if children.is_empty() { vec![Item { enabled: false, ..Item::command("Пусто", u32::MAX) }] } else { children };
                    }
                    (Some(item), Err(error)) => {
                        item.submenu = None;
                        item.children = vec![Item { enabled: false, ..Item::command("Не удалось прочитать", u32::MAX) }];
                        this.status = format!("Подменю Проводника не прочитано: {error}");
                    }
                    _ => {}
                }
                cx.notify();
            });
        }).detach();
        #[cfg(not(windows))]
        let _ = (number, token);
    }

    /// Runs a command of the Explorer part. Windows does the work, past
    /// Papka's journal and Ctrl+Z, as when chosen in Explorer itself.
    pub(crate) fn run_shell_action(&mut self, token: Arc<ShellToken>, command: u32, label: String, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.context_menu = None;
        cx.notify();
        #[cfg(windows)]
        {
            // Run on the dedicated Shell STA worker outside the UI thread and
            // keep `token` alive until invoke finishes.
            cx.spawn(async move |this, cx| {
                let id = token.id();
                let result = cx.background_spawn(async move {
                    let result = filemanager_core::shell_menu::invoke(id, command);
                    drop(token);
                    result
                }).await;
                let _ = this.update(cx, |this, cx| {
                    match result {
                        Ok(()) => for path in &paths { this.refresh_parent_of(path, cx); },
                        Err(error) => this.status = format!("«{label}» не выполнено: {error}"),
                    }
                    cx.notify();
                });
            }).detach();
        }
        #[cfg(not(windows))]
        {
            let _ = (token, command, paths);
            self.status = format!("«{label}» есть только в Windows");
        }
    }

    fn shell_row(id: impl Into<ElementId>, label: &str, enabled: bool, indent: f32, checked: bool, submenu: Option<bool>) -> Stateful<Div> {
        let label: SharedString = label.to_string().into();
        let tip = label.clone();
        div().id(id).h(px(28.)).flex_none().pl(px(8. + indent)).pr_2().flex().items_center().gap_2().rounded(px(4.))
            .text_size(px(13.)).text_color(rgb(if enabled { TEXT } else { TEXT_DIM }))
            .when(enabled, |row| row.cursor_pointer().hover(|style| style.bg(rgb(HOVER))))
            .when(tip.chars().nth(22).is_some(), |row| row.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)))
            .child(div().w(px(16.)).flex_none().flex().justify_center()
                .when(checked, |slot| slot.child(small_icon("fm/check.svg", TEXT_MUTED))))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .when_some(submenu, |row, open| row.child(small_icon(if open { "fm/chevron-down.svg" } else { "fm/chevron-right.svg" }, TEXT_DIM)))
    }

    /// The Explorer part of the menu, appended to Papka's own commands.
    pub(crate) fn shell_section(&self, mut list: Stateful<Div>, menu: &ContextMenu, cx: &mut Context<Self>) -> Stateful<Div> {
        let serial = menu.serial;
        let shell = &menu.shell;
        let filtering = menu.keyboard.filter_active();
        let caption = |text: &'static str| div().h(px(22.)).flex_none().px_2().flex().items_center()
            .text_size(px(11.)).text_color(rgb(TEXT_DIM)).child(text);
        let rule = || div().mx_2().my_1().flex_none().h(px(1.)).bg(rgb(BORDER));
        match shell {
            ShellActions::None => {}
            ShellActions::Offer(_) => {
                if !filtering || menu.keyboard.accepts("Действия Проводника…") {
                    if !filtering { list = list.child(rule()); }
                    list = list.child(Self::shell_row("shell-offer", "Действия Проводника…", true, 0., false, Some(false))
                        .tooltip(|window, cx| Tooltip::new("Сетевая папка: Проводник отвечает не сразу, поэтому его действия читаются по щелчку").build(window, cx))
                        .menu_action(menu, "shell-offer", true, None, cx, move |this, _, _, cx| {
                            if let Some(m) = this.context_menu.as_mut().filter(|m|m.serial == serial) {
                                m.keyboard.shell_expanded = true;
                                m.keyboard.clear_filter();
                            }
                            this.load_shell_actions(serial, cx);
                        }));
                }
            }
            ShellActions::Loading(_) => {
                if !filtering { list = list.child(rule()).child(caption("Проводник: действия загружаются…")); }
            }
            ShellActions::Failed(error) => {
                if !filtering {
                    let error = error.clone();
                    list = list.child(rule()).child(div().id("shell-failed").h(px(22.)).flex_none().px_2().flex().items_center()
                        .text_size(px(11.)).text_color(rgb(TEXT_DIM)).child("Проводник: действия недоступны")
                        .tooltip(move |window, cx| Tooltip::new(error.clone()).build(window, cx)));
                }
            }
            ShellActions::Ready { items, .. } if items.is_empty() => {}
            ShellActions::Ready { token, paths, items, .. } => {
                if !filtering {
                    let expanded = menu.keyboard.shell_expanded;
                    list = list.child(rule()).child(
                        Self::shell_row("shell-toggle", "Действия Проводника", true, 0., false, Some(expanded))
                            .menu_action(menu, "shell-toggle", true, None, cx, move |this, _, _, cx| {
                                let Some(m) = this.context_menu.as_mut().filter(|m|m.serial == serial) else { return };
                                m.cascade.close();
                                m.cascade.focused = None;
                                m.keyboard.shell_expanded = !m.keyboard.shell_expanded;
                                m.keyboard.focused = Some("shell-toggle".into());
                                m.keyboard.invalidate();
                                cx.notify();
                            }));
                    if !expanded { return list; }
                }
                let matches_item = |item: &Item| -> bool {
                    if !filtering { return true; }
                    if item.separator { return false; }
                    menu.keyboard.accepts(&item.label)
                        || item.children.iter().any(|child| {
                            let folds = !child.children.is_empty() || child.submenu.is_some();
                            !child.separator && child.enabled && (folds || child.command.is_some())
                                && menu.keyboard.accepts(&child.label)
                        })
                };
                if filtering && !items.iter().any(matches_item) { return list; }
                if filtering { list = list.child(caption("Проводник")); }
                let token_id = token.id();
                for (index, item) in items.iter().enumerate() {
                    if item.separator {
                        if !filtering { list = list.child(rule()); }
                        continue;
                    }
                    if !matches_item(item) { continue; }
                    if !item.children.is_empty() || item.submenu.is_some() {
                        list = list.child(Self::cascade_trigger(menu, CascadeKind::Shell(index), ("shell-cascade", index),
                            "fm/command.svg", item.label.clone(), item.enabled, cx));
                    } else {
                        let (command, label, paths, token) = (item.command, item.label.clone(), paths.clone(), token.clone());
                        list = list.child(Self::shell_row(("shell", index), &item.label, item.enabled && command.is_some(), 0., item.checked, None)
                            .when_some(command.filter(|_| item.enabled), |row, command| row.menu_action(menu, format!("shell-{token_id}-{index}"), true, None, cx, move |this, _, _, cx| {
                                if this.context_menu.as_ref().is_some_and(|menu| menu.serial == serial
                                    && matches!(&menu.shell, ShellActions::Ready { token: active, .. } if active.id() == token_id)) {
                                    this.run_shell_action(token.clone(), command, label.clone(), paths.clone(), cx);
                                }
                            })));
                    }
                }
            }
        }
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_menu_is_read_on_request_afterwards() {
        assert!(!too_slow(Duration::from_millis(120)));
        assert!(too_slow(Duration::from_millis(900)));
    }

    #[test]
    fn explorer_is_asked_about_the_selection_only_when_the_click_is_in_it() {
        let (a, b, elsewhere) = (PathBuf::from("d/a.txt"), PathBuf::from("d/b.txt"), PathBuf::from("e/c.txt"));
        assert_eq!(menu_paths(&a, &[a.clone(), b.clone()]), vec![a.clone(), b.clone()]);
        assert_eq!(menu_paths(&a, &[b.clone()]), vec![a.clone()], "clicked outside the selection");
        assert_eq!(menu_paths(&a, &[]), vec![a.clone()]);
        // Search results from several folders: Explorer builds a menu for one folder.
        assert_eq!(menu_paths(&a, &[a.clone(), elsewhere]), vec![a]);
    }
}
