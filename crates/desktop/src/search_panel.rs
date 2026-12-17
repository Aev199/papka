//! Recursive search in the active pane's folder: a live walk that streams
//! hits into a results panel, with quick filters beside the query syntax.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use filemanager_core::find::{self, Hit, Kind, Progress, Query};
use gpui::{Context, UniformListScrollHandle};

use crate::Explorer;

/// Enough for any useful list; the walk stops there and says so.
const LIMIT: usize = 5000;

/// Quick date filters, cycled by one button.
pub(crate) const PERIODS: [(&str, Option<&str>); 5] = [
    ("Любая дата", None),
    ("Сегодня", Some("сегодня")),
    ("За неделю", Some("неделя")),
    ("За месяц", Some("месяц")),
    ("За год", Some("год")),
];

/// How deep to look, cycled by one button: levels below the folder.
pub(crate) const DEPTHS: [(&str, Option<usize>); 5] = [
    ("Все вложенные", None),
    ("Только эта папка", Some(0)),
    ("+1 уровень", Some(1)),
    ("+2 уровня", Some(2)),
    ("+3 уровня", Some(3)),
];
pub(crate) const DEPTH_KEY: &str = "search_depth";

pub(crate) const SYNTAX_HINT: &str = "Слова ищутся в имени, во всех вложенных папках. \
Маски: *.dwg  ·  расш:pdf,dwg  ·  тип:папка  ·  размер:>10мб  ·  дата:неделя или дата:>01.09.2026  ·  глубина:1  ·  текст:\"фраза\" — внутри текстовых файлов";

#[derive(Default)]
pub(crate) struct SearchState {
    /// The text of the bottom field as last typed.
    pub(crate) query: String,
    /// The folder the results belong to.
    pub(crate) root: Option<PathBuf>,
    pub(crate) active: bool,
    pub(crate) busy: bool,
    pub(crate) generation: u64,
    pub(crate) hits: Vec<Hit>,
    /// Visible rows can belong to the previous query while waiting for a new
    /// batch. They are dimmed and strictly non-interactive.
    pub(crate) displayed_generation: u64,
    pub(crate) selection_to_restore: Option<PathBuf>,
    /// One «Показать в папке» request for a tab, never a file-operation target.
    pub(crate) reveal_on_load: Option<(u64, PathBuf)>,
    pub(crate) workers: Arc<AtomicUsize>,
    pub(crate) waiting: bool,
    pub(crate) stopped: bool,
    pub(crate) progress: Progress,
    pub(crate) cancel: Option<Arc<AtomicBool>>,
    /// Words may also be found inside text files.
    pub(crate) content: bool,
    pub(crate) kind: Kind,
    pub(crate) period: usize,
    /// Index into `DEPTHS`; remembered between runs.
    pub(crate) depth: usize,
    pub(crate) selected: Option<usize>,
    pub(crate) scroll: UniformListScrollHandle,
    pub(crate) started: Option<Instant>,
    pub(crate) elapsed: Duration,
}

const MAX_WORKERS: usize = 2;

struct WorkerSlot(Arc<AtomicUsize>);
impl WorkerSlot {
    fn acquire(workers: &Arc<AtomicUsize>) -> Option<Self> {
        workers.fetch_update(Ordering::AcqRel, Ordering::Acquire,
            |n| (n < MAX_WORKERS).then_some(n + 1)).ok()?;
        Some(Self(workers.clone()))
    }
}
impl Drop for WorkerSlot {
    fn drop(&mut self) { self.0.fetch_sub(1, Ordering::AcqRel); }
}

impl SearchState {
    pub(crate) fn current_rows(&self) -> bool {
        self.active && self.displayed_generation == self.generation
    }

    /// Read-only commands share the current result; never fall through to
    /// a folder selection while a previous result stream is fading away.
    pub(crate) fn current_hit(&self) -> Option<&Hit> {
        if !self.current_rows() { return None; }
        self.hits.get(self.selected?)
    }

    pub(crate) fn accepts_row(&self, generation: u64, index: usize, path: &std::path::Path) -> bool {
        self.current_rows() && self.generation == generation
            && self.hits.get(index).is_some_and(|hit| hit.path == path)
    }

    fn remember_selection(&mut self) {
        if self.current_rows() {
            self.selection_to_restore = self.selected.and_then(|i| self.hits.get(i)).map(|hit| hit.path.clone());
        }
    }

    pub(crate) fn clear_results(&mut self) {
        self.hits.clear();
        self.selected = None;
        self.selection_to_restore = None;
        self.reveal_on_load = None;
        self.displayed_generation = self.generation;
        self.waiting = false;
        self.stopped = false;
    }

