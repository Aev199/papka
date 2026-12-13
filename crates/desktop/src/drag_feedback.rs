//! One decision for the label and the release. Re-evaluate at release, but
//! never scan a batch, probe an archive or query a volume while painting.
use std::path::{Path, PathBuf};
use std::sync::Arc;

use filemanager_core::{archive, browser::display_name, path_utils::{is_inside, same_path, same_volume}};
use gpui::{div, point, prelude::*, px, Modifiers, Window};

use crate::{DropAt, Explorer, theme::*};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Action { Copy, Move, Extract, Choose, Blocked }

#[derive(Clone, Copy, PartialEq)]
enum Content { Files, Archive, MixedArchive }

struct Origin {
    folder: Option<PathBuf>,
    content: Content,
}

impl Origin {
    fn new(paths: &[PathBuf]) -> Self {
        let folder = paths.first().and_then(|p| p.parent()).filter(|first| {
            paths.iter().all(|p| p.parent().is_some_and(|p| p == *first || same_path(p, first)))
        }).map(Path::to_owned);
        let content = if folder.is_some() {
            if archive::is_inside(&paths[0]) { Content::Archive } else { Content::Files }
        } else if !Explorer::any_in_archive(paths) {
            Content::Files
        } else if crate::archives::one_archive(paths).is_some() {
            Content::Archive
        } else {
            Content::MixedArchive
        };
        Self { folder, content }
    }
}

#[derive(Clone, Copy)]
enum Rule {
    Blocked,
    Extract,
    Transfer { here: bool, same_drive: bool },
}

impl Rule {
    fn inspect(paths: &[PathBuf], origin: &Origin, folder: &Path) -> Self {
        // An ordinary selection contains immediate children of one folder.
        // No one of them can contain a target outside that tree.
        let check_nesting = origin.folder.as_ref().is_none_or(|parent| is_inside(folder, parent));
        if paths.is_empty() || (check_nesting && crate::invalid_drop_target(paths, folder)) || archive::split(folder).is_some() {
            return Self::Blocked;
        }
        match origin.content {
            Content::Archive => Self::Extract,
            Content::MixedArchive => Self::Blocked,
            Content::Files => Self::Transfer {
                here: origin.folder.as_ref().is_some_and(|parent| same_path(parent, folder)),
                same_drive: same_volume(&paths[0], folder),
            },
        }
    }

    fn action(self, keys: Modifiers, right: bool) -> Action {
        match self {
            Self::Blocked => Action::Blocked,
            Self::Extract => Action::Extract,
            Self::Transfer { here: true, .. } if right || !keys.control => Action::Blocked,
            Self::Transfer { .. } if right => Action::Choose,
            Self::Transfer { same_drive, .. } => {
                if keys.control || (!keys.shift && !same_drive) { Action::Copy } else { Action::Move }
            }
        }
    }
}

pub(super) fn release(paths: &[PathBuf], folder: &Path, keys: Modifiers, right: bool) -> Action {
    Rule::inspect(paths, &Origin::new(paths), folder).action(keys, right)
}

// Always include a parent, even when only the *destinations* have identical
// leaves. Skip identical intermediate levels to reach the project or drive.
fn location(path: &Path, other: Option<&Path>) -> String {
    let leaf = display_name(path);
    let Some(mut parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) else { return leaf };
    let mut skipped = false;
    let mut peer = other.and_then(Path::parent);
    if other.is_some_and(|other| display_name(other) == leaf && !same_path(path, other)) {
        while peer.is_some_and(|p| display_name(p) == display_name(parent)) {
            let Some(next) = parent.parent() else { break };
            parent = next;
            peer = peer.and_then(Path::parent);
            skipped = true;
        }
    }
    let parent = display_name(parent);
    let separator = if skipped { " › … › " } else { " › " };
    let parent = compact(&parent, peer.map(display_name));
    let leaf = compact(&leaf, other.map(display_name));
    format!("{parent}{separator}{leaf}")
}

fn compact(name: &str, peer: Option<String>) -> String {
    let count = name.chars().count();
    if count <= 18 { return name.to_owned(); }
    // Don't elide the very character that distinguishes two long projects.
    if let Some(peer) = peer.filter(|value| value != name) {
        let common = name.chars().zip(peer.chars()).take_while(|(a, b)| a == b).count();
        if common >= 9 {
            let start = common.saturating_sub(8);
            let middle: String = name.chars().skip(start).take(16).collect();
            return format!("…{middle}{}", if count > start + 16 { "…" } else { "" });
        }
    }
    format!("{}…{}", name.chars().take(9).collect::<String>(), name.chars().skip(count - 8).collect::<String>())
}

