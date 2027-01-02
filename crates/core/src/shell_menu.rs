//! The Explorer context menu for files and folders: the same menu Windows
//! shows in Explorer, with "Open with", "Send to", archivers, version
//! control and other handlers installed on this computer.
use std::cell::RefCell;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};

use windows::core::{w, Interface, PCSTR, PCWSTR, PSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    IContextMenu, IContextMenu2, IContextMenu3, IShellFolder, ILFindLastID, ILFree, SHBindToParent,
    SHParseDisplayName, CMF_EXPLORE, CMF_EXTENDEDVERBS, CMF_NORMAL, CMIC_MASK_PTINVOKE, CMINVOKECOMMANDINFO,
    CMINVOKECOMMANDINFOEX, GCS_HELPTEXTW, GCS_VERBW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, GetCursorPos, GetMenuItemCount,
    GetMenuItemInfoW, RegisterClassW, SetForegroundWindow, TrackPopupMenuEx, HMENU, MENUITEMINFOW, MFS_CHECKED,
    MFS_DISABLED, MFT_SEPARATOR, MIIM_FTYPE, MIIM_ID, MIIM_STATE, MIIM_STRING, MIIM_SUBMENU, SW_SHOWNORMAL,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR, WNDCLASSW, WS_POPUP,
    WINDOW_EX_STYLE,
};

use crate::shell_items::{self, Item};

const CMIC_MASK_UNICODE: u32 = 0x4000;
const FIRST_COMMAND: u32 = 1;
const LAST_COMMAND: u32 = 0x7FFF;

thread_local! {
    /// The menu being shown: its submenus ("Send to", "Open with") are filled
    /// and drawn by the handler while they open.
    static ACTIVE: RefCell<Option<IContextMenu>> = const { RefCell::new(None) };
}

unsafe extern "system" fn helper_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if matches!(msg, WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR) {
        let menu = ACTIVE.with(|active| active.borrow().clone());
        if let Some(menu) = menu {
            if let Ok(menu3) = menu.cast::<IContextMenu3>() {
                let mut result = LRESULT(0);
                if unsafe { menu3.HandleMenuMsg2(msg, wparam, lparam, Some(&mut result)) }.is_ok() {
                    return result;
                }
            } else if let Ok(menu2) = menu.cast::<IContextMenu2>() {
                if unsafe { menu2.HandleMenuMsg(msg, wparam, lparam) }.is_ok() {
                    return LRESULT(0);
                }
            }
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Shows the Explorer menu for `paths` (all in one folder) at the cursor and
/// runs the chosen command. `extended` adds the Shift+right-click verbs.
/// Must run on the window's thread outside any event handler: the menu has
/// its own message loop. Returns whether a command was chosen.
pub fn show(owner: isize, paths: &[PathBuf], extended: bool) -> io::Result<bool> {
    if paths.is_empty() {
        return Ok(false);
    }
    let owner = HWND(owner as *mut _);
    let (menu, _pidls) = menu_of(owner, paths)?;
    run(owner, menu, extended, paths[0].parent(), false)
}

struct Pidls(Vec<*mut ITEMIDLIST>);
impl Drop for Pidls {
    fn drop(&mut self) {
        for pidl in &self.0 {
            unsafe { ILFree(Some(*pidl)) };
        }
    }
}

/// The context menu object of `paths` (all in one folder). The item lists
/// are returned with it and must outlive its use.
fn menu_of(owner: HWND, paths: &[PathBuf]) -> io::Result<(IContextMenu, Pidls)> {
    let Some(first) = paths.first() else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Список выбранных элементов пуст"));
    };
    let parent = first.parent();
    if paths.iter().skip(1).any(|path| match (parent, path.parent()) {
        (Some(a), Some(b)) => !crate::path_utils::same_path(a, b),
        (None, None) => false,
        _ => true,
    }) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Все выбранные элементы должны находиться в одной папке",
        ));
    }
    let error = |e: windows::core::Error| io::Error::other(e.message());
    let mut absolute = Pidls(Vec::new());
    for path in paths {
        use std::os::windows::ffi::OsStrExt;
        let name: Vec<u16> = crate::path_utils::normalize_extended_path(path).as_os_str()
            .encode_wide().chain(Some(0)).collect();
        let mut pidl = std::ptr::null_mut();
        unsafe { SHParseDisplayName(PCWSTR(name.as_ptr()), None, &mut pidl, 0, None) }.map_err(error)?;
        absolute.0.push(pidl);
    }
    // One folder answers for all items; they share the first one's parent.
    let folder: IShellFolder = unsafe { SHBindToParent(absolute.0[0], None) }.map_err(error)?;
    let children: Vec<*const ITEMIDLIST> = absolute.0.iter().map(|pidl| unsafe { ILFindLastID(*pidl) } as *const _).collect();
    let menu: IContextMenu = unsafe { folder.GetUIObjectOf(owner, &children, None) }.map_err(error)?;
    Ok((menu, absolute))
}

