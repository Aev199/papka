//! Folder listings kept between renders: what is loaded, what is being
//! read, and which result may still be stored when a scan comes back.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Listings kept at most; folders on screen do not count against it.
const SLOTS: usize = 16;

pub(crate) struct DirectoryCache<L> {
    pub(crate) cache: HashMap<PathBuf, Arc<L>>,
    pub(crate) errors: HashMap<PathBuf, String>,
    loading: HashMap<PathBuf, (u64, std::time::Instant)>,
    /// Changed while being read: read once more when the scan returns.
    dirty: HashSet<PathBuf>,
    order: VecDeque<PathBuf>,
    error_order: VecDeque<PathBuf>,
    request: u64,
    /// Folders an F5 is reading again; the status says «Обновлено» once
    /// none is left.
    refreshing: HashSet<PathBuf>,
    refresh_partial: bool,
}

impl<L> Default for DirectoryCache<L> {
    fn default() -> Self {
        Self { cache: HashMap::new(), errors: HashMap::new(), loading: HashMap::new(), dirty: HashSet::new(),
            order: VecDeque::new(), error_order: VecDeque::new(), request: 0, refreshing: HashSet::new(), refresh_partial: false }
    }
}

/// What became of a scan's result.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Finished {
    /// A newer scan of the folder is running; this one is dropped.
    Stale,
    /// The folder changed meanwhile: read it again.
    Reload,
    Stored,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refresh {
    Complete,
    Partial,
}

impl<L> DirectoryCache<L> {
    pub(crate) fn is_loading(&self, folder: &Path) -> bool { self.loading.contains_key(folder) }

    pub(crate) fn pending(&self, folder: &Path, request: u64) -> bool {
        self.loading.get(folder).is_some_and(|(id, _)| *id == request)
    }

    pub(crate) fn loading_ms(&self, folder: &Path) -> Option<u128> {
        self.loading.get(folder).map(|(_, started)| started.elapsed().as_millis())
    }

    pub(crate) fn invalidate_hidden(&mut self, folder: &Path) {
        // A watch event can arrive after switching away, while the old
        // scan is still in flight. Forget its token, not the worker: its
        // completion still releases the network slot, but cannot store rows.
        self.loading.remove(folder);
        self.dirty.remove(folder);
        self.cache.remove(folder);
        self.errors.remove(folder);
        self.order.retain(|path| path != folder);
        self.error_order.retain(|path| path != folder);
    }

    /// An F5: these folders are read again.
    pub(crate) fn start_refresh(&mut self, folders: impl IntoIterator<Item = PathBuf>) {
        self.refreshing = folders.into_iter().collect();
        self.refresh_partial = false;
    }

    /// Complete F5 once. Its outcome includes earlier failures, even if
    /// the last directory is readable. A dropped hidden read has no snapshot.
    pub(crate) fn refresh_ended(&mut self, folder: &Path) -> Option<Refresh> {
        if !self.refreshing.remove(folder) { return None; }
        self.refresh_partial |= !self.cache.contains_key(folder);
        if !self.refreshing.is_empty() { return None; }
        Some(if self.refresh_partial { Refresh::Partial } else { Refresh::Complete })
    }

    /// The number of the scan to start, or `None` when nothing is to be read:
    /// the folder is known (and not forced), or a scan is already running.
    pub(crate) fn begin(&mut self, folder: &Path, force: bool) -> Option<u64> {
        if !force && (self.cache.contains_key(folder) || self.loading.contains_key(folder) || self.errors.contains_key(folder)) {
            return None;
        }
        if force && self.loading.contains_key(folder) {
            // Keep the event until the in-flight scan finishes. A scan can
            // otherwise overwrite the invalidation with a stale snapshot.
            self.dirty.insert(folder.to_path_buf());
            return None;
        }
        // A monotonically increasing request ID prevents a slower, outdated
        // result from replacing a user-requested refresh.
        self.request = self.request.wrapping_add(1);
        // Keep the visible snapshot until its replacement is ready.
        self.errors.remove(folder);
        self.error_order.retain(|path| path != folder);
        self.loading.insert(folder.to_path_buf(), (self.request, std::time::Instant::now()));
        Some(self.request)
    }

