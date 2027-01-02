//! Inspector sidebar panel: file/group details, previews, version stacks, labels, and history feed.

use std::path::{Path, PathBuf};

use filemanager_core::browser::{self, Entry};
use filemanager_core::format::{format_size, format_time, items_label};
use filemanager_core::labels::Label;
use gpui::{
    AnyElement, Context, Div, MouseButton, ObjectFit, SharedString, div, img, prelude::*, px,
};
use gpui_component::Sizable;
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement;
use gpui_component::tooltip::Tooltip;

use crate::Explorer;
use crate::theme::*;
use crate::ui_tokens as ui;
use crate::view::{ButtonKind, chrome_control, entry_icon, icon, icon_button, small_icon, text_button};

const LABEL_TARGET: f32 = 18.;

impl Explorer {
    pub(crate) fn inspector(&mut self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        // Keep the metadata aligned and reserve the clear target even before
        // a label is chosen. Do not shrink any of the hit targets.
        let rail = Label::ALL.len() as f32 * (LABEL_TARGET + 4.) + LABEL_TARGET;
        let card_chrome = 22.;
        let field = (width - 2. * 12. - card_chrome - 8. - rail).clamp(0., ui::INSPECTOR_LABEL_WIDTH);
        let caption = |name: &'static str| div().w(px(field)).flex_none().min_w_0().truncate().text_color(rgb(TEXT_MUTED)).child(name);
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
                        Some("undo_restoring_source") => Some("Этап: восстановление исходника"),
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
                        Some(other) => Some(crate::messages::cleanup_phase(other)),
                        None => None,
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
                    .children(destination.map(|text|div().text_color(rgb(TEXT_MUTED)).child(text)))
                    .children(crate::messages::check_both_paths(entry).then_some(
                        "Возможно частичное выполнение. Перед повтором проверьте обе папки."))
                    .child(div().flex().flex_wrap().gap_1().children(
                        crate::messages::journal_folders(entry).into_iter().map(|(label, folder)| {
                            text_button(SharedString::from(format!("journal-{recovery_id}-{label}")), label, ButtonKind::Ghost)
                                .on_click(cx.listener(move |this, _, _, cx| this.open_in_new_tab(&folder, cx)))
                        })));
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
                .child(div().flex().items_center().gap_2p5()
                    .child(div().size(px(32.)).flex_none().rounded(px(ui::PANEL_RADIUS))
                        .bg(accent_alpha(0x22)).border_1().border_color(accent_alpha(0x44))
                        .flex().items_center().justify_center().child(icon("fm/layers.svg", ACCENT)))
                    .child(div().flex_1().min_w_0().flex().flex_col().gap_0p5()
                        .child(div().text_size(px(ui::SECTION_TITLE_TEXT)).font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(format!("Выбрано: {}", self.marked.len())))
                        .child(div().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_MUTED)).child("Группа элементов"))))
                .child(div().flex().flex_col().gap_1p5().p_2p5()
                    .rounded(px(ui::PANEL_RADIUS)).bg(rgb(SURFACE)).border_1().border_color(rgb(BORDER))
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
            div().flex().items_center().gap_2p5()
                .child(div().size(px(32.)).flex_none().rounded(px(ui::PANEL_RADIUS))
                    .bg(color_alpha(tint, 0x22)).border_1().border_color(color_alpha(tint, 0x44))
                    .flex().items_center().justify_center()
                    .child(match selected_entry.as_ref().filter(|entry| !entry.is_directory).and_then(|entry| self.system_icon(&entry.path)) {
                        Some(image) => img(image).size(px(18.)).flex_none().into_any_element(),
                        None => icon(icon_path, tint).into_any_element(),
                    }))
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
                        let mut contents = div().flex().flex_col().gap_1().flex_none().p_2p5()
                            .rounded(px(ui::PANEL_RADIUS)).bg(rgb(SURFACE)).border_1().border_color(rgb(BORDER))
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
                                .min_w_0().h(px(26.)).px_1().rounded(px(ui::CONTROL_RADIUS)).cursor_pointer().hover(|s|s.bg(rgb(HOVER)))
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
                let mut props = div().flex().flex_col().gap_1p5().p_2p5()
                    .rounded(px(ui::PANEL_RADIUS)).bg(rgb(SURFACE)).border_1().border_color(rgb(BORDER));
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
                panel = panel.child(div().flex().flex_col().gap_1p5().p_2p5()
                    .rounded(px(ui::PANEL_RADIUS)).bg(rgb(SURFACE)).border_1().border_color(rgb(BORDER))
                    .child(property("Папка", current.display().to_string()))
                    .when_some(count, |this, count| this.child(property("Содержит", items_label(count)))));
            }
        }
        panel = panel.child(self.versions_section(cx));
        if self.selected.is_some() && self.feed.editing.is_none() {
            let open = self.inspector.show_changes;
            panel = panel.child(div().id("inspect-changes").flex().items_center().gap_1().h(px(28.)).px_1().rounded(px(ui::CONTROL_RADIUS)).cursor_pointer()
                .text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED))
                .hover(|s| s.bg(rgb(HOVER)).text_color(rgb(TEXT)))
                .child(crate::disclosure_motion::chevron("inspector-changes-turn".into(), open, small_icon("fm/chevron-right.svg", TEXT_MUTED)))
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
            .child(div().id("versions-toggle").h(px(28.)).px_1().rounded(px(ui::CONTROL_RADIUS)).flex().items_center().gap_1().cursor_pointer().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED))
                .hover(|s| s.bg(rgb(HOVER)).text_color(rgb(TEXT)))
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
                div().id(("version", index)).relative().h(px(24.)).px_2().rounded_sm().flex().items_center().gap_2()
                    .text_size(px(ui::SECONDARY_TEXT)).cursor_pointer()
                    .when(current, |row| row.bg(rgb(ACCENT_SOFT)).child(crate::view::focus_mark()))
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
                    .when(chosen, |chip| chip.bg(rgb(ACCENT_SOFT)).border_color(accent_alpha(0x66)).text_color(rgb(TEXT)))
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
        let mut list = div().id("feed-list").flex().flex_col();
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
                        .hover(|style| style.bg(rgb(PRESSED)))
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
                .when(!chosen, |dot| dot.hover(|s| s.bg(rgb(HOVER))))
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

}
