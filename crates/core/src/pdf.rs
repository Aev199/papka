//! PDF pages for the quick look, drawn by the PDF engine built into Windows
//! (Windows.Data.Pdf, Windows 10 and later): nothing to install.

use std::io;
use std::path::Path;

/// Keep a single rendered page from allocating an unbounded buffer. The
/// requested page width is small, but unusually tall PDFs can still render a
/// very large PNG stream.
#[cfg(any(windows, test))]
const MAX_RENDERED_PAGE_BYTES: u64 = 32 * 1024 * 1024;

#[cfg(any(windows, test))]
fn checked_rendered_page_size(size: u64) -> io::Result<u32> {
    if size == 0 || size > MAX_RENDERED_PAGE_BYTES {
        return Err(io::Error::other("Недопустимый размер изображения страницы PDF"));
    }
    Ok(size as u32)
}

// Limit the WinRT bitmap before rendering, including very tall drawings.
// Leave normal pages at the requested resolution and preserve aspect ratio.
#[cfg(any(windows, test))]
fn render_width(requested: u32, width: f32, height: f32) -> io::Result<u32> {
    let ratio = f64::from(height) / f64::from(width);
    let pixels = f64::from(requested.min(2048)).min((8192. / ratio).floor());
    if !ratio.is_finite() || width <= 0. || height <= 0. || pixels < 1. {
        return Err(io::Error::other("Недопустимые размеры страницы PDF"));
    }
    Ok(pixels as u32)
}

/// Page `index` (from 0; past the end: the last) of the PDF, as PNG
/// `width` pixels wide, and the number of pages.
#[cfg(windows)]
pub fn render_page(path: &Path, index: u32, width: u32) -> io::Result<(u32, Vec<u8>)> {
    use windows::core::HSTRING;
    use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
    use windows::Storage::StorageFile;
    use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};

    let plain = crate::path_utils::normalize_extended_path(path);
    let run = || -> windows::core::Result<(u32, Vec<u8>)> {
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(plain.to_string_lossy().as_ref()))?.join()?;
        let document = PdfDocument::LoadFromFileAsync(&file)?.join()?;
        let pages = document.PageCount()?;
        let page = document.GetPage(index.min(pages.saturating_sub(1)))?;
        let options = PdfPageRenderOptions::new()?;
        let dimensions = page.Size()?;
        let width = render_width(width, dimensions.Width, dimensions.Height)
            .map_err(|e| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, e.to_string()))?;
        options.SetDestinationWidth(width)?;
        // PNG is the default encoding of a rendered page.
        let stream = InMemoryRandomAccessStream::new()?;
        page.RenderWithOptionsToStreamAsync(&stream, &options)?.join()?;
        let size = checked_rendered_page_size(stream.Size()?)
            .map_err(|e| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, e.to_string()))?;
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
        reader.LoadAsync(size)?.join()?;
        let mut png = vec![0; size as usize];
        reader.ReadBytes(&mut png)?;
        Ok((pages, png))
    };
    // WinRT needs a COM apartment. A thread of its own: the shared worker
    // threads also serve shell icons in single-threaded apartments, and an
    // apartment set here would stay on them.
    std::thread::scope(|scope| scope.spawn(|| {
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
        let initialised = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        let result = run().map_err(|error| io::Error::other(format!("PDF не открыт: {}", error.message())));
        if initialised { unsafe { CoUninitialize() }; }
        result
    }).join().unwrap_or_else(|_| Err(io::Error::other("PDF не открыт"))))
}

#[test]
fn scale_long_drawings_before_rendering() {
    assert_eq!(render_width(1400, 210., 297.).unwrap(), 1400);
    assert_eq!(render_width(1400, 1., 16.).unwrap(), 512);
    for height in [0., -1., f32::NAN, f32::INFINITY, 10000.] {
        assert!(render_width(1400, 1., height).is_err());
    }
}

#[test]
fn rendered_pdf_page_size_is_bounded_before_allocation() {
    assert_eq!(checked_rendered_page_size(1).unwrap(), 1);
    assert_eq!(checked_rendered_page_size(MAX_RENDERED_PAGE_BYTES).unwrap(), MAX_RENDERED_PAGE_BYTES as u32);
    assert!(checked_rendered_page_size(0).is_err());
    assert!(checked_rendered_page_size(MAX_RENDERED_PAGE_BYTES + 1).is_err());
    assert!(checked_rendered_page_size(u32::MAX as u64 + 1).is_err());
}

#[cfg(not(windows))]
pub fn render_page(_path: &Path, _index: u32, _width: u32) -> io::Result<(u32, Vec<u8>)> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "страницы PDF показывает только Windows"))
}
