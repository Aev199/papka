//! Filesystem actions are explicit and never overwrite an existing destination.
//! Move/rename are reversible if neither path has been changed after the action.
use std::fs::{self};
use std::io;
#[cfg(not(windows))]
use std::io::Read;
use std::io::Write;
use std::sync::{Arc, atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering}};
use std::sync::Mutex;
use tempfile::Builder;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// `Delete` removes permanently. It exists only for folders without a
/// Recycle Bin (network shares), after an explicit confirmation, like Explorer.
pub enum Action { Copy, Move, Rename, Recycle, Delete, CreateFolder, CreateFile }

impl Action {
    /// A new item made inside the source folder, not a change to it.
    pub fn creates(self) -> bool { matches!(self, Action::CreateFolder | Action::CreateFile) }
}

#[derive(Clone, Debug, Default)]
pub struct UndoOutcome {
    pub restored_path: Option<PathBuf>,
    pub warning: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferPhase { Copying, Verifying, Recycling }

#[derive(Clone, Debug, Default)]
pub struct TransferProgress {
    pub source: Option<PathBuf>,
    pub destination: Option<PathBuf>,
    pub processed: usize,
    pub total: usize,
    /// Both byte counts refer to the current file or directory.
    pub item_bytes: u64,
    pub item_total: u64,
    /// Bytes copied across the whole batch and the batch's known byte total.
    pub batch_bytes: u64,
    pub batch_total_bytes: u64,
}

impl TransferProgress {
    /// How much of the batch is done, 0..=1. Byte progress is used whenever
    /// the copy backend has supplied a batch size; otherwise use item counts.
    pub fn fraction(&self) -> Option<f64> {
        if self.total == 0 { return None; }
        if self.batch_total_bytes > 0 {
            return Some((self.batch_bytes as f64 / self.batch_total_bytes as f64).min(1.0));
        }
        let total = self.item_total;
        let current = if total == 0 { 0.0 } else {
            (self.item_bytes as f64 / total as f64).min(1.0)
        };
        Some(((self.processed as f64 + current) / self.total as f64).min(1.0))
    }
}

/// Cooperative cancellation and byte progress shared with the UI worker.
#[derive(Default, Debug)]
pub struct CopyControl {
    cancelled: AtomicBool,
    /// Paused transfers wait between and inside files until resumed.
    paused: AtomicBool,
    copied_bytes: AtomicU64,
    /// Size of the item being transferred (a file, or a folder's files).
    total_bytes: AtomicU64,
    /// `copied_bytes` when the current item began.
    item_start: AtomicU64,
    batch_start: AtomicU64,
    batch_total_bytes: AtomicU64,
    phase: AtomicU8,
    progress: Mutex<TransferProgress>,
    failed_steps: Mutex<std::collections::HashMap<PathBuf, FailedStep>>,
}

/// The unit which actually failed, before a merged tree is collapsed for staging.
#[derive(Debug)]
pub enum FailedStep {
    Item { source: PathBuf, parent: PathBuf, folder: bool },
    DirectoryCleanup,
}

impl CopyControl {
    fn remember_failure(&self, plan: &Plan) {
        let Some(parent) = plan.destination.as_deref().and_then(Path::parent) else { return };
        let step = if plan.merge_target.is_some() {
            FailedStep::DirectoryCleanup
        } else {
            FailedStep::Item { source: plan.source.clone(), parent: parent.to_owned(), folder: plan.stamp.is_dir }
        };
        self.failed_steps.lock().unwrap_or_else(|e| e.into_inner())
            .insert(crate::path_utils::normalize_extended_path(&plan.source), step);
    }

