//! Soft wallpaper tint over native Mica or an opaque theme background.
//! Reads the current desktop wallpaper once off the UI thread, downscales it to a
//! tiny texture, applies a 3-pass separable box blur with a gentle saturation lift,
//! and returns a compact PNG ready for screen-aligned rendering.
use std::io::Cursor;
use std::path::{Path, PathBuf};

use image::{ImageEncoder, RgbImage, codecs::png::PngEncoder, imageops::FilterType};

const MAX_WALLPAPER_BYTES: u64 = 32 * 1024 * 1024;
const TARGET_MAX_EDGE: u32 = 128;
const BLUR_RADIUS: usize = 6;
const BLUR_PASSES: usize = 3;

/// Loads the current Windows desktop wallpaper and prepares a blurred Mica PNG.
/// Returns `None` on non-Windows systems or if no readable wallpaper exists.
pub fn load_mica_wallpaper_png() -> Option<Vec<u8>> {
    load_mica_wallpaper_png_from(&desktop_wallpaper_path()?)
}

#[cfg(windows)]
pub fn desktop_wallpaper_path() -> Option<PathBuf> {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let transcoded = PathBuf::from(appdata)
            .join("Microsoft")
            .join("Windows")
            .join("Themes")
            .join("TranscodedWallpaper");
        if transcoded.is_file() {
            return Some(transcoded);
        }
    }
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETDESKWALLPAPER, SystemParametersInfoW};
    let mut buf = [0u16; 1024];
    let ok = unsafe {
        SystemParametersInfoW(SPI_GETDESKWALLPAPER, buf.len() as u32, buf.as_mut_ptr().cast(), 0)
    };
    if ok == 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    if len == 0 {
        return None;
    }
    let path = PathBuf::from(std::ffi::OsString::from_wide(&buf[..len]));
    path.is_file().then_some(path)
}

#[cfg(not(windows))]
pub fn desktop_wallpaper_path() -> Option<PathBuf> {
    None
}

/// Decodes raw image bytes, downscales, blurs, and encodes a compact PNG for Mica.
pub fn prepare_mica_png(bytes: &[u8]) -> Option<Vec<u8>> {
    // Compressed size alone does not bound peak allocation. This is a
    // decorative layer: prefer the native backdrop over a huge decode.
    let reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    let (width, height) = reader.into_dimensions().ok()?;
    if u64::from(width) * u64::from(height) > 36_000_000 { return None; }
    let decoded = image::load_from_memory(bytes).ok()?.to_rgb8();
    let (w, h) = decoded.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let (tw, th) = scaled_dimensions(w, h, TARGET_MAX_EDGE);
    let mut small = image::imageops::resize(&decoded, tw, th, FilterType::Triangle);
    box_blur_rgb(&mut small, BLUR_RADIUS, BLUR_PASSES);
    boost_saturation(&mut small, 1.15);

    let mut out = Vec::new();
    let encoder = PngEncoder::new(Cursor::new(&mut out));
    encoder
        .write_image(small.as_raw(), tw, th, image::ExtendedColorType::Rgb8)
        .ok()?;
    Some(out)
}

fn scaled_dimensions(w: u32, h: u32, max_edge: u32) -> (u32, u32) {
    let longest = w.max(h).max(1);
    if longest <= max_edge {
        return (w.max(16), h.max(16));
    }
    let scale = max_edge as f32 / longest as f32;
    (
        ((w as f32 * scale).round() as u32).clamp(16, max_edge),
        ((h as f32 * scale).round() as u32).clamp(16, max_edge),
    )
}

