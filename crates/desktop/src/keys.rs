//! Keyboard shortcuts and keyboard-driven navigation.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use filemanager_core::browser;
use gpui::{px, actions, App, Context, Focusable, KeyBinding, ScrollStrategy, Window};

use crate::{Explorer, FolderView, GroupId};

actions!(filemanager, [
    ShortcutHelp, NextSettingsPage, PreviousSettingsPage, PaletteEnter, SettingsToggle, SettingsApply, OpenPalette, OpenSettings, Back, Forward, Up, NewTab, CloseTab, NextTab, PrevTab, Split, Refresh, Stage, Find,
    AddressBar, RenameSelected, NewFolder, DismissOverlay, SelectNext, SelectPrev,
    SelectFirst, SelectLast, SelectPageDown, SelectPageUp, OpenSelected, ColumnLeft, ColumnRight, RecycleSelected, ToggleDeleteChoice, AcceptDeleteChoice,
    SplitRight, SplitDown, ClosePane, ExpandPane, RestorePane, BalancePanes, ReopenTab, ReopenWindow, ReturnToPin, PreviousPane,
    ToggleHidden, SwitchPane, ToggleSidebar, ToggleInspector, ViewList, ViewColumns,
    CopyPath, SelectAll, ExtendNext, ExtendPrev, ExtendLeft, ExtendRight, ExtendFirst, ExtendLast,
    ExtendPageUp, ExtendPageDown, ClipboardCopy, ClipboardCut, ClipboardPaste, UndoLast,
    OpenJump, FilterEnter, FilterSearch, LabelWork, LabelReview, LabelIssued, LabelObsolete, LabelImportant, LabelClear,
    CopyToOther, MoveToOther, NewFile, Terminal, TerminalAdmin, ViewThumbs,
    VersionRulesTab, VersionRulesTabPrev, UpdateTab, UpdateTabPrev, UpdateAccept, ConflictTab, ConflictTabPrev,
]);

const CONTEXT: &str = "Filemanager";
// Only browsing and read-only actions are shared with the preview. A
// shortcut added for the file list should not mutate it behind the overlay.
const BROWSE: &str = "Filemanager || PapkaPreview";

