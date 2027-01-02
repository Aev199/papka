use filemanager_core::{
    panes::Workspace,
    interface::{CommandId, Preferences, commands},
    workspace::WorkspaceStore,
};

#[test]
fn pinned_tabs_survive_close_others_and_explicit_close() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a");
    let b = dir.path().join("b");
    let c = dir.path().join("c");
    for p in [&a, &b, &c] {
        std::fs::create_dir(p).unwrap();
    }
    let mut browser = Workspace::new(&a).unwrap();
    browser.new_tab(browser.active, &b).unwrap();
    browser.new_tab(browser.active, &c).unwrap();
    browser.toggle_pin(browser.active, 0);
    assert_eq!(browser.active_group().tabs.len(), 3);
    browser.move_tab_within(browser.active, 0, 2);
    assert_eq!(browser.active_group().active_tab, 1);
    assert!(browser.active_group().tabs[2].pinned);
    browser.close_other_tabs(browser.active, 1);
    assert_eq!(browser.active_group().tabs.len(), 2);
    assert_eq!(browser.active_group().active_tab, 0);
    assert_eq!(browser.active().title, "c");
    assert!(browser.active_group().tabs[1].pinned);
    // A pinned tab does not close until it is unpinned.
    browser.close_tab(browser.active, 1);
    assert_eq!(browser.active_group().tabs.len(), 2);
    browser.toggle_pin(browser.active, 1);
    browser.close_tab(browser.active, 1);
    assert_eq!(browser.active_group().tabs.len(), 1);
}
#[test]
fn workspace_migrates_legacy_and_roundtrips_pin() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("ws.sqlite3");
    rusqlite::Connection::open(&db).unwrap().execute_batch("CREATE TABLE workspace_tabs (workspace_name TEXT NOT NULL,position INTEGER NOT NULL,left_path TEXT NOT NULL,right_path TEXT,focus_right INTEGER NOT NULL,PRIMARY KEY(workspace_name,position));").unwrap();
    let store = WorkspaceStore::open(&db).unwrap();
    let mut browser = Workspace::new(dir.path()).unwrap();
    store.save("old", &browser).unwrap();
    assert!(!store.load("old").unwrap().unwrap().active_group().tabs[0].pinned);
    browser.toggle_pin(browser.active, 0);
    store.save("new", &browser).unwrap();
    assert!(store.load("new").unwrap().unwrap().active_group().tabs[0].pinned);
    WorkspaceStore::open(&db).unwrap(); // migration is repeatable
}
#[test]
fn preferences_default_roundtrip_and_corruption() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("ws.sqlite3");
    let store = WorkspaceStore::open(&db).unwrap();
    assert_eq!(store.load_preferences().unwrap(), Preferences::default());
    let prefs = Preferences {
        light: true,
        show_hidden: true,
        show_sidebar: false,
        show_inspector: false,
    };
    store.save_preferences(&prefs).unwrap();
    assert_eq!(
        WorkspaceStore::open(&db)
            .unwrap()
            .load_preferences()
            .unwrap(),
        prefs
    );
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute("UPDATE interface_preferences SET light=7", [])
        .unwrap();
    assert!(store.load_preferences().is_err());
}
#[test]
fn palette_searches_russian_words_and_gates_mutating_commands() {
    assert!(
        commands("СКРЫТ фай")
            .iter()
            .any(|c| c.id == CommandId::ToggleHidden)
    );
    assert!(commands("нет такой команды").is_empty());
    let paths = commands("Ctrl+Shift+C");
    assert_eq!(paths.len(), 1);
    assert_eq!(paths[0].id, CommandId::CopyPath);
    assert_eq!(paths[0].label, "Копировать путь");
    // Typed with the English layout active: "dbl" is "вид", "yfcnh" is "настр".
    assert_eq!(commands("dbl").len(), 3);
    assert_eq!(commands("yfcnh").first().map(|c| c.label), Some("Настройки"));
    let rename = commands("")
        .into_iter()
        .find(|c| c.id == CommandId::Rename)
        .unwrap();
    assert!(!rename.enabled(false, false));
    assert!(!rename.enabled(true, true));
    assert!(rename.enabled(true, false));
    // Labels add twelve commands: five labels, removal, five filters, all;
    // files add new file, copy/move to the other pane and two terminals.
    assert!(commands("").len() <= 56);
    for (text, key, id) in [("вернуть окно", "Ctrl+Alt+W", CommandId::ReopenWindow),
        ("закреплённой папке", "Alt+Home", CommandId::ReturnToPin)] {
        assert!(commands(text).iter().any(|c| c.id == id));
        assert!(commands(key).iter().any(|c| c.id == id));
        assert!(filemanager_core::interface::shortcut_help().iter()
            .any(|(_,rows)| rows.iter().any(|(_,shortcut)| *shortcut == key)));
    }
    let to_other = commands("во вторую").into_iter().next().unwrap();
    assert!(!to_other.enabled(false, false));
    assert!(to_other.enabled(true, false));
    let label = commands("метка «выдано»").into_iter().next().unwrap();
    assert!(matches!(label.id, CommandId::SetLabel(Some(_))));
    assert!(!label.enabled(false, false));
    assert!(label.enabled(true, false));
}