    pub fn take_failed_steps(&self) -> std::collections::HashMap<PathBuf, FailedStep> {
        std::mem::take(&mut *self.failed_steps.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn progress(&self) -> TransferProgress {
        // Hold the item boundary stable while sampling the counters and path.
        let progress = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        let mut snapshot = progress.clone();
        snapshot.item_total = self.total_bytes();
        snapshot.item_bytes = self.bytes_copied().saturating_sub(self.item_start.load(Ordering::Relaxed));
        snapshot.batch_bytes = self.bytes_copied().saturating_sub(self.batch_start.load(Ordering::Relaxed));
        snapshot.batch_total_bytes = self.batch_total_bytes.load(Ordering::Relaxed);
        if snapshot.batch_total_bytes == 0 && snapshot.total == 1 {
            snapshot.batch_total_bytes = snapshot.item_total;
        }
        snapshot
    }
    /// One logical extraction job, with byte progress across its entries.
    pub(crate) fn begin_archive(&self, source: &Path, total_bytes: u64) {
        self.begin_batch(1);
        self.progress.lock().unwrap_or_else(|e| e.into_inner()).source = Some(source.to_path_buf());
        self.set_total_bytes(total_bytes);
    }
    fn begin_batch(&self, total: usize) {
        let mut progress = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        let start = self.bytes_copied();
        self.item_start.store(start, Ordering::Relaxed);
        self.batch_start.store(start, Ordering::Relaxed);
        self.batch_total_bytes.store(0, Ordering::Relaxed);
        self.set_total_bytes(0);
        *progress = TransferProgress { total, ..Default::default() };
    }
    fn set_batch_total_bytes(&self, bytes: u64) {
        self.batch_total_bytes.store(bytes, Ordering::Relaxed);
    }
    fn begin_item(&self, plan: &Plan) {
        let mut progress = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        progress.source = Some(plan.source.clone());
        progress.destination = plan.destination.clone();
        self.item_start.store(self.bytes_copied(), Ordering::Relaxed);
        self.total_bytes.store(0, Ordering::Relaxed);
        self.set_phase(TransferPhase::Copying);
    }
    pub fn fraction(&self) -> Option<f64> { self.progress().fraction() }
    fn finish_item(&self) {
        let mut progress = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        // Its bytes are now represented by the finished item, not the next one.
        self.item_start.store(self.bytes_copied(), Ordering::Relaxed);
        self.set_total_bytes(0);
        progress.processed += 1;
    }
    pub fn phase(&self) -> TransferPhase {
        match self.phase.load(Ordering::Relaxed) {
            1 => TransferPhase::Verifying, 2 => TransferPhase::Recycling,
            _ => TransferPhase::Copying,
        }
    }
    pub(crate) fn set_phase(&self, phase: TransferPhase) {
        self.phase.store(match phase { TransferPhase::Copying => 0, TransferPhase::Verifying => 1, TransferPhase::Recycling => 2 }, Ordering::Relaxed);
    }
    pub fn cancel(&self) { self.cancelled.store(true, Ordering::Relaxed); }
    pub fn set_paused(&self, paused: bool) { self.paused.store(paused, Ordering::Relaxed); }
    pub fn is_paused(&self) -> bool { self.paused.load(Ordering::Relaxed) }
    /// Holds the copying thread while paused; cancelling ends the wait.
    pub(crate) fn wait_while_paused(&self) {
        while self.is_paused() && !self.is_cancelled() {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    pub fn is_cancelled(&self) -> bool { self.cancelled.load(Ordering::Relaxed) }
    pub fn bytes_copied(&self) -> u64 { self.copied_bytes.load(Ordering::Relaxed) }
    pub fn total_bytes(&self) -> u64 { self.total_bytes.load(Ordering::Relaxed) }
    pub(crate) fn add_copied_bytes(&self, delta: u64) {
        self.copied_bytes.fetch_add(delta, Ordering::Relaxed);
    }
    pub(crate) fn set_total_bytes(&self, bytes: u64) {
        self.total_bytes.store(bytes, Ordering::Relaxed);
    }
    pub(crate) fn check(&self) -> io::Result<()> {
        self.wait_while_paused();
        if self.is_cancelled() {
            Err(io::Error::new(io::ErrorKind::Interrupted, "Copy cancelled"))
        } else { Ok(()) }
    }
}

#[cfg(not(windows))]
pub(crate) fn copy_stream(
    input: &mut impl Read,
    output: &mut impl Write,
    control: &CopyControl,
) -> io::Result<u64> {
    let mut buffer = [0_u8; 256 * 1024];
    let mut bytes = 0;
    loop {
        control.check()?;
        let read = input.read(&mut buffer)?;
        if read == 0 { return Ok(bytes); }
        output.write_all(&buffer[..read])?;
        bytes += read as u64;
        control.copied_bytes.fetch_add(read as u64, Ordering::Relaxed);
    }
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub action: Action,
    pub source: PathBuf,
    pub destination: Option<PathBuf>,
    /// The queued command is only valid for the source observed at preflight.
    stamp: SourceStamp,
    replacement: Option<crate::replacement::Guard>,
    new_file_data: Option<Arc<[u8]>>,
    merge_target: Option<crate::browser::EntryOrigin>,
    merge_ancestors: Vec<(PathBuf, crate::browser::EntryOrigin)>,
}

/// Best-effort protection against a file being replaced or edited after
/// a user has queued an operation. Identity-by-open-handle comes later.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SourceStamp {
    origin: crate::browser::EntryOrigin,
    is_dir: bool,
    size: u64,
    modified: Option<SystemTime>,
}
impl SourceStamp {
    fn read(meta: &fs::Metadata) -> Self {
        Self {
            origin: crate::browser::EntryOrigin::read(meta),
            is_dir: meta.is_dir(),
            size: meta.len(),
            modified: meta.modified().ok(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Receipt {
    pub action: Action,
    pub source: PathBuf,
    pub destination: Option<PathBuf>,
    pub modified: Option<SystemTime>,
    pub size: u64,
    /// Metadata of the published target; checked again before undo.
    completed_stamp: Option<SourceStamp>,
    merged_directory: bool,
    created_snapshot: Option<crate::undo_snapshot::Snapshot>,
    recycled: Option<crate::recycle_bin::RecycleToken>,
    cross_move: Option<Arc<crate::cross_volume_move::UndoState>>,
    replacement: Option<Arc<crate::replacement::UndoState>>,
}

/// Ordered execution within a batch; disjoint copy/move batches may share a journal session.
#[derive(Default)]
pub struct OperationQueue { pending: VecDeque<Plan> }

impl OperationQueue {
    pub fn submit(&mut self, plan: Plan) { self.pending.push_back(plan); }
    /// Undo follows the same explicit execution boundary as moves and renames.
    pub fn undo_completed(&self, receipt: &Receipt) -> io::Result<()> {
        if !self.pending.is_empty() {
            return Err(io::Error::other("Finish the pending queue before undo"));
        }
        receipt.undo().map(|_| ())
    }
    pub fn undo_completed_audited(
        &self,
        receipt: &Receipt,
        journal: &crate::operation_journal::OperationJournal,
    ) -> io::Result<UndoOutcome> {
        if !self.pending.is_empty() {
            return Err(io::Error::other("Finish the pending queue before undo"));
        }
        // Undo has the same single-executor contract as Copy/Move/Recycle.
        // Keep the guard alive until both filesystem and journal finish.
        let _executor_lock = journal.lock_executor()?;
        let id = journal.queue_undo(receipt)?;
        journal.start(id)?;
        let result = receipt.undo_with_checkpoint(&|phase| journal.checkpoint(id, phase));
        // Do not turn a successful filesystem Undo into an operation failure
        // if only the final SQLite status update fails.
        if let Err(error) = journal.finish_undo(id, &result) {
            eprintln!("Papka: could not persist Undo result: {error}");
        }
        result
    }


    pub fn len(&self) -> usize { self.pending.len() }
    pub fn is_empty(&self) -> bool { self.pending.is_empty() }
    pub fn run_all(&mut self) -> Vec<(Plan, io::Result<Receipt>)> {
        self.run_all_with_control(&CopyControl::default())
    }

    /// Audited execution records intent in SQLite before touching the file.
    /// If logging cannot start, the operation is *not performed*. On crash,
    /// running jobs are marked uncertain and are never automatically retried.
    pub fn run_all_audited(
        &mut self,
        control: &CopyControl,
        journal: &crate::operation_journal::OperationJournal,
    ) -> Vec<(Plan, io::Result<Receipt>)> {
        control.begin_batch(self.pending.iter().filter(|p| p.counts_for_progress()).count());
        if let Some(total) = batch_size(&self.pending, control) { control.set_batch_total_bytes(total); }
        self.run_pending_audited(control, journal)
    }

    fn run_pending_audited(&mut self, control: &CopyControl,
        journal: &crate::operation_journal::OperationJournal,
    ) -> Vec<(Plan, io::Result<Receipt>)> {
        let mut results = Vec::new();
        // Fail closed if another Filemanager process owns the executor lock.
        // Hold the lock for the entire batch, not one file at a time.
        let _executor_lock = match journal.lock_batch(self.pending.iter()) {
            Ok(lock) => lock,
            Err(error) => {
                while let Some(plan) = self.pending.pop_front() {
                    results.push((plan, Err(io::Error::new(error.kind(), error.to_string()))));
                }
                return results;
            }
        };
        while let Some(plan) = self.pending.pop_front() {
            if plan.counts_for_progress() { control.begin_item(&plan); }
            // Cancellation must not create an intent for work we will not start.
            let result = match control.check().and_then(|_| journal.queue(&plan)) {
                Ok(id) => match journal.start(id) {
                    Ok(()) => {
                        let result = control.check()
                            .and_then(|_| plan.execute_with_checkpoint(control, &|phase| journal.checkpoint(id, phase)));
                        if let Err(error) = journal.finish(id, &result) {
                            // A success has already changed disk; never
                            // requeue it as a failure. The unfinished
                            // journal record will be flagged on restart.
                            eprintln!("Papka: operation audit write failed: {error}");
                        }
                        result
                    }
                    Err(error) => Err(error),
                },
                Err(error) => Err(error),
            };
            if plan.counts_for_progress() { control.finish_item(); }
            results.push((plan, result));
        }
        results
    }

    pub fn run_all_with_control(
        &mut self, control: &CopyControl
    ) -> Vec<(Plan, io::Result<Receipt>)> {
        let mut results = Vec::new();
        control.begin_batch(self.pending.iter().filter(|p| p.counts_for_progress()).count());
        if let Some(total) = batch_size(&self.pending, control) { control.set_batch_total_bytes(total); }
        while let Some(plan) = self.pending.pop_front() {
            if plan.counts_for_progress() { control.begin_item(&plan); }
            // Never re-prepare a changed source. Cancellation also rejects
            // remaining queued items; the Drop Zone preserves failures.
            let result = control.check().and_then(|_| plan.execute_with_control(control));
            if plan.counts_for_progress() { control.finish_item(); }
            results.push((plan, result));
        }
        results
    }
}

/// Preflight a byte total across every queued source so the UI can show
/// whole-batch progress from the first item. Unknown or redirected entries
/// leave the total unset; the live per-item totals remain available.
fn batch_size(plans: &VecDeque<Plan>, control: &CopyControl) -> Option<u64> {
    use crate::folder_copy::{MAX_ITEMS, checked_metadata};
    if plans.len() < 2 || plans.iter().any(|plan| plan.action != Action::Copy) { return None; }
    let mut total = 0u64;
    for plan in plans {
        if plan.merge_target.is_some() { continue; }
        control.check().ok()?;
        let metadata = checked_metadata(&plan.source).ok()?;
        if metadata.is_file() {
            total = total.checked_add(metadata.len())?;
            continue;
        }
        let entries = walkdir::WalkDir::new(&plan.source).follow_links(false).follow_root_links(false);
        for (index, entry) in entries.into_iter().enumerate() {
            control.check().ok()?;
            if index >= MAX_ITEMS { return None; }
            let metadata = checked_metadata(entry.ok()?.path()).ok()?;
            if metadata.is_file() { total = total.checked_add(metadata.len())?; }
        }
    }
    Some(total)
}

/// Multiple source trees can claim the same leaf. Only count its first
/// publication. This estimate never grants permission to write or merge.
fn new_only_bytes(sources: &[PathBuf], target: &Path, control: &CopyControl) -> Option<u64> {
    use crate::folder_copy::{MAX_ITEMS, checked_metadata};
    let mut claimed = std::collections::HashMap::<PathBuf, bool>::new();
    let mut total = 0u64;
    let mut visited = 0;
    for source in sources {
        let base = target.join(source.file_name()?);
        let mut walk = walkdir::WalkDir::new(source).follow_links(false).follow_root_links(false).into_iter();
        while let Some(entry) = walk.next() {
            control.check().ok()?;
            visited += 1;
            if visited > MAX_ITEMS { return None; }
            let entry = entry.ok()?;
            let meta = checked_metadata(entry.path()).ok()?;
            let path = if entry.depth() == 0 { base.clone() }
                else { base.join(entry.path().strip_prefix(source).ok()?) };
            let key = crate::path_utils::path_key(&path);
            if let Some(&directory) = claimed.get(&key) {
                if meta.is_dir() && !directory { walk.skip_current_dir(); }
                continue;
            }
            let directory = match fs::symlink_metadata(&path) {
                Ok(_) => checked_metadata(&path).ok()?.is_dir(),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    if meta.is_file() { total = total.checked_add(meta.len())?; }
                    meta.is_dir()
                }
                _ => return None,
            };
            claimed.insert(key, directory);
            if meta.is_dir() && !directory { walk.skip_current_dir(); }
        }
    }
    Some(total)
}

fn occupied(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn is_cross_volume_error(error: &io::Error) -> bool {
    // Other failures must never turn a refused move into Copy + source removal.
    cfg!(windows) && error.raw_os_error() == Some(17)
}

/// Neither replace nor implicitly copy across drives. Unlike MoveFileW,
/// MoveFileExW without COPY_ALLOWED leaves cross-volume files to our
/// verified, cancellable transfer path.
#[cfg(windows)]
pub(crate) fn safe_rename(source: &Path, destination: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    fn wide(path: &Path) -> io::Result<Vec<u16>> {
        use std::path::{Component, Prefix};
        let mut name: Vec<u16> = path.as_os_str().encode_wide().collect();
        if name.contains(&0) { return Err(invalid("Path contains a NUL character")); }
        // MoveFileExW does not get Rust's automatic long-path handling.
        // Preserve verbatim paths and do not resolve mapped drives or DFS.
        if name.len() >= 260 {
            let absolute = std::path::absolute(path)?;
            let raw = absolute.as_os_str().encode_wide();
            if let Some(Component::Prefix(prefix)) = absolute.components().next() {
                name = match prefix.kind() {
                    Prefix::Disk(_) => r"\\?\".encode_utf16().chain(raw).collect(),
                    Prefix::UNC(_, _) => r"\\?\UNC\".encode_utf16().chain(raw.skip(2)).collect(),
                    _ => raw.collect(),
                };
            }
        }
        name.push(0);
        Ok(name)
    }
    let from = wide(source)?;
    let to = wide(destination)?;
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        Err(io::Error::last_os_error())
    } else { Ok(()) }
}
#[cfg(target_os = "linux")]
pub(crate) fn safe_rename(source: &Path, destination: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    // If the filesystem lacks this primitive, fail rather than racing rename().
    renameat_with(CWD, source, CWD, destination, RenameFlags::NOREPLACE).map_err(Into::into)
}
#[cfg(not(any(windows, target_os = "linux")))]
pub(crate) fn safe_rename(_source: &Path, _destination: &Path) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "No-overwrite moves are implemented for Windows only"))
}

/// Reject characters and device names invalid on Windows. The UI and
/// CLI must not be able to turn a filename into an arbitrary relative path.
pub fn validate_leaf_name(name: &str) -> io::Result<()> {
    // Windows drops trailing spaces and dots; leading spaces and other
    // whitespace (NBSP in names from a Mac) are valid.
    if name.is_empty() || name.ends_with(' ') || name == "." || name == ".."
        || name.encode_utf16().count() > 255 || name.ends_with('.')
        || name.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'))
    {
        return Err(invalid("Invalid Windows file or folder name"));
    }
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];
    if reserved.contains(&stem.as_str()) ||
        (stem.len() == 4 &&
            (stem.starts_with("COM") || stem.starts_with("LPT")) &&
            stem.as_bytes()[3].is_ascii_digit())
    {
        return Err(invalid("Reserved Windows device name"));
    }
    Ok(())
}

/// `a` and `b` resolve to one entry on disk (a name differing only in case
/// on Windows): renaming between them changes the letters, nothing else.
fn same_entry(a: &Path, b: &Path) -> bool {
    match (crate::path_utils::canonical(a), crate::path_utils::canonical(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

impl Plan {
    // A copy merge marker only verifies a pair of existing directories.
    // A move marker actually removes an emptied source directory.
    fn counts_for_progress(&self) -> bool {
        self.action != Action::Copy || self.merge_target.is_none()
    }

    pub fn prepare(action: Action, source: &Path, destination: Option<&Path>) -> io::Result<Self> {
        Self::prepare_inner(action, source, destination, false)
    }

    /// Bind the worker preflight to the row visible when F2 was pressed.
    /// None means the source changed before preparation. A listing cannot
    /// distinguish replacements with identical length and modification time.
    pub fn prepare_listed_rename(entry: &crate::browser::Entry, destination: &Path) -> io::Result<Option<Self>> {
        let plan = Self::prepare(Action::Rename, &entry.path, Some(destination))?;
        Ok(plan.matches_listed(entry).then_some(plan))
    }

    /// No confirmation may be shown for a different source than the row
    /// selected. The queue will revalidate this plan again at execution.
    pub fn prepare_listed_removal(entry: &crate::browser::Entry) -> io::Result<Option<Self>> {
        let action = if crate::path_utils::has_recycle_bin(&entry.path) { Action::Recycle } else { Action::Delete };
        let plan = Self::prepare(action, &entry.path, None)?;
        Ok(plan.matches_listed(entry).then_some(plan))
    }

    fn matches_listed(&self, entry: &crate::browser::Entry) -> bool {
        let stamp = &self.stamp;
        !entry.is_symlink && entry.is_directory == stamp.is_dir
            && entry.origin == Some(stamp.origin)
            && entry.modified.is_some() && entry.modified == stamp.modified
            && (stamp.is_dir || entry.size == stamp.size)
    }

    pub fn prepare_new_document(parent: &Path, destination: &Path, data: Arc<[u8]>) -> io::Result<Self> {
        if data.len() > crate::shell_new::MAX_TEMPLATE_BYTES { return Err(invalid("Template too large")); }
        let mut plan = Self::prepare(Action::CreateFile, parent, Some(destination))?;
        plan.new_file_data = Some(data);
        Ok(plan)
    }

    pub fn prepare_replace(action: Action, source: &Path, destination: &Path) -> io::Result<Self> {
        if !matches!(action, Action::Copy | Action::Move) { return Err(invalid("Only Copy/Move can replace files")); }
        let mut plan = Self::prepare_inner(action, source, Some(destination), true)?;
        if occupied(plan.destination.as_ref().unwrap())? {
            plan.replacement = Some(crate::replacement::Guard::prepare(&plan.source, plan.destination.as_ref().unwrap())?);
        }
        Ok(plan)
    }

    fn prepare_inner(action: Action, source: &Path, destination: Option<&Path>, replacing: bool) -> io::Result<Self> {
        // Only existing local paths can be operated on.
        crate::folder_copy::reject_link(source)?;
        let source = crate::path_utils::canonical(source)?;
        if source.parent().is_none() && !action.creates() {
            return Err(invalid("Cannot operate on a filesystem root"));
        }
        if fs::symlink_metadata(&source)?.file_type().is_symlink() {
            return Err(invalid("Symbolic links must be handled separately"));
        }
        let dest = match action {
            Action::Recycle | Action::Delete => {
                if destination.is_some() { return Err(invalid("Recycle does not accept a destination")); }
                None
            }
            _ => {
                let destination = destination.ok_or_else(|| invalid("Missing destination"))?;
                // Canonicalize parent, not destination: it does not exist yet.
                let name = destination.file_name().ok_or_else(|| invalid("Missing destination name"))?;
                let name_text = name.to_str().ok_or_else(|| invalid("Destination name is not UTF-8"))?;
                validate_leaf_name(name_text)?;
                let parent = crate::path_utils::canonical(destination.parent().ok_or_else(|| invalid("Missing parent"))?)?;
                if !parent.is_dir() { return Err(invalid("Destination parent is not a directory")); }
                let normalized = parent.join(name);
                if action.creates() && (!source.is_dir() || source != parent) {
                    return Err(invalid("A new folder must be created directly inside the selected parent"));
                }
                // A rename that changes only letter case finds its own file there.
                let own_name = action == Action::Rename && same_entry(&source, &normalized);
                if occupied(&normalized)? && !replacing && !own_name { return Err(io::Error::new(io::ErrorKind::AlreadyExists, "Destination already exists")); }
                if !action.creates() && source.is_dir() && parent.starts_with(&source) {
                    return Err(invalid("Cannot move or copy a folder inside itself"));
                }
                Some(normalized)
            }
        };
        let stamp = SourceStamp::read(&fs::symlink_metadata(&source)?);
        Ok(Self { action, source, destination: dest, stamp, replacement: None, new_file_data: None, merge_target: None, merge_ancestors: Vec::new() })
    }

    /// Call only after an explicit user click / confirmation; prepare() performs no changes.
    pub fn execute(&self) -> io::Result<Receipt> {
        self.execute_with_control(&CopyControl::default())
    }

    pub fn execute_with_control(&self, control: &CopyControl) -> io::Result<Receipt> {
        self.execute_with_checkpoint(control, &|_| Ok(()))
    }

    pub(crate) fn copy_for_move(&self, control: &CopyControl) -> io::Result<Receipt> {
        let mut copy = self.clone();
        copy.action = Action::Copy;
        copy.execute_with_control(control)
    }

    pub(crate) fn execute_cross_volume(&self, control: &CopyControl,
        checkpoint: &dyn Fn(&str) -> io::Result<()>) -> io::Result<Receipt> {
        let (mut copy, undo) = crate::cross_volume_move::execute(self, control, checkpoint)?;
        copy.action = Action::Move;
        copy.cross_move = Some(Arc::new(undo));
        Ok(copy)
    }

    pub(crate) fn without_replacement(&self) -> Self {
        let mut plan = self.clone();
        plan.replacement = None;
        plan
    }

    pub(crate) fn execute_with_checkpoint(&self, control: &CopyControl,
        checkpoint: &dyn Fn(&str) -> io::Result<()>) -> io::Result<Receipt> {
        self.execute_with_copy_check(control, checkpoint, &|_| Ok(()))
    }

    /// A replacement can verify the staged file before it takes the final
    /// name. A failed check leaves only private staging data to discard.
    pub(crate) fn execute_with_copy_check(&self, control: &CopyControl,
        checkpoint: &dyn Fn(&str) -> io::Result<()>,
        check_copy: &dyn Fn(&Path) -> io::Result<()>) -> io::Result<Receipt> {
        if let Some(guard) = &self.replacement {
            return crate::replacement::execute(self, guard, control, checkpoint);
        }
        control.check()?;
        for (path, origin) in &self.merge_ancestors {
            let metadata = crate::folder_copy::checked_metadata(path)?;
            if !metadata.is_dir() || crate::browser::EntryOrigin::read(&metadata) != *origin {
                return Err(invalid("Папка изменилась во время объединения"));
            }
        }
        let meta = fs::symlink_metadata(&self.source)?;
        crate::folder_copy::reject_link(&self.source)?;
        if let Some(target_origin) = &self.merge_target {
            // This post-order step owns only the empty source directory.
            // Never delete the destination or recursively remove a source.
            let dest = self.destination.as_ref().unwrap();
            let target = crate::folder_copy::checked_metadata(dest)?;
            if !meta.is_dir() || !target.is_dir() || SourceStamp::read(&meta).origin != self.stamp.origin
                || &crate::browser::EntryOrigin::read(&target) != target_origin {
                return Err(invalid("Папка изменилась во время объединения"));
            }
            if self.action == Action::Move {
                control.check()?;
                fs::remove_dir(&self.source)?;
            }
            return Ok(Receipt {
                action: self.action, source: self.source.clone(), destination: self.destination.clone(),
                modified: None, size: 0, completed_stamp: None, merged_directory: true,
                created_snapshot: None, recycled: None, cross_move: None, replacement: None,
            });
        }
        // A sibling copy changes the parent's size and mtime. For creation
        // check directory identity; create_new/create_dir still guard the leaf.
        let current = SourceStamp::read(&meta);
        let same_parent = self.action.creates() && current.is_dir
            && (cfg!(unix) || meta.created().is_ok()) && current.origin == self.stamp.origin;
        if !same_parent && current != self.stamp {
            return Err(io::Error::other(
                "Source was changed/replaced since preparation; operation refused"
            ));
        }
        let size = meta.len();
        let destination = self.destination.clone();
        let mut created_snapshot = None;
        let mut recycled = None;
        match self.action {
            Action::Copy => {
                control.set_phase(TransferPhase::Copying);
                let dest = destination.as_ref().unwrap();
                if meta.is_dir() {
                    let snapshot = crate::folder_copy::copy_folder(&self.source, dest, control)?;
                    // Finish reading the destination before moving its
                    // owning Option<PathBuf> into the Receipt (Rust E0505).
                    // The copy is already published. A transient metadata
                    // read failure must not report a completed disk mutation
                    // as a failed operation or encourage an unsafe retry.
                    let published_meta = fs::symlink_metadata(dest).ok();
                    let modified = published_meta.as_ref()
                        .and_then(|meta| meta.modified().ok());
                    let completed_stamp = published_meta.as_ref()
                        .map(SourceStamp::read);
                    return Ok(Receipt {
                        action: self.action, source: self.source.clone(),
                        destination, modified, size, completed_stamp,
                        created_snapshot: Some(snapshot), recycled: None, cross_move: None, replacement: None, merged_directory: false,
                    });
                }
                if !meta.is_file() { return Err(invalid("Unsupported source type")); }
                control.set_total_bytes(meta.len());

                // Never write partially copied bytes at the final destination.
                // A same-directory temporary file is auto-removed on ordinary
                // failure; persist_noclobber atomically publishes without replace.
                let parent = dest.parent().ok_or_else(|| invalid("Missing destination folder"))?;
                let mut source_options = fs::OpenOptions::new();
                source_options.read(true);
                #[cfg(windows)]
                {
                    use std::os::windows::fs::OpenOptionsExt;
                    // Keep the source stable while CopyFileExW opens it again.
                    // Sharing reads only rejects active/future writers and renames.
                    source_options.share_mode(1);
                }
                let input = source_options.open(&self.source)?;
                let opened_meta = input.metadata()?;
                if !opened_meta.is_file() {
                    return Err(invalid("Source is not a regular file"));
                }
                // A source may be swapped between path preflight and open().
                // Compare metadata from the exact handle used for copying.
                if SourceStamp::read(&opened_meta) != self.stamp {
                    return Err(io::Error::other(
                        "Source changed between preflight and opening its handle; copy refused"
                    ));
                }
                #[cfg(windows)]
                {
                    let staging = Builder::new().prefix(".filemanager-copy-")
                        .suffix(".fm-partial").tempdir_in(parent)?;
                    let payload = staging.path().join("payload");
                    crate::native_copy::copy_file(&self.source, &payload, control)?;
                    if SourceStamp::read(&fs::metadata(&self.source)?) != self.stamp {
                        return Err(io::Error::other("Source changed while copying; destination was not published"));
                    }
                    control.check()?;
                    check_copy(&payload)?;
                    created_snapshot = crate::undo_snapshot::Snapshot::capture(&payload).ok();
                    control.check()?;
                    safe_rename(&payload, dest)?;
                    created_snapshot = created_snapshot.and_then(|snapshot| snapshot.republished(dest).ok());
                }
                #[cfg(not(windows))]
                {
                let mut input = input;
                let mut staging = Builder::new()
                    .prefix(".filemanager-copy-")
                    .suffix(".fm-partial")
                    .tempfile_in(parent)?;

                let bytes = copy_stream(&mut input, staging.as_file_mut(), control)?;
                staging.as_file_mut().flush()?;
                if bytes != opened_meta.len() {
                    return Err(io::Error::other("Source length changed while copying; destination was not published"));
                }
                let end_meta = fs::metadata(&self.source)?;
                if SourceStamp::read(&end_meta) != self.stamp {
                    return Err(io::Error::other("Source changed while copying; destination was not published"));
                }
                if let Ok(timestamp) = opened_meta.modified() {
                    filetime::set_file_handle_times(
                        staging.as_file(), None,
                        Some(filetime::FileTime::from_system_time(timestamp)),
                    )?;
                }
                staging.as_file_mut().sync_all()?;
                staging.as_file().set_permissions(opened_meta.permissions())?;
                control.check()?;
                check_copy(staging.path())?;
                created_snapshot = crate::undo_snapshot::Snapshot::capture(staging.path()).ok();
                control.check()?;
                staging.persist_noclobber(dest).map_err(|e| e.error)?;
                created_snapshot = created_snapshot.and_then(|snapshot| snapshot.republished(dest).ok());
                }
            }
            Action::Move | Action::Rename => {
                let dest = destination.as_ref().unwrap();
                let own_name = self.action == Action::Rename && same_entry(&self.source, dest);
                if occupied(dest)? && !own_name { return Err(io::Error::new(io::ErrorKind::AlreadyExists, "Destination already exists")); }
                // A no-replace rename cannot silently turn into copy and delete.
                if let Err(error) = safe_rename(&self.source, dest) {
                    if self.action == Action::Move && is_cross_volume_error(&error) {
                        return self.execute_cross_volume(control, checkpoint);
                    }
                    return Err(error);
                }
            }
            Action::Recycle => {
                recycled = crate::recycle_bin::recycle(&self.source)?;
            }
            Action::Delete => {
                crate::path_utils::remove_permanently(&self.source)?;
            }
            Action::CreateFolder => {
                let dest = destination.as_ref().ok_or_else(|| invalid("Missing new folder path"))?;
                // create_dir never replaces an existing path; safe if a
                // competing process claims the name after preflight.
                fs::create_dir(dest)?;
                created_snapshot = crate::undo_snapshot::Snapshot::capture(dest).ok()
                    .filter(|snapshot| snapshot.is_empty_directory());
            }
            Action::CreateFile => {
                let dest = destination.as_ref().ok_or_else(|| invalid("Missing new file path"))?;
                if let Some(data) = &self.new_file_data {
                    let parent = dest.parent().ok_or_else(|| invalid("Missing parent"))?;
                    // Match the existing Windows CopyFileEx publication path:
                    // close the writer before capturing metadata, then move
                    // the stable file identity without replacing another file.
                    let staging = Builder::new().prefix(".filemanager-new-").suffix(".fm-partial").tempdir_in(parent)?;
                    let payload = staging.path().join("payload");
                    {
                        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&payload)?;
                        file.write_all(data)?;
                        file.sync_all()?;
                    }
                    control.check()?;
                    created_snapshot = crate::undo_snapshot::Snapshot::capture(&payload).ok();
                    control.check()?;
                    #[cfg(windows)]
                    safe_rename(&payload, dest)?;
                    #[cfg(not(windows))]
                    fs::hard_link(&payload, dest)?;
                    created_snapshot = created_snapshot.and_then(|snapshot| snapshot.republished(dest).ok());
                } else {
                    // create_new never replaces a file that appeared meanwhile.
                    fs::OpenOptions::new().write(true).create_new(true).open(dest)?;
                    created_snapshot = crate::undo_snapshot::Snapshot::capture(dest).ok();
                }
            }
        }
        let last_metadata = if let Some(ref dest) = destination { fs::metadata(dest).ok() } else { None };
        Ok(Receipt {
            action: self.action, source: self.source.clone(), destination,
            modified: last_metadata.as_ref().and_then(|m| m.modified().ok()),
            size: last_metadata.as_ref().map_or(size, |m| m.len()),
            completed_stamp: last_metadata.as_ref().map(SourceStamp::read),
            created_snapshot, recycled, cross_move: None, replacement: None, merged_directory: false,
        })
    }
}

impl Receipt {
    /// A result that cannot be undone: the replaced file is gone for good.
    pub(crate) fn without_undo(mut self) -> Self {
        self.created_snapshot = None;
        self.completed_stamp = None;
        self.cross_move = None;
        self
    }

    pub(crate) fn with_replacement(mut self, undo: crate::replacement::UndoState) -> Self {
        self.replacement = Some(Arc::new(undo));
        self
    }
    /// A directory shared by both trees was never created in the destination.
    pub fn merged_directory(&self) -> bool { self.merged_directory }

    pub fn can_undo(&self) -> bool {
        if self.merged_directory { return self.action == Action::Move; }
        if let Some(undo) = &self.replacement { return undo.can_undo(); }
        if let Some(undo) = &self.cross_move {
            return undo.can_undo() && self.created_snapshot.is_some();
        }
        match self.action {
            Action::Copy | Action::CreateFolder | Action::CreateFile => self.created_snapshot.is_some(),
            Action::Recycle => self.recycled.is_some(),
            Action::Delete => false,
            Action::Move | Action::Rename => self.completed_stamp.is_some(),
        }
    }

    pub(crate) fn undo_destination(&self) -> Option<String> {
        if self.replacement.is_some() { return self.destination.as_ref().map(|path| path.to_string_lossy().into_owned()); }
        match self.action {
            Action::Copy | Action::CreateFolder | Action::CreateFile => None,
            _ => Some(self.source.to_string_lossy().into_owned()),
        }
    }
    pub(crate) fn undo_source(&self) -> String {
        if self.action == Action::Recycle {
            self.recycled.as_ref().map(|token| token.id.to_string_lossy().into_owned()).unwrap_or_default()
        } else {
            self.destination.as_ref().map(|path| path.to_string_lossy().into_owned()).unwrap_or_default()
        }
    }

    /// Guard created objects, and restore only the exact recycled object.
    fn undo(&self) -> io::Result<UndoOutcome> {
        self.undo_with_checkpoint(&|_| Ok(()))
    }

    pub(crate) fn undo_with_checkpoint(&self, checkpoint: &dyn Fn(&str) -> io::Result<()>) -> io::Result<UndoOutcome> {
        if self.merged_directory {
            if self.action != Action::Move { return Err(invalid("Нет изменений для отмены")); }
            crate::folder_copy::reject_link(self.source.parent().ok_or_else(|| invalid("Нет родительской папки"))?)?;
            fs::create_dir(&self.source)?;
            return Ok(UndoOutcome { restored_path: Some(self.source.clone()), warning: None });
        }
        if let Some(undo) = &self.replacement { return undo.undo(checkpoint); }
        if let Some(undo) = &self.cross_move {
            let target = self.destination.as_deref().ok_or_else(|| invalid("Missing destination"))?;
            let snapshot = self.created_snapshot.as_ref().ok_or_else(|| invalid("Original copy identity unavailable; Undo refused"))?;
            return undo.undo(target, snapshot, checkpoint);
        }
        if self.action == Action::Recycle {
            let token = self.recycled.as_ref().ok_or_else(|| invalid("Recycle Bin identity unavailable; restore manually in Explorer"))?;
            let restored_path = crate::recycle_bin::restore(token)?;
            let different = crate::path_utils::normalize_extended_path(&restored_path)
                != crate::path_utils::normalize_extended_path(&self.source);
            let warning = different.then(|| format!(
                "Исходное имя заняли во время восстановления. Файл сохранён: {}", restored_path.display()
            ));
            return Ok(UndoOutcome { restored_path: Some(restored_path), warning });
        }
        if self.action == Action::Copy || self.action.creates() {
            let dest = self.destination.as_ref().ok_or_else(|| invalid("Missing destination"))?;
            let snapshot = self.created_snapshot.as_ref().ok_or_else(|| invalid("Original identity unavailable; undo refused"))?;
            snapshot.verify(dest)?;
            // The caller holds the same audited executor lock as all other actions.
            // Where there is no Recycle Bin, the item just created goes for good:
            // the snapshot proves it is still exactly what this action made.
            let undo = if crate::path_utils::has_recycle_bin(dest) { Action::Recycle } else { Action::Delete };
            let plan = Plan::prepare(undo, dest, None)?;
            snapshot.verify(dest)?;
            plan.execute()?;
            return Ok(UndoOutcome::default());
        }
        let dest = self.destination.as_ref().ok_or_else(|| invalid("Missing destination"))?;
        if occupied(&self.source)? {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, "Original path was occupied"));
        }
        crate::folder_copy::reject_link(dest)?;
        let meta = fs::symlink_metadata(dest)?;
        if let Some(tree) = &self.created_snapshot {
            tree.verify(dest)?;
        } else if self.completed_stamp.as_ref() != Some(&SourceStamp::read(&meta)) {
            return Err(invalid("Destination changed or was replaced; undo refused"));
        }
        safe_rename(dest, &self.source)?;
        Ok(UndoOutcome::default())
    }
}

/// Items [`DropZone::prune_for`] took out of a transfer.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Pruned {
    /// Inside another item of the same transfer.
    pub nested: Vec<PathBuf>,
    /// A move into the folder they already are in.
    pub in_place: Vec<PathBuf>,
}

/// An occupied name of a transfer, with what the dialog needs to choose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub source: PathBuf,
    pub source_origin: Option<crate::browser::EntryOrigin>,
    pub existing_origin: Option<crate::browser::EntryOrigin>,
    pub source_identity: Option<(u64, u64)>,
    pub existing_identity: Option<(u64, u64)>,
    /// Sizes of files; `None` for folders.
    pub source_size: Option<u64>,
    pub existing_size: Option<u64>,
    pub source_modified: Option<std::time::SystemTime>,
    pub existing_modified: Option<std::time::SystemTime>,
}

impl Conflict {
    pub fn read(source: &Path, existing: &Path) -> Self {
        Self::review_paths(source, existing, fs::symlink_metadata(source).ok(), fs::symlink_metadata(existing).ok())
    }

