//! Distinguish file-data storage filters from path redirection on Windows.
//! A reparse attribute alone does not mean the object is a symbolic link.
use std::{io, path::Path};

#[cfg(any(windows, test))]
const REPARSE_POINT: u32 = 0x400;
#[cfg(any(windows, test))]
const NAME_SURROGATE: u32 = 0x2000_0000;

/// Only explicitly supported, file-only storage filters are admitted. Unknown
/// tags (including NFS special objects), mount points and symlinks fail closed.
/// Values are specified by MS-FSCC 2.1.2.1 (Reparse Tags).
#[cfg(any(windows, test))]
fn validate(path: &Path, attributes: u32, tag: u32, regular_file: bool) -> io::Result<()> {
    if attributes & REPARSE_POINT == 0 { return Ok(()); }
    if tag & NAME_SURROGATE != 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!(
            "Windows junctions and reparse points are not supported (tag=0x{tag:08X}): {}", path.display())));
    }
    const SIS: u32 = 0x8000_0007;
    const DEDUP: u32 = 0x8000_0013;
    const WOF: u32 = 0x8000_0017;
    if regular_file && matches!(tag, SIS | DEDUP | WOF) { return Ok(()); }
    Err(io::Error::new(io::ErrorKind::Unsupported, format!(
        "Unsupported Windows reparse type (tag=0x{tag:08X}): {}", path.display())))
}

#[cfg(windows)]
pub(crate) fn check(path: &Path, metadata: &std::fs::Metadata) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    if metadata.file_attributes() & REPARSE_POINT == 0 { return Ok(()); }
    let (attributes, tag) = read_tag(path).map_err(|error| io::Error::new(error.kind(), format!(
        "Cannot inspect Windows reparse type: {}: {error}", path.display())))?;
    // Metadata already reported a reparse point: a conflicting tag query must
    // not silently downgrade it to an ordinary file.
    validate(path, attributes | REPARSE_POINT, if attributes & REPARSE_POINT != 0 { tag } else { 0 }, metadata.is_file() && attributes & 0x10 == 0)
}

#[cfg(windows)]
fn read_tag(path: &Path) -> io::Result<(u32, u32)> {
    use std::{fs::OpenOptions, os::windows::{fs::OpenOptionsExt, io::AsRawHandle}};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_SHARE_DELETE,
        FileAttributeTagInfo, GetFileInformationByHandleEx,
    };
    // Inspect the entry itself without following its final path component or
    // requesting file contents. Sharing avoids rejecting an unrelated reader.
    let by_handle = (|| {
        let file = OpenOptions::new().read(true).access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;
        let mut info: FILE_ATTRIBUTE_TAG_INFO = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandleEx(file.as_raw_handle(), FileAttributeTagInfo,
            (&mut info as *mut FILE_ATTRIBUTE_TAG_INFO).cast(), std::mem::size_of_val(&info) as u32) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((info.FileAttributes, info.ReparseTag))
    })();
    // Some SMB implementations expose tags through enumeration but not the
    // handle-info class. FindFirstFile is the documented alternative; never
    // treat a failed query or a zero tag on a reparse object as an ordinary file.
    match by_handle {
        Ok((attributes, tag)) if attributes & REPARSE_POINT != 0 && tag != 0 => Ok((attributes, tag)),
        _ => enumerated_tag(path),
    }
}

