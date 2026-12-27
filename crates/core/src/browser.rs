use std::cmp::Ordering;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::marked::Marked;
use crate::path_utils::normalize_extended_path;
use crate::sort::natural_cmp;

/// A visit's presentation, independent of row indices and directory listing
/// snapshots. Kept in memory only (never in the persisted workspace).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NavigationView {
    pub selected: Option<PathBuf>,
    pub marked: Marked,
    pub anchor: Option<PathBuf>,
    pub scroll: Vec<(PathBuf, f32)>,
    pub column_offset: Option<f32>,
    /// 0 list, 1 columns, 2 thumbnails.
    pub mode: u8,
}

impl NavigationView {
    /// Remember only the current folder. Recursive search rows belong to
    /// another view and must never become an actionable folder selection.
    pub fn capture_selection(
        &mut self,
        folder: &Path,
        search: bool,
        selected: Option<&Path>,
        marked: &Marked,
        anchor: Option<&Path>,
    ) {
        let local = |path: &Path| path.parent() == Some(folder);
        self.selected = selected.filter(|p| !search && local(p)).map(Path::to_owned);
        self.anchor = anchor.filter(|p| !search && local(p)).map(Path::to_owned);
        self.marked = if search {
            Marked::default()
        } else if marked.iter().all(|p| local(p)) {
            marked.clone()
        } else {
            marked.iter().filter(|p| local(p)).cloned().collect()
        };
    }

    /// Compare against the displayed order after a successful refresh. Reuse
    /// both allocations if nothing changed, rebuild only on a filter, deletion
    /// or reorder. No filesystem calls or temporary set of the whole folder.
    pub fn reconcile_selection(&mut self, listing: &Listing, order: &[usize]) {
        let visible = order.iter().map(|&i| &listing.entries[i].path);
        if !self.marked.is_empty() {
            let survivors = visible.clone().filter(|path| self.marked.contains(path));
            if !survivors.clone().eq(self.marked.iter()) {
                self.marked = survivors.cloned().collect();
            }
        }
        let present = |path: &PathBuf| self.marked.contains(path) || visible.clone().any(|p| p == path);
        self.selected = self.selected.take().filter(present).or_else(|| self.marked.last().cloned());
        self.anchor = self.anchor.take().filter(present).or_else(|| self.selected.clone());
    }
}

#[derive(Clone, Debug)]
struct Visit {
    path: PathBuf,
    view: Option<NavigationView>,
}

pub const LISTING_LIMIT: usize = 100_000;
const HISTORY_LIMIT: usize = 64;

fn push_visit(stack: &mut Vec<Visit>, visit: Visit) {
    if stack.len() >= HISTORY_LIMIT { stack.remove(0); }
    stack.push(visit);
}

/// A pane owns its navigation history. Switching tabs does not affect other tabs.
#[derive(Clone)]
pub struct Pane {
    pub path: PathBuf,
    back: Vec<Visit>,
    forward: Vec<Visit>,
    view: Option<NavigationView>,
    restore_pending: bool,
}

impl std::fmt::Debug for Pane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pane").field("path", &self.path)
            .field("back", &self.back.iter().map(|visit| &visit.path).collect::<Vec<_>>())
            .field("forward", &self.forward.iter().map(|visit| &visit.path).collect::<Vec<_>>())
            .finish()
    }
}

impl Pane {
    pub(crate) fn restored(path: PathBuf) -> Self { Self { path, back: Vec::new(), forward: Vec::new(), view: None, restore_pending: false } }
    pub fn new(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = canonical_directory(path)?;
        Ok(Self::restored(path))
    }

    pub fn navigate(&mut self, path: impl AsRef<Path>) -> io::Result<()> {
        let next = DirectoryTarget::resolve(path)?;
        self.navigate_resolved(next);
        Ok(())
    }

    /// Known network locations are restored without a metadata probe.
    /// Listing I/O remains asynchronous; an offline location is visible and
    /// retryable instead of disappearing from history.
    pub fn navigate_location(&mut self, path: impl AsRef<Path>) -> io::Result<()> {
        let next = DirectoryTarget::location(path)?;
        self.navigate_resolved(next);
        Ok(())
    }

