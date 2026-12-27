//! GPUI projection of the semantic palette.
pub use crate::palette::*;

/// Icon and tint for a file by extension.
pub fn file_icon(extension: Option<&str>) -> (&'static str, u32) {
    let extension = extension.unwrap_or("");
    let lower;
    let extension = if extension.bytes().any(|b| b.is_ascii_uppercase()) {
        lower = extension.to_ascii_lowercase();
        lower.as_str()
    } else { extension };
    match extension {
        "dwg" | "dxf" | "dwt" | "dws" => ("fm/kind-cad.svg", KIND_CODE),
        "rvt" | "rfa" | "ifc" | "nwd" | "nwc" => ("fm/kind-model.svg", KIND_IMAGE),
        "p2dx" | "p3d" | "mgb" | "mgt" | "lir" => ("fm/kind-analysis.svg", KIND_MEDIA),
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "tif" | "tiff" | "svg" | "ico"
        | "heic" => ("fm/image.svg", KIND_IMAGE),
        "pdf" => ("fm/file-text.svg", KIND_PDF),
        "doc" | "docx" | "rtf" | "odt" | "txt" | "md" | "markdown" | "mdown" | "mkd" => ("fm/file-text.svg", KIND_DOCUMENT),
        "xls" | "xlsx" | "xlsm" | "csv" | "ods" => ("fm/kind-sheet.svg", KIND_SHEET),
        "zip" | "7z" | "rar" | "tar" | "gz" | "xz" | "bz2" => ("fm/archive.svg", KIND_ARCHIVE),
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "webm" => ("fm/film.svg", KIND_MEDIA),
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" => ("fm/music.svg", KIND_MEDIA),
        "rs" | "py" | "js" | "ts" | "json" | "toml" | "yaml" | "yml" | "xml" | "html" | "css"
        | "c" | "cpp" | "h" | "cs" | "java" | "go" | "sh" | "ps1" | "bat" | "sql" => {
            ("fm/code.svg", KIND_CODE)
        }
        "exe" | "msi" | "dll" | "lnk" => ("fm/app.svg", KIND_APP),
        _ => ("fm/file.svg", TEXT_MUTED),
    }
}

static LIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static ANIMATIONS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// «Анимации» in the settings: off, everything appears at once and the
/// wheel scrolls in steps (busy remote desktops, or a matter of taste).
pub fn animations() -> bool { ANIMATIONS.load(std::sync::atomic::Ordering::Relaxed) }
pub fn set_animations(on: bool) { ANIMATIONS.store(on, std::sync::atomic::Ordering::Relaxed); }

/// A popup's entrance: quick and easing out, like macOS. It plays whatever
/// Windows' own animation setting is (often off and locked by policy);
/// Papka's own «Анимации» setting turns it off.

pub fn set_light(light: bool) {
    LIGHT.store(light, std::sync::atomic::Ordering::Relaxed);
}
pub fn is_light() -> bool {
    LIGHT.load(std::sync::atomic::Ordering::Relaxed)
}
/// Accent schemes chosen for the dark and the light theme.
static ACCENT_DARK: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static ACCENT_LIGHT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub fn set_accents(dark: usize, light: usize) {
    ACCENT_DARK.store(dark, std::sync::atomic::Ordering::Relaxed);
    ACCENT_LIGHT.store(light, std::sync::atomic::Ordering::Relaxed);
}
pub fn accents() -> (usize, usize) {
    (ACCENT_DARK.load(std::sync::atomic::Ordering::Relaxed), ACCENT_LIGHT.load(std::sync::atomic::Ordering::Relaxed))
}
/// «Цвет папок»: the label and the dark/light colour of each choice; the
/// first is the palette's own.
pub const FOLDER_COLORS: [(&str, u32, u32); 4] = [
    ("Жёлтый", 0xE6B54A, 0xB9831B),
    ("Синий", 0x6FA8EE, 0x2F6FC4),
    ("Зелёный", 0x62B97C, 0x2E8A4E),
    ("Серый", 0x9AA3AE, 0x6B7480),
];
pub const FOLDER_COLOR_KEY: &str = "folder_color";
static FOLDER_COLOR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub fn set_folder_color(index: usize) {
    FOLDER_COLOR.store(index.min(FOLDER_COLORS.len() - 1), std::sync::atomic::Ordering::Relaxed);
}
pub fn folder_color() -> usize {
    FOLDER_COLOR.load(std::sync::atomic::Ordering::Relaxed)
}
pub fn themed(color: u32) -> u32 {
    let light = is_light();
    if color == FOLDER {
        let (_, dark, bright) = FOLDER_COLORS[folder_color()];
        return if light { bright } else { dark };
    }
    let (dark, light_scheme) = accents();
    resolve_with(light, if light { light_scheme } else { dark }, color)
}
pub fn rgb(color: u32) -> gpui::Rgba {
    gpui::rgb(themed(color))
}
/// The text colour with transparency: a light that shows on any row, the
/// selected one included, in both themes.
pub fn text_alpha(alpha: u8) -> gpui::Rgba {
    gpui::rgba((themed(TEXT) << 8) | alpha as u32)
}
/// The danger colour with transparency: the light on an item that failed.
pub fn danger_alpha(alpha: u8) -> gpui::Rgba {
    gpui::rgba((themed(DANGER) << 8) | alpha as u32)
}
/// The accent with transparency, for selections and drop highlights.
pub fn accent_alpha(alpha: u8) -> gpui::Rgba {
    gpui::rgba((themed(ACCENT) << 8) | alpha as u32)
}