    /// Stores the result of scan `request`. Folders in `visible` are never
    /// evicted: dropping one would load it again at once, and so on forever.
    pub(crate) fn finish(&mut self, folder: &Path, request: u64, result: Result<L, String>, visible: &HashSet<PathBuf>) -> Finished {
        if !self.pending(folder, request) { return Finished::Stale; }
        self.loading.remove(folder);
        if self.dirty.remove(folder) { return Finished::Reload; }
        match result {
            Ok(listing) => {
                self.order.retain(|old| old != folder);
                self.order.push_back(folder.to_path_buf());
                self.cache.insert(folder.to_path_buf(), Arc::new(listing));
                let mut kept = VecDeque::new();
                while self.order.len() + kept.len() > SLOTS {
                    let Some(old) = self.order.pop_front() else { break };
                    if visible.contains(&old) { kept.push_back(old); } else { self.cache.remove(&old); }
                }
                kept.append(&mut self.order);
                self.order = kept;
            }
            Err(error) => {
                self.cache.remove(folder);
                self.order.retain(|path| path != folder);
                self.errors.insert(folder.to_path_buf(), error);
                self.error_order.retain(|path| path != folder);
                self.error_order.push_back(folder.to_path_buf());
                let mut kept = VecDeque::new();
                while self.error_order.len() + kept.len() > SLOTS {
                    let Some(old) = self.error_order.pop_front() else { break };
                    if visible.contains(&old) { kept.push_back(old); } else { self.errors.remove(&old); }
                }
                kept.append(&mut self.error_order);
                self.error_order = kept;
            }
        }
        Finished::Stored
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none() -> HashSet<PathBuf> { HashSet::new() }

    #[test]
    fn a_known_folder_is_not_read_again_unless_forced() {
        let mut dirs = DirectoryCache::<u32>::default();
        let a = Path::new("a");
        let first = dirs.begin(a, false).unwrap();
        assert!(dirs.is_loading(a));
        assert_eq!(dirs.begin(a, false), None, "already being read");
        assert_eq!(dirs.finish(a, first, Ok(1), &none()), Finished::Stored);
        assert_eq!(dirs.begin(a, false), None, "already known");
        assert!(dirs.begin(a, true).is_some());
        assert_eq!(dirs.cache.get(a).map(|v| **v), Some(1), "refresh keeps the displayed snapshot");
    }

    #[test]
    fn a_refresh_ends_once_and_retains_an_earlier_failure() {
        let mut dirs = DirectoryCache::<u32>::default();
        let (a, b) = (Path::new("a"), Path::new("b"));
        dirs.start_refresh([a.to_owned(), b.to_owned()]);
        let read = dirs.begin(a, true).unwrap();
        dirs.finish(a, read, Err("offline".into()), &none());
        assert_eq!(dirs.refresh_ended(a), None);
        assert_eq!(dirs.refresh_ended(Path::new("unrelated")), None);
        let read = dirs.begin(b, true).unwrap();
        dirs.finish(b, read, Ok(1), &none());
        assert_eq!(dirs.refresh_ended(b), Some(Refresh::Partial));
        assert_eq!(dirs.refresh_ended(b), None);

        // An error outside the next refresh must not taint it.
        dirs.start_refresh([b.to_owned()]);
        let read = dirs.begin(b, true).unwrap();
        dirs.finish(b, read, Ok(2), &none());
        assert_eq!(dirs.refresh_ended(b), Some(Refresh::Complete));
    }

    #[test]
    fn a_discarded_network_refresh_is_not_reported_as_success() {
        let mut dirs = DirectoryCache::<u32>::default();
        let a = Path::new("a");
        let first = dirs.begin(a, false).unwrap();
        dirs.finish(a, first, Ok(1), &none());
        dirs.start_refresh([a.to_owned()]);
        dirs.invalidate_hidden(a);
        assert_eq!(dirs.refresh_ended(a), Some(Refresh::Partial));
        assert_eq!(dirs.refresh_ended(a), None);
    }

    #[test]
    fn invalidating_a_hidden_folder_retires_its_pending_scan_and_dirty_retry() {
        let folder = Path::new("project/RD");
        for failed in [false,true] {
            for before_return in [true,false] {
                for dirty in [false,true] {
                    let mut dirs = DirectoryCache::<u32>::default();
                    let first = dirs.begin(folder,false).unwrap();
                    dirs.finish(folder,first,Ok(1),&none());
                    dirs.start_refresh([folder.to_owned()]);
                    let old = dirs.begin(folder,true).unwrap();
                    if dirty { assert_eq!(dirs.begin(folder,true),None); }
                    // A watcher event arrived after switching away or entering search.
                    dirs.invalidate_hidden(folder);
                    assert_eq!(dirs.refresh_ended(folder),Some(Refresh::Partial));
                    assert_eq!(dirs.refresh_ended(folder),None);
                    let stale = || if failed { Err("offline".into()) } else { Ok(2) };
                    if before_return {
                        assert_eq!(dirs.finish(folder,old,stale(),&none()),Finished::Stale);
                    }
                    assert!(!dirs.is_loading(folder));
                    let fresh = dirs.begin(folder,false).expect("return must read the directory");
                    assert_eq!(dirs.finish(folder,fresh,Ok(3),&none()),Finished::Stored);
                    if !before_return {
                        assert_eq!(dirs.finish(folder,old,stale(),&none()),Finished::Stale);
                    }
                    assert_eq!(*dirs.cache[folder],3);
                    assert!(!dirs.errors.contains_key(folder));
                }
            }
        }
    }

    #[test]
    fn a_change_during_a_scan_reads_the_folder_once_more() {
        let mut dirs = DirectoryCache::<u32>::default();
        let a = Path::new("a");
        let first = dirs.begin(a, false).unwrap();
        assert_eq!(dirs.begin(a, true), None);
        assert_eq!(dirs.finish(a, first, Ok(1), &none()), Finished::Reload);
        assert!(!dirs.cache.contains_key(a), "the stale snapshot is not stored");
        let second = dirs.begin(a, true).unwrap();
        assert_eq!(dirs.finish(a, second, Ok(2), &none()), Finished::Stored);
        assert_eq!(dirs.cache.get(a).map(|listing| **listing), Some(2));
    }

    #[test]
    fn refresh_keeps_rows_through_a_dirty_retry_and_replaces_them_together() {
        let mut dirs = DirectoryCache::<u32>::default(); let a = Path::new("a");
        let first = dirs.begin(a, false).unwrap(); dirs.finish(a, first, Ok(1), &none());
        let shown = dirs.cache[a].clone();
        let refresh = dirs.begin(a, true).unwrap();
        assert!(std::sync::Arc::ptr_eq(&shown, &dirs.cache[a]));
        dirs.begin(a, true);
        assert_eq!(dirs.finish(a, refresh, Ok(2), &none()), Finished::Reload);
        assert!(std::sync::Arc::ptr_eq(&shown, &dirs.cache[a]));
        let retry = dirs.begin(a, true).unwrap();
        dirs.finish(a, retry, Ok(3), &none());
        assert_eq!(*dirs.cache[a], 3);
        let failed = dirs.begin(a, true).unwrap();
        dirs.finish(a, failed, Err("нет доступа".into()), &none());
        assert!(!dirs.cache.contains_key(a), "failure must not present stale rows as current");
        assert_eq!(dirs.errors[a], "нет доступа");
    }

    #[test]
    fn an_outdated_scan_does_not_replace_a_newer_one() {
        let mut dirs = DirectoryCache::<u32>::default();
        let a = Path::new("a");
        let first = dirs.begin(a, false).unwrap();
        assert!(dirs.pending(a, first));
        assert!(dirs.loading_ms(a).is_some());
        assert_eq!(dirs.finish(a, first + 1, Ok(9), &none()), Finished::Stale);
        assert!(dirs.is_loading(a));
        assert_eq!(dirs.finish(a, first, Ok(1), &none()), Finished::Stored);
        assert_eq!(dirs.loading_ms(a), None);
        let next = dirs.begin(a, true).unwrap();
        assert!(dirs.pending(a, next));
        assert!(!dirs.pending(a, first));
    }

    #[test]
    fn an_error_is_kept_until_a_forced_read() {
        let mut dirs = DirectoryCache::<u32>::default();
        let a = Path::new("a");
        let first = dirs.begin(a, false).unwrap();
        dirs.finish(a, first, Err("нет доступа".into()), &none());
        assert_eq!(dirs.errors.get(a).map(String::as_str), Some("нет доступа"));
        assert_eq!(dirs.begin(a, false), None);
        assert!(dirs.begin(a, true).is_some());
        assert!(dirs.errors.is_empty());
    }

    #[test]
    fn failed_listings_are_bounded_and_visible_errors_retained() {
        let mut dirs = DirectoryCache::<usize>::default();
        let visible = [PathBuf::from("0")].into_iter().collect();
        for index in 0..SLOTS+10 {
            let path = PathBuf::from(index.to_string());
            let id = dirs.begin(&path,false).unwrap();
            dirs.finish(&path,id,Err("offline".into()),&visible);
        }
        assert_eq!(dirs.errors.len(),SLOTS);
        assert!(dirs.errors.contains_key(Path::new("0")));
        assert!(!dirs.errors.contains_key(Path::new("1")));
        dirs.invalidate_hidden(Path::new("0"));
        assert!(dirs.begin(Path::new("0"),false).is_some());
    }
    #[test]
    fn old_listings_are_dropped_but_never_visible_ones() {
        let mut dirs = DirectoryCache::<usize>::default();
        let visible: HashSet<PathBuf> = [PathBuf::from("0")].into();
        for index in 0..SLOTS + 4 {
            let folder = PathBuf::from(index.to_string());
            let request = dirs.begin(&folder, false).unwrap();
            dirs.finish(&folder, request, Ok(index), &visible);
        }
        assert_eq!(dirs.cache.len(), SLOTS);
        assert!(dirs.cache.contains_key(Path::new("0")), "on screen");
        assert!(!dirs.cache.contains_key(Path::new("1")));
        assert!(dirs.cache.contains_key(Path::new("19")));
    }
}
