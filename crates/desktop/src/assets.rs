//! Embedded icons. `fm/*` are this app's own Lucide-style SVGs; anything
//! else is resolved by gpui-component's bundled assets (input widgets).

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

const ICONS: &[(&str, &[u8])] = &[
    ("fm/sidebar-home.svg", include_bytes!("../assets/fm/sidebar-home.svg")),
    ("fm/sidebar-monitor.svg", include_bytes!("../assets/fm/sidebar-monitor.svg")),
    ("fm/sidebar-document.svg", include_bytes!("../assets/fm/sidebar-document.svg")),
    ("fm/sidebar-download.svg", include_bytes!("../assets/fm/sidebar-download.svg")),
    ("fm/sidebar-picture.svg", include_bytes!("../assets/fm/sidebar-picture.svg")),
    ("fm/sidebar-music.svg", include_bytes!("../assets/fm/sidebar-music.svg")),
    ("fm/sidebar-video.svg", include_bytes!("../assets/fm/sidebar-video.svg")),
    ("fm/sidebar-drive.svg", include_bytes!("../assets/fm/sidebar-drive.svg")),
    ("fm/sidebar-usb.svg", include_bytes!("../assets/fm/sidebar-usb.svg")),
    ("fm/sidebar-server.svg", include_bytes!("../assets/fm/sidebar-server.svg")),
    ("fm/sidebar-folder.svg", include_bytes!("../assets/fm/sidebar-folder.svg")),
    ("fm/sidebar-history.svg", include_bytes!("../assets/fm/sidebar-history.svg")),
    ("fm/sidebar-project.svg", include_bytes!("../assets/fm/sidebar-project.svg")),
    ("fm/sidebar-inbox.svg", include_bytes!("../assets/fm/sidebar-inbox.svg")),
    ("fm/star.svg", include_bytes!("../assets/fm/star.svg")),
    ("fm/star-fill.svg", include_bytes!("../assets/fm/star-fill.svg")),
    ("fm/tag.svg", include_bytes!("../assets/fm/tag.svg")),
    ("fm/filter.svg", include_bytes!("../assets/fm/filter.svg")),
    ("fm/settings.svg", include_bytes!("../assets/fm/settings.svg")),
    ("fm/help.svg", include_bytes!("../assets/fm/help.svg")),
    ("fm/window-minimize.svg", include_bytes!("../assets/fm/window-minimize.svg")),
    ("fm/window-maximize.svg", include_bytes!("../assets/fm/window-maximize.svg")),
    ("fm/alert.svg", include_bytes!("../assets/fm/alert.svg")),
    ("fm/app.svg", include_bytes!("../assets/fm/app.svg")),
    ("fm/archive.svg", include_bytes!("../assets/fm/archive.svg")),
    ("fm/arrow-left.svg", include_bytes!("../assets/fm/arrow-left.svg")),
    ("fm/arrow-right.svg", include_bytes!("../assets/fm/arrow-right.svg")),
    ("fm/arrow-up.svg", include_bytes!("../assets/fm/arrow-up.svg")),
    ("fm/chevron-down.svg", include_bytes!("../assets/fm/chevron-down.svg")),
    ("fm/chevron-right.svg", include_bytes!("../assets/fm/chevron-right.svg")),
    ("fm/clipboard.svg", include_bytes!("../assets/fm/clipboard.svg")),
    ("fm/kind-cad.svg", include_bytes!("../assets/fm/kind-cad.svg")),
    ("fm/kind-model.svg", include_bytes!("../assets/fm/kind-model.svg")),
    ("fm/kind-analysis.svg", include_bytes!("../assets/fm/kind-analysis.svg")),
    ("fm/kind-sheet.svg", include_bytes!("../assets/fm/kind-sheet.svg")),
    ("fm/code.svg", include_bytes!("../assets/fm/code.svg")),
    ("fm/command.svg", include_bytes!("../assets/fm/command.svg")),
    ("fm/columns.svg", include_bytes!("../assets/fm/columns.svg")),
    ("fm/copy.svg", include_bytes!("../assets/fm/copy.svg")),
    ("fm/download.svg", include_bytes!("../assets/fm/download.svg")),
    ("fm/drive.svg", include_bytes!("../assets/fm/drive.svg")),
    ("fm/external.svg", include_bytes!("../assets/fm/external.svg")),
    ("fm/eye.svg", include_bytes!("../assets/fm/eye.svg")),
    ("fm/eye-off.svg", include_bytes!("../assets/fm/eye-off.svg")),
    ("fm/eye-watch.svg", include_bytes!("../assets/fm/eye-watch.svg")),
    ("fm/file.svg", include_bytes!("../assets/fm/file.svg")),
    ("fm/file-text.svg", include_bytes!("../assets/fm/file-text.svg")),
    ("fm/film.svg", include_bytes!("../assets/fm/film.svg")),
    ("fm/folder-fill.svg", include_bytes!("../assets/fm/folder-fill.svg")),
    ("fm/folder-plus.svg", include_bytes!("../assets/fm/folder-plus.svg")),
    ("fm/file-plus.svg", include_bytes!("../assets/fm/file-plus.svg")),
    ("fm/terminal.svg", include_bytes!("../assets/fm/terminal.svg")),
    ("fm/grid.svg", include_bytes!("../assets/fm/grid.svg")),
    ("fm/history.svg", include_bytes!("../assets/fm/history.svg")),
    ("fm/home.svg", include_bytes!("../assets/fm/home.svg")),
    ("fm/image.svg", include_bytes!("../assets/fm/image.svg")),
    ("fm/inbox.svg", include_bytes!("../assets/fm/inbox.svg")),
    ("fm/layers.svg", include_bytes!("../assets/fm/layers.svg")),
    ("fm/list.svg", include_bytes!("../assets/fm/list.svg")),
    ("fm/loader.svg", include_bytes!("../assets/fm/loader.svg")),
    ("fm/monitor.svg", include_bytes!("../assets/fm/monitor.svg")),
    ("fm/manual-order.svg", include_bytes!("../assets/fm/manual-order.svg")),
    ("fm/cut.svg", include_bytes!("../assets/fm/cut.svg")),
    ("fm/move.svg", include_bytes!("../assets/fm/move.svg")),
    ("fm/music.svg", include_bytes!("../assets/fm/music.svg")),
    ("fm/panel-left.svg", include_bytes!("../assets/fm/panel-left.svg")),
    ("fm/panel-right.svg", include_bytes!("../assets/fm/panel-right.svg")),
    ("fm/pencil.svg", include_bytes!("../assets/fm/pencil.svg")),
    ("fm/plus.svg", include_bytes!("../assets/fm/plus.svg")),
    ("fm/refresh.svg", include_bytes!("../assets/fm/refresh.svg")),
    ("fm/save.svg", include_bytes!("../assets/fm/save.svg")),
    ("fm/search.svg", include_bytes!("../assets/fm/search.svg")),
    ("fm/server.svg", include_bytes!("../assets/fm/server.svg")),
    ("fm/workspace.svg", include_bytes!("../assets/fm/workspace.svg")),
    ("fm/split.svg", include_bytes!("../assets/fm/split.svg")),
    ("fm/trash.svg", include_bytes!("../assets/fm/trash.svg")),
    ("fm/undo.svg", include_bytes!("../assets/fm/undo.svg")),
    ("fm/usb.svg", include_bytes!("../assets/fm/usb.svg")),
    ("fm/x.svg", include_bytes!("../assets/fm/x.svg")),
    ("fm/check.svg", include_bytes!("../assets/fm/check.svg")),
    ("app/icon.png", include_bytes!("../assets/app/icon.png")),
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = ICONS.iter().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        gpui_component_assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut found: Vec<SharedString> = ICONS.iter()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect();
        found.extend(gpui_component_assets::Assets.list(path)?);
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_sidebar_duotone_icons_are_embedded() {
        for name in ["home", "monitor", "document", "download", "picture", "music", "video", "drive", "usb", "server", "folder", "history", "project", "inbox"] {
            let data = Assets.load(&format!("fm/sidebar-{name}.svg")).unwrap().unwrap();
            let svg = std::str::from_utf8(&data).unwrap();
            assert!(svg.contains("opacity=\".26\"") && svg.contains("viewBox=\"0 0 24 24\""));
        }
    }

    #[test]
    fn file_actions_have_distinct_embedded_glyphs() {
        let glyphs = ["cut", "move", "manual-order"].map(|name|
            Assets.load(&format!("fm/{name}.svg")).unwrap().unwrap());
        for (index, glyph) in glyphs.iter().enumerate() {
            assert!(!glyph.is_empty() && !glyphs[..index].contains(glyph));
        }
    }

    #[test]
    fn tab_list_chevron_is_embedded() {
        assert!(Assets.load("fm/chevron-down.svg").unwrap().is_some());
    }
}
