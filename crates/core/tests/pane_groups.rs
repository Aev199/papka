use filemanager_core::panes::{Workspace, Edge, Node, GroupId, MAX_GROUPS, tab_titles};

#[test]
fn split_move_close_and_reopen_keep_tabs_and_stable_ids() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = Workspace::new(dir.path()).unwrap();
    let first = w.active;
    w.new_tab(first, dir.path()).unwrap();
    let second = w.split(first, Edge::Right, Some((first, 1))).unwrap();
    assert_eq!(w.leaves(), vec![first, second]);
    w.new_tab(second, dir.path()).unwrap();
    w.toggle_pin(second, 0);
    w.close_tab(second, 0);
    assert_eq!(w.group(second).unwrap().tabs.len(), 2);
    w.move_tab(second, 1, first, 0).unwrap();
    w.close_tab(first, 0);
    assert!(w.reopen_closed());
    assert_eq!(w.group(first).unwrap().tabs.len(), 2);
    w.close_group(second);
    let third = w.split(first, Edge::Bottom, None).unwrap();
    assert!(third.0 > second.0);
    assert_eq!(w.neighbour(first, Edge::Bottom), Some(third));
    assert_eq!(w.other_group(third), Some(first));
}

#[test]
fn limits_and_invalid_moves_are_atomic() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = Workspace::new(dir.path()).unwrap();
    let first = w.active;
    for _ in 1..MAX_GROUPS { w.split(first, Edge::Right, None).unwrap(); }
    let before = w.signature();
    assert!(w.split(first, Edge::Bottom, None).is_err());
    assert!(w.move_tab(first, 999, w.active, 0).is_err());
    assert_eq!(w.signature(), before);
    assert!(w.group(GroupId(999)).is_none());
}

#[test]
fn tree_codec_rejects_invalid_and_bounds_ratios() {
    let n = Node::decode("h(0.5,1,v(0.6,2,3))").unwrap();
    assert_eq!(Node::decode(&n.encode()), Some(n));
    for input in ["", "h(NaN,1,2)", "1 trailing", "v(0.5,1)", "-2"] {
        assert!(Node::decode(input).is_none(), "{input}");
    }
    assert_eq!(Node::decode("h(2,1,2)").unwrap().encode(), "h(0.85,1,2)");
    let mut deep = "1".to_string();
    for _ in 0..10 { deep = format!("h(0.5,1,{deep})"); }
    assert!(Node::decode(&deep).is_none());
}

#[test]
fn matching_titles_show_parent() {
    let paths = ["/a/Документы", "/b/Документы", "/a/Расчёты"].map(std::path::PathBuf::from);
    assert_eq!(tab_titles(&paths), ["a · Документы", "b · Документы", "Расчёты"]);
    let nested = ["/Грозный/РД/Чертежи", "/Левшино/РД/Чертежи"].map(std::path::PathBuf::from);
    assert_eq!(tab_titles(&nested), ["Грозный · Чертежи", "Левшино · Чертежи"]);
    // Several tabs of one folder are not told apart by repeating its parent.
    let same = ["/a/Документы", "/a/Документы"].map(std::path::PathBuf::from);
    assert_eq!(tab_titles(&same), ["Документы", "Документы"]);
}

#[test]
fn moving_last_tab_collapses_source_and_keeps_target_active() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = Workspace::new(dir.path()).unwrap();
    let first = w.active;
    let second = w.split(first, Edge::Right, None).unwrap();
    w.move_tab(second, 0, first, 1).unwrap();
    assert_eq!(w.leaves(), vec![first]);
    assert_eq!(w.active, first);
    assert_eq!(w.tab_count(), 2);
}

#[test]
fn splitting_by_transfer_at_tab_limit_does_not_create_extra_tab() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = Workspace::new(dir.path()).unwrap(); let first=w.active;
    for _ in 1..100 { w.new_tab(first,dir.path()).unwrap(); }
    assert!(w.new_tab(first,dir.path()).is_err());
    let second=w.split(first,Edge::Bottom,Some((first,99))).unwrap();
    assert_eq!(w.tab_count(),100);
    assert_eq!(w.active,second);
    assert!(w.split(second,Edge::Right,None).is_err());
}

#[test]
fn ratios_titles_navigation_and_closed_stack_are_independent() {
    let dir=tempfile::tempdir().unwrap(); let sub=dir.path().join("sub"); std::fs::create_dir(&sub).unwrap();
    let mut w=Workspace::new(dir.path()).unwrap(); let first=w.active;
    w.active_mut().navigate(&sub).unwrap();
    let second=w.split(first,Edge::Right,None).unwrap();
    assert!(!w.active_pane().can_go_back());
    assert!(w.group(first).unwrap().tabs[0].pane.can_go_back());
    w.set_ratio(&[],0.99); assert!(w.root.encode().starts_with("h(0.85,"));
    let signature=w.signature(); w.set_ratio(&[],0.2); assert_eq!(w.signature(),signature);
    w.focus(first); assert_eq!(w.other_group(first),Some(second));
    w.new_tab(first,dir.path()).unwrap(); w.close_tab(first,1);
    w.close_group(first); assert!(w.reopen_closed()); assert_eq!(w.active,second);
    w.close_group(second); assert_eq!(w.groups.len(),1);
}

