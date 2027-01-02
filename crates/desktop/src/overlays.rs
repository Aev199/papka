//! Overlay panels, Quick Look, folder comparison, tour, about, and modal dialogs.

use filemanager_core::browser;
use gpui::{
    AnyElement, Context, MouseButton, MouseDownEvent, ObjectFit, Window, div, img,
    prelude::*, px, uniform_list,
};
use gpui_component::ElementExt;
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement;
use gpui_component::tooltip::Tooltip;

use crate::Explorer;
use crate::keys;
use crate::theme::*;
use crate::ui_tokens as ui;
use crate::view::{ButtonKind, chrome_control, icon_button, small_icon, text_button};

impl Explorer {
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
    pub(crate) fn tour_view(&self, _step: usize, phase:crate::popup_motion::Phase, window:&Window, cx: &mut Context<Self>) -> AnyElement {
        let (card_width,card_height)=ui::dialog_geometry(window.viewport_size().width/px(1.),window.viewport_size().height/px(1.),520.,f32::MAX);
        let mut list = div().flex().flex_col().gap_3();
        for (heading, rows) in TOUR {
            let mut group = div().flex().flex_col()
                .child(div().pb_1().text_size(px(ui::CAPTION_TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(TEXT_DIM))
                    .child(*heading));
            for (keys, action) in *rows {
                let left = if *keys == "F1" {
                    div().w(px(130.)).flex_none().flex().items_start().child(crate::view::kbd_chip(*keys))
                } else {
                    div().w(px(130.)).flex_none().font_weight(gpui::FontWeight::MEDIUM).text_color(rgb(TEXT_MUTED)).child(*keys)
                };
                group = group.child(div().flex().items_start().gap_3().py(px(3.)).text_size(px(ui::BODY_TEXT)).line_height(px(18.))
                    .child(left)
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
            .child(div().pt_3().border_t_1().border_color(rgb(BORDER)).flex_none().flex().items_center().gap_2()
                .child(div().flex_1().min_w_0().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_DIM))
                    .child("Открыть снова: «?» вверху справа или Ctrl+K"))
                .child(text_button("tour-next", "Понятно", ButtonKind::Primary)
                    .on_click(cx.listener(|this,_,_,cx| this.close_tour(cx)))));
        crate::popup_motion::backdrop("tour-backdrop").flex().items_center().justify_center()
            .bg(modal_backdrop())
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_tour(cx)))
            .child(card.mt(px(6.*(1.-phase.alpha))))
            .opacity(phase.alpha).when(phase.closing,|view|view.child(crate::popup_motion::shield()))
            .into_any_element()
    }

