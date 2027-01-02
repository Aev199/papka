//! Semantic dimensions for the shared desktop controls, in logical pixels.
//! Stage 1 preserves Beta 105 geometry. Keep row density, list column widths,
//! and thumbnail sizing in their own layout policies.
pub(crate) const SIDEBAR_WIDTH: f32 = 220.;
pub(crate) const CONTROL_RADIUS: f32 = 4.;
pub(crate) const PANEL_RADIUS: f32 = 6.;
/// Floating overlays (menus, palette, modals, Quick Look) get a gentle 8 px corner.
pub(crate) const OVERLAY_RADIUS: f32 = 8.;
pub(crate) const ICON_SIZE: f32 = 16.;
pub(crate) const SMALL_ICON_SIZE: f32 = 14.;
pub(crate) const TOOLBAR_BUTTON_SIZE: f32 = 30.;
pub(crate) const STATUS_BUTTON_SIZE: f32 = 24.;
pub(crate) const DIALOG_BUTTON_HEIGHT: f32 = 28.;
pub(crate) const FOCUS_MARK_WIDTH: f32 = 3.;
pub(crate) const FOCUS_MARK_HEIGHT: f32 = 16.;

// Typography roles in UI chrome, not document/preview content.
pub(crate) const CAPTION_TEXT: f32 = 11.;
pub(crate) const SECONDARY_TEXT: f32 = 12.;
pub(crate) const BODY_TEXT: f32 = 13.;
pub(crate) const SECTION_TITLE_TEXT: f32 = 14.;
pub(crate) const DIALOG_TITLE_TEXT: f32 = 15.;
pub(crate) const MENU_ROW_HEIGHT: f32 = 28.;
pub(crate) const PALETTE_ROW_HEIGHT: f32 = 30.;
pub(crate) const SETTINGS_ROW_HEIGHT: f32 = 28.;
pub(crate) const CHOICE_HEIGHT: f32 = 24.;
pub(crate) const PALETTE_HEADER_HEIGHT: f32 = 44.;
pub(crate) const PALETTE_FOOTER_HEIGHT: f32 = 28.;
#[cfg(test)]
pub(crate) const CHECKBOX_SIZE: f32 = 16.;
#[cfg(test)]
pub(crate) const CHECKMARK_SIZE: f32 = 12.;
pub(crate) const INSPECTOR_LABEL_WIDTH: f32 = 84.;
pub(crate) const INSPECTOR_PREVIEW_HEIGHT: f32 = 240.;
pub(crate) const INSPECTOR_TEXT_HEIGHT: f32 = 220.;
pub(crate) const JUMP_ROW_HEIGHT: f32 = 40.;
pub(crate) const POPUP_MARGIN: f32 = 8.;
pub(crate) const TITLE_BAR_HEIGHT: f32 = 32.;
pub(crate) const STATUS_BAR_HEIGHT: f32 = 32.;
pub(crate) const NAV_BAR_HEIGHT: f32 = 36.;
pub(crate) const SIDEBAR_ROW_HEIGHT: f32 = 28.;

/// File rows and tile sizes are independent of pane controls. Keep button
/// widths fixed so the breadcrumb budget and saved column widths stay put.
#[derive(Clone, Copy)]
pub(crate) struct PanelMetrics {
    pub tabs: f32,
    pub nav: f32,
    pub control: f32,
    pub header: f32,
    pub sidebar: f32,
    pub status: f32,
}

pub(crate) fn panels(compact: bool) -> PanelMetrics {
    if compact {
        PanelMetrics { tabs: 28., nav: 30., control: 28., header: 24., sidebar: 24., status: 28. }
    } else {
        PanelMetrics { tabs: 34., nav: NAV_BAR_HEIGHT, control: TOOLBAR_BUTTON_SIZE,
            header: 28., sidebar: SIDEBAR_ROW_HEIGHT, status: STATUS_BAR_HEIGHT }
    }
}

/// Keep all three navigation targets and recover space for the path in splits.
#[derive(Clone, Copy)]
pub(crate) struct NavigationBar {
    pub button: f32, pub inset: f32, pub gap: f32, pub favorite: bool, pub path: f32,
}

