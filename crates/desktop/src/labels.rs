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
    Set {
        paths: Vec<PathBuf>,
        label: Option<Label>,
        done: std::sync::mpsc::SyncSender<std::io::Result<()>>,
    },
    Move(Vec<(PathBuf, PathBuf)>),
    #[cfg(test)]
    Flush(std::sync::mpsc::SyncSender<()>),
}

#[derive(Default)]
pub(crate) struct LabelState {
    store: Option<Arc<Labels>>,
    writer: Option<std::sync::mpsc::Sender<LabelWrite>>,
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

    pub(crate) fn from_store(store: Option<Arc<Labels>>) -> LabelState {
        let map = store.as_ref().and_then(|store| store.all().ok()).unwrap_or_default();
        LabelState { store, map, ..LabelState::default() }
    }

    fn send(&mut self, write: LabelWrite) -> std::io::Result<()> {
        let Some(store) = self.store.clone() else {
            return Err(std::io::Error::other("база меток недоступна"));
        };
        if self.writer.is_none() {
            let (tx, rx) = std::sync::mpsc::channel::<LabelWrite>();
            std::thread::Builder::new().name("papka-labels-writer".into()).spawn(move || {
                while let Ok(op) = rx.recv() {
                    match op {
                        LabelWrite::Set { paths, label, done } => {
                            let _ = done.send(store.set(&paths, label));
                        }
                        LabelWrite::Move(moves) => {
                            for (from, to) in moves { let _ = store.moved(&from, &to); }
                        }
                        #[cfg(test)]
                        LabelWrite::Flush(done) => {
                            let _ = done.send(());
                        }
                    }
                }
            })?;
            self.writer = Some(tx);
        }
        let sent = self.writer.as_ref().is_some_and(|tx| tx.send(write).is_ok());
        if !sent {
            self.writer = None;
            return Err(std::io::Error::other("поток сохранения меток остановлен"));
        }
        Ok(())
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
            let (done_tx, done_rx) = std::sync::mpsc::sync_channel(1);
            if let Err(error) = self.labels.send(LabelWrite::Set { paths, label, done: done_tx }) {
                self.status = format!("Метка не сохранена: {error}");
            } else {
                let task = cx.background_spawn(async move {
                    done_rx.recv().unwrap_or_else(|_| Err(std::io::Error::other("поток сохранения меток остановлен")))
                });
                cx.spawn(async move |this, cx| {
                    if let Err(error) = task.await {
                        let _ = this.update(cx, |this, cx| {
                            this.status = format!("Метка не сохранена: {error}");
                            cx.notify();
                        });
                    }
                }).detach();
            }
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
    pub(crate) fn follow_labels(&mut self, receipts: &[Receipt], undo: bool) {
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
            let _ = self.labels.send(LabelWrite::Move(moves));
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
        let (tx1, _rx1) = std::sync::mpsc::sync_channel(1);
        state.send(LabelWrite::Set { paths: vec![a.clone()], label: Some(Label::Work), done: tx1 }).unwrap();
        state.send(LabelWrite::Move(vec![(a.clone(), b.clone())])).unwrap();
        let (tx2, _rx2) = std::sync::mpsc::sync_channel(1);
        state.send(LabelWrite::Set { paths: vec![b.clone()], label: Some(Label::Issued), done: tx2 }).unwrap();
        state.send(LabelWrite::Move(vec![(b.clone(), a.clone())])).unwrap();
        let (tx3, _rx3) = std::sync::mpsc::sync_channel(1);
        state.send(LabelWrite::Set { paths: vec![a.clone()], label: Some(Label::Review), done: tx3 }).unwrap();
        let (flush_tx, flush_rx) = std::sync::mpsc::sync_channel(1);
        state.send(LabelWrite::Flush(flush_tx)).unwrap();
        flush_rx.recv().unwrap();
        let all = store.all().unwrap();
        assert_eq!(all.get(&labels::key(&a)), Some(&Label::Review));
        assert_eq!(all.get(&labels::key(&b)), None);
    }
}