    // Open only files in the background review, never during ordinary listing.
    // Metadata and identity come from the same handle on Windows.
    fn review_paths(source: &Path, existing: &Path, source_meta: Option<fs::Metadata>, existing_meta: Option<fs::Metadata>) -> Self {
        let capture = |path: &Path, meta: Option<fs::Metadata>| {
            if meta.as_ref().is_some_and(|m| m.is_file()) {
                match crate::undo_snapshot::identity(path) {
                    Ok((id, meta)) if meta.is_file() => (Some(meta), Some(id)),
                    _ => (meta, None),
                }
            } else { (meta, None) }
        };
        let (source_meta, source_identity) = capture(source, source_meta);
        let (existing_meta, existing_identity) = capture(existing, existing_meta);
        Self { source_identity, existing_identity, ..Self::from_metadata(source, source_meta, existing_meta) }
    }

    fn from_metadata(source: &Path, source_meta: Option<fs::Metadata>, existing_meta: Option<fs::Metadata>) -> Self {
        let size = |m: &Option<fs::Metadata>| m.as_ref().filter(|m| m.is_file()).map(fs::Metadata::len);
        let modified = |m: &Option<fs::Metadata>| m.as_ref().and_then(|m| m.modified().ok());
        Self {
            source: source.to_path_buf(),
            source_identity: None,
            existing_identity: None,
            source_origin: source_meta.as_ref().map(crate::browser::EntryOrigin::read),
            existing_origin: existing_meta.as_ref().map(crate::browser::EntryOrigin::read),
            source_size: size(&source_meta),
            existing_size: size(&existing_meta),
            source_modified: modified(&source_meta),
            existing_modified: modified(&existing_meta),
        }
    }

    fn matches_review(&self, review: &Self) -> bool {
        self.source == review.source
            && self.source_size == review.source_size && self.existing_size == review.existing_size
            && self.source_modified == review.source_modified && self.existing_modified == review.existing_modified
            && (review.source_identity.is_none() || self.source_identity == review.source_identity)
            && (review.existing_identity.is_none() || self.existing_identity == review.existing_identity)
            && review.source_origin.is_none_or(|origin| self.source_origin == Some(origin))
            && review.existing_origin.is_none_or(|origin| self.existing_origin == Some(origin))
    }

    /// Whether the incoming item is newer than the one in place; `None`
    /// when either date is unknown or both timestamps match.
    pub fn incoming_newer(&self) -> Option<bool> {
        let (a, b) = (self.source_modified?, self.existing_modified?);
        if a == b { None } else { Some(a > b) }
    }
}

#[derive(Clone, Debug, Default)]
pub struct DropZone {
    sources: Vec<PathBuf>,
    /// Staged items that were folders when added: the interface draws
    /// their icon without asking the disk again on every frame.
    folders: std::collections::HashSet<PathBuf>,
}

impl DropZone {
    pub fn items(&self) -> &[PathBuf] { &self.sources }

    /// Validate an entire incoming selection in order without scanning the growing list.
    pub fn from_paths(paths: &[PathBuf]) -> Result<Self, (PathBuf, io::Error)> {
        Self::prepare_paths(paths, || false)
    }

    pub fn prepare_paths(paths: &[PathBuf], cancelled: impl Fn() -> bool) -> Result<Self, (PathBuf, io::Error)> {
        let mut zone = Self::default();
        let mut seen = std::collections::HashSet::with_capacity(paths.len());
        for source in paths {
            if cancelled() {
                return Err((source.clone(), io::Error::from(io::ErrorKind::Interrupted)));
            }
            let canonical = Self::checked_source(source).map_err(|e| (source.clone(), e))?;
            if seen.insert(canonical.clone()) { zone.insert_checked(canonical); }
        }
        Ok(zone)
    }

    /// Manual staging accepts valid siblings of a rejected link. A missing
    /// shell path may be a virtual archive selection, which must stay intact.
    pub fn prepare_staging(paths: &[PathBuf], cancelled: impl Fn() -> bool)
        -> Option<(Self, Option<(PathBuf, io::Error)>)>
    {
        let mut zone = Self::default();
        let mut seen = std::collections::HashSet::with_capacity(paths.len());
        let mut first_error = None;
        for path in paths {
            if cancelled() || !path.exists() { return None; }
            match Self::checked_source(path) {
                Ok(source) => {
                    if seen.insert(source.clone()) { zone.insert_checked(source); }
                }
                Err(error) => { first_error.get_or_insert_with(|| (path.clone(), error)); }
            }
        }
        Some((zone, first_error))
    }

    fn checked_source(source: &Path) -> io::Result<PathBuf> {
        // Check the *supplied* path before canonicalize. Otherwise adding a
        // symlink/junction silently stages its target rather than refusing it.
        crate::folder_copy::reject_link(source)?;
        let canonical = crate::path_utils::canonical(source)?;
        if canonical.parent().is_none() {
            return Err(invalid("Cannot stage a filesystem root"));
        }
        Ok(canonical)
    }

    fn insert_checked(&mut self, canonical: PathBuf) {
        if canonical.is_dir() { self.folders.insert(canonical.clone()); }
        self.sources.push(canonical);
    }

    /// Preserve individual errors while deduplicating many valid siblings.
    pub fn prepare_retry(paths: Vec<PathBuf>, cancelled: impl Fn() -> bool)
        -> Option<(Self, Vec<(PathBuf, io::Error)>)> {
        let mut zone = Self::default();
        let mut seen = std::collections::HashSet::new();
        let mut failures = Vec::new();
        for path in paths {
            if cancelled() { return None; }
            match Self::checked_source(&path) {
                Ok(source) => { if seen.insert(source.clone()) { zone.insert_checked(source); } }
                Err(error) => failures.push((path, error)),
            }
        }
        Some((zone, failures))
    }

    /// The caller maintains one set for this initially empty batch.
    pub fn add_to_batch(&mut self, source: &Path, seen: &mut std::collections::HashSet<PathBuf>) -> io::Result<()> {
        let path = Self::checked_source(source)?;
        if seen.insert(path.clone()) { self.insert_checked(path); }
        Ok(())
    }

    /// Conflicts that only arise when several selected trees are merged.
    /// Err means the preview was incomplete, never assume zero in that case.
    pub fn merge_overlaps(&self, cancelled: impl Fn() -> bool) -> io::Result<usize> {
        use crate::path_utils::path_key;
        let mut counts = std::collections::HashMap::new();
        for root in self.items() {
            if self.is_folder(root) {
                *counts.entry(path_key(Path::new(root.file_name().unwrap_or_default()))).or_insert(0usize) += 1;
            }
        }
        if !counts.values().any(|n| *n > 1) { return Ok(0); }
        let mut entries = std::collections::HashMap::new();
        let mut overlaps = 0;
        let mut visited = 0;
        for root in self.items().iter().filter(|p| self.is_folder(p)) {
            let name = path_key(Path::new(root.file_name().unwrap_or_default()));
            if counts[&name] < 2 { continue; }
            for item in walkdir::WalkDir::new(root).follow_root_links(false).min_depth(1) {
                if cancelled() { return Err(io::ErrorKind::Interrupted.into()); }
                visited += 1;
                if visited > crate::folder_copy::MAX_ITEMS { return Err(invalid("Merge preview limit")); }
                let item = item.map_err(io::Error::other)?;
                let directory = crate::folder_copy::checked_metadata(item.path())?.is_dir();
                let relative = item.path().strip_prefix(root).map_err(io::Error::other)?;
                let key = path_key(&name.join(relative));
                if let Some(previous) = entries.insert(key, directory) {
                    if !(previous && directory) { overlaps += 1; }
                }
            }
        }
        Ok(overlaps)
    }

    pub fn add(&mut self, source: &Path) -> io::Result<()> {
        let canonical = Self::checked_source(source)?;
        if !self.sources.contains(&canonical) { self.insert_checked(canonical); }
        Ok(())
    }

    /// Whether a staged item was a folder when it was added.
    pub fn is_folder(&self, path: &Path) -> bool { self.folders.contains(path) }

    pub fn clear(&mut self) { self.sources.clear(); self.folders.clear(); }

    pub fn transfer_to_audited_replace(&mut self, action: Action, target: &Path,
        control: &CopyControl, journal: &crate::operation_journal::OperationJournal,
    ) -> Vec<(PathBuf, io::Result<Receipt>)> {
        self.transfer_with_replacements(action,target,control,journal,None)
    }

    /// Copy or move only entries absent from the destination. Existing folder
    /// pairs are traversed only if their identities were reviewed. Skipped
    /// entries remain in the source, including their enclosing directories.
    /// The second result counts skipped entries (an unreviewed tree counts once).
    pub fn transfer_new_only_audited(&mut self, action: Action, target: &Path,
        control: &CopyControl, journal: &crate::operation_journal::OperationJournal,
        reviewed: &[Conflict],
    ) -> (Vec<(PathBuf, io::Result<Receipt>)>, usize) {
        let mut results = Vec::new();
        if !matches!(action, Action::Copy | Action::Move) {
            return (self.sources.iter().map(|p| (p.clone(), Err(invalid("Only Copy/Move supported")))).collect(), 0);
        }
        let approved: std::collections::HashMap<_, _> =
            reviewed.iter().map(|row| (row.source.as_path(), row)).collect();
        // Defer only repeat names. A later root can merge into a
        // directory published by an earlier root only after its identity has
        // been recorded from a successful operation.
        let mut trusted = std::collections::HashMap::new();
        let mut published = std::collections::HashMap::new();
        let mut retained = std::collections::HashSet::new();
        let mut skipped = 0;
        let sources = std::mem::take(&mut self.sources);
        let mut counts = std::collections::HashMap::new();
        let mut rounds = Vec::<Vec<&PathBuf>>::new();
        for source in &sources {
            let key = crate::path_utils::path_key(Path::new(source.file_name().unwrap_or_default()));
            let index = counts.entry(key).or_insert(0usize);
            if *index == rounds.len() { rounds.push(Vec::new()); }
            rounds[*index].push(source);
            *index += 1;
        }
        let multiple = rounds.len() > 1;
        // Plan::prepare resolves the parent before publishing. Use that same
        // spelling for subsequent lookups, including local Windows 8.3 aliases.
        // canonical() deliberately keeps DFS and mapped drive names intact.
        let resolved = if multiple { crate::path_utils::canonical(target).ok() } else { None };
        let target = resolved.as_deref().unwrap_or(target);
        let mut pending_roots = sources.len();
        if multiple {
            control.begin_batch(pending_roots);
            if action == Action::Copy {
                if let Some(total) = new_only_bytes(&sources, target, control) {
                    control.set_batch_total_bytes(total);
                }
            }
        }
        for round in rounds {
            pending_roots -= round.len();
            let mut queue = OperationQueue::default();
            let mut roots = Vec::new();
            for source in round {
                let mut plans = Vec::new();
                let mut root_skipped = 0;
                let prepared = control.check().and_then(|_| {
                    let leaf = source.file_name().ok_or_else(|| invalid("Missing source name"))?;
                    let destination = target.join(leaf);
                    plan_new_only(action, source, &destination, &approved, &trusted, &published, control,
                        &mut plans, &mut root_skipped, &mut Vec::new(), 0)
                });
                if let Err(error) = prepared {
                    retained.insert(source.clone());
                    results.push((source.clone(), Err(error)));
                    continue;
                }
                skipped += root_skipped;
                if root_skipped > 0 { retained.insert(source.clone()); }
                let key = crate::path_utils::path_key(Path::new(source.file_name().unwrap_or_default()));
                let repeated = counts.get(&key).copied().unwrap_or(0) > 1;
                for plan in plans {
                    queue.submit(plan);
                    roots.push((source, repeated));
                }
            }
            let finished = if multiple {
                let count = queue.pending.iter().filter(|p| p.counts_for_progress()).count();
                {
                    let mut progress = control.progress.lock().unwrap_or_else(|e| e.into_inner());
                    progress.total = progress.processed + count + pending_roots;
                }
                queue.run_pending_audited(control, journal)
            } else {
                queue.run_all_audited(control, journal)
            };
            let mut touched = std::collections::HashMap::new();
            for ((plan, mut result), (source, repeated)) in finished.into_iter().zip(roots) {
                if let Ok(receipt) = &mut result {
                    if repeated {
                        for (path, origin) in &plan.merge_ancestors {
                            touched.insert(path.clone(), *origin);
                        }
                        if let (Some(dest), Some(origin)) = (&plan.destination, plan.merge_target) {
                            touched.insert(dest.clone(), origin);
                        }
                        if plan.merge_target.is_none() && plan.stamp.is_dir {
                            if let Some(dest) = &plan.destination {
                                // Remember only directories listed by the publication snapshot.
                                // Recheck their IDs lazily if another root needs to enter them.
                                let moved = if action == Action::Move && receipt.created_snapshot.is_none() {
                                    crate::folder_copy::checked_metadata(dest).ok()
                                        .filter(|m| m.is_dir() && receipt.completed_stamp.as_ref() == Some(&SourceStamp::read(m)))
                                        .and_then(|_| crate::undo_snapshot::Snapshot::capture(dest).ok())
                                } else { None };
                                if action == Action::Move && receipt.created_snapshot.is_none() {
                                    receipt.created_snapshot = moved;
                                    // Never fall back to a root-only undo for a shared tree.
                                    if receipt.created_snapshot.is_none() { receipt.completed_stamp = None; }
                                }
                                if let Some(snapshot) = receipt.created_snapshot.as_mut() {
                                    snapshot.allow_merge_bookkeeping();
                                    for (relative, id) in snapshot.directories() {
                                        if control.check().is_err() { break; }
                                        published.insert(crate::path_utils::path_key(&dest.join(relative)), id);
                                    }
                                }
                            }
                        }
                    }
                } else {
                    control.remember_failure(&plan);
                    retained.insert(source.clone());
                }
                results.push((plan.source, result));
            }
            // Refresh each modified container once, never once per child.
            for (path, origin) in touched {
                if control.check().is_err() { break; }
                if let Ok(meta) = crate::folder_copy::checked_metadata(&path) {
                    if meta.is_dir() && crate::browser::EntryOrigin::read(&meta) == origin {
                        trusted.insert(crate::path_utils::path_key(&path), SourceStamp::read(&meta));
                    }
                }
            }
        }
        self.sources.extend(sources.into_iter().filter(|source| retained.contains(source)));
        (results, skipped)
    }