    fn accept_batch(&mut self, generation: u64, hits: Vec<Hit>, done: bool) {
        if !self.active || generation != self.generation { return; }
        if self.displayed_generation != generation {
            // Keep the old layout until the first real batch or final empty
            // result. Never append two generations to the same vector.
            if hits.is_empty() && !done { return; }
            self.hits.clear();
            self.selected = None;
            self.displayed_generation = generation;
        }
        let start = self.hits.len();
        self.hits.extend(hits);
        if let Some(path) = self.selection_to_restore.as_ref() {
            if let Some(index) = self.hits[start..].iter().position(|hit| &hit.path == path) {
                self.selected = Some(start + index);
                self.scroll.scroll_to_item(start + index, gpui::ScrollStrategy::Nearest);
                self.selection_to_restore = None;
            }
        }
        if done { self.selection_to_restore = None; }
    }

    pub(crate) fn select_row(&mut self, index: usize) {
        if self.current_rows() && index < self.hits.len() {
            self.selection_to_restore = None;
            self.selected = Some(index);
        }
    }
}

#[derive(Default)]
struct Feed {
    hits: Vec<Hit>,
    progress: Progress,
    done: bool,
}

impl Explorer {
    fn search_query_with_filters(&self) -> Query {
        let mut query = Query::parse(&self.search.query);
        if self.search.kind != Kind::Any { query.kind = self.search.kind; }
        if query.modified_after.is_none()
            && let Some(word) = PERIODS[self.search.period.min(PERIODS.len() - 1)].1 {
            query.modified_after = find::since(word);
        }
        query
    }

    pub(crate) fn stop_search(&mut self) {
        if let Some(cancel) = self.search.cancel.take() { cancel.store(true, Ordering::Relaxed); }
    }

