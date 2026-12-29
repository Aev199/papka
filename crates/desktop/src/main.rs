#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod assets;
mod keys;
mod messages;
mod theme;
mod ui_tokens;
mod view;
mod overlays;
mod inspector_view;
mod context_menu_view;
mod sidebar_view;
mod status_bar_view;
mod tabs_view;
mod clipboard_drag;
mod transfer_exec;
mod bulk_rename;
mod inspector;
mod interface;
mod layout;
mod palette;
mod projects;
mod folder_sizes;
mod quick_look;
mod compare;
mod spring;
mod edge_scroll;
mod smooth_scroll;
use filemanager_core::marked;
mod motion;
mod tile_selection;
mod motion_policy;
mod motion_lab;
mod ui_smoke;
#[cfg(all(test, target_os = "linux"))]
mod layout_smoke;
mod layout_motion;
mod button_motion;
mod disclosure_motion;
mod grid_motion;
mod row_motion;
mod list_motion;
mod dock_motion;
mod tab_reorder;
mod popup_motion;
mod name_tips;
mod network;
mod mode_motion;
mod column_reveal;
mod spatial_motion;
mod manual_drag;
mod drag_feedback;
mod landing_motion;
mod kind_filter;
mod search_panel;
mod updates;
mod icons;
mod feed;
mod labels;
mod jump;
mod archives;
mod cut;
mod code_highlight;
mod markdown_preview;
mod preview_selection;
mod pdf_view;
mod version_rules;
mod thumbs;
mod appearance;
mod directories;
mod transfers;
mod transfer_panel;
mod shell_actions;
mod cascade_menu;
mod menu_keyboard;
mod project_card;
mod inbox;
mod inbox_previews;

use filemanager_core::browser;
use filemanager_core::panes::{Workspace, GroupId, Edge};
#[cfg(all(test, target_os = "linux"))]
use filemanager_core::clipboard;
use filemanager_core::history::Journal;
use filemanager_core::directory_watch::DirectoryWatch;
use filemanager_core::operations::{Action, CopyControl, DropZone, OperationQueue, Plan, Receipt};
use filemanager_core::places::{self, Place};
use filemanager_core::search;
use filemanager_core::sort::SortSpec;
use filemanager_core::operation_journal::{InterruptedAction, OperationJournal};
use filemanager_core::workspace::WorkspaceStore;
use gpui::{
    div, prelude::*, px, size, App, Bounds, Context, Entity, FocusHandle, Focusable,
    IntoElement, Pixels, Point, Render, Subscription, TitlebarOptions, UniformListScrollHandle,
    Window, WindowBounds, WindowOptions,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::theme::{Theme, ThemeMode};
use gpui_component::Root;
use theme::rgb;
use std::path::PathBuf;
use std::sync::Arc;
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use transfers::Transfer;


struct ColumnResize {
    group: GroupId,
    tab: u64,
    folder: PathBuf,
    start_x: Pixels,
    start_width: f32,
    width: f32,
}

/// Immutable payload captured from the source pane before a focus change.
#[derive(Clone)]
struct FileDragInfo { paths: std::sync::Arc<Vec<PathBuf>>, source: Option<(GroupId, PathBuf)> }

struct FileDragPreview { name: String, position: Point<Pixels>, mode: Option<DragTargetCell>, picked: std::time::Instant }

impl FileDragPreview {
    fn new(name: String, position: Point<Pixels>, mode: Option<DragTargetCell>) -> Self {
        Self { name, position, mode, picked: std::time::Instant::now() }
    }

    fn files(info: &FileDragInfo, position: Point<Pixels>, target: &DragTargetCell) -> Self {
        target.borrow_mut().feedback = Some(drag_feedback::Feedback::new(info.paths.clone()));
        Self::new(String::new(), position, Some(target.clone()))
    }
}

/// The folder files would land in if released now, shared with the drag's
/// picture so it can say «Копия» or «Перенос».
/// What releasing dragged files over the thing under them does.
#[derive(Clone, Debug, Default, PartialEq)]
enum DropAt {
    /// Nothing takes files there (a tab, the path bar: they only open).
    #[default]
    Nothing,
    /// Copied or moved into this folder (a folder row or tile, a list).
    Folder(PathBuf),
    /// Put aside in «Файлы для переноса» (a place in the sidebar, the zone).
    Stage,
}

#[derive(Default)]
struct DragTarget {
    feedback: Option<drag_feedback::Feedback>,
    /// Set by the current rendered manual insertion preview, never by the ghost.
    manual_folder: Option<PathBuf>,
    /// A folder row or place claimed this move; the list's own folder
    /// stands in otherwise.
    claimed: bool,
    /// Something under the pointer named a folder this move.
    touched: bool,
}

type DragTargetCell = std::rc::Rc<std::cell::RefCell<DragTarget>>;

/// Reject the entire batch if even one source contains the destination.
fn invalid_drop_target(paths: &[PathBuf], folder: &std::path::Path) -> bool {
    use filemanager_core::path_utils::{is_inside, same_path};
    paths.iter().any(|path| same_path(path, folder) || is_inside(folder, path))
}

/// Dragging a tab to reorder it.
#[derive(Clone)]
struct TabDrag { group: GroupId, index: usize, title: String }

impl Render for FileDragPreview {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // Picked up: the label grows out from under the cursor, moves away
        // from it and casts a shadow, as if lifted. A rise alone was lost:
        // the label follows the cursor anyway. Counted from the moment it was
        // taken (GPUI draws a drag's picture afresh on every move, so an
        // element animation would start over each time).
        let lift = if theme::animations() {
            let t = (self.picked.elapsed().as_secs_f32() / 0.25).min(1.);
            if t < 1. { window.request_animation_frame(); }
            motion_policy::ease_out_fraction(t)
        } else { 1. };
        if let Some(mode) = &self.mode {
            let target = mode.borrow();
            if let Some(preview) = &target.feedback {
                return preview.badge(window, false, target.manual_folder.as_deref(), lift).into_any_element();
            }
        }
        div()
            // Off the cursor: from 4 px to 14 px as it is lifted.
            .pl(self.position.x + px(4. + 10. * lift))
            .pt(self.position.y + px(2. + 8. * lift))
            .child(
                div().rounded(px(4.)).bg(rgb(theme::SELECTED))
                    .border_1().border_color(rgb(theme::SELECTED_BORDER))
                    .text_color(rgb(theme::SELECTION_TEXT))
                    // From a small tag to its full size.
                    .px(px(4. + 8. * lift)).py(px(1. + 3. * lift)).text_size(px(11. + 2. * lift))
                    .flex().items_center().gap_2()
                    .opacity(0.5 + 0.5 * lift)
                    .shadow(vec![gpui::BoxShadow {
                        color: gpui::hsla(0., 0., 0., 0.55 * lift),
                        offset: gpui::point(px(0.), px(2. + 6. * lift)),
                        blur_radius: px(4. + 14. * lift),
                        spread_radius: px(0.),
                        inset: false,
                    }])
                    .child(div().max_w(px(240.)).truncate().child(self.name.clone()))
            ).into_any_element()
    }
}


#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ConflictChoice { Skip, KeepBoth, Replace, Cancel }

struct Undo {
    receipts: Vec<Receipt>,
    /// Shown as "Отменить: …".
    label: String,
    unavailable: bool,
}

impl Undo {
    fn command_label(&self) -> Option<String> {
        if self.receipts.is_empty() { return None; }
        let action = if self.unavailable { "Отменить частично" } else { "Отменить" };
        Some(format!("{action}: {}",self.label))
    }
}

const UNDO_LIMIT: usize = 50;

/// Files whose preview comes from the Windows Shell thumbnail: documents,
/// video and very large images (decoding those directly costs memory).
pub(crate) fn wants_shell_thumbnail(path: &std::path::Path) -> bool {
    if !cfg!(windows) {
        return false;
    }
    let extension = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match extension.as_str() {
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp" | "rtf"
        | "mp4" | "mkv" | "avi" | "mov" | "wmv" | "webm" | "m4v" | "mpg" | "mpeg"
        | "heic" | "heif" | "psd" | "svg" | "dwg" | "dxf"
        | "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "tif" | "tiff" | "ico" => true,
        _ => false,
    }
}

/// A path from an operation receipt as the listings know it (no `\\?\`).
/// Now, in milliseconds since 1970.
fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn normalized(path: Option<PathBuf>) -> Option<PathBuf> {
    path.map(|path| filemanager_core::path_utils::normalize_extended_path(&path))
}

/// Marks that the feature tour was shown once at first start.
const TOUR_SEEN: &str = "tour_seen";
const LIST_WIDTHS: &str = "list_widths";
const COLUMN_WIDTH: &str = "column_width";
const STACK_VERSIONS: &str = "stack_versions";
/// A star before each folder adds it to favourites, and shows that it is one.
const FAVORITE_STARS: &str = "favorite_stars";

#[cfg(windows)]
fn window_hwnd(window: &Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    HasWindowHandle::window_handle(window).ok().and_then(|handle| match handle.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    })
}

/// Internal name of the session restored at startup.


/// How «Копировать путь» writes each item.
#[derive(Clone, Copy)]
pub(crate) enum CopyAs { Path, Network, Name }

/// What a right-click was aimed at.
#[derive(Clone)]
enum MenuTarget {
    Entry(PathBuf),
    /// Right-button drop, as in Explorer: copy or move these into the folder.
    Drop { paths: Arc<Vec<PathBuf>>, folder: PathBuf, extract: bool },
    Folder(PathBuf),
    Tab(GroupId, usize),
    TabList(GroupId),
    Favorite(usize),
    /// A row of «Места», or (None) the section title.
    Place(Option<usize>),
    Recent(PathBuf),
    /// The status bar's «Тип»: the kinds of files in the active pane.
    Kinds,
    Ancestors(GroupId, Vec<PathBuf>),
    PathSegment(GroupId, PathBuf),
    WorkspaceLayout,
    /// A › of the path bar: the subfolders of the folder before it, the
    /// next part of the path (if any) marked, to jump to one in the pane.
    Children(GroupId, PathBuf, Option<PathBuf>),
}

struct RightDrag {
    paths: Arc<Vec<PathBuf>>,
    side: GroupId,
    tab: u64,
    folder: PathBuf,
    clicked: PathBuf,
    start: Point<Pixels>,
    feedback: Option<drag_feedback::Feedback>,
    /// Moved far enough to be a drag rather than a click.
    active: bool,
    /// Folder under the cursor; rows claim it before their column does.
    target: Option<PathBuf>,
    claimed: bool,
}

#[derive(Clone)]
struct ContextMenu {
    recycle_hint: Option<bool>,
    position: Point<Pixels>,
    target: MenuTarget,
    /// Distinct id per opening, so the appear animation replays.
    serial: u64,
    /// Explorer's own commands for the files, read after the menu opens.
    shell: shell_actions::ShellActions,
    cascade: cascade_menu::Cascade,
    keyboard: menu_keyboard::Keyboard,
}

/// Display order of one folder: the listing it was built from (by
/// pointer), and the visible entry indices after sorting and filtering.
struct FolderView {
    listing: Arc<browser::Listing>,
    spec: SortSpec,
    manual_revision: u64,
    /// Folder sizes known when sorted; a new size re-sorts a size order.
    sizes: u64,
    show_hidden: bool,
    filter: String,
    /// Version stacks as they were when sorted (see `stacks_rev`).
    stacks_rev: u64,
    /// The label shown alone, and the labels as they were when filtered.
    label_filter: Option<filemanager_core::labels::Label>,
    labels_rev: u64,
    /// The kind of file shown alone.
    kind_filter: Option<filemanager_core::kinds::Kind>,
    base_order: Arc<Vec<usize>>,
    /// Before labels, manual order and version folding. An extended query
    /// can narrow this set even when a previously hidden version now wins.
    name_matches: Option<Arc<Vec<usize>>>,
    indices: Arc<Vec<usize>>,
    /// Rows that head or belong to a stack of versions.
    stacks: Arc<HashMap<PathBuf, filemanager_core::versions::Stacked>>,
}

