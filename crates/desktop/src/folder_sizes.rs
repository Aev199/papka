//! Bounded background folder-size queue. Explicit requests take priority;
//! automatic requests are limited to visible local folders. Running walks
//! have their own cancellation token and stale completions cannot refill cache.
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak, atomic::{AtomicBool, Ordering}};

use filemanager_core::folder_size::{measure, FolderSize};
use gpui::{AppContext, Context};

use crate::Explorer;

// Keep I/O bounded even on machines with many cores.
const MAX_WALKS: usize = 3;
const MAX_KNOWN: usize = 2048;

#[derive(Default)]
pub(crate) struct FolderSizes {
    /// Measured folders; None while queued or running.
    pub(crate) known: HashMap<PathBuf, Option<FolderSize>>,
    selection: Option<SelectionSize>,
    queue: VecDeque<PathBuf>,
    requested: HashSet<PathBuf>,
    running: HashMap<PathBuf, Arc<AtomicBool>>,
    // Weak snapshot identity: no large listing kept alive by size scheduling.
    scheduled: HashMap<PathBuf, (Weak<filemanager_core::browser::Listing>, bool)>,
    visible: Option<HashSet<PathBuf>>,
    pub(crate) revision: u64,
    notify_pending: bool,
}

// Keep the running sum independent of redraws and unrelated folder completions.
#[derive(Default)]
struct SelectionSize {
    paths: Weak<Vec<PathBuf>>,
    listing: Weak<filemanager_core::browser::Listing>,
    search: Option<(u64, usize)>,
    folders: HashSet<PathBuf>,
    breakdown: Option<(usize,usize,String)>,
    pending: HashSet<PathBuf>,
    bytes: u64,
    partial: bool,
}

impl SelectionSize {
    fn add(&mut self, size: FolderSize) {
        self.bytes = self.bytes.saturating_add(size.bytes);
        self.partial |= !size.complete;
    }

    fn label(&self) -> String {
        let size = filemanager_core::format::format_size(self.bytes);
        if !self.pending.is_empty() && self.bytes == 0 { "Считаем…".into() }
        else if self.partial || !self.pending.is_empty() { format!("≥ {size}") }
        else { size }
    }
}

impl FolderSizes {
    fn replace_selection(&mut self, next: Option<SelectionSize>) {
        let previous = std::mem::replace(&mut self.selection, next);
        let selected = |p: &Path| self.selection.as_ref().is_some_and(|s| s.pending.contains(p));
        if let Some(old) = previous {
            for path in old.folders {
                if self.selection.as_ref().is_some_and(|s| s.folders.contains(&path)) || self.requested.contains(&path)
                    || path.parent().is_some_and(|p| self.scheduled.contains_key(p)) { continue; }
                // Selection is a consumer of the measurement, not its owner.
                // Keep finished results (including partial totals) for the
                // rows, inspector and subsequent selections.
                if matches!(self.known.get(&path), Some(Some(_))) { continue; }
                if let Some(token) = self.running.get(&path) { token.store(true, Ordering::Relaxed); }
                self.known.remove(&path);
            }
            self.queue.retain(|p| self.known.contains_key(p));
        }
        if let Some(next) = &self.selection {
            for path in &next.pending {
                if !self.known.contains_key(path) {
                    self.known.insert(path.clone(), None);
                    self.queue.push_back(path.clone());
                }
            }
            if next.pending.is_empty() { return; }
            self.queue.make_contiguous().sort_by_key(|p| {
                if self.requested.contains(p) { 0 } else if selected(p) { 1 } else { 2 }
            });
        }
    }

    pub(crate) fn breakdown(&self) -> Option<&(usize,usize,String)> {
        self.selection.as_ref()?.breakdown.as_ref()
    }

