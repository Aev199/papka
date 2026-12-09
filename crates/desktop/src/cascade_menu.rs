//! Native cascade menu state and placement. Independent of GPUI.
use std::time::Instant;
use std::{cell::RefCell, collections::HashMap, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Kind { Create, CopyAs, Labels, Staged }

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
        if self.open.as_ref().is_some_and(|open| open.kind == kind) { return; }
        self.focused = Some(kind);
        self.open = Some(Open { kind, selected: 0, opened: Instant::now() });
    }
    pub fn close(&mut self) {
        self.pending = None;
        self.ticket = self.ticket.wrapping_add(1);
        self.open = None;
    }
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
    fn flips_and_clamps_near_window_edges() {
        let row = Rect { x: 20., y: 40., w: 290., h: 28. };
        assert_eq!(placement(row, 240., 150., (900., 600.)), (314., 40.));
        let row = Rect { x: 600., y: 570., ..row };
        assert_eq!(placement(row, 240., 150., (900., 600.)), (356., 442.));
        let (x, y) = placement(row, 240., 150., (260., 160.));
        assert!(x >= 8. && y >= 8.);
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
