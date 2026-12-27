//! A single action per context-menu row, shared by keyboard and mouse.
use std::{cell::{Cell, RefCell}, collections::HashMap, rc::Rc};
use gpui::{prelude::*, px, ClickEvent, Context, Div, ScrollHandle, Stateful, Window};
use crate::{ContextMenu, Explorer, cascade_menu::{Kind, Rect}};
use crate::theme::*;
use gpui_component::ElementExt;

type Action = Rc<dyn Fn(&mut Explorer, bool, &mut Window, &mut Context<Explorer>)>;

#[derive(Clone)]
pub(crate) struct Row {
    pub key: String,
    pub kind: Option<Kind>,
    bounds: Rc<Cell<Option<Rect>>>,
    action: Action,
}
impl Row {
    pub fn invoke(&self, explorer: &mut Explorer, control: bool, window: &mut Window, cx: &mut Context<Explorer>) {
        (self.action)(explorer, control, window, cx);
    }
}

#[derive(Clone)]
pub(crate) struct Keyboard {
    rows: Rc<RefCell<Vec<Row>>>,
    pub focused: Option<String>,
    pub filter: String,
    pub scroll: ScrollHandle,
    child_scrolls: Rc<RefCell<HashMap<Kind, ScrollHandle>>>,
}

impl Default for Keyboard {
    fn default() -> Self {
        Self {
            rows: Default::default(),
            focused: None,
            filter: String::new(),
            scroll: ScrollHandle::new(),
            child_scrolls: Default::default(),
        }
    }
}

/// Case-insensitive multi-word match with automatic English-QWERTY to Russian
/// layout fallback (e.g. typing "rjg" matches "Копировать").
pub(crate) fn matches_filter(text: &str, query: &str) -> bool {
    let query = query.trim();
    if query.is_empty() { return true; }
    let haystack = text.to_lowercase();
    query.split_whitespace().all(|word| {
        let lower = word.to_lowercase();
        haystack.contains(&lower)
            || haystack.contains(&filemanager_core::interface::to_russian_layout(&lower))
    })
}

fn next_index(count: usize, current: Option<usize>, direction: isize) -> Option<usize> {
    if count == 0 { return None; }
    Some(match current {
        Some(index) if direction < 0 => (index + count - 1) % count,
        Some(index) => (index + 1) % count,
        None if direction < 0 => count - 1,
        None => 0,
    })
}

impl Keyboard {
    pub fn begin_render(&self) { self.rows.borrow_mut().clear(); }
    pub fn filter_active(&self) -> bool { !self.filter.is_empty() }
    pub fn accepts(&self, text: &str) -> bool { matches_filter(text, &self.filter) }
    pub fn row_count(&self) -> usize { self.rows.borrow().len() }
    pub fn push_filter(&mut self, text: &str) -> bool {
        if self.filter.chars().count() >= 64 { return false; }
        let mut added = false;
        for ch in text.chars() {
            if !ch.is_control() && self.filter.chars().count() < 64 {
                self.filter.push(ch);
                added = true;
            }
        }
        if added {
            self.focused = None;
            self.scroll.set_offset(Default::default());
        }
        added
    }
    pub fn pop_filter(&mut self) -> bool {
        if self.filter.pop().is_some() {
            self.focused = None;
            self.scroll.set_offset(Default::default());
            true
        } else {
            false
        }
    }
    pub fn clear_filter(&mut self) -> bool {
        if self.filter.is_empty() { return false; }
        self.filter.clear();
        self.focused = None;
        self.scroll.set_offset(Default::default());
        true
    }
    pub fn child_scroll(&self, kind: Kind) -> ScrollHandle {
        self.child_scrolls.borrow_mut().entry(kind).or_insert_with(ScrollHandle::new).clone()
    }
    pub fn choose(&self, direction: isize) -> Option<Row> {
        let rows = self.rows.borrow();
        let current = self.focused.as_ref().and_then(|key| rows.iter().position(|row| &row.key == key));
        rows.get(next_index(rows.len(), current, direction)?).cloned()
    }
    pub fn edge(&self, last: bool) -> Option<Row> {
        let rows = self.rows.borrow();
        if last { rows.last() } else { rows.first() }.cloned()
    }
    pub fn selected(&self) -> Option<Row> {
        let rows = self.rows.borrow();
        match &self.focused {
            Some(key) => rows.iter().find(|row| &row.key == key).cloned().or_else(|| rows.first().cloned()),
            None => rows.first().cloned(),
        }
    }
    pub fn reveal(&self, row: &Row) {
        let Some(bounds) = row.bounds.get() else { return };
        let viewport = self.scroll.bounds();
        let top = f32::from(viewport.origin.y);
        let bottom = top + f32::from(viewport.size.height);
        let delta = if bounds.y < top { top - bounds.y }
            else if bounds.y + bounds.h > bottom { bottom - bounds.y - bounds.h } else { 0. };
        if delta.abs() > 0.5 {
            let offset = self.scroll.offset();
            self.scroll.set_offset(gpui::point(offset.x, px((f32::from(offset.y) + delta).min(0.))));
        }
    }
}