    pub(crate) fn selected_details(
        &self,
        listing: &filemanager_core::browser::Listing,
        marked: &filemanager_core::marked::Marked,
    ) -> Option<(usize,usize,String)> {
        // The same measurements as the file list. Do not start a recursive
        // walk just because the inspector is open, especially on a share.
        let (mut files, mut folders) = (0,0);
        let mut bytes = 0u64;
        let mut complete = true;
        for entry in listing.entries.iter().filter(|e| marked.contains(&e.path)) {
            if entry.is_directory {
                folders += 1;
                if let Some(Some(size)) = self.known.get(&entry.path) {
                    complete &= size.complete;
                    bytes = bytes.checked_add(size.bytes)?;
                } else {
                    complete = false;
                }
            } else {
                files += 1;
                bytes = bytes.checked_add(entry.size)?;
            }
            if files + folders == marked.len() { break; }
        }
        if files + folders != marked.len() { return None; }
        let size = filemanager_core::format::format_size(bytes);
        let shown = if complete { size } else if bytes > 0 { format!("≥ {size}") } else { "—".into() };
        Some((files,folders,shown))
    }

    fn enqueue(&mut self, path: PathBuf, explicit: bool) {
        if explicit {
            self.requested.insert(path.clone());
            self.queue.retain(|p| p != &path);
        } else if self.known.contains_key(&path) {
            return;
        }
        self.known.insert(path.clone(), None);
        if self.running.get(&path).is_some_and(|token| !token.load(Ordering::Relaxed)) {
            // Promote an existing walk, not a duplicate one.
            return;
        }
        if explicit { self.queue.push_front(path); }
        else { self.queue.push_back(path); }
    }

    fn wanted(&self, path: &Path, visible: &HashSet<PathBuf>) -> bool {
        self.requested.contains(path)
            || self.selection.as_ref().is_some_and(|s| s.pending.contains(path))
            || path.parent().is_some_and(|parent| visible.contains(parent))
    }

    fn reconcile(&mut self, visible: &HashSet<PathBuf>) {
        if self.visible.as_ref() == Some(visible) { return; }
        self.scheduled.retain(|p, _| visible.contains(p));
        // A folder no longer watched must be measured again on return.
        self.known.retain(|p, _| {
            self.requested.contains(p)
                || self.selection.as_ref().is_some_and(|s| s.folders.contains(p))
                || p.parent().is_some_and(|parent| visible.contains(parent))
        });
        self.visible = Some(visible.clone());
        let unwanted: Vec<_> = self.queue.iter().chain(self.running.keys())
            .filter(|path| !self.wanted(path, visible)).cloned().collect();
        for path in unwanted {
            self.queue.retain(|p| p != &path);
            if let Some(token) = self.running.get(&path) {
                token.store(true, Ordering::Relaxed);
            }
            self.known.remove(&path);
            if let Some(parent) = path.parent() { self.scheduled.remove(parent); }
        }
        self.revision = self.revision.wrapping_add(1);
    }

    /// Process a batch in one pass over cached sizes, including ancestors
    /// of edited files and descendants of moved trees.
    pub(crate) fn invalidate_batch(&mut self, changed: &HashSet<PathBuf>, parents: &HashSet<PathBuf>) {
        if changed.is_empty() || (self.known.is_empty() && self.running.is_empty()) { return; }
        let ancestors: HashSet<_> = parents.iter().flat_map(|p| p.ancestors()).collect();
        self.invalidate(|p| ancestors.contains(p) || p.ancestors().any(|a| changed.contains(a)));
    }

    fn invalidate(&mut self, changed: impl Fn(&Path) -> bool) {
        let paths: HashSet<_> = self.known.keys().chain(self.running.keys())
            .filter(|path| changed(path)).cloned().collect();
        if paths.is_empty() { return; }
        if let Some(s) = &mut self.selection { s.paths = Weak::new(); }
        self.queue.retain(|p| !paths.contains(p));
        for path in paths {
            if let Some(parent) = path.parent() { self.scheduled.remove(parent); }
            self.known.remove(&path);
            if let Some(token) = self.running.get(&path) {
                token.store(true, Ordering::Relaxed);
            }
            if self.requested.contains(&path) {
                self.known.insert(path.clone(), None);
                self.queue.push_front(path);
            }
        }
        self.revision = self.revision.wrapping_add(1);
    }

