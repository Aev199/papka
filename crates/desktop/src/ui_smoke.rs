//! Opt-in smoke observations. No names, input values, frame requests or
//! timers. Only the isolated executable can start the bounded trace writer.
use std::{io::Write, sync::{OnceLock, mpsc::{SyncSender, sync_channel}}, time::Instant};

struct Probe {
    start: Instant,
    sender: SyncSender<String>,
}

fn open() -> Option<Probe> {
    if std::env::var("PAPKA_UI_TRACE").as_deref() != Ok("1") { return None; }
    let path = filemanager_core::path_utils::app_data_dir().join("ui-frames.csv");
    let (sender, receiver) = sync_channel::<String>(256);
    std::thread::Builder::new().name("ui-smoke".into()).spawn(move || {
        let Ok(mut file) = std::fs::File::create_new(path) else { return };
        let (hover, open) = crate::motion_policy::review_clocks();
        if writeln!(file, "#clocks,{},{}", hover.as_millis(), open).is_err() { return; }
        for line in receiver.iter().take(100_000) {
            if file.write_all(line.as_bytes()).is_err() { return; }
        }
    }).ok()?;
    Some(Probe { start: Instant::now(), sender })
}

pub(crate) fn observe(ui: &crate::Explorer, input: bool, edge: bool, status_width: u32) {
    if !filemanager_core::path_utils::TEST_PROFILE { return; }
    static TRACE: OnceLock<Option<Probe>> = OnceLock::new();
    let Some(trace) = TRACE.get_or_init(open) else { return };
    let group = ui.active_side();
    let key = (group, ui.pane_path(group));
    let y = ui.scroll_handles.get(&key).map_or(0., |h| -f32::from(h.0.borrow().base_handle.offset().y));
    let mode = ui.displayed_view(group).code();
    let spatial = ui.motion.spatial.get(&group).is_some_and(|m| m.active());
    let reflow = ui.motion.lists.get(&key).is_some_and(|m| m.active(Instant::now()));
    let depth = ui.context_menu.as_ref().map_or(0, |menu| {
        1 + u8::from(menu.cascade.open.is_some()) + u8::from(menu.cascade.nested.is_some())
    });
    // Content classes only: do not record paths, titles or text.
    use crate::quick_look::QuickContent;
    let preview = match ui.quick_look.as_ref().map(|look| &look.content) {
        None => 0,
        Some(QuickContent::Loading) => 1,
        Some(QuickContent::Image(_)) => 2,
        Some(QuickContent::Message(_)) => 3,
        Some(QuickContent::Table(_)) => 5,
        Some(_) => 4,
    };
    // Milliseconds since first observation, event, mode, morph, glide,
    // vertical offset, drag scroll, effects, shell icons, row reflow, menu, file drag, preview,
    // measured status width in logical pixels (0 for an input event).
    let _ = trace.sender.try_send(format!("{},{},{mode},{},{},{y:.0},{},{},{},{},{depth},{},{preview},{status_width}\n",
        trace.start.elapsed().as_millis(), u8::from(input), u8::from(spatial), u8::from(ui.smooth.active()),
        u8::from(edge), u8::from(crate::theme::animations()), u8::from(ui.icons.enabled), u8::from(reflow), u8::from(ui.file_drag)));
}
