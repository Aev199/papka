//! Zip and 7z archives shown as folders: `D:\Проект\Выдача.zip\Чертежи` is
//! the folder "Чертежи" inside the archive. Archives are only read here;
//! files leave them by extraction into a real folder.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{self, Read, Write};
use crate::operations::CopyControl;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use crate::browser::{Entry, Listing};


/// Whether the name says zip or 7z (the file itself is not read).
pub fn is_archive_name(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip") || ext.eq_ignore_ascii_case("7z"))
}

/// The archive file a path is in, and the path inside it ("" for its top),
/// with `/` between names. None for ordinary paths.
pub fn split(path: &Path) -> Option<(PathBuf, String)> {
    if !path.ancestors().any(is_archive_name) {
        return None;
    }
    let mut archive = PathBuf::new();
    let mut components = path.components();
    while let Some(component) = components.next() {
        archive.push(component);
        if matches!(component, Component::Normal(_)) && is_archive_name(&archive) && archive.is_file() {
            let inner: Vec<String> = components.map(|part| part.as_os_str().to_string_lossy().into_owned()).collect();
            return Some((archive, inner.join("/")));
        }
    }
    None
}

/// Whether `path` lies inside an archive (the archive file itself does not).
pub fn is_inside(path: &Path) -> bool {
    if !path.parent().is_some_and(|parent| parent.ancestors().any(is_archive_name)) {
        return false;
    }
    split(path).is_some_and(|(archive, _)| archive != path)
}

struct Item {
    name: String,
    is_dir: bool,
    size: u64,
    modified: Option<SystemTime>,
}

fn sevenz_error(error: sevenz_rust2::Error) -> io::Error {
    match error {
        sevenz_rust2::Error::PasswordRequired | sevenz_rust2::Error::MaybeBadPassword(_) =>
            io::Error::new(io::ErrorKind::PermissionDenied, "архив защищён паролем"),
        other => io::Error::other(format!("архив 7z не прочитан: {other}")),
    }
}

fn zip_error(error: zip::result::ZipError) -> io::Error {
    match error {
        zip::result::ZipError::Io(error) => error,
        zip::result::ZipError::UnsupportedArchive(what) => io::Error::other(format!("формат zip не поддерживается: {what}")),
        zip::result::ZipError::InvalidArchive(_) => io::Error::other("архив повреждён или это не zip"),
        other => io::Error::other(format!("архив zip не прочитан: {other}")),
    }
}

fn is_7z(archive: &Path) -> bool {
    archive.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("7z"))
}

/// Zip names are UTF-8 in new archives and the DOS code page (866 for
/// Russian Windows) in old ones.
fn zip_name(raw: &[u8]) -> String {
    match std::str::from_utf8(raw) {
        Ok(name) => name.to_owned(),
        Err(_) => raw.iter().map(|&byte| cp866(byte)).collect(),
    }
}

fn cp866(byte: u8) -> char {
    match byte {
        0x00..=0x7F => byte as char,
        0x80..=0xAF => char::from_u32(0x0410 + (byte - 0x80) as u32).unwrap_or('?'),
        0xE0..=0xEF => char::from_u32(0x0440 + (byte - 0xE0) as u32).unwrap_or('?'),
        0xF0 => 'Ё',
        0xF1 => 'ё',
        _ => '_',
    }
}

fn zip_time(time: zip::DateTime) -> Option<SystemTime> {
    let date = chrono::NaiveDate::from_ymd_opt(time.year() as i32, time.month() as u32, time.day() as u32)?;
    let local = date.and_hms_opt(time.hour() as u32, time.minute() as u32, time.second() as u32)?
        .and_local_timezone(chrono::Local).earliest()?;
    Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(local.timestamp().max(0) as u64))
}

/// Normalize harmless dot components and separators. Unsafe archive names
/// are excluded before constructing any virtual path or matching extraction.
fn clean(name: &str) -> String {
    let name = name.replace('\\', "/");
    if name.starts_with('/') { return String::new(); }
    let mut parts = Vec::new();
    for part in name.split('/').filter(|part| !part.is_empty() && *part != ".") {
        if crate::operations::validate_leaf_name(part).is_err() || part.contains(':') {
            return String::new();
        }
        parts.push(part);
    }
    parts.join("/")
}

fn items(archive: &Path) -> io::Result<Vec<Item>> {
    if is_7z(archive) {
        let read = sevenz_rust2::Archive::open(archive).map_err(sevenz_error)?;
        if read.files.len() > MAX_ENTRIES { return Err(limit_error()); }
        Ok(read.files.iter().filter(|file| !file.is_anti_item).map(|file| Item {
            name: clean(&file.name),
            is_dir: file.is_directory,
            size: file.size,
            modified: file.has_last_modified_date.then(|| file.last_modified_date.into()),
        }).collect())
    } else {
        let mut zip = zip::ZipArchive::new(fs::File::open(archive)?).map_err(zip_error)?;
        if zip.len() > MAX_ENTRIES { return Err(limit_error()); }
        let mut items = Vec::with_capacity(zip.len());
        for index in 0..zip.len() {
            let file = zip.by_index_raw(index).map_err(zip_error)?;
            items.push(Item {
                name: clean(&zip_name(file.name_raw())),
                is_dir: file.is_dir(),
                size: file.size(),
                modified: file.last_modified().and_then(zip_time),
            });
        }
        Ok(items)
    }
}