/// An Explorer menu read for Papka's own menu and kept until a command of
/// it is chosen or the next one is read. It lives exclusively on the
/// dedicated Shell STA worker thread.
struct Session {
    menu: IContextMenu,
    popup: HMENU,
    owner: HWND,
    directory: Option<PathBuf>,
    /// Submenus not read yet, by the number `Item::submenu` carries:
    /// their handle and position in their parent.
    submenus: Vec<(HMENU, u32)>,
    _pidls: Pidls,
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe { let _ = DestroyMenu(self.popup); }
    }
}

struct Ole;
impl Ole {
    fn enter() -> io::Result<Self> {
        unsafe { windows::Win32::System::Ole::OleInitialize(None) }.map_err(io::Error::other)?;
        Ok(Self)
    }
}
impl Drop for Ole {
    fn drop(&mut self) {
        unsafe { windows::Win32::System::Ole::OleUninitialize(); }
    }
}

struct WakeEvent(isize);
impl WakeEvent {
    fn new() -> io::Result<Self> {
        use windows_sys::Win32::System::Threading::CreateEventW;
        let handle = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle as isize))
    }

    fn raw(&self) -> windows_sys::Win32::Foundation::HANDLE {
        self.0 as windows_sys::Win32::Foundation::HANDLE
    }

    fn signal(&self) {
        use windows_sys::Win32::System::Threading::SetEvent;
        unsafe { SetEvent(self.raw()); }
    }
}
impl Drop for WakeEvent {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        if self.0 != 0 {
            unsafe { CloseHandle(self.raw()); }
        }
    }
}

enum Request {
    Load {
        owner: isize,
        paths: Vec<PathBuf>,
        extended: bool,
        request_id: u64,
        reply: mpsc::SyncSender<io::Result<(u64, Vec<Item>)>>,
    },
    Expand {
        token: u64,
        number: usize,
        reply: mpsc::SyncSender<io::Result<Vec<Item>>>,
    },
    Invoke {
        token: u64,
        command: u32,
        point: (i32, i32),
        reply: mpsc::SyncSender<io::Result<()>>,
    },
    Release,
    ReleaseIf(u64),
}

#[derive(Clone)]
struct Worker {
    tx: mpsc::Sender<Request>,
    wake: Arc<WakeEvent>,
}

