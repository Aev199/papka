//! Exercise text entry through GPUI input events, not direct path assignment.
use super::*;

pub(super) fn check_address(handle: gpui::AnyWindowHandle, cx: &mut App, entity: &Entity<Explorer>, root: &std::path::Path) {
    let ui = entity.read(cx);
    let side = ui.active_side();
    let source = ui.pane_path(side);
    let before = ui.selection();
    let input = ui.address_input.clone();
    let target = root.join("Проект с пробелом и длинным архивным путём").join("РД").join("Чертежи");
    std::fs::create_dir_all(&target).unwrap();
    assert!(!before.is_empty());
    cx.update_window(handle, |_,win,cx| {
        send_key(win,cx,"ctrl-l");
        assert!(input.focus_handle(cx).is_focused(win));
        assert_eq!(input.read(cx).selected_value().as_ref(),source.to_str().unwrap());
    }).unwrap();
    cx.update_window(handle, |_,win,cx| send_key(win,cx,"enter")).unwrap();
    cx.update_window(handle, |_,win,cx| {
        draw(win,cx);
        let ui = entity.read(cx);
        assert!(ui.focus_handle.is_focused(win));
        assert_eq!(ui.selection(),before,"confirming the current path cleared selection");
        send_key(win,cx,"ctrl-l");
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
        let (caption,full) = crate::messages::status_labels(&ui.status);
        assert_eq!(full,format!("Открыта папка {}",target.display()));
        let measure = |text: String| {
            let run = gpui::TextRun {len:text.len(),font:win.text_style().font(),color:gpui::black(),
                background_color:None,underline:None,strikethrough:None,letter_spacing:None};
            win.text_system().shape_line(text.into(),px(ui_tokens::SECONDARY_TEXT),&[run],None).width
        };
        let room = rect("status-message").size.width;
        let compact = measure(caption.clone());
        let old = measure(full);
        println!("address: full={old:?} caption={compact:?} available={room:?}");
        assert_eq!(caption,"Открыта: Чертежи · РД");
        assert!(compact<=room && old>room);
        send_key(win,cx,"ctrl-l");
        input.update(cx, |edit,cx| edit.replace_all("отменить",win,cx));
        send_key(win,cx,"escape");
        let ui = entity.read(cx);
        assert!(ui.address_editing.is_none() && ui.focus_handle.is_focused(win));
        assert_eq!(ui.pane_path(side),target);
    }).unwrap();
    let target = target.join("Планы");
    std::fs::create_dir(&target).unwrap();
    let file = target.join("План работ.dwg");
    std::fs::write(&file,"fixture").unwrap();
    let request = entity.update(cx, |ui,_| ui.dirs.begin(&target,true).unwrap());
    cx.update_window(handle, |_,win,cx| {
        send_key(win,cx,"ctrl-l");
        input.update(cx, |edit,cx| edit.replace_all(format!("\"{}\"",file.display()),win,cx));
        send_key(win,cx,"enter");
    }).unwrap();
    cx.update_window(handle, |_,win,cx| {
        entity.update(cx,|ui,_| {
            assert_eq!(ui.search.reveal_on_load.as_ref().map(|(_,p)|p),Some(&file));
            visits::finish_refresh(ui,&target,request,browser::scan_directory(&target,100).map_err(|e|e.to_string()));
        });
        draw(win,cx);
        assert_eq!(entity.read(cx).selection(),[file.clone()]);
        assert!(entity.read(cx).focus_handle.is_focused(win));
    }).unwrap();
}