/// The contents of `inner` ("" for the top) of `archive`, as a folder listing.
/// Folders named only in the paths of their files are there too.
pub fn listing(archive: &Path, inner: &str) -> io::Result<Listing> {
    if !inner.is_empty() && clean(inner) != inner { return Err(io::Error::new(io::ErrorKind::InvalidInput, "Недопустимый путь в архиве")); }
    let prefix = if inner.is_empty() { String::new() } else { format!("{inner}/") };
    let mut children: BTreeMap<String, Entry> = BTreeMap::new();
    let mut found_inner = inner.is_empty();
    for item in crate::guard::catch("чтение архива", || items(archive))?? {
        if item.name.is_empty() { continue; }
        if item.name == inner { found_inner = true; continue; }
        let Some(rest) = item.name.strip_prefix(&prefix) else { continue };
        found_inner = true;
        let (name, deeper) = match rest.split_once('/') {
            Some((name, _)) => (name, true),
            None => (rest, false),
        };
        let is_dir = deeper || item.is_dir;
        let path = inner_path(archive, &format!("{prefix}{name}"));
        let entry = children.entry(name.to_owned()).or_insert_with(|| Entry {
            path, name: name.to_owned(), is_directory: is_dir, is_symlink: false, origin: None, hidden: false,
            size: 0, modified: None,
        });
        if deeper {
            entry.is_directory = true;
        } else {
            entry.is_directory |= item.is_dir;
            if !item.is_dir { entry.size = item.size; }
            entry.modified = entry.modified.or(item.modified);
        }
    }
    if !found_inner {
        return Err(io::Error::new(io::ErrorKind::NotFound, format!("в архиве нет папки «{inner}»")));
    }
    Ok(Listing { entries: children.into_values().collect(), truncated: false })
}

/// The path shown for `inner` of `archive`.
pub fn inner_path(archive: &Path, inner: &str) -> PathBuf {
    let mut path = archive.to_path_buf();
    for part in inner.split('/').filter(|part| !part.is_empty()) { path.push(part); }
    path
}

/// A name inside the archive made safe as a relative path: no `..`, no
/// drive or root, no characters Windows forbids.
fn safe_relative(name: &str) -> Option<PathBuf> {
    let mut path = PathBuf::new();
    for part in name.split('/') {
        if part.is_empty() || part == "." { continue; }
        if part == ".." || part.contains(':') { return None; }
        let part: String = part.chars().map(|c| if "<>\"|?*".contains(c) || c.is_control() { '_' } else { c }).collect();
        let part = part.trim_end_matches([' ', '.']);
        if crate::operations::validate_leaf_name(part).is_err() { return None; }
        path.push(part);
    }
    (!path.as_os_str().is_empty()).then_some(path)
}

// Limit actual decoded data, not only archive header claims. Solid 7z
// entries traversed to reach a selection consume the same budget.
const MAX_DECODED: u64 = 64 * 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 100_000;

fn limit_error() -> io::Error {
    io::Error::other("Превышен безопасный предел распаковки (64 ГиБ или 100 000 записей)")
}

fn copy_bounded(input: &mut dyn Read, output: &mut dyn Write, control: &CopyControl,
    decoded: &mut u64, max: u64) -> io::Result<()> {
    let mut buffer = [0u8; 64 * 1024];
    loop {
        control.check()?;
        let n = input.read(&mut buffer)?;
        if n == 0 { return Ok(()); }
        let next = decoded.checked_add(n as u64).filter(|value| *value <= max).ok_or_else(limit_error)?;
        control.check()?;
        output.write_all(&buffer[..n])?;
        *decoded = next;
        control.add_copied_bytes(n as u64);
    }
}

fn publish(source: &Path, target: &Path) -> io::Result<()> {
    #[cfg(windows)]
    { crate::operations::safe_rename(source, target) }
    #[cfg(not(windows))]
    {
        // The desktop is Windows; keep the portable core usable without
        // overwriting an existing file or directory on other platforms.
        if source.is_dir() {
            fs::create_dir(target)?;
            for child in fs::read_dir(source)? {
                let child = child?;
                publish(&child.path(), &target.join(child.file_name()))?;
            }
            Ok(())
        } else {
            fs::hard_link(source, target)
        }
    }
}

#[derive(Debug)]
struct PublishFailure {
    destination: PathBuf,
    error: io::Error,
    completed: usize,
}

impl std::fmt::Display for PublishFailure {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "Не удалось опубликовать «{}»: {}. Уже завершённых элементов: {}",
            self.destination.display(), self.error, self.completed)
    }
}
impl std::error::Error for PublishFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> { Some(&self.error) }
}

/// A multi-item extraction may already have published complete items.
/// The UI must not infer this from the localized message.
pub fn published_before_error(error: &io::Error) -> usize {
    error.get_ref().and_then(|cause|cause.downcast_ref::<PublishFailure>())
        .map_or(0,|failure|failure.completed)
}

