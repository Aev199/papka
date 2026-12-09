//! Size of a folder tree, counted on request or in the background. Links and
//! junctions are not followed, so nothing is counted twice or outside.
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FolderSize {
    pub bytes: u64,
    pub files: u64,
    pub folders: u64,
    /// False when some entries could not be read or counting was stopped:
    /// the real size is at least `bytes`.
    pub complete: bool,
}

/// Measure logical file sizes without opening file contents. Do not follow
/// links (including Windows directory reparse points); supported storage
/// filters on regular files still contribute their logical length.
pub fn measure(path: &Path, cancel: &AtomicBool) -> FolderSize {
    let mut size = FolderSize { complete: true, ..Default::default() };
    if cancel.load(Ordering::Relaxed) {
        size.complete = false;
        return size;
    }
    let Ok(root) = std::fs::symlink_metadata(path) else {
        size.complete = false;
        return size;
    };
    if !root.is_dir() || root.file_type().is_symlink() || !supported_entry(path, &root) {
        size.complete = false;
        return size;
    }
    let mut pending = vec![path.to_path_buf()];
    while let Some(folder) = pending.pop() {
        if cancel.load(Ordering::Relaxed) {
            size.complete = false;
            break;
        }
        // A directory may have changed while waiting in the pending stack.
        let Ok(meta) = std::fs::symlink_metadata(&folder) else {
            size.complete = false;
            continue;
        };
        if !meta.is_dir() || meta.file_type().is_symlink() || !supported_entry(&folder, &meta) {
            size.complete = false;
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&folder) else {
            size.complete = false;
            continue;
        };
        for entry in entries {
            if cancel.load(Ordering::Relaxed) {
                size.complete = false;
                return size;
            }
            let Ok(entry) = entry else { size.complete = false; continue };
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
                size.complete = false;
                continue;
            };
            if meta.file_type().is_symlink() { continue; }
            if !supported_entry(&entry.path(), &meta) {
                size.complete = false;
                continue;
            }
            if meta.is_dir() {
                size.folders = size.folders.saturating_add(1);
                pending.push(entry.path());
            } else if meta.is_file() {
                size.files = size.files.saturating_add(1);
                size.bytes = size.bytes.saturating_add(meta.len());
            }
        }
    }
    size
}

#[cfg(windows)]
fn supported_entry(path: &Path, meta: &std::fs::Metadata) -> bool {
    crate::reparse::check(path, meta).is_ok()
}

#[cfg(not(windows))]
fn supported_entry(_path: &Path, _meta: &std::fs::Metadata) -> bool { true }

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn counts_nested_files_and_stops_on_request() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("a/b")).unwrap();
        fs::write(dir.path().join("one.txt"), vec![0u8; 10]).unwrap();
        fs::write(dir.path().join("a/b/two.txt"), vec![0u8; 32]).unwrap();
        let size = measure(dir.path(), &AtomicBool::new(false));
        assert_eq!(size, FolderSize { bytes: 42, files: 2, folders: 2, complete: true });
        assert!(!measure(dir.path(), &AtomicBool::new(true)).complete);
    }

    #[test]
    fn missing_root_is_not_reported_as_an_empty_complete_folder() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!measure(&dir.path().join("missing"), &AtomicBool::new(false)).complete);
    }

    #[cfg(windows)]
    #[test]
    fn directory_junction_does_not_include_an_outside_tree() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("big.bin"), vec![0u8; 1000]).unwrap();
        let link = dir.path().join("junction");
        let result = std::process::Command::new("cmd.exe").args(["/C", "mklink", "/J"])
            .arg(&link).arg(outside.path()).output().unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stdout));
        assert_eq!(measure(dir.path(), &AtomicBool::new(false)).bytes, 0);
        let direct = measure(&link, &AtomicBool::new(false));
        assert_eq!(direct.bytes, 0);
        assert!(!direct.complete);
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("big.bin"), vec![0u8; 1000]).unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("link")).unwrap();
        assert_eq!(measure(dir.path(), &AtomicBool::new(false)).bytes, 0);
    }
}
