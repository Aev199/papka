//! Native cascade menu state and placement. Independent of GPUI.
use std::time::Instant;
use std::{cell::RefCell, collections::HashMap, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Kind { Create, CopyAs, Labels, Staged, Shell(usize), ShellChild(usize, usize) }

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rect { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }

#[derive(Clone)]
pub(crate) struct Open {
    pub kind: Kind,
    pub selected: usize,
    pub opened: Instant,
}

#[derive(Clone, Default)]
pub(crate) struct Cascade {
    pub anchors: Rc<RefCell<HashMap<Kind, Rect>>>,
    pub open: Option<Open>,
    pub nested: Option<Open>,
    pub focused: Option<Kind>,
    pub pending: Option<Kind>,
    pub ticket: u64,
}
impl Cascade {
    pub fn schedule(&mut self, kind: Kind) -> u64 {
        self.ticket = self.ticket.wrapping_add(1);
        self.pending = Some(kind);
        self.ticket
    }
    pub fn leave(&mut self, kind: Kind) {
        if self.pending == Some(kind) { self.pending = None; self.ticket = self.ticket.wrapping_add(1); }
    }
    pub fn show(&mut self, kind: Kind) {
        self.pending = None;
        self.ticket = self.ticket.wrapping_add(1);
        if let Kind::ShellChild(top, _) = kind {
            if self.open.as_ref().is_none_or(|open| open.kind != Kind::Shell(top)) { return; }
            if self.nested.as_ref().is_some_and(|open| open.kind == kind) { return; }
            self.nested = Some(Open { kind, selected: 0, opened: Instant::now() });
            return;
        }
        if self.open.as_ref().is_some_and(|open| open.kind == kind) { return; }
        self.nested = None;
        self.focused = Some(kind);
        self.open = Some(Open { kind, selected: 0, opened: Instant::now() });
    }
    pub fn close_nested(&mut self) {
        self.pending = None;
        self.ticket = self.ticket.wrapping_add(1);
        self.nested = None;
    }
    pub fn close(&mut self) {
        self.nested = None;
        self.pending = None;
        self.ticket = self.ticket.wrapping_add(1);
        self.open = None;
    }
}

/// Resolve lazy shell rows and disabled leading actions the same way for
/// painting and keyboard activation. Never default to a disabled command.
pub(crate) fn focus_index<T>(rows:&[T], current:usize, enabled:impl Fn(&T)->bool) -> Option<usize> {
    if rows.get(current).is_some_and(&enabled) { Some(current) }
    else { rows.iter().position(enabled) }
}

/// Use the actual laid-out parent row, not the original mouse point. Prefer
/// the right side, flip left if required; clamp in a narrow/short viewport.
pub(crate) fn placement(row: Rect, width: f32, height: f32, viewport: (f32, f32)) -> (f32, f32) {
    let margin = 8.;
    let right = row.x + row.w + 4.;
    let left = row.x - width - 4.;
    let x = if right + width <= viewport.0 - margin { right }
        else if left >= margin { left }
        else if viewport.0 - right >= row.x { right } else { left };
    (x.clamp(margin, (viewport.0 - width - margin).max(margin)),
        row.y.clamp(margin, (viewport.1 - height - margin).max(margin)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn submenu_focus_tracks_enabled_rows_after_loading() {
        assert_eq!(focus_index(&[false],0,|v|*v),None);
        assert_eq!(focus_index(&[false,true,true],0,|v|*v),Some(1));
        assert_eq!(focus_index(&[false,true,true],2,|v|*v),Some(2));
        assert_eq!(focus_index(&[true,false],4,|v|*v),Some(0));
    }

    #[test]
    fn flips_and_clamps_near_window_edges() {
        let row = Rect { x: 20., y: 40., w: 290., h: 28. };
        assert_eq!(placement(row, 240., 150., (900., 600.)), (314., 40.));
        let row = Rect { x: 600., y: 570., ..row };
        assert_eq!(placement(row, 240., 150., (900., 600.)), (356., 442.));
        let (x, y) = placement(row, 240., 150., (260., 160.));
        assert!(x >= 8. && y >= 8.);
    }
    #[test]
    fn nested_shell_cascade_requires_its_own_parent() {
        let mut state = Cascade::default();
        state.show(Kind::Shell(1));
        state.show(Kind::ShellChild(2, 0));
        assert!(state.nested.is_none());
        state.show(Kind::ShellChild(1, 0));
        assert_eq!(state.nested.as_ref().unwrap().kind, Kind::ShellChild(1, 0));
        state.close_nested();
        assert_eq!(state.open.as_ref().unwrap().kind, Kind::Shell(1));
        state.show(Kind::ShellChild(1, 2));
        state.show(Kind::Create);
        assert!(state.nested.is_none());
    }
    #[test]
    fn leaving_or_switching_invalidates_delayed_open() {
        let mut state = Cascade::default();
        let old = state.schedule(Kind::Create);
        state.leave(Kind::Create);
        assert_ne!(state.ticket, old);
        let old = state.schedule(Kind::Labels);
        state.show(Kind::Staged);
        assert_ne!(state.ticket, old);
        assert_eq!(state.open.as_ref().unwrap().kind, Kind::Staged);
        state.close();
        assert!(state.open.is_none());
    }
}
