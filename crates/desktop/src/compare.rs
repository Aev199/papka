//! «Сравнить с соседней панелью»: the folders of two panes side by side,
//! and copying what is missing or newer in one direction. Copies run one
//! folder at a time through the usual journalled transfer. Without a
//! Recycle Bin, replacements need explicit approval before any job starts.
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool,AtomicU64,Ordering};
static REQUEST:AtomicU64=AtomicU64::new(1);

use filemanager_core::folder_compare::{compare, Difference, Row};
use filemanager_core::operations::{Conflict, DropZone};
use gpui::{AppContext, Context};

use crate::{Explorer, Transfer};

#[derive(Clone, Copy)]
pub(crate) struct PermanentSync {
    pub(crate) token: u64,
    pub(crate) to_right: bool,
    pub(crate) replacements: usize,
}

#[derive(Clone)]
pub(crate) struct Comparison {
    pub(crate) request_id: u64,
    pub(crate) scroll: gpui::UniformListScrollHandle,
    pub(crate) cancelled: std::sync::Arc<AtomicBool>,
    pub(crate) preparing: bool,
    pub(crate) content: Option<filemanager_core::folder_compare::ContentStats>,
    pub(crate) recycle_left: bool,
    pub(crate) recycle_right: bool,
    pub(crate) approval: Option<PermanentSync>,
    pub(crate) left: PathBuf,
    pub(crate) right: PathBuf,
    /// `None` while comparing.
    pub(crate) rows: Option<Result<std::sync::Arc<Vec<Row>>, String>>,
    pub(crate) to_right: usize,
    pub(crate) to_left: usize,
}

impl Comparison {
    fn new(left: PathBuf, right: PathBuf) -> Self {
        Self {
            request_id: REQUEST.fetch_add(1, Ordering::Relaxed),
            scroll: Default::default(),
            cancelled: std::sync::Arc::new(AtomicBool::new(false)),
            left, right, rows: None, approval: None,
            preparing: false, content: None, recycle_left: false, recycle_right: false,
            to_right: 0, to_left: 0,
        }
    }
    fn set_rows(&mut self, rows: Result<(Vec<Row>, Option<filemanager_core::folder_compare::ContentStats>), String>) {
        match rows {
            Ok((rows, stats)) => {
                self.content = stats;
                if stats.is_some() {
                    self.to_right = 0;
                    self.to_left = 0;
                } else {
                    self.to_right = rows.iter().filter(|row| moves(row, true)).count();
                    self.to_left = rows.iter().filter(|row| moves(row, false)).count();
                }
                self.rows = Some(Ok(std::sync::Arc::new(rows)));
            }
            Err(error) => {
                self.to_right = 0;
                self.to_left = 0;
                self.rows = Some(Err(error));
            }
        }
    }
    fn permanent_replacements(&self, to_right: bool) -> usize {
        let recycle = if to_right { self.recycle_right } else { self.recycle_left };
        if recycle { return 0; }
        let newer = if to_right { Difference::LeftNewer } else { Difference::RightNewer };
        self.rows.as_ref().and_then(|r| r.as_ref().ok())
            .map_or(0, |rows| rows.iter().filter(|row| row.difference == newer).count())
    }
    fn accepts(&self,request:u64)->bool {
        self.request_id==request && self.rows.is_none() && !self.cancelled.load(Ordering::Relaxed)
    }
    pub(crate) fn count(&self, to_right: bool) -> usize {
        if self.content.is_some() { return 0; }
        if to_right { self.to_right } else { self.to_left }
    }
}

pub(crate) fn side_labels(row: &Row) -> (String,String) {
    use filemanager_core::format::{format_size,format_time};
    let (left, right) = row.directory_sides();
    let label = |side:&Option<filemanager_core::folder_compare::Side>, directory:bool| match side {
        Some(_) if directory => "папка".to_string(),
        Some(s) if row.difference == Difference::TypeDiffers => format!("файл · {}",format_size(s.size)),
        Some(s) => format!("{} · {}",format_size(s.size),s.modified.map(format_time).unwrap_or_default()),
        None => "—".into(),
    };
    (label(&row.left,left),label(&row.right,right))
}

/// Rows copied when syncing in this direction: missing on the other side
/// or newer here. Same-time size differences stay for the user to decide.
fn moves(row: &Row, to_right: bool) -> bool {
    matches!((row.difference, to_right),
        (Difference::OnlyLeft | Difference::LeftNewer, true) | (Difference::OnlyRight | Difference::RightNewer, false))
}

