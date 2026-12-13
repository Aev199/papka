//! Project workflows use a separate store and real folders under the disposable profile.
use super::*;
use std::path::Path;
use filemanager_core::panes::Workspace;

pub(super) fn check_return(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>, root: &Path) {
    let (folder,[first,middle,last]) = visits::drawings(root,"before-project");
    let project = root.join("active-project");
    std::fs::create_dir(&project).unwrap();
    let name = "Проект А";
    let store = WorkspaceStore::open(root.join("project-test.sqlite")).unwrap();
    store.save(name,&Workspace::new(&project).unwrap()).unwrap();
    let side = entity.update(cx, |ui,cx| {
        ui.workspaces = Some(store);
        ui.refresh_workspace_names();
        for path in [&folder, &project] {
            ui.dirs.cache.insert(path.clone(),Arc::new(browser::scan_directory(path,100).unwrap()));
        }
        ui.navigate_side(ui.active_side(),&folder,None,cx);
        win.focus(&ui.focus_handle,cx);
        ui.active_side()
    });
    draw(win,cx);
    for key in ["ctrl-1", "home", "shift-down", "shift-down"] { send_key(win,cx,key); }
    assert_eq!(entity.read(cx).selection(), [first.clone(),middle.clone(),last.clone()]);
    entity.update(cx, |ui,cx| ui.restore_workspace(name,cx));
    draw(win,cx);
    assert_eq!(entity.read(cx).browser.project_group(name),Some(side));
    assert_eq!(entity.read(cx).pane_path(side),project);
    let old = browser::scan_directory(&folder,100).unwrap();
    let stale = entity.update(cx, |ui,_| ui.dirs.begin(&folder,true).unwrap());
    std::fs::remove_file(&middle).unwrap();
    entity.update(cx, |ui,cx| {
        ui.close_project(side,cx);
        assert_eq!(ui.pane_path(side),folder);
        assert!(ui.selection().is_empty());
        let saved = ui.workspaces.as_ref().unwrap().load_session().unwrap().unwrap();
        assert_eq!(saved.active_pane().path,folder);
        assert!(saved.project_group(name).is_none());
        visits::finish_refresh(ui,&folder,stale,Ok(old));
    });
    draw(win,cx);
    let ui = entity.read(cx);
    assert_eq!(ui.selection(), [first.clone(),last.clone()]);
    assert_eq!(ui.selected.as_ref(),Some(&last));
    assert_eq!(ui.anchor.as_ref(),Some(&first));
    send_key(win,cx,"ctrl-c");
    assert_eq!(clipboard::read_files().unwrap().unwrap().paths, [first,last]);
}

// The sidebar button is only visible on hover. Click its real hit target,
// not the command directly: the parent row must not open the project.
fn request_removal(win: &mut Window, cx: &mut App) {
    let row = rect("workspace-row");
    let position = gpui::point(row.right()-px(18.),row.center().y);
    win.dispatch_event(PlatformInput::MouseMove(gpui::MouseMoveEvent {
        position, pressed_button: None, ..Default::default()
    }),cx);
    draw(win,cx);
    press_at(win,cx,MouseButton::Left,position);
}