    pub(crate) fn navigate_resolved(&mut self, next: DirectoryTarget) {
        let next = next.0;
        if next != self.path {
            let visit = self.depart(next);
            push_visit(&mut self.back, visit);
            self.forward.clear();
        }
    }

    /// Capture the outgoing visit before changing the directory. Rapid Back/
    /// Forward before a listing loads must preserve its original snapshot.
    pub fn remember_view(&mut self, view: NavigationView) {
        if !self.restore_pending { self.view = Some(view); }
    }

    /// Read-only highlight for the current visit while its pane is inactive.
    pub fn saved_selection_contains(&self, path: &Path) -> bool {
        self.view.as_ref().is_some_and(|view| {
            view.selected.as_deref() == Some(path) || view.marked.contains(path)
        })
    }

    /// The cursor is a single item even when the visit has many marks.
    pub fn saved_cursor(&self) -> Option<&Path> {
        self.view.as_ref()?.selected.as_deref()
    }

    pub(crate) fn saved_view(&self) -> Option<&NavigationView> { self.view.as_ref() }

    pub(crate) fn saved_marks(&self) -> Option<&Marked> {
        self.view.as_ref().map(|view| &view.marked)
    }

    /// Refresh inactive highlights and future drag payloads together, even
    /// when another pane has focus throughout a filesystem change.
    pub fn reconcile_saved_selection(&mut self, listing: &Listing, order: &[usize]) {
        if let Some(view) = &mut self.view {
            view.reconcile_selection(listing, order);
        }
    }

    pub fn pending_view(&self) -> Option<&NavigationView> {
        if self.restore_pending { self.view.as_ref() } else { None }
    }

    pub fn take_pending_view(&mut self) -> Option<NavigationView> {
        if !self.restore_pending { return None; }
        self.restore_pending = false;
        self.view.take()
    }

    pub fn discard_pending_view(&mut self) {
        if self.restore_pending { self.view = None; self.restore_pending = false; }
    }

    pub fn request_saved_view(&mut self) {
        self.restore_pending = self.view.is_some();
    }

    fn depart(&mut self, next: PathBuf) -> Visit {
        self.restore_pending = false;
        Visit { path: std::mem::replace(&mut self.path, next), view: self.view.take() }
    }

    pub fn up(&mut self) -> io::Result<()> {
        if let Some(parent) = self.path.parent().map(Path::to_path_buf) {
            self.navigate(parent)
        } else {
            Ok(())
        }
    }

    pub fn back(&mut self) -> bool {
        // Navigation history can outlive removable drives, renamed folders
        // and deleted paths. Skip invalid entries without losing the
        // currently accessible location or mixing pane histories.
        while let Some(visit) = self.back.pop() {
            let Ok(DirectoryTarget(folder)) = DirectoryTarget::location(&visit.path) else { continue };
            if folder == self.path { continue; }
            let old = self.depart(folder);
            push_visit(&mut self.forward, old);
            self.view = visit.view;
            self.request_saved_view();
            return true;
        }
        false
    }

    pub fn forward(&mut self) -> bool {
        while let Some(visit) = self.forward.pop() {
            let Ok(DirectoryTarget(folder)) = DirectoryTarget::location(&visit.path) else { continue };
            if folder == self.path { continue; }
            let old = self.depart(folder);
            push_visit(&mut self.back, old);
            self.view = visit.view;
            self.request_saved_view();
            return true;
        }
        false
    }

    pub fn can_go_back(&self) -> bool { !self.back.is_empty() }

    pub fn can_go_forward(&self) -> bool { !self.forward.is_empty() }

    pub fn columns(&self, max_columns: usize) -> Vec<PathBuf> {
        let mut reversed = self.path.ancestors().take(max_columns.max(1)).map(Path::to_path_buf).collect::<Vec<_>>();
        reversed.reverse();
        reversed
    }
}

/// An owned, already validated directory. Resolve on a background worker,
/// then commit without another round trip on the UI thread.
pub struct DirectoryTarget(PathBuf);
impl DirectoryTarget {
    /// A pasted file path reveals its entry without launching the file.
    pub fn resolve_address(path: &Path) -> io::Result<(Self, Option<PathBuf>)> {
        if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
            && fs::metadata(path).is_ok_and(|m| m.is_file()) {
            let folder = Self::resolve(parent)?;
            let file = folder.0.join(name);
            return Ok((folder, Some(file)));
        }
        Self::resolve(path).map(|target| (target,None))
    }

