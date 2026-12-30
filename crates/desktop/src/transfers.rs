//! Concurrent copy/move batches with stable job identities and path reservations.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

use filemanager_core::operations::{Conflict, CopyControl, DropZone, Pruned};

/// A copy or move waiting to run (or for the conflict dialog).
pub(crate) struct Transfer {
    pub(crate) cut: Option<Arc<crate::cut::CutBatch>>,
    pub(crate) zone: DropZone,
    pub(crate) target: PathBuf,
    pub(crate) copy: bool,
    /// Occupied names get "name (2).ext" instead of being refused.
    pub(crate) keep_both: bool,
    pub(crate) new_only: bool,
    /// Only the versions the user saw in a conflict dialog or folder comparison.
    /// Empty for ordinary transfers, including retries.
    pub(crate) reviewed: Vec<Conflict>,
    /// Items came from the Drop Zone and go back there if not done.
    pub(crate) restore_failed: bool,
    pub(crate) import: Option<Arc<filemanager_core::virtual_clipboard::StagedFiles>>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ConflictSummary {
    pub folders: usize,
    pub files: usize,
    pub incompatible: usize,
    pub overlaps: Option<usize>,
    pub newer_at_destination: usize,
}

impl ConflictSummary {
    pub fn action(self, recycle: bool) -> Option<&'static str> {
        match (self.incompatible, self.folders, self.files, recycle) {
            (1.., _, _, _) => None,
            (_, _, 0, _) => None,
            (_, 0, _, true) => Some("Заменить файлы"),
            (_, 0, _, false) => Some("Заменить файлы безвозвратно"),
            _ => Some("Объединить папки и заменить файлы"),
        }
    }

    pub fn skip_label(self, copy: bool) -> &'static str {
        if self.folders == 0 { "Пропустить" }
        else if self.files == 0 && self.incompatible == 0 { "Объединить папки" }
        else if copy { "Копировать только новые" }
        else { "Переместить только новые" }
    }

    pub fn hint(self, recycle: bool) -> String {
        let hint = self.destination_hint(recycle);
        if self.folders == 0 { return hint; }
        match self.overlaps {
            Some(0) => hint,
            Some(n) => format!("{hint} Совпадений между источниками: {n}. При объединении без замены приоритет у первого источника."),
            None => format!("{hint} Проверка совпадений между источниками не завершена."),
        }
    }

    fn destination_hint(self, recycle: bool) -> String {
        if self.incompatible > 0 {
            return format!("Файл и папка с одним именем — {}. Сохраните оба или пропустите совпадения.", self.incompatible);
        }
        if self.files == 0 {
            return "Папки объединятся. Замена файлов не требуется.".into();
        }
        let mut text = if self.newer_at_destination > 0 {
            if self.newer_at_destination == 1 {
                "В папке назначения есть более новый файл. ".into()
            } else {
                format!("Более новых файлов в папке назначения — {}. ", self.newer_at_destination)
            }
        } else { String::new() };
        if self.folders > 0 { text.push_str("Папки объединятся. "); }
        text.push_str(if recycle { "Заменённые файлы попадут в Корзину." }
                      else { "Без Корзины замена необратима." });
        text
    }
}

pub(crate) struct Review {
    pub(crate) recycle: bool,
    pub conflicts: Vec<Conflict>,
    lines: Arc<Vec<(bool, PathBuf, String)>>,
    pub(crate) summary: ConflictSummary,
}

impl Review {
    pub fn prepare(conflicts: Vec<Conflict>, cancelled: impl Fn() -> bool) -> Option<Self> {
        let mut summary = ConflictSummary { overlaps: Some(0), ..Default::default() };
        let mut lines = Vec::with_capacity(conflicts.len());
        for c in &conflicts {
            if cancelled() { return None; }
            match (c.source_size, c.existing_size) {
                (None, None) => summary.folders += 1,
                (Some(_), Some(_)) => {
                    summary.files += 1;
                    if c.incoming_newer() == Some(false) { summary.newer_at_destination += 1; }
                }
                _ => summary.incompatible += 1,
            }
            lines.push((c.source_size.is_none(), filemanager_core::path_utils::normalize_extended_path(&c.source), conflict_note(c)));
        }
        Some(Self { recycle: false, conflicts, lines: Arc::new(lines), summary })
    }
}

/// The dialog may be replaced by the next queued job during the same
/// event. A click from an older frame must never decide the new job.
pub(crate) struct ConflictPrompt {
    pub(crate) focus: Option<crate::ConflictChoice>,
    pub(crate) scroll: gpui::UniformListScrollHandle,
    pub(crate) cursor: Option<usize>,
    pub(crate) id: u64,
    pub(crate) transfer: Transfer,
    pub(crate) conflicts: Vec<Conflict>,
    pub(crate) lines: Arc<Vec<(bool, PathBuf, String)>>,
    pub(crate) recycle: bool,
    pub(crate) summary: ConflictSummary,
}

/// A failed job retains its own destination and conflict policy.
#[derive(Clone, Debug)]
pub(crate) struct Retry {
    pub(crate) items: Vec<PathBuf>,
    pub(crate) target: PathBuf,
    pub(crate) copy: bool,
    pub(crate) keep_both: bool,
    pub(crate) new_only: bool,
    pub(crate) folder: bool,
    pub(crate) replace: bool,
    pub(crate) import: Option<Arc<filemanager_core::virtual_clipboard::StagedFiles>>,
}

/// The running copy or move as its panel shows it.
#[derive(Clone)]
pub(crate) struct Live {
    /// «Копирование» or «Перемещение».
    pub(crate) action: &'static str,
    pub(crate) target: PathBuf,
    /// «Проверка копии…» and the like; empty while plainly copying.
    pub(crate) phase: String,
    pub(crate) processed: usize,
    pub(crate) total: usize,
    pub(crate) bytes: u64,
    pub(crate) total_bytes: u64,
    /// «2 мин», once there is something to estimate from.
    pub(crate) left: Option<String>,
    pub(crate) current: Option<PathBuf>,
}

/// One item a transfer could not finish, with the whole error text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Failure {
    /// One shared route per job, even when thousands of files failed.
    pub(crate) route: Arc<FailureRoute>,
    pub(crate) path: PathBuf,
    pub(crate) error: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FailureRoute {
    pub(crate) label: String,
    // Not handled by copy/move retry. Keep this destination with its errors.
    manual_target: Option<PathBuf>,
}

