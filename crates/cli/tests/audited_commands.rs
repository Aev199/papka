//! Integration tests for the actual fmctl binary and its shared audit gate.
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

// The CLI and the fixture must point to the same journal even when the
// workspace was built for the isolated desktop acceptance profile.
const PROFILE: &str = if filemanager_core::path_utils::TEST_PROFILE { "Papka-Test" } else { "Papka" };

fn fmctl(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fmctl"))
        .env("LOCALAPPDATA", root)
        .args(args)
        .output()
        .expect("Run compiled fmctl")
}

#[test]
fn copy_creates_audited_sqlite_record_without_old_versions() {
    let sandbox = tempfile::tempdir().unwrap();
    let src = sandbox.path().join("source.txt");
    let dst = sandbox.path().join("target.txt");
    fs::write(&src, b"temporary test data").unwrap();
    let result = fmctl(sandbox.path(), &[
        "copy", src.to_str().unwrap(), dst.to_str().unwrap()
    ]);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert_eq!(fs::read(&dst).unwrap(), b"temporary test data");

    let database = sandbox.path().join(PROFILE).join("operation-queue.sqlite3");
    assert!(database.is_file(), "copy must create its own audit database");
    let journal = filemanager_core::operation_journal::OperationJournal::open(&database).unwrap();
    assert!(journal.unresolved(30).unwrap().is_empty());
    let sqlite = fs::read(database).unwrap();
    assert!(!sqlite.windows(b"temporary test data".len())
        .any(|part| part == b"temporary test data"));
}

#[test]
fn corrupted_journal_refuses_cli_mutation_without_touching_files() {
    let sandbox = tempfile::tempdir().unwrap();
    let settings = sandbox.path().join(PROFILE);
    fs::create_dir(&settings).unwrap();
    fs::write(settings.join("operation-queue.sqlite3"), b"corrupt SQLite").unwrap();
    let src = sandbox.path().join("source.txt");
    let dst = sandbox.path().join("target.txt");
    fs::write(&src, b"keep").unwrap();

    let result = fmctl(sandbox.path(), &[
        "move", src.to_str().unwrap(), dst.to_str().unwrap()
    ]);
    assert!(!result.status.success());
    assert_eq!(fs::read(&src).unwrap(), b"keep");
    assert!(!dst.exists());
}

#[test]
fn destination_collision_refuses_to_overwrite() {
    let sandbox = tempfile::tempdir().unwrap();
    let src = sandbox.path().join("original.txt");
    let dst = sandbox.path().join("existing.txt");
    fs::write(&src, b"source").unwrap();
    fs::write(&dst, b"existing").unwrap();
    let result = fmctl(sandbox.path(), &[
        "copy", src.to_str().unwrap(), dst.to_str().unwrap()
    ]);
    assert!(!result.status.success());
    assert_eq!(fs::read(&src).unwrap(), b"source");
    assert_eq!(fs::read(&dst).unwrap(), b"existing");
}

#[test]
fn extra_arguments_never_change_files_or_start_an_audit_job() {
    let sandbox = tempfile::tempdir().unwrap();
    let root = sandbox.path();
    let src = root.join("source file.txt");
    let short = root.join("short");
    fs::write(&src, b"keep").unwrap();
    let source = src.to_str().unwrap();
    let destination = short.to_str().unwrap();
    for args in [
        ["move", source, destination, "name.txt"],
        ["copy", source, destination, "name.txt"],
        ["rename", source, destination, "name.txt"],
        ["mkdir", root.to_str().unwrap(), "short", "name"],
        ["trash", source, "--confirm", "another.txt"],
    ] {
        let result = fmctl(root, &args);
        assert!(!result.status.success(), "{args:?} incorrectly succeeded");
        assert!(String::from_utf8_lossy(&result.stderr).contains("Unexpected argument"), "{args:?}");
        assert_eq!(fs::read(&src).unwrap(), b"keep");
        assert!(!short.exists());
        assert!(!root.join("Papka").exists() && !root.join("Papka-Test").exists());
    }

    // A quoted path arrives as one argument, including the spaces.
    let full = root.join("short name.txt");
    let result = fmctl(root, &["move", source, full.to_str().unwrap()]);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert_eq!(fs::read(full).unwrap(), b"keep");
    assert!(!src.exists());
    assert!(!short.exists());
}
