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

const CACHE_CAP: usize = 4000;
const EVICT_COUNT: usize = 1000;

#[derive(Default)]
pub(crate) struct Thumbs {
    /// None: asked for, or no picture. Second element is recency stamp for LRU eviction.
    map: HashMap<PathBuf, (Option<PathBuf>, u64)>,
    clock: u64,
    queue: VecDeque<PathBuf>,
    // The single worker can still be busy even if every path in its
    // batch was invalidated. Only the remaining paths may publish a result.
    running: Option<HashSet<PathBuf>>,
}

impl Thumbs {
    fn tick(&mut self) -> u64 {
        self.clock = self.clock.wrapping_add(1);
        self.clock
    }

    fn get_touch(&mut self, path: &Path) -> Option<Option<PathBuf>> {
        let stamp = self.tick();
        self.map.get_mut(path).map(|entry| {
            entry.1 = stamp;
            entry.0.clone()
        })
    }

    fn evict_oldest(&mut self) {
        if self.map.len() < CACHE_CAP { return; }
        let mut by_age: Vec<(u64, PathBuf)> = self.map.iter()
            .map(|(path, (_, stamp))| (*stamp, path.clone())).collect();
        let drop_n = EVICT_COUNT.min(by_age.len());
        by_age.select_nth_unstable_by_key(drop_n.saturating_sub(1), |(stamp, _)| *stamp);
        let evicted: HashSet<PathBuf> = by_age.into_iter().take(drop_n).map(|(_, p)| p).collect();
        self.map.retain(|path, _| !evicted.contains(path));
        self.queue.retain(|path| !evicted.contains(path));
        if let Some(batch) = &mut self.running { batch.retain(|path| !evicted.contains(path)); }
    }

    fn request(&mut self, path: &Path) {
        self.evict_oldest();
        let stamp = self.tick();
        self.map.insert(path.to_owned(), (None, stamp));
        self.queue.push_back(path.to_owned());
    }

    fn begin_batch(&mut self) -> Vec<PathBuf> {
        let batch: Vec<_> = self.queue.drain(..self.queue.len().min(12)).collect();
        self.running = Some(batch.iter().cloned().collect());
        batch
    }

    fn finish_batch(&mut self, made: Vec<(PathBuf,Option<PathBuf>)>, mut arrived: impl FnMut(&Path)) {
        let Some(mut valid) = self.running.take() else { return };
        for (path,picture) in made {
            if !valid.remove(&path) { continue; }
            let Some(slot) = self.map.get_mut(&path) else { continue };
            if picture.is_some() { arrived(&path); }
            slot.0 = picture;
        }
    }

    fn forget(&mut self, folder: &Path) {
        let keep = |path: &PathBuf| path.parent() != Some(folder);
        self.map.retain(|path,_|keep(path));
        self.queue.retain(keep);
        if let Some(batch) = &mut self.running { batch.retain(keep); }
    }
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

    pub(crate) fn displayed_view(&self, side: GroupId) -> ViewMode {
        self.browser.group(side).map_or(ViewMode::Columns, |group| group.view())
    }

    pub(crate) fn thumbs_view(&self, side: GroupId) -> bool {
        self.displayed_view(side) == ViewMode::Thumbnails
    }

    /// Ctrl+1/2/3 belongs to the active tab. Navigation and hit testing must
    /// see the new mode even if the next command precedes the first paint.
    pub(crate) fn set_view(&mut self, miller: bool, tiles: bool, cx: &mut Context<Self>) {
        let side = self.active_side();
        let target = if miller { ViewMode::Columns } else if tiles { ViewMode::Thumbnails } else { ViewMode::List };
        self.smooth.cancel_group(side.0);
        if self.displayed_view(side) == target {
            self.motion.interrupt_navigation(side);
            cx.notify();
            return;
        }
        let folder = self.pane_path(side);
        let tab_id = self.browser.active_tab().id();
        let selected = self.selected.clone().filter(|p| p.parent() == Some(folder.as_path()));
        if let Some(change) = self.motion.modes.get_mut(&side).filter(|m| m.belongs_to(tab_id, &folder)) {
            change.retarget(selected);
        } else {
            let anchor = selected.or_else(|| {
                let (height, columns) = if self.thumbs_view(side) {
                    (tile_height() + TILE_GAP, self.thumb_columns.get(&side).copied().unwrap_or(1))
                } else { (crate::layout::row_height(), 1) };
                let top = self.scroll_handles.get(&(side, folder.clone())).map_or(0, |handle| {
                    let y = -handle.0.borrow().base_handle.offset().y / gpui::px(1.);
                    (y.max(0.) / height).floor() as usize * columns
                });
                self.folder_view(side, &folder).and_then(|(listing, order)| {
                    order.get(top).map(|&i| listing.entries[i].path.clone())
                })
            });
            let animate = crate::theme::animations() && !self.motion.spatial.get(&side).is_some_and(|m| m.active());
            self.motion.modes.insert(side, crate::mode_motion::PaneMotion { tab_id, folder, anchor, animate });
        }
        self.browser.active_group_mut().set_view(target);
        if tiles { self.thumb_columns.insert(side, columns(self.pane_width_for(side))); }
        self.motion.grids.remove(&side);
        self.motion.rows.retain(|(id, _), _| *id != side);
        self.motion.lists.retain(|(id, _), _| *id != side);
        self.motion.column_reveals.remove(&side);
        self.motion.column_presence.remove(&side);
        self.column_reveal_keys.remove(&side);
        self.motion.cancel_plate();
        cx.notify();
    }