pub(crate) fn failure_route(action: &str, target: &std::path::Path) -> Arc<FailureRoute> {
    route(action,target,None)
}

pub(crate) fn extraction_route(target: &std::path::Path) -> Arc<FailureRoute> {
    route("Распаковка",target,Some(target.to_owned()))
}

pub(crate) fn packing_route(target: &std::path::Path) -> Arc<FailureRoute> {
    route("Упаковка",target,Some(target.to_owned()))
}

fn route(action: &str, target: &std::path::Path, manual_target: Option<PathBuf>) -> Arc<FailureRoute> {
    let path = filemanager_core::path_utils::normalize_extended_path(target);
    // A top-level comparison joins an empty relative parent. Drop only
    // that redundant separator, never a drive/share root's separator.
    let text = path.to_string_lossy();
    let label = if path.file_name().is_some() { text.trim_end_matches(std::path::is_separator) } else { &text };
    Arc::new(FailureRoute { label: format!("{action} → {label}"), manual_target })
}

/// Only retry the actual failed unit. The staging area retains whole roots,
/// but neither a cleanup failure nor an unrelated sibling authorizes a tree walk.
pub(crate) fn retry_groups(zone: &DropZone, failures: &mut [Failure], target: &std::path::Path,
    mut steps: std::collections::HashMap<PathBuf, filemanager_core::operations::FailedStep>,
) -> Vec<(PathBuf, bool, Vec<PathBuf>)> {
    use filemanager_core::operations::FailedStep;
    if failures.is_empty() { return Vec::new(); }
    let roots: std::collections::HashMap<_,_> = zone.items().iter()
        .map(|p| (filemanager_core::path_utils::normalize_extended_path(p), p)).collect();
    let mut groups = Vec::<(PathBuf, bool, Vec<PathBuf>)>::new();
    let mut indexes = std::collections::HashMap::new();
    for failure in failures {
        let (source, parent, folder) = match steps.remove(&failure.path) {
            Some(FailedStep::Item { source, parent, folder }) => (source, parent, folder),
            Some(FailedStep::DirectoryCleanup) => {
                Arc::make_mut(&mut failure.route).manual_target = Some(target.to_owned());
                continue;
            }
            None => {
                // A failure before any plan ran covers the selected unit itself.
                let Some(&root) = roots.get(&failure.path) else { continue };
                (root.clone(), target.to_owned(), zone.is_folder(root))
            }
        };
        if folder { failure.error.push_str(" · При повторе папка будет прочитана целиком"); }
        let index = *indexes.entry((parent.clone(), folder)).or_insert_with(|| {
            groups.push((parent, folder, Vec::new()));
            groups.len() - 1
        });
        groups[index].2.push(source);
    }
    groups
}

#[test]
fn failed_child_keeps_its_destination_and_cleanup_never_retries_a_tree() {
    use filemanager_core::operations::FailedStep;
    let parent = PathBuf::from("out").join("project").join("nested");
    let root = PathBuf::from("project");
    let child = root.join("nested").join("B");
    let mut failures = [child.clone(),root.clone()].map(|path| Failure {
        route: failure_route("Перенос", std::path::Path::new("out")), path, error: "ошибка".into() });
    let steps = std::collections::HashMap::from([
        (child.clone(), FailedStep::Item { source: child.clone(), parent: parent.clone(), folder: false }),
        (root, FailedStep::DirectoryCleanup),
    ]);
    assert_eq!(retry_groups(&DropZone::default(), &mut failures, std::path::Path::new("out"), steps),
        vec![(parent, false, vec![child])]);
    assert!(failures[1].route.manual_target.is_some());
}

/// Keep the panel and the complete, copyable report in the same order.
pub(crate) fn failure_rows(failures: &[Failure]) -> impl Iterator<Item=(Option<&str>, &Failure)> {
    failures.iter().enumerate().map(move |(index, failure)| {
        let heading = index == 0 || failures[index-1].route != failure.route;
        (heading.then_some(failure.route.label.as_str()), failure)
    })
}

/// How a copy or move ended; stays on screen while it lists errors.
pub(crate) struct Report {
    pub(crate) id: u64,
    pub(crate) title: String,
    pub(crate) targets: Vec<PathBuf>,
    pub(crate) failures: Vec<Failure>,
}

/// «Скопировано: 5, ошибок: 2, отменено: 3» — only the parts that happened.
pub(crate) fn report_title(done: &str, ok: usize, failed: usize, cancelled: usize) -> String {
    let mut title = if ok > 0 && (failed > 0 || cancelled > 0) {
        format!("Частично · {}: {ok}", done.to_lowercase())
    } else { format!("{done}: {ok}") };
    if failed > 0 { title.push_str(&format!(", ошибок: {failed}")); }
    if cancelled > 0 { title.push_str(&format!(", отменено: {cancelled}")); }
    title
}

/// An error a cancelled transfer gives for the items it stopped: the
/// queue's `Interrupted`, or Windows' "request aborted" (1235) from a copy
/// stopped half way.
pub(crate) fn is_cancellation(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::Interrupted || error.raw_os_error() == Some(1235)
}

/// Keep each date hint next to the size it describes. Matching metadata
/// alone must never imply that the files have identical contents.
pub(crate) fn conflict_note(conflict: &Conflict) -> String {
    use filemanager_core::format::format_size;
    let (incoming, existing) = match (conflict.source_size, conflict.existing_size) {
        (None, Some(_)) => return "Папка → файл · объединение невозможно".into(),
        (Some(_), None) => return "Файл → папка · замена невозможна".into(),
        (None, None) => return "Папки с одинаковым именем".into(),
        (Some(a), Some(b)) => (format_size(a), format_size(b)),
    };
    let (left, right) = match conflict.incoming_newer() {
        Some(true) => (" (новее)", ""),
        Some(false) => ("", " (новее)"),
        None if conflict.source_modified.is_some() && conflict.existing_modified.is_some() =>
            ("", "  ·  даты совпадают"),
        None => ("", ""),
    };
    format!("Источник {incoming}{left}  ·  В папке {existing}{right}")
}

/// Status text for items a transfer left out, empty when none were.
pub(crate) fn pruned_note(pruned: &Pruned) -> String {
    let mut parts = Vec::new();
    if !pruned.nested.is_empty() { parts.push(format!("вложенных в выбранные папки: {}", pruned.nested.len())); }
    if !pruned.in_place.is_empty() { parts.push(format!("уже в этой папке: {}", pruned.in_place.len())); }
    if parts.is_empty() { String::new() } else { format!("Пропущено — {}", parts.join(", ")) }
}

