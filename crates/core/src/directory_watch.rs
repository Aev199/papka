//! Bounded, non-recursive notifications for the visible directory listings.
//! Notification callbacks only enqueue; local notifications and network polling use separate workers.
use crate::history::Journal;
use crate::path_utils::normalize_extended_path;
use notify::{EventKind, RecursiveMode, Watcher};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::time::{Instant, SystemTime};
use std::io;
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;

const MAX_DIRECTORIES: usize = 32;
const MAX_PATHS: usize = 1024;
const MAX_BATCH: usize = 256;
/// Network folders are re-read this often (or rarer if a read is slow).
const POLL_INTERVAL: Duration = if cfg!(test) { Duration::from_millis(100) } else { Duration::from_secs(5) };
const POLL_ENTRY_LIMIT: usize = crate::browser::LISTING_LIMIT;

/// Name → (is folder, size, modified) of one polled folder.
type PollSnapshot = HashMap<OsString, (bool, u64, Option<SystemTime>)>;

// Preserve missing entries on a partial read. Only a complete enumeration
// can establish that a file disappeared. Bound retained metadata as well.
fn merge_partial(next: &mut PollSnapshot, old: Option<&PollSnapshot>) {
    if let Some(old) = old {
        for (name, value) in old {
            if next.len() >= POLL_ENTRY_LIMIT { break; }
            if !next.contains_key(name) { next.insert(name.clone(), *value); }
        }
    }
}

fn poll_snapshot(root: &std::path::Path, old: Option<&PollSnapshot>, stop: &AtomicBool) -> Option<PollSnapshot> {
    let mut snapshot = HashMap::new();
    let mut partial = false;
    for (i,entry) in std::fs::read_dir(root).ok()?.enumerate() {
        if stop.load(Ordering::Acquire) || i == POLL_ENTRY_LIMIT { return None; }
        let Ok(entry) = entry else { partial = true; continue };
        let Ok(meta) = entry.metadata() else { partial = true; continue };
        snapshot.insert(entry.file_name(), (meta.is_dir(), meta.len(), meta.modified().ok()));
    }
    if partial {
        if snapshot.is_empty() { return None; }
        merge_partial(&mut snapshot, old);
    }
    Some(snapshot)
}

/// Names whose entry appeared, disappeared or changed size or time.
fn poll_changes(old: &PollSnapshot, new: &PollSnapshot) -> Vec<OsString> {
    let mut changed: Vec<OsString> = new.iter()
        .filter(|(name, value)| old.get(*name) != Some(*value))
        .map(|(name, _)| name.clone()).collect();
    changed.extend(old.keys().filter(|name| !new.contains_key(*name)).cloned());
    changed
}

#[derive(Default, Debug)]
pub struct WatchChanges {
    pub directories: HashSet<PathBuf>,
    pub paths: HashSet<PathBuf>,
    /// Newly registered roots also require a scan, closing the startup gap.
    pub ready: HashSet<PathBuf>,
    pub refresh_all: bool,
    /// Increases only after successful SQLite commits.
    pub history_revision: u64,
    pub error: Option<String>,
}

#[derive(Clone, Default)]
struct Configuration {
    directories: Vec<PathBuf>,
    /// Visible columns outside the watch budget. Never submitted to the OS.
    omitted: Arc<[PathBuf]>,
    journal: Option<Arc<Journal>>,
    generation: u64,
}

#[derive(Default)]
struct State {
    configuration: Mutex<Configuration>,
    /// Visible folders the OS refused to watch (no access, offline share).
    /// Not an error: their listings just do not refresh by themselves.
    unwatched: Mutex<HashSet<PathBuf>>,
    changes: Mutex<WatchChanges>,
    overflow: AtomicBool,
    stop: AtomicBool,
}

pub struct DirectoryWatch {
    state: Arc<State>,
}

impl DirectoryWatch {
    /// Starting and changing subscriptions never performs filesystem I/O on
    /// the caller. Subscription errors are returned through `drain`.
    pub fn start(directories: Vec<PathBuf>, journal: Option<Arc<Journal>>) -> io::Result<Self> {
        let state = Arc::new(State::default());
        let watch = Self {
            state: state.clone(),
        };
        watch.configure(directories, journal);
        std::thread::Builder::new()
            .name("visible-directory-watch".into())
            .spawn(move || run(state))?;
        Ok(watch)
    }

