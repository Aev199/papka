//! Cut state belongs to one clipboard revision, independent of selection and focus.
use std::{collections::HashSet, path::{Path, PathBuf}, sync::{Arc, Weak}, time::Duration};
use filemanager_core::{clipboard::{self, ClipboardFiles}, path_utils::normalize_extended_path};
use gpui::{AppContext, Context};
use crate::Explorer;

fn key(path: &Path) -> PathBuf {
    let path = normalize_extended_path(path);
    #[cfg(windows)]
    let path = path.to_string_lossy().to_lowercase().into();
    path
}

pub(crate) struct CutBatch {
    sequence: u32,
    paths: Vec<PathBuf>,
}

impl CutBatch {
    fn remaining(&self, completed: &[PathBuf]) -> Vec<PathBuf> {
        let done: HashSet<_> = completed.iter().map(|p| key(p)).collect();
        self.paths.iter().filter(|p| !key(p).ancestors().any(|a| done.contains(a))).cloned().collect()
    }

    pub(crate) fn finish(&self, completed: &[PathBuf]) -> std::io::Result<()> {
        let files = ClipboardFiles { paths: self.remaining(completed), cut: true };
        clipboard::replace_if_current(self.sequence, &files)?;
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct CutState {
    owned: Option<u32>,
    items: HashSet<PathBuf>,
    active: Weak<CutBatch>,
}

impl CutState {
    pub(crate) fn contains(&self, path: &Path) -> bool {
        !self.items.is_empty() && self.items.contains(&key(path))
    }

    pub(crate) fn show(&mut self, sequence: u32, paths: &[PathBuf]) {
        self.owned = (!paths.is_empty() && sequence != 0).then_some(sequence);
        self.items = paths.iter().map(|p| key(p)).collect();
    }

    pub(crate) fn busy(&self, sequence: u32) -> bool {
        self.active.upgrade().is_some_and(|batch| batch.sequence == sequence)
    }

    pub(crate) fn begin(&mut self, sequence: u32, paths: Vec<PathBuf>) -> Arc<CutBatch> {
        let batch = Arc::new(CutBatch { sequence, paths });
        self.active = Arc::downgrade(&batch);
        batch
    }
}

impl Explorer {
    pub(crate) fn cancel_cut(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(seq) = self.cut.owned else { return false };
        if self.cut.busy(seq) { return false; }
        match clipboard::replace_if_current(seq, &ClipboardFiles { paths: vec![], cut: false }) {
            Ok(false) => return false,
            Ok(true) => {
                self.cut.show(0, &[]);
                self.status = "Вырезание отменено".into();
            }
            Err(e) => self.status = format!("Буфер обмена недоступен: {e}"),
        }
        cx.notify();
        true
    }

    pub(crate) fn watch_cut(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |weak, cx| {
            let mut seen = 0;
            loop {
                cx.background_executor().timer(Duration::from_millis(300)).await;
                if weak.upgrade().is_none() { break; }
                let seq = clipboard::sequence();
                if seq == seen { continue; }
                let result = cx.background_spawn(async move {
                    clipboard::read_files().map(|files| files.filter(|f| f.cut)
                        .map(|f| f.paths.iter().map(|p| key(p)).collect::<HashSet<_>>())
                        .unwrap_or_default())
                }).await;
                let Ok(items) = result else { continue };
                if seq != clipboard::sequence() { continue; }
                seen = seq;
                if weak.update(cx, |this, cx| {
                    let replaced = this.cut.owned.is_some_and(|s| s != seq);
                    if replaced {
                        this.cut.owned = None;
                        if this.status.starts_with("Вырезано:") { this.status.clear(); }
                    }
                    if replaced || this.cut.items != items {
                        this.cut.items = items;
                        cx.notify();
                    }
                }).is_err() { break; }
            }
        }).detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_move_keeps_skipped_siblings_and_releases_ticket_on_drop() {
        let mut state = CutState::default();
        let batch = state.begin(7, vec!["dir".into(), "dir/a".into(), "dir2".into()]);
        assert!(state.busy(7));
        assert!(!state.busy(8));
        assert_eq!(batch.remaining(&["dir".into()]), vec![PathBuf::from("dir2")]);
        assert_eq!(batch.remaining(&[]), batch.paths);
        drop(batch);
        assert!(!state.busy(7));
    }
}
