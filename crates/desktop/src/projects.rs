use std::{io, path::{Path, PathBuf}, time::Duration};
use gpui::{AppContext, Context, Focusable, Window};
use filemanager_core::panes::{GroupId, Workspace};
use crate::Explorer;
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ProjectRemoval {
    pub name: String,
    id: String,
}
#[derive(Clone)]
pub(crate) struct FavoriteDrag { pub index: usize }
#[derive(Clone)]
pub(crate) struct PlaceDrag { pub index: usize }
/// Visible «Места» in the user's order, one path per line.
pub(crate) const PLACES: &str = "places";
/// Folded sidebar sections, one title per line.
pub(crate) const COLLAPSED: &str = "collapsed_sections";
/// Recently used folders, most recent first, one per line.
pub(crate) const RECENT: &str = "recent";
/// How often and how lately folders were stayed in (`jump::Visits`).
pub(crate) const VISITS: &str = "folder_visits";
const RECENT_KEPT: usize = 30;
pub(crate) const RECENT_SHOWN: usize = 8;

/// The same folder can be visible in several panes, or repeated in an
/// older profile. Keep its first position and count only distinct paths.
pub(crate) fn recent_folders<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Vec<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    paths.into_iter().filter(|path| !path.as_os_str().is_empty() && seen.insert(*path))
        .take(RECENT_KEPT).map(Path::to_path_buf).collect()
}

/// The standard places in the saved order; places missing from the saved
/// list are hidden. Without a saved list every place shows.
pub(crate) fn arrange_places(all: &[filemanager_core::places::Place], layout: Option<&str>) -> Vec<filemanager_core::places::Place> {
    let Some(layout) = layout else { return all.to_vec() };
    layout.lines().filter_map(|line| all.iter().find(|place| place.path == Path::new(line)).cloned()).collect()
}
impl Explorer {
    // The title bar, Alt+F4, update restart and "close without saving"
    // must all leave an in-flight disk operation in its owning process.
    pub(crate) fn can_stop_work(&mut self, cx: &mut Context<Self>) -> bool {
        let reason = if self.labels.writing {
            "Дождитесь сохранения меток"
        } else if self.transfers.copying || self.transfers.busy {
            self.transfers.panel_hidden = false;
            "Окно остаётся открытым. Дождитесь завершения операции с файлами"
        } else if self.transfers.pending.is_some() {
            "Сначала разрешите конфликт имён или отмените передачу"
        } else if self.preparation_notice().is_some() {
            "Идёт подготовка передачи. Дождитесь завершения или нажмите Esc"
        } else if !self.transfers.queue.is_empty() {
            "В очереди остались передачи. Дождитесь завершения или отмените их"
        } else if self.settings.as_ref().is_some_and(|s| s.saving) {
            "Дождитесь сохранения настроек"
        } else if matches!(self.updates.phase, crate::updates::Phase::Downloading { .. }) {
            "Дождитесь завершения установки обновления"
        } else { return true; };
        self.status = reason.into();
        cx.notify();
        false
    }

