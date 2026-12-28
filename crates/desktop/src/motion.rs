//! Short animations that say what just happened. Each runs only for its
//! fraction of a second: while one does, the window asks for the next frame
//! (`Motion::wants_frame`); otherwise nothing is redrawn.
//!
//! - new items (copied, moved, created, extracted) light up and fade;
//! - a folder held under dragged files fills up until it opens;
//! - the copy progress bar glides to each new value;
//! - a new tab widens into place, a closed one narrows away;
//! - a folder's contents come in from the side the user went.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use filemanager_core::panes::GroupId;

/// How long a new item stays lit.
pub(crate) const FLASH: Duration = Duration::from_millis(900);
/// A new item that has not come on screen by then is not waited for.
const FLASH_WAIT: Duration = Duration::from_secs(10);
pub(crate) const TAB_OPEN: Duration = Duration::from_millis(160);
pub(crate) const TAB_CLOSE: Duration = Duration::from_millis(140);
/// Time constant of the progress bar's glide.
const PROGRESS_TAU: f32 = 0.1;
/// How far a folder's contents travel when they come in.
pub(crate) const SLIDE: f32 = 5.;

/// Strength of a new item's light `elapsed` after it came on screen: from
/// full to nothing, fading faster at first.
pub(crate) fn flash_strength(elapsed: Duration) -> Option<f32> {
    if !crate::theme::animations() { return None; }
    let t = elapsed.as_secs_f32() / crate::motion_policy::diagnostic_span(FLASH).as_secs_f32();
    (t < 1.).then(|| (1. - t) * (1. - t))
}

pub(crate) use crate::motion_policy::{ease_out, ease_out_fraction, smoothstep, ITEM_REFLOW, TRANSIENT_MS, DISCLOSURE_MS};

/// The bar's next value on the way from `shown` to `real` after `dt` s.
pub(crate) fn glide(shown: f32, real: f32, dt: f32) -> f32 {
    if (real - shown).abs() < 0.002 || real < shown { return real; }
    shown + (real - shown) * (1. - (-dt / (PROGRESS_TAU*crate::motion_policy::diagnostic_span(Duration::from_secs(1)).as_secs_f32())).exp())
}

/// Which way a pane went from `old` to `new`: +1 into a subfolder, -1 out
/// to a parent, 0 elsewhere.
pub(crate) fn direction(old: &Path, new: &Path) -> f32 {
    if new != old && new.starts_with(old) { 1. }
    else if new != old && old.starts_with(new) { -1. }
    else { 0. }
}

/// What a light on an item says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Flash {
    /// Made here: copied, moved, created, renamed, extracted.
    New,
    /// Changed by another program or person while on screen.
    Changed,
    /// The folder the pane just came out of.
    Left,
    /// Where a search hit, a feed entry or «Показать в папке» led.
    Found,
    /// An item a transfer or rename could not finish.
    Failed,
}

/// How a new item is looked up: Windows names ignore letter case, and the
/// pane's spelling of a folder may differ from the one a copy reports.
fn flash_key(path: &Path) -> String {
    let path = filemanager_core::path_utils::normalize_extended_path(path);
    let text = path.to_string_lossy();
    if cfg!(windows) { text.to_lowercase() } else { text.into_owned() }
}

#[derive(Default)]
pub(crate) struct Motion {
    pub(crate) lab: crate::motion_lab::Lab,
    pub(crate) surfaces: crate::popup_motion::Surfaces,
    pub(crate) layout: crate::layout_motion::LayoutMotion,
    pub(crate) tab_reorder: crate::tab_reorder::TabReorder,
    pub(crate) grids: HashMap<GroupId, crate::grid_motion::GridMotion>,
    pub(crate) rows: HashMap<(GroupId,PathBuf),crate::row_motion::RowMotion>,
    /// At most one in-place rename is submitted at a time.
    pub(crate) renamed: Option<(PathBuf, PathBuf)>,
    pub(crate) lists: HashMap<(GroupId,PathBuf),crate::list_motion::ListMotion>,
    pub(crate) docks: HashMap<GroupId,crate::dock_motion::DockMotion>,
    pub(crate) content: HashMap<GroupId, ContentChange>,
    pub(crate) modes: HashMap<GroupId,crate::mode_motion::PaneMotion>,
    /// Identity of the tab whose visual state is retained in each pane.
    pub(crate) tab_scopes: HashMap<GroupId,u64>,
    pub(crate) spatial: HashMap<GroupId,crate::spatial_motion::SpatialMotion>,
    pub(crate) column_reveals: HashMap<GroupId,crate::column_reveal::Reveal>,
    pub(crate) column_presence: HashMap<GroupId,crate::column_reveal::Presence>,
    /// New items and when each came on screen (`None`: not drawn yet).
    flashes: RefCell<HashMap<String, (Flash, Instant, Option<Instant>)>>,
    opened_tab: Option<(GroupId, usize, Instant)>,
    /// A closed tab's place: its pane, position and width.
    closed_tab: Option<(GroupId, usize, f32, Instant)>,
    /// Keep the next close button under the pointer until it leaves the strip.
    pub(crate) close_slot: Option<(GroupId, usize, u64, f32)>,
    /// Tab widths drawn last, per pane: a closed tab narrows from its own.
    /// How many tabs each pane's strip had when last drawn: the layout the
    /// strip's scroll handle keeps is of those.
    tabs_drawn: RefCell<HashMap<GroupId, usize>>,
    /// The progress bar as drawn, and when.
    progress: Option<(f32, Instant)>,
    /// Entrance clocks belong to the pane, not a temporary list element.
    entrances: HashMap<GroupId, Entrance>,
    /// The active tab's line per pane: drawn x and width, their target, and
    /// when it was last drawn.
    pub(crate) tab_lines: Rc<RefCell<HashMap<GroupId, TabLine>>>,
    /// Pictures (thumbnails, the details panel's) and when each arrived.
    pictures: RefCell<HashMap<String, Instant>>,
    /// Set while drawing when something decided only then (the tab line's
    /// new place) still moves: the window asks for one more frame.
    pub(crate) late_frame: Rc<std::cell::Cell<bool>>,
    /// Keyboard selection in the thumbnail grid.
    pub(crate) tile_plate: crate::tile_selection::Selection,
    plate: Option<RowSlide>,
    #[cfg(all(test,target_os="linux"))]
    pub(crate) plate_elapsed: Option<Duration>,
}