    /// A dialog or folder comparison supplies the exact reviewed versions.
    /// None is reserved for the explicit batch-replace API above.
    pub fn transfer_with_replacements(&mut self, action: Action, target: &Path,
        control: &CopyControl, journal: &crate::operation_journal::OperationJournal,
        reviewed: Option<&[Conflict]>,
    ) -> Vec<(PathBuf, io::Result<Receipt>)> {
        let approved = reviewed.map(|rows| rows.iter().map(|row|(row.source.as_path(),row))
            .collect::<std::collections::HashMap<_,_>>());
        let mut queue = OperationQueue::default();
        let mut results = Vec::new();
        // Expand merged trees before writing. Keep the top-level retry
        // path so a failed child never gets retried in the wrong directory.
        let mut roots = Vec::new();
        let mut names = BatchNames::new(target, &self.sources);
        for source in std::mem::take(&mut self.sources) {
            if let Err(error) = control.check() {
                self.sources.push(source.clone());
                results.push((source, Err(error)));
                continue;
            }
            let (destination, numbered) = match names.allocate(target, &source, false, control) {
                Ok(pair) => pair,
                Err(error) => {
                    self.sources.push(source.clone());
                    results.push((source.clone(), Err(error)));
                    continue;
                }
            };
            let mut plans = Vec::new();
            // Approval for the original name never authorizes overwriting
            // a newly allocated name, even if a late writer claims it.
            let prepared = if numbered {
                Plan::prepare(action, &source, Some(&destination)).map(|plan| plans.push(plan))
            } else {
                plan_merge(action, &source, &destination, approved.as_ref(), control, &mut plans, 0)
            };
            match prepared {
                Ok(()) => {
                    let root = Arc::new(source);
                    for plan in plans { queue.submit(plan); roots.push(root.clone()); }
                }
                Err(error) => { self.sources.push(source.clone()); results.push((source, Err(error))); }
            }
        }
        let mut failed = std::collections::HashSet::new();
        for ((plan, result), root) in queue.run_all_audited(control, journal).into_iter().zip(roots) {
            if result.is_err() {
                control.remember_failure(&plan);
                if failed.insert(root.clone()) { self.sources.push((*root).clone()); }
            }
            results.push((plan.source, result));
        }
        results
    }

    /// Safe staged copies for files and directories. Failures stay in the zone.
    pub fn copy_to(&mut self, target: &Path) -> Vec<(PathBuf, io::Result<Receipt>)> {
        self.copy_to_with_control(target, &CopyControl::default())
    }

    pub fn copy_to_audited(
        &mut self,
        target: &Path,
        control: &CopyControl,
        journal: &crate::operation_journal::OperationJournal,
    ) -> Vec<(PathBuf, io::Result<Receipt>)> {
        self.transfer_with_optional_journal(Action::Copy, target, control, Some(journal), false)
    }

    /// Like `copy_to_audited`, but an occupied name gets a free
    /// "name (2).ext" instead of failing — Explorer's paste-into-the-same-
    /// folder behavior. Existing files are still never replaced.
    pub fn copy_to_audited_keep_both(
        &mut self,
        target: &Path,
        control: &CopyControl,
        journal: &crate::operation_journal::OperationJournal,
    ) -> Vec<(PathBuf, io::Result<Receipt>)> {
        self.transfer_with_optional_journal(Action::Copy, target, control, Some(journal), true)
    }

    /// Move staged items through the same audit boundary as Copy.
    /// Only Windows ERROR_NOT_SAME_DEVICE triggers a verified transfer.
    pub fn move_to_audited(
        &mut self,
        target: &Path,
        control: &CopyControl,
        journal: &crate::operation_journal::OperationJournal,
    ) -> Vec<(PathBuf, io::Result<Receipt>)> {
        self.transfer_with_optional_journal(Action::Move, target, control, Some(journal), false)
    }

    /// Same-volume move that gives occupied names a free "name (2).ext".
    pub fn move_to_audited_keep_both(
        &mut self,
        target: &Path,
        control: &CopyControl,
        journal: &crate::operation_journal::OperationJournal,
    ) -> Vec<(PathBuf, io::Result<Receipt>)> {
        self.transfer_with_optional_journal(Action::Move, target, control, Some(journal), true)
    }

    /// Leaves out what a transfer into `target` would handle twice or not
    /// at all: items inside another staged folder (copying the folder brings
    /// them along) and, when moving, items that already lie in `target`.
    pub fn prune_for(&mut self, target: &Path, moving: bool) -> Pruned {
        let mut pruned = Pruned::default();
        let sources = std::mem::take(&mut self.sources);
        let key = |path: &Path| {
            let path = crate::path_utils::normalize_extended_path(path);
            if cfg!(windows) { PathBuf::from(path.to_string_lossy().to_lowercase()) } else { path }
        };
        let members: std::collections::HashSet<_> = sources.iter().map(|p| key(p)).collect();
        for source in &sources {
            if key(source).ancestors().skip(1).any(|parent| members.contains(parent)) {
                pruned.nested.push(source.clone());
            } else if moving && source.parent().is_some_and(|parent| crate::path_utils::same_path(parent, target)) {
                pruned.in_place.push(source.clone());
            } else {
                self.sources.push(source.clone());
            }
        }
        let kept: std::collections::HashSet<_> = self.sources.iter().collect();
        self.folders.retain(|folder| kept.contains(folder));
        pruned
    }

    /// Staged items whose name is already taken in `target`.
    pub fn conflicts_in(&self, target: &Path) -> Vec<PathBuf> {
        self.sources.iter()
            .filter(|source| {
                source.file_name().is_some_and(|name| fs::symlink_metadata(target.join(name)).is_ok())
            })
            .cloned()
            .collect()
    }

    /// Keep target metadata for every collision, even those below the fold.
    /// The existence check already returns it. Read extra source details only
    /// for the rows actually shown, especially on a network share.
    pub fn conflict_details(&self, target: &Path, detailed: usize) -> Vec<Conflict> {
        self.scan_conflicts(target, detailed, || false).unwrap_or_default()
    }

    /// A cancelled scan must never look like a successful empty result.
    pub fn scan_conflicts(&self, target: &Path, detailed: usize, cancelled: impl Fn() -> bool) -> Option<Vec<Conflict>> {
        let mut found = Vec::new();
        for source in &self.sources {
            if cancelled() { return None; }
            let Some(name) = source.file_name() else { continue };
            let Ok(existing) = fs::symlink_metadata(target.join(name)) else { continue };
            let incoming = if found.len() < detailed { fs::metadata(source).ok() } else { None };
            let nested = detailed == usize::MAX && existing.is_dir() && self.is_folder(source);
            found.push(Conflict::review_paths(source,&target.join(name),incoming,Some(existing)));
            if nested {
                let mut stack = vec![(source.clone(), target.join(name))];
                let mut visited = 0;
                while let Some((from, to)) = stack.pop() {
                    if cancelled() { return None; }
                    if crate::folder_copy::reject_link(&from).is_err() || crate::folder_copy::reject_link(&to).is_err() { continue; }
                    let Ok(children) = fs::read_dir(from) else { continue };
                    for child in children.flatten() {
                        if cancelled() { return None; }
                        visited += 1;
                        if visited > crate::folder_copy::MAX_ITEMS { stack.clear(); break; }
                        let src = child.path();
                        let dst = to.join(child.file_name());
                        let Ok(old) = fs::symlink_metadata(&dst) else { continue };
                        let Ok(new) = fs::symlink_metadata(&src) else { continue };
                        if new.is_dir() && old.is_dir() { stack.push((src.clone(),dst.clone())); }
                        found.push(Conflict::review_paths(&src,&dst,Some(new),Some(old)));
                    }
                }
            }
        }
        (!cancelled()).then_some(found)
    }

    /// Restore validated, unmodified items without another network round trip.
    pub fn restore(&mut self, other: Self) {
        let mut seen: std::collections::HashSet<_> = self.sources.iter().cloned().collect();
        for item in other.sources {
            if seen.insert(item.clone()) {
                if other.folders.contains(&item) { self.folders.insert(item.clone()); }
                self.sources.push(item);
            }
        }
    }

    /// Return a subset of already checked items without probing a drive again.
    pub fn subset(&self, paths: &[PathBuf]) -> Self {
        let wanted: std::collections::HashSet<_> = paths.iter().collect();
        Self {
            sources: self.sources.iter().filter(|p| wanted.contains(*p)).cloned().collect(),
            folders: self.folders.iter().filter(|p| wanted.contains(*p)).cloned().collect(),
        }
    }

    /// Drops `paths` from the zone.
    pub fn remove(&mut self, paths: &[PathBuf]) {
        let removed: std::collections::HashSet<_> = paths.iter().collect();
        self.sources.retain(|source| !removed.contains(source));
        self.folders.retain(|source| !removed.contains(source));
    }

    pub fn copy_to_with_control(
        &mut self, target: &Path, control: &CopyControl
    ) -> Vec<(PathBuf, io::Result<Receipt>)> {
        self.transfer_with_optional_journal(Action::Copy, target, control, None, false)
    }

    fn transfer_with_optional_journal(
        &mut self, action: Action, target: &Path, control: &CopyControl,
        journal: Option<&crate::operation_journal::OperationJournal>,
        keep_both: bool,
    ) -> Vec<(PathBuf, io::Result<Receipt>)> {
        let mut results = Vec::new();
        let sources = std::mem::take(&mut self.sources);
        let mut queue = OperationQueue::default();
        let mut names = BatchNames::new(target, &sources);
        for source in &sources {
            if let Err(error) = control.check() {
                self.sources.push(source.clone());
                results.push((source.clone(), Err(error)));
                continue;
            }
            let (destination, _) = match names.allocate(target, source, keep_both, control) {
                Ok(pair) => pair,
                Err(error) => {
                    self.sources.push(source.clone());
                    results.push((source.clone(), Err(error)));
                    continue;
                }
            };
            match Plan::prepare(action, source, Some(&destination)) {
                Ok(plan) => queue.submit(plan),
                Err(error) => {
                    self.sources.push(source.clone());
                    results.push((source.clone(), Err(error)));
                }
            }
        }
        let finished = match journal {
            Some(journal) => queue.run_all_audited(control, journal),
            None => queue.run_all_with_control(control),
        };
        for (plan, result) in finished {
            if result.is_err() { self.sources.push(plan.source.clone()); }
            results.push((plan.source, result));
        }
        results
    }
}

// Two staged sources from different folders can have the same leaf.
// Reserve all original names before numbering so a duplicate of a.txt
// cannot take a later source's literal name "a (2).txt".
struct BatchNames {
    assigned: std::collections::HashSet<PathBuf>,
    reserved: std::collections::HashSet<PathBuf>,
    next_number: std::collections::HashMap<PathBuf, usize>,
}

impl BatchNames {
    fn new(target: &Path, sources: &[PathBuf]) -> Self {
        Self {
            assigned: Default::default(),
            reserved: sources.iter().map(|p| crate::path_utils::path_key(
                &target.join(p.file_name().unwrap_or_default()))).collect(),
            next_number: Default::default(),
        }
    }