/// The errors as plain text, to paste into a message.
pub(crate) fn failures_text(title: &str, failures: &[Failure]) -> String {
    let mut text = String::from(title);
    for (heading, failure) in failure_rows(failures) {
        if let Some(route) = heading { text.push_str("\n\n"); text.push_str(route); }
        text.push_str(&format!("\n{}: {}", failure.path.display(), failure.error));
    }
    text
}

pub(crate) struct Running {
    pub id:u64,
    pub live:Live,
    pub control:Arc<CopyControl>,
    pub fraction:f64,
    accesses:Vec<filemanager_core::transfer_access::Access>,
    skipped:Option<String>,
    import:Option<Arc<filemanager_core::virtual_clipboard::StagedFiles>>,
}
impl Transfer {
    pub(crate) fn accesses(&self)->Vec<filemanager_core::transfer_access::Access> {
        filemanager_core::transfer_access::transfer(self.zone.items(),&self.target,self.copy,self.keep_both)
    }
}
/// Only the current request can consume the result. Dropping the slot also
/// invalidates its worker, even if another request starts immediately.
pub(crate) struct Preparation<T>(Option<(Arc<()>, T)>, u64, String);

pub(crate) struct Notice {
    pub order: u64,
    pub ticket: std::sync::Weak<()>,
    pub label: String,
}

impl<T> Default for Preparation<T> {
    fn default() -> Self { Self(None, 0, String::new()) }
}

impl<T> Preparation<T> {
    #[cfg(test)]
    pub(crate) fn start(&mut self, value: T) -> std::sync::Weak<()> {
        self.named(value, "Подготовка")
    }
    pub(crate) fn notice(&self) -> Option<Notice> {
        Some(Notice { order: self.1, ticket: self.ticket()?, label: self.2.clone() })
    }
    pub(crate) fn named(&mut self, value: T, label: &str) -> std::sync::Weak<()> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.1 = NEXT.fetch_add(1, Ordering::Relaxed);
        self.2 = label.to_owned();
        let owner = Arc::new(());
        let ticket = Arc::downgrade(&owner);
        self.0 = Some((owner, value));
        ticket
    }

    pub(crate) fn is_some(&self) -> bool { self.0.is_some() }
    pub(crate) fn ticket(&self) -> Option<std::sync::Weak<()>> {
        self.0.as_ref().map(|(owner,_)| Arc::downgrade(owner))
    }
    pub(crate) fn cancel(&mut self) -> Option<T> { self.0.take().map(|(_, value)| value) }
    pub(crate) fn finish(&mut self, ticket: &std::sync::Weak<()>) -> Option<T> {
        let (owner, _) = self.0.as_ref()?;
        if !ticket.ptr_eq(&Arc::downgrade(owner)) { return None; }
        self.cancel()
    }
}

#[derive(Default)]
pub(crate) struct Transfers {
    pub(crate) rotating: std::collections::HashMap<u8,u32>,
    pub(crate) checking: Preparation<Transfer>,
    pub(crate) running:Vec<Running>,
    pub(crate) parallel:Option<Arc<filemanager_core::operation_journal::OperationJournal>>,
    sequence:u64,
    /// Compatibility summary of the first live job (or exclusive bulk rename).
    pub(crate) live: Option<Live>,
    /// The result of the last one, until dismissed.
    pub(crate) report: Option<Report>,
    /// The panel was folded away by the user; an error unfolds it.
    pub(crate) panel_hidden: bool,
    reports: u64,
    /// A copy or move is running (its progress is shown).
    pub(crate) copying: bool,
    /// Share of the running copy or move done, 0..=1, for the progress bar.
    pub(crate) fraction: Option<f64>,
    /// A non-transfer operation is running; new transfers wait until it completes.
    pub(crate) busy: bool,
    pub(crate) control: Option<Arc<CopyControl>>,
    /// Items a transfer could not finish (e.g. the network dropped): their
    /// target and whether it was a copy, for «Повторить сбойные».
    pub(crate) retries: Vec<Retry>,
    /// What the starting transfer left out («Пропущено — …»): said again
    /// when it ends, since its progress replaces the status meanwhile.
    pub(crate) skipped_note: Option<String>,
    /// Transfer paused on name conflicts, with the conflicting items.
    pub(crate) pending: Option<ConflictPrompt>,
    /// Transfers blocked on overlapping paths or an exclusive operation.
    pub(crate) queue: VecDeque<Transfer>,
}

#[derive(Debug,Eq,PartialEq,Hash)]
enum Resource { Disk(u32), Share(String) }

fn resources(paths:&[filemanager_core::transfer_access::Access], rotating:&std::collections::HashMap<u8,u32>)
    -> std::collections::HashSet<Resource> {
    let mut out = std::collections::HashSet::new();
    for access in paths {
        let Some(path) = access.path.to_str() else { continue };
        if let Some(unc) = path.strip_prefix(r"\\") {
            let mut parts = unc.split(['\\','/']);
            if let (Some(server),Some(share)) = (parts.next(),parts.next()) {
                out.insert(Resource::Share(format!("{server}/{share}").to_ascii_lowercase()));
            }
        } else if path.as_bytes().get(1) == Some(&b':')
            && let Some(&id) = rotating.get(&path.as_bytes()[0].to_ascii_lowercase()) {
            out.insert(Resource::Disk(id));
        }
    }
    out
}

fn capacity(wanted:&std::collections::HashSet<Resource>, active:&[std::collections::HashSet<Resource>]) -> bool {
    wanted.iter().all(|r| active.iter().filter(|set|set.contains(r)).count() <
        match r { Resource::Disk(_) => 1, Resource::Share(_) => 2 })
}

impl Transfers {
    #[cfg(test)]
    pub(crate) fn ask_conflicts(&mut self, transfer: Transfer, conflicts: Vec<Conflict>) {
        let mut review = Review::prepare(conflicts, || false).unwrap();
        review.recycle = filemanager_core::path_utils::has_recycle_bin(&transfer.target);
        self.show_review(transfer, review);
    }

    pub(crate) fn show_review(&mut self, transfer: Transfer, review: Review) {
        self.sequence = self.sequence.wrapping_add(1);
        let Review { conflicts, lines, summary, recycle } = review;
        self.pending = Some(ConflictPrompt { focus: None, scroll: Default::default(), cursor: None, id: self.sequence, transfer, conflicts, lines, recycle, summary });
    }