/// Rename each complete staged top without replacing an existing object.
/// In case of a publish-time failure, already published complete items
/// remain intact and the error explicitly reports their count.
fn publish_tops(tops: &[(PathBuf, PathBuf)], target: &Path) -> io::Result<Vec<PathBuf>> {
    let mut created = Vec::new();
    for (name, source) in tops {
        if !source.exists() { continue; }
        let destination = crate::operations::free_destination(target, name, &created);
        if let Err(error) = publish(source, &destination) {
            return Err(io::Error::other(PublishFailure {
                destination, error, completed: created.len(),
            }));
        }
        created.push(destination);
    }
    Ok(created)
}

/// Existing callers (preview/open/clipboard) inherit the same limits and staging.
pub fn extract(archive: &Path, items: &[String], target: &Path) -> io::Result<Vec<PathBuf>> {
    extract_controlled(archive, items, target, &CopyControl::default())
}

pub fn extract_controlled(archive: &Path, selected: &[String], target: &Path,
    control: &CopyControl) -> io::Result<Vec<PathBuf>> {
    crate::guard::catch("распаковка архива", || {
        extract_unguarded(archive, selected, target, control, None, MAX_DECODED)
    })?
}

/// Extract the whole archive into one newly named folder. The final folder
/// is not created until decoding has completed successfully.
pub fn extract_archive_to_folder(archive: &Path, target: &Path, control: &CopyControl) -> io::Result<PathBuf> {
    crate::guard::catch("распаковка архива", || {
        control.check()?;
        let stem = archive.file_stem().and_then(|s| s.to_str()).unwrap_or("Архив");
        let name = safe_relative(stem).filter(|p| p.components().count() == 1)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Недопустимое имя папки архива"))?;
        let top = listing(archive, "")?;
        let selected: Vec<_> = top.entries.into_iter().map(|entry| entry.name).collect();
        let mut created = extract_unguarded(archive, &selected, target, control, Some(name), MAX_DECODED)?;
        created.pop().ok_or_else(|| io::Error::other("Папка не извлечена"))
    })?
}

fn extract_unguarded(archive: &Path, selected: &[String], target: &Path,
    control: &CopyControl, whole: Option<PathBuf>, max: u64) -> io::Result<Vec<PathBuf>> {
    control.check()?;
    if !target.is_dir() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "папки для извлечения нет"));
    }
    let stage = tempfile::Builder::new().prefix(".filemanager-archive-")
        .suffix(".fm-partial").tempdir_in(target)?;
    let output = stage.path().join("output");
    fs::create_dir(&output)?;
    // Separate selected roots by index, even if their leaf names coincide.
    // When extracting the whole archive keep all contents in one staged tree.
    let mut seen = HashSet::new();
    let mut tops = Vec::new();
    for item in selected {
        let item = clean(item);
        if item.is_empty() { continue; }
        if !seen.insert(item.clone()) { continue; }
        let name = item.rsplit('/').next().unwrap_or(&item);
        let Some(name) = safe_relative(name) else { continue };
        let root = if whole.is_some() { output.join(&name) }
            else { output.join(tops.len().to_string()).join(&name) };
        tops.push((item, name, root));
    }
    // Look up ancestors by path, not a linear scan over every selected
    // root for every archive member. Preserve the first matching selection.
    let roots: HashMap<&str, usize> = tops.iter().enumerate()
        .map(|(index, (item, _, _))| (item.as_str(), index)).collect();
    let destination = |name: &str| -> Option<PathBuf> {
        if name.is_empty() { return None; }
        let mut best = roots.get(name).copied();
        for (end, _) in name.match_indices('/') {
            if let Some(&index) = roots.get(&name[..end]) {
                best = Some(best.map_or(index, |old| old.min(index)));
            }
        }
        let (item, _, top) = &tops[best?];
        if name == item { return Some(top.clone()); }
        let rest = name.strip_prefix(item.as_str())?.strip_prefix('/')?;
        safe_relative(rest).map(|rest| top.join(rest))
    };
    // Estimate decoding work: ZIP can skip unselected entries; solid 7z cannot.
    let metadata = items(archive)?;
    if whole.is_some() && metadata.iter().any(|item| item.name.is_empty()) {
        return Err(io::Error::new(io::ErrorKind::InvalidData,
            "Архив содержит недопустимые имена. Извлеките безопасные файлы выборочно."));
    }
    if metadata.len() > MAX_ENTRIES { return Err(limit_error()); }
    let solid = is_7z(archive);
    let mut total = 0u64;
    for item in &metadata {
        control.check()?;
        if !item.is_dir && (solid || destination(&item.name).is_some()) {
            total = total.checked_add(item.size).filter(|size| *size <= max).ok_or_else(limit_error)?;
        }
    }
    control.begin_archive(archive, total);
    let mut decoded = 0u64;
    let mut written = 0usize;
    let mut write = |path: Option<PathBuf>, is_dir: bool, reader: &mut dyn Read, modified: Option<SystemTime>| -> io::Result<()> {
        control.check()?;
        let Some(path) = path else {
            if !is_dir { copy_bounded(reader, &mut io::sink(), control, &mut decoded, max)?; }
            return Ok(());
        };
        if is_dir {
            fs::create_dir_all(&path)?;
        } else {
            if let Some(parent) = path.parent() { fs::create_dir_all(parent)?; }
            let mut file = fs::File::create_new(&path)?;
            copy_bounded(reader, &mut file, control, &mut decoded, max)?;
            drop(file);
            if let Some(modified) = modified {
                let _ = filetime::set_file_mtime(&path, filetime::FileTime::from_system_time(modified));
            }
        }
        written += 1;
        Ok(())
    };
    if solid {
        let mut reader = sevenz_rust2::ArchiveReader::open(archive, sevenz_rust2::Password::empty()).map_err(sevenz_error)?;
        let mut failure = None;
        let mut count = 0;
        let result = reader.for_each_entries(|file, data| {
            count += 1;
            if count > MAX_ENTRIES { failure = Some(limit_error()); return Ok(false); }
            if file.is_anti_item { return Ok(true); }
            let modified = file.has_last_modified_date.then(|| file.last_modified_date.into());
            if let Err(error) = write(destination(&clean(&file.name)), file.is_directory, data, modified) {
                failure = Some(error);
                return Ok(false);
            }
            Ok(true)
        });
        if let Some(error) = failure { return Err(error); }
        result.map_err(sevenz_error)?;
    } else {
        let mut zip = zip::ZipArchive::new(fs::File::open(archive)?).map_err(zip_error)?;
        if zip.len() > MAX_ENTRIES { return Err(limit_error()); }
        for index in 0..zip.len() {
            control.check()?;
            let name = clean(&zip_name(zip.by_index_raw(index).map_err(zip_error)?.name_raw()));
            let Some(path) = destination(&name) else { continue };
            let mut file = zip.by_index(index).map_err(|error| match error {
                zip::result::ZipError::UnsupportedArchive(what) if what.contains("Password") || what.contains("encrypted") =>
                    io::Error::new(io::ErrorKind::PermissionDenied, "архив защищён паролем"),
                other => zip_error(other),
            })?;
            let (is_dir, modified) = (file.is_dir(), file.last_modified().and_then(zip_time));
            write(Some(path), is_dir, &mut file, modified)?;
        }
    }
    if written == 0 && !selected.is_empty() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "в архиве нет выбранных файлов"));
    }
    // Commit point: no cancellation during the short publication sequence.
    // Never delete a published path to roll back; another process may use it.
    control.check()?;
    let publish_list = match whole {
        Some(name) => vec![(name, output)],
        None => tops.into_iter().map(|(_, name, root)| (name, root)).collect(),
    };
    publish_tops(&publish_list, target)
}