    pub fn configure(&self, directories: Vec<PathBuf>, journal: Option<Arc<Journal>>) {
        let mut directories: Vec<_> = directories
            .iter()
            .map(|p| normalize_extended_path(p))
            .collect();
        // The UI puts each pane's current directory before its ancestors.
        // Keep those priorities when choosing the set, not when comparing it.
        let mut omitted = Vec::new();
        if directories.len() > MAX_DIRECTORIES {
            let mut seen = HashSet::new();
            directories.retain(|path| seen.insert(path.clone()));
            if directories.len() > MAX_DIRECTORIES {
                omitted = directories.split_off(MAX_DIRECTORIES);
            }
        }
        directories.sort();
        directories.dedup();
        let mut config = crate::guard::lock(&self.state.configuration);
        // This runs on every render. The limit is not a lost notification:
        // report it once without triggering a full rescan and another render.
        if config.omitted.is_empty() && !omitted.is_empty() {
            let mut changes = crate::guard::lock(&self.state.changes);
            changes.error.get_or_insert_with(|| {
                "Too many visible directories to watch (maximum 32)".into()
            });
        }
        if config.omitted.as_ref() != omitted.as_slice() {
            config.omitted = omitted.into();
        }
        let same_journal = match (&config.journal, &journal) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if config.directories != directories || !same_journal {
            config.directories = directories;
            config.journal = journal;
            config.generation = config.generation.wrapping_add(1);
        }
    }

    /// Visible folders without notifications, for a quiet note in the UI.
    pub fn unwatched(&self) -> HashSet<PathBuf> {
        let mut paths = crate::guard::lock(&self.state.unwatched).clone();
        paths.extend(crate::guard::lock(&self.state.configuration).omitted.iter().cloned());
        paths
    }

    /// Takes pending dirty flags atomically; subsequent events accumulate in
    /// a new batch even while the caller is scanning the previous one.
    pub fn drain(&self) -> WatchChanges {
        let mut changes = crate::guard::lock(&self.state.changes);
        let revision = changes.history_revision;
        let result = std::mem::take(&mut *changes);
        changes.history_revision = revision;
        result
    }
}

impl Drop for DirectoryWatch {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::Release);
    }
}

fn report_error(state: &State, error: String) {
    let mut changes = crate::guard::lock(&state.changes);
    changes.error = Some(error.chars().take(300).collect());
    changes.refresh_all = true;
}

struct NetworkWorker {
    local: Arc<State>,
    handle: std::thread::JoinHandle<()>,
}

impl NetworkWorker {
    fn cancel(&self) {
        self.local.stop.store(true,Ordering::Release);
        self.handle.thread().unpark();
    }

    fn start(shared: Arc<State>, root: PathBuf) -> io::Result<Self> {
        let local = Arc::new(State::default());
        let worker = local.clone();
        let handle = std::thread::Builder::new().name("network-directory-watch".into()).spawn(move || {
            let mut baseline = HashMap::from([(root.clone(),None)]);
            loop {
                if shared.stop.load(Ordering::Acquire) || worker.stop.load(Ordering::Acquire) { break; }
                let config = crate::guard::lock(&shared.configuration).clone();
                if !config.directories.contains(&root) { break; }
                let start = Instant::now();
                poll(&worker,&config,&mut baseline);
                if !publish_poll(&shared,&worker,&root) { break; }
                std::thread::park_timeout(POLL_INTERVAL.max(start.elapsed()*10));
            }
        })?;
        Ok(Self{local,handle})
    }
}

impl Drop for NetworkWorker {
    fn drop(&mut self) { self.cancel(); }
}

// A retired worker never republishes rows into another folder or session.
fn publish_poll(shared: &State, worker: &State, root: &PathBuf) -> bool {
    let offline = crate::guard::lock(&worker.unwatched).contains(root);
    let update = std::mem::take(&mut *crate::guard::lock(&worker.changes));
    let config = crate::guard::lock(&shared.configuration);
    if shared.stop.load(Ordering::Acquire) || worker.stop.load(Ordering::Acquire)
        || !config.directories.contains(root) { return false; }
    {
        let mut unavailable = crate::guard::lock(&shared.unwatched);
        if offline { unavailable.insert(root.clone()); } else { unavailable.remove(root); }
    }
    let mut out = crate::guard::lock(&shared.changes);
    out.ready.extend(update.ready);
    out.directories.extend(update.directories);
    out.history_revision = out.history_revision.wrapping_add(update.history_revision);
    out.refresh_all |= update.refresh_all;
    if update.error.is_some() { out.error = update.error; }
    for path in update.paths {
        if out.paths.len() >= MAX_PATHS { out.refresh_all = true; break; }
        out.paths.insert(path);
    }
    true
}

