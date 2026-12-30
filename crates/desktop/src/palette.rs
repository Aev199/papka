//! Semantic colours used by rendering, without GPUI dependencies.

pub const WINDOW: u32 = 0x101011;
pub const PANEL: u32 = 0x131314;
pub const SURFACE: u32 = 0x161618;
pub const RAISED: u32 = 0x1F1F22;
/// Every other row of the details list, as in Atlas.
pub const STRIPE: u32 = 0x18181A;
pub const BORDER: u32 = 0x252528;
pub const BORDER_STRONG: u32 = 0x333337;
pub const HOVER: u32 = 0x252529;
pub const PRESSED: u32 = 0x2C2C30;
pub const SELECTED: u32 = 0x0069D9;
pub const SELECTION_TEXT: u32 = 0xFFFFFF;
pub const INACTIVE_SELECTED: u32 = 0x35465C;
pub const SELECTED_BORDER: u32 = 0x3D6BD8;
/// Fill for a hovered primary action or the action chip on a drag ghost.
/// Unlike a border tint, it must retain readable selection text.
pub const PRIMARY_HOVER: u32 = 0x005CBF;
/// Ancestors of the current folder in Miller columns.
pub const TRAIL: u32 = 0x24456B;
pub const ACCENT: u32 = 0x5E8BFF;
pub const ACCENT_SOFT: u32 = 0x1D2A47;
/// Frame of the active pane: visible, but quieter than the accent.
pub const ACTIVE_PANE: u32 = 0x34497A;

pub const TEXT: u32 = 0xDEDEE2;
pub const TEXT_MUTED: u32 = 0x9C9CA3;
pub const TEXT_DIM: u32 = 0x8D8D94;
/// Unavailable commands only. Do not dim readable captions or metadata.
pub const ICON_DISABLED: u32 = 0x606066;

pub const FOLDER: u32 = 0xE6B54A;
pub const DANGER: u32 = 0xEF6F7A;
/// Background of a hovered destructive command, not a selection.
pub const DANGER_SOFT: u32 = 0x3A2128;
/// Solid fill and hover for destructive confirmation buttons (white text).
pub const DANGER_FILL: u32 = 0x9E3A43;
pub const DANGER_HOVER: u32 = 0xB8454F;
pub const WARNING: u32 = 0xE5BD62;
/// A lit favourite star.
pub const FAVORITE: u32 = 0xF5C04A;
pub const SUCCESS: u32 = 0x74C98A;

pub const KIND_IMAGE: u32 = 0xC88BE8;
pub const KIND_DOCUMENT: u32 = 0x6FA8E8;
pub const KIND_SHEET: u32 = 0x6CC490;
pub const KIND_PDF: u32 = 0xE8787C;
pub const KIND_ARCHIVE: u32 = 0xE0B35C;
pub const KIND_MEDIA: u32 = 0xE38C5A;
pub const KIND_CODE: u32 = 0x5FC5C9;
pub const KIND_APP: u32 = 0x9AA3B5;

/// An accent scheme: the colours that follow the accent, for each theme,
/// in the order accent, soft accent, active pane, selection, selection
/// border, Miller trail.
pub struct AccentScheme {
    /// Stable key kept in the settings database.
    pub key: &'static str,
    pub label: &'static str,
    pub dark: [u32; 6],
    pub light: [u32; 6],
}

