//! Window layout and rendering. All state lives on `Explorer`; nothing
//! here reads the disk — listings arrive from background snapshots.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use filemanager_core::browser::{self, Entry};
use filemanager_core::format::{format_size, format_time, items_label, kind_label};
use filemanager_core::places::{containing_place, Place, PlaceKind};
use filemanager_core::sort::SortKey;
use filemanager_core::interface::CommandId;
use filemanager_core::versions::Stacked;
use filemanager_core::labels::Label;
use gpui::{
    Focusable, anchored, deferred, div, img, rgb_to_hsla, ObjectFit, prelude::*, px, rgba, svg, uniform_list,
    Animation, AnimationExt, AnyElement, App, ClickEvent, Context, Div, ElementId, Hsla,
    ExternalPaths, MouseButton, MouseDownEvent, Pixels, Point, SharedString, Stateful, Window,
};
use gpui_component::input::Input;
use gpui_component::Sizable;
use filemanager_core::panes::{Node, Axis, Edge, tab_titles};
use gpui_component::scroll::ScrollableElement;
use gpui_component::theme::Theme;
use gpui_component::tooltip::Tooltip;
use crate::projects::{FavoriteDrag, PlaceDrag};
use gpui_component::{ElementExt, InteractiveElementExt};

use crate::keys;
use crate::cascade_menu::{self, Kind as CascadeKind};
use crate::menu_keyboard::MenuRow;
use crate::theme::*;
use crate::{ContextMenu, Explorer, FileDragInfo, FileDragPreview, MenuTarget, GroupId, TabDrag};

use crate::layout::row_height;
use crate::ui_tokens as ui;

/// Fixed, as in Atlas: the sidebar does not grow with the window.
const SIDEBAR_WIDTH: f32 = ui::SIDEBAR_WIDTH;
/// Details table geometry: where the first column starts (list padding,
/// selection stripe and row padding), the gap between columns, the icon
/// with its gap inside the name column, and the room after the last one.
const LIST_LEFT: f32 = 12.;
const LIST_GAP: f32 = 8.;
const LIST_ICON: f32 = 24.;
const LIST_RIGHT: f32 = 20.;

/// Keep the filename and all saved widths fixed. If even a complete short
/// date cannot fit, move the metadata as a unit just past the viewport.
/// The existing horizontal scroll still reaches every column and divider.
#[derive(Clone, Copy)]
struct ModifiedColumn { inset: f32, kind_inset: f32, size_inset: f32, compact: bool, hidden: bool }

fn modified_column(pane: f32, widths: [f32;4]) -> ModifiedColumn {
    let room = (pane - LIST_LEFT - widths[0] - LIST_GAP).max(0.);
    let hidden = room < 56.;
    // Keep the next metadata column whole at the initial scroll position.
    // The spacer is part of the scrollable table, so horizontal scrolling
    // still reveals each column at its saved width.
    let date_width = widths[1];
    let after_date = (room - date_width - LIST_GAP).max(0.);
    let kind_inset = if room >= date_width + LIST_GAP && after_date < widths[2] { after_date } else { 0. };
    let after_kind = (room - date_width - widths[2] - kind_inset - LIST_GAP * 2.).max(0.);
    let size_inset = if room >= date_width + widths[2] + kind_inset + LIST_GAP * 2.
        && after_kind < widths[3] { after_kind } else { 0. };
    ModifiedColumn {
        inset: if hidden { room } else { 0. },
        kind_inset,
        size_inset,
        compact: widths[1] < 112. || (!hidden && room < 112.),
        hidden,
    }
}
const LABEL_TARGET: f32 = 18.;
type ColumnRows = (std::sync::Arc<browser::Listing>, std::sync::Arc<Vec<usize>>);

/// What lies under a row or tile's content: the light of a new item and
/// the fill of a folder about to open under dragged files.
fn item_overlays(flash: Option<(crate::motion::Flash, f32)>, fill: Option<f32>) -> Vec<gpui::AnyElement> {
    use crate::motion::Flash;
    let mut layers = Vec::new();
    if let Some((kind, strength)) = flash {
        // New: the accent; changed by others: half as strong; the folder
        // just left: a pale light that shows on its selected row too.
        let colour = match kind {
            Flash::New => accent_alpha((strength * 110.) as u8),
            Flash::Changed => accent_alpha((strength * 55.) as u8),
            Flash::Left | Flash::Found => text_alpha((strength * 70.) as u8),
            Flash::Failed => danger_alpha((strength * 120.) as u8),
        };
        layers.push(div().absolute().top_0().left_0().size_full().bg(colour).into_any_element());
    }
    if let Some(fill) = fill {
        layers.push(div().absolute().top_0().left_0().h_full().w(gpui::relative(fill)).bg(accent_alpha(70)).into_any_element());
    }
    layers
}

/// Paint-only insertion gap: no click, hover or drop listeners of its own.
fn manual_gap(height: f32) -> Div {
    div().w_full().h(px(height)).flex_none().rounded(px(ui::CONTROL_RADIUS))
        .border_1().border_color(accent_alpha(100)).bg(accent_alpha(22))
}

/// Keep the logical slot in the virtual list while its visible content moves.
fn spatial_slot(frame: &crate::spatial_motion::Frame, path: &Path, body: AnyElement, width: Option<f32>, height: f32, directory:bool) -> Div {
    use crate::spatial_motion::{Geometry, Position};
    let pose = frame.pose(path, frame.sample_time());
    let record = frame.clone();
    let path = path.to_path_buf();
    // The virtual slot never changes size. Only the live content moves and
    // clips to its interpolated rectangle; no duplicated interactive rows.
    let content = if let Some((offset,size)) = pose {
        div().absolute().left(px(offset.x)).top(px(offset.y)).w(px(size.x)).h(px(size.y))
            .overflow_hidden().child(body)
    } else {
        div().relative().w_full().h_full().child(body)
    };
    div().relative().h(px(height)).when_some(width, |slot, width| slot.w(px(width)))
        .when(width.is_none(), |slot| slot.w_full()).child(content)
        .on_prepaint(move |bounds, _, _| {
            record.record_kind(path.clone(), Geometry {
                origin: Position { x: bounds.origin.x / px(1.), y: bounds.origin.y / px(1.) },
                size: Position { x: bounds.size.width / px(1.), y: bounds.size.height / px(1.) },
            }, pose,directory);
        })
}

fn track_shared_label(motion:Option<crate::spatial_motion::SpatialMotion>,path:PathBuf)
    ->impl Fn(gpui::Bounds<Pixels>,&mut Window,&mut App)+'static {
    let id=motion.as_ref().map(|m|m.frame_id());
    move |bounds,_,_|{
        if let (Some(motion),Some(id))=(&motion,id){
            motion.record_label(id,&path,crate::spatial_motion::Geometry{
                origin:crate::spatial_motion::Position{x:bounds.origin.x/px(1.),y:bounds.origin.y/px(1.)},
                size:crate::spatial_motion::Position{x:bounds.size.width/px(1.),y:bounds.size.height/px(1.)}});
        }
    }
}

const CUT_OPACITY: f32 = 0.42;

/// Independent shared icon/name tracks. The moving item's own root keeps
/// selection and input; this visual has no second set of event handlers.
fn shared_visual(entry:&Entry,cut:bool,pose:&crate::spatial_motion::SharedPose,text:u32,tint:u32,motion:Option<crate::spatial_motion::SpatialMotion>)->Div {
    let c=pose.content;let (glyph,_)=entry_icon(entry);
    div().absolute().inset_0().overflow_hidden()
        .child(svg().absolute().left(px(c.icon.x)).top(px(c.icon.y)).path(glyph)
            .size(px(c.icon_size)).text_color(rgb(tint))
            .when(cut, |icon| icon.opacity(CUT_OPACITY))
            .when(!cut && entry.hidden, |icon| icon.opacity(0.55)))
        .child(div().absolute().left(px(c.name.x)).top(px(c.name.y)).w(px(c.name_width)).h(px(c.name_height))
            .overflow_hidden().text_size(px(c.font)).line_height(px(16.)).text_color(rgb(text))
            .on_prepaint(track_shared_label(motion,entry.path.clone()))
            .when(c.wrap<1.,|label|label.child(div().absolute().inset_0().truncate().opacity(1.-c.wrap).child(entry.name.clone())))
            .when(c.wrap>0.,|label|label.child(div().absolute().inset_0().line_clamp(2).opacity(c.wrap).child(entry.name.clone()))))
}

fn landing_ghost(ghost:crate::landing_motion::Ghost)->Div {
    let r=ghost.rect;let (glyph,tint)=file_icon(ghost.path.extension().and_then(|v|v.to_str()));
    div().absolute().left(px(r.x)).top(px(r.y)).w(px(r.w)).h(px(r.h))
        .opacity(ghost.alpha).overflow_hidden().rounded(px(ui::CONTROL_RADIUS))
        .bg(rgb(if ghost.committed{ACCENT_SOFT}else{HOVER})).border_1().border_color(rgb(BORDER_STRONG))
        .px_2().flex().items_center().gap_2()
        .child(icon(glyph,tint))
        .child(div().min_w_0().truncate().text_size(px(ui::SECONDARY_TEXT)).child(browser::display_name(&ghost.path)))
}

fn track_landing(landings:crate::landing_motion::Landings,side:GroupId,folder:PathBuf,path:PathBuf)
    ->impl Fn(gpui::Bounds<Pixels>,&mut Window,&mut App)+'static {
    move |bounds,_,_|landings.record(side.0,&folder,&path,crate::landing_motion::Rect{
        x:bounds.origin.x/px(1.),y:bounds.origin.y/px(1.),w:bounds.size.width/px(1.),h:bounds.size.height/px(1.)})
}

/// Lightweight icon/name silhouette with no input listeners or image assets.
fn spatial_ghost(ghost: crate::spatial_motion::Ghost,cut:bool,selection_fill:Option<u32>) -> Div {
    let r=ghost.geometry;
    let (glyph,tint)=if ghost.directory {("fm/folder-fill.svg",FOLDER)}
        else {file_icon(ghost.path.extension().and_then(|v|v.to_str()))};
    let name=browser::display_name(&ghost.path);
    let tile=r.size.y>48.;
    let item=div().absolute().left(px(r.origin.x)).top(px(r.origin.y))
        .w(px(r.size.x)).h(px(r.size.y)).opacity(ghost.alpha).overflow_hidden()
        .rounded(px(ui::CONTROL_RADIUS)).bg(rgb(selection_fill.unwrap_or(SURFACE)))
        .text_color(rgb(TEXT)).px_2().flex().items_center().gap_1();
    if tile {
        item.flex_col().justify_center().child(svg().path(glyph).size(px((r.size.y*0.35).clamp(16.,48.))).text_color(rgb(tint)).when(cut, |icon| icon.opacity(CUT_OPACITY)))
            .child(div().w_full().text_center().truncate().text_size(px(ui::SECONDARY_TEXT)).child(name))
    } else {
        item.child(icon(glyph,tint).when(cut, |icon| icon.opacity(CUT_OPACITY))).child(div().flex_1().min_w_0().truncate().text_size(px(ui::BODY_TEXT)).child(name))
    }
}

// GPUI's horizontal track is 16 logical pixels including its hit area.
// Anchor it to the outer pane, not the shorter scroll handle above the track.
const HORIZONTAL_TRACK: f32 = 16.;
fn horizontal_track(content: Pixels, pane: f32) -> f32 {
    if content > px(pane) { HORIZONTAL_TRACK } else { 0. }
}

fn column_scroll_area<I: Into<gpui::ElementId>>(id: I, scroll: &gpui::ScrollHandle) -> impl IntoElement + Styled + ParentElement + use<I> {
    div().id(id).relative().track_scroll(scroll).flex_1().min_w_0().min_h_0()
        .overflow_x_scroll().lock_scroll_axis()
}

// GPUI retains a tooltip by element ID. Replacing a tab in the same slot
// or navigating without moving the mouse must invalidate the old path.
fn tab_identity(tab: &filemanager_core::panes::Tab) -> (gpui::ElementId, SharedString) {
    let path: SharedString = match &tab.pin_path {
        Some(home) if home != &tab.pane.path => format!("{}\nЗакреплено · {}  (Alt+Home)", tab.pane.path.display(),home.display()).into(),
        Some(_) => format!("{}\nЗакреплённая папка",tab.pane.path.display()).into(),
        None => tab.pane.path.display().to_string().into(),
    };
    (gpui::ElementId::NamedInteger(path.clone(), tab.id()), path)
}

// Breadcrumbs can also change folders in place. The leaf edits the path;
// after descending into a child the same segment becomes a navigation link.
fn crumb_identity(folder: &Path, leaf: bool) -> (ElementId, SharedString) {
    let path: SharedString = folder.display().to_string().into();
    (ElementId::NamedInteger(path.clone(), u64::from(leaf)), path)
}

// Disk and archive snapshots both start with naturally ordered directories.
// No need to walk files, allocate lowercase keys or re-sort on every frame.
fn crumb_folders(entries: &[Entry], show_hidden: bool) -> impl Iterator<Item = &Entry> {
    entries.iter().take_while(|entry| entry.is_directory)
        .filter(move |entry| show_hidden || !entry.hidden)
}

#[cfg(test)]
mod atlas_scroll_tests {
    use super::*;
    #[test]
    fn tab_tooltip_follows_the_live_tab_not_a_reused_close_slot() {
        use filemanager_core::panes::Tab;
        let mut tabs: Vec<_> = ["Drawings", "Wide tab", "7", "RD"]
            .into_iter().map(|path| Tab::restored(path.into(), false, None)).collect();
        let remaining = tab_identity(&tabs[3]);
        tabs.drain(0..2);
        let closing = tab_identity(&tabs[0]);
        tabs.remove(0);
        assert_ne!(tab_identity(&tabs[0]).0, closing.0);
        assert_eq!(tab_identity(&tabs[0]), remaining);
        let duplicate = Tab::restored("RD".into(), false, None);
        assert_ne!(tab_identity(&duplicate).0, remaining.0);
        tabs[0].pin_path = Some("RD".into());
        let pinned=tab_identity(&tabs[0]);
        assert_ne!(pinned.0,remaining.0);
        tabs[0].pane.path = "Other".into();
        let away=tab_identity(&tabs[0]);
        assert_ne!(away.0,pinned.0);
        assert!(away.1.contains("RD") && away.1.contains("Alt+Home"));
        assert_ne!(tab_identity(&tabs[0]).0, remaining.0);
    }

    #[test]
    fn breadcrumb_tooltip_tracks_the_full_path_and_the_click_action() {
        let leaf = crumb_identity(Path::new("Омск/РД"), true);
        assert_ne!(leaf.0, crumb_identity(Path::new("Иркутск/РД"), true).0);
        assert_ne!(leaf.0, crumb_identity(Path::new("Омск/РД"), false).0);
        assert_eq!(leaf, crumb_identity(Path::new("Омск/РД"), true));
    }

    #[test]
    fn breadcrumb_folders_use_natural_order_even_if_the_pane_sorts_descending() {
        let entry = |name: &str, is_directory, hidden| Entry {
            path: name.into(), name: name.into(), is_directory, hidden,
            is_symlink: false, origin: None, size: 0, modified: None,
        };
        let listing = crate::archives::for_display(browser::Listing {
            entries: vec![entry("A.txt", false, false), entry("Папка1", true, true),
                entry("Папка10", true, false), entry("Папка2", true, false)],
            truncated: false,
        });
        let entries = &listing.entries;
        let descending = filemanager_core::sort::SortSpec::default().toggled(SortKey::Name);
        let pane = filemanager_core::sort::sorted_indices(entries, descending);
        assert_eq!(entries[pane[0]].name, "Папка10");
        let names = |hidden| crumb_folders(entries, hidden).map(|e| e.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names(false), ["Папка2", "Папка10"]);
        assert_eq!(names(true), ["Папка1", "Папка2", "Папка10"]);
    }

    #[test]
    fn explicit_column_handle_tracks_the_overflow_viewport() {
        let mut area = column_scroll_area("test-columns", &gpui::ScrollHandle::default());
        assert_eq!(area.style().overflow.x, Some(gpui::Overflow::Scroll));
    }
}

/// Aligns gpui-component widgets (inputs, scrollbars, tooltips) with our palette.
pub fn apply_component_theme(cx: &mut App) {
    let colors = &mut cx.global_mut::<Theme>().colors;
    colors.background = hsla(SURFACE);
    colors.foreground = hsla(TEXT);
    colors.muted_foreground = hsla(TEXT_MUTED);
    colors.border = hsla(BORDER_STRONG);
    colors.input = hsla(BORDER_STRONG);
    colors.ring = hsla(ACCENT);
    colors.caret = hsla(ACCENT);
    colors.selection = rgb_to_hsla(crate::theme::accent_alpha(0x55));
    colors.popover = hsla(RAISED);
    colors.popover_foreground = hsla(TEXT);
    colors.primary = hsla(ACCENT);
    colors.accent = hsla(HOVER);
    colors.accent_foreground = hsla(TEXT);
    colors.scrollbar = rgb_to_hsla(rgba(0x00000000));
    colors.scrollbar_thumb = rgb_to_hsla(rgba(if crate::theme::is_light() { 0x00000038 } else { 0xFFFFFF34 }));
    colors.scrollbar_thumb_hover = rgb_to_hsla(rgba(if crate::theme::is_light() { 0x0000005C } else { 0xFFFFFF58 }));
    // No glow outside a focused field (it came out reddish); the blue
    // border is enough, as in Atlas.
    cx.global_mut::<Theme>().focus_ring = false;
    // Flat, as in Explorer: no drop shadows, small corners.
    cx.global_mut::<Theme>().shadow = false;
    cx.global_mut::<Theme>().radius = px(ui::CONTROL_RADIUS);
    cx.global_mut::<Theme>().radius_lg = px(ui::PANEL_RADIUS);
    // Re-project onto the base layer, which draws focus rings and scrollbars.
    Theme::sync_base(cx);
}

fn hsla(color: u32) -> Hsla {
    rgb_to_hsla(rgb(color))
}

fn icon(path: &'static str, color: u32) -> gpui::Svg {
    svg().path(path).flex_none().size(px(ui::ICON_SIZE)).text_color(rgb(color))
}

pub(crate) fn small_icon(path: &'static str, color: u32) -> gpui::Svg {
    svg().path(path).flex_none().size(px(ui::SMALL_ICON_SIZE)).text_color(rgb(color))
}

fn loading_indicator(glyph: gpui::Svg, id: &'static str, period: Duration) -> AnyElement {
    if !crate::theme::animations() {
        return glyph.into_any_element();
    }
    glyph.with_animation(id, Animation::new(period).repeat(), |svg, delta| {
        svg.with_transformation(gpui::Transformation::rotate(gpui::percentage(delta)))
    }).into_any_element()
}

/// The one quiet "you are here" sign, as in Windows 11: a short accent bar
/// on the left of the current row (place, command, setting). The row must
/// be `relative()`.
pub(crate) fn focus_mark() -> Div {
    div().absolute().left(px(0.)).top_0().bottom_0().flex().items_center()
        .child(div().w(px(ui::FOCUS_MARK_WIDTH)).h(px(ui::FOCUS_MARK_HEIGHT)).rounded(px(ui::FOCUS_MARK_WIDTH / 2.)).bg(rgb(ACCENT)))
}

/// Parent menus retain the hover tint. Only the current command gets the
/// same accent marker used for focus elsewhere in Papka.
pub(crate) fn mark_menu_target(row: Stateful<Div>) -> Stateful<Div> {
    let mark = focus_mark();
    #[cfg(all(test, target_os = "linux"))]
    let mark = mark.child(crate::layout_smoke::probe("menu-target"));
    row.relative().child(mark)
}

/// Square ghost button with an icon and a tooltip.
pub(crate) fn icon_button(
    id: impl Into<ElementId>,
    icon_path: &'static str,
    tooltip: &'static str,
    active: bool,
    enabled: bool,
) -> Stateful<Div> {
    let id=id.into();
    let color = if !enabled { ICON_DISABLED } else if active { ACCENT } else { TEXT_MUTED };
    div().id(id.clone()).relative().overflow_hidden().flex_none().size(px(ui::TOOLBAR_BUTTON_SIZE)).rounded(px(ui::CONTROL_RADIUS)).flex().items_center().justify_center()
        .when(active, |this| this.bg(rgb(ACCENT_SOFT)))
        .when(enabled, |this| this.cursor_pointer().on_hover(|_,window,_|window.refresh())
            .active(|style| style.opacity(0.75)))
        .when(enabled,|this|this.child(div().absolute().inset_0().child(crate::button_motion::background(id, if active {Some(themed(ACCENT_SOFT))}else{None}, themed(HOVER)))))
        .child(icon(icon_path, color).relative())
        .tooltip(move |window, cx| Tooltip::new(tooltip).build(window, cx))
}

// Layout probes are compiled only by the opt-in Linux desktop test.
fn chrome_control(id: &'static str) -> Stateful<Div> {
    let control = div().id(id);
    #[cfg(all(test, target_os = "linux"))]
    let control = control.child(crate::layout_smoke::probe(id));
    control
}

fn status_count(count: Option<usize>, marked: usize, width: f32, bytes: Option<&str>) -> Option<(String, String)> {
    if marked > 1 {
        let total = count.filter(|n| *n >= marked);
        let mut full = match total {
            Some(n) => format!("Выбрано {marked} из {n}"),
            None => format!("Выбрано {marked}"),
        };
        let text = if width < 1200. {
            total.map_or_else(|| format!("✓ {marked}"), |n| format!("{marked}/{n}"))
        } else { full.clone() };
        if let Some(bytes) = bytes { full.push_str(&format!(" · {bytes}")); }
        Some((text, full))
    } else {
        let count = count?;
        let full = items_label(count);
        Some((if width < 600. {count.to_string()} else {full.clone()}, full))
    }
}

#[cfg(test)]
mod status_tests {
    use super::status_count;

    #[test]
    fn narrow_tables_keep_the_name_and_defer_metadata_only_when_necessary() {
        for name in [40., 108., 260., 1600.] {
            for spare in -20..=160 {
                let date = super::modified_column(name + super::LIST_LEFT + super::LIST_GAP + spare as f32,
                    [name,140.,110.,90.]);
                assert_eq!(date.hidden, spare < 56);
                assert_eq!(date.compact, (56..112).contains(&spare));
                assert_eq!(date.inset, if date.hidden {spare.max(0) as f32} else {0.});
            }
        }
    }

    #[test]
    fn narrow_tables_leave_partial_rightmost_metadata_columns_offscreen() {
        let widths = [180., 140., 110., 90.];
        let pane_start = super::LIST_LEFT + widths[0] + super::LIST_GAP;
        for room in [150., 200., 260., 340., 450.] {
            let columns = super::modified_column(pane_start + room, widths);
            let kind_start = widths[1] + super::LIST_GAP + columns.kind_inset;
            let size_start = kind_start + widths[2] + super::LIST_GAP + columns.size_inset;
            if room >= widths[1] + super::LIST_GAP && room - widths[1] - super::LIST_GAP < widths[2] {
                assert!(kind_start >= room, "partial kind column at {room}px");
            }
            if room >= widths[1] + widths[2] + columns.kind_inset + super::LIST_GAP * 2.
                && room - widths[1] - widths[2] - columns.kind_inset - super::LIST_GAP * 2. < widths[3]
            {
                assert!(size_start >= room, "partial size column at {room}px");
            }
        }
    }

    #[test]
    fn compressed_counts_keep_group_and_total_without_inventing_a_denominator() {
        for width in [640., 804.] {
            let (text, tip) = status_count(Some(10000), 4097, width, Some("5 ГБ")).unwrap();
            assert_eq!(text, "4097/10000");
            assert_eq!(tip, "Выбрано 4097 из 10000 · 5 ГБ");
        }
        assert_eq!(status_count(Some(0), 0, 540., None).unwrap().0, "0");
        assert_eq!(status_count(Some(1), 4, 640., None).unwrap().1, "Выбрано 4");
        assert_eq!(status_count(None, 0, 640., None), None);
    }
}

// Only the centre line takes the accent. The hit area stays six pixels
// wide and keeps the resize cursor even when the pointer leaves the line.
fn resize_mark(vertical: bool, dragging: bool) -> Div {
    div().absolute().rounded(px(1.)).bg(rgb(ACCENT))
        .when(vertical, |v| v.top_0().bottom_0().left(px(2.)).w(px(2.)))
        .when(!vertical, |v| v.left_0().right_0().top(px(2.)).h(px(2.)))
        .when(!dragging, |v| v.invisible().group_hover("resize-handle", |style| style.visible()))
}

/// Keep all status icons on the same grid, including the three view modes.
fn bar_button(id: &'static str, path: &'static str, tip: &'static str, active: bool) -> Stateful<Div> {
    chrome_control(id).relative().overflow_hidden().flex_none().size(px(ui::STATUS_BUTTON_SIZE)).rounded_sm().flex().items_center().justify_center()
        .cursor_pointer()
        .on_hover(|_,window,_|window.refresh())
        .active(|style|style.opacity(0.75))
        .child(div().absolute().inset_0().child(crate::button_motion::background(id.into(),
            active.then(|| themed(ACCENT_SOFT)), if active { status_hover(themed(ACCENT_SOFT), themed(ACCENT)) } else { themed(HOVER) })))
        .when(active, |button| button.child(div().absolute().bottom_0().left(px(7.)).right(px(7.))
            .h(px(2.)).rounded(px(1.)).bg(rgb(ACCENT))))
        .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
        .child(svg().relative().path(path).size(px(ui::ICON_SIZE)).text_color(rgb(if active { ACCENT } else { TEXT_MUTED })))
}

/// «Версия 1.6», or «Исходный» for the file without a suffix.

pub(crate) fn text_button(id: impl Into<ElementId>, label: impl Into<SharedString>, kind: ButtonKind) -> Stateful<Div> {
    // Hover colours follow the accent scheme; a ghost button keeps a frame
    // so it stays visible on a dialog of its own colour.
    let (bg, hover, fg, frame) = match kind {
        ButtonKind::Primary => (SELECTED, PRIMARY_HOVER, SELECTION_TEXT, SELECTED),
        ButtonKind::Danger => (0x9E3A43, 0xB8454F, 0xFFFFFF, 0x9E3A43),
        ButtonKind::Ghost => (RAISED, HOVER, TEXT, BORDER_STRONG),
    };
    let id=id.into();
    let button = div().id(id.clone());
    #[cfg(all(test, target_os = "linux"))]
    let button = crate::layout_smoke::button_probe(button,&id);
    button.relative().overflow_hidden().flex_none().h(px(ui::DIALOG_BUTTON_HEIGHT)).px_3().rounded(px(ui::CONTROL_RADIUS)).flex().items_center()
        .justify_center().bg(rgb(bg)).border_1().border_color(rgb(frame)).text_color(rgb(fg)).cursor_pointer()
        .on_hover(|_,window,_|window.refresh())
        .active(|style|style.opacity(0.8))
        .child(div().absolute().inset_0().child(crate::button_motion::background(id,Some(themed(bg)),themed(hover))))
        // A label longer than its button ends in "…" instead of running
        // out of both edges.
        .child(div().relative().min_w_0().truncate().child(label.into()))
}

/// Compact, non-animated choice control for settings. Callers own the
/// selected state and click action; geometry and presentation are shared.
pub(crate) fn choice_chip(id: impl Into<ElementId>, label: impl Into<SharedString>, chosen: bool) -> Stateful<Div> {
    let id = id.into();
    div().id(id.clone()).relative().overflow_hidden().h(px(ui::CHOICE_HEIGHT)).px_2().flex().flex_none().items_center()
        .rounded(px(ui::CONTROL_RADIUS)).cursor_pointer().text_size(px(ui::SECONDARY_TEXT)).border_1()
        .when(chosen, |chip| chip.bg(rgb(ACCENT_SOFT)).border_color(rgb(ACCENT_SOFT)).text_color(rgb(TEXT)))
        .when(!chosen, |chip| chip.border_color(rgb(BORDER)).text_color(rgb(TEXT_MUTED))
            .hover(|s| s.text_color(rgb(TEXT))).on_hover(|_,window,_|window.refresh())
            .child(div().absolute().inset_0().child(crate::button_motion::background(id,None,themed(HOVER)))))
        .active(|style|style.opacity(0.8))
        .child(div().relative().child(label.into()))
}

#[derive(Clone, Copy)]
pub(crate) enum ButtonKind { Primary, Danger, Ghost }

fn place_icon(kind: PlaceKind) -> &'static str {
    match kind {
        PlaceKind::Home => "fm/sidebar-home.svg",
        PlaceKind::Desktop => "fm/sidebar-monitor.svg",
        PlaceKind::Documents => "fm/sidebar-document.svg",
        PlaceKind::Downloads => "fm/sidebar-download.svg",
        PlaceKind::Pictures => "fm/sidebar-picture.svg",
        PlaceKind::Music => "fm/sidebar-music.svg",
        PlaceKind::Videos => "fm/sidebar-video.svg",
        PlaceKind::Drive => "fm/sidebar-drive.svg",
        PlaceKind::RemovableDrive => "fm/sidebar-usb.svg",
        PlaceKind::NetworkDrive => "fm/sidebar-server.svg",
    }
}

/// Shared sidebar row state. Keep dimensions and text contrast stable; active
/// rows retain their accent on hover and all actionable rows have press feedback.
fn sidebar_row_style(row: Stateful<Div>, active: bool) -> Stateful<Div> {
    #[cfg(all(test, target_os = "linux"))]
    let row = row.child(crate::layout_smoke::probe("location"));
    row.relative().rounded(px(ui::CONTROL_RADIUS)).cursor_pointer()
        .text_color(rgb(if active { TEXT } else { TEXT_MUTED }))
        .when(active, |row| row.bg(rgb(ACCENT_SOFT)).child(focus_mark()))
        .when(!active, |row| row.hover(|style| style.bg(rgb(HOVER)).text_color(rgb(TEXT))))
        .active(|style| style.bg(rgb(PRESSED)).text_color(rgb(TEXT)))
}

/// Use the same distinguishing parent as the tabs. Keep room for the
/// actual folder at the end, even when the project name is very long.
fn sidebar_destination(path: &Path, title: String) -> Div {
    let label = div().flex_1().min_w_0().truncate();
    let leaf = browser::display_name(path);
    let Some(context) = title.strip_suffix(&leaf).and_then(|s| s.strip_suffix(" · ")) else {
        return label.child(title);
    };
    let context = div().min_w_0().truncate().text_size(px(ui::SECONDARY_TEXT)).child(context.to_owned());
    #[cfg(all(test, target_os = "linux"))]
    let context = context.relative().child(crate::layout_smoke::probe("sidebar-context"));
    label.flex().items_center().gap_1().child(context)
        .child(div().flex_none().max_w(px(88.)).truncate().child(format!("· {leaf}")))
}

fn entry_icon(entry: &Entry) -> (&'static str, u32) {
    if entry.is_directory {
        ("fm/folder-fill.svg", FOLDER)
    } else {
        file_icon(entry.extension().as_deref())
    }
}

impl Explorer {
    // ---------------------------------------------------------------- tabs

    fn pane_tab_titles(&self, group: GroupId) -> Vec<String> {
        let current = self.browser.group(group).unwrap();
        let mut paths: Vec<_> = current.tabs.iter().map(|tab| tab.pane.path.clone()).collect();
        paths.extend(self.browser.groups.iter().filter(|peer| peer.id != group)
            .map(|peer| peer.tabs[peer.active_tab].pane.path.clone()));
        let mut titles = tab_titles(&paths);
        titles.truncate(current.tabs.len());
        titles
    }

    // The active tab and its path form one surface in either colour scheme.
    pub(crate) fn pane_chrome(&self, group: GroupId) -> PaneChrome {
        let light = is_light();
        let (night,day) = accents();
        crate::palette::pane_chrome(light,if light { day } else { night },
            self.browser.groups.len() > 1,group == self.browser.active)
    }

    fn tab_strip(&mut self, group: GroupId, cx: &mut Context<Self>) -> AnyElement {
        let metrics = ui::panels(self.compact_panels);
        let tabs = &self.browser.group(group).unwrap().tabs;
        let active_index = self.browser.group(group).unwrap().active_tab;
        let titles = self.pane_tab_titles(group);
        let project = self.browser.group(group).and_then(|g|g.project.as_ref()).map(|p|p.name.clone());
        let (badge_max,tab_max) = if project.is_some() {
            ui::project_header_limits(self.pane_width_for(group))
        } else { (0.,200.) };
        let scroll = self.tab_scroll.entry(group).or_default().clone();
        let keep = self.motion.close_slot.filter(|(owner, _, _, _)| *owner == group);
        let hold = keep.filter(|(_, index, id, _)| tabs.get(*index).is_some_and(|tab| tab.id() == *id)
            && self.motion.tab_reorder.target.is_none());
        if keep.is_some() && hold.is_none() { self.motion.close_slot = None; }
        let reveal = (active_index, tabs.len(), tabs[active_index].id(), tabs[active_index].pinned);
        let gap = self.motion.tab_gap(group);
        if self.tab_reveal.get(&group) != Some(&reveal) {
            if hold.is_none() {
                // During a close the shrinking spacer occupies a child index.
                let child = active_index + usize::from(gap.is_some_and(|(i, _)| i <= active_index));
                scroll.scroll_to_item(child);
            }
            // A growing tab can be visible at its initial width but clipped
            // once its title and close button reach their final positions.
            // Commit the reveal only when layout stops changing.
            if gap.is_none() && self.motion.tab_opening(group, active_index).is_none() {
                self.tab_reveal.insert(group,reveal);
            } else {
                self.tab_reveal.remove(&group);
                self.motion.late_frame.set(true);
            }
        }
        let wheel = scroll.clone();
        let widths=(0..tabs.len()).map(|i|crate::motion::tab_place(&scroll,i).map_or(120.,|(_,w)|w)).collect::<Vec<_>>();
        let (tab_offsets,extra_width,reordering)=self.motion.tab_reorder.sample(group,&widths,std::time::Instant::now(),crate::theme::animations());
        if reordering {self.motion.late_frame.set(true);}
        let preview=self.motion.tab_reorder.target.filter(|t|t.to==group);
        let drag_scroll=scroll.clone();
        let count=tabs.len();
        // The active tab's line slides from tab to tab. Where the tabs are is
        // known from the last frame's layout, kept by the strip's scroll
        // handle (GPUI hands a scrolled strip's children nowhere else); while
        // that does not match the tabs (one just opened or closing) the tab
        // draws its own line in place.
        let focused_strip = group==self.browser.active && !self.cards.shown_in(group);
        let stable_strip = focused_strip && gap.is_none() && preview.is_none() && !reordering;
        let laid_out = self.motion.tabs_drawn(group, tabs.len(), stable_strip);
        let line = laid_out
            .then(|| crate::motion::tab_place(&scroll, active_index)).flatten()
            .map(|(x, width)| self.motion.tab_line(group, x + 10., (width - 20.).max(0.)));
        let mut strip = div()
            .id(SharedString::from(format!("tabs-{}",group.0)))
            .flex_1().min_w_0().h_full().flex().items_end().gap_1().px_1()
            .overflow_x_scroll().track_scroll(&scroll)
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if !*hovered && this.motion.close_slot.is_some_and(|(id, _, _, _)| id == group) {
                    this.motion.close_slot = None;
                    this.tab_reveal.remove(&group);
                    cx.notify();
                }
            }))
            .on_scroll_wheel(cx.listener(move |this,event: &gpui::ScrollWheelEvent,window,cx| {
                cx.stop_propagation();
                if this.interface_modal() || this.renaming.is_some() || cx.has_active_drag() { return; }
                let delta=event.delta.pixel_delta(px(32.));
                if event.modifiers.shift || delta.x.abs() >= delta.y.abs() {
                    let x=(wheel.offset().x+delta.x+delta.y).min(px(0.)).max(-wheel.max_offset().x);
                    wheel.set_offset(gpui::point(x,px(0.))); window.refresh();
                    return;
                }
                if event.modifiers.control || event.modifiers.alt || event.modifiers.platform { return; }
                let Some(g) = this.browser.group(group) else { return };
                let index = g.active_tab;
                let len = g.tabs.len();
                if len < 2 { return; }
                if matches!(event.delta, gpui::ScrollDelta::Pixels(_)) {
                    let now = std::time::Instant::now();
                    let (owner,last,acc) = this.tab_wheel.get_or_insert((group,now,0.));
                    let dy = f32::from(delta.y);
                    if *owner != group || now.duration_since(*last).as_millis() > 250 || *acc * dy < 0. { *acc = 0.; }
                    *owner = group; *last = now; *acc += dy;
                    if acc.abs() < 32. { return; }
                    *acc = 0.;
                }
                let next = if delta.y > px(0.) { index.saturating_sub(1) } else { (index+1).min(len-1) };
                if next != index {
                    this.switch_group_tab(group,next,cx);
                    window.focus(&this.focus_handle,cx);
                }
            }))
            .on_mouse_down(MouseButton::Left,cx.listener(move |this,event: &MouseDownEvent,_,cx| {
                if event.click_count==2 { this.focus_group(group,cx); this.add_tab(cx); }
            }))
            .drag_over::<TabDrag>(|style,_,_,_|style)
            .on_drag_move::<TabDrag>(cx.listener(move |this,event:&gpui::DragMoveEvent<TabDrag>,window,cx| {
                if this.browser.group(group).is_none_or(|g|g.tabs.len()!=count) {this.motion.tab_reorder.reset();cx.stop_active_drag(window);return;}
                if this.motion.tab_gap(group).is_some() {return;}
                let drag=event.drag(cx);
                // Direct children are stationary layout slots; their contents can move.
                let x=(event.event.position.x-event.bounds.origin.x-drag_scroll.offset().x)/px(1.);
                let boundary=(0..count).find(|&i|crate::motion::tab_place(&drag_scroll,i).is_some_and(|(left,width)|x<left+width/2.)).unwrap_or(count);
                let width=this.tab_scroll.get(&drag.group).and_then(|scroll|crate::motion::tab_place(scroll,drag.index)).map_or(120.,|(_,w)|w);
                let target=crate::tab_reorder::Target{from:drag.group,index:drag.index,to:group,boundary,width};
                if this.motion.tab_reorder.set_target(target,event.bounds.contains(&event.event.position)) {cx.notify();}
            }))
            .on_drop(cx.listener(move |this,drag: &TabDrag,_,cx| {
                cx.stop_propagation();
                let count=this.browser.group(group).map(|g|g.tabs.len()).unwrap_or(0);
                let index=this.motion.tab_reorder.destination(group,drag.group,drag.index,count).unwrap_or(count);
                this.move_tab_to(drag,group,index,cx);
            }));
        let focused=group==self.browser.active;
        // With the project card open no tab is the current one: the card is.
        let card_open=self.cards.shown_in(group);
        for (index,tab) in tabs.iter().enumerate() {
            if let Some((_, width)) = gap.filter(|(at, _)| *at == index) {
                strip = strip.child(div().flex_none().h(px(metrics.tabs - 2.)).w(px(width)));
            }
            let opening = self.motion.tab_opening(group, index);
            let active=index==active_index && !card_open;
            let closable=(tabs.len()>1 || self.browser.groups.len()>1) && !tab.pinned;
            let loading = !self.dirs.cache.contains_key(&tab.pane.path)
                && self.dirs.loading_ms(&tab.pane.path).is_some_and(|ms| ms >= 150);
            let (tab_id, tip) = tab_identity(tab);
            let offset=tab_offsets.get(index).copied().unwrap_or(0.);
            let dragged=preview.is_some_and(|t|t.from==group && t.index==index);
            let tab_element=div().id(tab_id).group("tab").relative().flex_none().h(px(metrics.tabs - 2.))
                .min_w(px(96.)).max_w(px(tab_max)).pl_2().pr_1().flex().items_center().gap_2()
                .when_some(hold.filter(|(_, slot, _, _)| *slot == index), |tab, (_, _, _, width)|
                    tab.min_w(px(width)).max_w(px(width)))
                .font_weight(gpui::FontWeight::MEDIUM).rounded_t(px(7.)).cursor_pointer().left(px(offset))
                .when(dragged,|tab|tab.opacity(0.3))
                // Held under dragged files it fills up until it opens.
                .children(item_overlays(None, self.spring_fill(&crate::spring::SpringTarget::Tab(group, index))))
                // A new tab widens into its place.
                .when_some(opening,|tab,open|tab.min_w(px(96.*open)).max_w(px(tab_max*open)).overflow_hidden().opacity(open))
                .when(active,|row|row.bg(gpui::rgb(self.pane_chrome(group).header)).text_color(rgb(if focused {TEXT} else {TEXT_MUTED})))
                .when(active && focused && line.is_none(),|row|row.child(div().absolute().top_0().left(px(10.)).right(px(10.)).h(px(2.))
                    .rounded(px(1.)).bg(rgb(ACCENT))))
                .when(!active,|row|row.text_color(rgb(TEXT_MUTED)).hover(|style|style.bg(rgb(HOVER)).text_color(rgb(TEXT))))
                .tooltip(move |window,cx|Tooltip::new(tip.clone()).build(window,cx))
                .when(!tab.pinned, |row|row.child(small_icon(if loading { "fm/loader.svg" } else { "fm/folder-fill.svg" },
                    if loading { ACCENT } else if active && focused { FOLDER } else { TEXT_DIM })))
                .when(tab.pinned, |row| {
                    let away = tab.pin_path.as_ref().is_some_and(|p| p != &tab.pane.path);
                    row.child(div().id(("tab-home",tab.id())).flex_none().size(px(20.)).rounded_sm()
                        .flex().items_center().justify_center()
                        .child(small_icon(if loading {"fm/loader.svg"} else {"fm/home.svg"}, if away {TEXT_MUTED} else {ACCENT}))
                        .when(away, |button|button.hover(|style|style.bg(rgb(PRESSED)))
                            .tooltip(|window,cx|Tooltip::new("К закреплённой папке (Alt+Home)").build(window,cx))
                            .on_click(cx.listener(move |this,_,window,cx| {
                                cx.stop_propagation();
                                this.return_to_pin(group,index,cx);
                                window.focus(&this.focus_handle,cx);
                            }))))
                })
                .child(div().flex_1().min_w_0().truncate().child(titles[index].clone()))
                .when(closable,|row|row.child(div().id(("tab-close",tab.id())).flex_none().size(px(20.)).rounded_sm()
                    .flex().items_center().justify_center().invisible().group_hover("tab",|style|style.visible())
                    .when(active,|row|row.visible()).hover(|style|style.bg(rgb(PRESSED)))
                    .child(small_icon("fm/x.svg",TEXT_MUTED))
                    .on_click(cx.listener(move |this,_,_,cx| {cx.stop_propagation();this.close_tab_impl(group,index,true,cx);}))))
                .on_click(cx.listener(move |this,_,window,cx| {
                    cx.stop_propagation();
                    this.switch_group_tab(group,index,cx);
                    window.focus(&this.focus_handle,cx);
                }))
                .when(index!=active_index,|tab|tab.on_mouse_move(cx.listener(move |this,_,_,cx| this.spring_hover(crate::spring::SpringTarget::Tab(group,index),cx))))
                // A tab only opens under dragged files; releasing there does nothing.
                .on_mouse_move(cx.listener(|this,_,_,cx| this.drag_over(crate::DropAt::Nothing,cx)))
                .on_drag(TabDrag {group,index,title:titles[index].clone()},|drag: &TabDrag,position,_,cx|
                    cx.new(|_|FileDragPreview::new(drag.title.clone(),position,None)))
                .on_mouse_down(MouseButton::Middle,cx.listener(move |this,_,_,cx| {cx.stop_propagation();this.close_tab_impl(group,index,true,cx);} ))
                .on_mouse_down(MouseButton::Left,cx.listener(|_,_,_,cx|cx.stop_propagation()))
                .on_mouse_down(MouseButton::Right,cx.listener(move |this,event: &MouseDownEvent,_,cx| {
                    this.focus_group(group,cx);
                    this.open_menu(event.position,MenuTarget::Tab(group,index),cx);
                }));
            #[cfg(all(test, target_os="linux"))]
            let tab_element = tab_element.when(active && focused,|tab| tab.child(crate::layout_smoke::probe("focused-tab")));
            strip=strip.child(div().id(("tab-slot",index)).relative().flex_none().h(px(metrics.tabs - 2.)).child(tab_element));
        }
        if extra_width>0.01 {strip=strip.child(div().flex_none().h(px(metrics.tabs - 2.)).w(px(extra_width)));}
        if let Some((_, width)) = gap.filter(|(at, _)| *at >= tabs.len()) {
            strip = strip.child(div().flex_none().h(px(metrics.tabs - 2.)).w(px(width)));
        }
        if let Some(target)=preview.filter(|t|t.from!=group) {
            let boundary=target.boundary.min(tabs.len());
            let x=crate::motion::tab_place(&scroll,boundary).map(|(x,_)|x)
                .or_else(||tabs.len().checked_sub(1).and_then(|i|crate::motion::tab_place(&scroll,i)).map(|(x,w)|x+w+4.)).unwrap_or(4.);
            strip=strip.relative().child(div().absolute().left(px(x)).bottom_0().w(px(target.width)).h(px(metrics.tabs - 4.))
                .rounded_t(px(4.)).bg(crate::theme::accent_alpha(0x18)).border_1().border_color(rgb(ACCENT)));
        }
        if let Some((x, width)) = line {
            strip = strip.relative().child(div().absolute().top(px(2.)).left(px(x)).w(px(width)).h(px(2.)).rounded(px(1.)).bg(rgb(ACCENT)));
        }
        // Never wider than its pane: overflowing tabs scroll inside the strip.
        div().h(px(metrics.tabs)).w_full().flex_none().min_w_0().overflow_hidden().flex().items_center().bg(self.window_material.tab_rail_bg())
            .when_some(project, |bar,name| bar.child(div().id(SharedString::from(format!("project-{}",group.0)))
                .relative().flex_none().max_w(px(badge_max)).h(px(24.)).ml_1().pl_2().pr_0p5().flex().items_center().gap_1p5()
                .rounded(px(ui::CONTROL_RADIUS)).bg(rgb(if card_open {SURFACE} else {ACCENT_SOFT})).text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT)).cursor_pointer()
                // Open card: the name is the current "tab", marked like one.
                .when(card_open && focused,|chip|chip.child(div().absolute().bottom(px((24. - metrics.tabs) / 2.)).left(px(10.)).right(px(10.)).h(px(2.))
                    .rounded(px(1.)).bg(rgb(ACCENT))))
                .tooltip({let name=name.clone(); move |window,cx|Tooltip::new(if card_open {format!("Проект «{name}»: щелчок — вернуться к папкам")} else {format!("Проект «{name}»: щелчок — карточка проекта")}).build(window,cx)})
                .on_click(cx.listener(move |this,_,_,cx|this.toggle_project_card(group,cx)))
                .child(small_icon("fm/layers.svg",ACCENT))
                .child(div().min_w_0().truncate().child(name))
                .child(div().id(SharedString::from(format!("project-close-{}",group.0))).flex_none().size(px(20.)).rounded_sm()
                    .flex().items_center().justify_center().hover(|style|style.bg(rgb(PRESSED)))
                    .child(small_icon("fm/x.svg",TEXT_MUTED))
                    .tooltip(|window,cx|Tooltip::new("Закрыть проект — вернуть прежние вкладки").build(window,cx))
                    .on_click(cx.listener(move |this,_,_,cx| {cx.stop_propagation();this.close_project(group,cx);})))))
            .child(strip)
            // After the strip is laid out: a line behind its tab (renamed,
            // added, the window resized), or a strip just changed, asks for
            // one more frame.
            .child({
                let (lines, waiting, drawn) = (self.motion.tab_lines.clone(), stable_strip && !laid_out, line.is_some());
                // A narrower pane can hide the same active tab without
                // changing its identity. Respect an intentional scroll away.
                let old_width = scroll.bounds().size.width;
                let keep_visible = hold.is_none() && gap.is_none() && preview.is_none() && !reordering
                    && !card_open && crate::motion::tab_fully_visible(&scroll,active_index);
                gpui::canvas(move |_, window, _| {
                    // Only the strip that draws the line: another pane's old
                    // line must not ask for frames forever.
                    let behind = drawn && crate::motion::tab_place(&scroll, active_index)
                        .is_some_and(|(x, width)| crate::motion::line_behind(&lines, group, x + 10., (width - 20.).max(0.)));
                    let clipped = keep_visible && scroll.bounds().size.width < old_width
                        && !crate::motion::tab_fully_visible(&scroll,active_index);
                    if clipped { scroll.scroll_to_item(active_index); }
                    if waiting || behind || clipped { window.request_animation_frame(); }
                }, |_, _, _, _| {}).absolute().size_0()
            })
            .child(icon_button("new-tab","fm/plus.svg","Новая вкладка (Ctrl+T)",false,true).h(px(metrics.control))
                .on_click(cx.listener(move |this,_,_,cx| {this.focus_group(group,cx);this.add_tab(cx);})))
            .child(icon_button("tab-list","fm/chevron-down.svg","Все вкладки",false,true).h(px(metrics.control))
                .on_mouse_down(MouseButton::Left,cx.listener(move |this,event: &MouseDownEvent,window,cx| {
                    cx.stop_propagation(); this.focus_group(group,cx); window.focus(&this.focus_handle,cx);
                    this.open_menu(event.position,MenuTarget::TabList(group),cx);
                })))
            .into_any_element()
    }

    fn move_tab_to(&mut self, drag: &TabDrag, group: GroupId, index: usize, cx: &mut Context<Self>) {
        self.motion.tab_reorder.reset();
        self.remember_navigation_view();
        if let Err(error)=self.browser.move_tab(drag.group,drag.index,group,index) {self.status=error.to_string();cx.notify();return;}
        self.prune_group_state(); self.request_navigation_restore();
        self.marquee=None; self.context_menu=None; self.reset_navigation_input(); self.close_search(); cx.notify();
    }

    fn group_view(&mut self, group: GroupId, cx: &mut Context<Self>) -> AnyElement {
        let now=std::time::Instant::now();
        let tab_id = self.browser.group(group).map_or(0, |g|g.tabs[g.active_tab].id());
        let scope_key = (tab_id as usize, 0);
        if self.motion.scope_tab(group, tab_id) {
            self.column_reveal_keys.remove(&group);
            self.smooth.cancel_group(group.0);
        }
        self.manual_drag.landings.scope(group.0,&self.pane_path(group),scope_key);
        if let Some(spatial)=self.motion.spatial.get(&group){spatial.scope(scope_key);}
        // The mode is already live. Consume this handover exactly once, even
        // when there is no geometry (empty, loading, or animations disabled).
        let reveal = self.motion.modes.remove(&group).and_then(|change| {
            let current = self.pane_path(group);
            if !change.belongs_to(tab_id, &current) { return None; }
            let animate = change.animate && crate::theme::animations() && self.renaming.is_none()
                && self.marquee.is_none() && !self.dragging_files(cx);
            if let Some(spatial) = self.motion.spatial.get(&group) {
                if animate && !self.miller(group) { spatial.begin(&current, now); } else { spatial.cancel(); }
            }
            // A chain of columns is one viewport, not a list in its last folder.
            if animate && self.miller(group) {
                self.motion.change_content(group, tab_id, current.clone(), 1.);
            } else {
                self.motion.content.remove(&group);
            }
            let selected = if group == self.active_side() { self.selected.as_deref() } else { None };
            change.destination(selected).map(|anchor| (current, anchor))
        });
        // Queue the reveal before building the destination list, so its first
        // measured geometry already includes the selected file's scroll offset.
        let anchor_scroll=reveal.and_then(|(folder,anchor)|{
            let (listing,order)=self.folder_view(group,&folder)?;
            let position=order.iter().position(|&i|listing.entries[i].path==anchor)?;
            let columns=if self.thumbs_view(group){crate::thumbs::columns(self.pane_width_for(group))}else{1};
            let spatial=self.motion.spatial.get(&group).filter(|m|m.active()).cloned();
            let token=spatial.as_ref().map(|m|m.prepare_anchor_scroll());
            let handle=self.scroll_handle(group,&folder);
            handle.scroll_to_item(position/columns,gpui::ScrollStrategy::Nearest);
            spatial.zip(token).map(|(spatial,token)|(spatial,token,handle))
        });
        let tabs=self.tab_strip(group,cx);
        // The project card takes the pane's place: no address row, no list.
        let card=self.cards.shown_in(group);
        let navigation=if card {div().into_any_element()} else {self.nav_row(group,cx).into_any_element()};
        if card {self.manual_drag.landings.cancel(group.0);self.motion.spatial.remove(&group);self.motion.column_presence.remove(&group);self.motion.column_reveals.remove(&group);self.column_reveal_keys.remove(&group);}
        let allow_change = !card && crate::theme::animations() && self.renaming.is_none()
            && self.marquee.is_none() && self.column_resize.is_none() && !self.dragging_files(cx);
        let folder = self.pane_path(group);
        let (dx,alpha,outgoing) = self.motion.content_frame(group,tab_id,&folder,now,allow_change);
        let body=if card {self.project_card_view(cx)} else {self.pane(group,cx)};
        let spatial=self.motion.spatial.get(&group).cloned();
        if let Some(spatial)=&spatial {spatial.scope(scope_key);}
        let landing_state=self.manual_drag.landings.clone();
        let landing_ghosts=if crate::theme::animations(){landing_state.ghosts(group.0,&self.pane_path(group),now)}else{Vec::new()};
        let measuring=spatial.as_ref().is_some_and(|m|m.measuring());
        let ghosts=spatial.as_ref().map_or_else(Vec::new,|m|m.ghosts(&self.pane_path(group),now));
        // Keep a solid base under both sides of a fading document.
        let body=div().relative().flex_1().min_h_0().overflow_hidden().bg(rgb(SURFACE))
            .children(outgoing.into_iter().map(|row| {
                let cut = self.cut.contains(&row.path);
                spatial_ghost(row, cut, None)
            }))
            .child(div().relative().left(px(dx)).size_full().opacity(if measuring{0.001}else{alpha}).child(body))
            .children(ghosts.into_iter().map(|ghost|{let fill = self.pane_highlights(group, &ghost.path).then_some(if group == self.active_side() { ACCENT_SOFT } else { PRESSED }); let cut = self.cut.contains(&ghost.path); spatial_ghost(ghost, cut, fill)}))
            .when(measuring,|body|body.child(crate::popup_motion::shield()))
            .children(landing_ghosts.into_iter().map(landing_ghost))
            .on_prepaint(move|bounds,_,_| {
                use crate::spatial_motion::{Geometry,Position};
                landing_state.viewport(group.0,crate::landing_motion::Rect{x:bounds.origin.x/px(1.),y:bounds.origin.y/px(1.),
                    w:bounds.size.width/px(1.),h:bounds.size.height/px(1.)});
                if let Some(spatial)=&spatial {spatial.viewport(Geometry{origin:Position{x:bounds.origin.x/px(1.),y:bounds.origin.y/px(1.)},
                    size:Position{x:bounds.size.width/px(1.),y:bounds.size.height/px(1.)}});}
            });
        div().id(SharedString::from(format!("group-{}",group.0))).size_full().min_w_0().min_h_0()
            .flex().flex_col().overflow_hidden().border_1()
            .border_color(gpui::rgb(self.pane_chrome(group).frame))
            .on_mouse_down(MouseButton::Left,cx.listener(move |this,_,_,cx|this.focus_group(group,cx)))
            .child(tabs).child(navigation).child(body)
            .when_some(anchor_scroll,|root,(spatial,token,handle)|root.on_prepaint(move|_,_,cx|{
                let spatial=spatial.clone();let handle=handle.clone();
                // Parent prepaint precedes the list. Defer until the complete
                // frame has applied the queued scroll, then accept that offset.
                cx.defer(move|_|{
                    let state=handle.0.borrow();
                    if state.deferred_scroll_to_item.is_none() {
                        let offset=state.base_handle.offset();
                        spatial.finish_anchor_scroll(token,crate::spatial_motion::Position{x:offset.x/px(1.),y:offset.y/px(1.)});
                    }else{
                        // A missing/replaced list must not suppress real scrolling.
                        spatial.cancel();
                    }
                });
            }))
            .into_any_element()
    }

    fn layout_view(&mut self, node: &Node, viewport:(u32,u32), instant:bool, cx: &mut Context<Self>) -> AnyElement {
        let (rects,moving)=self.motion.layout.sample(node,viewport,instant,std::time::Instant::now());
        if moving {self.motion.late_frame.set(true);}
        let weak=cx.weak_entity();
        let mut scene=div().id("pane-scene").relative().size_full().min_w_0().min_h_0().overflow_hidden()
            // The rail must see the same background even while panes move.
            .on_prepaint(move |bounds,_,cx| {
                let weak=weak.clone();cx.defer(move |cx|{let _=weak.update(cx,|this,_|this.motion.layout.bounds=Some(bounds));});
            });
        for id in self.browser.leaves() {
            let Some(r)=rects.get(&id) else {continue};
            scene=scene.child(div().id(SharedString::from(format!("pane-slot-{}",id.0))).absolute()
                .left(gpui::relative(r.x)).top(gpui::relative(r.y)).w(gpui::relative(r.w)).h(gpui::relative(r.h))
                .overflow_hidden().child(self.group_view(id,cx))
                .when(self.motion.layout.closing==Some(id),|v|v.child(div().absolute().inset_0().occlude()
                    .on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right,|_,_,cx|cx.stop_propagation()))));
        }
        // Dividers use the same live geometry; while panels are travelling a
        // drag first settles them, then resizes directly without easing.
        if !moving && self.motion.layout.closing.is_none() {
            for d in crate::layout_motion::geometry(node).1 {
                let horizontal=d.axis==Axis::Horizontal;let r=d.rect;
                let dragging = matches!(&self.motion.layout.drag,
                    Some(crate::layout_motion::Drag::Split { path, .. }) if path == &d.path);
                let handle=div().id(SharedString::from(format!("pane-divider-{:?}",d.path))).absolute()
                    .when(horizontal,|v|v.left(gpui::relative(r.x+r.w*d.ratio)).top(gpui::relative(r.y))
                        .ml(px(-3.)).w(px(6.)).h(gpui::relative(r.h)).cursor_col_resize())
                    .when(!horizontal,|v|v.top(gpui::relative(r.y+r.h*d.ratio)).left(gpui::relative(r.x))
                        .mt(px(-3.)).h(px(6.)).w(gpui::relative(r.w)).cursor_row_resize())
                    .group("resize-handle").child(resize_mark(horizontal, dragging))
                    .on_mouse_down(MouseButton::Left,cx.listener(move|this,event:&MouseDownEvent,_,cx|{
                        cx.stop_propagation();if this.interface_modal(){return;}
                        if event.click_count == 2 {
                            this.motion.layout.drag = None;
                            this.browser.set_ratio(&d.path, 0.5);
                            cx.notify();
                            return;
                        }
                        let Some(bounds)=this.motion.layout.bounds else{return};
                        let span=if horizontal {bounds.size.width/px(1.)*r.w}else{bounds.size.height/px(1.)*r.h};
                        this.motion.layout.drag=Some(crate::layout_motion::Drag::Split{path:d.path.clone(),axis:d.axis,
                            start:if horizontal {event.position.x/px(1.)}else{event.position.y/px(1.)},ratio:d.ratio,span});
                    }));
                scene=scene.child(handle);
            }
        }
        scene.into_any_element()
    }

    /// Ends a list column drag and keeps the widths for the next start.
    pub(crate) fn finish_list_resize(&mut self) {
        let Some((side, ..)) = self.list_resize.take() else { return };
        self.keep_list_widths(side);
    }

    fn keep_list_widths(&mut self, side: GroupId) {
        // Panes still on the old shared widths keep them: only this one changed.
        for id in self.browser.leaves() {
            if id != side && !self.pane_list_widths.contains_key(&id) {
                self.pane_list_widths.insert(id, self.list_widths);
            }
        }
        // The last widths set start new panes, now and after a restart.
        self.list_widths = self.list_widths_for(side);
        if let Some(store)=&self.workspaces {
            let [a,b,c,d]=self.list_widths;
            let _=store.set_value(crate::LIST_WIDTHS, &format!("{a:.0},{b:.0},{c:.0},{d:.0}"));
        }
    }

    pub(crate) fn finish_column_resize(&mut self) {
        let Some(resize) = self.column_resize.take() else { return };
        if (resize.width - resize.start_width).abs() > 0.5 {
            self.set_column_width(resize.group, resize.tab, resize.folder, Some(resize.width));
        }
        self.column_reveal_keys.remove(&resize.group);
    }

    fn set_column_width(&mut self, group: GroupId, tab: u64, folder: PathBuf, width: Option<f32>) {
        if let Some(group_state) = self.browser.group_mut(group) {
            if let Some(target) = group_state.tabs.get_mut(group_state.active_tab).filter(|t| t.id() == tab) {
                target.set_column_width(folder, width);
                self.motion.column_reveals.remove(&group);
                self.column_reveal_keys.remove(&group);
            }
        }
    }

    fn fit_miller_column(&mut self, group: GroupId, tab: u64, folder: &Path, window: &mut Window) {
        let Some((listing, order)) = self.folder_view(group, folder) else { return; };
        let font = window.text_style().font();
        let system = window.text_system().clone();
        let measure = |text: &str, size: f32| -> f32 {
            let run = gpui::TextRun { len: text.len(), font: font.clone(), color: gpui::black(), background_color: None,
                underline: None, strikethrough: None, letter_spacing: None };
            system.shape_line(text.to_string().into(), px(size), &[run], None).width / px(1.)
        };
        let title = browser::display_name(folder);
        let mut widest = measure(&title, ui::SECONDARY_TEXT) + 24.;
        for &index in order.iter().take(5000) {
            let entry = &listing.entries[index];
            let mut reserved = 48.; // padding, icon, gap, border, resize grip
            if entry.is_directory { reserved += 24.; }
            if self.label_of(&entry.path).is_some() { reserved += 14.; }
            match self.stack_role(group, folder, &entry.path) {
                Some(Stacked::Head { label, others, .. }) => reserved += measure(&format!("{label} +{others}"), ui::CAPTION_TEXT) + 42.,
                Some(Stacked::Member { label, .. }) => reserved += measure(&label, ui::CAPTION_TEXT) + 34.,
                None => {}
            }
            widest = widest.max(measure(&entry.name, ui::BODY_TEXT) + reserved);
            if widest >= crate::layout::COLUMN_MAX { break; }
        }
        self.set_column_width(group, tab, folder.to_path_buf(), Some(widest.ceil().clamp(crate::layout::COLUMN_MIN, crate::layout::COLUMN_MAX)));
    }

    pub(crate) fn open_tour(&mut self, cx: &mut Context<Self>) {
        self.palette=None; self.settings=None; self.context_menu=None; self.about_open=false;
        self.tour=Some(0); cx.notify();
    }
    /// Closing the tour, finished or skipped, means it was seen.
    pub(crate) fn close_tour(&mut self, cx: &mut Context<Self>) {
        self.tour=None;
        if let Some(store)=&self.workspaces { let _=store.set_flag(crate::TOUR_SEEN); }
        cx.notify();
    }
    /// One page of workflows, topics on the left,
    /// closed with one button or Esc.
    fn tour_view(&self, _step: usize, phase:crate::popup_motion::Phase, window:&Window, cx: &mut Context<Self>) -> AnyElement {
        let (card_width,card_height)=ui::dialog_geometry(window.viewport_size().width/px(1.),window.viewport_size().height/px(1.),520.,f32::MAX);
        let mut list = div().flex().flex_col().gap_3();
        for (heading, rows) in TOUR {
            let mut group = div().flex().flex_col()
                .child(div().pb_1().text_size(px(ui::CAPTION_TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(TEXT_DIM))
                    .child(*heading));
            for (keys, action) in *rows {
                group = group.child(div().flex().items_start().gap_3().py(px(3.)).text_size(px(ui::BODY_TEXT)).line_height(px(18.))
                    .child(div().w(px(130.)).flex_none().text_color(rgb(TEXT_MUTED)).child(*keys))
                    .child(div().flex_1().min_w_0().text_color(rgb(TEXT)).child(*action)));
            }
            list = list.child(group);
        }
        let card = div().id("tour").w(px(card_width)).max_h(px(card_height)).min_h_0().p_5().flex().flex_col().gap_4()
            .rounded(px(ui::OVERLAY_RADIUS)).bg(rgb(RAISED)).border_1().border_color(rgb(BORDER_STRONG))
            .shadow(overlay_shadow(true))
            .on_mouse_down(MouseButton::Left, |_,_,cx| cx.stop_propagation())
            .child(div().text_size(px(ui::DIALOG_TITLE_TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child("Основные приёмы"))
            .child(div().id("tour-content").min_h_0().flex_1().overflow_y_scroll().child(list))
            .child(div().pt_1().flex_none().flex().items_center().gap_2()
                .child(div().flex_1().min_w_0().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_DIM))
                    .child("Открыть снова: «?» вверху справа или Ctrl+K"))
                .child(text_button("tour-next", "Понятно", ButtonKind::Primary)
                    .on_click(cx.listener(|this,_,_,cx| this.close_tour(cx)))));
        crate::popup_motion::backdrop("tour-backdrop").flex().items_center().justify_center()
            .bg(modal_backdrop())
            .child(card.mt(px(6.*(1.-phase.alpha))))
            .opacity(phase.alpha).when(phase.closing,|view|view.child(crate::popup_motion::shield()))
            .into_any_element()
    }

    fn comparison_view(&self, comparison:&crate::compare::Comparison, phase:crate::popup_motion::Phase, cx: &mut Context<Self>) -> AnyElement {
        use filemanager_core::folder_compare::Difference::*;
        let (to_right, to_left) = (comparison.count(true), comparison.count(false));
        let body: AnyElement = match &comparison.rows {
            None => div().p_4().text_color(rgb(TEXT_DIM)).child(if comparison.preparing { "Готовим копирование… Esc — отменить" } else { "Сравниваем…" }).into_any_element(),
            Some(Err(error)) => div().p_4().text_color(rgb(DANGER)).child(format!("Сравнить не удалось: {error}")).into_any_element(),
            Some(Ok(rows)) if rows.is_empty() => div().p_4().text_color(rgb(SUCCESS)).child("Папки совпадают: имена, размеры и даты одинаковы.").into_any_element(),
            Some(Ok(rows)) => {
                // The plan covers all rows. Keep every one inspectable without
                // materializing thousands of GPUI children on every redraw.
                let rows = rows.clone();
                let list = uniform_list("comparison-rows",rows.len(),move |range,_,_| {
                    range.map(|index| {
                        let row = &rows[index];
                        let (mark, color, tip) = match row.difference {
                            OnlyLeft => ("→", ACCENT, "Только слева"),
                            OnlyRight => ("←", ACCENT, "Только справа"),
                            LeftNewer => ("→", SUCCESS, "Слева новее"),
                            RightNewer => ("←", SUCCESS, "Справа новее"),
                            SizeDiffers => ("≠", WARNING, "Разный размер"),
                            TypeDiffers => ("≠", WARNING, "Файл и папка"),
                        };
                        let (left, right) = crate::compare::side_labels(row);
                        let path = row.relative.display().to_string();
                        let line = div().relative().h(px(24.)).flex().items_center().gap_2().px_2().text_size(px(ui::SECONDARY_TEXT));
                        #[cfg(all(test, target_os="linux"))]
                        let line = line.child(crate::layout_smoke::probe("comparison-row"))
                            .when(index == 0, |row| row.child(crate::layout_smoke::probe("comparison-first")))
                            .when(index + 1 == rows.len(), |row| row.child(crate::layout_smoke::probe("comparison-last")));
                        line.child(div().w(px(18.)).flex_none().text_color(rgb(color)).child(mark))
                            .child(div().w(px(110.)).flex_none().text_color(rgb(TEXT_DIM)).truncate().child(tip))
                            .child(div().id(("comparison-path",index)).flex_1().min_w_0().truncate().text_color(rgb(TEXT))
                                .child(path.clone()).tooltip(move |window,cx| Tooltip::new(path.clone()).build(window,cx)))
                            .child(div().w(px(170.)).flex_none().truncate().text_color(rgb(TEXT_MUTED)).child(left))
                            .child(div().w(px(170.)).flex_none().truncate().text_color(rgb(TEXT_MUTED)).child(right))
                    }).collect::<Vec<_>>()
                }).track_scroll(&comparison.scroll).flex_1().min_h_0().pr(px(12.));
                div().relative().flex_1().min_h_0().flex().flex_col().overflow_hidden()
                    .child(list)
                    .child(div().absolute().inset_0().child(gpui_component::scroll::Scrollbar::vertical(&comparison.scroll)))
                    .into_any_element()
            }
        };
        let request = comparison.request_id;
        let footer = div().p_3().flex_none().flex().flex_col().gap_2().border_t_1().border_color(rgb(BORDER));
        let footer = if let Some(approval) = comparison.approval {
            let (direction, count, target) = if approval.to_right {
                ("вправо", to_right, &comparison.right)
            } else { ("влево", to_left, &comparison.left) };
            let path = target.display().to_string();
            footer
                .child(div().text_size(px(ui::SECONDARY_TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(DANGER))
                    .child(format!("Скопировать {direction} ({count})? Безвозвратных замен: {}. Корзины здесь нет.",approval.replacements)))
                .child(div().id("comparison-destination").text_size(px(ui::SECONDARY_TEXT)).truncate().text_color(rgb(TEXT))
                    .child(format!("Куда: {path}")).tooltip(move |window,cx| Tooltip::new(path.clone()).build(window,cx)))
                .child(div().flex().items_center().justify_between().gap_2()
                    .child(text_button("comparison-overwrite","Заменить безвозвратно",ButtonKind::Danger)
                        .on_click(cx.listener(move |this,_,_,cx| this.answer_sync(approval.token,true,cx))))
                    .child(text_button("comparison-cancel","Отмена",ButtonKind::Primary)
                        .on_click(cx.listener(move |this,_,_,cx| this.answer_sync(approval.token,false,cx)))))
        } else {
            footer
                .child(div().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_DIM))
                    .child("Сравнение по имени, размеру и дате. Новые версии заменят старые. Строки ≠ не копируются."))
                .child(div().flex().flex_wrap().items_center().justify_end().gap_2()
                    .child(text_button("comparison-again", "Сравнить снова", ButtonKind::Ghost)
                        .on_click(cx.listener(move |this,_,_,cx| this.rerun_comparison(request, cx))))
                    .child(text_button("comparison-left", format!("← Скопировать влево ({to_left})"), if to_left > 0 { ButtonKind::Primary } else { ButtonKind::Ghost })
                        .when(to_left > 0, |b| b.on_click(cx.listener(move |this,_,_,cx| this.request_sync(request,false,cx)))))
                    .child(text_button("comparison-right", format!("Скопировать вправо ({to_right}) →"), if to_right > 0 { ButtonKind::Primary } else { ButtonKind::Ghost })
                        .when(to_right > 0, |b| b.on_click(cx.listener(move |this,_,_,cx| this.request_sync(request,true,cx)))))
                    .child(text_button("comparison-close", "Закрыть", ButtonKind::Ghost)
                        .on_click(cx.listener(move |this,_,_,cx| this.close_comparison(request,cx)))))
        };
        let card = div().id("comparison").w(gpui::relative(0.85)).h(gpui::relative(0.85)).flex().flex_col()
            .rounded(px(ui::OVERLAY_RADIUS)).bg(rgb(RAISED)).border_1().border_color(rgb(BORDER_STRONG))
            .shadow(overlay_shadow(true))
            .on_mouse_down(MouseButton::Left, |_,_,cx| cx.stop_propagation())
            .child(div().p_3().flex().flex_col().gap_1().border_b_1().border_color(rgb(BORDER))
                .child(div().font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child("Сравнение папок"))
                .child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED)).truncate().child(format!("Слева: {}", comparison.left.display())))
                .child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED)).truncate().child(format!("Справа: {}", comparison.right.display()))))
            .child(div().h(px(24.)).flex().items_center().gap_2().px_2().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_DIM))
                .border_b_1().border_color(rgb(BORDER))
                .child(div().w(px(136.)).flex_none()).child(div().flex_1().child("Путь"))
                .child(div().w(px(170.)).flex_none().child("Слева")).child(div().w(px(170.)).flex_none().child("Справа")))
            .child(body)
            .child(footer);
        crate::popup_motion::backdrop("comparison-backdrop").flex().items_center().justify_center()
            .bg(modal_backdrop())
            .child(card.mt(px(6.*(1.-phase.alpha))))
            .opacity(phase.alpha).when(phase.closing,|view|view.child(crate::popup_motion::shield()))
            .into_any_element()
    }

    fn quick_look_view(&self, shell_alpha:f32, content_alpha:f32, loading:bool, window_width:f32, cx: &mut Context<Self>) -> AnyElement {
        use crate::quick_look::QuickContent;
        let look = self.quick_look.as_ref().unwrap();
        let path = look.path.clone();
        let name = browser::display_name(&path);
        // A picture or a page: the wheel enlarges it around the cursor, a
        // drag moves it, a double click switches between fitted and ×2.
        let zoomed = |file: &std::path::PathBuf, pose:(f32,gpui::Point<f32>), layer:bool| -> AnyElement {
            let (zoom,pan)=pose;
            let weak = cx.weak_entity();
            div().id("quick-look-frame").relative().size_full().overflow_hidden()
                .when(zoom > 1., |frame| frame.cursor_grab())
                .when(layer && look.pdf.page.is_some(), |frame|frame.cursor_text())
                .on_prepaint(move |bounds, _, cx| {
                    let weak = weak.clone();
                    cx.defer(move |cx| { let _ = weak.update(cx, |this, _| {
                        if let Some(look) = this.quick_look.as_mut() { look.frame = bounds; }
                    }); });
                })
                .on_scroll_wheel(cx.listener(|this, event: &gpui::ScrollWheelEvent, _, cx| {
                    let Some(look) = this.quick_look.as_mut() else { return };
                    let dy = event.delta.pixel_delta(px(20.)).y / px(1.);
                    if dy == 0. { return; }
                    // In step with the wheel: a notch is about ×1.15, a
                    // touchpad's many small deltas zoom smoothly.
                    look.zoom_at((dy * 0.0025).exp(), event.position);
                    cx.stop_propagation();
                    cx.notify();
                }))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let Some(look) = this.quick_look.as_mut() else { return };
                    look.grab=None;
                    look.pdf.release();
                    if event.click_count == 1 && !event.modifiers.alt &&
                        look.pdf.pointer(look.frame, look.zoom, look.pan, event.position,true) {
                        cx.notify();
                        return;
                    }
                    if event.click_count >= 2 {
                        look.zoom_at(if look.zoom > 1. { 0. } else { 2. }, event.position);
                    } else if look.zoom > 1. {
                        look.grab = Some(event.position);
                    }
                    cx.notify();
                }))
                .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                    let Some(look) = this.quick_look.as_mut() else { return };
                    if event.pressed_button != Some(MouseButton::Left) { look.grab = None; look.pdf.release(); return; }
                    if look.pdf.pointer(look.frame,look.zoom,look.pan,event.position,false) { cx.notify(); return; }
                    if look.grab.is_none() {return;}
                    look.drag_to(event.position);
                    cx.notify();
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| {
                    if let Some(look) = this.quick_look.as_mut() { look.grab = None; look.pdf.release(); }
                }))
                .child(img(file.clone()).absolute().left(px(pan.x)).top(px(pan.y))
                    .w(gpui::relative(zoom)).h(gpui::relative(zoom)).object_fit(ObjectFit::Contain))
                .when(layer, |frame|frame.child(look.pdf.overlay(zoom,pan)))
                .into_any_element()
        };
        let render_body = |content:&QuickContent,pose:(f32,gpui::Point<f32>)| -> AnyElement {
            let current = look.ready() && std::ptr::eq(content, &look.content);
            let selection = if current { look.selection.clone() } else { Default::default() };
            let frame = selection.frame();
            let rendered: AnyElement = match content {
            QuickContent::Loading => div().text_color(rgb(TEXT_DIM)).child("Загрузка…").into_any_element(),
            QuickContent::Image(file) => zoomed(file,pose,false),
            QuickContent::Markdown(doc) => div().id(("quick-look-markdown", look.markdown_raw as usize))
                .size_full().overflow_y_scroll().p_4().child(doc.render(look.markdown_raw, &frame)).into_any_element(),
            QuickContent::Text(text) => {
                div().id("quick-look-text").size_full().overflow_y_scroll().p_3()
                    .font_family("Consolas").text_size(px(ui::SECONDARY_TEXT)).line_height(px(18.)).text_color(rgb(TEXT))
                    .child(frame.styled(text.text.clone(), text.styles(), '\n')).into_any_element()
            }
            QuickContent::Word(preview) => div().id("quick-look-word").size_full().overflow_y_scroll().p_4()
                .text_size(px(ui::DIALOG_TITLE_TEXT)).line_height(px(23.)).text_color(rgb(TEXT))
                .child(frame.plain(if preview.text.is_empty() { "В документе нет доступного текста".into() } else { preview.text.clone() }))
                .into_any_element(),
            QuickContent::Message(message) => div().size_full().flex().items_center().justify_center().p_4()
                .child(div().max_w(px(420.)).text_color(rgb(TEXT_MUTED)).child(message.clone())).into_any_element(),
            QuickContent::Pdf { image, .. } => zoomed(image,pose,current && look.pdf.expanded),
            QuickContent::Table(table) => Self::quick_table(table, &frame),
            };
            if current && matches!(content, QuickContent::Markdown(_) | QuickContent::Text(_) | QuickContent::Word(_) | QuickContent::Table(_)) {
                frame.wrap(rendered).into_any_element()
            } else { rendered }
        };
        // Preserve the outgoing layer's offset through its fade. The new
        // document starts at the top and exclusively owns pointer input.
        let layer = |id| div().id(("quick-look-body", id)).absolute().inset_0();
        let body = div().relative().size_full()
            .when_some(look.previous.as_ref(), |body, previous| {
                body.child(layer(look.presentation.wrapping_sub(1)).opacity(1. - content_alpha)
                    .child(render_body(previous, look.previous_pose)))
            })
            .child(layer(look.presentation).occlude().opacity(content_alpha)
                .child(render_body(&look.content, (look.zoom, look.pan))));
        // Under a PDF: pages; under a workbook: its sheets.
        let footer: AnyElement = match &look.content {
            QuickContent::Markdown(doc) => div().child(if doc.truncated { "Markdown · показано начало" } else { "Markdown" }).into_any_element(),
            QuickContent::Word(preview) => div().child(if preview.truncated {
                "Начало документа · без исходного оформления"
            } else { "Текст документа · без исходного оформления" }).into_any_element(),
            QuickContent::Pdf { page, pages, .. } => {
                let button = |id: &'static str, icon: &'static str, tip: &'static str, enabled: bool, step: i64| {
                    let control = icon_button(id,icon,tip,false,enabled);
                    #[cfg(all(test, target_os = "linux"))]
                    let control = control.child(crate::layout_smoke::probe(id));
                    control.on_click(cx.listener(move |this,_,_,cx|this.quick_look_page(step,cx)))
                };
                div().flex().items_center().gap_2()
                    .child(button("quick-look-prev","fm/arrow-left.svg","Предыдущая страница (← или PageUp)",*page>0,-1))
                    .child(format!("Страница {} из {pages}",page+1))
                    .child(button("quick-look-next","fm/arrow-right.svg","Следующая страница (→ или PageDown)",page+1<*pages,1))
                    .into_any_element()
            },
            QuickContent::Table(table) if table.sheets.len() > 1 => {
                let step = |id: &'static str, icon: &'static str, tip: &'static str, target: Option<usize>| {
                    let button = icon_button(id,icon,tip,false,target.is_some() && !loading);
                    #[cfg(all(test, target_os = "linux"))]
                    let button = button.child(crate::layout_smoke::probe(id));
                    button.on_click(cx.listener(move |this,_,_,cx| {
                        if let Some(index) = target { this.quick_look_sheet(index,cx); }
                    }))
                };
                let wheel = look.sheet_scroll.clone();
                let strip = div().id("quick-look-sheets").flex().size_full().items_center().gap_1().overflow_x_scroll().track_scroll(&look.sheet_scroll)
                    .on_scroll_wheel(move |event,window,cx| {
                        let delta = event.delta.pixel_delta(px(32.));
                        let x = (wheel.offset().x+delta.x+delta.y).min(px(0.)).max(-wheel.max_offset().x);
                        wheel.set_offset(gpui::point(x,px(0.)));
                        window.refresh();
                        cx.stop_propagation();
                    })
                    .children(table.sheets.iter().enumerate().map(|(index,name)| {
                        let chosen = index == table.sheet;
                        let item = div().id(("quick-look-sheet",index)).relative().h(px(20.)).px_2().flex()
                            .flex_none().max_w(px(164.)).items_center().rounded_sm().cursor_pointer();
                        #[cfg(all(test, target_os = "linux"))]
                        let item = item.child(crate::layout_smoke::probe("quick-sheet-tab"));
                        let tip = name.clone();
                        item.when(chosen,|tab|tab.bg(rgb(ACCENT_SOFT)).text_color(rgb(TEXT)))
                            .when(!chosen,|tab|tab.hover(|style|style.bg(rgb(HOVER))))
                            .child(div().min_w_0().truncate().child(name.clone()))
                            .tooltip(move |win,cx|Tooltip::new(tip.clone()).build(win,cx))
                            .on_click(cx.listener(move |this,_,_,cx|this.quick_look_sheet(index,cx)))
                    }));
                let next = (table.sheet+1 < table.sheets.len()).then_some(table.sheet+1);
                div().flex().items_center().gap_1().min_w_0()
                    .child(step("quick-sheet-prev","fm/arrow-left.svg","Предыдущий лист",table.sheet.checked_sub(1)))
                    .child(chrome_control("quick-sheet-strip").relative().flex_1().min_w_0()
                        .h(px(ui::STATUS_BUTTON_SIZE)).child(strip))
                    .child(step("quick-sheet-next","fm/arrow-right.svg","Следующий лист",next))
                    .into_any_element()
            },
            QuickContent::Table(table) if table.cut => div().child("Показано начало таблицы").into_any_element(),
            QuickContent::Text(doc) => match (doc.language, doc.truncated) {
                (Some(lang), true) => div().child(format!("{lang} · показано начало (64 КБ)")).into_any_element(),
                (Some(lang), false) => div().child(lang).into_any_element(),
                (None, true) => div().child("Показано начало (64 КБ)").into_any_element(),
                (None, false) => div().into_any_element(),
            },
            _ => div().into_any_element(),
        };
        // Reserve the PDF pager and its loading indicator before choosing
        // the secondary hint. Changing pages must never displace an arrow.
        let pdf = matches!(look.content,QuickContent::Pdf{..});
        let expanded = look.pdf.expanded;
        let full_hint = if pdf && expanded { look.pdf.hint() } else if look.zoomable() {
            "Колесо — крупнее · двойной щелчок — ×2 · ↑ ↓ — соседние файлы · Пробел, Esc — закрыть"
        } else {
            "Пробел или Esc — закрыть · ↑ ↓ — соседние файлы"
        };
        let compact_pdf = matches!(look.content,QuickContent::Pdf { .. }) && window_width < 1024.;
        // Multi-sheet books use the left side for tabs, not the usual
        // truncation notice. Give the notice priority over keyboard help.
        let (sheets,partial) = match &look.content {
            QuickContent::Table(table) if table.sheets.len()>1 => (true,table.cut),
            _ => (false,false),
        };
        let hint = if expanded { full_hint } else if compact_pdf { "Колесо — масштаб · ↑ ↓ — файлы · Esc — закрыть" }
            else if partial { "Показано начало листа" }
            else if sheets { "↑ ↓ — файлы · Esc — закрыть" }
            else { full_hint };
        let hint_id = if partial { "quick-look-cut" } else { "quick-look-hint" };
        let (open, preview) = (path.clone(), path.clone());
        let open_button = text_button("quick-look-open", "Открыть", ButtonKind::Ghost);
        #[cfg(all(test, target_os = "linux"))]
        let open_button = open_button.child(crate::layout_smoke::probe("quick-look-open"));
        let document = crate::quick_look::is_document(&path);
        let pdf_path=path.clone();
        let card = div().id("quick-look").w(gpui::relative(if expanded {0.98}else{0.8})).h(gpui::relative(if expanded {0.98}else{0.85})).flex().flex_col()
            .rounded(px(ui::OVERLAY_RADIUS)).bg(rgb(RAISED)).border_1().border_color(rgb(BORDER_STRONG))
            .shadow(overlay_shadow(true))
            .on_mouse_down(MouseButton::Left, |_,_,cx| cx.stop_propagation())
            .child(div().h(px(40.)).flex_none().px_3().flex().items_center().gap_2().border_b_1().border_color(rgb(BORDER))
                .child(div().flex_1().min_w_0().truncate().font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(name))
                .when(matches!(look.content, QuickContent::Markdown(_)), |bar| bar.child(
                    text_button("markdown-mode", if look.markdown_raw { "С оформлением" } else { "Исходный текст" }, ButtonKind::Ghost)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(look) = this.quick_look.as_mut() {
                                look.selection.clear();
                                look.markdown_raw = !look.markdown_raw;
                                cx.notify();
                            }
                        }))))
                .when(pdf && self.quick_look_owns_pages(), |bar| bar.child(text_button("pdf-expand", if expanded {"Свернуть"} else {"Расширить"}, ButtonKind::Ghost)
                    .on_click(cx.listener(move |this,_,_,cx|this.expand_pdf(&pdf_path,cx)))))
                .when(document, |bar| bar.child(text_button("quick-look-preview", if pdf {"В Windows"} else {"Подробный предпросмотр"}, ButtonKind::Ghost)
                    .on_click(cx.listener(move |this,_,_,cx| {
                        if this.take_current_preview(&preview,cx) { this.open_document_preview(preview.clone(),cx); }
                    }))))
                .child(open_button.on_click(cx.listener(move |this,_,_,cx| this.open_current_item(Some(&open),cx))))
                .child(icon_button("quick-look-close","fm/x.svg","Закрыть (Пробел, Esc)",false,true)
                    .on_click(cx.listener(|this,_,_,cx| {this.close_quick_look(cx);}))))
            .child(div().flex_1().min_h_0().p_2().flex().items_center().justify_center().child(body))
            .child(div().h(px(30.)).flex_none().px_3().flex().items_center().gap_3().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_DIM))
                .child(div().flex_1().min_w_0().child(footer))
                .child(div().flex_none().flex().items_center().gap_3().justify_end()
                    // Keep both arrows still while another sheet is loading.
                    .when(sheets,|bar|bar.min_w(px(240.)))
                    .when(loading,|bar|bar.child(chrome_control("quick-look-loading").relative().flex_none().child("Загрузка…")))
                    .child(chrome_control(hint_id).relative().flex_none().child(hint)
                        .when(partial,|label|label.text_color(rgb(TEXT_MUTED)).font_weight(gpui::FontWeight::SEMIBOLD))
                        .when(compact_pdf||sheets,|tip|tip.tooltip(move |win,cx|Tooltip::new(full_hint).build(win,cx))))));
        crate::popup_motion::backdrop("quick-look-backdrop").flex().items_center().justify_center()
            .bg(modal_backdrop())
            .on_mouse_down(MouseButton::Left, cx.listener(|this,_,_,cx| {this.close_quick_look(cx);}))
            .on_mouse_down(MouseButton::Navigate(gpui::NavigationDirection::Back), cx.listener(|this,_,_,cx| {
                cx.stop_propagation();
                this.close_quick_look(cx);
            }))
            // Like Quick Look on a Mac: the window rises a little as it fades in.
            .child(card.mt(px(16. * (1.-shell_alpha))))
            .opacity(shell_alpha)
            .into_any_element()
    }

    /// A table in the quick look: columns as wide as their text (within
    /// bounds), first row as a header, scrolled both ways.
    fn quick_table(table: &filemanager_core::table::Table, frame: &crate::preview_selection::Frame) -> AnyElement {
        if table.rows.is_empty() {
            return div().size_full().flex().items_center().justify_center()
                .child(chrome_control("quick-empty-sheet").relative().text_color(rgb(TEXT_MUTED)).child("Лист пуст"))
                .into_any_element();
        }
        let columns = table.rows.iter().map(Vec::len).max().unwrap_or(0);
        let widths: Vec<f32> = (0..columns).map(|column| {
            let chars = table.rows.iter().take(60).filter_map(|row| row.get(column))
                .map(|cell| cell.lines().next().unwrap_or("").chars().count()).max().unwrap_or(0);
            (chars.clamp(4, 40) as f32) * 7.5 + 16.
        }).collect();
        let total: f32 = widths.iter().sum::<f32>() + 40.;
        let mut grid = div().flex().flex_col().w(px(total)).text_size(px(ui::SECONDARY_TEXT));
        for (index, row) in table.rows.iter().enumerate() {
            let header = index == 0;
            let mut line = div().flex().flex_none().h(px(24.)).border_b_1().border_color(rgb(BORDER))
                .when(header, |line| line.bg(rgb(PANEL)).font_weight(gpui::FontWeight::SEMIBOLD))
                .when(!header && index % 2 == 0, |line| line.bg(rgb(STRIPE)))
                .child(div().w(px(40.)).flex_none().px_1().flex().items_center().justify_end()
                    .text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_DIM)).border_r_1().border_color(rgb(BORDER))
                    .child((index + 1).to_string()));
            for (column, width) in widths.iter().enumerate() {
                let cell = row.get(column).map(|cell| cell.replace('\n', " ")).unwrap_or_default();
                line = line.child(div().w(px(*width)).flex_none().px_2().flex().items_center().truncate()
                    .border_r_1().border_color(rgb(BORDER)).text_color(rgb(TEXT)).child(frame.styled(cell, Vec::new(), if column == 0 { '\n' } else { '\t' })));
            }
            grid = grid.child(line);
        }
        div().id("quick-look-table").size_full().overflow_scroll().child(grid).into_any_element()
    }

    /// «О программе» under its titlebar button, as in SoilStiffness:
    /// a click elsewhere or Esc closes it.
    fn about_panel(&self, phase:crate::popup_motion::Phase, cx: &mut Context<Self>) -> AnyElement {
        let data = filemanager_core::path_utils::app_data_dir().display().to_string();
        crate::popup_motion::backdrop("about-backdrop")
            .on_mouse_down(MouseButton::Left, cx.listener(|this,_,_,cx| {this.about_open=false;cx.notify();}))
            .child(div().id("about-panel").absolute().top(px(36.)).right(px(12.)).w(px(340.)).p_4()
                .flex().flex_col().gap_2().rounded(px(ui::OVERLAY_RADIUS)).bg(rgb(RAISED)).border_1().border_color(rgb(BORDER_STRONG))
                .shadow(overlay_shadow(false))
                .text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED))
                .on_mouse_down(MouseButton::Left, |_,_,cx| cx.stop_propagation())
                .child(div().flex().items_center().gap_2()
                    .child(img("app/icon.png").size(px(28.)))
                    .child(div().text_size(px(ui::DIALOG_TITLE_TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(TEXT))
                        .child(format!("Papka {}{}", crate::updates::VERSION,
                            if filemanager_core::path_utils::TEST_PROFILE { " · тест" } else { "" })))
                    .when(!crate::updates::COMMIT.is_empty(), |row| row.child(div().text_color(rgb(TEXT_DIM)).child(crate::updates::COMMIT))))
                .child(div().child("Файловый менеджер для проектных папок: колонки и списки, \
                    панели с вкладками, проекты, журнал изменений файлов без хранения их содержимого."))
                .child(div().flex().flex_wrap().gap_1()
                    .child("Автор:")
                    .child(div().id("about-author").text_color(rgb(ACCENT)).cursor_pointer()
                        .hover(|style| style.underline())
                        .child("Евдокимов Александр")
                        .on_click(|_,_,cx| cx.open_url("https://t.me/aevd19"))))
                .child(div().text_color(rgb(TEXT_DIM)).child(format!("Настройки и журналы: {data}")))
                .when(filemanager_core::path_utils::TEST_PROFILE, |panel| panel.child(div().text_color(rgb(TEXT_MUTED))
                    .child("Изолированный профиль. Самообновление отключено. Файловые операции выполняются с реальными файлами.")))
                .child(div().pt_1().flex().flex_wrap().gap_1()
                    .child(text_button("about-tour", "Основные приёмы", ButtonKind::Ghost)
                        .on_click(cx.listener(|this,_,_,cx| {this.about_open=false;this.open_tour(cx);})))
                    .child(text_button("about-update", if matches!(self.updates.phase, crate::updates::Phase::Checking) {"Проверяем…"} else {"Проверить обновления"}, ButtonKind::Ghost)
                        .on_click(cx.listener(|this,_,_,cx| this.check_updates(true,cx))))
                    .when(crate::updates::Updates::previous_exists(), |row| row.child(text_button("about-rollback", "Вернуть предыдущую версию", ButtonKind::Ghost)
                        .on_click(cx.listener(|this,_,_,cx| {this.about_open=false;this.rollback_update(cx);})))))
                .when_some(self.updates.note.clone(), |panel, note| panel.child(div().text_color(rgb(TEXT)).child(note))))
            .mt(px(-6.*(1.-phase.alpha)))
            .opacity(phase.alpha).when(phase.closing,|surface|surface.child(crate::popup_motion::shield()))
            .into_any_element()
    }

    /// Window strip above the panes: it drags the window and holds the
    /// system buttons; each pane has its own tab strip.
    fn title_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let controls = !cfg!(target_os="macos") && (!cfg!(target_os="linux") || matches!(window.window_decorations(),gpui::Decorations::Client {..}));
        div().h(px(ui::TITLE_BAR_HEIGHT)).flex_none().flex().items_center().bg(self.window_material.chrome_bg())
            .when(cfg!(target_os="macos") && !self.show_sidebar, |bar|bar.pl(px(80.)))
            .when(!self.show_sidebar, |bar|bar.child(icon_button("toggle-sidebar","fm/panel-left.svg","Боковая панель (Ctrl+B)",false,true)
                .on_click(cx.listener(|this,_,_,cx| {this.show_sidebar=true;cx.notify();}))))
            .child(chrome_control("title-drag").relative().flex_1().min_w_0().h_full().px_3().flex().items_center()
                .window_control_area(gpui::WindowControlArea::Drag)
                .on_mouse_down(MouseButton::Left,|_,window,_| {if cfg!(any(target_os="linux",target_os="macos")) {window.start_window_move();}})
            )
            .children(self.update_badge(cx))
            // A temporarily maximized pane otherwise looks like a
            // one-pane workspace. Keep the regular layout menu in place.
            .when(self.expanded_pane.is_some() && self.layout_enabled(CommandId::ExpandPane), |bar| bar.child(
                chrome_control("restore-layout").relative().flex_none().h(px(ui::STATUS_BUTTON_SIZE))
                    .mr_1().px_2().flex().items_center().gap_2().rounded(px(ui::CONTROL_RADIUS))
                    .cursor_pointer().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT))
                    .hover(|style| style.bg(rgb(HOVER))).active(|style| style.bg(rgb(PRESSED)))
                    .child("Все панели")
                    .child(div().px_1().border_1().border_color(rgb(BORDER_STRONG)).rounded_sm()
                        .text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_MUTED)).child("F11"))
                    .tooltip(|window,cx| Tooltip::new("Вернуть раскладку (F11)").build(window,cx))
                    .on_click(cx.listener(|this,_,window,cx| {
                        if this.expanded_pane.is_some() { this.layout_command(CommandId::ExpandPane,window,cx); }
                    }))))
            .child(icon_button("workspace-layout", "fm/workspace.svg", "Панели и раскладка", self.expanded_pane.is_some(), true)
                .on_mouse_down(MouseButton::Left, cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.open_menu(event.position, MenuTarget::WorkspaceLayout, cx);
                })))
            .child(icon_button("open-settings","fm/settings.svg","Настройки (Ctrl+,)",self.settings.is_some(),true)
                .on_click(cx.listener(|this,_,window,cx| {this.about_open=false;this.open_settings(window,cx);})))
            .child(icon_button("about","fm/help.svg","О программе",self.about_open,true)
                .on_click(cx.listener(|this,_,_,cx| {this.about_open=!this.about_open;cx.notify();})))
            .child(icon_button("toggle-inspector","fm/panel-right.svg","Панель сведений (Ctrl+I)",self.inspector_visible(),true)
                .on_click(cx.listener(|this,_,_,cx| this.toggle_inspector(cx))))
            .when(controls, |bar|bar.child(icon_button("window-minimize","fm/window-minimize.svg","Свернуть",false,true)
                .on_click(|_,window,_|window.minimize_window()))
            .child(icon_button("window-maximize","fm/window-maximize.svg","Развернуть / восстановить",false,true)
                .when(cfg!(target_os="windows"), |button|button.window_control_area(gpui::WindowControlArea::Max))
                .on_click(|_,window,_| {if !cfg!(target_os="windows") {window.zoom_window();}}))
            .child(icon_button("window-close","fm/x.svg","Закрыть окно",false,true)
                .on_click(cx.listener(|this,_,window,cx| {
                    if this.prepare_window_close(cx) {window.remove_window();}
                }))))
    }

    // ------------------------------------------------------------- toolbar

    fn breadcrumbs(&self, side: GroupId, cx: &mut Context<Self>) -> AnyElement {
        if self.address_editing == Some(side) {
            // Input::h only sizes multiline editors. Size the single-line frame
            // through Styled and reserve space above the navigation divider.
            let height = ui::panels(self.compact_panels).nav - 6.;
            let input = gpui::Styled::h(Input::new(&self.address_input), px(height)).py(px(1.));
            let frame = div().flex_1().min_w_0().child(input);
            #[cfg(all(test, target_os="linux"))]
            let frame = frame.relative().child(crate::layout_smoke::probe("address-frame"));
            return frame.into_any_element();
        }
        let path = self.pane_path(side);
        let chain = browser::ancestors_from_root(&path);
        let available = ui::navigation_bar(self.pane_width_for(side)).path;
        let (start, ancestor_width, current_width) = crate::layout::breadcrumb_layout(available, chain.len());
        let mut crumbs = div().id("breadcrumbs").flex_1().min_w_0().h(px(ui::panels(self.compact_panels).control)).px_1()
            .flex().items_center().gap_0p5().overflow_hidden().rounded(px(ui::CONTROL_RADIUS))
            .hover(|style| style.bg(rgb(HOVER))).cursor_text()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus_group(side,cx);
                this.address_editing = Some(side);
                this.focus_address(window, cx);
            }));
        #[cfg(all(test, target_os = "linux"))]
        if side == self.active_side() {
            crumbs = crumbs.relative().child(crate::layout_smoke::probe("path-strip"));
        }
        if crate::layout::show_ancestors(available, chain.len(), start) {
            let hidden = chain[..start].to_vec();
            crumbs = crumbs.child(div().id("hidden-ancestors").flex_none().w(px(18.)).h(px(24.))
                .flex().items_center().justify_center().rounded_sm().cursor_pointer()
                .text_color(rgb(TEXT_MUTED)).hover(|style| style.bg(rgb(PRESSED)))
                .tooltip(|window, cx| Tooltip::new("Показать скрытую часть пути").build(window, cx))
                .child("…")
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.focus_group(side, cx);
                    this.open_menu(event.position, MenuTarget::Ancestors(side, hidden.clone()), cx);
                }))
                .on_click(|_, _, cx| cx.stop_propagation()));
        }
        for (index, folder) in chain.iter().enumerate().skip(start) {
            if index > start {
                crumbs = crumbs.child(self.crumb_chevron(side, index, chain[index - 1].clone(), Some(folder.clone()), cx));
            }
            let last = index + 1 == chain.len();
            let target = folder.clone();
            let label = browser::display_name(folder);
            // A short drive or РД can yield space. A longer segment needs
            // at least a readable prefix, not just a second ellipsis.
            let prefix = if label.chars().nth(2).is_some() { 44. } else { 28. };
            let (id, full) = crumb_identity(folder, last);
            let crumb = div().id(id).relative().overflow_hidden();
            #[cfg(all(test, target_os = "linux"))]
            let crumb = crumb.when(side == self.active_side(), |c| c.child(
                crate::layout_smoke::probe(if last { "path-leaf" } else { "path-ancestor" })));
            crumbs = crumbs.child(
                // The current folder is only as wide as its name: the empty
                // rest of the bar belongs to the bar and opens the path input.
                crumb.children(item_overlays(None, self.spring_fill(&crate::spring::SpringTarget::Folder(side, target.clone()))))
                    // The current folder gets first choice. Let ancestors
                    // use the space left by short names instead of clipping
                    // every one to the same slice of an otherwise empty bar.
                    .when_else(last,
                        |crumb| crumb.flex_none().min_w_0().max_w(px(current_width)).font_weight(gpui::FontWeight::SEMIBOLD),
                        |crumb| crumb.min_w(px(ancestor_width.min(prefix))).max_w(px(crate::layout::BREADCRUMB_MAX)))
                    .truncate().px_1p5().py_0p5()
                    .rounded_sm().cursor_pointer()
                    .text_color(rgb(if last { TEXT } else { TEXT_MUTED }))
                    .hover(|style| style.bg(rgb(HOVER)).text_color(rgb(TEXT)))
                    .child(label)
                    .tooltip(move |window, cx| {
                        let tip = if last { format!("{full} · Изменить путь (Ctrl+L)").into() } else { full.clone() };
                        Tooltip::new(tip).build(window, cx)
                    })
                    // A plain click on the leaf bubbles to the address editor.
                    .on_click(cx.listener({ let path = target.clone(); move |this, event: &ClickEvent, window, cx| {
                        if last && !event.modifiers().control { return; }
                        cx.stop_propagation();
                        this.focus_group(side, cx);
                        if event.modifiers().control { this.open_in_new_tab(&path, cx); }
                        else { this.open_ancestor(side, &path, cx); }
                        window.focus(&this.focus_handle, cx);
                    }}))
                    .on_mouse_down(MouseButton::Middle, cx.listener({ let path = target.clone(); move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.background_tab(side, &path, cx);
                    }}))
                    .on_mouse_down(MouseButton::Right, cx.listener({ let path = target.clone(); move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.focus_group(side, cx);
                        this.open_menu(event.position, MenuTarget::PathSegment(side, path.clone()), cx);
                    }}))
                    .drag_over::<FileDragInfo>(|style, _, _, _| style.bg(rgb(ACCENT_SOFT)))
                    .drag_over::<ExternalPaths>(|style, _, _, _| style.bg(rgb(ACCENT_SOFT)))
                    .on_drop(cx.listener({ let path = target.clone(); move |this, data: &FileDragInfo, window, cx| {
                        cx.stop_propagation();
                        this.drop_files(&data.paths, path.clone(), window.modifiers(), cx);
                    }}))
                    .on_drop(cx.listener({ let path = target.clone(); move |this, data: &ExternalPaths, _, cx| {
                        cx.stop_propagation();
                        this.drop_into(data.paths(), path.clone(), true, cx);
                    }}))
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if let Some(drag) = this.right_drag.as_mut().filter(|drag| !drag.claimed) {
                            drag.target = Some(target.clone());
                            drag.claimed = true;
                        }
                        this.drag_over(crate::DropAt::Folder(target.clone()), cx);
                        if !last { this.spring_hover(crate::spring::SpringTarget::Folder(side, target.clone()), cx); }
                    }))
            );
        }
        // After the current folder: its own subfolders.
        if let Some(current) = chain.last() {
            crumbs = crumbs.child(self.crumb_chevron(side, chain.len(), current.clone(), None, cx));
        }
        crumbs.into_any_element()
    }

    /// A › of the path bar: a click lists the subfolders of `parent`, so a
    /// sibling of the next folder (or a subfolder of the current one) is
    /// one click away, without going up first.
    fn crumb_chevron(&self, side: GroupId, index: usize, parent: PathBuf, next: Option<PathBuf>, cx: &mut Context<Self>) -> AnyElement {
        let open = self.context_menu.as_ref().is_some_and(|menu| matches!(&menu.target,
            MenuTarget::Children(group, folder, _) if *group == side && *folder == parent));
        div().id(("crumb-next", index)).flex_none().size(px(18.)).rounded_sm().flex().items_center().justify_center()
            .cursor_pointer().hover(|style| style.bg(rgb(PRESSED)))
            .when(open, |chevron| chevron.bg(rgb(PRESSED)))
            .child(small_icon(if open { "fm/chevron-down.svg" } else { "fm/chevron-right.svg" }, if open { TEXT } else { TEXT_DIM }))
            // No tip over its own open menu.
            .when(!open, |chevron| chevron.tooltip(|window, cx| Tooltip::new("Папки здесь").build(window, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.focus_group(side, cx);
                // The folder may not be read yet: the menu fills in when it is.
                this.load_directory(parent.clone(), false, cx);
                let at = gpui::point(event.position.x - px(8.), event.position.y + px(12.));
                this.open_menu(at, MenuTarget::Children(side, parent.clone(), next.clone()), cx);
            }))
            .on_click(|_, _, cx| cx.stop_propagation())
            .into_any_element()
    }

    /// The subfolders listed under a › of the path bar, by name.
    fn crumb_children(&self, menu: &ContextMenu, side: GroupId, parent: &Path, next: Option<&Path>, mut list: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        let Some(listing) = self.dirs.cache.get(parent) else {
            let text = match self.dirs.errors.get(parent) {
                Some(error) => format!("Не удалось прочитать: {error}"),
                None => "Загрузка…".to_string(),
            };
            return list.child(div().h(px(28.)).px_2().flex().items_center().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM)).child(text));
        };
        let mut folders = crumb_folders(&listing.entries, self.show_hidden).peekable();
        if folders.peek().is_none() {
            return list.child(div().h(px(28.)).px_2().flex().items_center().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM)).child("Вложенных папок нет"));
        }
        let next_name = next.and_then(crate::keys::listing_name);
        for (index, entry) in folders.enumerate() {
            if !menu.keyboard.accepts(&entry.name) { continue; }
            let here = next_name.as_deref() == Some(entry.name.as_str());
            let path = entry.path.clone();
            list = list.child(div().id(("crumb-child", index)).h(px(28.)).flex_none().px_2().flex().items_center().gap_2().rounded(px(ui::CONTROL_RADIUS))
                .text_size(px(ui::BODY_TEXT)).text_color(rgb(TEXT)).cursor_pointer().hover(|style| style.bg(rgb(HOVER)))
                .when(here, |row| row.bg(rgb(ACCENT_SOFT)))
                .child(small_icon("fm/folder-fill.svg", FOLDER))
                .child(div().flex_1().min_w_0().truncate().child(entry.name.clone()))
                .menu_action(menu, format!("crumb-{}", path.display()), true, None, cx, move |this, control, _, cx| {
                    this.context_menu = None;
                    // Ctrl: in a new tab, as with links elsewhere.
                    if control { this.open_in_new_tab(&path, cx); } else { this.navigate_side(side, &path, None, cx); }
                }));
        }
        list
    }

    fn nav_row(&self, side: GroupId, cx: &mut Context<Self>) -> impl IntoElement {
        let group = self.browser.group(side).unwrap();
        let pane = &group.tabs[group.active_tab].pane;
        let metrics = ui::panels(self.compact_panels);
        let nav = ui::navigation_bar(self.pane_width_for(side));
        let can_back = pane.can_go_back();
        let can_forward = pane.can_go_forward();
        let can_up = pane.path.parent().is_some();
        let bar = div().w_full().h(px(metrics.nav)).flex_none().flex().items_center().gap(px(nav.gap)).px(px(nav.inset));
        #[cfg(all(test, target_os="linux"))]
        let bar = bar.relative().child(crate::layout_smoke::probe(
            if side == self.active_side() { "focused-nav" } else { "other-nav" }));
        bar.bg(gpui::rgb(self.pane_chrome(side).header)).border_b_1().border_color(rgb(BORDER))
            .child(icon_button("back", "fm/arrow-left.svg", "Назад (Alt+←)", false, can_back).h(px(metrics.control)).w(px(nav.button))
                .when(can_back, |button| button.on_click(cx.listener(move |this, _, window, cx| {
                    this.focus_group(side,cx); this.go_back(false,cx); window.focus(&this.focus_handle,cx);
                }))))
            .child(icon_button("forward", "fm/arrow-right.svg", "Вперёд (Alt+→)", false, can_forward).h(px(metrics.control)).w(px(nav.button))
                .when(can_forward, |button| button.on_click(cx.listener(move |this, _, window, cx| {
                    this.focus_group(side,cx); this.go_back(true,cx); window.focus(&this.focus_handle,cx);
                }))))
            .child(icon_button("up", "fm/arrow-up.svg", "Вверх (Alt+↑ или Backspace)", false, can_up).h(px(metrics.control)).w(px(nav.button))
                .when(can_up, |button| button.on_click(cx.listener(move |this, _, window, cx| {
                    this.focus_group(side,cx); this.go_up(cx); window.focus(&this.focus_handle,cx);
                }))))
            .when(nav.favorite, |bar| bar.child(div().w_2()))
            .child(self.breadcrumbs(side,cx))
            .when(nav.favorite, |bar| bar.child(icon_button("favorite-current","fm/star.svg",
                if self.favorites.contains(&pane.path) {"Убрать из избранного"} else {"Добавить в избранное"},
                self.favorites.contains(&pane.path),true).h(px(metrics.control)).w(px(nav.button))
                .on_click(cx.listener(move |this,_,_,cx| {let path=this.pane_path(side);this.toggle_favorite(&path,cx);}))))
    }

    // ------------------------------------------------------------- sidebar

    /// Folder links use the same gestures as the path bar. Return keyboard
    /// focus to the file list even when a text input had it before the click.
    fn sidebar_folder(row: Stateful<Div>, path: PathBuf, cx: &mut Context<Self>) -> Stateful<Div> {
        let middle = path.clone();
        row.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            if event.modifiers().control { this.open_in_new_tab(&path, cx); }
            else { this.navigate_side(this.active_side(), &path, None, cx); }
            window.focus(&this.focus_handle, cx);
        }))
        .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.background_tab(this.active_side(), &middle, cx);
        }))
    }

    /// Free-space updates must not resize the row or introduce a second hit area.
    fn place_row(&self, id: &'static str, place: &Place, active: bool, ancestor: bool, paired: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let path = place.path.clone();
        let spring=path.clone();
        let fill = self.spring_fill(&crate::spring::SpringTarget::Folder(self.active_side(), path.clone()));
        let drive = matches!(place.kind, PlaceKind::Drive | PlaceKind::NetworkDrive | PlaceKind::RemovableDrive);
        let space = self.drive_space.get(&path).copied().filter(|&(_, total)| drive && total > 0);
        let root = path.display().to_string();
        let short = root.trim_end_matches('\\');
        let name = self.drive_names.get(&path).filter(|_| drive);
        let caption = name.map(|n| format!("{short} {n}")).unwrap_or_else(|| place.label.clone());
        let tip = match space {
            Some((free, total)) => format!("{} · свободно {} из {}", caption, format_size(free), format_size(total)),
            None if drive => caption.clone(),
            None => root.clone(),
        };
        sidebar_row_style(div().id(SharedString::from(format!("{id}-{root}")))
            .overflow_hidden().h(px(ui::panels(self.compact_panels).sidebar)).flex().items_center()
            .when_else(paired, |row| row.px_1().gap_1(), |row| row.mx_2().px_2().gap_2()), active)
            .children(item_overlays(None, fill))
            .when(active, |row| row.font_weight(gpui::FontWeight::SEMIBOLD))
            .when(ancestor, |row| row.text_color(rgb(TEXT)))
            .child(icon(place_icon(place.kind), if active || ancestor { ACCENT } else { TEXT_MUTED }))
            // In the paired layout keep the name and usage bar. Exact sizes
            // remain in the tooltip when a name takes the available width.
            .when(drive && short.ends_with(':'), |row| row.child(div().flex_none().child(short.to_owned())))
            .child(div().flex_1().min_w_0().truncate().child(if drive && short.ends_with(':') {
                name.cloned().unwrap_or_default()
            } else { place.label.clone() }))
            .when_some(space, |row, (free, total)| {
                let (used, warning) = ui::drive_usage(free, total);
                let color = if warning { DANGER } else if active { ACCENT } else { TEXT_DIM };
                row.when(!paired || name.is_none(), |row| row.child(div().flex_none().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(color))
                    .child(format_size(free))))
                    .child(div().absolute().left(px(if paired { 4. } else { 32. })).right(px(if paired { 4. } else { 8. })).bottom(px(1.)).h(px(3.)).rounded_full().bg(rgb(BORDER))
                        .child(div().h_full().rounded_full().bg(rgb(color)).w(gpui::relative(used))))
            })
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .map(|row| Self::sidebar_folder(row, path, cx))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                // Released here, files are put aside in «Файлы для переноса».
                this.drag_over(crate::DropAt::Stage, cx);
                let side = this.active_side();
                this.spring_hover(crate::spring::SpringTarget::Folder(side, spring.clone()), cx);
            }))
            .on_drop(cx.listener(|this, data: &FileDragInfo, _, cx| this.stage_paths(&data.paths, cx)))
    }

    /// A sidebar section title; a click folds the section away or back.
    fn section(&self, key: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        let folded = self.collapsed.contains(key);
        // Category headers follow the actual + / disclosure hit target, not
        // the larger destination row. Keep the rhythm as entries come and go.
        div().id(SharedString::from(format!("section-{key}"))).mx_1().px_2().h(px(ui::STATUS_BUTTON_SIZE)).flex_none().flex().items_center().gap_1()
            .rounded_sm().cursor_pointer().group("section")
            .text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(if folded { TEXT_MUTED } else { TEXT })).font_weight(gpui::FontWeight::SEMIBOLD)
            .hover(|style| style.bg(rgb(HOVER)).text_color(rgb(TEXT)))
            // Align turns with place icons and labels with place names.
            // The optional + stays in its own, stable command column.
            .child(chrome_control(key).relative().flex_none().size(px(ui::STATUS_BUTTON_SIZE)).flex().items_center().justify_center()
                .child(crate::disclosure_motion::chevron(SharedString::from(format!("section-turn-{key}")).into(), !folded,
                    svg().path("fm/chevron-right.svg").size(px(12.)).text_color(rgb(TEXT_DIM)))))
            .child(chrome_control("section-label").relative().flex_1().min_w_0().truncate().child(key))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_section(key, cx)))
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.pane_path(self.active_side());
        let all: Vec<Place> = self.places.iter().chain(self.drives.iter()).cloned().collect();
        let active_place = containing_place(&all, &current).map(|place| place.path.clone());
        let row_height = ui::panels(self.compact_panels).sidebar;
        let mut side = div().id("sidebar").flex_1().min_h_0().flex().flex_col().pt_1().pb_3()
            .overflow_y_scrollbar().text_size(px(ui::BODY_TEXT))
            .child(self.section("Места", cx)
                .on_mouse_down(MouseButton::Right,cx.listener(|this,event: &MouseDownEvent,_,cx|this.open_menu(event.position,MenuTarget::Place(None),cx))));
        let open = |key: &str| !self.collapsed.contains(key);
        let height = row_height * self.places.len().max(1) as f32;
        let mut body = div().flex_none().flex().flex_col();
        // Places are edited like favourites: right click hides, dragging reorders.
        for (index, place) in self.places.iter().enumerate() {
            let active = filemanager_core::path_utils::same_path(&current, &place.path);
            let ancestor = !active && active_place.as_ref() == Some(&place.path);
            let drag_name = place.label.clone();
            body = body.child(self.place_row("place", place, active, ancestor, false, cx)
                .on_mouse_down(MouseButton::Right,cx.listener(move |this,event: &MouseDownEvent,_,cx|this.open_menu(event.position,MenuTarget::Place(Some(index)),cx)))
                .on_drag(PlaceDrag {index},move |_: &PlaceDrag,position,_,cx|cx.new(|_|FileDragPreview::new(drag_name.clone(),position,None)))
                .drag_over::<PlaceDrag>(|style,_,_,_|style.border_t_1().border_color(rgb(ACCENT)))
                .on_drop(cx.listener(move |this,data: &PlaceDrag,_,cx|this.move_place(data.index,index,cx))));
        }
        if self.places.is_empty() {
            body = body.child(self.sidebar_action("places-restore","fm/plus.svg","Вернуть стандартные места",
                cx.listener(|this,_,_,cx|this.show_all_places(cx))));
        }
        side = side.child(crate::disclosure_motion::reveal("sidebar-body-Места".into(), open("Места"), height, body.into_any_element()));
        side = side.child(self.section("Избранное", cx)
            .child(bar_button("favorite-add", "fm/plus.svg", "Добавить текущую папку в избранное", false)
                    .when(self.favorites.contains(&current), |button| button.invisible())
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        let path = this.pane_path(this.active_side());
                        this.toggle_favorite(&path, cx);
                    }))));
        let height = row_height * self.favorites.len() as f32;
        let mut body = div().flex_none().flex().flex_col();
        // A changing recent list must never relabel pinned destinations.
        for (index,(path,name)) in self.favorites.iter().zip(tab_titles(&self.favorites)).enumerate() {
            let tip=path.display().to_string();let drag_name=name.clone();
            let active = path == &current;
            body=body.child(sidebar_row_style(div().id(SharedString::from(format!("favorite-{}", path.display())))
                .mx_2().h(px(row_height)).px_2().flex().items_center().gap_2(), active)
                .child(icon("fm/sidebar-folder.svg", if active { ACCENT } else { FOLDER }))
                .child(sidebar_destination(path,name))
                .tooltip(move |window,cx|Tooltip::new(tip.clone()).build(window,cx))
                .map(|row| Self::sidebar_folder(row, path.clone(), cx))
                .on_mouse_down(MouseButton::Right,cx.listener(move |this,event: &MouseDownEvent,_,cx|this.open_menu(event.position,MenuTarget::Favorite(index),cx)))
                .on_drag(FavoriteDrag {index},move |_: &FavoriteDrag,position,_,cx|cx.new(|_|FileDragPreview::new(drag_name.clone(),position,None)))
                .drag_over::<FavoriteDrag>(|style,_,_,_|style.border_t_1().border_color(rgb(ACCENT)))
                .on_drop(cx.listener(move |this,data: &FavoriteDrag,_,cx|this.move_favorite(data.index,index,cx))));
        }
        side = side.child(crate::disclosure_motion::reveal("sidebar-body-Избранное".into(), open("Избранное"), height, body.into_any_element()));
        // Keep pinned destinations above the changing list of recent folders.
        side = side.child(self.section("Проекты", cx).child(
            bar_button("save-workspace", "fm/plus.svg", "Создать проект", false)
                .on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.begin_save_workspace(window, cx);
                }))));
        let height = row_height * self.workspace_names.len() as f32;
        let mut body = div().flex_none().flex().flex_col();
        for (index, name) in self.workspace_names.iter().enumerate() {
            let open_name = name.clone();
            let delete_name = name.clone();
            let owner = self.browser.project_group(name);
            let focused = owner == Some(self.active_side());
            let hint = if focused { "Текущий проект" }
                else if owner.is_some() { "Перейти к открытой панели проекта" }
                else { "Открыть проект" };
            let row = sidebar_row_style(div().id(SharedString::from(format!("workspace-{name}")))
                .group("workspace").mx_2().h(px(row_height)).px_2().flex().items_center().gap_2(),
                focused);
            #[cfg(all(test, target_os = "linux"))]
            let row = row.child(crate::layout_smoke::probe("workspace-row"))
                .when(focused, |row| row.child(crate::layout_smoke::probe("focused-project")));
            body = body.child(
                // An accent icon means open somewhere; only the active pane
                // owns the selection rail. Keep the delete target separate.
                row.child(icon("fm/sidebar-project.svg", if owner.is_some() { ACCENT } else { TEXT_MUTED }))
                    .child(div().id(hint).flex_1().min_w_0().truncate().child(name.clone())
                        .tooltip({ let name = name.clone(); move |window,cx|
                            Tooltip::new(format!("{hint} «{name}»")).build(window,cx) }))
                    .child(div().id(("workspace-delete", index)).size(px(20.)).rounded_sm().flex()
                        .items_center().justify_center().invisible().group_hover("workspace", |style| style.visible())
                        .hover(|style| style.bg(rgb(PRESSED)))
                        .child(small_icon("fm/trash.svg", TEXT_DIM))
                        .tooltip(|window, cx| Tooltip::new("Удалить проект из Papka…").build(window, cx))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.begin_delete_workspace(&delete_name, window, cx);
                        })))
                    .on_click(cx.listener(move |this, _, _, cx| this.restore_workspace(&open_name, cx)))
            );
        }
        side = side.child(crate::disclosure_motion::reveal("sidebar-body-Проекты".into(), open("Проекты"), height, body.into_any_element()));
        side = side.child(self.section("Диски", cx));
        let columns = ui::drive_columns(self.drives.len());
        let height = self.drives.len().div_ceil(columns) as f32 * row_height;
        let mut body = div().flex_none().flex().when_else(columns == 2,
            |list| list.flex_wrap().px_1(), |list| list.flex_col());
        for place in &self.drives {
            let active = filemanager_core::path_utils::same_path(&current, &place.path);
            let ancestor = !active && active_place.as_ref() == Some(&place.path);
            let row = self.place_row("drive", place, active, ancestor, columns == 2, cx);
            body = if columns == 2 {
                body.child(div().w(gpui::relative(0.5)).px_1().child(row))
            } else { body.child(row) };
        }
        side = side.child(crate::disclosure_motion::reveal("sidebar-body-Диски".into(), open("Диски"), height, body.into_any_element()));
        #[cfg(windows)]
        {
            side = side.child(self.section("Сеть",cx));
            let mut body=div().flex_none().flex().flex_col()
                .child(self.sidebar_action("network-connect","fm/sidebar-server.svg","Подключиться по адресу…",
                    cx.listener(|this,_,window,cx|this.connect_network_address(window,cx))))
                .child(self.sidebar_action("network-scan","fm/refresh.svg",
                    if self.network.scanning.is_some() {"Остановить поиск"} else {"Найти ресурсы"},
                    cx.listener(|this,_,_,cx|this.discover_network(cx))));
            let mut height=2.*row_height;
            if self.network.scanned && (self.network.shares.is_empty() || self.network.limited || !self.network.errors.is_empty()) {
                height+=36.;
                body=body.child(div().mx_2().px_2().h(px(36.)).text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_DIM))
                    .child(if self.network.shares.is_empty() {"Ресурсы не найдены. Введите адрес вручную."} else {"Список может быть неполным."}));
            }
            for share in &self.network.shares {
                height+=row_height;
                let target=share.path.clone();
                let tip=share.label.clone();
                let active=filemanager_core::path_utils::same_path(&current,&target) || filemanager_core::path_utils::is_inside(&current,&target);
                body=body.child(sidebar_row_style(div().id(SharedString::from(format!("network-{}",share.label)))
                    .mx_2().h(px(row_height)).px_2().flex().items_center().gap_2(),active)
                    .child(icon("fm/sidebar-server.svg",if active {ACCENT}else{TEXT_MUTED}))
                    .child(div().flex_1().min_w_0().truncate().child(share.label.clone()))
                    .tooltip(move |window,cx|Tooltip::new(tip.clone()).build(window,cx))
                    .on_click(cx.listener(move |this,_,_,cx| { this.open_network_location(target.clone(),cx); })));
            }
            side=side.child(crate::disclosure_motion::reveal("sidebar-body-Сеть".into(),open("Сеть"),height,body.into_any_element()));
        }
        side = side.child(div().mt_1().flex_none().child(self.drop_zone(cx)));
        let recent = self.recent_rows();
        if !recent.is_empty() {
            side = side.child(self.section("Недавние", cx));
            let height = row_height * recent.len() as f32;
            let mut body = div().flex_none().flex().flex_col();
            let titles = tab_titles(&recent);
            for (path,title) in recent.into_iter().zip(titles) {
                let tip = path.display().to_string(); let menu_path = path.clone();
                let active = path == current;
                body = body.child(sidebar_row_style(div().id(SharedString::from(format!("recent-{}", path.display())))
                    .mx_2().h(px(row_height)).px_2().flex().items_center().gap_2(), active)
                    .child(icon("fm/sidebar-history.svg", if active { ACCENT } else { TEXT_MUTED }))
                    .child(sidebar_destination(&path,title))
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .map(|row| Self::sidebar_folder(row, path, cx))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, event: &MouseDownEvent, _, cx|
                        this.open_menu(event.position, MenuTarget::Recent(menu_path.clone()), cx))));
            }
            side = side.child(crate::disclosure_motion::reveal("sidebar-body-Недавние".into(), open("Недавние"), height, body.into_any_element()));
        }
        // Full window height like Atlas; its header also drags the window.
        div().w(px(SIDEBAR_WIDTH)).flex_none().h_full().flex().flex_col().bg(self.window_material.sidebar_bg())
            .border_r_1().border_color(rgb(BORDER))
            .child(div().h(px(32.)).flex_none().pl_3().pr_2().flex().items_center().gap_2()
                .when(cfg!(target_os="macos"),|bar|bar.pl(px(80.)))
                .child(div().flex_1().min_w_0().h_full().flex().items_center().truncate().text_size(px(ui::BODY_TEXT)).text_color(rgb(TEXT)).font_weight(gpui::FontWeight::SEMIBOLD)
                    .window_control_area(gpui::WindowControlArea::Drag)
                    .on_mouse_down(MouseButton::Left,|_,window,_| {if cfg!(any(target_os="linux",target_os="macos")) {window.start_window_move();}})
                    .child("Papka"))
                .child(icon_button("toggle-sidebar", "fm/panel-left.svg", "Скрыть боковую панель (Ctrl+B)", false, true)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_sidebar = false;
                        cx.notify();
                    }))))
            .child(side)
            .child(self.sidebar_action("operation-review", "fm/sidebar-history.svg", "Журнал операций",
                cx.listener(|this, _, _, cx| this.toggle_operation_review(cx))))
            .into_any_element()
    }

    fn sidebar_action(
        &self,
        id: &'static str,
        icon_path: &'static str,
        label: &'static str,
        click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        sidebar_row_style(chrome_control(id).mx_2().h(px(ui::panels(self.compact_panels).sidebar)).flex_none().px_2().flex().items_center().gap_2(), false)
            .child(icon(icon_path, TEXT_MUTED))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
            .on_click(click)
    }

    fn drop_zone(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.zone.items();
        let mut zone = div().id("drop-zone").mx_2().p_2().rounded(px(ui::CONTROL_RADIUS)).flex().flex_col().gap_1()
            .when(!items.is_empty(), |zone| zone.border_1().border_color(rgb(BORDER)).bg(rgb(SURFACE)))
            .drag_over::<FileDragInfo>(|style, _, _, _| style.border_color(rgb(ACCENT)).bg(rgb(ACCENT_SOFT)))
            .on_drop(cx.listener(|this, data: &FileDragInfo, _, cx| this.stage_paths(&data.paths, cx)))
            .drag_over::<ExternalPaths>(|style, _, _, _| style.border_color(rgb(ACCENT)).bg(rgb(ACCENT_SOFT)))
            .on_drop(cx.listener(|this, data: &ExternalPaths, _, cx| this.stage_paths(data.paths(), cx)))
            .on_mouse_move(cx.listener(|this, _, _, cx| this.drag_over(crate::DropAt::Stage, cx)));
        if items.is_empty() {
            zone = zone.child(
                div().flex().items_center().gap_2().text_color(rgb(TEXT_MUTED))
                    .text_size(px(ui::SECONDARY_TEXT))
                    .child(icon("fm/sidebar-inbox.svg", TEXT_MUTED))
                    .child(div().flex_1().min_w_0().truncate().child("Файлы для переноса"))
            );
            return zone.tooltip(|window, cx| Tooltip::new("Перетащите сюда файлы, затем откройте папку назначения. Файлы не изменятся до команды копирования или переноса.").build(window, cx));
        }
        // Staged items are dragged out like files: the header carries all,
        // a row carries one, into any folder, pane or program.
        let preview = |target: crate::DragTargetCell| move |info: &FileDragInfo, position, _: &mut Window, cx: &mut App| {
            cx.new(|_| FileDragPreview::files(info, position, &target))
        };
        zone = zone.child(div().id("zone-all").flex().items_center().gap_1().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED))
            .cursor_grab().rounded_sm().hover(|style| style.bg(rgb(HOVER)))
            .child(div().flex_1().child(format!("Для переноса: {}", items.len())))
            .child(div().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_DIM)).child("тяните"))
            .tooltip(|window, cx| Tooltip::new("Перетащите в папку или панель: тот же диск — перенос, другой — копия; Ctrl — копия, Shift — перенос").build(window, cx))
            .on_drag(FileDragInfo { paths: items.to_vec().into(), source: None }, preview(self.drag_target.clone())));
        for (index, path) in items.iter().take(5).enumerate() {
            zone = zone.child(
                div().id(("zone-item", index)).flex().items_center().gap_2().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT))
                    .cursor_grab().rounded_sm().hover(|style| style.bg(rgb(HOVER)))
                    .child(small_icon(if self.zone.is_folder(path) { "fm/folder-fill.svg" } else { "fm/file.svg" },
                        if self.zone.is_folder(path) { FOLDER } else { TEXT_MUTED }))
                    .child(div().flex_1().min_w_0().truncate().child(browser::display_name(path)))
                    .on_drag(FileDragInfo { paths: vec![path.clone()].into(), source: None }, preview(self.drag_target.clone()))
            );
        }
        if items.len() > 5 {
            zone = zone.child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM))
                .child(format!("и ещё {}", items.len() - 5)));
        }
        zone.child(
            div().pt_1().flex().flex_col().gap_1()
                .child(text_button("zone-copy", "Копировать сюда", ButtonKind::Primary).w_full().text_size(px(ui::SECONDARY_TEXT))
                    .on_click(cx.listener(|this, _, _, cx| this.paste(cx))))
                .child(text_button("zone-move", "Переместить сюда", ButtonKind::Ghost).w_full().text_size(px(ui::SECONDARY_TEXT))
                    .on_click(cx.listener(|this, _, _, cx| this.move_staged(cx))))
        ).child(
            div().id("zone-clear").text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM)).cursor_pointer()
                .hover(|style| style.text_color(rgb(TEXT)))
                .child("Очистить")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.clear_staging();
                    this.status = "Отложенные файлы убраны; сами файлы не изменены".into();
                    cx.notify();
                }))
        )
    }

    // --------------------------------------------------------------- panes

    pub(crate) fn pane_width_for(&self, side: GroupId) -> f32 {
        crate::layout::effective_pane_width(self.pane_width, self.pane_measured_widths.get(&side).copied())
    }

    /// Folders shown in a pane: the trail of the current folder and, in
    /// columns mode, a preview of the selected subfolder.
    pub(crate) fn pane_columns(&self, side: GroupId) -> Vec<PathBuf> {
        let path = self.pane_path(side);
        if !self.miller(side) {
            return vec![path];
        }
        // A marquee reaching a folder must not open its preview: the columns
        // would shift under the gesture and cancel it.
        let marquee_here = self.marquee.as_ref().is_some_and(|m| m.side == side);
        let preview = (side == self.active_side() && !marquee_here).then(|| self.selected.clone()).flatten()
            .filter(|selected| {
                selected.parent() == Some(path.as_path())
                    && self.dirs.cache.get(&path).is_some_and(|listing| {
                        crate::keys::entry_at(listing, selected).is_some_and(|entry| entry.is_directory)
                    })
            });
        // A narrow viewport may omit the optional preview, never the trail.
        let fit = crate::layout::column_capacity(self.pane_width_for(side));
        let preview = preview.filter(|_| fit > 1);
        crate::layout::column_paths(&path, preview.as_deref())
    }

    fn pane(&mut self, side: GroupId, cx: &mut Context<Self>) -> AnyElement {

        let path = self.pane_path(side);
        let pane_width = self.pane_width_for(side);
        let body = if self.miller(side) {
            let folders = self.pane_columns(side);
            let current_index = folders.iter().position(|folder| folder == &path).unwrap_or(folders.len() - 1);
            let group_id = format!(
                "miller-{}-{}-{}",
                // This pane's own tab: another pane's tab switch must not reset its columns.
                self.browser.group(side).map_or(0, |group| group.tabs[group.active_tab].id()),
                side.0,
                crate::layout::column_identity(pane_width, folders.len(), current_index),
            );
            let scroll = self.column_scroll_handles.entry(side).or_default().clone();
            if let Some(reveal) = self.motion.column_reveals.get_mut(&side) {
                let current = scroll.offset().x / px(1.);
                let instant = !crate::theme::animations() || self.column_resize.is_some() || self.marquee.is_some();
                if let Some((next,active)) = reveal.sample(current, std::time::Instant::now(), instant) {
                    scroll.set_offset(gpui::point(px(next),px(0.)));
                    if active { self.motion.late_frame.set(true); }
                }
            }
            let widths = self.column_widths_for(side, &folders);
            let reveal_key = format!("{group_id}-{:?}-{:?}-{}-{:?}", path, folders.last(), pane_width as u32, widths);
            let logical_width = widths.iter().sum::<f32>().max(pane_width);
            // Place the complete chain before the first frame. A saved tab
            // offset below takes precedence over the default current column.
            if self.motion.content.contains_key(&side) && !self.column_reveal_keys.contains_key(&side)
                && pane_width > 0. && logical_width > pane_width {
                let start = widths[..current_index].iter().sum::<f32>();
                let target = crate::layout::reveal_column_offset(&widths,current_index,pane_width,
                    start,widths[current_index],0.).clamp(pane_width-logical_width,0.);
                scroll.set_offset(gpui::point(px(target), px(0.)));
            }
            if let Some((saved_path, offset)) = self.history_column_offset.remove(&side) {
                if saved_path == path {
                    scroll.set_offset(gpui::point(px(offset.clamp(-(logical_width-pane_width).max(0.), 0.)), px(0.)));
                    self.column_reveal_keys.insert(side, reveal_key.clone());
                    self.motion.column_reveals.remove(&side);
                }
            }
            let now=std::time::Instant::now();
            let tab=self.browser.group(side).map_or(0,|g|g.tabs[g.active_tab].id() as usize);
            let animate=crate::theme::animations() && self.column_resize.is_none() && self.marquee.is_none()
                && self.renaming.is_none() && !self.dragging_files(cx)
                && !self.motion.spatial.get(&side).is_some_and(|m|m.active());
            let whole_pane = self.motion.content.contains_key(&side);
            let presence=self.motion.column_presence.entry(side).or_default();
            presence.observe(tab,&folders,&widths,pane_width,scroll.offset().x/px(1.),now,animate && !whole_pane);
            let poses:Vec<_>=folders.iter().map(|p|presence.entrance(p,now)).collect();
            let departures=presence.departures(now);
            if presence.active(now) {self.motion.late_frame.set(true);}
            // Keep enough extent for the last offset until reveal moves it
            // into the shorter trail. Otherwise GPUI clamps backward navigation
            // during prepaint, before Reveal can animate a single frame.
            let revealing=self.column_reveal_keys.get(&side)!=Some(&reveal_key)
                || self.motion.column_reveals.get(&side).is_some_and(|r|r.active())
                || self.motion.column_presence.get(&side).is_some_and(|p|p.active(now));
            let content_width=px(crate::layout::column_motion_extent(logical_width,pane_width,scroll.offset().x/px(1.),revealing));
            let mut group = div().id(group_id).w(content_width).h_full().flex().flex_row().flex_none();
            for (index, folder) in folders.iter().enumerate() {
                // The folder of the next column is highlighted as the trail.
                let trail = folders.get(index + 1).cloned();
                // Cached metadata only. Retain the visible viewport, never live controls.
                let visible=self.motion.column_presence.get(&side).is_some_and(|presence|presence.visible(folder));
                let rows = self.folder_view(side, folder);
                let snapshots=if !visible{Vec::new()}else{rows.as_ref().map_or_else(Vec::new,|(listing,order)|{
                    let Some(handle)=self.scroll_handles.get(&(side,folder.clone())) else{return Vec::new();};
                    let handle=handle.0.borrow();let scroll=&handle.base_handle;
                    let height=scroll.bounds().size.height/px(1.);let offset=scroll.offset().y/px(1.);
                    if height<=0. {return Vec::new();}
                    let row_h=row_height();let first=((-offset).max(0.)/row_h).floor() as usize;
                    order.iter().enumerate().skip(first).take(64).filter_map(|(position,&i)|{
                        let top=position as f32*row_h+offset;
                        if top>=height{return None;}
                        let entry=&listing.entries[i];
                        Some(crate::column_reveal::RowSnapshot{path:entry.path.clone(),name:entry.name.clone(),
                            directory:entry.is_directory,top,height:row_h,selected:self.pane_highlights(side, &entry.path)})
                    }).collect()
                })};
                if let Some(presence)=self.motion.column_presence.get_mut(&side){presence.snapshot(folder,snapshots);}
                let column = self.column(folder.clone(), side, trail, rows, cx);
                let weak = cx.weak_entity();
                let reveal_scroll = scroll.clone();
                let reveal_key = reveal_key.clone();
                let reveal_widths = widths.clone();
                let reveal_path = path.clone();
                let reveal_tab = self.browser.group(side).map(|group|group.tabs[group.active_tab].id());
                let reveal_last = folders.last().cloned();
                let (alpha,slide)=poses[index];
                let resize_folder = folder.clone();
                let resize_tab = reveal_tab.unwrap_or(0);
                let resize_width = widths[index];
                let column = div().relative().w(px(widths[index])).h_full().flex_none()
                    .child(div().relative().left(px(slide)).size_full().opacity(alpha.max(0.18)).child(column))
                    .child(div().id(("column-resize", index)).absolute().right_0().top_0().bottom_0().w(px(6.))
                        .cursor_col_resize().hover(|style| style.bg(rgb(BORDER_STRONG)))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            if this.interface_modal() || this.browser.group(side).is_none_or(|g| g.tabs[g.active_tab].id() != resize_tab) { return; }
                            this.focus_group(side,cx);
                            this.marquee = None;
                            this.motion.column_reveals.remove(&side);
                            if event.click_count >= 2 {
                                this.column_resize = None;
                                if event.modifiers.alt {
                                    this.set_column_width(side, resize_tab, resize_folder.clone(), None);
                                } else {
                                    this.fit_miller_column(side, resize_tab, &resize_folder, window);
                                }
                                cx.notify();
                                return;
                            }
                            this.column_resize = Some(crate::ColumnResize { group: side, tab: resize_tab, folder: resize_folder.clone(),
                                start_x: event.position.x, start_width: resize_width, width: resize_width });
                            cx.notify();
                        })))
                    .when(index == current_index, |column| column.on_prepaint(move |bounds, _, cx| {
                        let reveal_scroll = reveal_scroll.clone();
                        let reveal_key = reveal_key.clone();
                        let weak = weak.clone();
                        let reveal_widths = reveal_widths.clone();
                        let reveal_path = reveal_path.clone();
                        let reveal_last = reveal_last.clone();
                        cx.defer(move |cx| {
                            let _ = weak.update(cx, |this, cx| {
                                // A deferred layout callback must not scroll a different tab/path.
                                if this.column_resize.is_some() || !this.miller(side) || this.pane_path(side) != reveal_path
                                    || this.browser.group(side).map(|group|group.tabs[group.active_tab].id()) != reveal_tab
                                    || this.pane_columns(side).last() != reveal_last.as_ref() { return; }
                                if this.column_widths_for(side, &this.pane_columns(side)) != reveal_widths { return; }
                                if this.column_reveal_keys.get(&side) == Some(&reveal_key) {
                                    return;
                                }
                                let viewport = reveal_scroll.bounds();
                                if viewport.size.width <= px(0.) { return; }
                                let offset = reveal_scroll.offset().x / px(1.);
                                let start = (bounds.origin.x - viewport.origin.x) / px(1.) - offset;
                                let next = crate::layout::reveal_column_offset(&reveal_widths, current_index,
                                    viewport.size.width / px(1.), start, bounds.size.width / px(1.), offset)
                                    .min(0.).max(-(reveal_widths.iter().sum::<f32>()-viewport.size.width/px(1.)).max(0.));
                                this.column_reveal_keys.insert(side,reveal_key);
                                let instant = !crate::theme::animations() || this.column_resize.is_some()
                                    || this.marquee.is_some() || this.file_drag || whole_pane;
                                let reveal = this.motion.column_reveals.entry(side).or_default();
                                if reveal.begin(offset,next,std::time::Instant::now(),instant) {
                                    cx.notify();
                                } else {
                                    reveal_scroll.set_offset(gpui::point(px(next), px(0.)));
                                    cx.notify();
                                }
                            });
                        });
                    }));
                group = group.child(column);
            }
            // Reserve the horizontal track outside every column's vertical
            // viewport, including its outgoing animation snapshot.
            let track = horizontal_track(content_width, pane_width);
            div().relative().flex_1().min_w_0().min_h_0().overflow_hidden().flex()
                .child(column_scroll_area(gpui::SharedString::from(format!("columns-{}",side.0)), &scroll).mb(px(track)).child(group))
                .children(departures.into_iter().map(|gone| {
                    // The visible snapshot owns mouse hits; wheel input still reaches the list.
                    div().block_mouse_except_scroll().absolute().left(px(gone.x)).top_0().bottom(px(track)).w(px(gone.width)).opacity(gone.alpha)
                        .overflow_hidden().bg(rgb(SURFACE)).border_r_1().border_color(rgb(BORDER))
                        .child(div().h(px(row_height())).px_2().flex().items_center().gap_2()
                            .border_b_1().border_color(rgb(BORDER))
                            .child(icon("fm/folder-fill.svg",FOLDER))
                            .child(div().min_w_0().truncate().text_size(px(ui::SECONDARY_TEXT)).child(browser::display_name(&gone.path))))
                        .child(div().absolute().left_0().right_0().top(px(row_height())).bottom_0().overflow_hidden()
                        .children(gone.rows.into_iter().map(|row|{
                            let (glyph,tint)=if row.directory {("fm/folder-fill.svg",FOLDER)}
                                else{file_icon(row.path.extension().and_then(|v|v.to_str()))};
                            div().absolute().left_0().right_0().top(px(row.top)).h(px(row.height))
                                .px_2().flex().items_center().gap_2().overflow_hidden()
                                .when(row.selected,|item|item.bg(rgb(if side == self.active_side() { ACCENT_SOFT } else { PRESSED })))
                                .text_color(rgb(TEXT))
                                .child(icon(glyph,tint))
                                .child(div().min_w_0().truncate().text_size(px(ui::BODY_TEXT)).child(row.name))
                        })))
                }))
                .child(div().absolute().inset_0().child(gpui_component::scroll::Scrollbar::horizontal(&scroll).viewport_from_layout()))
                .into_any_element()
        } else if self.thumbs_view(side) {
            self.motion.column_reveals.remove(&side);
            self.motion.column_presence.remove(&side);
            self.column_reveal_keys.remove(&side);
            let rows = self.folder_view(side, &path);
            div().flex_1().min_h_0().flex().flex_col()
                .child(self.column(path.clone(), side, None, rows, cx))
                .into_any_element()
        } else {
            self.motion.column_reveals.remove(&side);
            self.motion.column_presence.remove(&side);
            self.column_reveal_keys.remove(&side);
            // Columns keep their widths, as in Explorer: a table wider than
            // the pane scrolls sideways, header and rows together.
            let widths = self.list_widths_for(side);
            let scroll = self.list_scroll_handles.entry(side).or_default().clone();
            let columns = modified_column(pane_width, widths);
            let table_width = px(LIST_LEFT + crate::layout::list_dividers(&widths)[3] + LIST_GAP * 4. + LIST_RIGHT + columns.inset
                + columns.kind_inset + columns.size_inset);
            let track = horizontal_track(table_width, pane_width);
            let table = div().w(table_width).min_w_full().h_full().flex().flex_col()
                .child(self.list_header(side, cx));
            // Scroll real rows with their headings. Empty, loading and
            // error actions instead belong to the visible pane, even when
            // a wide column or a saved scroll offset hides half the table.
            let rows = self.folder_view(side, &path);
            let populated = rows.as_ref().is_some_and(|(_,order)| !order.is_empty());
            let body = self.column(path.clone(), side, None, rows, cx);
            let (table, state) = if populated { (table.child(body),None) } else { (table,Some(body)) };
            div().relative().flex_1().min_w_0().min_h_0().overflow_hidden().flex()
                .child(div().id(SharedString::from(format!("list-table-{}", side.0))).relative().track_scroll(&scroll)
                    .flex_1().min_w_0().min_h_0().mb(px(track)).overflow_x_scroll().restrict_scroll_to_axis().child(table))
                .when_some(state, |pane, body| pane.child(div().absolute().inset_0()
                    .top(px(ui::panels(self.compact_panels).header)).bottom(px(track)).overflow_hidden().child(body)))
                .child(div().absolute().inset_0().child(gpui_component::scroll::Scrollbar::horizontal(&scroll).viewport_from_layout()))
                .into_any_element()
        };
        let target=self.dock_hover.filter(|(id,_)|*id==side).map(|(_,zone)|
            if self.browser.groups.len()>=filemanager_core::panes::MAX_GROUPS {crate::layout::DockZone::Center}else{zone});
        let (dock,dock_moving)=self.motion.docks.entry(side).or_default().sample(target,std::time::Instant::now(),crate::theme::animations());
        if dock_moving {self.motion.late_frame.set(true);}
        let weak = cx.weak_entity();
        let viewport = div().relative().size_full().flex().flex_col().overflow_hidden().bg(rgb(SURFACE));
        #[cfg(all(test, target_os="linux"))]
        let viewport = viewport.when(side == self.active_side(), |v| v.child(crate::layout_smoke::probe("pane-body")));
        viewport.on_prepaint(move |bounds, _, cx| {
                let width = bounds.size.width / px(1.);
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.pane_bounds.insert(side,bounds);
                        if width > 0. && this.pane_measured_widths.get(&side).is_none_or(|old| (*old - width).abs() >= 1.) {
                            this.pane_measured_widths.insert(side,width);
                            cx.notify();
                        }
                    });
                });
            })
            .child(body)
            .drag_over::<TabDrag>(|style,_,_,_|style)
            .on_drag_move::<TabDrag>(cx.listener(move |this,event: &gpui::DragMoveEvent<TabDrag>,_,cx| {
                let Some(zone)=crate::layout::dock_hit((event.event.position.x-event.bounds.origin.x)/px(1.),
                    (event.event.position.y-event.bounds.origin.y)/px(1.),event.bounds.size.width/px(1.),event.bounds.size.height/px(1.)) else {
                    if this.dock_hover.is_some_and(|(id,_)|id==side) {this.dock_hover=None;cx.notify();}
                    return;
                };
                if this.dock_hover!=Some((side,zone)) {this.dock_hover=Some((side,zone));cx.notify();}
            }))
            .on_drop(cx.listener(move |this,drag: &TabDrag,window,cx| {
                use crate::layout::DockZone::*;
                let zone=this.dock_hover.take().filter(|(id,_)|*id==side).map(|(_,zone)|zone).unwrap_or(Center);
                // Its own pane's centre: the tab is already there.
                if zone==Center && drag.group==side {cx.notify();return;}
                if zone == Center {
                    this.move_tab_to(drag, side, usize::MAX, cx);
                } else if this.browser.groups.len() >= filemanager_core::panes::MAX_GROUPS {
                    this.motion.tab_reorder.reset();
                    this.status = "Уже открыты четыре панели. Для переноса отпустите вкладку в центре панели.".into();
                } else {
                    let edge=match zone {Left=>Edge::Left,Right=>Edge::Right,Top=>Edge::Top,Bottom=>Edge::Bottom,Center=>unreachable!()};
                    this.split_group(side,edge,Some((drag.group,drag.index)),window,cx);
                }
                cx.notify();
            }))
            .when_some(dock,|pane,(rect,opacity,zone)| {
                pane.child(div().absolute().left(gpui::relative(rect.x)).top(gpui::relative(rect.y))
                    .w(gpui::relative(rect.w)).h(gpui::relative(rect.h)).opacity(opacity)
                    .bg(crate::theme::accent_alpha(0x22)).border_1().border_color(rgb(ACCENT))
                    .flex().items_center().justify_center()
                    .child(div().px_3().py_1().rounded(px(ui::CONTROL_RADIUS)).bg(rgb(RAISED)).text_color(rgb(TEXT)).text_size(px(ui::SECONDARY_TEXT))
                        .child(crate::dock_motion::label(zone))))
            })
            // Files from Explorer are copied into the pane's folder.
            .drag_over::<ExternalPaths>(|style, _, _, _| style.bg(rgb(ACCENT_SOFT)))
            .on_drop(cx.listener({
                let folder = path.clone();
                move |this, data: &ExternalPaths, _, cx| {
                    this.drop_into(data.paths(), folder.clone(), true, cx);
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| {
                this.focus_group(side,cx);
                let handle = this.focus_handle.clone();
                window.focus(&handle, cx);
                cx.notify();
            }))
            .into_any_element()
    }

    fn list_header(&self, side: GroupId, cx: &mut Context<Self>) -> impl IntoElement {
        let spec = self.sort_for(side);
        let header = |id: &'static str, label: &'static str, key: SortKey, cx: &mut Context<Self>| {
            let active = spec.key == key && !self.manual_orders.enabled(&self.pane_path(side));
            #[cfg(all(test, target_os = "linux"))]
            let label = div().relative().child(crate::layout_smoke::probe(id)).child(label);
            div().id(id).h_full().px_2().flex().items_center().gap_1().cursor_pointer()
                .text_color(rgb(if active { TEXT } else { TEXT_DIM }))
                .hover(|style| style.text_color(rgb(TEXT)))
                .child(label)
                .when(active, |this| this.child(if spec.descending { "↓" } else { "↑" }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    // Each pane sorts on its own.
                    this.set_manual_order(side, false, cx);
                    let next = this.sort_for(side).toggled(key);
                    this.sorts.insert(side, next);
                    if this.active_side() == side { this.reveal_selected(); }
                    cx.notify();
                }))
        };
        let widths = self.list_widths_for(side);
        // Align the title with names, not icons. As the user narrows
        // the column, yield the inset before clipping the title and arrow.
        let space = (widths[0] - crate::layout::LIST_MIN).max(0.);
        let right = space.min(LIST_GAP);
        let left = (space - right).min(LIST_ICON);
        let cell = |index: usize, cell: Stateful<Div>| cell.w(px(widths[index])).flex_none().overflow_hidden();
        let modified = modified_column(self.pane_width_for(side),widths);
        let dividers = crate::layout::list_dividers(&widths);
        let grip = crate::layout::LIST_GRIP;
        // As in Explorer: the divider on a column's right edge sizes that
        // column alone, the ones to its right move along; a double click
        // fits it to its contents.
        let grips = (0..4).map(|index| {
            let x = LIST_LEFT + dividers[index] + LIST_GAP * index as f32 + LIST_GAP / 2.
                + if index==0 {0.} else {modified.inset}
                + if index>=2 {modified.kind_inset} else {0.}
                + if index>=3 {modified.size_inset} else {0.};
            div().id(("list-resize", index)).absolute().top_0().bottom_0().left(px(x - grip)).w(px(grip * 2.))
                .cursor_col_resize().flex().items_center().justify_center()
                .child(div().w(px(1.)).h(px(12.)).bg(rgb(BORDER)))
                .hover(|style| style.bg(rgb(HOVER)))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    if event.click_count >= 2 {
                        this.list_resize = None;
                        this.fit_list_column(side, index, window);
                        cx.notify();
                        return;
                    }
                    this.list_resize = Some((side, index, event.position.x, this.list_widths_for(side)[index]));
                    this.marquee = None;
                }))
        }).collect::<Vec<_>>();
        div().relative().h(px(ui::panels(self.compact_panels).header)).flex_none().flex().items_center().gap(px(LIST_GAP)).pl(px(LIST_LEFT))
            .border_b_1().border_color(rgb(BORDER)).text_size(px(ui::SECONDARY_TEXT)).bg(rgb(SURFACE))
            .child(cell(0, header("sort-name", "Имя", SortKey::Name, cx).pl(px(left)).pr(px(right))))
            .child(cell(1, header("sort-modified", if modified.compact {"Дата"} else {"Изменён"}, SortKey::Modified, cx)
                .ml(px(modified.inset)).when(modified.compact, |title| title.px_1()
                    .tooltip(|window,cx|Tooltip::new("Изменён · сортировка по дате и времени").build(window,cx)))))
            .child(cell(2, header("sort-kind", "Тип", SortKey::Kind, cx).ml(px(modified.kind_inset))))
            .child(cell(3, header("sort-size", "Размер", SortKey::Size, cx).ml(px(modified.size_inset)).justify_end()))
            .children(grips)
    }

    /// Double click on a header divider: the column takes the width of its
    /// widest text in the open folder (and of its own title).
    fn fit_list_column(&mut self, side: GroupId, index: usize, window: &mut Window) {
        let folder = self.pane_path(side);
        let Some((listing, indices)) = self.folder_view(side, &folder) else { return };
        let font = window.text_style().font();
        let text_system = window.text_system().clone();
        let measure = |text: String, size: f32| -> f32 {
            if text.is_empty() { return 0.; }
            let run = gpui::TextRun { len: text.len(), font: font.clone(), color: gpui::black(), background_color: None,
                underline: None, strikethrough: None, letter_spacing: None };
            text_system.shape_line(text.into(), px(size), &[run], None).width / px(1.)
        };
        let title = ["Имя", "Изменён", "Тип", "Размер"][index];
        // The title's own padding and the sort arrow.
        let mut widest = measure(title.to_string(), 12.) + 20.;
        if index == 0 { widest += LIST_ICON - LIST_GAP; }
        for &position in indices.iter().take(5000) {
            let entry = &listing.entries[position];
            let width = match index {
                0 => measure(entry.name.clone(), 13.) + LIST_ICON,
                1 => measure(entry.modified.map(format_time).unwrap_or_default(), 12.),
                2 => measure(kind_label(entry), 12.),
                _ => measure(if entry.is_directory { self.folder_size_label(&entry.path) } else { format_size(entry.size) }, 12.),
            };
            widest = widest.max(width);
        }
        let mut widths = self.list_widths_for(side);
        widths[index] = crate::layout::fit_list_column(widest, 18.);
        self.pane_list_widths.insert(side, widths);
        self.keep_list_widths(side);
    }

    fn column(&mut self, folder: PathBuf, side: GroupId, trail: Option<PathBuf>, rows: Option<ColumnRows>, cx: &mut Context<Self>) -> AnyElement {
        let list_mode = !self.miller(side);
        let mode = if self.thumbs_view(side) { 't' } else if list_mode { 'l' } else { 'c' };
        self.motion.list_location(side, &self.pane_path(side), mode);
        if list_mode { self.auto_folder_sizes(&folder, cx); }
        let mut column = div().size_full().min_h_0().flex().flex_col()
            .when(!list_mode, |this| this.border_r_1().border_color(rgb(BORDER)));
        if !list_mode {
            let current = folder == self.pane_path(side);
            column = column.child(div().h(px(row_height())).flex_none().px_2().flex().items_center()
                .border_b_1().border_color(rgb(BORDER)).text_size(px(ui::SECONDARY_TEXT))
                .text_color(rgb(if current { TEXT } else { TEXT_MUTED }))
                .child(div().min_w_0().truncate().child(browser::display_name(&folder))));
        }
        let background_folder = folder.clone();
        let drop_folder = folder.clone();
        let hover_folder = folder.clone();
        let right_target = self.right_drag.as_ref().filter(|drag| drag.active).and_then(|drag| drag.target.as_ref()) == Some(&folder);
        column = column.on_mouse_down(MouseButton::Right, cx.listener(move |this, event: &MouseDownEvent, window, cx| {
            // Shift+right click on empty space: Explorer's own folder menu.
            if event.modifiers.shift {
                this.explorer_folder_menu(background_folder.clone(), window, cx);
            } else {
                this.open_menu(event.position, MenuTarget::Folder(background_folder.clone()), cx);
            }
        }))
            // Files dropped on the empty space or a file row land in this folder.
            .drag_over::<FileDragInfo>(|style, _, _, _| style.bg(rgb(ACCENT_SOFT)))
            .on_drop(cx.listener(move |this, data: &FileDragInfo, window, cx| {
                if !this.commit_manual_drop(side, &drop_folder, data, window.mouse_position(), window.modifiers(), cx) {
                    this.drop_files(&data.paths, drop_folder.clone(), window.modifiers(), cx);
                }
            }))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if let Some(drag) = this.right_drag.as_mut().filter(|drag| !drag.claimed) {
                    drag.target = Some(hover_folder.clone());
                    drag.claimed = true;
                }
                if this.dragging_files(cx) { this.drag_over_list(&hover_folder); }
            }))
            .when(right_target, |column| column.bg(rgb(ACCENT_SOFT)));

        if let Some((listing, indices)) = rows {
            let motion_key=(side,folder.clone());let now=std::time::Instant::now();
            if self.motion.rows.get(&motion_key).is_some_and(|m|!m.active(now)||!m.matches(&indices)||!std::sync::Arc::ptr_eq(&m.listing,&listing))
                || !crate::theme::animations() || self.renaming.is_some() || self.marquee.is_some() || self.dragging_files(cx) {
                self.motion.rows.remove(&motion_key);
            }
            if self.motion.lists.get(&motion_key).is_some_and(|m|!m.active(now)||!m.matches(&indices)||!std::sync::Arc::ptr_eq(&m.listing,&listing))
                || !crate::theme::animations() || self.renaming.is_some() || self.marquee.is_some() || self.dragging_files(cx) {
                self.motion.lists.remove(&motion_key);
            }
            // Validate once per list, not once per virtual row. A refresh or
            // a filter can change which file the target index refers to.
            if let Some((_, to)) = self.motion.plate_at(side, &folder)
                && (side != self.active_side() || self.motion.rows.contains_key(&motion_key)
                    || self.motion.lists.contains_key(&motion_key)
                    || indices.get(to).is_none_or(|&i| self.selected.as_ref() != Some(&listing.entries[i].path))) {
                self.motion.cancel_plate();
            }
            if indices.is_empty() {
                if folder==self.pane_path(side){self.motion.spatial.remove(&side);}
                let current = folder == self.pane_path(side);
                let quick = current && side == self.active_side() && !self.filter.is_empty();
                let filtered = self.kinds.get(side).is_some() || self.label_filter(side).is_some() || quick;
                let action = if listing.truncated { Some("Повторить") }
                    else if !current { None }
                    else if listing.entries.is_empty() {
                        (!filemanager_core::archive::is_inside(&folder)).then_some("Создать папку")
                    } else if filtered { Some("Сбросить фильтры") }
                    else { (!self.show_hidden).then_some("Показать скрытые") };
                let retry = listing.truncated;
                let empty = listing.entries.is_empty();
                let (glyph,title,detail) = if retry {
                    (icon("fm/alert.svg", WARNING), "Не удалось показать содержимое",
                        Some("Папка прочитана не полностью".to_string()))
                } else if empty {
                    (icon("fm/folder-fill.svg", TEXT_MUTED), "Папка пуста", None)
                } else if filtered {
                    let mut terms = Vec::new();
                    if quick { terms.push(format!("Имя содержит «{}»", self.filter)); }
                    if let Some(kind) = self.kinds.get(side) { terms.push(format!("Тип: {}", self.kinds.title(kind))); }
                    if let Some(label) = self.label_filter(side) { terms.push(format!("Метка: {}", label.name())); }
                    (icon("fm/filter.svg", TEXT_MUTED), "Нет совпадений", Some(terms.join(" · ")))
                } else {
                    (icon("fm/eye-off.svg", TEXT_MUTED), "Только скрытые файлы", None)
                };
                return column.child(
                    div().flex_1().min_w_0().min_h_0().px_2().flex().flex_col().items_center().justify_center().gap_2()
                        .id(SharedString::from(format!("empty-background-{}-{}",side.0,folder.display())))
                        .when(current && !retry, |body| body.on_click(cx.listener({
                            let path = folder.clone();
                            move |this, event: &ClickEvent, window, cx| {
                                if event.modifiers() != gpui::Modifiers::default() { return; }
                                this.blank_release(side,&path,event.click_count(),cx);
                                window.focus(&this.focus_handle,cx);
                            }
                        })))
                        .text_color(rgb(TEXT_MUTED)).text_size(px(ui::SECONDARY_TEXT))
                        .child(div().w(px(36.)).h(px(36.)).flex_none().flex().items_center().justify_center()
                            .rounded_full().bg(rgb(RAISED)).border_1().border_color(rgb(BORDER)).child(glyph))
                        .child(div().max_w_full().text_center().text_size(px(ui::BODY_TEXT))
                            .font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(title))
                        // A pasted name must not wrap and push the recovery action away.
                        .when_some(detail, |body, text| body.child(chrome_control("empty-detail")
                            .relative().min_w_0().max_w_full().truncate().child(text.clone())
                            .tooltip(move |window,cx| Tooltip::new(text.clone()).build(window,cx))))
                        .when_some(action, |body, label| body.child(text_button("empty-action", label, ButtonKind::Ghost).max_w_full()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                if retry {
                                    this.load_directory(folder.clone(), true, cx);
                                    return;
                                }
                                if this.pane_path(side) != folder { return; }
                                this.focus_group(side, cx);
                                window.focus(&this.focus_handle, cx);
                                if empty {
                                    this.begin_new_folder(window, cx);
                                } else if filtered {
                                    if this.kinds.get(side).is_some() { this.set_kind_filter(None, cx); }
                                    if this.label_filter(side).is_some() { this.set_label_filter(None, cx); }
                                    if quick {
                                        this.filter.clear();
                                        this.filter_open = false;
                                        this.search.query.clear();
                                        this.search_input.update(cx, |input, cx| input.set_value("", window, cx));
                                    }
                                    this.status.clear();
                                    cx.notify();
                                } else if !this.show_hidden {
                                    this.toggle_hidden_files(cx);
                                }
                            }))))
                ).into_any_element();
            }
            // Only the current folder is shared by all three presentation modes.
            let spatial_frame=if folder==self.pane_path(side) {
                let animate=crate::theme::animations() && self.renaming.is_none() && self.marquee.is_none() && !self.dragging_files(cx);
                // Retain the last actually presented geometry even at rest.
                // This does not request frames; a delayed mode command can
                // still start from the last visible source without a warm-up.
                if animate {
                    let (frame,moving)=self.motion.spatial.entry(side).or_default().frame(&folder,now,true);
                    if moving {self.motion.late_frame.set(true);}
                    Some(frame)
                }else{self.motion.spatial.remove(&side);None}
            }else{None};
            let handle = self.scroll_handle(side, &folder);
            // Miller ancestors have independent offsets. Comparing those to
            // the active column used to cancel a valid morph after one frame.
            let current_spatial = self.motion.spatial.get(&side).filter(|_| folder == self.pane_path(side)).cloned();
            if let Some(spatial) = &current_spatial {
                let offset=handle.0.borrow().base_handle.offset();
                spatial.observe_scroll(crate::spatial_motion::Position{x:offset.x/px(1.),y:offset.y/px(1.)});
            }
            let manual_mode = self.manual_orders.enabled(&folder);
            let tiles = list_mode && self.thumbs_view(side);
            let columns = if tiles { crate::thumbs::columns(self.pane_width_for(side)) } else { 1 };
            let cell = if tiles { (crate::thumbs::tile_width()+crate::thumbs::TILE_GAP, crate::thumbs::tile_height()+crate::thumbs::TILE_GAP) }
                else { (self.pane_width_for(side).max(1.), row_height()) };
            let manual = self.manual_display(side, &folder, &listing, &indices, &handle.0.borrow().base_handle, columns, cell, tiles, now, cx);
            let (indices, manual_hidden, manual_positions, manual_geometry) = manual.map_or_else(
                || (indices, std::sync::Arc::new(std::collections::HashSet::new()), None, None),
                |display| (display.order, display.hidden, Some(display.logical_positions), display.geometry));
            let count = indices.len();
            let list_id = SharedString::from(format!("list-{}-{}", side.0, folder.display()));
            let background_marquee_folder=folder.clone();
            // Dragging near the top or bottom edge scrolls the list.
            let edge_handle = handle.0.borrow().base_handle.clone();
            // A persistent clock survives a watcher dropping/replacing this list.
            let (opacity, offset) = if !self.miller(side) || folder==self.pane_path(side) {
                self.motion.list_appearance(side)
            }else{(1.,0.)};
            let wheel = crate::smooth_scroll::layer(self.smooth.clone(), format!("list-{}-{}", side.0, folder.display()).into(), edge_handle.clone(), current_spatial);
            let edge_listener = cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| this.edge_scroll_hover(&edge_handle, event.position, cx));
            if list_mode && self.thumbs_view(side) {
                // Tiles: each list item is a row of them.
                let per_row = crate::thumbs::columns(self.pane_width_for(side));
                self.thumb_columns.insert(side, per_row);
                let rows = count.div_ceil(per_row);
                let entry_clock = if !self.dragging_files(cx) && self.renaming.is_none() && self.marquee.is_none()
                    && !self.motion.spatial.get(&side).is_some_and(|m|m.active()) {
                    self.motion.thumbnail_entrance(side)
                } else {None};
                let list_id = SharedString::from(format!("{list_id}-grid-{per_row}-{}",crate::thumbs::size()));
                let instant = !crate::theme::animations() || self.renaming.is_some() || self.marquee.is_some()
                    || self.motion.spatial.get(&side).is_some_and(|m|m.active())
                    || (self.dragging_files(cx) && !manual_mode);
                let moving = self.motion.grids.entry(side).or_default().prepare(&folder, &listing, indices.clone(), per_row,
                    (crate::thumbs::tile_width()+crate::thumbs::TILE_GAP, crate::thumbs::tile_height()+crate::thumbs::TILE_GAP), instant, std::time::Instant::now());
                if moving {self.motion.late_frame.set(true);}
                let plate = self.motion.tile_plate.frame(side.0,&folder,per_row,now,|target| {
                    !instant && !moving && side == self.browser.active && indices.get(target)
                        .is_some_and(|&i|self.selected.as_ref()==Some(&listing.entries[i].path))
                });

                return column.child(div().flex_1().min_h_0().relative().on_mouse_move(edge_listener).child(wheel).child(
                    uniform_list(list_id, rows, cx.processor({ let listing = listing.clone(); move |this, range: Range<usize>, _, cx| {
                        range.map(|row| {
                            let tiles = (row * per_row..((row + 1) * per_row).min(indices.len()))
                                .map(|position| { let entry = listing.entries[indices[position]].clone(); let (x,y)=this.motion.grids.get(&side).map_or((0.,0.),|grid|grid.offset(&entry.path,std::time::Instant::now()));
                                    // The dragged item is represented by the ghost, not an invisible interactive tile.
                                    let tile=if manual_hidden.contains(&entry.path) {
                                        manual_gap(crate::thumbs::tile_height()).w(px(crate::thumbs::tile_width())).into_any_element()
                                    }else{this.tile(&entry, &folder, side, position, per_row, plate, cx).into_any_element()};
                                    let (alpha,dy)=entry_clock.map_or((1.,0.),|at|crate::motion_policy::entry_appearance(at.elapsed(),position));
                                    let left=px((position % per_row) as f32 * (crate::thumbs::tile_width()+crate::thumbs::TILE_GAP)+x);
                                    if let Some(frame)=&spatial_frame {
                                        spatial_slot(frame,&entry.path,tile,Some(crate::thumbs::tile_width()),crate::thumbs::tile_height(),entry.is_directory)
                                            .absolute().left(left).top(px(y+dy)).opacity(alpha).into_any_element()
                                    }else{div().absolute().left(left).top(px(y+dy)).w(px(crate::thumbs::tile_width())).h(px(crate::thumbs::tile_height())).opacity(alpha).child(tile).into_any_element()} })
                                .collect::<Vec<_>>();
                            div().relative().w_full().h(px(crate::thumbs::tile_height() + crate::thumbs::TILE_GAP))
                                .children(tiles).into_any_element()
                        }).collect::<Vec<_>>()
                    }}))
                    .track_scroll(&handle)
                    .h_full()
                    .pt_2().pl_2().pr(px(12.))
                    .on_mouse_down(MouseButton::Left,cx.listener({let folder=background_marquee_folder.clone();move|this,event,window,cx|this.begin_marquee(&folder,side,event,window,cx)}))
                ).opacity(opacity).left(px(offset))).into_any_element();
            }
            let geometry=manual_geometry.or_else(|| self.motion.rows.get(&motion_key).map(|m|m.geometry(now)))
                .or_else(||self.motion.lists.get(&motion_key).map(|m|m.geometry(now)));
            if let Some((geometry,total))=geometry {
                let row_h=row_height();
                let base=handle.0.borrow().base_handle.clone();let viewport=base.bounds().size.height/px(1.);
                // Keyboard requests use the same logical order, but animated content coordinates.
                if let Some(request)=handle.0.borrow_mut().deferred_scroll_to_item.take() {
                    if let Some(row)=geometry.iter().find(|r|r.position==Some(request.item_index)) {
                        let offset=base.offset();let top=row.top*row_h;let bottom=top+row.height*row_h;
                        let y=if top < -offset.y/px(1.) {-top} else if bottom > -offset.y/px(1.)+viewport {viewport-bottom} else {offset.y/px(1.)};
                        base.set_offset(gpui::point(offset.x,px(y.min(0.))));
                    }
                }
                let start=-base.offset().y/px(1.);let end=start+viewport.max(row_h*2.);
                let mut content=div().relative().w_full().h(px(total*row_h)).flex_none();
                for row in geometry.into_iter().filter(|r|r.height>0.001 && (r.top+r.height)*row_h>=start-row_h && r.top*row_h<=end+row_h) {
                    let entry=&listing.entries[row.index];let on_trail=trail.as_ref()==Some(&entry.path);
                    let logical=manual_positions.as_ref().and_then(|positions|positions.get(&row.index).copied()).unwrap_or(row.position.unwrap_or(0));
                    let body=if manual_hidden.contains(&entry.path){manual_gap(row_h).into_any_element()}
                        else{self.row(entry,&folder,side,logical,on_trail,list_mode,list_mode&&row.position.is_some_and(|p|p%2==1),cx)};
                    let mut slot=div().id(SharedString::from(format!("disclosing-{}",entry.path.display())))
                        .absolute().left_0().right_0().top(px(row.top*row_h)).h(px(row.height*row_h)).overflow_hidden()
                        .opacity(row.opacity).child(body);
                    if row.position.is_none() {
                        slot=slot.child(div().absolute().inset_0().occlude()
                            .on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation())
                            .on_mouse_down(MouseButton::Right,|_,_,cx|cx.stop_propagation()));
                    }
                    content=content.child(slot);
                }
                self.motion.late_frame.set(true);
                return column.child(div().flex_1().min_h_0().relative().on_mouse_move(edge_listener).child(wheel).child(
                    div().id(list_id).relative().h_full().w_full().overflow_y_scroll().track_scroll(&base).pl_1().pr(px(12.))
                        .child(content)
                        .on_mouse_down(MouseButton::Left,cx.listener({let folder=background_marquee_folder.clone();move|this,event,window,cx|this.begin_marquee(&folder,side,event,window,cx)}))
                )).into_any_element();
            }
            column = column.child(
                div().flex_1().min_h_0().relative().on_mouse_move(edge_listener).child(wheel).child(
                    uniform_list(list_id, count, cx.processor({ let listing = listing.clone(); move |this, range: Range<usize>, _, cx| {
                        range.map(|position| {
                            let entry = &listing.entries[indices[position]];
                            let on_trail = trail.as_ref() == Some(&entry.path);
                            let logical=manual_positions.as_ref().and_then(|positions|positions.get(&indices[position]).copied()).unwrap_or(position);
                            let row=if manual_hidden.contains(&entry.path){manual_gap(row_height()).into_any_element()}
                                else{this.row(entry, &folder, side, logical, on_trail, list_mode, list_mode && position % 2 == 1, cx)};
                            if let Some(frame)=&spatial_frame {
                                spatial_slot(frame,&entry.path,row,None,row_height(),entry.is_directory).into_any_element()
                            }else{row}
                        }).collect::<Vec<_>>()
                    }}))
                    .track_scroll(&handle)
                    .h_full()
                    .pl_1().pr(px(12.))
                    .on_mouse_down(MouseButton::Left,cx.listener({ let folder=background_marquee_folder.clone(); move |this,event,window,cx|this.begin_marquee(&folder,side,event,window,cx) }))
                ).opacity(opacity).left(px(offset))
            );
            if self.unwatched_folders.contains(&background_marquee_folder) {
                column = column.child(
                    div().px_3().py_1().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_DIM))
                        .child("Без автообновления — F5 обновит")
                );
            }
            if listing.truncated {
                column = column.child(
                    div().px_3().py_1().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(WARNING))
                        .child("Показаны не все элементы: нет доступа или превышен лимит")
                );
            }
        } else if let Some(error) = self.dirs.errors.get(&folder) {
            column = column.child(
                div().p_4().flex().flex_col().gap_2().text_size(px(ui::SECONDARY_TEXT))
                    .child(div().flex().items_center().gap_2().text_color(rgb(DANGER))
                        .child(icon("fm/alert.svg", DANGER)).child("Не удалось открыть папку"))
                    .child(div().text_color(rgb(TEXT_MUTED)).child(error.clone()))
                    .child(text_button(SharedString::from(format!("retry-folder-{}-{}", side.0, folder.display())), "Повторить", ButtonKind::Ghost)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.load_directory(folder.clone(), true, cx);
                        })))
            );
        } else {
            let elapsed = self.dirs.loading_ms(&folder);
            let queued = elapsed.is_none();
            let slow = elapsed.is_some_and(|ms| ms >= 1500);
            let back = (slow || queued) && self.pane_path(side) == folder &&
                self.browser.group(side).is_some_and(|g| g.tabs[g.active_tab].pane.can_go_back());
            if queued || elapsed.is_some_and(|ms| ms >= 500) {
                column = column.child(div().p_3().flex().flex_col().items_center().gap_2()
                    .text_color(rgb(TEXT_MUTED)).text_size(px(ui::SECONDARY_TEXT))
                    .child(loading_indicator(icon("fm/loader.svg", TEXT_DIM), "loading-spinner", Duration::from_millis(900)))
                    .child(if queued { "Ожидание чтения…" } else if slow { "Чтение папки занимает больше времени" } else { "Загрузка…" })
                    .when(back, |row| row.child(text_button("loading-back", "Вернуться назад", ButtonKind::Ghost)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            if this.pane_path(side) != folder { return; }
                            this.focus_group(side, cx);
                            this.go_back(false, cx);
                            window.focus(&this.focus_handle, cx);
                        })))));
            }
        }
        column.into_any_element()
    }

    /// A folded drawing must have the same way back to its revisions in all views.
    fn version_toggle(
        &self, side: GroupId, folder: &Path, path: &Path, key: String, expanded: bool,
        caption: impl IntoElement, cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let folder = folder.to_owned();
        let toggle = div().id(SharedString::from(format!("stack-{}",path.display())));
        #[cfg(all(test, target_os = "linux"))]
        let toggle = toggle.child(crate::layout_smoke::probe("stack-toggle"));
        let glyph = small_icon("fm/chevron-right.svg",themed(TEXT_DIM));
        let chevron = match self.motion.rows.get(&(side,folder.clone()))
            .and_then(|motion| motion.openness(&key,std::time::Instant::now())) {
            Some(open) => glyph.with_transformation(gpui::Transformation::rotate(
                gpui::radians(open * std::f32::consts::FRAC_PI_2))).into_any_element(),
            None => crate::disclosure_motion::chevron(
                SharedString::from(format!("stack-turn-{}",path.display())).into(),expanded,glyph).into_any_element(),
        };
        toggle.flex_none().flex().items_center().gap_0p5().cursor_pointer()
            .tooltip(move |window,cx| Tooltip::new(if expanded {
                "Скрыть прежние версии"
            } else { "Показать прежние версии" }).build(window,cx))
            .child(caption).child(chevron)
            .on_mouse_down(MouseButton::Left, |_,_,cx| cx.stop_propagation())
            .on_click(cx.listener(move |this,_,_,cx| {
                cx.stop_propagation();
                this.toggle_stack(&folder,&key,cx);
            }))
    }

    /// A tile of the thumbnails view: the picture (or a large icon) and the
    /// name under it; clicks, drags and the menu work as on a list row.
    fn tile(&mut self, entry: &Entry, folder: &Path, side: GroupId, position: usize, columns:usize, plate:Option<crate::tile_selection::Point>, cx: &mut Context<Self>) -> Stateful<Div> {
        let (picture_size, tile_h, tile_w) = (crate::thumbs::picture(), crate::thumbs::tile_height(), crate::thumbs::tile_width());
        let path = entry.path.clone();
        let is_dir = entry.is_directory;
        let morph=self.motion.spatial.get(&side).filter(|_|folder==self.pane_path(side))
            .and_then(|m|m.shared_pose(&path,m.sample_time()));
        let focused_pane = side == self.active_side();
        let selected = self.pane_highlights(side, &path);
        let cut = self.cut.contains(&path);
        let plate_part=plate.and_then(|at|crate::tile_selection::coverage(at,position,columns,
            (tile_w,tile_h),crate::thumbs::TILE_GAP));
        // An empty document cannot contain a thumbnail. Shell may supply
        // a generic white page instead, hiding the format-specific icon.
        let picture = if is_dir || entry.size == 0 { None } else { self.thumb(&path, cx) };
        let (icon_path, tint) = entry_icon(entry);
        let right_target = is_dir && self.right_drag.as_ref().filter(|drag| drag.active).and_then(|drag| drag.target.as_ref()) == Some(&path);
        let renaming = self.renaming.is_some() && focused_pane && self.selected.as_ref() == Some(&path);
        let mut tile = div().id(SharedString::from(format!("tile-{}", path.display())))
            .w(px(morph.as_ref().map_or(tile_w,|m|m.size.x))).h(px(morph.as_ref().map_or(tile_h,|m|m.size.y))).flex_none().p_1().flex().flex_col().items_center().gap_1()
            .rounded(px(ui::CONTROL_RADIUS)).cursor_pointer().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(if entry.hidden { TEXT_MUTED } else { TEXT }))
            .when(selected && plate.is_none(), |tile| tile.bg(rgb(if focused_pane { ACCENT_SOFT } else { PRESSED })))
            .when(!selected && right_target, |tile| tile.bg(rgb(ACCENT_SOFT)))
            .when(!selected && !right_target, |tile| tile.hover(|style| style.bg(rgb(HOVER))))
            .relative().overflow_hidden()
            .when_some(plate_part,|tile,(x,y,w,h)|tile.child(div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).rounded(px(ui::CONTROL_RADIUS)).bg(rgb(ACCENT_SOFT))))
            .when_some(plate_part.filter(|_|plate.is_some_and(|at|at.y >= (position/columns) as f32)),
                |tile,(x,y,w,h)| tile.child(div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h.min(2.))).bg(rgb(ACCENT))))
            .when(plate.is_none() && selected && self.pane_cursor(side,&path), |tile| tile.child(div().absolute().top_0().left_0().right_0().h(px(2.)).bg(rgb(if focused_pane {ACCENT} else {TEXT_DIM}))))
            .on_prepaint(track_landing(self.manual_drag.landings.clone(),side,folder.to_path_buf(),path.clone()))
            .children(item_overlays(self.motion.flash_of(&path),
                is_dir.then(|| self.spring_fill(&crate::spring::SpringTarget::Folder(side, path.clone()))).flatten()))
            .when_some(self.manual_drag.strength(side,folder,&path), |item,(committed,strength)| {
                let color=if committed {accent_alpha((strength*85.) as u8)}else{text_alpha((strength*40.) as u8)};
                item.child(div().absolute().inset_0().rounded(px(ui::CONTROL_RADIUS)).bg(color))
            })
            ;
        if let Some(pose)=&morph {
            tile=tile.child(shared_visual(entry,cut,pose,if entry.hidden {TEXT_MUTED}else{TEXT},tint,self.motion.spatial.get(&side).cloned()));
        } else {
        tile=tile.child(div().relative().when(cut, |frame| frame.opacity(CUT_OPACITY)).w_full().h(px(picture_size)).flex_none().flex().items_center().justify_center()
                .child(match picture {
                    Some(file) => img(file).max_w(px(tile_w - 12.)).max_h(px(picture_size)).object_fit(ObjectFit::Contain)
                        // A file that only looks like a picture keeps its icon.
                        .with_fallback(move || svg().path(icon_path).size(px((picture_size / 2.).round())).text_color(rgb(tint)).into_any_element())
                        // A thumbnail just made comes in softly.
                        .opacity(if entry.hidden && !cut { 0.55 } else { 1. } * self.motion.picture_opacity(&format!("thumb:{}", path.display()))).into_any_element(),
                    None => svg().path(icon_path).size(px((picture_size / 2.).round())).text_color(rgb(tint))
                        .when(entry.hidden && !cut, |svg| svg.opacity(0.55)).into_any_element(),
                }));
        tile = if renaming {
            tile.child(self.rename_field(div().w_full().h(px(24.)),22.,ui::SECONDARY_TEXT))
        } else {
            // The work label, as a dot before the name.
            let label = self.label_of(&path).map(|label| div().size(px(8.)).flex_none().rounded_full().bg(gpui::rgb(crate::labels::color(label))));
            tile.child(div().w_full().flex().items_start().justify_center().gap_1()
                .when_some(label, |name, dot| name.child(div().h(px(16.)).flex().items_center().child(dot)))
                .child(div().min_w_0().text_center().line_clamp(2).line_height(px(16.))
                    .on_prepaint(track_shared_label(self.motion.spatial.get(&side).filter(|_|folder==self.pane_path(side)).cloned(),path.clone())).child(entry.name.clone())))
        };
        if !renaming && let Some(Stacked::Head { key, others, expanded, .. }) = self.stack_role(side,folder,&path) {
            // The count overlays only the picture. Expanding does not move the
            // label, the work dot or the hit area of the disclosure itself.
            let count = div().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT)).child(format!("+{others}"));
            let toggle = self.version_toggle(side,folder,&path,key,expanded,count,cx)
                .absolute().top(px(5.)).right(px(5.)).h(px(22.)).px_1()
                .rounded(px(ui::CONTROL_RADIUS)).border_1().border_color(rgb(BORDER))
                .bg(rgb(SURFACE)).hover(|style| style.bg(rgb(HOVER)));
            tile = tile.child(toggle);
            #[cfg(all(test, target_os = "linux"))]
            { tile = tile.child(crate::layout_smoke::probe("stack-tile")); }
        }
        }
        if renaming {
            return tile.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        }
        if is_dir {
            let (internal_target, external_target, hover_target) = (path.clone(), path.clone(), path.clone());
            tile = tile
                .drag_over::<FileDragInfo>(|style, _, _, _| style.bg(rgb(ACCENT_SOFT)))
                .drag_over::<ExternalPaths>(|style, _, _, _| style.bg(rgb(ACCENT_SOFT)))
                .on_drop(cx.listener(move |this, data: &FileDragInfo, window, cx| {
                    cx.stop_propagation();
                    this.drop_files(&data.paths, internal_target.clone(), window.modifiers(), cx);
                }))
                .on_drop(cx.listener(move |this, data: &ExternalPaths, _, cx| {
                    cx.stop_propagation();
                    this.drop_into(data.paths(), external_target.clone(), true, cx);
                }))
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if let Some(drag) = this.right_drag.as_mut().filter(|drag| !drag.claimed) {
                        drag.target = Some(hover_target.clone());
                        drag.claimed = true;
                    }
                    this.drag_over(crate::DropAt::Folder(hover_target.clone()), cx);
                    this.spring_hover(crate::spring::SpringTarget::Folder(side, hover_target.clone()), cx);
                }));
        }
        let (menu_path, menu_folder, column_folder) = (path.clone(), folder.to_path_buf(), folder.to_path_buf());
        let drag_paths = self.browser.entry_paths(side, &path, &self.marked);
        let target = self.drag_target.clone();
        tile.on_drag(FileDragInfo { paths: drag_paths, source: Some((side, folder.to_path_buf())) }, move |info: &FileDragInfo, position, _, cx| {
                cx.new(|_| FileDragPreview::files(info, position, &target))
            })
            .when(is_dir, |row| row.on_mouse_down(MouseButton::Middle, cx.listener({
                let target = path.clone();
                move |this,_,_,cx| { cx.stop_propagation(); this.background_tab(side,&target,cx); }
            })))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.begin_right_press(side, &menu_folder, &menu_path, event.position);
            }))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if this.marquee.is_some() {cx.stop_propagation();return;}
                this.leave_filter_input(window, cx);
                if this.is_double_click(event, &path) {
                    this.open_entry(path.clone(), is_dir, side, cx);
                } else {
                    this.click_entry_at(side, &column_folder, path.clone(), Some(position), event.modifiers(), cx);
                }
            }))
    }

    fn row(&self, entry: &Entry, folder: &Path, side: GroupId, position: usize, on_trail: bool, list_mode: bool, striped: bool, cx: &mut Context<Self>) -> AnyElement {
        let path = entry.path.clone();
        let is_dir = entry.is_directory;
        let morph=self.motion.spatial.get(&side).filter(|_|folder==self.pane_path(side))
            .and_then(|m|m.shared_pose(&path,m.sample_time()));
        let focused_pane = side == self.active_side();
        let selected = self.pane_highlights(side, &path);
        let cut = self.cut.contains(&path);
        // The selection sliding to this row: the part of it over each row
        // it passes is drawn under the row's text; the row it goes to shows
        // its own colour only once it is there.
        let plate = self.motion.plate_at(side, folder);
        // Paint the stationary and moving rail through the same in-bounds
        // layer. A negative inset behind the row border clips the entire rail.
        let rail = if let Some((at,_)) = plate {
            let h = row_height();
            // Round the shared seam only once, including at half-pixel ties.
            let offset = (at.floor() - position as f32) * h + (at.fract() * h).round();
            let top = offset.max(0.);
            let bottom = (offset + h).min(h);
            (bottom > top).then_some((top, bottom-top))
        } else if selected && self.pane_cursor(side,&path) {
            Some((0.,morph.as_ref().map_or(row_height(),|m|m.size.y)))
        } else { None };
        let selected_bg = selected && plate.is_none();
        let ink = plate.map_or(if selected { 1. } else { 0. }, |(at, _)| crate::motion::plate_ink(at, position));
        let (icon_path, tint) = entry_icon(entry);
        let stack = self.stack_role(side, folder, &path).or_else(||self.motion.rows.get(&(side,folder.to_path_buf())).and_then(|m|m.roles.get(&path).cloned()));
        let bg = if selected_bg && focused_pane {
            Some(ACCENT_SOFT)
        } else if selected_bg {
            Some(PRESSED)
        } else if on_trail {
            Some(HOVER)
        } else {
            None
        };
        let base = if striped { STRIPE } else { SURFACE };
        let right_target = is_dir && self.right_drag.as_ref().filter(|drag| drag.active).and_then(|drag| drag.target.as_ref()) == Some(&path);
        let bg = if right_target && !selected { Some(ACCENT_SOFT) } else { bg };
        let text = themed(if entry.hidden { TEXT_MUTED } else { TEXT });
        let metadata_text = themed(TEXT_MUTED);
        let tint = themed(tint);
        let mut row = div().id(SharedString::from(format!("row-{}", path.display())))
            .w_full().h(px(morph.as_ref().map_or(row_height(),|m|m.size.y))).pl(px(8.)).pr_2().flex().items_center().gap_2()
            .text_size(px(ui::BODY_TEXT)).text_color(rgb(text)).cursor_pointer()
            .when_some(bg, |this, bg| this.bg(rgb(bg)))
            .when(bg.is_none() && striped, |this| this.bg(rgb(STRIPE)))
            .when(bg.is_none(), |this| this.hover(|style| style.bg(rgb(HOVER))))
            .relative()
            .on_prepaint(track_landing(self.manual_drag.landings.clone(),side,folder.to_path_buf(),path.clone()))
            .when(on_trail && !selected_bg, |row| row.child(div().absolute().left_0().top_0().bottom_0().w(px(2.)).bg(rgb(ACTIVE_PANE))))
            .when_some(rail, |row, (top,height)| {
                let stripe = div().absolute().left_0().top_0().bottom_0().w(px(2.)).bg(rgb(if focused_pane {ACCENT} else {TEXT_DIM}));
                #[cfg(all(test,target_os="linux"))]
                let stripe = stripe.child(crate::layout_smoke::probe("selection-rail"));
                row.child(div().absolute().left_0().right_0().top(px(top)).h(px(height))
                    .when(plate.is_some(), |part| part.bg(rgb(ACCENT_SOFT))).child(stripe))
            })
            .children(item_overlays(self.motion.flash_of(&path),
                is_dir.then(|| self.spring_fill(&crate::spring::SpringTarget::Folder(side, path.clone()))).flatten()))
            .when_some(self.manual_drag.strength(side,folder,&path), |item,(committed,strength)| {
                let color=if committed {accent_alpha((strength*85.) as u8)}else{text_alpha((strength*40.) as u8)};
                item.child(div().absolute().inset_0().rounded(px(ui::CONTROL_RADIUS)).bg(color))
            })
            // An older version sits indented under the newest one.
            .when(matches!(stack, Some(Stacked::Member { .. })), |row| row.child(div().w(px(16.)).flex_none()))
            .group("file-row");
        if let Some(pose)=&morph {
            row=row.child(shared_visual(entry,cut,pose,text,tint,self.motion.spatial.get(&side).cloned()));
        } else {
        row=row.child(div().size(px(16.)).flex_none().when(cut, |frame| frame.opacity(CUT_OPACITY)).child(match if is_dir { None } else { self.row_icon(&path, cx) } {
                // The program's own icon, as in Explorer.
                Some(image) => img(image).size(px(16.)).flex_none().when(entry.hidden && !selected && !cut, |image| image.opacity(0.55)).into_any_element(),
                None if is_dir && self.favorite_stars => {
                    // A small star in the folder's top left corner: lit for a
                    // favourite, an outline under the pointer otherwise; a
                    // click adds or removes it.
                    let favorite = self.favorites.contains(&path);
                    let target = path.clone();
                    let behind = bg.unwrap_or(base);
                    div().relative().size(px(16.)).flex_none()
                        .child(icon(icon_path, tint).when(entry.hidden && !selected && !cut, |svg| svg.opacity(0.55)))
                        .child(div().id(SharedString::from(format!("star-{}", path.display())))
                            .absolute().top(px(-5.)).left(px(-6.)).size(px(12.)).cursor_pointer()
                            .when(!favorite, |star| star.invisible().group_hover("file-row", |style| style.visible()))
                            .tooltip(move |window, cx| Tooltip::new(if favorite { "Убрать из избранного" } else { "Добавить в избранное" }).build(window, cx))
                            // A halo in the row's colour keeps the star apart from the folder.
                            .child(svg().absolute().inset_0().path("fm/star-fill.svg").size(px(12.)).text_color(rgb(behind)))
                            .child(svg().absolute().top(px(2.)).left(px(2.)).path(if favorite { "fm/star-fill.svg" } else { "fm/star.svg" }).size(px(8.))
                                .text_color(gpui::rgb(if favorite { themed(FAVORITE) } else { themed(TEXT_MUTED) })))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); this.toggle_favorite(&target, cx); })))
                        .into_any_element()
                }
                None => icon(icon_path, tint).when(entry.hidden && !selected && !cut, |svg| svg.opacity(0.55)).into_any_element(),
            }));
        // In the table the name keeps its column's width (less the icon).
        let name_width = list_mode.then(|| {
            let indent = if matches!(stack, Some(Stacked::Member { .. })) { LIST_ICON } else { 0. };
            (self.list_widths_for(side)[0] - LIST_ICON - indent).max(0.)
        });
        let name_cell = || match name_width {
            Some(width) => div().w(px(width)).flex_none().min_w_0().overflow_hidden(),
            None => div().flex_1().min_w_0(),
        };
        // F2 edits the name in place; Enter applies, Esc or a click elsewhere cancels.
        row = if self.renaming.is_some() && side == self.active_side() && self.selected.as_ref() == Some(&path) {
            // A compact field that fits the 24 px row and starts where the name does.
            row.child(self.rename_field(name_cell().h(px(row_height())).ml(px(-5.)).mr(px(5.)),20.,ui::BODY_TEXT))
        } else {
            let badge = |text: String| div().flex_none().px_1p5().rounded_sm().text_size(px(ui::CAPTION_TEXT))
                .bg(rgb(crate::palette::mix(themed(ACCENT_SOFT), themed(BORDER), ink))).text_color(rgb(themed(TEXT_MUTED)))
                .child(text);
            let mut label = div().min_w_0().truncate()
                .on_prepaint(track_shared_label(self.motion.spatial.get(&side).filter(|_|folder==self.pane_path(side)).cloned(),path.clone()))
                .child(entry.name.clone());
            if !list_mode {
                if let (Some(group), Some(vertical), Some(horizontal)) = (self.browser.group(side),
                    self.scroll_handles.get(&(side, folder.to_path_buf())), self.column_scroll_handles.get(&side)) {
                    let tab = group.tabs[group.active_tab].id();
                    let vertical = vertical.0.borrow().base_handle.clone();
                    let horizontal = horizontal.clone();
                    let tips = self.name_tips.clone();
                    let path = path.clone();
                    let name = entry.name.clone();
                    label = label.on_prepaint(move |bounds, window, app| {
                        tips.record(side, tab, &path, &name, bounds, &vertical, &horizontal, window, app);
                    });
                }
            }
            #[cfg(all(test, target_os = "linux"))]
            if list_mode { label = label.relative().child(crate::layout_smoke::probe("list-entry-name")); }
            let name = name_cell().flex().items_center().gap_1p5().child(label);
            let name = match &stack {
                Some(Stacked::Head { key, label, others, expanded }) => {
                    name.child(self.version_toggle(side,folder,&path,key.clone(),*expanded,
                        badge(format!("{label} +{others}")),cx))
                }
                Some(Stacked::Member { label, .. }) => name.child(badge(label.clone())),
                None => name,
            };
            // The work status: a dot, with its name where the list has room.
            let name = match self.label_of(&path) {
                Some(label) => {
                    let color = crate::labels::color(label);
                    let dot = div().size(px(8.)).flex_none().rounded_full().bg(gpui::rgb(color))
                        .when(selected, |dot| dot.border_1().border_color(rgb(SELECTION_TEXT)));
                    if list_mode && name_width.is_some_and(|w| w >= 190.) && stack.is_none() {
                        name.child(div().flex_none().flex().items_center().gap_1()
                            .text_size(px(ui::CAPTION_TEXT))
                            .text_color(gpui::rgb(crate::palette::mix(color, themed(TEXT), ink)))
                            .child(dot).child(label.name()))
                    } else {
                        name.child(dot.id(("label-dot",position))
                            .tooltip(move |window,cx|Tooltip::new(label.name()).build(window,cx)))
                    }
                }
                None => name,
            };
            row.child(name)
        };
        if list_mode {
            let widths = self.list_widths_for(side);
            let date = modified_column(self.pane_width_for(side), widths);
            let caption = entry.modified.map(|time| if date.compact {
                filemanager_core::format::format_short_date(time)
            } else { format_time(time) }).unwrap_or_default();
            let text = div().min_w_0().truncate().child(caption);
            #[cfg(all(test, target_os = "linux"))]
            let text = text.relative().child(crate::layout_smoke::probe("modified-text"));
            let hint = |time| move |window:&mut Window,cx:&mut gpui::App|
                Tooltip::new(format!("Изменён: {}",format_time(time))).build(window,cx);
            row = row
                .when_some(entry.modified.filter(|_|date.hidden),|row,time| row.tooltip(hint(time)))
                .child(div().id("modified").w(px(widths[1])).flex_none().ml(px(date.inset))
                    .flex().items_center().px_2().when(date.compact, |cell|cell.px_1())
                    .text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(metadata_text))
                    .when_some(entry.modified.filter(|_|date.compact),|cell,time|cell.tooltip(hint(time)))
                    .child(text))
                .child(div().w(px(widths[2])).flex_none().ml(px(date.kind_inset)).px_2().truncate().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(metadata_text))
                    .child(kind_label(entry)))
                .child(div().w(px(widths[3])).flex_none().ml(px(date.size_inset)).px_2().flex().justify_end().text_size(px(ui::SECONDARY_TEXT))
                    .text_color(rgb(metadata_text))
                    .child(div().min_w_0().truncate()
                        .child(if is_dir { self.folder_size_label(&entry.path) } else { format_size(entry.size) })));
        } else if is_dir {
            row = row.child(small_icon("fm/chevron-right.svg", themed(TEXT_DIM)));
        }
        }
        if is_dir {
            let internal_target = path.clone();
            let external_target = path.clone();
            row = row
                .drag_over::<FileDragInfo>(|style, _, _, _| style.bg(rgb(ACCENT_SOFT)).border_1().border_color(rgb(ACCENT)))
                .drag_over::<ExternalPaths>(|style, _, _, _| style.bg(rgb(ACCENT_SOFT)).border_1().border_color(rgb(ACCENT)))
                // Inside the app: Explorer's rule (see drop_files); from Explorer it copies.
                .on_drop(cx.listener(move |this, data: &FileDragInfo, window, cx| {
                    cx.stop_propagation();
                    this.drop_files(&data.paths, internal_target.clone(), window.modifiers(), cx);
                }))
                .on_mouse_move(cx.listener({ let target = path.clone(); move |this, _, _, cx| {
                    if let Some(drag) = this.right_drag.as_mut().filter(|drag| !drag.claimed) {
                        drag.target = Some(target.clone());
                        drag.claimed = true;
                    }
                    this.drag_over(crate::DropAt::Folder(target.clone()), cx);
                    this.spring_hover(crate::spring::SpringTarget::Folder(side, target.clone()), cx);
                }}))
                .on_drop(cx.listener(move |this, data: &ExternalPaths, _, cx| {
                    cx.stop_propagation();
                    this.drop_into(data.paths(), external_target.clone(), true, cx);
                }));
        }
        let column_folder = folder.to_path_buf();
        let menu_path = path.clone();
        let menu_folder = folder.to_path_buf();
        // While the name is edited the mouse belongs to the text field:
        // pressing and moving selects text, it must not drag the file or
        // start a frame selection in the column.
        if self.renaming.is_some() && side == self.active_side() && self.selected.as_ref() == Some(&path) {
            return row.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).into_any_element();
        }
        // Dragging a selected row carries the whole selection.
        let drag_paths = self.browser.entry_paths(side, &path, &self.marked);
        let target = self.drag_target.clone();
        row.when(self.motion.rows.contains_key(&(side,folder.to_path_buf())) || self.motion.lists.contains_key(&(side,folder.to_path_buf())),
                |row|row.on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation()))
            .on_drag(FileDragInfo { paths: drag_paths, source: Some((side, folder.to_path_buf())) }, move |info: &FileDragInfo, position, _, cx| {
                cx.new(|_| FileDragPreview::files(info, position, &target))
            })
            .when(is_dir, |row| row.on_mouse_down(MouseButton::Middle, cx.listener({
                let target = path.clone();
                move |this,_,_,cx| { cx.stop_propagation(); this.background_tab(side,&target,cx); }
            })))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.begin_right_press(side, &menu_folder, &menu_path, event.position);
            }))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if this.marquee.is_some() {cx.stop_propagation();return;}
                this.leave_filter_input(window, cx);
                if this.is_double_click(event, &path) {
                    this.open_entry(path.clone(), is_dir, side, cx);
                } else {
                    this.click_entry_at(side, &column_folder, path.clone(), Some(position), event.modifiers(), cx);
                }
            }))
            .into_any_element()
    }

    fn search_results(&mut self, cx: &mut Context<Self>) -> AnyElement {
        use filemanager_core::find::Kind;
        use crate::search_panel::{DEPTHS, PERIODS, SYNTAX_HINT};
        let root = self.search.root.clone().unwrap_or_default();
        let chip = |id: &'static str, label: &'static str, active: bool| {
            div().id(id).h(px(24.)).px_2().flex().items_center().gap_1().rounded(px(ui::CONTROL_RADIUS)).cursor_pointer()
                .text_size(px(ui::SECONDARY_TEXT)).border_1()
                .when(active, |chip| chip.bg(rgb(ACCENT_SOFT)).border_color(rgb(ACCENT_SOFT)).text_color(rgb(TEXT)))
                .when(!active, |chip| chip.border_color(rgb(BORDER)).text_color(rgb(TEXT_MUTED))
                    .hover(|style| style.bg(rgb(HOVER)).text_color(rgb(TEXT))))
                .child(label)
        };
        let kind = self.search.kind;
        let busy = self.search.busy;
        let title = div().flex().items_center().gap_2()
            .child(icon("fm/search.svg", ACCENT))
            .child(div().flex_1().min_w_0().truncate().font_weight(gpui::FontWeight::SEMIBOLD)
                .child(format!("«{}» в папке «{}»", self.search.query.trim(), browser::display_name(&root))))
            .child(if busy {
                text_button("search-stop", "Остановить", ButtonKind::Ghost)
                    .on_click(cx.listener(|this, _, _, cx| { this.cancel_search(); cx.notify(); }))
            } else {
                text_button("search-again", "Искать снова", ButtonKind::Ghost)
                    .on_click(cx.listener(|this, _, _, cx| this.run_search(cx)))
            })
            .child(icon_button("search-close", "fm/x.svg", "Закрыть поиск (Esc)", false, true)
                .on_click(cx.listener(|this, _, window, cx| this.key_dismiss(&keys::DismissOverlay, window, cx))));
        let filters = div().flex().flex_wrap().items_center().gap_1()
            .child(chip("search-any", "Всё", kind == Kind::Any)
                .on_click(cx.listener(|this, _, _, cx| this.set_search_kind(Kind::Any, cx))))
            .child(chip("search-files", "Файлы", kind == Kind::Files)
                .on_click(cx.listener(|this, _, _, cx| this.set_search_kind(Kind::Files, cx))))
            .child(chip("search-folders", "Папки", kind == Kind::Folders)
                .on_click(cx.listener(|this, _, _, cx| this.set_search_kind(Kind::Folders, cx))))
            .child(div().w_2())
            .child(chip("search-period", PERIODS[self.search.period].0, self.search.period > 0)
                .tooltip(|window, cx| Tooltip::new("Дата изменения: щёлкните, чтобы сменить").build(window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.cycle_search_period(cx))))
            .child(chip("search-depth", DEPTHS[self.search.depth].0, self.search.depth > 0)
                .tooltip(|window, cx| Tooltip::new("Сколько уровней вложенных папок просматривать: щёлкните, чтобы сменить").build(window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.cycle_search_depth(cx))))
            .child(chip("search-content", "И в тексте файлов", self.search.content)
                .tooltip(|window, cx| Tooltip::new("Искать слова ещё и внутри текстовых файлов (txt, csv, xml, lsp, dxf…)").build(window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_search_content(cx))))
            .child(div().id("search-help").ml_1().child(small_icon("fm/help.svg", TEXT_DIM))
                .tooltip(|window, cx| Tooltip::new(SYNTAX_HINT).build(window, cx)));
        let summary = div().flex().items_center().gap_2().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM))
            .when(busy, |row| row.child(loading_indicator(small_icon("fm/loader.svg", ACCENT), "search-spin", Duration::from_secs(1))))
            .child(self.search_summary());
        let header = div().flex_none().px_3().py_2().flex().flex_col().gap_2().border_b_1().border_color(rgb(BORDER))
            .child(title).child(filters).child(summary);
        let columns = div().flex_none().h(px(26.)).px_3().flex().items_center().gap_2().text_size(px(ui::SECONDARY_TEXT))
            .text_color(rgb(TEXT_MUTED)).border_b_1().border_color(rgb(BORDER))
            .child(div().w(px(16.)).flex_none())
            .child(div().w(gpui::relative(0.38)).flex_none().child("Имя"))
            .child(div().flex_1().min_w_0().child("Папка"))
            .child(div().w(px(84.)).flex_none().flex().justify_end().child("Размер"))
            .child(div().w(px(128.)).flex_none().child("Изменён"))
            .child(div().w(px(20.)).flex_none());
        let count = self.search.hits.len();
        let search_wheel = crate::smooth_scroll::layer(self.smooth.clone(), "search-hits".into(), self.search.scroll.0.borrow().base_handle.clone(), None);
        let list = uniform_list("search-hits", count, cx.processor(move |this, range: Range<usize>, _, cx| {
            let root = this.search.root.clone().unwrap_or_default();
            range.map(|index| {
                let hit = &this.search.hits[index];
                let generation = this.search.displayed_generation;
                let current = this.search.current_rows();
                let selected = current && this.search.selected == Some(index);
                let folder = hit.path.parent().map(|parent| parent.strip_prefix(&root).unwrap_or(parent).display().to_string())
                    .filter(|relative| !relative.is_empty()).unwrap_or_else(|| "·".into());
                let (icon_path, tint) = if hit.is_dir { ("fm/folder-fill.svg", FOLDER) }
                    else { file_icon(hit.path.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref()) };
                let text = if selected { SELECTION_TEXT } else { TEXT };
                let dim = if selected { SELECTION_TEXT } else { TEXT_DIM };
                let reveal = hit.path.clone();
                div().id(("search-hit", index)).group("hit").w_full().h(px(row_height())).px_2().flex().items_center().gap_2()
                    .rounded(px(ui::CONTROL_RADIUS)).opacity(if current {1.} else {0.45}).text_color(rgb(text))
                    .when(current, |row| row.cursor_pointer())
                    .when(selected, |row| row.bg(rgb(SELECTED)))
                    .when(!selected, |row| row.hover(|style| style.bg(rgb(HOVER))))
                    .child(match this.system_icon(&hit.path).filter(|_| !hit.is_dir) {
                        Some(image) => img(image).size(px(16.)).flex_none().into_any_element(),
                        None => icon(icon_path, if selected { SELECTION_TEXT } else { tint }).into_any_element(),
                    })
                    .child(div().w(gpui::relative(0.38)).flex_none().min_w_0().flex().items_center().gap_1()
                        .child(div().min_w_0().truncate().child(browser::display_name(&hit.path)))
                        .when(hit.by_content, |name| name.child(div().flex_none().px_1().rounded_sm().text_size(px(10.))
                            .bg(rgb(if selected { SELECTED_BORDER } else { ACCENT_SOFT })).child("в тексте"))))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(dim)).child(folder))
                    .child(div().w(px(84.)).flex_none().flex().justify_end().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(dim))
                        .child(if hit.is_dir { String::new() } else { format_size(hit.size) }))
                    .child(div().w(px(128.)).flex_none().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(dim))
                        .child(hit.modified.map(format_time).unwrap_or_default()))
                    .child(div().id(("search-reveal", index)).flex_none().size(px(20.)).rounded_sm().flex().items_center()
                        .justify_center().invisible().group_hover("hit", |style| style.visible())
                        .hover(|style| style.bg(rgb(HOVER)))
                        .child(small_icon("fm/external.svg", dim))
                        .tooltip(|window, cx| Tooltip::new("Показать в папке").build(window, cx))
                        .on_click(cx.listener({ let reveal = reveal.clone(); move |this, _, _, cx| {
                            cx.stop_propagation();
                            if !this.search.accepts_row(generation, index, &reveal) { return; }
                            this.reveal_search_hit(reveal.clone(), false, cx);
                        }})))
                    .when(hit.is_dir, |row| row.on_mouse_down(MouseButton::Middle, cx.listener({
                        let path = reveal.clone();
                        move |this,_,_,cx| {
                            cx.stop_propagation();
                            if this.search.accepts_row(generation,index,&path) {
                                this.background_tab(this.active_side(),&path,cx);
                            }
                        }
                    })))
                    .on_click(cx.listener({ let reveal = reveal.clone(); move |this, event: &ClickEvent, window, cx| {
                        if !this.search.accepts_row(generation, index, &reveal) { return; }
                        this.leave_filter_input(window,cx);
                        if this.is_double_click(event, &reveal) {
                            this.open_search_hit(index, cx);
                        } else {
                            this.search.select_row(index);
                            this.status = format!("Выбрано: {}", reveal.display());
                            cx.notify();
                        }
                    }}))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, window, cx| {
                        if !this.search.accepts_row(generation, index, &reveal) { return; }
                        this.leave_filter_input(window,cx);
                        this.search.select_row(index);
                        cx.notify();
                    }))
            }).collect::<Vec<_>>()
        })).track_scroll(&self.search.scroll).flex_1().min_h_0().px_1();
        div().id("search-results").size_full().min_h_0().flex().flex_col().bg(rgb(SURFACE))
            .child(header)
            .when(count > 0, |panel| panel.child(columns).child(div().flex_1().min_h_0().flex().flex_col().relative().child(search_wheel).child(list)))
            .when(count == 0 && !busy, |panel| panel.child(
                div().flex_1().flex().flex_col().items_center().justify_center().gap_2().px_6()
                    .text_color(rgb(TEXT_DIM)).text_size(px(ui::SECONDARY_TEXT))
                    .child(icon("fm/search.svg", BORDER_STRONG))
                    .child(if self.search.stopped { "Поиск остановлен" } else { "Ничего не найдено" })
                    .child(div().max_w(px(520.)).text_center().child(SYNTAX_HINT))))
            .into_any_element()
    }

    // ----------------------------------------------------------- inspector

    fn inspector(&mut self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        // Keep the metadata aligned and reserve the clear target even before
        // a label is chosen. Do not shrink any of the hit targets.
        let rail = Label::ALL.len() as f32 * (LABEL_TARGET + 4.) + LABEL_TARGET;
        let field = (width - 2. * 12. - 8. - rail).clamp(0., ui::INSPECTOR_LABEL_WIDTH);
        let caption = |name: &'static str| div().w(px(field)).flex_none().text_color(rgb(TEXT_MUTED)).child(name);
        let property = |name: &'static str, value: String| div().flex().gap_2().text_size(px(ui::SECONDARY_TEXT))
            .child(caption(name))
            .child(div().flex_1().min_w_0().text_color(rgb(TEXT)).child(value));
        let mut panel = div().id("inspector").size_full().min_w_0().min_h_0().flex().flex_col().gap_3().p_3()
            .overflow_y_scrollbar().bg(rgb(PANEL)).text_size(px(ui::BODY_TEXT));
        if self.document_preview.is_some() || self.preview_launch_busy {
            panel = panel.child(text_button("document-preview-close", "Закрыть предпросмотр", ButtonKind::Ghost)
                .on_click(cx.listener(|this, _, _, cx| this.close_document_preview(cx))));
        }
        if self.operation_review {
            panel = panel.child(div().flex().items_center().justify_between()
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child("Последние операции"))
                    .child(icon_button("close-review", "fm/x.svg", "Закрыть", false, true)
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_operation_review(cx)))))
                .child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED))
                    .child("Последние 30 операций и незавершённые резервы"));
            if let Some(control) = &self.transfers.control {
                let progress = control.progress();
                panel = panel.child(div().child(format!("Обработано: {}/{}", progress.processed, progress.total)))
                    .child(text_button("queue-pause", if self.transfers.all_paused() { "Продолжить все" } else { "Пауза всех" }, ButtonKind::Ghost)
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_copy_pause(cx))))
                    .child(text_button("queue-cancel", if self.transfers.running.len()>1 {"Отменить все"}else{"Отменить передачу"}, ButtonKind::Ghost)
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_copy(cx))));
            }
            let entries = match &self.operation_alerts {
                None => return panel.child(chrome_control("review-loading")
                    .text_color(rgb(TEXT_MUTED)).child("Читаем журнал…")).into_any_element(),
                Some(Err(message)) => return panel.child(chrome_control("review-problem").flex().flex_col().gap_1()
                    .child(div().text_color(rgb(DANGER)).child("Не удалось прочитать журнал"))
                    .child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED))
                        .child(crate::messages::localize(message)))
                    .child("Повторяем автоматически.")).into_any_element(),
                Some(Ok(records)) if records.is_empty() => return panel.child(chrome_control("review-empty")
                    .text_color(rgb(TEXT_MUTED)).child("Записей пока нет.")).into_any_element(),
                Some(Ok(records)) => records,
            };
            for entry in entries {
                let (title,destination) = crate::messages::operation_labels(entry);
                let problem = matches!(entry.status.as_str(),"failed"|"interrupted") && entry.phase.as_deref() != Some("replace_backup_restored");
                let recovery_id = entry.id;
                let restored_path = entry.destination.clone();
                let row = div().p_2().rounded(px(ui::CONTROL_RADIUS)).bg(rgb(RAISED))
                    .flex().flex_col().flex_none().gap_1().text_size(px(ui::SECONDARY_TEXT))
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(if problem { DANGER } else { TEXT })).child(title))
                    .children(match entry.phase.as_deref() {
                        Some("move_copying") => Some("Этап: создание копии"),
                        Some("move_verifying_copy") => Some("Этап: проверка копии"),
                        Some("move_recycling_source") => Some("Этап: перенос исходника в Корзину"),
                        Some("undo_restoring_source") => Some("Этап: восстановление исходника"),
                        Some("undo_recycling_copy") => Some("Этап: перенос копии в Корзину"),
                        Some("replace_recycling_old") => Some("Этап: прежний файл в Корзину"),
                        Some("replace_setting_old_aside") => Some("Этап: перенос прежнего файла в резервный путь"),
                        Some("replace_restoring_backup") => Some("Этап: восстановление резервного файла"),
                        Some("replace_rolled_back") => Some("Прежний файл возвращён на место"),
                        Some("replace_backup_restored") => Some("Этап: резервный файл восстановлен"),
                        Some("replace_original_at_target") => Some("Прежний файл на исходном месте"),
                        Some("replace_cleaning_backup") => Some("Этап: очистка резерва"),
                        Some("replace_backup_removed") => Some("Резерв удалён"),
                        Some("replace_incoming") => Some("Этап: создание нового файла"),
                        Some("replace_verifying_copy") => Some("Этап: проверка новой копии"),
                        Some("undo_replacement_incoming") => Some("Этап: отмена нового действия"),
                        Some("undo_replacement_restore_old") => Some("Этап: восстановление прежнего файла"),
                        other => other,
                    }.map(str::to_owned))
                    .children(entry.error.as_ref().filter(|text|entry.recovery.as_ref()!=Some(text)).cloned())
                    .children(entry.recovery.clone())
                    .children(entry.backup_path.as_ref().map(|path| div().text_color(rgb(TEXT_MUTED))
                        .child(format!("Резервный путь: {}", path.display()))))
                    .children(entry.backup_state.map(|state| {
                        use filemanager_core::operation_journal::BackupState::*;
                        match state {
                            OriginalAtTarget => "Прежний файл на исходном месте",
                            Available => "Резерв доступен для восстановления",
                            BothVersions => "Оба пути заняты. Проверьте версии вручную",
                            ForeignBackup => "В резервном пути находится другой файл",
                            Missing => "Прежний файл не найден по проверенным путям",
                            Unavailable => "Не удалось проверить пути. Проверьте доступ к носителю и откройте журнал снова",
                        }
                    }))
                    .children((entry.backup_state == Some(filemanager_core::operation_journal::BackupState::Available)
                        && entry.status != "running").then(|| {
                        text_button(SharedString::from(format!("restore-backup-{recovery_id}")), "Восстановить прежний файл", ButtonKind::Ghost)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let Some(journal) = this.operation_journal.clone() else { return; };
                                let target = restored_path.clone();
                                let task = cx.background_spawn(async move { journal.restore_replacement_backup(recovery_id) });
                                cx.spawn(async move |weak, cx| {
                                    let result = task.await;
                                    let _ = weak.update(cx, |this, cx| {
                                        this.status = match result {
                                            Ok(()) => {
                                                if let Some(path) = target.as_deref() { this.refresh_parent_of(path, cx); }
                                                "Прежний файл восстановлен".into()
                                            },
                                            Err(error) => format!("Не удалось восстановить файл: {error}"),
                                        };
                                        cx.notify();
                                    });
                                }).detach();
                            }))
                    }))
                    .child(div().text_color(rgb(TEXT_MUTED)).child(format!("Откуда: {}",crate::messages::readable_paths(&entry.source.display().to_string()))))
                    .children(destination.map(|text|div().text_color(rgb(TEXT_MUTED)).child(text)));
                #[cfg(all(test, target_os = "linux"))]
                let row = row.relative().child(crate::layout_smoke::probe("review-entry"));
                panel = panel.child(row);
            }
            return panel.into_any_element();
        }

        if self.marked.len() > 1 {
            let size = self.selection_volume(true, cx);
            let (files, folders, size, types) = if let (Some(size),Some((f,d,types))) = (size,self.sizes.breakdown()) {
                (f.to_string(),d.to_string(),size,types.clone())
            } else {
                let summary = self.marked[0].parent().and_then(|folder| self.dirs.cache.get(folder))
                    .and_then(|listing| self.sizes.selected_details(listing,&self.marked));
                summary.map(|(f,d,s)|(f.to_string(),d.to_string(),s,String::new()))
                    .unwrap_or_else(|| ("—".into(),"—".into(),"—".into(),String::new()))
            };
            let incomplete = size == "—" || size.starts_with('≥') || size == "Считаем…";
            let tab = self.browser.active_tab().id();
            let stage = self.marked.drag_snapshot();
            let paths = stage.clone();
            let rename = stage.clone();
            let labels = stage.clone();
            return panel
                .child(div().flex().items_center().gap_2()
                    .child(icon("fm/layers.svg", TEXT_MUTED))
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(format!("Выбрано: {}", self.marked.len()))))
                .child(div().flex().flex_col().gap_1p5()
                    .child(property("Состав", format!("Файлов {files} · Папок {folders}")))
                    .when(!types.is_empty(), |d| d.child(property("Типы", types)))
                    .child(chrome_control("group-size").child(property("Размер",size))
                        .when(incomplete,|row|row.tooltip(|window,cx|
                            Tooltip::new("Размер известен не для всех элементов. Знак ≥ означает нижнюю границу.").build(window,cx))))
                    .child(div().flex().items_center().gap_2()
                        .child(caption("Метка"))
                        .child(self.label_picker("group-label", labels, cx))))
                .child(div().flex().gap_2()
                    .child(text_button("group-stage", "Отложить", ButtonKind::Ghost).flex_1()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.inspector_targets(tab,&stage) { this.stage(cx); }
                        })))
                    .child(text_button("group-paths", if width < 260. { "Пути" } else { "Копировать пути" }, ButtonKind::Ghost)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.inspector_targets(tab,&paths) { this.copy_paths(&paths,crate::CopyAs::Path,cx); }
                        }))))
                .child(text_button("group-rename", "Переименовать…", ButtonKind::Ghost).w_full()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.inspector_targets(tab,&rename) { this.begin_bulk_rename(window, cx); }
                    })))
                .into_any_element();
        }
        let selected_entry = self.selected.clone().and_then(|selected| {
            let folder = selected.parent()?.to_path_buf();
            let (listing, _) = self.folder_view(self.browser.active, &folder)?;
            crate::keys::entry_at(&listing, &selected).cloned()
        });
        let current = self.pane_path(self.active_side());
        let (title, icon_path, tint) = match &selected_entry {
            Some(entry) => {
                let (icon_path, tint) = entry_icon(entry);
                (entry.name.clone(), icon_path, tint)
            }
            None if self.selected.is_some() => (browser::display_name(self.selected.as_ref().unwrap()), "fm/file.svg", TEXT_DIM),
            None => (browser::display_name(&current), "fm/folder-fill.svg", FOLDER),
        };
        panel = panel.child(
            div().flex().items_center().gap_2()
                .child(match selected_entry.as_ref().filter(|entry| !entry.is_directory).and_then(|entry| self.system_icon(&entry.path)) {
                    Some(image) => img(image).size(px(16.)).flex_none().into_any_element(),
                    None => icon(icon_path, tint).into_any_element(),
                })
                .child(div().flex_1().min_w_0().flex().flex_col().gap_0p5()
                    .child(div().text_size(px(ui::SECTION_TITLE_TEXT)).font_weight(gpui::FontWeight::SEMIBOLD)
                        .overflow_hidden().child(title))
                    .child(div().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_MUTED))
                        .child(selected_entry.as_ref().map_or_else(|| if self.selected.is_some() {"Файл".to_owned()} else {"Папка".to_owned()},
                            |entry| if entry.is_directory {"Папка".to_owned()} else {entry.extension().map(|ext| ext.to_uppercase()).unwrap_or_else(|| "Файл".to_owned())}))))
        );
        match &selected_entry {
            Some(entry) => {
                let tab = self.browser.active_tab().id();
                let selected = entry.path.clone();
                let other = selected.clone();
                if entry.is_directory {
                    if let Some(brief) = self.inspector.folder.as_ref().filter(|_| self.inspector.path.as_ref() == Some(&entry.path)) {
                        let mut contents = div().flex().flex_col().gap_1().flex_none()
                            .child(property("Внутри", format!("Файлов {} · Папок {}", brief.files, brief.folders)))
                            .when(!brief.types.is_empty(), |d| d.child(property("Типы", brief.types.clone())));
                        if brief.truncated {
                            contents = contents.child(div().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_MUTED))
                                .child("Показана часть содержимого"));
                        }
                        if !brief.latest.is_empty() {
                            contents = contents.child(div().pt_1().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED))
                                .child(if brief.truncated { "Файлы из папки" } else { "Недавно изменены" }));
                        }
                        for (index, child) in brief.latest.iter().enumerate() {
                            let folder = entry.path.clone();
                            let path = child.path.clone();
                            let (symbol, tint) = entry_icon(child);
                            let name = child.name.clone();
                            contents = contents.child(div().id(("inspector-child",index)).flex().items_center().gap_1()
                                .min_w_0().h(px(26.)).rounded_sm().cursor_pointer().hover(|s|s.bg(rgb(HOVER)))
                                .tooltip(move |window,cx|Tooltip::new(name.clone()).build(window,cx))
                                .child(small_icon(symbol,tint))
                                .child(div().flex_1().min_w_0().truncate().text_size(px(ui::SECONDARY_TEXT)).child(child.name.clone()))
                                .child(div().text_color(rgb(TEXT_MUTED)).text_size(px(ui::CAPTION_TEXT)).child(format_size(child.size)))
                                .on_click(cx.listener(move |this,_,_,cx| {
                                    if this.inspector_targets(tab,std::slice::from_ref(&folder)) {
                                        this.navigate_side(this.active_side(), &folder, Some(path.clone()), cx);
                                    }
                                })));
                        }
                        panel = panel.child(contents);
                    }
                    panel = panel.child(div().flex().gap_1()
                        .child(text_button("inspect-tab","Во вкладке",ButtonKind::Ghost).flex_1()
                            .on_click(cx.listener(move |this,_,_,cx| {
                                if this.inspector_targets(tab,std::slice::from_ref(&selected)) { this.open_in_new_tab(&selected,cx); }
                            })))
                        .child(text_button("inspect-beside",if width < 260. { "Рядом" } else { "Открыть рядом" },ButtonKind::Ghost).flex_1()
                            .on_click(cx.listener(move |this,_,_,cx| {
                                if this.inspector_targets(tab,std::slice::from_ref(&other)) { this.open_in_other_pane(&other,cx); }
                            }))));
                } else {
                    panel = panel.child(self.preview_section(entry))
                        .child(div().flex().gap_1()
                            .child(text_button("inspect-expand","Просмотр",ButtonKind::Ghost).flex_1()
                                .tooltip(|window,cx| Tooltip::new("Расширенный просмотр · Пробел").build(window,cx))
                                .on_click(cx.listener(move |this,_,_,cx| {
                                    if this.inspector_targets(tab,std::slice::from_ref(&selected)) { this.toggle_quick_look(cx); }
                                })))
                            .child(text_button("inspect-open","Открыть",ButtonKind::Ghost).flex_1()
                                .on_click(cx.listener(move |this,_,_,cx| {
                                    if this.inspector_targets(tab,std::slice::from_ref(&other)) { this.open_entry(other.clone(),false,this.active_side(),cx); }
                                }))));
                }
                let mut props = div().flex().flex_col().gap_1p5();
                if !entry.is_directory {
                    props = props.child(property("Размер", format_size(entry.size)));
                } else if let Some(Some(size)) = self.sizes.known.get(&entry.path) {
                    props = props.child(property("Размер", format!("{}{}", if size.complete { "" } else { "не меньше " }, format_size(size.bytes))));
                    if !self.inspector.folder.as_ref().is_some_and(|brief| brief.repeats_total(size)) {
                        let label = if size.complete { "Всего" } else { "Учтено" };
                        props = props.child(property(label, format!("Файлов {} · Папок {}", size.files, size.folders)));
                    }
                } else if self.sizes.known.contains_key(&entry.path) {
                    props = props.child(property("Размер", "Считаем…".into()));
                } else if entry.origin.is_some() && !entry.is_symlink {
                    let target = vec![entry.path.clone()];
                    props = props.child(div().child(text_button("inspector-measure", "Посчитать размер", ButtonKind::Ghost)
                        .on_click(cx.listener(move |this,_,_,cx| { if this.inspector_targets(tab,&target) { this.measure_folders(target.clone(), cx); } }))));
                }
                if let Some(modified) = entry.modified {
                    props = props.child(property("Изменён", format_time(modified)));
                }
                props = props.child(div().flex().items_center().gap_2()
                    .child(caption("Метка"))
                    .child(self.label_picker("inspector-label", std::sync::Arc::new(vec![entry.path.clone()]), cx)));
                panel = panel.child(props);
                let copy_target=entry.path.clone();let tip=entry.path.display().to_string();
                panel=panel.child(div().flex().items_center().gap_1().min_w_0()
                    .child(div().id("inspector-path").flex_1().min_w_0().truncate().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED))
                        .child(tip.clone()).tooltip(move |window,cx|Tooltip::new(tip.clone()).build(window,cx)))
                    .child(icon_button("inspector-copy-path","fm/copy.svg","Копировать путь",false,true)
                        .on_click(cx.listener(move |this,_,_,cx| { if this.inspector_targets(tab,std::slice::from_ref(&copy_target)) { this.copy_path(&copy_target,cx); } }))));
                if !entry.is_directory && filemanager_core::preview_host::supports_document(&entry.path) && !entry.path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
                    let path = entry.path.clone();
                    panel = panel.child(text_button("document-preview-open", "Просмотр Windows", ButtonKind::Ghost)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.inspector_targets(tab,std::slice::from_ref(&path)) { this.open_document_preview(path.clone(), cx); }
                        })));
                }
            }
            None if self.selected.is_some() => {
                let selected = self.selected.as_ref().unwrap();
                panel = panel.child(property("Выбранный путь", selected.display().to_string()));
                let message = if self.inspector.loading || selected.parent().is_some_and(|parent| self.dirs.is_loading(parent)) {
                    "Проверяем выбранный путь…".to_owned()
                } else {
                    self.inspector.preview.as_ref().filter(|(kind, _)| kind == "Файл недоступен")
                        .map(|(_, reason)| reason.clone())
                        .unwrap_or_else(|| "Выбранного пути нет в списке. Файл мог быть удалён или перемещён.".into())
                };
                panel = panel.child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(DANGER)).child(message));
            }
            None => {
                let count = self.folder_view(self.browser.active, &current).map(|(_, indices)| indices.len());
                panel = panel.child(div().flex().flex_col().gap_1p5()
                    .child(property("Папка", current.display().to_string()))
                    .when_some(count, |this, count| this.child(property("Содержит", items_label(count)))));
            }
        }
        panel = panel.child(self.versions_section(cx));
        if self.selected.is_some() && self.feed.editing.is_none() {
            let open = self.inspector.show_changes;
            panel = panel.child(div().id("inspect-changes").flex().items_center().gap_1().h(px(28.)).cursor_pointer()
                .text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED))
                .child(small_icon(if open { "fm/chevron-down.svg" } else { "fm/chevron-right.svg" }, TEXT_MUTED))
                .child("Изменения в папке")
                .on_click(cx.listener(|this,_,_,cx| { this.inspector.show_changes = !this.inspector.show_changes; cx.notify(); })));
        }
        if self.selected.is_none() || self.inspector.show_changes || self.feed.editing.is_some() {
            panel = panel.child(self.feed_section(cx));
        }
        panel.into_any_element()
    }

    /// Other files saved as versions of the selected document
    /// (`Отчёт_v_1_6.docx`), newest first; a click selects one.
    fn versions_section(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.inspector.versions.is_empty() {
            return div().into_any_element();
        }
        let mut section = div().flex().flex_col().gap_0p5().pt_2().border_t_1().border_color(rgb(BORDER))
            .child(div().id("versions-toggle").h(px(28.)).flex().items_center().gap_1().cursor_pointer().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED))
                .child(crate::disclosure_motion::chevron("inspector-version-turn".into(), self.versions_expanded, small_icon("fm/chevron-right.svg",TEXT_MUTED)))
                .child(format!("Версии · {}", self.inspector.versions.len()))
                .on_click(cx.listener(|this,_,_,cx| {this.versions_expanded=!this.versions_expanded;cx.notify();})));
        let mut body = div().flex_none().flex().flex_col().gap_0p5();
        for (index, member) in self.inspector.versions.iter().enumerate() {
            let Some(selected) = self.selected.clone() else { break };
            let tab = self.browser.active_tab().id();
            let snapshot = self.inspector.version_source.clone();
            let current = self.selected.as_ref() == Some(&member.path);
            let path = member.path.clone();
            body = body.child(
                div().id(("version", index)).h(px(24.)).px_2().rounded_sm().flex().items_center().gap_2()
                    .text_size(px(ui::SECONDARY_TEXT)).cursor_pointer()
                    .when(current, |row| row.bg(rgb(TRAIL)))
                    .when(!current, |row| row.hover(|style| style.bg(rgb(HOVER))))
                    .child(div().w(px(64.)).flex_none().text_color(rgb(TEXT)).child(if member.version.number.is_empty() { "Исходный".to_owned() } else { member.version.label() }))
                    .child(div().flex_1().min_w_0().truncate().text_color(rgb(TEXT_MUTED))
                        .child(member.modified.map(format_time).unwrap_or_default()))
                    .child(div().flex_none().text_color(rgb(TEXT_DIM)).child(format_size(member.size)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.inspector_targets(tab,std::slice::from_ref(&selected)) ||
                            this.selected.as_ref() != Some(&selected) { return; }
                        let Some(parent) = path.parent() else { return };
                        let Some(list) = this.dirs.cache.get(parent) else { return };
                        if !snapshot.ptr_eq(&this.inspector.version_source) || !snapshot.ptr_eq(&std::sync::Arc::downgrade(list)) ||
                            !crate::keys::entry_at(list,&path).is_some_and(|e| !e.is_directory && !e.is_symlink) { return; }
                        let side = this.active_side();
                        if this.stack_versions {
                            let key = filemanager_core::versions::family_key(&browser::display_name(&path));
                            if this.open_stacks.insert((parent.to_owned(),key)) { this.stacks_rev += 1; }
                        }
                        if !this.folder_view(side,parent).is_some_and(|(list,order)|
                            crate::keys::position_of(&list,&order,&path).is_some()) {
                            this.status = "Версия скрыта фильтром или настройками отображения".into();
                            cx.notify();
                            return;
                        }
                        this.selected = Some(path.clone());
                        this.anchor = Some(path.clone());
                        this.selected_history_event = None;
                        this.marked.clear();
                        this.reveal_selected();
                        cx.notify();
                    }))
            );
        }
        section = section.child(crate::disclosure_motion::reveal("inspector-version-body".into(), self.versions_expanded,
            self.inspector.versions.len() as f32 * 26. - 2., body.into_any_element()));
        section.into_any_element()
    }

    fn preview_section(&self, entry: &Entry) -> AnyElement {
        // GPUI only decodes dimension-validated small PNGs from the helper.
        let current = self.inspector.path.as_ref() == Some(&entry.path);
        let visual = !entry.is_directory && crate::wants_shell_thumbnail(&entry.path)
            && entry.origin.is_some();
        if current && !entry.is_directory && entry.size == 0 && entry.origin.is_some() {
            return div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED)).child("Файл пуст").into_any_element();
        }
        if visual && current {
            let mut frame = div().w_full().h(px(ui::INSPECTOR_PREVIEW_HEIGHT)).p_1().flex_none()
                .rounded(px(ui::PANEL_RADIUS)).bg(rgb(SURFACE)).border_1().border_color(rgb(BORDER))
                .overflow_hidden().flex().items_center().justify_center();
            if let Some(thumbnail) = self.inspector.thumbnail.clone().filter(|_| self.inspector.thumbnail_ready) {
                frame = frame.child(img(thumbnail).size_full().object_fit(ObjectFit::Contain)
                    .opacity(self.motion.picture_opacity(&format!("inspector:{}", entry.path.display()))));
            } else {
                let message = if self.inspector.thumbnail_failed { "Предпросмотр недоступен" } else { "Загрузка предпросмотра…" };
                frame = frame.child(div().flex().flex_col().items_center().gap_2().text_size(px(ui::SECONDARY_TEXT))
                    .text_color(rgb(TEXT_MUTED)).child(icon(if self.inspector.thumbnail_failed {"fm/file.svg"} else {"fm/image.svg"},TEXT_DIM))
                    .child(message));
            }
            return div().flex().flex_col().gap_1()
                .child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED)).child("Предпросмотр"))
                .child(frame).into_any_element();
        }
        if !current || entry.is_directory { return div().into_any_element(); }
        // Text is only a bounded snippet, not an editor. Give it its own
        // scroll identity so another selected file opens at the start.
        let expected_text=entry.extension().is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(),
            "txt"|"md"|"markdown"|"mkd"|"mdown"|"csv"|"log"|"ini"|"json"|"xml"|"yaml"|"yml"|"toml"|"rs"|"py"|"js"|"ts"|"html"|"css"));
        let text=self.inspector.preview.as_ref().filter(|(kind,_)|kind=="text");
        if text.is_some() || (expected_text && self.inspector.loading) {
            let mut frame=div().relative().h(px(ui::INSPECTOR_TEXT_HEIGHT)).min_w_0().flex_none()
                .rounded(px(ui::PANEL_RADIUS)).bg(rgb(SURFACE)).border_1().border_color(rgb(BORDER)).overflow_hidden();
            if let Some((_,description))=text {
                let selection = self.inspector.selection.frame();
                let snippet = div().id(SharedString::from(format!("preview-text:{}",entry.path.display())))
                    .size_full().p_2().overflow_scrollbar().font_family("monospace").text_size(px(ui::SECONDARY_TEXT))
                    .text_color(rgb(TEXT))
                    .child(div().flex().flex_col().children(description.split('\n').enumerate().map(|(index,line)|
                        div().flex().items_start().gap_2().flex_none()
                            .child(div().w(px(28.)).flex_none().text_color(rgb(TEXT_DIM)).child((index+1).to_string()))
                            .child(div().whitespace_nowrap().flex_none().child(selection.plain(line.to_owned()))))));
                frame = frame.child(selection.wrap(snippet));
            } else {
                frame=frame.child(div().size_full().flex().items_center().justify_center()
                    .text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED)).child("Загрузка текста…"));
            }
            return div().flex().flex_col().gap_1()
                .child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED)).child(if crate::markdown_preview::supports(&entry.path) { "Markdown · Пробел для просмотра" } else { "Начало файла" }))
                .child(frame).into_any_element();
        }
        if let Some((kind,description))=&self.inspector.preview {
            if kind=="Файл недоступен" {
                return div().flex().flex_col().gap_1().p_2().rounded(px(ui::CONTROL_RADIUS)).bg(rgb(DANGER_SOFT))
                    .text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(DANGER))
                    .child("Файл недоступен").child(description.clone()).into_any_element();
            }
        }
        if self.inspector.loading {
            return div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM)).child("Загрузка сведений…").into_any_element();
        }
        div().into_any_element()
    }

    /// What changed in the current folder and its subfolders: newest first,
    /// by day; a click shows the file. Only names and times are recorded.
    fn feed_section(&self, cx: &mut Context<Self>) -> AnyElement {
        use crate::feed::PERIODS;
        let current = self.pane_path(self.active_side());
        let mut section = div().flex().flex_col().gap_1().pt_2().border_t_1().border_color(rgb(BORDER))
            .when(self.selected.is_none() || self.feed.editing.is_some(), |d| d.child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED)).child(format!("Изменения в «{}»", browser::display_name(&current)))))
            .child(div().flex().flex_wrap().gap_1().children(PERIODS.iter().enumerate().map(|(index, (label, _))| {
                let chosen = index == self.feed.period;
                div().id(("feed-period", index)).h(px(22.)).px_2().flex().items_center().rounded(px(ui::CONTROL_RADIUS)).cursor_pointer()
                    .text_size(px(ui::CAPTION_TEXT)).border_1()
                    .when(chosen, |chip| chip.bg(rgb(ACCENT_SOFT)).border_color(rgb(ACCENT_SOFT)).text_color(rgb(TEXT)))
                    .when(!chosen, |chip| chip.border_color(rgb(BORDER)).text_color(rgb(TEXT_MUTED)).hover(|style| style.bg(rgb(HOVER))))
                    .child(*label)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_feed_period(index, cx)))
            })));
        if let Some(saved) = self.journal.as_ref().and_then(|j| j.recovered_from()) {
            let folder = saved.parent().map(Path::to_owned);
            section = section.child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(DANGER))
                .child(format!("Создана новая история. Старые комментарии могут остаться в повреждённой базе: {}", saved.display()))
                .when_some(folder, |d, path| d.child(text_button("history-recovery-folder", "Открыть папку", ButtonKind::Ghost)
                    .on_click(move |_, _, _| { let _ = open::that_detached(&path); }))));
        }
        if let Some(reason) = &self.live_watch_error {
            section = section.child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(DANGER)).child(reason.clone()));
        }
        if self.history_paused {
            section = section.child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED))
                .child("Запись истории отключена в настройках. Ниже — ранее сохранённые изменения."));
        }
        let rows: &[crate::feed::FeedRow] = if self.feed.folder.as_ref() == Some(&current) { &self.feed.rows } else { &[] };
        if rows.is_empty() {
            return section.child(div().pt_1().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM))
                .child(if self.history_paused {"Сохранённых изменений за этот период нет."} else {"Изменений нет. Папка замечает изменения в папках, пока они открыты в ней; содержимое файлов не сохраняется."}))
                .into_any_element();
        }
        let mut day = String::new();
        let mut list = div().id("feed-list").max_h(px(420.)).overflow_y_scrollbar().flex().flex_col();
        for row in rows.iter().take(self.feed.shown) {
            let event = &self.feed.events[row.index];
            let repeats = row.repeats;
            if row.day != day {
                list = list.child(div().pt_2().pb_0p5().text_size(px(ui::CAPTION_TEXT)).font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT_MUTED)).child(row.day.clone()));
                day = row.day.clone();
            }
            let name = row.name.clone();
            let place = row.place.clone();
            let tint = match event.kind.as_str() { "missing" => DANGER, "observed" | "version" => ACCENT, _ => TEXT_MUTED };
            let path = event.path.clone();
            let gone = event.kind == "missing";
            let event_id = event.id;
            let editing = self.feed.editing == Some(event_id);
            let note = match (event.author.as_deref().filter(|author| !author.is_empty()), event.comment.trim()) {
                (Some(author), "") => Some(author.to_owned()),
                (Some(author), comment) => Some(format!("{author}: {comment}")),
                (None, "") => None,
                (None, comment) => Some(comment.to_owned()),
            };
            list = list.child(div().id(("feed-event", event_id as usize)).group("feed-row").py_1().px_1().rounded_sm().cursor_pointer()
                .flex().flex_col().gap_0p5().text_size(px(ui::SECONDARY_TEXT))
                .when(editing, |row| row.bg(rgb(ACCENT_SOFT)))
                .when(!editing, |row| row.hover(|style| style.bg(rgb(HOVER))))
                .child(div().flex().items_center().gap_1()
                    .child(div().flex_1().min_w_0().truncate().text_color(rgb(if gone { TEXT_MUTED } else { TEXT })).child(name))
                    // Who changed it and why: written by hand, kept with the entry.
                    .child(div().id(("feed-comment", event_id as usize)).flex_none().size(px(20.)).rounded_sm().flex().items_center().justify_center()
                        .when(!editing && note.is_none(), |button| button.invisible().group_hover("feed-row", |style| style.visible()))
                        .hover(|style| style.bg(rgb(HOVER)))
                        .child(small_icon("fm/pencil.svg", if note.is_some() || editing { ACCENT } else { TEXT_DIM }))
                        .tooltip(|window, cx| Tooltip::new("Комментарий: кто и что изменил").build(window, cx))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.edit_feed_comment(event_id, window, cx);
                        }))))
                .child(div().flex().gap_1().min_w_0().text_size(px(ui::CAPTION_TEXT))
                    .child(div().flex_none().text_color(rgb(TEXT_DIM)).child(row.clock.clone()))
                    .child(div().flex_none().text_color(rgb(tint)).child(event.feed_label().to_owned()))
                    .when(repeats > 1, |row| row.child(div().flex_none().text_color(rgb(TEXT_DIM)).child(format!("×{repeats}"))))
                    .when_some(place, |row, place| row.child(div().min_w_0().truncate().text_color(rgb(TEXT_DIM)).child(format!("· {place}")))))
                .when_some(note.filter(|_| !editing), |row, note| row.child(div().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT)).child(note)))
                .on_click(cx.listener(move |this, _, _, cx| this.open_feed_event(path.clone(), cx))));
            if editing {
                list = list.child(div().p_1().flex().flex_col().gap_1()
                    .child(Input::new(&self.author_input).xsmall())
                    .child(Input::new(&self.comment_input).xsmall())
                    .child(div().flex().gap_1().justify_end()
                        .child(text_button("feed-comment-cancel", "Отмена", ButtonKind::Ghost)
                            .on_click(cx.listener(|this, _, _, cx| { this.feed.editing = None; cx.notify(); })))
                        .child(text_button("feed-comment-save", "Сохранить", ButtonKind::Primary)
                            .on_click(cx.listener(|this, _, _, cx| this.save_feed_comment(cx))))));
            }
        }
        let more = rows.len().saturating_sub(self.feed.shown);
        if more > 0 {
            list = list.child(div().pt_1().child(text_button("feed-more", format!("Показать ещё ({})", more.min(crate::feed::PAGE)), ButtonKind::Ghost)
                .on_click(cx.listener(|this, _, _, cx| this.show_more_feed(cx)))));
        }
        section.child(list).into_any_element()
    }

    // -------------------------------------------------------- status bar

    // The error marker overlays the existing row. Don't resize the field,
    // move the caret, cover the name or introduce another clickable button.
    fn rename_field(&self, frame: Div, height: f32, size: f32) -> Div {
        frame.relative().flex().items_center().text_color(rgb(TEXT))
            .child(Input::new(&self.rename_input).readonly(self.rename_pending()).xsmall()
                .h(px(height)).w_full().text_size(px(size)))
            .when(self.renaming.as_ref().is_some_and(|edit|edit.issue.is_some()),|field|
                field.child(chrome_control("rename-warning").absolute().left(px(4.)).right(px(4.)).bottom_0()
                    .h(px(2.)).rounded_sm().bg(rgb(DANGER))))
    }

    fn status_bar(&mut self, width: f32, edge_moving: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = ui::status_layout(width);
        let (kind_caption, label_caption) = layout.filter_captions(self.transfers.copying);
        let compact = ui::compact_status(width);
        // The project card covers the list: the bar speaks of the card.
        let card = self.card_covers_list();
        let card_summary = card.then(|| self.card_status()).flatten();
        let current = self.pane_path(self.active_side());
        let count = if card { None } else if self.search.active { Some(self.search.hits.len()) }
            else { self.folder_view(self.browser.active, &current).map(|(_, indices)| indices.len()) };
        let manual_hint = self.manual_order_hint(self.active_side(), &current, count);
        let marked = self.marked.len();
        let multi = marked > 1 && !card;
        let bytes = self.selection_volume(multi, cx);
        let counts = status_count(count, if multi {marked} else {0}, width, bytes.as_deref());
        let rename_issue = self.renaming.as_ref().and_then(|edit|edit.issue.as_ref()) == Some(&self.status);
        // The inspector already shows the name. In a tight window keep
        // transient feedback readable until the notice expires.
        let preparation = self.preparation_notice();
        let pending_action = preparation.is_some() || self.status.starts_with("Вырезано:");
        let duplicate = compact && (self.show_inspector || pending_action) && !self.operation_review
            && !multi && !self.status.trim().is_empty();
        let selection = if card || rename_issue || duplicate { None } else if multi { bytes } else { self.selected.clone().and_then(|selected| {
            let folder = selected.parent()?.to_path_buf();
            let (listing, _) = self.folder_view(self.browser.active, &folder)?;
            crate::keys::entry_at(&listing, &selected).map(|entry| {
                let prefix = if compact || self.transfers.copying { "" } else { "Выбрано: " };
                if entry.is_directory {
                    let size = self.folder_size_label(&entry.path);
                    if size.is_empty() { format!("{prefix}{}", entry.name) }
                    else { format!("{prefix}{size} · {}", entry.name) }
                } else { format!("{prefix}{} · {}", entry.name, format_size(entry.size)) }
            })
        }) };
        let filter_shown = !card && self.filter_open;
        let separate_count = counts.is_some();
        let detail = preparation.is_some() || selection.is_some() || !self.status.trim().is_empty();

        // Mandatory controls precede the only flexible lane. Notification
        // text, the selected name and passive indicators can never push a
        // button, hide a filter or scroll the count out of the viewport.
        let mut bar = chrome_control("status-information").flex_1().min_w_0().h_full().flex().items_center()
            .gap(px(layout.gap)).overflow_hidden()
            .bg(self.window_material.chrome_bg())
            .text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED))
            // Atlas: a magnifier in the corner; the filter field opens in place.
            .when_some(card_summary, |this, summary| this.child(div().flex().min_w_0().max_w(px(240.)).items_center().gap_2().pl_2()
                .child(small_icon("fm/layers.svg", ACCENT)).child(div().min_w_0().truncate().child(summary))))
            .when(!filter_shown && !card, |this| this.child(
                bar_button("filter-open", "fm/search.svg", "Поиск во вложенных папках (Ctrl+F). Фильтр этой папки — просто начните набирать имя", false)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.key_find(&crate::keys::Find, window, cx);
                    }))))
            .when(!filter_shown && !card && !self.filter.is_empty(), |bar| bar.child(
                chrome_control("quick-filter-chip").flex_none().flex().items_center().h(px(ui::STATUS_BUTTON_SIZE))
                    .max_w(px(layout.input - ui::STATUS_BUTTON_SIZE - layout.gap)).pl_1()
                    .rounded(px(ui::CONTROL_RADIUS)).bg(rgb(ACCENT_SOFT)).text_color(rgb(TEXT)).cursor_pointer()
                    .hover(|style| style.bg(rgb(PRESSED)))
                    .child(div().min_w_0().truncate().child(self.filter.clone()))
                    .child(div().flex_none().size(px(ui::STATUS_BUTTON_SIZE)).flex().items_center().justify_center()
                        .child(small_icon("fm/x.svg", TEXT_MUTED)))
                    .tooltip({ let tip = format!("Снять фильтр «{}»", self.filter);
                        move |window, cx| Tooltip::new(tip.clone()).build(window, cx) })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.filter.clear();
                        this.search.query.clear();
                        this.search_input.update(cx, |input,cx| input.set_value("",window,cx));
                        window.focus(&this.focus_handle,cx);
                        cx.notify();
                    }))))
            .when(filter_shown, |this| this.child(
                chrome_control("filter-field").key_context("QuickFilter").flex_none().w(px(layout.input))
                    .tooltip({ let search = self.search_mode; move |window, cx| Tooltip::new(if search {
                        "Поиск в этой папке и во всех вложенных: Enter — найти, ↑ ↓ — выбор, Esc — закрыть."
                    } else {
                        "↑ ↓ — перейти к файлам, Enter — открыть, Shift+Enter — искать во вложенных папках, Esc — закрыть фильтр."
                    }).build(window, cx) })
                    .child(Input::new(&self.search_input).h(px(24.)).text_size(px(ui::SECONDARY_TEXT))
                        // Preserve the clear action and neighbouring controls.
                        // At 84px two icons scroll even a three-letter query.
                        .when(layout.input >= 100., |input| input.prefix(small_icon("fm/search.svg", TEXT_DIM)))
                        .cleanable(true))))
            // «Тип»: only drawings, PDF, … in this pane, in one click.
            .when(!card, |this| this.child({
                let active = self.kinds.get(self.browser.active).is_some();
                let open = self.context_menu.as_ref().is_some_and(|menu| matches!(menu.target, MenuTarget::Kinds));
                chrome_control("kind-filter").flex_none().size(px(24.)).rounded_sm().flex().items_center().justify_center()
                    .cursor_pointer().hover(|style| style.bg(rgb(HOVER)))
                    .when(active || open, |button| button.bg(rgb(ACCENT_SOFT)))
                    .when(!open, |button| button.tooltip(|window, cx| Tooltip::new("Показать только файлы одного типа: чертежи, PDF, документы…").build(window, cx)))
                    .child(svg().path("fm/filter.svg").size(px(ui::ICON_SIZE)).text_color(rgb(if active || open { ACCENT } else { TEXT_MUTED })))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_menu(gpui::point(event.position.x, event.position.y - px(8.)), MenuTarget::Kinds, cx);
                }))
            }))
            .when_some(self.kinds.get(self.browser.active).filter(|_| !card).map(|kind| self.kinds.title(kind)), |this, title| this.child(
                chrome_control("kind-filter-chip").flex_none().h(px(ui::STATUS_BUTTON_SIZE)).flex().items_center()
                    .rounded(px(ui::CONTROL_RADIUS)).bg(rgb(ACCENT_SOFT)).text_color(rgb(TEXT))
                    .when(kind_caption > 0., |chip| chip.child(div().pl_1().max_w(px(kind_caption)).truncate().child(title.clone())))
                    .tooltip(move |window,cx| Tooltip::new(format!("Тип: {} · Показать файлы всех типов", title)).build(window,cx))
                    .child(chrome_control("kind-filter-clear").flex_none().size(px(ui::STATUS_BUTTON_SIZE)).rounded(px(ui::CONTROL_RADIUS)).flex().items_center().justify_center()
                        .cursor_pointer().hover(|style| style.bg(rgb(PRESSED)))
                        .tooltip(|window,cx| Tooltip::new("Снять фильтр по типу").build(window,cx))
                        .child(small_icon("fm/x.svg", ACCENT))
                        .on_click(cx.listener(|this, _, _, cx| this.set_kind_filter(None, cx))))))
            .when_some(self.label_filter(self.browser.active).filter(|_| !card), |this, label| this.child(
                chrome_control("label-filter").flex_none().h(px(ui::STATUS_BUTTON_SIZE)).pl_1().flex().items_center()
                    .rounded(px(ui::CONTROL_RADIUS)).bg(rgb(HOVER)).text_color(rgb(TEXT))
                    .child(div().flex_none().size(px(8.)).rounded_full().bg(gpui::rgb(crate::labels::color(label))))
                    .when(label_caption > 0., |chip| chip.child(div().pl_1().max_w(px(label_caption)).truncate().child(label.name())))
                    .tooltip(move |window,cx| Tooltip::new(format!("Метка: {} · Снять фильтр по метке", label.name())).build(window,cx))
                    .child(chrome_control("label-filter-clear").flex_none().size(px(ui::STATUS_BUTTON_SIZE)).rounded(px(ui::CONTROL_RADIUS)).flex().items_center().justify_center()
                        .cursor_pointer().hover(|style| style.bg(rgb(PRESSED)))
                        .child(small_icon("fm/x.svg", TEXT_MUTED))
                        .on_click(cx.listener(|this, _, _, cx| this.set_label_filter(None, cx))))))
            .when_some(counts, |this,(short,full)| this.child(chrome_control("status-count").flex_none()
                .when(multi, |count| count.text_color(rgb(TEXT)).font_weight(gpui::FontWeight::MEDIUM))
                .child(short)
                .tooltip(move |window,cx| Tooltip::new(full.clone()).build(window,cx))))
            // Keep the same gutter when the detail lane clears, but don't
            // paint a dangling rule after a count on its own.
            .when(separate_count, |bar| bar.child(chrome_control("status-divider")
                .relative().flex_none().w(px(1.)).h(px(12.)).mx(px(layout.divider_margin()))
                .when(detail, |line| line.bg(rgb(BORDER_STRONG)))))
            // A group has a short byte total, not a long file name. Give
            // it its natural width and a fixed reading gap so a notice can
            // use the rest without shifting the controls when it clears.
            .when_some(selection, |this, text| this.child(chrome_control("status-selection").min_w_0()
                .when(multi,|label|label.flex_none().mr(px(8.-layout.gap)))
                .when(!multi,|label|label.flex_1())
                .max_w(px(ui::status_selection_width(width))).truncate().text_color(rgb(TEXT)).child(text.clone())
                .tooltip(move|window,cx|Tooltip::new(text.clone()).build(window,cx))))
            .child({
                let (caption,status)=crate::messages::status_labels(preparation.as_ref().map_or(self.status.as_str(), |n|n.label.as_str()));
                chrome_control("status-message").flex_1().min_w_0().truncate().text_color(rgb(if rename_issue { DANGER } else if pending_action { TEXT } else { TEXT_DIM }))
                    .child(caption).tooltip(move|window,cx|Tooltip::new(status.clone()).build(window,cx))
            });

        // Never let a click from the previous frame cancel a newer job.
        if let Some(visible) = preparation {
            let ticket = visible.ticket;
            bar = bar.child(bar_button("cancel-preparation", "fm/x.svg", "Отменить подготовку (Esc)", false)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let current = this.preparation_notice().map(|n| n.ticket);
                    if current.is_some_and(|active| active.ptr_eq(&ticket)) {
                        this.cancel_preparation(cx);
                    }
                })));
        }
        let staged = self.zone.items().len();
        let watching = self.watched_root.is_some();
        let lab = self.motion.lab.summary();
        if staged != 0 || watching || lab.is_some() {
            let mut details = Vec::new();
            if staged != 0 { details.push(format!("Для переноса: {staged}")); }
            if watching { details.push("Наблюдение".to_owned()); }
            if let Some(summary) = &lab { details.push(format!("{summary} · Motion Lab: интервалы render и построение UI, не FPS. Нажмите для сброса.")); }
            let tip = details.join(" · ");
            bar = bar.child(chrome_control("status-indicators").flex().when(!multi,|lane|lane.flex_1())
                .items_center().gap_1().min_w_0().max_w(px(layout.indicators)).overflow_hidden()
                .when(staged != 0, |row| row.child(small_icon("fm/inbox.svg", ACCENT))
                    .child(div().min_w_0().truncate().child(staged.to_string())))
                .when(watching, |row| row.child(small_icon("fm/eye-watch.svg", SUCCESS)))
                .when_some(lab, |row, summary| row.cursor_pointer()
                    .child(div().min_w_0().truncate().text_size(px(ui::CAPTION_TEXT)).child(summary))
                    .on_click(cx.listener(|this,_,_,cx| { this.motion.lab.reset(); cx.notify(); })))
                .tooltip(move|window,cx| Tooltip::new(tip.clone()).build(window,cx)));
        }
        let mut row = chrome_control("status-bar").w_full().h(px(ui::panels(self.compact_panels).status)).flex_none().px_1().flex().items_center().gap_1()
            .bg(self.window_material.chrome_bg()).border_t_1().border_color(rgb(BORDER)).text_size(px(ui::SECONDARY_TEXT))
            .when(filemanager_core::path_utils::TEST_PROFILE, |row| {
                let explorer = cx.entity();
                row.child(gpui::canvas(move |bounds,_,cx| {
                    crate::ui_smoke::observe(explorer.read(cx), false, edge_moving, f32::from(bounds.size.width).round() as u32);
                }, |_,_,_,_| {}).absolute().inset_0())
            }).child(bar);
        // The operation lane is pinned, even for one folded transfer. Pausing
        // or reaching 100% changes only the glyph/caption, never the target.
        if self.transfers.copying {
            let paused = self.transfers.all_paused();
            if self.transfers.live.is_some() {
                let caption = if paused { "Передача на паузе".to_string() }
                    else if let Some(fraction) = self.transfers.fraction {
                        format!("Передача · {:.0}%", (fraction.clamp(0., 1.) * 100.).floor())
                    } else { format!("Активных передач: {}", self.transfers.running.len()) };
                row = row.child(chrome_control("transfer-status").flex_none().w(px(layout.transfer)).h(px(ui::STATUS_BUTTON_SIZE))
                    .flex().items_center().justify_center().relative().rounded_sm().cursor_pointer()
                    .text_color(rgb(ACCENT)).hover(|style| style.bg(rgb(HOVER)))
                    .when_else(layout.transfer > 100.,
                        |button| button.child(div().min_w_0().truncate().child(caption.clone())),
                        |button| button.child(small_icon("fm/copy.svg", ACCENT)))
                    .when_some(self.motion.bar().filter(|_| self.transfers.fraction.is_some()), |chip, progress| {
                        chip.child(div().absolute().bottom_0().left_0().h(px(2.)).w(gpui::relative(progress.clamp(0., 1.))).bg(rgb(ACCENT)))
                    })
                    .tooltip(move |window, cx| Tooltip::new(format!("{caption} · Показать или свернуть")).build(window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.transfers.panel_hidden = !this.transfers.panel_hidden;
                        cx.notify();
                    })));
            }
            let all = self.transfers.running.len() > 1;
            let cancel = if self.transfers.live.as_ref().is_some_and(|live| live.action == "Распаковка") {
                "Отменить распаковку"
            } else if all || !self.transfers.queue.is_empty() { "Отменить все передачи, включая очередь" }
              else { "Отменить передачу" };
            let pause = match (all,paused) {
                (true,true) => "Продолжить все передачи", (true,false) => "Приостановить все передачи",
                (false,true) => "Продолжить", (false,false) => "Пауза",
            };
            row = row.child(bar_button("pause-copy", if paused { "icons/play.svg" } else { "icons/pause.svg" }, pause, false)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_copy_pause(cx))))
                .child(chrome_control("cancel-copy").flex_none().size(px(ui::STATUS_BUTTON_SIZE)).rounded_sm().flex().items_center().justify_center()
                    .cursor_pointer().hover(|style| style.bg(rgb(HOVER))).child(small_icon("fm/x.svg", DANGER))
                    .tooltip(move |window,cx| Tooltip::new(cancel).build(window,cx))
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_transfer(0,cx))));
        } else {
            if let Some(report) = &self.transfers.report && self.transfers.retry_count() > 0 && !self.transfers.panel_visible()
                && !self.transfers.busy && self.transfers.pending.is_none() {
                let id = report.id;
                let retry = self.transfers.retry_hint();
                row = row.child(chrome_control("retry-copy").flex_none().size(px(ui::STATUS_BUTTON_SIZE)).rounded_sm().flex().items_center().justify_center()
                    .cursor_pointer().hover(|style| style.bg(rgb(HOVER))).child(small_icon("fm/refresh.svg", ACCENT))
                    .tooltip(move |window,cx| Tooltip::new(retry.clone()).build(window,cx))
                    .on_click(cx.listener(move |this, _, _, cx| this.retry_failed(id,cx))));
            }
            if self.transfers.panel_hidden && (self.transfers.live.is_some() || self.transfers.report.is_some()) {
                row = row.child(bar_button("transfer-unfold", "fm/copy.svg", "Окно переноса", false)
                    .on_click(cx.listener(|this, _, _, cx| { this.transfers.panel_hidden = false; cx.notify(); })));
            }
        }
        row
            .child(div().flex_none().flex().items_center().gap_0p5()
            .child(bar_button("bar-new-folder", "fm/folder-plus.svg", "Новая папка (Ctrl+Shift+N)", false)
                .on_click(cx.listener(|this, _, window, cx| this.begin_new_folder(window, cx))))
            .child(bar_button("bar-hidden", if self.show_hidden { "fm/eye.svg" } else { "fm/eye-off.svg" },
                "Скрытые файлы и папки (Ctrl+H, Ctrl+.)", self.show_hidden)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_hidden_files(cx);
                })))
            .child(div().flex_none().mx_1().w(px(1.)).h(px(14.)).bg(rgb(BORDER_STRONG)))
            .child(div().flex_none().flex().items_center().gap_0p5().rounded(px(ui::CONTROL_RADIUS))
                .bg(gpui::rgba((themed(TEXT) << 8) | if is_light() { 0x0B } else { 0x10 }))
                .child(bar_button("bar-list", "fm/list.svg", "Список (Ctrl+1)", !self.miller(self.active_side()) && !self.thumbs_view(self.active_side()))
                    .on_click(cx.listener(|this, _, _, cx| this.set_view(false, false, cx))))
                .child(bar_button("bar-columns", "fm/columns.svg", "Колонки (Ctrl+2)", self.miller(self.active_side()))
                    .on_click(cx.listener(|this, _, _, cx| this.set_view(true, false, cx))))
                .child(bar_button("bar-thumbs", "fm/grid.svg", "Миниатюры (Ctrl+3)", self.thumbs_view(self.active_side()))
                    .on_click(cx.listener(|this, _, _, cx| this.set_view(false, true, cx)))))
            .child(bar_button("bar-manual-order", "fm/manual-order.svg", manual_hint.unwrap_or("Ручной порядок файлов (версии отдельно)"), self.manual_orders.enabled(&self.pane_path(self.active_side())))
                .on_click(cx.listener(|this, _, _, cx| {
                    let side=this.active_side();let enabled=!this.manual_orders.enabled(&this.pane_path(side));
                    this.set_manual_order(side, enabled, cx);
                }))))
    }

    // ------------------------------------------------------- context menu

    pub(crate) fn open_menu(&mut self, position: gpui::Point<gpui::Pixels>, target: MenuTarget, cx: &mut Context<Self>) {
        self.menu_serial = self.menu_serial.wrapping_add(1);
        let shell = match &target {
            MenuTarget::Entry(path) => self.shell_actions_for(path),
            _ => crate::shell_actions::ShellActions::None,
        };
        let load = matches!(shell, crate::shell_actions::ShellActions::Loading(_));
        let folder_menu = matches!(&target, MenuTarget::Folder(folder) if !filemanager_core::archive::is_inside(folder));
        let mut keyboard = crate::menu_keyboard::Keyboard::default();
        if let MenuTarget::TabList(side) = &target && let Some(group) = self.browser.group(*side) {
            keyboard.focused = Some(format!("all-tab-{}",group.tabs[group.active_tab].id()));
            keyboard.scroll.scroll_to_item(group.active_tab);
        }
        // Never ask a mapped drive for its type on every paint. This is a
        // hint only; the confirmation checks each selected path independently.
        if let MenuTarget::Entry(path) = &target {
            let path = path.clone();
            let serial = self.menu_serial;
            let task = cx.background_spawn(async move { filemanager_core::path_utils::has_recycle_bin(&path) });
            cx.spawn(async move |weak, cx| {
                let hint = task.await;
                let _ = weak.update(cx, |this, cx| {
                    if let Some(menu) = this.context_menu.as_mut().filter(|m| m.serial == serial) {
                        menu.recycle_hint = Some(hint);
                        cx.notify();
                    }
                });
            }).detach();
        }
        self.context_menu = Some(ContextMenu { recycle_hint: None, position, target, serial: self.menu_serial, shell, cascade: Default::default(), keyboard });
        if folder_menu { self.load_shell_new(cx); }
        if load { self.load_shell_actions(self.menu_serial, cx); }
        cx.notify();
    }

    fn copy_menu_paths(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(MenuTarget::Entry(path)) = self.context_menu.as_ref().map(|menu| &menu.target) else { return };
        let paths = if self.is_selected(path) { self.selection() } else { vec![path.clone()] };
        self.copy_paths(&paths, crate::CopyAs::Path, cx);
    }

    fn menu_item(
        id: impl Into<ElementId>,
        icon_path: &'static str,
        label: impl Into<SharedString>,
        shortcut: &'static str,
        danger: bool,
        enabled: bool,
    ) -> Stateful<Div> {
        Self::menu_row(id,icon_path,label,danger,enabled)
            .child(div().flex_none().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_DIM)).child(shortcut))
    }

    fn menu_row(
        id: impl Into<ElementId>,
        icon_path: &'static str,
        label: impl Into<SharedString>,
        danger: bool,
        enabled: bool,
    ) -> Stateful<Div> {
        let color = if !enabled { TEXT_DIM } else if danger { DANGER } else { TEXT };
        let label: SharedString = label.into();
        let tip = label.clone();
        // Long labels end in "…" with the full text in a tooltip; the
        // shortcut keeps its place inside the menu.
        div().id(id).h(px(ui::MENU_ROW_HEIGHT)).flex_none().px_2().flex().items_center().gap_2().rounded(px(ui::CONTROL_RADIUS))
            .text_size(px(ui::BODY_TEXT)).text_color(rgb(color))
            .when(enabled, |this| this.cursor_pointer().hover(|style| style.bg(rgb(if danger { DANGER_SOFT } else { HOVER }))))
            .when(tip.chars().nth(22).is_some(), |this| this.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)))
            .child(small_icon(icon_path, if !enabled { ICON_DISABLED } else if danger { DANGER } else { TEXT_MUTED }))
            .child(div().flex_1().min_w_0().truncate().child(label))
    }

    fn menu_arrow(enabled:bool) -> Div {
        let arrow = div().flex_none().relative()
            .child(small_icon("fm/chevron-right.svg", if enabled { TEXT_MUTED } else { TEXT_DIM }));
        #[cfg(all(test, target_os = "linux"))]
        let arrow = arrow.child(crate::layout_smoke::probe("menu-cascade-arrow"));
        arrow
    }

    fn load_shell_new(&mut self, cx: &mut Context<Self>) {
        if self.shell_new_loading || self.shell_new_types.is_some() { return; }
        self.shell_new_loading = true;
        let task = cx.background_spawn(async { filemanager_core::shell_new::discover() });
        cx.spawn(async move |weak, cx| {
            let types = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.shell_new_loading = false;
                this.shell_new_types = Some(std::sync::Arc::new(types));
                cx.notify();
            });
        }).detach();
    }

    pub(crate) fn cascade_trigger(menu: &ContextMenu, kind: CascadeKind, id: impl Into<ElementId>, glyph: &'static str,
        label: impl Into<SharedString>, enabled: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let serial = menu.serial;
        let anchors = menu.cascade.anchors.clone();
        let active = menu.cascade.open.as_ref().is_some_and(|open| open.kind == kind)
            || menu.cascade.focused == Some(kind);
        Self::menu_row(id, glyph, label, false, enabled).child(Self::menu_arrow(enabled))
            .when(active, |row| row.bg(rgb(HOVER)))
            .on_prepaint(move |bounds, _, _| {
                anchors.borrow_mut().insert(kind, cascade_menu::Rect {
                    x: f32::from(bounds.origin.x), y: f32::from(bounds.origin.y),
                    w: f32::from(bounds.size.width), h: f32::from(bounds.size.height),
                });
            })
            .when(enabled, |row| row
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    let Some(menu) = this.context_menu.as_mut().filter(|menu| menu.serial == serial) else { return };
                    if !*hovered { menu.cascade.leave(kind); return; }
                    if menu.cascade.open.as_ref().is_some_and(|open| open.kind == kind) { return; }
                    let ticket = menu.cascade.schedule(kind);
                    cx.spawn(async move |weak, cx| {
                        cx.background_executor().timer(Duration::from_millis(150)).await;
                        let _ = weak.update(cx, |this, cx| {
                            let Some(menu) = this.context_menu.as_mut().filter(|menu| menu.serial == serial) else { return };
                            if menu.cascade.ticket == ticket && menu.cascade.pending == Some(kind) {
                                this.show_cascade(serial, kind, cx);
                            }
                        });
                    }).detach();
                }))
                .menu_action(menu, format!("cascade-{kind:?}"), true, Some(kind), cx, move |this, _, _, cx| {
                    this.show_cascade(serial, kind, cx);
                }))
    }

    fn show_cascade(&mut self, serial: u64, kind: CascadeKind, cx: &mut Context<Self>) {
        let Some(menu) = self.context_menu.as_ref().filter(|menu| menu.serial == serial) else { return };
        let matched = if menu.keyboard.filter_active() {
            menu.keyboard.matched_child(&self.cascade_items(menu, kind))
        } else { None };
        let Some(menu) = self.context_menu.as_mut() else { return };
        let already_open = menu.cascade.nested.as_ref().or(menu.cascade.open.as_ref())
            .is_some_and(|open|open.kind==kind);
        menu.cascade.show(kind);
        if !already_open {
            let scroll = menu.keyboard.child_scroll(kind);
            scroll.set_offset(Default::default());
            if let Some(index) = matched {
                let cascade = &mut menu.cascade;
                if let Some(open) = cascade.nested.as_mut().or(cascade.open.as_mut()).filter(|open|open.kind == kind) {
                    open.selected = index;
                    scroll.scroll_to_item(index);
                }
            }
        }
        if !matches!(kind, CascadeKind::ShellChild(..)) {
            menu.keyboard.focused = Some(format!("cascade-{kind:?}"));
        }
        match kind {
            CascadeKind::Shell(top) => self.expand_shell_cascade(serial, (top, None), cx),
            CascadeKind::ShellChild(top, child) => self.expand_shell_cascade(serial, (top, Some(child)), cx),
            _ => {}
        }
        cx.notify();
    }

    fn shell_cascade_rows<'a>(menu: &'a ContextMenu, kind: CascadeKind) -> Option<&'a [filemanager_core::shell_items::Item]> {
        let crate::shell_actions::ShellActions::Ready { items, .. } = &menu.shell else { return None };
        match kind {
            CascadeKind::Shell(top) => Some(&items.get(top)?.children),
            CascadeKind::ShellChild(top, child) => Some(&items.get(top)?.children.get(child)?.children),
            _ => None,
        }
    }

    /// Each submenu has a single ordered action list, used by mouse and
    /// keyboard alike. The entry target is the original right-clicked path.
    fn cascade_items(&self, menu: &ContextMenu, kind: CascadeKind) -> Vec<(&'static str, String, bool)> {
        if let Some(items) = Self::shell_cascade_rows(menu, kind) {
            if items.is_empty() { return vec![("fm/loader.svg", "Читается…".into(), false)]; }
            return items.iter().map(|item| {
                let folds = !item.children.is_empty() || item.submenu.is_some();
                let can_fold = matches!(kind, CascadeKind::Shell(_)) && folds;
                let glyph = if item.checked { "fm/check.svg" } else { "fm/command.svg" };
                let label = if item.separator { String::new() } else if folds && !can_fold {
                    format!("{} (в меню Проводника)", item.label)
                } else { item.label.clone() };
                (glyph, label, !item.separator && item.enabled && (can_fold || (!folds && item.command.is_some())))
            }).collect();
        }
        match (&menu.target, kind) {
            (MenuTarget::Folder(folder), CascadeKind::Create) => {
                let enabled = !filemanager_core::archive::is_inside(folder);
                let mut rows = vec![("fm/folder-plus.svg", "Новая папка".into(), enabled),
                    ("fm/file-plus.svg", "Текстовый документ".into(), enabled)];
                if let Some(types) = &self.shell_new_types {
                    rows.extend(types.iter().map(|ty| ("fm/file-plus.svg", format!("{} ({})", ty.label, ty.extension), enabled)));
                } else if self.shell_new_loading { rows.push(("fm/loader.svg", "Читаем типы Windows…".into(), false)); }
                rows
            }
            (MenuTarget::Folder(_), CascadeKind::Staged) => vec![
                ("fm/copy.svg", "Копировать сюда".into(), !self.zone.items().is_empty()),
                ("fm/move.svg", "Переместить сюда".into(), !self.zone.items().is_empty())],
            (MenuTarget::Entry(path), CascadeKind::CopyAs) => vec![
                ("fm/server.svg", "Сетевой путь".into(), filemanager_core::path_utils::is_network_path(path)),
                ("fm/file-text.svg", "Имя файла или папки".into(), true)],
            (MenuTarget::Entry(_), CascadeKind::Labels) => {
                let mut rows: Vec<_> = Label::ALL.into_iter().map(|label| ("fm/tag.svg", label.name().to_string(), true)).collect();
                rows.push(("fm/x.svg", "Снять метку".into(), true));
                rows
            }
            _ => Vec::new(),
        }
    }

    fn execute_cascade(&mut self, serial: u64, kind: CascadeKind, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.context_menu.as_ref().filter(|menu| menu.serial == serial
            && (menu.cascade.open.as_ref().is_some_and(|open| open.kind == kind)
                || menu.cascade.nested.as_ref().is_some_and(|open| open.kind == kind))) else { return };
        if !self.cascade_items(menu, kind).get(index).is_some_and(|row| row.2) { return; }
        if let Some(items) = Self::shell_cascade_rows(menu, kind) {
            let Some(item) = items.get(index) else { return };
            if let CascadeKind::Shell(top) = kind {
                if !item.children.is_empty() || item.submenu.is_some() {
                    self.show_cascade(serial, CascadeKind::ShellChild(top, index), cx);
                    return;
                }
            }
            let Some(command) = item.command else { return };
            let label = item.label.clone();
            if let crate::shell_actions::ShellActions::Ready { token, paths, .. } = &menu.shell {
                let (token, paths) = (*token, paths.clone());
                self.run_shell_action(token, command, label, paths, cx);
            }
            return;
        }
        let target = menu.target.clone();
        self.context_menu = None;
        match (target, kind) {
            (MenuTarget::Folder(folder), CascadeKind::Create) => {
                self.enter_folder(&folder, cx);
                if self.pane_path(self.active_side()) != folder { return; }
                match index {
                    0 => self.begin_new_folder(window, cx),
                    1 => self.begin_new_file(window, cx),
                    index => if let Some(template) = self.shell_new_types.as_ref().and_then(|types| types.get(index-2)).cloned() {
                        self.begin_new_document(template, window, cx);
                    },
                }
            }
            (MenuTarget::Folder(folder), CascadeKind::Staged) => {
                self.enter_folder(&folder, cx);
                if self.pane_path(self.active_side()) != folder { return; }
                if index == 0 { self.paste(cx); } else { self.move_staged(cx); }
            }
            (MenuTarget::Entry(path), kind) => {
                let paths = if self.is_selected(&path) { self.selection() } else { vec![path] };
                match kind {
                    CascadeKind::CopyAs => {
                        let mode = [crate::CopyAs::Network, crate::CopyAs::Name][index];
                        self.copy_paths(&paths, mode, cx);
                    }
                    CascadeKind::Labels => self.set_label(paths, Label::ALL.get(index).copied(), cx),
                    _ => {}
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn cascade_key(&mut self, key: &str, key_char: Option<&str>, control: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(menu) = self.context_menu.as_ref() else { return false };
        if control && !matches!(&menu.target,MenuTarget::Ancestors(..)|MenuTarget::Children(..)) {
            return false;
        }
        let serial = menu.serial;
        // A key burst may arrive before GPUI paints the changed filter.
        // Register actions from the same list builder used for painting.
        if menu.keyboard.needs_rows() && matches!(key, "enter" | "right" | "home" | "end" | "up" | "down") {
            drop(self.context_menu_list(menu, window, cx));
        }
        if let Some(open) = menu.cascade.nested.as_ref().or(menu.cascade.open.as_ref()) {
            let kind = open.kind;
            let rows = self.cascade_items(menu, kind);
            let selected = cascade_menu::focus_index(&rows,open.selected,|row|row.2).unwrap_or(0);
            match key {
                "escape" | "left" => {
                    if let Some(menu) = self.context_menu.as_mut() {
                        if menu.cascade.nested.is_some() { menu.cascade.close_nested(); } else { menu.cascade.close(); }
                    }
                    cx.notify(); true
                }
                "up" | "down" | "home" | "end" => {
                    let count = rows.len();
                    if count > 0 {
                        let next = (1..=count).map(|step| match key {
                            "home" => step - 1,
                            "end" => count - step,
                            "down" => (selected + step) % count,
                            _ => (selected + count - (step % count)) % count,
                        })
                            .find(|&index| rows[index].2).unwrap_or(selected);
                        if let Some(menu) = self.context_menu.as_mut() {
                            let open = if menu.cascade.nested.is_some() { menu.cascade.nested.as_mut() } else { menu.cascade.open.as_mut() };
                            if let Some(open) = open { open.selected = next; }
                            menu.keyboard.child_scroll(kind).scroll_to_item(next);
                        }
                        cx.notify();
                    }
                    true
                }
                "enter" => { self.execute_cascade(serial, kind, selected, window, cx); true }
                "right" => {
                    if let CascadeKind::Shell(top) = kind {
                        if Self::shell_cascade_rows(menu, kind).and_then(|rows| rows.get(selected))
                            .is_some_and(|item| item.enabled && (!item.children.is_empty() || item.submenu.is_some())) {
                            self.show_cascade(serial, CascadeKind::ShellChild(top, selected), cx);
                        }
                    }
                    true
                },
                _ => false,
            }
        } else {
            match key {
                "escape" => {
                    if let Some(menu) = self.context_menu.as_mut() && menu.keyboard.clear_filter() {
                        menu.cascade.close();
                        menu.cascade.focused = None;
                        cx.notify();
                        return true;
                    }
                    self.context_menu = None;
                    cx.notify();
                    true
                }
                "backspace" => {
                    if let Some(menu) = self.context_menu.as_mut() && menu.keyboard.pop_filter() {
                        menu.cascade.close();
                        menu.cascade.focused = None;
                        cx.notify();
                    }
                    true
                }
                "up" | "down" | "home" | "end" => {
                    let row = match key {
                        "home" | "end" => menu.keyboard.edge(key == "end"),
                        _ => menu.keyboard.choose(if key == "up" { -1 } else { 1 }),
                    };
                    if let Some(row) = row {
                        if let Some(menu) = self.context_menu.as_mut() {
                            menu.cascade.close();
                            menu.cascade.focused = row.kind;
                            menu.keyboard.focused = Some(row.key.clone());
                            menu.keyboard.reveal(&row);
                        }
                        cx.notify();
                    }
                    true
                }
                "enter" | "right" => {
                    let row = menu.keyboard.selected();
                    if let Some(row) = row.filter(|row| key == "enter" || row.kind.is_some()) {
                        row.invoke(self, control, window, cx);
                    }
                    true
                }
                "left" => true,
                _ => {
                    if !control
                        && let Some(text) = key_char.filter(|t| {
                            !t.is_empty() && t.chars().all(|c| !c.is_control())
                                && (menu.keyboard.filter_active() || !t.trim().is_empty())
                        })
                    {
                        if let Some(menu) = self.context_menu.as_mut() {
                            menu.cascade.close();
                            menu.cascade.focused = None;
                            if menu.keyboard.push_filter(text) { cx.notify(); }
                        }
                        return true;
                    }
                    false
                }
            }
        }
    }

    fn cascade_panel(&self, menu: &ContextMenu, open: &cascade_menu::Open, phase: crate::popup_motion::Phase,
        window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let kind = open.kind;
        let serial = menu.serial;
        let rows = self.cascade_items(menu, kind);
        if rows.is_empty() { return None; }
        let row = *menu.cascade.anchors.borrow().get(&kind)?;
        let viewport = (f32::from(window.viewport_size().width), f32::from(window.viewport_size().height));
        let width = 245f32.min((viewport.0 - 16.).max(1.));
        let shell = Self::shell_cascade_rows(menu,kind);
        let separator = |i:usize| shell.and_then(|items|items.get(i)).is_some_and(|item|item.separator);
        let content_height: f32 = (0..rows.len()).map(|i|if separator(i) {9.} else {ui::MENU_ROW_HEIGHT}).sum();
        let height = (content_height + 10.).min((viewport.1 - 16.).max(1.));
        let (x, y) = cascade_menu::placement(row, width, height, viewport);
        let alpha = if crate::theme::animations() { (open.opened.elapsed().as_secs_f32() / 0.12).clamp(0., 1.) } else { 1. };
        if alpha < 1. && !phase.closing { self.motion.late_frame.set(true); }
        let level = if matches!(kind, CascadeKind::ShellChild(..)) { 2 } else { 1 };
        let scroll = menu.keyboard.child_scroll(kind);
        let receives_enter = menu.cascade.nested.as_ref().or(menu.cascade.open.as_ref())
            .is_some_and(|current| current.kind == kind);
        let mut panel = div().id(("cascade-menu", serial as usize * 3 + level)).occlude().w(px(width)).max_h(px(height))
            .overflow_y_scroll().track_scroll(&scroll).p_1().flex().flex_col().rounded(px(ui::OVERLAY_RADIUS))
            .border_1().border_color(rgb(BORDER_STRONG));
        let focus=cascade_menu::focus_index(&rows,open.selected,|row|row.2);
        for (index, (glyph, label, enabled)) in rows.into_iter().enumerate() {
            if separator(index) {
                // Keep a child slot for scroll_to_item and shell command indices.
                panel=panel.child(Self::separator());
                continue;
            }
            let chosen = focus == Some(index);
            let tip = label.clone();
            let mut item = div().id(("cascade-row", index)).h(px(ui::MENU_ROW_HEIGHT)).flex_none().px_2()
                .flex().items_center().gap_2().rounded(px(ui::CONTROL_RADIUS))
                .text_size(px(ui::BODY_TEXT)).text_color(rgb(if enabled { TEXT } else { TEXT_DIM }))
                .when(chosen && enabled, |row| row.bg(rgb(HOVER)))
                .when(chosen && enabled && receives_enter, mark_menu_target)
                .when(enabled, |row| row.cursor_pointer().hover(|row| row.bg(rgb(HOVER))))
                .when(tip.chars().nth(22).is_some(), |row|row.tooltip(move |window,cx|Tooltip::new(tip.clone()).build(window,cx)))
                .child(small_icon(glyph, if enabled { TEXT_MUTED } else { ICON_DISABLED }))
                .child(div().flex_1().min_w_0().truncate().child(label));
            if kind == CascadeKind::Labels {
                if let Some(label) = Label::ALL.get(index) {
                    item = item.child(div().size(px(12.)).rounded_full().bg(rgb(crate::labels::color(*label))));
                }
            }
            let branch = if let CascadeKind::Shell(top) = kind {
                Self::shell_cascade_rows(menu, kind).and_then(|rows| rows.get(index))
                    .filter(|item| !item.children.is_empty() || item.submenu.is_some())
                    .map(|_| CascadeKind::ShellChild(top, index))
            } else { None };
            if branch.is_some() { item = item.child(Self::menu_arrow(enabled)); }
            let child_kind = branch.filter(|_| enabled);
            if let Some(child) = child_kind {
                let anchors = menu.cascade.anchors.clone();
                item = item.on_prepaint(move |bounds, _, _| {
                    anchors.borrow_mut().insert(child, cascade_menu::Rect {
                        x: f32::from(bounds.origin.x), y: f32::from(bounds.origin.y),
                        w: f32::from(bounds.size.width), h: f32::from(bounds.size.height),
                    });
                });
            }
            if enabled {
                item = item.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    let Some(menu) = this.context_menu.as_mut().filter(|menu| menu.serial == serial) else { return };
                    if !*hovered {
                        if let Some(child) = child_kind { menu.cascade.leave(child); }
                        return;
                    }
                    let open = if matches!(kind, CascadeKind::ShellChild(..)) { menu.cascade.nested.as_mut() } else { menu.cascade.open.as_mut() };
                    if let Some(open) = open.filter(|open| open.kind == kind) { open.selected = index; }
                    if let Some(child) = child_kind {
                        if menu.cascade.nested.as_ref().is_none_or(|open| open.kind != child) {
                            let ticket = menu.cascade.schedule(child);
                            cx.spawn(async move |weak, cx| {
                                cx.background_executor().timer(Duration::from_millis(150)).await;
                                let _ = weak.update(cx, |this, cx| {
                                    if this.context_menu.as_ref().is_some_and(|menu| menu.serial == serial
                                        && menu.cascade.ticket == ticket && menu.cascade.pending == Some(child)) {
                                        this.show_cascade(serial, child, cx);
                                    }
                                });
                            }).detach();
                        }
                    } else if matches!(kind, CascadeKind::Shell(_)) {
                        menu.cascade.close_nested();
                    }
                    cx.notify();
                })).on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.execute_cascade(serial, kind, index, window, cx);
                }));
            }
            panel = panel.child(item);
        }
        let panel = self.window_material.menu_surface(panel, px(width)).shadow(overlay_shadow(false))
            .opacity(alpha * phase.alpha)
            .when(phase.closing, |panel| panel.child(crate::popup_motion::shield()));
        Some(deferred(anchored().position(gpui::point(px(x), px(y))).snap_to_window_with_margin(px(8.)).child(panel))
            .with_priority(if level == 2 { 3 } else { 2 }).into_any_element())
    }

    fn separator() -> Div {
        div().flex_none().mx_2().my_1().h(px(1.)).bg(rgb(BORDER))
    }

    /// A click can arrive between a selection change and the next paint.
    /// Never substitute a new selection for the one shown in the inspector.
    fn inspector_targets(&self, tab: u64, paths: &[PathBuf]) -> bool {
        if tab != self.browser.active_tab().id() || !self.show_inspector || self.operation_review
            || self.search.active || self.card_covers_list() || self.interface_modal()
            || self.bulk_rename.is_some() || !self.bulk_rename_errors.is_empty()
            || self.document_preview.is_some() || self.preview_launch_busy
        {
            return false;
        }
        if self.marked.is_empty() {
            self.selected.as_slice() == paths
        } else {
            &self.marked[..] == paths
        }
    }

    /// Five coloured dots and a cross: sets or removes the label of the selection.
    fn label_picker(&self, id: &'static str, paths: std::sync::Arc<Vec<PathBuf>>, cx: &mut Context<Self>) -> Div {
        let tab = self.browser.active_tab().id();
        let current = match paths.as_slice() {
            [single] => self.label_of(single),
            many => many.first().and_then(|first| self.label_of(first))
                .filter(|label| many.iter().all(|path| self.label_of(path) == Some(*label))),
        };
        let any = paths.iter().any(|path| self.label_of(path).is_some());
        let target = |index:usize| {
            let button = div().id((id,index)).size(px(LABEL_TARGET)).flex_none().rounded_full().cursor_pointer();
            #[cfg(all(test, target_os = "linux"))]
            let button = button.relative().child(crate::layout_smoke::probe(if index==9 {"remove-label"} else {"choose-label"}));
            button
        };
        let mut row = div().flex().items_center().gap_1();
        for (index, label) in Label::ALL.into_iter().enumerate() {
            let paths = std::sync::Arc::clone(&paths);
            let chosen = current == Some(label);
            row = row.child(target(index)
                .flex().items_center().justify_center()
                .border_2().border_color(if chosen { rgb(TEXT) } else { gpui::rgba(0) })
                .child(div().size(px(12.)).rounded_full().bg(gpui::rgb(crate::labels::color(label))))
                .tooltip(move |window, cx| Tooltip::new(format!("{} (Alt+{})", label.name(), index + 1)).build(window, cx))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if !this.inspector_targets(tab,&paths) { return; }
                    this.context_menu = None;
                    this.set_label(paths.to_vec(), Some(label), cx);
                })));
        }
        if any {
            row = row.child(target(9)
                .flex().items_center().justify_center().hover(|style| style.bg(rgb(HOVER)))
                .child(small_icon("fm/x.svg", TEXT_DIM))
                .tooltip(|window, cx| Tooltip::new("Снять метку (Alt+0)").build(window, cx))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if !this.inspector_targets(tab,&paths) { return; }
                    this.context_menu = None;
                    this.set_label(paths.to_vec(), None, cx);
                })));
        }
        row
    }

    fn context_menu_list(&self, menu: &ContextMenu, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        // Never taller than the window: a long menu scrolls instead of
        // running past the bottom edge.
        let max_height = (window.viewport_size().height - px(ui::POPUP_MARGIN*2.)).max(px(0.));
        let max_width = (window.viewport_size().width - px(ui::POPUP_MARGIN*2.)).max(px(0.));
        let serial = menu.serial;
        menu.keyboard.begin_render();
        let mut list = div().id(("context-menu", menu.serial as usize)).occlude().w(px(300.).min(max_width)).max_h(max_height)
            .overflow_y_scroll().track_scroll(&menu.keyboard.scroll).p_1().flex().flex_col()
            .rounded(px(ui::OVERLAY_RADIUS)).border_1().border_color(rgb(BORDER_STRONG))
            .on_scroll_wheel(cx.listener(move |this,_,_,cx| {
                let Some(menu)=this.context_menu.as_mut().filter(|m|m.serial==serial) else { return };
                if menu.cascade.open.is_some() || menu.cascade.pending.is_some() {
                    menu.cascade.close();
                    menu.cascade.focused=None;
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                let Some(menu) = this.context_menu.as_mut().filter(|menu| menu.serial == serial) else { return };
                if menu.cascade.open.is_none() && menu.cascade.focused.is_none() { return; }
                let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
                let over_trigger = menu.cascade.anchors.borrow().values().any(|row|
                    x >= row.x && x <= row.x+row.w && y >= row.y && y <= row.y+row.h);
                if !over_trigger {
                    menu.cascade.close();
                    menu.cascade.focused = None;
                    cx.notify();
                }
            }));
        let staged = self.zone.items().len();
        let filtering = menu.keyboard.filter_active();
        let accepts = |label: &str| menu.keyboard.accepts(label);
        let accepts_cascade = |kind: CascadeKind, label: &str| {
            !filtering || accepts(label) || menu.keyboard.matched_child(&self.cascade_items(menu, kind)).is_some()
        };
        let sep = |list: Stateful<Div>| if filtering { list } else { list.child(Self::separator()) };
        if filtering {
            list = list.child(
                div().mx_0p5().mb_1().h(px(26.)).px_2().flex_none().flex().items_center().gap_1p5()
                    .rounded(px(ui::CONTROL_RADIUS)).bg(rgb(SURFACE)).border_1().border_color(rgb(ACCENT))
                    .text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT))
                    .child(small_icon("fm/search.svg", ACCENT))
                    .child(div().flex_1().min_w_0().truncate().child(menu.keyboard.filter.clone()))
                    .child(div().id("menu-filter-clear").flex_none().size(px(18.)).rounded_sm()
                        .flex().items_center().justify_center().cursor_pointer().hover(|s| s.bg(rgb(HOVER)))
                        .child(small_icon("fm/x.svg", TEXT_MUTED))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(m) = this.context_menu.as_mut().filter(|m| m.serial == serial) && m.keyboard.clear_filter() {
                                m.cascade.close();
                                m.cascade.focused = None;
                                cx.notify();
                            }
                        })))
            );
        }
        match &menu.target {
            MenuTarget::WorkspaceLayout => {
                list = list.w(px(340.).min(max_width));
                let can_split = self.browser.groups.len() < filemanager_core::panes::MAX_GROUPS
                    && self.browser.tab_count() < filemanager_core::panes::MAX_TABS;
                for (key, title, shortcut, edge) in [
                    ("layout-right", "Разделить вправо", "Ctrl+Shift+S", Edge::Right),
                    ("layout-down", "Разделить вниз", "Ctrl+Alt+S", Edge::Bottom),
                ] {
                    if !accepts(title) { continue; }
                    list = list.child(Self::menu_item(key, "fm/split.svg", title, shortcut, false, can_split)
                        .menu_action(menu, key, can_split, None, cx, move |this, _, window, cx| {
                            this.context_menu = None;
                            this.split_group(this.browser.active, edge, None, window, cx);
                        }));
                }
                let zoom = if self.expanded_pane.is_some() { "Вернуть раскладку" } else { "Развернуть активную панель" };
                for (key, icon, label, shortcut, command) in [
                    ("layout-expand", "fm/panel-right.svg", zoom, "F11", CommandId::ExpandPane),
                    ("layout-balance", "fm/grid.svg", "Выровнять панели", "Ctrl+Shift+E", CommandId::BalancePanes),
                    ("layout-restore", "fm/undo.svg", "Вернуть закрытую панель", "Ctrl+Shift+R", CommandId::RestorePane),
                    ("layout-close", "fm/x.svg", "Закрыть активную панель", "Ctrl+Shift+W", CommandId::ClosePane),
                ] {
                    if !accepts(label) { continue; }
                    let enabled = self.layout_enabled(command);
                    list = list.child(Self::menu_item(key, icon, label, shortcut, false, enabled)
                        .menu_action(menu, key, enabled, None, cx, move |this, _, window, cx|
                            this.layout_command(command, window, cx)));
                }
            }
            MenuTarget::PathSegment(group, path) => {
                let side = *group;
                let open = path.clone();
                let copy = path.clone();
                let network = path.clone();
                list = list
                    .when(accepts("Открыть в новой вкладке"), |l| l.child(Self::menu_item("segment-open", "fm/plus.svg", "Открыть в новой вкладке", "", false, true)
                        .menu_action(menu, "segment-open", true, None, cx, move |this, _, window, cx| {
                            this.context_menu = None;
                            this.focus_group(side, cx);
                            this.open_in_new_tab(&open, cx);
                            window.focus(&this.focus_handle, cx);
                        })))
                    .when(accepts("Копировать путь"), |l| l.child(Self::menu_item("segment-path", "fm/copy.svg", "Копировать путь", "", false, true)
                        .menu_action(menu, "segment-path", true, None, cx, move |this, _, _, cx| {
                            this.context_menu = None;
                            this.copy_path(&copy, cx);
                        })))
                    .when(accepts("Копировать сетевой путь"), |l| l.child(Self::menu_item("segment-network", "fm/sidebar-server.svg", "Копировать сетевой путь", "", false, true)
                        .menu_action(menu, "segment-network", true, None, cx, move |this, _, _, cx| {
                            this.context_menu = None;
                            this.copy_paths(std::slice::from_ref(&network), crate::CopyAs::Network, cx);
                        })));
            }
            MenuTarget::Ancestors(group, paths) => {
                let side = *group;
                for (index, path) in paths.iter().enumerate().rev() {
                    let name = browser::display_name(path);
                    if !accepts(&name) { continue; }
                    let target = path.clone();
                    let full = path.display().to_string();
                    list = list.child(Self::menu_item(("ancestor", index), "fm/folder-fill.svg",
                            name, "", false, true)
                        .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
                        .menu_action(menu, format!("ancestor-{index}"), true, None, cx, move |this, ctrl, window, cx| {
                            this.context_menu = None;
                            this.focus_group(side, cx);
                            if ctrl { this.open_in_new_tab(&target, cx); }
                            else { this.open_ancestor(side, &target, cx); }
                            window.focus(&this.focus_handle, cx);
                        }));
                }
            }
            MenuTarget::Children(side, parent, next) => {
                list = self.crumb_children(menu, *side, parent, next.as_deref(), list, cx);
            }
            MenuTarget::Kinds => {
                let chosen = self.kinds.get(self.browser.active);
                let here = self.kinds_here();
                if !filtering && here.is_empty() && chosen.is_none() {
                    list = list.child(div().h(px(28.)).px_2().flex().items_center().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM))
                        .child("Нет файлов известных типов"));
                }
                for (index, (kind, count)) in here.into_iter().enumerate() {
                    let title = self.kinds.title(kind);
                    if !accepts(&title) { continue; }
                    let current = chosen == Some(kind);
                    list = list.child(div().id(("kind", index)).h(px(28.)).flex_none().px_2().flex().items_center().gap_2().rounded(px(ui::CONTROL_RADIUS))
                        .text_size(px(ui::BODY_TEXT)).text_color(rgb(TEXT)).cursor_pointer().hover(|style| style.bg(rgb(HOVER)))
                        .when(current, |row| row.bg(rgb(ACCENT_SOFT)))
                        .child(small_icon(if current { "fm/check.svg" } else { "fm/filter.svg" }, if current { ACCENT } else { TEXT_MUTED }))
                        .child(div().flex_1().min_w_0().truncate().child(title))
                        .child(div().flex_none().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM)).child(count.to_string()))
                        .menu_action(menu, format!("kind-{index}"), true, None, cx, move |this, _, _, cx| this.set_kind_filter((!current).then_some(kind), cx)));
                }
                if accepts("Настроить фильтры…") {
                    list = sep(list).child(
                        Self::menu_item("kind-settings", "fm/settings.svg", "Настроить фильтры…", "", false, true)
                            .menu_action(menu, "kind-settings", true, None, cx, |this, _, window, cx| {
                                this.context_menu = None;
                                this.open_settings(window, cx);
                                if let Some(settings) = &mut this.settings { settings.page = 1; }
                            }));
                }
                // End + Enter clears the active type, even with custom groups.
                if chosen.is_some() && accepts("Все типы") {
                    list = sep(list).child(Self::menu_item("kind-all", "fm/x.svg", "Все типы", "", false, true)
                        .menu_action(menu, "kind-all", true, None, cx, |this, _, _, cx| this.set_kind_filter(None, cx)));
                }
            }
            MenuTarget::Recent(path) => {
                let (open, tab, forget, star) = (path.clone(), path.clone(), path.clone(), path.clone());
                list = list
                    .when(accepts("Открыть"), |l| l.child(Self::menu_item("recent-open","fm/folder-fill.svg","Открыть","",false,true)
                        .menu_action(menu, "recent-open", true, None, cx, move |this,_,_,cx| {this.context_menu=None;this.navigate_side(this.active_side(),&open,None,cx);})))
                    .when(accepts("Открыть в новой вкладке"), |l| l.child(Self::menu_item("recent-tab","fm/plus.svg","Открыть в новой вкладке","",false,true)
                        .menu_action(menu, "recent-tab", true, None, cx, move |this,_,_,cx| {this.context_menu=None;this.open_in_new_tab(&tab,cx);})))
                    .when(accepts("Добавить в избранное"), |l| l.child(Self::menu_item("recent-star","fm/star.svg","Добавить в избранное","",false,true)
                        .menu_action(menu, "recent-star", true, None, cx, move |this,_,_,cx|this.toggle_favorite(&star,cx))));
                list = sep(list)
                    .when(accepts("Убрать из недавних"), |l| l.child(Self::menu_item("recent-forget","fm/x.svg","Убрать из недавних","",false,true)
                        .menu_action(menu, "recent-forget", true, None, cx, move |this,_,_,cx|this.forget_recent(Some(&forget),cx))))
                    .when(accepts("Очистить недавние"), |l| l.child(Self::menu_item("recent-clear","fm/trash.svg","Очистить недавние","",false,true)
                        .menu_action(menu, "recent-clear", true, None, cx, |this,_,_,cx|this.forget_recent(None,cx))));
            }
            MenuTarget::Place(index) => {
                let hidden = self.hidden_places();
                if let Some(index) = *index {
                    list = list
                        .when(accepts("Скрыть из «Мест»"), |l| l.child(Self::menu_item("place-hide","fm/eye-off.svg","Скрыть из «Мест»","",false,true)
                            .menu_action(menu, "place-hide", true, None, cx, move |this,_,_,cx|this.hide_place(index,cx))))
                        .when(accepts("Выше"), |l| l.child(Self::menu_item("place-up","fm/arrow-up.svg","Выше","",false,index>0)
                            .menu_action(menu, "place-up", index>0, None, cx, move |this,_,_,cx|this.move_place(index,index.saturating_sub(1),cx))))
                        .when(accepts("Ниже"), |l| l.child(Self::menu_item("place-down","fm/chevron-down.svg","Ниже","",false,index+1<self.places.len())
                            .menu_action(menu, "place-down", index+1<self.places.len(), None, cx, move |this,_,_,cx|this.move_place(index,index+1,cx))));
                    list = sep(list);
                }
                let show_label = if hidden > 0 { format!("Вернуть скрытые места ({hidden})") } else { "Скрытых мест нет".into() };
                if accepts(&show_label) {
                    list = list.child(Self::menu_item("places-show",  "fm/eye.svg", show_label, "", false, hidden > 0)
                        .when(hidden > 0, |item| item.menu_action(menu, "places-show", true, None, cx, |this,_,_,cx|this.show_all_places(cx))));
                }
            }
            MenuTarget::Favorite(index) => {
                if let Some(path)=self.favorites.get(*index) {
                    let path=path.clone();let index=*index;
                    list=list
                        .when(accepts("Убрать из избранного"), |l| l.child(Self::menu_item("favorite-remove","fm/x.svg","Убрать из избранного","",false,true)
                            .menu_action(menu, "favorite-remove", true, None, cx, move |this,_,_,cx|this.toggle_favorite(&path,cx))))
                        .when(accepts("Выше"), |l| l.child(Self::menu_item("favorite-up","fm/arrow-up.svg","Выше","",false,index>0)
                            .menu_action(menu, "favorite-up", index>0, None, cx, move |this,_,_,cx|this.move_favorite(index,index.saturating_sub(1),cx))))
                        .when(accepts("Ниже"), |l| l.child(Self::menu_item("favorite-down","fm/chevron-down.svg","Ниже","",false,index+1<self.favorites.len())
                            .menu_action(menu, "favorite-down", index+1<self.favorites.len(), None, cx, move |this,_,_,cx|this.move_favorite(index,index+1,cx))));
                }
            }
            MenuTarget::Entry(path) => {
                let is_dir = self.dirs.cache.get(path.parent().unwrap_or(path))
                    .and_then(|listing| crate::keys::entry_at(listing, path).map(|e| e.is_directory))
                    .unwrap_or(false);
                let open_path = path.clone();
                if accepts("Открыть") {
                    list = list.child(Self::menu_item("m-open", if is_dir { "fm/folder-fill.svg" } else { "fm/external.svg" },
                            "Открыть", "Enter", false, true)
                        .menu_action(menu, "m-open", true, None, cx, move |this, _, _, cx| {
                            this.context_menu = None;
                            let side = this.active_side();
                            this.open_entry(open_path.clone(), is_dir, side, cx);
                        }));
                }
                if is_dir {
                    let favorite_path=path.clone();
                    let fav_label = if self.favorites.contains(path) {"Убрать из избранного"} else {"Добавить в избранное"};
                    if accepts(fav_label) {
                        list=list.child(Self::menu_item("m-favorite","fm/star.svg", fav_label,"",false,true)
                            .menu_action(menu, "m-favorite", true, None, cx, move |this,_,_,cx|this.toggle_favorite(&favorite_path,cx)));
                    }
                    let tab_path = path.clone();
                    let other_path = path.clone();
                    list = list
                        .when(accepts("Открыть в новой вкладке"), |l| l.child(Self::menu_item("m-open-tab", "fm/plus.svg", "Открыть в новой вкладке", "", false, true)
                            .menu_action(menu, "m-open-tab", true, None, cx, move |this, _, _, cx| {
                                this.context_menu = None;
                                this.open_in_new_tab(&tab_path, cx);
                            })))
                        .when(accepts("Открыть в другой панели"), |l| l.child(Self::menu_item("m-open-other", "fm/split.svg", "Открыть в другой панели", "", false, true)
                            .menu_action(menu, "m-open-other", true, None, cx, move |this, _, _, cx| {
                                this.context_menu = None;
                                this.open_in_other_pane(&other_path, cx);
                            })));
                    // The pane shows a project: the folder can join its list.
                    let project = self.browser.active_group().project.as_ref().map(|project| project.name.clone());
                    if let Some(project) = project.filter(|_| !filemanager_core::archive::is_inside(path)) {
                        let label = format!("В папки проекта «{project}»");
                        if accepts(&label) {
                            let keep = path.clone();
                            list = list.child(Self::menu_item("m-project-folder", "fm/layers.svg", label, "", false, true)
                                .menu_action(menu, "m-project-folder", true, None, cx, move |this, _, _, cx| {
                                    this.context_menu = None;
                                    this.add_folder_to_project(&project, keep.clone(), cx);
                                }));
                        }
                    }
                }
                // Archives: the whole one next to it, or what is chosen inside
                // one into the other pane.
                let in_archive = filemanager_core::archive::is_inside(path);
                if !in_archive && !is_dir && filemanager_core::archive::is_archive_name(path) {
                    let whole = path.clone();
                    let stem = path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
                    let extract_label = format!("Извлечь в папку «{stem}»");
                    let program = path.clone();
                    list = list
                        .when(accepts(&extract_label), |l| l.child(Self::menu_item("m-extract-here", "fm/archive.svg", extract_label.clone(), "", false, true)
                            .menu_action(menu, "m-extract-here", true, None, cx, move |this, _, _, cx| {
                                this.context_menu = None;
                                this.extract_archive_here(whole.clone(), cx);
                            })))
                        .when(accepts("Открыть в архиваторе"), |l| l.child(Self::menu_item("m-open-archiver", "fm/external.svg", "Открыть в архиваторе", "", false, true)
                            .menu_action(menu, "m-open-archiver", true, None, cx, move |this, _, _, cx| {
                                this.context_menu = None;
                                if let Err(error) = open::that(&program) { this.status = format!("Не удалось открыть: {error}"); }
                                cx.notify();
                            })));
                }
                if in_archive {
                    let other = self.browser.other_group(self.browser.active).map(|group| self.pane_path(group))
                        .filter(|folder| !filemanager_core::archive::is_inside(folder) && filemanager_core::archive::split(folder).is_none());
                    let chosen = if self.is_selected(path) { self.selection() } else { vec![path.clone()] };
                    let extract_other = match &other {
                        Some(folder) => format!("Извлечь в «{}»", browser::display_name(folder)),
                        None => "Извлечь: откройте папку во второй панели".into(),
                    };
                    if accepts(&extract_other) {
                        list = list.child(Self::menu_item("m-extract-other", "fm/archive.svg", extract_other, "", false, other.is_some())
                            .when_some(other, |item, folder| item.menu_action(menu, "m-extract-other", true, None, cx, move |this, _, _, cx| {
                                this.context_menu = None;
                                this.extract_into(chosen.clone(), folder.clone(), cx);
                            })));
                    }
                }
                let stage_target = self.selection();
                let explorer_target = stage_target.clone();
                let copy_paths = if stage_target.contains(path) { stage_target.clone() } else { vec![path.clone()] };
                let count = stage_target.len();
                let destination = self.browser.other_group(self.browser.active).map(|group| self.pane_path(group));
                let has_other = destination.is_some();
                let destination_label = |action: &str| match destination.as_deref() {
                    Some(folder) => format!("{action} → {}", crate::drag_feedback::destination_label(&copy_paths, folder)),
                    None => format!("{action} во вторую панель"),
                };
                let copy_other_label = destination_label("Копировать");
                let move_other_label = destination_label("Переместить");
                let copy_as_label = if count > 1 { format!("Копировать как ({count})") } else { "Копировать как".into() };
                let labels_label = if count > 1 { format!("Метка ({count})") } else { "Метка".into() };
                let stage_label = if count > 1 { format!("Отложить для переноса ({count})") } else { "Отложить для переноса".into() };
                let explorer_label = if count > 1 { format!("Системное меню Проводника ({count})") } else { "Системное меню Проводника".into() };
                let recycle_label: String = match (menu.recycle_hint, count > 1) {
                    (None, true) => format!("Удалить ({count})…"),
                    (None, false) => "Удалить…".into(),
                    (Some(true), true) => format!("Удалить в Корзину ({count})"),
                    (Some(true), false) => "Удалить в Корзину".into(),
                    (Some(false), true) => format!("Удалить безвозвратно ({count})"),
                    (Some(false), false) => "Удалить безвозвратно".into(),
                };
                list = sep(list)
                    .when(accepts("Копировать"), |l| l.child(Self::menu_item("m-copy", "fm/copy.svg", "Копировать", "Ctrl+C", false, true)
                        .menu_action(menu, "m-copy", true, None, cx, |this, _, _, cx| {
                            this.context_menu = None;
                            this.clipboard_put(false, cx);
                        })))
                    .when(accepts("Вырезать"), |l| l.child(Self::menu_item("m-cut", "fm/cut.svg", "Вырезать", "Ctrl+X", false, true)
                        .menu_action(menu, "m-cut", true, None, cx, |this, _, _, cx| {
                            this.context_menu = None;
                            this.clipboard_put(true, cx);
                        })))
                    .when(accepts("Копировать путь"), |l| l.child(Self::menu_item("m-copy-path", "fm/clipboard.svg", "Копировать путь", "Ctrl+Shift+C", false, true)
                        .menu_action(menu, "m-copy-path", true, None, cx, |this, _, window, cx| {
                            this.copy_menu_paths(window, cx);
                        })))
                    .when(accepts(&copy_other_label), |l| l.child(Self::menu_item("m-copy-other", "fm/copy.svg", copy_other_label.clone(), "Alt+C", false, has_other)
                        .when_some(destination.clone(), |item, folder| item.tooltip(move |window,cx| {
                            Tooltip::new(filemanager_core::path_utils::normalize_extended_path(&folder).display().to_string()).build(window,cx)
                        }))
                        .when(has_other, |item| item.menu_action(menu, "m-copy-other", true, None, cx, |this, _, _, cx| {
                            this.context_menu = None;
                            this.transfer_to_other(true, cx);
                        }))))
                    .when(accepts(&move_other_label), |l| l.child(Self::menu_item("m-move-other", "fm/move.svg", move_other_label.clone(), "Alt+M", false, has_other)
                        .when_some(destination.clone(), |item, folder| item.tooltip(move |window,cx| {
                            Tooltip::new(filemanager_core::path_utils::normalize_extended_path(&folder).display().to_string()).build(window,cx)
                        }))
                        .when(has_other, |item| item.menu_action(menu, "m-move-other", true, None, cx, |this, _, _, cx| {
                            this.context_menu = None;
                            this.transfer_to_other(false, cx);
                        }))))
                    .when(accepts("Переименовать"), |l| l.child(Self::menu_item("m-rename", "fm/pencil.svg", "Переименовать", "F2", false, true)
                        .menu_action(menu, "m-rename", true, None, cx, |this, _, window, cx| this.begin_rename(window, cx))))
                    .when(accepts_cascade(CascadeKind::CopyAs, &copy_as_label), |l| l.child(
                        Self::cascade_trigger(menu, CascadeKind::CopyAs, "m-copy-as", "fm/clipboard.svg", copy_as_label.clone(), true, cx)))
                    .when(is_dir || copy_paths.len() > 1, |list| {
                        // From the listing, not the disk: menus redraw every frame.
                        // Folder names per listing, once: the selection may be thousands.
                        let mut folder_names: std::collections::HashMap<PathBuf, std::collections::HashSet<&str>> = Default::default();
                        let folders: Vec<PathBuf> = copy_paths.iter().filter(|p| {
                            let parent = p.parent().unwrap_or(p);
                            let Some(listing) = self.dirs.cache.get(parent) else { return false };
                            let names = folder_names.entry(parent.to_path_buf()).or_insert_with(|| listing.entries.iter()
                                .filter(|e| e.is_directory).map(|e| e.name.as_str()).collect());
                            crate::keys::listing_name(p).is_some_and(|name| names.contains(name.as_str()))
                        }).cloned().collect();
                        let n = folders.len();
                        let label = if n > 1 { format!("Посчитать размер ({n})") } else { "Посчитать размер".into() };
                        list.when(accepts(&label), |l| l.child(Self::menu_item("m-measure", "fm/drive.svg", label.clone(), "Shift+Пробел", false, n > 0)
                            .when(n > 0, |item| item.menu_action(menu, "m-measure", true, None, cx, move |this, _, _, cx| this.measure_folders(folders.clone(), cx)))))
                    })
                    .when(accepts_cascade(CascadeKind::Labels, &labels_label), |l| l.child(
                        Self::cascade_trigger(menu, CascadeKind::Labels, "m-labels", "fm/tag.svg", labels_label.clone(), true, cx)))
                    .when_some(self.label_of(path), |list, label| {
                        let text = format!("Показать только «{}»", label.name());
                        list.when(accepts(&text), |l| l.child(Self::menu_item("m-label-filter", "fm/eye.svg", text.clone(), "", false, true)
                            .menu_action(menu, "m-label-filter", true, None, cx, move |this, _, _, cx| {
                                this.context_menu = None;
                                this.set_label_filter(Some(label), cx);
                            })))
                    })
                    .when(accepts(&stage_label), |l| l.child(Self::menu_item("m-stage", "fm/inbox.svg", stage_label.clone(), "Ctrl+Shift+D", false, true)
                        .menu_action(menu, "m-stage", true, None, cx, move |this, _, _, cx| {
                            this.context_menu = None;
                            this.stage_paths(&stage_target, cx);
                        })))
                    .when(accepts(&explorer_label), |l| l.child(Self::menu_item("m-explorer", "fm/command.svg", explorer_label.clone(), "Shift+ПКМ", false, true)
                        .menu_action(menu, "m-explorer", true, None, cx, move |this, _, window, cx| {
                            let paths = if explorer_target.len() > 0 { explorer_target.clone() } else { Vec::new() };
                            this.explorer_menu(paths, true, window, cx);
                        })));
                list = sep(list)
                    .when(accepts(&recycle_label), |l| l.child(Self::menu_item("m-recycle", "fm/trash.svg", recycle_label.clone(), "Del", true, true)
                        .menu_action(menu, "m-recycle", true, None, cx, |this, _, _, cx| {
                            this.context_menu = None;
                            this.recycle(cx);
                        })));
                list = self.shell_section(list, menu, cx);
            }
            MenuTarget::Folder(folder) => {
                let copy_target = folder.clone();
                let tab_target = folder.clone();
                let (f2, f6) = (folder.clone(), folder.clone());
                let explorer_folder = folder.clone();
                if let Some(label) = self.undo_stack.last().and_then(crate::Undo::command_label) {
                    if accepts(&label) {
                        list = list.child(Self::menu_item("m-undo", "fm/undo.svg", label, "Ctrl+Z", false, true)
                            .menu_action(menu, "m-undo", true, None, cx, |this, _, _, cx| {
                                this.context_menu = None;
                                this.undo_last(cx);
                            }));
                        list = sep(list);
                    }
                }
                // The pane shows a project: this folder can join its list.
                let project = self.browser.active_group().project.as_ref().map(|project| project.name.clone());
                if let Some(project) = project.filter(|_| !filemanager_core::archive::is_inside(folder)) {
                    let label = format!("Эту папку — в папки проекта «{project}»");
                    if accepts(&label) {
                        let keep = folder.clone();
                        list = list.child(Self::menu_item("m-project-here", "fm/layers.svg", label, "", false, true)
                            .menu_action(menu, "m-project-here", true, None, cx, move |this, _, _, cx| {
                                this.context_menu = None;
                                this.add_folder_to_project(&project, keep.clone(), cx);
                            }));
                        list = sep(list);
                    }
                }
                let staged_label = format!("Отложенные файлы ({staged})");
                let hidden_label = if self.show_hidden { "Скрыть скрытые файлы и папки" } else { "Показать скрытые файлы и папки" };
                list = list
                    .when(accepts("Меню Проводника для папки"), |l| l.child(Self::menu_item("m-explorer-folder", "fm/command.svg", "Меню Проводника для папки", "Shift+ПКМ", false, true)
                        .menu_action(menu, "m-explorer-folder", true, None, cx, move |this, _, window, cx| this.explorer_folder_menu(explorer_folder.clone(), window, cx))));
                list = sep(list)
                    .when(accepts_cascade(CascadeKind::Create, "Создать"), |l| l.child(Self::cascade_trigger(menu, CascadeKind::Create, "m-create", "fm/file-plus.svg", "Создать",
                        !filemanager_core::archive::is_inside(folder), cx)))
                    .when(accepts("Вставить"), |l| l.child(Self::menu_item("m-clipboard-paste", "fm/clipboard.svg", "Вставить", "Ctrl+V", false, true)
                        .menu_action(menu, "m-clipboard-paste", true, None, cx, move |this, _, _, cx| {
                            this.enter_folder(&f2, cx);
                            if this.pane_path(this.active_side()) == f2 { this.clipboard_paste(cx); }
                        })))
                    .when(accepts_cascade(CascadeKind::Staged, &staged_label), |l| l.child(Self::cascade_trigger(menu, CascadeKind::Staged, "m-staged", "fm/inbox.svg",
                        staged_label.clone(), staged > 0, cx)));
                list = sep(list)
                    .when(accepts("Терминал здесь"), |l| l.child(Self::menu_item("m-terminal", "fm/terminal.svg", "Терминал здесь", "F10", false, true)
                        .menu_action(menu, "m-terminal", true, None, cx, move |this, _, _, cx| {
                            this.enter_folder(&f6, cx);
                            this.context_menu = None;
                            if this.pane_path(this.active_side()) == f6 { this.open_terminal(false, cx); }
                        })))
                    .when(accepts("Обновить"), |l| l.child(Self::menu_item("m-refresh", "fm/refresh.svg", "Обновить", "F5", false, true)
                        .menu_action(menu, "m-refresh", true, None, cx, |this, _, _, cx| {
                            this.context_menu = None;
                            this.refresh_visible_directories(cx);
                        })))
                    .when(accepts(hidden_label), |l| l.child(Self::menu_item("m-hidden", if self.show_hidden { "fm/eye-off.svg" } else { "fm/eye.svg" },
                        hidden_label, "Ctrl+H", false, true)
                        .menu_action(menu, "m-hidden", true, None, cx, |this, _, _, cx| {
                            this.context_menu = None;
                            this.toggle_hidden_files(cx);
                        })))
                    .when(accepts("Открыть в новой вкладке"), |l| l.child(Self::menu_item("m-folder-tab", "fm/plus.svg", "Открыть в новой вкладке", "", false, true)
                        .menu_action(menu, "m-folder-tab", true, None, cx, move |this, _, _, cx| {
                            this.context_menu = None;
                            this.open_in_new_tab(&tab_target, cx);
                        })))
                    .when(accepts("Копировать путь папки"), |l| l.child(Self::menu_item("m-folder-path", "fm/copy.svg", "Копировать путь папки", "", false, true)
                        .menu_action(menu, "m-folder-path", true, None, cx, move |this, _, _, cx| {
                            this.context_menu = None;
                            this.copy_path(&copy_target, cx);
                        })))
                    .when(self.browser.groups.len() > 1 && accepts("Сравнить с соседней панелью"), |list| list.child(Self::menu_item("m-folder-compare", "fm/split.svg", "Сравнить с соседней панелью", "", false, true)
                        .menu_action(menu, "m-folder-compare", true, None, cx, |this, _, _, cx| this.open_comparison(cx))))
                    .when(accepts("Посчитать размер папки"), |l| l.child(Self::menu_item("m-folder-measure", "fm/drive.svg", "Посчитать размер папки", "", false, true)
                        .menu_action(menu, "m-folder-measure", true, None, cx, { let target = vec![folder.clone()]; move |this, _, _, cx| this.measure_folders(target.clone(), cx) })))
                    .when(filemanager_core::path_utils::is_network_path(folder) && !folder.to_string_lossy().starts_with(r"\\") && accepts("Копировать сетевой путь папки"), |list| {
                        let target = vec![folder.clone()];
                        list.child(Self::menu_item("m-folder-unc", "fm/server.svg", "Копировать сетевой путь папки", "", false, true)
                            .menu_action(menu, "m-folder-unc", true, None, cx, move |this, _, _, cx| this.copy_paths(&target, crate::CopyAs::Network, cx)))
                    });
            }
            MenuTarget::Drop { paths, folder, extract } => {
                let label = crate::drag_feedback::destination_label(paths, folder);
                list = list.child(div().px_2().py_1().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM)).truncate()
                    .child(format!("{} → {label}", paths.len())));
                let choices: &[(&str, &str, &str, bool)] = if *extract {
                    &[("m-drop-extract", "fm/archive.svg", "Извлечь сюда", true)]
                } else {
                    &[("m-drop-copy", "fm/copy.svg", "Копировать сюда", true),
                      ("m-drop-move", "fm/move.svg", "Переместить сюда", false)]
                };
                for &(id, icon_path, label, copy) in choices {
                    if !accepts(label) { continue; }
                    let (paths, folder) = (paths.clone(), folder.clone());
                    list = list.child(Self::menu_item(id, icon_path, label, "", false, true)
                        .menu_action(menu, id, true, None, cx, move |this, _, _, cx| {
                            this.context_menu = None;
                            this.drop_into(&paths, folder.clone(), copy, cx);
                        }));
                }
                if accepts("Отмена") {
                    list = sep(list)
                        .child(Self::menu_item("m-drop-cancel", "fm/x.svg", "Отмена", "Esc", false, true)
                            .menu_action(menu, "m-drop-cancel", true, None, cx, |this, _, _, cx| { this.context_menu = None; cx.notify(); }));
                }
            }
            MenuTarget::TabList(group) => {
                let group=*group;
                list=list.w(px(440.).min(max_width)).max_h(px(420.).min(max_height)).overflow_y_scroll();
                if let Some(g)=self.browser.group(group) {
                    let titles=self.pane_tab_titles(group);
                    for (index,tab) in g.tabs.iter().enumerate() {
                        let path_text = tab.pane.path.display().to_string();
                        if filtering && !accepts(&titles[index]) && !accepts(&path_text) { continue; }
                        let (id,tip) = tab_identity(tab);
                        let current = index == g.active_tab;
                        let tab_id = tab.id();
                        list=list.child(div().id(id).px_2().py_1p5().flex_none().flex().items_center().gap_2()
                            .cursor_pointer().rounded(px(ui::CONTROL_RADIUS))
                            .when(current,|item|item.bg(rgb(ACCENT_SOFT)))
                            .hover(|style|style.bg(rgb(HOVER)))
                            .tooltip(move|window,cx|Tooltip::new(tip.clone()).build(window,cx))
                            .child(small_icon(if tab.pinned {"fm/home.svg"} else {"fm/folder-fill.svg"},
                                if current {ACCENT} else {TEXT_MUTED}))
                            .child(div().min_w_0().flex_1().flex().flex_col()
                                .child(div().truncate().text_size(px(ui::BODY_TEXT)).text_color(rgb(TEXT))
                                    .when(current,|title|title.font_weight(gpui::FontWeight::SEMIBOLD)).child(titles[index].clone()))
                                .child(div().truncate().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_MUTED))
                                    .child(path_text)))
                            .when(current,|item|item.child(small_icon("fm/check.svg",ACCENT)))
                            .menu_action(menu, format!("all-tab-{tab_id}"), true, None, cx, move |this,_,window,cx| {
                                this.context_menu = None;
                                if let Some(slot) = this.browser.group(group).and_then(|g|g.tabs.iter().position(|t|t.id()==tab_id)) {
                                    this.switch_group_tab(group,slot,cx);
                                    window.focus(&this.focus_handle,cx);
                                }
                                cx.notify();
                            }));
                    }
                }
            }
            MenuTarget::Tab(group, index) => {
                let group = *group;
                let index = *index;
                let Some(tabs) = self.browser.group(group).map(|g| &g.tabs) else { return list; };
                if index >= tabs.len() { return list; }
                let many = tabs.len() > 1;
                let closable = (many || self.browser.groups.len() > 1) && !tabs[index].pinned;
                let can_add = self.browser.tab_count() < filemanager_core::panes::MAX_TABS;
                let can_split = self.browser.groups.len() < filemanager_core::panes::MAX_GROUPS
                    && (many || can_add) && self.motion.layout.closing.is_none();
                let close_others = tabs.iter().enumerate().any(|(i,t)|i!=index && !t.pinned);
                let reopen = self.browser.can_reopen_tab();
                let restore = self.browser.can_restore_pane();
                let away = tabs[index].pin_path.as_ref().is_some_and(|p| p != &tabs[index].pane.path);
                let pin_label = if tabs[index].pinned { "Открепить вкладку" } else { "Закрепить вкладку" };
                list = list.w(px(354.).min(max_width))
                    .when(accepts("Новая вкладка"), |l| l.child(Self::menu_item("m-tab-new", "fm/plus.svg", "Новая вкладка", "Ctrl+T", false, can_add)
                        .menu_action(menu, "m-tab-new", can_add, None, cx, |this, _, _, cx| {
                            this.context_menu = None;
                            this.add_tab(cx);
                        })))
                    .when(accepts("Дублировать"), |l| l.child(Self::menu_item("m-tab-duplicate", "fm/copy.svg", "Дублировать", "", false, can_add)
                        .menu_action(menu, "m-tab-duplicate", can_add, None, cx, move |this, _, _, cx| {
                            this.context_menu = None;
                            if let Some(path) = this.browser.group(group).and_then(|g|g.tabs.get(index)).map(|tab| tab.active().path.clone()) {
                                this.open_in_new_tab(&path, cx);
                            }
                        })))
                    .when(accepts(pin_label), |l| l.child(Self::menu_item("m-tab-pin", "fm/folder-fill.svg", pin_label, "", false, true)
                        .menu_action(menu, "m-tab-pin", true, None, cx, move |this,_,_,cx| { this.browser.toggle_pin(group, index); this.context_menu=None; cx.notify(); })))
                    .when(tabs[index].pinned && accepts("К закреплённой папке"), |list| list.child(
                        Self::menu_item("m-tab-home", "fm/home.svg", "К закреплённой папке", "Alt+Home", false, away)
                            .menu_action(menu, "m-tab-home", away, None, cx, move |this,_,_,cx| this.return_to_pin(group,index,cx))));
                list = sep(list)
                    .when(accepts("Закрыть"), |l| l.child(Self::menu_item("m-tab-close", "fm/x.svg", "Закрыть", "Ctrl+W", false, closable)
                        .when(closable, |this| this.menu_action(menu, "m-tab-close", true, None, cx, move |this, _, _, cx| { this.focus_group(group,cx); this.close_tab_at(index, cx); }))))
                    .when(accepts("Переместить в другую панель"), |l| l.child(Self::menu_item("m-tab-move","fm/split.svg","Переместить в другую панель","",false,self.browser.groups.len()>1)
                        .menu_action(menu, "m-tab-move", self.browser.groups.len()>1, None, cx, move |this,_,_,cx| {
                            if let Some(target)=this.browser.other_group(group) {
                                this.move_tab_to(&TabDrag {group,index,title:String::new()},target,usize::MAX,cx);
                            }
                        })))
                    .when(accepts("Разделить вправо"), |l| l.child(Self::menu_item("m-tab-split-right","fm/split.svg","Разделить вправо","Ctrl+Shift+S",false,can_split)
                        .menu_action(menu, "m-tab-split-right", can_split, None, cx, move |this,_,window,cx|this.split_group(group,Edge::Right,if this.browser.group(group).is_some_and(|g|g.tabs.len()>1) {Some((group,index))} else {None},window,cx))))
                    .when(accepts("Разделить вниз"), |l| l.child(Self::menu_item("m-tab-split-down","fm/split.svg","Разделить вниз","Ctrl+Alt+S",false,can_split)
                        .menu_action(menu, "m-tab-split-down", can_split, None, cx, move |this,_,window,cx|this.split_group(group,Edge::Bottom,if this.browser.group(group).is_some_and(|g|g.tabs.len()>1) {Some((group,index))} else {None},window,cx))))
                    .when(accepts("Закрыть другие"), |l| l.child(Self::menu_item("m-tab-close-others", "fm/x.svg", "Закрыть другие", "", false, close_others)
                        .when(close_others, |this| this.menu_action(menu, "m-tab-close-others", close_others, None, cx, move |this, _, _, cx| {
                            this.context_menu = None;
                            this.focus_group(group,cx); this.close_other_tabs(index, cx);
                        }))));
                list = sep(list)
                    .when(accepts("Вернуть закрытую вкладку"), |l| l.child(Self::menu_item("m-reopen-tab", "fm/undo.svg", "Вернуть закрытую вкладку", "Ctrl+Shift+T", false, reopen)
                        .menu_action(menu, "m-reopen-tab", reopen, None, cx, |this,_,_,cx| this.reopen_tab(cx))))
                    .when(accepts("Вернуть закрытую панель"), |l| l.child(Self::menu_item("m-reopen-pane", "fm/undo.svg", "Вернуть закрытую панель", "Ctrl+Shift+R", false, restore)
                        .menu_action(menu, "m-reopen-pane", restore, None, cx, |this,_,window,cx| {
                            this.context_menu = None;
                            this.layout_command(CommandId::RestorePane,window,cx);
                        })))
                    .when(accepts("Вернуть закрытое окно"), |l| l.child(Self::menu_item("m-reopen-window", "fm/undo.svg", "Вернуть закрытое окно", "Ctrl+Alt+W", false, true)
                        .menu_action(menu, "m-reopen-window", true, None, cx, |this,_,_,cx| this.reopen_window(cx))));
            }
        }
        if filtering && menu.keyboard.row_count() == 0 {
            list = list.child(div().h(px(ui::MENU_ROW_HEIGHT)).px_2().flex().items_center()
                .text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM)).child("Ничего не найдено"));
        }
        list
    }

    fn context_menu_view(&self, menu: &ContextMenu, phase:crate::popup_motion::Phase, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let list = self.context_menu_list(menu, window, cx);
        let width = px(300.).min((window.viewport_size().width - px(ui::POPUP_MARGIN*2.)).max(px(0.)));
        let animated=self.window_material.menu_surface(list, width).shadow(overlay_shadow(false))
            .opacity(phase.alpha).mt(px(-6.*(1.-phase.alpha)))
            .when(phase.closing,|list|list.child(crate::popup_motion::shield()));
        let main = deferred(anchored().position(menu.position).snap_to_window_with_margin(px(8.)).child(animated))
            .with_priority(1);
        // One outside-click layer for both panels: clicking a submenu must
        // not trigger the parent's former on_mouse_down_out callback.
        let serial = menu.serial;
        let backdrop = div().id(("context-backdrop", serial as usize)).absolute().inset_0().occlude()
            .on_scroll_wheel(|_,_,cx|cx.stop_propagation())
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                if this.context_menu.as_ref().is_some_and(|menu| menu.serial == serial) {
                    this.context_menu = None; cx.notify();
                }
                cx.stop_propagation();
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| {
                if this.context_menu.as_ref().is_some_and(|menu| menu.serial == serial) {
                    this.context_menu = None; cx.notify();
                }
                cx.stop_propagation();
            }));
        div().absolute().inset_0().child(backdrop).child(main)
            .children(menu.cascade.open.as_ref().and_then(|open| self.cascade_panel(menu, open, phase, window, cx)))
            .children(menu.cascade.nested.as_ref().and_then(|open| self.cascade_panel(menu, open, phase, window, cx)))
            .into_any_element()
    }

    // ------------------------------------------------------------ dialogs

    fn bulk_rename_dialog(&self, state:&crate::popup_motion::Bulk, phase:crate::popup_motion::Phase, window:&Window, cx: &mut Context<Self>) -> AnyElement {
        let (card_width,card_height)=ui::dialog_geometry(window.viewport_size().width/px(1.),window.viewport_size().height/px(1.),620.,560.);
        if !state.errors.is_empty() {
            let mut rows = div().id("bulk-rename-errors").min_h_0().flex_1().max_h(px(320.)).overflow_y_scrollbar()
                .flex().flex_col().gap_2().text_size(px(ui::SECONDARY_TEXT));
            for error in state.errors.iter() { rows = rows.child(error.clone()); }
            return crate::popup_motion::backdrop("bulk-rename-result").flex().items_center().justify_center()
                .bg(modal_backdrop()).opacity(phase.alpha)
                .child(div().w(px(card_width)).max_h(px(card_height)).min_h_0().p_4().flex().flex_col().gap_3()
                    .rounded(px(ui::OVERLAY_RADIUS)).bg(rgb(RAISED)).border_1().border_color(rgb(BORDER_STRONG)).shadow(overlay_shadow(true))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child("Ошибки переименования группы")
                    .child(rows)
                    .child("Завершённые действия можно отменить Ctrl+Z после закрытия этого списка.")
                    .child(text_button("bulk-result-close", "Закрыть", ButtonKind::Ghost)
                        .on_click(cx.listener(|this, _, window, cx| this.key_dismiss(&keys::DismissOverlay, window, cx)))))
                .when(phase.closing,|view|view.child(crate::popup_motion::shield())).into_any_element();
        }
        let mut rows = div().id("bulk-rename-rows").min_h_0().flex_1().max_h(px(320.)).overflow_y_scrollbar()
            .flex().flex_col().gap_2().p_2().rounded(px(ui::CONTROL_RADIUS)).bg(rgb(SURFACE));
        if state.loading { rows = rows.child("Проверка имён…"); }
        if let Some(error) = &state.error {
            rows = rows.child(chrome_control("bulk-template-problem").text_color(rgb(DANGER))
                .child(crate::messages::bulk_rename_error(error)));
        }
        if let Some(preview) = &state.preview {
            for entry in &preview.entries {
                let mut row = div().flex().flex_col().gap_1().text_size(px(ui::SECONDARY_TEXT))
                    .child(format!("{} → {}", browser::display_name(&entry.source), browser::display_name(&entry.destination)));
                if let Some(error) = &entry.error {
                    row = row.child(div().text_color(rgb(DANGER))
                        .child(format!("Ошибка: {}", crate::messages::bulk_rename_error(error))));
                }
                rows = rows.child(row);
            }
        }
        let reviewed = state.preview.as_ref().filter(|preview|
            !state.loading && !self.transfers.edit_busy() && preview.can_apply()
        );
        let mut buttons = div().flex().justify_end().gap_2()
            .child(text_button("bulk-cancel", "Отмена", ButtonKind::Ghost)
                .on_click(cx.listener(|this, _, window, cx| this.key_dismiss(&keys::DismissOverlay, window, cx))));
        if let Some(preview) = reviewed {
            // A replacement preview may arrive between painting and the click.
            let shown = std::sync::Arc::downgrade(preview);
            let template = self.bulk_template_input.read(cx).value();
            buttons = buttons.child(text_button("bulk-apply", "Переименовать группу", ButtonKind::Primary)
                .on_click(cx.listener(move |this, _, window, cx| this.apply_bulk_rename(&shown, &template, window, cx))));
        } else if let Some(preview) = state.preview.as_ref().filter(|_| !state.loading) {
            let errors = preview.entries.iter().filter(|entry| entry.error.is_some()).count();
            let (key, caption) = if errors > 0 {
                ("bulk-errors", format!("Строк с ошибками: {errors}"))
            } else if self.transfers.edit_busy() {
                ("bulk-busy", "Дождитесь конца операции".into())
            } else {
                ("bulk-no-change", "Имена не изменятся".into())
            };
            buttons = buttons.child(chrome_control(key).flex().items_center().text_size(px(ui::SECONDARY_TEXT))
                .text_color(rgb(TEXT_MUTED)).child(caption));
        }
        crate::popup_motion::backdrop("bulk-rename-backdrop").flex().items_center().justify_center()
            .bg(modal_backdrop()).opacity(phase.alpha)
            .child(div().w(px(card_width)).max_h(px(card_height)).min_h_0().p_4().flex().flex_col().gap_3().rounded(px(ui::OVERLAY_RADIUS))
                .bg(rgb(RAISED)).border_1().border_color(rgb(BORDER_STRONG)).shadow(overlay_shadow(true))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child("Массовое переименование"))
                .child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED))
                    .child("{stem} — имя, {ext} — расширение с точкой, {n} — номер. До применения файлы не меняются."))
                .child(Input::new(&self.bulk_template_input))
                .child(rows)
                .child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM))
                    .child("Занятые имена и ошибки блокируют группу. Частичный успех можно отменить Ctrl+Z."))
                .child(buttons).mt(px(6.*(1.-phase.alpha))))
            .when(phase.closing,|view|view.child(crate::popup_motion::shield())).into_any_element()
    }

    fn conflict_content(&self)->Option<crate::popup_motion::Conflict> {
        let prompt = self.transfers.pending.as_ref()?;
        let (transfer,conflicts) = (&prompt.transfer,&prompt.conflicts);
        let action = if transfer.copy { "Копирование" } else { "Перемещение" };
        let display_path = filemanager_core::path_utils::normalize_extended_path;
        Some(crate::popup_motion::Conflict {
            focus: prompt.focus,
            copy: transfer.copy,
            id: prompt.id,
            title: format!("{action} · совпадений: {}",conflicts.len()),
            target: display_path(&transfer.target).display().to_string(),
            scroll: prompt.scroll.clone(),
            cursor: prompt.cursor,
            recycle: prompt.recycle,
            total: conflicts.len(),
            lines: prompt.lines.clone(),
            summary: prompt.summary,
        })
    }
    fn conflict_dialog(&self,state:&crate::popup_motion::Conflict,phase:crate::popup_motion::Phase,window:&Window,cx:&mut Context<Self>)->AnyElement {
        let (card_width,card_height)=ui::dialog_geometry(window.viewport_size().width/px(1.),window.viewport_size().height/px(1.),540.,f32::MAX);
        let id=state.id;
        let recycle=state.recycle;
        let target = state.target.clone();
        let cursor = state.cursor;
        let lines = state.lines.clone();
        let summary = state.summary;
        let skip = summary.skip_label(state.copy);
        let action_button = |key: &'static str, text: String, kind: ButtonKind, choice: crate::ConflictChoice| {
            text_button(key, text, kind)
                .when(state.focus == Some(choice), |btn| btn.border_2()
                    .border_color(focus_ring(choice == crate::ConflictChoice::KeepBoth)))
        };
        let warning = summary.overlaps != Some(0) || summary.incompatible > 0 || summary.newer_at_destination > 0 || (!recycle && summary.files > 0);
        let list = uniform_list(("conflict-lines", id as usize), state.total, move |range,_,_| {
            range.map(|index| {
                let (folder,path,note) = &lines[index];
                let source = path.display().to_string();
                let parent = path.parent().map(|dir| {
                    let full = dir.display().to_string();
                    crate::messages::folder_tail(&full).unwrap_or(full)
                }).unwrap_or_default();
                div().id(("conflict-source",index)).w_full()
                    .when(cursor == Some(index), |row| row.bg(rgb(ACCENT_SOFT)))
                    .h(px(44.)).flex().items_center().gap_2().px_2()
                    .tooltip(move |window,cx| Tooltip::new(source.clone()).build(window,cx))
                    .child(small_icon(if *folder{"fm/folder-fill.svg"}else{"fm/file.svg"},TEXT_MUTED))
                    .child(div().flex().flex_col().flex_1().min_w_0()
                        .child(div().flex().items_center().gap_2().min_w_0()
                            .child(div().min_w_0().truncate().font_weight(gpui::FontWeight::SEMIBOLD).child(browser::display_name(path)))
                            .child(div().max_w(px(card_width * 0.42)).min_w_0().truncate().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_MUTED)).child(parent)))
                        .when(!note.is_empty(),|d|d.child(div().truncate().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_MUTED)).child(note.clone()))))
            }).collect::<Vec<_>>()
        }).track_scroll(&state.scroll).flex_1().min_h_0().w_full().pr(px(12.)).bg(rgb(SURFACE))
            .text_size(px(ui::SECONDARY_TEXT));
        let list = div().relative().flex().flex_col().overflow_hidden().min_h_0()
            .h(px(44. * state.total.min(6) as f32)).rounded(px(ui::CONTROL_RADIUS))
            .child(list)
            .when(state.total > 1, |frame| frame.child(div().absolute().inset_0()
                .child(gpui_component::scroll::Scrollbar::vertical(&state.scroll))));
        let destination = crate::messages::folder_tail(&target).unwrap_or_else(|| target.clone());
        let dialog=div().id("conflict-dialog").w(px(card_width)).max_h(px(card_height)).min_h_0().p_4().flex().flex_col().gap_3()
            .rounded(px(ui::OVERLAY_RADIUS)).bg(rgb(RAISED)).border_1().border_color(rgb(BORDER_STRONG))
            .shadow(overlay_shadow(true)).mt(px(6.*(1.-phase.alpha)))
            .on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation())
            .child(div().flex().flex_col().gap_1()
                .child(div().text_size(px(ui::DIALOG_TITLE_TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).child(state.title.clone()))
                .child(div().id("conflict-destination").truncate().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT))
                    .child(format!("Куда: {destination}"))
                    .tooltip(move |window,cx| Tooltip::new(target.clone()).build(window,cx))))
            .child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(if warning {DANGER} else {TEXT_MUTED}))
                .child(summary.hint(recycle)))
            .child(list)
            .when_some(summary.action(recycle), |dialog, label| {
                let label = if summary.files > 0 { format!("{label} ({})", summary.files) } else { label.to_owned() };
                dialog.child(div().flex().justify_end().child(
                    action_button("conflict-replace",label,ButtonKind::Ghost,crate::ConflictChoice::Replace)
                        .when(warning, |button| button.text_color(rgb(DANGER)))
                        .on_click(cx.listener(move |this,_,_,cx|this.resolve_transfer(id,crate::ConflictChoice::Replace,cx)))))
            })
            .child(div().flex().flex_wrap().justify_end().gap_2()
                .child(action_button("conflict-cancel","Отмена".into(),ButtonKind::Ghost,crate::ConflictChoice::Cancel).on_click(cx.listener(move |this,_,_,cx|this.resolve_transfer(id,crate::ConflictChoice::Cancel,cx))))
                .child(action_button("conflict-skip",skip.into(),ButtonKind::Ghost,crate::ConflictChoice::Skip).on_click(cx.listener(move |this,_,_,cx|this.resolve_transfer(id,crate::ConflictChoice::Skip,cx))))
                .child(action_button("conflict-keep","Сохранить оба".into(),ButtonKind::Primary,crate::ConflictChoice::KeepBoth).on_click(cx.listener(move |this,_,_,cx|this.resolve_transfer(id,crate::ConflictChoice::KeepBoth,cx)))));
        crate::popup_motion::backdrop("conflict-backdrop").flex().items_center().justify_center()
            .bg(modal_backdrop()).opacity(phase.alpha).child(dialog)
            .when(phase.closing,|view|view.child(crate::popup_motion::shield())).into_any_element()
    }

    fn dialog_content(&self)->Option<crate::popup_motion::Prompt> {
        use crate::popup_motion::Prompt::*;
        if let Some(error)=&self.close_error {Some(CloseError(error.clone()))}
        else if self.creating_folder {Some(NewItem{file:self.creating_file,error:self.creation_error.clone(),pending:self.creation_pending,path:self.creation_parent.clone().unwrap_or_else(||self.pane_path(self.active_side())).display().to_string()})}
        else if let Some(target)=&self.project_to_delete {Some(DeleteProject(target.clone()))}
        else if self.saving_workspace {Some(Project{count:self.browser.active_group().tabs.len(),error:self.project_error.clone()})}
        else if let Some(crate::DeleteRequest::Checking{count,..}) = &self.confirm_recycle {
            Some(DeleteChecking(*count))
        }
        else if let Some(crate::DeleteRequest::Confirm(pending)) = &self.confirm_recycle {Some(Delete{
            what:match pending.plans.as_slice(){
                [(path,_)]=>format!("«{}»",browser::display_name(path)),
                [(first,_),(second,_)]=>format!("«{}» и «{}»",browser::display_name(first),browser::display_name(second)),
                many=>format!("Элементов: {} («{}» и другие)",many.len(),many.first().map(|(p,_)|browser::display_name(p)).unwrap_or_default()),
            },
            origin:pending.origin.clone(),
            permanent:pending.permanent,total:pending.plans.len(),approve:pending.approve,ticket:pending.ticket.clone(),
        })} else { None }
    }

    fn dialog(&self,state:&crate::popup_motion::Prompt,phase:crate::popup_motion::Phase,window:&Window,cx:&mut Context<Self>)->AnyElement {
        let (card_width,card_height)=ui::dialog_geometry(window.viewport_size().width/px(1.),window.viewport_size().height/px(1.),420.,f32::MAX);
        use crate::popup_motion::Prompt::*;
        let (title,body,confirm,kind):(&str,AnyElement,&str,ButtonKind)=match state {
            CloseError(error)=>("Сеанс не сохранён",div().flex().flex_col().gap_2()
                .child("Остаться и повторить сохранение или закрыть окно без сохранения последних изменений?")
                .child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED)).child(error.clone())).into_any_element(),"Закрыть без сохранения",ButtonKind::Danger),
            NewItem{file,path,error,pending}=>(if *file{"Новый файл"}else{"Новая папка"},div().flex().flex_col().gap_2()
                .child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED)).child(format!("В папке: {path}")))
                .child(Input::new(&self.folder_input).disabled(*pending))
                .when_some(error.clone(),|body,error|body.child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(DANGER)).child(error)))
                .into_any_element(),"Создать",ButtonKind::Primary),
            Project{count,error}=>("Создать проект",div().flex().flex_col().gap_2()
                .child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED)).child(format!("Вкладки активной панели: {count}")))
                .child(Input::new(&self.workspace_input))
                .when_some(error.clone(),|body,error|body.child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(DANGER)).child(error)))
                .into_any_element(),"Сохранить",ButtonKind::Primary),
            DeleteProject(target)=>("Удалить проект из Papka?",div().flex().flex_col().gap_2()
                .child(div().text_color(rgb(TEXT)).child(format!("«{}»",target.name)))
                .child("Сохранённые вкладки, карточка с заметками и идентификатор проекта будут удалены безвозвратно.")
                .child("Папка проекта и файлы на диске останутся.")
                .into_any_element(),"Удалить проект",ButtonKind::Danger),
            DeleteChecking(count)=>("Проверяем перед удалением…",
                chrome_control("delete-checking").text_size(px(ui::BODY_TEXT))
                    .child(format!("Элементов: {count}. Файлы пока не меняются.")).into_any_element(),
                "",ButtonKind::Ghost),
            Delete{what,origin,permanent,total,..}=>{
                let (title,note,confirm)=if *permanent==0 {("Удалить в Корзину?","Объект можно будет восстановить из Корзины Windows.".to_owned(),"В Корзину")}
                    else if permanent==total {("Удалить безвозвратно?","Здесь нет Корзины Windows (сетевая папка или съёмный диск). Удалённое нельзя будет восстановить, Ctrl+Z не поможет.".to_owned(),"Удалить навсегда")}
                    else {("Удалить?",format!("{permanent} из {total} — в папках без Корзины Windows: они будут удалены безвозвратно. Остальные — в Корзину."),"Удалить")};
                (title,div().flex().flex_col().gap_1().text_size(px(ui::BODY_TEXT))
                    .child(div().text_color(rgb(TEXT)).child(what.clone()))
                    .child(chrome_control("delete-origin").min_w_0().truncate().text_color(rgb(TEXT_MUTED))
                        .text_size(px(ui::SECONDARY_TEXT))
                        .child(origin.as_ref().map(|(label,_)|label.clone()).unwrap_or_else(||"Из разных папок".into()))
                        .when_some(origin.clone(),|row,(_,full)|row.tooltip(move |window,cx|
                            Tooltip::new(full.clone()).build(window,cx))))
                    .child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(if *permanent==0{TEXT_MUTED}else{DANGER})).child(note)).into_any_element(),confirm,ButtonKind::Danger)
            }
        };
        let shown = state.clone();
        let submitted = matches!(state,NewItem{pending:true,..});
        let cancel_default = matches!(state,DeleteProject(_) | DeleteChecking(_) | Delete{approve:false,..});
        let cancel = text_button("dialog-cancel",if submitted { "Скрыть" } else { "Отмена" },if cancel_default { ButtonKind::Primary } else { ButtonKind::Ghost });
        let accept = text_button("dialog-confirm",confirm,kind)
            .when(matches!(state,Delete{approve:true,..}),|button|button.border_2().border_color(focus_ring(true)));
        let dialog=div().id("dialog").w(px(card_width)).max_h(px(card_height)).min_h_0().p_4().flex().flex_col().gap_3()
            .rounded(px(ui::OVERLAY_RADIUS)).bg(rgb(RAISED)).border_1().border_color(rgb(BORDER_STRONG))
            .shadow(overlay_shadow(true))
            .mt(px(6.*(1.-phase.alpha)))
            .on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation())
            .child(div().text_size(px(ui::DIALOG_TITLE_TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).child(title))
            .child(div().id("dialog-content").min_h_0().flex_1().overflow_y_scroll().child(body))
            .child(div().flex_none().flex().flex_wrap().justify_end().gap_2()
                .child(cancel
                    .on_click(cx.listener(|this,_,window,cx|this.key_dismiss(&keys::DismissOverlay,window,cx))))
                .when(submitted,|row|row.child(div().text_color(rgb(TEXT_MUTED)).child("Создание…")))
                .when(!submitted && !matches!(state,DeleteChecking(_)),|row|row.child(accept
                    .on_click(cx.listener(move |this,_,window,cx|{
                        // A retained or stale button must only approve what it displayed.
                        match &shown {
                            CloseError(_) if this.close_error.is_some() && this.can_stop_work(cx) => {
                                this.close_error = None;
                                this.close_document_preview(cx);
                                window.remove_window();
                            }
                            _ if this.close_error.is_some() => {}
                            Delete{ticket,..} if matches!(this.confirm_recycle.as_ref(),
                                Some(crate::DeleteRequest::Confirm(p)) if std::sync::Arc::ptr_eq(ticket,&p.ticket)) => {
                                this.approve_delete(cx);
                                window.focus(&this.focus_handle,cx);
                            }
                            DeleteProject(target) => this.confirm_delete_workspace(target,cx),
                            Project{..} => this.save_named_workspace(window,cx),
                            NewItem{..} => this.create_folder(cx),
                            _ => {}
                        }
                    })))));
        crate::popup_motion::backdrop("dialog-backdrop").flex().items_center().justify_center()
            .bg(modal_backdrop()).opacity(phase.alpha)
            .on_mouse_down(MouseButton::Left,cx.listener(|this,_,window,cx|this.key_dismiss(&keys::DismissOverlay,window,cx)))
            .child(dialog).when(phase.closing,|surface|surface.child(crate::popup_motion::shield())).into_any_element()
    }
}

impl Render for Explorer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lab_start = self.motion.lab.begin();
        self.dismiss_stale_rename(window,cx);
        self.reconcile_file_drag(cx.has_active_drag());
        self.drag_target.borrow_mut().manual_folder = None;
        #[cfg(windows)]
        if self.hwnd.is_none() { self.hwnd = crate::window_hwnd(window); }
        self.window_material.sync(self.hwnd, window);
        self.ensure_soft_mica(cx);
        if self.interface_focus_pending {
            self.interface_focus_pending=false;
            if self.creating_folder { window.focus(&self.folder_input.focus_handle(cx),cx); }
            else { window.focus(&self.focus_handle,cx); }
        }
        let tab_counts=self.browser.groups.iter().map(|g|(g.id,g.tabs.len())).collect::<Vec<_>>();
        if self.motion.tab_reorder.invalidate_changed_counts(&tab_counts) {cx.stop_active_drag(window);}
        self.validate_marquee(cx);
        self.motion.progress(self.transfers.fraction);
        let edge_moving = self.edge_scroll_frame(cx);
        if self.motion.wants_frame(self.transfers.fraction) || self.spring_filling() || edge_moving { window.request_animation_frame(); }
        // A tab change may remove the address editor before it receives Blur.
        if self.address_editing.is_none() && self.address_input.focus_handle(cx).is_focused(window) {
            window.focus(&self.focus_handle,cx);
        }
        if self.clear_filter {
            if self.search_input.focus_handle(cx).is_focused(window) {
                window.focus(&self.focus_handle, cx);
            }
            self.clear_filter = false;
            self.filter.clear();
            self.search.query.clear();
            self.search_input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.ensure_live_watch(cx);
        self.reconcile_folder_sizes(cx);
        // Do not compete with the search walk for I/O while showing results.
        if !self.search.active {
            self.load_visible_directories(cx);
            self.request_icons(window.scale_factor(), cx);
        }
        self.restore_navigation_view();
        self.finish_search_reveal(cx);
        self.load_selected_details(cx);
        self.prepare_inspector_preview(window,cx);
        self.load_feed(cx);
        if self.select_first_when_loaded && self.selected.is_none() {
            let folder = self.pane_path(self.active_side());
            if let Some((listing, indices)) = self.folder_view(self.browser.active, &folder) {
                self.select_first_when_loaded = false;
                if let Some(&first) = indices.first() {
                    self.selected = Some(listing.entries[first].path.clone());
                }
            }
        } else if self.selected.is_some() {
            self.select_first_when_loaded = false;
        }

        let window_width=window.viewport_size().width/px(1.);

        let desired=if self.motion.layout.inspector_width>0. {self.motion.layout.inspector_width}else{300.};

        let viewport=(window_width as u32,(window.viewport_size().height/px(1.)) as u32);
        let resizing=self.motion.layout.drag.is_some();
        let window_changed=self.motion.layout.window_changed(viewport);
        let instant=!crate::theme::animations() || window_changed || resizing || self.file_drag || self.renaming.is_some() || self.marquee.is_some();
        // An actionable range must show every mark on the first frame, even
        // when Shift or Ctrl+A interrupted a single-selection transition.
        if instant || !self.marked.is_empty() { self.motion.cancel_plate(); }
        let (sidebar_width,sidebar_moving)=self.motion.layout.sidebar.bounded(if self.show_sidebar {SIDEBAR_WIDTH}else{0.},SIDEBAR_WIDTH,
            instant || !self.motion.layout.sidebar_initialized,std::time::Instant::now(),180);
        self.motion.layout.sidebar_initialized=true;
        if sidebar_moving {window.request_animation_frame();}
        let available=(window_width-sidebar_width-240.).max(0.);
        let desired=desired.min(available);
        let inspector_visible = self.inspector_visible();
        let (inspector_width,panel_moving)=self.motion.layout.inspector.bounded(if inspector_visible {desired}else{0.},available,instant,
            std::time::Instant::now(),160);
        if panel_moving {window.request_animation_frame();}
        let pane_width=(window_width-sidebar_width-inspector_width).max(240.);
        self.pane_width=pane_width/self.browser.groups.len() as f32;
        let tips_enabled = !self.search.active && self.renaming.is_none() && !self.file_drag && self.marquee.is_none()
            && self.column_resize.is_none() && self.motion.layout.drag.is_none()
            && self.address_editing.is_none() && self.context_menu.is_none()
            && !self.motion.surfaces.menu.retained() && !self.interface_modal()
            && self.dialog_content().is_none() && self.quick_look.is_none()
            && self.transfers.pending.is_none() && self.bulk_rename.is_none()
            && self.bulk_rename_errors.is_empty() && !self.about_open
            && !self.updates.dialog && self.version_editing.is_none();
        self.name_tips.begin(tips_enabled, self.active_side(), self.browser.active_tab().id(), self.selected.as_deref());
        // Expansion is transient. Never serialize a one-leaf tree over a real workspace.
        if self.expanded_pane != Some(self.browser.active) || self.browser.groups.len() < 2
            || self.motion.layout.closing.is_some() {
            self.expanded_pane = None;
        }
        let body=if self.search.active {self.search_results(cx).into_any_element()} else if let Some(id) = self.expanded_pane {
            self.pane_bounds.retain(|group, _| *group == id);
            self.layout_view(&Node::Leaf(id), viewport, true, cx)
        } else {
            self.layout_view(&self.browser.root.clone(),viewport,instant,cx)
        };
        let mut panels=div().id("workspace-panels").size_full().flex().min_w_0().min_h_0()
            .child(div().id("workspace-body").flex_1().min_w_0().min_h_0().overflow_hidden()
                .child(body));
        if inspector_visible || panel_moving {
            let opacity=if desired>0. {(inspector_width/desired).clamp(0.,1.)}else{1.};
            let inspector=self.inspector(desired,cx);
            panels=panels.child(chrome_control("inspector-shell").relative().w(px(inspector_width)).flex_none().h_full().overflow_hidden()
                .child(div().w(px(desired)).h_full().opacity(opacity).child(inspector))
                .when(inspector_visible,|shell|shell.child(div().id("inspector-resize").absolute().left_0().top_0().bottom_0().w(px(6.)).cursor_col_resize()
                    .group("resize-handle").child(resize_mark(true, matches!(&self.motion.layout.drag, Some(crate::layout_motion::Drag::Inspector { .. }))))
                    .on_mouse_down(MouseButton::Left,cx.listener(move|this,event:&MouseDownEvent,_,cx|{
                        cx.stop_propagation();if this.interface_modal() || !this.inspector_visible(){return;}
                        this.motion.layout.drag=Some(crate::layout_motion::Drag::Inspector{start:event.position.x/px(1.),width:desired});
                    }))))
                .when(!inspector_visible,|shell|shell.child(crate::popup_motion::shield())));
        }

        // Something that learnt only while drawing that it moves (the tab
        // line) asks here for the next frame.
        let late = self.motion.late_frame.clone();
        let late_frame = gpui::canvas(move |_, window, _| { if late.replace(false) { window.request_animation_frame(); } }, |_, _, _, _| {})
            .absolute().size_0();
        // Paint and keyboard routing must switch on the exact same frame,
        // including the first frame after Esc with motion disabled.
        self.follow_quick_look(cx);
        self.prepare_quick_look(window,cx);
        self.prepare_pdf_text(cx);
        let preview_frame = if let Some(look) = self.quick_look.as_mut() {
            let (shell,content,loading,active,finished) = look.sample(std::time::Instant::now(),crate::theme::animations());
            if active { window.request_animation_frame(); }
            if finished { self.quick_look = None; None } else { Some((shell,content,loading)) }
        } else { None };
        // Escape is handled as a raw event here, not as a file-list binding.
        // Bound actions lose the repeat flag and would cancel the next job.
        let conflict_key = self.transfers.pending.as_ref().filter(|_|
            self.version_editing.is_none() && self.palette.is_none() && self.settings.is_none()
            && self.tour.is_none() && !self.updates.dialog && !self.about_open && self.comparison.is_none()
            && preview_frame.is_none() && self.bulk_rename.is_none() && self.bulk_rename_errors.is_empty()
        ).map(|prompt|prompt.id);
        let update_key = self.updates.dialog
            && !matches!(self.updates.phase, crate::updates::Phase::Idle | crate::updates::Phase::Checking)
            && self.version_editing.is_none() && self.palette.is_none()
            && self.settings.is_none() && self.tour.is_none();
        if (conflict_key.is_some() || update_key) && !self.focus_handle.is_focused(window) {
            window.focus(&self.focus_handle,cx);
        }
        let mut root = div().relative().size_full().flex().flex_col().bg(self.window_material.chrome_bg())
            .children(self.window_material.soft_mica_layer(window, cx))
            .child(late_frame)
            .text_color(rgb(TEXT)).text_size(px(ui::BODY_TEXT))
            // GPUI resolves bound actions before raw key listeners. While a
            // menu owns the keyboard, Home/End, arrows, Enter and Escape
            // must reach cascade_key without invoking the file-list actions.
            .key_context(if self.version_editing.is_some() { "PapkaVersionRules" }
                else if conflict_key.is_some() { "PapkaConflict" }
                else if update_key { "PapkaUpdate" }
                else if self.confirm_recycle.is_some() && self.close_error.is_none() { "PapkaDelete" }
                else if self.project_to_delete.is_some() { "PapkaDeleteProject" }
                else if self.saving_workspace || self.creating_folder || self.renaming.is_some() { "PapkaNameDialog" }
                else if self.context_menu.is_some() { "PapkaMenu" }
                else if preview_frame.is_some() { "PapkaPreview" } else { "Filemanager" })
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                if event.button != MouseButton::Left || event.click_count != 2 { this.blank_click = None; }
                this.smooth.clear();
                for group in this.browser.leaves() {
                    if this.motion.interrupt_navigation(group) { cx.notify(); }
                }
            }))
            .capture_key_down(cx.listener(move |this,event:&gpui::KeyDownEvent,window,cx|{
                this.name_tips.clear();
                if let Some(id) = conflict_key {
                    if !event.is_held && event.keystroke.key == "escape" {
                        this.resolve_transfer(id,crate::ConflictChoice::Cancel,cx);
                    } else if !event.keystroke.modifiers.control && !event.keystroke.modifiers.alt {
                        if let Some(prompt) = this.transfers.pending.as_mut().filter(|p| p.id == id) {
                            match event.keystroke.key.as_str() {
                                "tab" if !event.is_held => { prompt.tab(event.keystroke.modifiers.shift); cx.notify(); }
                                "enter" | "space" if !event.is_held => {
                                    if let Some(choice) = prompt.focus { this.resolve_transfer(id, choice, cx); }
                                }
                                key => { if prompt.navigate(key) { cx.notify(); } }
                            }
                        }
                    }
                    cx.stop_propagation();
                    return;
                }
                if this.version_editing.as_ref().is_some_and(|e| e.focus != crate::version_rules::Focus::Input) {
                    if !event.is_held && !event.keystroke.modifiers.control && !event.keystroke.modifiers.alt {
                        match event.keystroke.key.as_str() {
                            "space" => this.version_rules_activate(true, window, cx),
                            "enter" => this.version_rules_activate(false, window, cx),
                            _ => {}
                        }
                    }
                    cx.stop_propagation();
                    return;
                }
                if update_key {
                    cx.stop_propagation();
                    return;
                }
                if (!event.keystroke.modifiers.control || event.keystroke.key.as_str()=="enter")
                    && !event.keystroke.modifiers.alt && !event.keystroke.modifiers.platform
                    && this.cascade_key(event.keystroke.key.as_str(), event.keystroke.key_char.as_deref(), event.keystroke.modifiers.control, window, cx) {
                    cx.stop_propagation();
                    return;
                }
                let held=&this.motion.surfaces;
                let closing=crate::popup_motion::blocks_input(&[
                    (this.version_editing.is_some(),held.versions.retained()),
                    (this.palette.is_some()||this.settings.is_some(),held.interface.closing||held.palette.is_some()||held.settings.is_some()),
                    (this.tour.is_some(),held.tour.retained()),
                    (this.updates.dialog,held.update.retained()),
                    (this.about_open,held.about.retained()),
                    (this.comparison.is_some(),held.comparison.retained()),
                    (this.quick_look.is_some(),false),
                    (this.bulk_rename.is_some()||!this.bulk_rename_errors.is_empty(),held.bulk.retained()),
                    (this.transfers.pending.is_some(),held.conflict.retained()),
                    (this.dialog_content().is_some(),held.prompt.retained()),
                    (this.context_menu.is_some(),held.menu.retained()),
                ]);
                let reopen=event.keystroke.modifiers.control && matches!(event.keystroke.key.as_str(),"k"|"p"|",");
                if closing && !reopen {cx.stop_propagation();}
            }))
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this,_: &keys::PaletteEnter,window,cx|this.palette_enter(window,cx)))
            .on_action(cx.listener(|this, _: &keys::ShortcutHelp, window, cx| {
                if !this.interface_modal() && this.focus_handle.is_focused(window) {
                    this.open_settings(window, cx);
                    if let Some(settings) = &mut this.settings { settings.page = 2; settings.help_only = true; }
                }
            }))
            .on_action(cx.listener(|this, _: &keys::NextSettingsPage, window, cx| this.change_settings_page(1,window,cx)))
            .on_action(cx.listener(|this, _: &keys::PreviousSettingsPage, window, cx| this.change_settings_page(2,window,cx)))
            .on_action(cx.listener(|this,_: &keys::SettingsToggle,_,cx|this.settings_toggle(cx)))
            .on_action(cx.listener(|this,_: &keys::SettingsApply,_,cx|this.apply_settings(cx)))
            .on_action(cx.listener(|this, _: &keys::VersionRulesTab, window, cx| this.version_rules_tab(false, window, cx)))
            .on_action(cx.listener(|this, _: &keys::VersionRulesTabPrev, window, cx| this.version_rules_tab(true, window, cx)))
            .on_action(cx.listener(|this, _: &keys::UpdateTab, _, cx| {
                if this.updates.dialog { this.updates.tab_focus(false); cx.notify(); }
            }))
            .on_action(cx.listener(|this, _: &keys::UpdateTabPrev, _, cx| {
                if this.updates.dialog { this.updates.tab_focus(true); cx.notify(); }
            }))
            .on_action(cx.listener(|this, _: &keys::UpdateAccept, _, cx| {
                if this.updates.dialog { this.activate_update_focus(cx); }
            }))
            .on_drag_move::<TabDrag>(cx.listener(|this,event: &gpui::DragMoveEvent<TabDrag>,_,cx| {
                this.file_drag = false;
                this.manual_drag.pointer = None;
                if this.motion.tab_reorder.target.is_some_and(|target|this.tab_scroll.get(&target.to).is_none_or(|scroll|!scroll.bounds().contains(&event.event.position))) {
                    if this.motion.tab_reorder.clear() {cx.notify();}
                }
                if !this.pane_bounds.values().any(|bounds|bounds.contains(&event.event.position)) && this.dock_hover.take().is_some() {cx.notify();}
            }))
            // Leaving the window hands the files to Windows for other programs.
            // Ctrl or Shift pressed mid-drag: the word on the files changes at once.
            .on_modifiers_changed(cx.listener(|this,_: &gpui::ModifiersChangedEvent,window,cx| {
                if this.dragging_files(cx) {
                    let modifiers=window.modifiers();
                    this.manual_drag.transfer_modifier=modifiers.control || modifiers.shift;
                    window.refresh();
                }
            }))
            .on_drag_move::<ExternalPaths>(cx.listener(|this,_: &gpui::DragMoveEvent<ExternalPaths>,_,_| {
                this.file_drag = true;
                this.drag_paths = Default::default();
                this.manual_drag.pointer = None;
            }))
            .on_drag_move::<FileDragInfo>(cx.listener(|this,event: &gpui::DragMoveEvent<FileDragInfo>,window,cx| {
                this.file_drag = true;
                let paths = &event.drag(cx).paths;
                this.drag_paths = paths.clone();
                let modifiers=window.modifiers();
                this.manual_drag.transfer_modifier=modifiers.control || modifiers.shift;
                let pointer=event.drag(cx).source.clone().filter(|(_,folder)| this.manual_orders.enabled(folder))
                    .map(|source|crate::manual_drag::Pointer{source,position:event.event.position});
                if pointer!=this.manual_drag.pointer {this.manual_drag.pointer=pointer;cx.notify();}
                if outside_window(event.event.position, window) {
                    let paths = event.drag(cx).paths.to_vec();
                    this.manual_drag.pointer=None;
                    this.drag_out(paths, window, cx);
                }
            }))
            .on_mouse_move(cx.listener(|this,event: &gpui::MouseMoveEvent,window,cx| {
                if !event.dragging() && !this.interface_modal() && this.context_menu.is_none()
                    && this.browser.leaves().iter().any(|&id|this.miller(id)) {
                    this.name_tips.mouse();
                    window.refresh();
                }
                // Root runs after rows and columns: they have claimed the target.
                this.spring_settle();
                this.edge_scroll_settle();
                this.drag_target_settle();
                if let Some(drag) = this.right_drag.as_mut() {
                    if event.pressed_button == Some(MouseButton::Right) {
                        if drag.active && outside_window(event.position, window) {
                            let paths = drag.paths.to_vec();
                            this.drag_out(paths, window, cx);
                            return;
                        }
                        let moved = (event.position.x - drag.start.x).abs() + (event.position.y - drag.start.y).abs();
                        if !drag.active && moved > px(6.) { drag.active = true; }
                        if !drag.claimed { drag.target = None; }
                        drag.claimed = false;
                        if drag.active {
                            let feedback = drag.feedback.get_or_insert_with(|| crate::drag_feedback::Feedback::new(drag.paths.clone()));
                            feedback.hover(drag.target.clone().map(crate::DropAt::Folder).unwrap_or_default());
                            cx.notify();
                        }
                        return;
                    }
                }
                if let Some(drag)=&this.motion.layout.drag {
                    if !event.dragging() {this.motion.layout.drag=None;return;}
                    match drag {
                        crate::layout_motion::Drag::Inspector{start,width}=>{
                            this.motion.layout.inspector_width=(*width+*start-event.position.x/px(1.)).clamp(220.,520.);
                        }
                        crate::layout_motion::Drag::Split{path,axis,start,ratio,span}=>{
                            let at=if *axis==Axis::Horizontal{event.position.x/px(1.)}else{event.position.y/px(1.)};
                            this.browser.set_ratio(path,(*ratio+(at-*start)/span.max(1.)).clamp(0.15,0.85));
                        }
                    }
                    cx.notify();return;
                }
                if let Some((side, index, start, width)) = this.list_resize {
                    if !event.dragging() { this.finish_list_resize(); return; }
                    let mut widths = this.list_widths_for(side);
                    widths[index] = crate::layout::resize_list_column(width, (event.position.x - start) / px(1.));
                    this.pane_list_widths.insert(side, widths);
                    cx.notify();
                    return;
                }
                if this.column_resize.is_some() {
                    if !event.dragging() || this.interface_modal() {
                        this.column_resize = None;
                        return;
                    }
                    let resize = this.column_resize.as_mut().unwrap();
                    if this.browser.group(resize.group).is_none_or(|g|g.tabs[g.active_tab].id() != resize.tab) {
                        this.column_resize = None;
                        return;
                    }
                    resize.width = crate::layout::resize_columns(resize.start_width, (event.position.x - resize.start_x) / px(1.));
                    cx.notify();
                } else { this.move_marquee(event,cx); }
            }))
            .on_mouse_up(MouseButton::Left,cx.listener(|this,_,_,cx| {this.dock_hover=None;this.motion.tab_reorder.clear();this.clear_file_drag();this.motion.layout.drag=None;this.finish_column_resize();this.finish_list_resize();this.finish_marquee(cx);cx.notify();}))
            .on_mouse_up_out(MouseButton::Left,cx.listener(|this,_,_,cx| {this.dock_hover=None;this.motion.tab_reorder.clear();this.clear_file_drag();this.motion.layout.drag=None;this.finish_column_resize();this.finish_list_resize();this.finish_marquee(cx);cx.notify();}))
            .on_mouse_up(MouseButton::Right,cx.listener(|this,event: &gpui::MouseUpEvent,window,cx| {
                let Some(drag)=this.right_drag.take() else {return};
                this.clear_file_drag();
                if !drag.active {
                    if !this.focus_entry_menu(&drag, cx) { return; }
                    if event.modifiers.shift {
                        this.explorer_menu(drag.paths.to_vec(), true, window, cx);
                    } else {
                        this.open_menu(event.position, MenuTarget::Entry(drag.clicked), cx);
                    }
                } else if let Some(folder) = drag.target {
                    use crate::drag_feedback::{Action, release};
                    let decision = release(&drag.paths, &folder, event.modifiers, true);
                    if matches!(decision, Action::Choose | Action::Extract) {
                        this.open_menu(event.position, MenuTarget::Drop {
                            paths: drag.paths, folder, extract: decision == Action::Extract,
                        }, cx);
                    }
                }
                cx.notify();
            }))
            .on_mouse_up_out(MouseButton::Right,cx.listener(|this,_,_,cx| {this.right_drag=None;this.clear_file_drag();cx.notify();}))
            // Mouse Back/Forward buttons, as in Explorer: they act on the pane under the cursor.
            .on_mouse_down(MouseButton::Navigate(gpui::NavigationDirection::Back),cx.listener(|this,event: &MouseDownEvent,_,cx| this.mouse_history(event,false,cx)))
            .on_mouse_down(MouseButton::Navigate(gpui::NavigationDirection::Forward),cx.listener(|this,event: &MouseDownEvent,_,cx| this.mouse_history(event,true,cx)))
            .on_action(cx.listener(|this,_: &keys::OpenPalette,window,cx|this.open_palette(window,cx)))
            .on_action(cx.listener(|this,_: &keys::OpenSettings,window,cx|this.open_settings(window,cx)))
            .on_action(cx.listener(|this,_: &keys::OpenJump,window,cx|this.open_jump(window,cx)))
            .on_action(cx.listener(|this,_: &keys::LabelWork,_,cx| this.key_label(Some(Label::Work), cx)))
            .on_action(cx.listener(|this,_: &keys::LabelReview,_,cx| this.key_label(Some(Label::Review), cx)))
            .on_action(cx.listener(|this,_: &keys::LabelIssued,_,cx| this.key_label(Some(Label::Issued), cx)))
            .on_action(cx.listener(|this,_: &keys::LabelObsolete,_,cx| this.key_label(Some(Label::Obsolete), cx)))
            .on_action(cx.listener(|this,_: &keys::LabelImportant,_,cx| this.key_label(Some(Label::Important), cx)))
            .on_action(cx.listener(|this,_: &keys::LabelClear,_,cx| this.key_label(None, cx)))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_back(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_forward(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_up(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() { Self::key_new_tab(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() { Self::key_close_tab(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() { Self::key_next_tab(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() { Self::key_prev_tab(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() { Self::key_split(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() { Self::key_refresh(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_stage(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_find(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_address(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_rename(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_new_folder(this,event,window,cx); } }))
            // Only from the file list: a rename or a filter being typed
            // never sends files elsewhere.
            .on_action(cx.listener(|this,_: &keys::NewFile,window,cx| { if this.list_focused(window) { this.begin_new_file(window,cx); } }))
            .on_action(cx.listener(|this,_: &keys::CopyToOther,window,cx| { if this.list_focused(window) { this.transfer_to_other(true,cx); } }))
            .on_action(cx.listener(|this,_: &keys::MoveToOther,window,cx| { if this.list_focused(window) { this.transfer_to_other(false,cx); } }))
            .on_action(cx.listener(|this,_: &keys::Terminal,window,cx| { if this.list_focused(window) { this.open_terminal(false,cx); } }))
            .on_action(cx.listener(|this,_: &keys::TerminalAdmin,window,cx| { if this.list_focused(window) { this.open_terminal(true,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { Self::key_dismiss(this,event,window,cx); }))
            .on_action(cx.listener(|this,_:&keys::ToggleDeleteChoice,_,cx| {
                if let Some(crate::DeleteRequest::Confirm(pending)) = this.confirm_recycle.as_mut() {
                    pending.approve = !pending.approve;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this,_:&keys::AcceptDeleteChoice,window,cx| {
                if let Some(crate::DeleteRequest::Confirm(pending)) = &this.confirm_recycle {
                    if pending.approve { this.approve_delete(cx); }
                    else { this.key_dismiss(&keys::DismissOverlay,window,cx); }
                }
            }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.card_covers_list() || this.palette.is_some() || this.settings.is_some() { Self::key_select_next(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_filter_enter(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_filter_search(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.card_covers_list() || this.palette.is_some() || this.settings.is_some() { Self::key_select_prev(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_select_first(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_select_page_down(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_select_page_up(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_select_last(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.cancel_sync_approval(cx) && !this.interface_modal() && !this.card_covers_list() { Self::key_open(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_column_left(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_column_right(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_recycle(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() { Self::key_toggle_hidden(this,event,window,cx); } }))
            .on_action(cx.listener(|this,_: &keys::SplitRight,window,cx| {if !this.interface_modal() {this.split_group(this.browser.active,Edge::Right,None,window,cx);}}))
            .on_action(cx.listener(|this,_: &keys::SplitDown,window,cx| {if !this.interface_modal() {this.split_group(this.browser.active,Edge::Bottom,None,window,cx);}}))
            .on_action(cx.listener(|this,_: &keys::ClosePane,window,cx| this.layout_command(CommandId::ClosePane,window,cx)))
            .on_action(cx.listener(|this,_: &keys::ExpandPane,window,cx| this.layout_command(CommandId::ExpandPane,window,cx)))
            .on_action(cx.listener(|this,_: &keys::RestorePane,window,cx| this.layout_command(CommandId::RestorePane,window,cx)))
            .on_action(cx.listener(|this,_: &keys::BalancePanes,window,cx| this.layout_command(CommandId::BalancePanes,window,cx)))
            .on_action(cx.listener(|this,_: &keys::ReopenWindow,_,cx| {if !this.interface_modal() {this.reopen_window(cx);}}))
            .on_action(cx.listener(|this,_: &keys::ReturnToPin,_,cx| {if !this.interface_modal() {this.return_to_pin(this.browser.active,this.browser.active_group().active_tab,cx);}}))
            .on_action(cx.listener(|this,_: &keys::ReopenTab,_,cx| {if !this.interface_modal() {this.reopen_tab(cx);}}))
            .on_action(cx.listener(|this,_: &keys::PreviousPane,window,cx| {if !this.interface_modal() {this.cycle_pane(true,window,cx);}}))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() { Self::key_switch_pane(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() { Self::key_toggle_sidebar(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() { Self::key_toggle_inspector(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() { Self::key_view_list(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() { Self::key_view_columns(this,event,window,cx); } }))
            .on_action(cx.listener(|this,_: &keys::ViewThumbs,_,cx| { if !this.interface_modal() { this.set_view(false,true,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { if this.context_menu.is_some() { this.copy_menu_paths(window,cx); } else { Self::key_copy_path(this,event,window,cx); } } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_select_all(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_clipboard_copy(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_clipboard_cut(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_clipboard_paste(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() { Self::key_undo(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_extend_next(this,event,window,cx); } }))
            .on_action(cx.listener(|this,event,window,cx| { if !this.interface_modal() && !this.card_covers_list() { Self::key_extend_prev(this,event,window,cx); } }))
            .on_action(cx.listener(|this,_: &keys::ExtendLeft,window,cx| this.extend_tile(-1,window,cx)))
            .on_action(cx.listener(|this,_: &keys::ExtendRight,window,cx| this.extend_tile(1,window,cx)))
            .on_action(cx.listener(|this,_: &keys::ExtendFirst,window,cx| this.extend_edge(false,window,cx)))
            .on_action(cx.listener(|this,_: &keys::ExtendLast,window,cx| this.extend_edge(true,window,cx)))
            .on_action(cx.listener(|this,_: &keys::ExtendPageDown,window,cx| this.extend_page(1,window,cx)))
            .on_action(cx.listener(|this,_: &keys::ExtendPageUp,window,cx| this.extend_page(-1,window,cx)))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                // Only when the file panes have focus, never inside inputs.
                let modifiers = event.keystroke.modifiers;
                if this.context_menu.is_some() || this.interface_modal() || !this.focus_handle.is_focused(window) || this.card_covers_list() {
                    return;
                }
                // Keep Ctrl+Shift+arrows out of the root keymap: text
                // fields use them for selection and must receive them.
                if modifiers.control && modifiers.shift && !modifiers.alt && !modifiers.platform {
                    let direction = match event.keystroke.key.as_str() {
                        "left" => Some(Edge::Left),
                        "right" => Some(Edge::Right),
                        "up" => Some(Edge::Top),
                        "down" => Some(Edge::Bottom),
                        _ => None,
                    };
                    if let Some(edge) = direction {
                        this.directional_pane(edge,window,cx);
                        cx.stop_propagation();
                        return;
                    }
                }
                if modifiers.control || modifiers.alt || modifiers.platform { return; }
                if event.keystroke.key == "space" {
                    // Toggle once per press, not once per OS repeat.
                    if !event.is_held {
                        if modifiers.shift { this.measure_selection(cx); }
                        else { this.toggle_quick_look(cx); }
                    }
                    cx.stop_propagation();
                    return;
                }
                if let Some(text) = event.keystroke.key_char.as_deref()
                    .filter(|t| t.chars().count() == 1 && t.chars().all(|c| !c.is_control() && c != ' '))
                {
                    this.type_to_filter(text, window, cx);
                    cx.stop_propagation();
                }
            }))
            // Atlas: the sidebar runs the full height; tabs, navigation,
            // panes and the bottom bar sit to its right.
            .child(div().flex_1().min_h_0().w_full().flex()
                .when(self.show_sidebar || sidebar_moving, |row| row.child(
                    div().id("sidebar-shell").relative().w(px(sidebar_width)).flex_none().h_full().overflow_hidden()
                        .child(self.sidebar(cx))
                        .when(!self.show_sidebar,|shell|shell.child(crate::popup_motion::shield()))))
                .child(div().flex_1().min_w_0().h_full().flex().flex_col()
                    .child(self.title_bar(window,cx))
                        .child(div().flex_1().min_h_0().overflow_hidden().child(panels))
                    .child(self.status_bar((window_width-sidebar_width).max(0.),edge_moving,cx))));
        // Only actual measured, visible filename cells participate. The
        // overlay has no input handlers or occlusion, and is below menus.
        if let Some(tip) = self.name_tips.tip(window) {
            root = root.child(deferred(anchored().position(gpui::point(px(tip.x),px(tip.y)))
                .snap_to_window_with_margin(px(8.)).child(
                    div().w(px(tip.width)).px_2().py_1().rounded(px(ui::PANEL_RADIUS))
                        .bg(rgb(RAISED)).border_1().border_color(rgb(BORDER_STRONG)).shadow(overlay_shadow(false))
                        .text_color(rgb(TEXT)).text_size(px(ui::BODY_TEXT)).opacity(tip.alpha)
                        .child(tip.name))).with_priority(1));
        }
        let tips = self.name_tips.clone();
        root = root.child(gpui::canvas(move |_, window, _| tips.finish(window), |_, _, _, _| {}).absolute().size_0());
        let now=std::time::Instant::now();let animate=crate::theme::animations();
        // Background jobs remain visible below every modal and context menu.
        let transfer=self.transfer_panel_presentation(self.motion.surfaces.transfer.last());
        if let Some((state,phase))=self.motion.surfaces.transfer.sample(transfer,now,animate) {
            if phase.active {window.request_animation_frame();}root=root.child(self.transfer_panel(&state,phase,cx));
        }
        if self.context_menu.is_none() && (self.palette.is_some() || self.settings.is_some() || self.dialog_content().is_some() || self.tour.is_some() || self.comparison.is_some() || self.about_open || self.bulk_rename.is_some() || !self.bulk_rename_errors.is_empty() || self.transfers.pending.is_some() || self.updates.dialog || self.version_editing.is_some()) {
            self.motion.surfaces.menu=Default::default();
        }
        if let Some((menu,phase))=self.motion.surfaces.menu.sample_identity(self.context_menu.clone().map(|menu|(menu.serial,menu)),now,animate) {
            if phase.active {window.request_animation_frame();}
            root=root.child(self.context_menu_view(&menu,phase,window,cx));
        }
        let prompt=self.dialog_content();
        if let Some((state,phase))=self.motion.surfaces.prompt.sample(prompt,now,animate) {
            if phase.active {window.request_animation_frame();}
            root=root.child(self.dialog(&state,phase,window,cx));
        }
        let conflict=self.conflict_content();
        if let Some((state,phase))=self.motion.surfaces.conflict.sample_identity(conflict.map(|state| (state.id,state)),now,animate) {
            if phase.active {window.request_animation_frame();}root=root.child(self.conflict_dialog(&state,phase,window,cx));
        }
        let bulk=(self.bulk_rename.is_some() || !self.bulk_rename_errors.is_empty()).then(||crate::popup_motion::Bulk{
            preview:self.bulk_rename.as_ref().and_then(|s|s.preview.clone()),loading:self.bulk_rename.as_ref().is_some_and(|s|s.loading),
            error:self.bulk_rename.as_ref().and_then(|s|s.error.clone()),errors:self.bulk_rename_errors.clone(),
        });
        if let Some((state,phase))=self.motion.surfaces.bulk.sample(bulk,now,animate) {
            if phase.active {window.request_animation_frame();}root=root.child(self.bulk_rename_dialog(&state,phase,window,cx));
        }
        if let Some(rect)=self.marquee_rectangle() {root=root.child(rect);}
        if let Some(feedback) = self.right_drag.as_ref().and_then(|drag| drag.feedback.as_ref()) {
            root = root.child(feedback.badge(window, true, None, 1.));
        }
        if let Some((shell,content,loading)) = preview_frame {
            root = root.child(self.quick_look_view(shell,content,loading,window_width,cx));
        }
        if let Some((state,phase))=self.motion.surfaces.comparison.sample(self.comparison.clone(),now,animate) {
            if phase.active {window.request_animation_frame();}root=root.child(self.comparison_view(&state,phase,cx));
        }
        if let Some((_,phase))=self.motion.surfaces.about.sample(self.about_open.then_some(()),now,animate) {
            if phase.active {window.request_animation_frame();}
            root=root.child(self.about_panel(phase,cx));
        }
        let update=(self.updates.dialog && !matches!(self.updates.phase,crate::updates::Phase::Idle|crate::updates::Phase::Checking))
            .then(||crate::updates::UpdateDialogState{
                phase:self.updates.phase.clone(),
                focus:self.updates.dialog_focus,
                has_page:self.updates.has_offered_page(),
            });
        if let Some((state,phase))=self.motion.surfaces.update.sample(update,now,animate) {
            if phase.active {window.request_animation_frame();}root=root.child(self.update_dialog(&state,phase,cx));
        }
        if let Some((step,phase))=self.motion.surfaces.tour.sample(self.tour,now,animate) {
            if phase.active {window.request_animation_frame();}root=root.child(self.tour_view(step,phase,window,cx));
        }
        let live_interface=self.palette.is_some() || self.settings.is_some();
        let replaced=self.about_open || self.tour.is_some() || self.comparison.is_some() || self.creating_folder || self.saving_workspace || self.project_to_delete.is_some() || self.confirm_recycle.is_some() || self.bulk_rename.is_some() || !self.bulk_rename_errors.is_empty() || self.transfers.pending.is_some() || self.updates.dialog;
        if live_interface || replaced {self.motion.surfaces.palette=None;self.motion.surfaces.settings=None;}
        if replaced && !live_interface {self.motion.surfaces.interface=Default::default();}
        if let Some(phase)=self.motion.surfaces.interface.sample(live_interface,now,animate) {
            if phase.active {window.request_animation_frame();}
            let palette=self.palette.as_ref().or(self.motion.surfaces.palette.as_ref());
            let settings=self.settings.as_ref().or(self.motion.surfaces.settings.as_ref());
            if let Some(overlay)=self.interface_overlay(palette,settings,phase,window,cx) {root=root.child(overlay);}
        } else {self.motion.surfaces.palette=None;self.motion.surfaces.settings=None;}
        if let Some((state,phase))=self.motion.surfaces.versions.sample(self.version_editing.clone(),now,animate) {
            if phase.active {window.request_animation_frame();}root=root.child(self.version_rules_dialog(&state,phase,cx));
        }
        // manual_display may create a return effect while building this frame.
        // Schedule after that creation, including a no-op drag with no reflow.
        if self.manual_drag.advance(std::time::Instant::now()) {window.request_animation_frame();}
        self.motion.lab.end(lab_start);
        root
    }
}

fn outside_window(position: Point<Pixels>, window: &Window) -> bool {
    let size = window.viewport_size();
    position.x < px(0.) || position.y < px(0.) || position.x >= size.width || position.y >= size.height
}

/// First-run workflows. F1 owns the shortcut reference.
const TOUR: &[(&str, &[(&str, &str)])] = &[
    ("НАВИГАЦИЯ", &[
        ("Колонки", "Выберите папку, чтобы увидеть её содержимое справа. Соседние колонки сохраняют путь к ней."),
        ("Панели", "Откройте источник и назначение рядом. Перед операцией проверьте, какая панель активна."),
    ]),
    ("ПЕРЕНОС ФАЙЛОВ", &[
        ("Перетаскивание", "На одном диске файлы перемещаются, между дисками — копируются."),
        ("Правая кнопка", "Перетащите файлы правой кнопкой, чтобы выбрать действие после отпускания."),
    ]),
    ("ПОИСК", &[
        ("В папке", "Начните вводить часть имени. Если файла нет в списке, продолжите поиск во вложенных папках."),
        ("Типы файлов", "Внизу окна выберите группу. Верните «Все типы», чтобы снять ограничение."),
    ]),
    ("СПРАВКА", &[("F1", "Открывает полный список сочетаний в настройках.")]),
];