pub(super) struct Feedback {
    paths: Arc<Vec<PathBuf>>,
    origin: Origin,
    at: DropAt,
    rule: Rule,
    source: String,
    destination: String,
}

impl Feedback {
    pub(super) fn new(paths: Arc<Vec<PathBuf>>) -> Self {
        let origin = Origin::new(&paths);
        let mut preview = Self { paths, origin, at: DropAt::Nothing, rule: Rule::Blocked,
            source: String::new(), destination: String::new() };
        preview.hover(DropAt::Nothing);
        preview
    }

    pub(super) fn hover(&mut self, at: DropAt) {
        if self.at == at && !self.source.is_empty() { return; }
        let folder = match &at { DropAt::Folder(folder) => Some(folder.as_path()), _ => None };
        self.rule = folder.map_or(Rule::Blocked, |p| Rule::inspect(&self.paths, &self.origin, p));
        self.source = self.origin.folder.as_deref().map_or_else(
            || "Несколько папок".to_owned(), |source| location(source, folder));
        self.destination = match &at {
            DropAt::Folder(folder) => location(folder, self.origin.folder.as_deref()),
            DropAt::Stage => "Файлы для переноса".to_owned(),
            DropAt::Nothing => "Выберите папку".to_owned(),
        };
        self.at = at;
    }

    fn caption(&self, keys: Modifiers, right: bool, manual: Option<&Path>) -> &'static str {
        match &self.at {
            DropAt::Nothing => "",
            DropAt::Stage if self.origin.content == Content::Files => "Отложить",
            DropAt::Stage => "Сюда нельзя",
            DropAt::Folder(folder) if !right && !keys.control && !keys.shift
                && manual == Some(folder.as_path()) => "Переставить",
            DropAt::Folder(_) => match self.rule.action(keys, right) {
                Action::Choose => "Отпустите для выбора",
                Action::Extract if right => "Отпустите: извлечение",
                Action::Extract => "Извлечь",
                Action::Copy if keys.control => "Ctrl · Копия",
                Action::Copy => "Копия",
                Action::Move if keys.shift => "Shift · Перенос",
                Action::Move => "Перенос",
                Action::Blocked if !right && matches!(self.rule, Rule::Transfer { here: true, .. }) => "Ctrl для копии",
                Action::Blocked => "Сюда нельзя",
            },
        }
    }

    pub(super) fn badge(&self, window: &Window, right: bool, manual: Option<&Path>, lift: f32) -> impl IntoElement + use<> {
        let caption = self.caption(window.modifiers(), right, manual);
        let name = match self.paths.as_slice() {
            [single] => format!("1 · {}", display_name(single)),
            many => format!("Выбрано: {}", many.len()),
        };
        let cursor = window.mouse_position();
        let size = window.viewport_size();
        let width = px(308.);
        let gap = px(4. + 10. * lift);
        let x = if cursor.x + width + gap > size.width { cursor.x - width - gap } else { cursor.x + gap };
        let y = if cursor.y + px(94.) > size.height { cursor.y - px(89.) } else { cursor.y + gap };
        let route = |label: &'static str, value: String| div().flex().items_center().gap_2().text_size(px(12.))
            .child(div().w(px(46.)).flex_none().opacity(0.75).child(label))
            .child(div().flex_1().min_w_0().truncate().child(value));
        gpui::anchored().position(point(x, y)).snap_to_window_with_margin(px(5.)).child(
            div().w(width).flex().flex_col().px_3().py_1p5().rounded(px(5.))
                .bg(rgb(SELECTED)).border_1().border_color(rgb(SELECTED_BORDER))
                .text_color(rgb(SELECTION_TEXT)).text_size(px(13.)).line_height(px(19.))
                .opacity(0.65 + 0.35 * lift).shadow_md()
                .child(div().flex().items_center().gap_2()
                    .child(gpui::svg().path(if self.paths.len() > 1 { "fm/layers.svg" } else { "fm/file.svg" })
                        .size(px(15.)).flex_none().text_color(rgb(SELECTION_TEXT)))
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .when(!caption.is_empty(), |row| row.child(div().flex_none().rounded_sm()
                        .bg(rgb(PRIMARY_HOVER)).px_1p5().text_size(px(12.)).child(caption))))
                .child(route("Откуда", self.source.clone()))
                .child(route("Куда", self.destination.clone()))
        )
    }
}

