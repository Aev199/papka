//! Independent tab groups and a bounded split tree. Only directory paths are stored.
use crate::browser::{Pane, display_name};
use crate::marked::Marked;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GroupId(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMode { List, Columns, Thumbnails }
impl ViewMode {
    pub fn from_miller(miller: bool) -> Self { if miller { Self::Columns } else { Self::List } }
    pub fn code(self) -> i64 { match self { Self::List => 0, Self::Columns => 1, Self::Thumbnails => 2 } }
    pub fn from_code(code: i64) -> Option<Self> { match code { 0 => Some(Self::List), 1 => Some(Self::Columns), 2 => Some(Self::Thumbnails), _ => None } }
}
fn next_tab_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
#[derive(Clone, Debug)]
pub struct Tab {
    pub pin_path: Option<PathBuf>, pub pinned: bool, pub title: String, pub pane: Pane,
    /// None only for legacy pane-wide mode; materialized before cross-pane moves.
    pub view: Option<ViewMode>,
    column_widths: Vec<(PathBuf, u16)>,
    id: u64,
}
impl Tab {
    pub fn new(path: impl AsRef<Path>) -> io::Result<Self> {
        let pane = Pane::new(path)?;
        Ok(Self { title: display_name(&pane.path), pane, pinned: false, pin_path: None, view: None, column_widths: Vec::new(), id: next_tab_id() })
    }
    pub fn new_location(path: impl AsRef<Path>) -> io::Result<Self> {
        let target = crate::browser::DirectoryTarget::location(path)?;
        Ok(Self::restored(target.into_path(), false, None))
    }
    /// Restore metadata without probing an offline network drive.
    pub fn restored(path: PathBuf, pinned: bool, pin_path: Option<PathBuf>) -> Self {
        Self { title: display_name(&path), pane: Pane::restored(path.clone()), pinned,
            pin_path: if pinned { Some(pin_path.unwrap_or(path)) } else { None }, view: None, column_widths: Vec::new(), id: next_tab_id() }
    }
    pub fn id(&self) -> u64 { self.id }
    pub fn column_width(&self, folder: &Path) -> Option<f32> {
        self.column_widths.iter().find(|(path,_)| crate::path_utils::same_path(path, folder)).map(|(_,width)| *width as f32)
    }
    pub fn set_column_width(&mut self, folder: PathBuf, width: Option<f32>) {
        if width.is_some_and(|width| !width.is_finite()) { return; }
        self.column_widths.retain(|(path,_)| !crate::path_utils::same_path(path, &folder));
        if let Some(width) = width {
            if self.column_widths.len() >= 128 { self.column_widths.remove(0); }
            self.column_widths.push((folder, width.round().clamp(150., 1200.) as u16));
        }
    }
    pub(crate) fn encode_column_widths(&self) -> String {
        // Match existing workspace path serialization.
        let values: Vec<_> = self.column_widths.iter().map(|(path,width)| (path.to_string_lossy(), *width)).collect();
        serde_json::to_string(&values).unwrap_or_default()
    }
    pub(crate) fn with_column_widths(mut self, encoded: Option<&str>) -> Self {
        if let Some(encoded) = encoded.filter(|s| s.len() <= 1024 * 1024) {
            if let Ok(values) = serde_json::from_str::<Vec<(String,u16)>>(encoded) {
                for (path,width) in values.into_iter().take(128) {
                    if !path.is_empty() && (150..=1200).contains(&width) {
                        self.set_column_width(PathBuf::from(path), Some(width as f32));
                    }
                }
            }
        }
        self
    }
    pub(crate) fn restore_at_pin(&mut self, anchor: PathBuf) {
        self.pane = Pane::restored(anchor.clone());
        self.title = display_name(&anchor);
    }
    pub fn with_view(mut self, view: Option<ViewMode>) -> Self { self.view = view; self }
    pub fn active(&self) -> &Pane { &self.pane }
    pub fn active_mut(&mut self) -> &mut Pane { &mut self.pane }
    pub fn navigate(&mut self, path: impl AsRef<Path>) -> io::Result<()> {
        self.pane.navigate(path)?; self.title = display_name(&self.pane.path); Ok(())
    }
    pub fn navigate_location(&mut self, path: impl AsRef<Path>) -> io::Result<()> {
        self.pane.navigate_location(path)?;
        self.title = display_name(&self.pane.path);
        Ok(())
    }
    pub fn navigate_resolved(&mut self, target: crate::browser::DirectoryTarget) {
        self.pane.navigate_resolved(target);
        self.title = display_name(&self.pane.path);
    }
}
#[derive(Clone, Debug)]
/// `miller`: legacy pane-wide view fallback for tabs without an explicit mode.
/// `project`: the named project the pane shows, if any.
pub struct Group { pub id: GroupId, pub tabs: Vec<Tab>, pub active_tab: usize, pub miller: bool, pub project: Option<PaneProject> }
/// A project lives inside one pane: its tabs are the pane's tabs, and the
/// pane returns to the tabs it showed before when the project closes.
#[derive(Clone, Debug)]
pub struct PaneProject { pub name: String, pub previous: Vec<Tab>, pub previous_active: usize, pub previous_miller: bool }
impl Group {
    pub fn view(&self) -> ViewMode { self.tabs[self.active_tab].view.unwrap_or(ViewMode::from_miller(self.miller)) }
    pub fn set_view(&mut self, mode: ViewMode) { self.tabs[self.active_tab].view = Some(mode); }
    pub fn materialize_views(&mut self, fallback: ViewMode) {
        for tab in &mut self.tabs { if tab.view.is_none() { tab.view = Some(fallback); } }
    }
    /// The project's content as a one-pane workspace, saved under its name.
    pub fn project_snapshot(&self) -> Option<(String, Workspace)> {
        let project = self.project.as_ref()?;
        let content = Group { id: GroupId(1), tabs: self.tabs.clone(), active_tab: self.active_tab, miller: self.miller, project: None };
        Workspace::from_parts(vec![content], Node::Leaf(GroupId(1)), GroupId(1)).ok().map(|w| (project.name.clone(), w))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis { Horizontal, Vertical }
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Leaf(GroupId),
    Split { axis: Axis, ratio: f32, first: Box<Node>, second: Box<Node> },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge { Left, Right, Top, Bottom }
pub const MAX_GROUPS: usize = 4;
pub const MAX_TABS: usize = 100;
/// Old tabs each held two folders; restoration must preserve both.
pub const MAX_RESTORED_TABS: usize = MAX_TABS * 2;
pub const CLOSED_TABS_REMEMBERED: usize = 20;

impl Node {
    pub fn encode(&self) -> String {
        match self {
            Self::Leaf(id) => id.0.to_string(),
            Self::Split { axis, ratio, first, second } => format!("{}({},{},{})",
                if *axis == Axis::Horizontal { "h" } else { "v" }, ratio, first.encode(), second.encode()),
        }
    }
    pub fn decode(input: &str) -> Option<Self> {
        fn parse(s: &[u8], pos: &mut usize, depth: usize) -> Option<Node> {
            if depth > 8 { return None; }
            let start = *pos;
            match *s.get(*pos)? {
                b'h' | b'v' => {
                    let axis = if s[*pos] == b'h' { Axis::Horizontal } else { Axis::Vertical };
                    *pos += 1;
                    if s.get(*pos) != Some(&b'(') { return None; } *pos += 1;
                    let begin = *pos;
                    while s.get(*pos).is_some_and(|c| *c != b',') { *pos += 1; }
                    let ratio: f32 = std::str::from_utf8(&s[begin..*pos]).ok()?.parse().ok()?;
                    if !ratio.is_finite() || s.get(*pos) != Some(&b',') { return None; } *pos += 1;
                    let first = Box::new(parse(s, pos, depth + 1)?);
                    if s.get(*pos) != Some(&b',') { return None; } *pos += 1;
                    let second = Box::new(parse(s, pos, depth + 1)?);
                    if s.get(*pos) != Some(&b')') { return None; } *pos += 1;
                    Some(Node::Split { axis, ratio: ratio.clamp(0.15, 0.85), first, second })
                }
                b'0'..=b'9' => {
                    while s.get(*pos).is_some_and(u8::is_ascii_digit) { *pos += 1; }
                    Some(Node::Leaf(GroupId(std::str::from_utf8(&s[start..*pos]).ok()?.parse().ok()?)))
                }
                _ => None,
            }
        }
        if input.len() > 4096 { return None; }
        let mut pos = 0;
        let node = parse(input.as_bytes(), &mut pos, 0)?;
        (pos == input.len()).then_some(node)
    }
    fn leaves(&self, out: &mut Vec<GroupId>) {
        match self { Self::Leaf(id) => out.push(*id), Self::Split { first, second, .. } => { first.leaves(out); second.leaves(out); } }
    }
    pub fn retain(&self, ids: &[GroupId]) -> Option<Node> {
        match self {
            Self::Leaf(id) => ids.contains(id).then(|| self.clone()),
            Self::Split { axis, ratio, first, second } => match (first.retain(ids), second.retain(ids)) {
                (Some(a), Some(b)) => Some(Self::Split { axis: *axis, ratio: *ratio, first: Box::new(a), second: Box::new(b) }),
                (Some(a), None) | (None, Some(a)) => Some(a), _ => None,
            },
        }
    }
    fn replace(&mut self, id: GroupId, node: &Node) -> bool {
        match self {
            Self::Leaf(old) if *old == id => { *self = node.clone(); true }
            Self::Split { first, second, .. } => first.replace(id, node) || second.replace(id, node), _ => false,
        }
    }
    pub fn signature(&self) -> String {
        match self { Self::Leaf(id) => id.0.to_string(), Self::Split { axis, first, second, .. } => format!("{}({},{})", if *axis == Axis::Horizontal { "h" } else { "v" }, first.signature(), second.signature()) }
    }
}

#[derive(Clone, Debug)]
pub struct Workspace {
    pub groups: Vec<Group>, pub root: Node, pub active: GroupId,
    closed_pane: Option<(Group, Node, GroupId)>,
    next_id: u64, closed: Vec<ClosedTab>, recent: Vec<GroupId>,
}

#[derive(Clone, Debug)]
struct ClosedTab {
    owner: GroupId,
    tab_id: u64,
    path: PathBuf,
    view: ViewMode,
    widths: Vec<(PathBuf, u16)>,
    // Only the last visit, not the entire tab history. Marks share storage.
    visit: Option<crate::browser::NavigationView>,
}

impl ClosedTab {
    fn snapshot(owner: GroupId, tab: &Tab, fallback: ViewMode) -> Self {
        Self { owner, tab_id: tab.id(), path: tab.pane.path.clone(),
            view: tab.view.unwrap_or(fallback), widths: tab.column_widths.clone(),
            visit: tab.pane.saved_view().cloned() }
    }
}
fn invalid(message: &str) -> io::Error { io::Error::new(io::ErrorKind::InvalidInput, message) }
impl Workspace {
    pub fn new(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::from_parts(vec![Group { id: GroupId(1), tabs: vec![Tab::new(path)?], active_tab: 0, miller: true, project: None }], Node::Leaf(GroupId(1)), GroupId(1))
    }
    pub fn from_parts(groups: Vec<Group>, root: Node, active: GroupId) -> io::Result<Self> {
        let mut ids = Vec::new(); root.leaves(&mut ids);
        if groups.is_empty() || groups.len() > MAX_GROUPS || groups.iter().map(|g|g.tabs.len()).sum::<usize>() > MAX_RESTORED_TABS
            || ids.len() != groups.len() || groups.iter().any(|g| g.tabs.is_empty() || g.active_tab >= g.tabs.len() || ids.iter().filter(|id| **id == g.id).count() != 1)
            || !groups.iter().any(|g|g.id == active) { return Err(invalid("Повреждённая раскладка")); }
        let next_id = groups.iter().map(|g| g.id.0).max().unwrap().checked_add(1).ok_or_else(|| invalid("Неверный идентификатор панели"))?;
        Ok(Self { groups, root, active, next_id, closed_pane: None, closed: Vec::new(), recent: vec![active] })
    }
    pub fn group(&self, id: GroupId) -> Option<&Group> { self.groups.iter().find(|g|g.id == id) }
    pub fn group_mut(&mut self, id: GroupId) -> Option<&mut Group> { self.groups.iter_mut().find(|g|g.id == id) }
    pub fn active_group(&self) -> &Group { self.group(self.active).unwrap() }
    pub fn active_group_mut(&mut self) -> &mut Group { self.group_mut(self.active).unwrap() }
    /// Resolve a row against its own visible tab *before* a press changes
    /// focus. Equal folder paths are not interchangeable between panes.
    pub fn entry_batch<'a>(&'a self, id: GroupId, path: &Path, live: &'a Marked) -> Option<&'a Marked> {
        let marks = if id == self.active {
            live
        } else {
            let group = self.group(id)?;
            group.tabs[group.active_tab].pane.saved_marks()?
        };
        marks.contains(path).then_some(marks)
    }

    pub fn entry_paths(&self, id: GroupId, path: &Path, live: &Marked) -> std::sync::Arc<Vec<PathBuf>> {
        self.entry_batch(id, path, live).map(Marked::drag_snapshot)
            .unwrap_or_else(|| std::sync::Arc::new(vec![path.to_owned()]))
    }

    pub fn active_tab(&self) -> &Tab { let g = self.active_group(); &g.tabs[g.active_tab] }
    pub fn active_pane(&self) -> &Pane { &self.active_tab().pane }
    pub fn active_pane_mut(&mut self) -> &mut Pane { &mut self.active_mut().pane }
    pub fn active(&self) -> &Tab { self.active_tab() }
    pub fn active_mut(&mut self) -> &mut Tab { let g = self.active_group_mut(); &mut g.tabs[g.active_tab] }
    pub fn focus(&mut self, id: GroupId) {
        if self.group(id).is_none() { return; }
        self.active = id; self.recent.retain(|old| *old != id); self.recent.push(id); self.check();
    }
    pub fn tab_count(&self) -> usize { self.groups.iter().map(|g|g.tabs.len()).sum() }
    pub fn background_tab(&mut self, id: GroupId, path: &Path) -> io::Result<usize> {
        if self.tab_count() >= MAX_TABS { return Err(invalid("Не больше ста вкладок")); }
        let g = self.group_mut(id).ok_or_else(|| invalid("Панель закрыта"))?;
        let tab = Tab::new_location(path)?.with_view(g.tabs[g.active_tab].view);
        g.tabs.push(tab);
        Ok(g.tabs.len() - 1)
    }

    pub fn new_tab(&mut self, id: GroupId, path: impl AsRef<Path>) -> io::Result<()> {
        if self.tab_count() >= MAX_TABS { return Err(invalid("Не больше ста вкладок")); }
        let tab = Tab::new_location(path)?;
        let g = self.group_mut(id).ok_or_else(|| invalid("Панель закрыта"))?;
        let tab = tab.with_view(g.tabs[g.active_tab].view);
        g.active_tab += 1; g.tabs.insert(g.active_tab, tab); self.focus(id); self.check(); Ok(())
    }
    pub fn toggle_pin(&mut self, id: GroupId, index: usize) {
        if let Some(tab) = self.group_mut(id).and_then(|g|g.tabs.get_mut(index)) { tab.pinned = !tab.pinned; tab.pin_path = tab.pinned.then(||tab.pane.path.clone()); }
    }
    fn remember(&mut self, id: GroupId, tab: &Tab) {
        let view = tab.view.unwrap_or_else(|| self.group(id).map_or(ViewMode::Columns, |g| ViewMode::from_miller(g.miller)));
        self.closed.push(ClosedTab::snapshot(id, tab, view));
        if self.closed.len() > CLOSED_TABS_REMEMBERED { self.closed.remove(0); }
    }
    fn remove_tab(&mut self, id: GroupId, index: usize) -> Tab {
        let g = self.group_mut(id).unwrap(); let tab = g.tabs.remove(index);
        g.active_tab = if index < g.active_tab { g.active_tab - 1 } else { g.active_tab.min(g.tabs.len().saturating_sub(1)) }; tab
    }
    pub fn close_tab(&mut self, id: GroupId, index: usize) {
        let Some(g) = self.group(id) else { return; };
        // A pinned tab stays until it is unpinned: that is what pinning is for.
        if index >= g.tabs.len() || g.tabs[index].pinned || (g.tabs.len() == 1 && self.groups.len() == 1) { return; }
        let tab = self.remove_tab(id,index); self.remember(id,&tab);
        if self.group(id).unwrap().tabs.is_empty() { self.close_group(id); } self.check();
    }
    pub fn close_other_tabs(&mut self, id: GroupId, keep: usize) {
        let Some(g) = self.group(id) else { return; };
        if keep >= g.tabs.len() { return; }
        let active = g.tabs[..keep].iter().filter(|t|t.pinned).count();
        let mut tabs = std::mem::take(&mut self.group_mut(id).unwrap().tabs);
        let mut retained = Vec::new();
        for (i, tab) in tabs.drain(..).enumerate() { if i == keep || tab.pinned { retained.push(tab); } else { self.remember(id,&tab); } }
        let g = self.group_mut(id).unwrap(); g.tabs = retained; g.active_tab = active; self.check();
    }
    pub fn can_reopen_tab(&self) -> bool { !self.closed.is_empty() && self.tab_count() < MAX_TABS }
    pub fn reopen_closed(&mut self) -> bool {
        if self.tab_count() >= MAX_TABS { return false; }
        while let Some(ClosedTab { owner: id, tab_id, path, view, widths, visit }) = self.closed.pop() {
            let target = if self.group(id).is_some() { id } else { self.active };
            if self.new_tab(target, path).is_ok() {
                if self.closed_pane.as_ref().is_some_and(|(g, _, _)| g.tabs.iter().any(|t| t.id() == tab_id)) {
                    self.closed_pane = None;
                }
                self.active_group_mut().set_view(view);
                self.active_mut().column_widths = widths;
                if let Some(visit) = visit {
                    let pane = self.active_pane_mut();
                    pane.remember_view(visit);
                    pane.request_saved_view();
                }
                return true;
            }
        } false
    }
    pub fn move_tab_within(&mut self, id: GroupId, from: usize, to: usize) {
        let Some(g) = self.group_mut(id) else { return; };
        if from >= g.tabs.len() { return; } let to = to.min(g.tabs.len()-1);
        let active = g.active_tab; let tab = g.tabs.remove(from); g.tabs.insert(to,tab);
        g.active_tab = if active == from { to } else if from < active && to >= active { active-1 } else if from > active && to <= active { active+1 } else { active }; self.check();
    }
    pub fn move_tab(&mut self, from: GroupId, index: usize, to: GroupId, position: usize) -> io::Result<()> {
        if self.group(from).is_none_or(|g| index >= g.tabs.len()) || self.group(to).is_none() { return Err(invalid("Вкладка или панель закрыта")); }
        if from == to { self.move_tab_within(from,index,position); return Ok(()); }
        let fallback = ViewMode::from_miller(self.group(from).unwrap().miller);
        let mut tab = self.remove_tab(from,index);
        if tab.view.is_none() { tab.view = Some(fallback); }
        let g = self.group_mut(to).unwrap(); let pos = position.min(g.tabs.len()); g.tabs.insert(pos,tab); g.active_tab = pos;
        if self.group(from).unwrap().tabs.is_empty() { self.close_group(from); }
        self.focus(to); self.check(); Ok(())
    }
    pub fn split(&mut self, id: GroupId, edge: Edge, source: Option<(GroupId, usize)>) -> io::Result<GroupId> {
        if self.groups.len() >= MAX_GROUPS { return Err(invalid("Не больше четырёх панелей")); }
        let g = self.group(id).ok_or_else(|| invalid("Панель закрыта"))?;
        let miller = g.miller;
        if source == Some((id,0)) && g.tabs.len() == 1 { return Err(invalid("Нельзя разделить единственную вкладку переносом")); }
        let copy = if let Some((src,index)) = source {
            let source = self.group(src).ok_or_else(|| invalid("Панель закрыта"))?;
            let mut tab = source.tabs.get(index).ok_or_else(|| invalid("Вкладка закрыта"))?.clone();
            if tab.view.is_none() { tab.view = Some(ViewMode::from_miller(source.miller)); }
            tab
        } else {
            if self.tab_count() >= MAX_TABS { return Err(invalid("Не больше ста вкладок")); }
            Tab::new_location(&g.tabs[g.active_tab].pane.path)?.with_view(g.tabs[g.active_tab].view)
        };
        let new = GroupId(self.next_id); self.next_id = self.next_id.checked_add(1).ok_or_else(||invalid("Неверный идентификатор панели"))?;
        let (first,second) = if matches!(edge,Edge::Left|Edge::Top) { (Node::Leaf(new),Node::Leaf(id)) } else { (Node::Leaf(id),Node::Leaf(new)) };
        self.root.replace(id,&Node::Split { axis: if matches!(edge,Edge::Left|Edge::Right) { Axis::Horizontal } else { Axis::Vertical }, ratio: 0.5, first: Box::new(first), second: Box::new(second) });
        self.closed_pane = None;
        self.groups.push(Group { id: new, tabs: vec![copy], active_tab: 0, miller, project: None });
        if let Some((src,index)) = source {
            self.remove_tab(src,index);
            if self.group(src).unwrap().tabs.is_empty() { self.close_group(src); }
        } self.focus(new); self.check(); Ok(new)
    }
    pub fn close_group(&mut self, id: GroupId) {
        if self.groups.len() <= 1 || self.group(id).is_none() { return; }
        let leaves = self.leaves(); let pos = leaves.iter().position(|leaf|*leaf == id).unwrap();
        let next = if pos > 0 { leaves[pos-1] } else { leaves[pos+1] };
        // Closing a pane keeps its pinned tabs: they move to the neighbour.
        // Preserve the active unpinned tab at the top of the bounded Ctrl+Shift+T stack.
        // An emptied source after a move or close_tab has no entries to record.
        let source = self.group(id).unwrap();
        let active = source.active_tab;
        let fallback = ViewMode::from_miller(source.miller);
        let pinned: Vec<Tab> = source.tabs.iter().filter(|t|t.pinned).cloned()
            .map(|mut tab| { if tab.view.is_none() { tab.view = Some(fallback); } tab }).collect();
        let indices = (0..source.tabs.len()).filter(|i| *i != active)
            .chain(std::iter::once(active));
        let closed: Vec<_> = indices.filter_map(|i| source.tabs.get(i))
            .filter(|tab| !tab.pinned)
            .map(|tab| ClosedTab::snapshot(id, tab, fallback))
            .collect();
        self.closed.extend(closed);
        self.closed.drain(..self.closed.len().saturating_sub(CLOSED_TABS_REMEMBERED));
        self.group_mut(next).unwrap().tabs.extend(pinned);
        let removed = self.groups.remove(self.groups.iter().position(|g| g.id == id).unwrap());
        // A move or close_tab empties the group before removing its slot.
        // Only explicit pane closure keeps a full, session-local undo.
        self.closed_pane = if removed.tabs.is_empty() { None }
            else { Some((removed, self.root.clone(), next)) };
        self.recent.retain(|old| *old != id);
        let ids: Vec<_> = self.groups.iter().map(|g|g.id).collect(); self.root = self.root.retain(&ids).unwrap();
        if self.active == id { self.focus(next); } self.check();
    }
    pub fn can_restore_pane(&self) -> bool {
        let Some((closed, tree, neighbour)) = &self.closed_pane else { return false };
        let Some(live) = self.group(*neighbour) else { return false };
        if self.groups.len() >= MAX_GROUPS || self.group(closed.id).is_some()
            || tree.retain(&self.leaves()).as_ref() != Some(&self.root)
            || closed.project.as_ref().is_some_and(|p| self.project_group(&p.name).is_some()) {
            return false;
        }
        let mut moved = 0;
        for tab in closed.tabs.iter().filter(|tab| tab.pinned) {
            if !live.tabs.iter().any(|t| t.id == tab.id && t.pinned) { return false; }
            moved += 1;
        }
        live.tabs.len() > moved && self.tab_count() + closed.tabs.len() - moved <= MAX_RESTORED_TABS
    }

    /// Keep edits in surviving panes, including navigation in transferred pinned tabs.
    pub fn restore_pane(&mut self) -> bool {
        if !self.can_restore_pane() { return false; }
        let Some((mut group, tree, neighbour)) = self.closed_pane.take() else { return false };
        for tab in group.tabs.iter_mut().filter(|t| t.pinned) {
            let index = self.group(neighbour).unwrap().tabs.iter().position(|t| t.id == tab.id).unwrap();
            *tab = self.remove_tab(neighbour, index);
        }
        let id = group.id;
        // Tabs individually closed before the pane was closed remain recoverable.
        self.closed.retain(|entry| !group.tabs.iter().any(|tab| tab.id() == entry.tab_id));
        self.groups.push(group);
        self.root = tree;
        self.focus(id);
        true
    }

    /// The pane showing project `name`.
    pub fn project_group(&self, name: &str) -> Option<GroupId> {
        self.groups.iter().find(|g| g.project.as_ref().is_some_and(|p| p.name == name)).map(|g| g.id)
    }
    /// Shows the saved project `content` in pane `id`; all its panes become
    /// tabs of that one pane. Returns the project the pane showed before, to
    /// be saved: switching projects keeps the original return point.
    pub fn open_project(&mut self, id: GroupId, name: &str, content: &Workspace) -> io::Result<Option<(String, Workspace)>> {
        let g = self.group(id).ok_or_else(|| invalid("Панель закрыта"))?;
        if self.project_group(name).is_some_and(|other| other != id) { return Err(invalid("Проект уже открыт в другой панели")); }
        let outgoing = g.project_snapshot();
        let mut tabs = Vec::new(); let mut active_tab = 0;
        for leaf in content.leaves() {
            let source = content.group(leaf).unwrap();
            if leaf == content.active { active_tab = tabs.len() + source.active_tab; }
            tabs.extend(source.tabs.iter().cloned().map(|mut tab| {
                if tab.view.is_none() { tab.view = Some(ViewMode::from_miller(source.miller)); } tab
            }));
        }
        if self.tab_count() - g.tabs.len() + tabs.len() > MAX_TABS { return Err(invalid("Не больше ста вкладок")); }
        let miller = content.active_group().miller;
        let g = self.group_mut(id).unwrap();
        let project = match g.project.take() {
            Some(old) => PaneProject { name: name.to_owned(), ..old },
            None => PaneProject { name: name.to_owned(), previous: std::mem::take(&mut g.tabs), previous_active: g.active_tab, previous_miller: g.miller },
        };
        g.tabs = tabs; g.active_tab = active_tab; g.miller = miller; g.project = Some(project);
        self.focus(id); self.check(); Ok(outgoing)
    }
    /// Turns pane `id`'s current tabs into project `name`; closing it later
    /// brings these same tabs back.
    pub fn start_project(&mut self, id: GroupId, name: &str) -> io::Result<Option<(String, Workspace)>> {
        if self.project_group(name).is_some() { return Err(invalid("Проект уже открыт")); }
        let g = self.group_mut(id).ok_or_else(|| invalid("Панель закрыта"))?;
        let outgoing = g.project_snapshot();
        let previous = match g.project.take() {
            Some(old) => (old.previous, old.previous_active, old.previous_miller),
            None => (g.tabs.clone(), g.active_tab, g.miller),
        };
        g.project = Some(PaneProject { name: name.to_owned(), previous: previous.0, previous_active: previous.1, previous_miller: previous.2 });
        Ok(outgoing)
    }
    /// Returns pane `id` to the tabs it showed before its project opened.
    /// The closed project's content comes back to be saved.
    pub fn close_project(&mut self, id: GroupId) -> Option<(String, Workspace)> {
        let g = self.group_mut(id)?;
        let snapshot = g.project_snapshot()?;
        let project = g.project.take().unwrap();
        g.tabs = project.previous; g.active_tab = project.previous_active.min(g.tabs.len() - 1); g.miller = project.previous_miller;
        self.check(); Some(snapshot)
    }
    /// Give every leaf the same area, including asymmetric three-pane trees.
    pub fn balance_panes(&mut self) {
        fn balance(node: &mut Node) -> usize {
            match node {
                Node::Leaf(_) => 1,
                Node::Split { first, second, ratio, .. } => {
                    let left = balance(first);
                    let total = left + balance(second);
                    *ratio = left as f32 / total as f32;
                    total
                }
            }
        }
        balance(&mut self.root);
    }

    pub fn set_ratio(&mut self, path: &[bool], ratio: f32) {
        if !ratio.is_finite() { return; } let mut node = &mut self.root;
        for second_child in path { match node { Node::Split { first,second,.. } => node = if *second_child { second } else { first }, _ => return } }
        if let Node::Split { ratio: old,.. } = node { *old = ratio.clamp(0.15,0.85); } self.check();
    }
    pub fn leaves(&self) -> Vec<GroupId> { let mut ids = Vec::new(); self.root.leaves(&mut ids); ids }
    pub fn signature(&self) -> String { self.root.signature() }
    pub fn other_group(&self, id: GroupId) -> Option<GroupId> {
        self.recent.iter().rev().copied().find(|old| *old != id && self.group(*old).is_some()).or_else(||self.leaves().into_iter().find(|old| *old != id))
    }
    pub fn neighbour(&self, id: GroupId, edge: Edge) -> Option<GroupId> {
        fn rects(node: &Node, rect: [f32;4], out: &mut Vec<(GroupId,[f32;4])>) {
            match node {
                Node::Leaf(id) => out.push((*id,rect)),
                Node::Split { axis,ratio,first,second } => {
                    let [x,y,w,h] = rect;
                    if *axis == Axis::Horizontal { rects(first,[x,y,w*ratio,h],out); rects(second,[x+w*ratio,y,w*(1.-ratio),h],out); }
                    else { rects(first,[x,y,w,h*ratio],out); rects(second,[x,y+h*ratio,w,h*(1.-ratio)],out); }
                }
            }
        }
        let mut boxes = Vec::new(); rects(&self.root,[0.,0.,1.,1.],&mut boxes);
        let a = boxes.iter().find(|(group,_)| *group == id)?.1;
        // Only panes sharing the requested edge qualify. Prefer the longest
        // shared segment, then the first pane in layout order on a tie.
        let mut best = None;
        let mut longest = 0.000001;
        for (group,b) in boxes {
            if group == id { continue; }
            let (gap, axis) = match edge {
                Edge::Left => (a[0] - (b[0]+b[2]), 1),
                Edge::Right => (b[0] - (a[0]+a[2]), 1),
                Edge::Top => (a[1] - (b[1]+b[3]), 0),
                Edge::Bottom => (b[1] - (a[1]+a[3]), 0),
            };
            if gap.abs() > 0.000001 { continue; }
            let overlap = (a[axis]+a[axis+2]).min(b[axis]+b[axis+2]) - a[axis].max(b[axis]);
            if overlap > longest {
                longest = overlap;
                best = Some(group);
            }
        }
        best
    }
    fn check(&self) {
        debug_assert!((1..=MAX_GROUPS).contains(&self.groups.len()));
        let ids = self.leaves(); debug_assert_eq!(ids.len(),self.groups.len());
        debug_assert!(self.group(self.active).is_some());
        debug_assert!(self.tab_count() <= MAX_RESTORED_TABS);
        debug_assert!(self.groups.iter().all(|g| !g.tabs.is_empty() && g.active_tab < g.tabs.len() && ids.iter().filter(|id| **id == g.id).count() == 1));
    }
}

/// Disambiguate folders as a group. Looking for a unique parent separately
/// for each tab can give the same label to ancestors at different depths.
/// Only include levels that actually split the remaining alternatives.
pub fn tab_titles(paths: &[PathBuf]) -> Vec<String> {
    use std::collections::HashMap;
    let mut titles: Vec<_> = paths.iter().map(|p| display_name(p)).collect();
    let mut groups: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, title) in titles.iter().enumerate() {
        groups.entry(title).or_default().push(i);
    }
    let mut pending: Vec<_> = groups.into_values().filter(|g| g.len() > 1).collect();
    if pending.is_empty() { return titles; }
    let mut parents: Vec<_> = paths.iter().map(|p| p.ancestors().skip(1)).collect();
    while let Some(group) = pending.pop() {
        // Two tabs of the very same directory should keep identical labels.
        if group.iter().all(|&i| paths[i] == paths[group[0]]) { continue; }
        let mut level: HashMap<String, Vec<usize>> = HashMap::new();
        for i in group {
            let context = parents[i].next().map(display_name).unwrap_or_default();
            level.entry(context).or_default().push(i);
        }
        let split = level.len() > 1;
        for (context, indices) in level {
            if context.is_empty() { continue; }
            if split {
                for &i in &indices { titles[i] = format!("{context} · {}", titles[i]); }
            }
            if indices.len() > 1 { pending.push(indices); }
        }
    }
    titles
}

#[cfg(test)]
mod tab_view_tests {
    use super::*;

    #[test]
    fn a_cursor_outside_the_marks_is_not_a_batch_but_one_real_mark_is() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ws = Workspace::new(tmp.path()).unwrap();
        let left = ws.active;
        let cursor = tmp.path().join("cursor");
        let marked: Marked = vec![tmp.path().join("only-mark")].into();
        ws.active_pane_mut().remember_view(crate::browser::NavigationView {
            selected: Some(cursor.clone()), marked: marked.clone(), ..Default::default()
        });
        let right = ws.split(left, Edge::Right, None).unwrap();
        for active in [right, left] {
            ws.focus(active);
            assert!(ws.entry_batch(left, &cursor, &marked).is_none());
            assert_eq!(ws.entry_paths(left, &cursor, &marked).as_slice(), std::slice::from_ref(&cursor));
            assert_eq!(ws.entry_batch(left, &marked[0], &marked), Some(&marked));
        }
    }

    #[test]
    fn both_buttons_use_the_source_tab_even_if_another_pane_shows_the_same_folder() {
        use crate::{browser::NavigationView, marked::Marked, operations::DropZone};
        use std::{fs, sync::Arc};

        for mode in [ViewMode::List, ViewMode::Columns, ViewMode::Thumbnails] {
            for shared in [true, false] {
                let tmp = tempfile::tempdir().unwrap();
                let mut ws = Workspace::new(tmp.path()).unwrap();
                let root = ws.active_pane().path.clone();
                let folder = root.join("A").join("РД");
                let other = if shared { folder.clone() } else { root.join("B").join("РД") };
                for dir in [&folder, &other] {
                    fs::create_dir_all(dir).unwrap();
                    for name in ["c", "b", "d", "a"] { fs::write(dir.join(name), name).unwrap(); }
                }
                let left = ws.active;
                ws.active_pane_mut().navigate(&folder).unwrap();
                ws.active_group_mut().set_view(mode);
                let marked: Marked = ["d", "b", "a"].map(|p| folder.join(p)).to_vec().into();
                ws.active_pane_mut().remember_view(NavigationView {
                    selected: Some(marked[1].clone()), marked: marked.clone(), ..Default::default()
                });
                let right = ws.split(left, Edge::Right, None).unwrap();
                ws.active_pane_mut().navigate(&other).unwrap();
                let live: Marked = ["b", "c"].map(|p| other.join(p)).to_vec().into();
                let group = ws.entry_paths(left, &folder.join("b"), &live);
                let single = ws.entry_paths(left, &folder.join("c"), &live);
                assert!(Arc::ptr_eq(&group, &marked.drag_snapshot()));
                assert_eq!(group.as_slice(), &*marked);
                assert_eq!(single.as_slice(), &[folder.join("c")]);
                assert_eq!(ws.entry_paths(right, &other.join("b"), &live).as_slice(), &*live);
                // A cancelled press has neither mutated a selection nor transferred files.
                assert_eq!(ws.active, right);
                assert_eq!(fs::read_dir(&folder).unwrap().count(), 4);
                assert_eq!(fs::read_dir(&other).unwrap().count(), 4);
                for (dir, paths, names) in [("batch", group, vec!["a", "b", "d"]), ("single", single, vec!["c"])] {
                    let to = root.join(dir);
                    fs::create_dir(&to).unwrap();
                    let mut zone = DropZone::default();
                    for path in paths.iter() { zone.add(path).unwrap(); }
                    for (_, result) in zone.copy_to(&to) { result.unwrap(); }
                    assert_eq!(fs::read_dir(&to).unwrap().count(), names.len());
                    for name in names { assert_eq!(fs::read_to_string(to.join(name)).unwrap(), name); }
                }
                // A second tab at the very same path owns different marks.
                ws.new_tab(left, &folder).unwrap();
                ws.focus(right);
                assert_eq!(ws.entry_paths(left, &folder.join("b"), &live).as_slice(), &[folder.join("b")]);
            }
        }
    }

    #[test]
    fn reopened_tab_keeps_just_its_visit_until_a_fresh_read() {
        let dir = tempfile::tempdir().unwrap();
        let mut ws = Workspace::new(dir.path()).unwrap();
        let side = ws.active;
        ws.new_tab(side, dir.path()).unwrap();
        ws.active_group_mut().set_view(ViewMode::Thumbnails);
        let folder = ws.active_pane().path.clone();
        let [first, second, last] = ["a", "b", "c"].map(|name| folder.join(name));
        for path in [&first, &second, &last] { std::fs::write(path, "file").unwrap(); }
        let marked: Marked = vec![first.clone(), second.clone(), last.clone()].into();
        let shared = marked.drag_snapshot();
        ws.active_pane_mut().remember_view(crate::browser::NavigationView {
            selected: Some(last.clone()), anchor: Some(first.clone()), marked,
            scroll: vec![(folder.clone(), -300.)], mode: 2, ..Default::default()
        });
        ws.close_tab(side, 1);
        assert!(ws.active_pane().pending_view().is_none());
        std::fs::remove_file(last).unwrap();
        assert!(ws.reopen_closed());
        assert_eq!(ws.active_group().view(), ViewMode::Thumbnails);
        let mut visit = ws.active_pane_mut().take_pending_view().expect("reopened tab lost its visit");
        assert!(std::sync::Arc::ptr_eq(&shared, &visit.marked.drag_snapshot()));
        assert_eq!(visit.scroll, vec![(folder.clone(), -300.)]);
        let listing = crate::browser::scan_directory(&folder, 100).unwrap();
        visit.reconcile_selection(&listing, &[0, 1]);
        assert_eq!(visit.marked.to_vec(), vec![first.clone(), second.clone()]);
        assert_eq!(visit.selected, Some(second));
        assert_eq!(visit.anchor, Some(first));
        assert_eq!(shared.len(), 3);
    }

    #[test]
    fn each_tab_keeps_its_view_through_move_split_and_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let mut ws = Workspace::new(dir.path()).unwrap();
        let left = ws.active;
        ws.active_group_mut().set_view(ViewMode::List);
        ws.new_tab(left, dir.path()).unwrap();
        assert_eq!(ws.active_group().view(), ViewMode::List);
        ws.active_group_mut().set_view(ViewMode::Thumbnails);
        let id = ws.active_tab().id();
        let right = ws.split(left, Edge::Right, Some((left, 1))).unwrap();
        assert_eq!(ws.group(left).unwrap().view(), ViewMode::List);
        assert_eq!(ws.group(right).unwrap().view(), ViewMode::Thumbnails);
        assert_eq!(ws.active_tab().id(), id);
        ws.move_tab(right, 0, left, 1).unwrap();
        assert_eq!(ws.active_group().view(), ViewMode::Thumbnails);
        ws.close_tab(left, 1);
        assert_eq!(ws.active_group().view(), ViewMode::List);
        assert!(ws.reopen_closed());
        assert_eq!(ws.active_group().view(), ViewMode::Thumbnails);
    }
}