pub(crate) trait MenuRow: Sized {
    fn menu_action(self, menu: &ContextMenu, key: impl Into<String>, enabled: bool, kind: Option<Kind>,
        cx: &mut Context<Explorer>, action: impl Fn(&mut Explorer, bool, &mut Window, &mut Context<Explorer>) + 'static) -> Self;
}

impl MenuRow for Stateful<Div> {
    fn menu_action(self, menu: &ContextMenu, key: impl Into<String>, enabled: bool, kind: Option<Kind>,
        cx: &mut Context<Explorer>, action: impl Fn(&mut Explorer, bool, &mut Window, &mut Context<Explorer>) + 'static) -> Self {
        if !enabled { return self; }
        let key = key.into();
        let action: Action = Rc::new(action);
        let bounds = Rc::new(Cell::new(None));
        let row = Row { key: key.clone(), kind, bounds: bounds.clone(), action: action.clone() };
        let first = {
            let mut rows = menu.keyboard.rows.borrow_mut();
            rows.push(row);
            rows.len() == 1
        };
        let chosen = menu.keyboard.focused.as_ref() == Some(&key)
            || (menu.keyboard.filter_active() && menu.keyboard.focused.is_none() && first);
        let serial = menu.serial;
        let hover_key = key.clone();
        let anchors = menu.cascade.anchors.clone();
        self.when(chosen, |row| row.bg(rgb(HOVER)))
            .when(chosen && menu.cascade.open.is_none(), crate::view::mark_menu_target)
            .on_prepaint(move |rect, _, _| {
                let rect = Rect { x: f32::from(rect.origin.x), y: f32::from(rect.origin.y),
                    w: f32::from(rect.size.width), h: f32::from(rect.size.height) };
                bounds.set(Some(rect));
                if let Some(kind) = kind { anchors.borrow_mut().insert(kind, rect); }
            })
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                let Some(menu) = this.context_menu.as_mut().filter(|menu| menu.serial == serial) else { return };
                if menu.keyboard.focused.as_ref() != Some(&hover_key) {
                    menu.keyboard.focused = Some(hover_key.clone());
                    if kind.is_none() { menu.cascade.close(); menu.cascade.focused = None; }
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if !this.context_menu.as_ref().is_some_and(|menu| menu.serial == serial
                    && menu.keyboard.rows.borrow().iter().any(|row| row.key == key && Rc::ptr_eq(&row.action, &action))) { return; }
                cx.stop_propagation();
                action(this, event.modifiers().control, window, cx);
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arrow_focus_wraps_and_empty_menu_is_safe() {
        assert_eq!(next_index(0, None, 1), None);
        assert_eq!(next_index(4, None, 1), Some(0));
        assert_eq!(next_index(4, None, -1), Some(3));
        assert_eq!(next_index(4, Some(3), 1), Some(0));
        assert_eq!(next_index(4, Some(0), -1), Some(3));
    }
    #[test]
    fn context_menu_filter_matches_case_multiword_and_qwerty_layout() {
        assert!(matches_filter("Копировать путь", ""));
        assert!(matches_filter("Копировать путь", "  "));
        assert!(matches_filter("Копировать путь", "путь"));
        assert!(matches_filter("Копировать путь", "коп пут"));
        assert!(matches_filter("Копировать путь", "rjg"));
        assert!(matches_filter("Свойства", "cdjq"));
        assert!(!matches_filter("Удалить в Корзину", "свойства"));
    }
}