impl Explorer {
    /// Compares the active pane's folder with the neighbouring pane's.
    pub(crate) fn open_comparison(&mut self, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(other) = self.browser.other_group(self.browser.active) else {
            self.status = "Для сравнения откройте вторую панель (Ctrl+Shift+S)".into();
            cx.notify();
            return;
        };
        // «Слева» is the pane drawn first (left or top), whichever is active.
        let leaves = self.browser.leaves();
        let order = |id| leaves.iter().position(|leaf| *leaf == id).unwrap_or(0);
        let (first, second) = if order(self.browser.active) <= order(other) { (self.browser.active, other) } else { (other, self.browser.active) };
        let (left, right) = (self.pane_path(first), self.pane_path(second));
        if left == right {
            self.status = "В обеих панелях одна и та же папка".into();
            cx.notify();
            return;
        }
        self.compare_folders(left, right, false, cx);
    }

    pub(crate) fn rerun_comparison(&mut self, request: u64, cx: &mut Context<Self>) {
        let Some(view) = self.comparison.as_ref().filter(|c| c.request_id == request && c.approval.is_none()) else { return };
        self.compare_folders(view.left.clone(), view.right.clone(), false, cx);
    }

    pub(crate) fn verify_comparison(&mut self, request: u64, cx: &mut Context<Self>) {
        let Some(view) = self.comparison.as_ref().filter(|c| c.request_id == request
            && c.approval.is_none() && c.rows.is_some() && !c.preparing) else { return };
        self.compare_folders(view.left.clone(), view.right.clone(), true, cx);
    }

    pub(crate) fn close_comparison(&mut self, request: u64, cx: &mut Context<Self>) {
        let Some(view) = self.comparison.as_ref().filter(|v| v.request_id==request && v.approval.is_none()) else { return };
        if view.content.is_some() && view.rows.is_none() {
            self.status = "Проверка содержимого не завершена".into();
        }
        view.cancelled.store(true,Ordering::Relaxed);
        self.comparison = None;
        cx.notify();
    }