pub(super) fn check_delete(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>, root: &Path) {
    let name = "Схема 12";
    let other = "Схема 1";
    let path = root.join("delete-project");
    std::fs::create_dir(&path).unwrap();
    let file = path.join("Обмеры.dwg");
    std::fs::write(&file,"fixture").unwrap();
    let store = WorkspaceStore::open(root.join("delete-test.sqlite")).unwrap();
    let key = filemanager_core::project_card::storage_key;
    for project in [name, other] {
        store.save(project,&Workspace::new(&path).unwrap()).unwrap();
        store.set_value(&key(project),project).unwrap();
        store.set_project_root(project,Some(&path)).unwrap();
    }
    let identity = store.project_identity(name).unwrap();
    let sibling = store.project_identity(other).unwrap();
    let previous = entity.update(cx, |ui,_| {
        ui.workspaces = Some(store);
        ui.places.clear();
        ui.favorites.clear();
        ui.drives.clear();
        ui.recent.clear();
        ui.refresh_workspace_names();
        assert_eq!(ui.workspace_names, [other,name]);
        ui.selection()
    });
    draw(win,cx);
    for action in ["escape", "enter", "cancel", "backdrop", "confirm"] {
        request_removal(win,cx);
        let ui = entity.read(cx);
        assert_eq!(ui.workspace_names, [other,name], "one click must never delete the project");
        assert!(ui.browser.project_group(name).is_none());
        assert_eq!(ui.project_to_delete.as_ref().map(|target| target.name.as_str()),Some(name),"{action}");
        assert_eq!(ui.selection(),previous);
        send_key(win,cx,"ctrl-a");
        send_key(win,cx,"delete");
        assert_eq!(entity.read(cx).selection(),previous);
        assert!(entity.read(cx).confirm_recycle.is_none());
        match action {
            "cancel" => click("dialog-cancel",win,cx),
            "backdrop" => press_at(win,cx,MouseButton::Left,gpui::point(px(2.),px(150.))),
            "confirm" => {
                // A delayed click from a different project must not be applied here.
                let mut stale = entity.read(cx).project_to_delete.clone().unwrap();
                stale.name = other.to_owned();
                entity.update(cx,|ui,cx| ui.confirm_delete_workspace(&stale,cx));
                assert_eq!(entity.read(cx).project_to_delete.as_ref().map(|target| target.name.as_str()),Some(name));
                click("dialog-confirm",win,cx);
            }
            key => send_key(win,cx,key),
        }
        let ui = entity.read(cx);
        assert!(ui.project_to_delete.is_none(),"{action}");
        assert_eq!(ui.selection(),previous);
        let store = ui.workspaces.as_ref().unwrap();
        assert_eq!(store.project_identity(other).unwrap(),sibling);
        assert_eq!(store.value(&key(other)).unwrap().as_deref(),Some(other));
        assert_eq!(std::fs::read_to_string(&file).unwrap(),"fixture");
        if action == "confirm" {
            assert_eq!(ui.workspace_names,[other]);
            assert!(store.load_project(name).unwrap().is_none());
            assert!(store.value(&key(name)).unwrap().is_none());
        } else {
            assert_eq!(ui.workspace_names,[other,name]);
            assert_eq!(store.project_identity(name).unwrap(),identity);
            assert_eq!(store.value(&key(name)).unwrap().as_deref(),Some(name));
        }
    }
    // Opening a confirmation, then recreating the same name from another
    // handle must not let an old click erase the replacement.
    request_removal(win,cx);
    let store = entity.read(cx).workspaces.clone().unwrap();
    let original = store.load_project(other).unwrap().unwrap();
    assert!(store.delete(other).unwrap());
    store.save(other,&original).unwrap();
    store.set_value(&key(other),"replacement").unwrap();
    let current = store.project_identity(other).unwrap();
    assert_ne!(sibling.0,current.0);
    click("dialog-confirm",win,cx);
    assert!(store.load_project(other).unwrap().is_some(), "removed a different project under the old name");
    assert_eq!(store.project_identity(other).unwrap(),current);
    assert_eq!(store.value(&key(other)).unwrap().as_deref(),Some("replacement"));
    assert!(entity.read(cx).status.contains("не удалён"));
}

