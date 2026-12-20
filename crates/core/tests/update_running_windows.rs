#![cfg(windows)]

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use filemanager_core::update::{install, previous_path, rollback, sha256_hex};

const CHILD_ENV: &str = "PAPKA_RUNNING_UPDATE_FIXTURE";

// The child runs from the fixture path itself, so Windows holds that image
// open while the parent renames it. It exits only when the parent releases it.
#[test]
fn fixture_child() {
    let Ok(prefix) = std::env::var(CHILD_ENV) else {
        return;
    };
    let prefix = PathBuf::from(prefix);
    fs::write(prefix.with_extension("ready"), b"ready").unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !prefix.with_extension("stop").exists() {
        assert!(Instant::now() < deadline, "fixture parent timed out");
        thread::sleep(Duration::from_millis(20));
    }
}

struct Running(Child, PathBuf);
impl Running {
    fn start(exe: &Path, marker: &Path) -> Self {
        let child = Command::new(exe)
            .args(["--exact", "fixture_child", "--nocapture"])
            .env(CHILD_ENV, marker)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("launch fixture EXE");
        let mut running = Self(child, marker.to_owned());
        let deadline = Instant::now() + Duration::from_secs(10);
        while !marker.with_extension("ready").exists() {
            if let Some(status) = running.0.try_wait().unwrap() {
                panic!("fixture exited before ready: {status}");
            }
            assert!(Instant::now() < deadline, "fixture did not become ready");
            thread::sleep(Duration::from_millis(20));
        }
        running
    }
    fn stop(&mut self) {
        let _ = fs::write(self.1.with_extension("stop"), b"stop");
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            if Instant::now() >= deadline {
                let _ = self.0.kill();
                let _ = self.0.wait();
                panic!("fixture failed to stop");
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

#[test]
fn install_restart_and_rollback_while_old_image_is_running() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("Papka.exe");
    let test_binary = std::env::current_exe().unwrap();
    let original = fs::read(&test_binary).unwrap();
    // A PE overlay distinguishes versions while preserving an executable image.
    let mut next = original.clone();
    next.extend_from_slice(b"PAPKA-RC8-VERSION-B");
    fs::write(&exe, &original).unwrap();

    let mut old = Running::start(&exe, &dir.path().join("old-child"));
    install(&exe, &next, &sha256_hex(&next)).unwrap();
    assert_eq!(fs::read(&exe).unwrap(), next);
    assert_eq!(fs::read(previous_path(&exe)).unwrap(), original);
    old.stop();

    let mut new = Running::start(&exe, &dir.path().join("new-child"));
    rollback(&exe).unwrap();
    assert_eq!(fs::read(&exe).unwrap(), original);
    assert_eq!(fs::read(previous_path(&exe)).unwrap(), next);
    new.stop();
    Running::start(&exe, &dir.path().join("restored-child")).stop();
}
