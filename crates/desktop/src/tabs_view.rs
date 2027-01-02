//! Window title bar, pane layout tree, tab strips, and breadcrumb navigation toolbar.

use std::path::{Path, PathBuf};

use filemanager_core::browser::{self, Entry};
use filemanager_core::interface::CommandId;
use filemanager_core::panes::{Axis, Node, tab_titles};
use gpui::{
    AnyElement, ClickEvent, Context, Div, ElementId, ExternalPaths, MouseButton, MouseDownEvent,
    SharedString, Stateful, Window, div, prelude::*, px,
};
use gpui_component::ElementExt;
use gpui_component::input::Input;
use gpui_component::tooltip::Tooltip;

use crate::menu_keyboard::MenuRow;
use crate::theme::*;
use crate::ui_tokens as ui;
use crate::view::{
    chrome_control, icon_button, item_overlays, landing_ghost, resize_mark, small_icon,
    spatial_ghost,
};
use crate::{ContextMenu, Explorer, FileDragInfo, FileDragPreview, GroupId, MenuTarget, TabDrag};

// GPUI retains a tooltip by element ID. Replacing a tab in the same slot
// or navigating without moving the mouse must invalidate the old path.
pub(crate) fn tab_identity(tab: &filemanager_core::panes::Tab) -> (gpui::ElementId, SharedString) {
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


impl Explorer {
    pub(crate) fn pane_tab_titles(&self, group: GroupId) -> Vec<String> {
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
                .when(!tab.pinned, |row|row.child(if loading {
                    crate::view::loading_indicator(small_icon("fm/loader.svg", ACCENT), ("tab-loader", tab.id()), std::time::Duration::from_millis(900))
                } else {
                    small_icon("fm/folder-fill.svg", if active && focused { FOLDER } else { TEXT_DIM }).into_any_element()
                }))
                .when(tab.pinned, |row| {
                    let away = tab.pin_path.as_ref().is_some_and(|p| p != &tab.pane.path);
                    row.child(div().id(("tab-home",tab.id())).flex_none().size(px(20.)).rounded_sm()
                        .flex().items_center().justify_center()
                        .child(if loading {
                            crate::view::loading_indicator(small_icon("fm/loader.svg", ACCENT), ("tab-loader", tab.id()), std::time::Duration::from_millis(900))
                        } else {
                            small_icon("fm/home.svg", if away {TEXT_MUTED} else {ACCENT}).into_any_element()
                        })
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
                .when(card_open && focused,|chip|chip.child(div().absolute().top_0().left(px(10.)).right(px(10.)).h(px(2.))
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
            .child({
                let overflow_left = scroll.offset().x < px(-1.);
                let overflow_right = scroll.max_offset().x > px(1.)
                    && -scroll.offset().x + px(1.) < scroll.max_offset().x;
                div().relative().flex_1().min_w_0().h_full().overflow_hidden()
                    .child(strip)
                    .when(overflow_left, |rail| rail.child(
                        div().absolute().left_0().top(px(4.)).bottom(px(4.)).w(px(2.))
                            .rounded_full().bg(accent_alpha(0x66))))
                    .when(overflow_right, |rail| rail.child(
                        div().absolute().right_0().top(px(4.)).bottom(px(4.)).w(px(2.))
                            .rounded_full().bg(accent_alpha(0x66))))
            })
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

    pub(crate) fn move_tab_to(&mut self, drag: &TabDrag, group: GroupId, index: usize, cx: &mut Context<Self>) {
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

    pub(crate) fn layout_view(&mut self, node: &Node, viewport:(u32,u32), instant:bool, cx: &mut Context<Self>) -> AnyElement {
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


    /// Window strip above the panes: it drags the window and holds the
    /// system buttons; each pane has its own tab strip.
    pub(crate) fn title_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                    .child(crate::view::kbd_chip("F11"))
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
            .when(controls, |bar|bar
                .child(div().w(px(1.)).h(px(14.)).mx_1().bg(rgb(BORDER_STRONG)))
                .child(icon_button("window-minimize","fm/window-minimize.svg","Свернуть",false,true)
                    .on_click(|_,window,_|window.minimize_window()))
                .child(icon_button("window-maximize","fm/window-maximize.svg","Развернуть / восстановить",false,true)
                    .when(cfg!(target_os="windows"), |button|button.window_control_area(gpui::WindowControlArea::Max))
                    .on_click(|_,window,_| {if !cfg!(target_os="windows") {window.zoom_window();}}))
                .child(div().id("window-close").group("window-close").relative().overflow_hidden().flex_none()
                    .size(px(ui::TOOLBAR_BUTTON_SIZE)).rounded(px(ui::CONTROL_RADIUS))
                    .flex().items_center().justify_center().cursor_pointer()
                    .hover(|s| s.bg(rgb(DANGER_FILL))).active(|s| s.bg(rgb(DANGER_HOVER)))
                    .child(crate::view::icon("fm/x.svg", TEXT_MUTED).group_hover("window-close", |s| s.text_color(rgb(SELECTION_TEXT))))
                    .tooltip(|window, cx| Tooltip::new("Закрыть окно").build(window, cx))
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
            .bg(rgb(PANEL)).border_1().border_color(rgb(BORDER))
            .hover(|style| style.bg(rgb(HOVER)).border_color(rgb(BORDER_STRONG))).cursor_text()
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
                        |crumb| crumb.flex_none().min_w_0().max_w(px(current_width))
                            .font_weight(gpui::FontWeight::SEMIBOLD).bg(text_alpha(0x09)),
                        |crumb| crumb.min_w(px(ancestor_width.min(prefix))).max_w(px(crate::layout::BREADCRUMB_MAX)))
                    .truncate().px_1p5().py_0p5()
                    .rounded(px(ui::CONTROL_RADIUS)).cursor_pointer()
                    .text_color(rgb(if last { TEXT } else { TEXT_MUTED }))
                    .hover(|style| style.bg(rgb(PRESSED)).text_color(rgb(TEXT)))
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
        div().id(("crumb-next", index)).flex_none().size(px(18.)).rounded(px(ui::CONTROL_RADIUS)).flex().items_center().justify_center()
            .cursor_pointer().hover(|style| style.bg(rgb(PRESSED)))
            .when(open, |chevron| chevron.bg(rgb(ACCENT_SOFT)))
            .child(small_icon(if open { "fm/chevron-down.svg" } else { "fm/chevron-right.svg" }, if open { ACCENT } else { TEXT_DIM }))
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
    pub(crate) fn crumb_children(&self, menu: &ContextMenu, side: GroupId, parent: &Path, next: Option<&Path>, mut list: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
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
        let in_archive = filemanager_core::archive::is_inside(&pane.path)
            || filemanager_core::archive::split(&pane.path).is_some();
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
            .when(in_archive && nav.favorite, |bar| bar.child(
                div().id(("archive-readonly", side.0)).flex_none().h(px(22.)).px_2()
                    .flex().items_center().gap_1().rounded(px(ui::CONTROL_RADIUS))
                    .bg(color_alpha(KIND_ARCHIVE, 0x22)).border_1().border_color(color_alpha(KIND_ARCHIVE, 0x55))
                    .text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_MUTED))
                    .child(small_icon("fm/archive.svg", KIND_ARCHIVE))
                    .child("Только чтение")
                    .tooltip(|window, cx| Tooltip::new(crate::archives::READ_ONLY).build(window, cx))))
            .when(nav.favorite, |bar| bar.child(icon_button("favorite-current","fm/star.svg",
                if self.favorites.contains(&pane.path) {"Убрать из избранного"} else {"Добавить в избранное"},
                self.favorites.contains(&pane.path),true).h(px(metrics.control)).w(px(nav.button))
                .on_click(cx.listener(move |this,_,_,cx| {let path=this.pane_path(side);this.toggle_favorite(&path,cx);}))))
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use filemanager_core::sort::SortKey;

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

}