pub(super) fn check_active_removal(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>, root: &Path) {
    let name = "Объект";
    let (folder,[file,_,_]) = visits::drawings(root,"open-project");
    let store = WorkspaceStore::open(root.join("active-delete.sqlite")).unwrap();
    let project = Workspace::new(&folder).unwrap();
    store.save(name,&project).unwrap();
    let (side,previous) = entity.update(cx,|ui,cx| {
        ui.workspaces = Some(store.clone());
        ui.refresh_workspace_names();
        let side = ui.active_side();
        let previous = ui.pane_path(side);
        ui.restore_workspace(name,cx);
        ui.toggle_project_card(side,cx);
        (side,previous)
    });
    draw(win,cx);
    assert!(entity.read(cx).cards.shown_in(side));
    let card = filemanager_core::project_card::storage_key(name);
    let notes = store.value(&card).unwrap();
    click("card-add",win,cx);
    assert!(entity.read(cx).cards.editing_project(name));
    request_removal(win,cx);
    assert!(entity.read(cx).project_to_delete.is_none());
    assert!(entity.read(cx).cards.editing_project(name));
    assert_eq!(store.value(&card).unwrap(),notes);
    click("card-cancel",win,cx);
    assert!(!entity.read(cx).cards.editing_project(name));
    request_removal(win,cx);
    // A different window removed the row after the prompt was displayed.
    // Do not re-save it as an outgoing project or persist closing our pane.
    assert!(store.delete(name).unwrap());
    click("dialog-confirm",win,cx);
    let ui = entity.read(cx);
    assert!(ui.status.contains("не удалён"),"{}",ui.status);
    assert!(ui.cards.shown_in(side));
    assert_eq!(ui.browser.project_group(name),Some(side));
    assert_eq!(store.load_session().unwrap().unwrap().project_group(name),Some(side));
    assert!(store.load_project(name).unwrap().is_none());
    store.save(name,&project).unwrap();
    request_removal(win,cx);
    click("dialog-confirm",win,cx);
    let ui = entity.read(cx);
    assert!(!ui.cards.shown_in(side));
    assert_eq!(ui.browser.project_group(name),None);
    assert_eq!(ui.pane_path(side),previous);
    assert_eq!(store.load_session().unwrap().unwrap().active_pane().path,previous);
    assert!(store.load_project(name).unwrap().is_none());
    assert_eq!(std::fs::read_to_string(file).unwrap(),"fixture");
}

pub(super) fn check_creation(handle: gpui::AnyWindowHandle, cx: &mut App, entity: &Entity<Explorer>, root: &Path) {
    let store = WorkspaceStore::open(root.join("create-project.sqlite")).unwrap();
    let taken = "Этап 2";
    let accepted = "Этап 3";
    store.save(taken,&Workspace::new(root).unwrap()).unwrap();
    let (input,path,count) = entity.update(cx,|ui,_| {
        ui.workspaces = Some(store.clone());
        ui.refresh_workspace_names();
        (ui.workspace_input.clone(),ui.pane_path(ui.active_side()),ui.browser.tab_count())
    });
    cx.update_window(handle,|_,win,cx| {
        draw(win,cx);
        click("save-workspace",win,cx);
        assert!(input.focus_handle(cx).is_focused(win));
    }).unwrap();
    // A project created elsewhere after this sidebar was rendered.
    let later = "Этап 4";
    store.save(later,&Workspace::new(root).unwrap()).unwrap();
    assert!(!entity.read(cx).workspace_names.iter().any(|name| name == later));
    let long = "я".repeat(101);
    for (text,action,error) in [(later,"enter","уже есть"),(taken,"enter","уже есть"),("   ","click","Введите имя"),
        ("Default","enter","зарезервировано"), (long.as_str(),"click","100 символов")] {
        cx.update_window(handle,|_,win,cx| {
            input.update(cx,|edit,cx| edit.replace_all(text.to_owned(),win,cx));
        }).unwrap();
        cx.update_window(handle,|_,win,cx| {
            draw(win,cx);
            assert!(entity.read(cx).project_error.is_none());
            if action=="click" { click("dialog-confirm",win,cx); } else { send_key(win,cx,action); }
        }).unwrap();
        cx.update_window(handle,|_,win,cx| {
            draw(win,cx);
            assert_eq!(store.load_project(later).unwrap().unwrap().active_pane().path,root,"overwrote a project created after opening the dialog");
            assert!(entity.read(cx).saving_workspace);
            assert!(entity.read(cx).project_error.as_deref().is_some_and(|message| message.contains(error)));
            assert!(input.focus_handle(cx).is_focused(win),"{action}: lost the project field");
            assert_eq!(input.read(cx).selected_value().as_ref(),text);
            send_key(win,cx,"ctrl-t");
            assert_eq!(entity.read(cx).browser.tab_count(),count);
            assert_eq!(store.load_project(taken).unwrap().unwrap().active_pane().path,root);
        }).unwrap();
    }
    cx.update_window(handle,|_,win,cx| {
        send_key(win,cx,"escape");
        assert!(!entity.read(cx).saving_workspace);
        assert!(store.load_session().unwrap().is_none());
        click("save-workspace",win,cx);
        let edit = input.read(cx);
        assert_eq!(edit.selected_value(),edit.value());
        input.update(cx,|edit,cx| edit.replace_all(accepted,win,cx));
        send_key(win,cx,"enter");
    }).unwrap();
    cx.update_window(handle,|_,win,cx| {
        draw(win,cx);
        let ui = entity.read(cx);
        assert!(!ui.saving_workspace && ui.focus_handle.is_focused(win));
        assert_eq!(ui.browser.project_group(accepted),Some(ui.active_side()));
        assert_eq!(store.load_project(accepted).unwrap().unwrap().active_pane().path,path);
    }).unwrap();
}