    /// The picture of a tile, once made; asks for it otherwise. Only kinds
    /// that have a picture are asked for; the rest keep their icon.
    pub(crate) fn thumb(&mut self, path: &Path, cx: &mut Context<Self>) -> Option<PathBuf> {
        if let Some(found) = self.thumbs.get_touch(path) { return found; }
        let wanted = crate::wants_shell_thumbnail(path) || is_picture(path)
            || path.extension().is_some_and(|e| e.eq_ignore_ascii_case("dwg"));
        if !wanted || filemanager_core::archive::is_inside(path) { return None; }
        self.thumbs.request(path);
        self.pump_thumbs(cx);
        None
    }

    fn pump_thumbs(&mut self, cx: &mut Context<Self>) {
        if self.thumbs.running.is_some() { return; }
        // Folders no longer shown in tiles wait until they are again.
        let shown: Vec<PathBuf> = self.browser.leaves().into_iter()
            .filter(|&side| self.thumbs_view(side)).map(|side| self.pane_path(side)).collect();
        let (keep, drop): (VecDeque<PathBuf>, VecDeque<PathBuf>) = std::mem::take(&mut self.thumbs.queue).into_iter()
            .partition(|path| path.parent().is_some_and(|parent| shown.iter().any(|folder| folder == parent)));
        for path in drop { self.thumbs.map.remove(&path); }
        self.thumbs.queue = keep;
        if self.thumbs.queue.is_empty() { return; }
        let batch = self.thumbs.begin_batch();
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
                this.thumbs.finish_batch(made,|path| {
                    this.motion.picture_arrived(format!("thumb:{}",path.display()));
                });
                this.pump_thumbs(cx);
                cx.notify();
            });
        }).detach();
    }

    /// A folder changed: its pictures are made again.
    pub(crate) fn forget_thumbs(&mut self, folder: &Path) {
        self.thumbs.forget(folder);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_replaced_drawing_never_shows_the_previous_preview() {
        use std::path::PathBuf;
        let mut thumbs = super::Thumbs::default();
        let a = PathBuf::from("Alpha/РД/Схема.dwg");
        let b = PathBuf::from("Beta/РД/Схема.dwg");
        thumbs.request(&a);
        thumbs.request(&b);
        assert_eq!(thumbs.begin_batch(),[a.clone(),b.clone()]);
        thumbs.request(&PathBuf::from("Alpha/РД/Убрано.dwg"));
        thumbs.forget(a.parent().unwrap());
        thumbs.request(&a);
        let mut arrived = Vec::new();
        thumbs.finish_batch(vec![(a.clone(),Some("before.png".into())),(b.clone(),Some("beta.png".into()))],
            |path|arrived.push(path.to_owned()));
        assert_eq!(thumbs.map[&a].0,None,"obsolete image reached the replacement slot");
        assert_eq!(thumbs.map[&b].0,Some("beta.png".into()));
        assert_eq!(arrived,[b],"only a fresh picture should animate");
        assert_eq!(thumbs.begin_batch(),[a.clone()]);
        thumbs.finish_batch(vec![(a.clone(),Some("after.png".into()))],|path|assert_eq!(path,a));
        assert_eq!(thumbs.map[&a].0,Some("after.png".into()));
    }

    #[test]
    fn evicting_the_cache_cannot_resurrect_old_work_or_start_two_workers() {
        use std::path::PathBuf;
        let mut thumbs = super::Thumbs::default();
        let path = PathBuf::from("active.dwg");
        thumbs.request(&path);
        thumbs.begin_batch();
        for i in 0..super::CACHE_CAP { thumbs.request(&PathBuf::from(format!("{i}.dwg"))); }
        let newest = PathBuf::from("new.dwg");
        thumbs.request(&newest);
        thumbs.request(&path);
        assert!(thumbs.running.as_ref().unwrap().is_empty());
        thumbs.finish_batch(vec![(path.clone(),Some("before.png".into()))], |_| panic!("obsolete arrival"));
        assert!(thumbs.running.is_none());
        assert_eq!(thumbs.map[&path].0,None);
        // Recently requested thumbnails survive LRU eviction instead of wiping the whole cache.
        assert!(thumbs.map.contains_key(&newest));
        assert!(thumbs.map.contains_key(&PathBuf::from(format!("{}.dwg", super::CACHE_CAP - 1))));
        assert!(thumbs.map.len() < super::CACHE_CAP);
    }

    #[test]
    fn lru_eviction_preserves_touched_thumbnails() {
        use std::path::PathBuf;
        let mut thumbs = super::Thumbs::default();
        let hot = PathBuf::from("hot.dwg");
        let cold = PathBuf::from("cold.dwg");
        thumbs.request(&hot);
        thumbs.request(&cold);
        for i in 0..(super::CACHE_CAP - 2) {
            thumbs.request(&PathBuf::from(format!("f{i}.dwg")));
        }
        assert!(thumbs.get_touch(&hot).is_some());
        thumbs.request(&PathBuf::from("trigger.dwg"));
        assert!(thumbs.map.contains_key(&hot), "recently touched entry must survive eviction");
        assert!(!thumbs.map.contains_key(&cold), "oldest untouched entry must be evicted");
    }

    #[test]
    fn tiles_fill_the_pane_and_never_vanish() {
        assert_eq!(super::columns(0.), 1);
        assert_eq!(super::columns(100.), 1);
        assert_eq!(super::columns(24. + 3. * (super::tile_width() + super::TILE_GAP)), 3);
        assert_eq!(super::columns(23. + 3. * (super::tile_width() + super::TILE_GAP)), 2);
        assert_eq!(super::columns(1100.), 7);
    }
}