    fn allocate(&mut self, target: &Path, source: &Path, keep_both: bool, control: &CopyControl) -> io::Result<(PathBuf, bool)> {
        let leaf = Path::new(source.file_name().unwrap_or_default());
        let original = target.join(leaf);
        let key = crate::path_utils::path_key(&original);
        if self.assigned.insert(key.clone()) && (!keep_both || fs::symlink_metadata(&original).is_err()) {
            return Ok((original, false));
        }
        let next = self.next_number.entry(key).or_insert(2);
        let numbered = numbered_destination(target, leaf, &self.reserved, next, Some(control))?;
        self.reserved.insert(crate::path_utils::path_key(&numbered));
        Ok((numbered, true))
    }
}

fn plan_new_only(action: Action, source: &Path, destination: &Path,
    approved: &std::collections::HashMap<&Path, &Conflict>,
    trusted: &std::collections::HashMap<PathBuf, SourceStamp>,
    published: &std::collections::HashMap<PathBuf, (u64, u64)>, control: &CopyControl,
    plans: &mut Vec<Plan>, skipped: &mut usize,
    ancestors: &mut Vec<(PathBuf, crate::browser::EntryOrigin)>, depth: usize) -> io::Result<()> {
    control.check()?;
    if depth > 128 || plans.len() >= crate::folder_copy::MAX_ITEMS {
        return Err(invalid("Слишком большая глубина или число объектов для объединения"));
    }
    let incoming = crate::folder_copy::checked_metadata(source)?;
    let existing = match fs::symlink_metadata(destination) {
        Ok(_) => crate::folder_copy::checked_metadata(destination)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mut plan = Plan::prepare(action, source, Some(destination))?;
            plan.merge_ancestors = ancestors.clone();
            plans.push(plan);
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    if !incoming.is_dir() || !existing.is_dir() {
        *skipped += 1;
        return Ok(());
    }
    let current = SourceStamp::read(&existing);
    let key = crate::path_utils::path_key(destination);
    let trusted_here = trusted.get(&key).is_some_and(|stamp| *stamp == current);
    if let Some(review) = approved.get(source) {
        let mut observed = Conflict::from_metadata(source, Some(incoming.clone()), Some(existing.clone()));
        // A reviewed destination directory may have changed its timestamp
        // through an earlier successful merge in this batch.
        if trusted_here && review.existing_origin == observed.existing_origin {
            observed.existing_modified = review.existing_modified;
        }
        if review.source_origin.is_none() || review.existing_origin.is_none() || !observed.matches_review(review) {
            return Err(io::Error::other("Состав папок изменился. Повторите проверку совпадений"));
        }
    } else if let Some(id) = published.get(&key) {
        let (observed, meta) = crate::undo_snapshot::identity(destination)?;
        if *id != observed || !meta.is_dir() || SourceStamp::read(&meta) != current {
            return Err(io::Error::other("Папка изменилась во время объединения"));
        }
    } else {
        *skipped += 1;
        return Ok(());
    }
    let source_key = crate::path_utils::canonical(source)?;
    let destination_key = crate::path_utils::canonical(destination)?;
    if crate::path_utils::same_path(&source_key, &destination_key)
        || crate::path_utils::is_inside(&source_key, &destination_key)
        || crate::path_utils::is_inside(&destination_key, &source_key) {
        return Err(invalid("Нельзя объединить папку с собой или вложенной папкой"));
    }
    let mut marker = Plan::prepare_inner(action, source, Some(destination), true)?;
    marker.merge_target = Some(crate::browser::EntryOrigin::read(&existing));
    marker.merge_ancestors = ancestors.clone();
    let ancestor_count = ancestors.len();
    ancestors.push((source.to_owned(), crate::browser::EntryOrigin::read(&incoming)));
    ancestors.push((destination.to_owned(), crate::browser::EntryOrigin::read(&existing)));
    let before = *skipped;
    for child in fs::read_dir(source)? {
        control.check()?;
        let child = child?;
        plan_new_only(action, &child.path(), &destination.join(child.file_name()),
            approved, trusted, published, control, plans, skipped, ancestors, depth + 1)?;
    }
    ancestors.truncate(ancestor_count);
    // Never remove a source directory containing skipped entries. Its
    // children that were moved successfully may still have their own markers.
    if *skipped == before { plans.push(marker); }
    Ok(())
}

/// Only explicit, reviewed folder pairs may merge. File replacement keeps
/// its ordinary snapshot, journal, recycle and undo checks.
fn plan_merge(action: Action, source: &Path, destination: &Path,
    approved: Option<&std::collections::HashMap<&Path, &Conflict>>,
    control: &CopyControl, plans: &mut Vec<Plan>, depth: usize) -> io::Result<()> {
    control.check()?;
    if depth > 128 || plans.len() >= crate::folder_copy::MAX_ITEMS {
        return Err(invalid("Слишком большая глубина или число объектов для объединения"));
    }
    let shown = approved.and_then(|rows| rows.get(source).copied());
    if let Some(review) = shown {
        let reviewed_metadata = |path: &Path| crate::folder_copy::checked_metadata(path).map_err(|err| {
            if err.kind() == io::ErrorKind::NotFound {
                io::Error::other("File changed since replace confirmation")
            } else { err }
        });
        let incoming = reviewed_metadata(source)?;
        let existing = reviewed_metadata(destination)?;
        if incoming.is_dir() && existing.is_dir() {
            if !matches!(action, Action::Copy | Action::Move)
                || crate::path_utils::same_path(source, destination)
                || crate::path_utils::is_inside(source, destination)
                || crate::path_utils::is_inside(destination, source) {
                return Err(invalid("Нельзя объединить папку с собой или вложенной папкой"));
            }
            if !Conflict::from_metadata(source,Some(incoming),Some(existing.clone())).matches_review(review) {
                return Err(invalid("Состав папок изменился. Повторите проверку совпадений"));
            }
            let mut marker = Plan::prepare_inner(action,source,Some(destination),true)?;
            marker.merge_target = Some(crate::browser::EntryOrigin::read(&existing));
            for child in fs::read_dir(source)? {
                let child = child?;
                plan_merge(action,&child.path(),&destination.join(child.file_name()),approved,control,plans,depth+1)?;
            }
            plans.push(marker);
            return Ok(());
        }
        if incoming.is_dir() || existing.is_dir() {
            return Err(invalid("Совпали имена файла и папки. Выберите «Сохранить оба»"));
        }
    }
    let plan = if approved.is_none() || shown.is_some() {
        Plan::prepare_replace(action,source,destination)?
    } else {
        Plan::prepare(action,source,Some(destination))?
    };
    if let Some(review) = shown {
        if !plan.replacement.as_ref().is_some_and(|guard| guard.matches_review(review)) {
            return Err(io::Error::other("File changed since replace confirmation"));
        }
    }
    plans.push(plan);
    Ok(())
}

/// `target/name`, or the first free "stem (N).ext" for N = 2, 3, …
/// `reserved` holds names already planned in the same batch.
pub fn free_destination(target: &Path, name: &Path, reserved: &[PathBuf]) -> PathBuf {
    let reserved = reserved.iter().map(|p| crate::path_utils::path_key(p)).collect();
    numbered_destination(target, name, &reserved, &mut 2, None).expect("no cancellation token")
}

fn numbered_destination(target: &Path, name: &Path,
    reserved: &std::collections::HashSet<PathBuf>, next: &mut usize, control: Option<&CopyControl>) -> io::Result<PathBuf> {
    let taken = |path: &Path| reserved.contains(&crate::path_utils::path_key(path))
        || fs::symlink_metadata(path).is_ok();
    let first = target.join(name);
    if *next == 2 && !taken(&first) { return Ok(first); }
    let stem = name.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let extension = name.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    loop {
        if let Some(control) = control { control.check()?; }
        let suffix = format!(" ({next})");
        *next = next.checked_add(1).expect("destination name counter exhausted");
        let mut base = stem.as_str();
        let mut ext = extension.as_str();
        let units = |text: &str| if cfg!(windows) { text.encode_utf16().count() } else { text.len() };
        while units(base) + suffix.len() + units(ext) > 255 {
            if let Some((end, _)) = base.char_indices().next_back().filter(|(i, _)| *i > 0) {
                base = &base[..end];
            } else if let Some((end, _)) = ext.char_indices().next_back() {
                ext = if end <= 1 { "" } else { &ext[..end] };
            } else { break; }
        }
        let candidate = target.join(format!("{base}{suffix}{ext}"));
        if !taken(&candidate) { return Ok(candidate); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_preserves_missing_paths_and_staged_directory_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("folder");
        let missing = temp.path().join("offline");
        fs::create_dir(&dir).unwrap();
        let inputs = vec![dir.clone(), missing.clone(), dir.clone()];
        assert!(DropZone::prepare_retry(inputs.clone(), || true).is_none());
        let (zone, failed) = DropZone::prepare_retry(inputs, || false).unwrap();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0, missing);
        assert_eq!(zone.items().len(), 1);
        fs::remove_dir(dir).unwrap();
        let staged = zone.subset(zone.items());
        assert!(staged.is_folder(&zone.items()[0]));
    }

    #[test]
    fn retry_a_failed_merged_leaf_after_new_siblings_appear() {
        for action in [Action::Copy, Action::Move] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("project");
            let nested = root.join("nested");
            let target = tmp.path().join("out");
            let out = target.join("project/nested");
            fs::create_dir_all(&nested).unwrap();
            fs::create_dir_all(&out).unwrap();
            for name in ["A", "B", "C"] { fs::write(nested.join(name), name).unwrap(); }
            fs::write(out.join("C"), b"keep").unwrap();
            let db = tmp.path().join("journal.db");
            let journal = crate::operation_journal::OperationJournal::open(&db).unwrap();
            // Refuse exactly one audit intent, after the whole tree has been planned.
            rusqlite::Connection::open(&db).unwrap().execute_batch(
                "CREATE TRIGGER refuse_b BEFORE INSERT ON operation_jobs
                 WHEN substr(NEW.source,-1) = 'B' BEGIN SELECT RAISE(ABORT,'offline'); END;"
            ).unwrap();
            let mut zone = DropZone::from_paths(&[root]).unwrap();
            let control = CopyControl::default();
            let reviewed = zone.conflict_details(&target, usize::MAX);
            let (results, skipped) = zone.transfer_new_only_audited(action, &target, &control, &journal, &reviewed);
            assert_eq!(skipped, 1);
            assert_eq!(results.iter().filter(|(_, r)| r.is_err()).count(), 1);
            assert_eq!(fs::read(out.join("A")).unwrap(), b"A");
            fs::write(out.join("A"), b"already copied").unwrap();
            fs::write(nested.join("D"), b"late").unwrap();
            rusqlite::Connection::open(&db).unwrap().execute_batch("DROP TRIGGER refuse_b;").unwrap();
            let steps = control.take_failed_steps();
            assert_eq!(steps.len(), 1);
            let FailedStep::Item { source, parent, folder: false } = steps.into_values().next().unwrap()
                else { panic!("expected just the failed file") };
            assert_eq!(parent, crate::path_utils::canonical(&out).unwrap());
            assert_eq!(source, crate::path_utils::canonical(&nested.join("B")).unwrap());
            let (mut retry, missing) = DropZone::prepare_retry(vec![source], || false).unwrap();
            assert!(missing.is_empty());
            let reviewed = retry.conflict_details(&parent, usize::MAX);
            let (done, skipped) = retry.transfer_new_only_audited(action, &parent,
                &CopyControl::default(), &journal, &reviewed);
            assert_eq!((done.len(), skipped), (1, 0));
            assert!(done[0].1.is_ok());
            assert_eq!(fs::read(out.join("A")).unwrap(), b"already copied");
            assert_eq!(fs::read(out.join("B")).unwrap(), b"B");
            assert_eq!(fs::read(out.join("C")).unwrap(), b"keep");
            assert!(!out.join("D").exists());
            assert_eq!(nested.join("B").exists(), action == Action::Copy);
            assert!(nested.join("C").exists() && nested.join("D").exists());
        }
    }

    #[test]
    fn new_only_merges_without_replacing_or_removing_skipped_entries() {
        for action in [Action::Copy, Action::Move] {
            let temp = tempfile::tempdir().unwrap();
            let source = temp.path().join("folder");
            let target = temp.path().join("out");
            fs::create_dir_all(source.join("nested")).unwrap();
            fs::create_dir_all(target.join("folder/nested")).unwrap();
            fs::write(source.join("nested/old"), b"incoming").unwrap();
            fs::write(source.join("nested/new"), b"new").unwrap();
            fs::write(target.join("folder/nested/old"), b"existing").unwrap();
            let journal = crate::operation_journal::OperationJournal::open(temp.path().join("audit")).unwrap();
            let mut zone = DropZone::default();
            zone.add(&source).unwrap();
            let reviewed = zone.conflict_details(&target, usize::MAX);
            let (results, skipped) = zone.transfer_new_only_audited(action, &target, &CopyControl::default(), &journal, &reviewed);
            assert_eq!(skipped, 1);
            assert_eq!(results.len(), 1);
            assert!(results.iter().all(|(_, result)| result.is_ok()), "{results:?}");
            assert_eq!(fs::read(target.join("folder/nested/old")).unwrap(), b"existing");
            assert_eq!(fs::read(target.join("folder/nested/new")).unwrap(), b"new");
            assert_eq!(fs::read(source.join("nested/old")).unwrap(), b"incoming");
            assert_eq!(source.join("nested/new").exists(), action == Action::Copy);
            assert_eq!(zone.items().len(), 1);
        }
    }

    #[test]
    fn new_only_duplicate_roots_merge_in_staging_order() {
        for action in [Action::Copy, Action::Move] {
            for reverse in [false, true] {
                for existing_root in [false, true] {
                    let temp = tempfile::tempdir().unwrap();
                    let a = temp.path().join("a/folder");
                    let b = temp.path().join("b/folder");
                    let target = temp.path().join("out");
                    fs::create_dir_all(a.join("nested/deep")).unwrap();
                    fs::create_dir_all(b.join("nested/deep")).unwrap();
                    fs::create_dir_all(&target).unwrap();
                    if existing_root { fs::create_dir(target.join("folder")).unwrap(); }
                    for (root, label) in [(&a, "a"), (&b, "b")] {
                        fs::write(root.join(format!("{label}.txt")), label).unwrap();
                        fs::write(root.join(format!("nested/{label}.txt")), label).unwrap();
                        fs::write(root.join(format!("nested/deep/{label}.txt")), label).unwrap();
                        fs::write(root.join("nested/deep/shared.txt"), label).unwrap();
                    }
                    let journal = crate::operation_journal::OperationJournal::open(temp.path().join("audit")).unwrap();
                    let mut zone = DropZone::default();
                    let (first, second) = if reverse { (&b, &a) } else { (&a, &b) };
                    zone.add(first).unwrap();
                    zone.add(second).unwrap();
                    let reviewed = zone.conflict_details(&target, usize::MAX);
                    let control = CopyControl::default();
                    let (results, skipped) = zone.transfer_new_only_audited(
                        action, &target, &control, &journal, &reviewed);
                    assert!(results.iter().all(|(_, result)| result.is_ok()), "{results:?}");
                    assert_eq!(skipped, 1, "{results:?}");
                    if action == Action::Copy {
                        assert_eq!(control.progress().batch_total_bytes, 7);
                        assert_eq!(control.progress().batch_bytes, 7, "{results:?}");
                    }
                    let out = target.join("folder");
                    for label in ["a", "b"] {
                        for relative in [format!("{label}.txt"), format!("nested/{label}.txt"), format!("nested/deep/{label}.txt")] {
                            assert_eq!(fs::read(out.join(relative)).unwrap(), label.as_bytes());
                        }
                    }
                    let first_label = if reverse { "b" } else { "a" };
                    assert_eq!(fs::read(out.join("nested/deep/shared.txt")).unwrap(), first_label.as_bytes());
                    assert!(second.join("nested/deep/shared.txt").exists());
                    assert_eq!(first.exists(), action == Action::Copy);
                    assert_eq!(zone.items(), &[crate::path_utils::canonical(second).unwrap()]);
                }
            }
        }
    }

    #[test]
    fn new_only_duplicate_roots_merge_existing_nested_directories() {
        for action in [Action::Copy, Action::Move] {
            for reverse in [false, true] {
                let temp = tempfile::tempdir().unwrap();
                let a = temp.path().join("a/folder");
                let b = temp.path().join("b/folder");
                let target = temp.path().join("out");
                for root in [&a, &b, &target.join("folder")] {
                    fs::create_dir_all(root.join("nested")).unwrap();
                }
                fs::write(a.join("nested/a"), b"a").unwrap();
                fs::write(b.join("nested/b"), b"b").unwrap();
                fs::write(a.join("nested/shared"), b"a").unwrap();
                fs::write(b.join("nested/shared"), b"b").unwrap();
                fs::write(target.join("folder/nested/existing"), b"existing").unwrap();
                let journal = crate::operation_journal::OperationJournal::open(temp.path().join("audit")).unwrap();
                let mut zone = DropZone::default();
                let (first, second) = if reverse { (&b, &a) } else { (&a, &b) };
                zone.add(first).unwrap();
                zone.add(second).unwrap();
                let reviewed = zone.conflict_details(&target, usize::MAX);
                let (results, skipped) = zone.transfer_new_only_audited(
                    action, &target, &CopyControl::default(), &journal, &reviewed);
                assert!(results.iter().all(|(_, result)| result.is_ok()), "{results:?}");
                assert_eq!(skipped, 1);
                let out = target.join("folder/nested");
                assert_eq!(fs::read(out.join("a")).unwrap(), b"a");
                assert_eq!(fs::read(out.join("b")).unwrap(), b"b");
                assert_eq!(fs::read(out.join("existing")).unwrap(), b"existing");
                assert_eq!(fs::read(out.join("shared")).unwrap(), if reverse { b"b" } else { b"a" });
                assert!(second.join("nested/shared").exists());
            }
        }
    }

    #[test]
    fn new_only_never_enters_unreviewed_directory() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("folder");
        let target = temp.path().join("out");
        fs::create_dir_all(source.join("nested")).unwrap();
        fs::create_dir_all(target.join("folder/nested")).unwrap();
        fs::write(source.join("nested/new"), b"new").unwrap();
        let journal = crate::operation_journal::OperationJournal::open(temp.path().join("audit")).unwrap();
        let mut zone = DropZone::default();
        zone.add(&source).unwrap();
        let mut reviewed = zone.conflict_details(&target, usize::MAX);
        reviewed.retain(|row| row.source.file_name() != Some(std::ffi::OsStr::new("nested")));
        let (results, skipped) = zone.transfer_new_only_audited(Action::Move, &target, &CopyControl::default(), &journal, &reviewed);
        assert_eq!(skipped, 1);
        assert!(results.is_empty());
        assert!(source.join("nested/new").exists());
        assert!(!target.join("folder/nested/new").exists());
    }

