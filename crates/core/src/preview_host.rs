//! Owned helper processes. Job resource limits are not a security sandbox.
use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

pub fn supports_document(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            [
                "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "rtf", "odt", "ods", "odp",
            ]
            .contains(&ext.to_ascii_lowercase().as_str())
        })
}
pub fn validate_document(path: &Path) -> io::Result<PathBuf> {
    crate::folder_copy::reject_link(path)?;
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() || !supports_document(path) || meta.len() > 64 * 1024 * 1024 {
        return Err(io::Error::other(
            "Предпросмотр поддерживает PDF/Office до 64 МБ. Откройте файл обычной командой.",
        ));
    }
    crate::path_utils::canonical(path)
}

pub struct PreviewProcess {
    child: Option<Child>,
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
}
impl PreviewProcess {
    fn spawn(command: &mut Command) -> io::Result<Self> {
        Self::spawn_output(command, Stdio::null())
    }
    fn spawn_output(command: &mut Command, output: Stdio) -> io::Result<Self> {
        command
            .stdin(Stdio::null())
            .stdout(output)
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
            use windows_sys::Win32::System::JobObjects::*;
            unsafe {
                let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if handle.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let job = OwnedHandle::from_raw_handle(handle);
                let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                limits.BasicLimitInformation.LimitFlags =
                    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
                limits.ProcessMemoryLimit = 256 * 1024 * 1024;
                if SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    &limits as *const _ as *const _,
                    std::mem::size_of_val(&limits) as u32,
                ) == 0
                {
                    return Err(io::Error::last_os_error());
                }
                let mut child = suspended_child(command)?;
                if AssignProcessToJobObject(handle, child.as_raw_handle()) == 0 {
                    let error = io::Error::last_os_error();
                    let _ = child.kill();
                    reap(child);
                    return Err(error);
                }
                if let Err(error) = resume_child(&child) {
                    let _ = child.kill();
                    reap(child);
                    return Err(error);
                }
                Ok(Self {
                    child: Some(child),
                    _job: job,
                })
            }
        }
        #[cfg(not(windows))]
        {
            Ok(Self {
                child: Some(command.spawn()?),
            })
        }
    }
    pub fn document(exe: &Path, path: &Path) -> io::Result<Self> {
        let path = validate_document(path)?;
        #[cfg(not(windows))]
        {
            let _ = (exe, path);
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Предпросмотр документов требует Windows",
            ))
        }
        #[cfg(windows)]
        {
            Self::spawn(Command::new(exe).arg("--preview-document").arg(path))
        }
    }
    pub fn stop(&mut self) {
        self.stop_nonblocking();
    }
    pub fn stop_nonblocking(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            reap(child);
        }
    }
    /// Exit status if the helper window was closed (by the user or by an
    /// error) without us stopping it; `None` while it is still open or
    /// after `stop`. Never blocks.
    pub fn exited(&mut self) -> io::Result<Option<std::process::ExitStatus>> {
        let Some(child) = self.child.as_mut() else { return Ok(None) };
        let status = child.try_wait()?;
        if status.is_some() {
            // Already reaped: nothing left to kill or wait for on drop.
            self.child = None;
        }
        Ok(status)
    }

    pub fn finished(&mut self) -> io::Result<bool> {
        self.child.as_mut().map_or(Ok(true), |child| {
            child.try_wait().map(|status| status.is_some())
        })
    }
    fn wait_until(&mut self, timeout: Duration, current: impl Fn() -> bool) -> io::Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            if !current() {
                self.stop_nonblocking();
                return Err(io::Error::from(io::ErrorKind::Interrupted));
            }
            if let Some(status) = self
                .child
                .as_mut()
                .ok_or_else(|| io::Error::other("Preview already stopped"))?
                .try_wait()?
            {
                // try_wait already reaped it. Drop must not start another
                // reaper thread for every successfully decoded picture.
                self.child = None;
                return if status.success() {
                    Ok(())
                } else {
                    Err(io::Error::other(
                        "Обработчик предпросмотра завершился с ошибкой",
                    ))
                };
            }
            if Instant::now() >= deadline {
                self.stop();
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Обработчик миниатюры не ответил за 5 секунд",
                ));
            }
            #[cfg(windows)]
            if let Some(child) = self.child.as_ref() {
                use std::os::windows::io::AsRawHandle;
                unsafe {
                    windows_sys::Win32::System::Threading::WaitForSingleObject(
                        child.as_raw_handle() as _,
                        25,
                    );
                }
            }
            #[cfg(not(windows))]
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}
impl Drop for PreviewProcess {
    fn drop(&mut self) {
        self.stop();
    }
}

