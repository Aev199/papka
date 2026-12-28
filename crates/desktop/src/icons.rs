//! Program icons for files, as Explorer shows them (see core `file_icon`).
//! Fetched in the background, once per file type; the drawn icon stays until
//! the real one arrives, and on other systems.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use filemanager_core::file_icon;
use gpui::{AppContext, Context, Image, ImageFormat};

use crate::Explorer;

pub(crate) const ENABLED_KEY: &str = "system_icons";

const CACHE_CAP: usize = 3000;
const EVICT_COUNT: usize = 750;

pub(crate) struct Icons {
    pub(crate) enabled: bool,
    /// None: asked for, or Windows had no icon. Second element is recency stamp.
    map: HashMap<String, (Option<Arc<Image>>, u64)>,
    clock: u64,
    queue: VecDeque<(String, PathBuf)>,
    running: Option<Arc<()>>,
    /// Listing each folder was scanned in; a new listing is scanned again.
    scanned: HashMap<PathBuf, usize>,
    /// 32 px icons for high-DPI screens.
    large: bool,
    generic: Option<(bool, Option<Vec<u8>>)>,
}

impl Icons {
    pub(crate) fn new(enabled: bool) -> Icons {
        Icons { enabled, map: HashMap::new(), clock: 0, queue: VecDeque::new(), running: None, scanned: HashMap::new(), large: false, generic: None }
    }

    fn tick(&mut self) -> u64 {
        self.clock = self.clock.wrapping_add(1);
        self.clock
    }

    fn evict_oldest(&mut self) {
        if self.map.len() < CACHE_CAP { return; }
        let mut by_age: Vec<(u64, String)> = self.map.iter()
            .map(|(k, (_, stamp))| (*stamp, k.clone())).collect();
        let drop_n = EVICT_COUNT.min(by_age.len());
        by_age.select_nth_unstable_by_key(drop_n.saturating_sub(1), |(stamp, _)| *stamp);
        let evicted: std::collections::HashSet<String> = by_age.into_iter().take(drop_n).map(|(_, k)| k).collect();
        self.map.retain(|k, _| !evicted.contains(k));
        self.queue.retain(|(k, _)| !evicted.contains(k));
        self.scanned.clear();
    }

    fn update_density(&mut self, scale: f32) {
        let large = scale >= 1.5;
        if self.large == large { return; }
        self.large = large;
        self.map.clear();
        self.scanned.clear();
        self.queue.clear();
        self.generic = None;
    }

    // Toggling Shell icons replaces this state. An old worker must not
    // publish into the new cache, or free the slot of a newer worker.
    fn finish_batch(&mut self, ticket: &Arc<()>) -> bool {
        if !self.running.as_ref().is_some_and(|running| Arc::ptr_eq(running, ticket)) {
            return false;
        }
        self.running = None;
        true
    }
}

impl Explorer {
    /// The program icon of `path`, once fetched.
    pub(crate) fn system_icon(&self, path: &Path) -> Option<Arc<Image>> {
        if !self.icons.enabled { return None; }
        self.icons.map.get(&file_icon::icon_key(path)).and_then(|(img, _)| img.clone())
    }

    /// Queues icons for the files of the folders on screen.
    pub(crate) fn request_icons(&mut self, scale: f32, cx: &mut Context<Self>) {
        if !cfg!(windows) || !self.icons.enabled { return; }
        self.icons.update_density(scale);
        self.icons.scanned.retain(|folder, _| self.dirs.cache.contains_key(folder));
        for folder in self.visible_directories() {
            let Some(listing) = self.dirs.cache.get(&folder) else { continue };
            let id = Arc::as_ptr(listing) as usize;
            if self.icons.scanned.get(&folder) == Some(&id) { continue; }
            self.icons.scanned.insert(folder, id);
            for entry in listing.entries.iter().filter(|entry| !entry.is_directory) {
                let key = file_icon::icon_key(&entry.path);
                let stamp = self.icons.tick();
                if let Some(slot) = self.icons.map.get_mut(&key) {
                    slot.1 = stamp;
                } else {
                    self.icons.evict_oldest();
                    self.icons.map.insert(key.clone(), (None, stamp));
                    self.icons.queue.push_back((key, entry.path.clone()));
                }
            }
        }
        self.run_icon_queue(cx);
    }

