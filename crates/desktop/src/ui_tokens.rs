//! Semantic dimensions for the shared desktop controls, in logical pixels.
//! Stage 1 preserves Beta 105 geometry. Keep row density, list column widths,
//! and thumbnail sizing in their own layout policies.
pub(crate) const SIDEBAR_WIDTH: f32 = 220.;
pub(crate) const CONTROL_RADIUS: f32 = 4.;
pub(crate) const PANEL_RADIUS: f32 = 6.;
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
pub(crate) const SETTINGS_ROW_HEIGHT: f32 = 30.;
pub(crate) const CHOICE_HEIGHT: f32 = 24.;
pub(crate) const PALETTE_HEADER_HEIGHT: f32 = 44.;
pub(crate) const PALETTE_FOOTER_HEIGHT: f32 = 28.;
pub(crate) const CHECKBOX_SIZE: f32 = 16.;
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

/// Compact status information without removing commands or shrinking their hit targets.
pub(crate) fn compact_status(width:f32)->bool {width<850.}
/// Allow short file names and sizes to fit at 1024 px with a 220 px sidebar.
/// This is only a ceiling. Flex can still shrink the label for active filters.
pub(crate) fn status_selection_width(width: f32) -> f32 {
    (width - 520.).clamp(140., 360.)
}

pub(crate) fn status_filter_width(width:f32)->f32 {
    if compact_status(width) {(width*0.24).clamp(100.,160.)} else {200.}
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


#[cfg(test)]
mod tests {
    use super::*;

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
    }

    #[test]
    fn status_filter_reserves_space_in_narrow_windows() {
        assert_eq!(status_selection_width(640.), 140.);
        assert_eq!(status_selection_width(804.), 284.);
        assert_eq!(status_selection_width(1200.), 360.);
        assert_eq!(status_filter_width(400.),100.);
        assert_eq!(status_filter_width(600.),144.);
        assert_eq!(status_filter_width(800.),160.);
        assert_eq!(status_filter_width(850.),200.);
        assert!(!compact_status(1200.));
    }

    #[test]
    fn icon_controls_have_room_for_their_content() {
        assert!(TOOLBAR_BUTTON_SIZE - ICON_SIZE >= 12.);
        assert!(STATUS_BUTTON_SIZE - SMALL_ICON_SIZE >= 8.);
        assert!(DIALOG_BUTTON_HEIGHT >= ICON_SIZE + 8.);
        assert!(PANEL_RADIUS >= CONTROL_RADIUS);
    }
}