pub const ACCENT_SCHEMES: &[AccentScheme] = &[
    AccentScheme { key: "blue", label: "Синий",
        dark: [0x5E8BFF, 0x1D2A47, 0x34497A, 0x0069D9, 0x3D6BD8, 0x24456B],
        light: [0x285DC7, 0xE3EBFC, 0x9DB5E4, 0x0069D9, 0x376AC9, 0xCFDFF2] },
    AccentScheme { key: "teal", label: "Бирюзовый",
        dark: [0x3FC1C9, 0x163638, 0x2C5E62, 0x00727A, 0x2A9AA1, 0x1F4A4D],
        light: [0x00838C, 0xDDF3F4, 0x8FCFD3, 0x00727A, 0x1F8F96, 0xC9E9EB] },
    AccentScheme { key: "green", label: "Зелёный",
        dark: [0x5CC98A, 0x183522, 0x2F6444, 0x1E7A45, 0x3A9A62, 0x22482F],
        light: [0x23864C, 0xDFF2E6, 0x9CD3B1, 0x1E7A45, 0x2E8B55, 0xCDE8D6] },
    AccentScheme { key: "violet", label: "Фиолетовый",
        dark: [0x9A7CFF, 0x2A2147, 0x4B3E7F, 0x6A4BD6, 0x7E62E0, 0x3A2F66],
        light: [0x6A4BD6, 0xEBE5FC, 0xBFB0F0, 0x6A4BD6, 0x5B3FC4, 0xDCD3F7] },
    AccentScheme { key: "orange", label: "Оранжевый",
        dark: [0xF0A04B, 0x3A2A16, 0x6B4A22, 0xA8510C, 0xC86A1C, 0x4A3418],
        light: [0xB4590F, 0xFBEBDC, 0xE8BE93, 0xA8510C, 0x9C4A0B, 0xF3DCC4] },
    AccentScheme { key: "red", label: "Красный",
        dark: [0xF07178, 0x3A1C1F, 0x6B3237, 0xB8303A, 0xC9454E, 0x4A2427],
        light: [0xB8303A, 0xFBE3E5, 0xE7A3A8, 0xB8303A, 0xA02831, 0xF2D0D3] },
    AccentScheme { key: "graphite", label: "Графит",
        dark: [0xA9B1BD, 0x2A2D33, 0x4A505A, 0x4A5361, 0x6B7585, 0x353A42],
        light: [0x4A5361, 0xE6E8EC, 0xB5BBC5, 0x4A5361, 0x3E4652, 0xD8DCE2] },
];

/// The scheme with `key`, or the first (blue).
pub fn accent_scheme(key: &str) -> usize {
    ACCENT_SCHEMES.iter().position(|scheme| scheme.key == key).unwrap_or(0)
}

/// `resolve` with the user's accent scheme applied.
pub fn resolve_with(light: bool, scheme: usize, color: u32) -> u32 {
    let scheme = &ACCENT_SCHEMES[scheme.min(ACCENT_SCHEMES.len() - 1)];
    let values = if light { scheme.light } else { scheme.dark };
    match color {
        ACCENT => values[0],
        ACCENT_SOFT => values[1],
        ACTIVE_PANE => values[2],
        SELECTED => values[3],
        SELECTED_BORDER => values[4],
        PRIMARY_HOVER => mix(values[3],0,0.12),
        TRAIL => values[5],
        _ => resolve(light, color),
    }
}

/// Active buttons retain their accent when hovered.
pub fn status_hover(background: u32, accent: u32) -> u32 {
    mix(background, accent, 0.06)
}

/// Resolved colours shared by the current tab, its address and its frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaneChrome {
    pub header: u32,
    pub frame: u32,
}

pub fn pane_chrome(light: bool, scheme: usize, split: bool, active: bool) -> PaneChrome {
    if !split || !active {
        return PaneChrome { header: resolve(light,if split { PANEL } else { SURFACE }), frame: resolve(light,BORDER) };
    }
    // Start from the adjacent pane, not white: a light accent mixed
    // into white used to produce almost exactly the inactive grey.
    let accent = resolve_with(light,scheme,ACCENT);
    let header = if light {
        mix(resolve(true,PANEL),accent,0.09)
    } else {
        // A fixed percentage makes blue too dark and teal too bright.
        // Lift the tab and address strip by the same luma step for every
        // dark accent. Tests check the resulting contrast in linear light.
        let luma = |rgb: u32| 0.2126 * ((rgb >> 16) & 255) as f32
            + 0.7152 * ((rgb >> 8) & 255) as f32
            + 0.0722 * (rgb & 255) as f32;
        const LIFT: f32 = 18.5;
        mix(SURFACE,accent,LIFT / (luma(accent) - luma(SURFACE)).max(LIFT))
    };
    PaneChrome {
        header,
        frame: mix(resolve_with(light,scheme,ACTIVE_PANE),accent,0.85),
    }
}

