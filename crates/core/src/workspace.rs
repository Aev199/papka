//! Lightweight, explicit workspace bookmarks. File contents are never stored.
use crate::panes::{Workspace, Group, GroupId, Node, Tab, ViewMode, MAX_GROUPS, MAX_RESTORED_TABS};
use rusqlite::OptionalExtension;
use rusqlite::{params, Connection};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The window restored at startup.
pub const SESSION: &str = "Default";
/// Return point of the earlier window-wide project model.
const LEGACY_RETURN: &str = "__project_return__";

const SCHEMA_VERSION: i64 = 1;

#[derive(Clone)]
pub struct WorkspaceStore {
    conn: std::sync::Arc<std::sync::Mutex<Connection>>,
    secondary: bool,
    recovered_from: Option<PathBuf>,
}

/// "p-" and 16 hex digits, unlike any other project's: the name, the
/// time and the process's own random seed go into it.
fn new_project_id(name: &str) -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write(name.as_bytes());
    hasher.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_nanos()));
    hasher.write_u32(std::process::id());
    format!("p-{:016x}", hasher.finish())
}

fn db_error(err: rusqlite::Error) -> io::Error {
    io::Error::other(err)
}

impl WorkspaceStore {
    pub fn default_path() -> PathBuf {
        crate::path_utils::app_data_dir().join("workspaces.sqlite3")
    }

    pub fn recovered_from(&self) -> Option<&Path> {
        self.recovered_from.as_deref()
    }

    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let (conn, recovered_from) = crate::sqlite_util::open_with_notice(&path, || {
            let conn = Connection::open(&path)?;
            conn.busy_timeout(std::time::Duration::from_secs(5))?;
            crate::sqlite_util::set_synchronous(&conn, false)?;
            conn.execute_batch("PRAGMA foreign_keys = ON;")?;
            crate::sqlite_util::enable_wal(&conn)?;
            let user_version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
            if user_version < SCHEMA_VERSION {
                // BEGIN IMMEDIATE serializes migration across simultaneous app starts.
                conn.execute_batch("BEGIN IMMEDIATE;
                    CREATE TABLE IF NOT EXISTS workspaces (
                        name TEXT PRIMARY KEY,
                        active_tab INTEGER NOT NULL,
                        miller_mode INTEGER NOT NULL
                    );
                    CREATE TABLE IF NOT EXISTS workspace_tabs (
                        workspace_name TEXT NOT NULL,
                        position INTEGER NOT NULL,
                        left_path TEXT NOT NULL,
                        right_path TEXT,
                        focus_right INTEGER NOT NULL,
                        pinned INTEGER NOT NULL DEFAULT 0,
                        PRIMARY KEY (workspace_name, position),
                        FOREIGN KEY (workspace_name) REFERENCES workspaces(name) ON DELETE CASCADE
                    );
                ")?;
                let has_pin = {
                    let mut stmt = conn.prepare("PRAGMA table_info(workspace_tabs)")?;
                    let cols = stmt.query_map([], |row| row.get::<_, String>(1))?;
                    cols.collect::<Result<Vec<_>, _>>()?.iter().any(|name| name == "pinned")
                };
                if !has_pin { conn.execute_batch("ALTER TABLE workspace_tabs ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;")?; }
                let has_group = {
                    let mut stmt = conn.prepare("PRAGMA table_info(workspace_tabs)")?;
                    let cols = stmt.query_map([], |row| row.get::<_, String>(1))?;
                    cols.collect::<Result<Vec<_>, _>>()?.iter().any(|name| name == "group_id")
                };
                if !has_group {
                    // Rebuild the old global-position primary key for per-group positions.
                    conn.execute_batch("ALTER TABLE workspace_tabs RENAME TO workspace_tabs_legacy;
                        CREATE TABLE workspace_tabs (
                            workspace_name TEXT NOT NULL, group_id INTEGER NOT NULL DEFAULT 0,
                            position INTEGER NOT NULL, left_path TEXT NOT NULL, right_path TEXT,
                            focus_right INTEGER NOT NULL, pinned INTEGER NOT NULL DEFAULT 0,
                            PRIMARY KEY(workspace_name,group_id,position),
                            FOREIGN KEY(workspace_name) REFERENCES workspaces(name) ON DELETE CASCADE);
                        INSERT INTO workspace_tabs SELECT workspace_name,0,position,left_path,right_path,focus_right,pinned FROM workspace_tabs_legacy;
                        DROP TABLE workspace_tabs_legacy;")?;
                }
                conn.execute_batch("CREATE TABLE IF NOT EXISTS workspace_groups (
                    workspace_name TEXT NOT NULL, group_id INTEGER NOT NULL, active_tab INTEGER NOT NULL,
                    PRIMARY KEY(workspace_name,group_id), FOREIGN KEY(workspace_name) REFERENCES workspaces(name) ON DELETE CASCADE);
                    CREATE TABLE IF NOT EXISTS workspace_layout (
                    workspace_name TEXT PRIMARY KEY, tree TEXT NOT NULL, active_group INTEGER NOT NULL,
                    FOREIGN KEY(workspace_name) REFERENCES workspaces(name) ON DELETE CASCADE);")?;
                let has_view = {
                    let mut stmt = conn.prepare("PRAGMA table_info(workspace_groups)")?;
                    let cols = stmt.query_map([], |row| row.get::<_, String>(1))?;
                    cols.collect::<Result<Vec<_>, _>>()?.iter().any(|name| name == "miller_mode")
                };
                // NULL for panes saved before each pane had its own view.
                if !has_view { conn.execute_batch("ALTER TABLE workspace_groups ADD COLUMN miller_mode INTEGER;")?; }
                let has_anchor = {
                    let mut stmt = conn.prepare("PRAGMA table_info(workspace_tabs)")?;
                    let cols = stmt.query_map([], |row| row.get::<_, String>(1))?;
                    cols.collect::<Result<Vec<_>, _>>()?.iter().any(|name| name == "pin_path")
                };
                if !has_anchor { conn.execute_batch("ALTER TABLE workspace_tabs ADD COLUMN pin_path TEXT;
                    UPDATE workspace_tabs SET pin_path=left_path WHERE pinned=1;")?; }
                // Earlier releases allowed this name. Move a legacy bookmark before
                // reserving it for the session return point, in the same migration.
                let has_sessions: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='project_session')",
                    [], |row| row.get(0))?;
                if !has_sessions {
                    let collision: bool = conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM workspaces WHERE name='__project_return__')",
                        [], |row| row.get(0))?;
                    if collision {
                        let mut index=1;
                        let replacement=loop {
                            let candidate=format!("Восстановленный проект {index}");
                            let exists: bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM workspaces WHERE name=?1)",
                                params![candidate], |row|row.get(0))?;
                            if !exists {break candidate;} index+=1;
                        };
                        conn.execute("INSERT INTO workspaces SELECT ?1,active_tab,miller_mode FROM workspaces WHERE name='__project_return__'",
                            params![replacement])?;
                        for table in ["workspace_tabs","workspace_groups","workspace_layout"] {
                            conn.execute(&format!("UPDATE {table} SET workspace_name=?1 WHERE workspace_name='__project_return__'"),
                                params![replacement])?;
                        }
                        conn.execute("DELETE FROM workspaces WHERE name='__project_return__'", [])?;
                    }
                }
                conn.execute_batch("CREATE TABLE IF NOT EXISTS favorites (position INTEGER PRIMARY KEY,path TEXT NOT NULL UNIQUE);
                    CREATE TABLE IF NOT EXISTS project_session (id INTEGER PRIMARY KEY CHECK(id=1),name TEXT);
                    CREATE TABLE IF NOT EXISTS app_flags (name TEXT PRIMARY KEY);
                    CREATE TABLE IF NOT EXISTS app_values (name TEXT PRIMARY KEY, value TEXT NOT NULL);
                    CREATE TABLE IF NOT EXISTS project_info (name TEXT PRIMARY KEY, id TEXT NOT NULL UNIQUE, root TEXT);
                    CREATE TABLE IF NOT EXISTS pane_projects (
                        workspace_name TEXT NOT NULL, group_id INTEGER NOT NULL, project TEXT NOT NULL,
                        previous_active INTEGER NOT NULL, previous_miller INTEGER NOT NULL,
                        PRIMARY KEY(workspace_name,group_id),
                        FOREIGN KEY(workspace_name) REFERENCES workspaces(name) ON DELETE CASCADE);
                    CREATE TABLE IF NOT EXISTS pane_previous_tabs (
                        workspace_name TEXT NOT NULL, group_id INTEGER NOT NULL, position INTEGER NOT NULL,
                        path TEXT NOT NULL, pinned INTEGER NOT NULL, pin_path TEXT,
                        PRIMARY KEY(workspace_name,group_id,position),
                        FOREIGN KEY(workspace_name) REFERENCES workspaces(name) ON DELETE CASCADE);")?;
                // Nullable columns distinguish legacy pane-wide modes from a saved
                // explicit List/Columns/Thumbnails choice.
                for table in ["workspace_tabs", "pane_previous_tabs"] {
                    let has_mode = {
                        let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
                        let cols = stmt.query_map([], |r| r.get::<_, String>(1))?;
                        cols.collect::<Result<Vec<_>, _>>()?.iter().any(|col| col == "view_mode")
                    };
                    if !has_mode { conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN view_mode INTEGER;"))?; }
                    let has_widths = {
                        let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
                        let cols = stmt.query_map([], |r| r.get::<_, String>(1))?;
                        cols.collect::<Result<Vec<_>, _>>()?.iter().any(|col| col == "column_widths")
                    };
                    if !has_widths { conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN column_widths TEXT;"))?; }
                }
                conn.execute_batch("CREATE TABLE IF NOT EXISTS closed_windows (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    snapshot TEXT NOT NULL UNIQUE REFERENCES workspaces(name) ON DELETE CASCADE
                );
                CREATE TABLE IF NOT EXISTS restarting_windows (
                    snapshot TEXT PRIMARY KEY REFERENCES workspaces(name) ON DELETE CASCADE
                );
                CREATE TABLE IF NOT EXISTS interface_preferences (
                    id INTEGER PRIMARY KEY CHECK(id=1),light INTEGER NOT NULL,
                    show_hidden INTEGER NOT NULL,show_sidebar INTEGER NOT NULL,show_inspector INTEGER NOT NULL
                );
                PRAGMA user_version = 1;
                COMMIT;")?;
            }
            Ok(conn)
        })?;
        Ok(Self { conn: std::sync::Arc::new(std::sync::Mutex::new(conn)), secondary: false, recovered_from })
    }