    fn compare_folders(&mut self, left: PathBuf, right: PathBuf, content: bool, cx: &mut Context<Self>) {
        let mut view = Comparison::new(left.clone(), right.clone());
        if content { view.content = Some(Default::default()); }
        let request_id = view.request_id;
        let cancelled = view.cancelled.clone();
        if let Some(previous) = self.comparison.replace(view) {
            previous.cancelled.store(true,Ordering::Relaxed);
        }
        let network = filemanager_core::path_utils::is_network_path(&left)
            || filemanager_core::path_utils::is_network_path(&right);
        let task = cx.background_spawn(crate::network::scan(network, move || {
            let rows = if content {
                filemanager_core::folder_compare::compare_content(&left, &right, &cancelled)
                    .map(|(rows, stats)| (rows, Some(stats)))
            } else {
                compare(&left, &right, &cancelled).map(|rows| (rows, None))
            }.map_err(|e| e.to_string());
            if cancelled.load(Ordering::Relaxed) { return Ok(None); }
            if content { return Ok(Some((rows, false, false))); }
            // Ask the same drive classifier as the replacement worker. Never
            // query network/mapped drives on every frame of the comparison.
            let recycle = filemanager_core::path_utils::has_recycle_bin;
            Ok(Some((rows, recycle(&left), recycle(&right))))
        }));
        cx.spawn(async move |this, cx| {
            let (rows, recycle_left, recycle_right) = match task.await {
                Ok(Some(done)) => done,
                Ok(None) => return,
                Err(error) => (Err(error.to_string()), false, false),
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(view) = this.comparison.as_mut().filter(|c| c.accepts(request_id)) {
                    view.recycle_left = recycle_left;
                    view.recycle_right = recycle_right;
                    view.set_rows(rows);
                    cx.notify();
                }
            });
        }).detach();
        cx.notify();
    }

    pub(crate) fn request_sync(&mut self, request: u64, to_right: bool, cx: &mut Context<Self>) {
        let Some(view) = self.comparison.as_mut().filter(|c| c.request_id == request && c.approval.is_none()) else { return };
        if view.count(to_right) == 0 { return; }
        let replacements = view.permanent_replacements(to_right);
        if replacements == 0 { return self.sync_comparison(to_right, cx); }
        // Confirm the entire direction before even queuing the new files.
        view.approval = Some(PermanentSync {
            token: REQUEST.fetch_add(1, Ordering::Relaxed), to_right, replacements,
        });
        cx.notify();
    }

    pub(crate) fn answer_sync(&mut self, token: u64, approve: bool, cx: &mut Context<Self>) {
        let Some(view) = self.comparison.as_mut() else { return };
        let Some(decision) = view.approval.filter(|a| a.token == token) else { return };
        view.approval = None;
        if approve { self.sync_comparison(decision.to_right, cx); }
        cx.notify();
    }

    /// Escape and the default Enter action return to the comparison.
    pub(crate) fn cancel_sync_approval(&mut self, cx: &mut Context<Self>) -> bool {
        if self.comparison.as_mut().and_then(|view| view.approval.take()).is_none() { return false; }
        cx.notify();
        true
    }

    /// Copies the differences one way: one transfer per target folder, new
    /// items and replacements separately, run one after another.
    fn sync_comparison(&mut self, to_right: bool, cx: &mut Context<Self>) {
        let Some(comparison) = self.comparison.as_mut() else { return };
        if comparison.content.is_some() { return; }
        let Some(Ok(rows)) = comparison.rows.take() else { return };
        comparison.preparing = true;
        let request = comparison.request_id;
        let cancelled = comparison.cancelled.clone();
        let (left_root, right_root) = (comparison.left.clone(), comparison.right.clone());
        let task = cx.background_spawn(async move {
            let (from, to) = if to_right { (&left_root, &right_root) } else { (&right_root, &left_root) };
            let mut groups: BTreeMap<(PathBuf, bool), (DropZone, Vec<Conflict>, std::collections::HashSet<PathBuf>)> = BTreeMap::new();
            let mut skipped = 0;
            for row in rows.iter() {
                if cancelled.load(Ordering::Relaxed) { return None; }
                if !moves(row, to_right) { continue; }
                let replace = matches!(row.difference, Difference::LeftNewer | Difference::RightNewer);
                let target = to.join(row.relative.parent().unwrap_or(std::path::Path::new("")));
                let (zone, reviewed, seen) = groups.entry((target, replace)).or_default();
                let sides = if replace {
                    let (Some(left), Some(right)) = (&row.left, &row.right) else { skipped += 1; continue };
                    Some(if to_right { (left, right) } else { (right, left) })
                } else { None };
                let index = zone.items().len();
                if zone.add_to_batch(&from.join(&row.relative), seen).is_err() { skipped += 1; continue; }
                // Use the original comparison, not freshly read metadata. The job
                // can wait in the queue while either version changes on a share.
                if let (Some((incoming, existing)), Some(source)) = (sides, zone.items().get(index)) {
                    reviewed.push(Conflict {
                        source: source.clone(),
                        source_origin: None, existing_origin: None,
                        source_identity: incoming.identity, existing_identity: existing.identity,
                        source_size: Some(incoming.size), source_modified: incoming.modified,
                        existing_size: Some(existing.size), existing_modified: existing.modified,
                    });
                }
            }
            let transfers = groups.into_iter().filter(|(_, (zone, _, _))| !zone.items().is_empty())
                .map(|((target, _), (zone, reviewed, _))| Transfer { cut: None, zone, target, copy: true,
                    keep_both: false, new_only: false, reviewed, restore_failed: false, import:None })
                .collect::<Vec<_>>();
            Some((transfers, skipped))
        });
        cx.spawn(async move |weak, cx| {
            let Some((transfers, skipped)) = task.await else { return };
            let _ = weak.update(cx, |this, cx| {
                if !this.comparison.as_ref().is_some_and(|c| c.preparing && c.accepts(request)) { return; }
                this.comparison = None;
                this.transfers.queue.extend(transfers);
                if skipped > 0 { this.status = format!("Пропущено недоступных: {skipped}"); }
                this.start_queued(cx);
                cx.notify();
            });
        }).detach();
        cx.notify();
    }
}

#[cfg(test)]mod request_tests {
    use super::*;
    #[test]fn abandoned_same_folder_request_cannot_fill_a_reopened_comparison(){
        let old=Comparison::new("a".into(),"b".into());let mut current=Comparison::new("a".into(),"b".into());
        assert!(!current.accepts(old.request_id));assert!(current.accepts(current.request_id));
        current.rows=Some(Ok(std::sync::Arc::new(Vec::new())));assert!(!current.accepts(current.request_id));
    }
}

#[cfg(test)]
mod sync_tests {
    use super::*;

    #[test]
    fn approval_counts_replacements_on_the_destination_only() {
        use Difference::*;
        let mut view = Comparison::new("left".into(),"right".into());
        assert_eq!(view.permanent_replacements(true),0);
        let rows = [OnlyLeft,OnlyRight,RightNewer,RightNewer,LeftNewer,SizeDiffers,TypeDiffers]
            .into_iter().map(|difference| Row {
                difference, relative: "file".into(), is_dir:false, left:None, right:None, note: None,
            }).collect();
        view.set_rows(Ok((rows, None)));
        assert_eq!((view.count(true),view.count(false)),(2,3));
        assert_eq!((view.permanent_replacements(true),view.permanent_replacements(false)),(1,2));
        view.recycle_right = true;
        assert_eq!((view.permanent_replacements(true),view.permanent_replacements(false)),(0,2));
        view.recycle_left = true;
        assert_eq!(view.permanent_replacements(false),0);
        view.content = Some(Default::default());
        assert_eq!((view.count(true),view.count(false)),(0,0));
    }
}
