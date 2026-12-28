//! Shared SQLite tuning (WAL mode for concurrent readers/writers) and safe
//! quarantine-and-recreate recovery for rebuildable local databases.
use rusqlite::{Connection, ErrorCode};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Enables WAL mode once on database open so concurrent Papka windows and
/// background workers do not stall each other on read/write contention.
pub(crate) fn enable_wal(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("PRAGMA journal_mode = WAL;")
}

/// Per-connection durability setting: `FULL` for the operation journal,
/// `NORMAL` for cache/index/preference databases (safe under WAL).
pub(crate) fn set_synchronous(conn: &Connection, full: bool) -> rusqlite::Result<()> {
    conn.execute_batch(if full {
        "PRAGMA synchronous = FULL;"
    } else {
        "PRAGMA synchronous = NORMAL;"
    })
}

pub(crate) fn is_corrupt(err: &rusqlite::Error) -> bool {
    matches!(
        err,
        rusqlite::Error::SqliteFailure(e, _)
            if matches!(e.code, ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
    )
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

/// Moves a corrupt database file (and its WAL/SHM sidecars if present) aside
/// under a `.corrupt-<ms>` suffix instead of deleting user data.
pub(crate) fn quarantine_corrupt(path: &Path) -> io::Result<()> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let suffix = format!(".corrupt-{stamp}");
    if path.exists() {
        fs::rename(path, sidecar(path, &suffix))?;
    }
    for extra in ["-wal", "-shm", "-journal"] {
        let src = sidecar(path, extra);
        if src.exists() {
            let _ = fs::rename(&src, sidecar(&src, &suffix));
        }
    }
    Ok(())
}

/// Runs `init`, and if SQLite reports a corrupt/non-database file, moves the
/// damaged file aside and retries once with a fresh database.
pub(crate) fn open_recoverable<T>(
    path: &Path,
    init: impl Fn() -> rusqlite::Result<T>,
) -> io::Result<T> {
    match init() {
        Ok(value) => Ok(value),
        Err(err) if is_corrupt(&err) && path.is_file() => {
            quarantine_corrupt(path)?;
            init().map_err(io::Error::other)
        }
        Err(err) => Err(io::Error::other(err)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_cache_database_is_quarantined_and_reopened_in_wal() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("cache.sqlite3");
        fs::write(&db, b"definitely not a valid sqlite database header").unwrap();

        let mode: String = open_recoverable(&db, || {
            let conn = Connection::open(&db)?;
            enable_wal(&conn)?;
            set_synchronous(&conn, false)?;
            conn.execute_batch("CREATE TABLE IF NOT EXISTS items(id INTEGER PRIMARY KEY);")?;
            conn.query_row("PRAGMA journal_mode;", [], |row| row.get(0))
        })
        .unwrap();

        assert_eq!(mode.to_lowercase(), "wal");
        let quarantined: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
            .collect();
        assert_eq!(quarantined.len(), 1);
    }
}
