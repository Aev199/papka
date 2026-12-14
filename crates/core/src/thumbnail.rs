//! Thumbnails from the Windows Shell (the same ones Explorer shows): PDF,
//! Office documents, videos and images, without our own decoders. Results
//! are cached as PNG files keyed by path, size and modification time.
//! Quick Look shares this budget for rendered PDF pages, keyed by PNG bytes.

use std::hash::{Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};

/// Maximum edge shared by thumbnail producers, isolated helpers and readers.
pub const MAX_EDGE: u32 = 512;
const CACHE_BYTES: u64 = 64 * 1024 * 1024;

pub fn validate_bitmap(width: u32, height: u32, edge: u32) -> io::Result<usize> {
    if !(1..=MAX_EDGE).contains(&edge) || width == 0 || height == 0 || width > edge || height > edge {
        return Err(io::Error::other("Thumbnail dimensions exceed the preview limit"));
    }
    (width as usize).checked_mul(height as usize).and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| io::Error::other("Thumbnail allocation overflow"))
}

pub fn validate_cached(path: &Path, edge: u32) -> io::Result<()> {
    use std::io::Read;
    crate::folder_copy::reject_link(path)?;
    let file = std::fs::File::open(path)?;
    if !file.metadata()?.is_file() || file.metadata()?.len() > 2 * 1024 * 1024 {
        return Err(io::Error::other("Thumbnail cache size exceeds limit"));
    }
    let mut bytes = Vec::new();
    file.take(2 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > 2 * 1024 * 1024 { return Err(io::Error::other("Thumbnail cache grew beyond limit")); }
    validate_bitmap(1, 1, edge)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(edge);
    limits.max_image_height = Some(edge);
    limits.max_alloc = Some(1024 * 1024);
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
    reader.limits(limits);
    let decoded = reader.decode().map_err(io::Error::other)?;
    validate_bitmap(decoded.width(), decoded.height(), edge)?;
    Ok(())
}

/// Accept only Papka's thumbnail keys and its existing Quick Look page names.
fn cache_file(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".png") else { return false };
    let hash = if let Some(pdf) = stem.strip_prefix("pdf-") {
        let Some((hash, page)) = pdf.split_once('-') else { return false };
        if (page.len() > 1 && page.starts_with('0')) || page.starts_with('+') || page.parse::<u32>().is_err() {
            return false;
        }
        hash
    } else { stem };
    hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Best effort: concurrent helpers may add entries and a Windows reader may
/// still hold a file open. The next publication retries cleanup.
pub(crate) fn prune_cache(cache: &Path, keep: &Path) -> io::Result<()> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(cache)? {
        let entry = entry?;
        if !entry.file_name().to_str().is_some_and(cache_file) { continue; }
        let meta = match entry.metadata() { // DirEntry::metadata does not follow symlinks
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue, // another helper pruned it
            result => result?,
        };
        if meta.is_file() { files.push((meta.modified().ok(), entry.path(), meta.len())); }
    }
    files.sort_by_key(|file| file.0);
    let mut count = files.len();
    let mut bytes: u64 = files.iter().map(|file| file.2).sum();
    for (_, path, size) in files {
        if count <= 256 && bytes <= CACHE_BYTES { break; }
        if path != keep && std::fs::remove_file(path).is_ok() { count -= 1; bytes = bytes.saturating_sub(size); }
    }
    Ok(())
}

pub fn cache_dir() -> PathBuf {
    crate::path_utils::app_data_dir().join("thumbnails")
}

/// The rendered page is already in memory. Key GPUI's asset by those bytes,
/// not the source's timestamp: an older render must not overwrite a newer one.
pub fn cache_pdf_page(page: u32, png: &[u8]) -> io::Result<PathBuf> {
    store_pdf_page(&cache_dir(), page, png)
}

/// Check the actual bytes without allocating a second page-sized buffer.
fn page_matches(path: &Path, png: &[u8]) -> io::Result<bool> {
    use std::io::Read;
    crate::folder_copy::reject_link(path)?;
    let mut file = std::fs::File::open(path)?;
    if file.metadata()?.len() != png.len() as u64 { return Ok(false); }
    let mut bytes = [0; 16 * 1024];
    for chunk in png.chunks(bytes.len()) {
        file.read_exact(&mut bytes[..chunk.len()])?;
        if &bytes[..chunk.len()] != chunk { return Ok(false); }
    }
    Ok(file.read(&mut [0])? == 0)
}