    fn next(&mut self) -> Option<(PathBuf, Arc<AtomicBool>)> {
        if self.running.len() >= MAX_WALKS { return None; }
        let index = self.queue.iter().position(|path| !self.running.contains_key(path))?;
        let path = self.queue.remove(index)?;
        let token = Arc::new(AtomicBool::new(false));
        self.running.insert(path.clone(), token.clone());
        Some((path, token))
    }

    /// Release the occupied slot even when canceled. The token is the job's
    /// identity; invalidation or navigation can never publish an old result.
    #[cfg(test)]
    fn finish(&mut self, path: &Path, token: &Arc<AtomicBool>, size: FolderSize) -> Option<bool> {
        self.finish_with(path, token, size, true)
    }

    fn finish_with(&mut self, path: &Path, token: &Arc<AtomicBool>, size: FolderSize, bump_revision: bool) -> Option<bool> {
        if !self.running.get(path).is_some_and(|current| Arc::ptr_eq(current, token)) { return None; }
        self.running.remove(path);
        if token.load(Ordering::Relaxed) { return None; }
        if let Some(s) = &mut self.selection && s.pending.remove(path) { s.add(size); }
        self.known.insert(path.to_path_buf(), Some(size));
        if self.known.len() > MAX_KNOWN {
            let visible = self.visible.as_ref();
            self.known.retain(|p, _| {
                p == path
                    || self.requested.contains(p)
                    || self.running.contains_key(p)
                    || self.selection.as_ref().is_some_and(|s| s.folders.contains(p))
                    || visible.is_some_and(|set| p.parent().is_some_and(|parent| set.contains(parent)))
            });
        }
        if bump_revision {
            self.revision = self.revision.wrapping_add(1);
        }
        Some(self.requested.remove(path))
    }
}

impl Explorer {
    pub(crate) fn selection_volume(&mut self, multi: bool, cx: &mut Context<Self>) -> Option<String> {
        if !multi {
            if self.sizes.selection.is_some() { self.sizes.replace_selection(None); }
            return None;
        }
        let search = self.search.active.then_some((self.search.displayed_generation, self.search.hits.len()));
        let listing = if search.is_none() {
            self.marked[0].parent().and_then(|p| self.dirs.cache.get(p))
        } else { None };
        let paths = Arc::downgrade(&self.marked.drag_snapshot());
        let snapshot = listing.map(Arc::downgrade).unwrap_or_default();
        let details = self.show_inspector && !self.operation_review;
        if let Some(s) = &self.sizes.selection && (!details || s.breakdown.is_some()) && s.paths.ptr_eq(&paths)
            && s.listing.ptr_eq(&snapshot) && s.search == search { return Some(s.label()); }
        let mut sum = SelectionSize { paths, listing: snapshot, search, ..Default::default() };
        let mut found = 0;
        let mut folders = 0;
        let mut types = HashMap::new();
        let mut include = |path: &Path, directory: bool, link: bool, bytes: u64| {
            if !self.marked.contains(path) { return; }
            found += 1;
            if details {
                if directory { folders += 1; }
                else {
                    let ext = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
                    *types.entry(ext).or_insert(0) += 1;
                }
            }
            // Search results can include a selected folder and its descendants.
            if search.is_some() && path.ancestors().skip(1).any(|p| self.marked.contains(p)) { return; }
            if !directory { sum.bytes = sum.bytes.saturating_add(bytes); }
            else if link { sum.partial = true; }
            else {
                sum.folders.insert(path.to_path_buf());
                if let Some(Some(size)) = self.sizes.known.get(path) { sum.add(*size); }
                else { sum.pending.insert(path.to_path_buf()); }
            }
        };
        if let Some(listing) = listing {
            for e in &listing.entries { include(&e.path, e.is_directory, e.is_symlink, e.size); }
        } else if search.is_some() {
            for h in &self.search.hits { include(&h.path, h.is_dir, false, h.size); }
        }
        if found != self.marked.len() {
            self.sizes.replace_selection(None);
            return None;
        }
        if details { sum.breakdown = Some((found - folders, folders, crate::inspector::file_types(types))); }
        let label = sum.label();
        self.sizes.replace_selection(Some(sum));
        self.run_size_queue(cx);
        Some(label)
    }