pub fn resolve(light: bool, color: u32) -> u32 {
    if light {
        match color {
            WINDOW => 0xECEEF3,
            PANEL => 0xF3F5F9,
            SURFACE => 0xFFFFFF,
            RAISED => 0xFFFFFF,
            STRIPE => 0xF8F9FB,
            BORDER => 0xE3E6ED,
            BORDER_STRONG => 0xBEC5D1,
            HOVER => 0xE9EDF5,
            PRESSED => 0xDCE3EF,
            SELECTED => 0x0069D9,
            SELECTION_TEXT => 0xFFFFFF,
            INACTIVE_SELECTED => 0x35465C,
            SELECTED_BORDER => 0x376AC9,
            TRAIL => 0xCFDFF2,
            ACCENT => 0x285DC7,
            ACCENT_SOFT => 0xE3EBFC,
            ACTIVE_PANE => 0x9DB5E4,
            TEXT => 0x202631,
            TEXT_MUTED => 0x465367,
            TEXT_DIM => 0x596579,
            ICON_DISABLED => 0x989FAE,
            FOLDER => 0xB9831B,
            DANGER => 0xBD3343,
            DANGER_SOFT => 0xFCE8EB,
            DANGER_FILL => 0xC43544,
            DANGER_HOVER => 0xA92836,
            WARNING => 0x896000,
            FAVORITE => 0xC98A00,
            SUCCESS => 0x24734A,
            KIND_IMAGE => 0x8643A4,
            KIND_DOCUMENT => 0x326AA8,
            KIND_SHEET => 0x277C51,
            KIND_PDF => 0xB03F45,
            KIND_ARCHIVE => 0x856000,
            KIND_MEDIA => 0xA75524,
            KIND_CODE => 0x23777B,
            KIND_APP => 0x637185,
            _ => color,
        }
    } else {
        color
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn luminance(color: u32) -> f64 {
        let channel = |shift: u32| {
            let c = ((color >> shift) & 255_u32) as f64 / 255.;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
    }
    fn contrast(a:u32,b:u32) -> f64 {
        let (x,y) = (luminance(a),luminance(b));
        (x.max(y)+0.05)/(x.min(y)+0.05)
    }
    #[test]
    fn rename_errors_are_readable_on_the_preview_surface() {
        for light in [false,true] {
            assert!(contrast(resolve(light,DANGER),resolve(light,SURFACE)) >= 4.5);
            assert!(contrast(SELECTION_TEXT,resolve(light,DANGER_FILL)) >= 4.5);
            assert!(contrast(SELECTION_TEXT,resolve(light,DANGER_HOVER)) >= 4.5);
        }
    }
    #[test]
    fn active_view_icons_remain_legible_on_hover() {
        for light in [false, true] {
            for scheme in 0..ACCENT_SCHEMES.len() {
                let accent = resolve_with(light, scheme, ACCENT);
                let base = resolve_with(light, scheme, ACCENT_SOFT);
                let hover = status_hover(base, accent);
                assert_ne!(hover, base);
                assert!(contrast(accent, hover) >= 3.);
            }
        }
    }

    #[test]
    fn the_current_menu_command_has_a_visible_focus_rail() {
        for light in [false,true] {
            for scheme in 0..ACCENT_SCHEMES.len() {
                let mark = resolve_with(light,scheme,ACCENT);
                for bg in [RAISED,HOVER] {
                    assert!(contrast(mark,resolve(light,bg)) >= 3.);
                }
            }
        }
    }
    #[test]
    fn unavailable_arrows_are_visible_but_not_mistaken_for_enabled_commands() {
        for light in [false,true] {
            let disabled = resolve(light,ICON_DISABLED);
            let enabled = resolve(light,TEXT_MUTED);
            assert!(contrast(enabled,disabled) >= 2.);
            for scheme in 0..ACCENT_SCHEMES.len() {
                for (split,active) in [(false,true),(true,false),(true,true)] {
                    let bar = pane_chrome(light,scheme,split,active).header;
                    assert!(contrast(enabled,bar) >= 4.5);
                    assert!((2.0..3.2).contains(&contrast(disabled,bar)));
                }
            }
        }
    }
    #[test]
    fn active_pane_is_identifiable_without_recolouring_a_single_window() {
        for light in [false,true] {
            for (scheme,choice) in ACCENT_SCHEMES.iter().enumerate() {
                let single = pane_chrome(light,scheme,false,true);
                let active = pane_chrome(light,scheme,true,true);
                let other = pane_chrome(light,scheme,true,false);
                assert_eq!(single.header,resolve(light,SURFACE));
                assert_eq!(other.header,resolve(light,PANEL));
                assert_eq!(single.frame,resolve(light,BORDER));
                assert_eq!(other.frame,single.frame);
                // A gentle tint, not a second selection. The edge carries
                // the stronger signal, including next to the tinted header.
                let tint = contrast(active.header,other.header);
                if !light {
                    let edge = contrast(active.header,active.frame);
                    assert!(tint >= 1.26, "{} dark header tint={tint:.3}",choice.key);
                    assert!(edge >= 3.9, "{} dark frame={edge:.3}",choice.key);
                    assert!(contrast(active.header,TEXT_MUTED) >= 5.2);
                } else if scheme == 0 {
                    assert_eq!((active.header,active.frame),(0xe1e7f5,0x3a6acb));
                }
                assert!((1.10..1.30).contains(&tint),"{} light={light} tint={tint:.3}",choice.key);
                for surface in [active.header,single.header,other.header] {
                    assert!(contrast(active.frame,surface)>=3.0,"{} light={light} frame",choice.key);
                }
                for text in [TEXT,TEXT_MUTED] {
                    assert!(contrast(resolve(light,text),active.header)>=4.5,"{} light={light} text",choice.key);
                }
                assert_ne!(active.header,resolve_with(light,scheme,ACCENT_SOFT));
            }
        }
    }

    #[test]
    fn secondary_labels_remain_readable_in_both_themes() {
        for light in [false, true] {
            for background in [PANEL, SURFACE] {
                let fg = luminance(resolve(light, TEXT_DIM));
                let bg = luminance(resolve(light, background));
                let contrast = (fg.max(bg) + 0.05) / (fg.min(bg) + 0.05);
                assert!(contrast >= 4.5, "light={light}: contrast={contrast}");
            }
        }
    }
    #[test]
    fn folder_icons_are_not_another_selection_accent() {
        // Yellow as in Explorer, never the blue of the selection.
        for light in [false, true] {
            let folder = resolve(light, FOLDER);
            assert!((folder >> 16) & 255 > (folder & 255) + 80, "light={light}");
        }
    }
    #[test]
    fn selection_hover_and_trail_have_distinct_surfaces() {
        for light in [false, true] {
            assert_ne!(resolve(light, SELECTED), resolve(light, HOVER));
            assert_ne!(resolve(light, HOVER), resolve(light, TRAIL));
            assert_ne!(resolve(light, SELECTED), resolve(light, TRAIL));
        }
    }
    #[test]
    fn live_file_selection_keeps_cursor_and_metadata_readable() {
        for light in [false,true] {
            for scheme in 0..ACCENT_SCHEMES.len() {
                let color = |token| resolve_with(light,scheme,token);
                for (fill,cursor) in [(ACCENT_SOFT,ACCENT),(PRESSED,TEXT_DIM)] {
                    assert!(contrast(color(fill),color(cursor)) >= 3.0);
                    for text in [TEXT,TEXT_MUTED] {
                        assert!(contrast(color(fill),color(text)) >= 4.5);
                    }
                }
            }
        }
    }

    #[test]
    fn bright_selection_has_readable_text_in_both_themes() {
        for light in [false, true] {
            for background in [SELECTED, INACTIVE_SELECTED] {
                let fg = luminance(resolve(light, SELECTION_TEXT));
                let bg = luminance(resolve(light, background));
                let contrast = (fg.max(bg) + 0.05) / (fg.min(bg) + 0.05);
                assert!(contrast >= 4.5, "light={light}: contrast={contrast}");
            }
        }
    }
    #[test]
    fn primary_action_hover_stays_readable_in_every_scheme() {
        for scheme in 0..ACCENT_SCHEMES.len() {
            for light in [false,true] {
                let fg = luminance(resolve_with(light,scheme,SELECTION_TEXT));
                let base = resolve_with(light,scheme,SELECTED);
                let hover = resolve_with(light,scheme,PRIMARY_HOVER);
                assert_ne!(base,hover);
                let bg = luminance(hover);
                assert!((fg.max(bg)+0.05)/(fg.min(bg)+0.05)>=4.5);
            }
        }
    }

    #[test]
    fn destructive_command_hover_is_readable_in_both_themes() {
        for light in [false, true] {
            let fg = luminance(resolve(light, DANGER));
            let bg = luminance(resolve(light, DANGER_SOFT));
            let contrast = (fg.max(bg) + 0.05) / (fg.min(bg) + 0.05);
            assert!(contrast >= 4.5, "light={light}: contrast={contrast}");
        }
    }

    #[test]
    fn every_accent_scheme_keeps_selection_readable_and_distinct() {
        for scheme in 0..ACCENT_SCHEMES.len() {
            for light in [false, true] {
                let fg = luminance(resolve_with(light, scheme, SELECTION_TEXT));
                let bg = luminance(resolve_with(light, scheme, SELECTED));
                let contrast = (fg.max(bg) + 0.05) / (fg.min(bg) + 0.05);
                assert!(contrast >= 4.5, "{} light={light}: contrast={contrast}", ACCENT_SCHEMES[scheme].key);
                assert_ne!(resolve_with(light, scheme, SELECTED), resolve_with(light, scheme, HOVER));
                assert_ne!(resolve_with(light, scheme, SELECTED), resolve_with(light, scheme, TRAIL));
            }
        }
        // The first scheme is the palette as it always was.
        for color in [ACCENT, ACCENT_SOFT, ACTIVE_PANE, SELECTED, SELECTED_BORDER, TRAIL] {
            for light in [false, true] { assert_eq!(resolve_with(light, 0, color), resolve(light, color)); }
        }
        assert_eq!(accent_scheme("teal"), 1);
        assert_eq!(accent_scheme("unknown"), 0);
    }
}

/// Resolved RGB colours on the same continuous clock as the selection plate.
pub fn mix(from: u32, to: u32, amount: f32) -> u32 {
    let t = amount.clamp(0., 1.);
    let channel = |shift: u32| {
        let a = ((from >> shift) & 255u32) as f32;
        let b = ((to >> shift) & 255u32) as f32;
        (a + (b - a) * t).round() as u32
    };
    (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

#[cfg(test)]
mod selection_mix_tests {
    use super::*;
    #[test]
    fn selection_ink_interpolates_in_both_themes() {
        for light in [false, true] {
            let from = resolve(light, TEXT);
            let to = resolve(light, SELECTION_TEXT);
            assert_eq!(mix(from, to, 0.), from);
            assert_eq!(mix(from, to, 1.), to);
            assert_eq!(mix(from, to, -1.), from);
            for shift in [0, 8, 16] {
                let half = (mix(from, to, 0.5) >> shift) & 255;
                assert!(half >= (from >> shift) & 255 && half <= (to >> shift) & 255);
            }
        }
    }
}