fn store_pdf_page(cache: &Path, page: u32, png: &[u8]) -> io::Result<PathBuf> {
    use std::io::Write;
    if png.is_empty() || png.len() as u64 > CACHE_BYTES {
        return Err(io::Error::other("Размер изображения страницы вне пределов кэша"));
    }
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    png.hash(&mut hash);
    let target = cache.join(format!("pdf-{:016x}-{page}.png", hash.finish()));
    let repair = match page_matches(&target, png) {
        Ok(true) => return Ok(target),
        Ok(false) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    std::fs::create_dir_all(cache)?;
    // Never truncate a page that the image loader may still be reading.
    let mut temporary = tempfile::NamedTempFile::new_in(cache)?;
    temporary.write_all(png)?;
    let saved = if repair { temporary.persist(&target) } else { temporary.persist_noclobber(&target) };
    if let Err(error) = saved {
        // A concurrent render may have won. Reuse only its complete output.
        if !page_matches(&target, png).unwrap_or(false) { return Err(error.error); }
    }
    let _ = prune_cache(cache, &target);
    Ok(target)
}

/// Cache file for `path` at its current size and modification time, so
/// an edited file gets a fresh thumbnail.
pub fn cache_path(cache: &Path, path: &Path, edge: u32) -> io::Result<PathBuf> {
    let meta = std::fs::metadata(path)?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    // Caches from the old Shell request can contain a generic file icon
    // instead of a preview. Never reuse those blobs as a real thumbnail.
    if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("dwg")) {
        "shell-thumbnail-only-v1".hash(&mut hasher);
    }
    path.hash(&mut hasher);
    meta.len().hash(&mut hasher);
    meta.modified().ok().hash(&mut hasher);
    edge.hash(&mut hasher);
    Ok(cache.join(format!("{:016x}.png", hasher.finish())))
}

/// Returns a cached or freshly made PNG thumbnail of at most `edge` pixels.
/// Blocks on the Shell: call from a background thread.
pub fn thumbnail(path: &Path, edge: u32) -> io::Result<PathBuf> {
    crate::guard::catch("миниатюра", || make_thumbnail(path, edge))?
}

fn make_thumbnail(path: &Path, edge: u32) -> io::Result<PathBuf> {
    validate_bitmap(1, 1, edge)?;
    crate::folder_copy::reject_link(path)?;
    let cache = cache_dir();
    let target = cache_path(&cache, path, edge)?;
    if validate_cached(&target, edge).is_ok() {
        prune_cache(&cache, &target)?;
        return Ok(target);
    }
    std::fs::create_dir_all(&cache)?;
    let (width, height, rgba) = render(path, edge)?;
    let bytes = validate_bitmap(width, height, edge)?;
    if rgba.len() != bytes { return Err(io::Error::other("Invalid thumbnail buffer")); }
    let temporary = tempfile::NamedTempFile::new_in(&cache)?;
    image::save_buffer_with_format(temporary.path(), &rgba, width, height, image::ColorType::Rgba8, image::ImageFormat::Png)
        .map_err(io::Error::other)?;
    validate_cached(temporary.path(), edge)?;
    temporary.persist(&target).map_err(|error| error.error)?;
    prune_cache(&cache, &target)?;
    Ok(target)
}

