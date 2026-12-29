//! Staged transfer sets (`DropZone`), conflict discovery, batch planning, and collision-free naming.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::{Action, CopyControl, OperationQueue, Plan, Receipt, SourceStamp, invalid, new_only_bytes};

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
pub(super) struct BatchNames {
    assigned: std::collections::HashSet<PathBuf>,
    reserved: std::collections::HashSet<PathBuf>,
    next_number: std::collections::HashMap<PathBuf, usize>,
}

impl BatchNames {
    pub(super) fn new(target: &Path, sources: &[PathBuf]) -> Self {
        Self {
            assigned: Default::default(),
            reserved: sources.iter().map(|p| crate::path_utils::path_key(
                &target.join(p.file_name().unwrap_or_default()))).collect(),
            next_number: Default::default(),
        }
    }

    pub(super) fn allocate(&mut self, target: &Path, source: &Path, keep_both: bool, control: &CopyControl) -> io::Result<(PathBuf, bool)> {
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
pub(super) fn plan_merge(action: Action, source: &Path, destination: &Path,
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

pub(super) fn numbered_destination(target: &Path, name: &Path,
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

