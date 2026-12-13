//! Exercise text entry through GPUI input events, not direct path assignment.
use super::*;

pub(super) fn check_address(handle: gpui::AnyWindowHandle, cx: &mut App, entity: &Entity<Explorer>, root: &std::path::Path) {
    let ui = entity.read(cx);
    let side = ui.active_side();
    let source = ui.pane_path(side);
    let before = ui.selection();
    let input = ui.address_input.clone();
    let target = root.join("Проект с пробелом");
    std::fs::create_dir(&target).unwrap();
    assert!(!before.is_empty());
    cx.update_window(handle, |_,win,cx| {
        send_key(win,cx,"ctrl-l");
        assert!(input.focus_handle(cx).is_focused(win));
        assert_eq!(input.read(cx).selected_value().as_ref(),source.to_str().unwrap());
    }).unwrap();
    let missing = target.with_file_name("Опечатка").to_string_lossy().into_owned();
    for (text,error) in [("", "Введите путь"), ("проект", "Нужен полный путь"), (missing.as_str(), "Не удалось открыть папку")] {
        cx.update_window(handle, |_,win,cx| {
            input.update(cx, |edit,cx| edit.replace_all(text.to_owned(),win,cx));
            send_key(win,cx,"enter");
        }).unwrap();
        cx.update_window(handle, |_,win,cx| {
            draw(win,cx);
            let ui = entity.read(cx);
            assert_eq!(ui.address_editing, Some(side), "{text}: lost the address editor");
            assert!(input.focus_handle(cx).is_focused(win));
            assert_eq!(input.read(cx).value().as_ref(), text);
            assert!(ui.status.starts_with(error), "{text}: {}",ui.status);
            assert_eq!(ui.pane_path(side),source);
            assert_eq!(ui.selection(),before);
        }).unwrap();
    }
    cx.update_window(handle, |_,win,cx| {
        input.update(cx, |edit,cx| edit.replace_all(format!("\"{}\"",target.display()),win,cx));
        send_key(win,cx,"enter");
    }).unwrap();
    cx.update_window(handle, |_,win,cx| {
        draw(win,cx);
        let ui = entity.read(cx);
        assert_eq!(ui.pane_path(side),target);
        assert!(ui.address_editing.is_none() && ui.focus_handle.is_focused(win));
        send_key(win,cx,"ctrl-l");
        input.update(cx, |edit,cx| edit.replace_all("отменить",win,cx));
        send_key(win,cx,"escape");
        let ui = entity.read(cx);
        assert!(ui.address_editing.is_none() && ui.focus_handle.is_focused(win));
        assert_eq!(ui.pane_path(side),target);
    }).unwrap();
}