pub(crate) fn navigation_bar(width: f32) -> NavigationBar {
    let favorite = width >= 300.;
    let (button, inset, gap) = if favorite { (TOOLBAR_BUTTON_SIZE, 8., 4.) }
        else if width >= 240. { (26., 5., 2.) } else { (24., 4., 2.) };
    // The optional star adds one control, a spacer and two gaps.
    let controls = 3. * (button + gap) + if favorite { button + 8. + 2. * gap } else { 0. };
    let path = (width - controls - 2. * inset - 10.).max(0.);
    NavigationBar { button, inset, gap, favorite, path }
}

/// A project badge shares the header with the first visible tab, its
/// padding and two fixed commands. Preserve the layer icon and project
/// close target. Below 224 px the tab strip can still scroll.
pub(crate) fn project_header_limits(pane_width: f32) -> (f32,f32) {
    let shared = (pane_width - 2. * TOOLBAR_BUTTON_SIZE - 8. - 4.).max(0.);
    let project = (shared * 0.5).min(shared - 96.).clamp(56.,180.);
    (project, (shared - project).clamp(96.,200.))
}

/// Pair drives only for busy sidebars; asynchronous capacity replies
/// and navigating between locations must not change the number of rows.
pub(crate) fn drive_columns(drives: usize) -> usize {
    if drives >= 4 { 2 } else { 1 }
}

/// Unknown totals are not a warning. Compare integers at the 90% boundary:
/// f32 can round a nearly full large volume onto the threshold.
pub(crate) fn drive_usage(free: u64, total: u64) -> (f32, bool) {
    if total == 0 { return (0., false); }
    (total.saturating_sub(free) as f32 / total as f32, u128::from(free) * 10 < u128::from(total))
}

/// Compact status information without removing commands or shrinking their hit targets.
pub(crate) fn compact_status(width:f32)->bool {width<850.}
/// Allow short file names and sizes to fit at 1024 px with a 220 px sidebar.
/// This is only a ceiling. Flex can still shrink the label for active filters.
pub(crate) fn status_selection_width(width: f32) -> f32 {
    (width - 520.).clamp(140., 360.)
}

/// Shared maximum widths for the two states of quick input, each filter
/// name, the transfer toggle and optional readouts. Never depend on a toast.
pub(crate) struct StatusLayout {
    pub input: f32,
    pub chip: f32,
    pub gap: f32,
    pub transfer: f32,
    pub indicators: f32,
}

impl StatusLayout {
    pub fn divider_margin(&self) -> f32 {
        (4. - self.gap).max(0.)
    }

    /// Without a transfer, reuse its toggle, two buttons and outer gaps.
    /// Give the longer type name priority without losing the label, and
    /// never move controls in response to a toast or progress update.
    pub fn filter_captions(&self, copying: bool) -> (f32, f32) {
        if copying || self.chip == 0. { return (self.chip, self.chip); }
        let available = 2. * self.chip + self.transfer + 2. * STATUS_BUTTON_SIZE + 3. * 4.;
        let kind = (available - 60.).min(128.);
        (kind, (available - kind).min(128.))
    }
}

pub(crate) fn status_layout(width: f32) -> StatusLayout {
    if width < 750. {
        StatusLayout { input: if width < 600. {84.} else {108.}, chip: 0., gap: 2., transfer: STATUS_BUTTON_SIZE, indicators: 48. }
    } else if width < 1000. {
        StatusLayout { input: 132., chip: 48., gap: 4., transfer: STATUS_BUTTON_SIZE, indicators: 56. }
    } else if width < 1200. {
        StatusLayout { input: 160., chip: 84., gap: 4., transfer: 132., indicators: 88. }
    } else {
        StatusLayout { input: 200., chip: 128., gap: 6., transfer: 140., indicators: 216. }
    }
}

/// Offset relative to the work area, initial extent and resize floor.
/// High DPI and remote sessions can leave less than the usual minimum.
pub(crate) fn window_axis(available: f32, preferred: f32, minimum: f32) -> (f32, f32, f32) {
    let available = available.max(1.);
    let floor = minimum.min(available);
    let extent = (available * 0.92).min(preferred).max(floor);
    ((available - extent) * 0.5, extent, floor)
}