/// Default archive file name for a selection of items (pure, no disk I/O).
pub fn default_zip_name(sources: &[PathBuf], single_is_dir: bool) -> String {
    let base = match sources {
        [single] => {
            if single_is_dir {
                single.file_name().map(|n| n.to_string_lossy().into_owned())
            } else {
                single.file_stem().or_else(|| single.file_name()).map(|n| n.to_string_lossy().into_owned())
            }
        }
        [first, ..] => first.parent().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()),
        [] => None,
    }
    .filter(|name| !name.trim().is_empty())
    .unwrap_or_else(|| "Архив".to_owned());
    let cleaned = base.trim_end_matches([' ', '.']);
    let stem = if cleaned.is_empty() { "Архив" } else { cleaned };
    if stem.to_ascii_lowercase().ends_with(".zip") {
        stem.to_owned()
    } else {
        format!("{stem}.zip")
    }
}

fn zip_datetime(time: Option<std::time::SystemTime>) -> Option<zip::DateTime> {
    use chrono::{Datelike, Timelike};
    let dt: chrono::DateTime<chrono::Local> = time?.into();
    let year = u16::try_from(dt.year()).ok()?.clamp(1980, 2107);
    zip::DateTime::from_date_and_time(
        year,
        dt.month() as u8,
        dt.day() as u8,
        dt.hour() as u8,
        dt.minute() as u8,
        dt.second() as u8,
    )
    .ok()
}

/// Creates a `.zip` archive in `destination_dir` from `sources` (files and
/// folders). Writes to a temporary file first and publishes atomically without
/// overwriting an existing archive. Rejects symlinks, Windows junctions,
/// unknown reparse points, and colliding entry names.
pub fn create_zip(
    sources: &[PathBuf],
    destination_dir: &Path,
    archive_name: &str,
    control: &CopyControl,
) -> io::Result<PathBuf> {
    crate::guard::catch("создание архива", || {
        create_zip_unguarded(sources, destination_dir, archive_name, control, || {})
    })?
}

#[derive(PartialEq, Eq)]
struct ZipItem {
    src: PathBuf,
    zip_path: String,
    identity: (u64, u64),
    is_dir: bool,
    size: u64,
    modified: SystemTime,
    created: Option<SystemTime>,
}

fn zip_changed(path: &Path) -> io::Error {
    io::Error::other(format!("Источник изменился при упаковке: {}", path.display()))
}