pub(super) fn destination_label(paths: &[PathBuf], folder: &Path) -> String {
    location(folder, paths.first().and_then(|path| path.parent()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(control: bool, shift: bool) -> Modifiers {
        Modifiers { control, shift, ..Default::default() }
    }

    #[test]
    fn source_and_target_distinguish_projects_and_follow_last_modifier() {
        let from = Path::new("Проект А/Раздел/РД");
        let to = Path::new("Проект Б/Раздел/РД");
        let north = Path::new("Корпус номер 01 · строительство/РД");
        let south = Path::new("Корпус номер 02 · строительство/РД");
        assert_ne!(location(north, Some(south)), location(south, Some(north)));
        let files = Arc::new(vec![from.join("1.dwg"), from.join("2.dwg")]);
        let mut preview = Feedback::new(files.clone());
        preview.hover(DropAt::Folder(to.to_owned()));
        assert_eq!(preview.source, "Проект А › … › РД");
        assert_eq!(preview.destination, "Проект Б › … › РД");
        for (modifiers, word, action) in [
            (keys(true, false), "Ctrl · Копия", Action::Copy),
            (keys(false, true), "Shift · Перенос", Action::Move),
            (keys(true, true), "Ctrl · Копия", Action::Copy),
        ] {
            assert_eq!(preview.caption(modifiers, false, None), word);
            assert_eq!(release(&files, to, modifiers, false), action);
            assert_eq!(release(&files, to, modifiers, true), Action::Choose);
            assert_eq!(preview.caption(modifiers, true, None), "Отпустите для выбора");
        }
        preview.hover(DropAt::Folder(from.to_owned()));
        assert_eq!(release(&files, from, keys(false, false), false), Action::Blocked);
        assert_eq!(release(&files, from, keys(true, false), false), Action::Copy);
        assert_eq!(release(&files, from, keys(true, false), true), Action::Blocked);
        assert_eq!(preview.caption(keys(false, false), false, Some(from)), "Переставить");
        assert_eq!(preview.caption(keys(true, false), false, Some(from)), "Ctrl · Копия");
        preview.hover(DropAt::Stage);
        assert_eq!(preview.caption(keys(false, false), false, None), "Отложить");
        preview.hover(DropAt::Nothing);
        assert_eq!(preview.caption(keys(false, false), false, None), "");
    }

    #[test]
    fn mixed_staging_has_no_fake_source_and_any_nested_member_blocks_the_entire_drop() {
        let files = Arc::new(vec![PathBuf::from("A/РД/first"), PathBuf::from("B/РД/folder")]);
        let mut preview = Feedback::new(files.clone());
        assert_eq!(preview.source, "Несколько папок");
        let target = Path::new("A/РД");
        preview.hover(DropAt::Folder(target.to_owned()));
        assert_eq!(preview.source, "Несколько папок");
        assert_eq!(preview.destination, "A › РД");
        assert_eq!(release(&files, target, keys(false, true), false), Action::Move);
        for folder in ["B/РД/folder", "B/РД/folder/nested"] {
            let target = Path::new(folder);
            preview.hover(DropAt::Folder(target.to_owned()));
            for right in [true, false] {
                assert_eq!(release(&files, target, keys(true, false), right), Action::Blocked);
                assert_eq!(preview.caption(keys(true, false), right, None), "Сюда нельзя");
            }
        }
        assert_eq!(release(&files, Path::new("B/РД/folder2"), keys(true, false), false), Action::Copy);
    }

    #[test]
    fn extraction_never_promises_move_or_copy_and_read_only_destinations_stay_blocked() {
        let root = std::env::temp_dir().join(format!("papka-drop-feedback-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let archive = root.join("pack.zip");
        std::fs::write(&archive, b"").unwrap();
        let files = Arc::new(vec![archive.join("one"), archive.join("two")]);
        let mut preview = Feedback::new(files.clone());
        preview.hover(DropAt::Folder(root.clone()));
        for modifiers in [keys(true, false), keys(false, true), keys(false, false)] {
            assert_eq!(preview.caption(modifiers, false, None), "Извлечь");
            assert_eq!(release(&files, &root, modifiers, false), Action::Extract);
            assert_eq!(release(&files, &root, modifiers, true), Action::Extract);
        }
        for target in [&archive, &archive.join("sub")] {
            preview.hover(DropAt::Folder(target.clone()));
            assert_eq!(preview.caption(keys(true, false), false, None), "Сюда нельзя");
            assert_eq!(release(&files, target, keys(false, true), true), Action::Blocked);
        }
        assert_eq!(release(&[files[0].clone(), root.join("loose")], &root, keys(true, false), false), Action::Blocked);
        preview.hover(DropAt::Stage);
        assert_eq!(preview.caption(keys(false, false), false, None), "Сюда нельзя");
        std::fs::remove_file(archive).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