pub fn bind(cx: &mut App) {
    cx.bind_keys([
        // The component only supplies document-edge shortcuts on macOS.
        // Keep the standard Windows/Linux keys inside text inputs.
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-home", gpui_component::input::MoveToStart, Some("Input")),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-end", gpui_component::input::MoveToEnd, Some("Input")),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-shift-home", gpui_component::input::SelectToStart, Some("Input")),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-shift-end", gpui_component::input::SelectToEnd, Some("Input")),
        KeyBinding::new("up", SelectPrev, Some("CommandPalette > Input")),
        KeyBinding::new("down", SelectNext, Some("CommandPalette > Input")),
        KeyBinding::new("enter", PaletteEnter, Some("CommandPalette > Input")),
        KeyBinding::new("escape", DismissOverlay, Some("CommandPalette > Input")),
        KeyBinding::new("f1", ShortcutHelp, Some(CONTEXT)),
        KeyBinding::new("ctrl-tab", NextSettingsPage, Some("SettingsOverlay")),
        KeyBinding::new("ctrl-shift-tab", PreviousSettingsPage, Some("SettingsOverlay")),
        KeyBinding::new("up", SelectPrev, Some("SettingsOverlay")),
        KeyBinding::new("down", SelectNext, Some("SettingsOverlay")),
        KeyBinding::new("space", SettingsToggle, Some("SettingsOverlay")),
        KeyBinding::new("enter", SettingsApply, Some("SettingsOverlay")),
        KeyBinding::new("escape", DismissOverlay, Some("SettingsOverlay")),
        // The quick filter keeps the list under the keyboard: arrows move the
        // selection, Enter opens it; Shift+Enter searches subfolders.
        KeyBinding::new("up", SelectPrev, Some("QuickFilter > Input")),
        KeyBinding::new("down", SelectNext, Some("QuickFilter > Input")),
        KeyBinding::new("enter", FilterEnter, Some("QuickFilter > Input")),
        KeyBinding::new("shift-enter", FilterSearch, Some("QuickFilter > Input")),
        KeyBinding::new("ctrl-k", OpenPalette, Some(CONTEXT)),
        KeyBinding::new("ctrl-p", OpenJump, Some(CONTEXT)),
        KeyBinding::new("ctrl-p", OpenJump, Some("CommandPalette > Input")),
        // Atlas opens its command list with Ctrl+Shift+P and toggles hidden files with Ctrl+.
        KeyBinding::new("ctrl-shift-p", OpenPalette, Some(CONTEXT)),
        KeyBinding::new("ctrl-.", ToggleHidden, Some(CONTEXT)),
        KeyBinding::new("ctrl-,", OpenSettings, Some(CONTEXT)),
        KeyBinding::new("alt-left", Back, Some(CONTEXT)),
        KeyBinding::new("alt-right", Forward, Some(CONTEXT)),
        KeyBinding::new("alt-up", Up, Some(CONTEXT)),
        KeyBinding::new("backspace", Up, Some(CONTEXT)),
        KeyBinding::new("ctrl-t", NewTab, Some(CONTEXT)),
        KeyBinding::new("ctrl-w", CloseTab, Some(CONTEXT)),
        KeyBinding::new("ctrl-tab", NextTab, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-tab", PrevTab, Some(CONTEXT)),
        KeyBinding::new("ctrl-\\", Split, Some(CONTEXT)),
        KeyBinding::new("f5", Refresh, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-d", Stage, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-s", SplitRight, Some(CONTEXT)),
        KeyBinding::new("ctrl-alt-s", SplitDown, Some(CONTEXT)),
        KeyBinding::new("f11", ExpandPane, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-r", RestorePane, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-e", BalancePanes, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-w", ClosePane, Some(CONTEXT)),
        KeyBinding::new("ctrl-alt-w", ReopenWindow, Some(CONTEXT)),
        KeyBinding::new("alt-home", ReturnToPin, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-t", ReopenTab, Some(CONTEXT)),
        KeyBinding::new("shift-tab", PreviousPane, Some(CONTEXT)),
        KeyBinding::new("ctrl-pagedown", NextTab, Some(CONTEXT)),
        KeyBinding::new("ctrl-pageup", PrevTab, Some(CONTEXT)),
        KeyBinding::new("ctrl-f", Find, Some(CONTEXT)),
        KeyBinding::new("ctrl-l", AddressBar, Some(CONTEXT)),
        KeyBinding::new("f2", RenameSelected, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-n", NewFolder, Some(CONTEXT)),
        KeyBinding::new("ctrl-n", NewFile, Some(CONTEXT)),
        KeyBinding::new("alt-c", CopyToOther, Some(CONTEXT)),
        KeyBinding::new("alt-m", MoveToOther, Some(CONTEXT)),
        KeyBinding::new("f10", Terminal, Some(CONTEXT)),
        KeyBinding::new("ctrl-f10", TerminalAdmin, Some(CONTEXT)),
        KeyBinding::new("escape", DismissOverlay, Some(BROWSE)),
        KeyBinding::new("escape", DismissOverlay, Some("PapkaNameDialog")),
        KeyBinding::new("escape", DismissOverlay, Some("PapkaDelete")),
        KeyBinding::new("enter", AcceptDeleteChoice, Some("PapkaDelete")),
        KeyBinding::new("tab", ToggleDeleteChoice, Some("PapkaDelete")),
        KeyBinding::new("shift-tab", ToggleDeleteChoice, Some("PapkaDelete")),
        KeyBinding::new("tab", VersionRulesTab, Some("VersionRules > Input")),
        KeyBinding::new("shift-tab", VersionRulesTabPrev, Some("VersionRules > Input")),
        KeyBinding::new("escape", DismissOverlay, Some("VersionRules > Input")),
        KeyBinding::new("tab", VersionRulesTab, Some("VersionRules")),
        KeyBinding::new("shift-tab", VersionRulesTabPrev, Some("VersionRules")),
        KeyBinding::new("escape", DismissOverlay, Some("VersionRules")),
        KeyBinding::new("tab", UpdateTab, Some("PapkaUpdate")),
        KeyBinding::new("shift-tab", UpdateTabPrev, Some("PapkaUpdate")),
        KeyBinding::new("enter", UpdateAccept, Some("PapkaUpdate")),
        KeyBinding::new("space", UpdateAccept, Some("PapkaUpdate")),
        KeyBinding::new("escape", DismissOverlay, Some("PapkaUpdate")),
        KeyBinding::new("tab", ConflictTab, Some("PapkaConflict")),
        KeyBinding::new("shift-tab", ConflictTabPrev, Some("PapkaConflict")),
        // Only an explicit click on the destructive action deletes a saved project.
        KeyBinding::new("escape", DismissOverlay, Some("PapkaDeleteProject")),
        KeyBinding::new("enter", DismissOverlay, Some("PapkaDeleteProject")),
        KeyBinding::new("down", SelectNext, Some(BROWSE)),
        KeyBinding::new("up", SelectPrev, Some(BROWSE)),
        KeyBinding::new("home", SelectFirst, Some(BROWSE)),
        KeyBinding::new("end", SelectLast, Some(BROWSE)),
        KeyBinding::new("pagedown", SelectPageDown, Some(BROWSE)),
        KeyBinding::new("pageup", SelectPageUp, Some(BROWSE)),
        KeyBinding::new("enter", OpenSelected, Some(BROWSE)),
        KeyBinding::new("left", ColumnLeft, Some(BROWSE)),
        KeyBinding::new("right", ColumnRight, Some(BROWSE)),
        KeyBinding::new("delete", RecycleSelected, Some(CONTEXT)),
        KeyBinding::new("ctrl-h", ToggleHidden, Some(CONTEXT)),
        KeyBinding::new("tab", SwitchPane, Some(CONTEXT)),
        KeyBinding::new("ctrl-b", ToggleSidebar, Some(CONTEXT)),
        KeyBinding::new("ctrl-i", ToggleInspector, Some(CONTEXT)),
        KeyBinding::new("ctrl-1", ViewList, Some(CONTEXT)),
        KeyBinding::new("ctrl-2", ViewColumns, Some(CONTEXT)),
        KeyBinding::new("ctrl-3", ViewThumbs, Some(CONTEXT)),
        KeyBinding::new("alt-1", LabelWork, Some(CONTEXT)),
        KeyBinding::new("alt-2", LabelReview, Some(CONTEXT)),
        KeyBinding::new("alt-3", LabelIssued, Some(CONTEXT)),
        KeyBinding::new("alt-4", LabelObsolete, Some(CONTEXT)),
        KeyBinding::new("alt-5", LabelImportant, Some(CONTEXT)),
        KeyBinding::new("alt-0", LabelClear, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-c", CopyPath, Some("Filemanager || PapkaPreview || PapkaMenu")),
        KeyBinding::new("ctrl-a", SelectAll, Some(BROWSE)),
        KeyBinding::new("shift-down", ExtendNext, Some(CONTEXT)),
        KeyBinding::new("shift-up", ExtendPrev, Some(CONTEXT)),
        KeyBinding::new("shift-left", ExtendLeft, Some(CONTEXT)),
        KeyBinding::new("shift-right", ExtendRight, Some(CONTEXT)),
        KeyBinding::new("shift-home", ExtendFirst, Some(CONTEXT)),
        KeyBinding::new("shift-end", ExtendLast, Some(CONTEXT)),
        KeyBinding::new("shift-pageup", ExtendPageUp, Some(CONTEXT)),
        KeyBinding::new("shift-pagedown", ExtendPageDown, Some(CONTEXT)),
        KeyBinding::new("ctrl-c", ClipboardCopy, Some(BROWSE)),
        KeyBinding::new("ctrl-x", ClipboardCut, Some(CONTEXT)),
        KeyBinding::new("ctrl-v", ClipboardPaste, Some(CONTEXT)),
        KeyBinding::new("ctrl-z", UndoLast, Some(CONTEXT)),
    ]);
}

impl Explorer {
    pub(crate) fn active_side(&self) -> GroupId {
        self.browser.active
    }

    /// Whether a pane shows columns rather than a list.
    pub(crate) fn miller(&self, side: GroupId) -> bool {
        self.displayed_view(side) == filemanager_core::panes::ViewMode::Columns
    }

    pub(crate) fn pane_path(&self, side: GroupId) -> PathBuf {
        self.browser.group(side).map(|g|g.tabs[g.active_tab].pane.path.clone())
            .unwrap_or_else(||self.browser.active_pane().path.clone())
    }

    /// Visible entries of `folder` in display order. Sorting runs once per
    /// listing snapshot and sort change, never per frame.
    pub(crate) fn folder_view(&mut self, group: GroupId, folder: &Path) -> Option<(Arc<browser::Listing>, Arc<Vec<usize>>)> {
        let listing = Arc::clone(self.dirs.cache.get(folder)?);
        // The quick filter applies to the focused pane's folder only.
        let filter = if group == self.browser.active && folder == self.pane_path(group) { self.filter.clone() } else { String::new() };
        let spec = self.sort_for(group);
        let manual_revision = self.manual_orders.revision_for(folder);
        let manual = self.manual_orders.enabled(folder);
        let sizes = if spec.key == filemanager_core::sort::SortKey::Size { self.sizes.revision } else { 0 };
        let label_filter = self.label_filter(group);
        let labels_rev = if label_filter.is_some() { self.labels.revision } else { 0 };
        let kind_filter = self.kinds.get(group);
        if let Some(view) = self.folder_views.get(&(group,folder.to_path_buf())) {
            if Arc::ptr_eq(&view.listing, &listing)
                && view.spec == spec
                && view.manual_revision == manual_revision
                && view.sizes == sizes
                && view.show_hidden == self.show_hidden
                && view.filter == filter
                && view.stacks_rev == self.stacks_rev
                && view.label_filter == label_filter
                && view.labels_rev == labels_rev
                && view.kind_filter == kind_filter
            {
                return Some((listing, Arc::clone(&view.indices)));
            }
        }
        let known = &self.sizes.known;
        let size = |entry: &browser::Entry| if entry.is_directory {
            known.get(&entry.path).copied().flatten().map(|s| s.bytes)
        } else { Some(entry.size) };
        let previous = self.folder_views.get(&(group, folder.to_owned()))
            .filter(|v| Arc::ptr_eq(&v.listing,&listing) && v.spec == spec && v.sizes == sizes);
        let base_order = previous.map(|v| Arc::clone(&v.base_order))
            .unwrap_or_else(|| Arc::new(filemanager_core::sort::sorted_indices_with(&listing.entries,spec,&size)));
        let narrower = previous.filter(|v| v.show_hidden == self.show_hidden
                && filter.to_lowercase().starts_with(&v.filter.to_lowercase()))
            .and_then(|v| v.name_matches.as_deref());
        let order = narrower.unwrap_or(&base_order);
        let mut indices = if let Some((_, index)) = self.filter_index.as_ref()
            .filter(|(id, _)| !filter.is_empty() && id.ptr_eq(&Arc::downgrade(&listing))) {
            index.filter(&listing.entries, order, self.show_hidden, &filter)
        } else {
            filemanager_core::selection::filter_order(&listing.entries, order, self.show_hidden, &filter)
        };
        let name_matches = (!filter.is_empty()).then(|| Arc::new(indices.clone()));
        if let Some(label) = label_filter {
            // Folders stay, so the way to labelled files stays open.
            indices.retain(|&row| listing.entries[row].is_directory || self.label_of(&listing.entries[row].path) == Some(label));
        }
        if let Some(kind) = kind_filter {
            indices.retain(|&row| listing.entries[row].is_directory || self.kinds.matches(kind, &listing.entries[row].path));
        }
        if manual { self.manual_orders.apply(folder, &listing.entries, &mut indices); }
        // Versions of one document fold into its newest file unless manual order is enabled.
        let (indices, stacks) = if self.stack_versions && !manual {
            let name_of = |row: usize| { let entry = &listing.entries[row]; (!entry.is_directory).then(|| entry.name.clone()) };
            let open = |key: &str| self.open_stacks.contains(&(folder.to_path_buf(), key.to_owned()));
            // A filter clearing or a new revision arriving is not an explicit
            // fold. Keep the user's exact targets visible, not the new heads.
            let active = group == self.active_side() && folder == self.pane_path(group)
                && (self.selected.is_some() || !self.marked.is_empty());
            let mut revealed = Vec::new();
            let (order, roles) = filemanager_core::versions::stack_preserving(&indices, &name_of, &open, |key,row| {
                if !active { return false; }
                let path = &listing.entries[row].path;
                if self.selected.as_ref() != Some(path) && !self.marked.contains(path) { return false; }
                revealed.push((folder.to_owned(), key.to_owned()));
                true
            });
            if !revealed.is_empty() {
                self.open_stacks.extend(revealed);
                self.stacks_rev += 1;
            }
            let roles = roles.into_iter().map(|(row, role)| (listing.entries[row].path.clone(), role)).collect();
            (order, roles)
        } else {
            (indices, std::collections::HashMap::new())
        };
        let indices = Arc::new(indices);
        let motion_key=(group,folder.to_path_buf());
        let before=self.folder_views.get(&motion_key).filter(|v|Arc::ptr_eq(&v.listing,&listing) && v.stacks_rev==self.stacks_rev
            && (v.spec!=spec || v.show_hidden!=self.show_hidden || v.filter!=filter || v.label_filter!=label_filter || v.labels_rev!=labels_rev || v.kind_filter!=kind_filter))
            .map(|v|v.indices.clone());
        if let Some(before)=before {
            self.motion.rows.remove(&motion_key);
            let old=self.motion.lists.remove(&motion_key);
            self.motion.lists.retain(|(id,_),_|*id!=group);
            if crate::theme::animations() && !self.miller(group) && !self.thumbs_view(group) && self.renaming.is_none() && !self.file_drag && self.marquee.is_none() {
                if let Some(motion)=crate::list_motion::ListMotion::new(listing.clone(),&before,&indices,old.as_ref(),std::time::Instant::now()) {
                    self.motion.lists.insert(motion_key,motion);
                }
            }
        }
        if group != self.active_side() && !listing.truncated && !self.dirs.is_loading(folder)
            && !self.network.deferred_refresh.contains(folder)
            && let Some(other) = self.browser.group_mut(group)
        {
            let pane = &mut other.tabs[other.active_tab].pane;
            if pane.path == folder { pane.reconcile_saved_selection(&listing, &indices); }
        }
        self.folder_views.insert((group,folder.to_path_buf()), FolderView {
            listing: Arc::clone(&listing),
            spec,
            manual_revision,
            sizes,
            show_hidden: self.show_hidden,
            filter,
            stacks_rev: self.stacks_rev,
            label_filter,
            labels_rev,
            kind_filter,
            base_order,
            name_matches,
            indices: Arc::clone(&indices),
            stacks: Arc::new(stacks),
        });
        Some((listing, indices))
    }

    /// The stack role of a row in `folder` as shown in `group`.
    pub(crate) fn stack_role(&self, group: GroupId, folder: &Path, path: &Path) -> Option<filemanager_core::versions::Stacked> {
        self.folder_views.get(&(group, folder.to_path_buf()))?.stacks.get(path).cloned()
    }

    /// Opens or closes the stack of versions `key` in `folder`.
    pub(crate) fn toggle_stack(&mut self, folder: &Path, key: &str, cx: &mut Context<Self>) {
        // Stacking is shared by folder, but the visible head depends on each
        // pane's filters. Capture all modes, not just the lists that animate.
        let active = self.active_side();
        let sides: Vec<_> = self.browser.leaves().into_iter()
            .filter(|&side| self.pane_path(side) == folder).collect();
        let before=sides.into_iter().filter_map(|side| {
            let (listing,order)=self.folder_view(side,folder)?;
            let roles=self.folder_views.get(&(side,folder.to_path_buf()))?.stacks.clone();
            Some((side,listing,order,roles))
        }).collect::<Vec<_>>();
        let id = (folder.to_path_buf(), key.to_owned());
        let closing=self.open_stacks.remove(&id);
        if !closing { self.open_stacks.insert(id); }
        self.stacks_rev += 1;
        if closing && let Some((_,_,_,roles)) = before.iter().find(|(side,..)| *side == active) {
            use filemanager_core::versions::Stacked;
            let head = roles.iter().find_map(|(path,role)|
                matches!(role, Stacked::Head { key: family, .. } if family == key).then_some(path));
            if let Some(head) = head {
                let hidden: std::collections::HashSet<_> = roles.iter().filter_map(|(path,role)| {
                    let targeted = self.selected.as_ref() == Some(path) || self.anchor.as_ref() == Some(path)
                        || self.marked.contains(path);
                    (targeted && matches!(role, Stacked::Member { key: family, .. } if family == key)).then(|| path.clone())
                }).collect();
                if !hidden.is_empty() {
                    self.marked.collapse_to_head(&mut self.selected,&mut self.anchor,&hidden,head);
                    self.reconcile_filter_selection();
                }
            }
        }
        let now=std::time::Instant::now();
        for(side,listing,order,roles)in before {
            let Some((_,after))=self.folder_view(side,folder)else{continue};
            if self.miller(side) || self.thumbs_view(side) { continue; }
            let id=(side,folder.to_path_buf());self.motion.lists.remove(&id);let old=self.motion.rows.remove(&id);
            let mut roles=(*roles).clone();
            if let Some(view)=self.folder_views.get(&(side,folder.to_path_buf())) {roles.extend(view.stacks.iter().map(|(p,r)|(p.clone(),r.clone())));}
            let roles=Arc::new(roles);
            if !crate::theme::animations() || self.renaming.is_some() || self.marquee.is_some() || self.dragging_files(cx) {continue;}
            let motion=if let Some(mut old)=old.filter(|old|Arc::ptr_eq(&old.listing,&listing)) {
                let merged=Arc::make_mut(&mut old.roles);merged.extend(roles.iter().map(|(p,r)|(p.clone(),r.clone())));
                old.retarget(&after,now);Some(old)
            }else{crate::row_motion::RowMotion::new(listing,roles,&order,&after,now)};
            if let Some(motion)=motion{self.motion.rows.insert(id,motion);}
        }
        cx.notify();
    }

    pub(crate) fn set_favorite_stars(&mut self, enabled: bool) {
        if self.favorite_stars == enabled { return; }
        self.favorite_stars = enabled;
    }

    pub(crate) fn set_stack_versions(&mut self, enabled: bool) {
        if self.stack_versions == enabled { return; }
        self.stack_versions = enabled;
        self.stacks_rev += 1;
    }

    pub(crate) fn column_width_for(&self, group: GroupId, folder: &Path) -> f32 {
        let Some(g) = self.browser.group(group) else { return self.column_width; };
        let tab = &g.tabs[g.active_tab];
        self.column_resize.as_ref().filter(|r| r.group == group && r.tab == tab.id() && r.folder == folder)
            .map(|r| r.width).or_else(|| tab.column_width(folder)).unwrap_or(self.column_width)
    }
    pub(crate) fn column_widths_for(&self, group: GroupId, folders: &[PathBuf]) -> Vec<f32> {
        crate::layout::column_width_plan(self.column_width, folders.iter().map(|folder| Some(self.column_width_for(group, folder))))
    }

    /// Windows keeps counting quick clicks in one spot: 3, 4, … After a
    /// double click opens a folder, the next quick click on the new list
    /// would count as a "triple" one. A double click is the second of a
    /// pair (an even count) on the item the first click of the pair hit.
    pub(crate) fn is_double_click(&mut self, event: &gpui::ClickEvent, path: &Path) -> bool {
        let modifiers = event.modifiers();
        if modifiers.control || modifiers.platform || modifiers.shift {
            self.last_click = None;
            return false;
        }
        let count = event.click_count();
        let double = count >= 2 && count % 2 == 0 && self.last_click.as_deref() == Some(path);
        self.last_click = if double { None } else { Some(path.to_path_buf()) };
        double
    }

    pub(crate) fn list_widths_for(&self, group: GroupId) -> [f32; 4] {
        self.pane_list_widths.get(&group).copied().unwrap_or(self.list_widths)
    }

    pub(crate) fn sort_for(&self, group: GroupId) -> filemanager_core::sort::SortSpec {
        self.sorts.get(&group).copied().unwrap_or_default()
    }

    pub(crate) fn scroll_handle(&mut self, side: GroupId, folder: &Path) -> gpui::UniformListScrollHandle {
        self.scroll_handles.entry((side,folder.to_path_buf())).or_default().clone()
    }

    fn navigation_mode(&self, side: GroupId) -> u8 {
        if self.miller(side) { 1 } else if self.thumbs_view(side) { 2 } else { 0 }
    }

    /// Capture only the active visit, never selection belonging to another
    /// panel or to the recursive search. Share the ordered group at any size.
    pub(crate) fn remember_navigation_view(&mut self) {
        let side = self.active_side();
        let folder = self.pane_path(side);
        if self.browser.active_pane().pending_view().is_some() { return; }
        let scroll = self.pane_columns(side).into_iter().take(32).filter_map(|path| {
            let handle = self.scroll_handles.get(&(side, path.clone()))?;
            let y = f32::from(handle.0.borrow().base_handle.offset().y);
            y.is_finite().then_some((path, y))
        }).collect();
        let column_offset = self.column_scroll_handles.get(&side).map(|h| f32::from(h.offset().x));
        let mode = self.navigation_mode(side);
        let mut view = browser::NavigationView { scroll, column_offset, mode, ..Default::default() };
        view.capture_selection(&folder, self.search.active, self.selected.as_deref(), &self.marked, self.anchor.as_deref());
        self.browser.active_pane_mut().remember_view(view);
    }

    /// New tabs must not inherit an old tab's shared scroll handles.
    pub(crate) fn initialize_new_tab_view(&mut self) {
        let side = self.active_side();
        let mode = self.navigation_mode(side);
        let scroll = self.pane_columns(side).into_iter().map(|path| (path, 0.)).collect();
        self.browser.active_pane_mut().remember_view(browser::NavigationView {
            selected: None, marked: Default::default(), anchor: None, scroll,
            column_offset: None, mode,
        });
        self.request_navigation_restore();
    }

    /// Ctrl+F can own the keyboard even with an empty quick filter.
    pub(crate) fn reset_navigation_input(&mut self) {
        self.clear_filter |= self.filter_open || self.search_mode || !self.filter.is_empty() || !self.search.query.is_empty();
        self.filter_open = false;
        self.search_mode = false;
    }

    /// Use after structural changes that can activate a different tab.
    pub(crate) fn request_navigation_restore(&mut self) {
        self.name_tips.clear();
        self.network.invalidate_open();
        self.history_column_offset.clear();
        self.browser.active_pane_mut().request_saved_view();
        self.selected = None;
        self.marked.clear();
        self.anchor = None;
        self.select_first_when_loaded = false;
        self.marquee = None;
        self.address_editing = None;
        self.selected_history_event = None;
        self.confirm_recycle = None;
        self.context_menu = None;
        self.reset_navigation_input();
        self.close_search();
    }

    /// Apply a history/tab snapshot once its current listing is available.
    /// Restore by path rather than old row index; filters and deletion win.
    pub(crate) fn restore_navigation_view(&mut self) {
        if self.search.active || (self.clear_filter && !self.filter.is_empty()) { return; }
        if self.browser.active_pane().pending_view().is_none() { return; }
        let side = self.active_side();
        let folder = self.pane_path(side);
        // A cached listing can predate changes while the folder was hidden.
        // Do not restore an actionable selection before the refresh returns.
        if self.dirs.is_loading(&folder) || self.network.deferred_refresh.contains(&folder) { return; }
        let Some((listing, order)) = self.folder_view(side, &folder) else {
            if self.dirs.errors.contains_key(&folder) { self.browser.active_pane_mut().discard_pending_view(); }
            return;
        };
        let Some(mut view) = self.browser.active_pane_mut().take_pending_view() else { return };
        view.reconcile_selection(&listing, &order);
        self.marked = view.marked;
        self.selected = view.selected;
        self.anchor = view.anchor;
        self.select_first_when_loaded = false;
        if view.mode == self.navigation_mode(side) {
            for (path, y) in view.scroll {
                if !y.is_finite() { continue; }
                let handle = self.scroll_handle(side, &path);
                let mut state = handle.0.borrow_mut();
                state.deferred_scroll_to_item = None;
                let base = state.base_handle.clone();
                drop(state);
                let offset = base.offset();
                self.smooth.cancel(&format!("list-{}-{}", side.0, path.display()).into());
                base.set_offset(gpui::point(offset.x, px(y.min(0.))));
            }
            if self.miller(side) {
                if let Some(x) = view.column_offset.filter(|x| x.is_finite()) {
                    self.history_column_offset.insert(side, (folder.clone(), x.min(0.)));
                    self.motion.column_reveals.remove(&side);
                }
            }
        } else {
            self.reveal_selected();
        }
    }

    /// Makes `side` the focused pane and points it at `folder`, keeping the
    /// selection on `select` (or clearing it).
    pub(crate) fn navigate_side(
        &mut self,
        side: GroupId,
        folder: &Path,
        select: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.name_tips.clear();
        self.network.invalidate_open();
        self.leave_project_card(side, cx);
        self.search.reveal_on_load = None;
        self.marquee=None;
        self.focus_group(side,cx);
        if self.pane_path(side) != folder { self.remember_navigation_view(); }
        self.history_column_offset.remove(&side);
        let tab = self.browser.active_mut();
        let changed = tab.active().path != folder;
        if changed {
            if let Err(error) = tab.navigate_location(folder) {
                self.status = format!("Не удалось открыть папку: {error}");
                cx.notify();
                return;
            }
            self.close_search();
            self.reset_navigation_input();
        }
        self.browser.active_pane_mut().discard_pending_view();
        self.anchor = select.clone();
        self.selected = select;
        self.marked.clear();
        self.selected_history_event = None;
        self.confirm_recycle = None;
        self.context_menu = None;
        self.reveal_selected();
        let current = self.pane_path(side);
        if changed && filemanager_core::path_utils::is_network_path(&current) {
            // Retry a previously offline destination on explicit entry.
            self.load_directory(current, true, cx);
        }
        cx.notify();
    }

    /// Everything selected, in display order.
    pub(crate) fn selection(&self) -> Vec<PathBuf> {
        if self.marked.is_empty() {
            self.selected.iter().cloned().collect()
        } else {
            self.marked.to_vec()
        }
    }

    pub(crate) fn is_selected(&self, path: &Path) -> bool {
        // Asked per visible row only: a full path comparison is cheap here and
        // treats `C:/a` and `C:\\a` alike (a path typed in the address bar).
        self.selected.as_deref() == Some(path) || self.marked.contains(path)
    }

    pub(crate) fn pane_cursor(&self, side: GroupId, path: &Path) -> bool {
        if side == self.active_side() { return self.selected.as_deref() == Some(path); }
        self.browser.group(side).is_some_and(|g| g.tabs[g.active_tab].pane.saved_cursor() == Some(path))
    }

    pub(crate) fn pane_highlights(&self, side: GroupId, path: &Path) -> bool {
        if side == self.active_side() { return self.is_selected(path); }
        self.browser.group(side).is_some_and(|group| {
            group.tabs[group.active_tab].pane.saved_selection_contains(path)
        })
    }

    /// Do not navigate on button-down. An off-group drag owns just the
    /// pressed row, but cancelling it must not modify either pane's marks.
    pub(crate) fn begin_right_press(&mut self, side: GroupId, folder: &Path, path: &Path, position: gpui::Point<gpui::Pixels>) {
        let Some(group) = self.browser.group(side) else { return };
        self.context_menu = None;
        self.right_drag = Some(crate::RightDrag {
            paths: self.browser.entry_paths(side, path, &self.marked),
            side, tab: group.tabs[group.active_tab].id(),
            folder: folder.to_owned(), clicked: path.to_owned(),
            start: position, feedback: None, active: false, target: None, claimed: false,
        });
    }

    /// Only a click (not a drop or Esc) retargets the keyboard and context
    /// commands. Never open an actionable menu on a different or stale batch.
    pub(crate) fn focus_entry_menu(&mut self, press: &crate::RightDrag, cx: &mut Context<Self>) -> bool {
        let Some(group) = self.browser.group(press.side) else { return false };
        if group.tabs[group.active_tab].id() != press.tab || self.interface_modal() || self.search.active
            || self.cards.shown_in(press.side) || !self.pane_columns(press.side).contains(&press.folder) {
            return false;
        }
        // Mouse-up may follow a refresh, a lost listing or a filter change.
        // Check the full displayed order before selecting anything: a plain
        // click otherwise reinstates the stale path and passes its own check.
        if !self.folder_view(press.side, &press.folder).is_some_and(|(listing, order)|
            position_of(&listing, &order, &press.clicked).is_some()) {
            self.status = "Список изменился. Повторите щелчок".into();
            cx.notify();
            return false;
        }
        // A keyboard cursor can be highlighted outside the marked set.
        // In that case the command must target exactly the clicked entry.
        if self.browser.entry_batch(press.side, &press.clicked, &self.marked).is_some() {
            self.focus_group(press.side, cx);
            // The outgoing quick filter cannot affect this pane. The input
            // control itself is cleared on the next render as usual.
            if self.clear_filter { self.filter.clear(); }
            self.restore_navigation_view();
        } else if press.paths.as_slice() == std::slice::from_ref(&press.clicked) {
            self.navigate_side(press.side, &press.folder, Some(press.clicked.clone()), cx);
        }
        let current = if self.marked.is_empty() { self.selected.as_slice() } else { &*self.marked };
        if self.active_side() != press.side || current != press.paths.as_slice() {
            self.status = "Список обновляется или выделение изменилось. Повторите щелчок".into();
            cx.notify();
            return false;
        }
        true
    }

    /// Paths of `folder` in display order.
    fn ordered_paths(&mut self, folder: &Path) -> Vec<PathBuf> {
        self.folder_view(self.browser.active, folder)
            .map(|(listing, indices)| indices.iter().map(|&i| listing.entries[i].path.clone()).collect())
            .unwrap_or_default()
    }

    /// Mouse selection: plain click selects one item, Ctrl toggles, Shift
    /// selects the range from the anchor.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn click_entry(
        &mut self,
        side: GroupId,
        folder: &Path,
        path: PathBuf,
        modifiers: gpui::Modifiers,
        cx: &mut Context<Self>,
    ) {
        self.click_entry_at(side,folder,path,None,modifiers,cx);
    }

    pub(crate) fn click_entry_at(&mut self, side: GroupId, folder: &Path, path: PathBuf,
        row: Option<usize>, modifiers: gpui::Modifiers, cx: &mut Context<Self>) {
        if side == self.active_side() { self.browser.active_pane_mut().discard_pending_view(); }
        // Only inspect the neighbours of the rendered row. Never scan the whole
        // folder for a click or trust a row number after the list has changed.
        let grid = self.thumbs_view(side).then(||crate::thumbs::columns(self.pane_width_for(side)));
        let glide = row.filter(|_| side == self.active_side() && self.pane_path(side) == folder
            && !modifiers.shift && !modifiers.control && !modifiers.platform
            && self.marked.len() <= 1 && self.renaming.is_none() && !self.file_drag
            && self.marquee.is_none() && crate::theme::animations()
            && !self.motion.rows.contains_key(&(side,folder.to_owned()))
            && !self.motion.lists.contains_key(&(side,folder.to_owned())))
            .and_then(|to| {
                let (listing, order) = self.folder_view(side,folder)?;
                let previous = self.selected.as_ref()?;
                if listing.entries[*order.get(to)?].path != path {return None;}
                let from = if let Some(stride) = grid {
                    [to.checked_sub(1), to.checked_add(1), to.checked_sub(stride), to.checked_add(stride)]
                        .into_iter().flatten().find(|&i| order.get(i).is_some_and(|&j| &listing.entries[j].path == previous))?
                } else {
                    (to.saturating_sub(3)..(to+4).min(order.len()))
                        .find(|&i| &listing.entries[order[i]].path == previous)?
                };
                Some((from,to))
            });
        if let Some((from,to)) = glide {
            if let Some(columns)=grid {
                self.motion.tile_plate.begin(side.0,folder,columns,from,to,std::time::Instant::now(),true);
            } else {
                self.motion.tile_plate.cancel();
                self.motion.plate_moved(side,folder,from,to);
            }
        } else {
            self.motion.cancel_plate();
        }
        let same_folder = self.anchor.as_deref().and_then(Path::parent) == Some(folder)
            && side == self.active_side();
        if same_folder && (modifiers.shift || modifiers.control || modifiers.platform) {
            let Some((listing, indices)) = self.folder_view(side, folder) else { return };
            if modifiers.shift {
                let Some(to) = position_of(&listing, &indices, &path) else { return };
                let from = self.anchor.as_deref().and_then(|a| position_of(&listing, &indices, a));
                if from.is_none() { self.anchor = Some(path.clone()); }
                self.marked = marked_range(&listing, &indices, from.unwrap_or(to), to).into();
                self.selected = Some(path);
            } else {
                let order = indices.iter().map(|&i| &listing.entries[i].path);
                self.marked.toggle_selection(&mut self.selected, &path, order);
                self.anchor = Some(path);
            }
        } else {
            self.navigate_side(side, folder, Some(path), cx);
            return;
        }
        self.selected_history_event = None;
        self.confirm_recycle = None;
        self.context_menu = None;
        cx.notify();
    }

    /// A letter typed in the file list opens the name filter with it, as
    /// in OneCommander: the folder narrows down as you type.
    pub(crate) fn type_to_filter(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        // Over the quick look or the search results letters do nothing.
        if self.quick_look.is_some() || self.search.active { return; }
        // A filter already open grows: a click into the list in between
        // must not throw away what was typed.
        let query = if (self.filter_open || !self.filter.is_empty()) && !self.search_mode { format!("{}{text}", self.search.query) } else { text.to_owned() };
        self.search_mode = false;
        if !self.filter_open { self.filter_open_serial = self.filter_open_serial.wrapping_add(1); }
        self.filter_open = true;
        self.search_input.update(cx, |input, cx| {
            input.set_placeholder("Фильтр · Shift+Enter — во вложенных", window, cx);
            input.set_value(query.clone(), window, cx);
        });
        self.filter = query.trim().to_lowercase();
        self.search.query = query;
        self.select_first_match(cx);
        let focus = self.search_input.focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Keep visible rows stationary. A keyboard command supersedes a wheel
    /// or page glide even when its destination is already on screen.
    fn glide_to_row(&mut self, side: GroupId, folder: &Path, handle: &gpui::UniformListScrollHandle, item: usize) -> bool {
        let key = format!("list-{}-{}", side.0, folder.display()).into();
        self.smooth.cancel(&key);
        if self.motion.rows.contains_key(&(side,folder.to_path_buf())) || self.motion.lists.contains_key(&(side,folder.to_path_buf())) { return false; }
        let base = handle.0.borrow().base_handle.clone();
        let view = f32::from(base.bounds().size.height);
        let row = crate::layout::row_height();
        if row <= 0. || view <= 0. { return false; }
        let offset = f32::from(base.offset().y);
        let (top, bottom) = (item as f32 * row, item as f32 * row + row);
        let target = if top < -offset { -top } else if bottom > -offset + view { -(bottom - view) } else { return true };
        // GPUI will move the rows to reveal the new cursor. Moving the rail
        // from the old row as well would make it jump backwards at the edge.
        self.motion.cancel_plate();
        // Avoid traversing thousands of virtual rows on Home/End. GPUI
        // places the destination directly on the next layout pass.
        let distance = (target - offset).abs();
        if !crate::theme::animations() || distance <= 3. * row || distance > 2. * view { return false; }
        self.smooth.glide_to(key, &base, target);
        true
    }

    /// Reconcile the active visit only. A late answer for a different
    /// directory must not select, clear or scroll anything.
    pub(crate) fn listing_replaced(&mut self, folder: &Path) {
        // A sorted view pins its listing, indices and stack metadata. Release
        // evicted folders in every pane, keeping the replaced folder's old
        // view for selection reconciliation as long as it still has rows.
        self.folder_views.retain(|(_, path), _| self.dirs.cache.contains_key(path));
        self.scroll_handles.retain(|(group, path), _| {
            self.dirs.cache.contains_key(path)
                || self.browser.group(*group).is_some_and(|g| g.tabs.iter().any(|t| t.pane.path == *path))
        });
        self.open_stacks.retain(|(path, _)| {
            self.dirs.cache.contains_key(path)
                || self.browser.groups.iter().any(|g| g.tabs.iter().any(|t| t.pane.path == *path))
        });
        let rename = if self.motion.renamed.as_ref().is_some_and(|(from,_)| from.parent() == Some(folder)) {
            self.motion.renamed.take()
        } else { None };
        let side = self.active_side();
        if self.search.active || folder != self.pane_path(side) || self.browser.active_pane().pending_view().is_some() { return; }
        if self.dirs.errors.contains_key(folder) {
            // A failed scan has already removed the rows, even if individual
            // paths remain accessible. No invisible command or prior approval
            // may survive on the error surface or come back on a retry.
            self.selected = None;
            self.marked.clear();
            self.anchor = None;
            self.marquee = None;
            self.selected_history_event = None;
            if self.confirm_recycle.take().is_some() {
                self.status = "Не удалось прочитать папку. Удаление отменено.".into();
            }
            if matches!(self.context_menu.as_ref().map(|menu| &menu.target),
                Some(crate::MenuTarget::Entry(path)) if path.parent() == Some(folder)) {
                self.context_menu = None;
            }
            return;
        }
        if let Some(edit) = &self.renaming {
            // An inline F2 field has no host once its row disappears. Drop
            // the target before a queued Enter, but leave a submitted rename
            // to its worker; its own successful move also removes the source.
            if !edit.submitted && self.selected.as_ref() == Some(&edit.source.path)
                && edit.source.path.parent() == Some(folder)
                && let Some(listing) = self.dirs.cache.get(folder)
                && entry_at(listing, &edit.source.path).is_none() {
                self.selected = None;
                self.marked.clear();
                self.anchor = None;
                self.status = if listing.truncated {
                    "Папка прочитана не полностью. Переименование отменено."
                } else {
                    "Переименование отменено: элемента больше нет в папке."
                }.into();
                // dismiss_stale_rename restores focus on the next render.
            }
            return;
        }
        if self.marquee.is_some() || self.file_drag { return; }
        let key = (side, folder.to_path_buf());
        let Some(previous) = self.folder_views.get(&key) else { return };
        let (old, before) = (previous.listing.clone(), previous.indices.clone());
        let Some((listing, order)) = self.folder_view(side, folder) else { return };
        if Arc::ptr_eq(&old, &listing) { return; }
        // Only the animation needs complete snapshots. Commands must still
        // lose targets that are outside a bounded or partially read listing.
        if !old.truncated && !listing.truncated && crate::theme::animations() && !self.miller(side) && !self.thumbs_view(side)
            && !self.motion.spatial.get(&side).is_some_and(|m| m.active()) {
            let moving = self.motion.lists.remove(&key);
            if let Some(motion) = crate::list_motion::ListMotion::refresh(&old, &before, listing.clone(),
                &order, rename.as_ref(), moving.as_ref(), std::time::Instant::now()) {
                self.motion.lists.insert(key, motion);
            }
        }
        let Some(cursor) = self.selected.as_ref().filter(|p| p.parent() == Some(folder)) else { return };
        let was = position_of(&old, &before, cursor);
        let now = position_of(&listing, &order, cursor);
        let original_marks = self.marked.len();
        if !self.marked.is_empty() {
            let visible: std::collections::HashSet<_> = order.iter().map(|&i| listing.entries[i].path.as_path()).collect();
            self.marked.retain(|path| visible.contains(path));
        }
        // Menu actions such as Copy read the live selection on dispatch.
        // A disappearing row must not rebind them to the next file or a
        // reduced batch. Preserve the menu across an unrelated refresh.
        let retargeted = original_marks != self.marked.len() || (original_marks == 0 && now.is_none());
        if retargeted && self.confirm_recycle.take().is_some() {
            self.status = "Выделение изменилось. Удаление отменено.".into();
        }
        if retargeted && matches!(self.context_menu.as_ref().map(|menu| &menu.target),
            Some(crate::MenuTarget::Entry(path)) if path.parent() == Some(folder)) {
            self.context_menu = None;
        }
        if now.is_none() {
            // Keep a surviving mark, then the next row, or the last one if
            // the removed entry ended the list. Never retain an absent path.
            self.selected = self.marked.last().cloned().or_else(|| {
                // A partial read does not establish deletion. Never promote
                // an unrelated neighbour to a new command target in its place.
                if listing.truncated { return None; }
                let i = neighbour(was?, &order)?;
                Some(listing.entries[i].path.clone())
            });
            self.selected_history_event = None;
        }
        if self.anchor.as_ref().is_none_or(|p| position_of(&listing, &order, p).is_none()) {
            self.anchor = self.selected.clone();
        }
        // Do not pull an independently scrolled list back on every F5.
        if was != now {
            if let Some(index) = was && !self.thumbs_view(side) {
                let handle = self.scroll_handle(side, folder);
                let base = handle.0.borrow().base_handle.clone();
                let height = f32::from(base.bounds().size.height);
                let row = crate::layout::row_height();
                let top = index as f32 * row + f32::from(base.offset().y);
                if height > 0. && (top + row <= 0. || top >= height) { return; }
            }
            self.reveal_selected();
        }
    }

    /// Scrolls the list holding the selection so it is visible.
    pub(crate) fn reveal_selected(&mut self) {
        let Some(selected) = self.selected.clone() else { return };
        let Some(folder) = selected.parent().map(Path::to_path_buf) else { return };
        let Some((listing, indices)) = self.folder_view(self.browser.active, &folder) else { return };
        if let Some(position) = position_of_hint(&listing, &indices, &selected, self.keyboard_row_hint) {
            // In tiles the list's items are rows of them.
            let side = self.browser.active;
            let item = if self.thumbs_view(side) { position / self.thumb_columns.get(&side).copied().unwrap_or(1).max(1) } else { position };
            let handle = self.scroll_handle(side, &folder);
            if self.thumbs_view(side) {
                self.smooth.cancel(&format!("list-{}-{}", side.0, folder.display()).into());
            } else if self.glide_to_row(side, &folder, &handle, item) { return; }
            handle.scroll_to_item(item, ScrollStrategy::Nearest);
        }
    }

    /// Entry under the selection in the focused pane's folder.
    fn selected_entry(&mut self) -> Option<browser::Entry> {
        let selected = self.selected.clone()?;
        let folder = selected.parent()?.to_path_buf();
        let (listing, _) = self.folder_view(self.browser.active, &folder)?;
        entry_at(&listing, &selected).cloned()
    }

    fn extend_selection(&mut self, delta: isize, edge: Option<bool>, cx: &mut Context<Self>) {
        if self.search.active { return; } // Search has its own single cursor.
        self.browser.active_pane_mut().discard_pending_view();
        let side = self.active_side();
        let folder = self.pane_path(side);
        let Some((listing, indices)) = self.folder_view(side, &folder) else { return };
        let position = |path: &Path| position_of(&listing, &indices, path);
        let Some(current) = self.selected.as_deref().and_then(position) else {
            self.move_selection(delta, edge, cx);
            return;
        };
        let next = row_target(Some(current), indices.len() - 1, delta, edge);
        // A filter or watcher can remove the old anchor between keystrokes.
        let anchor = self.anchor.as_deref().filter(|a| a.parent() == Some(folder.as_path()))
            .and_then(position).unwrap_or(current);
        self.marked = marked_range(&listing, &indices, anchor, next).into();
        self.anchor = Some(listing.entries[indices[anchor]].path.clone());
        self.selected = Some(listing.entries[indices[next]].path.clone());
        self.reveal_selected();
        cx.notify();
    }

    /// Shift changes which items are marked, not where an arrow lands.
    fn row_stride(&self) -> isize {
        let side = self.active_side();
        if !self.thumbs_view(side) { return 1; }
        self.thumb_columns.get(&side).copied()
            .unwrap_or_else(|| crate::thumbs::columns(self.pane_width_for(side))).max(1) as isize
    }

    fn move_rows(&mut self, rows: isize, cx: &mut Context<Self>) {
        self.move_selection(rows * self.row_stride(), None, cx);
    }

    fn move_selection(&mut self, delta: isize, edge: Option<bool>, cx: &mut Context<Self>) {
        if self.search.active { self.move_search_selection(delta, edge, cx); return; }
        self.browser.active_pane_mut().discard_pending_view();
        let side = self.active_side();
        let folder = self.pane_path(side);
        let Some((listing, indices)) = self.folder_view(self.browser.active, &folder) else { return };
        if indices.is_empty() {
            return;
        }
        // Keep this hint independent of animation clocks and view mode.
        let hint = self.keyboard_row_hint;
        let current = self.selected.as_ref()
            .and_then(|selected| position_of_hint(&listing, &indices, selected, hint));
        let position = row_target(current, indices.len() - 1, delta, edge);
        self.keyboard_row_hint = Some(position);
        let path = listing.entries[indices[position]].path.clone();
        // Keyboard steps use the same selection glide in rows and tiles.
        let animate=self.marked.len()<=1 && self.renaming.is_none() && !self.file_drag && self.marquee.is_none();
        if self.thumbs_view(side) {
            if let Some(from)=current.filter(|_|animate && edge.is_none()) {
                self.motion.tile_plate.begin(side.0,&folder,crate::thumbs::columns(self.pane_width_for(side)),
                    from,position,std::time::Instant::now(),crate::theme::animations());
            }else{self.motion.tile_plate.cancel();}
        }else{
            self.motion.tile_plate.cancel();
            match current.filter(|_| animate && !self.motion.rows.contains_key(&(side,folder.clone())) && !self.motion.lists.contains_key(&(side,folder.clone()))) {
                Some(from) => self.motion.plate_moved(side, &folder, from, position),
                None => self.motion.cancel_plate(),
            }
        }
        self.navigate_side(side, &folder, Some(path.clone()), cx);
        if self.miller(side) && self.selected.as_ref() == Some(&path) {
            self.name_tips.keyboard(side, self.browser.active_tab().id(), path);
        }
    }

    /// Enter / double-click: folders open in place, files in their
    /// associated Windows application.
    pub(crate) fn open_entry(&mut self, path: PathBuf, is_dir: bool, side: GroupId, cx: &mut Context<Self>) {
        if !is_dir && filemanager_core::archive::is_inside(&path) {
            self.open_from_archive(path, cx);
            return;
        }
        // A zip or 7z opens as a folder (nested archives open from a copy).
        let is_dir = is_dir || filemanager_core::archive::is_archive_name(&path);
        if is_dir {
            self.navigate_side(side, &path, None, cx);
            self.select_first_when_loaded = self.pane_path(side) == path;
        } else {
            if let Err(error) = open::that(&path) {
                self.status = format!("Не удалось открыть файл: {error}");
            }
            cx.notify();
        }
    }

    pub(crate) fn open_ancestor(&mut self, side: GroupId, folder: &Path, cx: &mut Context<Self>) {
        let current = self.pane_path(side);
        let child = current.strip_prefix(folder).ok()
            .and_then(|rest| rest.components().next()).map(|first| folder.join(first));
        if let Some(path) = &child { self.light_left_folder(side, path); }
        self.navigate_side(side, folder, child, cx);
    }

    pub(crate) fn go_up(&mut self, cx: &mut Context<Self>) {
        let side = self.active_side();
        let current = self.pane_path(side);
        if let Some(parent) = current.parent().map(Path::to_path_buf) {
            self.open_ancestor(side, &parent, cx);
        }
    }

    /// The folder just left lights up in its parent, so the eye finds the
    /// way back. Columns show the parent beside it already: no light there.
    fn light_left_folder(&self, side: GroupId, left: &Path) {
        if !self.miller(side) {
            self.motion.flash_as(crate::motion::Flash::Left, [left.to_path_buf()]);
        }
    }

    pub(crate) fn go_back(&mut self, forward: bool, cx: &mut Context<Self>) {
        let side = self.active_side();
        let before = self.pane_path(side);
        self.remember_navigation_view();
        let pane = self.browser.active_mut().active_mut();
        let moved = if forward { pane.forward() } else { pane.back() };
        if moved {
            // An empty history shortcut is not a new visit. Only an
            // actual transition supersedes a pending destination.
            self.network.invalidate_open();
            self.history_column_offset.remove(&side);
            self.selected = None; self.marked.clear(); self.anchor = None;
            self.marquee = None;
            self.select_first_when_loaded = false;
            self.selected_history_event = None;
            self.confirm_recycle = None;
            self.context_menu = None;
            self.reset_navigation_input();
            // Back out to a parent: the subfolder it came from is selected
            // and lit, as after «Наверх».
            let now = self.pane_path(side);
            let came_from = before.strip_prefix(&now).ok().filter(|_| before != now)
                .and_then(|rest| rest.components().next()).map(|first| now.join(first));
            if let Some(child) = came_from.filter(|_| self.browser.active_pane().pending_view().is_none()) {
                self.light_left_folder(side, &child);
                self.anchor = Some(child.clone());
                self.selected = Some(child);
                self.reveal_selected();
            }
            self.browser.active_mut().title = browser::display_name(&now);
            self.close_search();
            if self.browser.active_pane().pending_view().is_some() || filemanager_core::path_utils::is_network_path(&now) {
                self.load_directory(now, true, cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn switch_group_tab(&mut self, group: GroupId, index: usize, cx: &mut Context<Self>) {
        self.focus_group(group,cx);
        self.switch_tab(index,cx);
    }

    /// A tab hidden behind another one is not covered by the visible folder
    /// watch. The cached listing may include files deleted in the meantime.
    pub(super) fn refresh_activated_tab(&mut self, cx: &mut Context<Self>) {
        let pane = self.browser.active_pane();
        if pane.pending_view().is_some() || filemanager_core::path_utils::is_network_path(&pane.path) {
            self.load_directory(pane.path.clone(), true, cx);
        }
    }

    pub(crate) fn switch_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        self.motion.cancel_plate();
        self.leave_project_card(self.browser.active, cx);
        self.marquee=None;
        if index < self.browser.active_group().tabs.len() && index != self.browser.active_group().active_tab {
            self.network.invalidate_open();
            self.name_tips.clear();
            self.remember_navigation_view();
            let active = self.active_side();
            self.history_column_offset.remove(&active);
            let previous = self.browser.active_group().active_tab;
            self.browser.active_group_mut().active_tab = index;
            if crate::theme::animations() && !self.file_drag && !self.search.active {
                let direction = if index > previous { 1. } else { -1. };
                self.motion.change_content(active, self.browser.active_tab().id(), self.pane_path(active), direction);
            } else {
                self.motion.content.remove(&active);
            }
            self.browser.active_pane_mut().request_saved_view();
            self.refresh_activated_tab(cx);
            self.reset_navigation_input();
            self.select_first_when_loaded=false;
            self.address_editing=None;
            self.selected = None; self.marked.clear(); self.anchor = None;
            self.selected_history_event = None;
            self.confirm_recycle = None;
            self.context_menu = None;
            self.close_search();
            cx.notify();
        }
    }

    pub(crate) fn close_tab_at(&mut self, index: usize, cx: &mut Context<Self>) {
        self.close_tab_impl(self.browser.active, index, false, cx);
    }

    /// A close gesture targets the tab under the pointer, not the keyboard
    /// source. Removing a neighbour must not reset the active visit or input.
    pub(crate) fn close_tab_impl(&mut self, group: GroupId, index: usize, pointer: bool, cx: &mut Context<Self>) {
        let Some(source) = self.browser.group(group) else { return };
        let tabs = &source.tabs;
        if index >= tabs.len() || (tabs.len() == 1 && self.browser.groups.len() == 1) { return; }
        if tabs[index].pinned {
            self.status = "Закреплённая вкладка не закрывается — сначала открепите её".into();
            self.context_menu = None;
            cx.notify();
            return;
        }
        let focused = group == self.browser.active;
        let displayed = source.active_tab == index;
        if self.motion.layout.closing.is_some() {return;}
        if crate::theme::animations() && self.browser.groups.len()>1 && tabs.len()==1 {
            let closing_tab = tabs[index].id();
            self.motion.layout.begin_close(group);
            if focused && let Some(next) = self.browser.leaves().into_iter().find(|id| *id != group) {
                self.focus_group(next,cx);
            }
            self.context_menu=None;
            cx.spawn(async move|this,cx|{
                for tick in 0..64 {
                    cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
                    let done=this.update(cx,|this,cx|{
                        if !this.motion.layout.close_finished() && !this.search.active && tick<63 {return false;}
                        // A delayed close must never consume a replacement tab or a new pane.
                        if this.browser.group(group).is_some_and(|g| g.tabs.len() == 1 && g.tabs[0].id() == closing_tab && !g.tabs[0].pinned) {
                            let refocused = this.browser.active == group;
                            this.browser.close_tab(group, 0);
                            if refocused { this.request_navigation_restore(); }
                        }
                        this.motion.layout.finish_close();
                        this.prune_group_state();
                        cx.notify();
                        true
                    }).unwrap_or(true);
                    if done {break;}
                }
            }).detach();
            cx.notify();return;
        }
        let width = self.tab_scroll.get(&group).and_then(|scroll| scroll.bounds_for_item(index)).map_or(120., |tab| f32::from(tab.size.width));
        self.motion.close_slot = tabs.get(index + 1)
            .filter(|next| pointer && !next.pinned && (96.0..=200.0).contains(&width))
            .map(|next| (group, index, next.id(), width));
        self.motion.tab_closed(group, index, width);
        if focused && displayed { self.remember_navigation_view(); }
        self.browser.close_tab(group, index);
        self.prune_group_state();
        if focused && displayed {
            self.request_navigation_restore();
            if self.browser.active == group { self.refresh_activated_tab(cx); }
        } else if displayed && self.browser.group(group).is_some() {
            // The newly revealed tab may have been hidden through external edits.
            self.load_directory(self.pane_path(group), true, cx);
        }
        self.context_menu = None;
        cx.notify();
    }

    pub(crate) fn split_group(&mut self, group: GroupId, edge: crate::Edge,
        tab: Option<(GroupId,usize)>, window: &mut Window, cx: &mut Context<Self>) {
        if self.motion.layout.closing.is_some() || self.interface_modal() || self.renaming.is_some() || self.creating_folder { return; }
        // A sole tab dragged onto its own edge must not destroy its source.
        if tab.is_some_and(|(src,_)|src==group && self.browser.group(group).is_some_and(|g|g.tabs.len()==1)) {return;}
        self.remember_navigation_view();
        if let Err(error)=self.browser.split(group,edge,tab) {self.status=error.to_string();cx.notify();return;}
        self.prune_group_state();self.request_navigation_restore();
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(crate) fn split_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.interface_modal() || self.renaming.is_some() || self.creating_folder { return; }
        let side = self.browser.active;
        let edge = if self.pane_width_for(side) < 480. { crate::Edge::Bottom } else { crate::Edge::Right };
        self.split_group(side, edge, None, window, cx);
    }

    pub(crate) fn copy_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.copy_paths(&[path.to_path_buf()], crate::CopyAs::Path, cx);
    }

    /// Paths, server paths or names, one per line, as Explorer copies them.
    pub(crate) fn copy_paths(&mut self, paths: &[PathBuf], kind: crate::CopyAs, cx: &mut Context<Self>) {
        use crate::CopyAs::*;
        let lines: Vec<String> = paths.iter().map(|path| match kind {
            Path => path.display().to_string(),
            // A local or unreachable path stays as it is.
            Network => filemanager_core::path_utils::network_path(path).unwrap_or_else(|| path.clone()).display().to_string(),
            Name => path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string()),
        }).collect();
        let text = lines.join("\r\n");
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
        let what = match kind { Path => "Путь", Network => "Сетевой путь", Name => "Имя" };
        self.status = if lines.len() == 1 { format!("{what} скопирован: {text}") } else { format!("Скопировано строк: {}", lines.len()) };
        self.context_menu = None;
        cx.notify();
    }

    /// Points the focused pane at `folder` (a right-clicked column) so
    /// the following action targets it; closes the menu.
    pub(crate) fn enter_folder(&mut self, folder: &Path, cx: &mut Context<Self>) {
        let side = self.active_side();
        if self.pane_path(side) != folder {
            self.navigate_side(side, folder, None, cx);
        }
        self.context_menu = None;
    }

    pub(crate) fn begin_new_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_new_item(false, None, window, cx);
    }

    /// Ctrl+N: an empty text file, named in the same dialog as a folder.
    pub(crate) fn begin_new_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_new_item(true, None, window, cx);
    }

    pub(crate) fn begin_new_document(&mut self, template: filemanager_core::shell_new::NewType, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_new_item(true, Some(template), window, cx);
    }

    fn begin_new_item(&mut self, file: bool, template: Option<filemanager_core::shell_new::NewType>, window: &mut Window, cx: &mut Context<Self>) {
        self.context_menu = None;
        if self.transfers.edit_busy() {
            self.status = "Дождитесь завершения текущей операции".into();
            cx.notify();
            return;
        }
        let folder = self.pane_path(self.active_side());
        if self.refuse_in_archive(&folder, cx) { return; }
        self.creating_folder = true;
        self.creation_error = None;
        self.creating_file = file;
        self.creation_parent = Some(folder.clone());
        let suggested = template.as_ref().map(|t| t.suggested_name()).unwrap_or_else(||
            if file { "Новый текстовый документ.txt".into() } else { "Новая папка".into() });
        self.creation_template = template;
        let name = filemanager_core::path_utils::free_name(&folder, &suggested);
        // As Explorer: the suggested name is selected (a file's without its
        // extension), typing replaces it.
        let stem = name.rfind('.').filter(|dot| file && *dot > 0);
        self.folder_input.update(cx, |input, cx| {
            input.set_value(name.clone(), window, cx);
            match stem {
                Some(dot) => input.set_selected_range(0..dot, cx),
                None => input.select_all(window, cx),
            }
        });
        let focus = self.folder_input.focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    // Action handlers.

    pub(crate) fn key_back(&mut self, _: &Back, _: &mut Window, cx: &mut Context<Self>) { self.go_back(false, cx); }
    pub(crate) fn mouse_history(&mut self, event: &gpui::MouseDownEvent, forward: bool, cx: &mut Context<Self>) {
        if self.interface_modal() || self.renaming.is_some() || self.context_menu.is_some()
            || self.address_editing.is_some() || self.quick_look.is_some() { return; }
        let under = self.pane_bounds.iter().find(|(_, bounds)| bounds.contains(&event.position)).map(|(group, _)| *group);
        if let Some(group) = under.filter(|group| *group != self.browser.active) { self.focus_group(group, cx); }
        self.go_back(forward, cx);
    }
    pub(crate) fn key_forward(&mut self, _: &Forward, _: &mut Window, cx: &mut Context<Self>) { self.go_back(true, cx); }
    pub(crate) fn key_up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) { self.go_up(cx); }
    pub(crate) fn key_new_tab(&mut self, _: &NewTab, _: &mut Window, cx: &mut Context<Self>) { self.add_tab(cx); }
    pub(crate) fn key_close_tab(&mut self, _: &CloseTab, _: &mut Window, cx: &mut Context<Self>) {
        let index = self.browser.active_group().active_tab;
        self.close_tab_at(index, cx);
    }
    pub(crate) fn key_next_tab(&mut self, _: &NextTab, _: &mut Window, cx: &mut Context<Self>) {
        let count = self.browser.active_group().tabs.len();
        self.switch_tab((self.browser.active_group().active_tab + 1) % count, cx);
    }
    pub(crate) fn key_prev_tab(&mut self, _: &PrevTab, _: &mut Window, cx: &mut Context<Self>) {
        let count = self.browser.active_group().tabs.len();
        self.switch_tab((self.browser.active_group().active_tab + count - 1) % count, cx);
    }
    pub(crate) fn key_split(&mut self, _: &Split, window: &mut Window, cx: &mut Context<Self>) { self.split_active(window, cx); }
    pub(crate) fn key_refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        for id in self.browser.leaves() { let folder = self.pane_path(id); self.forget_sizes(&folder); }
        self.refresh_visible_directories(cx);
    }
    pub(crate) fn key_stage(&mut self, _: &Stage, _: &mut Window, cx: &mut Context<Self>) { self.stage(cx); }
    /// Ctrl+F: search in this folder and all its subfolders; Enter starts it.
    /// (Typing in the list is the name filter of this folder.)
    pub(crate) fn key_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        self.search_mode = true;
        if !self.filter_open { self.filter_open_serial = self.filter_open_serial.wrapping_add(1); }
        self.filter_open = true;
        // The filter narrows the folder behind; a search does not.
        self.filter.clear();
        self.search_input.update(cx, |input, cx| {
            input.set_placeholder("Поиск во вложенных папках · Enter", window, cx);
            let query = self.search.query.clone();
            input.set_value(query, window, cx);
            input.select_all(window, cx);
        });
        let focus = self.search_input.focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }
    pub(crate) fn key_address(&mut self, _: &AddressBar, window: &mut Window, cx: &mut Context<Self>) {
        self.address_editing = Some(self.browser.active);
        self.focus_address(window, cx);
    }
    pub(crate) fn key_rename(&mut self, _: &RenameSelected, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_rename(window, cx);
    }
    pub(crate) fn key_new_folder(&mut self, _: &NewFolder, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_new_folder(window, cx);
    }

    /// The file panes have the keyboard (no field, dialog or overlay).
    pub(crate) fn list_focused(&self, window: &Window) -> bool {
        !self.interface_modal() && !self.card_covers_list() && self.focus_handle.is_focused(window)
    }

    /// The active pane shows its project card: keys meant for the file
    /// list must not act on the list hidden under it.
    pub(crate) fn card_covers_list(&self) -> bool {
        self.cards.shown_in(self.browser.active)
    }

    /// Alt+C / Alt+M: the selection goes to the folder of the other pane,
    /// through the same checked transfer as a drag.
    pub(crate) fn transfer_to_other(&mut self, copy: bool, cx: &mut Context<Self>) {
        let Some(other) = self.browser.other_group(self.browser.active) else {
            self.status = "Откройте вторую панель (Ctrl+Shift+S): туда пойдут файлы".into();
            cx.notify();
            return;
        };
        let paths = self.selection();
        if paths.is_empty() {
            self.status = "Сначала выберите файлы".into();
            cx.notify();
            return;
        }
        let target = self.pane_path(other);
        if paths.iter().all(|path| path.parent() == Some(target.as_path())) {
            self.status = "Во второй панели та же папка".into();
            cx.notify();
            return;
        }
        self.drop_into(&paths, target, copy, cx);
    }

    /// F10 / Ctrl+F10: a terminal in the current folder.
    pub(crate) fn open_terminal(&mut self, admin: bool, cx: &mut Context<Self>) {
        let folder = self.pane_path(self.active_side());
        if self.refuse_in_archive(&folder, cx) { return; }
        self.status = match filemanager_core::terminal::open(&folder, admin) {
            Ok(()) => format!("Терминал открыт в «{}»", browser::display_name(&folder)),
            Err(error) => format!("Не удалось открыть терминал: {error}"),
        };
        cx.notify();
    }

    /// Escape never submits a filesystem change or silently cancels a copy.
    /// It only dismisses transient UI state and a pending Recycle approval.
    pub(crate) fn key_dismiss(&mut self, _: &DismissOverlay, window: &mut Window, cx: &mut Context<Self>) {
        if self.version_editing.is_some() { self.close_version_rules(window, cx); return; }
        if self.close_error.take().is_some() { self.save_labels(cx); cx.notify(); return; }
        if self.confirm_recycle.take().is_some() {
            self.status = "Удаление отменено".into();
            window.focus(&self.focus_handle,cx);
            cx.notify();
            return;
        }
        if self.rename_pending() {
            self.renaming = None;
            self.status = "Переименование продолжается…".into();
            window.focus(&self.focus_handle,cx);
            cx.notify();
            return;
        }
        if std::mem::take(&mut self.creating_folder) {
            self.creation_parent = None;
            self.creation_template = None;
            self.creation_error = None;
            if self.creation_pending { self.status = "Создание продолжается…".into(); }
            window.focus(&self.focus_handle,cx);
            cx.notify();
            return;
        }
        if self.project_to_delete.take().is_some() || std::mem::take(&mut self.saving_workspace) {
            self.project_error = None;
            window.focus(&self.focus_handle,cx);
            cx.notify();
            return;
        }
        // A card in another pane must not consume Esc from this pane's editor.
        if self.card_covers_list() && self.dismiss_project_card(cx) {return;}
        if std::mem::take(&mut self.about_open) {cx.notify();return;}
        if self.updates.dialog {
            self.close_update_dialog(cx);
            return;
        }
        if self.feed.editing.take().is_some() {
            let handle = self.focus_handle.clone();
            window.focus(&handle, cx);
            cx.notify();
            return;
        }
        if self.quick_look.is_some() {self.close_quick_look(cx);return;}
        if self.cancel_sync_approval(cx) { return; }
        if let Some(view) = &self.comparison { self.close_comparison(view.request_id,cx); return; }
        if self.tour.is_some() {self.close_tour(cx);return;}
        self.dock_hover=None;
        self.motion.tab_reorder.clear();
        let right = self.right_drag.take().is_some();
        if cx.stop_active_drag(window) || right {
            self.clear_file_drag();
            cx.notify();return;
        }
        if let Some(resize) = self.column_resize.take() {
            self.column_reveal_keys.remove(&resize.group);
            cx.notify();
            return;
        }
        // Esc during a header drag puts the column back, as in Explorer.
        if let Some((side, index, _, width)) = self.list_resize.take() {
            let mut widths = self.list_widths_for(side);
            widths[index] = width;
            self.pane_list_widths.insert(side, widths);
            cx.notify();
            return;
        }
        if self.escape_marquee(cx) {return;}
        if let Some(prompt) = &self.transfers.pending {
            self.resolve_transfer(prompt.id, crate::ConflictChoice::Cancel, cx);
            window.focus(&self.focus_handle, cx);
            return;
        }
        if self.dismiss_interface(window,cx) { return; }
        let had_popup = self.renaming.is_some() || self.address_editing.is_some()
            || self.context_menu.is_some() || self.bulk_rename.is_some() || !self.bulk_rename_errors.is_empty();
        if !had_popup && self.network.cancel_open() {
            self.status = "Сетевой переход отменён".into();
            cx.notify();
            return;
        }
        self.renaming = None;
        self.bulk_rename = None;
        self.bulk_rename_errors = Arc::default();
        self.bulk_rename_generation = self.bulk_rename_generation.wrapping_add(1);
        self.address_editing = None;
        self.context_menu = None;
        // Dismissing a dialog must not also clear the file list underneath.
        if had_popup {
            self.status = "Отменено, файлы не изменены".into();
            self.leave_filter_input(window, cx);
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        }
        self.filter_open = false;
        self.search_mode = false;
        if self.search.active || !self.filter.is_empty() || !self.search.query.is_empty() {
            self.dismiss_search(cx);
            self.filter.clear();
            self.search.query.clear();
            self.search_input.update(cx, |input, cx| input.set_value("", window, cx));
            self.status.clear();
        } else if self.cancel_preparation(cx) || self.cancel_cut(cx) {
            return;
        } else if self.expanded_pane.take().is_some() {
            self.pane_bounds.clear();
        }
        let handle = self.focus_handle.clone();
        window.focus(&handle, cx);
        cx.notify();
    }

    pub(crate) fn leave_filter_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.search_mode { self.filter_open = false; }
        if self.search_input.focus_handle(cx).is_focused(window) {
            window.focus(&self.focus_handle, cx);
        }
    }

    fn navigate_rows(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.palette_move(step, cx);
        } else if self.settings.is_some() {
            self.settings_move(step, cx);
        } else if self.search.active && !self.interface_modal() {
            self.leave_filter_input(window, cx);
            self.move_search_selection(step, None, cx);
        } else if !self.interface_modal() {
            self.leave_filter_input(window, cx);
            self.move_rows(step, cx);
        }
    }

    pub(crate) fn key_select_next(&mut self, _: &SelectNext, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate_rows(1, window, cx);
    }

    pub(crate) fn key_select_prev(&mut self, _: &SelectPrev, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate_rows(-1, window, cx);
    }

    /// Enter in the quick filter: the selected match opens (a folder, a
    /// file); with nothing matching here, the subfolders are searched.
    pub(crate) fn key_filter_enter(&mut self, _: &FilterEnter, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.active {
            if let Some(index) = self.search.selected {
                self.leave_filter_input(window, cx);
                self.open_search_hit(index, cx);
            }
            return;
        }
        if self.search_mode { self.start_full_search(cx); return; }
        if self.selected_entry().is_none() { self.select_first_match(cx); }
        match self.selected_entry() {
            Some(entry) => {
                self.leave_filter_input(window, cx);
                let side = self.active_side();
                self.open_entry(entry.path, entry.is_directory, side, cx);
            }
            None => self.start_full_search(cx),
        }
    }

    pub(crate) fn key_filter_search(&mut self, _: &FilterSearch, _: &mut Window, cx: &mut Context<Self>) {
        self.start_full_search(cx);
    }

    /// Search the subfolders for the filter's words; results replace the panes.
    pub(crate) fn start_full_search(&mut self, cx: &mut Context<Self>) {
        if self.search.query.trim().is_empty() { return; }
        if !self.search.active {
            // Park the selection with its tab, never in the result model.
            // A restarted search must not overwrite it with the empty list.
            if self.selected.is_some() || !self.marked.is_empty() {
                self.remember_navigation_view();
                self.browser.active_pane_mut().request_saved_view();
            }
            self.search.clear_results();
        }
        self.search.active = true;
        self.search.root = None;
        // The panes are hidden behind the results: their selection
        // must not be cut, copied or deleted from there.
        self.select_first_when_loaded = false;
        self.selected = None;
        self.marked.clear();
        self.anchor = None;
        self.run_search(cx);
    }

    /// Reconcile before the next command, not on a later paint. Use the full
    /// filtered order, including offscreen rows, just like history restoration.
    /// A removed mark must not reappear when the filter is cleared.
    pub(crate) fn reconcile_filter_selection(&mut self) {
        if self.search.active || self.browser.active_pane().pending_view().is_some()
            || (self.selected.is_none() && self.marked.is_empty() && self.anchor.is_none()) { return; }
        let side = self.active_side();
        let folder = self.pane_path(side);
        let Some((listing, order)) = self.folder_view(side, &folder) else { return };
        let mut view = browser::NavigationView {
            selected: self.selected.take(), marked: std::mem::take(&mut self.marked),
            anchor: self.anchor.take(), ..Default::default()
        };
        view.reconcile_selection(&listing, &order);
        self.selected = view.selected;
        self.marked = view.marked;
        self.anchor = view.anchor;
        self.confirm_recycle = None;
        self.reveal_selected();
    }

    /// Quick typing alone selects the first match when no selection survives.
    /// Choosing a type or a label should never target an unrelated file.
    pub(crate) fn select_first_match(&mut self, cx: &mut Context<Self>) {
        if self.filter.is_empty() { return; }
        self.browser.active_pane_mut().discard_pending_view();
        self.reconcile_filter_selection();
        if self.selected.is_some() { return; }
        let folder = self.pane_path(self.active_side());
        let Some((listing, indices)) = self.folder_view(self.browser.active, &folder) else { return };
        let first = indices.first().map(|&i| listing.entries[i].path.clone());
        self.anchor = first.clone();
        self.selected = first;
        self.marked.clear();
        self.reveal_selected();
        cx.notify();
    }

    fn move_search_selection(&mut self, delta: isize, edge: Option<bool>, cx: &mut Context<Self>) {
        if !self.search.current_rows() { return; }
        let Some(last) = self.search.hits.len().checked_sub(1) else { return };
        let next = row_target(self.search.selected, last, delta, edge);
        self.smooth.cancel(&"search-hits".into());
        self.search.select_row(next);
        self.search.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
        cx.notify();
    }
    pub(crate) fn key_select_first(&mut self, _: &SelectFirst, _: &mut Window, cx: &mut Context<Self>) { self.move_selection(0, Some(false), cx); }
    pub(crate) fn key_select_last(&mut self, _: &SelectLast, _: &mut Window, cx: &mut Context<Self>) { self.move_selection(0, Some(true), cx); }
    // GPUI resolves the action before the raw key-down handler. Decide
    // between a page of the document and a page of files at that boundary.
    fn navigate_page(&mut self, direction: isize, cx: &mut Context<Self>) {
        if self.quick_look_owns_pages() { self.quick_look_page(direction as i64,cx); return; }
        let page = direction * self.page_rows();
        self.move_selection(page,None,cx);
    }

    pub(crate) fn key_select_page_down(&mut self, _: &SelectPageDown, _: &mut Window, cx: &mut Context<Self>) { self.navigate_page(1,cx); }
    pub(crate) fn key_select_page_up(&mut self, _: &SelectPageUp, _: &mut Window, cx: &mut Context<Self>) { self.navigate_page(-1,cx); }

    /// Rows that fit in the active list, less one kept for context.
    fn page_rows(&mut self) -> isize {
        if self.search.active {
            let height = f32::from(self.search.scroll.0.borrow().base_handle.bounds().size.height);
            return ((height / crate::layout::row_height()).floor() as isize - 1).max(1);
        }
        let side = self.active_side();
        let folder = self.pane_path(side);
        let view = f32::from(self.scroll_handle(side, &folder).0.borrow().base_handle.bounds().size.height);
        if self.thumbs_view(side) {
            // Tiles: whole rows of them.
            let rows = (view / (crate::thumbs::tile_height() + crate::thumbs::TILE_GAP)).floor() as isize;
            let columns = self.thumb_columns.get(&side).copied().unwrap_or(1).max(1) as isize;
            return (rows - 1).max(1) * columns;
        }
        let rows = (view / crate::layout::row_height()).floor() as isize;
        (rows - 1).max(1)
    }

    pub(crate) fn key_open(&mut self, _: &OpenSelected, window: &mut Window, cx: &mut Context<Self>) {
        // Enter in a name, path or search field belongs to that field: the
        // input passes the key on, and it must not also open the old file.
        if self.renaming.is_some() || self.creating_folder || self.address_editing.is_some() || self.saving_workspace
            || self.search_input.focus_handle(cx).is_focused(window)
            || self.comment_input.focus_handle(cx).is_focused(window)
            || self.author_input.focus_handle(cx).is_focused(window)
            || self.bulk_rename.is_some() {
            return;
        }
        if self.confirm_recycle.is_some() || self.transfers.pending.is_some() { return; }
        let preview = self.quick_look.as_ref().map(|look| look.path.clone());
        self.open_current_item(preview.as_deref(),cx);
    }

    /// Enter and Quick Look share the listing's file kind. Never call
    /// Path::is_dir on the UI thread (the share may be disconnected).
    pub(super) fn open_current_item(&mut self, preview: Option<&Path>, cx: &mut Context<Self>) {
        if let Some(path) = preview && !self.take_current_preview(path,cx) { return; }
        if self.search.active {
            if let Some(index) = self.search.selected { self.open_search_hit(index,cx); }
        } else if let Some(entry) = self.selected_entry() {
            let side = self.active_side();
            self.open_entry(entry.path, entry.is_directory, side, cx);
        }
    }

    pub(crate) fn key_column_left(&mut self, _: &ColumnLeft, _: &mut Window, cx: &mut Context<Self>) {
        // In the quick look ← → turn the pages of a PDF.
        if self.quick_look_owns_pages() { self.quick_look_page(-1, cx); return; }
        if self.search.active || (self.quick_look.is_some() && self.miller(self.active_side())) { return; }
        if self.thumbs_view(self.active_side()) { self.move_selection(-1, None, cx); return; }
        if self.miller(self.active_side()) {
            self.go_up(cx);
            if let Some(path) = self.selected.clone() {
                self.name_tips.keyboard(self.active_side(), self.browser.active_tab().id(), path);
            }
        }
    }

    pub(crate) fn key_column_right(&mut self, _: &ColumnRight, _: &mut Window, cx: &mut Context<Self>) {
        if self.quick_look_owns_pages() { self.quick_look_page(1, cx); return; }
        if self.search.active || (self.quick_look.is_some() && self.miller(self.active_side())) { return; }
        if self.thumbs_view(self.active_side()) { self.move_selection(1, None, cx); return; }
        if !self.miller(self.active_side()) { return; }
        if let Some(entry) = self.selected_entry().filter(|entry| entry.is_directory) {
            let side = self.active_side();
            self.open_entry(entry.path, true, side, cx);
        }
    }

    pub(crate) fn key_recycle(&mut self, _: &RecycleSelected, _: &mut Window, cx: &mut Context<Self>) {
        // Search results replace the panes: a selection made before the
        // search is out of sight and must not be deleted from here.
        if self.search.active { return; }
        if self.selected.is_some() || !self.marked.is_empty() { self.recycle(cx); }
    }

    /// One action for the keyboard, status-bar eye and folder context menu.
    pub(crate) fn toggle_hidden_files(&mut self,cx:&mut Context<Self>) {
        self.show_hidden=!self.show_hidden;
        if !self.show_hidden { self.reconcile_filter_selection(); }
        self.marquee=None;
        self.motion.cancel_plate();
        self.status=if self.show_hidden {"Скрытые файлы и папки показаны"}else{"Скрытые файлы и папки скрыты"}.into();
        let saved=self.workspaces.as_ref().ok_or_else(||std::io::Error::other("Хранилище настроек недоступно"))
            .and_then(|store|store.save_show_hidden(self.show_hidden));
        if let Err(error)=saved {self.status.push_str(&format!(". Настройка не сохранена: {error}"));}
        cx.notify();
    }

    pub(crate) fn key_toggle_hidden(&mut self, _: &ToggleHidden, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_hidden_files(cx);
    }

    pub(crate) fn key_switch_pane(&mut self, _: &SwitchPane, window: &mut Window, cx: &mut Context<Self>) {
        self.cycle_pane(false,window,cx);
    }

    pub(crate) fn focus_group(&mut self, id: GroupId, cx: &mut Context<Self>) {
        if self.browser.active != id && self.browser.group(id).is_some() {
            self.cards.invalidate_visit();
            self.network.invalidate_open();
            self.name_tips.clear();
            self.motion.cancel_plate();
            self.remember_navigation_view();
            let active = self.active_side();
            self.history_column_offset.remove(&active);
            if self.expanded_pane == Some(active) {
                self.expanded_pane = Some(id);
                self.pane_bounds.clear();
            }
            self.browser.focus(id);
            self.browser.active_pane_mut().request_saved_view();
            self.select_first_when_loaded=false;
            self.address_editing=None;
            self.selected=None; self.marked.clear(); self.anchor=None; self.marquee=None;
            self.confirm_recycle=None; self.context_menu=None;
            self.reset_navigation_input(); self.close_search();
            cx.notify();
        }
    }
    pub(crate) fn prune_group_state(&mut self) {
        let ids=self.browser.leaves();
        self.pane_bounds.retain(|id,_|ids.contains(id));
        if self.dock_hover.is_some_and(|(id,_)|!ids.contains(&id)) {self.dock_hover=None;}
        self.pane_measured_widths.retain(|id,_|ids.contains(id));
        self.pane_list_widths.retain(|id,_|ids.contains(id));
        self.column_scroll_handles.retain(|id,_|ids.contains(id));
        self.history_column_offset.retain(|id,_|ids.contains(id));

        self.motion.prune_groups(&ids);
        self.manual_drag.prune(&ids);
        self.sorts.retain(|id,_|ids.contains(id));
        self.thumb_columns.retain(|id,_|ids.contains(id));
        self.list_scroll_handles.retain(|id,_|ids.contains(id));
        self.column_reveal_keys.retain(|id,_|ids.contains(id));
        self.scroll_handles.retain(|(id,_),_|ids.contains(id));
        self.folder_views.retain(|(id,_),_|ids.contains(id));
        self.kinds.retain(&ids);
        self.labels.retain_groups(&ids);
        self.tab_scroll.retain(|id,_|ids.contains(id));
        self.tab_reveal.retain(|id,_|ids.contains(id));
    }

    pub(crate) fn cycle_pane(&mut self, previous: bool, window: &mut Window, cx: &mut Context<Self>) {
        let leaves=self.browser.leaves(); let current=leaves.iter().position(|id|*id==self.browser.active).unwrap_or(0);
        let index=if previous {(current+leaves.len()-1)%leaves.len()} else {(current+1)%leaves.len()};
        self.focus_group(leaves[index],cx); window.focus(&self.focus_handle,cx);
    }
    pub(crate) fn directional_pane(&mut self, edge: crate::Edge, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id)=self.browser.neighbour(self.browser.active,edge) {self.focus_group(id,cx);window.focus(&self.focus_handle,cx);}
    }
    pub(crate) fn close_active_group(&mut self, cx: &mut Context<Self>) {
        if self.browser.groups.len() <= 1 || self.motion.layout.closing.is_some() { return; }
        self.remember_navigation_view();
        self.browser.close_group(self.browser.active); self.prune_group_state();
        self.request_navigation_restore();self.dock_hover=None;
        self.select_first_when_loaded=false;self.address_editing=None;self.reset_navigation_input();self.close_search();cx.notify();
    }
    pub(crate) fn return_to_pin(&mut self, group: GroupId, index: usize, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(anchor) = self.browser.group(group).and_then(|g|g.tabs.get(index))
            .and_then(|tab|tab.pin_path.clone()) else {
            self.status = "Сначала закрепите вкладку".into();
            cx.notify();
            return;
        };
        self.switch_group_tab(group, index, cx);
        if self.pane_path(group) == anchor {
            self.status = "Закреплённая папка уже открыта".into();
        } else if filemanager_core::path_utils::is_network_path(&anchor) {
            self.close_search();
            self.open_network_location(anchor, cx);
        } else {
            self.navigate_side(group, &anchor, None, cx);
        }
        cx.notify();
    }

    pub(crate) fn reopen_tab(&mut self, cx: &mut Context<Self>) {
        self.context_menu = None;
        if self.browser.tab_count() >= filemanager_core::panes::MAX_TABS {
            self.status = "Открыто слишком много вкладок".into();
            cx.notify();
            return;
        }
        self.remember_navigation_view();
        self.network.invalidate_open();
        if self.browser.reopen_closed() {
            if self.browser.active_pane().pending_view().is_some() {
                self.request_navigation_restore();
                self.refresh_activated_tab(cx);
            } else {
                // Never visited: use the same blank start as a new tab.
                let folder = self.pane_path(self.active_side());
                if filemanager_core::path_utils::is_network_path(&folder) { self.load_directory(folder,true,cx); }
                self.initialize_new_tab_view();
            }
        } else {self.status="Закрытых вкладок нет".into();} cx.notify();
    }

    pub(crate) fn key_toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.show_sidebar = !self.show_sidebar;
        cx.notify();
    }

    pub(crate) fn key_toggle_inspector(&mut self, _: &ToggleInspector, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_inspector(cx);
    }

    pub(crate) fn key_view_list(&mut self, _: &ViewList, _: &mut Window, cx: &mut Context<Self>) { self.set_view(false, false, cx); }
    pub(crate) fn key_view_columns(&mut self, _: &ViewColumns, _: &mut Window, cx: &mut Context<Self>) { self.set_view(true, false, cx); }

    /// Copy and copy-path share one source. A search result is not a
    /// selection in the folder underneath, especially for mutations.
    pub(super) fn copy_targets(&mut self, cx: &mut Context<Self>) -> Vec<PathBuf> {
        if self.quick_look.is_some() {
            return self.current_preview_path().map(Path::to_owned).into_iter().collect();
        }
        if !self.search.active { return self.selection(); }
        if let Some(hit) = self.search.current_hit() { return vec![hit.path.clone()]; }
        self.status = if self.search.current_rows() {
            "Выберите результат поиска".into()
        } else {
            "Дождитесь обновления результатов поиска".into()
        };
        cx.notify();
        Vec::new()
    }

    pub(crate) fn key_copy_path(&mut self, _: &CopyPath, _: &mut Window, cx: &mut Context<Self>) {
        let mut paths = self.copy_targets(cx);
        if paths.is_empty() {
            if self.search.active || self.quick_look.is_some() { return; }
            paths.push(self.pane_path(self.active_side()));
        }
        self.copy_paths(&paths, crate::CopyAs::Path, cx);
    }

    pub(crate) fn key_select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(look) = &mut self.quick_look {
            if (look.pdf.expanded && look.pdf.all()) || look.selection.all() { cx.notify(); }
            return;
        }
        self.inspector.selection.clear();
        if self.search.active {
            self.status = "В поиске можно выбрать один результат".into();
            cx.notify();
            return;
        }
        self.browser.active_pane_mut().discard_pending_view();
        let folder = self.pane_path(self.active_side());
        let order = self.ordered_paths(&folder);
        if order.is_empty() { return; }
        self.anchor = order.first().cloned();
        self.selected = order.first().cloned();
        self.marked = order.into();
        cx.notify();
    }

    pub(super) fn selected_text_for_copy(&self) -> Option<String> {
        if let Some(look) = &self.quick_look {
            // The closing preview is still painted but no longer owns a
            // copy target. Apply the same guard as file and path copies.
            self.current_preview_path()?;
            if look.pdf.expanded { look.pdf.selected() } else { look.selection.selected() }
        } else if self.show_inspector && self.selected == self.inspector.path {
            self.inspector.selection.selected()
        } else { None }
    }

    pub(crate) fn key_clipboard_copy(&mut self, _: &ClipboardCopy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text_for_copy() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            return;
        }
        self.clipboard_put(false, cx);
    }
    pub(crate) fn key_clipboard_cut(&mut self, _: &ClipboardCut, _: &mut Window, cx: &mut Context<Self>) { self.clipboard_put(true, cx); }
    pub(crate) fn key_clipboard_paste(&mut self, _: &ClipboardPaste, _: &mut Window, cx: &mut Context<Self>) { self.clipboard_paste(cx); }

    pub(crate) fn key_undo(&mut self, _: &UndoLast, _: &mut Window, cx: &mut Context<Self>) { self.undo_last(cx); }

    pub(crate) fn key_extend_next(&mut self, _: &ExtendNext, _: &mut Window, cx: &mut Context<Self>) { self.extend_selection(self.row_stride(), None, cx); }
    pub(crate) fn key_extend_prev(&mut self, _: &ExtendPrev, _: &mut Window, cx: &mut Context<Self>) { self.extend_selection(-self.row_stride(), None, cx); }

    pub(crate) fn extend_page(&mut self, direction: isize, window: &Window, cx: &mut Context<Self>) {
        if !self.list_focused(window) { return; }
        let step = direction * self.page_rows();
        self.extend_selection(step, None, cx);
    }

    pub(crate) fn extend_edge(&mut self, end: bool, window: &Window, cx: &mut Context<Self>) {
        if self.list_focused(window) { self.extend_selection(0, Some(end), cx); }
    }

    pub(crate) fn extend_tile(&mut self, delta: isize, window: &Window, cx: &mut Context<Self>) {
        if self.list_focused(window) && self.thumbs_view(self.active_side()) {
            self.extend_selection(delta, None, cx);
        }
    }
}