enum DeleteRequest {
    // The window owns the only strong reference while checking. Esc drops
    // it, so a delayed read cannot reopen or approve a dismissed prompt.
    Checking { count: usize, request: Arc<()> },
    Confirm(PendingDelete),
}
enum DeleteIssue {
    Changed(browser::Entry),
    Unavailable(String),
}

struct PendingDelete {
    plans: Vec<(PathBuf, Plan)>,
    tab: u64,
    permanent: usize,
    origin: Option<(String,String)>,
    approve: bool,
    ticket: Arc<()>,
}
impl PendingDelete {
    fn prepare(
        tab: u64,
        sources: Vec<browser::Entry>,
        request: std::sync::Weak<()>,
    ) -> Option<Result<Self,DeleteIssue>> {
        let mut prepared = Vec::with_capacity(sources.len());
        for entry in sources {
            // An in-progress OS read may take time to return. Do not start
            // another read, even if another prompt now has the same paths.
            if request.strong_count() == 0 { return None; }
            match Plan::prepare_listed_removal(&entry) {
                Ok(Some(plan)) => prepared.push((entry.path,plan)),
                Ok(None) => return Some(Err(DeleteIssue::Changed(entry))),
                Err(error) => return Some(Err(DeleteIssue::Unavailable(
                    format!("Удаление невозможно ({}): {error}",entry.name)
                ))),
            }
        }
        Some(Ok(Self::new(tab, prepared)))
    }

    fn new(tab: u64, plans: Vec<(PathBuf, Plan)>) -> Self {
        let permanent = plans.iter().filter(|(_,plan)| plan.action == Action::Delete).count();
        let origin = plans.first().and_then(|(p,_)| p.parent())
            .filter(|folder| plans.iter().all(|(p,_)| p.parent() == Some(*folder)))
            .map(messages::deletion_origin);
        Self { plans, tab, permanent, origin, approve: permanent == 0, ticket: Arc::new(()) }
    }
}

struct InlineRename {
    tab: u64,
    source: browser::Entry,
    submitted: bool,
    issue: Option<String>,
}

struct Explorer {
    interface_focus_pending: bool,
    marquee: Option<interface::Marquee>,
    palette: Option<interface::Palette>,
    settings: Option<interface::Settings>,
    browser: Workspace,
    selected: Option<PathBuf>,
    keyboard_row_hint: Option<usize>,
    // Inspector data is loaded off the UI thread, never during Render.
    inspector: inspector::InspectorState,
    document_preview: Option<filemanager_core::preview_host::PreviewProcess>,
    preview_launch_busy: bool,
    preview_launch_generation: u64,
    zone: DropZone,
    /// The running copy or move, the one waiting for an answer, and those queued behind.
    transfers: transfers::Transfers,
    context_menu: Option<ContextMenu>,
    /// The project card shown in a pane in place of its folders.
    cards: project_card::ProjectCards,
    /// Projects as published for other programs (`projects.json`).
    registry: inbox::Registry,
    /// The window's handle, for menus and dialogs Windows itself shows.
    #[cfg_attr(not(windows), allow(dead_code))]
    hwnd: Option<isize>,
    /// Pressed right button on files: a plain click opens their menu, a
    /// drag ends in the «Копировать сюда / Переместить сюда» menu.
    right_drag: Option<RightDrag>,
    /// The active gpui drag carries files (not a tab).
    file_drag: bool,
    /// What that drag carries: a folder never springs open into itself.
    drag_paths: std::sync::Arc<Vec<PathBuf>>,
    spring: Option<spring::Spring>,
    spring_generation: u64,
    /// The folder dragged files are over, for the word on their picture.
    drag_target: DragTargetCell,
    edge_scroll: edge_scroll::EdgeScroll,
    smooth: smooth_scroll::SmoothScroll,
    motion: motion::Motion,
    /// A system drag to another program is running.
    #[cfg_attr(not(windows), allow(dead_code))]
    dragging_out: bool,
    /// The «О программе» panel under its titlebar button.
    about_open: bool,
    updates: updates::Updates,
    icons: icons::Icons,
    feed: feed::Feed,
    labels: labels::LabelState,
    /// Step of the feature tour, while it is shown.
    tour: Option<usize>,
    menu_serial: u64,
    focus_handle: FocusHandle,
    /// «Места» as shown: the user's order, without hidden ones.
    places: Vec<Place>,
    /// Every standard place, for restoring hidden ones.
    all_places: Vec<Place>,
    /// Folders used recently, most recent first.
    recent: Vec<PathBuf>,
    /// How often and how lately folders were stayed in, for Ctrl+P.
    stays: jump::Stays,
    /// Panes showing only files of one kind.
    kinds: kind_filter::KindFilters,
    /// Sidebar sections folded by the user.
    collapsed: HashSet<String>,
    sizes: folder_sizes::FolderSizes,
    quick_look: Option<quick_look::QuickLook>,
    comparison: Option<compare::Comparison>,
    drives: Vec<Place>,
    network: network::NetworkState,
    /// Free and total bytes per local drive, filled in the background.
    drive_names: HashMap<PathBuf, String>,
    drive_generation: u64,
    drive_space: HashMap<PathBuf, (u64, u64)>,
    /// Sort order of each pane, chosen by its list header.
    sorts: HashMap<GroupId, SortSpec>,
    manual_orders: filemanager_core::manual_order::ManualOrders,
    manual_drag: manual_drag::ManualDrag,
    show_hidden: bool,
    show_sidebar: bool,
    show_inspector: bool,
    folder_views: HashMap<(GroupId, PathBuf), FolderView>,
    filter_index: Option<(std::sync::Weak<browser::Listing>, filemanager_core::selection::NameIndex)>,
    scroll_handles: HashMap<(GroupId, PathBuf), UniformListScrollHandle>,
    address_editing: Option<GroupId>,
    /// The name filter field is shown in the bottom bar (Ctrl+F or the magnifier).
    filter_open: bool,
    /// The bottom field searches subfolders (Ctrl+F) rather than filtering.
    search_mode: bool,
    /// Width of one file pane at the last layout, for column dropping.
    pane_width: f32,
    pane_measured_widths: HashMap<GroupId, f32>,
    column_scroll_handles: HashMap<GroupId, gpui::ScrollHandle>,
    /// Sideways scroll of each pane's details table.
    list_scroll_handles: HashMap<GroupId, gpui::ScrollHandle>,
    column_reveal_keys: HashMap<GroupId, String>,
    history_column_offset: HashMap<GroupId, (PathBuf, f32)>,
    /// Fixed default width for new Miller columns.
    column_width: f32,
    name_tips: name_tips::NameTips,
    column_resize: Option<ColumnResize>,

    /// Widths of the list columns Изменён, Тип, Размер; the name takes the rest.
    list_widths: [f32; 4],
    /// Dragging a list column border: column, start x, start width.
    /// Each pane's own list columns; `list_widths` (the last set) starts new ones.
    pane_list_widths: HashMap<GroupId, [f32; 4]>,
    /// The item the last single click hit (see `is_double_click`).
    last_click: Option<PathBuf>,
    blank_click: Option<(u64, PathBuf)>,
    /// Version stacks opened by the user: (folder, family key).
    open_stacks: HashSet<(PathBuf, String)>,
    /// Bumped when stacks open or close, or grouping is switched.
    stacks_rev: u64,
    /// Versions of a document shown as one row (setting).
    stack_versions: bool,
    favorite_stars: bool,
    list_resize: Option<(GroupId, usize, Pixels, f32)>,
    tab_wheel: Option<(GroupId, std::time::Instant, f32)>,
    tab_scroll: HashMap<GroupId, gpui::ScrollHandle>,
    tab_reveal: HashMap<GroupId, (usize, usize, u64, bool)>,
    dock_hover: Option<(GroupId, layout::DockZone)>,
    expanded_pane: Option<GroupId>,
    pane_bounds: HashMap<GroupId, Bounds<Pixels>>,
    /// After entering a folder from the keyboard, select its first entry
    /// once the listing arrives.
    select_first_when_loaded: bool,
    rename_input: Entity<InputState>,
    bulk_template_input: Entity<InputState>,
    bulk_rename: Option<bulk_rename::BulkRenameDialog>,
    bulk_rename_errors: Arc<Vec<String>>,
    bulk_rename_generation: u64,
    folder_input: Entity<InputState>,
    creating_folder: bool,
    creation_pending: bool,
    creation_error: Option<String>,
    /// The new-item dialog makes a file rather than a folder.
    creating_file: bool,
    creation_parent: Option<PathBuf>,
    creation_template: Option<filemanager_core::shell_new::NewType>,
    shell_new_types: Option<Arc<Vec<filemanager_core::shell_new::NewType>>>,
    shell_new_loading: bool,
    /// «Шаблоны версий» while open; the saved rules below.
    version_editing: Option<version_rules::Editing>,
    version_input: Entity<InputState>,
    version_templates: String,
    version_builtin: bool,
    thumbs: thumbs::Thumbs,
    /// The theme follows Windows; what Windows uses now; the user's own choice.
    system_theme: bool,
    compact_panels: bool,
    window_material: appearance::WindowMaterial,
    system_light: bool,
    light_preference: bool,
    /// Tiles per row of each pane in the thumbnails view, as last drawn.
    thumb_columns: HashMap<GroupId, usize>,
    renaming: Option<InlineRename>,
    undo_stack: Vec<Undo>,
    dirs: directories::DirectoryCache<browser::Listing>,
    workspaces: Option<WorkspaceStore>,
    favorites: Vec<PathBuf>,
    saved_layout: String,
    versions_expanded: bool,
    project_error: Option<String>,
    project_to_delete: Option<projects::ProjectRemoval>,
    close_error: Option<String>,
    session_restore_error: Option<String>,
    journal: Option<Arc<Journal>>,
    operation_journal: Option<Arc<OperationJournal>>,
    operation_review: bool,
    operation_review_epoch: u64,
    operation_alerts: Option<Result<Vec<InterruptedAction>,String>>,
    watcher: Option<DirectoryWatch>,
    live_watch_started: bool,
    live_watch_error: Option<String>,
    watched_root: Option<PathBuf>,
    /// Persisted recording preference; listing notifications remain active.
    history_paused: bool,
    history_recording: Arc<std::sync::Mutex<bool>>,
    /// Visible folders the OS would not watch (no access, offline share).
    unwatched_folders: std::collections::HashSet<PathBuf>,
    /// Validated Recycle plans awaiting confirmation. Confirming submits
    /// exactly these plans, never re-prepared ones.
    confirm_recycle: Option<DeleteRequest>,
    /// Extra selected items (Ctrl/Shift); empty means only `selected`.
    marked: marked::Marked,
    /// Fixed end of a Shift range.
    anchor: Option<PathBuf>,
    /// Lower-case name filter for the focused folder ("" = none).
    filter: String,
    /// Set when navigation should reset the filter at the next render.
    clear_filter: bool,
    workspace_names: Vec<String>,
    workspace_input: Entity<InputState>,
    saving_workspace: bool,
    cut: cut::CutState,
    paste_preparing: transfers::Preparation<()>,
    stage_preparing: transfers::Preparation<()>,
    retry_preparing: transfers::Preparation<u64>,
    drop_preparing: Vec<transfers::Preparation<()>>,
    clipboard_notice: u64,
    status: String,
    search_input: Entity<InputState>,
    address_input: Entity<InputState>,
    comment_input: Entity<InputState>,
    author_input: Entity<InputState>,
    search: search_panel::SearchState,
    selected_history_event: Option<i64>,
    _subscriptions: Vec<Subscription>,
}

