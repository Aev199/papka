//! Actual GPUI layout and resolved palette. No screenshot or compositor.
use super::*;

pub(super) fn check_pane_chrome(cx:&mut App) {
    for width in [860,1024,1420] {
        for light in [false,true] {
            let bounds = Bounds { origin:Default::default(), size:size(px(width as f32),px(720.)) };
            let mut explorer = None;
            let options = WindowOptions { window_bounds:Some(WindowBounds::Windowed(bounds)), ..Default::default() };
            let handle = cx.open_window(options,|win,cx| {
                let entity = cx.new(|cx| Explorer::new(win,cx));
                entity.update(cx,|ui,cx| {
                    ui.tour = None;
                    ui.show_inspector = false;
                    ui.show_sidebar = true;
                    theme::set_animations(false);
                    theme::set_light(light);
                    Theme::change(if light {ThemeMode::Light} else {ThemeMode::Dark},Some(win),cx);
                    view::apply_component_theme(cx);
                });
                explorer = Some(entity.clone());
                cx.new(|cx|Root::new(entity,win,cx))
            }).unwrap();
            let entity = explorer.unwrap();
            cx.update_window(handle.into(),|_,win,cx| {
                let first = entity.read(cx).active_side();
                let single = entity.read(cx).pane_chrome(first);
                assert_eq!(single.header,theme::themed(theme::SURFACE));
                let right = entity.update(cx,|ui,_|ui.browser.split(first,Edge::Right,None).unwrap());
                for count in [2,4] {
                    if count == 4 {
                        entity.update(cx,|ui,_| {
                            ui.browser.split(first,Edge::Bottom,None).unwrap();
                            ui.browser.split(right,Edge::Bottom,None).unwrap();
                        });
                    }
                    let mut origins = Vec::new();
                    let mut shape = None;
                    for side in entity.read(cx).browser.leaves() {
                        entity.update(cx,|ui,cx|ui.focus_group(side,cx));
                        draw(win,cx);
                        let ui = entity.read(cx);
                        assert_eq!(ui.active_side(),side);
                        let active = ui.pane_chrome(side);
                        let header = rect("focused-nav");
                        let tab = rect("focused-tab");
                        assert_eq!(RECTS.with_borrow(|r|r["focused-nav"].len()),1);
                        assert_eq!(RECTS.with_borrow(|r|r["other-nav"].len()),count-1);
                        // The canvas measures the fill inside the 1 px lower border.
                        assert_eq!(header.size.height+px(1.),px(crate::ui_tokens::NAV_BAR_HEIGHT));
                        assert_eq!(tab.bottom(),header.top());
                        assert!(!origins.contains(&header.origin));
                        origins.push(header.origin);
                        assert_eq!(*shape.get_or_insert(header.size),header.size);
                        for peer in ui.browser.leaves().into_iter().filter(|id|*id!=side) {
                            let passive = ui.pane_chrome(peer);
                            assert_eq!(passive.header,theme::themed(theme::PANEL));
                            assert_eq!(passive.frame,single.frame);
                            assert_ne!(active.frame,passive.frame);
                            assert_ne!(active.header,passive.header);
                        }
                    }
                    let hot = entity.read(cx).pane_chrome(entity.read(cx).active_side());
                    println!("chrome width={width} light={light} panes={count} nav={shape:?} fill={:06x} frame={:06x}",hot.header,hot.frame);
                }
            }).unwrap();
        }
    }
}