#[cfg(windows)]
fn enumerated_tag(path: &Path) -> io::Result<(u32, u32)> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{Foundation::INVALID_HANDLE_VALUE,
        Storage::FileSystem::{FindFirstFileW, FindClose, WIN32_FIND_DATAW}};
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut data: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
    let handle = unsafe { FindFirstFileW(wide.as_ptr(), &mut data) };
    if handle == INVALID_HANDLE_VALUE { return Err(io::Error::last_os_error()); }
    unsafe { FindClose(handle); }
    Ok((data.dwFileAttributes, data.dwReserved0))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn storage_files_are_not_junctions_and_unknown_tags_stay_blocked() {
        let path = Path::new("server/share/document.pdf");
        for tag in [0x8000_0007, 0x8000_0013, 0x8000_0017] {
            validate(path, REPARSE_POINT, tag, true).unwrap();
            assert!(validate(path, REPARSE_POINT, tag, false).is_err());
        }
        for tag in [0, 1, 2, 0xA000_0003, 0xA000_000C, 0x8000_0014, 0x8000_FFFF] {
            let error = validate(path, REPARSE_POINT, tag, true).unwrap_err().to_string();
            assert!(error.contains(&format!("0x{tag:08X}")) && error.contains("document.pdf"));
        }
        validate(path, 0, 0, true).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn storage_file_copies_alone_and_in_a_folder_and_moves() {
        use crate::operations::{Action, Plan};
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        std::fs::create_dir(&source).unwrap();
        let file = source.join("Документ.pdf");
        let bytes = b"Papka storage-filter regression fixture\n".repeat(16_384);
        std::fs::write(&file, &bytes).unwrap();
        let compact = std::process::Command::new("compact.exe")
            .args(["/c", "/exe:lzx", "/f", "/q"]).arg(&file).output().unwrap();
        // Hosted Windows Server volumes do not always expose WOF backing.
        // Independently inspect the entry; only an unavailable fixture may
        // fall back to exercising ordinary file transfers. Never ignore
        // an unexpected reparse tag or a failed query on a reparse entry.
        use std::os::windows::fs::MetadataExt;
        let metadata = std::fs::symlink_metadata(&file).unwrap();
        let (enumerated_attributes, _) = enumerated_tag(&file).unwrap();
        let has_reparse = (metadata.file_attributes() | enumerated_attributes) & REPARSE_POINT != 0;
        if has_reparse {
            assert!(compact.status.success(), "{}", String::from_utf8_lossy(&compact.stdout));
            let (attributes, tag) = read_tag(&file).unwrap();
            assert_ne!(attributes & REPARSE_POINT, 0, "tag query must detect the fixture");
            assert_eq!(tag, 0x8000_0017, "fixture must use the WOF filter");
            check(&file, &metadata).unwrap();
        } else {
            let diagnostic = format!("WOF fixture unavailable: status {}; stdout: {}; stderr: {}",
                compact.status, String::from_utf8_lossy(&compact.stdout),
                String::from_utf8_lossy(&compact.stderr));
            assert!(std::env::var_os("PAPKA_REQUIRE_WOF_FIXTURE").is_none(), "{diagnostic}");
            eprintln!("{diagnostic}; exercising ordinary copy/move instead");
        }
        let single = temp.path().join("single.pdf");
        Plan::prepare(Action::Copy, &file, Some(&single)).unwrap().execute().unwrap();
        assert_eq!(std::fs::read(&single).unwrap(), bytes);
        let tree = temp.path().join("tree-copy");
        Plan::prepare(Action::Copy, &source, Some(&tree)).unwrap().execute().unwrap();
        assert_eq!(std::fs::read(tree.join("Документ.pdf")).unwrap(), bytes);
        let moved = temp.path().join("moved.pdf");
        Plan::prepare(Action::Move, &file, Some(&moved)).unwrap().execute().unwrap();
        assert!(!file.exists());
        assert_eq!(std::fs::read(moved).unwrap(), bytes);
    }

    #[cfg(windows)]
    #[test]
    fn actual_junction_and_nested_junction_are_not_followed() {
        use crate::operations::{Action, Plan, CopyControl};
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");let outside = temp.path().join("outside");
        std::fs::create_dir(&source).unwrap();std::fs::create_dir(&outside).unwrap();
        let secret = outside.join("keep.txt");std::fs::write(&secret, b"keep").unwrap();
        let link = source.join("junction");
        let result = std::process::Command::new("cmd.exe").args(["/C", "mklink", "/J"])
            .arg(&link).arg(&outside).output().unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stdout));
        let target = temp.path().join("copy");
        for action in [Action::Copy, Action::Move] {
            assert!(Plan::prepare(action, &link, Some(&target)).is_err());
        }
        assert!(crate::folder_copy::copy_folder(&source, &target, &CopyControl::default()).is_err());
        assert!(!target.exists());assert_eq!(std::fs::read(secret).unwrap(), b"keep");
    }
}