/// Drawings use the picture stored in the DWG; everything else the Shell.
fn render(path: &Path, edge: u32) -> io::Result<(u32, u32, Vec<u8>)> {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("dwg")) {
        let picture = crate::dwg::preview(path)?.thumbnail(edge, edge).to_rgba8();
        let (width, height) = picture.dimensions();
        return Ok((width, height, picture.into_raw()));
    }
    platform::render(path, edge)
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ,
    };
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{
        IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_THUMBNAILONLY,
    };

    pub fn render(path: &Path, edge: u32) -> io::Result<(u32, u32, Vec<u8>)> {
        struct Apartment;
        impl Drop for Apartment { fn drop(&mut self) { unsafe { CoUninitialize(); } } }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().map_err(io::Error::other)?;
            let _apartment = Apartment;
            let factory: IShellItemImageFactory =
                SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).map_err(io::Error::other)?;
            let size = SIZE { cx: edge as i32, cy: edge as i32 };
            // Ask for actual document content only. On failure the view
            // retains Papka's type-specific icon rather than a white page.
            let bitmap = factory.GetImage(size, SIIGBF_THUMBNAILONLY)
                .map_err(io::Error::other)?;
            let object = HGDIOBJ(bitmap.0);
            let mut info = BITMAP::default();
            let read = GetObjectW(object, std::mem::size_of::<BITMAP>() as i32, Some(&mut info as *mut _ as *mut _));
            if read == 0 || info.bmWidth <= 0 || info.bmHeight == 0 {
                let _ = DeleteObject(object);
                return Err(io::Error::other("Shell returned an empty thumbnail"));
            }
            let width = info.bmWidth as u32;
            let height = info.bmHeight.unsigned_abs();
            let bytes = match validate_bitmap(width, height, edge) {
                Ok(bytes) => bytes,
                Err(error) => { let _ = DeleteObject(object); return Err(error); }
            };
            let mut header = BITMAPINFO::default();
            header.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                // Negative height: rows top-down.
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            };
            let mut pixels = vec![0u8; bytes];
            let dc = CreateCompatibleDC(None);
            let lines = GetDIBits(dc, bitmap, 0, height, Some(pixels.as_mut_ptr() as *mut _), &mut header, DIB_RGB_COLORS);
            let _ = DeleteDC(dc);
            let _ = DeleteObject(object);
            if lines != height as i32 {
                return Err(io::Error::other("Could not read the thumbnail bitmap"));
            }
            // BGRA → RGBA. Bitmaps without alpha report 0 everywhere.
            let opaque = pixels.chunks_exact(4).all(|p| p[3] == 0);
            for p in pixels.chunks_exact_mut(4) {
                p.swap(0, 2);
                if opaque {
                    p[3] = 255;
                }
            }
            Ok((width, height, pixels))
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::*;

    pub fn render(_path: &Path, _edge: u32) -> io::Result<(u32, u32, Vec<u8>)> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "Shell thumbnails need Windows"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_pdf_render_cannot_replace_changed_pixels_for_the_same_page() {
        use image::ImageEncoder;
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("pages");
        let page = |shade: u8| {
            let mut bytes = Vec::new();
            image::codecs::png::PngEncoder::new(&mut bytes)
                .write_image(&[shade; 12], 2, 2, image::ColorType::Rgb8.into()).unwrap();
            bytes
        };
        let (light, dark) = (page(255), page(0));
        let before = store_pdf_page(&cache, 0, &light).unwrap();
        let after = store_pdf_page(&cache, 0, &dark).unwrap();
        assert_ne!(before, after);
        let stamp = filetime::FileTime::from_unix_time(1_700_000_000, 0);
        filetime::set_file_mtime(&before, stamp).unwrap();
        assert_eq!(store_pdf_page(&cache, 0, &light).unwrap(), before);
        assert_eq!(filetime::FileTime::from_last_modification_time(&std::fs::metadata(&before).unwrap()), stamp);
        assert_eq!(std::fs::read(&after).unwrap(), dark);
        std::fs::write(&before, vec![0; light.len()]).unwrap();
        assert_eq!(store_pdf_page(&cache, 0, &light).unwrap(), before);
        assert_eq!(std::fs::read(&before).unwrap(), light);
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 2);
        assert!(store_pdf_page(&cache, 0, b"").is_err());
        let legacy = cache.join("pdf-0000000000000000-4.png");
        std::fs::File::create(&legacy).unwrap().set_len(CACHE_BYTES).unwrap();
        let current = store_pdf_page(&cache, 4, &light).unwrap();
        assert!(!legacy.exists());
        assert_eq!(std::fs::read(current).unwrap(), light);
    }

    #[cfg(unix)]
    #[test]
    fn pdf_cache_neither_uses_nor_prunes_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        let target = store_pdf_page(&cache, 0, b"pixels").unwrap();
        let outside = dir.path().join("outside");
        std::fs::rename(&target, &outside).unwrap();
        std::os::unix::fs::symlink(&outside, &target).unwrap();
        assert!(store_pdf_page(&cache, 0, b"pixels").is_err());
        std::fs::File::create(&outside).unwrap().set_len(CACHE_BYTES + 1).unwrap();
        prune_cache(&cache, &cache.join("other")).unwrap();
        assert!(target.is_symlink());
        assert_eq!(std::fs::metadata(outside).unwrap().len(), CACHE_BYTES + 1);
    }

    #[test]
    fn concurrent_pdf_renders_reuse_one_complete_page() {
        let dir = tempfile::tempdir().unwrap();
        let pixels = vec![42; 128 * 1024];
        let barrier = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            let tasks: Vec<_> = (0..4).map(|_| scope.spawn(|| {
                barrier.wait();
                let page = store_pdf_page(dir.path(), 1, &pixels).unwrap();
                assert_eq!(std::fs::read(page).unwrap(), pixels);
            })).collect();
            for task in tasks { task.join().unwrap(); }
        });
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn pdf_pages_share_the_thumbnail_budget_but_lookalikes_are_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path();
        for page in 0..256 {
            std::fs::write(cache.join(format!("pdf-0123456789abcdef-{page}.png")), b"page").unwrap();
        }
        let keep = cache.join("0123456789abcdef.png");
        std::fs::write(&keep, b"thumbnail").unwrap();
        let unrelated = ["pdf-0123456789abcdef-001.png", "pdf-0123456789abcdef-x.png",
            "pdf-0123456789abcdef-4294967296.png", "pdf-0123456789abcdef-+1.png",
            "pdf-Эскиз-1.png", "pdf-0123456789abcdef-1.png.bak"];
        for name in unrelated { std::fs::write(cache.join(name), b"leave").unwrap(); }
        prune_cache(cache, &keep).unwrap();
        assert_eq!(std::fs::read_dir(cache).unwrap().count() - unrelated.len(), 256);
        assert!(keep.exists());
        let big = cache.join("pdf-0000000000000000-42.png");
        std::fs::File::create(&big).unwrap().set_len(64 * 1024 * 1024 + 1).unwrap();
        prune_cache(cache, &keep).unwrap();
        assert!(!big.exists());
        for name in unrelated { assert_eq!(std::fs::read(cache.join(name)).unwrap(), b"leave"); }
    }

    #[test]
    fn cache_eviction_limits_count_and_bytes_without_touching_other_files() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..257 { std::fs::write(dir.path().join(format!("{n:016x}.png")), b"cache").unwrap(); }
        let unrelated = dir.path().join("漢字漢字漢字x.png");
        std::fs::write(&unrelated, b"leave").unwrap();
        let keep = dir.path().join("0000000000000100.png");
        prune_cache(dir.path(), &keep).unwrap();
        assert!(keep.exists() && unrelated.exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 257);
        let big = dir.path().join("ffffffffffffffff.png");
        std::fs::File::create(&big).unwrap().set_len(64*1024*1024+1).unwrap();
        prune_cache(dir.path(), &keep).unwrap();
        assert!(!big.exists());
    }

    #[test]
    fn cache_key_changes_when_the_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, b"one").unwrap();
        let first = cache_path(dir.path(), &file, 256).unwrap();
        assert_eq!(first, cache_path(dir.path(), &file, 256).unwrap());
        assert_ne!(first, cache_path(dir.path(), &file, 128).unwrap());
        std::fs::write(&file, b"longer content").unwrap();
        assert_ne!(first, cache_path(dir.path(), &file, 256).unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn shell_renders_an_image_thumbnail() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("картинка.png");
        let pixels: Vec<u8> = (0..64 * 64).flat_map(|i| [(i % 256) as u8, 100, 200, 255]).collect();
        image::save_buffer(&file, &pixels, 64, 64, image::ColorType::Rgba8).unwrap();
        // Wine and some CI images have no thumbnail provider; that is fine.
        if let Ok((w, h, rgba)) = platform::render(&file, 48) {
            assert!(w > 0 && h > 0);
            assert_eq!(rgba.len(), (w * h * 4) as usize);
        }
    }
}
