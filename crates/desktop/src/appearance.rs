//! Appearance is loaded once, then committed together with general settings.
//! Applying a saved look at startup must never write back to the profile.

use std::sync::Arc;
use gpui::{App, Context, Div, Image, ImageFormat, ObjectFit, Window, WindowAppearance, div, img, prelude::*};
use gpui_component::theme::{Theme, ThemeMode};

use crate::{theme, Explorer};

pub(crate) const COMPACT_KEY: &str = "compact_panels";
pub(crate) const WINDOW_GLASS_KEY: &str = "window_glass";
pub(crate) const SYSTEM_THEME_KEY: &str = "theme_system";
pub(crate) const DENSITY_KEY: &str = "row_density";
pub(crate) const TILE_SIZE_KEY: &str = "tile_size";
pub(crate) const ANIMATIONS_KEY: &str = "animations";
/// «Анимации»: on (index 0) or off.
pub(crate) const ANIMATION_CHOICES: [&str; 2] = ["Включены", "Выключены"];
/// «Плотность строк», matching `layout::DENSITIES`.
pub(crate) const DENSITIES: [&str; 3] = ["Плотно", "Обычно", "Просторно"];

static DENSITY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
pub(crate) fn density() -> usize { DENSITY.load(std::sync::atomic::Ordering::Relaxed) }

#[derive(Clone, Copy)]
pub(crate) struct Look {
    pub system_theme: bool,
    pub compact_panels: bool,
    pub window_glass: bool,
    pub density: usize,
    pub folder_color: usize,
    pub tile_size: usize,
    pub animations: bool,
}

/// Tracks the OS window material (native Win11 Mica Alt or Win10 wallpaper Mica)
/// so system calls and wallpaper reads never repeat on unchanged frames.
#[derive(Default)]
pub(crate) struct WindowMaterial {
    applied: Option<(bool, bool, Option<isize>)>,
    wallpaper: Option<Arc<Image>>,
    wallpaper_checked: Option<std::time::Instant>,
    wallpaper_stamp: Option<(std::path::PathBuf, std::time::SystemTime, u64)>,
    wallpaper_loading: bool,
}

impl WindowMaterial {
    // Wallpaper belongs to this window. A second window may still be
    // decoding it, or have failed to read it after a desktop change.
    pub(crate) fn glass_active(&self) -> bool {
        theme::native_mica_active() || (theme::window_glass() && self.wallpaper.is_some())
    }

    pub(crate) fn chrome_bg(&self) -> gpui::Rgba {
        if self.glass_active() { gpui::rgba(0) } else { theme::rgb(theme::WINDOW) }
    }

    pub(crate) fn sidebar_bg(&self) -> gpui::Rgba {
        if !self.glass_active() { return theme::rgb(theme::PANEL); }
        let alpha = if theme::is_light() { 0x82 } else { 0x6C };
        gpui::rgba((theme::themed(theme::PANEL) << 8) | alpha)
    }

    pub(crate) fn tab_rail_bg(&self) -> gpui::Rgba {
        if !self.glass_active() { return theme::rgb(theme::WINDOW); }
        // Retain a quiet tint behind inactive captions, including on
        // high-chroma wallpapers. Active tabs get a solid fill.
        gpui::rgba((theme::themed(theme::WINDOW) << 8) | 0x58)
    }

    pub(crate) fn sync(&mut self, hwnd: Option<isize>, window: &Window) {
        let state = (theme::native_mica_active(), theme::is_light(), hwnd);
        if self.applied == Some(state) { return; }
        self.applied = Some(state);
        let (native_mica, light, _) = state;
        window.set_background_appearance(if native_mica {
            gpui::WindowBackgroundAppearance::MicaAltBackdrop
        } else {
            gpui::WindowBackgroundAppearance::Opaque
        });
        if let Some(hwnd) = hwnd {
            filemanager_core::path_utils::sync_dwm_appearance(hwnd, !light, native_mica);
        }
    }

    /// Keep the texture behind the scrolling rows, outside their item index space.
    /// A solid base prevents file names from bleeding through the translucent tint.
    pub(crate) fn menu_surface(&self, rows: gpui::Stateful<Div>, width: gpui::Pixels) -> Div {
        let radius = gpui::px(crate::ui_tokens::OVERLAY_RADIUS);
        let mut surface = div().relative().w(width).rounded(radius).bg(theme::rgb(theme::RAISED));
        if theme::window_glass() {
            if let Some(texture) = self.wallpaper.clone() {
                let amount = if theme::is_light() { 0.19 } else { 0.16 };
                surface = surface.child(img(texture).absolute().inset_0().size_full()
                    .rounded(radius).object_fit(ObjectFit::Fill).opacity(amount));
            } else {
                // Native Mica may be available without a readable wallpaper.
                surface = surface.child(div().absolute().inset_0().rounded(radius)
                    .bg(gpui::rgba((theme::themed(theme::ACCENT) << 8) | 0x12)));
            }
        }
        surface.child(rows)
    }