    /// Activity that blocks commands requiring exclusive ownership.
    pub(crate) fn occupied(&self) -> bool {
        self.copying || self.busy || self.pending.is_some() || self.checking.is_some()
    }

    pub(crate) fn edit_busy(&self) -> bool {
        self.busy || (self.copying && self.running.is_empty())
    }

    /// Deletion writes the entire selected tree. Protect running (including
    /// paused), queued and conflict-dialog transfers before confirmation.
    pub(crate) fn deletion_conflicts(&self, paths: &[PathBuf]) -> bool {
        use filemanager_core::transfer_access::{Access, conflicts};
        let accesses: Vec<_> = paths.iter().map(|path| Access::new(path, true)).collect();
        (self.copying && self.running.is_empty())
            || self.checking.0.as_ref().is_some_and(|(_, job)| conflicts(&accesses, &job.accesses()))
            || self.running.iter().any(|job| conflicts(&accesses, &job.accesses))
            || self.queue.iter().any(|job| conflicts(&accesses, &job.accesses()))
            || self.pending.as_ref().is_some_and(|prompt| conflicts(&accesses, &prompt.transfer.accesses()))
    }

    fn ready(&self) -> bool {
        !self.busy && !self.checking.is_some() && (!self.copying || !self.running.is_empty()) && self.pending.is_none()
    }

    fn can_run(&self, paths: &[filemanager_core::transfer_access::Access]) -> bool {
        if self.running.iter().any(|job|filemanager_core::transfer_access::conflicts(&job.accesses,paths)) {
            return false;
        }
        let wanted = resources(paths,&self.rotating);
        if wanted.is_empty() { return true; }
        let active: Vec<_> = self.running.iter()
            .map(|job|resources(&job.accesses,&self.rotating)).collect();
        capacity(&wanted,&active)
    }

    pub(crate) fn must_wait(&self,transfer:&Transfer)->bool {
        if !self.ready() { return true; }
        if self.running.is_empty() && self.queue.is_empty() { return false; }
        let paths = transfer.accesses();
        !self.can_run(&paths) || self.queue.iter().any(|old|
            filemanager_core::transfer_access::conflicts(&old.accesses(),&paths))
    }

    /// Cache normalization for one scheduling pass only. A mapped drive
    /// may point elsewhere on the next pass.
    pub(crate) fn next(&mut self) -> Option<Transfer> {
        if !self.ready() { return None; }
        let mut earlier: Vec<Vec<filemanager_core::transfer_access::Access>> = Vec::new();
        for (index,transfer) in self.queue.iter().enumerate() {
            let paths = transfer.accesses();
            if self.can_run(&paths) && !earlier.iter().any(|old|
                filemanager_core::transfer_access::conflicts(old,&paths)) {
                return self.queue.remove(index);
            }
            earlier.push(paths);
        }
        None
    }

    pub(crate) fn start_job(&mut self,action:&'static str,zone:&DropZone,target:PathBuf,copy:bool,numbered:bool,skipped:Option<String>,import:Option<Arc<filemanager_core::virtual_clipboard::StagedFiles>>)->u64 {
        self.sequence=self.sequence.wrapping_add(1);
        let id=self.sequence;
        if self.report.as_ref().is_some_and(|report| report.failures.is_empty()) { self.report = None; }
        self.panel_hidden = false;
        let live = Live { action, target: target.clone(), phase: String::new(), processed: 0, total: 0, bytes: 0, total_bytes: 0,
            left: None, current: None };
        self.live = Some(live.clone());
        self.running.push(Running{id,live,control:Arc::new(CopyControl::default()),fraction:0.,
            accesses:filemanager_core::transfer_access::transfer(zone.items(),&target,copy,numbered),skipped,import});
        self.refresh_running();
        id
    }

    pub(crate) fn job_control(&self, id: u64) -> Option<Arc<CopyControl>> {
        self.running.iter().find(|job| job.id == id).map(|job| job.control.clone())
    }

    pub(crate) fn refresh_running(&mut self) {
        self.copying=!self.running.is_empty();
        self.live=self.running.first().map(|job|job.live.clone());
        self.control=self.running.first().map(|job|job.control.clone());
        self.fraction = if self.running.is_empty() || self.running.iter().any(|job| job.live.total_bytes == 0) {
            None
        } else {
            let bytes: u128 = self.running.iter().map(|job| u128::from(job.live.bytes.min(job.live.total_bytes))).sum();
            let total: u128 = self.running.iter().map(|job| u128::from(job.live.total_bytes)).sum();
            Some(bytes as f64 / total as f64)
        };
    }

    pub(crate) fn import_for(&self,id:u64)->Option<Arc<filemanager_core::virtual_clipboard::StagedFiles>> {
        self.running.iter().find(|job|job.id==id).and_then(|job|job.import.clone())
    }

    pub(crate) fn complete_job(&mut self,id:u64)->Option<String> {
        let index=self.running.iter().position(|job|job.id==id)?;
        let skipped=self.running.remove(index).skipped;
        if self.running.is_empty() {self.parallel=None;}
        self.refresh_running();
        skipped
    }

    pub(crate) fn all_paused(&self)->bool {
        if self.running.is_empty() {self.control.as_ref().is_some_and(|c|c.is_paused())}
        else{self.running.iter().all(|job|job.control.is_paused())}
    }

    /// Empties the queue («Отмена»), handing back what was in it.
    pub(crate) fn drain(&mut self) -> Vec<Transfer> {
        self.queue.drain(..).collect()
    }

    /// A transfer starts: its panel appears, and a result without errors
    /// makes way (a list of errors stays until it is read).
    pub(crate) fn begin(&mut self, action: &'static str, target: PathBuf) {
        if self.report.as_ref().is_some_and(|report| report.failures.is_empty()) { self.report = None; }
        self.panel_hidden = false;
        self.live = Some(Live { action, target, phase: String::new(), processed: 0, total: 0, bytes: 0, total_bytes: 0,
            left: None, current: None });
    }

