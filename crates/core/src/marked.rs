//! Items marked with Ctrl/Shift clicks, the marquee or Ctrl+A, in display
//! order, with a set beside the list: every visible row asks "am I marked?"
//! on every frame. A plain list made that a pass over all marked paths per
//! row, and on Windows each path comparison parses both paths (std's fast
//! byte comparison is skipped for paths with a drive or server prefix).

use std::collections::HashSet;
use std::ops::Deref;
use std::sync::{Arc, Weak};
use crate::browser::Listing;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default)]
pub struct Marked {
    list: Arc<Vec<PathBuf>>,
    // The membership index and the ordered payload travel together across
    // visits. Never clone all file names just to focus another pane.
    set: Arc<HashSet<PathBuf>>,
    total: Option<(Weak<Listing>, Option<u64>)>,
}

impl PartialEq for Marked {
    fn eq(&self, other: &Self) -> bool {
        // The byte cache belongs to a listing, not to the selection's identity.
        self.list == other.list
    }
}

impl Marked {
    /// Each draggable row shares one immutable selection until it changes.
    pub fn drag_snapshot(&self) -> Arc<Vec<PathBuf>> { self.list.clone() }

    pub fn contains(&self, path: &Path) -> bool { self.set.contains(path) }

    /// Reuse only the exact directory snapshot. A folder or a missing entry
    /// makes the sum unknown. Never perform filesystem work from the status bar.
    pub fn file_bytes(&mut self, listing: &Arc<Listing>) -> Option<u64> {
        if let Some((snapshot, bytes)) = &self.total {
            if snapshot.ptr_eq(&Arc::downgrade(listing)) { return *bytes; }
        }
        let mut found = 0;
        let mut bytes = 0u64;
        for entry in &listing.entries {
            if !self.contains(&entry.path) { continue; }
            if entry.is_directory { break; }
            bytes = bytes.checked_add(entry.size)?;
            found += 1;
            if found == self.len() { break; }
        }
        let result = (found == self.len()).then_some(bytes);
        self.total = Some((Arc::downgrade(listing), result));
        result
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&Path) -> bool) {
        Arc::make_mut(&mut self.list).retain(|path| keep(path));
        if self.list.len() != self.set.len() { self.total = None; }
        self.set = Arc::new(self.list.iter().cloned().collect());
    }

    /// Adds the paths not marked yet, at the end.
    pub fn extend(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        for path in paths {
            if Arc::make_mut(&mut self.set).insert(path.clone()) { self.total = None; Arc::make_mut(&mut self.list).push(path); }
        }
    }

    /// Marks `path` if it is not, unmarks it otherwise.
    pub fn toggle(&mut self, path: &Path) {
        self.total = None;
        if Arc::make_mut(&mut self.set).remove(path) {
            Arc::make_mut(&mut self.list).retain(|p| p != path);
        } else {
            Arc::make_mut(&mut self.set).insert(path.to_path_buf());
            Arc::make_mut(&mut self.list).push(path.to_path_buf());
        }
    }

    /// Ctrl-click keeps the focused selection inside the marked set. A
    /// removed path must not remain selected through the single-item fallback.
    pub fn toggle_selection<'a>(&mut self, selected: &mut Option<PathBuf>, path: &Path, order: impl IntoIterator<Item = &'a PathBuf>) {
        if self.is_empty() { self.extend(selected.clone()); }
        self.toggle(path);
        self.order_by(order);
        *selected = if self.contains(path) { Some(path.to_path_buf()) } else { self.last().cloned() };
    }

    /// A folded family exposes only its head; hidden children cannot stay marked for operations.
    pub fn collapse_to_head(&mut self, selected:&mut Option<PathBuf>, anchor:&mut Option<PathBuf>, hidden:&HashSet<PathBuf>, head:&Path) {
        let replaced=self.list.iter().any(|p|hidden.contains(p));
        self.retain(|p|!hidden.contains(p));
        if replaced {self.extend([head.to_path_buf()]);}
        if selected.as_ref().is_some_and(|p|hidden.contains(p)){*selected=Some(head.to_path_buf());}
        if anchor.as_ref().is_some_and(|p|hidden.contains(p)){*anchor=Some(head.to_path_buf());}
    }

    /// Puts the list in the order of `order` (the folder as shown); paths
    /// not in it go last.
    pub fn order_by<'a>(&mut self, order: impl IntoIterator<Item = &'a PathBuf>) {
        if self.list.len() < 2 { return; }
        // Keep ranks only for selected rows, borrowing the listing's paths.
        let mut place = std::collections::HashMap::with_capacity(self.list.len());
        for (i, path) in order.into_iter().enumerate() {
            if self.set.contains(path) {
                place.insert(path.as_path(), i);
                if place.len() == self.list.len() { break; }
            }
        }
        Arc::make_mut(&mut self.list).sort_by_cached_key(|p| place.get(p.as_path()).copied().unwrap_or(usize::MAX));
    }
}

impl Deref for Marked {
    type Target = [PathBuf];
    fn deref(&self) -> &[PathBuf] { &self.list }
}

impl From<Vec<PathBuf>> for Marked {
    fn from(list: Vec<PathBuf>) -> Self {
        let mut marked = Self::default();
        marked.extend(list);
        marked
    }
}

impl FromIterator<PathBuf> for Marked {
    fn from_iter<I: IntoIterator<Item = PathBuf>>(paths: I) -> Self {
        let mut marked = Self::default();
        marked.extend(paths);
        marked
    }
}