#[test]
fn close_pane_reopens_active_first_without_duplicating_pinned_tabs() {
    use filemanager_core::panes::ViewMode;
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("active");
    std::fs::create_dir(&sub).unwrap();
    let mut w = Workspace::new(dir.path()).unwrap();
    let pane = w.split(w.active, Edge::Right, None).unwrap();
    w.toggle_pin(pane, 0);
    w.new_tab(pane, &sub).unwrap();
    w.active_group_mut().set_view(ViewMode::Thumbnails);
    // Windows temp paths may use an 8.3 alias. Capture exactly what the tab displays.
    let opened = w.active_pane().path.clone();
    assert_eq!(std::fs::canonicalize(&opened).unwrap(), std::fs::canonicalize(&sub).unwrap());
    w.active_mut().set_column_width(opened.clone(), Some(350.));
    w.new_tab(pane, dir.path()).unwrap();
    w.group_mut(pane).unwrap().active_tab = 1;
    w.close_group(pane);
    assert_eq!(w.tab_count(), 2);
    assert!(w.active_group().tabs[1].pinned);
    assert!(w.reopen_closed());
    assert_eq!(w.active_pane().path, opened);
    assert_eq!(w.active_group().view(), ViewMode::Thumbnails);
    assert_eq!(w.active().column_width(&opened), Some(350.));
    assert!(w.reopen_closed());
    assert!(!w.reopen_closed());
}

#[test]
fn splitting_at_limit_preserves_layout_focus_and_tabs() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = Workspace::new(dir.path()).unwrap();
    for _ in 1..MAX_GROUPS { w.split(w.active, Edge::Bottom, None).unwrap(); }
    let before = (w.root.encode(), w.active, w.tab_count());
    assert!(w.split(w.active, Edge::Right, None).is_err());
    assert_eq!(before, (w.root.encode(), w.active, w.tab_count()));
}

#[test]
fn balancing_three_panes_keeps_focus_and_equalizes_area() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = Workspace::new(dir.path()).unwrap();
    let right = w.split(w.active, Edge::Right, None).unwrap();
    let bottom = w.split(right, Edge::Bottom, None).unwrap();
    w.set_ratio(&[true], 0.2);
    let ids = w.leaves();
    w.balance_panes();
    assert_eq!(w.active, bottom);
    assert_eq!(w.leaves(), ids);
    let Node::Split { ratio, second, .. } = w.root else { panic!() };
    assert!((ratio - 1.0/3.0).abs() < 1e-6);
    let Node::Split { ratio, .. } = *second else { panic!() };
    assert_eq!(ratio, 0.5);
}

#[test]
fn pane_undo_preserves_live_changes_and_never_duplicates_pinned_tabs() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = Workspace::new(dir.path()).unwrap();
    let left = w.active;
    let right = w.split(left, Edge::Right, None).unwrap();
    w.set_ratio(&[], 0.37);
    let tree = w.root.clone();
    w.toggle_pin(right, 0);
    let pinned = w.active().id();
    w.new_tab(right, dir.path()).unwrap();
    let current = w.active().id();
    w.close_group(right);
    w.new_tab(left, dir.path()).unwrap();
    let other = w.active().id();
    assert!(w.restore_pane());
    assert_eq!(w.root, tree);
    assert_eq!(w.active().id(), current);
    assert_eq!(w.active_group().tabs[0].id(), pinned);
    assert_eq!(w.tab_count(), 4);
    let survivor = w.group(left).unwrap();
    assert_eq!(survivor.tabs[survivor.active_tab].id(), other);
    assert!(!w.restore_pane());
    assert!(!w.reopen_closed());
    w.close_group(right);
    assert!(w.reopen_closed());
    assert!(!w.restore_pane());
}

#[test]
fn restoring_a_pane_keeps_previously_closed_tabs_in_history() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = Workspace::new(dir.path()).unwrap();
    let pane = w.split(w.active, Edge::Right, None).unwrap();
    w.new_tab(pane, dir.path()).unwrap();
    w.close_tab(pane, 1);
    w.close_group(pane);
    assert!(w.restore_pane());
    assert!(w.reopen_closed());
    assert_eq!(w.active, pane);
    assert_eq!(w.active_group().tabs.len(), 2);
    assert!(!w.reopen_closed());
}

#[test]
fn different_ancestor_depths_do_not_produce_identical_tab_labels() {
    let paths = [
        "/РД/Архив/Чертежи",
        "/Архив/Том1/Чертежи",
        "/Рабочие/Том1/Чертежи",
        "/Архив/Том1/Чертежи",
        "/РД/Расчёты",
    ].map(std::path::PathBuf::from);
    let titles = tab_titles(&paths);
    assert_eq!(titles[0], "Архив · Чертежи");
    assert_eq!(titles[1], "Архив · Том1 · Чертежи");
    assert_ne!(titles[1], titles[2]);
    assert_eq!(titles[1], titles[3]);
    assert_eq!(titles[4], "Расчёты");
    let mut reversed = paths;
    reversed.reverse();
    assert_eq!(tab_titles(&reversed), titles.into_iter().rev().collect::<Vec<_>>());
}

#[test]
fn directional_focus_uses_the_shared_edge_in_uneven_layouts() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = Workspace::new(dir.path()).unwrap();
    let left = w.active;
    let right = w.split(left, Edge::Right, None).unwrap();
    let lower = w.split(right, Edge::Bottom, None).unwrap();
    w.set_ratio(&[true], 0.8);
    let narrow = w.split(right, Edge::Left, None).unwrap();
    w.set_ratio(&[true,false], 0.15);
    assert_eq!(w.neighbour(left, Edge::Right), Some(narrow));
    assert_eq!(w.neighbour(narrow, Edge::Right), Some(right));
    assert_eq!(w.neighbour(lower, Edge::Top), Some(right));
    assert_eq!(w.neighbour(right, Edge::Right), None);
}