fn reap(mut child: Child) {
    std::thread::spawn(move || {
        let _ = child.wait();
    });
}

#[cfg(windows)]
fn suspended_child(command: &mut Command) -> io::Result<Child> {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED};
    command
        .creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED)
        .spawn()
}

#[cfg(windows)]
fn resume_child(child: &Child) -> io::Result<()> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First,
                Thread32Next,
            },
            Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME},
        },
    };
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let _snapshot = OwnedHandle::from_raw_handle(snapshot);
        let mut entry = THREADENTRY32::default();
        entry.dwSize = std::mem::size_of_val(&entry) as u32;
        let mut found = Thread32First(snapshot, &mut entry);
        while found != 0 {
            if entry.th32OwnerProcessID == child.id() {
                let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                if thread.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let _thread = OwnedHandle::from_raw_handle(thread);
                if ResumeThread(thread) == u32::MAX {
                    return Err(io::Error::last_os_error());
                }
                return Ok(());
            }
            found = Thread32Next(snapshot, &mut entry);
        }
        Err(io::Error::other("Suspended preview thread was not found"))
    }
}

/// Background only; the helper owns all Shell/decoder work.
pub fn isolated_thumbnail(exe: &Path, path: &Path, edge: u32) -> io::Result<PathBuf> {
    isolated_thumbnail_while(exe, path, edge, || true)
}

/// Quick Look can retire a request even while the Shell helper is running.
pub fn isolated_thumbnail_while(exe: &Path, path: &Path, edge: u32, current: impl Fn() -> bool) -> io::Result<PathBuf> {
    if !current() { return Err(io::Error::from(io::ErrorKind::Interrupted)); }
    crate::thumbnail::validate_bitmap(1, 1, edge)?;
    crate::folder_copy::reject_link(path)?;
    let target = crate::thumbnail::cache_path(&crate::thumbnail::cache_dir(), path, edge)?;
    if crate::thumbnail::validate_cached(&target, edge).is_ok() {
        return Ok(target);
    }
    if !current() { return Err(io::Error::from(io::ErrorKind::Interrupted)); }
    let mut child = PreviewProcess::spawn(
        Command::new(exe)
            .arg("--preview-thumbnail")
            .arg(path)
            .arg(edge.to_string()),
    )?;
    child.wait_until(Duration::from_secs(5), current)?;
    crate::thumbnail::validate_cached(&target, edge)?;
    Ok(target)
}

/// Pipe text to the parent without leaving a copy of the document on disk.
pub fn pdf_text(exe: &Path, path: &Path, index: u32) -> Option<crate::pdf_text::Page> {
    pdf_text_while(exe, path, index, || true)
}

pub fn pdf_text_while(exe: &Path, path: &Path, index: u32, current: impl Fn() -> bool) -> Option<crate::pdf_text::Page> {
    use std::io::Read;
    if !current() { return None; }
    let mut child = PreviewProcess::spawn_output(
        Command::new(exe).arg("--preview-pdf-text").arg(path).arg(index.to_string()),
        Stdio::piped(),
    ).ok()?;
    let pipe = child.child.as_mut()?.stdout.take()?;
    let reader = std::thread::Builder::new().spawn(move || {
        let mut bytes = Vec::new();
        pipe.take(4 * 1024 * 1024).read_to_end(&mut bytes).ok()?;
        Some(bytes)
    }).ok()?;
    child.wait_until(Duration::from_secs(5), current).ok()?;
    serde_json::from_slice(&reader.join().ok()??).ok()
}