    pub(crate) fn comparison_view(&self, comparison:&crate::compare::Comparison, phase:crate::popup_motion::Phase, window_width: f32, cx: &mut Context<Self>) -> AnyElement {
        use filemanager_core::folder_compare::Difference::*;
        let content = comparison.content;
        let side_w = if window_width < 880. { 128. } else { 170. };
        let (to_right, to_left) = (comparison.count(true), comparison.count(false));
        let body: AnyElement = match &comparison.rows {
            None if content.is_some() => div().p_4().child("Сверяем файлы побайтово… Esc — остановить").into_any_element(),
            Some(Ok(rows)) if content.is_some() && rows.is_empty() => div().p_4().text_color(rgb(SUCCESS))
                .child(if content.is_some_and(|s| s.equal > 0) { "Различий в структуре и содержимом файлов не найдено." }
                    else { "Структура совпадает. Файлов для сверки нет." }).into_any_element(),
            None => div().p_4().text_color(rgb(TEXT_DIM)).child(if comparison.preparing { "Готовим копирование… Esc — отменить" } else { "Сравниваем…" }).into_any_element(),
            Some(Err(error)) => div().p_4().text_color(rgb(DANGER)).child(format!("Сравнить не удалось: {error}")).into_any_element(),
            Some(Ok(rows)) if rows.is_empty() => div().p_4().text_color(rgb(SUCCESS)).child("По именам, размерам и датам различий нет. Допуск по времени — 2 с. Содержимое не проверялось.").into_any_element(),
            Some(Ok(rows)) => {
                // The plan covers all rows. Keep every one inspectable without
                // materializing thousands of GPUI children on every redraw.
                let rows = rows.clone();
                let list = uniform_list("comparison-rows",rows.len(),move |range,_,_| {
                    range.map(|index| {
                        let row = &rows[index];
                        let (mark, color, tip) = match row.difference {
                            OnlyLeft => (if content.is_some() { "•" } else { "→" }, ACCENT, "Только слева"),
                            OnlyRight => (if content.is_some() { "•" } else { "←" }, ACCENT, "Только справа"),
                            LeftNewer => ("→", SUCCESS, "Слева новее"),
                            RightNewer => ("←", SUCCESS, "Справа новее"),
                            SizeDiffers => ("≠", WARNING, "Разный размер"),
                            ContentDiffers => ("≠", WARNING, "Разные данные"),
                            Unchecked => ("?", DANGER, "Не проверено"),
                            TypeDiffers => ("≠", WARNING, "Файл и папка"),
                        };
                        let (left, right) = crate::compare::side_labels(row);
                        let path = row.relative.display().to_string();
                        let reason = row.note.as_deref().map(crate::messages::localize);
                        let path_tip = match &reason {
                            Some(why) => format!("{path}\n{why}"),
                            None => path.clone(),
                        };
                        let line = div().relative().h(px(24.)).flex().items_center().gap_2().px_2().text_size(px(ui::SECONDARY_TEXT));
                        #[cfg(all(test, target_os="linux"))]
                        let line = line.child(crate::layout_smoke::probe("comparison-row"))
                            .when(index == 0, |row| row.child(crate::layout_smoke::probe("comparison-first")))
                            .when(index + 1 == rows.len(), |row| row.child(crate::layout_smoke::probe("comparison-last")));
                        line.child(div().w(px(18.)).flex_none().text_color(rgb(color)).child(mark))
                            .child(div().id(("comparison-status",index)).w(px(110.)).flex_none().text_color(rgb(TEXT_DIM)).truncate().child(tip)
                                .when_some(reason, |cell, why| cell.tooltip(move |window,cx| Tooltip::new(why.clone()).build(window,cx))))
                            .child(div().id(("comparison-path",index)).flex_1().min_w_0().truncate().text_color(rgb(TEXT))
                                .child(path).tooltip(move |window,cx| Tooltip::new(path_tip.clone()).build(window,cx)))
                            .child(div().w(px(side_w)).flex_none().truncate().text_color(rgb(TEXT_MUTED)).child(left))
                            .child(div().w(px(side_w)).flex_none().truncate().text_color(rgb(TEXT_MUTED)).child(right))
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
        let footer = if let Some(stats) = content {
            footer.when(matches!(comparison.rows.as_ref(), Some(Ok(_))), |bar| bar.child(
                div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(if stats.unchecked > 0 { DANGER } else { TEXT_DIM }))
                    .child(format!("Пары файлов · совпало {} · различается {} · не проверено {}. Только чтение.",
                        stats.equal, stats.different, stats.unchecked))))
                .child(div().flex().flex_wrap().justify_end().gap_2()
                    .child(text_button("comparison-fast", "Быстрое сравнение", ButtonKind::Ghost)
                        .on_click(cx.listener(move |this,_,_,cx| this.rerun_comparison(request,cx))))
                    .child(text_button("comparison-close", "Закрыть", ButtonKind::Ghost)
                        .on_click(cx.listener(move |this,_,_,cx| this.close_comparison(request,cx)))))
        } else if let Some(approval) = comparison.approval {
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
                    .when(comparison.rows.is_some() && !comparison.preparing, |bar| bar.child(text_button("comparison-content", "Проверить содержимое", ButtonKind::Ghost)
                        .on_click(cx.listener(move |this,_,_,cx| this.verify_comparison(request,cx)))))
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
                .child(div().text_size(px(ui::DIALOG_TITLE_TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(if content.is_some() { "Проверка содержимого · только чтение" } else { "Сравнение папок" }))
                .child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED)).truncate().child(format!("Слева: {}", comparison.left.display())))
                .child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED)).truncate().child(format!("Справа: {}", comparison.right.display()))))
            .child(div().h(px(24.)).flex().items_center().gap_2().pl_2().pr(px(12. + 8.)).text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_DIM))
                .border_b_1().border_color(rgb(BORDER))
                .child(div().w(px(136.)).flex_none()).child(div().flex_1().min_w_0().child("Путь"))
                .child(div().w(px(side_w)).flex_none().child("Слева")).child(div().w(px(side_w)).flex_none().child("Справа")))
            .child(body)
            .child(footer);
        crate::popup_motion::backdrop("comparison-backdrop").flex().items_center().justify_center()
            .bg(modal_backdrop())
            .child(card.mt(px(6.*(1.-phase.alpha))))
            .opacity(phase.alpha).when(phase.closing,|view|view.child(crate::popup_motion::shield()))
            .into_any_element()
    }

    pub(crate) fn quick_look_view(&self, shell_alpha:f32, content_alpha:f32, loading:bool, window_width:f32, cx: &mut Context<Self>) -> AnyElement {
        use crate::quick_look::QuickContent;
        let Some(look) = self.quick_look.as_ref() else { return div().into_any_element(); };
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
            QuickContent::Loading => div().size_full().flex().items_center().justify_center().gap_2().text_color(rgb(TEXT_DIM))
                .child(crate::view::loading_indicator(crate::view::icon("fm/loader.svg", ACCENT), "quick-look-spinner", std::time::Duration::from_millis(900)))
                .child("Загрузка…").into_any_element(),
            QuickContent::Image(file) => zoomed(file,pose,false),
            QuickContent::Markdown(doc) => div().id(("quick-look-markdown", look.markdown_raw as usize))
                .size_full().overflow_y_scrollbar().p_4().child(doc.render(look.markdown_raw, &frame)).into_any_element(),
            QuickContent::Text(text) => {
                div().id("quick-look-text").size_full().overflow_y_scrollbar().p_3()
                    .font_family(if cfg!(target_os = "windows") { "Consolas" } else { "monospace" }).text_size(px(ui::SECONDARY_TEXT)).line_height(px(18.)).text_color(rgb(TEXT))
                    .child(frame.styled(text.text.clone(), text.styles(), '\n')).into_any_element()
            }
            QuickContent::Word(preview) => div().id("quick-look-word").size_full().overflow_y_scrollbar().p_4()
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
        let compact_pdf = matches!(look.content,QuickContent::Pdf { .. }) && window_width < 1120.;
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
                .when(look.zoomable() && (look.zoom - 1.).abs() > 0.01, |bar| bar.child(
                    text_button("quick-look-zoom", format!("{}%", (look.zoom * 100.).round() as i32), ButtonKind::Ghost)
                        .tooltip(|window, cx| Tooltip::new("Сбросить масштаб (100%)").build(window, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(look) = this.quick_look.as_mut() {
                                look.zoom = 1.;
                                look.pan = Default::default();
                                cx.notify();
                            }
                        }))))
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
            .when(look.closing(), |view| view.child(crate::popup_motion::shield()))
            .into_any_element()
    }

    /// A table in the quick look: columns as wide as their text (within
    /// bounds), first row as a header, scrolled both ways.
    fn quick_table(prepared: &crate::quick_look::PreparedTable, frame: &crate::preview_selection::Frame) -> AnyElement {
        if prepared.table.rows.is_empty() {
            return div().size_full().flex().items_center().justify_center()
                .child(chrome_control("quick-empty-sheet").relative().text_color(rgb(TEXT_MUTED)).child("Лист пуст"))
                .into_any_element();
        }
        let mut grid = div().flex().flex_col().w(px(prepared.total_width)).text_size(px(ui::SECONDARY_TEXT));
        for (index, clean_row) in prepared.clean_rows.iter().enumerate() {
            let header = index == 0;
            let mut line = div().flex().flex_none().h(px(24.)).border_b_1().border_color(rgb(BORDER))
                .when(header, |line| line.bg(rgb(PANEL)).font_weight(gpui::FontWeight::SEMIBOLD))
                .when(!header && index % 2 == 0, |line| line.bg(rgb(STRIPE)))
                .child(div().w(px(40.)).flex_none().px_1().flex().items_center().justify_end()
                    .text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_DIM)).border_r_1().border_color(rgb(BORDER))
                    .child((index + 1).to_string()));
            for (column, width) in prepared.widths.iter().enumerate() {
                let cell = clean_row.get(column).cloned().unwrap_or_default();
                line = line.child(div().w(px(*width)).flex_none().px_2().flex().items_center().truncate()
                    .border_r_1().border_color(rgb(BORDER)).text_color(rgb(TEXT)).child(frame.styled(cell, Vec::new(), if column == 0 { '\n' } else { '\t' })));
            }
            grid = grid.child(line);
        }
        div().id("quick-look-table").size_full().overflow_scroll().child(grid).into_any_element()
    }

    /// «О программе» under its titlebar button, as in SoilStiffness:
    /// a click elsewhere or Esc closes it.
    pub(crate) fn about_panel(&self, phase:crate::popup_motion::Phase, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let data = filemanager_core::path_utils::app_data_dir().display().to_string();
        let max_w = (window.viewport_size().width / px(1.) - 24.).max(200.);
        let max_h = (window.viewport_size().height / px(1.) - 48.).max(160.);
        let updating = matches!(self.updates.phase, crate::updates::Phase::Downloading { .. } | crate::updates::Phase::Checking);
        crate::popup_motion::backdrop("about-backdrop")
            .on_mouse_down(MouseButton::Left, cx.listener(|this,_,_,cx| {this.about_open=false;cx.notify();}))
            .child(div().id("about-panel").absolute().top(px(36.)).right(px(12.)).w(px(340.0_f32.min(max_w))).max_h(px(max_h)).overflow_y_scroll().p_4()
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
                .child(div().pt_2p5().border_t_1().border_color(rgb(BORDER)).flex().flex_wrap().gap_1()
                    .child(text_button("about-tour", "Основные приёмы", ButtonKind::Ghost)
                        .on_click(cx.listener(|this,_,_,cx| {this.about_open=false;this.open_tour(cx);})))
                    .child(text_button("about-update", if matches!(self.updates.phase, crate::updates::Phase::Checking) {"Проверяем…"} else {"Проверить обновления"}, ButtonKind::Ghost)
                        .on_click(cx.listener(|this,_,_,cx| this.check_updates(true,cx))))
                    .when(crate::updates::Updates::previous_exists() && !updating, |row| row.child(text_button("about-rollback", "Вернуть предыдущую версию", ButtonKind::Ghost)
                        .on_click(cx.listener(|this,_,_,cx| {this.about_open=false;this.rollback_update(cx);})))))
                .when_some(self.updates.note.clone(), |panel, note| panel.child(div().text_color(rgb(TEXT)).child(note))))
            .mt(px(-6.*(1.-phase.alpha)))
            .opacity(phase.alpha).when(phase.closing,|surface|surface.child(crate::popup_motion::shield()))
            .into_any_element()
    }

    // ------------------------------------------------------------ dialogs

    pub(crate) fn bulk_rename_dialog(&self, state:&crate::popup_motion::Bulk, phase:crate::popup_motion::Phase, window:&Window, cx: &mut Context<Self>) -> AnyElement {
        let (card_width,card_height)=ui::dialog_geometry(window.viewport_size().width/px(1.),window.viewport_size().height/px(1.),620.,560.);
        if !state.errors.is_empty() {
            let errors = state.errors.clone();
            let list = uniform_list("bulk-rename-errors", errors.len(), move |range, _, _| {
                range.map(|index| {
                    div().h(px(22.)).flex().items_center().truncate()
                        .text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT))
                        .child(errors[index].clone())
                }).collect::<Vec<_>>()
            }).track_scroll(&self.bulk_errors_scroll).flex_1().min_h_0().pr(px(12.));
            let rows = div().relative().min_h_0().flex_1().max_h(px(320.)).flex().flex_col().overflow_hidden()
                .child(list)
                .child(div().absolute().inset_0().child(gpui_component::scroll::Scrollbar::vertical(&self.bulk_errors_scroll)));
            return crate::popup_motion::backdrop("bulk-rename-result").flex().items_center().justify_center()
                .bg(modal_backdrop()).opacity(phase.alpha)
                .child(div().w(px(card_width)).max_h(px(card_height)).min_h_0().p_4().flex().flex_col().gap_3()
                    .rounded(px(ui::OVERLAY_RADIUS)).bg(rgb(RAISED)).border_1().border_color(rgb(BORDER_STRONG)).shadow(overlay_shadow(true))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(div().text_size(px(ui::DIALOG_TITLE_TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).child("Ошибки переименования группы"))
                    .child(rows)
                    .child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM))
                        .child("Завершённые действия можно отменить Ctrl+Z после закрытия этого списка."))
                    .child(div().pt_2().border_t_1().border_color(rgb(BORDER)).flex().justify_end()
                        .child(text_button("bulk-result-close", "Закрыть", ButtonKind::Ghost)
                            .on_click(cx.listener(|this, _, window, cx| this.key_dismiss(&keys::DismissOverlay, window, cx))))))
                .when(phase.closing,|view|view.child(crate::popup_motion::shield())).into_any_element();
        }
        let mut rows = div().min_h_0().flex_1().max_h(px(320.)).flex().flex_col().gap_2().p_2()
            .rounded(px(ui::CONTROL_RADIUS)).bg(rgb(SURFACE));
        if state.loading { rows = rows.child(div().flex_none().child("Проверка имён…")); }
        if let Some(error) = &state.error {
            rows = rows.child(chrome_control("bulk-template-problem").flex_none().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(DANGER))
                .child(crate::messages::bulk_rename_error(error)));
        }
        if let Some(preview) = &state.preview {
            if !preview.entries.is_empty() {
                let preview = std::sync::Arc::clone(preview);
                let has_errors = preview.entries.iter().any(|entry| entry.error.is_some());
                let row_h = if has_errors { 40. } else { 22. };
                let list = uniform_list("bulk-rename-rows", preview.entries.len(), move |range, _, _| {
                    range.map(|index| {
                        let entry = &preview.entries[index];
                        let mut row = div().h(px(row_h)).flex().flex_col().justify_center().gap_0p5().text_size(px(ui::SECONDARY_TEXT))
                            .child(div().truncate().child(format!("{} → {}", browser::display_name(&entry.source), browser::display_name(&entry.destination))));
                        if let Some(error) = &entry.error {
                            row = row.child(div().truncate().text_color(rgb(DANGER))
                                .child(format!("Ошибка: {}", crate::messages::bulk_rename_error(error))));
                        }
                        row
                    }).collect::<Vec<_>>()
                }).track_scroll(&self.bulk_rename_scroll).flex_1().min_h_0().pr(px(12.));
                rows = rows.child(div().relative().flex_1().min_h_0().flex().flex_col().overflow_hidden()
                    .child(list)
                    .child(div().absolute().inset_0().child(gpui_component::scroll::Scrollbar::vertical(&self.bulk_rename_scroll))));
            }
        }
        let reviewed = state.preview.as_ref().filter(|preview|
            !state.loading && !self.transfers.edit_busy() && preview.can_apply()
        );
        let mut buttons = div().pt_2().border_t_1().border_color(rgb(BORDER)).flex().justify_end().gap_2()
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
                .child(div().text_size(px(ui::DIALOG_TITLE_TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).child("Массовое переименование"))
                .child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED))
                    .child("Токены: {stem}, {lower}, {upper}, {ext}, {ext:lower}, {n}, {n:03}, {date}, {replace:а=б}."))
                .child(Input::new(&self.bulk_template_input))
                .child(rows)
                .child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM))
                    .child("Занятые имена и ошибки блокируют группу. Частичный успех можно отменить Ctrl+Z."))
                .child(buttons).mt(px(6.*(1.-phase.alpha))))
            .when(phase.closing,|view|view.child(crate::popup_motion::shield())).into_any_element()
    }

    pub(crate) fn conflict_content(&self)->Option<crate::popup_motion::Conflict> {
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

    pub(crate) fn conflict_dialog(&self,state:&crate::popup_motion::Conflict,phase:crate::popup_motion::Phase,window:&Window,cx:&mut Context<Self>)->AnyElement {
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

    pub(crate) fn dialog_content(&self)->Option<crate::popup_motion::Prompt> {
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

    pub(crate) fn dialog(&self,state:&crate::popup_motion::Prompt,phase:crate::popup_motion::Phase,window:&Window,cx:&mut Context<Self>)->AnyElement {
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
