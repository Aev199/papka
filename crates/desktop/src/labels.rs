//! Colour labels (work statuses) of files and folders, see core `labels`.
//! All of them are held in memory; changes are written in the background.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use filemanager_core::labels::{self, Label, Labels};
use filemanager_core::operations::{Action, Receipt};
use filemanager_core::panes::GroupId;
use gpui::{AppContext, Context};

use crate::Explorer;

/// The colour of a label, the same in both themes.
pub(crate) fn color(label: Label) -> u32 {
    match label {
        Label::Work => 0x4F8EF7,
        Label::Review => 0xE0A030,
        Label::Issued => 0x3FB06A,
        Label::Obsolete => 0x8D8D94,
        Label::Important => 0xE5534B,
    }
}

enum LabelWrite {
    Set(Vec<PathBuf>, Option<Label>),
    Move(PathBuf, PathBuf),
}

impl LabelWrite {
    fn apply(&self, store: &Labels) -> std::io::Result<()> {
        match self {
            Self::Set(paths, label) => store.set(paths, *label),
            Self::Move(from, to) => store.moved(from, to),
        }
    }
}

#[derive(Default)]
pub(crate) struct LabelState {
    store: Option<Arc<Labels>>,
    pending: std::collections::VecDeque<Arc<LabelWrite>>,
    pub(crate) writing: bool,
    pub(crate) save_error: Option<String>,
    map: HashMap<String, Label>,
    /// Panes that show only items with a label.
    pub(crate) filters: HashMap<GroupId, Label>,
    /// Bumped on every change, so filtered views are made again.
    pub(crate) revision: u64,
}

impl LabelState {
    pub(crate) fn open() -> LabelState {
        let store = Labels::open(Labels::default_path()).ok().map(Arc::new);
        Self::from_store(store)
    }

    pub(crate) fn recovered_from(&self) -> Option<&Path> {
        self.store.as_deref().and_then(Labels::recovered_from)
    }

    pub(crate) fn from_store(store: Option<Arc<Labels>>) -> LabelState {
        let map = store.as_ref().and_then(|store| store.all().ok()).unwrap_or_default();
        LabelState { store, map, ..LabelState::default() }
    }

    // Keep the head until SQLite confirms the transaction. Later writes
    // must never overtake a failed rename, even on retry.
    fn begin_write(&mut self) -> Option<(Arc<Labels>, Arc<LabelWrite>)> {
        if self.writing { return None; }
        let next = (self.store.clone()?, self.pending.front()?.clone());
        self.writing = true;
        self.save_error = None;
        Some(next)
    }

    fn finish_write(&mut self, result: std::io::Result<()>) {
        self.writing = false;
        match result {
            Ok(()) => { self.pending.pop_front(); }
            Err(error) => self.save_error = Some(format!("Не удалось сохранить метки: {error}")),
        }
    }

    pub(crate) fn retain_groups(&mut self, ids: &[GroupId]) {
        self.filters.retain(|id, _| ids.contains(id));
    }

    pub(crate) fn get(&self, path: &Path) -> Option<Label> {
        if self.map.is_empty() { return None; }
        self.map.get(&labels::key(path)).copied()
    }
}