    #[test]
    fn new_only_rejects_changed_reviewed_directory() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("folder");
        let target = temp.path().join("out");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(target.join("folder")).unwrap();
        fs::write(source.join("new"), b"new").unwrap();
        let journal = crate::operation_journal::OperationJournal::open(temp.path().join("audit")).unwrap();
        let mut zone = DropZone::default();
        zone.add(&source).unwrap();
        let reviewed = zone.conflict_details(&target, usize::MAX);
        fs::rename(target.join("folder"), target.join("previous")).unwrap();
        fs::create_dir(target.join("folder")).unwrap();
        let (results, _) = zone.transfer_new_only_audited(Action::Copy, &target, &CopyControl::default(), &journal, &reviewed);
        assert!(results.iter().any(|(_, result)| result.is_err()));
        assert!(!target.join("folder/new").exists());
    }

    #[test]
    fn cancelled_batch_keeps_all_sources_and_does_not_queue_intents() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("out");
        fs::create_dir(&target).unwrap();
        let mut zone = DropZone::default();
        for index in 0..10 {
            let source = temp.path().join(format!("{index}.txt"));
            fs::write(&source, b"data").unwrap();
            zone.add(&source).unwrap();
        }
        let originals = zone.items().to_vec();
        let journal = crate::operation_journal::OperationJournal::open(temp.path().join("audit")).unwrap();
        let control = CopyControl::default();
        control.cancel();
        let results = zone.copy_to_audited(&target, &control, &journal);
        assert_eq!(results.len(), originals.len());
        assert!(results.iter().all(|(_, result)| result.as_ref().err().is_some_and(|e| e.kind() == io::ErrorKind::Interrupted)));
        assert_eq!(zone.items(), originals);
        assert!(journal.recent(100).unwrap().is_empty());
    }

    #[test]
    fn batch_numbering_reserves_literal_names_and_advances_per_name() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path();
        let mut sources: Vec<_> = (0..100).map(|n| PathBuf::from(format!("{n}/a.txt"))).collect();
        sources.push(PathBuf::from("other/a (2).txt"));
        let mut names = BatchNames::new(target, &sources);
        for (index, source) in sources.iter().take(100).enumerate() {
            let (destination, _) = names.allocate(target, source, true, &CopyControl::default()).unwrap();
            let expected = if index == 0 { "a.txt".to_owned() } else { format!("a ({}).txt", index + 2) };
            assert_eq!(destination, target.join(expected));
        }
        assert_eq!(names.allocate(target, &sources[100], true, &CopyControl::default()).unwrap().0, target.join("a (2).txt"));
    }

    #[test]
    fn prune_leaves_out_nested_items_and_moves_in_place() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("a");
        fs::create_dir_all(folder.join("inner")).unwrap();
        fs::write(folder.join("inner/x.txt"), b"x").unwrap();
        let target = temp.path().join("t");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("here.txt"), b"h").unwrap();
        let mut zone = DropZone::default();
        zone.add(&folder.join("inner/x.txt")).unwrap();
        zone.add(&folder).unwrap();
        zone.add(&target.join("here.txt")).unwrap();
        let target = crate::path_utils::canonical(&target).unwrap();
        let mut batch = zone.items().to_vec();
        batch.push(folder.clone());
        let stopped = DropZone::prepare_paths(&batch, || true).unwrap_err();
        assert_eq!(stopped.1.kind(), io::ErrorKind::Interrupted);
        assert!(DropZone::prepare_staging(&batch, || true).is_none());
        let (staged, error) = DropZone::prepare_staging(&batch, || false).unwrap();
        assert!(error.is_none());
        assert_eq!(staged.items(), zone.items());
        assert!(staged.is_folder(&zone.items()[1]));
        assert!(DropZone::prepare_staging(&[folder.clone(), temp.path().join("missing")], || false).is_none());
        let mut copying = DropZone::from_paths(&batch).unwrap();
        assert_eq!(copying.items(), zone.items());
        assert!(copying.scan_conflicts(&target, usize::MAX, || true).is_none());
        let mut restored = DropZone::default();
        restored.restore(copying.clone());
        restored.restore(copying.clone());
        assert_eq!(restored.items(), copying.items());
        assert!(restored.is_folder(&restored.items()[1]));
        let pruned = zone.prune_for(&target, true);
        assert_eq!(pruned.nested.len(), 1);
        assert!(pruned.nested[0].ends_with("x.txt"));
        assert_eq!(pruned.in_place.len(), 1);
        assert_eq!(zone.items().len(), 1);
        assert!(zone.is_folder(&zone.items()[0]));
        // A copy into the same folder keeps the file: it gets a numbered copy.
        let pruned = copying.prune_for(&target, false);
        assert!(pruned.in_place.is_empty());
        assert_eq!(copying.items().len(), 2);
    }

    #[test]
    fn numbered_copy_fits_the_component_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let name = format!("{}.txt", "a".repeat(251));
        let full = tmp.path().join(&name);
        let numbered = free_destination(tmp.path(), Path::new(&name), &[full]);
        assert_eq!(numbered, tmp.path().join(format!("{} (2).txt", "a".repeat(247))));
    }

    #[test]
    fn duplicate_batch_names_preserve_both_sources_and_literal_numbered_names() {
        for existing in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let out = tmp.path().join("out");
            fs::create_dir(&out).unwrap();
            let mut zone = DropZone::default();
            for (dir, name) in [("first","a.txt"), ("second","a.txt"), ("third","a (2).txt")] {
                let parent = tmp.path().join(dir);
                fs::create_dir(&parent).unwrap();
                let file = parent.join(name);
                fs::write(&file, dir).unwrap();
                zone.add(&file).unwrap();
            }
            let journal = crate::operation_journal::OperationJournal::open(tmp.path().join("audit")).unwrap();
            let control = CopyControl::default();
            let results = if existing {
                fs::write(out.join("a.txt"), "original").unwrap();
                let review = zone.conflict_details(&out, usize::MAX);
                zone.transfer_with_replacements(Action::Copy, &out, &control, &journal, Some(&review))
            } else {
                zone.copy_to_audited(&out, &control, &journal)
            };
            assert_eq!(results.len(), 3);
            assert!(results.iter().all(|(_, r)| r.is_ok()), "{results:?}");
            for (name, data) in [("a.txt","first"), ("a (2).txt","third"), ("a (3).txt","second")] {
                assert_eq!(fs::read_to_string(out.join(name)).unwrap(), data);
            }
            for (_, result) in results.into_iter().rev() { result.unwrap().undo().unwrap(); }
            if existing { assert_eq!(fs::read(out.join("a.txt")).unwrap(), b"original"); }
            assert_eq!(fs::read_dir(&out).unwrap().count(), usize::from(existing));
        }
    }

    #[test]
    fn reviewed_nested_file_replacement_survives_repeat_and_undo() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("app");
        let out = tmp.path().join("out");
        let dest = out.join("app");
        fs::create_dir_all(src.join("nested")).unwrap();
        fs::create_dir_all(dest.join("nested")).unwrap();
        let name = "nested/смета.txt";
        fs::write(src.join(name), b"new").unwrap();
        fs::write(dest.join(name), b"old").unwrap();
        let journal = crate::operation_journal::OperationJournal::open(tmp.path().join("audit")).unwrap();
        let mut undo = Vec::new();
        for _ in 0..2 {
            let mut zone = DropZone::default();
            zone.add(&src).unwrap();
            let review = zone.conflict_details(&out, usize::MAX);
            let control = CopyControl::default();
            let results = zone.transfer_with_replacements(Action::Copy, &out, &control, &journal, Some(&review));
            let progress = control.progress();
            assert_eq!((progress.processed, progress.total), (1, 1));
            assert_eq!((progress.batch_bytes, progress.batch_total_bytes), (3, 3));
            for (_, result) in results {
                let receipt = result.unwrap();
                if !receipt.merged_directory() { undo.push(receipt); }
            }
            assert_eq!(fs::read(dest.join(name)).unwrap(), b"new");
        }
        assert_eq!(undo.len(), 2);
        undo.pop().unwrap().undo().unwrap();
        assert_eq!(fs::read(dest.join(name)).unwrap(), b"new");
        undo.pop().unwrap().undo().unwrap();
        assert_eq!(fs::read(dest.join(name)).unwrap(), b"old");
    }

    #[test]
    fn reviewed_folder_merge_preserves_destination_and_supports_undo() {
        for action in [Action::Copy, Action::Move] {
            let tmp = tempfile::tempdir().unwrap();
            let src = tmp.path().join("app");
            let dest = tmp.path().join("out");
            let app = dest.join("app");
            fs::create_dir_all(src.join("nested")).unwrap();
            fs::create_dir_all(app.join("nested")).unwrap();
            fs::write(src.join("nested/new"), b"new").unwrap();
            fs::write(app.join("nested/keep"), b"keep").unwrap();
            let journal = crate::operation_journal::OperationJournal::open(tmp.path().join("audit")).unwrap();
            let mut zone = DropZone::default();
            zone.add(&src).unwrap();
            let review = zone.conflict_details(&dest,usize::MAX);
            let results = zone.transfer_with_replacements(action,&dest,&CopyControl::default(),&journal,Some(&review));
            assert!(results.iter().all(|(_,r)| r.is_ok()), "{results:?}");
            assert!(zone.items().is_empty());
            assert_eq!(src.exists(), action==Action::Copy);
            assert_eq!(fs::read(app.join("nested/new")).unwrap(), b"new");
            assert_eq!(fs::read(app.join("nested/keep")).unwrap(), b"keep");
            for (_,result) in results.into_iter().rev() {
                let receipt = result.unwrap();
                if receipt.can_undo() { receipt.undo().unwrap(); }
            }
            assert_eq!(fs::read(src.join("nested/new")).unwrap(), b"new");
            assert_eq!(fs::read(app.join("nested/keep")).unwrap(), b"keep");
            assert!(!app.join("nested/new").exists());
        }
    }

    #[test]
    fn changed_nested_collision_stops_merge_before_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("app");
        let dest = tmp.path().join("out");
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(dest.join("app")).unwrap();
        fs::write(src.join("file"), "new").unwrap();
        fs::write(src.join("other"), "other").unwrap();
        let occupied = dest.join("app/file");
        fs::write(&occupied, "old").unwrap();
        let journal = crate::operation_journal::OperationJournal::open(tmp.path().join("audit")).unwrap();
        let mut zone = DropZone::default();
        zone.add(&src).unwrap();
        let review = zone.conflict_details(&dest,usize::MAX);
        assert_eq!(review.len(), 2);
        fs::write(&occupied, "changed after review").unwrap();
        let results = zone.transfer_with_replacements(Action::Move,&dest,&CopyControl::default(),&journal,Some(&review));
        assert!(results[0].1.is_err());
        assert_eq!(fs::read(&occupied).unwrap(), b"changed after review");
        assert!(src.join("other").exists() && !dest.join("app/other").exists());
        assert_eq!(zone.items(), &[fs::canonicalize(src).unwrap()]);
    }

    #[test]
    fn replacement_only_targets_the_collisions_that_were_reviewed() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("target");
        fs::create_dir(&target).unwrap();
        let journal = crate::operation_journal::OperationJournal::open(temp.path().join("audit")).unwrap();
        let mut zone = DropZone::default();
        for index in 0..7 {
            let name = format!("{index}.txt");
            let source = temp.path().join(&name);
            fs::write(&source,"incoming").unwrap();
            zone.add(&source).unwrap();
            if index < 5 { fs::write(target.join(&name),"old").unwrap(); }
        }
        let reviewed = zone.conflict_details(&target,usize::MAX);
        assert!(reviewed.iter().all(|c| c.source_size.is_some()));
        assert_eq!(reviewed.len(),5);
        // 0 is unchanged, 1–4 changed (including the fifth, collapsed row),
        // 5 appeared late, 6 is a new file. Only 0 and 6 may be planned.
        fs::write(&reviewed[4].source,"edited incoming file after review").unwrap();
        for index in [1,2,3,5] {
            fs::write(target.join(format!("{index}.txt")),"someone else's edit").unwrap();
        }
        // Inspect preflight without performing any replacements.
        let approved: std::collections::HashMap<_, _> =
            reviewed.iter().map(|row| (row.source.as_path(), row)).collect();
        for source in zone.items() {
            let destination = target.join(source.file_name().unwrap());
            let mut plans = Vec::new();
            let result = plan_merge(Action::Copy, source, &destination, Some(&approved),
                &CopyControl::default(), &mut plans, 0);
            let name = source.file_name().unwrap().to_string_lossy();
            assert_eq!(result.is_ok(), name == "0.txt" || name == "6.txt", "{name}");
        }
        assert!(journal.recent(10).unwrap().is_empty());
        assert_eq!(zone.items().len(),7);
        assert_eq!(fs::read_to_string(target.join("0.txt")).unwrap(),"old");
        assert!(!target.join("6.txt").exists());
        assert_eq!(fs::read_to_string(target.join("4.txt")).unwrap(),"old");
    }

    #[test]
    fn conflict_details_compare_sizes_and_dates() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("new.txt");
        let target = temp.path().join("t");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("new.txt"), b"old").unwrap();
        fs::write(&source, b"newer text").unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        fs::File::options().write(true).open(target.join("new.txt")).unwrap().set_modified(old).unwrap();
        let mut zone = DropZone::default();
        zone.add(&source).unwrap();
        let details = zone.conflict_details(&target, 4);
        assert_eq!(details.len(), 1);
        assert_eq!(details[0].source_size, Some(10));
        assert_eq!(details[0].existing_size, Some(3));
        assert_eq!(details[0].incoming_newer(), Some(true));
    }

    #[test]
    fn audited_queue_reports_processed_items_and_current_path() {
        let temp = tempfile::tempdir().unwrap();
        let journal = crate::operation_journal::OperationJournal::open(temp.path().join("jobs.sqlite")).unwrap();
        let mut queue = OperationQueue::default();
        let mut last = PathBuf::new();
        for name in ["a", "b"] {
            let source = temp.path().join(name);
            let destination = temp.path().join(format!("copy-{name}"));
            fs::write(&source, b"data").unwrap();
            queue.submit(Plan::prepare(Action::Copy, &source, Some(&destination)).unwrap());
            last = source;
        }
        let control = CopyControl::default();
        assert!(queue.run_all_audited(&control, &journal).iter().all(|(_, r)| r.is_ok()));
        let progress = control.progress();
        assert_eq!(progress.processed, 2);
        assert_eq!(progress.total, 2);
        assert!(crate::path_utils::same_place(progress.source.as_ref().unwrap(), &last));
        assert_eq!(control.fraction(), Some(1.0));
    }

    #[test]
    fn batch_byte_progress_includes_completed_and_current_items() {
        let control = CopyControl::default();
        const MIB: u64 = 1 << 20;
        control.begin_batch(13);
        control.set_batch_total_bytes(5288 * MIB);
        for size in [2400, 2300] {
            control.set_total_bytes(size * MIB);
            control.add_copied_bytes(size * MIB);
            control.finish_item();
        }
        let between = control.progress();
        assert_eq!((between.item_bytes, between.item_total), (0, 0));
        control.set_total_bytes(588 * MIB);
        control.add_copied_bytes(441 * MIB);
        let third = control.progress();
        assert_eq!((third.processed, third.total), (2, 13));
        assert_eq!((third.item_bytes, third.item_total), (441 * MIB, 588 * MIB));
        assert_eq!(third.batch_bytes, 5141 * MIB);
        assert_eq!(third.batch_total_bytes, 5288 * MIB);
        assert_eq!(third.fraction(), Some(5141. / 5288.));
        assert_eq!(control.bytes_copied(), 5141 * MIB);
        control.begin_archive(Path::new("next.zip"), 100);
        control.add_copied_bytes(10);
        assert_eq!(control.progress().item_bytes, 10);
        assert_eq!(control.fraction(), Some(0.1));
    }

    #[test]
    fn repeated_mixed_batches_reset_progress_and_preserve_sources() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("данные");
        fs::create_dir(&src).unwrap();
        let single = temp.path().join("single");
        fs::write(&single, b"abc").unwrap();
        let control = CopyControl::default();
        let mut queue = OperationQueue::default();
        let mut total = 3u64;
        for round in 1..=4 {
            for i in 0..32 {
                let bytes = vec![i as u8; round * i];
                total += bytes.len() as u64;
                fs::write(src.join(format!("{round}-{i}")), bytes).unwrap();
            }
            let out = temp.path().join(format!("out-{round}"));
            let file = temp.path().join(format!("file-{round}"));
            queue.submit(Plan::prepare(Action::Copy, &src, Some(&out)).unwrap());
            queue.submit(Plan::prepare(Action::Copy, &single, Some(&file)).unwrap());
            let results = queue.run_all_with_control(&control);
            assert_eq!(results.len(), 2);
            for (_, result) in results { result.unwrap(); }
            let progress = control.progress();
            assert_eq!((progress.batch_bytes, progress.batch_total_bytes), (total, total));
            assert_eq!(fs::read(file).unwrap(), b"abc");
            assert_eq!(fs::read(&single).unwrap(), b"abc");
            for entry in fs::read_dir(&src).unwrap() {
                let entry = entry.unwrap();
                assert_eq!(fs::read(out.join(entry.file_name())).unwrap(), fs::read(entry.path()).unwrap());
            }
            assert_eq!(fs::read_dir(out).unwrap().count(), round * 32);
        }
    }

    #[test]
    fn mixed_file_and_folder_batch_has_one_cumulative_byte_total() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("folder");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("inside"), b"12345").unwrap();
        let file = temp.path().join("single");
        fs::write(&file, b"123").unwrap();
        let mut queue = OperationQueue::default();
        queue.submit(Plan::prepare(Action::Copy, &file, Some(&temp.path().join("copy-single"))).unwrap());
        queue.submit(Plan::prepare(Action::Copy, &dir, Some(&temp.path().join("copy-folder"))).unwrap());
        let control = CopyControl::default();
        assert!(queue.run_all_with_control(&control).iter().all(|(_, result)| result.is_ok()));
        let progress = control.progress();
        assert_eq!(progress.batch_bytes, 8);
        assert_eq!(progress.batch_total_bytes, 8);
        assert_eq!(progress.fraction(), Some(1.0));
    }

    #[test]
    fn fraction_weighs_finished_items_and_the_current_bytes() {
        let control = CopyControl::default();
        assert_eq!(control.fraction(), None);
        control.begin_batch(4);
        control.finish_item();
        control.item_start.store(control.bytes_copied(), Ordering::Relaxed);
        control.set_total_bytes(100);
        control.copied_bytes.fetch_add(50, Ordering::Relaxed);
        // One of four done, half of the second: 1.5 / 4.
        assert_eq!(control.fraction(), Some(0.375));
    }

    #[test]
    fn finishing_an_item_never_counts_its_bytes_twice() {
        let control = CopyControl::default();
        control.begin_batch(2);
        control.set_total_bytes(100);
        control.add_copied_bytes(100);
        assert_eq!(control.fraction(), Some(0.5));
        control.finish_item();
        assert_eq!(control.fraction(), Some(0.5));
        control.begin_batch(2);
        assert_eq!(control.fraction(), Some(0.0));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "set PAPKA_TEST_OTHER_VOLUME to a temporary folder on a second drive"]
    fn cross_drive_file_requires_verified_transfer() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir_in(std::env::var_os("PAPKA_TEST_OTHER_VOLUME").unwrap()).unwrap();
        let source = first.path().join("source.txt");
        let dest = second.path().join("dest.txt");
        fs::write(&source, b"original").unwrap();
        let error = safe_rename(&source, &dest).unwrap_err();
        assert!(is_cross_volume_error(&error), "{error}");
        assert_eq!(fs::read(source).unwrap(), b"original");
        assert!(!dest.exists());
    }

    #[test]
    fn cross_volume_fallback_requires_windows_error_17() {
        assert_eq!(super::is_cross_volume_error(&io::Error::from_raw_os_error(17)), cfg!(windows));
        for code in [5, 18, 32, 80, 183] {
            assert!(!super::is_cross_volume_error(&io::Error::from_raw_os_error(code)));
        }
    }
    #[test]
    fn recycle_undo_requires_executor_lock_and_a_valid_journal_then_can_retry() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("report.txt");
        fs::write(&path, b"original").unwrap();
        let receipt = Plan::prepare(Action::Recycle, &path, None).unwrap().execute().unwrap();
        assert!(receipt.can_undo());
        let db = temp.path().join("jobs.sqlite");
        let journal = crate::operation_journal::OperationJournal::open(&db).unwrap();
        let other_window = crate::operation_journal::OperationJournal::open(&db).unwrap();
        let guard = other_window.lock_executor().unwrap();
        let queue = OperationQueue::default();
        assert!(queue.undo_completed_audited(&receipt, &journal).is_err());
        assert!(!path.exists());
        drop(guard);
        fs::write(&db, b"corrupt sqlite").unwrap();
        assert!(queue.undo_completed_audited(&receipt, &journal).is_err());
        assert!(!path.exists());
        fs::remove_file(&db).unwrap();
        let journal = crate::operation_journal::OperationJournal::open(&db).unwrap();
        let outcome = queue.undo_completed_audited(&receipt, &journal).unwrap();
        assert!(crate::path_utils::same_place(outcome.restored_path.as_ref().unwrap(), &path));
        assert_eq!(fs::read(&path).unwrap(), b"original");
        let conn = rusqlite::Connection::open(db).unwrap();
        let (action, status, source, destination): (String, String, String, String) = conn.query_row(
            "SELECT action,status,source,destination FROM operation_jobs ORDER BY id DESC LIMIT 1", [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        ).unwrap();
        assert_eq!(action, "undo_recycle");
        assert_eq!(status, "done");
        assert!(crate::path_utils::same_place(Path::new(&destination), &receipt.source));
        assert!(!source.is_empty());
    }

    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn copied_folder_undo_refuses_new_children() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let target = temp.path().join("copy");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("file.txt"), b"original").unwrap();
        let receipt = Plan::prepare(Action::Copy, &source, Some(&target)).unwrap().execute().unwrap();
        fs::write(target.join("new work.txt"), b"preserve").unwrap();
        assert!(receipt.undo().is_err());
        assert_eq!(fs::read(target.join("new work.txt")).unwrap(), b"preserve");
    }

    #[test]
    fn unchanged_copy_can_be_undone_through_audited_queue() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("source.txt");
        let dst = temp.path().join("copy.txt");
        fs::write(&src, b"original").unwrap();
        let journal = crate::operation_journal::OperationJournal::open(temp.path().join("jobs.sqlite")).unwrap();
        let mut queue = OperationQueue::default();
        queue.submit(Plan::prepare(Action::Copy, &src, Some(&dst)).unwrap());
        let receipt = queue.run_all_audited(&CopyControl::default(), &journal).remove(0).1.unwrap();
        OperationQueue::default().undo_completed_audited(&receipt, &journal).unwrap();
        assert!(!dst.exists());
        assert_eq!(fs::read(src).unwrap(), b"original");
    }

    #[test]
    fn undo_copy_refuses_external_edit() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("source.txt");
        let dst = temp.path().join("copy.txt");
        fs::write(&src, b"original").unwrap();
        let receipt = Plan::prepare(Action::Copy, &src, Some(&dst)).unwrap().execute().unwrap();
        fs::write(&dst, b"new work must survive").unwrap();
        assert!(receipt.undo().is_err());
        assert_eq!(fs::read(dst).unwrap(), b"new work must survive");
    }

    #[test]
    fn unchanged_new_folder_can_be_undone() {
        let temp = tempfile::tempdir().unwrap();
        let dst = temp.path().join("new folder");
        let receipt = Plan::prepare(Action::CreateFolder, temp.path(), Some(&dst)).unwrap().execute().unwrap();
        receipt.undo().unwrap();
        assert!(!dst.exists());
    }

    #[test]
    fn undo_new_folder_refuses_new_children() {
        let temp = tempfile::tempdir().unwrap();
        let dst = temp.path().join("new folder");
        let receipt = Plan::prepare(Action::CreateFolder, temp.path(), Some(&dst)).unwrap().execute().unwrap();
        fs::write(dst.join("new document.txt"), b"new work").unwrap();
        assert!(receipt.undo().is_err());
        assert_eq!(fs::read(dst.join("new document.txt")).unwrap(), b"new work");
    }

    #[test]
    fn recycle_receipt_restores_exact_original_not_newest_path() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("report.txt");
        fs::write(&src, b"old report").unwrap();
        let original = Plan::prepare(Action::Recycle, &src, None).unwrap().execute().unwrap();
        fs::write(&src, b"new report").unwrap();
        let newer = Plan::prepare(Action::Recycle, &src, None).unwrap().execute().unwrap();
        original.undo().unwrap();
        assert_eq!(fs::read(&src).unwrap(), b"old report");
        fs::remove_file(&src).unwrap();
        newer.undo().unwrap();
        assert_eq!(fs::read(&src).unwrap(), b"new report");
    }

    #[test]
    fn zone_remembers_which_items_are_folders() {
        let dir = tempfile::tempdir().unwrap();
        let (folder, file) = (dir.path().join("d"), dir.path().join("f.txt"));
        fs::create_dir(&folder).unwrap();
        fs::write(&file, b"x").unwrap();
        let mut zone = DropZone::default();
        zone.add(&folder).unwrap();
        zone.add(&file).unwrap();
        assert!(zone.is_folder(&zone.items()[0]));
        assert!(!zone.is_folder(&zone.items()[1]));
        zone.clear();
        assert!(!zone.is_folder(&crate::path_utils::canonical(&folder).unwrap()));
    }

    #[test]
    fn zone_reports_and_drops_conflicts() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("src");
        let target = tmp.path().join("dst");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(&target).unwrap();
        fs::write(source.join("a.txt"), b"a").unwrap();
        fs::write(source.join("b.txt"), b"b").unwrap();
        fs::write(target.join("a.txt"), b"old").unwrap();
        let mut zone = DropZone::default();
        zone.add(&source.join("a.txt")).unwrap();
        zone.add(&source.join("b.txt")).unwrap();
        let conflicts = zone.conflicts_in(&target);
        assert_eq!(conflicts.len(), 1);
        assert!(conflicts[0].ends_with("a.txt"));
        zone.remove(&conflicts);
        assert_eq!(zone.items().len(), 1);
        assert!(zone.items()[0].ends_with("b.txt"));
    }

    #[test]
    fn free_destination_numbers_copies() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("отчёт.pdf"), b"1").unwrap();
        fs::write(tmp.path().join("отчёт (2).pdf"), b"2").unwrap();
        assert_eq!(free_destination(tmp.path(), Path::new("отчёт.pdf"), &[]), tmp.path().join("отчёт (3).pdf"));
        assert_eq!(free_destination(tmp.path(), Path::new("новый.txt"), &[]), tmp.path().join("новый.txt"));
        let reserved = vec![tmp.path().join("отчёт (3).pdf")];
        assert_eq!(free_destination(tmp.path(), Path::new("отчёт.pdf"), &reserved), tmp.path().join("отчёт (4).pdf"));
        fs::create_dir(tmp.path().join("Папка")).unwrap();
        assert_eq!(free_destination(tmp.path(), Path::new("Папка"), &[]), tmp.path().join("Папка (2)"));
    }

    #[test]
    fn new_directory_is_queued_and_never_overwrites() {
        let temp = tempfile::tempdir().unwrap();
        let new_folder = temp.path().join("Проект_01");
        let plan = Plan::prepare(Action::CreateFolder, temp.path(), Some(&new_folder)).unwrap();
        let mut queue = OperationQueue::default();
        queue.submit(plan);
        assert!(queue.run_all()[0].1.is_ok());
        assert!(new_folder.is_dir());
        assert!(Plan::prepare(Action::CreateFolder, temp.path(), Some(&new_folder)).is_err());
    }

    #[test]
    fn new_document_keeps_template_bytes_and_never_replaces() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("new.docx");
        let data: Arc<[u8]> = Arc::from([1, 2, 3, 255]);
        let plan = Plan::prepare_new_document(temp.path(), &file, data.clone()).unwrap();
        let receipt = plan.execute().unwrap();
        assert_eq!(fs::read(&file).unwrap(), &*data);
        assert!(receipt.can_undo());
        assert!(Plan::prepare_new_document(temp.path(), &file, data).is_err());
    }

    #[test]
    fn new_file_is_created_empty_and_undone_while_unchanged() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("Новый документ.txt");
        let receipt = Plan::prepare(Action::CreateFile, temp.path(), Some(&file)).unwrap().execute().unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"");
        assert!(receipt.can_undo());
        assert!(Plan::prepare(Action::CreateFile, temp.path(), Some(&file)).is_err());
        fs::write(&file, b"typed").unwrap();
        assert!(receipt.undo().is_err());
        assert!(file.exists());
        assert!(validate_leaf_name("CON.txt").is_err());
        assert!(validate_leaf_name("bad/name").is_err());
        assert!(validate_leaf_name("bad\\\\name").is_err());
        assert!(validate_leaf_name("Новая папка").is_ok());
    }

    #[test]
    fn copy_never_overwrites_existing_file() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        fs::write(&a, b"source").unwrap();
        fs::write(&b, b"existing").unwrap();
        assert!(Plan::prepare(Action::Copy, &a, Some(&b)).is_err());
        assert_eq!(fs::read(&b).unwrap(), b"existing");
    }
    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn move_and_undo() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        fs::write(&a, b"content").unwrap();
        let receipt = Plan::prepare(Action::Move, &a, Some(&b)).unwrap().execute().unwrap();
        assert!(b.exists());
        OperationQueue::default().undo_completed(&receipt).unwrap();
        assert!(a.exists());
        assert!(!b.exists());
    }
    #[test]
    fn cannot_move_directory_into_itself() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("d")).unwrap();
        fs::create_dir(tmp.path().join("d").join("sub")).unwrap();
        assert!(Plan::prepare(Action::Move, &tmp.path().join("d"), Some(&tmp.path().join("d").join("sub").join("nested"))).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn symlink_source_is_rejected_before_canonicalization() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let original = tmp.path().join("original");
        let link = tmp.path().join("link");
        fs::write(&original, b"preserve").unwrap();
        symlink(&original, &link).unwrap();
        assert!(Plan::prepare(Action::Recycle, &link, None).is_err());
        assert_eq!(fs::read(&original).unwrap(), b"preserve");
    }

    #[test]
    fn copying_can_be_cancelled_before_publishing() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("source.bin");
        let dst = temp.path().join("destination.bin");
        fs::write(&src, vec![42; 1024]).unwrap();
        let plan = Plan::prepare(Action::Copy, &src, Some(&dst)).unwrap();
        let control = CopyControl::default();
        control.cancel();
        assert!(plan.execute_with_control(&control).is_err());
        assert!(!dst.exists());
        assert!(src.exists());
    }

    #[test]
    fn copy_creates_complete_file_with_original_modified_time() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("original.bin");
        let dest = tmp.path().join("copied.bin");
        fs::write(&source, b"full original contents").unwrap();
        let time = fs::metadata(&source).unwrap().modified().unwrap();
        let receipt = Plan::prepare(Action::Copy, &source, Some(&dest))
            .unwrap().execute().unwrap();
        assert_eq!(receipt.action, Action::Copy);
        assert_eq!(fs::read(&dest).unwrap(), b"full original contents");
        assert_eq!(fs::metadata(&dest).unwrap().modified().unwrap(), time);
        let left = fs::read_dir(tmp.path()).unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
            .collect::<Vec<_>>();
        assert_eq!(left.len(), 2, "No temporary copies should be left behind");
    }

    #[test]
    fn copy_collision_at_publish_time_leaves_existing_destination_intact() {
        // The real copy is atomically published by persist_noclobber; this
        // test verifies that the same primitive refuses to replace a file.
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("owned.txt");
        fs::write(&dest, b"keep me").unwrap();
        let mut staging = Builder::new().prefix(".filemanager-copy-")
            .suffix(".fm-partial").tempfile_in(tmp.path()).unwrap();
        staging.as_file_mut().write_all(b"new text").unwrap();
        assert!(staging.persist_noclobber(&dest).is_err());
        assert_eq!(fs::read(dest).unwrap(), b"keep me");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn undo_refuses_target_modified_after_rename() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("first.txt");
        let target = temp.path().join("second.txt");
        fs::write(&source, b"before").unwrap();
        let receipt = Plan::prepare(Action::Rename, &source, Some(&target))
            .unwrap().execute().unwrap();
        fs::write(&target, b"modified content with different length").unwrap();
        let queue = OperationQueue::default();
        assert!(queue.undo_completed(&receipt).is_err());
        assert!(!source.exists());
        assert!(target.exists());
    }

    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn audited_undo_records_reversal_without_replaying_or_overwriting() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("old.txt");
        let dest = temp.path().join("new.txt");
        fs::write(&src, b"original").unwrap();
        let journal = crate::operation_journal::OperationJournal::open(
            temp.path().join("operation-queue.sqlite3")
        ).unwrap();
        let mut queue = OperationQueue::default();
        queue.submit(Plan::prepare(Action::Rename, &src, Some(&dest)).unwrap());
        let receipt = queue.run_all_audited(&CopyControl::default(), &journal)
            .remove(0).1.unwrap();
        assert!(dest.exists());
        OperationQueue::default().undo_completed_audited(&receipt, &journal).unwrap();
        assert!(src.exists());
        assert!(!dest.exists());
        assert!(journal.unresolved(10).unwrap().is_empty());
    }

    #[test]
    fn competing_audited_executor_refuses_mutation_until_lock_is_released() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("jobs.sqlite3");
        let journal = crate::operation_journal::OperationJournal::open(&db).unwrap();
        let second_window = crate::operation_journal::OperationJournal::open(&db).unwrap();
        let src = tmp.path().join("document.txt");
        let dst = tmp.path().join("copy.txt");
        fs::write(&src, b"keep original").unwrap();

        // Simulate a running operation in another window or process.
        let first_guard = journal.lock_executor().unwrap();
        let mut queue = OperationQueue::default();
        queue.submit(Plan::prepare(Action::Copy, &src, Some(&dst)).unwrap());
        let blocked = queue.run_all_audited(&CopyControl::default(), &second_window);
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].1.as_ref().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        assert!(!dst.exists(), "No filesystem changes while another executor is active");
        assert_eq!(fs::read(&src).unwrap(), b"keep original");
        drop(first_guard);

        // A fresh user action may be submitted after a lock is released;
        // interrupted jobs are never silently replayed.
        let mut next_queue = OperationQueue::default();
        next_queue.submit(Plan::prepare(Action::Copy, &src, Some(&dst)).unwrap());
        assert!(next_queue.run_all_audited(&CopyControl::default(), &second_window)[0].1.is_ok());
        assert_eq!(fs::read(dst).unwrap(), b"keep original");
    }

    #[test]
    fn journal_failure_never_starts_file_mutation() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("a.txt");
        let destination = temp.path().join("b.txt");
        fs::write(&source, b"must stay untouched").unwrap();
        let db = temp.path().join("audit.sqlite");
        let journal = crate::operation_journal::OperationJournal::open(&db).unwrap();
        // Simulate corrupt SQLite storage before the operation begins.
        fs::remove_file(&db).unwrap();
        fs::write(&db, b"not a sqlite database").unwrap();
        let mut queue = OperationQueue::default();
        queue.submit(Plan::prepare(Action::Copy, &source, Some(&destination)).unwrap());
        let outcome = queue.run_all_audited(&CopyControl::default(), &journal);
        assert!(outcome[0].1.is_err());
        assert_eq!(fs::read(&source).unwrap(), b"must stay untouched");
        assert!(!destination.exists());
    }

    #[test]
    fn audited_queue_records_copy_and_writes_no_previous_versions() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.txt");
        let dest = temp.path().join("copy.txt");
        fs::write(&source, b"recorded bytes").unwrap();
        let journal_path = temp.path().join("audit.sqlite");
        let journal = crate::operation_journal::OperationJournal::open(&journal_path).unwrap();
        let plan = Plan::prepare(Action::Copy, &source, Some(&dest)).unwrap();
        let mut queue = OperationQueue::default();
        queue.submit(plan);
        assert!(queue.run_all_audited(&CopyControl::default(), &journal)[0].1.is_ok());
        assert_eq!(fs::read(&dest).unwrap(), b"recorded bytes");
        assert_eq!(journal.mark_interrupted().unwrap(), 0);
    }

    #[test]
    fn changed_directory_cannot_be_approved_from_an_old_row() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("РД");
        fs::create_dir(&path).unwrap();
        let mut listed = crate::browser::scan_directory(root.path(), 8).unwrap().entries.remove(0);
        assert!(Plan::prepare_listed_removal(&listed).unwrap().is_some());
        listed.modified = Some(std::time::UNIX_EPOCH);
        assert!(Plan::prepare_listed_removal(&listed).unwrap().is_none());
        assert!(Plan::prepare_listed_rename(&listed, &root.path().join("new")).unwrap().is_none());
    }

    #[test]
    fn delete_preflight_is_bound_to_the_selected_row() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("A.dwg");
        fs::write(&path, "original").unwrap();
        let listed = crate::browser::scan_directory(dir.path(), 2).unwrap().entries.remove(0);
        let initial = Plan::prepare_listed_removal(&listed).unwrap().unwrap();
        assert!(matches!(initial.action, Action::Delete | Action::Recycle));
        let mut stale = listed.clone();
        stale.modified = None;
        assert!(listed.modified.is_some());
        assert!(Plan::prepare_listed_removal(&stale).unwrap().is_none());
        fs::write(&path, "different contents").unwrap();
        assert!(Plan::prepare_listed_removal(&listed).unwrap().is_none());
        assert_eq!(fs::read_to_string(&path).unwrap(), "different contents");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn inline_rename_preflight_rejects_a_change_since_the_listing() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("Ведомость.dwg");
        let dest = tmp.path().join("Архив.dwg");
        fs::write(&path,"old").unwrap();
        let listed = crate::browser::scan_directory(tmp.path(),10).unwrap().entries.remove(0);
        assert!(Plan::prepare_listed_rename(&listed,&dest).unwrap().is_some());
        // Simulate a same-size edit without relying on filesystem time granularity.
        let mut older = listed.clone();
        older.modified = Some(std::time::UNIX_EPOCH);
        assert!(Plan::prepare_listed_rename(&older,&dest).unwrap().is_none());
        fs::write(&path,"replacement").unwrap();
        assert!(Plan::prepare_listed_rename(&listed,&dest).unwrap().is_none());
        fs::rename(&path,tmp.path().join("second.dwg")).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(Plan::prepare_listed_rename(&listed,&dest).unwrap().is_none());
        let now = crate::browser::scan_directory(tmp.path(),10).unwrap();
        let folder = now.entries.iter().find(|e| e.is_directory).unwrap();
        assert!(Plan::prepare_listed_rename(folder,&dest).unwrap().is_some());
        assert!(path.is_dir() && !dest.exists());
    }

    #[test]
    fn queue_refuses_source_replaced_after_preparation() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source.txt");
        let dest = tmp.path().join("dest.txt");
        fs::write(&source, b"old contents").unwrap();
        let original_plan = Plan::prepare(Action::Copy, &source, Some(&dest)).unwrap();

        fs::remove_file(&source).unwrap();
        fs::write(&source, b"replacement with different length").unwrap();

        let mut queue = OperationQueue::default();
        queue.submit(original_plan);
        let results = queue.run_all();
        assert!(results[0].1.is_err());
        assert!(!dest.exists());
        assert_eq!(fs::read(source).unwrap(), b"replacement with different length");
    }

    #[test]
    fn queued_recycle_rejects_changed_source() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("disposable.txt");
        fs::write(&source, b"before").unwrap();
        let queued = Plan::prepare(Action::Recycle, &source, None).unwrap();
        fs::write(&source, b"new content to protect").unwrap();
        let mut queue = OperationQueue::default();
        queue.submit(queued);
        assert!(queue.run_all()[0].1.is_err());
        assert!(source.exists());
    }

    #[test]
    fn collision_between_preparation_and_execution_is_safe() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("source.txt");
        let dst = tmp.path().join("destination.txt");
        fs::write(&src, b"original contents").unwrap();
        let mut queue = OperationQueue::default();
        queue.submit(Plan::prepare(Action::Copy, &src, Some(&dst)).unwrap());
        // An external program creates the destination after our preflight.
        fs::write(&dst, b"another user's file").unwrap();
        let result = queue.run_all();
        assert!(result[0].1.is_err());
        assert_eq!(fs::read(&dst).unwrap(), b"another user's file");
        assert_eq!(fs::read(&src).unwrap(), b"original contents");
    }

    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn move_never_replaces_destination_created_after_preflight() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("a.txt");
        let dst = tmp.path().join("b.txt");
        fs::write(&src, b"original").unwrap();
        let mut queue = OperationQueue::default();
        queue.submit(Plan::prepare(Action::Move, &src, Some(&dst)).unwrap());
        fs::write(&dst, b"existing").unwrap();
        let result = queue.run_all();
        assert!(result[0].1.is_err());
        assert_eq!(fs::read(&dst).unwrap(), b"existing");
        assert_eq!(fs::read(&src).unwrap(), b"original");
    }

    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn drop_zone_move_is_audited_and_one_item_can_be_undone() {
        let tmp = tempfile::tempdir().unwrap();
        let source_dir = tmp.path().join("source");
        let target_dir = tmp.path().join("target");
        fs::create_dir(&source_dir).unwrap();
        fs::create_dir(&target_dir).unwrap();
        let original = source_dir.join("project.txt");
        let target = target_dir.join("project.txt");
        fs::write(&original, b"preserve this document").unwrap();
        let journal = crate::operation_journal::OperationJournal::open(
            tmp.path().join("jobs.sqlite3")
        ).unwrap();
        let mut zone = DropZone::default();
        zone.add(&original).unwrap();

        let mut outcomes = zone.move_to_audited(&target_dir, &CopyControl::default(), &journal);
        let receipt = outcomes.remove(0).1.unwrap();
        assert_eq!(receipt.action, Action::Move);
        assert_eq!(fs::read(&target).unwrap(), b"preserve this document");
        assert!(!original.exists());
        assert!(zone.items().is_empty());
        assert!(journal.unresolved(10).unwrap().is_empty());

        OperationQueue::default().undo_completed_audited(&receipt, &journal).unwrap();
        assert_eq!(fs::read(&original).unwrap(), b"preserve this document");
        assert!(!target.exists());
        assert!(journal.unresolved(10).unwrap().is_empty());
    }

    #[test]
    fn staged_move_collision_preserves_both_files_and_keeps_failed_item() {
        let tmp = tempfile::tempdir().unwrap();
        let source_dir = tmp.path().join("source");
        let target_dir = tmp.path().join("target");
        fs::create_dir(&source_dir).unwrap();
        fs::create_dir(&target_dir).unwrap();
        let original = source_dir.join("same.txt");
        let target = target_dir.join("same.txt");
        fs::write(&original, b"original").unwrap();
        fs::write(&target, b"do not overwrite").unwrap();
        let journal = crate::operation_journal::OperationJournal::open(
            tmp.path().join("jobs.sqlite3")
        ).unwrap();
        let mut zone = DropZone::default();
        zone.add(&original).unwrap();
        let result = zone.move_to_audited(&target_dir, &CopyControl::default(), &journal);
        assert!(result[0].1.is_err());
        assert_eq!(fs::read(&original).unwrap(), b"original");
        assert_eq!(fs::read(&target).unwrap(), b"do not overwrite");
        assert_eq!(zone.items(), &[fs::canonicalize(&original).unwrap()]);
    }

    #[test]
    fn staged_move_refuses_to_run_without_writable_journal() {
        let tmp = tempfile::tempdir().unwrap();
        let original = tmp.path().join("source.txt");
        let target_dir = tmp.path().join("target");
        fs::create_dir(&target_dir).unwrap();
        fs::write(&original, b"safe").unwrap();
        let db = tmp.path().join("jobs.sqlite3");
        let journal = crate::operation_journal::OperationJournal::open(&db).unwrap();
        fs::remove_file(&db).unwrap();
        fs::write(&db, b"invalid sqlite bytes").unwrap();
        let mut zone = DropZone::default();
        zone.add(&original).unwrap();
        let results = zone.move_to_audited(&target_dir, &CopyControl::default(), &journal);
        assert!(results[0].1.is_err());
        assert_eq!(fs::read(&original).unwrap(), b"safe");
        assert!(!target_dir.join("source.txt").exists());
        assert_eq!(zone.items().len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn drop_zone_refuses_symlinks_without_following_the_target() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let original = tmp.path().join("real.txt");
        let link = tmp.path().join("shortcut.txt");
        fs::write(&original, b"important").unwrap();
        symlink(&original, &link).unwrap();

        let mut zone = DropZone::default();
        assert!(zone.add(&link).is_err());
        assert!(zone.items().is_empty());
        assert_eq!(fs::read(original).unwrap(), b"important");
    }

    #[test]
    fn copy_source_handle_must_match_original_preflight_stamp() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source.txt");
        let destination = tmp.path().join("destination.txt");
        fs::write(&source, b"initial contents").unwrap();
        let original = Plan::prepare(Action::Copy, &source, Some(&destination)).unwrap();
        fs::write(&source, b"external edit with new size").unwrap();
        let opened = fs::File::open(&source).unwrap();
        assert_ne!(SourceStamp::read(&opened.metadata().unwrap()), original.stamp);
        assert!(original.execute().is_err());
        assert!(!destination.exists());
    }

    #[test]
    fn drop_zone_does_not_erase_on_copy_error() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a");
        fs::write(&path, b"a").unwrap();
        let mut zone = DropZone::default();
        zone.add(&path).unwrap();
        let results = zone.copy_to(tmp.path());
        assert!(results[0].1.is_err());
        assert_eq!(zone.items().len(), 1);
    }

    #[test]
    fn drop_zone_partial_copy_failure_preserves_sources_and_successful_output() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("target");
        fs::create_dir(&target).unwrap();
        let blocked = tmp.path().join("blocked.txt");
        let copied = tmp.path().join("copied.txt");
        fs::write(&blocked, b"source blocked").unwrap();
        fs::write(&copied, b"copy me").unwrap();
        fs::write(target.join("blocked.txt"), b"keep existing").unwrap();

        let mut zone = DropZone::default();
        zone.add(&blocked).unwrap();
        zone.add(&copied).unwrap();
        // DropZone stores canonical source names (verbatim paths on Windows).
        let blocked = fs::canonicalize(blocked).unwrap();
        let copied = fs::canonicalize(copied).unwrap();
        let results = zone.copy_to(&target);

        assert_eq!(results.len(), 2);
        assert!(results.iter().find(|(path, _)| path == &blocked).unwrap().1.is_err());
        assert!(results.iter().find(|(path, _)| path == &copied).unwrap().1.is_ok());
        assert_eq!(fs::read(target.join("blocked.txt")).unwrap(), b"keep existing");
        assert_eq!(fs::read(target.join("copied.txt")).unwrap(), b"copy me");
        assert_eq!(zone.items(), std::slice::from_ref(&blocked));
        assert_eq!(fs::read(&blocked).unwrap(), b"source blocked");
        assert_eq!(fs::read(&copied).unwrap(), b"copy me");

        // Resolve the conflict without overwriting the existing destination.
        fs::rename(target.join("blocked.txt"), target.join("kept.txt")).unwrap();
        let retry = zone.copy_to(&target);
        assert_eq!(retry.len(), 1);
        assert_eq!(retry[0].0, blocked);
        assert!(retry[0].1.is_ok());
        assert!(zone.items().is_empty());
        assert_eq!(fs::read(target.join("blocked.txt")).unwrap(), b"source blocked");
        assert_eq!(fs::read(target.join("kept.txt")).unwrap(), b"keep existing");
        assert_eq!(fs::read(target.join("copied.txt")).unwrap(), b"copy me");
    }

    #[test]
    fn permanent_delete_removes_files_and_folders_without_undo() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("report.docx");
        let folder = tmp.path().join("old");
        fs::write(&file, b"x").unwrap();
        fs::create_dir_all(folder.join("inner")).unwrap();
        fs::write(folder.join("inner/a.txt"), b"a").unwrap();
        for path in [&file, &folder] {
            let receipt = Plan::prepare(Action::Delete, path, None).unwrap().execute().unwrap();
            assert!(!path.exists());
            assert!(!receipt.can_undo());
        }
        assert!(Plan::prepare(Action::Delete, &file, Some(&folder)).is_err());
    }

    #[test]
    fn permanent_delete_refuses_a_file_changed_after_confirmation() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("report.docx");
        fs::write(&file, b"x").unwrap();
        let plan = Plan::prepare(Action::Delete, &file, None).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&file, b"changed content").unwrap();
        assert!(plan.execute().is_err());
        assert!(file.exists());
    }

    #[test]
    fn pause_holds_the_copy_until_resumed_or_cancelled() {
        let control = std::sync::Arc::new(CopyControl::default());
        control.set_paused(true);
        let worker = std::sync::Arc::clone(&control);
        let started = std::time::Instant::now();
        let handle = std::thread::spawn(move || worker.check());
        std::thread::sleep(std::time::Duration::from_millis(250));
        assert!(!handle.is_finished());
        control.set_paused(false);
        assert!(handle.join().unwrap().is_ok());
        assert!(started.elapsed() >= std::time::Duration::from_millis(250));
        control.set_paused(true);
        control.cancel();
        assert!(control.check().is_err());
    }
}