    pub(crate) fn prepare_window_close(&mut self,cx: &mut Context<Self>) -> bool {
        self.prepare_exit(true, cx)
    }
    pub(crate) fn prepare_exit(&mut self, remember: bool, cx: &mut Context<Self>) -> bool {
        if !self.can_stop_work(cx) { return false; }
        if let Some(error) = self.labels.save_error.clone() {
            self.close_error = Some(error);
            self.save_labels(cx);
            cx.notify();
            return false;
        }
        if let Some(message) = self.cards.close_blocker(cx) {
            self.status = message;
            cx.notify();
            return false;
        }
        let result = if remember {
            self.writable_store().and_then(|store|store.close_window(&self.browser))
        } else { self.persist_workspace() };
        match result {
            Ok(()) => { self.close_document_preview(cx); true }
            Err(error) => { self.close_error=Some(error.to_string()); cx.notify(); false }
        }
    }
    pub(crate) fn reopen_window(&mut self, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(store) = self.workspaces.clone() else {
            self.status = "История окон недоступна".into();
            cx.notify();
            return;
        };
        let task = cx.background_spawn(async move {
            let Some(id) = store.last_closed_window()? else { return Ok(false); };
            std::process::Command::new(std::env::current_exe()?)
                .arg("--reopen-window").arg(id.to_string()).spawn()?;
            Ok::<bool, io::Error>(true)
        });
        cx.spawn(async move |weak,cx| {
            let result = task.await;
            let _ = weak.update(cx, |this,cx| {
                this.status = match result {
                    Ok(true) => String::new(),
                    Ok(false) => "Закрытых окон нет".into(),
                    Err(error) => format!("Не удалось вернуть окно: {error}"),
                };
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn session_writable(&self) -> io::Result<()> {
        if let Some(error)=&self.session_restore_error {
            return Err(io::Error::other(format!("Сеанс не восстановлен: {error}. Сохранение отключено, чтобы не потерять прежний сеанс. Перезапустите приложение после устранения ошибки.")));
        }
        Ok(())
    }
    pub(crate) fn persist_workspace(&self) -> io::Result<()> {
        self.save_session(&self.browser,&[])
    }
    pub(crate) fn writable_store(&self) -> io::Result<&filemanager_core::workspace::WorkspaceStore> {
        self.session_writable()?;
        self.workspaces.as_ref().ok_or_else(||io::Error::other("База проектов недоступна"))
    }
    /// Writes `next` with the projects it closed or replaced; the window
    /// changes only after the write succeeded.
    fn save_session(&self,next: &Workspace,outgoing: &[(String,Workspace)]) -> io::Result<()> {
        self.writable_store()?.save_session(next,outgoing)
    }
    fn commit_session(&mut self,group: GroupId,next: Workspace,outgoing: Vec<(String,Workspace)>,cx: &mut Context<Self>) -> io::Result<()> {
        self.save_session(&next,&outgoing)?;
        self.apply_session(group,next,cx);
        Ok(())
    }
    fn apply_session(&mut self,group: GroupId,next: Workspace,cx: &mut Context<Self>) {
        self.leave_project_card(group,cx);
        self.browser=next;self.reset_project_view(group,cx);self.refresh_workspace_names();self.publish_active_project(cx);
    }
    pub(crate) fn start_project_autosave(&mut self,cx: &mut Context<Self>) {
        cx.spawn(async move |weak,cx| {loop {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let pending = weak.update(cx,|this,cx| {
                this.remember_recent(cx);
                if this.session_restore_error.is_some() {return None;}
                let state=format!("{:?}",this.browser);
                this.publish_active_project(cx);
                if this.registry.due {this.publish_projects(cx);}
                if state!=this.saved_layout {
                    match this.writable_store() {
                        Ok(store) => Some((store.clone(), this.browser.clone(), state)),
                        Err(error) => {
                            this.status=format!("Сеанс не сохранён: {error}");
                            cx.notify();
                            None
                        }
                    }
                } else { None }
            });
            let Ok(pending) = pending else { break; };
            if let Some((store, browser, state)) = pending {
                let result = cx.background_spawn(async move {
                    store.save_session(&browser, &[])
                }).await;
                if weak.update(cx, |this, cx| {
                    if this.session_restore_error.is_some() { return; }
                    match result {
                        Ok(()) => this.saved_layout = state,
                        Err(error) => {
                            this.status = format!("Сеанс не сохранён: {error}");
                            cx.notify();
                        }
                    }
                }).is_err() { break; }
            }
        }}).detach();
    }
    /// A project replaces one pane. In particular, closing a project in the
    /// background must not discard the foreground selection or its scroll.
    fn reset_project_view(&mut self, group: GroupId, cx: &mut Context<Self>) {
        self.motion.reset_pane(group);
        self.smooth.cancel_group(group.0);
        self.manual_drag.landings.cancel(group.0);
        self.column_scroll_handles.remove(&group);
        self.list_scroll_handles.remove(&group);
        self.column_reveal_keys.remove(&group);
        self.history_column_offset.remove(&group);
        self.tab_scroll.remove(&group);
        self.tab_reveal.remove(&group);
        self.scroll_handles.retain(|(id,_),_| *id != group);
        self.folder_views.retain(|(id,_),_| *id != group);
        if self.active_side() != group { return; }
        self.request_navigation_restore();
        // The return tabs were not watched while this pane showed a project.
        self.refresh_activated_tab(cx);
        self.selected_history_event = None;
        self.close_document_preview(cx);
        self.inspector.path = None;
    }
    /// Opens project `name` in the active pane; the other panes stay. A
    /// project already open in some pane is focused there instead.
    pub(crate) fn restore_workspace(&mut self,name: &str,cx: &mut Context<Self>) {
        if let Some(group)=self.browser.project_group(name) {self.focus_group(group,cx);return;}
        self.remember_navigation_view();
        let result=self.workspaces.as_ref().ok_or_else(||io::Error::other("База проектов недоступна"))
            .and_then(|store|store.load_project(name)?.ok_or_else(||io::Error::other("Проект не найден")))
            .and_then(|content| {
                let mut next=self.browser.clone();
                let outgoing=next.open_project(next.active,name,&content)?;
                self.commit_session(next.active,next,outgoing.into_iter().collect(),cx)
            });
        match result {Ok(())=>self.status.clear(),Err(e)=>self.status=format!("Проект не открыт: {e}")}
        cx.notify();
    }
    /// Returns pane `group` to the tabs it showed before its project.
    pub(crate) fn close_project(&mut self,group: GroupId,cx: &mut Context<Self>) {
        self.remember_navigation_view();
        let mut next=self.browser.clone();
        let Some(closed)=next.close_project(group) else {return};
        match self.commit_session(group,next,vec![closed],cx) {Ok(())=>self.status.clear(),Err(e)=>self.status=format!("Проект не закрыт: {e}")}
        cx.notify();
    }
    /// The active pane's tabs become a new project.
    pub(crate) fn save_named_workspace(&mut self,window: &mut Window,cx: &mut Context<Self>) {
        if !self.saving_workspace { return; }
        let name=self.workspace_input.read(cx).value().trim().to_string();
        // start_project clones the return tabs. Include the live cursor,
        // marks, Shift anchor and offsets in that snapshot before cloning it.
        self.remember_navigation_view();
        let result=if !filemanager_core::projects::valid_name(&name) {
                Err(io::Error::other(if name.is_empty() { "Введите имя проекта" }
                    else if name.chars().count() > 100 { "Сократите имя до 100 символов" }
                    else { "Это имя зарезервировано. Выберите другое" }))
            }
            else {
                let mut next=self.browser.clone();
                next.start_project(next.active,&name).and_then(|outgoing| {
                    self.writable_store()?.create_project_session(&next,outgoing.as_slice())?;
                    self.browser=next;self.refresh_workspace_names();self.publish_active_project(cx);Ok(())
                })
            };
        match result {
            Ok(()) => {
                self.saving_workspace=false;
                self.project_error=None;
                self.status=format!("Проект «{name}» создан");
                window.focus(&self.focus_handle,cx);
            }
            Err(error) => {
                if error.kind() == io::ErrorKind::AlreadyExists { self.refresh_workspace_names(); }
                self.project_error=Some(error.to_string());
                self.focus_project_name(window,cx);
            }
        }
        cx.notify();
    }
    pub(crate) fn begin_delete_workspace(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.interface_modal() || !self.workspace_names.iter().any(|entry| entry == name) { return; }
        if let Err(error) = self.session_writable() { self.status=error.to_string(); cx.notify(); return; }
        if self.cards.editing_project(name) {
            self.status = "Сначала завершите редактирование карточки проекта".into();
            cx.notify();
            return;
        }
        let identity = self.workspaces.as_ref().ok_or_else(||io::Error::other("База проектов недоступна"))
            .and_then(|store| store.project_identity(name));
        match identity {
            Ok((id,_)) => self.project_to_delete = Some(ProjectRemoval { name: name.to_owned(), id }),
            Err(error) => {
                self.status = format!("Проект не удалён: {error}");
                self.refresh_workspace_names();
                cx.notify();
                return;
            }
        }
        window.focus(&self.focus_handle,cx);
        cx.notify();
    }

    pub(crate) fn confirm_delete_workspace(&mut self, target: &ProjectRemoval, cx: &mut Context<Self>) {
        // A closing surface must never approve a different project's prompt.
        if self.project_to_delete.as_ref() != Some(target) || self.close_error.is_some() { return; }
        self.project_to_delete = None;
        self.status = match self.delete_workspace(target,cx) {
            Ok(()) => format!("Проект «{}» удалён из Papka",target.name),
            Err(error) => format!("Проект не удалён: {error}"),
        };
        cx.notify();
    }

    fn delete_workspace(&mut self, target: &ProjectRemoval, cx: &mut Context<Self>) -> io::Result<()> {
        let name = target.name.as_str();
        self.session_writable()?;
        if self.cards.editing_project(name) { return Err(io::Error::other("Завершите редактирование карточки проекта")); }
        let store = self.workspaces.as_ref().ok_or_else(||io::Error::other("База проектов недоступна"))?;
        if let Some(group) = self.browser.project_group(name) {
            let mut next = self.browser.clone();
            next.close_project(group).ok_or_else(||io::Error::other("Не удалось закрыть проект"))?;
            store.delete_project(name,&target.id,Some(&next))?;
            self.apply_session(group,next,cx);
        } else {
            store.delete_project(name,&target.id,None)?;
            self.refresh_workspace_names();
        }
        Ok(())
    }
    pub(crate) fn refresh_workspace_names(&mut self) {
        // Other programs see the list soon after it changes.
        self.registry.due=true;
        self.workspace_names=self.workspaces.as_ref().and_then(|store|store.list().ok()).unwrap_or_default()
            .into_iter().filter(|name|filemanager_core::projects::valid_name(name)).collect();
    }
    pub(crate) fn begin_save_workspace(&mut self,window: &mut Window,cx: &mut Context<Self>) {
        self.saving_workspace=true;self.project_error=None;
        let suggestion=self.browser.active().title.clone();
        self.workspace_input.update(cx,|input,cx|input.set_value(suggestion,window,cx));
        self.focus_project_name(window,cx);
        cx.notify();
    }
    fn focus_project_name(&mut self,window: &mut Window,cx: &mut Context<Self>) {
        self.workspace_input.update(cx,|input,cx| input.select_all(window,cx));
        window.focus(&self.workspace_input.focus_handle(cx),cx);
    }
    fn set_favorites(&mut self,paths: Vec<PathBuf>,cx: &mut Context<Self>) {
        let result=self.workspaces.as_ref().ok_or_else(||io::Error::other("База избранного недоступна"))
            .and_then(|store|store.save_favorites_from(&self.favorites,&paths));
        const CHANGED: &str = "Избранное изменилось. Проверьте обновлённый список и повторите действие.";
        match result {
            Ok(saved) => {
                if saved != paths { self.status = CHANGED.into(); }
                else if self.status == CHANGED { self.status.clear(); }
                self.favorites = saved;
            }
            Err(e) => self.status = format!("Избранное не сохранено: {e}"),
        }
        self.context_menu=None;cx.notify();
    }
    pub(crate) fn toggle_favorite(&mut self,path: &Path,cx: &mut Context<Self>) {
        let mut paths=self.favorites.clone();
        if let Some(index)=paths.iter().position(|p|p==path) {paths.remove(index);} else {paths.push(path.to_path_buf());}
        self.set_favorites(paths,cx);
    }
    pub(crate) fn move_favorite(&mut self,from: usize,to: usize,cx: &mut Context<Self>) {
        if from>=self.favorites.len() || to>=self.favorites.len() || from==to {return;}
        let mut paths=self.favorites.clone();let path=paths.remove(from);paths.insert(to,path);self.set_favorites(paths,cx);
    }
    fn save_places(&mut self,visible: Vec<PathBuf>,cx: &mut Context<Self>) {
        let layout=visible.iter().map(|p|p.to_string_lossy().into_owned()).collect::<Vec<_>>().join("\n");
        let result=self.workspaces.as_ref().ok_or_else(||io::Error::other("База настроек недоступна"))
            .and_then(|store|store.set_value(PLACES,&layout));
        match result {Ok(())=>self.places=arrange_places(&self.all_places,Some(&layout)),Err(e)=>self.status=format!("«Места» не сохранены: {e}")}
        self.context_menu=None;cx.notify();
    }
    fn visible_places(&self) -> Vec<PathBuf> { self.places.iter().map(|p|p.path.clone()).collect() }
    pub(crate) fn hide_place(&mut self,index: usize,cx: &mut Context<Self>) {
        let mut visible=self.visible_places();
        if index<visible.len() {visible.remove(index);}
        self.save_places(visible,cx);
    }
    pub(crate) fn move_place(&mut self,from: usize,to: usize,cx: &mut Context<Self>) {
        let mut visible=self.visible_places();
        if from>=visible.len() || to>=visible.len() || from==to {return;}
        let path=visible.remove(from);visible.insert(to,path);self.save_places(visible,cx);
    }
    /// Hidden places come back at the end, in their standard order.
    pub(crate) fn show_all_places(&mut self,cx: &mut Context<Self>) {
        let mut visible=self.visible_places();
        for place in &self.all_places { if !visible.contains(&place.path) {visible.push(place.path.clone());} }
        self.save_places(visible,cx);
    }
    pub(crate) fn hidden_places(&self) -> usize { self.all_places.len().saturating_sub(self.places.len()) }
    /// Folders every pane shows now become the most recent ones. Called on
    /// the autosave tick, so folders only passed through are not kept.
    fn remember_recent(&mut self,cx: &mut Context<Self>) {
        let current: Vec<PathBuf> = self.browser.leaves().into_iter().map(|id|self.pane_path(id)).collect();
        // The active pane's folder is the most recent.
        let active=self.pane_path(self.active_side());
        // A folder stayed in (active on two ticks running, 2 s and more)
        // counts once per stay; one passed through on the way does not.
        if self.stays.tick(&active,crate::now_ms()) {
            if let Some(store)=&self.workspaces { let _=store.set_value(VISITS,&self.stays.visits.to_text()); }
        }
        let next = recent_folders(std::iter::once(active.as_path())
            .chain(current.iter().chain(&self.recent).map(PathBuf::as_path)));
        if next==self.recent {return;}
        self.recent=next;
        if let Some(store)=&self.workspaces {
            let _=store.set_value(RECENT,&self.recent.iter().map(|p|p.to_string_lossy().into_owned()).collect::<Vec<_>>().join("\n"));
        }
        cx.notify();
    }
    /// Recent folders worth a sidebar row: not already a place or favourite
    /// and not shown in a pane right now.
    pub(crate) fn recent_rows(&self) -> Vec<PathBuf> {
        let shown: Vec<PathBuf> = self.browser.leaves().into_iter().map(|id|self.pane_path(id)).collect();
        self.recent.iter().filter(|p| !shown.contains(p) && !self.favorites.contains(p)
            && !self.places.iter().chain(self.drives.iter()).any(|place|&place.path==*p))
            .take(RECENT_SHOWN).cloned().collect()
    }
    pub(crate) fn forget_recent(&mut self,path: Option<&Path>,cx: &mut Context<Self>) {
        match path { Some(path)=>self.recent.retain(|p|p!=path), None=>self.recent.clear() }
        if let Some(store)=&self.workspaces {
            let _=store.set_value(RECENT,&self.recent.iter().map(|p|p.to_string_lossy().into_owned()).collect::<Vec<_>>().join("\n"));
        }
        self.context_menu=None;cx.notify();
    }
    pub(crate) fn toggle_section(&mut self,key: &str,cx: &mut Context<Self>) {
        if !self.collapsed.remove(key) { self.collapsed.insert(key.to_owned()); }
        if let Some(store)=&self.workspaces {
            let mut keys: Vec<&String>=self.collapsed.iter().collect(); keys.sort();
            let _=store.set_value(COLLAPSED,&keys.into_iter().cloned().collect::<Vec<_>>().join("\n"));
        }
        cx.notify();
    }
}

#[cfg(test)]
mod recent_tests {
    use super::*;

    #[test]
    fn repeated_panes_and_legacy_visits_keep_one_row_per_path() {
        let paths = ["active", "A/РД", "A/РД", "active", "B/РД", "", "B/РД", "older"];
        assert_eq!(recent_folders(paths.map(Path::new)),
            ["active", "A/РД", "B/РД", "older"].map(PathBuf::from));
    }

    #[test]
    fn only_distinct_visits_count_against_the_limit() {
        let saved = (0..=RECENT_KEPT).map(|i| format!("{i}\n{i}\n")).collect::<String>();
        let expected: Vec<_> = (0..RECENT_KEPT).map(|i| PathBuf::from(i.to_string())).collect();
        assert_eq!(recent_folders(saved.lines().map(Path::new)), expected);
    }
}