#[cfg(all(test, windows))]
mod offline_network_tests {
    use super::*;
    #[test]
    fn network_location_history_and_duplicate_do_not_require_a_live_server() {
        // Reserved .invalid DNS name: no lookup should be needed at all.
        let path = PathBuf::from(r"\\papka-offline.invalid\share\folder");
        let tmp=tempfile::tempdir().unwrap();
        let mut ws=Workspace::new(tmp.path()).unwrap();
        ws.active_mut().navigate_location(&path).unwrap();
        assert_eq!(ws.active_pane().path,path);
        let group=ws.active;
        ws.new_tab(group,&path).unwrap();
        ws.active_group_mut().set_view(ViewMode::Thumbnails);
        ws.active_mut().set_column_width(path.clone(),Some(400.));
        ws.close_tab(group,1);
        assert!(ws.reopen_closed());
        assert_eq!(ws.active_pane().path,path);
        assert_eq!(ws.active_group().view(),ViewMode::Thumbnails);
        assert_eq!(ws.active_tab().column_width(&path),Some(400.));
        ws.active_mut().navigate_location(tmp.path()).unwrap();
        assert!(ws.active_pane_mut().back());
        assert_eq!(ws.active_pane().path,path);
        assert!(ws.active_pane_mut().forward());
        assert!(ws.active_mut().navigate_location(r"\\.\C$").is_err());
    }
}