impl Explorer {
    pub(crate) fn save_labels(&mut self, cx: &mut Context<Self>) {
        let Some((store, op)) = self.labels.begin_write() else { return };
        let task = cx.background_spawn(async move { op.apply(&store) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.labels.finish_write(result);
                if let Some(error) = &this.labels.save_error {
                    this.status = error.clone();
                } else if this.labels.pending.is_empty() {
                    if this.close_error.as_deref().is_some_and(|e| e.starts_with("Не удалось сохранить метки:")) {
                        this.close_error = None;
                        this.status = "Метки сохранены".into();
                    }
                } else {
                    this.save_labels(cx);
                }
                cx.notify();
            });
        }).detach();
    }

    pub(crate) fn label_of(&self, path: &Path) -> Option<Label> {
        self.labels.get(path)
    }

    /// Alt+1…5 and the menus: labels the selection (None: removes it).
    pub(crate) fn set_label(&mut self, paths: Vec<PathBuf>, label: Option<Label>, cx: &mut Context<Self>) {
        if paths.is_empty() { return; }
        for path in &paths {
            match label {
                Some(label) => { self.labels.map.insert(labels::key(path), label); }
                None => { self.labels.map.remove(&labels::key(path)); }
            }
        }
        self.labels.revision += 1;
        if self.label_filter(self.active_side()).is_some() { self.reconcile_filter_selection(); }
        let count = paths.len();
        self.status = match (label, count) {
            (Some(label), 1) => format!("Метка «{}»", label.name()),
            (Some(label), _) => format!("Метка «{}»: {count}", label.name()),
            (None, 1) => "Метка снята".into(),
            (None, _) => format!("Метки сняты: {count}"),
        };
        if self.labels.store.is_some() {
            self.labels.pending.push_back(Arc::new(LabelWrite::Set(paths, label)));
            self.save_labels(cx);
        } else {
            self.status.push_str(" (не сохранится: база меток недоступна)");
        }
        cx.notify();
    }

    /// Alt+1…5, Alt+0.
    pub(crate) fn key_label(&mut self, label: Option<Label>, cx: &mut Context<Self>) {
        if self.interface_modal() || self.renaming.is_some() { return; }
        let paths = self.selection();
        if paths.is_empty() {
            self.status = "Выберите файлы или папки для метки".into();
            cx.notify();
            return;
        }
        self.set_label(paths, label, cx);
    }

    /// Shows only items with `label` in the active pane (None: all again).
    pub(crate) fn set_label_filter(&mut self, label: Option<Label>, cx: &mut Context<Self>) {
        let group = self.browser.active;
        self.search.reveal_on_load = None;
        match label {
            Some(label) => {
                self.labels.filters.insert(group, label);
                self.status = format!("Файлы только с меткой «{}»", label.name());
            }
            None => {
                self.labels.filters.remove(&group);
                self.status = "Фильтр по метке снят".into();
            }
        }
        self.labels.revision += 1;
        if label.is_some() { self.reconcile_filter_selection(); }
        cx.notify();
    }

    pub(crate) fn label_filter(&self, group: GroupId) -> Option<Label> {
        self.labels.filters.get(&group).copied()
    }

    /// Renamed and moved items keep their labels; an undone move takes
    /// them back (`undo` = true).
    pub(crate) fn follow_labels(&mut self, receipts: &[Receipt], undo: bool, cx: &mut Context<Self>) {
        let moves: Vec<(PathBuf, PathBuf)> = receipts.iter()
            .filter(|receipt| !receipt.merged_directory() && matches!(receipt.action, Action::Move | Action::Rename))
            .filter_map(|receipt| receipt.destination.clone().map(|to| (receipt.source.clone(), to)))
            .map(|(from, to)| if undo { (to, from) } else { (from, to) })
            .filter(|(from, _)| {
                let old = labels::key(from);
                self.labels.map.keys().any(|key| key == &old || key.starts_with(&old)
                    && key[old.len()..].starts_with(['\\', '/']))
            })
            .collect();
        if moves.is_empty() { return; }
        for (from, to) in &moves {
            labels::move_in_map(&mut self.labels.map, from, to);
        }
        self.labels.revision += 1;
        if self.labels.store.is_some() {
            self.labels.pending.extend(moves.into_iter().map(|(from,to)| Arc::new(LabelWrite::Move(from,to))));
            self.save_labels(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_writes_and_moves_commit_in_fifo_order() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("papka-labels-test-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        struct CleanDir(PathBuf);
        impl Drop for CleanDir {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }
        let _clean = CleanDir(dir.clone());
        let store = Arc::new(Labels::open(dir.join("labels.sqlite3")).unwrap());
        let mut state = LabelState::from_store(Some(store.clone()));
        let a = dir.join("alpha.dwg");
        let b = dir.join("beta.dwg");
        state.pending.extend([
            LabelWrite::Set(vec![a.clone()], Some(Label::Work)),
            LabelWrite::Move(a.clone(), b.clone()),
            LabelWrite::Set(vec![b.clone()], Some(Label::Issued)),
            LabelWrite::Move(b.clone(), a.clone()),
            LabelWrite::Set(vec![a.clone()], Some(Label::Review)),
        ].into_iter().map(Arc::new));
        let (_, first) = state.begin_write().unwrap();
        assert!(state.begin_write().is_none());
        state.finish_write(first.apply(&store));
        let (_, failed) = state.begin_write().unwrap();
        state.finish_write(Err(std::io::Error::other("database busy")));
        assert!(state.save_error.is_some());
        let (_, retry) = state.begin_write().unwrap();
        assert!(Arc::ptr_eq(&failed, &retry));
        state.finish_write(retry.apply(&store));
        assert_eq!(store.all().unwrap().get(&labels::key(&b)), Some(&Label::Work));
        while let Some((db, op)) = state.begin_write() {
            op.apply(&db).unwrap();
            state.finish_write(Ok(()));
        }
        assert!(!state.writing && state.save_error.is_none() && state.pending.is_empty());
        let all = store.all().unwrap();
        assert_eq!(all.get(&labels::key(&a)), Some(&Label::Review));
        assert_eq!(all.get(&labels::key(&b)), None);
    }
}