/// Whether `entry` is the one at `path` of the same folder. Names, not
/// whole paths, are compared: on Windows a path comparison parses both
/// paths (std skips its byte-wise shortcut for paths with a drive or server
/// prefix), and these run over whole folders on every frame.
pub(crate) fn is_entry(entry: &browser::Entry, name: &str) -> bool { entry.name == name }

/// The name `path` has in its folder's listing.
pub(crate) fn listing_name(path: &Path) -> Option<std::borrow::Cow<'_, str>> {
    path.file_name().map(|name| name.to_string_lossy())
}

/// The entry at `path` in `listing` (the listing of its folder).
pub(crate) fn entry_at<'a>(listing: &'a browser::Listing, path: &Path) -> Option<&'a browser::Entry> {
    let name = listing_name(path)?;
    listing.entries.iter().find(|entry| is_entry(entry, &name))
}

/// Where `path` stands among `indices` of `listing`.
pub(crate) fn position_of(listing: &browser::Listing, indices: &[usize], path: &Path) -> Option<usize> {
    position_of_hint(listing, indices, path, None)
}

/// Resolve a path with an optional displayed-row hint. The hint is always
/// checked against the current indices and entry name before it is accepted.
/// This makes keyboard auto-repeat constant time in the common case while
/// retaining the full lookup when the view changed since the last key.
fn position_of_hint(listing: &browser::Listing, indices: &[usize], path: &Path, hint: Option<usize>) -> Option<usize> {
    let name = listing_name(path)?;
    if let Some(position) = hint.filter(|&position| position < indices.len()) {
        let row = indices[position];
        if listing.entries.get(row).is_some_and(|entry| is_entry(entry, &name)) {
            return Some(position);
        }
    }
    indices.iter().position(|&i| is_entry(&listing.entries[i], &name))
}