    pub fn resolve(path: impl AsRef<Path>) -> io::Result<Self> {
        canonical_directory(path).map(Self)
    }

    /// For previously displayed/remembered paths, never contact a network
    /// provider from the calling thread. This is not a filesystem capability
    /// or a claim that the destination currently exists.
    pub(crate) fn location(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref();
        if crate::path_utils::is_network_path(path) {
            let absolute = normalize_extended_path(&std::path::absolute(path)?);
            let text = absolute.to_string_lossy();
            if text.starts_with(r"\\") && crate::network::unc_path(&text).is_none() {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "Invalid UNC share"));
            }
            return Ok(Self(absolute));
        }
        Self::resolve(path)
    }

    pub(crate) fn into_path(self) -> PathBuf { self.0 }
}

fn canonical_directory(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    // Windows canonicalize() returns verbatim `\\?\C:\...` paths. They work,
    // but must never reach breadcrumbs, tab titles or copied paths.
    // A zip or 7z archive, or a folder in one, is browsed as a folder.
    if let Some((archive, inner)) = crate::archive::split(path.as_ref()) {
        let file = normalize_extended_path(&crate::path_utils::canonical(&archive)?);
        return Ok(crate::archive::inner_path(&file, &inner));
    }
    let absolute = std::path::absolute(path.as_ref())?;
    // Keep UNC/DFS aliases, and avoid canonical()'s redundant metadata
    // request: directory validation itself supplies the existence check.
    let path = if crate::path_utils::is_network_path(&absolute) {
        normalize_extended_path(&absolute)
    } else { normalize_extended_path(&crate::path_utils::canonical(&absolute)?) };
    if !fs::metadata(&path)?.is_dir() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Expected a directory"));
    }
    Ok(path)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EntryOrigin {
    created: Option<SystemTime>,
    #[cfg(unix)]
    inode: (u64, u64),
}

impl EntryOrigin {
    pub(crate) fn read(meta: &fs::Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            created: meta.created().ok(),
            #[cfg(unix)]
            inode: (meta.dev(), meta.ino()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    /// For links and junctions this describes the target.
    pub is_directory: bool,
    pub is_symlink: bool,
    /// None for virtual archive entries. No extra file opens during enumeration.
    pub origin: Option<EntryOrigin>,
    /// Windows "hidden" attribute, or a dot-prefixed name elsewhere.
    pub hidden: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

impl Entry {
    /// Lower-case extension without the dot; folders have none.
    pub fn extension(&self) -> Option<String> {
        if self.is_directory {
            return None;
        }
        Path::new(&self.name).extension()
            .map(|ext| ext.to_string_lossy().to_lowercase())
            .filter(|ext| !ext.is_empty())
    }

    fn from_metadata(item: &fs::DirEntry, metadata: &fs::Metadata) -> Entry {
        let path = item.path();
        let name = item.file_name().to_string_lossy().into_owned();
        let is_symlink = metadata.file_type().is_symlink();
        let target = if is_symlink { fs::metadata(&path).ok() } else { None };
        let is_directory = metadata.is_dir()
            || target.as_ref().is_some_and(fs::Metadata::is_dir)
            || (is_symlink && target.is_none() && is_directory_link(metadata));
        let effective = target.as_ref().unwrap_or(metadata);
        Entry {
            hidden: is_hidden(&name, metadata),
            size: if is_directory { 0 } else { effective.len() },
            modified: effective.modified().ok(),
            origin: Some(EntryOrigin::read(effective)),
            name,
            path,
            is_directory,
            is_symlink,
        }
    }
}

#[cfg(windows)]
fn is_hidden(_name: &str, metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    metadata.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0
}

#[cfg(not(windows))]
fn is_hidden(name: &str, _metadata: &fs::Metadata) -> bool {
    name.starts_with('.')
}

/// Junctions such as "Documents and Settings" deny access to their target
/// but are still folders.
#[cfg(windows)]
fn is_directory_link(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
    metadata.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0
}

#[cfg(not(windows))]
fn is_directory_link(_metadata: &fs::Metadata) -> bool {
    false
}

#[derive(Debug)]
pub struct Listing {
    pub entries: Vec<Entry>,
    pub truncated: bool,
}

/// Complete, sorted and bounded snapshot suitable for a virtualized GPUI list.
///
/// This function can block on slow/network filesystems: always run it on
/// a background worker, NEVER inside Render. A single unreadable entry does
/// not make the entire directory disappear.
pub fn scan_directory(dir: &Path, max_entries: usize) -> io::Result<Listing> {
    if max_entries == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "max_entries must be positive"));
    }
    let mut entries = Vec::new();
    let mut truncated = false;
    for item in fs::read_dir(dir)? {
        // ReadDir errors for individual entries need not hide everything
        // already collected. The snapshot is explicitly marked incomplete.
        let item = match item {
            Ok(item) => item,
            Err(_) => { truncated = true; continue; }
        };
        if entries.len() == max_entries {
            truncated = true;
            break;
        }
        // From the directory enumeration itself (no link following): on
        // Windows no file is opened, so folders without read rights are
        // still listed, and a network share needs no round trip per entry.
        let metadata = match item.metadata() {
            Ok(metadata) => metadata,
            Err(_) => { truncated = true; continue; }
        };
        entries.push(Entry::from_metadata(&item, &metadata));
    }
    entries.sort_by(|a, b| match (a.is_directory, b.is_directory) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => natural_cmp(&a.name, &b.name).then_with(|| a.path.cmp(&b.path)),
    });
    Ok(Listing { entries, truncated })
}

