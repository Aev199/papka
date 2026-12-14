//! «Тип»: a pane shows only files of one kind (drawings, PDF, …) in one
//! click; folders stay, so the way to more such files stays open.

use std::collections::HashMap;

use filemanager_core::kinds::Kind;
use filemanager_core::panes::GroupId;
use gpui::Context;

use crate::Explorer;

#[derive(Default)]
pub(crate) struct KindFilters {
    pub(crate) custom: Vec<ExtensionGroup>,
    by_pane: HashMap<GroupId, Kind>,
}

impl KindFilters {
    pub(crate) fn get(&self, group: GroupId) -> Option<Kind> { self.by_pane.get(&group).copied() }
    pub(crate) fn retain(&mut self, panes: &[GroupId]) { self.by_pane.retain(|id, _| panes.contains(id)); }
}

impl Explorer {
    /// Shows only files of `kind` in the active pane (None: all again).
    pub(crate) fn set_kind_filter(&mut self, kind: Option<Kind>, cx: &mut Context<Self>) {
        let group = self.browser.active;
        self.search.reveal_on_load = None;
        match kind {
            Some(kind) => {
                self.kinds.by_pane.insert(group, kind);
                self.reconcile_filter_selection();
                // The chip in the status bar says it; the message would repeat it.
                self.status.clear();
            }
            None => {
                self.kinds.by_pane.remove(&group);
                self.status = "Фильтр по типу снят".into();
            }
        }
        self.context_menu = None;
        cx.notify();
    }

    /// Kinds of the files in the active pane's folder, with counts.
    pub(crate) fn kinds_here(&self) -> Vec<(Kind, usize)> {
        let folder = self.pane_path(self.active_side());
        let Some(listing) = self.dirs.cache.get(&folder) else { return Vec::new() };
        let files = listing.entries.iter()
            .filter(|entry| !entry.is_directory && (self.show_hidden || !entry.hidden))
            .map(|entry| entry.path.as_path());
        let mut counts = filemanager_core::kinds::count(files.clone());
        for (index, group) in self.kinds.custom.iter().enumerate() {
            if group.name.is_empty() { continue; }
            let count = files.clone().filter(|path| group.matches(path)).count();
            counts.push((Kind::Custom(index), count));
        }
        counts
    }
}

pub(crate) const CUSTOM_KEY: &str = "custom_extensions_v1";
pub(crate) const GROUP_COUNT: usize = 6;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ExtensionGroup {
    pub name: String,
    pub extensions: Vec<String>,
}

impl ExtensionGroup {
    pub fn parse(name: &str, values: &str) -> Result<Self, &'static str> {
        let name = name.trim();
        if name.is_empty() && values.trim().is_empty() { return Ok(Self::default()); }
        if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
            return Err("Введите название длиной до 40 знаков");
        }
        let mut extensions = Vec::new();
        for token in values.split(|c: char| c.is_whitespace() || c == ',' || c == ';').filter(|s| !s.is_empty()) {
            let ext = token.strip_prefix("*.").or_else(|| token.strip_prefix('.')).unwrap_or(token).to_lowercase();
            if ext.is_empty() || ext.len() > 64 || !ext.chars().all(|c| c.is_alphanumeric() || "-_+".contains(c)) {
                return Err("Укажите расширения через запятую, например p3d, p2dx, mgt");
            }
            if !extensions.contains(&ext) { extensions.push(ext); }
            if extensions.len() > 64 { return Err("Допускается до 64 расширений на группу"); }
        }
        if extensions.is_empty() { return Err("Укажите хотя бы одно расширение"); }
        Ok(Self { name: name.to_owned(), extensions })
    }

    fn matches(&self, path: &std::path::Path) -> bool {
        path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| self.extensions.contains(&ext.to_lowercase()))
    }
}

impl KindFilters {
    pub fn load(raw: Option<&str>) -> Self {
        let custom = raw.unwrap_or_default().split('\n').take(GROUP_COUNT)
            .map(|line| line.split_once('\t').and_then(|(name, values)| ExtensionGroup::parse(name, values).ok()).unwrap_or_default())
            .collect();
        Self { custom, ..Self::default() }
    }

    pub fn encode(groups: &[ExtensionGroup]) -> String {
        groups.iter().map(|g| format!("{}\t{}", g.name, g.extensions.join(","))).collect::<Vec<_>>().join("\n")
    }

    pub fn title(&self, kind: Kind) -> String {
        if let Kind::Custom(index) = kind {
            if let Some(group) = self.custom.get(index) { return group.name.clone(); }
        }
        kind.name().to_owned()
    }

    pub fn matches(&self, kind: Kind, path: &std::path::Path) -> bool {
        match kind {
            Kind::Custom(index) => self.custom.get(index).is_some_and(|group| group.matches(path)),
            _ => Kind::of(path) == Some(kind),
        }
    }

    pub fn update_groups(&mut self, groups: Vec<ExtensionGroup>) {
        self.by_pane.retain(|_, kind| match *kind {
            Kind::Custom(index) => self.custom.get(index) == groups.get(index),
            _ => true,
        });
        self.custom = groups;
    }
}

#[test]
fn extension_groups_round_trip_and_match_independently() {
    use std::path::Path;
    let group = ExtensionGroup::parse("Модели", "*.P3D, .p3d; mgt DWG").unwrap();
    assert_eq!(group.extensions.len(), 3);
    let raw = KindFilters::encode(&[ExtensionGroup::default(), group]);
    let filters = KindFilters::load(Some(&raw));
    assert!(filters.matches(Kind::Custom(1), Path::new("Расчёт.MGT")));
    assert!(filters.matches(Kind::Custom(1), Path::new("план.dwg")));
    assert!(filters.matches(Kind::Drawings, Path::new("план.dwg")));
    assert!(!filters.matches(Kind::Custom(1), Path::new("план.dwg.bak")));
    assert!(ExtensionGroup::parse("Ошибка", "*.*").is_err());
}
