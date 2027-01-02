//! Network operations only on explicit user request. A cancelled system
//! call may drain in the background; only the current visit can be changed.
use std::{path::PathBuf, sync::{Arc,atomic::{AtomicBool,Ordering}}};
use gpui::{Context,Focusable,Window};
use filemanager_core::{browser::DirectoryTarget,network::Share};
use crate::Explorer;

// Wall time also advances through suspend on systems where Instant pauses.
pub(crate) fn needs_recheck(previous: std::time::SystemTime, now: std::time::SystemTime) -> bool {
    now.duration_since(previous).is_ok_and(|gap| gap.as_secs() >= 15)
}

// The caller reserves one of three listing slots before spawning. A stalled
// SMB request must not occupy the shared executor that also runs local work.
pub(crate) async fn scan<T: Send + 'static>(network: bool,
    read: impl FnOnce() -> std::io::Result<T> + Send + 'static) -> std::io::Result<T> {
    if !network { return read(); }
    let (tx, rx) = futures_channel::oneshot::channel();
    std::thread::Builder::new().name("papka-network-list".into()).spawn(move || {
        let _ = tx.send(read());
    })?;
    rx.await.map_err(|_| std::io::Error::other("Чтение сетевой папки прервано"))?
}

#[derive(Default)]
pub(crate) struct NetworkState {
    #[cfg_attr(not(windows), allow(dead_code))]
    pub shares: Vec<Share>,
    #[cfg_attr(not(windows), allow(dead_code))]
    pub scanning: Option<Arc<AtomicBool>>,
    #[cfg_attr(not(windows), allow(dead_code))]
    pub scanned: bool,
    #[cfg_attr(not(windows), allow(dead_code))]
    pub limited: bool,
    #[cfg_attr(not(windows), allow(dead_code))]
    pub errors: Vec<u32>,
    pub(crate) listing_reads: usize,
    pub(crate) deferred_refresh: std::collections::HashSet<PathBuf>,
    open_workers: u8,
    open_pending: bool,
    open_generation: u64,
}
impl NetworkState {
    /// A blocked UNC call cannot be interrupted safely. Reserve one retry
    /// slot after Escape or navigation, but bound outstanding calls.
    fn begin_open(&mut self) -> Option<u64> {
        if self.open_pending || self.open_workers >= 2 { return None; }
        self.invalidate_open();
        self.open_workers += 1;
        self.open_pending = true;
        Some(self.open_generation)
    }

    /// An abandoned worker must not consume the newer visit's Escape key.
    fn finish_open(&mut self, generation: u64) -> bool {
        self.open_workers -= 1;
        if generation != self.open_generation || !self.open_pending { return false; }
        self.open_pending = false;
        true
    }

    pub fn invalidate_open(&mut self) {
        self.open_generation = self.open_generation.wrapping_add(1);
        self.open_pending = false;
    }
    pub fn cancel_open(&mut self) -> bool {
        if !self.open_pending { return false; }
        self.invalidate_open();
        true
    }
}
impl Explorer {
    #[cfg_attr(not(windows), allow(dead_code))]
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
        let task=cx.spawn(async move |weak,cx| {
            let result=scan(true, move || Ok(filemanager_core::network::discover(&flag))).await;
            let result=result.unwrap_or_default();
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
        });
        task.detach();
        self.status="Поиск ресурсов Windows…".into();
        cx.notify();
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn connect_network_address(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        self.network.invalidate_open();
        self.address_editing=Some(self.active_side());
        self.address_input.update(cx, |input,cx|input.set_value(r"\\server\share",window,cx));
        let focus=self.address_input.focus_handle(cx);
        window.focus(&focus,cx);
        self.status="Введите UNC-путь (\\\\сервер\\ресурс)".into();
        cx.notify();
    }

    pub(crate) fn open_network_location(&mut self,path:PathBuf,cx:&mut Context<Self>) -> bool {
        self.open_network_address(path, false, cx)
    }