/// Modal card limits. Preserve space for its frame at every window size.
pub(crate) fn dialog_geometry(width:f32,height:f32,wanted_width:f32,wanted_height:f32)->(f32,f32){
    ((width-POPUP_MARGIN*2.).max(0.).min(wanted_width),
        (height-POPUP_MARGIN*2.).max(0.).min(wanted_height))
}

/// Top inset and available content height in logical pixels. Cap the list
/// height but never assume a large monitor.
pub(crate) fn palette_geometry(viewport_height: f32) -> (f32,f32,f32) {
    let viewport = viewport_height.max(0.);
    let top = (viewport * 0.12).min(64.);
    let available = (viewport - top - POPUP_MARGIN).max(0.);
    let list = (available - PALETTE_HEADER_HEIGHT - PALETTE_FOOTER_HEIGHT - 2.).clamp(0.,380.);
    (top,available,list)
}


pub(crate) fn command_list_height(available: f32) -> f32 {
    if available < PALETTE_ROW_HEIGHT { return available.max(0.); }
    (available / PALETTE_ROW_HEIGHT).floor() * PALETTE_ROW_HEIGHT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_navigation_keeps_the_path_and_three_buttons() {
        for w in [180., 200., 220., 240., 299., 300., 420.] {
            let bar = navigation_bar(w);
            assert!(bar.button >= 24. && bar.path >= 84.);
            if w >= 220. { assert!(bar.path >= 108.); }
            assert_eq!(bar.favorite,w>=300.);
            let fixed = if bar.favorite {4.*bar.button+5.*bar.gap+8.} else {3.*(bar.button+bar.gap)};
            assert!(bar.path + fixed + 2.*bar.inset + 10. <= w);
        }
    }

    #[test]
    fn startup_geometry_stays_in_work_area_at_high_dpi() {
        assert_eq!(window_axis(420.,860.,480.),(0.,420.,420.));
        assert_eq!(window_axis(500.,860.,480.),(10.,480.,480.));
        assert_eq!(window_axis(1920.,1360.,760.),(280.,1360.,760.));
    }

    #[test]
    fn shared_controls_keep_beta_105_geometry() {
        assert_eq!([SIDEBAR_WIDTH, CONTROL_RADIUS, PANEL_RADIUS], [220., 4., 6.]);
        assert_eq!([ICON_SIZE, SMALL_ICON_SIZE, TOOLBAR_BUTTON_SIZE, STATUS_BUTTON_SIZE,
            DIALOG_BUTTON_HEIGHT, FOCUS_MARK_WIDTH, FOCUS_MARK_HEIGHT],
            [16., 14., 30., 24., 28., 3., 16.]);
    }

    #[test]
    fn hierarchy_and_control_geometry_are_consistent() {
        assert!(CAPTION_TEXT < SECONDARY_TEXT && SECONDARY_TEXT < BODY_TEXT);
        assert!(BODY_TEXT < SECTION_TITLE_TEXT && SECTION_TITLE_TEXT < DIALOG_TITLE_TEXT);
        assert!(CHECKBOX_SIZE >= CHECKMARK_SIZE + 4.);
        assert!(SETTINGS_ROW_HEIGHT >= CHECKBOX_SIZE + 8.);
        assert!(CHOICE_HEIGHT >= SECONDARY_TEXT + 8.);
        assert!(MENU_ROW_HEIGHT >= BODY_TEXT + 8.);
        assert!(PALETTE_ROW_HEIGHT >= BODY_TEXT + 8.);
        assert!(PALETTE_HEADER_HEIGHT > PALETTE_FOOTER_HEIGHT);
    }

    #[test]
    fn modal_cards_fit_small_windows_without_negative_dimensions(){
        assert_eq!(dialog_geometry(760.,480.,620.,560.),(620.,464.));
        assert_eq!(dialog_geometry(400.,240.,620.,560.),(384.,224.));
        assert_eq!(dialog_geometry(10.,10.,620.,560.),(0.,0.));
    }

    #[test]
    fn popup_geometry_respects_small_viewports() {
        for height in [100.,240.,400.,720.,1080.] {
            let (top,available,list) = palette_geometry(height);
            assert!(top+available <= height);
            assert!(list <= 380. && list >= 0.);
            assert!(list <= available);
        }
        assert_eq!(palette_geometry(1080.).2,380.);
        for h in 160..=1200 {
            let limit = palette_geometry(h as f32).2;
            let rows = command_list_height(limit);
            assert!(rows <= limit && limit - rows < PALETTE_ROW_HEIGHT);
            assert_eq!(rows % PALETTE_ROW_HEIGHT, 0.);
        }
    }

    #[test]
    fn short_drive_lists_keep_one_column_and_an_odd_last_drive_keeps_a_row() {
        for (drives, rows) in [(0usize, 0), (1, 1), (3, 3), (4, 2), (5, 3), (8, 4)] {
            assert_eq!(drives.div_ceil(drive_columns(drives)), rows);
        }
    }

    #[test]
    fn drive_warning_keeps_the_ten_percent_boundary() {
        assert_eq!(drive_usage(0, 0), (0., false));
        assert_eq!(drive_usage(110, 100), (0., false));
        assert_eq!(drive_usage(10, 100), (0.9, false));
        assert_eq!(drive_usage(0, u64::MAX), (1., true));
        assert!(drive_usage(999_999_999, 10_000_000_000).1);
        assert!(!drive_usage(u64::MAX, u64::MAX).1);
    }

    #[test]
    fn a_project_and_one_tab_fit_without_stealing_toolbar_buttons() {
        for width in 224..=1200 {
            let (project,tab) = project_header_limits(width as f32);
            assert!((56. ..=180.).contains(&project) && (96. ..=200.).contains(&tab));
            assert!(project + tab + 2. * TOOLBAR_BUTTON_SIZE + 12. <= width as f32);
        }
        assert_eq!(project_header_limits(598.),(180.,200.));
        assert_eq!(project_header_limits(150.),(56.,96.));
    }

    #[test]
    fn status_filter_reserves_space_in_narrow_windows() {
        assert_eq!(status_selection_width(640.), 140.);
        assert_eq!(status_selection_width(804.), 284.);
        assert_eq!(status_selection_width(1200.), 360.);
        assert_eq!(status_layout(640.).input,108.);
        assert_eq!(status_layout(804.).input,132.);
        assert_eq!(status_layout(1200.).input,200.);
        assert!(!compact_status(1200.));
    }

    #[test]
    fn pinned_status_controls_leave_a_readable_count_at_each_breakpoint() {
        for width in [540., 600., 640., 750., 804., 1000., 1140., 1200.] {
            let layout = status_layout(width);
            // Six buttons + divider, outer padding; toggle, pause, cancel;
            // field, type menu, two reset buttons and the colour swatch.
            let commands = 6. * STATUS_BUTTON_SIZE + 6. * 2. + 9. + 8. + 4.;
            let transfer = layout.transfer + 2. * STATUS_BUTTON_SIZE + 3. * 4.;
            let (kind, label) = layout.filter_captions(true);
            let (idle_kind, idle_label) = layout.filter_captions(false);
            assert_eq!((kind,label),(layout.chip,layout.chip));
            assert!(idle_kind >= kind && idle_label >= label);
            assert!(idle_kind + idle_label <= kind + label + transfer);
            let filters = layout.input + kind + label + 3. * STATUS_BUTTON_SIZE + 12.;
            let divider = 1. + 2. * layout.divider_margin();
            let free = width - commands - transfer - filters - divider - 8. * layout.gap;
            assert!(free >= if width < 600. {90.} else if width < 1200. {112.} else {170.}, "{width}: {free}");
        }
    }

    #[test]
    fn icon_controls_have_room_for_their_content() {
        assert!(TOOLBAR_BUTTON_SIZE - ICON_SIZE >= 12.);
        assert!(STATUS_BUTTON_SIZE - SMALL_ICON_SIZE >= 8.);
        assert!(DIALOG_BUTTON_HEIGHT >= ICON_SIZE + 8.);
        assert!(PANEL_RADIUS >= CONTROL_RADIUS);
    }
}