#[test]
fn malformed_database_startup_keeps_a_visible_diagnostic() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("not-sqlite");
    std::fs::write(&path, b"damaged database").unwrap();
    let (store, prefs, error) = WorkspaceStore::open_with_preferences(&path);
    let store = store.expect("quarantined corrupt db should reopen");
    assert_eq!(prefs, Preferences::default());
    assert!(error.is_none());
    let saved = store.recovered_from().expect("quarantined corrupt db");
    assert_eq!(std::fs::read(saved).unwrap(), b"damaged database");
    let bad_dir = dir.path().join("as-dir");
    std::fs::create_dir(&bad_dir).unwrap();
    let (store, prefs, error) = WorkspaceStore::open_with_preferences(&bad_dir);
    assert!(store.is_none());
    assert_eq!(prefs, Preferences::default());
    assert!(error.is_some());
    let (store, _, error) = WorkspaceStore::open_with_preferences(dir.path().join("good.sqlite3"));
    assert!(store.is_some());
    assert!(store.unwrap().recovered_from().is_none());
    assert!(error.is_none());
}

#[test]
fn fresh_preferences_prioritize_files_over_inspector() {
    let prefs = Preferences::default();
    assert!(prefs.show_sidebar);
    assert!(!prefs.show_inspector);
}

#[test]
fn panel_and_tab_commands_expose_group_and_shortcut() {
    use CommandId::*;
    let all=commands("");
    for id in [SplitRight,SplitDown,ClosePane,ExpandPane,RestorePane,BalancePanes,ReopenTab,NextPane,PreviousPane,PaneLeft,PaneRight,PaneUp,PaneDown,NextTab,PreviousTab] {
        let command=all.iter().find(|c|c.id==id).unwrap();
        assert_eq!(command.group,"Вкладки и панели");
        assert!(!command.shortcut.is_empty());
    }
    for (id, shortcut) in [(PaneLeft, "Ctrl+Shift+←"), (PaneRight, "Ctrl+Shift+→"),
        (PaneUp, "Ctrl+Shift+↑"), (PaneDown, "Ctrl+Shift+↓"),
        (NextPane, "Tab"), (PreviousPane, "Shift+Tab")] {
        assert_eq!(all.iter().find(|c|c.id==id).unwrap().shortcut, shortcut);
    }
}

#[test]
fn quick_hidden_switch_survives_reopen_without_resetting_other_preferences() {
    let dir=tempfile::tempdir().unwrap();let db=dir.path().join("prefs.sqlite");
    let store=WorkspaceStore::open(&db).unwrap();
    store.save_show_hidden(true).unwrap();
    assert_eq!(store.load_preferences().unwrap(),Preferences{show_hidden:true,..Preferences::default()});
    let prefs=Preferences{light:true,show_hidden:true,show_sidebar:false,show_inspector:true};
    store.save_preferences(&prefs).unwrap();store.save_show_hidden(false).unwrap();
    assert_eq!(WorkspaceStore::open(&db).unwrap().load_preferences().unwrap(),Preferences{show_hidden:false,..prefs});
    let command=commands("скрытые папки").into_iter().find(|c|c.id==CommandId::ToggleHidden).unwrap();
    assert_eq!(command.shortcut,"Ctrl+H");
}

#[test]
fn history_recording_preference_defaults_on_and_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("workspace.sqlite3");
    let store = WorkspaceStore::open(&db).unwrap();
    assert!(store.history_recording_enabled().unwrap());
    store.set_value("unrelated", "keep").unwrap();
    store.set_history_recording_enabled(false).unwrap();
    drop(store);
    let store = WorkspaceStore::open(&db).unwrap();
    assert!(!store.history_recording_enabled().unwrap());
    assert_eq!(store.value("unrelated").unwrap().as_deref(), Some("keep"));
    store.set_history_recording_enabled(true).unwrap();
    drop(store);
    assert!(WorkspaceStore::open(&db).unwrap().history_recording_enabled().unwrap());
}

#[test]
fn shortcut_help_covers_palette_without_duplicate_rows() {
    let sections = filemanager_core::interface::shortcut_help();
    let rows: Vec<_> = sections.into_iter().flat_map(|(_, rows)| rows).collect();
    let unique: std::collections::HashSet<_> = rows.iter().copied().collect();
    assert_eq!(rows.len(), unique.len());
    for command in commands("").into_iter().filter(|c| !c.shortcut.is_empty()) {
        assert!(unique.contains(&(command.label, command.shortcut)), "missing {}", command.label);
    }
    for key in ["Shift+Пробел", "Ctrl+Shift+←", "Ctrl+Shift+↑", "Пробел", "F1", "Ctrl+."] {
        assert!(rows.iter().any(|(_, shortcut)| *shortcut == key), "{key}");
    }
    assert!(!rows.iter().any(|(_, key)| key.starts_with("Alt+Shift+") || ["Alt+W","Alt+A","Alt+S","Alt+D"].contains(key)));
}