/// Separable multi-pass box blur with edge clamping (approximates wide Gaussian blur).
fn box_blur_rgb(img: &mut RgbImage, radius: usize, passes: usize) {
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w == 0 || h == 0 || radius == 0 {
        return;
    }
    let mut src = img.as_raw().to_vec();
    let mut tmp = vec![0u8; src.len()];
    let denom = (radius * 2 + 1) as u32;

    for _ in 0..passes {
        // Horizontal pass
        for y in 0..h {
            let row = y * w * 3;
            let mut r = 0u32;
            let mut g = 0u32;
            let mut b = 0u32;
            for k in -(radius as isize)..=(radius as isize) {
                let x = k.clamp(0, (w - 1) as isize) as usize;
                let idx = row + x * 3;
                r += src[idx] as u32;
                g += src[idx + 1] as u32;
                b += src[idx + 2] as u32;
            }
            for x in 0..w {
                let out = row + x * 3;
                tmp[out] = (r / denom) as u8;
                tmp[out + 1] = (g / denom) as u8;
                tmp[out + 2] = (b / denom) as u8;

                let leave = x.saturating_sub(radius);
                let enter = (x + radius + 1).min(w - 1);
                let li = row + leave * 3;
                let ei = row + enter * 3;
                r = r + src[ei] as u32 - src[li] as u32;
                g = g + src[ei + 1] as u32 - src[li + 1] as u32;
                b = b + src[ei + 2] as u32 - src[li + 2] as u32;
            }
        }
        // Vertical pass
        for x in 0..w {
            let mut r = 0u32;
            let mut g = 0u32;
            let mut b = 0u32;
            for k in -(radius as isize)..=(radius as isize) {
                let y = k.clamp(0, (h - 1) as isize) as usize;
                let idx = (y * w + x) * 3;
                r += tmp[idx] as u32;
                g += tmp[idx + 1] as u32;
                b += tmp[idx + 2] as u32;
            }
            for y in 0..h {
                let out = (y * w + x) * 3;
                src[out] = (r / denom) as u8;
                src[out + 1] = (g / denom) as u8;
                src[out + 2] = (b / denom) as u8;

                let leave = y.saturating_sub(radius);
                let enter = (y + radius + 1).min(h - 1);
                let li = (leave * w + x) * 3;
                let ei = (enter * w + x) * 3;
                r = r + tmp[ei] as u32 - tmp[li] as u32;
                g = g + tmp[ei + 1] as u32 - tmp[li + 1] as u32;
                b = b + tmp[ei + 2] as u32 - tmp[li + 2] as u32;
            }
        }
    }
    img.as_mut().copy_from_slice(&src);
}

fn boost_saturation(img: &mut RgbImage, factor: f32) {
    for px in img.chunks_exact_mut(3) {
        let (r, g, b) = (px[0] as f32, px[1] as f32, px[2] as f32);
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        px[0] = (luma + (r - luma) * factor).clamp(0., 255.) as u8;
        px[1] = (luma + (g - luma) * factor).clamp(0., 255.) as u8;
        px[2] = (luma + (b - luma) * factor).clamp(0., 255.) as u8;
    }
}

/// Optional path helper kept testable across platforms.
pub fn load_mica_wallpaper_png_from(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if meta.len() == 0 || meta.len() > MAX_WALLPAPER_BYTES {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_WALLPAPER_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_WALLPAPER_BYTES { return None; }
    prepare_mica_png(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepares_compact_blurred_png_from_raw_image() {
        let mut src = RgbImage::new(320, 180);
        for (x, y, px) in src.enumerate_pixels_mut() {
            *px = image::Rgb([
                if x < 160 { 240 } else { 20 },
                if y < 90 { 180 } else { 40 },
                120,
            ]);
        }
        let mut raw = Vec::new();
        PngEncoder::new(Cursor::new(&mut raw))
            .write_image(src.as_raw(), 320, 180, image::ExtendedColorType::Rgb8)
            .unwrap();

        let mica = prepare_mica_png(&raw).expect("valid mica png");
        let decoded = image::load_from_memory(&mica).unwrap().to_rgb8();
        assert_eq!(decoded.dimensions(), (128, 72));
        // The hard step edge at the center must be smoothed by the blur.
        let left = decoded.get_pixel(62, 36)[0] as i32;
        let right = decoded.get_pixel(66, 36)[0] as i32;
        assert!((left - right).abs() < 120, "edge was not blurred: {left} vs {right}");
    }

    #[test]
    fn wallpaper_file_limits_allow_fallback_without_decoding() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("wallpaper");
        assert!(load_mica_wallpaper_png_from(&path).is_none());
        let file = std::fs::File::create(&path).unwrap();
        assert!(load_mica_wallpaper_png_from(&path).is_none());
        file.set_len(MAX_WALLPAPER_BYTES + 1).unwrap();
        assert!(load_mica_wallpaper_png_from(&path).is_none());
    }

    #[test]
    fn rejects_invalid_bytes_safely() {
        assert!(prepare_mica_png(b"not an image").is_none());
    }
}