fn zip_plan(sources: &[PathBuf], control: &CopyControl, limit: usize) -> io::Result<(Vec<ZipItem>, u64)> {
    let mut entries = Vec::new();
    let mut total = 0u64;
    let mut seen = HashSet::new();
    for source in sources {
        control.check()?;
        crate::folder_copy::checked_metadata(source)?;
        let parent = source.parent().ok_or_else(|| io::Error::other("Нельзя упаковать корень диска"))?;
        for next in walkdir::WalkDir::new(source).follow_root_links(false).follow_links(false) {
            control.check()?;
            let entry = next.map_err(io::Error::other)?;
            if entries.len() >= limit { return Err(limit_error()); }
            let path = entry.path();
            let mut zip_path = String::new();
            for part in path.strip_prefix(parent).map_err(io::Error::other)?.components() {
                let name = part.as_os_str().to_str().filter(|n| crate::operations::validate_leaf_name(n).is_ok())
                    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput,
                        format!("Недопустимое имя для ZIP: {}", path.display())))?;
                if !zip_path.is_empty() { zip_path.push('/'); }
                zip_path.push_str(name);
            }
            if !seen.insert(zip_path.to_lowercase()) {
                return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("совпадающие имена в архиве: {zip_path}")));
            }
            let meta = crate::folder_copy::checked_metadata(path)?;
            let (identity, stamp) = crate::undo_snapshot::identity(path)?;
            if meta.file_type() != stamp.file_type() || entry.file_type() != stamp.file_type() {
                return Err(zip_changed(path));
            }
            let is_dir = stamp.is_dir();
            if is_dir { zip_path.push('/'); }
            let size = if is_dir { 0 } else { stamp.len() };
            total = total.checked_add(size).filter(|n| *n <= MAX_DECODED).ok_or_else(limit_error)?;
            entries.push(ZipItem { src: path.to_owned(), zip_path, identity, is_dir, size,
                modified: stamp.modified()?, created: stamp.created().ok() });
        }
    }
    entries.sort_unstable_by(|a,b| a.zip_path.cmp(&b.zip_path));
    Ok((entries, total))
}

impl ZipItem {
    fn verify_reader(&self, file: &fs::File) -> io::Result<()> {
        #[cfg(windows)]
        let (id, meta) = crate::undo_snapshot::opened_identity(file)?;
        #[cfg(unix)]
        let (id, meta) = {
            use std::os::unix::fs::MetadataExt;
            let m = file.metadata()?;
            ((m.dev(), m.ino()), m)
        };
        #[cfg(not(any(windows, unix)))]
        let (id, meta) = crate::undo_snapshot::identity(&self.src)?;
        if !meta.is_file() || self.identity != id || meta.len() != self.size
            || meta.modified()? != self.modified || meta.created().ok() != self.created {
            return Err(zip_changed(&self.src));
        }
        Ok(())
    }

    fn open(&self) -> io::Result<fs::File> {
        crate::folder_copy::checked_metadata(&self.src)?;
        let mut opts = fs::OpenOptions::new();
        opts.read(true);
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.custom_flags((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ};
            opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).share_mode(FILE_SHARE_READ);
        }
        let file = opts.open(&self.src)?;
        self.verify_reader(&file)?;
        Ok(file)
    }
}