    /// DWM may return a solid colour even on builds supporting Mica Alt.
    /// Keep the native material underneath a faint, screen-aligned wallpaper.
    pub(crate) fn soft_mica_layer(&self, window: &Window, cx: &App) -> Option<Div> {
        if !theme::window_glass() { return None; }
        let wallpaper = self.wallpaper.clone()?;
        let win = window.bounds();
        let display = window.display(cx).map(|d| d.bounds()).unwrap_or(win);
        let left = display.origin.x - win.origin.x;
        let top = display.origin.y - win.origin.y;
        let amount = match (theme::is_light(), window.is_window_active()) {
            (_, false) => 0.08,
            (false, true) => 0.18,
            (true, true) => 0.21,
        };
        Some(div().absolute().inset_0().overflow_hidden()
            .when(!theme::native_mica_active(), |layer| layer.bg(theme::rgb(theme::WINDOW)))
            .child(img(wallpaper).absolute().left(left).top(top)
                .w(display.size.width).h(display.size.height)
                .object_fit(ObjectFit::Cover).opacity(amount)))
    }
}

fn is_light(appearance: WindowAppearance) -> bool {
    matches!(appearance, WindowAppearance::Light | WindowAppearance::VibrantLight)
}

impl Explorer {
    /// Check on render at most once a minute. No idle timers or UI-thread I/O.
    pub(crate) fn ensure_soft_mica(&mut self, cx: &mut Context<Self>) {
        let material = &mut self.window_material;
        if !theme::window_glass() {
            material.wallpaper_checked = None;
            return;
        }
        if material.wallpaper_loading
            || material.wallpaper_checked.is_some_and(|at| at.elapsed().as_secs() < 60) {
            return;
        }
        material.wallpaper_checked = Some(std::time::Instant::now());
        material.wallpaper_loading = true;
        let previous = material.wallpaper_stamp.clone();
        let task = cx.background_spawn(async move {
            let path = filemanager_core::path_utils::TEST_PROFILE
                .then(|| std::env::var_os("PAPKA_TEST_WALLPAPER").map(std::path::PathBuf::from))
                .flatten().or_else(filemanager_core::wallpaper::desktop_wallpaper_path);
            let stamp = path.as_ref().and_then(|path| {
                let metadata = std::fs::metadata(path).ok()?;
                Some((path.clone(), metadata.modified().ok()?, metadata.len()))
            });
            if stamp.is_some() && stamp == previous { return None; }
            let png = path.as_deref().and_then(filemanager_core::wallpaper::load_mica_wallpaper_png_from);
            Some((stamp, png))
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                let material = &mut this.window_material;
                material.wallpaper_loading = false;
                if let Some((stamp, png)) = result {
                    let repaint = png.is_some() || material.wallpaper.is_some();
                    material.wallpaper_stamp = png.as_ref().and(stamp);
                    material.wallpaper = png.map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes)));
                    if repaint { cx.notify(); }
                }
            });
        }).detach();
    }
    /// At start: the saved look, and the theme following Windows from now on.
    pub(crate) fn load_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = |key| self.workspaces.as_ref().and_then(|s| s.value(key).ok().flatten());
        let index = |key, len: usize, default| value(key).and_then(|v| v.parse::<usize>().ok()).filter(|v| *v < len).unwrap_or(default);
        let look = Look {
            compact_panels: value(COMPACT_KEY).as_deref() == Some("1"),
            window_glass: value(WINDOW_GLASS_KEY).is_none_or(|flag| flag != "0"),
            system_theme: value(SYSTEM_THEME_KEY).is_some_and(|flag| flag == "1"),
            density: index(DENSITY_KEY, DENSITIES.len(), 1),
            folder_color: index(theme::FOLDER_COLOR_KEY, theme::FOLDER_COLORS.len(), 0),
            tile_size: index(TILE_SIZE_KEY, crate::thumbs::SIZES.len(), 1),
            animations: value(ANIMATIONS_KEY).is_none_or(|flag| flag != "0"),
        };
        self.light_preference = theme::is_light();
        self.system_light = is_light(window.appearance());
        self.set_look(look);
        if self.system_theme { self.apply_theme(cx); }
        self._subscriptions.push(cx.observe_window_appearance(window, |this, window, cx| {
            this.system_light = is_light(window.appearance());
            if this.system_theme { this.apply_theme(cx); }
        }));
    }

    pub(crate) fn set_look(&mut self, look: Look) {
        self.system_theme = look.system_theme;
        self.compact_panels = look.compact_panels;
        theme::set_window_glass(look.window_glass);
        DENSITY.store(look.density, std::sync::atomic::Ordering::Relaxed);
        crate::layout::set_density(look.density);
        theme::set_folder_color(look.folder_color);
        crate::thumbs::set_size(look.tile_size);
        theme::set_animations(look.animations);
        if !look.animations { self.smooth.clear(); }
    }

    /// Light or dark as chosen, or as Windows is now.
    pub(crate) fn apply_theme(&mut self, cx: &mut Context<Self>) {
        let light = if self.system_theme { self.system_light } else { self.light_preference };
        theme::set_light(light);
        Theme::change(if light { ThemeMode::Light } else { ThemeMode::Dark }, None, cx);
        crate::view::apply_component_theme(cx);
        cx.notify();
    }
}