    fn visible_size_parents(&self) -> HashSet<PathBuf> {
        if self.search.active { return HashSet::new(); }
        // Match the actual watched directories, including Miller columns
        // and network shares where automatic walks are not started.
        self.visible_directories().into_iter().collect()
    }

    pub(crate) fn measure_selection(&mut self, cx: &mut Context<Self>) {
        if self.card_covers_list() { return; }
        if self.marked.len() > 1 {
            // Refresh completed totals, sharing pending walks with the list.
            self.selection_volume(true, cx);
            if let Some(sum) = &mut self.sizes.selection {
                for path in &sum.folders {
                    if !sum.pending.contains(path) { self.sizes.known.remove(path); }
                }
                sum.paths = Weak::new();
            }
            self.sizes.revision = self.sizes.revision.wrapping_add(1);
            self.status = match self.selection_volume(true, cx) {
                Some(_) if self.sizes.selection.as_ref().is_some_and(|s| !s.pending.is_empty()) => String::new(),
                Some(size) => format!("Размер выделения · {size}"),
                None => "Размер выделения недоступен".into(),
            };
        } else if let Some(path) = self.marked.first().or(self.selected.as_ref()).cloned() {
            let info = if self.search.active {
                self.search.hits.iter().find(|h| h.path == path).map(|h| (h.is_dir,h.size))
            } else {
                path.parent().and_then(|p| self.dirs.cache.get(p))
                    .and_then(|listing| crate::keys::entry_at(listing,&path)).map(|e| (e.is_directory,e.size))
            };
            match info {
                Some((true,_)) => { self.measure_folders(vec![path],cx); return; }
                Some((false,n)) if n < 1024 => self.status = format!("Размер файла · {n} Б"),
                Some((false,n)) => self.status = format!("Размер файла · {} ({n} Б)", filemanager_core::format::format_size(n)),
                None => self.status = "Размер недоступен".into(),
            }
        } else { self.status = "Выберите файл или папку".into(); }
        cx.notify();
    }

    /// Measures paths explicitly, including network shares.
    pub(crate) fn measure_folders(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let paths: Vec<PathBuf> = paths.into_iter().filter(|path| !filemanager_core::archive::is_inside(path)).collect();
        if paths.is_empty() {
            self.status = "Размер папки внутри архива недоступен".into();
            cx.notify();
            return;
        }
        if let Some(sum) = &mut self.sizes.selection { sum.paths = Weak::new(); }
        for path in paths.iter().rev() { self.sizes.enqueue(path.clone(), true); }
        self.context_menu = None;
        self.status = if paths.len() == 1 { "Считаем размер папки…".into() } else { format!("Считаем размер папок: {}", paths.len()) };
        self.reconcile_folder_sizes(cx);
        cx.notify();
    }

    pub(crate) fn auto_folder_sizes(&mut self, folder: &Path, cx: &mut Context<Self>) {
        if filemanager_core::path_utils::is_network_path(folder)
            || filemanager_core::archive::split(folder).is_some() || self.search.active { return; }
        let Some(listing) = self.dirs.cache.get(folder) else { return };
        let snapshot = Arc::downgrade(listing);
        if self.sizes.scheduled.get(folder).is_some_and(|(old, hidden)|
            Weak::ptr_eq(old, &snapshot) && *hidden == self.show_hidden) { return; }
        self.sizes.scheduled.insert(folder.to_path_buf(), (snapshot, self.show_hidden));
        let children: Vec<_> = listing.entries.iter()
            .filter(|e| e.is_directory && !e.is_symlink && (self.show_hidden || !e.hidden))
            .map(|e| e.path.clone()).filter(|p| !self.sizes.known.contains_key(p)).collect();
        for path in children { self.sizes.enqueue(path, false); }
        self.run_size_queue(cx);
    }