/// The task resolves real disposable files. Change intent in the same GPUI
/// update, before either a fast local or a slow UNC result can be delivered.
pub(super) async fn check_card_visits(cx:&mut gpui::AsyncApp,handle:gpui::AnyWindowHandle,entity:&Entity<Explorer>,root:&Path) {
    let name = "Переход";
    let project = root.join("card-project");
    let folder = root.join("card-destination");
    let file = folder.join("План.dwg");
    let missing = folder.join("Нет.dwg");
    for path in [&project,&folder] { std::fs::create_dir(path).unwrap(); }
    std::fs::write(&file,"plan").unwrap();
    let store = WorkspaceStore::open(root.join("link-check.sqlite")).unwrap();
    store.save(name,&Workspace::new(&project).unwrap()).unwrap();
    let (side,other,count) = cx.update(|cx|entity.update(cx,|ui,cx| {
        ui.transfers=Default::default();
        ui.workspaces=Some(store);
        ui.refresh_workspace_names();
        let side=ui.active_side();
        let other=ui.browser.other_group(side).unwrap_or_else(||ui.browser.split(side,Edge::Right,None).unwrap());
        ui.focus_group(side,cx);
        ui.restore_workspace(name,cx);
        ui.toggle_project_card(side,cx);
        assert!(ui.cards.shown_in(side));
        (side,other,ui.browser.tab_count())
    }));
    cx.update_window(handle,|_,win,cx| {
        draw(win,cx);
        win.focus(&entity.read(cx).focus_handle.clone(),cx);
        let before = entity.read(cx).pane_path(side);
        send_key(win,cx,"ctrl-l");
        let ui = entity.read(cx);
        assert!(ui.cards.shown_in(side));
        assert!(ui.address_editing.is_none(),"Ctrl+L activated the invisible address bar behind a project card");
        assert!(!ui.address_input.focus_handle(cx).is_focused(win));
        assert_eq!(ui.pane_path(side),before);
        assert_eq!(ui.browser.tab_count(),count);
        entity.update(cx,|ui,cx|ui.focus_group(other,cx));
        draw(win,cx);
        win.focus(&entity.read(cx).focus_handle.clone(),cx);
        send_key(win,cx,"ctrl-l");
        let ui = entity.read(cx);
        assert_eq!(ui.address_editing,Some(other),"a card elsewhere must not suppress the visible address");
        assert!(ui.address_input.focus_handle(cx).is_focused(win));
        assert!(ui.cards.shown_in(side));
        send_key(win,cx,"escape");
        let ui=entity.read(cx);
        assert!(ui.cards.shown_in(side),"Esc in a sibling's address dismissed the project card");
        assert!(ui.address_editing.is_none() && ui.focus_handle.is_focused(win));
        entity.update(cx,|ui,cx|ui.focus_group(side,cx));
        draw(win,cx);
        assert!(entity.read(cx).cards.shown_in(side));
        send_key(win,cx,"escape");
        assert!(!entity.read(cx).cards.shown_in(side),"Esc no longer closes the active card");
        entity.update(cx,|ui,cx|ui.toggle_project_card(side,cx));
        draw(win,cx);
        assert!(entity.read(cx).cards.shown_in(side));
    }).unwrap();
    let pending = cx.update(|cx|entity.update(cx,|ui,cx| {
        let task = ui.card_visit(file.clone(),cx).unwrap();
        ui.close_project_card(cx);
        ui.toggle_project_card(side,cx);
        task
    }));
    pending.await;
    cx.update(|cx| {
        let ui=entity.read(cx);
        assert!(ui.cards.shown_in(side),"a late link closed a reopened project card");
        assert_eq!(ui.browser.tab_count(),count);
    });
    let pending = cx.update(|cx|entity.update(cx,|ui,cx| {
        let task = ui.card_visit(missing.clone(),cx).unwrap();
        ui.focus_group(other,cx);
        ui.focus_group(side,cx);
        ui.status="Возврат в проект".into();
        task
    }));
    pending.await;
    cx.update(|cx| assert_eq!(entity.read(cx).status,"Возврат в проект"));
    let pending = cx.update_window(handle,|_,win,cx| {
        let task=entity.update(cx,|ui,cx|ui.card_visit(folder.clone(),cx).unwrap());
        draw(win,cx);
        click("card-add",win,cx);
        assert!(entity.read(cx).cards.editing_project(name));
        task
    }).unwrap();
    pending.await;
    cx.update_window(handle,|_,win,cx| {
        assert!(entity.read(cx).cards.editing_project(name),"an older link submitted an editor");
        assert!(entity.update(cx,|ui,cx|ui.card_visit(folder.clone(),cx)).is_none());
        assert!(entity.read(cx).cards.editing_project(name));
        click("card-cancel",win,cx);
    }).unwrap();

    // All exit paths (title bar, system close, update) use this gate.
    // Never close the test window itself: check its decision and draft.
    cx.update_window(handle,|_,win,cx| {
        let key = filemanager_core::project_card::storage_key(name);
        let saved = |cx:&App|entity.read(cx).workspaces.as_ref().unwrap().value(&key).unwrap();
        let before = saved(cx);
        draw(win,cx);
        entity.update(cx,|ui,cx|ui.open_folder_field(win,cx));
        assert!(entity.read(cx).cards.editing_project(name),"folder editor did not open");
        draw(win,cx);
        assert!(entity.update(cx,|ui,cx|ui.prepare_window_close(cx)));
        assert!(win.dispatch_keystroke(gpui::Keystroke::parse("x").unwrap(),cx));
        draw(win,cx);
        assert!(!entity.update(cx,|ui,cx|ui.prepare_window_close(cx)));
        assert!(entity.read(cx).status.contains("Добавить"));
        assert!(entity.update(cx,|ui,cx|ui.dismiss_project_card(cx)));
        assert!(entity.update(cx,|ui,cx|ui.prepare_window_close(cx)));
        assert_eq!(saved(cx),before);
        for save in [false,true] {
            draw(win,cx);
            click("card-add",win,cx);
            assert!(entity.update(cx,|ui,cx|ui.prepare_window_close(cx)),"empty editor blocked exit");
            for key in ["z","z","q"] {
                assert!(win.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(),cx));
                draw(win,cx);
            }
            assert!(!entity.update(cx,|ui,cx|ui.prepare_window_close(cx)),"window would discard a dirty card");
            assert!(entity.read(cx).cards.editing_project(name));
            assert!(entity.read(cx).status.contains(name));
            assert_eq!(saved(cx),before);
            click(if save {"card-save"} else {"card-cancel"},win,cx);
            assert!(entity.update(cx,|ui,cx|ui.prepare_window_close(cx)));
            if save { assert!(saved(cx).unwrap().contains("zzq")); }
            else { assert_eq!(saved(cx),before); }
        }
    }).unwrap();
    // Resolve real paths after cancelling, reopening the same field or
    // editing it while the old filesystem request is in flight.
    let key = filemanager_core::project_card::storage_key(name);
    let saved = |cx:&App|entity.read(cx).workspaces.as_ref().unwrap().value(&key).unwrap();
    let before = cx.update(|cx|saved(cx));
    let enter_path = |win:&mut Window,cx:&mut App,path:&Path| {
        entity.update(cx,|ui,cx|ui.open_folder_field(win,cx));
        draw(win,cx);
        let mut input = gpui::Keystroke::parse("v").unwrap();
        input.key_char = Some(path.display().to_string());
        assert!(win.dispatch_keystroke(input,cx));
        draw(win,cx);
    };
    let pending = cx.update_window(handle,|_,win,cx| {
        enter_path(win,cx,&folder);
        let task = entity.update(cx,|ui,cx|ui.folder_submission(cx).unwrap());
        assert!(entity.update(cx,|ui,cx|ui.dismiss_project_card(cx)));
        draw(win,cx);
        enter_path(win,cx,&folder);
        task
    }).unwrap();
    pending.await;
    cx.update(|cx| {
        assert_eq!(saved(cx),before,"cancelled folder was added");
        assert!(entity.read(cx).cards.editing_project(name));
    });
    let pending = cx.update_window(handle,|_,win,cx| {
        let task = entity.update(cx,|ui,cx|ui.folder_submission(cx).unwrap());
        assert!(win.dispatch_keystroke(gpui::Keystroke::parse("x").unwrap(),cx));
        task
    }).unwrap();
    pending.await;
    cx.update(|cx| {
        assert_eq!(saved(cx),before);
        assert!(entity.read(cx).cards.editing_project(name));
        assert!(entity.update(cx,|ui,cx|ui.dismiss_project_card(cx)));
    });
    let pending = cx.update_window(handle,|_,win,cx| {
        draw(win,cx);
        enter_path(win,cx,&missing);
        let task = entity.update(cx,|ui,cx|ui.folder_submission(cx).unwrap());
        entity.update(cx,|ui,cx| {
            ui.close_project_card(cx);
            ui.toggle_project_card(side,cx);
            ui.status="Открыта новая карточка".into();
        });
        task
    }).unwrap();
    pending.await;
    cx.update(|cx| {
        assert_eq!(entity.read(cx).status,"Открыта новая карточка");
        assert_eq!(saved(cx),before);
    });
    let pending = cx.update_window(handle,|_,win,cx| {
        draw(win,cx);
        enter_path(win,cx,&folder);
        entity.update(cx,|ui,cx|ui.folder_submission(cx).unwrap())
    }).unwrap();
    pending.await;
    cx.update(|cx| {
        let card=filemanager_core::project_card::Card::load(saved(cx).as_deref());
        assert_eq!(card.folders.iter().filter(|f| f.path==folder).count(),1);
        assert!(!entity.read(cx).cards.editing_project(name));
    });
    cx.update(|cx|entity.update(cx,|ui,cx|ui.card_visit(missing.clone(),cx).unwrap())).await;
    cx.update(|cx| {
        let ui=entity.read(cx);
        assert!(ui.cards.shown_in(side));
        assert!(ui.status.contains("Нет.dwg"),"a current failure must remain visible");
    });
    let (older,newer) = cx.update(|cx|entity.update(cx,|ui,cx| {
        (ui.card_visit(folder.clone(),cx).unwrap(),ui.card_visit(file.clone(),cx).unwrap())
    }));
    older.await;
    newer.await;
    cx.update(|cx| {
        let ui=entity.read(cx);
        assert_eq!(ui.active_side(),side);
        assert_eq!(ui.browser.tab_count(),count+1);
        assert_eq!(ui.pane_path(side),folder);
        assert_eq!(ui.selected.as_ref(),Some(&file));
        assert!(!ui.cards.shown_in(side));
    });
    entity.update(cx,|ui,cx|check_card_recovery(ui,cx,name,side,&project));
}