/// Last path component, or the root itself without its trailing separator
/// (`C:` for `C:\`, `/` for `/`).
pub fn display_name(path: &Path) -> String {
    if let Some(name) = path.file_name() {
        return name.to_string_lossy().into_owned();
    }
    let text = normalize_extended_path(path).display().to_string();
    let trimmed = text.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() { text } else { trimmed.to_string() }
}

/// Folders from the root down to `path`, root first, for breadcrumbs.
pub fn ancestors_from_root(path: &Path) -> Vec<PathBuf> {
    let mut chain: Vec<PathBuf> = path.ancestors()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .collect();
    chain.reverse();
    chain
}

/// Reads at most 'limit + 1' entries, so very large folders do not freeze the UI.
pub fn list_directory(dir: &Path, limit: usize) -> io::Result<Listing> {
    if limit == 0 { return Err(io::Error::new(io::ErrorKind::InvalidInput, "limit must be positive")); }
    let mut entries = Vec::new();
    let mut truncated = false;
    for item in fs::read_dir(dir)? {
        let item = item?;
        if entries.len() == limit { truncated = true; break; }
        let metadata = item.metadata()?;
        entries.push(Entry::from_metadata(&item, &metadata));
    }
    entries.sort_by(|a, b| match (a.is_directory, b.is_directory) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
    });
    Ok(Listing { entries, truncated })
}

