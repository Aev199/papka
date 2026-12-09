//! Paint-only, clipped-name tooltips shared by pointer and keyboard.
//! The measured cell bounds come from actual prepaint, after icon/badge
//! layout. No character-count guesses and no actionable tooltip overlay.
use std::{cell::RefCell, path::{Path, PathBuf}, rc::Rc, time::{Duration, Instant}};
use gpui::{App, Bounds, Pixels, Point, ScrollHandle, Window, px};
use crate::GroupId;

const DWELL: Duration = Duration::from_millis(450);
const FADE: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect { x: f32, y: f32, w: f32, h: f32 }
impl Rect {
    fn from(bounds: Bounds<Pixels>) -> Self {
        Self { x: f32::from(bounds.origin.x), y: f32::from(bounds.origin.y),
            w: f32::from(bounds.size.width), h: f32::from(bounds.size.height) }
    }
    fn intersect(self, other: Self) -> Option<Self> {
        let x = self.x.max(other.x); let y = self.y.max(other.y);
        let w = (self.x+self.w).min(other.x+other.w)-x;
        let h = (self.y+self.h).min(other.y+other.h)-y;
        (w > 1. && h > 1.).then_some(Self{x,y,w,h})
    }
    fn contains(self, point: Point<Pixels>) -> bool {
        let x = f32::from(point.x); let y = f32::from(point.y);
        x >= self.x && x < self.x+self.w && y >= self.y && y < self.y+self.h
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Key { group: GroupId, tab: u64, path: PathBuf }
#[derive(Clone)]
enum Input { Mouse, Keyboard(Key), Idle }
impl Default for Input { fn default() -> Self { Self::Idle } }

#[derive(Clone)]
struct Candidate {
    key: Key,
    name: String,
    rect: Rect,
    text_width: f32,
    vertical: ScrollHandle,
    horizontal: ScrollHandle,
    y: Pixels,
    x: Pixels,
}
impl Candidate {
    fn stationary(&self) -> bool {
        self.vertical.offset().y == self.y && self.horizontal.offset().x == self.x
    }
    fn same_geometry(&self, other: &Self) -> bool {
        self.key == other.key && self.name == other.name
            && self.rect == other.rect && self.text_width == other.text_width
            && self.x == other.x && self.y == other.y
    }
}

#[derive(Default)]
struct State {
    input: Input,
    enabled: bool,
    active: Option<(GroupId,u64)>,
    observed: Option<Candidate>,
    candidate: Option<Candidate>,
    since: Option<Instant>,
}
#[derive(Clone, Default)]
pub(crate) struct NameTips(Rc<RefCell<State>>);

pub(crate) struct Tip {
    pub name: String, pub x: f32, pub y: f32,
    pub width: f32, pub alpha: f32,
}

fn clipped(text: f32, available: f32) -> bool {
    text.is_finite() && available.is_finite() && available > 0. && text > available + 0.5
}

impl NameTips {
    pub fn clear(&self) {
        let mut state = self.0.borrow_mut();
        state.input = Input::Idle; state.observed = None; state.candidate = None; state.since = None;
    }
    pub fn keyboard(&self, group: GroupId, tab: u64, path: PathBuf) {
        self.clear();
        self.0.borrow_mut().input = Input::Keyboard(Key {group,tab,path});
    }
    /// Returns whether switching away from keyboard requires a new frame.
    pub fn mouse(&self) -> bool {
        let mut state = self.0.borrow_mut();
        if matches!(state.input, Input::Mouse) { return false; }
        state.input = Input::Mouse; state.candidate = None; state.since = None; true
    }
    pub fn begin(&self, enabled: bool, active: GroupId, tab: u64, selected: Option<&Path>) {
        let mut state = self.0.borrow_mut();
        state.enabled = enabled;
        state.observed = None;
        let changed = state.active.replace((active,tab)).is_some_and(|old|old!=(active,tab));
        if changed {
            state.candidate=None;state.since=None;
        }
        if !enabled || matches!(&state.input, Input::Keyboard(key) if key.group != active || key.tab != tab || selected != Some(key.path.as_path())) {
            state.input = Input::Idle; state.candidate = None; state.since = None;
        }
    }

    /// Called only for actual name cells within virtualized visible rows.
    pub fn record(&self, group: GroupId, tab: u64, path: &Path, name: &str, bounds: Bounds<Pixels>,
        vertical: &ScrollHandle, horizontal: &ScrollHandle, window: &mut Window, _cx: &mut App) {
        let key = Key{group,tab,path:path.to_path_buf()};
        let mut state = self.0.borrow_mut();
        if !state.enabled { return; }
        let cell = Rect::from(bounds);
        let Some(visible) = cell.intersect(Rect::from(vertical.bounds()))
            .and_then(|r| r.intersect(Rect::from(horizontal.bounds()))) else { return; };
        match &state.input {
            Input::Mouse if visible.contains(window.mouse_position()) => {},
            Input::Keyboard(wanted) if *wanted == key => {},
            _ => return,
        }
        let font = window.text_style().font();
        let run = gpui::TextRun { len: name.len(), font, color: gpui::black(), background_color: None,
            underline: None, strikethrough: None, letter_spacing: None };
        let width = window.text_system().shape_line(name.to_string().into(), px(crate::ui_tokens::BODY_TEXT), &[run], None).width / px(1.);
        if !clipped(width, cell.w) { return; }
        state.observed = Some(Candidate{key,name:name.to_string(),rect:visible,text_width:width,
            vertical:vertical.clone(),horizontal:horizontal.clone(),y:vertical.offset().y,x:horizontal.offset().x});
    }

    /// Runs after the file pane has laid out. Replacing a target or scrolling
    /// restarts dwell; offscreen rows cannot leave a stale tooltip behind.
    pub fn finish(&self, window: &mut Window) {
        let now = Instant::now();
        let mut state = self.0.borrow_mut();
        let observed = state.observed.take();
        let changed = match (&state.candidate,&observed) {
            (Some(old),Some(new)) => !old.same_geometry(new),
            (None,None) => false,
            _ => true,
        };
        if changed { state.since = observed.as_ref().map(|_|now); }
        state.candidate = observed;
        let pending = state.since.is_some_and(|at| now.saturating_duration_since(at) <= DWELL + FADE + Duration::from_millis(20));
        if changed || pending { window.request_animation_frame(); }
    }

    pub fn tip(&self, window: &Window) -> Option<Tip> {
        let state = self.0.borrow();
        if !state.enabled { return None; }
        let candidate = state.candidate.as_ref()?;
        if !candidate.stationary() { return None; }
        if matches!(state.input, Input::Mouse) && !candidate.rect.contains(window.mouse_position()) { return None; }
        let elapsed = state.since?.elapsed().checked_sub(DWELL)?;
        let alpha = if crate::theme::animations() { (elapsed.as_secs_f32()/FADE.as_secs_f32()).clamp(0.,1.) } else { 1. };
        let viewport = window.viewport_size();
        let width = (candidate.text_width+18.).min((f32::from(viewport.width)-16.).max(1.));
        Some(Tip { name:candidate.name.clone(), x:candidate.rect.x,
            y:candidate.rect.y+candidate.rect.h+3., width, alpha })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_measured_overflow_triggers_tip() {
        assert!(!clipped(70.,100.));
        assert!(!clipped(100.,100.));
        assert!(!clipped(100.2,100.));
        assert!(clipped(101.,100.));
        assert!(!clipped(f32::NAN,100.));
        assert!(!clipped(100.,0.));
    }
    #[test]
    fn offscreen_name_has_no_anchor() {
        let r = Rect{x:10.,y:100.,w:100.,h:18.};
        assert!(r.intersect(Rect{x:0.,y:0.,w:200.,h:80.}).is_none());
        assert_eq!(r.intersect(Rect{x:0.,y:0.,w:80.,h:150.}).unwrap().w,70.);
    }
    #[test]
    fn keyboard_target_is_invalidated_on_tab_or_selection_change() {
        let tips = NameTips::default();
        let path = PathBuf::from("a");
        tips.keyboard(GroupId(1),10,path.clone());
        tips.begin(true,GroupId(1),11,Some(&path));
        assert!(matches!(tips.0.borrow().input,Input::Idle));
        tips.keyboard(GroupId(1),11,path.clone());
        tips.begin(true,GroupId(1),11,None);
        assert!(matches!(tips.0.borrow().input,Input::Idle));
    }
}