fn run(state: Arc<State>) {
    let (sender, receiver) = mpsc::sync_channel(MAX_BATCH);
    let make_watcher = || {
        let sender = sender.clone();
        let callback_state = state.clone();
        notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if matches!(&event, Ok(event) if matches!(event.kind, EventKind::Access(_))) {
                return;
            }
            // Neither an overflowing queue nor a backend rescan flag may silently
            // leave cached listings looking current.
            if sender.try_send(event).is_err() {
                callback_state.overflow.store(true, Ordering::Release);
            }
        })
    };
    let mut watcher = match make_watcher() {
        Ok(watcher) => watcher,
        Err(error) => {
            report_error(&state, format!("Filesystem watcher unavailable: {error}"));
            return;
        }
    };
    let mut watched = HashSet::new();
    // Network folders: read periodically, never subscribed to (see
    // `path_utils::is_network_path`).
    let mut shares = HashSet::new();
    let mut workers: HashMap<PathBuf, NetworkWorker> = HashMap::new();
    let mut config = Configuration::default();
    loop {
        if state.stop.load(Ordering::Acquire) {
            return;
        }
        let desired = crate::guard::lock(&state.configuration).clone();
        if desired.generation != config.generation {
            let roots: HashSet<_> = desired.directories.iter().cloned().collect();
            let mut recreate = false;
            for old in watched.difference(&roots) {
                if let Err(error) = watcher.unwatch(old) {
                    let missing = matches!(
                        &error.kind,
                        notify::ErrorKind::WatchNotFound
                            | notify::ErrorKind::PathNotFound
                    ) || matches!(
                        &error.kind,
                        notify::ErrorKind::Io(io) if io.kind() == std::io::ErrorKind::NotFound
                    );
                    if missing {
                        continue;
                    }
                    report_error(
                        &state,
                        format!(
                            "Cannot stop watching {}; recreating watcher: {error}",
                            old.display()
                        ),
                    );
                    recreate = true;
                    break;
                }
            }
            if recreate {
                match make_watcher() {
                    Ok(fresh) => {
                        watcher = fresh;
                        watched.clear();
                    }
                    Err(error) => {
                        report_error(
                            &state,
                            format!("Filesystem watcher unavailable after error: {error}"),
                        );
                        return;
                    }
                }
            } else {
                watched.retain(|path| roots.contains(path));
            }
            shares.clear();
            crate::guard::lock(&state.unwatched).retain(|path| roots.contains(path));
            {
                let mut changes = crate::guard::lock(&state.changes);
                changes.ready.retain(|path| roots.contains(path));
                changes.directories.retain(|path| roots.contains(path));
                changes.paths.retain(|path| {
                    roots.contains(path) || path.parent().is_some_and(|p| roots.contains(p))
                });
            }
            for root in roots.difference(&watched).cloned().collect::<Vec<_>>() {
                if crate::path_utils::is_network_path(&root) {
                    shares.insert(root);
                    continue;
                }
                match watcher.watch(&root, RecursiveMode::NonRecursive) {
                    Ok(()) => {
                        crate::guard::lock(&state.unwatched).remove(&root);
                        watched.insert(root.clone());
                        let mut changes = crate::guard::lock(&state.changes);
                        changes.ready.insert(root.clone());
                        changes.directories.insert(root);
                    }
                    // Retried only when the visible folders change, so a
                    // folder without access never causes a refresh loop.
                    Err(_) => {
                        crate::guard::lock(&state.unwatched).insert(root);
                    }
                }
            }
            for (root, worker) in &workers {
                if !shares.contains(root) { worker.cancel(); }
            }
            config = desired;
        }
        workers.retain(|_,worker| !worker.handle.is_finished());
        for root in &shares {
            if workers.contains_key(root) { continue; }
            // Retiring reads still count until Windows releases the call.
            if workers.len() >= MAX_DIRECTORIES {
                crate::guard::lock(&state.unwatched).insert(root.clone());
                continue;
            }
            match NetworkWorker::start(state.clone(),root.clone()) {
                Ok(worker) => { workers.insert(root.clone(),worker); }
                Err(_) => { crate::guard::lock(&state.unwatched).insert(root.clone()); }
            }
        }
        if state.overflow.swap(false, Ordering::AcqRel) {
            report_error(
                &state,
                "Filesystem notification queue overflowed; history may be incomplete".into(),
            );
        }
        let first = match receiver.recv_timeout(Duration::from_millis(100)) {
            Ok(event) => event,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        let mut paths = HashSet::new();
        for event in std::iter::once(first).chain(receiver.try_iter().take(MAX_BATCH - 1)) {
            match event {
                Ok(event) => {
                    if event.need_rescan() || event.paths.is_empty() {
                        report_error(
                            &state,
                            "Filesystem notifications lost events; history may be incomplete"
                                .into(),
                        );
                    }
                    for path in event.paths {
                        let path = normalize_extended_path(&path);
                        if watched.contains(&path)
                            || path.parent().is_some_and(|p| watched.contains(p))
                        {
                            if paths.len() < MAX_PATHS {
                                paths.insert(path);
                            } else {
                                report_error(
                                    &state,
                                    "Filesystem event batch overflowed; history may be incomplete"
                                        .into(),
                                );
                            }
                        }
                    }
                }
                Err(error) => {
                    report_error(&state, format!("Filesystem notification failed: {error}"))
                }
            }
        }
        let (changed, error) = config.journal.as_ref()
            .map(|j| j.observe_batch(&paths,&state.stop)).unwrap_or_default();
        if let Some(e) = error { report_error(&state, format!("History observation failed: {e}")); }
        // Publish only after all journal transactions above have completed,
        // so an inspector refresh cannot read the pre-save SQLite snapshot.
        let mut changes = crate::guard::lock(&state.changes);
        changes.history_revision = changes.history_revision.wrapping_add(changed);
        for path in paths {
            if config
                .journal
                .as_ref()
                .is_some_and(|journal| journal.is_database_path(&path))
            {
                continue;
            }
            if watched.contains(&path) {
                changes.directories.insert(path.clone());
            }
            if let Some(parent) = path.parent().filter(|p| watched.contains(*p)) {
                changes.directories.insert(parent.to_path_buf());
            }
            if changes.paths.len() < MAX_PATHS {
                changes.paths.insert(path);
            } else {
                changes.refresh_all = true;
                changes.error =
                    Some("Pending notifications overflowed; history may be incomplete".into());
            }
        }
    }
}