impl Worker {
    fn spawn() -> io::Result<Self> {
        use windows_sys::Win32::Foundation::WAIT_FAILED;
        use windows_sys::Win32::System::Threading::INFINITE;
        use windows_sys::Win32::UI::WindowsAndMessaging::{MsgWaitForMultipleObjectsEx, MWMO_INPUTAVAILABLE, QS_ALLINPUT};

        let wake = Arc::new(WakeEvent::new()?);
        let worker_wake = wake.clone();
        let (tx, rx) = mpsc::channel::<Request>();
        let (init_tx, init_rx) = mpsc::sync_channel::<io::Result<()>>(1);
        std::thread::Builder::new()
            .name("papka-shell-menu-sta".into())
            .spawn(move || {
                let _ole = match Ole::enter() {
                    Ok(ole) => {
                        let _ = init_tx.send(Ok(()));
                        ole
                    }
                    Err(error) => {
                        let _ = init_tx.send(Err(error));
                        return;
                    }
                };
                let mut slot = shell_items::SessionSlot::<Session>::default();
                let handle = worker_wake.raw();
                loop {
                    loop {
                        match rx.try_recv() {
                            Ok(request) => {
                                handle_request(&mut slot, request);
                                pump_messages();
                            }
                            Err(mpsc::TryRecvError::Empty) => break,
                            Err(mpsc::TryRecvError::Disconnected) => return,
                        }
                    }
                    pump_messages();
                    let wait = unsafe { MsgWaitForMultipleObjectsEx(1, &handle, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
                    if wait == WAIT_FAILED {
                        break;
                    }
                    pump_messages();
                }
            })?;
        init_rx.recv().map_err(|_| io::Error::other("поток меню Проводника завершился при запуске"))??;
        Ok(Self { tx, wake })
    }

    fn send(&self, request: Request) -> Result<(), Request> {
        match self.tx.send(request) {
            Ok(()) => {
                self.wake.signal();
                Ok(())
            }
            Err(mpsc::SendError(request)) => Err(request),
        }
    }
}

static WORKER: Mutex<Option<Worker>> = Mutex::new(None);
static LATEST_LOAD: AtomicU64 = AtomicU64::new(0);

fn pump_messages() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE, WM_QUIT};
    let mut msg = MSG::default();
    while unsafe { PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
        if msg.message == WM_QUIT {
            continue;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn send(request: Request) -> io::Result<()> {
    let worker = {
        let mut guard = WORKER.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(worker) = guard.as_ref() {
            worker.clone()
        } else {
            let worker = Worker::spawn()?;
            *guard = Some(worker.clone());
            worker
        }
    };
    let Err(request) = worker.send(request) else {
        return Ok(());
    };
    let replacement = {
        let mut guard = WORKER.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref().is_some_and(|current| Arc::ptr_eq(&current.wake, &worker.wake)) {
            *guard = None;
        }
        if let Some(existing) = guard.as_ref() {
            existing.clone()
        } else {
            let fresh = Worker::spawn()?;
            *guard = Some(fresh.clone());
            fresh
        }
    };
    replacement.send(request).map_err(|_| io::Error::other("поток меню Проводника недоступен"))
}

fn send_if_running(request: Request) -> bool {
    let worker = {
        let guard = WORKER.lock().unwrap_or_else(|e| e.into_inner());
        guard.clone()
    };
    let Some(worker) = worker else { return false };
    if worker.send(request).is_err() {
        let mut guard = WORKER.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref().is_some_and(|current| Arc::ptr_eq(&current.wake, &worker.wake)) {
            *guard = None;
        }
        return false;
    }
    true
}

/// Lets the handler fill a submenu ("Send to", "Open with") as it does
/// when the submenu opens on screen.
fn fill_submenu(menu: &IContextMenu, submenu: HMENU, index: u32) {
    let (wparam, lparam) = (WPARAM(submenu.0 as usize), LPARAM(index as isize));
    if let Ok(menu3) = menu.cast::<IContextMenu3>() {
        let mut result = LRESULT(0);
        let _ = unsafe { menu3.HandleMenuMsg2(WM_INITMENUPOPUP, wparam, lparam, Some(&mut result)) };
    } else if let Ok(menu2) = menu.cast::<IContextMenu2>() {
        let _ = unsafe { menu2.HandleMenuMsg(WM_INITMENUPOPUP, wparam, lparam) };
    }
}

/// The lines of `popup` as data. Submenus are not opened here: each gets
/// a number in `submenus` and is read by `expand` when the user unfolds it.
fn read_items(menu: &IContextMenu, popup: HMENU, submenus: &mut Vec<(HMENU, u32)>) -> Vec<Item> {
    let count = unsafe { GetMenuItemCount(Some(popup)) };
    let mut items = Vec::new();
    // A broken handler must not make the menu endless.
    for index in 0..count.clamp(0, 200) as u32 {
        let mut text = [0u16; 512];
        let mut info = MENUITEMINFOW {
            cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE | MIIM_STATE | MIIM_ID | MIIM_SUBMENU | MIIM_STRING,
            dwTypeData: windows::core::PWSTR(text.as_mut_ptr()),
            cch: text.len() as u32 - 1,
            ..Default::default()
        };
        if unsafe { GetMenuItemInfoW(popup, index, true, &mut info) }.is_err() { continue; }
        if info.fType.contains(MFT_SEPARATOR) {
            items.push(Item::separator());
            continue;
        }
        let length = (info.cch as usize).min(text.len() - 1);
        let mut label = shell_items::clean_label(&String::from_utf16_lossy(&text[..length]));
        let command = (info.hSubMenu.is_invalid() && (FIRST_COMMAND..=LAST_COMMAND).contains(&info.wID))
            .then(|| info.wID - FIRST_COMMAND);
        if let Some(offset) = command {
            if verb(menu, offset as usize).is_some_and(|verb| shell_items::is_own_verb(&verb)) { continue; }
            // A line its handler draws itself has no text of its own.
            if label.is_empty() { label = shell_items::fallback_label(&help_text(menu, offset as usize).unwrap_or_default()); }
        }
        let submenu = (!info.hSubMenu.is_invalid()).then(|| {
            submenus.push((info.hSubMenu, index));
            submenus.len() - 1
        });
        items.push(Item {
            label,
            command,
            enabled: !info.fState.contains(MFS_DISABLED),
            checked: info.fState.contains(MFS_CHECKED),
            separator: false,
            children: Vec::new(),
            submenu,
        });
    }
    items
}

fn handle_request(slot: &mut shell_items::SessionSlot<Session>, request: Request) {
    match request {
        Request::Load { owner, paths, extended, request_id, reply } => {
            let _ = reply.send(handle_load(slot, owner, &paths, extended, request_id));
        }
        Request::Expand { token, number, reply } => {
            let result = (|| {
                let session = slot.get_mut(token)
                    .ok_or_else(|| io::Error::other("меню устарело — откройте его заново"))?;
                let (submenu, index) = *session.submenus.get(number)
                    .ok_or_else(|| io::Error::other("нет такого подменю"))?;
                fill_submenu(&session.menu, submenu, index);
                let mut nested = std::mem::take(&mut session.submenus);
                let items = read_items(&session.menu, submenu, &mut nested);
                session.submenus = nested;
                Ok(shell_items::tidy(items))
            })();
            let _ = reply.send(result);
        }
        Request::Invoke { token, command, point, reply } => {
            let result = match slot.take(token) {
                Some(session) => invoke_offset(
                    &session.menu,
                    session.owner,
                    command as usize,
                    session.directory.as_deref(),
                    POINT { x: point.0, y: point.1 },
                ).map(|_| ()),
                None => Err(io::Error::other("меню устарело — откройте его заново")),
            };
            let _ = reply.send(result);
        }
        Request::Release => slot.clear(),
        Request::ReleaseIf(token) => { slot.release_if(token); }
    }
}

fn handle_load(
    slot: &mut shell_items::SessionSlot<Session>,
    owner: isize,
    paths: &[PathBuf],
    extended: bool,
    request_id: u64,
) -> io::Result<(u64, Vec<Item>)> {
    if !shell_items::load_is_current(&LATEST_LOAD, request_id) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "меню устарело"));
    }
    slot.clear();
    if paths.is_empty() { return Ok((0, Vec::new())); }
    let error = |e: windows::core::Error| io::Error::other(e.message());
    let owner = HWND(owner as *mut _);
    let (menu, pidls) = menu_of(owner, paths)?;
    let popup = unsafe { CreatePopupMenu() }.map_err(error)?;
    let token = slot.alloc_token();
    // From here the session owns the menu handle, also on an early return.
    let mut session = Session { menu, popup, owner, directory: paths[0].parent().map(PathBuf::from), submenus: Vec::new(), _pidls: pidls };
    let flags = CMF_NORMAL | CMF_EXPLORE | if extended { CMF_EXTENDEDVERBS } else { 0 };
    let filled = unsafe { session.menu.QueryContextMenu(popup, 0, FIRST_COMMAND, LAST_COMMAND, flags) };
    if filled.is_err() {
        return Err(io::Error::other(windows::core::Error::from_hresult(filled).message()));
    }
    let mut submenus = Vec::new();
    let items = shell_items::tidy(read_items(&session.menu, popup, &mut submenus));
    session.submenus = submenus;
    if !shell_items::load_is_current(&LATEST_LOAD, request_id) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "меню устарело"));
    }
    slot.replace(token, session);
    Ok((token, items))
}