#[cfg(test)]
mod position_hint_tests {
    use super::*;

    fn entry(name: &str) -> browser::Entry {
        browser::Entry {
            path: PathBuf::from("/items").join(name), name: name.to_owned(),
            is_directory: false, is_symlink: false, origin: None, hidden: false,
            size: 0, modified: None,
        }
    }

    #[test]
    fn position_hint_is_verified_and_stale_hints_fall_back_to_lookup() {
        let listing = browser::Listing { entries: vec![entry("a"), entry("b"), entry("c")], truncated: false };
        let order = [2, 0, 1];
        assert_eq!(position_of_hint(&listing, &order, Path::new("/items/c"), Some(0)), Some(0));
        assert_eq!(position_of_hint(&listing, &order, Path::new("/items/a"), Some(0)), Some(1));
        assert_eq!(position_of_hint(&listing, &order, Path::new("/items/missing"), Some(0)), None);
    }
}

/// Plain navigation and range selection must land on the same row.
fn row_target(current: Option<usize>, last: usize, delta: isize, edge: Option<bool>) -> usize {
    match (edge, current) {
        (Some(false), _) => 0,
        (Some(true), _) => last,
        (None, Some(current)) => current.saturating_add_signed(delta).min(last),
        (None, None) => if delta < 0 { last } else { 0 },
    }
}

fn neighbour(previous: usize, order: &[usize]) -> Option<usize> {
    order.get(previous).or_else(|| order.last()).copied()
}

#[test]
fn deleted_cursor_uses_the_next_visible_row_or_the_previous_at_the_end() {
    assert_eq!(neighbour(1, &[5, 7, 3]), Some(7));
    assert_eq!(neighbour(3, &[5, 7, 3]), Some(3));
    assert_eq!(neighbour(0, &[]), None);
}

/// Clone only the inclusive span, preserving the currently displayed order.
fn marked_range(listing: &browser::Listing, indices: &[usize], a: usize, b: usize) -> Vec<PathBuf> {
    indices[a.min(b)..=a.max(b)].iter().map(|&i| listing.entries[i].path.clone()).collect()
}