#[cfg(test)]
mod parallel_transfer_tests {
    use super::*;
    #[test]
    fn independent_move_and_delete_finish_while_copy_is_paused_and_cancel_is_local() {
        let temp=tempfile::tempdir().unwrap();
        let a=temp.path().join("a.txt");let b=temp.path().join("b.txt");
        fs::write(&a,b"first").unwrap();fs::write(&b,b"second").unwrap();
        let out=temp.path().join("out");fs::create_dir(&out).unwrap();
        let journal=crate::operation_journal::OperationJournal::open(temp.path().join("audit.sqlite")).unwrap();
        let session=Arc::new(journal.parallel_session().unwrap());
        let control=Arc::new(CopyControl::default());control.set_paused(true);
        let worker_session=session.clone();let worker_control=control.clone();
        let plan=Plan::prepare(Action::Copy,&a,Some(&out.join("a.txt"))).unwrap();
        let worker=std::thread::spawn(move||{
            let mut queue=OperationQueue::default();queue.submit(plan);
            queue.run_all_audited(&worker_control,&worker_session)
        });
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(5);
        while control.progress().source.is_none() && std::time::Instant::now()<deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let started=control.progress().source.is_some();
        let mut conflict=OperationQueue::default();
        conflict.submit(Plan::prepare(Action::Move,&a,Some(&out.join("other.txt"))).unwrap());
        let blocked=conflict.run_all_audited(&CopyControl::default(),&session);
        let mut edits = OperationQueue::default();
        let sibling = out.join("notes");
        edits.submit(Plan::prepare(Action::CreateFolder, &out, Some(&sibling)).unwrap());
        edits.submit(Plan::prepare(Action::CreateFile, &out, Some(&out.join("draft"))).unwrap());
        let edit_results = edits.run_all_audited(&CopyControl::default(), &session);
        let mut rename = OperationQueue::default();
        rename.submit(Plan::prepare(Action::Rename, &out.join("draft"), Some(&out.join("final"))).unwrap());
        let renamed = rename.run_all_audited(&CopyControl::default(), &session);
        let mut reserved = OperationQueue::default();
        reserved.submit(Plan::prepare(Action::Rename, &a, Some(&out.join("forbidden"))).unwrap());
        let rejected = reserved.run_all_audited(&CopyControl::default(), &session);
        assert!(rejected[0].1.is_err() && a.exists());
        assert!(edit_results.iter().all(|(_,r)|r.is_ok()) && sibling.is_dir());
        assert!(renamed[0].1.is_ok() && out.join("final").is_file());
        let mut independent=OperationQueue::default();
        independent.submit(Plan::prepare(Action::Move,&b,Some(&out.join("b.txt"))).unwrap());
        let moved=independent.run_all_audited(&CopyControl::default(),&session);
        let disposable=temp.path().join("disposable.txt");
        fs::write(&disposable,b"unrelated to either transfer").unwrap();
        let mut deletion=OperationQueue::default();
        deletion.submit(Plan::prepare(Action::Delete,&disposable,None).unwrap());
        let removed=deletion.run_all_audited(&CopyControl::default(),&session);
        let still_paused=control.is_paused() && !control.is_cancelled();
        let external_blocked=journal.lock_executor().is_err();
        control.cancel();control.set_paused(false);
        let copied=worker.join().unwrap();
        assert!(started,"paused copy must acquire its lease before the second task");
        assert_eq!(blocked[0].1.as_ref().unwrap_err().kind(),io::ErrorKind::WouldBlock);
        assert!(moved[0].1.is_ok(),"{:?}",moved[0].1);
        assert!(removed[0].1.is_ok(),"{:?}",removed[0].1);
        assert!(!disposable.exists());
        assert!(still_paused,"deletion must not pause, resume or cancel the copy");
        assert_eq!(fs::read(out.join("b.txt")).unwrap(),b"second");assert!(!b.exists());
        assert!(copied[0].1.is_err());assert!(a.exists());assert!(!out.join("a.txt").exists());
        assert!(external_blocked,"other windows and Undo must retain the OS gate");
        drop(session);
        assert!(journal.lock_executor().is_ok());
    }

