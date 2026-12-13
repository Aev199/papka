//! The colour rail must stay put when its clear action appears.
use super::*;

pub(super) fn check(win:&mut Window,cx:&mut App,entity:&Entity<Explorer>) {
    let side = entity.read(cx).active_side();
    let folder = entity.read(cx).pane_path(side);
    let files = [1,2].map(|n|folder.join(format!("{n}-{FILTER}.dwg")));
    let previous = entity.update(cx,|ui,cx| {
        let previous = ui.motion.layout.inspector_width;
        ui.dirs.cache.insert(folder.clone(),Arc::new(browser::scan_directory(&folder,100).unwrap()));
        ui.show_inspector = true;
        ui.set_view(false,true,cx);
        ui.set_label(files.to_vec(),None,cx);
        ui.click_entry(side,&folder,files[0].clone(),Default::default(),cx);
        win.focus(&ui.focus_handle,cx);
        previous
    });
    for n in [1,2] {
        if n==2 {
            entity.update(cx,|ui,cx| ui.click_entry(side,&folder,files[1].clone(),
                gpui::Modifiers { control:true,..Default::default() },cx));
        }
        for width in [300.,244.,220.] {
            entity.update(cx,|ui,cx| { ui.motion.layout.inspector_width=width; cx.notify(); });
            draw(win,cx);
            assert!(entity.read(cx).thumbs_view(side));
            let shell = rect("inspector-shell");
            assert_eq!(shell.size.width,px(width));
            let dots = RECTS.with_borrow(|r|r["choose-label"].clone());
            assert_eq!(dots.len(),Label::ALL.len());
            assert!(dots.windows(2).all(|pair|pair[0].right()<pair[1].left()));
            assert!(dots[0].left()>=shell.left() && dots.last().unwrap().right()<=shell.right());
            click("choose-label",win,cx);
            let clear = rect("remove-label");
            println!("inspector {width}, selected={n}, clear gutter={:?}",shell.right()-clear.right());
            assert!(clear.left()>dots.last().unwrap().right() && clear.right()<=shell.right()-px(8.));
            assert!(clear.top()>=shell.top() && clear.bottom()<=shell.bottom());
            assert_eq!(clear.size,size(px(18.),px(18.)));
            RECTS.with_borrow(|r|assert_eq!(r["choose-label"],dots));
            assert!(files[..n].iter().all(|f|entity.read(cx).label_of(f)==Some(Label::Important)));
            click("remove-label",win,cx);
            assert!(files.iter().all(|f|entity.read(cx).label_of(f).is_none()));
            assert_eq!(entity.read(cx).selection(),files[..n]);
            RECTS.with_borrow(|r|assert_eq!(r["choose-label"],dots));
        }
    }
    // A modal above the selected tiles owns its commands, not the inspector.
    send_key(win,cx,"ctrl-shift-n");
    let cancel = rect("dialog-cancel");
    let ok = rect("dialog-confirm");
    assert!(cancel.right()<ok.left() && cancel.top()==ok.top());
    assert!(cancel.left()>=px(0.) && ok.right()<=win.viewport_size().width);
    assert!(cancel.top()>=px(0.) && ok.bottom()<=win.viewport_size().height);
    assert!(entity.read(cx).folder_input.focus_handle(cx).is_focused(win));
    click("dialog-cancel",win,cx);
    assert!(!entity.read(cx).creating_folder);
    assert_eq!(entity.read(cx).selection(),files);
    entity.update(cx,|ui,cx| {
        ui.motion.layout.inspector_width=previous;
        ui.show_inspector=false;
        ui.click_entry(side,&folder,files[0].clone(),Default::default(),cx);
    });
    draw(win,cx);
}