    /// Explicit refresh invalidates the folder, its visible children and
    /// measured ancestors (their aggregate may have changed).
    pub(crate) fn forget_sizes(&mut self, folder: &Path) {
        self.sizes.invalidate(|path| folder.starts_with(path) || path.parent() == Some(folder));
    }

    /// Filesystem changes invalidate aggregate ancestors and moved/deleted trees.
    pub(crate) fn invalidate_size_path(&mut self, changed: &Path) {
        let changed = filemanager_core::path_utils::normalize_extended_path(changed);
        self.sizes.invalidate(|path| changed.starts_with(path) || path.starts_with(&changed));
    }

    pub(crate) fn reconcile_folder_sizes(&mut self, cx: &mut Context<Self>) {
        let visible = self.visible_size_parents();
        self.sizes.reconcile(&visible);
        self.run_size_queue(cx);
    }

    pub(crate) fn reconcile_folder_sizes_for(&mut self, visible_dirs: &[PathBuf], cx: &mut Context<Self>) {
        let visible: HashSet<PathBuf> = if self.search.active {
            HashSet::new()
        } else {
            visible_dirs.iter().cloned().collect()
        };
        self.sizes.reconcile(&visible);
        self.run_size_queue(cx);
    }

    fn run_size_queue(&mut self, cx: &mut Context<Self>) {
        while let Some((path, token)) = self.sizes.next() {
            let target = path.clone();
            let cancel = token.clone();
            let task = cx.background_spawn(async move {
                if filemanager_core::archive::is_inside(&target) { FolderSize::default() }
                else { measure(&target, &cancel) }
            });
            cx.spawn(async move |this, cx| {
                let size = task.await;
                let _ = this.update(cx, |this, cx| {
                    let was_explicit = this.sizes.requested.contains(&path);
                    let result = this.sizes.finish_with(&path, &token, size, was_explicit);
                    if result == Some(true) {
                        this.status = format!("Размер «{}»: {}{}, файлов: {}", filemanager_core::browser::display_name(&path),
                            if size.complete { "" } else { "не меньше " }, filemanager_core::format::format_size(size.bytes), size.files);
                    }
                    this.reconcile_folder_sizes(cx);
                    if result.is_none() {
                        return;
                    }
                    let flush_now = was_explicit
                        || this.sizes.running.is_empty()
                        || this.sizes.selection.as_ref().is_some_and(|s| s.pending.is_empty());
                    if flush_now {
                        this.sizes.notify_pending = false;
                        if !was_explicit {
                            this.sizes.revision = this.sizes.revision.wrapping_add(1);
                        }
                        cx.notify();
                    } else if !this.sizes.notify_pending {
                        this.sizes.notify_pending = true;
                        cx.spawn(async move |weak, cx| {
                            cx.background_executor().timer(std::time::Duration::from_millis(180)).await;
                            let _ = weak.update(cx, |this, cx| {
                                if this.sizes.notify_pending {
                                    this.sizes.notify_pending = false;
                                    this.sizes.revision = this.sizes.revision.wrapping_add(1);
                                    cx.notify();
                                }
                            });
                        }).detach();
                    }
                });
            }).detach();
        }
    }

