//! A view command changes the model immediately. Only the first layout
//! needs this handover, and only in the original tab and directory.
use std::path::{Path, PathBuf};

pub(crate) struct PaneMotion {
    pub tab_id: u64,
    pub folder: PathBuf,
    pub anchor: Option<PathBuf>,
    pub animate: bool,
}

impl PaneMotion {
    pub fn belongs_to(&self, tab_id: u64, folder: &Path) -> bool {
        self.tab_id == tab_id && self.folder == folder
    }

    /// A second command can arrive before GPUI has drawn the first one.
    /// Never derive the top path from an offset measured in the old units.
    pub fn retarget(&mut self, selected: Option<PathBuf>) {
        self.animate = false;
        if selected.is_some() { self.anchor = selected; }
    }

    pub fn destination(self, selected: Option<&Path>) -> Option<PathBuf> {
        selected.filter(|p| p.parent() == Some(&self.folder)).map(Path::to_path_buf)
            .or(self.anchor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pending() -> PaneMotion {
        PaneMotion { tab_id: 3, folder: "docs".into(), anchor: Some("docs/first".into()), animate: true }
    }

    #[test]
    fn other_tabs_and_visits_do_not_inherit_a_reveal() {
        let motion = pending();
        assert!(!motion.belongs_to(4, Path::new("docs")));
        assert!(!motion.belongs_to(3, Path::new("other")));
        assert!(motion.belongs_to(3, Path::new("docs")));
    }

    #[test]
    fn input_before_first_paint_wins_over_the_previous_selection() {
        let motion = pending();
        assert_eq!(motion.destination(Some(Path::new("docs/last"))), Some("docs/last".into()));
        assert_eq!(pending().destination(Some(Path::new("other/file"))), Some("docs/first".into()));
    }

    #[test]
    fn rapid_modes_keep_the_first_visible_path_without_replaying_motion() {
        let mut motion = pending();
        motion.retarget(None);
        assert!(!motion.animate);
        assert_eq!(motion.destination(None), Some("docs/first".into()));
        let mut motion = pending();
        motion.retarget(Some("docs/new".into()));
        assert_eq!(motion.destination(None), Some("docs/new".into()));
    }
}