impl From<Marked> for Vec<PathBuf> {
    fn from(marked: Marked) -> Self { Arc::unwrap_or_clone(marked.list) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_order_and_answers_membership() {
        let mut marked = Marked::from(vec![PathBuf::from("/a/2"), PathBuf::from("/a/1"), PathBuf::from("/a/2")]);
        assert_eq!(marked.len(), 2);
        assert!(marked.contains(Path::new("/a/1")));
        marked.toggle(Path::new("/a/3"));
        marked.toggle(Path::new("/a/2"));
        assert_eq!(&*marked, &[PathBuf::from("/a/1"), PathBuf::from("/a/3")]);
        assert!(!marked.contains(Path::new("/a/2")));
        marked.order_by(&[PathBuf::from("/a/3"), PathBuf::from("/a/1")]);
        assert_eq!(marked[0], PathBuf::from("/a/3"));
        marked.clear();
        assert!(marked.is_empty() && !marked.contains(Path::new("/a/1")));
    }

    #[test]
    fn drag_snapshots_share_storage_but_survive_selection_changes() {
        let mut marked: Marked = vec![PathBuf::from("first"), PathBuf::from("second")].into();
        let snapshot = marked.drag_snapshot();
        assert!(Arc::ptr_eq(&snapshot, &marked.drag_snapshot()));
        marked.toggle(Path::new("first"));
        marked.clear();
        assert_eq!(snapshot.as_slice(), &[PathBuf::from("first"), PathBuf::from("second")]);
    }

    #[test]
    fn sparse_marks_keep_view_order_without_scanning_past_the_last_mark() {
        let rows = [PathBuf::from("b"), PathBuf::from("a"), PathBuf::from("c")];
        let mut marked: Marked = vec![rows[1].clone(), rows[0].clone()].into();
        let mut visits = 0;
        marked.order_by(rows.iter().inspect(|_| visits += 1));
        assert_eq!(visits, 2);
        assert_eq!(&*marked, &rows[..2]);
    }

    #[test]
    fn ctrl_click_removes_only_the_pointed_item_including_the_last() {
        let order: Vec<_> = ["a", "b", "c"].into_iter().map(PathBuf::from).collect();
        let mut marked = Marked::default();
        let mut selected = Some(order[0].clone());
        marked.toggle_selection(&mut selected, &order[1], &order);
        marked.toggle_selection(&mut selected, &order[2], &order);
        assert_eq!(&*marked, &order);
        for index in [1, 0, 2] {
            let before = marked.to_vec();
            marked.toggle_selection(&mut selected, &order[index], &order);
            assert_eq!(marked.to_vec(), before.into_iter().filter(|p| p != &order[index]).collect::<Vec<_>>());
            assert_ne!(selected.as_ref(), Some(&order[index]));
            assert!(selected.as_ref().is_none_or(|p| marked.contains(p)));
        }
        assert!(selected.is_none() && marked.is_empty());
        marked.toggle_selection(&mut selected, &order[1], &order);
        assert_eq!(&*marked, &[order[1].clone()]);
        marked.toggle_selection(&mut selected, &order[1], &order);
        assert!(selected.is_none() && marked.is_empty());
    }
}

#[cfg(test)]mod fold_tests{
    use super::*;
    #[test]fn folding_a_marked_family_preserves_other_files_and_replaces_hidden_children(){
        let mut m:Marked=vec![PathBuf::from("child"),PathBuf::from("other")].into();
        let mut selected=Some(PathBuf::from("other"));let mut anchor=Some(PathBuf::from("child"));
        m.collapse_to_head(&mut selected,&mut anchor,&[PathBuf::from("child")].into(),Path::new("head"));
        assert!(!m.contains(Path::new("child")));assert!(m.contains(Path::new("head")));assert!(m.contains(Path::new("other")));
        assert_eq!(selected,Some(PathBuf::from("other")));assert_eq!(anchor,Some(PathBuf::from("head")));
    }
    #[test]fn folding_a_single_selected_child_keeps_the_single_selection_fallback(){
        let mut m=Marked::default();let mut selected=Some(PathBuf::from("child"));let mut anchor=selected.clone();
        m.collapse_to_head(&mut selected,&mut anchor,&[PathBuf::from("child")].into(),Path::new("head"));
        assert!(m.is_empty());assert_eq!(selected,Some(PathBuf::from("head")));
    }
}

#[test]
fn selected_bytes_follow_marks_and_snapshot_without_guessing_folder_sizes() {
    let snapshot = |size| Arc::new(Listing {
        truncated: false,
        entries: [("a", size, false), ("b", 3, false), ("dir", 0, true)].into_iter()
            .map(|(name, size, is_directory)| crate::browser::Entry {
                path: name.into(), name: name.into(), size, is_directory,
                is_symlink: false, origin: None, hidden: false, modified: None,
            }).collect(),
    });
    let first = snapshot(2);
    let mut marks = Marked::from(vec![PathBuf::from("a"), PathBuf::from("b")]);
    assert_eq!(marks.file_bytes(&first), Some(5));
    assert_eq!(marks.file_bytes(&snapshot(7)), Some(10));
    marks.toggle(Path::new("dir"));
    assert_eq!(marks.file_bytes(&first), None);
    marks.retain(|p| p == Path::new("a"));
    assert_eq!(marks.file_bytes(&first), Some(2));
    marks.extend([PathBuf::from("missing")]);
    assert_eq!(marks.file_bytes(&first), None);
}