    #[test]
    fn deletion_cannot_touch_transfer_sources_destinations_or_ancestor_trees() {
        let temp=tempfile::tempdir().unwrap();
        let source_dir=temp.path().join("source");let out=temp.path().join("out");
        fs::create_dir(&source_dir).unwrap();fs::create_dir(&out).unwrap();
        let source=source_dir.join("data.txt");fs::write(&source,b"keep").unwrap();
        let journal=crate::operation_journal::OperationJournal::open(temp.path().join("audit.sqlite")).unwrap();
        let session=journal.parallel_session().unwrap();
        let copy=Plan::prepare(Action::Copy,&source,Some(&out.join("data.txt"))).unwrap();
        let lease=session.lock_batch(std::iter::once(&copy)).unwrap();
        // The destination file does not exist yet: deleting its parent must
        // still be rejected before any audit intent or filesystem mutation.
        for path in [&source,&source_dir,&out] {
            for action in [Action::Delete,Action::Recycle] {
                let mut queue=OperationQueue::default();
                queue.submit(Plan::prepare(action,path,None).unwrap());
                let result=queue.run_all_audited(&CopyControl::default(),&session);
                assert_eq!(result[0].1.as_ref().unwrap_err().kind(),io::ErrorKind::WouldBlock);
            }
        }
        assert_eq!(fs::read(&source).unwrap(),b"keep");assert!(out.is_dir());
        assert!(journal.recent(100).unwrap().is_empty());
        // Disjoint Recycle and Delete plans both share the session gate.
        let independent=temp.path().join("independent.txt");fs::write(&independent,b"x").unwrap();
        let recycle=Plan::prepare(Action::Recycle,&independent,None).unwrap();
        drop(session.lock_batch(std::iter::once(&recycle)).unwrap());
        drop(lease);drop(session);
        assert!(journal.lock_executor().is_ok());
    }

    #[test]
    fn shared_copy_readers_are_allowed_but_destinations_remain_exclusive() {
        let temp=tempfile::tempdir().unwrap();let src=temp.path().join("source");
        fs::write(&src,b"data").unwrap();
        let journal=crate::operation_journal::OperationJournal::open(temp.path().join("audit.sqlite")).unwrap();
        let session=journal.parallel_session().unwrap();
        let a=Plan::prepare(Action::Copy,&src,Some(&temp.path().join("a"))).unwrap();
        let b=Plan::prepare(Action::Copy,&src,Some(&temp.path().join("b"))).unwrap();
        let lease=session.lock_batch(std::iter::once(&a)).unwrap();
        let reader=session.lock_batch(std::iter::once(&b)).unwrap();
        assert!(session.lock_batch(std::iter::once(&a)).is_err());
        drop(lease);
        assert!(session.lock_batch(std::iter::once(&a)).is_ok());
        drop(reader);
    }
}

#[cfg(test)]
mod reviewed_identity_tests {
    use super::*;

    #[test]
    fn replacements_reject_same_size_and_time_substitution_on_either_side() {
        for comparison in [false, true] {
            for replace_source in [false, true] {
                let temp = tempfile::tempdir().unwrap();
                let left = temp.path().join("left");
                let right = temp.path().join("right");
                fs::create_dir(&left).unwrap();
                fs::create_dir(&right).unwrap();
                let source = left.join("plan.dwg");
                let target = right.join("plan.dwg");
                fs::write(&source, b"first").unwrap();
                fs::write(&target, b"older").unwrap();
                let old_time = filetime::FileTime::from_unix_time(1_600_000_000, 0);
                let new_time = filetime::FileTime::from_unix_time(1_600_000_100, 0);
                filetime::set_file_mtime(&source, new_time).unwrap();
                filetime::set_file_mtime(&target, old_time).unwrap();
                let review = if comparison {
                    let rows = crate::folder_compare::compare(&left, &right,
                        &std::sync::atomic::AtomicBool::new(false)).unwrap();
                    let row = &rows[0];
                    assert_eq!(row.difference, crate::folder_compare::Difference::LeftNewer);
                    let incoming = row.left.as_ref().unwrap();
                    let existing = row.right.as_ref().unwrap();
                    Conflict {
                        source: source.clone(), source_origin: None, existing_origin: None,
                        source_identity: incoming.identity, existing_identity: existing.identity,
                        source_size: Some(incoming.size), existing_size: Some(existing.size),
                        source_modified: incoming.modified, existing_modified: existing.modified,
                    }
                } else {
                    let mut zone = DropZone::default();
                    zone.add(&source).unwrap();
                    zone.conflict_details(&right, usize::MAX).remove(0)
                };
                assert!(review.source_identity.is_some() && review.existing_identity.is_some());
                let changed = if replace_source { &source } else { &target };
                let saved_time = if replace_source { new_time } else { old_time };
                // Keep the old file alive so its identity cannot be reused.
                fs::rename(changed, temp.path().join("saved.dwg")).unwrap();
                fs::write(changed, b"other").unwrap();
                filetime::set_file_mtime(changed, saved_time).unwrap();
                let approved: std::collections::HashMap<_, _> =
                    [(review.source.as_path(), &review)].into_iter().collect();
                let mut plans = Vec::new();
                assert!(plan_merge(Action::Copy, &source, &target, Some(&approved),
                    &CopyControl::default(), &mut plans, 0).is_err());
                assert!(plans.is_empty());
                assert_eq!(fs::read(changed).unwrap(), b"other");
                assert!(temp.path().join("saved.dwg").exists());
            }
        }
    }

    #[test]
    fn missing_review_identity_refuses_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let target = temp.path().join("target");
        fs::write(&source, b"new").unwrap();
        fs::write(&target, b"old").unwrap();
        let mut review = Conflict::read(&source, &target);
        let guard = crate::replacement::Guard::prepare(&source, &target).unwrap();
        assert!(guard.matches_review(&review));
        let source_identity = review.source_identity;
        review.source_identity = None;
        assert!(!guard.matches_review(&review));
        review.source_identity = source_identity;
        review.existing_identity = None;
        assert!(!guard.matches_review(&review));
    }
}