fn create_zip_unguarded(
    sources: &[PathBuf],
    destination_dir: &Path,
    archive_name: &str,
    control: &CopyControl,
    after_plan: impl FnOnce(),
) -> io::Result<PathBuf> {
    if sources.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "не выбраны файлы для архива"));
    }
    let file_name = if archive_name.to_ascii_lowercase().ends_with(".zip") {
        archive_name.to_owned()
    } else {
        format!("{archive_name}.zip")
    };
    crate::operations::validate_leaf_name(&file_name)?;
    if sources.iter().any(|path| is_inside(path)) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "нельзя упаковать файлы прямо из открытого архива"));
    }
    if is_inside(destination_dir) || (is_archive_name(destination_dir) && destination_dir.is_file()) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "папка назначения находится внутри архива"));
    }

    let (entries, total_bytes) = zip_plan(sources, control, MAX_ENTRIES)?;
    after_plan();
    if entries.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "нет доступных файлов для упаковки"));
    }

    let first_source = &sources[0];
    control.begin_archive(first_source, total_bytes);

    let temp = tempfile::Builder::new()
        .prefix(".filemanager-zip-")
        .suffix(".fm-partial")
        .tempfile_in(destination_dir)?;
    let mut writer = zip::ZipWriter::new(temp);
    let mut buffer = [0u8; 64 * 1024];

    for item in &entries {
        control.check()?;
        let mut options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .large_file(item.size >= u32::MAX as u64);
        if let Some(dt) = zip_datetime(Some(item.modified)) {
            options = options.last_modified_time(dt);
        }
        if item.is_dir {
            writer.add_directory(item.zip_path.as_str(), options).map_err(zip_error)?;
            continue;
        }
        writer.start_file(item.zip_path.as_str(), options).map_err(zip_error)?;
        let mut reader = item.open()?;
        let mut remaining = item.size;
        loop {
            control.check()?;
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            remaining = remaining.checked_sub(read as u64).ok_or_else(|| zip_changed(&item.src))?;
            writer.write_all(&buffer[..read])?;
            control.add_copied_bytes(read as u64);
        }
        if remaining != 0 { return Err(zip_changed(&item.src)); }
        item.verify_reader(&reader)?;
    }

    let mut temp = writer.finish().map_err(zip_error)?;
    temp.as_file_mut().flush()?;
    temp.as_file_mut().sync_all()?;
    control.check()?;

    let (current, _) = zip_plan(sources, control, MAX_ENTRIES)?;
    if current != entries {
        let path = current.iter().zip(&entries).find(|(a,b)| a != b)
            .map(|(_,b)| b.src.as_path()).unwrap_or(first_source);
        return Err(zip_changed(path));
    }
    let final_path = crate::operations::free_destination(destination_dir, Path::new(&file_name), &[]);
    control.check()?;
    temp.persist_noclobber(&final_path).map_err(|err| err.error)?;
    Ok(final_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_files_are_reported_even_if_a_later_publication_fails() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        fs::create_dir(&target).unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        fs::write(&a,b"first").unwrap();
        fs::write(&b,b"second").unwrap();
        // Deliberately absent parent forces failure at publication, not decoding.
        let error = publish_tops(&[("a".into(),a),("absent/b".into(),b.clone())],&target).unwrap_err();
        assert_eq!(published_before_error(&error),1);
        assert!(error.to_string().contains("завершённых элементов: 1"));
        assert_eq!(fs::read(target.join("a")).unwrap(),b"first");
        assert_eq!(fs::read(&b).unwrap(),b"second");
        assert_eq!(published_before_error(&io::Error::other("неверный архив")),0);
    }

    use std::io::Write;

    fn sample_zip(path: &Path) { sample_zip_with_invalid(path, true); }
    fn sample_zip_with_invalid(path: &Path, invalid: bool) {
        let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("Чертежи/Лист 1.dwg", options).unwrap();
        zip.write_all(b"dwg").unwrap();
        zip.start_file("Чертежи/Узлы/Узел А.pdf", options).unwrap();
        zip.write_all(b"pdf").unwrap();
        zip.start_file("Записка.docx", options).unwrap();
        zip.write_all(b"docx!").unwrap();
        if invalid {
            zip.start_file("../escape.txt", options).unwrap();
            zip.write_all(b"no").unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn a_zip_reads_as_folders() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("Выдача.zip");
        sample_zip(&archive);
        let (found, inner) = split(&archive.join("Чертежи").join("Узлы")).unwrap();
        assert_eq!((found.as_path(), inner.as_str()), (archive.as_path(), "Чертежи/Узлы"));
        assert!(is_inside(&archive.join("Чертежи")));
        assert!(!is_inside(&archive));
        assert!(split(dir.path()).is_none());

        let top = listing(&archive, "").unwrap();
        let names: Vec<(&str, bool)> = top.entries.iter().map(|entry| (entry.name.as_str(), entry.is_directory)).collect();
        assert!(names.contains(&("Чертежи", true)));
        assert!(names.contains(&("Записка.docx", false)));
        assert!(!names.iter().any(|(name,_)| *name == ".."));
        assert_eq!(top.entries.iter().find(|entry| entry.name == "Записка.docx").unwrap().size, 5);
        let drawings = listing(&archive, "Чертежи").unwrap();
        assert_eq!(drawings.entries.len(), 2);
        assert_eq!(drawings.entries[0].path, archive.join("Чертежи").join("Лист 1.dwg"));
        assert!(listing(&archive, "Нет такой").is_err());
    }

    #[test]
    fn unsafe_member_names_never_become_virtual_paths() {
        for path in ["../a", "/absolute/a", r"C:\other\a", r"\\server\share\a", "nested/../../a", "NUL.txt", "file:stream", "name. "] {
            assert!(clean(path).is_empty(), "{path}");
        }
        assert_eq!(clean("./folder//file.txt"), "folder/file.txt");
    }

    #[test]
    fn extraction_keeps_folders_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("Выдача.zip");
        sample_zip(&archive);
        let target = dir.path().join("Сюда");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("Записка.docx"), b"mine").unwrap();
        let created = extract(&archive, &["Чертежи".into(), "Записка.docx".into(), "../escape.txt".into()], &target).unwrap();
        // Unsafe members are never exposed or extracted, even explicitly.
        assert_eq!(created, [target.join("Чертежи"), target.join("Записка (2).docx")]);
        assert!(!target.join("escape.txt").exists());
        assert!(extract(&archive, &["../escape.txt".into()], &target).is_err());
        assert_eq!(fs::read(target.join("Чертежи/Узлы/Узел А.pdf")).unwrap(), b"pdf");
        assert_eq!(fs::read(target.join("Записка.docx")).unwrap(), b"mine");
        assert!(!dir.path().join("escape.txt").exists());
        // One file from deep inside lands alone.
        let created = extract(&archive, &["Чертежи/Узлы/Узел А.pdf".into()], &target).unwrap();
        assert_eq!(created, [target.join("Узел А.pdf")]);
    }

    #[test]
    fn a_7z_reads_and_extracts() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("src");
        fs::create_dir_all(source.join("Расчёты")).unwrap();
        fs::write(source.join("Расчёты").join("Модель.lir"), b"model").unwrap();
        fs::write(source.join("readme.txt"), b"hi").unwrap();
        let archive = dir.path().join("Модель.7z");
        sevenz_rust2::compress_to_path(&source, &archive).unwrap();
        let top = listing(&archive, "").unwrap();
        assert!(top.entries.iter().any(|entry| entry.name == "Расчёты" && entry.is_directory));
        let target = dir.path().join("out");
        fs::create_dir(&target).unwrap();
        let created = extract(&archive, &["Расчёты".into()], &target).unwrap();
        assert_eq!(created, [target.join("Расчёты")]);
        assert_eq!(fs::read(target.join("Расчёты/Модель.lir")).unwrap(), b"model");
    }

    #[test]
    fn cancelled_or_oversize_extraction_does_not_publish_anything() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("test.zip");
        sample_zip(&archive);
        let target = dir.path().join("out");
        fs::create_dir(&target).unwrap();
        let chosen = vec!["Чертежи".into(), "Записка.docx".into()];
        let control = CopyControl::default();
        assert!(extract_unguarded(&archive, &chosen, &target, &control, None, 4).is_err());
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
        control.cancel();
        assert_eq!(extract_controlled(&archive, &chosen, &target, &control).unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    }

    #[test]
    fn actual_stream_limit_checks_before_writing_excess() {
        let control = CopyControl::default();
        let mut decoded = 0;
        let mut output = Vec::new();
        assert!(copy_bounded(&mut &b"012345"[..], &mut output, &control, &mut decoded, 5).is_err());
        assert!(output.is_empty());
    }

    #[test]
    fn selected_identical_leaf_names_are_numbered_without_merging() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("same.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for (name, data) in [("a/report.txt", b"first".as_slice()), ("b/report.txt", b"second".as_slice())] {
            zip.start_file(name, options).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
        let target = dir.path().join("out");
        fs::create_dir(&target).unwrap();
        let chosen = vec!["a/report.txt".into(), "b/report.txt".into()];
        let files = extract(&archive, &chosen, &target).unwrap();
        assert_eq!(files, [target.join("report.txt"), target.join("report (2).txt")]);
        assert_eq!(fs::read(&files[0]).unwrap(), b"first");
        assert_eq!(fs::read(&files[1]).unwrap(), b"second");
    }

    #[test]
    fn sanitized_collision_after_writing_keeps_destination_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("collision.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for name in ["folder/a?.txt", "folder/a*.txt"] {
            zip.start_file(name, options).unwrap();
            zip.write_all(b"data").unwrap();
        }
        zip.finish().unwrap();
        let target = dir.path().join("out");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("keep.txt"), b"mine").unwrap();
        assert!(extract(&archive, &["folder".into()], &target).is_err());
        assert_eq!(fs::read_dir(&target).unwrap().count(), 1);
        assert_eq!(fs::read(target.join("keep.txt")).unwrap(), b"mine");
    }

    #[test]
    fn whole_archive_with_unsafe_name_is_not_silently_published() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("test.zip");
        sample_zip(&archive);
        assert_eq!(extract_archive_to_folder(&archive, dir.path(), &CopyControl::default()).unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn whole_archive_is_published_as_one_numbered_folder() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("test.zip");
        sample_zip_with_invalid(&archive, false);
        fs::create_dir(dir.path().join("test")).unwrap();
        let output = extract_archive_to_folder(&archive, dir.path(), &CopyControl::default()).unwrap();
        assert_eq!(output, dir.path().join("test (2)"));
        assert_eq!(fs::read(output.join("Записка.docx")).unwrap(), b"docx!");
        assert!(!dir.path().join("escape.txt").exists());
    }

    #[test]
    fn old_russian_zip_names_are_read() {
        // "Отчёт" in code page 866.
        assert_eq!(zip_name(&[0x8E, 0xE2, 0xE7, 0xF1, 0xE2]), "Отчёт");
        assert_eq!(zip_name("Отчёт".as_bytes()), "Отчёт");
        assert!(safe_relative("a/../b").is_none());
        assert!(safe_relative("C:/x").is_none());
        assert_eq!(safe_relative("a/b?.txt").unwrap(), Path::new("a").join("b_.txt"));
    }

    #[test]
    fn default_zip_name_handles_single_and_multiple_items() {
        assert_eq!(default_zip_name(&[PathBuf::from("Проект/Смета.xlsx")], false), "Смета.zip");
        assert_eq!(default_zip_name(&[PathBuf::from("Проект/Чертежи.v2")], true), "Чертежи.v2.zip");
        assert_eq!(
            default_zip_name(&[PathBuf::from("Проект/a.txt"), PathBuf::from("Проект/b.txt")], false),
            "Проект.zip"
        );
        assert_eq!(default_zip_name(&[], false), "Архив.zip");
    }

    #[test]
    fn zip_refuses_changes_between_scan_and_publication() {
        for change in 0..3 {
            let d = tempfile::tempdir().unwrap();
            let root = d.path().join("project");
            fs::create_dir(&root).unwrap();
            let input = root.join("a.dwg");
            fs::write(&input, b"original").unwrap();
            let result = create_zip_unguarded(&[root.clone()], d.path(), "result", &CopyControl::default(), || {
                match change {
                    0 => fs::write(&input, b"").unwrap(),
                    1 => {
                        fs::rename(&input, d.path().join("old")).unwrap();
                        fs::write(&input, b"modified").unwrap();
                    }
                    _ => fs::write(root.join("new"), b"additional").unwrap(),
                }
            });
            assert!(result.is_err());
            assert!(!d.path().join("result.zip").exists());
            assert!(fs::read_dir(d.path()).unwrap().all(|f| !f.unwrap().file_name().to_string_lossy().ends_with(".fm-partial")));
        }
    }

    #[cfg(unix)]
    #[test]
    fn zip_rejects_late_link_and_never_skips_bad_names() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("project");
        fs::create_dir(&root).unwrap();
        let input = root.join("ok");
        fs::write(&input, b"original").unwrap();
        let bad = root.join("bad.");
        fs::write(&bad, b"unsupported").unwrap();
        for paths in [vec![input.clone(), bad.clone()], vec![root]] {
            let err = create_zip(&paths, d.path(), "bad", &CopyControl::default()).unwrap_err();
            assert!(err.to_string().contains("bad."));
        }
        assert!(create_zip_unguarded(&[input.clone()], d.path(), "late", &CopyControl::default(), || {
            fs::remove_file(&input).unwrap();
            std::os::unix::fs::symlink(&bad, &input).unwrap();
        }).is_err());
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
    }

    #[test]
    fn zip_limit_includes_loose_files_in_either_order() {
        let d = tempfile::tempdir().unwrap();
        let folder = d.path().join("folder");
        let file = d.path().join("file");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("inner"), b"1").unwrap();
        fs::write(&file, b"2").unwrap();
        let c = CopyControl::default();
        for paths in [[folder.clone(), file.clone()], [file, folder]] {
            assert_eq!(zip_plan(&paths, &c, 3).unwrap().0.len(), 3);
            assert!(zip_plan(&paths, &c, 2).is_err());
        }
    }

    #[test]
    fn create_zip_round_trips_and_avoids_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Записка.txt");
        let folder = dir.path().join("Чертежи");
        let nested = folder.join("Узлы");
        fs::create_dir_all(&nested).unwrap();
        fs::write(&file, b"hello").unwrap();
        fs::write(nested.join("Лист 1.dwg"), b"dwg-data").unwrap();

        let control = CopyControl::default();
        let first = create_zip(&[file.clone(), folder.clone()], dir.path(), "Выдача", &control).unwrap();
        assert_eq!(first, dir.path().join("Выдача.zip"));

        let second = create_zip(&[file.clone()], dir.path(), "Выдача.zip", &CopyControl::default()).unwrap();
        assert_eq!(second, dir.path().join("Выдача (2).zip"));

        // Preserves real modification timestamp instead of DOS epoch 1980.
        let mut reader = zip::ZipArchive::new(fs::File::open(&first).unwrap()).unwrap();
        let entry = reader.by_name("Записка.txt").unwrap();
        assert!(entry.last_modified().is_some_and(|dt| dt.year() >= 2020));
        drop(entry);

        let out = dir.path().join("out");
        fs::create_dir(&out).unwrap();
        let extracted = extract(&first, &["Записка.txt".into(), "Чертежи".into()], &out).unwrap();
        assert_eq!(extracted.len(), 2);
        assert_eq!(fs::read(out.join("Записка.txt")).unwrap(), b"hello");
        assert_eq!(fs::read(out.join("Чертежи/Узлы/Лист 1.dwg")).unwrap(), b"dwg-data");
    }

    #[test]
    fn create_zip_rejects_empty_invalid_collisions_and_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        fs::write(&file, b"data").unwrap();
        let sub = dir.path().join("sub");
        fs::create_dir(&sub).unwrap();
        let dup = sub.join("A.txt");
        fs::write(&dup, b"other").unwrap();

        assert!(create_zip(&[], dir.path(), "ok", &CopyControl::default()).is_err());
        assert!(create_zip(&[file.clone()], dir.path(), "../bad", &CopyControl::default()).is_err());

        let collision = create_zip(&[file.clone(), dup], dir.path(), "dup", &CopyControl::default()).unwrap_err();
        assert_eq!(collision.kind(), io::ErrorKind::AlreadyExists);
        assert!(!dir.path().join("dup.zip").exists());

        #[cfg(unix)]
        {
            let link = dir.path().join("link.txt");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            let err = create_zip(&[link], dir.path(), "sym", &CopyControl::default()).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
            assert!(!dir.path().join("sym.zip").exists());
        }

        let cancelled = CopyControl::default();
        cancelled.cancel();
        assert!(create_zip(&[file], dir.path(), "cancel", &cancelled).is_err());
        assert!(!dir.path().join("cancel.zip").exists());
    }
}