static WINDOW_GLASS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
static SOFT_MICA_READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// User preference for subtle Mica glass on the window frame (native Mica Alt on
/// Windows 11, wallpaper-based soft Mica on Windows 10).
pub fn window_glass() -> bool { WINDOW_GLASS.load(std::sync::atomic::Ordering::Relaxed) }
pub fn set_window_glass(on: bool) { WINDOW_GLASS.store(on, std::sync::atomic::Ordering::Relaxed); }
pub fn set_soft_mica_ready(ready: bool) { SOFT_MICA_READY.store(ready, std::sync::atomic::Ordering::Relaxed); }
pub fn native_mica_active() -> bool {
    window_glass() && filemanager_core::path_utils::supports_mica_backdrop()
}
pub fn soft_mica_active() -> bool {
    window_glass() && !filemanager_core::path_utils::supports_mica_backdrop()
        && SOFT_MICA_READY.load(std::sync::atomic::Ordering::Relaxed)
}
pub fn glass_active() -> bool {
    native_mica_active() || soft_mica_active()
}

/// Root chrome / title bar / tab rail background: transparent when Mica is active
/// (native on Win11 or wallpaper-based on Win10), opaque `WINDOW` otherwise.
pub fn window_chrome_bg() -> gpui::Rgba {
    if glass_active() { gpui::rgba(0x00000000) } else { rgb(WINDOW) }
}

/// Sidebar background: gently tinted over Mica to preserve text contrast,
/// fully opaque `PANEL` when glass is off.
pub fn sidebar_bg() -> gpui::Rgba {
    if glass_active() {
        gpui::rgba((themed(PANEL) << 8) | if is_light() { 0x82 } else { 0x6C })
    } else {
        rgb(PANEL)
    }
}

/// Subtle layered drop shadows for floating overlays (menus, palette, modals, Quick Look).
/// The workspace file views stay flat; only floating surfaces cast a soft shadow.
pub fn overlay_shadow(modal: bool) -> Vec<gpui::BoxShadow> {
    let light = is_light();
    let shadow = |hex: u32, y: f32, blur: f32, spread: f32| gpui::BoxShadow {
        color: gpui::rgb_to_hsla(gpui::rgba(hex)),
        offset: gpui::point(gpui::px(0.), gpui::px(y)),
        blur_radius: gpui::px(blur),
        spread_radius: gpui::px(spread),
        inset: false,
    };
    if modal {
        let (ambient, key) = if light { (0x00000014, 0x00000022) } else { (0x00000050, 0x0000007A) };
        vec![shadow(ambient, 2., 8., 0.), shadow(key, 12., 32., -2.)]
    } else {
        let (ambient, key) = if light { (0x00000012, 0x0000001C) } else { (0x00000044, 0x00000068) };
        vec![shadow(ambient, 1., 4., 0.), shadow(key, 6., 18., -1.)]
    }
}

/// Keys of the saved schemes in the settings database.
pub const ACCENT_DARK_KEY: &str = "accent_dark";
pub const ACCENT_LIGHT_KEY: &str = "accent_light";

#[test]
fn engineering_glyphs_match_drag_and_listing_extensions() {
    for ext in ["dwg", "xlsx", "ifc", "p2dx", "p3d", "mgb", "lir"] {
        assert_ne!(file_icon(Some(ext)), file_icon(None));
        assert_eq!(file_icon(Some(ext)), file_icon(Some(&ext.to_uppercase())));
    }
}

#[test]
fn overlay_shadows_stay_layered_in_both_themes() {
    for modal in [false, true] {
        assert_eq!(overlay_shadow(modal).len(), 2);
    }
}
