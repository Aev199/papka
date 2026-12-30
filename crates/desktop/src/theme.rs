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
/// Any theme colour with an explicit alpha channel (0..=255).
pub fn color_alpha(color: u32, alpha: u8) -> gpui::Rgba {
    gpui::rgba((themed(color) << 8) | alpha as u32)
}
/// The accent with transparency, for selections and drop highlights.
pub fn accent_alpha(alpha: u8) -> gpui::Rgba {
    color_alpha(ACCENT, alpha)
}

static WINDOW_GLASS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// User preference for subtle Mica glass on the window frame (native Mica Alt on
/// Windows 11, wallpaper-based soft Mica on Windows 10).
pub fn window_glass() -> bool { WINDOW_GLASS.load(std::sync::atomic::Ordering::Relaxed) }
pub fn set_window_glass(on: bool) { WINDOW_GLASS.store(on, std::sync::atomic::Ordering::Relaxed); }
pub fn native_mica_active() -> bool {
    window_glass() && filemanager_core::path_utils::supports_mica_backdrop()
}
/// Subtle layered drop shadows plus a 1 px top specular inner edge for floating
/// overlays (menus, palette, modals, Quick Look). Workspace file views stay flat.
pub fn overlay_shadow(modal: bool) -> Vec<gpui::BoxShadow> {
    overlay_shadow_for(is_light(), modal)
}

fn overlay_shadow_for(light: bool, modal: bool) -> Vec<gpui::BoxShadow> {
    let shadow = |hex: u32, y: f32, blur: f32, spread: f32, inset: bool| gpui::BoxShadow {
        color: gpui::rgb_to_hsla(gpui::rgba(hex)),
        offset: gpui::point(gpui::px(0.), gpui::px(y)),
        blur_radius: gpui::px(blur),
        spread_radius: gpui::px(spread),
        inset,
    };
    let specular = shadow(if light { 0xFFFFFFB0 } else { 0xFFFFFF12 }, 1., 0., 0., true);
    if modal {
        let (ambient, key) = if light { (0x17213A1C, 0x10193430) } else { (0x00000064, 0x00000082) };
        vec![shadow(ambient, 2., 6., 0., false), shadow(key, 14., 32., -4., false), specular]
    } else {
        let (ambient, key) = if light { (0x18243C20, 0x111B3426) } else { (0x00000068, 0x00000074) };
        vec![shadow(ambient, 1., 3., 0., false), shadow(key, 7., 16., -3., false), specular]
    }
}

/// Adaptive backdrop scrim for modal overlays: airy cool slate in light mode,
/// deeper neutral veil in dark mode so dialogs feel consistent across the app.
pub fn modal_backdrop() -> gpui::Rgba {
    modal_backdrop_for(is_light())
}

fn modal_backdrop_for(light: bool) -> gpui::Rgba {
    gpui::rgba(if light { 0x10193444 } else { 0x0000007C })
}

/// Consistent keyboard focus border color for action buttons in dialogs.
pub fn focus_ring(on_accent: bool) -> gpui::Rgba {
    focus_ring_for(is_light(), on_accent)
}

fn focus_ring_for(light: bool, on_accent: bool) -> gpui::Rgba {
    let (dark_scheme, light_scheme) = accents();
    let scheme = if light { light_scheme } else { dark_scheme };
    let token = if on_accent { if light { TEXT } else { SELECTION_TEXT } } else { ACCENT };
    gpui::rgb(resolve_with(light, scheme, token))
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
    for light in [false, true] {
        let menu = overlay_shadow_for(light, false);
        let dialog = overlay_shadow_for(light, true);
        for layers in [&menu, &dialog] {
            assert_eq!(layers.len(), 3);
            assert!(!layers[0].inset && !layers[1].inset && layers[2].inset);
            assert!(layers[0].blur_radius < layers[1].blur_radius);
            assert!(layers[0].offset.y < layers[1].offset.y);
        }
        assert!(menu[1].blur_radius < dialog[1].blur_radius);
    }
}

#[test]
fn modal_backdrop_is_lighter_in_light_theme() {
    let light = modal_backdrop_for(true);
    let dark = modal_backdrop_for(false);
    assert!(light.alpha > 0.15 && light.alpha < dark.alpha);
    assert!(dark.alpha < 0.6);
}

#[test]
fn focus_ring_contrasts_with_dialog_and_primary_fill_in_both_themes() {
    for light in [false, true] {
        let raised = gpui::rgb(resolve_with(light, 0, RAISED));
        let selected = gpui::rgb(resolve_with(light, 0, SELECTED));
        for on_accent in [false, true] {
            let ring = focus_ring_for(light, on_accent);
            assert_ne!(ring, raised);
            assert_ne!(ring, selected);
        }
    }
}
