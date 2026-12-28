//! Compares two folder trees by name, size and modification time, as Total
//! Commander's "Synchronize directories": a local copy against the share.
//! Contents are not read; a folder that exists on one side only is one row.
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

/// Network and FAT drives keep times to two seconds.
const TIME_SLACK: u64 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Difference {
    OnlyLeft,
    OnlyRight,
    LeftNewer,
    RightNewer,
    /// Same time, different size: which one is right is the user's call.
    SizeDiffers,
    /// A file and a folder have the same name. Never synchronized.
    TypeDiffers,
}

#[derive(Clone, Debug)]
pub struct Side { pub size: u64, pub modified: Option<SystemTime>, pub identity: Option<(u64, u64)> }

#[derive(Clone, Debug)]
pub struct Row {
    /// Path relative to both roots.
    pub relative: PathBuf,
    /// Kind on the left, or the only present side. See directory_sides
    /// before displaying both columns of a type conflict.
    pub is_dir: bool,
    pub left: Option<Side>,
    pub right: Option<Side>,
    pub difference: Difference,
}

impl Row {
    pub fn directory_sides(&self) -> (bool, bool) {
        let right = if self.difference == Difference::TypeDiffers { !self.is_dir } else { self.is_dir };
        (self.left.is_some() && self.is_dir, self.right.is_some() && right)
    }
}

#[derive(Default)]
struct Entry { name: String, is_dir: bool, size: u64, modified: Option<SystemTime>, identity: Option<(u64, u64)> }

fn check_cancel(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(io::Error::new(io::ErrorKind::Interrupted,"Сравнение отменено"));
    }
    Ok(())
}

fn read(folder: &Path, cancel: &AtomicBool) -> io::Result<BTreeMap<String, Entry>> {
    check_cancel(cancel)?;
    let mut entries = BTreeMap::new();
    let mut items = fs::read_dir(folder)?;
    loop {
        // Do not start another potentially blocking read on an abandoned share.
        check_cancel(cancel)?;
        let Some(item) = items.next() else { break };
        check_cancel(cancel)?;
        let item = item.map_err(|error| at(folder, error))?;
        let meta = item.metadata().map_err(|error| at(&item.path(), error))?;
        check_cancel(cancel)?;
        crate::folder_copy::reject_link(&item.path()).map_err(|error| at(&item.path(), error))?;
        // Comparison is a background review. Bind each file's displayed
        // metadata to its identity; an unavailable identity forbids replacement.
        let identity = if meta.is_file() {
            crate::undo_snapshot::identity(&item.path()).ok().and_then(|(id, current)| {
                (current.is_file() && current.len() == meta.len()
                    && current.modified().ok() == meta.modified().ok()).then_some(id)
            })
        } else { None };
        // We match Windows names without case. A case-sensitive directory can
        // contain *both* spellings; picking one would hide a file and make
        // the synchronization plan unsafe. Never synthesize a lossy name.
        let name = item.file_name().into_string().map_err(|name| io::Error::new(
            io::ErrorKind::InvalidData, format!("Не удалось точно прочитать имя «{}»",name.to_string_lossy())))?;
        use std::collections::btree_map::Entry as Slot;
        match entries.entry(name.to_lowercase()) {
            Slot::Vacant(slot) => {
                slot.insert(Entry { name, is_dir: meta.is_dir(), size: meta.len(), modified: meta.modified().ok(), identity });
            }
            Slot::Occupied(slot) => return Err(io::Error::new(io::ErrorKind::InvalidData,
                format!("Имена «{}» и «{name}» совпадают без учёта регистра",slot.get().name))),
        }
    }
    Ok(entries)
}

fn at(path: &Path, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("Сравнение неполное: {}: {error}", path.display()))
}

fn seconds(time: Option<SystemTime>) -> u64 {
    time.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
}

/// Every difference between `left` and `right`, sorted by path. Stops early
/// with an error when `cancel` is set or any subtree cannot be read.
pub fn compare(left: &Path, right: &Path, cancel: &AtomicBool) -> io::Result<Vec<Row>> {
    let mut rows = Vec::new();
    walk(left, right, Path::new(""), cancel, &mut rows)?;
    check_cancel(cancel)?;
    Ok(rows)
}

