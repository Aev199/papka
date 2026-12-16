//! Use the actual GPUI scrollbar, including its hit area. A margin alone
//! moves the bar along with the scroll handle and fails the track click.
use super::*;

pub(super) fn check(win: &mut Window, cx: &mut App, entity: &Entity<Explorer>) {
    let side = entity.read(cx).active_side();
    let old_mode = Theme::global(cx).scrollbar_mode;
    Theme::set_scrollbar_mode(gpui_component::scroll::ScrollbarMode::Always, cx);
    let old = entity.update(cx, |ui, _| ui.pane_list_widths.insert(side, [1300.,140.,110.,90.]));
    let folder = entity.read(cx).pane_path(side);
    for columns in [true, false] {
        entity.update(cx, |ui, cx| ui.set_view(columns, false, cx));
        draw(win,cx);
        draw(win,cx);
        send_key(win,cx,"end");
        draw(win,cx);
        let ui = entity.read(cx);
        let horizontal = if columns { &ui.column_scroll_handles } else { &ui.list_scroll_handles }[&side].clone();
        let vertical = ui.scroll_handles[&(side,folder.clone())].0.borrow().base_handle.clone();
        let bounds = ui.pane_bounds[&side];
        assert!(horizontal.max_offset().x > px(100.),"columns={columns} offset={:?} widths={:?} bounds={:?}", horizontal.max_offset(), ui.list_widths_for(side),bounds);
        assert!(vertical.max_offset().y > px(0.));
        assert_eq!(ui.selected.as_ref(), Some(&folder.join("79.txt")));
        let left = horizontal.offset().x > -horizontal.max_offset().x / 2.;
        let x = if left {bounds.right()-px(10.)} else {bounds.left()+px(10.)};
        let before = horizontal.offset().x;
        press_at(win,cx,MouseButton::Left,gpui::point(x,bounds.bottom()-px(7.)));
        assert_ne!(horizontal.offset().x,before,"track outside rows, columns={columns}");
        assert_eq!(entity.read(cx).selected.as_ref(), Some(&folder.join("79.txt")));
        assert_eq!(vertical.bounds().bottom(), bounds.bottom()-px(16.));
        assert_eq!(vertical.offset().y, -vertical.max_offset().y);
    }
    entity.update(cx, |ui,_| {
        ui.pane_list_widths.insert(side,[140.,80.,70.,60.]);
    });
    draw(win,cx);
    let ui = entity.read(cx);
    let rows = ui.scroll_handles[&(side,folder)].0.borrow().base_handle.clone();
    assert_eq!(ui.list_scroll_handles[&side].max_offset().x,px(0.));
    assert_eq!(rows.bounds().bottom(),ui.pane_bounds[&side].bottom());
    entity.update(cx, |ui,_| {
        ui.pane_list_widths.remove(&side);
        if let Some(saved) = old { ui.pane_list_widths.insert(side,saved); }
    });
    Theme::set_scrollbar_mode(old_mode,cx);
}
