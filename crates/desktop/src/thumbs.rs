//! The thumbnails view (Ctrl+3): tiles with a picture of each file, as in
//! Explorer's «Крупные значки». Pictures come from the Windows Shell (and
//! the DWG's own preview) in the background, one batch at a time, and are
//! kept in the thumbnail cache on disk.
use std::collections::{HashMap, HashSet, VecDeque};
use filemanager_core::panes::ViewMode;
use std::path::{Path, PathBuf};

use gpui::{AppContext, Context};

use crate::{Explorer, GroupId};

/// The gap between tiles.
pub(crate) const TILE_GAP: f32 = 6.;
/// «Размер миниатюр»: small, medium, large.
pub(crate) const SIZES: [&str; 3] = ["Мелкие", "Средние", "Крупные"];
const SCALES: [f32; 3] = [0.75, 1., 1.5];
static SIZE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
pub(crate) fn set_size(index: usize) { SIZE.store(index.min(SIZES.len() - 1), std::sync::atomic::Ordering::Relaxed); }
pub(crate) fn size() -> usize { SIZE.load(std::sync::atomic::Ordering::Relaxed) }
fn scale() -> f32 { SCALES[size()] }
/// The picture area inside a tile, and the tile around it with its name.
pub(crate) fn picture() -> f32 { (96. * scale()).round() }
pub(crate) fn tile_width() -> f32 { picture() + 36. }
pub(crate) fn tile_height() -> f32 { picture() + 52. }
/// Pixels a thumbnail is made at: sharp on high-DPI screens too.
const EDGE: u32 = 256;
const GROUPS_KEY: &str = "thumbnail_panes";

#[derive(Default)]
pub(crate) struct Thumbs {
    /// None: asked for, or no picture.
    map: HashMap<PathBuf, Option<PathBuf>>,
    queue: VecDeque<PathBuf>,
    running: bool,
}

/// Tiles in a row of a pane `width` wide.
pub(crate) fn columns(width: f32) -> usize {
    // The list's own padding: 8 px left, 12 px right, and a little slack.
    (((width - 24.) / (tile_width() + TILE_GAP)).floor() as usize).max(1)
}