    /// Start (or restart) the walk from the active pane's folder.
    pub(crate) fn run_search(&mut self, cx: &mut Context<Self>) {
        self.search.remember_selection();
        self.stop_search();
        self.search.generation = self.search.generation.wrapping_add(1);
        let generation = self.search.generation;
        let root = self.search.root.clone().unwrap_or_else(|| self.pane_path(self.active_side()));
        self.search.root = Some(root.clone());
        self.search.selected = None;
        self.search.progress = Progress::default();
        self.search.waiting = false;
        self.search.stopped = false;
        self.last_click = None;
        let query = self.search_query_with_filters();
        if query.is_empty() {
            self.search.clear_results();
            self.search.busy = false;
            self.status = "Введите, что искать".into();
            cx.notify();
            return;
        }
        let Some(slot) = WorkerSlot::acquire(&self.search.workers) else {
            self.search.waiting = true;
            self.search.busy = true;
            // Old SMB syscalls may not be interruptible. Only the latest
            // generation waits for capacity; never spawn unbounded walks.
            cx.spawn(async move |weak, cx| loop {
                cx.background_executor().timer(Duration::from_millis(200)).await;
                let again = weak.update(cx, |this, cx| {
                    if !this.search.active || this.search.generation != generation || !this.search.waiting { return false; }
                    if this.search.workers.load(Ordering::Acquire) >= MAX_WORKERS { return true; }
                    this.run_search(cx);
                    false
                }).unwrap_or(false);
                if !again { break; }
            }).detach();
            cx.notify();
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.search.cancel = Some(cancel.clone());
        self.search.started = Some(Instant::now());
        self.search.busy = true;
        self.status.clear();
        let feed = Arc::new(Mutex::new(Feed::default()));
        let worker = feed.clone();
        let options = find::Options {
            depth: DEPTHS[self.search.depth.min(DEPTHS.len() - 1)].1,
            content: self.search.content,
            limit: LIMIT,
            threads: find::Options::threads_for(&root),
        };
        // A plain thread: a long walk must not hold an executor worker.
        std::thread::spawn(move || {
            let _slot = slot;
            let mut emit = |batch: Vec<Hit>, progress: Progress| {
                let Ok(mut feed) = worker.lock() else { return false };
                feed.hits.extend(batch);
                feed.progress = progress;
                !cancel.load(Ordering::Relaxed)
            };
            let progress = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                find::search(&root, &query, options, &cancel, &mut emit)
            })).unwrap_or_else(|_| Progress::default());
            if let Ok(mut feed) = worker.lock() {
                feed.progress = progress;
                feed.done = true;
            }
        });
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(120)).await;
            let (hits, progress, done) = match feed.lock() {
                Ok(mut feed) => (std::mem::take(&mut feed.hits), feed.progress, feed.done),
                Err(_) => (Vec::new(), Progress::default(), true),
            };
            let running = this.update(cx, |this, cx| {
                if this.search.generation != generation || !this.search.active { return false; }
                let replacing = this.search.displayed_generation != generation && (!hits.is_empty() || done);
                if replacing {
                    this.smooth.cancel(&"search-hits".into());
                    let mut state = this.search.scroll.0.borrow_mut();
                    state.deferred_scroll_to_item = None;
                    state.base_handle.set_offset(gpui::point(gpui::px(0.), gpui::px(0.)));
                }
                this.search.accept_batch(generation, hits, done);
                this.search.progress = progress;
                if done {
                    this.search.busy = false;
                    this.search.cancel = None;
                    this.search.elapsed = this.search.started.map_or(Duration::ZERO, |start| start.elapsed());
                }
                cx.notify();
                !done
            }).unwrap_or(false);
            if !running { break; }
        }).detach();
        cx.notify();
    }

    /// Typing in an open search restarts it once the text settles.
    pub(crate) fn schedule_search(&mut self, cx: &mut Context<Self>) {
        self.search.remember_selection();
        self.search.generation = self.search.generation.wrapping_add(1);
        let generation = self.search.generation;
        self.stop_search();
        self.search.selected = None;
        self.search.busy = true;
        self.search.waiting = true;
        self.search.stopped = false;
        self.last_click = None;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(350)).await;
            let _ = this.update(cx, |this, cx| {
                if this.search.generation == generation && this.search.active { this.run_search(cx); }
            });
        }).detach();
    }

    /// Stop also invalidates a queued debounce or capacity wait.
    pub(crate) fn cancel_search(&mut self) {
        let current = self.search.current_rows();
        self.stop_search();
        self.search.generation = self.search.generation.wrapping_add(1);
        if current {
            // Retain the valid partial results, but do not accept late batches.
            self.search.displayed_generation = self.search.generation;
            self.search.selection_to_restore = None;
        } else {
            self.search.clear_results();
            self.search.progress = Progress::default();
        }
        self.search.busy = false;
        self.search.waiting = false;
        self.search.stopped = true;
        self.search.elapsed = self.search.started.map_or(Duration::ZERO, |start| start.elapsed());
    }

    pub(crate) fn set_search_kind(&mut self, kind: Kind, cx: &mut Context<Self>) {
        self.search.kind = kind;
        self.run_search(cx);
    }

    pub(crate) fn cycle_search_period(&mut self, cx: &mut Context<Self>) {
        self.search.period = (self.search.period + 1) % PERIODS.len();
        self.run_search(cx);
    }

    pub(crate) fn cycle_search_depth(&mut self, cx: &mut Context<Self>) {
        self.search.depth = (self.search.depth + 1) % DEPTHS.len();
        if let Some(store) = &self.workspaces {
            let _ = store.set_value(DEPTH_KEY, &self.search.depth.to_string());
        }
        self.run_search(cx);
    }

    pub(crate) fn toggle_search_content(&mut self, cx: &mut Context<Self>) {
        self.search.content = !self.search.content;
        self.run_search(cx);
    }

    /// Double click: open a file in its program, enter a folder.
    pub(crate) fn open_search_hit(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.search.current_rows() { return; }
        let Some(hit) = self.search.hits.get(index).cloned() else { return };
        if hit.is_dir {
            self.reveal_search_hit(hit.path, true, cx);
        } else {
            let side = self.active_side();
            self.open_entry(hit.path, false, side, cx);
        }
    }

    /// Show the hit in its folder, selected; the search closes.
    pub(crate) fn reveal_search_hit(&mut self, path: PathBuf, enter: bool, cx: &mut Context<Self>) {
        let side = self.active_side();
        self.close_search();
        self.filter_open = false;
        self.search_mode = false;
        self.filter.clear();
        self.search.query.clear();
        self.clear_filter = true;
        if enter {
            self.navigate_side(side, &path, None, cx);
        } else if let Some(parent) = path.parent() {
            self.navigate_side(side, parent, None, cx);
            if self.pane_path(side) != parent { return; }
            self.select_first_when_loaded = false;
            if !self.dirs.is_loading(parent) && !self.network.deferred_refresh.contains(parent) {
                self.load_directory(parent.to_owned(), true, cx);
            }
            self.search.reveal_on_load = Some((self.browser.active_tab().id(), path));
        }
        cx.notify();
    }

    /// A stale search hit or an old folder snapshot must never become a
    /// hidden selection. Wait for a fresh listing and yield to newer input.
    pub(crate) fn finish_search_reveal(&mut self, cx: &mut Context<Self>) {
        let Some((tab,path)) = self.search.reveal_on_load.take() else { return };
        let side = self.active_side();
        let folder = self.pane_path(side);
        if tab != self.browser.active_tab().id() || path.parent() != Some(folder.as_path())
            || self.search.active || self.selected.is_some() || !self.marked.is_empty()
            || self.filter_open || !self.filter.is_empty() || self.address_editing.is_some() { return; }
        if self.dirs.is_loading(&folder) || self.network.deferred_refresh.contains(&folder) {
            self.search.reveal_on_load = Some((tab,path));
            return;
        }
        let Some(listing) = self.dirs.cache.get(&folder).cloned() else { return };
        let Some(row) = listing.entries.iter().position(|e| e.path == path)
            .or_else(|| listing.entries.iter().position(|e| filemanager_core::path_utils::same_path(&e.path,&path))) else {
            self.status = "Объекта нет в текущем списке папки".into();
            return;
        };
        let entry = &listing.entries[row];
        let path = entry.path.clone();
        if entry.hidden && !self.show_hidden {
            self.status = "Объект скрыт. Ctrl+H — показать скрытые файлы".into();
            return;
        }
        // Keep matching filters and never change the global hidden-files preference.
        let kind = !entry.is_directory && self.kinds.get(side)
            .is_some_and(|k| !self.kinds.matches(k, &path));
        let label = !entry.is_directory && self.label_filter(side).is_some_and(|l| self.label_of(&path) != Some(l));
        if kind { self.set_kind_filter(None,cx); }
        if label { self.set_label_filter(None,cx); }
        let visible = |ui: &mut Self| ui.folder_view(side,&folder)
            .is_some_and(|(_,order)| order.contains(&row));
        if !visible(self) {
            if self.stack_versions && !entry.is_directory && !self.manual_orders.enabled(&folder) {
                let key = filemanager_core::versions::family_key(&entry.name);
                if self.open_stacks.insert((folder.clone(),key)) { self.stacks_rev += 1; }
            }
            if !visible(self) { return; }
        }
        if kind && label { self.status = "Сняты фильтры по типу и метке".into(); }
        self.motion.flash_as(crate::motion::Flash::Found, [path.clone()]);
        self.anchor = Some(path.clone());
        self.selected = Some(path);
        self.reveal_selected();
    }

    pub(crate) fn search_summary(&self) -> String {
        if self.search.waiting { return "Обновляем запрос…".into(); }
        if !self.search.current_rows() { return "Ищем… · предыдущие результаты неактивны".into(); }
        let progress = self.search.progress;
        let found = match progress.found {
            0 if self.search.busy => "Ищем…".to_string(),
            0 if self.search.stopped => "Поиск остановлен".to_string(),
            0 => "Ничего не найдено".to_string(),
            n => format!("Найдено: {n}{}", if progress.truncated { " (показаны первые)" } else { "" }),
        };
        let scanned = format!("просмотрено папок: {}, файлов: {}", progress.folders, progress.files);
        let denied = if progress.denied > 0 { format!(", без доступа: {}", progress.denied) } else { String::new() };
        let time = if self.search.busy { String::new() } else if self.search.stopped { " · остановлено".into() } else { format!(" · {:.1} с", self.search.elapsed.as_secs_f32()) };
        format!("{found} · {scanned}{denied}{time}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workers_are_bounded_and_release_capacity() {
        let count = Arc::new(AtomicUsize::new(0));
        let first = WorkerSlot::acquire(&count).unwrap();
        let second = WorkerSlot::acquire(&count).unwrap();
        assert!(WorkerSlot::acquire(&count).is_none());
        drop(first);
        assert!(WorkerSlot::acquire(&count).is_some());
        drop(second);
        assert_eq!(count.load(Ordering::Acquire), 0);
    }

    #[test]
    fn old_generations_cannot_activate_or_replace_rows() {
        let mut state = SearchState { active: true, generation: 2, displayed_generation: 1, ..Default::default() };
        assert!(!state.current_rows());
        assert!(!state.accepts_row(1, 0, std::path::Path::new("old")));
        state.accept_batch(1, Vec::new(), true);
        assert_eq!(state.displayed_generation, 1);
        state.accept_batch(2, Vec::new(), false);
        assert_eq!(state.displayed_generation, 1);
        state.accept_batch(2, Vec::new(), true);
        assert!(state.current_rows());
    }
}
