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
pub(super) struct SourceStamp {
    origin: crate::browser::EntryOrigin,
    is_dir: bool,
    size: u64,
    modified: Option<SystemTime>,
}
impl SourceStamp {
    pub(super) fn read(meta: &fs::Metadata) -> Self {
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
    /// True only after successful byte comparison, independent of undo availability.
    pub content_verified: bool,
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
pub(super) fn batch_size(plans: &VecDeque<Plan>, control: &CopyControl) -> Option<u64> {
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
pub(super) fn new_only_bytes(sources: &[PathBuf], target: &Path, control: &CopyControl) -> Option<u64> {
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

pub(super) fn occupied(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

pub(super) fn is_cross_volume_error(error: &io::Error) -> bool {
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
pub(super) fn same_entry(a: &Path, b: &Path) -> bool {
    match (crate::path_utils::canonical(a), crate::path_utils::canonical(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

pub(super) fn invalid(message: impl Into<String>) -> io::Error {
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
        copy.content_verified = true;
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
                modified: None, size: 0, content_verified: false, merged_directory: true,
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
                    return Ok(Receipt {
                        action: self.action, source: self.source.clone(),
                        destination, modified, size,
                        created_snapshot: Some(snapshot), recycled: None, cross_move: None, replacement: None, content_verified: false, merged_directory: false,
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
                // Bind undo to the complete pre-move tree. A missing or oversized
                // snapshot disables undo, never downgrades it to root metadata.
                let before = crate::undo_snapshot::Snapshot::capture_checked(&self.source, || control.check()).ok();
                control.check()?;
                let latest = crate::folder_copy::checked_metadata(&self.source)?;
                if SourceStamp::read(&latest) != self.stamp {
                    return Err(io::Error::other("Source changed before move"));
                }
                control.check()?;
                // A no-replace rename cannot silently turn into copy and delete.
                if let Err(error) = safe_rename(&self.source, dest) {
                    if self.action == Action::Move && is_cross_volume_error(&error) {
                        return self.execute_cross_volume(control, checkpoint);
                    }
                    return Err(error);
                }
                created_snapshot = before.and_then(|s| s.after_move(dest).ok());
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
            created_snapshot, recycled, cross_move: None, replacement: None, content_verified: false, merged_directory: false,
        })
    }
}

impl Receipt {
    /// A result that cannot be undone: the replaced file is gone for good.
    pub(crate) fn without_undo(mut self) -> Self {
        self.created_snapshot = None;
        self.cross_move = None;
        self
    }

    pub(crate) fn with_replacement(mut self, undo: crate::replacement::UndoState) -> Self {
        self.replacement = Some(Arc::new(undo));
        self
    }
    /// A directory shared by both trees was never created in the destination.
    pub fn merged_directory(&self) -> bool { self.merged_directory }

    pub(crate) fn undo_note(&self) -> Option<&'static str> {
        if self.can_undo() { return None; }
        Some(match self.action {
            Action::Delete => "Отмена недоступна — безвозвратное удаление.",
            Action::Recycle => "Отмена недоступна — нет идентификатора объекта. Проверьте Корзину Windows.",
            _ if self.merged_directory => "Объединение папок — отмена учитывается по отдельным шагам.",
            _ if self.replacement.is_some() => "Отмена недоступна — нельзя безопасно отменить замену.",
            _ if self.cross_move.as_ref().is_some_and(|undo| !undo.can_undo()) =>
                "Отмена недоступна — нет данных для восстановления исходника из Корзины.",
            _ => "Отмена недоступна — не удалось зафиксировать состояние объекта.",
        })
    }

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
            Action::Move | Action::Rename => self.created_snapshot.is_some(),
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
        self.created_snapshot.as_ref()
            .ok_or_else(|| invalid("Original identity unavailable; undo refused"))?
            .verify(dest)?;
        safe_rename(dest, &self.source)?;
        Ok(UndoOutcome::default())
    }
}


mod drop_zone;
pub use drop_zone::{Conflict, DropZone, Pruned, free_destination};

#[cfg(test)]
mod tests;