pub(crate) const LIST_APPEAR: Duration = Duration::from_millis(140);

// One pose for all rows, including those built lazily by uniform_list.
struct RowSlide {
    group: GroupId,
    folder: PathBuf,
    from: f32,
    to: usize,
    started: Instant,
    drawn: Instant,
    at: f32,
    following: bool,
}

struct Entrance {
    folder: PathBuf,
    mode: char,
    way: f32,
    from: f32,
    started: Option<Instant>,
}

/// Coverage of the row's text band by a selection at fractional row `at`.
/// Both the row being left and the arriving row use this same clock.
pub(crate) fn plate_ink(at: f32, row: usize) -> f32 {
    let row = row as f32;
    let covered = ((at + 1.).min(row + 0.8) - at.max(row + 0.2)).max(0.) / 0.6;
    let t = covered.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// Where tab `index` lies in its strip (x from the strip's left, width),
/// by the layout of the last frame that the strip's scroll handle keeps.
pub(crate) fn tab_place(scroll: &gpui::ScrollHandle, index: usize) -> Option<(f32, f32)> {
    let first = scroll.bounds_for_item(0)?;
    let tab = scroll.bounds_for_item(index)?;
    // The strip's padding is 4 px.
    Some((f32::from(tab.origin.x - first.origin.x) + 4., f32::from(tab.size.width)))
}

/// The scroll offset is not included in the slot's stored bounds.
pub(crate) fn tab_fully_visible(scroll: &gpui::ScrollHandle, index: usize) -> bool {
    let strip = scroll.bounds();
    let offset = scroll.offset().x;
    scroll.bounds_for_item(index).is_some_and(|slot|
        slot.left() + offset >= strip.left() && slot.right() + offset <= strip.right())
}

/// Whether `group`'s line has to move toward (x, width): after layout, a
/// renamed or added tab can shift it with nothing else being redrawn.
pub(crate) fn line_behind(lines: &RefCell<HashMap<GroupId, TabLine>>, group: GroupId, x: f32, width: f32) -> bool {
    lines.borrow().get(&group).is_some_and(|line| (line.target_x - x).abs() >= 0.5 || (line.target_width - width).abs() >= 0.5)
}

#[derive(Clone, Copy)]
pub(crate) struct TabLine {
    x: f32,
    width: f32,
    target_x: f32,
    target_width: f32,
    drawn: Instant,
}

/// How long a picture takes to come in.
pub(crate) const PICTURE_IN: Duration = Duration::from_millis(160);
// Keep the selection separate from picture and overlay timings.
pub(crate) const PLATE: Duration = crate::motion_policy::ROW_SELECTION;
/// Time constant of the tab line's glide.
const LINE_TAU: f32 = 0.045;

// Snap on the last scheduled frame. A subpixel remainder must not
// change the indicator when an unrelated repaint happens later.
fn tab_step(from: f32, to: f32, blend: f32) -> f32 {
    let next = from + (to - from) * blend;
    if (to - next).abs() < 0.5 { to } else { next }
}

#[test]
fn tab_indicator_finishes_on_the_last_scheduled_frame() {
    assert_eq!(tab_step(9., 10., 0.6), 10.);
    assert_eq!(tab_step(11., 10., 0.6), 10.);
    assert_eq!(tab_step(0., 10., 0.25), 2.5);
}

/// One transition per pane. Only the destination owns controls and focus.
pub(crate) struct ContentChange {
    tab: u64,
    folder: PathBuf,
    direction: f32,
    started: Option<Instant>,
    rows: Vec<crate::spatial_motion::Ghost>,
}

impl ContentChange {
    fn pose(&mut self, now: Instant) -> Option<(f32,f32,f32)> {
        let elapsed = now.saturating_duration_since(*self.started.get_or_insert(now));
        let progress = |ms| ease_out(elapsed, crate::motion_policy::diagnostic_span(Duration::from_millis(ms)));
        let remaining = 1. - progress(150);
        if remaining <= 0. { return None; }
        let old = 1. - progress(85);
        let dim = if self.rows.is_empty() { 0.25 } else { 0.55 };
        Some((self.direction * 10. * remaining, 1. - dim * remaining, old))
    }
}

impl Motion {
    pub(crate) fn change_content(&mut self, group: GroupId, tab: u64, folder: PathBuf, direction: f32) {
        use crate::spatial_motion::{Geometry, Ghost, Position};
        // Rapid reversals replace the previous clock, never stack snapshots.
        let rows = if self.content.remove(&group).is_some() {
            Vec::new()
        } else if let Some(columns) = self.column_presence.get(&group) {
            columns.visible_rows().take(64).map(|(x,width,row)| Ghost {
                path: row.path.clone(), directory: row.directory, alpha: 1.,
                geometry: Geometry { origin: Position { x, y: row.top + row.height },
                    size: Position { x: width, y: row.height } },
            }).collect()
        } else {
            self.spatial.get(&group).map_or_else(Vec::new, |view| view.outgoing())
        };
        self.content.insert(group, ContentChange { tab, folder, direction, started: None, rows });
    }

    pub(crate) fn content_frame(&mut self, group: GroupId, tab: u64, folder: &Path,
        now: Instant, enabled: bool) -> (f32, f32, Vec<crate::spatial_motion::Ghost>) {
        let change = self.content.get_mut(&group).filter(|c| enabled && c.tab == tab && c.folder == folder);
        if let Some((change,(dx,opacity,old))) = change.and_then(|c| c.pose(now).map(|pose|(c,pose))) {
            self.late_frame.set(true);
            let mut rows = Vec::new();
            if old > 0. {
                rows = change.rows.clone();
                for row in &mut rows {
                    row.geometry.origin.x -= change.direction * 5. * (1. - old);
                    row.alpha = old;
                }
            }
            return (dx,opacity,rows);
        }
        self.content.remove(&group);
        (0.,1.,Vec::new())
    }


    /// Lights up `paths` as they appear in their folders.
    pub(crate) fn flash(&self, paths: impl IntoIterator<Item = PathBuf>) {
        self.flash_as(Flash::New, paths);
    }

    /// Lights up `paths` with `kind`. A change another program makes to an
    /// item lit here already (our own copy being written) keeps that light.
    pub(crate) fn flash_as(&self, kind: Flash, paths: impl IntoIterator<Item = PathBuf>) {
        // Animations off: nothing is lit, so nothing is kept to draw frames for.
        if !crate::theme::animations() { return; }
        let now = Instant::now();
        let mut flashes = self.flashes.borrow_mut();
        for path in paths {
            let key = flash_key(&path);
            if kind == Flash::Changed && flashes.get(&key).is_some_and(|(old, _, _)| *old != Flash::Changed) { continue; }
            flashes.insert(key, (kind, now, None));
        }
    }

    /// The light on a row or tile being drawn now; starts its clock.
    pub(crate) fn flash_of(&self, path: &Path) -> Option<(Flash, f32)> {
        let mut flashes = self.flashes.borrow_mut();
        if flashes.is_empty() { return None; }
        let (kind, _, shown) = flashes.get_mut(&flash_key(path))?;
        let since = *shown.get_or_insert_with(Instant::now);
        flash_strength(since.elapsed()).map(|strength| (*kind, strength))
    }

    pub(crate) fn tab_opened(&mut self, group: GroupId, index: usize) {
        self.close_slot = None;
        if !crate::theme::animations() { return; }
        self.opened_tab = Some((group, index, Instant::now()));
        self.closed_tab = None;
    }

    /// The tab at `index` of `group`, `width` wide, was closed.
    pub(crate) fn tab_closed(&mut self, group: GroupId, index: usize, width: f32) {
        if !crate::theme::animations() { return; }
        self.closed_tab = self.close_slot.is_none().then(|| (group, index, width, Instant::now()));
        self.opened_tab = None;
    }

    /// How far open the tab at `index` is (1: fully), while it opens.
    pub(crate) fn tab_opening(&self, group: GroupId, index: usize) -> Option<f32> {
        if !crate::theme::animations() { return None; }
        let (g, i, start) = self.opened_tab?;
        (g == group && i == index && start.elapsed() < crate::motion_policy::diagnostic_span(TAB_OPEN)).then(|| ease_out(start.elapsed(), crate::motion_policy::diagnostic_span(TAB_OPEN)))
    }

    /// The gap a closed tab leaves before `index`: its width now.
    pub(crate) fn tab_gap(&self, group: GroupId) -> Option<(usize, f32)> {
        if !crate::theme::animations() { return None; }
        let (g, index, width, start) = self.closed_tab?;
        (g == group && start.elapsed() < crate::motion_policy::diagnostic_span(TAB_CLOSE)).then(|| (index, width * (1. - ease_out(start.elapsed(), crate::motion_policy::diagnostic_span(TAB_CLOSE)))))
    }

    /// The progress bar's value as drawn this frame.
    pub(crate) fn bar(&self) -> Option<f32> { self.progress.map(|(shown, _)| shown) }

    /// Moves the progress bar one frame toward the real `fraction`.
    pub(crate) fn progress(&mut self, fraction: Option<f64>) -> Option<f32> {
        let Some(real) = fraction.map(|f| f.clamp(0., 1.) as f32) else {
            self.progress = None;
            return None;
        };
        let now = Instant::now();
        let shown = match self.progress {
            Some((shown, at)) if crate::theme::animations() => glide(shown, real, (now - at).as_secs_f32().min(0.1)),
            Some(_) => real,
            None => real,
        };
        self.progress = Some((shown, now));
        Some(shown)
    }

    /// Observe navigation even while the listing is loading or empty. A
    /// watcher/F5 may temporarily remove the list, but cannot reset this clock.
    pub(crate) fn list_location(&mut self, group: GroupId, path: &Path, mode: char) {
        if self.entrances.get(&group).is_some_and(|e| e.folder == path && e.mode == mode) { return; }
        let old = self.entrances.get(&group);
        let changed = old.is_some_and(|e| e.mode != mode);
        let switch = changed && old.is_some_and(|e|e.folder==path);
        let rapid = old.and_then(|e| e.started).is_some_and(|t| t.elapsed() < crate::motion_policy::diagnostic_span(LIST_APPEAR));
        let way = old.map_or(0., |e| direction(&e.folder, path));
        self.entrances.insert(group, Entrance { folder: path.to_path_buf(), mode,
            way: if mode == 'c' || rapid { 0. } else { way },
            from: if self.content.contains_key(&group) || switch || rapid {1.} else {0.65}, started: switch.then(||Instant::now()-LIST_APPEAR) });
    }

    /// (opacity, horizontal offset), starting when the contents first arrive.
    pub(crate) fn list_appearance(&mut self, group: GroupId) -> (f32, f32) {
        let Some(e) = self.entrances.get_mut(&group) else { return (1., 0.); };
        let started = *e.started.get_or_insert_with(Instant::now);
        if !crate::theme::animations() || e.mode == 'c' || e.from == 1. { return (1., 0.); }
        let t = ease_out(started.elapsed(), crate::motion_policy::diagnostic_span(LIST_APPEAR));
        if t < 1. { self.late_frame.set(true); }
        (e.from + (1. - e.from) * t, e.way * SLIDE * (1. - t))
    }

    /// Only explicit folder entrance in thumbnail mode. Same-folder mode
    /// switching and watcher refreshes cannot restart this clock.
    pub(crate) fn thumbnail_entrance(&self, group: GroupId) -> Option<Instant> {
        if !crate::theme::animations() {return None;}
        let e = self.entrances.get(&group)?;
        e.started.filter(|at|e.mode=='t' && e.from < 1. && at.elapsed()<crate::motion_policy::diagnostic_span(LIST_APPEAR))
    }

    /// A temporary spacer, growing tab or drag preview changes slot
    /// geometry. Draw the line inside the live tab until layout is stable.
    pub(crate) fn tabs_drawn(&self, group: GroupId, count: usize, stable: bool) -> bool {
        let mut layouts = self.tabs_drawn.borrow_mut();
        let ready = if stable && !self.opened_tab.is_some_and(|(g,_,_)|g==group) {
            layouts.insert(group,count)==Some(count)
        } else {
            layouts.remove(&group);
            false
        };
        if !ready { self.tab_lines.borrow_mut().remove(&group); }
        ready
    }

    /// Where to draw the active tab's line in `group` this frame, on its
    /// way to `target` (x, width): it slides when another tab becomes active
    /// or the tabs move. A pane seen for the first time gets it in place.
    pub(crate) fn tab_line(&self, group: GroupId, target_x: f32, target_width: f32) -> (f32, f32) {
        let now = Instant::now();
        let mut lines = self.tab_lines.borrow_mut();
        let line = lines.entry(group).or_insert(TabLine { x: target_x, width: target_width, target_x, target_width, drawn: now });
        let dt = (now - line.drawn).as_secs_f32().min(0.05);
        // Not drawn for a while (the pane was hidden): no slide from the past.
        let fresh = now - line.drawn < Duration::from_millis(500);
        let settled = (line.x-target_x).abs() < 0.5 && (line.width-target_width).abs() < 0.5;
        let blend = if settled || !fresh || !crate::theme::animations() {
            1.
        } else {
            let scale = crate::motion_policy::diagnostic_span(Duration::from_secs(1)).as_secs_f32();
            1. - (-dt / (LINE_TAU * scale.max(0.001))).exp()
        };
        line.x = tab_step(line.x, target_x, blend);
        line.width = tab_step(line.width, target_width, blend);
        line.target_x = target_x;
        line.target_width = target_width;
        line.drawn = now;
        // The target was learnt while drawing: ask for the frame the window
        // did not know it needed.
        if (line.x - target_x).abs() >= 0.5 || (line.width - target_width).abs() >= 0.5 { self.late_frame.set(true); }
        (line.x, line.width)
    }

    /// A picture for `key` has just arrived: it comes in softly.
    pub(crate) fn picture_arrived(&self, key: String) {
        if !crate::theme::animations() { return; }
        self.pictures.borrow_mut().insert(key, Instant::now());
    }

    /// How far in the picture for `key` is (1: fully, or never tracked).
    pub(crate) fn picture_opacity(&self, key: &str) -> f32 {
        if !crate::theme::animations() { return 1.; }
        self.pictures.borrow().get(key).map_or(1., |arrived| ease_out(arrived.elapsed(), crate::motion_policy::diagnostic_span(PICTURE_IN)))
    }

    /// Retarget a short mouse or keyboard move from the last painted position.
    pub(crate) fn plate_moved(&mut self, group: GroupId, folder: &Path, from: usize, to: usize) {
        self.plate_moved_at(group, folder, from, to, Instant::now());
    }

    fn plate_moved_at(&mut self, group: GroupId, folder: &Path, from: usize, to: usize, now: Instant) {
        if !crate::theme::animations() || from.abs_diff(to) > 3 { self.plate = None; return; }
        let previous = self.plate.take().filter(|p| p.group == group && p.folder == folder && p.to == from);
        // Auto-repeat at the end of a list should finish, not snap or restart.
        if from == to { self.plate = previous; return; }
        let at = previous.as_ref().map_or(from as f32, |p| p.at);
        let distance = (to as f32 - at).abs();
        // Several adjacent keys can arrive between two paints. Dropping the
        // slide here would snap the rail on the fourth key of every burst.
        if distance == 0. || (distance > 3. && from.abs_diff(to) != 1) { return; }
        // Restarting smoothstep at zero speed on each repeat leaves the rail
        // many files behind. Keep the elapsed frame even if the next key
        // arrived just before paint. Isolated steps and reversals stay soft.
        let follow = previous.filter(|_| from.abs_diff(to) == 1 && distance > 1.);
        let started = follow.as_ref().map_or(now, |p| {
            now - now.saturating_duration_since(p.drawn).min(Duration::from_millis(33))
        });
        self.plate = Some(RowSlide { group, folder: folder.to_owned(), from: at, to,
            started, drawn: started, at, following: follow.is_some() });
    }

    pub(crate) fn reset_pane(&mut self, group: GroupId) {
        self.modes.remove(&group);
        self.content.remove(&group);
        self.tab_scopes.remove(&group);
        self.tab_lines.borrow_mut().remove(&group);
        self.tabs_drawn.borrow_mut().remove(&group);
        self.entrances.remove(&group);
        self.spatial.remove(&group);
        self.column_presence.remove(&group);
        self.column_reveals.remove(&group);
        self.grids.remove(&group);
        self.rows.retain(|(id,_),_| *id != group);
        self.lists.retain(|(id,_),_| *id != group);
        if self.close_slot.is_some_and(|(id,..)| id == group) { self.close_slot = None; }
        if self.opened_tab.is_some_and(|(id,..)| id == group) { self.opened_tab = None; }
        if self.closed_tab.is_some_and(|(id,..)| id == group) { self.closed_tab = None; }
        if self.plate.as_ref().is_some_and(|p| p.group == group) { self.plate = None; }
        self.tile_plate.cancel_group(group.0);
    }

    pub(crate) fn prune_groups(&mut self, ids: &[GroupId]) {
        self.grids.retain(|id, _| ids.contains(id));
        self.rows.retain(|(id, _), _| ids.contains(id));
        self.lists.retain(|(id, _), _| ids.contains(id));
        self.tab_reorder.prune(ids);
        self.docks.retain(|id, _| ids.contains(id));
        self.content.retain(|id, _| ids.contains(id));
        self.modes.retain(|id, _| ids.contains(id));
        self.tab_scopes.retain(|id, _| ids.contains(id));
        self.spatial.retain(|id, _| ids.contains(id));
        self.column_reveals.retain(|id, _| ids.contains(id));
        self.column_presence.retain(|id, _| ids.contains(id));
        self.entrances.retain(|id, _| ids.contains(id));
        self.tab_lines.borrow_mut().retain(|id, _| ids.contains(id));
        self.tabs_drawn.borrow_mut().retain(|id, _| ids.contains(id));
    }

    /// A new active tab must not inherit another tab's paint-only poses,
    /// even when it occupies the same index and shows the same directory.
    pub(crate) fn scope_tab(&mut self, group: GroupId, tab: u64) -> bool {
        let changed = self.tab_scopes.insert(group, tab).is_some_and(|old| old != tab);
        if changed {
            self.grids.remove(&group);
            self.rows.retain(|(id,_),_| *id != group);
            self.lists.retain(|(id,_),_| *id != group);
            self.entrances.remove(&group);
            self.spatial.remove(&group);
            self.column_reveals.remove(&group);
            self.column_presence.remove(&group);
            if self.modes.get(&group).is_some_and(|mode| mode.tab_id != tab) { self.modes.remove(&group); }
            if self.plate.as_ref().is_some_and(|p| p.group == group) { self.plate = None; }
            self.tile_plate.cancel_group(group.0);
        }
        changed
    }

    /// Cancel paint-only navigation without losing a pending selection reveal.
    pub(crate) fn interrupt_navigation(&mut self, group: GroupId) -> bool {
        let mut changed = self.content.remove(&group).is_some();
        if let Some(change) = self.modes.get_mut(&group) {
            changed |= change.animate;
            change.animate = false;
        }
        if let Some(spatial) = self.spatial.get(&group).filter(|m| m.active()) {
            spatial.cancel();
            changed = true;
        }
        if let Some(entry) = self.entrances.get_mut(&group).filter(|e| e.from < 1. && e.started.is_some()) {
            entry.from = 1.;
            entry.way = 0.;
            changed = true;
        }
        changed
    }

    pub(crate) fn cancel_plate(&mut self) { self.plate = None; self.tile_plate.cancel(); }

    /// Where the sliding selection is in `folder` of `group` (in rows), and
    /// the row it goes to; None once it is there.
    pub(crate) fn plate_at(&self, group: GroupId, folder: &Path) -> Option<(f32, usize)> {
        if !crate::theme::animations() {return None;}
        let p = self.plate.as_ref()?;
        (p.group == group && p.folder == folder).then_some((p.at, p.to))
    }

    fn sample_plate(&mut self, now: Instant) {
        let Some(p) = self.plate.as_mut() else { return };
        let span = crate::motion_policy::diagnostic_span(PLATE);
        let elapsed = now.saturating_duration_since(p.started);
        #[cfg(all(test,target_os="linux"))]
        let elapsed = self.plate_elapsed.unwrap_or(elapsed);
        if elapsed >= span {
            self.plate = None;
        } else {
            let t = elapsed.as_secs_f32() / span.as_secs_f32();
            let progress = if p.following { ease_out_fraction(t) } else { crate::motion_policy::row_selection_progress(t) };
            p.at = p.from + (p.to as f32 - p.from) * progress;
            p.drawn = now;
        }
    }

    /// Whether something is moving and the next frame must be drawn. Also
    /// drops what has finished.
    pub(crate) fn wants_frame(&mut self, fraction: Option<f64>) -> bool {
        if !crate::theme::animations() {
            self.flashes.borrow_mut().clear();
            self.pictures.borrow_mut().clear();
            self.opened_tab = None;
            self.closed_tab = None;
            self.cancel_plate();
            return false;
        }
        let mut flashes = self.flashes.borrow_mut();
        flashes.retain(|_, (_, added, shown)| match shown {
            Some(shown) => shown.elapsed() < crate::motion_policy::diagnostic_span(FLASH),
            None => added.elapsed() < FLASH_WAIT,
        });
        let flashing = flashes.values().any(|(_, _, shown)| shown.is_some());
        drop(flashes);
        if self.opened_tab.is_some_and(|(_, _, start)| start.elapsed() >= crate::motion_policy::diagnostic_span(TAB_OPEN)) { self.opened_tab = None; }
        if self.closed_tab.is_some_and(|(_, _, _, start)| start.elapsed() >= crate::motion_policy::diagnostic_span(TAB_CLOSE)) { self.closed_tab = None; }
        let gliding = self.progress_moving(fraction);
        // A visible tab line schedules itself in tab_line. A hidden strip
        // cannot advance its last pose and must never drive the window.
        self.tab_lines.borrow_mut().retain(|_, line| line.drawn.elapsed() < Duration::from_secs(2));
        let mut pictures = self.pictures.borrow_mut();
        pictures.retain(|_, arrived| arrived.elapsed() < crate::motion_policy::diagnostic_span(PICTURE_IN) * 3);
        let pictures_coming = pictures.values().any(|arrived| arrived.elapsed() < crate::motion_policy::diagnostic_span(PICTURE_IN));
        drop(pictures);
        self.sample_plate(Instant::now());
        let entering = self.entrances.values().any(|e|
            e.mode != 'c' && e.from < 1. && e.started.is_some_and(|at| at.elapsed() < crate::motion_policy::diagnostic_span(LIST_APPEAR)));
        let tile_moving=self.tile_plate.active(Instant::now(),true);
        entering || tile_moving || flashing || self.opened_tab.is_some() || self.closed_tab.is_some() || gliding || pictures_coming || self.plate.is_some()
    }

    /// Whether the progress bar still has a way to go to `fraction`.
    pub(crate) fn progress_moving(&self, fraction: Option<f64>) -> bool {
        match (self.progress, fraction) {
            (Some((shown, _)), Some(real)) => (real as f32 - shown).abs() >= 0.002,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pane_changes_replace_in_flight_frames_without_crossing_panes() {
        let mut m = Motion::default();
        let (a,b) = (GroupId(1),GroupId(2));
        let now = Instant::now();
        let folder = Path::new("docs");
        m.change_content(a, 3, folder.into(), 1.);
        let first = m.content_frame(a,3,folder,now,true);
        assert_eq!(first.0,10.);
        assert!(first.1 > 0. && first.1 < 1.);
        assert_eq!(m.content_frame(b,3,folder,now,true).0,0.);
        m.list_location(a,folder,'t');
        assert_eq!(m.list_appearance(a),(1.,0.));
        assert!(m.thumbnail_entrance(a).is_none());
        let mid = now + Duration::from_millis(60);
        let next = m.content_frame(a,3,folder,mid,true);
        assert!(next.0 < first.0 && next.1 > first.1);
        m.change_content(a,4,folder.into(),-1.);
        assert_eq!(m.content_frame(a,4,folder,mid,true).0,-10.);
        assert_eq!(m.content.len(),1);
        assert_eq!(m.content_frame(a,4,folder,mid+Duration::from_millis(150),true).1,1.);
        assert!(m.content.is_empty());
    }

    #[test]
    fn content_change_respects_interrupt_reduced_motion_and_navigation() {
        let mut m = Motion::default();
        let g = GroupId(9);
        for (tab,path,enabled) in [(1,"docs",false),(2,"docs",true),(1,"other",true)] {
            m.change_content(g,1,"docs".into(),1.);
            let (dx,alpha,old) = m.content_frame(g,tab,Path::new(path),Instant::now(),enabled);
            assert_eq!((dx,alpha),(0.,1.));
            assert!(old.is_empty() && m.content.is_empty());
        }
        m.change_content(g,1,"docs".into(),1.);
        assert!(m.interrupt_navigation(g));
        assert!(m.content.is_empty());
    }

    #[test]
    fn changing_a_project_keeps_other_panes_and_drops_stale_tab_geometry() {
        let mut motion = Motion::default();
        for group in [GroupId(1), GroupId(2)] {
            motion.scope_tab(group, group.0);
            motion.list_location(group, Path::new("shared"), 'l');
            motion.tab_line(group, 4., 96.);
        }
        motion.close_slot = Some((GroupId(2), 0, 2, 96.));
        motion.reset_pane(GroupId(2));
        assert_eq!(motion.tab_scopes.len(), 1);
        assert_eq!(motion.tab_scopes[&GroupId(1)], 1);
        assert!(motion.entrances.contains_key(&GroupId(1)));
        assert!(!motion.entrances.contains_key(&GroupId(2)));
        assert_eq!(motion.tab_lines.borrow().len(), 1);
        assert!(motion.close_slot.is_none());
    }

    #[test]
    fn a_hidden_strip_cannot_keep_the_window_redrawing() {
        let mut motion = Motion::default();
        motion.tab_lines.borrow_mut().insert(GroupId(1), TabLine {
            x: 44., width: 110., target_x: 360., target_width: 84., drawn: Instant::now(),
        });
        assert!(!motion.wants_frame(None));
    }

    #[test]
    fn typing_stops_the_active_entrance_and_preserves_the_reveal() {
        let mut motion = Motion::default();
        let group = GroupId(1);
        motion.list_location(group, Path::new("folder"), 't');
        motion.list_appearance(group);
        motion.modes.insert(group, crate::mode_motion::PaneMotion {
            tab_id: 8, folder: "folder".into(), anchor: Some("folder/file".into()), animate: true,
        });
        assert!(motion.interrupt_navigation(group));
        assert!(!motion.interrupt_navigation(group));
        assert!(!motion.modes[&group].animate);
        assert!(motion.modes[&group].anchor.is_some());
        assert_eq!(motion.list_appearance(group), (1., 0.));
        assert!(motion.thumbnail_entrance(group).is_none());
        assert!(!motion.wants_frame(None));
    }

    #[test]
    fn pointer_close_holds_the_slot_but_keyboard_close_can_animate() {
        let mut motion = Motion::default();
        let id = GroupId(2);
        motion.close_slot = Some((id, 1, 15, 144.));
        motion.tab_closed(id, 1, 144.);
        assert!(motion.tab_gap(id).is_none());
        motion.tab_opened(id, 1);
        assert!(motion.close_slot.is_none());
        motion.tab_closed(id, 1, 144.);
        if crate::theme::animations() { assert!(motion.closed_tab.is_some()); }
    }

    #[test]
    fn a_flash_fades_out_and_ends() {
        assert_eq!(flash_strength(Duration::ZERO), Some(1.));
        let half = flash_strength(FLASH / 2).unwrap();
        assert!(half > 0.2 && half < 0.3, "{half}");
        assert_eq!(flash_strength(FLASH), None);
    }

    #[test]
    fn a_flash_starts_when_drawn() {
        let motion = Motion::default();
        motion.flash([PathBuf::from("/w/new.txt")]);
        assert_eq!(motion.flash_of(Path::new("/w/other.txt")), None);
        let (kind, first) = motion.flash_of(Path::new("/w/new.txt")).unwrap();
        assert!(kind == Flash::New && first > 0.9);
        // The watcher then reports the same file: it stays lit as new.
        motion.flash_as(Flash::Changed, [PathBuf::from("/w/new.txt"), PathBuf::from("/w/theirs.txt")]);
        assert_eq!(motion.flash_of(Path::new("/w/new.txt")).unwrap().0, Flash::New);
        assert_eq!(motion.flash_of(Path::new("/w/theirs.txt")).unwrap().0, Flash::Changed);
    }

    #[test]
    fn the_bar_glides_forward_and_jumps_back() {
        let mut shown = 0.;
        for _ in 0..3 { shown = glide(shown, 0.5, 0.016); }
        assert!(shown > 0.1 && shown < 0.5, "{shown}");
        for _ in 0..60 { shown = glide(shown, 0.5, 0.016); }
        assert_eq!(shown, 0.5);
        // A new transfer starts over at once.
        assert_eq!(glide(0.8, 0.1, 0.016), 0.1);
    }

    #[test]
    fn the_way_a_pane_went() {
        assert_eq!(direction(Path::new("/a"), Path::new("/a/b")), 1.);
        assert_eq!(direction(Path::new("/a/b"), Path::new("/a")), -1.);
        assert_eq!(direction(Path::new("/a/b"), Path::new("/c")), 0.);

    }

    #[test]
    fn tab_line_never_replays_the_pre_close_position() {
        let m=Motion::default(); let g=GroupId(1);
        assert!(!m.tabs_drawn(g,3,true));
        assert!(m.tabs_drawn(g,3,true));
        m.tab_line(g,220.,90.);
        assert!(!m.tabs_drawn(g,2,false));
        assert!(!m.tabs_drawn(g,2,true));
        assert!(m.tabs_drawn(g,2,true));
        assert_eq!(m.tab_line(g,95.,76.),(95.,76.));
        assert!(!m.tabs_drawn(g,1,true));
        assert!(m.tab_lines.borrow().is_empty());
    }

    #[test]
    fn the_tab_line_slides_to_its_tab() {
        let motion = Motion::default();
        let group = GroupId(1);
        assert_eq!(motion.tab_line(group, 10., 80.), (10., 80.));
        std::thread::sleep(Duration::from_millis(16));
        let (x, width) = motion.tab_line(group, 110., 60.);
        assert!(x > 10. && x < 110. && width < 80. && width > 60., "{x} {width}");
        for _ in 0..80 { std::thread::sleep(Duration::from_millis(5)); motion.tab_line(group, 110., 60.); }
        assert_eq!(motion.tab_line(group, 110., 60.), (110., 60.));
    }

    #[test]
    fn adjacent_rows_move_continuously_at_video_frame_rate() {
        for (from, to) in [(2, 3), (3, 2)] {
            for phase_ms in [0, 8, 16, 24, 32] {
                let mut motion = Motion::default();
                let group = GroupId(1);
                let folder = Path::new("/w");
                let start = Instant::now();
                motion.plate_moved_at(group, folder, from, to, start);
                let mut last = from as f32;
                for frame in 0..5 {
                    let elapsed = Duration::from_millis(phase_ms) + Duration::from_secs_f64(frame as f64 / 30.);
                    motion.sample_plate(start + elapsed);
                    let at = motion.plate_at(group, folder).map_or(to as f32, |p| p.0);
                    assert!((at - last).abs() < 0.34, "frame {frame}, phase {phase_ms}: {last} to {at}");
                    assert!((at - last) * (to as f32 - from as f32) >= 0.);
                    last = at;
                }
                assert_eq!(last, to as f32);
            }
        }
    }

    #[test]
    fn queued_neighbor_keys_keep_the_last_painted_position() {
        let mut motion = Motion::default();
        let folder = Path::new("/w");
        let group = GroupId(1);
        let now = Instant::now();
        for from in 0..5 {
            motion.plate_moved_at(group, folder, from, from + 1, now);
        }
        assert_eq!(motion.plate_at(group, folder), Some((0., 5)));
        motion.sample_plate(now + Duration::from_millis(16));
        let (at, target) = motion.plate_at(group, folder).unwrap();
        assert!(at > 0. && at < 5. && target == 5);
    }

    #[test]
    fn held_arrow_does_not_leave_the_rail_several_files_behind() {
        let folder = Path::new("/w");
        let group = GroupId(1);
        let tick = Duration::from_millis(33);
        // Cover a paint just before each key and a key just before each paint.
        for direction in [-1_i32, 1] {
            for delay in [tick, Duration::ZERO] {
                let mut motion = Motion::default();
                let mut now = Instant::now();
                let mut last = 30.;
                for step in 0..24 {
                    let from = (30 + direction * step) as usize;
                    let to = (30 + direction * (step + 1)) as usize;
                    motion.plate_moved_at(group, folder, from, to, now);
                    assert_eq!(motion.plate_at(group, folder).unwrap().0, last);
                    motion.sample_plate(now + delay);
                    let at = motion.plate_at(group, folder).unwrap().0;
                    assert!((at - last) * direction as f32 >= 0.);
                    let lag = (to as f32 - at) * direction as f32;
                    assert!((0.0..=1.0).contains(&lag), "step {step}, lag: {lag} rows");
                    last = at;
                    now += tick;
                }
            }
        }
    }

    #[test]
    fn pressing_again_at_a_list_edge_does_not_snap_to_the_target() {
        let folder = Path::new("/w");
        let group = GroupId(1);
        let mut motion = Motion::default();
        let start = Instant::now();
        motion.plate_moved_at(group, folder, 1, 0, start);
        motion.sample_plate(start + PLATE / 3);
        let shown = motion.plate_at(group, folder).unwrap();
        motion.plate_moved_at(group, folder, 0, 0, start + PLATE / 2);
        assert_eq!(motion.plate_at(group, folder), Some(shown));
        motion.sample_plate(start + PLATE);
        assert!(motion.plate_at(group, folder).is_none());
    }

    #[test]
    fn the_plate_slides_a_few_rows_only() {
        let mut motion = Motion::default();
        let group = GroupId(1);
        motion.plate_moved(group, Path::new("/w"), 3, 4);
        let (at, to) = motion.plate_at(group, Path::new("/w")).unwrap();
        assert!((3. ..=4.).contains(&at) && to == 4);
        assert!(motion.plate_at(group, Path::new("/other")).is_none());
        // A jump (Home, End, PageDown) does not slide.
        motion.plate_moved(group, Path::new("/w"), 0, 40);
        assert!(motion.plate_at(group, Path::new("/w")).is_none());
    }

    #[test]
    fn eases_out() {
        assert_eq!(ease_out(Duration::ZERO, TAB_OPEN), 0.);
        assert_eq!(ease_out(TAB_OPEN, TAB_OPEN), 1.);
        assert!(ease_out(TAB_OPEN / 2, TAB_OPEN) > 0.5);
    }

    #[test]
    fn fast_navigation_does_not_replay_entrances() {
        let mut motion = Motion::default();
        let g = GroupId(1);
        motion.list_location(g, Path::new("/a"), 'l');
        for folder in ["/a/b", "/a", "/a/c"] {
            motion.entrances.get_mut(&g).unwrap().started = Some(Instant::now());
            motion.list_location(g, Path::new(folder), 'l');
            assert_eq!(motion.list_appearance(g), (1., 0.));
            assert!(!motion.wants_frame(None));
        }
    }

    #[test]
    fn rereading_a_listing_cannot_replay_its_entrance() {
        let mut motion = Motion::default(); let g = GroupId(1);
        motion.list_location(g, Path::new("/a"), 'l');
        // Loading does not use up the clock; first appearance starts it.
        assert!(motion.entrances[&g].started.is_none());
        motion.list_appearance(g);
        let finished = Instant::now() - LIST_APPEAR * 2;
        motion.entrances.get_mut(&g).unwrap().started = Some(finished);
        // No list element while refreshing; return with the same location.
        motion.list_location(g, Path::new("/a"), 'l');
        assert_eq!(motion.list_appearance(g), (1., 0.));
        assert_eq!(motion.entrances[&g].started, Some(finished));
        motion.list_location(g, Path::new("/a/empty"), 'l');
        motion.list_location(g, Path::new("/a"), 'l');
        assert!(motion.list_appearance(g).1 < 0., "return from an empty folder is a new opening");
        motion.list_location(g, Path::new("/a"), 'c');
        assert_eq!(motion.list_appearance(g), (1., 0.));
    }

    #[test]
    fn selection_text_and_repeated_keys_follow_the_drawn_plate() {
        assert_eq!(plate_ink(2., 2), 1.);
        assert_eq!(plate_ink(2., 3), 0.);
        assert!((plate_ink(2.5, 2) - 0.5).abs() < 0.001);
        assert!((plate_ink(2.5, 3) - 0.5).abs() < 0.001);
        let mut previous = 0.;
        for step in 0..=100 {
            let now = plate_ink(2. + step as f32 / 100., 3);
            assert!(now >= previous && now - previous < 0.04);
            previous = now;
        }
        let mut motion = Motion::default(); let g = GroupId(1); let f = Path::new("/a");
        motion.plate_moved(g, f, 2, 3);
        motion.plate.as_mut().unwrap().started = Instant::now() - PLATE / 3;
        motion.sample_plate(Instant::now());
        let shown = motion.plate_at(g, f).unwrap().0;
        assert!(shown > 2. && shown < 3.);
        motion.plate.as_mut().unwrap().started = Instant::now() - PLATE * 2;
        assert_eq!(motion.plate_at(g, f).unwrap().0, shown);
        motion.plate_moved(g, f, 3, 2);
        let reversed = motion.plate_at(g, f).unwrap().0;
        assert!((shown - reversed).abs() < 0.05);
        motion.cancel_plate(); assert!(motion.plate_at(g, f).is_none());
    }
}

#[cfg(test)]
mod mode_entrance_tests {
    use super::*;
    #[test] fn switching_modes_in_place_does_not_start_another_folder_entrance() {
        let mut motion=Motion::default();let id=GroupId(1);let path=Path::new("/same");
        motion.list_location(id,path,'l');motion.list_appearance(id);
        motion.list_location(id,path,'t');assert_eq!(motion.list_appearance(id),(1.,0.));
        motion.list_location(id,path,'c');assert_eq!(motion.list_appearance(id),(1.,0.));
    }
}

#[cfg(test)]
mod column_return_tests {
    use super::*;
    #[test]
    fn column_navigation_keeps_folder_contents_stationary_in_both_directions() {
        let mut motion=Motion::default();let group=GroupId(1);
        for folder in ["/a/b","/a","/a/b","/a"] {
            motion.list_location(group,Path::new(folder),'c');
            assert_eq!(motion.list_appearance(group),(1.,0.));
            assert!(!motion.wants_frame(None),"only column reveal should request navigation frames");
        }
    }
}

#[cfg(test)]
mod tab_scope_tests {
    use super::*;
    #[test]
    fn switching_tab_clears_only_that_panes_retained_geometry() {
        let mut motion = Motion::default();
        let a = GroupId(1); let b = GroupId(2);
        assert!(!motion.scope_tab(a, 100));
        assert!(!motion.scope_tab(b, 200));
        motion.column_presence.entry(a).or_default();
        motion.column_presence.entry(b).or_default();
        assert!(!motion.scope_tab(a, 100));
        assert!(motion.column_presence.contains_key(&a));
        assert!(motion.scope_tab(a, 101));
        assert!(!motion.column_presence.contains_key(&a));
        assert!(motion.column_presence.contains_key(&b));
    }
}