/// Reads the Explorer menu of `paths` (all in one folder) for Papka's own
/// menu. Returns a token for `invoke` and the commands; those Papka has
/// itself (open, cut, copy, delete, rename) are left out. The menu object
/// lives on the dedicated Shell STA worker thread until the next `load`,
/// `release`, or matching `release_if`. Safe to call from a background thread.
pub fn load(owner: isize, paths: &[PathBuf], extended: bool) -> io::Result<(u64, Vec<Item>)> {
    let request_id = LATEST_LOAD.fetch_add(1, Ordering::AcqRel) + 1;
    if paths.is_empty() {
        send_if_running(Request::Release);
        return Ok((0, Vec::new()));
    }
    let (reply, reply_rx) = mpsc::sync_channel(1);
    send(Request::Load { owner, paths: paths.to_vec(), extended, request_id, reply })?;
    reply_rx.recv().map_err(|_| io::Error::other("поток меню Проводника завершился"))?
}

/// Runs a command of the menu read by `load` on the dedicated Shell STA
/// worker thread. Safe to call from a background thread.
pub fn invoke(token: u64, command: u32) -> io::Result<()> {
    if token == 0 {
        return Err(io::Error::other("меню устарело — откройте его заново"));
    }
    let mut point = POINT::default();
    let _ = unsafe { GetCursorPos(&mut point) };
    let (reply, reply_rx) = mpsc::sync_channel(1);
    if !send_if_running(Request::Invoke { token, command, point: (point.x, point.y), reply }) {
        return Err(io::Error::other("меню устарело — откройте его заново"));
    }
    reply_rx.recv().map_err(|_| io::Error::other("поток меню Проводника завершился"))?
}