impl Explorer {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        // Bound actions run before capture_key_down. Stop old motion here,
        // before a page key can start a *new* glide. Leave mode retargeting
        // to set_view, which knows whether this is a repeated request.
        let owner = window.window_handle();
        let explorer = cx.weak_entity();
        let navigation_input = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != owner { return; }
            let key = &event.keystroke;
            let _ = explorer.update(cx, |this, cx| {
                crate::ui_smoke::observe(this, true, false, 0);
                if key.modifiers.control && matches!(key.key.as_str(), "1" | "2" | "3") { return; }
                let side = this.active_side();
                this.smooth.cancel_group(side.0);
                if this.motion.interrupt_navigation(side) { cx.notify(); }
            });
        });
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Фильтр · Shift+Enter — везде"));
        let address_input = cx.new(|cx| InputState::new(window, cx).placeholder("Путь к папке"));
        let comment_input = cx.new(|cx| InputState::new(window, cx).placeholder("Что изменено…"));
        let author_input = cx.new(|cx| InputState::new(window, cx).placeholder("Кто изменил (необязательно)…"));
        let comment_subscription = cx.subscribe_in(&comment_input, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) { this.save_feed_comment(cx); }
        });
        let rename_input = cx.new(|cx| InputState::new(window, cx).placeholder("Новое имя"));
        let bulk_template_input = cx.new(|cx| InputState::new(window, cx).placeholder("{stem} ({n}){ext}"));
        let bulk_subscription = cx.subscribe_in(&bulk_template_input, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) { this.schedule_bulk_preview(cx); }
        });
        let folder_input = cx.new(|cx| InputState::new(window, cx).placeholder("Имя папки"));
        let version_input = cx.new(|cx| InputState::new(window, cx).placeholder("_изм{N}; _rev{A}; _{дата}"));
        let version_subscription = cx.subscribe_in(&version_input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) { this.save_version_rules(window, cx); }
        });
        let workspace_input = cx.new(|cx| InputState::new(window, cx).placeholder("Например: Проект «Мост»"));
        let workspace_subscription = cx.subscribe_in(&workspace_input, window, |this, _, event: &InputEvent, window, cx| {
            if !this.saving_workspace { return; }
            match event {
                InputEvent::PressEnter { .. } => this.save_named_workspace(window,cx),
                InputEvent::Change => { if this.project_error.take().is_some() { cx.notify(); } }
                _ => {}
            }
        });
        let address_subscription = cx.subscribe_in(&address_input, window, |this, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::PressEnter { .. } => {
                    if !this.open_address(cx) { return; }
                    this.address_editing = None;
                    let handle = this.focus_handle.clone();
                    window.focus(&handle, cx);
                }
                InputEvent::Blur => {
                    this.address_editing = None;
                    cx.notify();
                }
                _ => {}
            }
        });
        let rename_subscription = cx.subscribe_in(&rename_input, window, |this, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::PressEnter { .. } if this.renaming.is_some() => this.commit_rename(window,cx),
                InputEvent::Change => {
                    if let Some(issue) = this.renaming.as_mut().and_then(|edit|edit.issue.take()) {
                        if this.status == issue { this.status.clear(); }
                        cx.notify();
                    }
                }
                // Clicking elsewhere ends in-place renaming without changes.
                InputEvent::Blur if window.is_window_active() && this.renaming.is_some() => {
                    this.renaming = None;
                    cx.notify();
                }
                _ => {}
            }
        });
        let folder_subscription = cx.subscribe_in(&folder_input, window, |this, _, event: &InputEvent, _, cx| {
            if !this.creating_folder || this.creation_pending { return; }
            match event {
                InputEvent::PressEnter { .. } => this.create_folder(cx),
                InputEvent::Change => { if this.creation_error.take().is_some() { cx.notify(); } }
                _ => {}
            }
        });
        // Typing filters the current folder instantly; Enter searches the
        // indexed subfolders as well.
        let search_subscription = cx.subscribe_in(&search_input, window, |this, input, event: &InputEvent, _, cx| {
            match event {
                InputEvent::Change => {
                    this.search.query = input.read(cx).value().to_string();
                    // Ctrl+F's search leaves the folder behind unfiltered.
                    this.filter = if this.search_mode { String::new() } else { this.search.query.trim().to_lowercase() };
                    if this.search.query.trim().is_empty() && this.search.active {
                        this.dismiss_search(cx);
                    } else if this.search.active {
                        this.schedule_search(cx);
                    } else if !this.search_mode {
                        this.select_first_match(cx);
                    }
                    cx.notify();
                }
                _ => {}
            }
        });
        let operation_journal = OperationJournal::open(OperationJournal::default_path())
            .ok().map(Arc::new);
        let operation_status = match operation_journal.as_ref() {
            Some(journal) => match journal.unresolved(100) {
                Ok(pending) if !pending.is_empty() => format!(
                    "Внимание: незавершённых операций с файлами: {}. Проверьте затронутые пути, повтор не выполнялся.",
                    pending.len()
                ),
                // Nothing to report: an idle status bar stays quiet.
                Ok(_) => String::new(),
                Err(error) => format!("Диагностика операций недоступна: {error}"),
            },
            None => "Журнал операций недоступен: изменение файлов отключено".into(),
        };
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let (workspaces,prefs,prefs_error)=WorkspaceStore::open_with_preferences(WorkspaceStore::default_path());
        let prefs_error=prefs_error.map(|error|format!("Настройки не прочитаны: {error}"));
        let mut workspaces = workspaces;
        // Claim the requested layout only after GPUI created the actual window.
        let mut args = std::env::args_os().skip(1);
        let mode = args.next();
        let restored = if mode.as_deref() == Some(std::ffi::OsStr::new("--resume-window")) {
            let key = args.next().unwrap_or_default();
            match workspaces.as_mut().map(|s| s.take_restart(&key.to_string_lossy())).transpose() {
                Ok(Some(Some(window))) => Ok(Some(Some(window))),
                Ok(Some(None)) => { window.remove_window(); Ok(None) }
                Ok(None) => Err(std::io::Error::other("База окон недоступна")),
                Err(error) => Err(error),
            }
        } else if mode.as_deref() == Some(std::ffi::OsStr::new("--reopen-window")) {
            let id = args.next().and_then(|s|s.to_str()?.parse::<i64>().ok()).unwrap_or(0);
            match workspaces.as_mut().map(|store|store.take_closed_window(id)).transpose() {
                Ok(Some(Some(window))) => Ok(Some(Some(window))),
                // Two fast invocations can refer to the same snapshot. Only
                // the successful claimant should leave a window on screen.
                Ok(Some(None)) => { window.remove_window(); Ok(None) }
                Ok(None) => Err(std::io::Error::other("История окон недоступна")),
                Err(error) => Err(error),
            }
        } else { workspaces.as_ref().map(WorkspaceStore::load_session).transpose() };
        let browser = restored.as_ref().ok().and_then(|r|r.clone().flatten()).unwrap_or_else(||
            Workspace::new(home).or_else(|_| Workspace::new(".")).expect("No starting directory"));
        let session_restore_error = restored.err().map(|e|e.to_string());
        let prefs_error = session_restore_error.as_ref().map(|e|format!("Проект не восстановлен: {e}")).or(prefs_error);
        let favorites = workspaces.as_ref().and_then(|s|s.favorites().ok()).unwrap_or_default();
        let stack_versions = workspaces.as_ref().and_then(|store| store.value(STACK_VERSIONS).ok().flatten())
            .is_none_or(|flag| flag != "0");
        let favorite_stars = workspaces.as_ref().and_then(|store| store.value(FAVORITE_STARS).ok().flatten())
            .is_none_or(|flag| flag != "0");
        let history_recording = workspaces.as_ref().and_then(|store| store.history_recording_enabled().ok()).unwrap_or(true);
        let system_icons = workspaces.as_ref().and_then(|store| store.value(icons::ENABLED_KEY).ok().flatten())
            .is_none_or(|flag| flag != "0");
        let search_depth = workspaces.as_ref().and_then(|store| store.value(search_panel::DEPTH_KEY).ok().flatten())
            .and_then(|text| text.parse().ok()).filter(|depth| *depth < search_panel::DEPTHS.len()).unwrap_or(0);
        theme::set_light(prefs.light);
        let accent = |key| workspaces.as_ref().and_then(|store| store.value(key).ok().flatten())
            .map(|value| theme::accent_scheme(&value)).unwrap_or(0);
        theme::set_accents(accent(theme::ACCENT_DARK_KEY), accent(theme::ACCENT_LIGHT_KEY));
        Theme::change(if prefs.light { ThemeMode::Light } else { ThemeMode::Dark },Some(window),cx);
        view::apply_component_theme(cx);
        Self {
            interface_focus_pending:false,marquee:None,palette:None,settings:None,
            browser,
            selected: None,
            keyboard_row_hint: None,
            inspector: Default::default(),
            document_preview: None,
            preview_launch_busy: false,
            preview_launch_generation: 0,
            zone: DropZone::default(),
            transfers: Default::default(),
            context_menu: None,
            cards: project_card::ProjectCards::new(window, cx),
            registry: inbox::Registry { due: true, ..Default::default() },
            hwnd: None,
            right_drag: None, file_drag: false, drag_paths: Default::default(), spring: None, spring_generation: 0, drag_target: Default::default(), edge_scroll: Default::default(), smooth: Default::default(), motion: Default::default(), dragging_out: false, about_open: false, updates: updates::Updates::load(workspaces.as_ref()), icons: icons::Icons::new(system_icons), feed: feed::Feed::new(), labels: labels::LabelState::open(),
            menu_serial: 0,
            focus_handle,
            places: projects::arrange_places(&places::user_places(),
                workspaces.as_ref().and_then(|store| store.value(projects::PLACES).ok().flatten()).as_deref()),
            all_places: places::user_places(),
            sizes: Default::default(),
            collapsed: workspaces.as_ref().and_then(|store| store.value(projects::COLLAPSED).ok().flatten())
                .map(|text| text.lines().filter(|l| !l.is_empty()).map(str::to_owned).collect()).unwrap_or_default(),
            quick_look: None,
            comparison: None,
            recent: workspaces.as_ref().and_then(|store| store.value(projects::RECENT).ok().flatten())
                .map(|text| projects::recent_folders(text.lines().map(std::path::Path::new))).unwrap_or_default(),
            stays: jump::Stays::new(workspaces.as_ref().and_then(|store| store.value(projects::VISITS).ok().flatten())
                .map(|text| filemanager_core::jump::Visits::parse(&text)).unwrap_or_default()),
            kinds: kind_filter::KindFilters::load(workspaces.as_ref().and_then(|store| store.value(kind_filter::CUSTOM_KEY).ok().flatten()).as_deref()),
            drives: places::drives(),
            network: Default::default(),
            drive_names: HashMap::new(),
            drive_generation: 0,
            drive_space: HashMap::new(),
            sorts: HashMap::new(),
            manual_orders: Self::load_manual_orders(workspaces.as_ref()),
            manual_drag: Default::default(),
            show_hidden: prefs.show_hidden,
            show_sidebar: prefs.show_sidebar,
            show_inspector: prefs.show_inspector,
            folder_views: HashMap::new(),
            filter_index: None,
            scroll_handles: HashMap::new(),
            address_editing: None,
            filter_open: false,
            search_mode: false,
            marked: Default::default(),
            anchor: None,
            filter: String::new(),
            clear_filter: false,
            workspace_names: Vec::new(),
            workspace_input,
            saving_workspace: false,
            pane_width: 800.,
            pane_measured_widths: HashMap::new(),
            column_scroll_handles: Default::default(),
            list_scroll_handles: Default::default(),
            column_reveal_keys: HashMap::new(),
            history_column_offset: HashMap::new(),
            column_width: workspaces.as_ref().and_then(|store| store.value(COLUMN_WIDTH).ok().flatten())
                .and_then(|text| text.parse::<f32>().ok()).filter(|width| width.is_finite())
                .map_or(crate::layout::COLUMN_DEFAULT, |width| width.clamp(crate::layout::COLUMN_MIN, crate::layout::COLUMN_MAX)),
            column_resize: None,
            name_tips: Default::default(),
            list_widths: workspaces.as_ref().and_then(|store| store.value(LIST_WIDTHS).ok().flatten())
                .and_then(|text| layout::parse_list_widths(&text)).unwrap_or(layout::LIST_DEFAULT),
            pane_list_widths: HashMap::new(),
            last_click: None,
            blank_click: None,
            open_stacks: HashSet::new(), stacks_rev: 0, stack_versions, favorite_stars,
            list_resize: None,
            tab_wheel: None,
            tab_scroll: HashMap::new(),
            tab_reveal: HashMap::new(),
            dock_hover: None,
            expanded_pane: None,
            pane_bounds: HashMap::new(),
            select_first_when_loaded: false,
            rename_input, folder_input,
            bulk_template_input, bulk_rename: None, bulk_rename_errors: Arc::default(), bulk_rename_generation: 0,
            renaming: None,
            creating_folder: false,
            creation_pending: false,
            creation_error: None,
            creating_file: false,
            creation_parent: None,
            creation_template: None,
            shell_new_types: None,
            shell_new_loading: false,
            version_editing: None,
            version_input,
            version_templates: String::new(),
            version_builtin: true,
            thumbs: Default::default(),
            system_theme: false,
            compact_panels: false,
            window_material: Default::default(),
            system_light: false,
            light_preference: false,
            thumb_columns: HashMap::new(),
            undo_stack: Vec::new(),
            dirs: Default::default(),
            tour: workspaces.as_ref().and_then(|store| store.flag(TOUR_SEEN).ok()).is_some_and(|seen| !seen).then_some(0),
            workspaces, favorites, saved_layout: String::new(), versions_expanded: false, project_error: None, project_to_delete: None, close_error: None, session_restore_error,
            journal: None,
            operation_journal,
            operation_review: false,
            operation_review_epoch: 0,
            operation_alerts: None,
            watcher: None, live_watch_started: false, live_watch_error: None,
            watched_root: None, history_paused: !history_recording, history_recording: Arc::new(std::sync::Mutex::new(history_recording)), unwatched_folders: Default::default(), confirm_recycle: None,
            cut: Default::default(),
            paste_preparing: Default::default(),
            stage_preparing: Default::default(),
            retry_preparing: Default::default(),
            drop_preparing: Vec::new(),
            clipboard_notice: 0,
            status: prefs_error.unwrap_or_else(|| {
                // The last run ended on an error: said once, with where the log is.
                match filemanager_core::guard::take_pending(&filemanager_core::path_utils::app_data_dir()) {
                    Some(crash) => format!("Прошлый сеанс закрылся из-за ошибки ({}). Подробности: crash.log в папке профиля",
                        crash.split(" · ").nth(2).unwrap_or("без описания")),
                    None => operation_status,
                }
            }),
            search_input, address_input, comment_input, author_input,
            search: search_panel::SearchState {
                depth: search_depth,
                ..Default::default()
            },
            selected_history_event: None,
            _subscriptions: vec![
                // Alt+Tab while dragging files: Explorer's drag goes on into
                // the program brought forward, so ours does too.
                cx.observe_window_activation(window, |this, window, cx| {
                    if !window.is_window_active() {
                        this.smooth.clear();
                        if this.motion.interrupt_navigation(this.active_side()) { cx.notify(); }
                        this.drag_out_on_deactivate(window, cx);
                        // A button released in another application will not
                        // necessarily deliver a matching mouse-up here.
                        if this.file_drag || this.right_drag.is_some() || this.dock_hover.is_some()
                            || this.motion.tab_reorder.target.is_some() {
                            cx.stop_active_drag(window);
                            this.clear_file_drag();
                            this.right_drag = None;
                            this.dock_hover = None;
                            this.motion.tab_reorder.clear();
                            cx.notify();
                        }
                    } else if this.renaming.is_some() && !this.rename_input.focus_handle(cx).is_focused(window) {
                        let handle = this.rename_input.focus_handle(cx);
                        window.focus(&handle, cx);
                    }
                }),
                navigation_input, search_subscription, address_subscription, rename_subscription, folder_subscription, version_subscription,
                workspace_subscription,
                bulk_subscription,
                comment_subscription,
            ],
        }
    }

    /// Keep the journal up to date even when the preview is hidden.
    /// A request number prevents a slow response for a previously selected
    /// file from overwriting the active inspector.
    fn load_selected_details(&mut self, cx: &mut Context<Self>) {
        let visible = self.show_inspector && !self.operation_review && self.marked.len() <= 1 && !self.search.active;
        if self.inspector.details_visible != visible || self.inspector.include_hidden != self.show_hidden {
            self.inspector.include_hidden = self.show_hidden;
            self.inspector.details_visible = visible;
            self.inspector.dirty = true;
            self.inspector.loading = false;
        }
        if !self.inspector.refresh_selection(self.selected.clone()) {
            self.refresh_version_list(cx);
            return;
        }
        // Thumbnail and metadata use separate bounded worker slots; slow
        // version enumeration should not delay an available preview.
        self.load_selected_thumbnail(cx);
        self.start_selected_details(cx);
    }

    fn start_selected_details(&mut self,cx:&mut Context<Self>) {
        let Some((request,path))=self.inspector.next_details_request() else {return;};
        let history_journal = self.journal.clone();
        let observe_history = self.watched_root.is_some();
        let selected_path = path.clone();
        let visible = self.inspector.details_visible;
        let show_hidden = self.show_hidden;
        let task = cx.background_spawn(async move {
            // Inside an archive there is nothing on disk to read or record.
            if filemanager_core::archive::is_inside(&path) {
                return (Some(("archive".to_owned(), String::new())), Ok(()), None);
            }
            // Expensive network paths and a busy SQLite database may take
            // seconds. Neither can hold up GPUI painting or scrolling.
            let history = if let Some(journal) = history_journal.filter(|_| observe_history) {
                journal.observe(&path).map(|_| ())
            } else { Ok(()) };
            if !visible { return (None, history, None); }
            let preview = match search::preview(&path, 4096) {
                Ok(result) => Some((result.kind.to_owned(), result.description)),
                Err(error) => Some(("Файл недоступен".into(), format!("{}: {error}", path.display()))),
            };
            let directory = preview.as_ref().is_some_and(|(kind,_)| kind == "folder");
            let brief = if directory && !filemanager_core::path_utils::is_network_path(&path) {
                browser::inspector_sample(&path).ok().map(|list| inspector::FolderBrief::from_listing(list, show_hidden))
            } else { None };
            (preview, history, brief)
        });
        cx.spawn(async move |weak, cx| {
            let (preview, history, brief) = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.inspector.details_busy = false;
                if this.inspector.request != request || this.selected.as_ref() != Some(&selected_path) {
                    // A selection change may not have rendered yet. Prepare it
                    // if needed, otherwise reuse B's existing generation/image.
                    this.load_selected_details(cx);
                    this.start_selected_details(cx);
                    cx.notify();
                    return;
                }
                this.inspector.preview = preview;
                this.inspector.folder = brief;
                if show_hidden != this.show_hidden { this.inspector.dirty = true; }
                this.load_selected_thumbnail(cx);
                match history {
                    Ok(()) => {},
                    // One unreadable file is not a lasting fault of the journal.
                    Err(error) => this.status = format!("История этого файла недоступна: {error}"),
                }
                this.inspector.loading = false;
                cx.notify();
            });
        }).detach();
    }

    /// Esc, the close button, or an empty query return to the original view.
    /// Folder watches were suspended during search, so recheck saved paths.
    /// Following a hit or changing tabs uses its own navigation instead.
    fn dismiss_search(&mut self, cx: &mut Context<Self>) {
        let restore = self.search.active && self.browser.active_pane().pending_view().is_some();
        self.close_search();
        if restore { self.refresh_activated_tab(cx); }
    }

    fn close_search(&mut self) {
        self.stop_search();
        self.search.generation = self.search.generation.wrapping_add(1);
        self.search.active = false;
        self.search.busy = false;
        self.search.root = None;
        self.search.clear_results();
    }

    fn add_tab(&mut self, cx: &mut Context<Self>) {
        self.network.invalidate_open();
        // The new tab is shown: a project card over the pane gives way.
        self.leave_project_card(self.browser.active, cx);
        self.remember_navigation_view();
        self.history_column_offset.clear();
        let path = self.browser.active().active().path.clone();
        match self.browser.new_tab(self.browser.active, path) {
            Ok(_) => self.motion.tab_opened(self.browser.active, self.browser.active_group().active_tab),
            Err(e) => { self.status = e.to_string(); cx.notify(); return; }
        }
        let folder=self.pane_path(self.active_side());
        if filemanager_core::path_utils::is_network_path(&folder) { self.load_directory(folder,true,cx); }
        self.initialize_new_tab_view();
        cx.notify();
    }

    /// A flash drive or card plugged in (or pulled out) after start shows
    /// in «Диски» within a couple of seconds.
    fn start_drive_watch(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |weak, cx| loop {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let drives = cx.background_spawn(async { places::drives() }).await;
            let alive = weak.update(cx, |this, cx| {
                let same = this.drives.len() == drives.len()
                    && this.drives.iter().zip(&drives).all(|(a, b)| a.path == b.path && a.kind == b.kind);
                if !same {
                    this.drives = drives;
                    this.load_drive_space(cx);
                    cx.notify();
                }
            }).is_ok();
            if !alive { break; }
        }).detach();
    }

    /// Probe local media off-thread. Network names come from the local registry only.
    fn load_drive_space(&mut self, cx: &mut Context<Self>) {
        self.drive_generation += 1;
        let generation = self.drive_generation;
        self.drive_names.clear();
        self.transfers.rotating.clear();
        self.drive_space.clear();
        for drive in self.drives.clone() {
            let task = cx.background_spawn(async move {
                let network = drive.kind == places::PlaceKind::NetworkDrive;
                let space = if network { None } else { places::disk_space(&drive.path) };
                // Skip empty removable media.
                let name = if network || space.is_some() { places::drive_name(&drive) } else { None };
                let disk = if !network && space.is_some() { places::rotating_disk(&drive.path) } else { None };
                (drive.path, space, name, disk)
            });
            cx.spawn(async move |weak, cx| {
                let (path, space, name, disk) = task.await;
                let _ = weak.update(cx, |this, cx| {
                    if generation != this.drive_generation { return; }
                    if let Some(id) = disk && let Some(letter) = path.to_str().and_then(|p|p.as_bytes().first()) {
                        this.transfers.rotating.insert(letter.to_ascii_lowercase(), id);
                    }
                    if let Some(space) = space { this.drive_space.insert(path.clone(), space); }
                    if let Some(name) = name { this.drive_names.insert(path, name); }
                    cx.notify();
                });
            }).detach();
        }
    }

    fn stage_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        if self.stage_preparing.is_some() {
            self.status = "Идёт добавление файлов · Esc отменить".into();
        } else if paths.len() <= 16 && !paths.iter().any(|p| filemanager_core::path_utils::is_network_path(p)) {
            self.finish_staging(DropZone::prepare_staging(paths, || false));
        } else {
            self.status = "Добавление файлов для переноса · Esc отменить".into();
            let request = self.stage_preparing.named((), &self.status);
            let worker = request.clone();
            let paths = paths.to_vec();
            let task = cx.background_spawn(async move {
                DropZone::prepare_staging(&paths, || worker.strong_count() == 0)
            });
            cx.spawn(async move |weak,cx| {
                let result = task.await;
                let _ = weak.update(cx, |this,cx| {
                    if this.stage_preparing.finish(&request).is_none() { return; }
                    this.finish_staging(result);
                    cx.notify();
                });
            }).detach();
        }
        cx.notify();
    }

    fn finish_staging(&mut self, result: Option<(DropZone, Option<(PathBuf, std::io::Error)>)>) {
        let Some((zone, error)) = result else {
            self.status = "Файлы недоступны. Для распаковки из архива перетащите их прямо в папку".into();
            return;
        };
        self.zone.restore(zone);
        self.status = match error {
            Some((path, error)) => format!("Не всё добавлено для переноса: {}: {error}", browser::display_name(&path)),
            None => format!("Для переноса: {}", self.zone.items().len()),
        };
    }

    fn clear_staging(&mut self) {
        self.stage_preparing.cancel();
        self.zone.clear();
    }

    fn background_tab(&mut self, side: GroupId, path: &std::path::Path, cx: &mut Context<Self>) {
        if self.interface_modal() || self.renaming.is_some() || self.file_drag { return; }
        match self.browser.background_tab(side,path) {
            Ok(index) => {
                self.motion.tab_opened(side,index);
                self.status = format!("В фоновой вкладке · {}",browser::display_name(path));
            }
            Err(e) => self.status = format!("Не удалось открыть вкладку: {e}"),
        }
        cx.notify();
    }

    fn open_in_new_tab(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        self.network.invalidate_open();
        self.leave_project_card(self.browser.active, cx);
        self.remember_navigation_view();
        self.history_column_offset.clear();
        match self.browser.new_tab(self.browser.active, path) {
            Ok(_) => self.motion.tab_opened(self.browser.active, self.browser.active_group().active_tab),
            Err(error) => { self.status = format!("Не удалось открыть вкладку: {error}"); cx.notify(); return; }
        }
        let folder=self.pane_path(self.active_side());
        if filemanager_core::path_utils::is_network_path(&folder) { self.load_directory(folder,true,cx); }
        self.initialize_new_tab_view();
        cx.notify();
    }

    fn open_in_other_pane(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        let active = self.browser.active;
        self.remember_navigation_view();
        let other = match self.browser.other_group(active) {
            Some(id) => id,
            None => match self.browser.split(active, if self.pane_width<480. {Edge::Bottom} else {Edge::Right}, None) {
                Ok(id) => { self.request_navigation_restore(); id }, Err(error) => { self.status=error.to_string(); cx.notify(); return; }
            },
        };
        self.navigate_side(other, path, None, cx);
    }

    fn close_other_tabs(&mut self, keep: usize, cx: &mut Context<Self>) {
        let group = self.browser.active_group();
        if keep >= group.tabs.len() { return; }
        let switching = group.active_tab != keep;
        if switching { self.remember_navigation_view(); }
        self.browser.close_other_tabs(self.browser.active, keep);
        if switching {
            self.request_navigation_restore();
            self.refresh_activated_tab(cx);
        }
        self.context_menu = None;
        cx.notify();
    }

    fn report_creation_problem(&mut self, message: String, cx: &mut Context<Self>) {
        if self.creating_folder {
            self.creation_error = Some(messages::localize(&message));
            self.interface_focus_pending = true;
        } else {
            // A submitted request can be hidden while the filesystem responds.
            self.status = messages::localize(&message);
        }
        cx.notify();
    }

    fn create_folder(&mut self, cx: &mut Context<Self>) {
        if !self.creating_folder || self.creation_pending { return; }
        if self.transfers.edit_busy() {
            self.report_creation_problem("Дождитесь завершения текущей операции".into(),cx);
            return;
        }
        let file = self.creating_file;
        let what = if file { "файл" } else { "папку" };
        let name = self.folder_input.read(cx).value().to_string();
        if let Err(error) = filemanager_core::operations::validate_leaf_name(name.trim()) {
            self.report_creation_problem(if name.trim().is_empty() { "Введите имя".into() } else { error.to_string() },cx);
            return;
        }
        let parent = self.creation_parent.clone().unwrap_or_else(|| self.pane_path(self.active_side()));
        let destination = parent.join(name.trim());
        if self.transfers.deletion_conflicts(std::slice::from_ref(&destination)) {
            self.report_creation_problem("Этот путь занят передачей. Выберите другое имя или папку".into(), cx);
            return;
        }
        let template = self.creation_template.clone();
        let origin = (self.browser.active_tab().id(), self.selected.clone(), self.marked.drag_snapshot());
        let action = if file { Action::CreateFile } else { Action::CreateFolder };
        self.transfers.busy = true;
        let Some(audit) = self.transfers.parallel.clone().or_else(|| self.operation_journal.clone()) else {
            self.transfers.busy = false;
            self.start_queued(cx);
            self.report_creation_problem("Операция отклонена: журнал SQLite недоступен".into(),cx);
            return;
        };
        self.creation_error = None;
        self.creation_pending = true;
        cx.notify();
        let task = cx.background_spawn(async move {
            let plan = if let Some(template) = template {
                Plan::prepare_new_document(&parent, &destination, template.bytes()?)?
            } else { Plan::prepare(action, &parent, Some(&destination))? };
            let mut queue = OperationQueue::default();
            queue.submit(plan);
            queue.run_all_audited(&CopyControl::default(), &audit).remove(0).1
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.transfers.busy = false;
                this.creation_pending = false;
                this.start_queued(cx);
                match result {
                    Ok(receipt) => {
                        if this.creating_folder { this.interface_focus_pending = true; }
                        this.creating_folder = false;
                        this.creation_parent = None;
                        this.creation_template = None;
                        if let Some(ref dest) = receipt.destination {
                            this.refresh_parent_of(dest, cx);
                        }
                        this.status = if file { "Файл создан" } else { "Папка создана" }.into();
                        this.motion.flash(receipt.destination.clone());
                        if let Some(dest) = receipt.destination.clone() {
                            let label = format!("создание {} «{}»", if file { "файла" } else { "папки" }, browser::display_name(&dest));
                            this.push_undo(vec![receipt.clone()], label);
                        }
                        let selected = normalized(receipt.destination);
                        if this.browser.active_tab().id() == origin.0 && !this.search.active
                            && this.selected == origin.1 && *origin.2 == *this.marked
                            && selected.as_ref().and_then(|p| p.parent()) == Some(this.pane_path(this.active_side()).as_path()) {
                            this.selected = selected;
                            this.marked.clear();
                            this.anchor = this.selected.clone();
                        }
                    }
                    Err(error) => this.report_creation_problem(if error.kind() == std::io::ErrorKind::AlreadyExists {
                        "Файл или папка с таким именем уже существует. Выберите другое имя.".into()
                    } else { format!("Не удалось создать {what}: {error}") },cx),
                }
                cx.notify();
            });
        }).detach();
    }

    fn rename_pending(&self) -> bool {
        self.renaming.as_ref().is_some_and(|edit| edit.submitted)
    }

    // PressEnter is delivered after the current UI update. A different
    // selection must never inherit an editor or its queued confirmation.
    fn dismiss_stale_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = &self.renaming else { return };
        if self.browser.active_tab().id() == edit.tab && !self.search.active
            && self.selected.as_ref() == Some(&edit.source.path)
            && (self.marked.is_empty() || (self.marked.len() == 1 && self.marked.contains(&edit.source.path))) { return; }
        self.renaming = None;
        if self.rename_input.focus_handle(cx).is_focused(window) {
            window.focus(&self.focus_handle,cx);
        }
    }

    fn listed_sources(&self, paths: &[PathBuf]) -> Option<Vec<browser::Entry>> {
        // Keep display order for {n}. Scan each cached listing at most once;
        // never read the filesystem or keep a whole large listing alive here.
        let mut wanted: HashMap<_,_> = paths.iter().enumerate().map(|(i,p)|(p,i)).collect();
        let mut entries = vec![None; paths.len()];
        let folders: HashSet<_> = paths.iter().filter_map(|path| path.parent()).collect();
        for folder in folders {
            let Some(listing) = self.dirs.cache.get(folder) else { continue };
            for entry in &listing.entries {
                if let Some(i) = wanted.remove(&entry.path) {
                    entries[i] = Some(entry.clone());
                    if wanted.is_empty() { break; }
                }
            }
        }
        entries.into_iter().collect()
    }

    fn begin_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.transfers.edit_busy() {
            self.status = "Дождитесь завершения текущей операции".into();
            cx.notify();
            return;
        }
        if self.selection().len() > 1 { self.begin_bulk_rename(window, cx); return; }
        self.context_menu = None;
        let Some(path) = &self.selected else {
            self.status = "Сначала выберите файл или папку".into();
            cx.notify();
            return;
        };
        let current = browser::display_name(path);
        // As Explorer: a file's name is selected without its extension.
        let Some(source) = self.dirs.cache.get(path.parent().unwrap_or(path))
            .and_then(|listing| listing.entries.iter().find(|e| &e.path == path)).cloned() else {
            self.status = "Элемент не найден в списке. Обновите папку.".into();
            cx.notify();
            return;
        };
        if source.origin.is_none() {
            self.status = archives::READ_ONLY.into();
            cx.notify();
            return;
        }
        let stem = current.rfind('.').filter(|dot| !source.is_directory && *dot > 0);
        self.rename_input.update(cx, |input, cx| {
            input.set_value(current.clone(), window, cx);
            match stem {
                Some(dot) => input.set_selected_range(0..dot, cx),
                None => input.select_all(window, cx),
            }
        });
        self.renaming = Some(InlineRename { tab:self.browser.active_tab().id(), source, submitted:false, issue:None });
        let focus = self.rename_input.focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn show_rename_issue(&mut self, message: &str) {
        self.status = messages::localize(message);
        if let Some(edit) = &mut self.renaming { edit.issue = Some(self.status.clone()); }
    }

    fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_stale_rename(window,cx);
        let Some(edit) = &self.renaming else { cx.notify(); return };
        if edit.submitted { return; }
        if self.transfers.edit_busy() {
            self.status = "Дождитесь завершения текущей операции".into();
            cx.notify();
            return;
        }
        let listed = edit.source.clone();
        let source = listed.path.clone();
        let origin = edit.tab;
        let name = self.rename_input.read(cx).value().to_string();
        // Accept the original spelling without creating a job or consuming
        // an undo slot. Case-only renames must still reach Windows.
        if source.file_name().and_then(|part| part.to_str()) == Some(name.as_str()) {
            self.renaming = None;
            self.status.clear();
            window.focus(&self.focus_handle,cx);
            cx.notify();
            return;
        }
        let name = name.trim();
        if let Err(error) = filemanager_core::operations::validate_leaf_name(name) {
            self.show_rename_issue(&error.to_string());
            cx.notify();
            return;
        }
        let dest = source.with_file_name(name);
        if self.transfers.deletion_conflicts(&[source.clone(), dest.clone()]) {
            self.show_rename_issue("Исходный или новый путь занят передачей");
            cx.notify();
            return;
        }
        let Some(audit) = self.transfers.parallel.clone().or_else(|| self.operation_journal.clone()) else {
            self.show_rename_issue("Операция отклонена: журнал SQLite недоступен");
            cx.notify();
            return;
        };
        self.transfers.busy = true;
        self.status = "Переименование…".into();
        if let Some(edit) = &mut self.renaming { edit.submitted = true; edit.issue = None; }
        cx.notify();
        let task = cx.background_spawn(async move {
            // Includes metadata and canonicalization; the source may be on SMB.
            let Some(plan) = Plan::prepare_listed_rename(&listed, &dest)? else { return Ok(None) };
            let mut queue = OperationQueue::default();
            queue.submit(plan);
            queue.run_all_audited(&CopyControl::default(), &audit).remove(0).1.map(Some)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.transfers.busy = false;
                this.start_queued(cx);
                let pending = this.rename_pending();
                if pending {
                    if result.is_ok() {
                        this.renaming = None;
                        this.interface_focus_pending = true;
                    } else if let Some(edit) = &mut this.renaming {
                        edit.submitted = false;
                    }
                }
                match result {
                    Ok(None) => {
                        this.refresh_parent_of(&source,cx);
                        if pending && this.browser.active_tab().id()==origin && !this.search.active
                            && this.selected.as_ref()==Some(&source) && this.marked.len()<=1 {
                            this.selected=None;
                            this.marked.clear();
                            this.anchor=None;
                        }
                        this.status = "Элемент изменился. Переименование отменено, выберите его заново.".into();
                    }
                    Ok(Some(receipt)) => {
                        // A rename has one parent, hence a single refresh. A
                        // watcher echo must not repeat the relocation.
                        this.refresh_parent_of(&receipt.source, cx);
                        if let Some(dest) = normalized(receipt.destination.clone()) {
                            this.motion.renamed = Some((source.clone(), dest.clone()));
                            if this.browser.active_tab().id() == origin && !this.search.active
                                && this.selected.as_ref() == Some(&source) && this.marked.len() <= 1
                                && source.parent() == Some(this.pane_path(this.active_side()).as_path()) {
                                this.selected = Some(dest.clone());
                                this.anchor = Some(dest);
                                this.marked.clear();
                            }
                        }
                        this.motion.flash(receipt.destination.clone());
                        let label = format!("переименование «{}»", browser::display_name(&receipt.source));
                        this.status = "Переименовано. Ctrl+Z — отменить.".into();
                        this.push_undo(vec![receipt], label);
                    }
                    Err(error) => {
                        if pending {
                            // The name is already in the editor. Lead with
                            // the reason, not a clipped copy of the path.
                            this.show_rename_issue(&error.to_string());
                        } else {
                            this.status = messages::localize(&format!("Переименование «{}» отклонено: {error}",browser::display_name(&source)));
                        }
                        this.motion.flash_as(motion::Flash::Failed, [source]);
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    fn push_undo(&mut self, receipts: Vec<Receipt>, label: String) {
        self.follow_labels(&receipts, false);
        let total = receipts.len();
        let manual_recycle = receipts.iter().any(|r| r.action == Action::Recycle && !r.can_undo());
        let receipts: Vec<_> = receipts.into_iter().filter(Receipt::can_undo).collect();
        let unavailable = receipts.len() < total;
        if unavailable {
            self.status = self.status.replace(". Ctrl+Z — отменить.", ".").replace(". Ctrl+Z — восстановить.", ".");
            if receipts.is_empty() {
                self.status.push_str(" Безопасная отмена недоступна.");
            } else {
                self.status.push_str(&format!(" Ctrl+Z: можно отменить {} из {total}.",receipts.len()));
            }
            if manual_recycle { self.status.push_str(" Проверьте Корзину Windows вручную."); }
        }
        // Do not silently skip an operation without a safe Undo receipt.
        self.record_undo(Undo { receipts, label, unavailable });
    }

    fn record_undo(&mut self, undo: Undo) {
        self.undo_stack.push(undo);
        if self.undo_stack.len() > UNDO_LIMIT {
            self.undo_stack.remove(0);
        }
    }

    /// Ctrl+Z: reverses the newest action. Moves go back through the
    /// audited queue (refused if anything changed since), copies and new
    /// folders go to the Recycle Bin, deletions come back from it.
    fn undo_last(&mut self, cx: &mut Context<Self>) {
        if self.transfers.copying || self.transfers.busy {
            self.status = "Дождитесь завершения текущей операции".into();
            cx.notify();
            return;
        }
        let Some(undo) = self.undo_stack.pop() else {
            self.status = "Нечего отменять".into();
            cx.notify();
            return;
        };
        if undo.receipts.is_empty() && undo.unavailable {
            self.status = format!("Безопасная отмена недоступна: {}. Проверьте результат вручную.", undo.label);
            self.undo_stack.push(undo);
            cx.notify();
            return;
        }
        let Some(audit) = self.operation_journal.as_ref().cloned() else {
            self.undo_stack.push(undo);
            self.status = "Отмена отклонена: журнал операций недоступен".into();
            cx.notify();
            return;
        };
        self.transfers.busy = true;
        self.status = format!("Отмена: {}…", undo.label);
        let label = undo.label.clone();
        let task = cx.background_spawn(async move {
            let mut touched: Vec<PathBuf> = Vec::new();
            let mut errors: Vec<String> = Vec::new();
            let mut warnings: Vec<String> = Vec::new();
            let queue = OperationQueue::default();
            let mut remaining = Vec::new();
            let mut undone = Vec::new();
            let mut blocked_folders = Vec::<PathBuf>::new();
            for receipt in undo.receipts.iter().rev() {
                // A new object may have taken the original directory name.
                // Never restore children into an unrelated tree on partial undo.
                if blocked_folders.iter().any(|dir| receipt.source.starts_with(dir)) {
                    remaining.push(receipt.clone());
                    continue;
                }
                match queue.undo_completed_audited(receipt, &audit) {
                    Ok(outcome) => {
                        undone.push(receipt.clone());
                        touched.push(receipt.source.clone());
                        touched.extend(receipt.destination.clone());
                        touched.extend(outcome.restored_path);
                        warnings.extend(outcome.warning);
                    }
                    Err(error) => {
                        if receipt.merged_directory() { blocked_folders.push(receipt.source.clone()); }
                        let affected = receipt.destination.as_ref().filter(|_| !receipt.merged_directory())
                            .unwrap_or(&receipt.source);
                        errors.push(format!("{}: {}", filemanager_core::path_utils::normalize_extended_path(affected).display(),
                            messages::localize(&error.to_string())));
                        remaining.push(receipt.clone());
                    }
                }
            }
            // Original order, so another Ctrl+Z retries only failed items,
            // in reverse execution order. Successful items are never replayed.
            remaining.reverse();
            (touched, errors, remaining, warnings, undo.unavailable, undone)
        });
        cx.spawn(async move |weak, cx| {
            let (touched, errors, remaining, warnings, unavailable, undone) = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.transfers.busy = false;
                this.start_queued(cx);
                this.follow_labels(&undone, true);
                let removed = |path: &std::path::Path| undone.iter().any(|receipt| {
                    !receipt.merged_directory() && matches!(receipt.action, Action::Copy | Action::Move | Action::Rename | Action::CreateFile | Action::CreateFolder)
                        && receipt.destination.as_ref().is_some_and(|destination|
                            filemanager_core::path_utils::same_path(path, destination)
                            || filemanager_core::path_utils::is_inside(path, destination))
                });
                if this.selected.as_deref().is_some_and(&removed) { this.selected = None; this.selected_history_event = None; }
                if this.anchor.as_deref().is_some_and(&removed) { this.anchor = None; }
                this.marked.retain(|path| !removed(path));
                // What came back (a move or rename undone, a deletion
                // restored) lights up where it is again.
                this.motion.flash(undone.iter()
                    .filter(|receipt| matches!(receipt.action, Action::Move | Action::Rename | Action::Recycle | Action::Delete))
                    .map(|receipt| receipt.source.clone()));
                for path in &touched {
                    this.refresh_parent_of(path, cx);
                }
                if !remaining.is_empty() || unavailable {
                    this.undo_stack.push(Undo { receipts: remaining, label: label.clone(), unavailable });
                }
                this.status = match errors.first() {
                    None if unavailable => format!("Отменено частично: {label}"),
                    None => format!("Отменено: {label}"),
                    Some(error) => format!("Отмена выполнена не полностью ({label}): {error}"),
                };
                if let Some(warning) = warnings.first() {
                    this.status.push_str(&format!(". {warning}"));
                }
                if unavailable {
                    this.status.push_str(". Для части файлов безопасная отмена недоступна — проверьте их вручную.");
                }
                cx.notify();
            });
        }).detach();
    }

    fn recycle(&mut self, cx: &mut Context<Self>) {
        // Request and approval are separate commands. Repeated Delete,
        // including keyboard auto-repeat, must never approve its own prompt.
        if self.confirm_recycle.is_some() { return; }
        if self.transfers.busy {
            self.status = "Дождитесь завершения текущей операции".into();
            cx.notify();
            return;
        }
        let paths = self.selection();
        if paths.is_empty() {
            self.status = "Выберите файл".into();
            cx.notify();
            return;
        }

        if self.transfers.deletion_conflicts(&paths) {
            self.confirm_recycle = None;
            self.status = "Удаление невозможно: эти файлы или папки используются текущей или ожидающей передачей".into();
            cx.notify();
            return;
        }

        let Some(sources) = self.listed_sources(&paths) else {
            self.status = "Список изменился. Обновите папку и выберите элементы заново.".into();
            cx.notify();
            return;
        };
        if sources.iter().any(|entry| entry.origin.is_none()) {
            self.status = archives::READ_ONLY.into();
            cx.notify();
            return;
        }
        let tab = self.browser.active_tab().id();
        let request = Arc::new(());
        let identity = Arc::downgrade(&request);
        self.confirm_recycle = Some(DeleteRequest::Checking { count:sources.len(), request });
        let worker = identity.clone();
        let task = cx.background_spawn(async move { PendingDelete::prepare(tab,sources,worker) });
        cx.spawn(async move |weak,cx| {
            let Some(result) = task.await else { return };
            let _ = weak.update(cx, |this,cx| {
                if !matches!(this.confirm_recycle.as_ref(),
                    Some(DeleteRequest::Checking{request,..}) if identity.ptr_eq(&Arc::downgrade(request)))
                {
                    return;
                }
                this.confirm_recycle = None;
                if this.search.active || this.browser.active_tab().id()!=tab || this.selection()!=paths {
                    this.status = "Выделение изменилось. Удаление отменено.".into();
                } else if this.transfers.busy || this.transfers.deletion_conflicts(&paths) {
                    this.status = "Удаление отменено. Дождитесь завершения передачи.".into();
                } else {
                    match result {
                        Ok(pending) => {
                            this.status = if pending.permanent != 0 {
                                "Подтвердите безвозвратное удаление"
                            } else {
                                "Подтвердите удаление в Корзину"
                            }.into();
                            this.confirm_recycle = Some(DeleteRequest::Confirm(pending));
                        }
                        Err(DeleteIssue::Changed(entry)) => {
                            this.selected = None;
                            this.marked.clear();
                            this.anchor = None;
                            this.refresh_parent_of(&entry.path,cx);
                            this.status = format!("Элемент «{}» изменился. Удаление отменено, выберите заново.",entry.name);
                        }
                        Err(DeleteIssue::Unavailable(message)) => this.status = message,
                    }
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn approve_delete(&mut self, cx: &mut Context<Self>) {
        let Some(DeleteRequest::Confirm(pending)) = self.confirm_recycle.take() else { return };
        if self.search.active || pending.tab != self.browser.active_tab().id()
            || !pending.plans.iter().map(|(path,_)|path).eq(self.selection().iter()) {
            self.status = "Выделение изменилось. Удаление отменено.".into();
            cx.notify();
            return;
        }
        // Keep the original preflight and file stamps, never build a new
        // plan for whatever happens to be under the cursor now.
        self.run_recycle(pending.plans,cx);
    }

    /// Deletes what `plans` name, already confirmed: to the Recycle Bin
    /// where there is one, through the journal, undone with Ctrl+Z.
    pub(crate) fn run_recycle(&mut self, plans: Vec<(PathBuf, Plan)>, cx: &mut Context<Self>) {
        if self.transfers.busy {
            self.status = "Дождитесь завершения текущей операции".into();
            cx.notify();
            return;
        }
        let paths: Vec<_> = plans.iter().map(|(_, plan)| plan.source.clone()).collect();
        if self.transfers.deletion_conflicts(&paths) {
            self.status = "Удаление невозможно: эти файлы или папки используются текущей или ожидающей передачей".into();
            cx.notify();
            return;
        }
        let audit = match self.parallel_transfer_audit() {
            Ok(audit) => audit,
            Err(error) => {
                self.status = format!("Удаление невозможно: {error}");
                cx.notify();
                return;
            }
        };
        self.transfers.busy = true;
        self.status = "Удаление…".into();
        let task = cx.background_spawn(async move {
            let mut queue = OperationQueue::default();
            for (_, plan) in plans {
                queue.submit(plan);
            }
            queue.run_all_audited(&CopyControl::default(), &audit)
        });
        cx.spawn(async move |weak, cx| {
            let results = task.await;
            let _ = weak.update(cx, |this, cx| {
                // Release an otherwise idle session so Undo and other windows
                // can acquire the OS gate after this deletion completes.
                if this.transfers.running.is_empty() { this.transfers.parallel = None; }
                this.transfers.busy = false;
                this.start_queued(cx);
                this.report_deletion(&results,cx);
                // A deleted inbox entry leaves the card at once.
                this.project_card_registry_changed(cx);
                cx.notify();
            });
        }).detach();
    }

    fn report_deletion(&mut self, results: &[(Plan, std::io::Result<Receipt>)], cx: &mut Context<Self>) {
        let mut done = 0;
        let mut deleted = 0;
        let mut first_error = None;
        let mut completed = Vec::new();
        for (plan, result) in results {
            match result {
                Ok(receipt) => {
                    if receipt.action == Action::Delete { deleted += 1; } else { done += 1; }
                    // Even permanent deletion is a completed operation. It
                    // must block Ctrl+Z from crossing into an earlier job.
                    completed.push(receipt.clone());
                    self.refresh_parent_of(&receipt.source, cx);
                }
                Err(error) => {
                    first_error.get_or_insert(format!("{}: {error}", plan.source.display()));
                }
            }
        }
        self.status = match (first_error, deleted) {
            (None, 0) if done == 1 => "Перемещено в Корзину. Ctrl+Z — восстановить.".into(),
            (None, 0) => format!("Перемещено в Корзину: {done}"),
            (None, _) if done == 0 => format!("Удалено безвозвратно: {deleted}"),
            (None, _) => format!("В Корзину: {done}, удалено безвозвратно: {deleted}"),
            (Some(error), 0) => format!("В Корзину: {done}, ошибка: {error}"),
            (Some(error), _) => format!("В Корзину: {done}, удалено безвозвратно: {deleted}, ошибка: {error}"),
        };
        if !completed.is_empty() {
            let label = if completed.len() == 1 {
                format!("удаление «{}»", browser::display_name(&completed[0].source))
            } else {
                format!("удаление ({})", completed.len())
            };
            self.push_undo(completed, label);
        }
    }

    fn configure_live_watch(&self) {
        if let Some(watcher) = &self.watcher {
            let mut folders = if self.search.active { Vec::new() } else { self.visible_directories() };
            // Archives are not folders on disk: nothing to watch there.
            folders.retain(|folder| filemanager_core::archive::split(folder).is_none());
            let journal = self.watched_root.as_ref().and(self.journal.clone());
            watcher.configure(folders, journal);
        }
    }

    fn ensure_live_watch(&mut self, cx: &mut Context<Self>) {
        if self.live_watch_started {
            self.configure_live_watch();
            return;
        }
        self.live_watch_started = true;
        // SQLite startup and notify registration both happen off the UI.
        let recording = self.history_recording.clone();
        let journal_task = cx.background_spawn(async move { Journal::open_with_recording(Journal::default_path(), recording).map(Arc::new) });
        cx.spawn(async move |weak, cx| {
            let result = journal_task.await;
            let _ = weak.update(cx, |this, cx| {
                match result {
                    Ok(journal) => {
                        if let Some(saved) = journal.recovered_from() {
                            this.status = format!("История создана заново. Прежняя база: {}", saved.display());
                        }
                        this.journal = Some(journal);
                        this.inspector.dirty = true;
                        // Honour the saved recording preference at startup.
                        if !this.history_paused && this.watched_root.is_none() {
                            this.watched_root = Some(this.browser.active().active().path.clone());
                        }
                        this.configure_live_watch();
                    }
                    Err(error) => {
                        let reason = format!("История недоступна: {error}");
                        this.status = reason.clone();
                        this.live_watch_error = Some(reason);
                    }
                }
                cx.notify();
            });
        }).detach();
        match DirectoryWatch::start(self.visible_directories(), None) {
            Ok(watch) => self.watcher = Some(watch),
            Err(error) => {
                let reason = format!("Автообновление папок недоступно: {error}");
                self.status = reason.clone();
                self.live_watch_error = Some(reason);
                return;
            }
        }
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let running = weak.update(cx, |this, cx| {
                    let Some(watcher) = &this.watcher else { return false; };
                    let changes = watcher.drain();
                    // A passing problem (a burst of changes, one unreadable
                    // file) is reported once, never left on screen.
                    if let Some(error) = changes.error {
                        this.status = format!("Автообновление: {error}");
                        cx.notify();
                    }
                    let unwatched = watcher.unwatched();
                    if unwatched != this.unwatched_folders {
                        this.unwatched_folders = unwatched;
                        cx.notify();
                    }
                    if !changes.refresh_all && changes.paths.is_empty() && changes.directories.is_empty() {
                        return true;
                    }
                    if changes.refresh_all || !changes.paths.is_empty() { this.feed.dirty = true; }
                    if changes.refresh_all || this.selected.as_ref().is_some_and(|selected| {
                        changes.paths.iter().any(|path| selected == path || selected.starts_with(path) || path.parent() == Some(selected.as_path()))
                    }) {
                        this.inspector.dirty = true;
                        cx.notify();
                    }
                    let visible = this.visible_directories();
                    if changes.refresh_all {
                        for folder in &visible { this.forget_sizes(folder); }
                    } else {
                        let changed: std::collections::HashSet<_> = changes.paths.iter()
                            .map(|p| filemanager_core::path_utils::normalize_extended_path(p)).collect();
                        let parents = changed.iter().filter_map(|p| p.parent().map(|parent| parent.to_owned())).collect();
                        this.sizes.invalidate_batch(&changed, &parents);
                    }
                    // Files another program or person changed light up softly where
                    // they are on screen. A burst (a sync, an unpacked archive) and
                    // the folder Papka itself is copying into stay unlit.
                    let copying_into:Vec<_>=this.transfers.running.iter().map(|job|job.live.target.clone())
                        .chain(this.transfers.live.iter().filter(|_|this.transfers.running.is_empty()).map(|live|live.target.clone())).collect();
                    if changes.paths.len() <= 50 {
                        this.motion.flash_as(motion::Flash::Changed, changes.paths.iter()
                            .filter(|path| path.parent().is_some_and(|parent| visible.iter().any(|folder| folder == parent)
                                && !copying_into.iter().any(|target| filemanager_core::path_utils::same_path(target, parent))))
                            .cloned().collect::<Vec<_>>());
                    }
                    // Invalidating non-visible cache entries prevents an old
                    // listing reappearing when the user navigates back.
                    let dirty = if changes.refresh_all { visible.clone() } else { changes.directories.into_iter().collect() };
                    for folder in dirty {
                        if visible.contains(&folder) && !this.search.active {
                            // A refresh replaces the snapshot when ready; do not
                            // briefly tear down the list (or its scroll layout).
                            this.load_directory(folder, true, cx);
                        } else {
                            this.invalidate_hidden_directory(&folder,cx);
                        }
                    }
                    true
                }).unwrap_or(false);
                if !running { break; }
            }
        }).detach();
    }

    /// Only currently visible columns are requested. Directory enumeration
    /// runs on a background thread; re-rendering never re-reads the disk.
    fn visible_directories(&self) -> Vec<PathBuf> {
        // Spend the bounded watch budget on each pane's current folder
        // before distant ancestors in a deep column trail.
        let groups = self.browser.leaves();
        let mut folders = Vec::new();
        for &id in &groups {
            let current = self.pane_path(id);
            if !folders.contains(&current) { folders.push(current); }
        }
        for id in groups {
            if !self.miller(id) { continue; }
            for folder in self.pane_columns(id).into_iter().rev() {
                if !folders.contains(&folder) { folders.push(folder); }
            }
        }
        folders
    }

    fn load_directory(&mut self, folder: PathBuf, force: bool, cx: &mut Context<Self>) {
        // Render asks for cached rows every frame. Do not query the Windows
        // drive type just to discover there is no read to schedule.
        if !force && self.dirs.cache.contains_key(&folder) && !self.network.deferred_refresh.contains(&folder) {
            return;
        }
        let network = filemanager_core::path_utils::is_network_path(&folder);
        if network && self.network.listing_reads >= 3 && !self.dirs.is_loading(&folder) {
            if force { self.network.deferred_refresh.insert(folder); }
            return;
        }
        let deferred = self.network.deferred_refresh.remove(&folder);
        let force = force || deferred;
        if force { self.forget_thumbs(&folder); }
        let Some(request) = self.dirs.begin(&folder, force) else { return };
        if network { self.network.listing_reads += 1; }
        // Wake only at presentation thresholds, even when motion is disabled.
        // Each timer belongs to a specific scan, never to its replacement.
        if !self.dirs.cache.contains_key(&folder) {
            let waiting = folder.clone();
            cx.spawn(async move |weak, cx| {
                for delay in [150, 350, 1000] {
                    cx.background_executor().timer(std::time::Duration::from_millis(delay)).await;
                    let pending = weak.update(cx, |this, cx| {
                        if !this.dirs.pending(&waiting, request) { return false; }
                        cx.notify();
                        true
                    }).unwrap_or(false);
                    if !pending { break; }
                }
            }).detach();
        }
        let task_path = folder.clone();
        let task = cx.background_spawn(async move {
            // A zip or 7z archive, or a folder in one, reads as a folder.
            match filemanager_core::archive::split(&task_path) {
                Some((archive, inner)) => filemanager_core::archive::listing(&archive, &inner).map(archives::for_display),
                None => browser::scan_directory(&task_path, browser::LISTING_LIMIT),
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await.map_err(|error| error.to_string());
            let _ = weak.update(cx, |this, cx| {
                if network { this.network.listing_reads = this.network.listing_reads.saturating_sub(1); }
                let visible: HashSet<PathBuf> = this.visible_directories().into_iter().collect();
                match this.dirs.finish(&folder, request, result, &visible) {
                    directories::Finished::Stale => {}
                    directories::Finished::Reload => {
                        if network && !visible.contains(&folder) {
                            this.invalidate_hidden_directory(&folder,cx);
                        } else {
                            this.load_directory(folder, true, cx);
                        }
                    },
                    directories::Finished::Stored => {
                        // A fast refresh can precede the first post-drop render.
                        this.reconcile_file_drag(cx.has_active_drag());
                        this.listing_replaced(&folder);
                        if this.pane_path(this.active_side()) == folder {
                            this.filter_index = None;
                            if let Some(snapshot) = this.dirs.cache.get(&folder).filter(|l| l.entries.len() >= 10_000).cloned() {
                                let identity = Arc::downgrade(&snapshot);
                                let task = cx.background_spawn(async move {
                                    filemanager_core::selection::NameIndex::build(&snapshot.entries)
                                });
                                cx.spawn(async move |weak, cx| {
                                    let Some(index) = task.await else { return };
                                    let _ = weak.update(cx, |this, _| {
                                        let current = this.pane_path(this.active_side());
                                        if this.dirs.cache.get(&current).is_some_and(|l| identity.ptr_eq(&Arc::downgrade(l))) {
                                            this.filter_index = Some((identity, index));
                                        }
                                    });
                                }).detach();
                            }
                        }
                        this.finish_refresh(&folder,cx);
                        cx.notify();
                    }
                }
                if network {
                    // Prefer the visible active directory before ancestor
                    // previews. Keep forced invalidations for hidden cached
                    // paths, but do not start stale preview reads.
                    if !this.search.active { this.load_visible_directories(cx); }
                    cx.notify();
                }
            });
        }).detach();
    }

    fn refresh_transfer_paths(&mut self, target: &std::path::Path, sources: &[PathBuf],
        receipts: &[Receipt], cx: &mut Context<Self>) {
        use filemanager_core::path_utils::normalize_extended_path as plain;
        // A nested merge can affect both the destination root and an
        // already open descendant. Refresh each visible parent once.
        let changed: HashSet<_> = sources.iter().chain(receipts.iter()
            .filter_map(|r| r.destination.as_ref())).map(|p| plain(p)).collect();
        let mut parents: HashSet<_> = changed.iter().filter_map(|p| p.parent().map(|dir| dir.to_owned())).collect();
        self.sizes.invalidate_batch(&changed, &parents);
        parents.insert(plain(target));
        for folder in self.visible_directories() {
            if parents.remove(&plain(&folder)) {
                self.load_directory(folder, true, cx);
            }
        }
        for folder in parents {
            self.invalidate_hidden_directory(&folder, cx);
        }
    }

    fn refresh_parent_of(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        // Operation receipts carry verbatim \\?\ paths (kept for long-path
        // Win32 calls); the listing cache is keyed by normal paths.
        let path = filemanager_core::path_utils::normalize_extended_path(path);
        self.invalidate_size_path(&path);
        if let Some(parent) = path.parent() {
            self.load_directory(parent.to_path_buf(), true, cx);
        }
    }

    fn load_visible_directories(&mut self, cx: &mut Context<Self>) {
        let active = self.pane_path(self.active_side());
        let mut folders = self.visible_directories();
        folders.sort_by_key(|folder| folder != &active);
        // Forced invalidation on a hidden folder must not grow an unbounded
        // backlog. Reuse this frame's paths only if there is work to retire.
        if !self.network.deferred_refresh.is_empty() {
            let visible: HashSet<_> = folders.iter().collect();
            let hidden: Vec<_> = self.network.deferred_refresh.iter().filter(|p| !visible.contains(*p)).cloned().collect();
            for folder in hidden {
                self.invalidate_hidden_directory(&folder,cx);
            }
        }
        for folder in folders { self.load_directory(folder, false, cx); }
    }

    fn invalidate_hidden_directory(&mut self, folder: &std::path::Path, cx: &mut Context<Self>) {
        self.network.deferred_refresh.remove(folder);
        self.dirs.invalidate_hidden(folder);
        self.folder_views.retain(|(_,path),_|path != folder);
        self.forget_thumbs(folder);
        self.finish_refresh(folder,cx);
    }

    fn finish_refresh(&mut self, folder: &std::path::Path, cx: &mut Context<Self>) {
        let Some(result) = self.dirs.refresh_ended(folder) else { return; };
        // A late network response must not replace a newer operation notice.
        if self.status == "Обновление…" {
            self.status = match result {
                directories::Refresh::Complete => "Обновлено",
                directories::Refresh::Partial => "Обновлено; часть папок не прочитана",
            }.into();
            cx.notify();
        }
    }

    fn refresh_visible_directories(&mut self, cx: &mut Context<Self>) {
        let mut folders = self.visible_directories();
        let active = self.pane_path(self.active_side());
        folders.sort_by_key(|folder| folder != &active);
        self.dirs.start_refresh(folders.iter().cloned());
        for folder in folders {
            self.forget_sizes(&folder);
            self.load_directory(folder, true, cx);
        }
        self.inspector.path = None;
        self.status = "Обновление…".into();
        cx.notify();
    }

    /// The journal can temporarily take the right side without changing
    /// the user's preference for the file inspector.
    fn inspector_visible(&self) -> bool {
        self.show_inspector || self.operation_review
    }

    fn toggle_inspector(&mut self, cx: &mut Context<Self>) {
        if self.operation_review {
            // Ctrl+I and the title bar hide the whole panel, not just its
            // content. Invalidate the reader before its next wake.
            self.show_inspector = false;
            self.toggle_operation_review(cx);
        } else {
            self.show_inspector = !self.show_inspector;
            cx.notify();
        }
    }

    fn toggle_operation_review(&mut self, cx: &mut Context<Self>) {
        self.operation_review_epoch = self.operation_review_epoch.wrapping_add(1);
        self.operation_alerts = None;
        if std::mem::take(&mut self.operation_review) { cx.notify(); return; }
        let Some(journal) = self.operation_journal.as_ref().cloned() else {
            self.status = "Журнал операций недоступен".into();
            cx.notify(); return;
        };
        self.operation_review = true;
        cx.notify();
        let epoch = self.operation_review_epoch;
        cx.spawn(async move |weak, cx| {
            let mut cache = filemanager_core::operation_journal::ReviewCache::default();
            loop {
                // Closing during the timer must not start one more hidden read.
                if !weak.update(cx, |this,_| this.operation_review && this.operation_review_epoch == epoch).unwrap_or(false) {
                    break;
                }
                let worker_journal = journal.clone();
                let (result, returned_cache) = cx.background_spawn(async move {
                    let result = (|| {
                        // A live writer holds the executor lock. Only claim
                        // abandoned jobs after acquiring it.
                        if worker_journal.has_running_backup()? {
                            match worker_journal.mark_interrupted() {
                                Ok(_) => {},
                                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {},
                                Err(error) => return Err(error),
                            }
                        }
                        worker_journal.review(30, &mut cache)
                    })();
                    (result, cache)
                }).await;
                cache = returned_cache;
                let active = weak.update(cx, |this, cx| {
                    if !this.operation_review || this.operation_review_epoch != epoch { return false; }
                    // A read problem belongs to this panel. Background retries
                    // must not overwrite feedback from a transfer or command.
                    this.operation_alerts = Some(result.map_err(|error| error.to_string()));
                    cx.notify(); true
                }).unwrap_or(false);
                if !active { break; }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        }).detach();
        cx.notify();
    }

    fn focus_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.browser.active().active().path.display().to_string();
        self.address_input.update(cx, |input, cx| {
            input.set_value(path, window, cx);
            input.select_all(window, cx);
        });
        let focus = self.address_input.focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Keep the editor and its text on a rejected address. Only leave it
    /// on successful navigation or when a network request actually starts.
    fn open_address(&mut self, cx: &mut Context<Self>) -> bool {
        let path = self.address_input.read(cx).value().to_string();
        let entered = path.trim().trim_matches('"');
        if entered.is_empty() {
            self.status = "Введите путь к существующей папке".into();
            cx.notify();
            return false;
        }
        let candidate = PathBuf::from(entered);
        if !candidate.is_absolute() {
            self.status = "Нужен полный путь, например C:\\Work".into();
            cx.notify();
            return false;
        }
        if let Some(group)=self.address_editing {self.focus_group(group, cx);}
        // Confirming an unchanged address is just a return to the list.
        if candidate == self.pane_path(self.active_side()) && !self.search.active
            && !self.dirs.errors.contains_key(&candidate) {
            self.network.invalidate_open();
            self.status.clear();
            cx.notify();
            return true;
        }
        if filemanager_core::path_utils::is_network_path(&candidate) {
            return self.open_network_address(candidate, true, cx);
        }
        self.network.invalidate_open();
        let (target,file) = match browser::DirectoryTarget::resolve_address(&candidate) {
            Ok(target) => target,
            Err(err) => {
                self.status = format!("Не удалось открыть папку: {err}");
                cx.notify();
                return false;
            }
        };
        self.remember_navigation_view();
        let active = self.active_side();
        self.history_column_offset.remove(&active);
        self.browser.active_mut().navigate_resolved(target);
        self.browser.active_pane_mut().discard_pending_view();
        self.selected = None; self.marked.clear(); self.anchor = None;
        self.select_first_when_loaded = false;
        self.reset_navigation_input();
        self.selected_history_event = None;
        self.confirm_recycle = None;
        self.close_search();
        let folder = self.pane_path(active);
        self.status = crate::messages::opened_folder(&folder);
        if let Some(file) = file {
            self.load_directory(folder, true, cx);
            self.search.reveal_on_load = Some((self.browser.active_tab().id(),file));
        }
        cx.notify();
        true
    }

}


impl Focusable for Explorer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn main() {
    let helper_args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(code) = filemanager_core::preview_host::helper_main(&helper_args) {
        std::process::exit(code);
    }
    filemanager_core::guard::install(filemanager_core::path_utils::app_data_dir());
    // Files rescued from archivers' drops (vendor/gpui_ce_windows): kept a
    // day in case a copy from them was still going, then removed.
    std::thread::spawn(|| {
        let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else { return };
        for entry in entries.flatten() {
            let old = entry.metadata().and_then(|metadata| metadata.modified()).ok()
                .and_then(|time| time.elapsed().ok()).is_some_and(|age| age > Duration::from_secs(24 * 60 * 60));
            let name = entry.file_name().to_string_lossy().into_owned();
            if old && (name.starts_with("papka-drop-") || name.starts_with(archives::TEMP_PREFIX)) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    });
    gpui_platform::application().with_assets(assets::Assets).run(|cx: &mut App| {
        gpui_component::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
        view::apply_component_theme(cx);
        keys::bind(cx);
        // Fit small screens (laptops, remote sessions) instead of
        // opening a window larger than the display.
        let preferred = size(px(1360.), px(860.));
        let default_min = size(px(760.), px(480.));
        let (bounds, minimum) = if let Some(display) = cx.primary_display() {
            let area = display.visible_bounds();
            let (x, width, min_w) = ui_tokens::window_axis(area.size.width / px(1.), 1360., 760.);
            let (y, height, min_h) = ui_tokens::window_axis(area.size.height / px(1.), 860., 480.);
            (Bounds {
                origin: gpui::point(area.origin.x + px(x), area.origin.y + px(y)),
                size: size(px(width), px(height)),
            }, size(px(min_w), px(min_h)))
        } else {
            (Bounds::centered(None, preferred, cx), default_min)
        };
        // The title bar is drawn by the app (tabs live in it); the system
        // still provides resizing and, on Windows, the caption buttons.
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Papka".into()),
                ..gpui_component::TitleBar::title_bar_options()
            }),
            window_min_size: Some(minimum),
            app_id: Some("filemanager".into()),
            ..gpui_component::TitleBar::window_options()
        };
        cx.open_window(options, |window, cx| {
            let explorer = cx.new(|cx| {
                let mut explorer = Explorer::new(window, cx);
                explorer.load_version_rules();
                explorer.load_thumb_panes();
                explorer.load_look(window, cx);
                explorer
            });
            explorer.update(cx, |this, cx| {
                this.load_drive_space(cx);
                this.start_drive_watch(cx);
                this.watch_cut(cx);
                this.refresh_workspace_names();
                this.start_project_autosave(cx);
                this.start_update_checks(cx);
            });
            let saver = explorer.downgrade();
            // Tabs, splits and view mode come back on the next start.
            window.on_window_should_close(cx, move |_, cx| {
                saver.update(cx, |this, cx| {
                    this.prepare_window_close(cx)
                }).unwrap_or(true)
            });
            // gpui_ce_components require Root as the outer window view.
            cx.new(|cx| Root::new(explorer, window, cx))
        })
        .expect("GPUI window failed");
        cx.activate(true);
    });
}

