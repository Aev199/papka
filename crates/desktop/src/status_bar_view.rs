//! Bottom status bar: item counts, filter controls, active transfer summary, and view toggles.

use filemanager_core::format::{format_size, items_label};
use gpui::{Context, MouseButton, MouseDownEvent, div, prelude::*, px, svg};
use gpui_component::Sizable;
use gpui_component::input::Input;
use gpui_component::tooltip::Tooltip;

use crate::theme::*;
use crate::ui_tokens as ui;
use crate::view::{bar_button, chrome_control, small_icon};
use crate::{Explorer, MenuTarget};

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

impl Explorer {
    pub(crate) fn status_bar(&mut self, width: f32, edge_moving: bool, cx: &mut Context<Self>) -> impl IntoElement {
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
            .when(filter_shown, |this| this.child(crate::disclosure_motion::fade_in(
                "quick-filter-fade".into(),
                self.filter_open_serial,
                chrome_control("filter-field").key_context("QuickFilter").flex_none().w(px(layout.input))
                    .tooltip({ let search = self.search_mode; move |window, cx| Tooltip::new(if search {
                        "Поиск в этой папке и во всех вложенных: Enter — найти, ↑ ↓ — выбор, Esc — закрыть."
                    } else {
                        "↑ ↓ — перейти к файлам, Enter — открыть, Shift+Enter — искать во вложенных папках, Esc — закрыть фильтр."
                    }).build(window, cx) })
                    .child(gpui::Styled::h(
                        Input::new(&self.search_input).xsmall().text_size(px(ui::SECONDARY_TEXT))
                            // Preserve the clear action and neighbouring controls.
                            // At 84px two icons scroll even a three-letter query.
                            .when(layout.input >= 100., |input| input.prefix(small_icon("fm/search.svg", TEXT_DIM)))
                            .cleanable(true),
                        px(ui::STATUS_BUTTON_SIZE),
                    ))
                    .into_any_element(),
            )))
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
                    .rounded(px(ui::CONTROL_RADIUS)).bg(rgb(ACCENT_SOFT)).border_1().border_color(accent_alpha(0x38)).text_color(rgb(TEXT))
                    .cursor_pointer().hover(|style| style.bg(rgb(PRESSED)))
                    .when(kind_caption > 0., |chip| chip.child(div().ml_1().max_w(px(kind_caption)).truncate().child(title.clone())))
                    .tooltip(move |window,cx| Tooltip::new(format!("Тип: {} · Показать файлы всех типов", title)).build(window,cx))
                    .on_click(cx.listener(|this, _, _, cx| this.set_kind_filter(None, cx)))
                    .child(chrome_control("kind-filter-clear").flex_none().size(px(ui::STATUS_BUTTON_SIZE)).rounded(px(ui::CONTROL_RADIUS)).flex().items_center().justify_center()
                        .cursor_pointer().hover(|style| style.bg(rgb(PRESSED)))
                        .tooltip(|window,cx| Tooltip::new("Снять фильтр по типу").build(window,cx))
                        .child(small_icon("fm/x.svg", ACCENT))
                        .on_click(cx.listener(|this, _, _, cx| { cx.stop_propagation(); this.set_kind_filter(None, cx); })))))
            .when_some(self.label_filter(self.browser.active).filter(|_| !card), |this, label| this.child(
                chrome_control("label-filter").flex_none().h(px(ui::STATUS_BUTTON_SIZE)).pl_1().flex().items_center()
                    .rounded(px(ui::CONTROL_RADIUS)).bg(rgb(ACCENT_SOFT)).border_1().border_color(accent_alpha(0x38)).text_color(rgb(TEXT))
                    .cursor_pointer().hover(|style| style.bg(rgb(PRESSED)))
                    .child(div().flex_none().size(px(8.)).rounded_full().bg(gpui::rgb(crate::labels::color(label))))
                    .when(label_caption > 0., |chip| chip.child(div().ml_1().max_w(px(label_caption)).truncate().child(label.name())))
                    .tooltip(move |window,cx| Tooltip::new(format!("Метка: {} · Снять фильтр по метке", label.name())).build(window,cx))
                    .on_click(cx.listener(|this, _, _, cx| this.set_label_filter(None, cx)))
                    .child(chrome_control("label-filter-clear").flex_none().size(px(ui::STATUS_BUTTON_SIZE)).rounded(px(ui::CONTROL_RADIUS)).flex().items_center().justify_center()
                        .cursor_pointer().hover(|style| style.bg(rgb(PRESSED)))
                        .child(small_icon("fm/x.svg", ACCENT))
                        .on_click(cx.listener(|this, _, _, cx| { cx.stop_propagation(); this.set_label_filter(None, cx); })))))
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
}

#[cfg(test)]
mod tests {
    use super::status_count;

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