/// Opening a card may write its initial folders. A failed read must not
/// overwrite existing bytes either there or via the folder context menu.
fn check_card_recovery(ui:&mut Explorer,cx:&mut gpui::Context<Explorer>,name:&str,side:GroupId,folder:&Path) {
    let key = filemanager_core::project_card::storage_key(name);
    let store = ui.workspaces.as_ref().unwrap().clone();
    let original = store.value(&key).unwrap().unwrap();
    let broken = r#"{"sections":[{"title":"Важная заметка","text":"..."#;
    store.set_value(&key,broken).unwrap();
    ui.toggle_project_card(side,cx);
    assert_eq!(store.value(&key).unwrap().as_deref(),Some(broken),"failed read overwrote the project card");
    assert!(!ui.cards.shown_in(side));
    assert!(ui.status.contains(name) && ui.status.contains("повреждена"),"{}",ui.status);
    ui.add_folder_to_project(name,folder.to_owned(),cx);
    assert_eq!(store.value(&key).unwrap().as_deref(),Some(broken));
    store.set_value(&key,&original).unwrap();
    ui.workspaces=None;
    ui.toggle_project_card(side,cx);
    assert!(!ui.cards.shown_in(side));
    assert!(ui.status.contains("База проектов недоступна"),"{}",ui.status);
    ui.workspaces=Some(store.clone());
    ui.toggle_project_card(side,cx);
    assert!(ui.cards.shown_in(side));
    assert_eq!(store.value(&key).unwrap(),Some(original));
    ui.close_project_card(cx);
}