/// A bounded first-level sample for the inspector. Avoid resolving links
/// to other volumes and shares while browsing a local folder.
pub fn inspector_sample(dir: &Path) -> io::Result<Listing> {
    crate::folder_copy::reject_link(dir)?;
    let mut entries = Vec::new();
    let mut truncated = false;
    for (i, item) in fs::read_dir(dir)?.enumerate() {
        if i == 256 { truncated = true; break; }
        let Ok(item) = item else { truncated = true; continue };
        let Ok(meta) = item.metadata() else { truncated = true; continue };
        if meta.file_type().is_symlink() { truncated = true; continue; }
        entries.push(Entry::from_metadata(&item, &meta));
    }
    Ok(Listing { entries, truncated })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_marks_share_one_snapshot_across_focus_tabs_and_history() {
        use crate::panes::{Edge, Workspace};
        use std::sync::Arc;
        let tmp = tempfile::tempdir().unwrap();
        let mut workspace = Workspace::new(tmp.path()).unwrap();
        let left = workspace.active;
        let folder = workspace.active_pane().path.clone();
        let child = folder.join("child");
        fs::create_dir(&child).unwrap();
        let right = workspace.split(left, Edge::Right, None).unwrap();
        workspace.focus(left);
        workspace.new_tab(left, &folder).unwrap();
        let listing = Listing {
            truncated: false,
            entries: (0..10_000).map(|i| {
                let name = format!("{i:05}.txt");
                Entry { path: folder.join(&name), name, is_directory: false, size: 0,
                    modified: None, is_symlink: false, origin: None, hidden: false }
            }).collect(),
        };
        let order: Vec<_> = (0..listing.entries.len()).collect();
        for count in [4095, 4096, 4097, 10_000] {
            let marks: Marked = listing.entries[..count].iter().map(|e| e.path.clone()).collect();
            let snapshot = marks.drag_snapshot();
            let mut view = NavigationView {
                scroll: vec![(folder.clone(), -300.)], column_offset: Some(-47.), mode: 1,
                ..Default::default()
            };
            view.capture_selection(&folder, false, Some(&marks[8]), &marks, Some(&marks[2]));
            assert!(Arc::ptr_eq(&snapshot, &view.marked.drag_snapshot()));
            workspace.active_pane_mut().remember_view(view);
            workspace.focus(right);
            assert!(!workspace.active_pane().saved_selection_contains(&marks[2]));
            workspace.focus(left);
            workspace.active_group_mut().active_tab = 0;
            assert!(!workspace.active_pane().saved_selection_contains(&marks[2]));
            workspace.active_group_mut().active_tab = 1;
            let pane = workspace.active_pane_mut();
            assert_eq!(pane.saved_cursor(), Some(marks[8].as_path()));
            assert!(pane.saved_selection_contains(&marks[2]));
            pane.navigate(&child).unwrap();
            assert!(pane.saved_cursor().is_none());
            assert!(pane.back());
            let mut restored = pane.take_pending_view().unwrap();
            restored.reconcile_selection(&listing, &order);
            assert_eq!(restored.marked, marks);
            assert!(Arc::ptr_eq(&snapshot, &restored.marked.drag_snapshot()));
            assert_eq!(restored.anchor.as_ref(), Some(&marks[2]));
            assert_eq!(restored.selected.as_ref(), Some(&marks[8]));
            assert_eq!(restored.scroll, [(folder.clone(), -300.)]);
            assert_eq!(restored.column_offset, Some(-47.));
            // The anchor and cursor are independent: Shift extends from 2, not 8.
            let range = crate::selection::range(marks.iter().map(|p| p.as_path()),
                restored.anchor.as_deref().unwrap(), &marks[10]);
            assert_eq!(range, marks[2..=10]);
            restored.marked.toggle(&marks[8]);
            assert!(marks.contains(&marks[8]));
            assert!(!restored.marked.contains(&marks[8]));
        }
    }

    #[test]
    fn only_visible_survivors_restore_and_search_never_leaks_into_the_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path();
        let paths: Vec<_> = ["a", "b", "c", "d"].map(|n| folder.join(n)).into();
        for path in &paths { fs::write(path, b"text").unwrap(); }
        let mut marks = Marked::from(paths.clone());
        marks.extend([folder.join("nested").join("a")]);
        let mut view = NavigationView::default();
        view.capture_selection(folder, false, Some(&paths[1]), &marks, Some(&paths[0]));
        assert_eq!(&*view.marked, &paths);
        fs::remove_file(&paths[1]).unwrap();
        let listing = list_directory(folder, 100).unwrap();
        view.reconcile_selection(&listing, &[2, 1, 0]);
        assert_eq!(&*view.marked, &[paths[3].clone(), paths[2].clone(), paths[0].clone()]);
        assert_eq!(view.selected.as_ref(), Some(&paths[0]));
        assert_eq!(view.anchor, view.selected);
        view.capture_selection(folder, true, Some(&paths[0]), &marks, Some(&paths[2]));
        view.reconcile_selection(&listing, &[0, 1, 2]);
        assert!(view.marked.is_empty() && view.selected.is_none() && view.anchor.is_none());
    }

    #[test]
    fn missing_folder_history_is_skipped_without_losing_current_location() {
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("a");
        let b = temp.path().join("b");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        let mut pane = Pane::new(temp.path()).unwrap();
        pane.navigate(&a).unwrap();
        pane.navigate(&b).unwrap();
        fs::remove_dir(&a).unwrap();

        assert!(pane.back(), "Skip removed folder a and return to root");
        assert_eq!(pane.path, crate::path_utils::normalize_extended_path(&fs::canonicalize(temp.path()).unwrap()));
        assert!(pane.forward());
        assert_eq!(pane.path, crate::path_utils::normalize_extended_path(&fs::canonicalize(&b).unwrap()));

        fs::remove_dir(&b).unwrap();
        assert!(pane.back());
        assert!(!pane.forward(), "Unavailable forward location is discarded");
        assert_eq!(pane.path, crate::path_utils::normalize_extended_path(&fs::canonicalize(temp.path()).unwrap()));
    }

    #[test]
    fn history_keeps_distinct_visits_and_skips_missing_snapshot() {
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("a");
        let b = temp.path().join("b");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        let mut pane = Pane::new(&a).unwrap();
        let first = NavigationView { selected: Some(pane.path.join("first")), ..Default::default() };
        pane.remember_view(first.clone());
        pane.navigate(&b).unwrap();
        pane.remember_view(NavigationView { selected: Some(pane.path.join("missing")), ..Default::default() });
        pane.navigate(&a).unwrap();
        let second = NavigationView { selected: Some(pane.path.join("second")), ..Default::default() };
        pane.remember_view(second.clone());
        fs::remove_dir(&b).unwrap();
        // A -> B -> A: missing B is skipped; same-path visits are skipped too.
        assert!(!pane.back());
        assert!(!pane.can_go_back());
        let c = temp.path().join("c");
        fs::create_dir(&c).unwrap();
        pane.navigate(&c).unwrap();
        assert!(pane.back());
        assert_eq!(pane.pending_view(), Some(&second));
        pane.remember_view(first.clone()); // loading must not overwrite history
        assert!(pane.forward());
        assert!(pane.back());
        assert_eq!(pane.take_pending_view(), Some(second));
        assert!(pane.pending_view().is_none());
    }

    #[test]
    fn history_snapshots_are_not_shared_between_tabs() {
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("a");
        fs::create_dir(&a).unwrap();
        let mut first = Pane::new(temp.path()).unwrap();
        let mut other = Pane::new(temp.path()).unwrap();
        first.remember_view(NavigationView { selected: Some(first.path.join("one")), ..Default::default() });
        first.navigate(&a).unwrap();
        other.navigate(&a).unwrap();
        assert!(first.back());
        assert!(other.back());
        assert!(first.pending_view().is_some());
        assert!(other.pending_view().is_none());
    }

    #[test]
    fn directory_snapshot_is_full_sorted_and_bounded() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("zz_folder")).unwrap();
        for i in (0..612).rev() {
            fs::write(temp.path().join(format!("project_{i:04}.txt")), b"hello").unwrap();
        }
        let snapshot = scan_directory(temp.path(), 1000).unwrap();
        assert_eq!(snapshot.entries.len(), 613);
        assert!(!snapshot.truncated);
        assert!(snapshot.entries[0].is_directory);
        assert_eq!(snapshot.entries[1].name, "project_0000.txt");
        assert_eq!(snapshot.entries[612].name, "project_0611.txt");

        let bounded = scan_directory(temp.path(), 30).unwrap();
        assert_eq!(bounded.entries.len(), 30);
        assert!(bounded.truncated);
        assert!(scan_directory(temp.path(), 0).is_err());
    }

    #[test]
    fn snapshot_allows_cyrillic_names_and_stable_ordering() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("Скважина.txt"), b"").unwrap();
        fs::write(temp.path().join("Анализ.txt"), b"").unwrap();
        let first = scan_directory(temp.path(), 20).unwrap();
        let second = scan_directory(temp.path(), 20).unwrap();
        assert_eq!(first.entries.iter().map(|e| &e.name).collect::<Vec<_>>(),
                   second.entries.iter().map(|e| &e.name).collect::<Vec<_>>());
        assert_eq!(first.entries[0].name, "Анализ.txt");
    }

    #[test]
    fn directories_sorted_before_files() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("z")).unwrap();
        fs::write(tmp.path().join("a.txt"), b"hi").unwrap();
        let listing = list_directory(tmp.path(), 100).unwrap();
        assert_eq!(listing.entries.len(), 2);
        assert!(listing.entries[0].is_directory);
    }
}