    /// Startup fallback retains diagnostics for both database-open and row errors.
    pub fn open_with_preferences(path: impl AsRef<Path>) -> (Option<Self>, crate::interface::Preferences, Option<io::Error>) {
        match Self::open(path) {
            Ok(store) => match store.load_preferences() {
                Ok(prefs) => (Some(store),prefs,None),
                Err(error) => (Some(store),crate::interface::Preferences::default(),Some(error)),
            },
            Err(error) => (None,crate::interface::Preferences::default(),Some(error)),
        }
    }

    fn lock_conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        crate::guard::lock(&self.conn)
    }

    fn valid_name(name: &str) -> io::Result<()> {
        if name.trim().is_empty() || name.chars().count() > 100 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Workspace name must be 1-100 characters"));
        }
        Ok(())
    }

    /// Replaces exactly one named workspace in a single SQLite transaction.
    pub fn save(&self, name: &str, browser: &Workspace) -> io::Result<()> {
        let mut conn = self.lock_conn();
        let tx = conn.transaction().map_err(db_error)?;
        Self::save_in(&tx, name, browser)?;
        tx.commit().map_err(db_error)
    }

    fn save_in(tx: &rusqlite::Transaction<'_>, name: &str, browser: &Workspace) -> io::Result<()> {
        Self::valid_name(name)?;
        Workspace::from_parts(browser.groups.clone(), browser.root.clone(), browser.active)?;
        tx.execute("INSERT INTO workspaces(name,active_tab,miller_mode) VALUES(?1,?2,?3)
            ON CONFLICT(name) DO UPDATE SET active_tab=excluded.active_tab,miller_mode=excluded.miller_mode",
            params![name,browser.active_group().active_tab as i64,browser.active_group().view()==ViewMode::Columns]).map_err(db_error)?;
        for table in ["workspace_tabs","workspace_groups","workspace_layout","pane_projects","pane_previous_tabs"] {
            tx.execute(&format!("DELETE FROM {table} WHERE workspace_name=?1"),params![name]).map_err(db_error)?;
        }
        for group in &browser.groups {
            let id = i64::try_from(group.id.0).map_err(|_|io::Error::new(io::ErrorKind::InvalidInput,"Неверный идентификатор панели"))?;
            tx.execute("INSERT INTO workspace_groups(workspace_name,group_id,active_tab,miller_mode) VALUES(?1,?2,?3,?4)",params![name,id,group.active_tab as i64,group.view()==ViewMode::Columns]).map_err(db_error)?;
            for (position,tab) in group.tabs.iter().enumerate() {
                tx.execute("INSERT INTO workspace_tabs(workspace_name,group_id,position,left_path,right_path,focus_right,pinned,pin_path,view_mode,column_widths)
                    VALUES(?1,?2,?3,?4,NULL,0,?5,?6,?7,?8)",params![name,id,position as i64,tab.pane.path.to_string_lossy(),tab.pinned,tab.pin_path.as_ref().map(|p|p.to_string_lossy()),tab.view.map(ViewMode::code),tab.encode_column_widths()]).map_err(db_error)?;
            }
            if let Some(project) = &group.project {
                tx.execute("INSERT INTO pane_projects VALUES(?1,?2,?3,?4,?5)",
                    params![name,id,project.name,project.previous_active as i64,project.previous_miller]).map_err(db_error)?;
                for (position,tab) in project.previous.iter().enumerate() {
                    tx.execute("INSERT INTO pane_previous_tabs(workspace_name,group_id,position,path,pinned,pin_path,view_mode,column_widths) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",params![name,id,position as i64,
                        tab.pane.path.to_string_lossy(),tab.pinned,tab.pin_path.as_ref().map(|p|p.to_string_lossy()),tab.view.map(ViewMode::code),tab.encode_column_widths()]).map_err(db_error)?;
                }
            }
        }
        tx.execute("INSERT INTO workspace_layout VALUES(?1,?2,?3)",params![name,browser.root.encode(),browser.active.0 as i64]).map_err(db_error)?;
        Ok(())
    }

    pub fn favorites(&self) -> io::Result<Vec<PathBuf>> {
        Self::read_favorites(&self.lock_conn())
    }
    fn read_favorites(conn: &Connection) -> io::Result<Vec<PathBuf>> {
        let mut stmt = conn.prepare("SELECT path FROM favorites ORDER BY position").map_err(db_error)?;
        stmt.query_map([], |r| r.get::<_,String>(0).map(PathBuf::from)).map_err(db_error)?
            .collect::<Result<Vec<_>,_>>().map_err(db_error)
    }
    /// Replace a complete list. Interactive edits use save_favorites_from
    /// so that an older sidebar cannot overwrite a newer list.
    pub fn save_favorites(&self, paths: &[PathBuf]) -> io::Result<()> {
        let mut conn = self.lock_conn(); let tx = conn.transaction().map_err(db_error)?;
        Self::write_favorites(&tx,paths)?;
        tx.commit().map_err(db_error)
    }
    /// Apply an edit only to the exact ordered list the user saw. Return
    /// what is really stored, including a concurrent edit or deduplication.
    pub fn save_favorites_from(&self, shown: &[PathBuf], paths: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
        let mut conn = self.lock_conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(db_error)?;
        let current = Self::read_favorites(&tx)?;
        if current != shown { return Ok(current); }
        Self::write_favorites(&tx,paths)?;
        let saved = Self::read_favorites(&tx)?;
        tx.commit().map_err(db_error)?;
        Ok(saved)
    }
    fn write_favorites(tx: &Connection, paths: &[PathBuf]) -> io::Result<()> {
        tx.execute("DELETE FROM favorites", []).map_err(db_error)?;
        for (i,path) in paths.iter().enumerate() {
            tx.execute("INSERT OR IGNORE INTO favorites(position,path) VALUES(?1,?2)",params![i as i64,path.to_string_lossy()]).map_err(db_error)?;
        }
        Ok(())
    }
    /// Saves the window and every project open in its panes, plus projects
    /// just closed or replaced (`outgoing`), in one transaction.
    pub fn save_session(&self, current: &Workspace, outgoing: &[(String, Workspace)]) -> io::Result<()> {
        let mut conn = self.lock_conn(); let tx = conn.transaction().map_err(db_error)?;
        Self::save_session_in(&tx,current,outgoing,!self.secondary)?;
        tx.commit().map_err(db_error)
    }

    /// "Create project" must not use the autosave upsert on a name that
    /// another window has claimed since our sidebar was last refreshed.
    pub fn create_project_session(&self, current: &Workspace, outgoing: &[(String, Workspace)]) -> io::Result<()> {
        let name = current.active_group().project.as_ref().map(|p| p.name.as_str())
            .filter(|name| crate::projects::valid_name(name))
            .ok_or_else(||io::Error::new(io::ErrorKind::InvalidInput,"Введите имя проекта"))?;
        let mut conn = self.lock_conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(db_error)?;
        let exists = tx.query_row("SELECT EXISTS(SELECT 1 FROM workspaces WHERE name=?1)",
            [name], |row| row.get::<_,bool>(0)).map_err(db_error)?;
        if exists { return Err(io::Error::new(io::ErrorKind::AlreadyExists,"Проект с таким именем уже есть")); }
        Self::save_session_in(&tx,current,outgoing,!self.secondary)?;
        tx.commit().map_err(db_error)
    }

    fn save_session_in(tx: &rusqlite::Transaction<'_>, current: &Workspace, outgoing: &[(String, Workspace)], primary: bool) -> io::Result<()> {
        for (name,content) in outgoing { Self::save_in(tx,name,content)?; }
        if primary { Self::save_in(tx, SESSION, current)?; }
        for (name,content) in current.groups.iter().filter_map(|g| g.project_snapshot()) {
            Self::save_in(tx,&name,&content)?;
        }
        if !primary { return Ok(()); }
        // The earlier window-wide project model is finished once saved this way.
        tx.execute("DELETE FROM workspaces WHERE name=?1",params![LEGACY_RETURN]).map_err(db_error)?;
        tx.execute("UPDATE project_session SET name=NULL",[]).map_err(db_error)?;
        Ok(())
    }
    /// Only explicit closes enter the history. Autosaves must never evict
    /// a previously closed window, even when several instances are running.
    pub fn close_window(&self, current: &Workspace) -> io::Result<()> {
        let mut conn = self.lock_conn();
        let tx = conn.transaction().map_err(db_error)?;
        Self::save_session_in(&tx, current, &[], !self.secondary)?;
        let key: String = tx.query_row("SELECT 'window-' || hex(randomblob(16))", [], |r| r.get(0)).map_err(db_error)?;
        tx.execute("INSERT INTO workspaces(name,active_tab,miller_mode) VALUES(?1,0,0)", [&key]).map_err(db_error)?;
        Self::save_in(&tx, &key, current)?;
        tx.execute("INSERT INTO closed_windows(snapshot) VALUES(?1)", [&key]).map_err(db_error)?;
        tx.execute("DELETE FROM workspaces WHERE name IN
            (SELECT snapshot FROM closed_windows ORDER BY id DESC LIMIT -1 OFFSET 8)", []).map_err(db_error)?;
        tx.commit().map_err(db_error)
    }

    // A restart is a handoff, not a close. It must neither evict a closed
    // window nor let Ctrl+Alt+W claim the layout intended for the new EXE.
    pub fn prepare_restart(&self, current: &Workspace) -> io::Result<Option<String>> {
        if !self.secondary { return Ok(None); }
        let mut conn = self.lock_conn();
        let tx = conn.transaction().map_err(db_error)?;
        let key: String = tx.query_row("SELECT 'restart-' || hex(randomblob(16))", [], |r| r.get(0)).map_err(db_error)?;
        tx.execute("INSERT INTO workspaces(name,active_tab,miller_mode) VALUES(?1,0,0)", [&key]).map_err(db_error)?;
        Self::save_in(&tx, &key, current)?;
        tx.execute("INSERT INTO restarting_windows(snapshot) VALUES(?1)", [&key]).map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        Ok(Some(key))
    }

    pub fn cancel_restart(&self, key: &str) -> io::Result<()> {
        self.lock_conn().execute("DELETE FROM workspaces WHERE name=?1 AND name IN
            (SELECT snapshot FROM restarting_windows)", [key]).map_err(db_error)?;
        Ok(())
    }

    pub fn take_restart(&mut self, key: &str) -> io::Result<Option<Workspace>> {
        let mut conn = self.lock_conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(db_error)?;
        if tx.execute("DELETE FROM restarting_windows WHERE snapshot=?1", [key]).map_err(db_error)? == 0 {
            return Ok(None);
        }
        let window = Self::read_layout(&tx, key, true)?
            .ok_or_else(|| io::Error::other("Не удалось восстановить окно после обновления"))?;
        tx.execute("DELETE FROM workspaces WHERE name=?1", [key]).map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        drop(conn);
        self.secondary = true;
        Ok(Some(window))
    }

    pub fn last_closed_window(&self) -> io::Result<Option<i64>> {
        self.lock_conn().query_row("SELECT MAX(id) FROM closed_windows", [], |r| r.get(0)).map_err(db_error)
    }

    /// Claim only the requested snapshot, never a newer one. A saved layout
    /// must not overwrite edits to named projects made since it was closed.
    pub fn take_closed_window(&mut self, id: i64) -> io::Result<Option<Workspace>> {
        let mut conn = self.lock_conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(db_error)?;
        let key: Option<String> = tx.query_row("SELECT snapshot FROM closed_windows WHERE id=?1",
            [id], |r| r.get(0)).optional().map_err(db_error)?;
        let Some(key) = key else { return Ok(None); };
        let mut window = Self::read_layout(&tx, &key, true)?
            .ok_or_else(|| io::Error::other("Не удалось прочитать раскладку окна"))?;
        for group in &mut window.groups { group.project = None; }
        tx.execute("DELETE FROM workspaces WHERE name=?1", [&key]).map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        drop(conn);
        self.secondary = true;
        Ok(Some(window))
    }

    /// The window as last saved. A session from the window-wide project model
    /// comes back as the window it would have returned to; the project
    /// itself stays saved under its name.
    pub fn load_session(&self) -> io::Result<Option<Workspace>> {
        let conn = self.lock_conn();
        let legacy: Option<String> = conn.query_row("SELECT name FROM project_session WHERE id=1",[],|r|r.get(0))
            .optional().map_err(db_error)?.flatten();
        if legacy.is_some() {
            if let Some(window) = Self::read_layout(&conn, LEGACY_RETURN, true)? { return Ok(Some(window)); }
        }
        Self::read_layout(&conn, SESSION, true)
    }

    /// One-time marks such as "the tour was shown".
    pub fn flag(&self, name: &str) -> io::Result<bool> {
        self.lock_conn().query_row("SELECT EXISTS(SELECT 1 FROM app_flags WHERE name=?1)",params![name],|r|r.get(0)).map_err(db_error)
    }
    pub fn set_flag(&self, name: &str) -> io::Result<()> {
        self.lock_conn().execute("INSERT OR IGNORE INTO app_flags VALUES(?1)",params![name]).map_err(db_error)?;
        Ok(())
    }
    /// Small interface values kept between sessions (column widths, hidden places).
    /// Existing installations keep recording until explicitly disabled.
    pub fn history_recording_enabled(&self) -> io::Result<bool> {
        Ok(self.value("history_recording")?.is_none_or(|flag| flag != "0"))
    }

    pub fn set_history_recording_enabled(&self, enabled: bool) -> io::Result<()> {
        self.set_value("history_recording", if enabled { "1" } else { "0" })
    }

    pub fn value(&self, name: &str) -> io::Result<Option<String>> {
        self.lock_conn().query_row("SELECT value FROM app_values WHERE name=?1",params![name],|r|r.get(0)).optional().map_err(db_error)
    }
    pub fn all_values(&self) -> io::Result<std::collections::HashMap<String, String>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare("SELECT name, value FROM app_values").map_err(db_error)?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(db_error)?;
        rows.collect::<Result<std::collections::HashMap<_, _>, _>>().map_err(db_error)
    }
    pub fn set_value(&self, name: &str, value: &str) -> io::Result<()> {
        self.lock_conn().execute("INSERT INTO app_values VALUES(?1,?2) ON CONFLICT(name) DO UPDATE SET value=excluded.value",
            params![name,value]).map_err(db_error)?;
        Ok(())
    }

    pub fn save_preferences(&self, prefs: &crate::interface::Preferences) -> io::Result<()> {
        self.save_preferences_with_values(prefs, &[])
    }

    /// Commit the settings draft and its associated values together.
    pub fn save_preferences_with_values(&self, prefs: &crate::interface::Preferences, values: &[(&str, &str)]) -> io::Result<()> {
        let mut conn = self.lock_conn();
        let tx = conn.transaction().map_err(db_error)?;
        tx.execute("INSERT INTO interface_preferences VALUES(1,?1,?2,?3,?4)
            ON CONFLICT(id) DO UPDATE SET light=excluded.light,show_hidden=excluded.show_hidden,
            show_sidebar=excluded.show_sidebar,show_inspector=excluded.show_inspector",
            params![prefs.light,prefs.show_hidden,prefs.show_sidebar,prefs.show_inspector]).map_err(db_error)?;
        for &(name, value) in values {
            tx.execute("INSERT INTO app_values VALUES(?1,?2) ON CONFLICT(name) DO UPDATE SET value=excluded.value",
                params![name, value]).map_err(db_error)?;
        }
        tx.commit().map_err(db_error)
    }
    /// Persist the quick hidden-items switch without overwriting other preferences.
    pub fn save_show_hidden(&self,show_hidden:bool)->io::Result<()> {
        let defaults=crate::interface::Preferences::default();
        self.lock_conn().execute("INSERT INTO interface_preferences(id,light,show_hidden,show_sidebar,show_inspector)
            VALUES(1,?1,?2,?3,?4) ON CONFLICT(id) DO UPDATE SET show_hidden=excluded.show_hidden",
            params![defaults.light,show_hidden,defaults.show_sidebar,defaults.show_inspector]).map_err(db_error)?;
        Ok(())
    }
    pub fn load_preferences(&self) -> io::Result<crate::interface::Preferences> {
        let result = self.lock_conn().query_row("SELECT light,show_hidden,show_sidebar,show_inspector
            FROM interface_preferences WHERE id=1", [], |row| {
                let mut flags = [false;4];
                for (index, flag) in flags.iter_mut().enumerate() {
                    *flag = match row.get::<_, i64>(index)? {
                        0 => false, 1 => true,
                        _ => return Err(rusqlite::Error::InvalidQuery),
                    };
                }
                Ok(crate::interface::Preferences { light:flags[0],show_hidden:flags[1],show_sidebar:flags[2],show_inspector:flags[3] })
            });
        match result {
            Ok(prefs) => Ok(prefs),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(crate::interface::Preferences::default()),
            Err(error) => Err(db_error(error)),
        }
    }

    /// Saved workspace names, alphabetically.
    pub fn list(&self) -> io::Result<Vec<String>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare("SELECT name FROM workspaces WHERE name NOT IN (SELECT snapshot FROM closed_windows UNION ALL SELECT snapshot FROM restarting_windows)").map_err(db_error)?;
        let mut names = stmt.query_map([], |row| row.get::<_, String>(0)).map_err(db_error)?
            .collect::<Result<Vec<_>, _>>().map_err(db_error)?;
        // SQLite's NOCASE only folds ASCII; sort Cyrillic names properly.
        names.sort_by(|a, b| crate::sort::natural_cmp(a, b));
        Ok(names)
    }

    /// Removes a workspace and its tabs. Returns false if it did not exist.
    pub fn delete(&self, name: &str) -> io::Result<bool> {
        Self::valid_name(name)?;
        let mut conn = self.lock_conn();
        let tx = conn.transaction().map_err(db_error)?;
        let removed = Self::delete_in(&tx,name)?;
        tx.commit().map_err(db_error)?;
        Ok(removed)
    }

    /// Never persist closing a pane if removing its project subsequently fails.
    /// A closed project needs no session change at all.
    pub fn delete_project(&self, name: &str, expected_id: &str, returned: Option<&Workspace>) -> io::Result<()> {
        if !crate::projects::valid_name(name) || returned.is_some_and(|w| w.project_group(name).is_some()) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput,"Невозможно удалить этот проект"));
        }
        let mut conn = self.lock_conn();
        let tx = conn.transaction().map_err(db_error)?;
        let matches = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM project_info WHERE name=?1 AND id=?2)",
            params![name,expected_id], |row| row.get::<_,bool>(0)).map_err(db_error)?;
        if !matches { return Err(io::Error::other("Проект уже удалён или заменён. Проверьте список проектов.")); }
        if let Some(window) = returned { Self::save_session_in(&tx,window,&[],!self.secondary)?; }
        if !Self::delete_in(&tx,name)? {
            return Err(io::Error::new(io::ErrorKind::NotFound,"Проект не найден"));
        }
        tx.commit().map_err(db_error)
    }

    fn delete_in(tx: &rusqlite::Transaction<'_>, name: &str) -> io::Result<bool> {
        let removed = tx.execute("DELETE FROM workspaces WHERE name=?1", params![name]).map_err(db_error)?;
        if removed == 0 { return Ok(false); }
        // A new project with the same name starts with a fresh card and ID.
        tx.execute("DELETE FROM app_values WHERE name=?1", params![crate::project_card::storage_key(name)]).map_err(db_error)?;
        tx.execute("DELETE FROM project_info WHERE name=?1", params![name]).map_err(db_error)?;
        Ok(true)
    }

    /// A project's lasting number and the object's folder set by hand. The
    /// number is made the first time it is asked for and never changes:
    /// other programs refer to the project by it, not by its name.
    fn project_identity_in(conn: &Connection, name: &str) -> io::Result<(String, Option<PathBuf>)> {
        Self::valid_name(name)?;
        let find = || conn.query_row(
            "SELECT id,root FROM project_info JOIN workspaces USING(name) WHERE name=?1", [name],
            |row| Ok((row.get::<_,String>(0)?, row.get::<_,Option<String>>(1)?.map(PathBuf::from))))
            .optional().map_err(db_error);
        if let Some(found) = find()? { return Ok(found); }
        // A delayed registry refresh must not recreate an ID for an already
        // deleted project. Concurrent first readers converge on one number.
        conn.execute("INSERT INTO project_info(name,id,root)
            SELECT name,?2,NULL FROM workspaces WHERE name=?1 ON CONFLICT(name) DO NOTHING",
            params![name,new_project_id(name)]).map_err(db_error)?;
        find()?.ok_or_else(||io::Error::new(io::ErrorKind::NotFound,"Проект не найден"))
    }

    pub fn project_identity(&self, name: &str) -> io::Result<(String, Option<PathBuf>)> {
        Self::project_identity_in(&self.lock_conn(), name)
    }

    /// Sets (or with `None` clears) the object's folder of a project.
    pub fn set_project_root(&self, name: &str, root: Option<&Path>) -> io::Result<()> {
        let conn = self.lock_conn();
        Self::project_identity_in(&conn, name)?;
        conn.execute("UPDATE project_info SET root=?2 WHERE name=?1",
            params![name, root.map(|root| root.to_string_lossy().into_owned())]).map_err(db_error)?;
        Ok(())
    }

    /// Missing folders are skipped. A damaged/empty workspace is not used.
    pub fn load(&self, name: &str) -> io::Result<Option<Workspace>> {
        self.load_inner(name, false)
    }

    pub fn load_project(&self, name: &str) -> io::Result<Option<Workspace>> {
        let mut workspace = self.load_inner(name, true)?;
        if let Some(w) = workspace.as_mut() {
            for group in &mut w.groups { for tab in &mut group.tabs {
                if let Some(anchor) = tab.pin_path.clone().filter(|_|tab.pinned) {
                    tab.restore_at_pin(anchor);
                }
            } }
        }
        Ok(workspace)
    }

    fn attach_projects(conn: &Connection, name: &str, w: &mut Workspace) -> io::Result<()> {
        let mut stmt = conn.prepare("SELECT group_id,project,previous_active,previous_miller FROM pane_projects WHERE workspace_name=?1").map_err(db_error)?;
        let projects = stmt.query_map(params![name],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?,r.get::<_,bool>(3)?)))
            .map_err(db_error)?.collect::<Result<Vec<_>,_>>().map_err(db_error)?;
        let mut tabs = conn.prepare("SELECT path,pinned,pin_path,view_mode,column_widths FROM pane_previous_tabs WHERE workspace_name=?1 AND group_id=?2 ORDER BY position LIMIT 101").map_err(db_error)?;
        for (id,project,active,miller) in projects {
            let Some(group) = w.groups.iter_mut().find(|g| g.id.0 as i64 == id) else { continue };
            let previous: Vec<Tab> = tabs.query_map(params![name,id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,bool>(1)?,r.get::<_,Option<String>>(2)?,r.get::<_,Option<i64>>(3)?,r.get::<_,Option<String>>(4)?)))
                .map_err(db_error)?.collect::<Result<Vec<_>,_>>().map_err(db_error)?
                .into_iter().map(|(path,pinned,anchor,mode,widths)| Tab::restored(PathBuf::from(path),pinned,anchor.map(PathBuf::from)).with_view(mode.and_then(ViewMode::from_code)).with_column_widths(widths.as_deref())).collect();
            // A pane must always have tabs to return to.
            let previous = if previous.is_empty() { group.tabs.clone() } else { previous };
            let previous_active = (active.max(0) as usize).min(previous.len()-1);
            group.project = Some(crate::panes::PaneProject { name: project, previous, previous_active, previous_miller: miller });
        }
        Ok(())
    }

    pub(crate) fn load_inner(&self, name: &str, keep_missing: bool) -> io::Result<Option<Workspace>> {
        Self::valid_name(name)?;
        let conn = self.lock_conn();
        Self::read_layout(&conn, name, keep_missing)
    }

    fn read_layout(conn: &Connection, name: &str, keep_missing: bool) -> io::Result<Option<Workspace>> {
        let settings = conn.query_row("SELECT active_tab,miller_mode FROM workspaces WHERE name=?1",params![name],
            |r|Ok((r.get::<_,i64>(0)?,r.get::<_,bool>(1)?))).optional().map_err(db_error)?;
        let Some((old_active,miller)) = settings else { return Ok(None); };
        let layout = conn.query_row("SELECT tree,active_group FROM workspace_layout WHERE workspace_name=?1",params![name],
            |r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?))).optional().map_err(db_error)?;
        let mut stmt = conn.prepare("SELECT group_id,position,left_path,right_path,pinned,pin_path,view_mode,column_widths FROM workspace_tabs
            WHERE workspace_name=?1 ORDER BY group_id,position LIMIT 201").map_err(db_error)?;
        let rows = stmt.query_map(params![name], |r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?,r.get::<_,Option<String>>(3)?,r.get::<_,bool>(4)?,r.get::<_,Option<String>>(5)?,r.get::<_,Option<i64>>(6)?,r.get::<_,Option<String>>(7)?)))
            .map_err(db_error)?.collect::<Result<Vec<_>,_>>().map_err(db_error)?;
        if rows.len() > MAX_RESTORED_TABS { return Ok(None); }
        if let Some((tree,active)) = &layout {
            let parsed = Node::decode(tree);
            let mut groups = Vec::new();
            let mut group_stmt = conn.prepare("SELECT group_id,active_tab,miller_mode FROM workspace_groups WHERE workspace_name=?1 ORDER BY group_id LIMIT 5").map_err(db_error)?;
            let saved = group_stmt.query_map(params![name],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,Option<bool>>(2)?)))
                .map_err(db_error)?.collect::<Result<Vec<_>,_>>().map_err(db_error)?;
            let mut saved_ids = Vec::new();
            for (id,active_tab,view) in &saved {
                if *id < 0 { continue; } saved_ids.push(GroupId(*id as u64));
                let mut tabs = Vec::new(); let mut selected = 0;
                for (_,position,path,_,pin,anchor,mode,widths) in rows.iter().filter(|row|row.0 == *id) {
                    if !keep_missing && !Path::new(path).is_dir() { continue; }
                    let tab = Tab::restored(PathBuf::from(path), *pin, anchor.as_ref().map(PathBuf::from)).with_view(mode.and_then(ViewMode::from_code)).with_column_widths(widths.as_deref());
                    if *position <= *active_tab { selected = tabs.len(); } tabs.push(tab);
                }
                if !tabs.is_empty() { groups.push(Group { id: GroupId(*id as u64), tabs, active_tab: selected, miller: view.unwrap_or(miller), project: None }); }
            }
            if let Some(root) = parsed {
                // Validate the original topology before pruning missing directories.
                let mut leaves = Vec::new();
                fn collect(n: &Node, ids: &mut Vec<GroupId>) { match n { Node::Leaf(id)=>ids.push(*id),Node::Split {first,second,..}=>{collect(first,ids);collect(second,ids);} } }
                collect(&root,&mut leaves);
                let valid = saved.len() <= MAX_GROUPS && leaves.len() == saved_ids.len()
                    && saved_ids.iter().all(|id|leaves.iter().filter(|leaf|*leaf == id).count()==1)
                    && rows.iter().all(|row|saved.iter().any(|g|g.0 == row.0));
                if valid {
                    if groups.is_empty() { return Ok(None); }
                    let ids: Vec<_> = groups.iter().map(|g|g.id).collect();
                    if let Some(root) = root.retain(&ids) {
                        let active = GroupId((*active).max(0) as u64);
                        let active = if ids.contains(&active) { active } else { ids[0] };
                        if let Ok(mut w) = Workspace::from_parts(groups,root,active) { Self::attach_projects(conn,name,&mut w)?; return Ok(Some(w)); }
                    }
                }
            }
        }
        // Legacy saves and damaged layouts open every accessible tab in one group.
        let mut tabs = Vec::new(); let mut selected = 0; let mut right_paths = Vec::new(); let mut right_active = None;
        for (_,position,left,right,pin,anchor,mode,widths) in &rows {
            if keep_missing || Path::new(left).is_dir() {
                let tab = Tab::restored(PathBuf::from(left), *pin, anchor.as_ref().map(PathBuf::from)).with_view(mode.and_then(ViewMode::from_code)).with_column_widths(widths.as_deref()); if *position <= old_active { selected = tabs.len(); } tabs.push(tab);
            }
            if layout.is_none() {
                if let Some(path) = right {
                    if keep_missing || Path::new(path).is_dir() {
                        if *position == old_active { right_active = Some(path.clone()); }
                        if !right_paths.contains(path) { right_paths.push(path.clone()); }
                    }
                }
            }
        }
        if tabs.is_empty() && right_paths.is_empty() { return Ok(None); }
        let mut groups = Vec::new();
        if !tabs.is_empty() { groups.push(Group { id: GroupId(1), tabs, active_tab: selected, miller, project: None }); }
        if !right_paths.is_empty() {
            let active_tab = right_active.as_ref().and_then(|path|right_paths.iter().position(|p|p==path)).unwrap_or(0);
            let budget = MAX_RESTORED_TABS - groups.iter().map(|g|g.tabs.len()).sum::<usize>();
            let tabs: Vec<_> = right_paths.iter().take(budget).filter_map(|path|
                if keep_missing { Some(Tab::restored(PathBuf::from(path), false, None)) }
                else { Tab::new(path).ok() }).collect();
            if !tabs.is_empty() { let active_tab=active_tab.min(tabs.len()-1); groups.push(Group {id:GroupId(2),tabs,active_tab,miller,project:None}); }
        }
        if groups.is_empty() { return Ok(None); }
        let root = if groups.len()==2 { Node::Split {axis:crate::panes::Axis::Horizontal,ratio:0.5,first:Box::new(Node::Leaf(groups[0].id)),second:Box::new(Node::Leaf(groups[1].id))} } else { Node::Leaf(groups[0].id) };
        let active = groups[0].id;
        Ok(Some(Workspace::from_parts(groups,root,active)?))
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deleting_a_project_rolls_back_its_tabs_and_card_on_identity_error() {
        let dir = tempfile::tempdir().unwrap();
        let store = WorkspaceStore::open(dir.path().join("delete.sqlite")).unwrap();
        let project = "Проект";
        let card = crate::project_card::storage_key(project);
        store.save(project,&Workspace::new(dir.path()).unwrap()).unwrap();
        store.set_value(&card,"notes").unwrap();
        store.set_project_root(project,Some(dir.path())).unwrap();
        let identity = store.project_identity(project).unwrap();
        store.lock_conn().execute_batch("
            CREATE TRIGGER blocked BEFORE DELETE ON project_info
            BEGIN SELECT RAISE(ABORT, 'fixture: identity protected'); END;
        ").unwrap();
        let error = store.delete(project).unwrap_err();
        assert!(error.to_string().contains("identity protected"));
        assert!(store.load_project(project).unwrap().is_some(), "lost the project's tabs");
        assert_eq!(store.value(&card).unwrap().as_deref(),Some("notes"));
        assert_eq!(store.project_identity(project).unwrap(),identity);
    }

    // Windows TEMP may use an 8.3 alias (RUNNER~1); the workspace stores
    // a canonical directory. Compare the entire normalized path, not a suffix.
    fn expected_workspace_path(path: &Path) -> PathBuf {
        crate::path_utils::normalize_extended_path(&fs::canonicalize(path).unwrap())
    }

    #[test]
    fn deleting_a_project_commits_or_rolls_back_the_return_session_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Объект");
        fs::create_dir(&folder).unwrap();
        let file = folder.join("Чертёж.dwg");
        fs::write(&file,"untouched").unwrap();
        let store = WorkspaceStore::open(dir.path().join("project.sqlite")).unwrap();
        let name = "Дом";
        let card = crate::project_card::storage_key(name);
        let mut window = Workspace::new(dir.path()).unwrap();
        let group = window.active;
        window.open_project(group,name,&Workspace::new(&folder).unwrap()).unwrap();
        store.save_session(&window,&[]).unwrap();
        store.set_value(&card,"notes").unwrap();
        let id = store.project_identity(name).unwrap();
        assert!(store.delete_project(name,&id.0,Some(&window)).is_err());
        window.close_project(group).unwrap();

        store.lock_conn().execute_batch("CREATE TRIGGER blocked BEFORE DELETE ON project_info
            BEGIN SELECT RAISE(ABORT, 'failure at last step'); END;").unwrap();
        let error = store.delete_project(name,&id.0,Some(&window)).unwrap_err();
        assert!(error.to_string().contains("failure at last step"));
        let saved = store.load_session().unwrap().unwrap();
        assert_eq!(saved.project_group(name),Some(group));
        assert_eq!(saved.active_pane().path,expected_workspace_path(&folder));
        assert_eq!(store.load_project(name).unwrap().unwrap().active_pane().path,expected_workspace_path(&folder));
        assert_eq!(store.value(&card).unwrap().as_deref(),Some("notes"));
        assert_eq!(store.project_identity(name).unwrap(),id);

        store.lock_conn().execute_batch("DROP TRIGGER blocked").unwrap();
        store.delete_project(name,&id.0,Some(&window)).unwrap();
        let saved = store.load_session().unwrap().unwrap();
        assert_eq!(saved.active_pane().path,expected_workspace_path(dir.path()));
        assert!(saved.project_group(name).is_none());
        assert!(store.load_project(name).unwrap().is_none());
        assert!(store.value(&card).unwrap().is_none());
        assert_eq!(store.project_identity(name).unwrap_err().kind(),io::ErrorKind::NotFound);
        assert_eq!(store.lock_conn().query_row("SELECT count(*) FROM project_info WHERE name=?1",[name],|r|r.get::<_,i64>(0)).unwrap(),0);
        assert_eq!(fs::read_to_string(file).unwrap(),"untouched");
    }

    #[test]
    fn creation_never_overwrites_another_project_or_the_return_window() {
        let dir = tempfile::tempdir().unwrap();
        let store = WorkspaceStore::open(dir.path().join("create.sqlite")).unwrap();
        let mut window = Workspace::new(dir.path()).unwrap();
        let side = window.active;
        window.start_project(side,"Текущий").unwrap();
        store.create_project_session(&window,&[]).unwrap();
        window.new_tab(side,dir.path()).unwrap();
        let mut next = window.clone();
        let outgoing = next.start_project(side,"Новый").unwrap();
        let other = WorkspaceStore::open(dir.path().join("create.sqlite")).unwrap();
        let folder = dir.path().join("Другая папка");
        fs::create_dir(&folder).unwrap();
        other.save("Новый",&Workspace::new(&folder).unwrap()).unwrap();
        let id = other.project_identity("Новый").unwrap();
        let result = store.create_project_session(&next,outgoing.as_slice());
        assert_eq!(result.unwrap_err().kind(),io::ErrorKind::AlreadyExists);
        assert_eq!(other.project_identity("Новый").unwrap(),id);
        assert_eq!(other.load_project("Новый").unwrap().unwrap().active_pane().path,expected_workspace_path(&folder));
        assert_eq!(other.load_project("Текущий").unwrap().unwrap().tab_count(),1);
        assert_eq!(other.load_session().unwrap().unwrap().project_group("Текущий"),Some(side));
        let outgoing = window.start_project(side,"Другое имя").unwrap();
        store.create_project_session(&window,outgoing.as_slice()).unwrap();
        assert_eq!(other.load_project("Текущий").unwrap().unwrap().tab_count(),2);
        assert_eq!(other.load_session().unwrap().unwrap().project_group("Другое имя"),Some(side));
    }

    #[test]
    fn named_workspaces_can_be_listed_and_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let store = WorkspaceStore::open(tmp.path().join("ws.sqlite3")).unwrap();
        let browser = Workspace::new(tmp.path()).unwrap();
        store.save("Проект Б", &browser).unwrap();
        store.save("архив", &browser).unwrap();
        assert_eq!(store.list().unwrap(), ["архив", "Проект Б"]);
        assert!(store.delete("архив").unwrap());
        assert!(!store.delete("архив").unwrap());
        assert_eq!(store.list().unwrap(), ["Проект Б"]);
        assert!(store.load("архив").unwrap().is_none());
    }

    #[test]
    fn workspace_roundtrip_preserves_tabs_and_split_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let one = tmp.path().join("one");
        let two = tmp.path().join("two");
        fs::create_dir(&one).unwrap();
        fs::create_dir(&two).unwrap();
        let mut browser = Workspace::new(&one).unwrap();
        browser.new_tab(browser.active, &two).unwrap();
        browser.split(browser.active, crate::panes::Edge::Right, None).unwrap();
        browser.active_mut().navigate(&one).unwrap();
        browser.active_group_mut().miller = false;

        let store = WorkspaceStore::open(tmp.path().join("ws.sqlite3")).unwrap();
        store.save("default", &browser).unwrap();
        let restored = store.load("default").unwrap().unwrap();
        let views: Vec<_> = restored.leaves().iter().map(|id| restored.group(*id).unwrap().miller).collect();
        assert_eq!(views, [true, false]);
        assert_eq!(restored.group(restored.leaves()[0]).unwrap().tabs.len(), 2);
        assert_eq!(restored.group(restored.leaves()[0]).unwrap().active_tab, 1);
        assert_eq!(restored.group(restored.leaves()[0]).unwrap().tabs[1].pane.path, crate::path_utils::normalize_extended_path(&fs::canonicalize(&two).unwrap()));
        assert_eq!(restored.active_pane().path, crate::path_utils::normalize_extended_path(&fs::canonicalize(&one).unwrap()));
    }

    #[test]
    fn workspace_skips_removed_directories_and_never_stores_file_contents() {
        let tmp = tempfile::tempdir().unwrap();
        let one = tmp.path().join("one");
        let two = tmp.path().join("two");
        fs::create_dir(&one).unwrap();
        fs::create_dir(&two).unwrap();
        let secret = one.join("private.txt");
        fs::write(&secret, b"SECRET_DOCUMENT_CONTENT").unwrap();
        let mut browser = Workspace::new(&one).unwrap();
        browser.new_tab(browser.active, &two).unwrap();
        browser.active_group_mut().miller = false;
        let path = tmp.path().join("workspaces.sqlite3");
        let store = WorkspaceStore::open(&path).unwrap();
        store.save("default", &browser).unwrap();
        assert!(!fs::read(&path).unwrap().windows(23).any(|w| w == b"SECRET_DOCUMENT_CONTENT"));
        fs::remove_dir_all(&two).unwrap();
        let loaded = store.load("default").unwrap().unwrap();
        assert!(!loaded.active_group().miller);
        assert_eq!(loaded.active_group().tabs.len(), 1);
        assert_eq!(loaded.active_group().active_tab, 0);
    }

    #[test]
    fn workspace_missing_or_invalid_name_does_not_affect_existing_save() {
        let tmp = tempfile::tempdir().unwrap();
        let store = WorkspaceStore::open(tmp.path().join("ws.sqlite3")).unwrap();
        let browser = Workspace::new(tmp.path()).unwrap();
        assert!(store.load("absent").unwrap().is_none());
        store.save("default", &browser).unwrap();
        assert!(store.save("", &browser).is_err());
        assert!(store.load("default").unwrap().unwrap().active_group().miller);
    }

    #[test]
    fn flags_are_remembered() {
        let tmp = tempfile::tempdir().unwrap();
        let store = WorkspaceStore::open(tmp.path().join("ws.sqlite3")).unwrap();
        assert!(!store.flag("tour_seen").unwrap());
        store.set_flag("tour_seen").unwrap();
        store.set_flag("tour_seen").unwrap();
        assert!(WorkspaceStore::open(tmp.path().join("ws.sqlite3")).unwrap().flag("tour_seen").unwrap());
        assert_eq!(store.value("list_widths").unwrap(), None);
        store.set_value("list_widths", "140,110,90").unwrap();
        store.set_value("list_widths", "200,110,90").unwrap();
        assert_eq!(store.value("list_widths").unwrap().as_deref(), Some("200,110,90"));
    }

    #[test]
    fn beta109_schema_migrates_without_losing_project_or_session_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("beta109.sqlite3");
        let store = WorkspaceStore::open(&db).unwrap();
        let mut browser = Workspace::new(tmp.path()).unwrap();
        let group = browser.active;
        let folder = browser.active_pane().path.clone();
        browser.active_group_mut().miller = false;
        browser.new_tab(group, &folder).unwrap();
        browser.start_project(group, "Legacy").unwrap();
        store.save_session(&browser, &[]).unwrap();
        store.set_value("thumbnail_panes", &group.0.to_string()).unwrap();
        store.set_history_recording_enabled(false).unwrap();
        // Exactly the two columns added to each Beta 109 table by this
        // branch. Recreate the old database layout with real saved rows.
        let conn = store.lock_conn();
        for table in ["workspace_tabs", "pane_previous_tabs"] {
            conn.execute_batch(&format!("ALTER TABLE {table} DROP COLUMN column_widths;
                ALTER TABLE {table} DROP COLUMN view_mode;")).unwrap();
        }
        conn.execute_batch("PRAGMA user_version = 0;").unwrap();
        drop(conn); drop(store);
        let store = WorkspaceStore::open(&db).unwrap();
        let mut loaded = store.load_session().unwrap().unwrap();
        assert_eq!(loaded.active_group().tabs.len(), 2);
        assert_eq!(loaded.project_group("Legacy"), Some(group));
        assert_eq!(loaded.active_group().view(), ViewMode::List);
        assert_eq!(loaded.active_tab().column_width(&folder), None);
        assert!(!store.history_recording_enabled().unwrap());
        loaded.active_group_mut().set_view(ViewMode::Thumbnails);
        loaded.active_mut().set_column_width(folder.clone(), Some(420.));
        store.save_session(&loaded, &[]).unwrap();
        let store = WorkspaceStore::open(&db).unwrap();
        let mut loaded = store.load_session().unwrap().unwrap();
        assert_eq!(loaded.active_group().view(), ViewMode::Thumbnails);
        assert_eq!(loaded.active_tab().column_width(&folder), Some(420.));
        loaded.close_project(group).unwrap();
        assert_eq!(loaded.active_group().view(), ViewMode::List);
        assert_eq!(loaded.active_tab().column_width(&folder), None);
        assert_eq!(store.load_project("Legacy").unwrap().unwrap().active_group().view(), ViewMode::Thumbnails);
    }

    #[test]
    fn column_widths_are_independent_and_survive_session_and_project_return() {
        let tmp = tempfile::tempdir().unwrap();
        let store = WorkspaceStore::open(tmp.path().join("widths.sqlite3")).unwrap();
        let mut browser = Workspace::new(tmp.path()).unwrap();
        let folder = browser.active_pane().path.clone();
        let group = browser.active;
        browser.active_mut().set_column_width(folder.clone(), Some(470.));
        browser.new_tab(group, &folder).unwrap();
        assert_eq!(browser.active_tab().column_width(&folder), None);
        browser.active_mut().set_column_width(folder.clone(), Some(330.));
        browser.start_project(group, "Test").unwrap();
        browser.active_mut().set_column_width(folder.clone(), Some(600.));
        store.save("session", &browser).unwrap();
        let mut loaded = store.load("session").unwrap().unwrap();
        assert_eq!(loaded.active_tab().column_width(&folder), Some(600.));
        assert_eq!(loaded.active_group().tabs[0].column_width(&folder), Some(470.));
        loaded.close_project(group).unwrap();
        assert_eq!(loaded.active_tab().column_width(&folder), Some(330.));
        loaded.close_tab(group, 1);
        assert!(loaded.reopen_closed());
        assert_eq!(loaded.active_tab().column_width(&folder), Some(330.));
    }

    #[test]
    fn secondary_close_and_restart_preserve_primary_and_history() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("sessions.db");
        let main = WorkspaceStore::open(&file).unwrap();
        let one = Workspace::new(tmp.path()).unwrap();
        let mut two = one.clone();
        two.split(one.active, crate::panes::Edge::Right, None).unwrap();
        main.close_window(&two).unwrap();
        main.save_session(&one, &[]).unwrap();
        assert!(main.prepare_restart(&one).unwrap().is_none());
        let mut child = WorkspaceStore::open(&file).unwrap();
        let layout = child.take_closed_window(main.last_closed_window().unwrap().unwrap()).unwrap().unwrap();
        let key = child.prepare_restart(&layout).unwrap().unwrap();
        assert_eq!(main.last_closed_window().unwrap(), None);
        assert_eq!(main.list().unwrap(), vec![SESSION.to_string()]);
        let mut next = WorkspaceStore::open(&file).unwrap();
        assert!(next.take_restart(SESSION).unwrap().is_none());
        let resumed = next.take_restart(&key).unwrap().unwrap();
        assert!(next.take_restart(&key).unwrap().is_none());
        assert_eq!(resumed.groups.len(), 2);
        next.close_window(&resumed).unwrap();
        assert_eq!(main.load_session().unwrap().unwrap().groups.len(), 1);
        let id = main.last_closed_window().unwrap().unwrap();
        assert_eq!(child.take_closed_window(id).unwrap().unwrap().groups.len(), 2);
    }

    #[test]
    fn closed_windows_are_bounded_independent_and_claimed_once() {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = WorkspaceStore::open(tmp.path().join("windows.db")).unwrap();
        let mut w = Workspace::new(tmp.path()).unwrap();
        let side = w.active;
        let anchor = w.active_pane().path.clone();
        w.toggle_pin(side, 0);
        let folder = tmp.path().join("nested");
        fs::create_dir(&folder).unwrap();
        w.active_mut().navigate(&folder).unwrap();
        let nested = w.active_pane().path.clone();
        w.active_group_mut().set_view(ViewMode::Thumbnails);
        w.split(side, crate::panes::Edge::Right, None).unwrap();
        for _ in 0..10 { db.close_window(&w).unwrap(); }
        assert_eq!(db.list().unwrap(), vec![SESSION.to_string()]);
        let id = db.last_closed_window().unwrap().unwrap();
        let other = Workspace::new(tmp.path()).unwrap();
        db.save_session(&other, &[]).unwrap();
        let restored = db.take_closed_window(id).unwrap().unwrap();
        db.save_session(&restored, &[]).unwrap();
        assert_eq!(restored.root.encode(), w.root.encode());
        assert_eq!(restored.active, w.active);
        let g = restored.group(side).unwrap();
        assert_eq!(g.view(), ViewMode::Thumbnails);
        assert_eq!(g.tabs[0].pin_path.as_ref(), Some(&anchor));
        assert_eq!(g.tabs[0].pane.path, nested);
        assert!(db.take_closed_window(id).unwrap().is_none());
        assert_eq!(db.load_session().unwrap().unwrap().groups.len(), 1);
        for _ in 0..7 {
            let previous = db.last_closed_window().unwrap().unwrap();
            assert!(db.take_closed_window(previous).unwrap().is_some());
        }
        assert_eq!(db.last_closed_window().unwrap(), None);
    }

    #[test]
    fn switching_projects_keeps_the_original_pin_and_the_outgoing_view() {
        let tmp = tempfile::tempdir().unwrap();
        let store = WorkspaceStore::open(tmp.path().join("projects.sqlite3")).unwrap();
        let mut window = Workspace::new(tmp.path()).unwrap();
        let group = window.active;
        window.active_group_mut().set_view(ViewMode::List);
        window.toggle_pin(group, 0);
        let pin = window.active_tab().pin_path.clone();
        assert!(pin.is_some());
        window.start_project(group, "First").unwrap();
        window.new_tab(group, tmp.path()).unwrap();
        window.active_group_mut().set_view(ViewMode::Thumbnails);
        let other = Workspace::new(tmp.path()).unwrap();
        let first = window.open_project(group, "Second", &other).unwrap().unwrap();
        store.save_session(&window, &[first]).unwrap();
        let mut loaded = store.load_session().unwrap().unwrap();
        let saved = store.load_project("First").unwrap().unwrap();
        assert_eq!(saved.active_group().view(), ViewMode::Thumbnails);
        assert_eq!(saved.active_group().tabs.len(), 2);
        assert_eq!(saved.active_group().tabs[0].pin_path, pin);
        loaded.open_project(group, "First", &saved).unwrap();
        assert_eq!(loaded.active_group().active_tab, 1);
        loaded.close_project(group).unwrap();
        assert_eq!(loaded.active_group().tabs.len(), 1);
        assert_eq!(loaded.active_group().view(), ViewMode::List);
        assert!(loaded.active_tab().pinned);
        assert_eq!(loaded.active_tab().pin_path, pin);
    }

    #[test]
    fn per_tab_modes_roundtrip_including_project_return_tabs() {
        let tmp = tempfile::tempdir().unwrap();
        let store = WorkspaceStore::open(tmp.path().join("views.sqlite3")).unwrap();
        let mut browser = Workspace::new(tmp.path()).unwrap();
        let group = browser.active;
        browser.active_group_mut().set_view(ViewMode::List);
        browser.new_tab(group, tmp.path()).unwrap();
        browser.active_group_mut().set_view(ViewMode::Columns);
        browser.new_tab(group, tmp.path()).unwrap();
        browser.active_group_mut().set_view(ViewMode::Thumbnails);
        browser.start_project(group, "Test").unwrap();
        browser.active_group_mut().set_view(ViewMode::List);
        store.save("session", &browser).unwrap();
        let mut loaded = store.load("session").unwrap().unwrap();
        let views: Vec<_> = loaded.active_group().tabs.iter().map(|t| t.view).collect();
        assert_eq!(views, [Some(ViewMode::List), Some(ViewMode::Columns), Some(ViewMode::List)]);
        loaded.close_project(group).unwrap();
        assert_eq!(loaded.active_group().view(), ViewMode::Thumbnails);
        assert_eq!(loaded.active_group().tabs[0].view, Some(ViewMode::List));
    }

    #[test]
    fn panes_saved_before_per_pane_views_use_the_workspace_view() {
        let tmp = tempfile::tempdir().unwrap();
        let store = WorkspaceStore::open(tmp.path().join("ws.sqlite3")).unwrap();
        let browser = Workspace::new(tmp.path()).unwrap();
        store.save("default", &browser).unwrap();
        store.lock_conn().execute_batch("UPDATE workspace_groups SET miller_mode=NULL;
            UPDATE workspaces SET miller_mode=0;").unwrap();
        assert!(!store.load("default").unwrap().unwrap().active_group().miller);
    }
}