    /// A transfer ended. Returns the report's id when it may fade by
    /// itself: nothing failed, so there is nothing to read.
    pub(crate) fn finish(&mut self, title: String, target: PathBuf, failures: Vec<Failure>) -> Option<u64> {
        if self.running.is_empty(){self.live=None;}else{self.refresh_running();}
        self.reports = self.reports.wrapping_add(1);
        // Errors nobody closed yet are not replaced by the next result
        // (a queued transfer may end seconds later): they pile up.
        let report = match self.report.take().filter(|unread| !unread.failures.is_empty()) {
            Some(mut unread) => {
                if !failures.is_empty() {
                    if !unread.targets.contains(&target) { unread.targets.push(target.clone()); }
                    unread.failures.extend(failures);
                    unread.title = format!("Ошибок в операциях: {}", unread.failures.len());
                }
                Report { id: self.reports, ..unread }
            }
            None => Report { id: self.reports, title, targets: vec![target], failures },
        };
        let quiet = report.failures.is_empty();
        // Errors are shown even if the panel was folded away.
        if !quiet { self.panel_hidden = false; }
        self.report = Some(report);
        quiet.then_some(self.reports)
    }

    /// A retry is not an acknowledgement of unrelated extraction errors.
    /// Change the report id even if no job has finished yet: stale clicks and
    /// the cached panel snapshot must not refer to the filtered report.
    pub(crate) fn take_retries(&mut self, id: u64) -> Vec<Retry> {
        if self.retries.is_empty() || self.report.as_ref().is_none_or(|report| report.id != id) {
            return Vec::new();
        }
        let mut report = self.report.take().unwrap();
        report.targets.clear();
        report.failures.retain(|failure| {
            let Some(target) = &failure.route.manual_target else { return false };
            if !report.targets.contains(target) { report.targets.push(target.clone()); }
            true
        });
        if !report.failures.is_empty() {
            self.reports = self.reports.wrapping_add(1);
            report.id = self.reports;
            report.title = format!("Ошибок в операциях: {}",report.failures.len());
            self.report = Some(report);
        }
        std::mem::take(&mut self.retries)
    }

    /// Removes report `id` if it is still the one shown.
    pub(crate) fn dismiss(&mut self, id: u64) {
        if self.report.as_ref().is_some_and(|report| report.id == id) { self.report = None; self.retries.clear(); }
    }

    pub(crate) fn retry_count(&self) -> usize {
        self.retries.iter().map(|retry| retry.items.len()).sum()
    }

    pub(crate) fn retry_label(&self, count: usize) -> String {
        if self.retries.iter().any(|retry|retry.folder) { format!("Повторить с папками ({count})") }
        else { format!("Повторить сбойные ({count})") }
    }

    pub(crate) fn retry_hint(&self) -> String {
        let mut text = self.retry_label(self.retry_count());
        if self.retries.iter().any(|retry|retry.folder) {
            text.push_str(". Сбойные папки будут прочитаны целиком, включая новые файлы.");
        }
        if self.retries.iter().any(|retry|retry.replace) {
            text.push_str(". При совпадении имён замену нужно подтвердить заново.");
        }
        text
    }

    pub(crate) fn panel_visible(&self) -> bool {
        !self.panel_hidden && (self.live.is_some() || self.report.is_some())
    }