pub(crate) fn is_picture(path: &Path) -> bool {
    path.extension().is_some_and(|e| matches!(e.to_string_lossy().to_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp"))
}

impl Explorer {
    /// One-time compatibility with the old per-pane thumbnail setting.
    pub(crate) fn load_thumb_panes(&mut self) {
        let saved = self.workspaces.as_ref().and_then(|s| s.value(GROUPS_KEY).ok().flatten()).unwrap_or_default();
        let legacy: HashSet<_> = saved.split(',').filter_map(|id| id.trim().parse::<u64>().ok()).map(GroupId).collect();
        for group in &mut self.browser.groups {
            let fallback = if !group.miller && legacy.contains(&group.id) { ViewMode::Thumbnails }
                else { ViewMode::from_miller(group.miller) };
            group.materialize_views(fallback);
            if let Some(project) = &mut group.project {
                let fallback = ViewMode::from_miller(project.previous_miller);
                for tab in &mut project.previous {
                    if tab.view.is_none() { tab.view = Some(fallback); }
                }
            }
        }
    }

    /// The displayed mode may briefly differ from the requested, persisted
    /// mode during a fade. A transition belongs to exactly one tab.
    pub(crate) fn displayed_view(&self, side: GroupId) -> ViewMode {
        let Some(group) = self.browser.group(side) else { return ViewMode::Columns };
        let tab = &group.tabs[group.active_tab];
        self.motion.modes.get(&side).filter(|motion| motion.tab_id == tab.id())
            .map(|motion| match motion.rendered {
                crate::mode_motion::Mode::List => ViewMode::List,
                crate::mode_motion::Mode::Columns => ViewMode::Columns,
                crate::mode_motion::Mode::Thumbnails => ViewMode::Thumbnails,
            }).unwrap_or_else(|| group.view())
    }

    pub(crate) fn thumbs_view(&self, side: GroupId) -> bool {
        self.displayed_view(side) == ViewMode::Thumbnails
    }

    /// Ctrl+1/2/3 belongs to the active tab, not the containing panel.
    pub(crate) fn set_view(&mut self, miller: bool, tiles: bool, cx: &mut Context<Self>) {
        use crate::mode_motion::{Mode,ModeMotion,PaneMotion};
        let side = self.active_side();let folder=self.pane_path(side);
        let tab_id = self.browser.active_tab().id();
        let current = match self.displayed_view(side) { ViewMode::List => Mode::List, ViewMode::Columns => Mode::Columns, ViewMode::Thumbnails => Mode::Thumbnails };
        let target=if miller{Mode::Columns}else if tiles{Mode::Thumbnails}else{Mode::List};
        let selected=self.selected.clone().filter(|p|p.parent()==Some(folder.as_path()));
        let anchor=selected.or_else(||{
            let columns=if self.thumbs_view(side){self.thumb_columns.get(&side).copied().unwrap_or(1)}else{1};
            let top=self.scroll_handles.get(&(side,folder.clone())).map_or(0,|h|{
                let state=h.0.borrow();let height=if self.thumbs_view(side){tile_height()+TILE_GAP}else{crate::layout::row_height()};
                ((-state.base_handle.offset().y/gpui::px(1.)).max(0.)/height).floor()as usize*columns
            });
            self.folder_view(side,&folder).and_then(|(listing,order)|order.get(top).map(|&i|listing.entries[i].path.clone()))
        });
        // Persist the requested mode now, even if the user switches tabs
        // before the fade reaches its midpoint.
        self.browser.active_group_mut().set_view(match target { Mode::List => ViewMode::List, Mode::Columns => ViewMode::Columns, Mode::Thumbnails => ViewMode::Thumbnails });
        let motion=self.motion.modes.entry(side).or_insert_with(||PaneMotion{tab_id,rendered:current,transition:ModeMotion::new(current),folder:folder.clone(),anchor:anchor.clone()});
        if motion.tab_id != tab_id { *motion = PaneMotion {tab_id, rendered:current, transition:ModeMotion::new(current), folder:folder.clone(), anchor:anchor.clone()}; }
        motion.folder=folder;motion.anchor=anchor;
        motion.transition.begin(current,target,std::time::Instant::now(),crate::theme::animations());
        cx.notify();
    }

    pub(crate) fn commit_view(&mut self,side:GroupId,mode:crate::mode_motion::Mode) {
        let Some(group)=self.browser.group(side) else {return;};
        let tab_id = group.tabs[group.active_tab].id();
        let Some(motion) = self.motion.modes.get_mut(&side).filter(|motion| motion.tab_id == tab_id) else {return;};
        motion.rendered = mode;
        self.motion.grids.remove(&side);self.motion.rows.retain(|(id,_),_|*id!=side);self.motion.lists.retain(|(id,_),_|*id!=side);
        self.column_reveal_keys.remove(&side);
        self.motion.cancel_plate();
    }

    /// The picture of a tile, once made; asks for it otherwise. Only kinds
    /// that have a picture are asked for; the rest keep their icon.
    pub(crate) fn thumb(&mut self, path: &Path, cx: &mut Context<Self>) -> Option<PathBuf> {
        if let Some(found) = self.thumbs.map.get(path) { return found.clone(); }
        let wanted = crate::wants_shell_thumbnail(path) || is_picture(path)
            || path.extension().is_some_and(|e| e.eq_ignore_ascii_case("dwg"));
        if !wanted || filemanager_core::archive::is_inside(path) { return None; }
        // Browsing many folders must not keep every picture.
        if self.thumbs.map.len() > 4000 { self.thumbs.map.clear(); }
        self.thumbs.map.insert(path.to_path_buf(), None);
        self.thumbs.queue.push_back(path.to_path_buf());
        self.pump_thumbs(cx);
        None
    }

    fn pump_thumbs(&mut self, cx: &mut Context<Self>) {
        if self.thumbs.running { return; }
        // Folders no longer shown in tiles wait until they are again.
        let shown: Vec<PathBuf> = self.browser.leaves().into_iter()
            .filter(|&side| self.thumbs_view(side)).map(|side| self.pane_path(side)).collect();
        let (keep, drop): (VecDeque<PathBuf>, VecDeque<PathBuf>) = std::mem::take(&mut self.thumbs.queue).into_iter()
            .partition(|path| path.parent().is_some_and(|parent| shown.iter().any(|folder| folder == parent)));
        for path in drop { self.thumbs.map.remove(&path); }
        self.thumbs.queue = keep;
        if self.thumbs.queue.is_empty() { return; }
        self.thumbs.running = true;
        let batch: Vec<PathBuf> = (0..12).filter_map(|_| self.thumbs.queue.pop_front()).collect();
        let task = cx.background_spawn(async move {
            let exe = std::env::current_exe().ok();
            batch.into_iter().map(|path| {
                // A drawing's own picture is read here; the Shell's (with
                // third-party handlers) only in a helper process, as for
                // the details panel, so a bad handler cannot take Papka down.
                let dwg = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("dwg"));
                let made = if dwg { filemanager_core::thumbnail::thumbnail(&path, EDGE).ok() }
                    else { exe.as_ref().and_then(|exe| filemanager_core::preview_host::isolated_thumbnail(exe, &path, EDGE).ok()) };
                let made = made
                    // Without the Shell (or when it fails) a picture is its own thumbnail.
                    .or_else(|| is_picture(&path).then(|| path.clone()));
                (path, made)
            }).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let made = task.await;
            let _ = this.update(cx, |this, cx| {
                this.thumbs.running = false;
                for (path, picture) in made {
                    if picture.is_some() { this.motion.picture_arrived(format!("thumb:{}", path.display())); }
                    if let Some(slot) = this.thumbs.map.get_mut(&path) { *slot = picture; }
                }
                this.pump_thumbs(cx);
                cx.notify();
            });
        }).detach();
    }

    /// A folder changed: its pictures are made again.
    pub(crate) fn forget_thumbs(&mut self, folder: &Path) {
        self.thumbs.map.retain(|path, _| path.parent() != Some(folder));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn tiles_fill_the_pane_and_never_vanish() {
        assert_eq!(super::columns(0.), 1);
        assert_eq!(super::columns(100.), 1);
        assert_eq!(super::columns(24. + 3. * (super::tile_width() + super::TILE_GAP)), 3);
        assert_eq!(super::columns(23. + 3. * (super::tile_width() + super::TILE_GAP)), 2);
        assert_eq!(super::columns(1100.), 7);
    }
}