/// Re-reads every polled folder and reports what changed since the last
/// read, as notifications would; changed files also go to the journal.
fn poll(state: &State, config: &Configuration, polled: &mut HashMap<PathBuf, Option<PollSnapshot>>) {
    let roots: Vec<PathBuf> = polled.keys().cloned().collect();
    for root in roots {
        if state.stop.load(Ordering::Acquire) {
            return;
        }
        // Keep the last baseline through an outage so edits made meanwhile
        // still reach the journal. Invalidate once, not on every failed poll.
        let Some(snapshot) = poll_snapshot(&root, polled[&root].as_ref(), &state.stop) else {
            if crate::guard::lock(&state.unwatched).insert(root.clone()) && polled[&root].is_some() {
                let mut changes = crate::guard::lock(&state.changes);
                changes.ready.remove(&root);
                changes.directories.insert(root);
            }
            continue;
        };
        let restored = crate::guard::lock(&state.unwatched).remove(&root);
        let previous = polled.insert(root.clone(), Some(snapshot)).flatten();
        let Some(previous) = previous else {
            // The registration is usable only after a successful baseline.
            // Request a fresh listing now to close the scan-to-watch gap.
            let mut changes = crate::guard::lock(&state.changes);
            changes.ready.insert(root.clone());
            changes.directories.insert(root);
            continue;
        };
        let Some(current) = polled.get(&root).and_then(Option::as_ref) else { continue };
        let changed = poll_changes(&previous, current);
        // An offline F5 can remove the displayed rows even when no metadata
        // changed. Re-read exactly once when the share becomes available.
        if changed.is_empty() && !restored {
            continue;
        }
        let paths: Vec<PathBuf> = changed.iter().map(|name| root.join(name)).collect();
        let (observed,error) = config.journal.as_ref()
            .map(|j| j.observe_batch(&paths,&state.stop)).unwrap_or_default();
        if let Some(e) = error { report_error(state, format!("History observation failed: {e}")); }
        let mut changes = crate::guard::lock(&state.changes);
        changes.history_revision = changes.history_revision.wrapping_add(observed);
        if restored { changes.ready.insert(root.clone()); }
        changes.directories.insert(root.clone());
        for path in paths {
            if changes.paths.len() < MAX_PATHS {
                changes.paths.insert(path);
            } else {
                changes.refresh_all = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn partial_read_preserves_unreadable_names_and_reports_real_edits() {
        let old = PollSnapshot::from([("missing".into(),(false,1,None)),("ok".into(),(false,1,None))]);
        let mut next = PollSnapshot::from([("ok".into(),(false,2,None))]);
        merge_partial(&mut next,Some(&old));
        assert_eq!(poll_changes(&old,&next),vec![OsString::from("ok")]);
        assert_eq!(next.len(),2);
    }

    #[test]
    fn retired_share_cannot_publish() {
        let shared = State::default();
        let local = State::default();
        let path = PathBuf::from("old");
        crate::guard::lock(&local.changes).directories.insert(path.clone());
        assert!(!publish_poll(&shared,&local,&path));
        assert!(crate::guard::lock(&shared.changes).directories.is_empty());
    }

    #[test]
    fn network_changes_past_old_cutoff() {
        assert!(POLL_ENTRY_LIMIT >= 20_001);
        let before: PollSnapshot = (0..20_001).map(|i| (OsString::from(i.to_string()), (false,0,None))).collect();
        let mut after = before.clone();
        after.insert("20000".into(),(false,7,None));
        assert_eq!(poll_changes(&before,&after),vec![OsString::from("20000")]);
    }

    #[test]
    fn deep_columns_do_not_keep_scheduling_full_rescans_on_render() {
        // The desktop reconfigures on every render. Do not involve the OS:
        // one refresh here would itself trigger another render.
        let watch = DirectoryWatch { state: Arc::default() };
        let mut trail: Vec<_> = (0..MAX_DIRECTORIES + 3)
            .map(|n| PathBuf::from(format!("folder-{n:02}"))).collect();
        trail.reverse(); // current folders before distant ancestors
        watch.configure(trail.clone(), None);
        watch.drain();
        for _ in 0..3 {
            watch.configure(trail.clone(), None);
            let change = watch.drain();
            assert!(!change.refresh_all && change.error.is_none());
        }
        let active = &trail[0];
        let watched = crate::guard::lock(&watch.state.configuration).directories.clone();
        assert_eq!(watched.len(), MAX_DIRECTORIES);
        assert!(watched.contains(active));
        assert_eq!(watch.unwatched(), trail[MAX_DIRECTORIES..].iter().cloned().collect());
        watch.configure(vec![active.clone()], None);
        assert!(watch.unwatched().is_empty());
    }

    #[test]
    fn reconnect_refreshes_even_an_unchanged_listing_and_keeps_the_baseline() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("share");
        let parked = temp.path().join("parked");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("original"), b"old").unwrap();
        let watch = DirectoryWatch { state: Arc::default() };
        let config = Configuration::default();
        let mut polled = HashMap::from([(root.clone(), None)]);
        poll(&watch.state, &config, &mut polled);
        watch.drain();

        for changed in [false, true] {
            fs::rename(&root, &parked).unwrap();
            poll(&watch.state, &config, &mut polled);
            let offline = watch.unwatched().contains(&root);
            let invalidated = watch.drain().directories.contains(&root);
            poll(&watch.state, &config, &mut polled);
            assert!(watch.drain().directories.is_empty(), "do not retry on every failed poll");
            if changed { fs::write(parked.join("new"), b"new").unwrap(); }
            fs::rename(&parked, &root).unwrap();
            poll(&watch.state, &config, &mut polled);
            let changes = watch.drain();
            assert!(changes.directories.contains(&root), "a failed F5 may have removed the listing");
            assert!(changes.ready.contains(&root));
            assert!(offline && invalidated);
            assert_eq!(changes.paths.contains(&root.join("new")), changed);
            assert!(!changes.paths.contains(&root.join("original")));
            assert!(!watch.unwatched().contains(&root));
            poll(&watch.state, &config, &mut polled);
            assert!(watch.drain().directories.is_empty());
        }
    }

    #[test]
    fn unavailable_share_becomes_ready_only_after_a_successful_baseline() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("offline");
        let state = State::default();
        let config = Configuration::default();
        let mut polled = HashMap::from([(root.clone(), None)]);
        poll(&state, &config, &mut polled);
        assert!(crate::guard::lock(&state.changes).ready.is_empty());
        fs::create_dir(&root).unwrap();
        fs::write(root.join("existing"), b"old").unwrap();
        poll(&state, &config, &mut polled);
        {
            let mut changes = crate::guard::lock(&state.changes);
            assert!(changes.ready.remove(&root));
            assert!(changes.directories.remove(&root));
            assert!(changes.paths.is_empty());
        }
        let added = root.join("new");
        fs::write(&added, b"new").unwrap();
        poll(&state, &config, &mut polled);
        let changes = crate::guard::lock(&state.changes);
        assert!(changes.ready.is_empty());
        assert!(changes.paths.contains(&added));
        assert!(changes.directories.contains(&root));
    }

    #[test]
    fn blocked_network_observation_does_not_hold_another_share() {
        // Force the polling route on Windows too, using disposable local roots.
        let temp = tempfile::tempdir().unwrap();
        let slow = temp.path().join("slow");
        let fast = temp.path().join("fast");
        fs::create_dir(&slow).unwrap();
        fs::create_dir(&fast).unwrap();
        let journal = Arc::new(Journal::open(temp.path().join("journal.sqlite3")).unwrap());
        let watch = DirectoryWatch { state: Arc::default() };
        watch.configure(vec![slow.clone(),fast.clone()],Some(journal.clone()));
        let first = NetworkWorker::start(watch.state.clone(),slow.clone()).unwrap();
        until(&watch, |change| change.ready.contains(&slow));
        let _second = NetworkWorker::start(watch.state.clone(),fast.clone()).unwrap();
        until(&watch, |change| change.ready.contains(&fast));
        let blocked = slow.join("held.txt");
        let gate = journal.read_gate(&blocked);
        let lock = crate::guard::lock(&gate);
        fs::write(&blocked,b"one").unwrap();
        let deadline = Instant::now()+Duration::from_secs(5);
        while Arc::strong_count(&gate) == 1 {
            assert!(Instant::now()<deadline,"first worker never attempted the read");
            std::thread::sleep(Duration::from_millis(10));
        }
        let next = fast.join("next.txt");
        fs::write(&next,b"two").unwrap();
        until(&watch, |change| change.paths.contains(&next));
        watch.configure(vec![fast],Some(journal));
        first.cancel();
        drop(lock);
        let deadline = Instant::now()+Duration::from_secs(5);
        while !first.handle.is_finished() {
            assert!(Instant::now()<deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!watch.drain().paths.contains(&blocked));
    }

    #[test]
    fn network_folders_are_polled_without_a_subscription() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("fm-poll-test");
        fs::create_dir(&root).unwrap();
        let journal = Arc::new(Journal::open(temp.path().join("journal.sqlite3")).unwrap());
        let watch = DirectoryWatch::start(vec![root.clone()], Some(journal.clone())).unwrap();
        until(&watch, |change| change.ready.contains(&root));
        let file = root.join("Отчёт_v_1_2.docx");
        fs::write(&file, b"saved on the server").unwrap();
        let change = until(&watch, |change| change.paths.contains(&file));
        assert!(change.directories.contains(&root));
        assert!(!watch.unwatched().contains(&root));
        assert_eq!(journal.events(&file, 8).unwrap().len(), 1);
    }

    use super::*;
    use std::fs;
    use std::time::{Duration, Instant};

    fn until(
        watch: &DirectoryWatch,
        mut condition: impl FnMut(&WatchChanges) -> bool,
    ) -> WatchChanges {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let change = watch.drain();
            if condition(&change) {
                return change;
            }
            assert!(
                Instant::now() < end,
                "notification did not arrive: {change:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn external_create_rename_delete_invalidates_visible_listing() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let watch = DirectoryWatch::start(vec![root.clone()], None).unwrap();
        until(&watch, |change| change.ready.contains(&root));
        let first = root.join("first.txt");
        let second = root.join("second.txt");
        fs::write(&first, b"created externally").unwrap();
        until(&watch, |change| {
            change.directories.contains(&root) && change.paths.contains(&first)
        });
        assert!(
            crate::browser::scan_directory(&root, 100)
                .unwrap()
                .entries
                .iter()
                .any(|entry| entry.path == first)
        );
        fs::rename(&first, &second).unwrap();
        until(&watch, |change| {
            change.directories.contains(&root) && change.paths.contains(&second)
        });
        let renamed = crate::browser::scan_directory(&root, 100).unwrap();
        assert!(!renamed.entries.iter().any(|entry| entry.path == first));
        assert!(renamed.entries.iter().any(|entry| entry.path == second));
        fs::remove_file(&second).unwrap();
        until(&watch, |change| {
            change.directories.contains(&root) && change.paths.contains(&second)
        });
        assert!(
            crate::browser::scan_directory(&root, 100)
                .unwrap()
                .entries
                .is_empty()
        );
    }

    #[test]
    fn only_visible_roots_are_observed_after_reconfiguration() {
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().join("first");
        let second = temp.path().join("second");
        let nested = first.join("hidden-child");
        fs::create_dir_all(&nested).unwrap();
        fs::create_dir(&second).unwrap();
        let journal = Arc::new(Journal::open(temp.path().join("journal.sqlite3")).unwrap());
        let watch = DirectoryWatch::start(vec![first.clone()], Some(journal.clone())).unwrap();
        until(&watch, |change| change.ready.contains(&first));
        let outside = nested.join("not-visible.txt");
        let direct = first.join("visible.txt");
        fs::write(&outside, b"nested content").unwrap();
        fs::write(&direct, b"visible content").unwrap();
        let change = until(&watch, |change| change.paths.contains(&direct));
        assert!(!change.paths.contains(&outside));
        assert!(journal.events(&outside, 8).unwrap().is_empty());
        watch.configure(vec![second.clone()], Some(journal.clone()));
        until(&watch, |change| change.ready.contains(&second));
        fs::write(&direct, b"old folder no longer visible").unwrap();
        let next = second.join("next.txt");
        fs::write(&next, b"new visible content").unwrap();
        let change = until(&watch, |change| change.paths.contains(&next));
        assert!(!change.directories.contains(&first));
        assert!(!change.paths.contains(&direct));
        assert_eq!(journal.events(&direct, 8).unwrap().len(), 1);
    }

    #[test]
    fn changes_during_a_listing_scan_survive_the_previous_drain() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let watch = DirectoryWatch::start(vec![root.clone()], None).unwrap();
        until(&watch, |change| change.ready.contains(&root));
        let first = root.join("first.txt");
        fs::write(&first, b"one").unwrap();
        until(&watch, |change| change.paths.contains(&first));
        let old_listing = crate::browser::scan_directory(&root, 100).unwrap();
        let second = root.join("second.txt");
        fs::write(&second, b"two").unwrap();
        // A scan completion must not clear notifications that arrived after
        // its initial drain. The desktop queues another scan in this case.
        let change = until(&watch, |change| change.paths.contains(&second));
        assert!(change.directories.contains(&root));
        assert!(!old_listing.entries.iter().any(|entry| entry.path == second));
        assert!(
            crate::browser::scan_directory(&root, 100)
                .unwrap()
                .entries
                .iter()
                .any(|entry| entry.path == second)
        );
    }

    #[test]
    fn sqlite_failure_reports_reason_and_keeps_listing_dirty() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("visible");
        fs::create_dir(&root).unwrap();
        let database = temp.path().join("journal.sqlite3");
        let journal = Arc::new(Journal::open(&database).unwrap());
        let watch = DirectoryWatch::start(vec![root.clone()], Some(journal)).unwrap();
        until(&watch, |change| change.ready.contains(&root));
        fs::write(&database, b"corrupted database").unwrap();
        let path = root.join("selected.txt");
        fs::write(&path, b"saved while SQLite unavailable").unwrap();
        let change = until(&watch, |change| change.paths.contains(&path));
        assert!(change.directories.contains(&root));
        assert!(change.refresh_all);
        assert_eq!(change.history_revision, 0);
        assert!(change.error.unwrap().contains("History observation failed"));
    }

    #[test]
    fn inaccessible_watch_root_is_noted_without_an_error() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("does-not-exist");
        let other = temp.path().to_path_buf();
        let watch = DirectoryWatch::start(vec![root.clone(), other.clone()], None).unwrap();
        until(&watch, |change| change.ready.contains(&other));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !watch.unwatched().contains(&root) {
            assert!(Instant::now() < deadline, "root was never reported as unwatched");
            std::thread::sleep(Duration::from_millis(10));
        }
        let change = watch.drain();
        assert!(change.error.is_none() && !change.refresh_all);
        assert!(!change.ready.contains(&root));
        // The other folder is still watched.
        fs::write(other.join("new.txt"), b"x").unwrap();
        until(&watch, |change| change.paths.contains(&other.join("new.txt")));
        // Once it is no longer visible it is not reported any more.
        watch.configure(vec![other.clone()], None);
        let deadline = Instant::now() + Duration::from_secs(5);
        while watch.unwatched().contains(&root) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn notification_burst_is_bounded_and_overflow_is_reported() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let watch = DirectoryWatch::start(vec![root.clone()], None).unwrap();
        until(&watch, |change| change.ready.contains(&root));
        // Keep the UI batch undrained while actual OS notifications arrive.
        for index in 0..(MAX_PATHS + 100) {
            fs::write(root.join(format!("burst-{index}.txt")), b"external").unwrap();
        }
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            if crate::guard::lock(&watch.state.changes).error.is_some() {
                break;
            }
            assert!(Instant::now() < end, "overflow was silently discarded");
            std::thread::sleep(Duration::from_millis(20));
        }
        let change = watch.drain();
        assert!(change.paths.len() <= MAX_PATHS);
        assert!(change.directories.len() <= MAX_DIRECTORIES);
        assert!(change.refresh_all);
        assert!(change.error.unwrap().contains("overflowed"));
    }

    #[test]
    fn pausing_history_keeps_live_listing_notifications_and_old_events() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("visible");
        fs::create_dir(&root).unwrap();
        let path = root.join("existing.txt");
        fs::write(&path, b"before").unwrap();
        let journal = Arc::new(Journal::open(temp.path().join("journal.sqlite3")).unwrap());
        journal.observe(&path).unwrap();
        let before = journal.events(&path, 20).unwrap();
        let watch = DirectoryWatch::start(vec![root.clone()], Some(journal.clone())).unwrap();
        until(&watch, |change| change.ready.contains(&root));
        // Even a worker retaining the old Arc must stop recording.
        journal.set_recording_enabled(false);
        fs::write(&path, b"updated while history is disabled").unwrap();
        until(&watch, |change| change.paths.contains(&path));
        let created = root.join("created.txt");
        fs::write(&created, b"new").unwrap();
        until(&watch, |change| change.paths.contains(&created));
        fs::remove_file(&path).unwrap();
        until(&watch, |change| change.paths.contains(&path));
        assert_eq!(journal.events(&path, 20).unwrap(), before);
        assert!(journal.events(&created, 20).unwrap().is_empty());
        assert!(crate::browser::scan_directory(&root, 20).unwrap().entries.iter().any(|entry| entry.path == created));
    }

    #[test]
    fn selected_save_notification_is_published_after_history_commit() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("visible");
        fs::create_dir(&root).unwrap();
        let path = root.join("selected.txt");
        fs::write(&path, b"before").unwrap();
        let journal = Arc::new(Journal::open(temp.path().join("journal.sqlite3")).unwrap());
        journal.observe(&path).unwrap();
        let watch = DirectoryWatch::start(vec![root.clone()], Some(journal.clone())).unwrap();
        until(&watch, |change| change.ready.contains(&root));
        fs::write(&path, b"after an external editor save").unwrap();
        let change = until(&watch, |change| change.paths.contains(&path));
        assert!(change.history_revision > 0);
        assert_eq!(journal.events(&path, 8).unwrap()[0].kind, "modified");
    }

    #[test]
    fn deleted_folder_does_not_stop_watching_other_folders() {
        let temp = tempfile::tempdir().unwrap();
        let doomed = temp.path().join("doomed");
        let alive = temp.path().join("alive");
        fs::create_dir(&doomed).unwrap();
        fs::create_dir(&alive).unwrap();
        let watch = DirectoryWatch::start(vec![doomed.clone()], None).unwrap();
        until(&watch, |change| change.ready.contains(&doomed));
        fs::remove_dir_all(&doomed).unwrap();
        watch.configure(vec![alive.clone()], None);
        until(&watch, |change| change.ready.contains(&alive));
        let marker = alive.join("still-watching.txt");
        fs::write(&marker, b"ok").unwrap();
        let change = until(&watch, |change| change.paths.contains(&marker));
        assert!(change.paths.contains(&marker));
    }
}