/// Reads submenu `number` of the menu read by `load`, when the user
/// unfolds it: the handler fills it as it does for a submenu on screen.
/// Runs on the dedicated Shell STA worker thread.
pub fn expand(token: u64, number: usize) -> io::Result<Vec<Item>> {
    if token == 0 {
        return Err(io::Error::other("меню устарело — откройте его заново"));
    }
    let (reply, reply_rx) = mpsc::sync_channel(1);
    if !send_if_running(Request::Expand { token, number, reply }) {
        return Err(io::Error::other("меню устарело — откройте его заново"));
    }
    reply_rx.recv().map_err(|_| io::Error::other("поток меню Проводника завершился"))?
}

/// Forgets the menu read by `load` and cancels any queued earlier load.
pub fn release() {
    LATEST_LOAD.fetch_add(1, Ordering::AcqRel);
    send_if_running(Request::Release);
}

/// Forgets the menu read by `load` only if its token still matches `token`.
pub fn release_if(token: u64) {
    if token == 0 { return; }
    send_if_running(Request::ReleaseIf(token));
}

fn invoke_offset(menu: &IContextMenu, owner: HWND, offset: usize, directory: Option<&std::path::Path>, point: POINT) -> io::Result<bool> {
    use std::os::windows::ffi::OsStrExt;
    let error = |e: windows::core::Error| io::Error::other(e.message());
    let directory = directory.map(crate::path_utils::normalize_extended_path);
    let directory_wide: Option<Vec<u16>> = directory.as_ref()
        .map(|path| path.as_os_str().encode_wide().chain(Some(0)).collect());
    // The ANSI copy only when it is exact; handlers that honour Unicode read the wide one.
    let directory_ansi: Option<Vec<u8>> = directory.as_ref()
        .and_then(|path| path.to_str()).filter(|text| text.is_ascii())
        .map(|text| text.bytes().chain(Some(0)).collect());
    let info = CMINVOKECOMMANDINFOEX {
        cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        fMask: CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE,
        hwnd: owner,
        // A command offset in place of a verb name, as MAKEINTRESOURCE does.
        lpVerb: PCSTR(offset as *const u8),
        lpVerbW: PCWSTR(offset as *const u16),
        lpDirectory: directory_ansi.as_ref().map_or(PCSTR::null(), |text| PCSTR(text.as_ptr())),
        lpDirectoryW: directory_wide.as_ref().map_or(PCWSTR::null(), |text| PCWSTR(text.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ptInvoke: point,
        ..Default::default()
    };
    unsafe { menu.InvokeCommand(&info as *const CMINVOKECOMMANDINFOEX as *const CMINVOKECOMMANDINFO) }
        .map(|_| true).map_err(error)
}

/// The menu Explorer shows on the empty space of `folder`: "New", "Paste",
/// "Open in Terminal", "Properties" and the like.
pub fn show_background(owner: isize, folder: &std::path::Path, extended: bool) -> io::Result<bool> {
    use std::os::windows::ffi::OsStrExt;
    let folder_path = folder;
    let error = |e: windows::core::Error| io::Error::other(e.message());
    let owner = HWND(owner as *mut _);
    let name: Vec<u16> = crate::path_utils::normalize_extended_path(folder).as_os_str()
        .encode_wide().chain(Some(0)).collect();
    let mut pidl = std::ptr::null_mut();
    unsafe { SHParseDisplayName(PCWSTR(name.as_ptr()), None, &mut pidl, 0, None) }.map_err(error)?;
    let result = (|| {
        let mut child = std::ptr::null_mut();
        let parent: IShellFolder = unsafe { SHBindToParent(pidl, Some(&mut child)) }.map_err(error)?;
        let folder: IShellFolder = unsafe { parent.BindToObject(child, None) }.map_err(error)?;
        let menu: IContextMenu = unsafe { folder.CreateViewObject(owner) }.map_err(error)?;
        run(owner, menu, extended, Some(folder_path), true)
    })();
    unsafe { ILFree(Some(pidl)) };
    result
}

/// `directory` is the folder the command runs in: background verbs such as
/// "Open PowerShell here" or "Open with Code" take their `%V` from it, and
/// without it Windows reports that no application is associated.
fn run(owner: HWND, menu: IContextMenu, extended: bool, directory: Option<&std::path::Path>, background: bool) -> io::Result<bool> {
    let error = |e: windows::core::Error| io::Error::other(e.message());
    let directory = directory.map(crate::path_utils::normalize_extended_path);

    struct MenuGuard(HMENU);
    impl Drop for MenuGuard {
        fn drop(&mut self) { unsafe { let _ = DestroyMenu(self.0); } }
    }
    struct WindowGuard(HWND);
    impl Drop for WindowGuard {
        fn drop(&mut self) { unsafe { let _ = DestroyWindow(self.0); } }
    }
    struct ActiveGuard;
    impl Drop for ActiveGuard {
        fn drop(&mut self) { ACTIVE.with(|active| *active.borrow_mut() = None); }
    }

    let popup = MenuGuard(unsafe { CreatePopupMenu() }.map_err(error)?);
    let flags = CMF_NORMAL | CMF_EXPLORE | if extended { CMF_EXTENDEDVERBS } else { 0 };
    let filled = unsafe { menu.QueryContextMenu(popup.0, 0, FIRST_COMMAND, LAST_COMMAND, flags) };
    if filled.is_err() {
        return Err(io::Error::other(windows::core::Error::from_hresult(filled).message()));
    }

    // A hidden window owned by ours receives the menu's messages and passes
    // them to the handler, so submenus fill in.
    let instance = unsafe { GetModuleHandleW(None) }.map_err(error)?;
    let class = w!("PapkaShellMenu");
    let window_class = WNDCLASSW { lpfnWndProc: Some(helper_proc), hInstance: instance.into(), lpszClassName: class, ..Default::default() };
    unsafe { RegisterClassW(&window_class) };
    let helper = WindowGuard(unsafe {
        CreateWindowExW(WINDOW_EX_STYLE(0), class, w!(""), WS_POPUP, 0, 0, 0, 0, Some(owner), None, Some(instance.into()), None)
    }.map_err(error)?);

    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point) }.map_err(error)?;
    ACTIVE.with(|active| *active.borrow_mut() = Some(menu.clone()));
    let _active = ActiveGuard;
    let chosen = unsafe {
        let _ = SetForegroundWindow(helper.0);
        TrackPopupMenuEx(popup.0, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, point.x, point.y, helper.0, None).0 as u32
    };
    let result = if chosen >= FIRST_COMMAND {
        let offset = (chosen - FIRST_COMMAND) as usize;
        // A plain registry verb on the folder's empty space runs here with
        // the folder filled in; anything else goes to its own handler.
        let ran_here = background && directory.as_deref().is_some_and(|folder| {
            verb(&menu, offset).and_then(|verb| background_command(&verb))
                .is_some_and(|template| launch(&template, folder))
        });
        if ran_here { Ok(true) } else { invoke_offset(&menu, owner, offset, directory.as_deref(), point) }
    } else {
        Ok(false)
    };
    drop(_active);
    drop(popup);
    drop(helper);
    unsafe { let _ = SetForegroundWindow(owner); }
    result
}