/// Called before GPUI startup; no ordinary file-open arguments are intercepted.
pub fn helper_main(args: &[OsString]) -> Option<i32> {
    let flag = args.first()?.to_str()?;
    match flag {
        "--preview-pdf-text" => {
            let ok = args.len() == 3 && args[2].to_str().and_then(|s| s.parse().ok())
                .and_then(|index| crate::pdf_text::helper(Path::new(&args[1]), index)).is_some();
            Some(if ok { 0 } else { 1 })
        }
        "--preview-thumbnail" => {
            let succeeded = if args.len() == 3 {
                args[2]
                    .to_str()
                    .and_then(|s| s.parse().ok())
                    .is_some_and(|edge| {
                        crate::thumbnail::thumbnail(Path::new(&args[1]), edge).is_ok()
                    })
            } else {
                false
            };
            Some(if succeeded { 0 } else { 1 })
        }
        "--preview-document" => {
            #[cfg(windows)]
            {
                Some(if args.len() == 2 {
                    crate::document_preview::show(Path::new(&args[1]))
                } else {
                    1
                })
            }
            #[cfg(not(windows))]
            {
                Some(1)
            }
        }
        _ => None,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[test]
    fn retiring_a_page_stops_its_text_helper_before_timeout() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("slow-helper");
        let marker = dir.path().join("started");
        std::fs::write(&exe, "#!/bin/sh\necho $$ > \"$2\"\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
        let start = Instant::now();
        assert!(pdf_text_while(&exe, &marker, 0, || !marker.exists()).is_none());
        assert!(marker.exists(), "exercise an already running helper");
        assert!(start.elapsed() < Duration::from_secs(3), "cancelled request occupied the worker until timeout");
    }

    #[test]
    fn a_completed_helper_has_already_been_reaped() {
        let mut child = PreviewProcess::spawn(&mut Command::new("true")).unwrap();
        child.wait_until(Duration::from_secs(5), || true).unwrap();
        assert!(child.child.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn hung_child_is_killed_and_reaped_at_deadline() {
        let mut child = PreviewProcess::spawn(Command::new("/bin/sleep").arg("30")).unwrap();
        assert_eq!(
            child
                .wait_until(Duration::from_millis(50), || true)
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
        assert!(child.finished().unwrap());
    }
    #[test]
    fn nonblocking_stop_transfers_reaping_off_the_caller() {
        let mut process = PreviewProcess::spawn(Command::new("/bin/sleep").arg("30")).unwrap();
        let pid = process.child.as_ref().unwrap().id();
        process.stop_nonblocking();
        assert!(process.finished().unwrap());
        let deadline = Instant::now() + Duration::from_secs(1);
        while Path::new(&format!("/proc/{pid}")).exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
    }

    #[test]
    fn exited_reports_a_helper_that_closed_by_itself() {
        let mut quick = PreviewProcess::spawn(Command::new("sh").args(["-c", "exit 3"])).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let status = loop {
            if let Some(status) = quick.exited().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "helper did not exit");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(status.code(), Some(3));
        // Reported once; afterwards there is nothing left to watch.
        assert!(quick.exited().unwrap().is_none());

        let mut running = PreviewProcess::spawn(Command::new("sleep").arg("5")).unwrap();
        assert!(running.exited().unwrap().is_none());
        running.stop();
        assert!(running.exited().unwrap().is_none());
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    #[test]
    fn helper_does_not_run_before_containment() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("ran.txt");
        let mut command = Command::new("cmd.exe");
        command.args(["/C", "echo ran>"]).arg(&marker);
        let mut child = suspended_child(&mut command).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(!marker.exists());
        let _ = child.kill();
        let _ = child.wait();
    }

}