    pub(crate) fn folder_size_label(&self, path: &Path) -> String {
        match self.sizes.known.get(path) {
            Some(Some(size)) => format!("{}{}", if size.complete { "" } else { "≥ " }, filemanager_core::format::format_size(size.bytes)),
            Some(None) => "…".into(),
            None => String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn path(name: &str) -> PathBuf { PathBuf::from("root").join(name) }

    #[test]
    fn transfer_batch_invalidates_ancestors_and_moved_trees_once() {
        let mut state = FolderSizes::default();
        for name in ["A", "A/sub", "A/sibling", "B/inner", "other"] {
            state.known.insert(path(name), None);
            state.queue.push_back(path(name));
        }
        let changed = HashSet::from([path("A/sub/file"), path("A/sub/other"), path("B")]);
        let parents = changed.iter().map(|p| p.parent().unwrap().to_owned()).collect();
        state.invalidate_batch(&changed, &parents);
        assert_eq!(state.revision, 1);
        assert_eq!(state.queue, VecDeque::from([path("A/sibling"), path("other")]));
        assert_eq!(state.known.len(), 2);
    }

    #[test]
    fn inspector_distinguishes_empty_files_from_uncounted_folders() {
        use filemanager_core::browser::{Entry,Listing};
        let entry = |name:&str,is_directory:bool,size:u64| Entry {
            name:name.into(),path:path(name),is_directory,is_symlink: false, origin: None,size,modified:None,hidden:false,
        };
        let listing = Listing { entries:vec![
            entry("A",true,0), entry("B",true,0), entry("plan.dwg",false,7),
            entry("x.txt",false,0), entry("y.txt",false,0),
        ], truncated:false };
        let pair=|a:&str,b:&str| vec![path(a),path(b)].into();
        let mut state=FolderSizes::default();
        let folders=pair("A","B");
        assert_eq!(state.selected_details(&listing,&folders),Some((0,2,"—".into())));
        assert_eq!(state.selected_details(&listing,&pair("x.txt","y.txt")),Some((2,0,"0 Б".into())));
        assert_eq!(state.selected_details(&listing,&pair("plan.dwg","A")),Some((1,1,"≥ 7 Б".into())));
        assert_eq!(state.selected_details(&listing,&pair("plan.dwg","missing")),None);
        state.known.insert(path("A"),Some(FolderSize{bytes:10,complete:true,..Default::default()}));
        state.known.insert(path("B"),None);
        assert_eq!(state.selected_details(&listing,&folders),Some((0,2,"≥ 10 Б".into())));
        state.known.insert(path("B"),Some(FolderSize{bytes:50,complete:false,..Default::default()}));
        assert_eq!(state.selected_details(&listing,&folders),Some((0,2,"≥ 60 Б".into())));
        state.known.insert(path("B"),Some(FolderSize{bytes:50,complete:true,..Default::default()}));
        assert_eq!(state.selected_details(&listing,&folders),Some((0,2,"60 Б".into())));
        assert_eq!(state.selected_details(&listing,&pair("plan.dwg","A")),Some((1,1,"17 Б".into())));
        assert!(state.queue.is_empty() && state.running.is_empty());
    }

    #[test]
    fn selection_reuses_walks_and_rejects_stale_results() {
        let mut state = FolderSizes::default();
        let a = path("A");
        let b = path("B");
        let group = |p: PathBuf| SelectionSize { bytes: 7, folders: HashSet::from([p.clone()]), pending: HashSet::from([p]), ..Default::default() };
        state.replace_selection(Some(group(a.clone())));
        let (_, old) = state.next().unwrap();
        state.replace_selection(Some(group(b.clone())));
        assert!(old.load(Ordering::Relaxed));
        let size = FolderSize { bytes: 10, complete: true, ..Default::default() };
        assert_eq!(state.finish(&a, &old, size), None);
        assert_eq!(state.selection.as_ref().unwrap().label(), "≥ 7 Б");
        let (_, token) = state.next().unwrap();
        state.replace_selection(Some(group(b.clone())));
        assert!(state.next().is_none());
        state.finish(&b, &token, size);
        assert_eq!(state.selection.as_ref().unwrap().label(), "17 Б");
    }

    #[test]
    fn finished_selection_sizes_survive_deselection_and_reselection() {
        // No automatic scheduling: e.g. a network folder or Miller column.
        let mut state = FolderSizes::default();
        let a = path("A");
        let b = path("B");
        let visible = HashSet::from([PathBuf::from("root")]);
        state.reconcile(&visible);
        state.replace_selection(Some(SelectionSize {
            folders: HashSet::from([a.clone(), b.clone()]),
            pending: HashSet::from([a.clone(), b.clone()]), ..Default::default()
        }));
        let size = FolderSize { bytes: 10, complete: true, ..Default::default() };
        let (p, token) = state.next().unwrap();
        state.finish(&p, &token, size);
        let (q, token) = state.next().unwrap();
        let partial = FolderSize { bytes: 20, complete: false, ..Default::default() };
        state.finish(&q, &token, partial);
        state.replace_selection(None);
        assert_eq!(state.known.get(&p), Some(&Some(size)));
        assert_eq!(state.known.get(&q), Some(&Some(partial)));
        let mut selection = SelectionSize { folders: HashSet::from([a,b]), ..Default::default() };
        for folder in selection.folders.clone() {
            selection.add(state.known[&folder].unwrap());
        }
        assert_eq!(selection.label(), "≥ 30 Б");
        state.replace_selection(Some(selection));
        assert!(state.next().is_none());
        state.replace_selection(None);
        state.invalidate(|candidate| candidate == p);
        assert!(!state.known.contains_key(&p));
        assert_eq!(state.known.get(&q), Some(&Some(partial)));
        state.reconcile(&HashSet::new());
        assert!(!state.known.contains_key(&q));
    }

    #[test]
    fn bounded_workers_and_explicit_priority() {
        let mut state = FolderSizes::default();
        for n in 0..8 { state.enqueue(path(&n.to_string()), false); }
        state.enqueue(path("manual"), true);
        assert_eq!(state.next().unwrap().0, path("manual"));
        for _ in 1..MAX_WALKS { state.next().unwrap(); }
        assert!(state.next().is_none());
    }

    #[test]
    fn navigation_cancels_automatic_but_not_explicit_walks() {
        let mut state = FolderSizes::default();
        state.enqueue(path("automatic"), false);
        let (a, token_a) = state.next().unwrap();
        state.enqueue(path("manual"), true);
        let (b, token_b) = state.next().unwrap();
        state.reconcile(&HashSet::new());
        assert!(token_a.load(Ordering::Relaxed));
        assert!(!token_b.load(Ordering::Relaxed));
        assert_eq!(state.finish(&a, &token_a, FolderSize::default()), None);
        assert!(!state.known.contains_key(&a));
        assert_eq!(state.finish(&b, &token_b, FolderSize::default()), Some(true));
    }

    #[test]
    fn invalidation_requeues_manual_and_rejects_old_completion() {
        let mut state = FolderSizes::default();
        state.enqueue(path("manual"), true);
        let (p, old) = state.next().unwrap();
        state.invalidate(|candidate| candidate == p);
        assert!(old.load(Ordering::Relaxed));
        assert!(state.next().is_none());
        assert_eq!(state.finish(&p, &old, FolderSize::default()), None);
        let (_, new) = state.next().unwrap();
        assert!(!Arc::ptr_eq(&old, &new));
        assert_eq!(state.finish(&p, &old, FolderSize::default()), None);
        assert_eq!(state.finish(&p, &new, FolderSize::default()), Some(true));
    }

    #[test]
    fn reconcile_evicts_non_visible_entries_and_caps_known_cache() {
        let mut state = FolderSizes::default();
        let search_hit = PathBuf::from("other").join("hit");
        let visible_child = path("visible");
        let size = FolderSize { bytes: 42, complete: true, ..Default::default() };
        state.reconcile(&HashSet::new());
        state.enqueue(search_hit.clone(), false);
        let (p, token) = state.next().unwrap();
        assert_eq!(p, search_hit);
        state.finish(&p, &token, size);
        state.known.insert(visible_child.clone(), Some(size));

        state.reconcile(&HashSet::from([PathBuf::from("root")]));
        assert!(!state.known.contains_key(&search_hit));
        assert_eq!(state.known.get(&visible_child), Some(&Some(size)));

        for i in 0..(MAX_KNOWN + 10) {
            state.known.insert(PathBuf::from("stale").join(i.to_string()), Some(size));
        }
        let extra = PathBuf::from("stale").join("latest");
        state.enqueue(extra.clone(), true);
        let (_, token) = state.next().unwrap();
        state.finish(&extra, &token, size);
        assert!(state.known.len() <= MAX_KNOWN);
        assert_eq!(state.known.get(&extra), Some(&Some(size)));
        assert_eq!(state.known.get(&visible_child), Some(&Some(size)));
    }
}
