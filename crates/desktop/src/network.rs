//! Network operations only on explicit user request. One worker per action
//! type, with result ownership tied to the original tab and folder.
use std::{path::PathBuf, sync::{Arc,atomic::{AtomicBool,Ordering}}};
use gpui::{Context,Window};
use filemanager_core::{browser::DirectoryTarget,network::Share};
use crate::Explorer;

#[derive(Default)]
pub(crate) struct NetworkState {
    pub shares: Vec<Share>,
    pub scanning: Option<Arc<AtomicBool>>,
    pub scanned: bool,
    pub limited: bool,
    pub errors: Vec<u32>,
    opening: bool,
    open_generation: u64,
}
impl NetworkState {
    pub fn invalidate_open(&mut self) {
        self.open_generation = self.open_generation.wrapping_add(1);
    }
}
impl Explorer {
    pub(crate) fn discover_network(&mut self,cx:&mut Context<Self>) {
        if let Some(cancel)=&self.network.scanning {
            cancel.store(true,Ordering::Release);
            self.status="Остановка поиска сети…".into();
            cx.notify();
            return;
        }
        let cancel=Arc::new(AtomicBool::new(false));
        self.network.scanning=Some(cancel.clone());
        let flag=cancel.clone();
        let task=cx.background_spawn(async move {filemanager_core::network::discover(&flag)});
        cx.spawn(async move |weak,cx| {
            let result=task.await;
            let _=weak.update(cx, |this,cx| {
                this.network.scanning=None;
                if !cancel.load(Ordering::Acquire) {
                    this.network.scanned=true;
                    this.network.shares=result.shares;
                    this.network.limited=result.limited;
                    this.network.errors=result.errors;
                    this.status=if this.network.limited || !this.network.errors.is_empty() {
                        format!("Сеть: {} ресурсов · список может быть неполным",this.network.shares.len())
                    } else {format!("Сеть: {} ресурсов",this.network.shares.len())};
                } else {this.status="Поиск сети остановлен".into();}
                cx.notify();
            });
        }).detach();
        self.status="Поиск ресурсов Windows…".into();
        cx.notify();
    }

    pub(crate) fn connect_network_address(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        self.address_editing=Some(self.active_side());
        self.address_input.update(cx, |input,cx|input.set_value(r"\\server\share",window,cx));
        window.focus(&self.address_input.focus_handle(cx),cx);
        self.status="Введите UNC-путь (\\\\сервер\\ресурс)".into();
        cx.notify();
    }

    pub(crate) fn open_network_location(&mut self,path:PathBuf,cx:&mut Context<Self>) {
        if self.network.opening {
            self.status="Сетевой запрос ещё выполняется. Можно продолжать работу в других папках.".into();
            cx.notify();return;
        }
        self.network.invalidate_open();
        let generation=self.network.open_generation;
        let group=self.active_side();
        let tab=self.browser.active_tab().id();
        let from=self.pane_path(group);
        self.network.opening=true;
        self.status=format!("Подключение: {}",path.display());
        let task=cx.background_spawn(async move {DirectoryTarget::resolve(&path)});
        cx.spawn(async move |weak,cx| {
            let result=task.await;
            let _=weak.update(cx, |this,cx| {
                this.network.opening=false;
                if this.network.open_generation!=generation || this.active_side()!=group
                    || this.browser.active_tab().id()!=tab || this.pane_path(group)!=from {
                    cx.notify();return;
                }
                match result {
                    Ok(target)=>{
                        this.leave_project_card(group,cx);
                        this.remember_navigation_view();
                        this.history_column_offset.remove(&group);
                        this.browser.active_mut().navigate_resolved(target);
                        this.browser.active_pane_mut().discard_pending_view();
                        this.name_tips.clear();
                        this.selected=None;this.marked.clear();this.anchor=None;
                        this.select_first_when_loaded=false;
                        this.clear_filter=!this.filter.is_empty();
                        this.selected_history_event=None;this.confirm_recycle=None;this.context_menu=None;
                        this.close_search();
                        this.status=format!("Открыта папка {}",this.pane_path(group).display());
                    }
                    Err(error)=>this.status=format!("Не удалось открыть сетевую папку: {error}"),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }
}
