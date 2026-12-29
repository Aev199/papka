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
pub(crate) fn quarantine_corrupt(path: &Path) -> io::Result<PathBuf> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let suffix = format!(".corrupt-{stamp}");
    let saved = sidecar(path, &suffix);
    // Keep the corrupt main file in place until every sidecar is safe.
    // A failed rename must never attach an old WAL to a fresh database.
    for extra in ["-wal", "-shm", "-journal"] {
        let src = sidecar(path, extra);
        if src.try_exists()? {
            fs::rename(&src, sidecar(&src, &suffix))?;
        }
    }
    fs::rename(path, &saved)?;
    Ok(saved)
}

/// Runs `init`, and if SQLite reports a corrupt/non-database file, moves the
/// damaged file aside and retries once with a fresh database.
pub(crate) fn open_recoverable<T>(
    path: &Path,
    init: impl Fn() -> rusqlite::Result<T>,
) -> io::Result<T> {
    open_with_notice(path, init).map(|(value, _)| value)
}

pub(crate) fn open_with_notice<T>(
    path: &Path, init: impl Fn() -> rusqlite::Result<T>,
) -> io::Result<(T, Option<PathBuf>)> {
    match init() {
        Ok(value) => Ok((value, None)),
        Err(err) if is_corrupt(&err) && path.is_file() => {
            let saved = quarantine_corrupt(path)?;
            init().map(|value| (value, Some(saved.clone()))).map_err(|e|
                io::Error::other(format!("{e}. Прежняя база: {}", saved.display())))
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