/// The help text of a menu command, for lines without a label.
fn help_text(menu: &IContextMenu, offset: usize) -> Option<String> {
    let mut buffer = [0u16; 256];
    unsafe { menu.GetCommandString(offset, GCS_HELPTEXTW, None, PSTR(buffer.as_mut_ptr().cast()), buffer.len() as u32) }.ok()?;
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..end])).filter(|text| !text.trim().is_empty())
}

/// The language-independent name of a menu command ("Powershell", "git_shell").
fn verb(menu: &IContextMenu, offset: usize) -> Option<String> {
    let mut buffer = [0u16; 256];
    unsafe { menu.GetCommandString(offset, GCS_VERBW, None, PSTR(buffer.as_mut_ptr().cast()), buffer.len() as u32) }.ok()?;
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    let verb = String::from_utf16_lossy(&buffer[..end]);
    (!verb.is_empty() && !verb.contains(['\\', '/'])).then_some(verb)
}

fn registry_string(key: &str, value: Option<&str>) -> Option<String> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CLASSES_ROOT, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ};
    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let key = wide(key);
    let value = value.map(wide);
    let value_ptr = value.as_ref().map_or(std::ptr::null(), |value| value.as_ptr());
    let mut size = 0u32;
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
    if unsafe { RegGetValueW(HKEY_CLASSES_ROOT, key.as_ptr(), value_ptr, flags, std::ptr::null_mut(), std::ptr::null_mut(), &mut size) } != 0 {
        return None;
    }
    let mut buffer = vec![0u16; (size as usize).div_ceil(2) + 1];
    let mut size = (buffer.len() * 2) as u32;
    if unsafe { RegGetValueW(HKEY_CLASSES_ROOT, key.as_ptr(), value_ptr, flags, std::ptr::null_mut(), buffer.as_mut_ptr().cast(), &mut size) } != 0 {
        return None;
    }
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..end]))
}

