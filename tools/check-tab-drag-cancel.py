"""Run the Escape handler's drag cancellation prelude without starting a GUI."""
from pathlib import Path
import subprocess
import tempfile

repo = Path(__file__).resolve().parents[1]
source = (repo / "crates/desktop/src/keys.rs").read_text()
main = (repo / "crates/desktop/src/main.rs").read_text()
clear = main.split("fn clear_file_drag(&mut self) {", 1)[1].split("    }", 1)[0]
body = source.split("pub(crate) fn key_dismiss(", 1)[1].split("if let Some(resize)", 1)[0]
# Only the drag part: the dialogs closed before it need the whole window state.
prelude = "self.dock_hover=None;" + body.split("self.dock_hover=None;", 1)[1]
with tempfile.TemporaryDirectory(prefix="filemanager-drag-cancel-") as folder:
    path = Path(folder)
    (path / "test.rs").write_text("""
#[derive(Default)]
struct Reorder { active: bool }
impl Reorder { fn clear(&mut self) { self.active = false; } }
#[derive(Default)]
struct Motion { tab_reorder: Reorder }
#[derive(Default)]
struct Manual { pointer: Option<()>, transfer_modifier: bool }
struct State {
    dock_hover: Option<()>, selection: usize, motion: Motion, manual_drag: Manual,
    right_drag: Option<()>, drag_paths: Vec<usize>, drag_target: std::cell::RefCell<usize>,
    file_drag: bool, spring: Option<()>, edge_scroll: Option<()>,
}
struct Window;
struct Context { active_drag: bool, notified: bool }
impl Context {
    fn stop_active_drag(&mut self, _: &mut Window) -> bool {
        let was_active = self.active_drag; self.active_drag = false; was_active
    }
    fn notify(&mut self) { self.notified = true; }
}
impl State {
    fn clear_file_drag(&mut self) {
""" + clear + """
    }
    fn escape(&mut self, window: &mut Window, cx: &mut Context) {
""" + prelude + """
    }
}
fn main() {
    for (active, right) in [(true, None), (false, Some(())), (true, Some(()))] {
        let hover = Some(());
        let mut state = State {
            right_drag: right, drag_paths: vec![7], drag_target: 42.into(),
            dock_hover: hover, selection: 7, file_drag: true, spring: Some(()), edge_scroll: Some(()),
            motion: Motion { tab_reorder: Reorder { active: true } },
            manual_drag: Manual { pointer: Some(()), transfer_modifier: true },
        };
        let mut cx = Context { active_drag: active, notified: false };
        state.escape(&mut Window, &mut cx);
        assert!(!cx.active_drag, "Escape must stop drag before mouse release can drop");
        assert!(state.right_drag.is_none() && state.drag_paths.is_empty() && *state.drag_target.borrow()==0);
        assert!(state.dock_hover.is_none());
        assert!(!state.motion.tab_reorder.active && !state.file_drag);
        assert!(state.manual_drag.pointer.is_none() && !state.manual_drag.transfer_modifier);
        assert!(state.spring.is_none() && state.edge_scroll.is_none());
        assert_eq!(state.selection, 7);
        assert!(cx.notified);
    }
}
""")
    subprocess.run(["rustc", "--edition=2024", str(path / "test.rs"), "-o", str(path / "test")], check=True)
    subprocess.run([str(path / "test")], check=True)
print("Escape cancels an active drag with and without a dock overlay")
