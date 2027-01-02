//! Clipboard copy/cut/paste, virtual OLE files, drag-and-drop, and Explorer shell menu launch.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use filemanager_core::browser;
use filemanager_core::clipboard;
use filemanager_core::operations::DropZone;
use gpui::{AppContext, Context, Window};

use crate::drag_feedback;
use crate::transfers::{self, Transfer};
use crate::Explorer;
#[cfg(windows)]
use crate::window_hwnd;

impl Explorer {
    /// Ctrl+C / Ctrl+X: the selection goes to the Windows clipboard, so it
    /// can be pasted here or in Explorer. Nothing on disk changes yet.
    pub(crate) fn clipboard_put(&mut self, cut: bool, cx: &mut Context<Self>) {
        if self.search.active && cut {
            self.status = "Для вырезания выберите «Показать в папке»".into();
            cx.notify();
            return;
        }
        let paths = self.copy_targets(cx);
        if paths.is_empty() {
            return;
        }
        if Self::any_in_archive(&paths) {
            // Nothing is cut out of an archive: it is copied.
            self.clipboard_from_archive(paths, cx);
            return;
        }
        let result = clipboard::write_revision(&paths, cut).map(|seq| {
            self.cut.show(seq, if cut { &paths } else { &[] });
        });
        let copied = result.is_ok() && !cut;
        self.status = match result {
            Ok(()) if cut => format!("Вырезано: {} · Ctrl+V вставить · Esc отменить", paths.len()),
            Ok(()) => format!("В буфере: {}", paths.len()),
            Err(error) => format!("Буфер обмена недоступен: {error}"),
        };
        self.clipboard_notice = self.clipboard_notice.wrapping_add(1);
        if copied {
            let notice = self.clipboard_notice;
            let message = self.status.clone();
            cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let _ = weak.update(cx, |this, cx| {
                    if this.clipboard_notice == notice && this.status == message {
                        this.status.clear();
                        cx.notify();
                    }
                });
            }).detach();
        }
        cx.notify();
    }

    /// Ctrl+V: files from the clipboard (ours or Explorer's) are copied, or
    /// moved after a cut, into the focused pane via the audited queue.
    pub(crate) fn clipboard_paste(&mut self, cx: &mut Context<Self>) {
        if self.search.active {
            self.status = "Для вставки откройте папку назначения".into();
            cx.notify();
            return;
        }
        let target=self.pane_path(self.active_side());
        if self.refuse_in_archive(&target,cx){return;}
        if self.paste_preparing.is_some() {
            self.status = "Подготовка вставки уже идёт · Esc отменить".into();
            cx.notify();
            return;
        }
        match filemanager_core::virtual_clipboard::capture() {
            Ok(Some(ticket))=>{self.paste_virtual_files(ticket,target,cx);return;}
            Ok(None)=>{},
            Err(error)=>{self.status=format!("Буфер обмена недоступен: {error}");cx.notify();return;}
        }
        let sequence = clipboard::sequence();
        if self.cut.busy(sequence) {
            self.status = "Вставка уже выполняется".into();
            cx.notify();
            return;
        }
        self.status = "Проверка файлов для вставки · Esc отменить".into();
        let request = self.paste_preparing.named((), &self.status);
        let worker = request.clone();
        cx.notify();
        let task = cx.background_spawn(async move {
            clipboard::read_files().map(|files| files.map(|files| {
                let zone = DropZone::prepare_paths(&files.paths, || worker.strong_count() == 0);
                (files, zone)
            }))
        });
        cx.spawn(async move |weak,cx| {
            let result = task.await;
            let _ = weak.update(cx, |this,cx| {
                if this.paste_preparing.finish(&request).is_none() { return; }
                cx.notify();
                if sequence != clipboard::sequence() {
                    this.status = "Буфер изменился. Повторите вставку".into();
                    return;
                }
                let (files,zone) = match result {
                    Ok(Some((files,Ok(zone)))) => (files,zone),
                    Err(error) => {
                        this.status = format!("Буфер обмена недоступен: {error}");
                        return;
                    }
                    Ok(other) => {
                        match filemanager_core::virtual_clipboard::capture_for_missing_paths() {
                            Ok(Some(ticket)) => this.paste_virtual_files(ticket,target,cx),
                            Err(e) => this.status = format!("Буфер обмена недоступен: {e}"),
                            Ok(None) => this.status = match other {
                                Some((_,Err((path,error)))) => format!("Нельзя перенести «{}»: {error}",browser::display_name(&path)),
                                _ => "В буфере обмена нет файлов".into(),
                            },
                        }
                        return;
                    }
                };
                let copy = !files.cut;
                let cut = files.cut.then(|| this.cut.begin(sequence,files.paths));
                this.request_transfer(Transfer { cut, zone, target, copy, keep_both: false, new_only: false,
                    reviewed: Vec::new(), restore_failed: false, import:None }, cx);
            });
        }).detach();
    }

    pub(crate) fn preparation_notice(&self) -> Option<transfers::Notice> {
        [self.paste_preparing.notice(), self.stage_preparing.notice(), self.retry_preparing.notice(), self.transfers.checking.notice()]
            .into_iter().flatten().chain(self.drop_preparing.iter().filter_map(|p|p.notice()))
            .max_by_key(|n|n.order)
    }

    pub(crate) fn cancel_preparation(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(visible) = self.preparation_notice() else { return false; };
        let ticket = &visible.ticket;
        if self.paste_preparing.finish(ticket).is_some() {
            self.status = "Вставка отменена".into();
        } else if self.stage_preparing.finish(ticket).is_some() {
            self.status = "Добавление отменено".into();
        } else if self.retry_preparing.finish(ticket).is_some() {
            self.status = "Повтор отменён. Ошибки сохранены в отчёте".into();
        } else if let Some(i) = self.drop_preparing.iter().position(|p|p.ticket().is_some_and(|t|t.ptr_eq(ticket))) {
            self.drop_preparing.swap_remove(i);
            self.status = "Перетаскивание отменено".into();
        } else if let Some(transfer) = self.transfers.checking.finish(ticket) {
            if transfer.restore_failed { self.zone.restore(transfer.zone); }
            self.transfers.skipped_note = None;
            self.status = "Перенос отменён".into();
            self.start_queued(cx);
        } else { return false; }
        cx.notify();
        true
    }

    pub(crate) fn paste_virtual_files(&mut self,ticket:filemanager_core::virtual_clipboard::Ticket,target:PathBuf,cx:&mut Context<Self>) {
        self.status="Получение файлов из RDP · Esc отменить".into();
        let request = self.paste_preparing.named((), &self.status);
        let worker = request.clone();
        let owner=self.hwnd;
        let task=cx.background_spawn(async move {
            let staged = Arc::new(ticket.materialize(owner)?);
            let zone = DropZone::prepare_paths(staged.paths(), || worker.strong_count() == 0).map_err(|(_,error)| error)?;
            Ok::<_,std::io::Error>((staged, zone))
        });
        cx.spawn(async move|weak,cx|{
            let result=task.await;
            let _=weak.update(cx,|this,cx|{
                if this.paste_preparing.finish(&request).is_none() { return; }
                match result {
                    Ok((staged,zone)) => this.request_transfer(Transfer{cut: None, zone,target,copy:true,keep_both: false, new_only: false,reviewed:Vec::new(),
                        restore_failed:false,import:Some(staged)},cx),
                    Err(error)=>{this.status=format!("Не удалось получить файлы из буфера Windows: {error}");cx.notify();}
                }
            });
        }).detach();
        cx.notify();
    }

    /// Files dropped on a folder: copied, or moved when `copy` is false.
    /// A left-button drop inside the app, decided like Explorer: Ctrl copies,
    /// Shift moves, otherwise moves within one volume and copies across.
    /// Hands dragged files to Windows once the cursor leaves the window, so
    /// they can be dropped into Explorer or any program that takes files.
    /// The window lost the focus with files still held by the mouse: they
    /// go on as a Windows drag, to be dropped in the other program.
    pub(crate) fn drag_out_on_deactivate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(windows)]
        {
            if self.dragging_out { return; }
            if self.file_drag && cx.has_active_drag() && !self.drag_paths.is_empty()
                && filemanager_core::shell_drag::mouse_button_down(false) {
                let paths = self.drag_paths.to_vec();
                self.drag_out(paths, window, cx);
            } else if let Some(paths) = self.right_drag.as_ref().filter(|drag| drag.active).map(|drag| drag.paths.clone()) {
                if filemanager_core::shell_drag::mouse_button_down(true) { self.drag_out(paths.to_vec(), window, cx); }
            }
        }
        #[cfg(not(windows))]
        let _ = (window, cx);
    }

    // GPUI consumes MouseUp on a successful drop. That prevents our root
    // listener from resetting file_drag; a stale flag then suppresses name
    // tips, selection repair and the next sort/rename transition. Right drag
    // has its own lifetime outside GPUI's drag state.
    pub(crate) fn reconcile_file_drag(&mut self, active: bool) {
        if active || !self.file_drag || self.right_drag.is_some() { return; }
        self.clear_file_drag();
    }

    pub(crate) fn clear_file_drag(&mut self) {
        self.file_drag = false;
        self.drag_paths = Default::default();
        self.manual_drag.pointer = None;
        self.manual_drag.transfer_modifier = false;
        self.spring = None;
        self.edge_scroll = Default::default();
        *self.drag_target.borrow_mut() = Default::default();
    }

    pub(crate) fn drag_out(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if Self::any_in_archive(&paths) {
            if !self.dragging_out {
                self.status = "Из архива перетаскивайте в папку внутри Papka или копируйте Ctrl+C → Ctrl+V".into();
                cx.notify();
            }
            return;
        }
        #[cfg(windows)]
        {
            if self.dragging_out || paths.is_empty() { return; }
            let Some(hwnd) = window_hwnd(window) else { return };
            cx.stop_active_drag(window);
            self.clear_file_drag();
            self.right_drag = None;
            self.dragging_out = true;
            cx.notify();
            // The system drag runs its own message loop: start it from the
            // executor, outside this event handler.
            cx.spawn(async move |this, cx| {
                let result = filemanager_core::shell_drag::drag_out(hwnd, &paths);
                let _ = this.update(cx, |this, cx| {
                    this.dragging_out = false;
                    if let Err(error) = result { this.status = format!("Не удалось перетащить: {error}"); }
                    cx.notify();
                });
            }).detach();
        }
        #[cfg(not(windows))]
        let _ = (paths, window, cx);
    }

    /// The Explorer context menu for `paths`, with "Open with", "Send to"
    /// and the handlers installed on this computer. `extended` adds the
    /// Shift+right-click verbs. Commands run by Windows, past the journal.
    pub(crate) fn explorer_menu(&mut self, paths: Vec<PathBuf>, extended: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.explorer_menu_for(paths, None, extended, window, cx);
    }

    /// The Explorer menu of a folder's empty space ("New", "Paste", …).
    pub(crate) fn explorer_folder_menu(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.explorer_menu_for(vec![folder.clone()], Some(folder), true, window, cx);
    }

    pub(crate) fn explorer_menu_for(&mut self, paths: Vec<PathBuf>, background: Option<PathBuf>, extended: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.context_menu = None;
        self.right_drag = None;
        cx.notify();
        if Self::any_in_archive(&paths) {
            self.status = "Внутри архива меню Проводника нет: извлеките файлы".into();
            return;
        }
        #[cfg(windows)]
        {
            if self.shell_menu_open {
                self.status = "Системное меню Проводника уже открыто".into();
                return;
            }
            let Some(hwnd) = window_hwnd(window) else { return };
            if paths.is_empty() { return; }
            self.shell_menu_open = true;
            // The menu runs its own message loop: start it from the executor.
            cx.spawn(async move |this, cx| {
                let result = match &background {
                    Some(folder) => filemanager_core::shell_menu::show_background(hwnd, folder, extended),
                    None => filemanager_core::shell_menu::show(hwnd, &paths, extended),
                };
                let _ = this.update(cx, |this, cx| {
                    this.shell_menu_open = false;
                    match result {
                        Ok(true) => for path in &paths { this.refresh_parent_of(path, cx); },
                        Ok(false) => {}
                        Err(error) => this.status = format!("Меню Проводника недоступно: {error}"),
                    }
                    cx.notify();
                });
            }).detach();
        }
        #[cfg(not(windows))]
        {
            let _ = (paths, background, extended, window);
            self.status = "Меню Проводника есть только в Windows".into();
        }
    }

    pub(crate) fn drop_files(&mut self, paths: &[PathBuf], folder: PathBuf, modifiers: gpui::Modifiers, cx: &mut Context<Self>) {
        use drag_feedback::Action;
        match drag_feedback::release(paths, &folder, modifiers, false) {
            Action::Copy | Action::Extract => self.drop_into(paths, folder, true, cx),
            Action::Move => self.drop_into(paths, folder, false, cx),
            Action::Blocked => { self.refuse_in_archive(&folder, cx); }
            Action::Choose => unreachable!("left button never opens a choice menu"),
        }
    }

    pub(crate) fn drop_into(&mut self, paths: &[PathBuf], folder: PathBuf, copy: bool, cx: &mut Context<Self>) {
        if self.refuse_in_archive(&folder, cx) { return; }
        let mut slot = transfers::Preparation::default();
        let request = slot.named((), "Проверка перетаскиваемых файлов · Esc отменить");
        self.drop_preparing.push(slot);
        let worker = request.clone();
        let paths = paths.to_vec();
        enum DropCheck { Archive, #[cfg(windows)] Shell, Ready(DropZone), Failed(PathBuf, std::io::Error) }
        let task = cx.background_spawn(async move {
            for path in &paths {
                if worker.strong_count() == 0 { return None; }
                if filemanager_core::archive::is_inside(path) { return Some((paths, DropCheck::Archive)); }
            }
            #[cfg(windows)]
            for path in &paths {
                if worker.strong_count() == 0 { return None; }
                if !path.exists() { return Some((paths, DropCheck::Shell)); }
            }
            let result = match DropZone::prepare_paths(&paths, || worker.strong_count() == 0) {
                Ok(zone) => DropCheck::Ready(zone),
                Err((path, error)) => DropCheck::Failed(path, error),
            };
            Some((paths, result))
        });
        cx.spawn(async move |weak, cx| {
            let Some((paths, result)) = task.await else { return; };
            let _ = weak.update(cx, |this, cx| {
                let Some(i) = this.drop_preparing.iter().position(|p|p.ticket().is_some_and(|t|t.ptr_eq(&request))) else { return; };
                this.drop_preparing.swap_remove(i);
                cx.notify();
                match result {
                    DropCheck::Archive => { this.extract_into(paths, folder, cx); }
                    #[cfg(windows)]
                    DropCheck::Shell => this.shell_copy_drop(paths, folder, cx),
                    DropCheck::Failed(path, error) => {
                        this.status = format!("Нельзя перенести «{}»: {error}", browser::display_name(&path));
                    }
                    DropCheck::Ready(zone) => {
                        let items: std::collections::HashSet<_> = this.zone.items().iter().collect();
                        let staged = paths.iter().all(|path| items.contains(path));
                        if staged { this.zone.remove(&paths); }
                        this.request_transfer(Transfer { cut: None, zone, target: folder, copy, keep_both: false, new_only: false,
                            reviewed: Vec::new(), restore_failed: staged, import:None }, cx);
                    }
                }
            });
        }).detach();
        cx.notify();
    }

    #[cfg(windows)]
    pub(crate) fn shell_copy_drop(&mut self, paths: Vec<PathBuf>, folder: PathBuf, cx: &mut Context<Self>) {
        self.status = "Копирование через Windows (распаковка из архива)…".into();
        let target = folder.clone();
        let task = cx.background_spawn(async move { filemanager_core::shell_drag::shell_copy(&paths, &target) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.status = match result {
                    Ok(_) => format!("Передано Windows: файлы появятся в «{}»", browser::display_name(&folder)),
                    Err(error) => format!("Не удалось скопировать: {error}"),
                };
                this.refresh_visible_directories(cx);
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

}