/// The command line of a static background verb; `None` when a COM handler
/// (DelegateExecute) does the work.
fn background_command(verb: &str) -> Option<String> {
    let key = format!(r"Directory\Background\shell\{verb}\command");
    if registry_string(&key, Some("DelegateExecute")).is_some() { return None; }
    registry_string(&key, None).filter(|command| !command.trim().is_empty())
}

fn launch(template: &str, folder: &std::path::Path) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_CONSOLE: u32 = 0x10;
    let folder = crate::path_utils::normalize_extended_path(folder);
    let Some((program, arguments)) = crate::shell_verb::expand(template, &folder.to_string_lossy()) else { return false };
    std::process::Command::new(program).raw_arg(arguments).current_dir(&folder)
        .creation_flags(CREATE_NEW_CONSOLE).spawn().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};

    /// Reads the real menu of a file: nothing is chosen, nothing changes.
    #[test]
    fn the_menu_of_a_file_reads_as_data_and_is_tied_to_its_token() {
        unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Estimate KR1.txt");
        std::fs::write(&file, b"x").unwrap();
        let (token, items) = load(0, &[file.clone()], false).unwrap();
        assert!(token != 0);
        for item in &items {
            assert!(item.separator || !item.label.is_empty(), "{item:?}");
            assert!(!item.label.contains('&') || item.label.contains(" & "), "{item:?}");
        }
        // Another menu read meanwhile makes the first token stale.
        let (second, _) = load(0, &[file.clone()], false).unwrap();
        assert!(second != token);
        assert!(invoke(token, 0).is_err());
        release_if(token);
        assert!(expand(second, usize::MAX).unwrap_err().to_string().contains("нет такого подменю"));
        release_if(second);
        assert!(invoke(second, 0).is_err(), "released");
        let (third, _) = load(0, &[file], false).unwrap();
        assert!(third != second);
        release();
        assert!(invoke(third, 0).is_err(), "released");
        assert_eq!(load(0, &[], false).unwrap().1, Vec::new());
    }
}