    /// " · в очереди: 2" for the status line, or nothing.
    pub(crate) fn queue_note(&self) -> String {
        if self.queue.is_empty() { String::new() } else { format!(" · в очереди: {}", self.queue.len()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transfer(target: &str) -> Transfer {
        Transfer { cut: None, zone: DropZone::default(), target: target.into(), copy: true, keep_both: false, new_only: false, reviewed: Vec::new(), restore_failed: false, import:None }
    }

    #[test]
    fn failed_jobs_keep_their_targets_and_policy_across_later_results() {
        let mut state = Transfers::default();
        let failure = Failure { route:failure_route("Копирование",std::path::Path::new("first")), path: "a/file".into(), error: "нет доступа".into() };
        state.retries.push(Retry { items: vec!["a/file".into()], target: "first".into(), copy: true, keep_both: true, new_only: false, folder: false, replace: false, import:None });
        state.finish("Ошибка".into(), "first".into(), vec![failure.clone()]);
        state.begin("Перемещение", "second".into());
        state.finish("Успешно".into(), "second".into(), Vec::new());
        assert_eq!(state.retry_count(), 1);
        assert_eq!(state.report.as_ref().unwrap().targets, [PathBuf::from("first")]);
        state.retries.push(Retry { items: vec!["b/file".into()], target: "second".into(), copy: false, keep_both: false, new_only: false, folder: false, replace: true, import:None });
        state.finish("Ошибка".into(), "second".into(), vec![Failure { route:failure_route("Перемещение",std::path::Path::new("second")), path:"b/file".into(), ..failure }]);
        assert_eq!(state.retry_count(), 2);
        assert_eq!(state.report.as_ref().unwrap().targets.len(), 2);
        assert!(state.retry_hint().contains("подтвердить заново"));
        let retry = std::mem::take(&mut state.retries);
        let id = state.report.as_ref().unwrap().id;
        state.dismiss(id);
        assert_eq!(retry[0].target, PathBuf::from("first"));
        assert!(retry[0].copy && retry[0].keep_both);
        assert_eq!(retry[1].target, PathBuf::from("second"));
        assert!(!retry[1].copy && retry[1].replace);
        assert_eq!(state.retry_count(), 0);
    }

    #[test]
    fn queued_transfers_start_in_order_and_only_when_idle() {
        let mut transfers = Transfers::default();
        assert!(!transfers.occupied());
        assert!(transfers.next().is_none());
        transfers.queue.push_back(transfer("a"));
        transfers.queue.push_back(transfer("b"));
        assert_eq!(transfers.queue_note(), " · в очереди: 2");
        transfers.copying = true;
        assert!(transfers.next().is_none(), "a copy is running");
        transfers.copying = false;
        transfers.busy = true;
        assert!(transfers.next().is_none(), "a rename or delete is running");
        transfers.busy = false;
        assert_eq!(transfers.next().unwrap().target, PathBuf::from("a"));
        assert_eq!(transfers.next().unwrap().target, PathBuf::from("b"));
        assert!(transfers.next().is_none());
        assert_eq!(transfers.queue_note(), "");
    }

    fn conflict(source: Option<u64>, existing: Option<u64>) -> Conflict {
        Conflict { source: PathBuf::from("a/x"), source_size: source, existing_size: existing,
            source_modified: None, existing_modified: None, source_origin: None, existing_origin: None, source_identity: None, existing_identity: None }
    }

    #[test]
    fn conflict_note_names_the_newer_side_and_sizes() {
        let now = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1000);
        let mut c = conflict(Some(10), Some(3));
        c.source_modified = Some(now);
        c.existing_modified = Some(now - std::time::Duration::from_secs(60));
        assert_eq!(conflict_note(&c), "Источник 10 Б (новее)  ·  В папке 3 Б");
        c.existing_modified = Some(now + std::time::Duration::from_millis(50));
        c.existing_size = Some(10);
        assert_eq!(conflict_note(&c), "Источник 10 Б  ·  В папке 10 Б (новее)");
        assert_eq!(conflict_note(&conflict(None, None)), "Папки с одинаковым именем");
        let review = Review::prepare(vec![c, conflict(None,None)], || false).unwrap();
        assert_eq!(review.summary.newer_at_destination, 1);
        assert!(review.summary.hint(false).contains("необратима"));
        assert!(review.summary.action(true).unwrap().contains("заменить"));
    }

    #[test]
    fn conflict_actions_follow_types_and_cancel_preparation() {
        let only_folders = Review::prepare(vec![conflict(None,None)], || false).unwrap();
        for copy in [true, false] {
            assert_eq!(only_folders.summary.action(copy), None);
            assert_eq!(only_folders.summary.skip_label(copy), "Объединить папки");
        }
        let both = Review::prepare(vec![conflict(None,None), conflict(Some(1),Some(2))], || false).unwrap();
        assert_eq!(both.summary.skip_label(true), "Копировать только новые");
        assert_eq!(both.summary.skip_label(false), "Переместить только новые");
        for row in [conflict(Some(0), None), conflict(None, Some(1))] {
            let mixed = Review::prepare(vec![row, conflict(Some(1),Some(2))], || false).unwrap();
            assert_eq!(mixed.summary.action(true), None);
            assert_eq!(mixed.summary.action(false), None);
        }
        assert!(Review::prepare(vec![conflict(None,None)], || true).is_none());
    }

    #[test]
    fn pruned_note_counts_both_kinds() {
        let mut pruned = Pruned::default();
        assert_eq!(pruned_note(&pruned), "");
        pruned.nested.push("a".into());
        pruned.in_place.push("b".into());
        pruned.in_place.push("c".into());
        assert_eq!(pruned_note(&pruned), "Пропущено — вложенных в выбранные папки: 1, уже в этой папке: 2");
    }

    #[test]
    fn an_open_conflict_dialog_holds_the_queue() {
        let mut transfers = Transfers::default();
        transfers.queue.push_back(transfer("b"));
        transfers.ask_conflicts(transfer("a"), vec![conflict(None, None)]);
        assert!(transfers.occupied());
        assert!(transfers.next().is_none());
        transfers.pending = None;
        assert!(transfers.next().is_some());
    }

    #[test]
    fn a_clean_result_fades_and_errors_stay() {
        let mut transfers = Transfers::default();
        transfers.begin("Копирование", "t".into());
        assert!(transfers.panel_visible());
        transfers.panel_hidden = true;
        assert!(!transfers.panel_visible());

        let id = transfers.finish(report_title("Скопировано", 3, 0, 0), "t".into(), Vec::new()).unwrap();
        assert!(transfers.live.is_none());
        transfers.dismiss(id + 1);
        assert!(transfers.report.is_some(), "another report's timer does not close this one");
        transfers.dismiss(id);
        assert!(transfers.report.is_none());

        let failure = Failure { route:failure_route("Копирование",std::path::Path::new("t")), path: "a/x.dwg".into(), error: "Отказано в доступе".into() };
        assert_eq!(transfers.finish(report_title("Скопировано", 3, 1, 0), "t".into(), vec![failure.clone()]), None);
        assert!(transfers.panel_visible(), "errors unfold a hidden panel");
        // The next transfer starts: the unread errors stay beside it.
        transfers.begin("Перемещение", "u".into());
        assert_eq!(transfers.report.as_ref().unwrap().failures, vec![failure.clone()]);
        // Its clean result does not wipe them, and more errors join them.
        assert_eq!(transfers.finish(report_title("Перемещено", 1, 0, 0), "u".into(), Vec::new()), None);
        assert_eq!(transfers.report.as_ref().unwrap().title, "Частично · скопировано: 3, ошибок: 1");
        let second = Failure { route:failure_route("Перемещение",std::path::Path::new("u")), path: "b/y.dwg".into(), error: "Диск переполнен".into() };
        transfers.finish(report_title("Перемещено", 0, 1, 0), "u".into(), vec![second]);
        let report = transfers.report.as_ref().unwrap();
        assert_eq!((report.title.as_str(), report.failures.len()), ("Ошибок в операциях: 2", 2));
        let id = report.id;
        transfers.dismiss(id);
        // A clean result is replaced by the next start.
        transfers.finish(report_title("Перемещено", 1, 0, 0), "u".into(), Vec::new());
        transfers.begin("Копирование", "v".into());
        assert!(transfers.report.is_none());
    }

    #[test]
    fn stopped_items_are_told_apart_from_failures() {
        use std::io::{Error, ErrorKind};
        assert!(is_cancellation(&Error::new(ErrorKind::Interrupted, "Copy cancelled")));
        assert!(is_cancellation(&Error::from_raw_os_error(1235)));
        assert!(!is_cancellation(&Error::new(ErrorKind::PermissionDenied, "Отказано в доступе")));
        assert!(!is_cancellation(&Error::from_raw_os_error(112)), "a full disk is an error, cancelled or not");
    }

    #[test]
    fn merged_errors_keep_each_operation_with_its_own_destination() {
        let mut state = Transfers::default();
        let first = PathBuf::from("project-a/Документы");
        let second = PathBuf::from("project-b/Документы");
        let results = |message:&str| vec![
            (PathBuf::from("work/план.dwg"), Err(std::io::Error::other(message.to_string()))),
            (PathBuf::from("work/схема.pdf"), Err(std::io::Error::other(message.to_string()))),
        ];
        let (copy,_) = crate::transfer_exec::transfer_failures(&results("диск заполнен"),false,"Копирование",&first);
        assert!(Arc::ptr_eq(&copy[0].route,&copy[1].route));
        state.finish("Скопировано: 0".into(),first,copy);
        state.finish("Скопировано: 1".into(),"other".into(),Vec::new());
        let (moved,_) = crate::transfer_exec::transfer_failures(&results("нет доступа"),false,"Перемещение",&second);
        state.finish("Перемещено: 0".into(),second,moved);
        let report = state.report.as_ref().unwrap();
        let text = failures_text(&report.title,&report.failures);
        assert_eq!(text,concat!(
            "Ошибок в операциях: 4",
            "\n\nКопирование → project-a/Документы",
            "\nwork/план.dwg: диск заполнен\nwork/схема.pdf: диск заполнен",
            "\n\nПеремещение → project-b/Документы",
            "\nwork/план.dwg: нет доступа\nwork/схема.pdf: нет доступа",
        ));
    }

    #[test]
    fn retry_keeps_manual_failures_and_only_their_distinct_targets() {
        let mut state = Transfers::default();
        let target = PathBuf::from("dest");
        for name in ["A","B","A"] {
            let folder = PathBuf::from(name);
            let failure = Failure { route:extraction_route(&folder), path:"plan.zip".into(), error:"invalid".into() };
            state.finish("Ошибка распаковки".into(),folder,vec![failure]);
        }
        let stale = state.report.as_ref().unwrap().id;
        state.retries.push(Retry { items: vec!["plan.zip".into()], target: target.clone(), copy:true, keep_both: false, new_only: false, folder: false, replace:false, import:None });
        let copy = Failure { route:failure_route("Копирование",&target), path:"plan.zip".into(), error:"offline".into() };
        state.finish("Ошибка копирования".into(),target,vec![copy]);
        assert!(state.take_retries(stale).is_empty());
        let mixed = state.report.as_ref().unwrap().id;
        assert_eq!(state.take_retries(mixed).len(),1);
        state.dismiss(mixed);
        let remaining = state.report.as_ref().unwrap();
        assert_eq!(remaining.targets,[PathBuf::from("A"),PathBuf::from("B")]);
        assert_eq!(remaining.failures.len(),3);
        let text = failures_text(&remaining.title,&remaining.failures);
        assert!(text.starts_with("Ошибок в операциях: 3"));
        assert_eq!(text.matches("plan.zip: invalid").count(),3);
        assert!(!text.contains("offline"));
    }

    #[test]
    fn copied_errors_include_rows_beyond_the_panel_limit_and_preserve_roots() {
        let root = PathBuf::from(std::path::MAIN_SEPARATOR_STR);
        let route = extraction_route(&root);
        assert_eq!(route.label,format!("Распаковка → {}",root.display()));
        let issues: Vec<_> = (0..201).map(|i| Failure {
            path: format!("{i}.zip").into(), error:"сбой".into(), route:route.clone(),
        }).collect();
        let text = failures_text("Ошибок: 201",&issues);
        assert_eq!(text.matches("Распаковка →").count(),1);
        assert!(text.ends_with("200.zip: сбой"));
    }

    #[test]
    fn titles_and_error_text_name_only_what_happened() {
        assert_eq!(report_title("Скопировано", 5, 0, 0), "Скопировано: 5");
        assert_eq!(report_title("Перемещено", 5, 2, 3), "Частично · перемещено: 5, ошибок: 2, отменено: 3");
        let failures = [Failure { route:failure_route("Копирование",std::path::Path::new("t")), path: "a/x.dwg".into(), error: "Отказано в доступе".into() }];
        assert_eq!(failures_text("Скопировано: 0, ошибок: 1", &failures), "Скопировано: 0, ошибок: 1\n\nКопирование → t\na/x.dwg: Отказано в доступе");
    }

    #[test]
    fn cancelling_hands_back_everything_queued() {
        let mut transfers = Transfers::default();
        transfers.queue.push_back(transfer("a"));
        transfers.queue.push_back(transfer("b"));
        assert_eq!(transfers.drain().len(), 2);
        assert!(transfers.queue.is_empty());
    }
}

#[cfg(test)]
mod parallel_tests {
    use super::*;
    #[test]
    fn cancellation_matches_the_visible_request_even_across_kinds() {
        let mut stage = Preparation::default();
        let mut scan = Preparation::default();
        let first = stage.named((), "stage");
        let second = scan.named(42, "scan");
        let visible = [stage.notice(), scan.notice()].into_iter().flatten().max_by_key(|n|n.order).unwrap();
        assert_eq!(visible.label, "scan");
        assert!(stage.finish(&visible.ticket).is_none());
        assert_eq!(scan.finish(&visible.ticket), Some(42));
        assert!(scan.finish(&second).is_none());
        assert!(stage.finish(&first).is_some());
    }

    #[test]
    fn late_result_cannot_start_a_cancelled_or_newer_transfer() {
        let mut state = Transfers::default();
        let temp = Temp::new();
        let old = state.checking.start(temp.transfer("old","one",false));
        assert!(state.occupied());
        assert!(state.deletion_conflicts(&[temp.0.join("old")]));
        assert!(state.checking.cancel().is_some());
        assert!(!state.occupied());
        let new = state.checking.start(temp.transfer("new","two",true));
        assert!(state.checking.finish(&old).is_none());
        assert_eq!(state.checking.finish(&new).unwrap().target, temp.0.join("two"));
        assert!(state.checking.finish(&new).is_none());
    }

    struct Temp(PathBuf);
    impl Temp {
        fn new()->Self {
            // Concurrent Windows tests may observe the same clock tick.
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path=std::env::temp_dir().join(format!("papka-parallel-{}-{id}-{}",std::process::id(),
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
            std::fs::create_dir(&path).unwrap();
            Self(std::fs::canonicalize(path).unwrap())
        }
        fn transfer(&self,name:&str,target:&str,copy:bool)->Transfer {
            let source=self.0.join(name);std::fs::write(&source,b"data").unwrap();
            let mut zone=DropZone::default();zone.add(&source).unwrap();
            Transfer{cut: None, zone,target:self.0.join(target),copy,keep_both: false, new_only: false,reviewed:Vec::new(),restore_failed:false,import:None}
        }
    }
    impl Drop for Temp {fn drop(&mut self){let _=std::fs::remove_dir_all(&self.0);}}
    #[test]
    fn same_spindle_and_share_have_separate_limits() {
        let disks = std::collections::HashMap::from([(b'd',1),(b'e',1),(b'f',2)]);
        let paths = |name:&str| resources(&[filemanager_core::transfer_access::Access {
            path:name.into(),write:false
        }],&disks);
        let busy = [paths(r"D:\a"),paths(r"\\NAS\plans\a"),paths(r"\\nas\plans\b")];
        assert!(!capacity(&paths(r"E:\b"),&busy));
        assert!(capacity(&paths(r"F:\b"),&busy));
        assert!(capacity(&paths(r"C:\unknown"),&busy));
        assert!(!capacity(&paths(r"\\nas\plans\c"),&busy));
        assert!(capacity(&paths(r"\\nas\other\c"),&busy));
        assert!(capacity(&paths(r"\\nas\plans\c"),&busy[..2]));
    }

    #[test]
    fn independent_jobs_start_by_default_and_completion_preserves_other_control() {
        let temp=Temp::new();let mut state=Transfers::default();
        let a=temp.transfer("a","one",true);let b=temp.transfer("b","two",false);
        let first=state.start_job("Копирование",&a.zone,a.target.clone(),true,false,None,None);
        assert!(!state.must_wait(&b));
        let second=state.start_job("Перемещение",&b.zone,b.target.clone(),false,false,None,None);
        let second_control=state.running[1].control.clone();
        state.running[0].control.set_paused(true);
        assert!(!second_control.is_paused());assert!(!state.all_paused());
        state.running[0].live.bytes=40;state.running[0].live.total_bytes=100;
        state.running[1].live.bytes=720;state.running[1].live.total_bytes=900;
        state.refresh_running();
        assert!((state.fraction.unwrap()-0.76).abs()<0.0001);
        state.running[1].live.total_bytes=0;
        state.refresh_running();
        assert!(state.fraction.is_none());
        state.running[0].control.cancel();
        state.complete_job(first);
        assert_eq!(state.running.len(),1);assert_eq!(state.running[0].id,second);
        assert!(state.copying);assert!(!second_control.is_cancelled());
        assert!(Arc::ptr_eq(state.control.as_ref().unwrap(),&second_control));
        state.complete_job(second);assert!(!state.copying);assert!(state.control.is_none());
    }
    #[test]
    fn independent_deletion_is_allowed_while_paused_transfers_keep_their_paths() {
        let temp=Temp::new();let mut state=Transfers::default();
        let a=temp.transfer("a","one",true);
        let id=state.start_job("Копирование",&a.zone,a.target.clone(),true,false,None,None);
        state.running[0].control.set_paused(true);
        assert!(!state.edit_busy());
        assert!(!state.deletion_conflicts(&[temp.0.join("one/new-folder")]));
        assert!(!state.deletion_conflicts(&[temp.0.join("unrelated")]));
        for path in [temp.0.join("a"),temp.0.join("one/a"),temp.0.join("one"),temp.0.clone()] {
            assert!(state.deletion_conflicts(&[path]));
        }
        let queued=temp.transfer("queued","two",false);
        state.queue.push_back(queued);
        assert!(state.deletion_conflicts(&[temp.0.join("queued")]));
        assert!(state.deletion_conflicts(&[temp.0.join("two")]));
        let pending=temp.transfer("pending","three",true);
        state.ask_conflicts(pending,Vec::new());
        assert!(state.deletion_conflicts(&[temp.0.join("pending")]));
        assert!(state.deletion_conflicts(&[temp.0.join("three/pending")]));
        assert!(!state.edit_busy());
        assert!(!state.deletion_conflicts(&[temp.0.join("one/new-folder")]));
        assert!(!state.deletion_conflicts(&[temp.0.join("unrelated")]));
        assert!(state.running[0].control.is_paused());
        assert!(!state.running[0].control.is_cancelled());
        state.complete_job(id);
        assert!(!state.deletion_conflicts(&[temp.0.join("a")]));
    }

    #[test]
    fn paused_paths_stay_reserved_and_unrelated_jobs_bypass_waiting_head() {
        let temp=Temp::new();let mut state=Transfers::default();
        let a=temp.transfer("a","one",false);let blocked=temp.transfer("a","three",true);
        let independent=temp.transfer("b","two",true);
        let id=state.start_job("Перемещение",&a.zone,a.target.clone(),false,false,None,None);
        state.running[0].control.set_paused(true);
        assert!(state.must_wait(&blocked));
        state.queue.push_back(blocked);state.queue.push_back(independent);
        assert_eq!(state.next().unwrap().target,temp.0.join("two"));
        assert!(state.next().is_none());
        state.complete_job(id);assert_eq!(state.next().unwrap().target,temp.0.join("three"));
    }
}

/// Review rows only. No navigation key authorizes a replacement.
fn review_row(current: Option<usize>, count: usize, key: &str) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let index = current.unwrap_or(0).min(last);
    Some(match key {
        "home" => 0,
        "end" => last,
        "up" => index.saturating_sub(1),
        "down" if current.is_none() => 0,
        "down" => (index + 1).min(last),
        "pageup" => index.saturating_sub(5),
        "pagedown" => index.saturating_add(5).min(last),
        _ => return None,
    })
}

/// No default action. The first Tab explicitly focuses the safe choice.
fn conflict_focus(current: Option<crate::ConflictChoice>, reverse: bool, replace: bool) -> crate::ConflictChoice {
    use crate::ConflictChoice::*;
    let choices = [KeepBoth, Cancel, Skip, Replace];
    let n = if replace { 4 } else { 3 };
    let Some(index) = choices[..n].iter().position(|item| Some(*item) == current) else { return KeepBoth };
    choices[(index + if reverse { n - 1 } else { 1 }) % n]
}

#[test]
fn safe_conflict_focus_omits_unavailable_replacement() {
    use crate::ConflictChoice::*;
    assert_eq!(conflict_focus(None, false, true), KeepBoth);
    assert_eq!(conflict_focus(None, true, true), KeepBoth);
    assert_eq!(conflict_focus(Some(KeepBoth), true, false), Skip);
    assert_eq!(conflict_focus(Some(Skip), false, false), KeepBoth);
    assert_eq!(conflict_focus(Some(Skip), false, true), Replace);
}

impl ConflictPrompt {
    pub(crate) fn tab(&mut self, reverse: bool) {
        self.focus = Some(conflict_focus(self.focus, reverse, self.summary.action(self.recycle).is_some()));
    }

    pub(crate) fn navigate(&mut self, key: &str) -> bool {
        let Some(index) = review_row(self.cursor, self.lines.len(), key) else { return false };
        self.focus = None;
        self.cursor = Some(index);
        self.scroll.scroll_to_item(index, gpui::ScrollStrategy::Nearest);
        true
    }
}

#[test]
fn conflict_review_stays_in_bounds_and_never_accepts_an_action() {
    assert_eq!(review_row(None, 0, "end"), None);
    assert_eq!(review_row(None, 20, "down"), Some(0));
    assert_eq!(review_row(Some(0), 20, "pagedown"), Some(5));
    assert_eq!(review_row(Some(5), 7, "pagedown"), Some(6));
    assert_eq!(review_row(Some(6), 7, "down"), Some(6));
    assert_eq!(review_row(Some(2), 7, "pageup"), Some(0));
    assert_eq!(review_row(Some(1), 7, "enter"), None);
}