    pub(crate) fn open_network_address(&mut self,path:PathBuf, allow_file:bool, cx:&mut Context<Self>) -> bool {
        // UNC paths from the user address bar are validated lexically before
        // reaching Win32. Mapped drive paths keep their original aliases.
        let normalized=filemanager_core::path_utils::normalize_extended_path(&path);
        let path=if normalized.to_string_lossy().starts_with(r"\\") {
            let Some(path)=filemanager_core::network::unc_path(&normalized.to_string_lossy()) else {
                self.status="Введите полный путь к общему ресурсу: \\\\сервер\\ресурс".into();
                cx.notify();return false;
            };
            path
        } else { normalized };
        let Some(generation) = self.network.begin_open() else {
            self.status = if self.network.open_pending {
                "Сетевой запрос ещё выполняется. Esc — отменить переход."
            } else {
                "Ожидание ответа сети. Повторите позже или откройте локальную папку."
            }.into();
            cx.notify();return false;
        };
        let group=self.active_side();
        let tab=self.browser.active_tab().id();
        let from=self.pane_path(group);
        self.status=format!("Esc — отменить подключение к {}",path.display());
        cx.spawn(async move |weak,cx| {
            let result=scan(true, move || {
                if allow_file { DirectoryTarget::resolve_address(&path) }
                else { DirectoryTarget::resolve(&path).map(|t| (t,None)) }
            }).await;
            let _=weak.update(cx, |this,cx| {
                if !this.network.finish_open(generation) { return; }
                if this.active_side()!=group
                    || this.browser.active_tab().id()!=tab || this.pane_path(group)!=from
                    || this.interface_modal() || this.renaming.is_some() || this.creating_folder
                    || this.context_menu.is_some() || this.confirm_recycle.is_some()
                    || this.search.active || this.quick_look.is_some() {
                    cx.notify();return;
                }
                match result {
                    Ok((target,file))=>{
                        this.leave_project_card(group,cx);
                        this.remember_navigation_view();
                        this.history_column_offset.remove(&group);
                        this.browser.active_mut().navigate_resolved(target);
                        this.browser.active_pane_mut().discard_pending_view();
                        this.name_tips.clear();
                        this.selected=None;this.marked.clear();this.anchor=None;
                        this.select_first_when_loaded=false;
                        this.reset_navigation_input();
                        this.selected_history_event=None;this.confirm_recycle=None;this.context_menu=None;
                        this.close_search();
                        let folder=this.pane_path(group);
                        this.load_directory(folder.clone(),true,cx);
                        this.status=crate::messages::opened_folder(&folder);
                        if let Some(file) = file { this.search.reveal_on_load = Some((tab,file)); }
                    }
                    Err(error)=>this.status=format!("Не удалось открыть сетевую папку: {error}"),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn long_pause_requires_a_fresh_listing_but_regular_ticks_do_not() {
        use std::time::{Duration, SystemTime};
        let start = SystemTime::now();
        assert!(!super::needs_recheck(start, start + Duration::from_millis(250)));
        assert!(super::needs_recheck(start, start + Duration::from_secs(15)));
        assert!(!super::needs_recheck(start + Duration::from_secs(60), start));
    }

    use super::*;

    #[test]
    fn cancelled_share_does_not_block_retry_or_consume_its_escape() {
        let mut state = NetworkState::default();
        let slow = state.begin_open().unwrap();
        assert!(state.begin_open().is_none());
        assert!(state.cancel_open());
        let retry = state.begin_open().unwrap();
        assert!(!state.finish_open(slow));
        assert!(state.cancel_open());
        assert!(!state.finish_open(retry));
        assert_eq!(state.open_workers, 0);
    }

    #[test]
    fn unc_calls_are_bounded_and_only_latest_visit_can_navigate() {
        let mut state = NetworkState::default();
        let slow = state.begin_open().unwrap();
        state.invalidate_open();
        let second = state.begin_open().unwrap();
        state.invalidate_open();
        assert!(state.begin_open().is_none());
        assert!(!state.finish_open(second));
        let latest = state.begin_open().unwrap();
        assert!(state.finish_open(latest));
        assert!(!state.finish_open(slow));
        assert!(!state.cancel_open());
        assert_eq!(state.open_workers, 0);
    }
}