    fn run_icon_queue(&mut self, cx: &mut Context<Self>) {
        if self.icons.running.is_some() || self.icons.queue.is_empty() { return; }
        let ticket = Arc::new(());
        self.icons.running = Some(ticket.clone());
        let batch: Vec<(String, PathBuf)> = self.icons.queue.drain(..).collect();
        let large = self.icons.large;
        let cached = self.icons.generic.as_ref().filter(|(size, _)| *size == large)
            .map(|(_, png)| png.clone());
        let task = cx.background_spawn(async move {
            // Compare at the same DPI, once per batch in the worker. Preserve
            // real associations and never replace an executable's own icon.
            let generic = cached.unwrap_or_else(|| file_icon::shell_icon_png(
                Path::new("x.papka-unassociated-8df6cb21"), large).ok());
            let fetched = batch.into_iter().map(|(key, path)| {
                let png = file_icon::shell_icon_png(&path, large).ok()
                    .filter(|bytes| file_icon::has_own_icon(&path) || Some(bytes) != generic.as_ref());
                (key, png)
            }).collect::<Vec<_>>();
            (generic, fetched)
        });
        cx.spawn(async move |this, cx| {
            let (generic, fetched) = task.await;
            let _ = this.update(cx, |this, cx| {
                if !this.icons.finish_batch(&ticket) { return; }
                if this.icons.large == large {
                    this.icons.generic = Some((large, generic));
                    for (key, png) in fetched {
                        let image = png.map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png)));
                        let stamp = this.icons.tick();
                        this.icons.map.insert(key, (image, stamp));
                    }
                }
                cx.notify();
                this.run_icon_queue(cx);
            });
        }).detach();
    }

    pub(crate) fn set_system_icons(&mut self, enabled: bool) {
        if self.icons.enabled == enabled { return; }
        self.icons = Icons::new(enabled);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_changes_discard_only_stale_icon_requests() {
        let mut icons = Icons::new(true);
        for scale in [1., 1.25, 1.5, 1.75, 2., 1.25, 1.] {
            let stamp = icons.tick();
            icons.map.insert("dwg".into(), (None, stamp));
            icons.queue.push_back(("dwg".into(), "plan.dwg".into()));
            icons.scanned.insert("plans".into(), 1);
            icons.generic = Some((icons.large, None));
            let changed = (scale >= 1.5) != icons.large;
            icons.update_density(scale);
            assert_eq!(icons.large, scale >= 1.5);
            assert_eq!(icons.map.is_empty(), changed);
            assert_eq!(icons.queue.is_empty(), changed);
            assert_eq!(icons.scanned.is_empty(), changed);
            assert_eq!(icons.generic.is_none(), changed);
        }
    }

    #[test]
    fn icon_lru_eviction_keeps_recent_keys() {
        let mut icons = Icons::new(true);
        for i in 0..CACHE_CAP {
            let stamp = icons.tick();
            icons.map.insert(format!("k{i}"), (None, stamp));
        }
        // Touch the oldest entry so it stays hot.
        let hot_stamp = icons.tick();
        icons.map.get_mut("k0").unwrap().1 = hot_stamp;
        icons.evict_oldest();
        assert!(icons.map.contains_key("k0"));
        assert!(!icons.map.contains_key("k1"));
        assert_eq!(icons.map.len(), CACHE_CAP - EVICT_COUNT);
    }

    #[test]
    fn toggling_icons_does_not_accept_a_previous_profiles_worker() {
        let mut icons = Icons::new(true);
        let old = Arc::new(());
        let current = Arc::new(());
        icons.running = Some(current.clone());
        assert!(!icons.finish_batch(&old));
        assert!(icons.finish_batch(&current));
        assert!(!icons.finish_batch(&current));
    }
}