fn walk(left: &Path, right: &Path, relative: &Path, cancel: &AtomicBool, rows: &mut Vec<Row>) -> io::Result<()> {
    let a = read(&left.join(relative),cancel).map_err(|error| at(&left.join(relative), error))?;
    let b = read(&right.join(relative),cancel).map_err(|error| at(&right.join(relative), error))?;
    check_cancel(cancel)?;
    let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
    keys.sort(); keys.dedup();
    for key in keys {
        check_cancel(cancel)?;
        let name = &a.get(key).or_else(|| b.get(key)).unwrap().name;
        let path = relative.join(&name);
        let side = |e: &Entry| Side { size: e.size, modified: e.modified, identity: e.identity };
        match (a.get(key), b.get(key)) {
            (Some(l), None) => rows.push(Row { relative: path, is_dir: l.is_dir, left: Some(side(l)), right: None, difference: Difference::OnlyLeft }),
            (None, Some(r)) => rows.push(Row { relative: path, is_dir: r.is_dir, left: None, right: Some(side(r)), difference: Difference::OnlyRight }),
            (Some(l), Some(r)) if l.is_dir && r.is_dir => walk(left, right, &path, cancel, rows)?,
            (Some(l), Some(r)) if l.is_dir != r.is_dir => {
                // A file against a folder: shown, never copied over each other.
                rows.push(Row { relative: path, is_dir: l.is_dir, left: Some(side(l)), right: Some(side(r)), difference: Difference::TypeDiffers });
            }
            (Some(l), Some(r)) => {
                let (lt, rt) = (seconds(l.modified), seconds(r.modified));
                let difference = if lt > rt + TIME_SLACK { Some(Difference::LeftNewer) }
                    else if rt > lt + TIME_SLACK { Some(Difference::RightNewer) }
                    else if l.size != r.size { Some(Difference::SizeDiffers) }
                    else { None };
                if let Some(difference) = difference {
                    rows.push(Row { relative: path, is_dir: false, left: Some(side(l)), right: Some(side(r)), difference });
                }
            }
            (None, None) => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn touch(path: &Path, content: &[u8], age_seconds: u64) {
        fs::write(path, content).unwrap();
        let time = SystemTime::now() - Duration::from_secs(age_seconds);
        filetime::set_file_mtime(path, filetime::FileTime::from_system_time(time)).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn links_are_reported_as_unsupported_instead_of_silently_skipped() {
        let (left, right) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::os::unix::fs::symlink(right.path(), left.path().join("link")).unwrap();
        assert!(compare(left.path(), right.path(), &AtomicBool::new(false)).unwrap_err().to_string().contains("link"));
    }

    #[test]
    #[cfg(unix)]
    fn unreadable_subtree_never_claims_that_the_roots_match() {
        use std::os::unix::fs::PermissionsExt;
        let (left, right) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for root in [left.path(), right.path()] { fs::create_dir(root.join("private")).unwrap(); }
        fs::write(left.path().join("private/different.txt"), b"x").unwrap();
        let blocked = right.path().join("private");
        fs::set_permissions(&blocked, fs::Permissions::from_mode(0)).unwrap();
        // Root can read mode 000 directories, so this fixture needs an ordinary user.
        let cannot_read = fs::read_dir(&blocked).is_err();
        let result = compare(left.path(), right.path(), &AtomicBool::new(false));
        fs::set_permissions(&blocked, fs::Permissions::from_mode(0o700)).unwrap();
        if cannot_read {
            let error = result.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
            assert!(error.to_string().contains("private"));
        }
    }

    #[test]
    fn ordinary_case_difference_across_two_sides_can_still_match() {
        let (left, right) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        touch(&left.path().join("Отчёт.dwg"), b"a", 100);
        touch(&right.path().join("отчёт.dwg"), b"a", 100);
        assert!(compare(left.path(), right.path(), &AtomicBool::new(false)).unwrap().is_empty());
    }

    #[test]
    #[cfg(target_os="linux")]
    fn ambiguous_names_on_one_side_do_not_hide_files_or_unlock_sync() {
        let (left, right) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for root in [left.path(),right.path()] {
            fs::create_dir(root.join("РД")).unwrap();
            touch(&root.join("РД/Отчёт.dwg"), b"x", 100);
        }
        touch(&right.path().join("РД/отчёт.dwg"), b"y", 100);
        for (a,b) in [(left.path(),right.path()),(right.path(),left.path())] {
            let error = compare(a,b,&AtomicBool::new(false)).unwrap_err();
            assert_eq!(error.kind(),io::ErrorKind::InvalidData);
            for label in ["РД","Отчёт.dwg","отчёт.dwg"] { assert!(error.to_string().contains(label),"{error}"); }
        }
    }

    #[test]
    #[cfg(unix)]
    fn invalid_utf8_must_not_create_a_different_source_path() {
        use std::os::unix::ffi::OsStrExt;
        let (left, right) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        touch(&left.path().join(std::ffi::OsStr::from_bytes(b"plan\xff.dwg")), b"x", 100);
        let error = compare(left.path(),right.path(),&AtomicBool::new(false)).unwrap_err();
        assert_eq!(error.kind(),io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("plan"));
    }

    #[test]
    fn cancellation_is_not_a_successful_empty_comparison() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(compare(dir.path(), dir.path(), &AtomicBool::new(true)).unwrap_err().kind(), io::ErrorKind::Interrupted);
    }

    #[test]
    fn cancellation_between_sides_stops_before_another_directory_open() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        assert!(read(dir.path(),&cancel).is_ok());
        cancel.store(true,Ordering::Relaxed);
        let error = read(&dir.path().join("unavailable"),&cancel).err().unwrap();
        assert_eq!(error.kind(),io::ErrorKind::Interrupted);
    }

    #[test]
    fn file_against_folder_is_not_a_size_difference() {
        let (left,right) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        fs::create_dir(left.path().join("A")).unwrap();
        fs::write(right.path().join("A"),b"file").unwrap();
        fs::write(left.path().join("B"),b"file").unwrap();
        fs::create_dir(right.path().join("B")).unwrap();
        let rows = compare(left.path(),right.path(),&AtomicBool::new(false)).unwrap();
        assert_eq!(rows.len(),2);
        assert!(rows.iter().all(|row| row.difference == Difference::TypeDiffers));
        assert_eq!(rows[0].directory_sides(),(true,false));
        assert_eq!(rows[1].directory_sides(),(false,true));
    }

    #[test]
    fn finds_missing_newer_and_changed_files_in_subfolders() {
        let (left, right) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for root in [left.path(), right.path()] { fs::create_dir(root.join("Расчёты")).unwrap(); }
        touch(&left.path().join("same.txt"), b"x", 100);
        touch(&right.path().join("same.txt"), b"x", 100);
        touch(&left.path().join("only_left.docx"), b"x", 100);
        fs::create_dir(right.path().join("Новая папка")).unwrap();
        touch(&left.path().join("Расчёты/model_v_1_6.xlsx"), b"new", 10);
        touch(&right.path().join("Расчёты/model_v_1_6.xlsx"), b"old", 500);
        touch(&left.path().join("Расчёты/size.txt"), b"abc", 100);
        touch(&right.path().join("Расчёты/size.txt"), b"abcdef", 100);
        let rows = compare(left.path(), right.path(), &AtomicBool::new(false)).unwrap();
        let found: Vec<(String, Difference)> = rows.iter().map(|r| (r.relative.to_string_lossy().replace('\\', "/"), r.difference)).collect();
        assert_eq!(found, vec![
            ("only_left.docx".into(), Difference::OnlyLeft),
            ("Новая папка".into(), Difference::OnlyRight),
            ("Расчёты/model_v_1_6.xlsx".into(), Difference::LeftNewer),
            ("Расчёты/size.txt".into(), Difference::SizeDiffers),
        ]);
        assert!(rows.iter().find(|r| r.difference == Difference::OnlyRight).unwrap().is_dir);
    }

    #[test]
    fn two_seconds_apart_is_the_same_time() {
        let (left, right) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        touch(&left.path().join("a.txt"), b"x", 101);
        touch(&right.path().join("a.txt"), b"x", 100);
        assert!(compare(left.path(), right.path(), &AtomicBool::new(false)).unwrap().is_empty());
    }
}
