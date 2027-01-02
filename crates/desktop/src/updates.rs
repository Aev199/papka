//! Update checks, download, install and restart (see core `update`).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use filemanager_core::update::{self, Channel, Origin, Update};
use gpui::{AnyElement, Context, MouseButton, div, prelude::*, px};

use crate::Explorer;
use crate::theme::*;
use crate::ui_tokens as ui;

/// The build's version: CI stamps it, local builds are "-dev".
pub(crate) const VERSION: &str = match option_env!("PAPKA_VERSION") {
    Some(version) => version,
    None => concat!(env!("CARGO_PKG_VERSION"), "-dev"),
};
pub(crate) const COMMIT: &str = match option_env!("PAPKA_COMMIT") { Some(commit) => commit, None => "" };

pub(crate) const CHANNEL_KEY: &str = "update_channel";
pub(crate) const AUTO_KEY: &str = "update_auto";
const SKIPPED_KEY: &str = "update_skipped";
const CHECKED_KEY: &str = "update_checked_at";
/// How long Papka looks for a file the browser is downloading.
const WATCH: Duration = Duration::from_secs(20 * 60);
const DAY: u64 = 24 * 60 * 60;

#[derive(Clone, Default)]
pub(crate) enum Phase {
    #[default]
    Idle,
    Checking,
    Available(Update),
    Downloading { update: Update, done: u64, total: Option<u64> },
    /// Installed; runs from the next start.
    Ready(Update),
    RolledBack,
    Failed(String),
    /// GitHub is out of reach (a firewall lets only the browser out).
    Blocked(String),
}

/// What a check came back with.
enum Outcome {
    Found(Update),
    Latest,
    Blocked(String),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum UpdateAction { Skip, Close, Update, Restart, DownloadBrowser, OpenPage, Retry }

impl UpdateAction {
    pub(crate) fn is_primary(self) -> bool {
        matches!(self, Self::Update | Self::Restart | Self::DownloadBrowser | Self::Retry)
    }
}

#[derive(Clone)]
pub(crate) struct UpdateDialogState {
    pub phase: Phase,
    pub focus: Option<UpdateAction>,
    pub has_page: bool,
}

pub(crate) fn dialog_actions(phase: &Phase, has_page: bool) -> Vec<UpdateAction> {
    match phase {
        Phase::Available(_) => vec![UpdateAction::Skip, UpdateAction::Close, UpdateAction::Update],
        Phase::Ready(_) | Phase::RolledBack => vec![UpdateAction::Close, UpdateAction::Restart],
        Phase::Blocked(_) => vec![UpdateAction::Close, UpdateAction::DownloadBrowser],
        Phase::Failed(_) if has_page => vec![UpdateAction::OpenPage, UpdateAction::Close, UpdateAction::Retry],
        Phase::Failed(_) => vec![UpdateAction::Close, UpdateAction::Retry],
        Phase::Idle | Phase::Checking | Phase::Downloading { .. } => Vec::new(),
    }
}

#[derive(Default)]
pub(crate) struct Updates {
    pub(crate) phase: Phase,
    pub(crate) channel: Channel,
    pub(crate) auto: bool,
    skipped: Option<String>,
    pub(crate) dialog: bool,
    pub(crate) dialog_focus: Option<UpdateAction>,
    /// The update being installed, for a retry after a failure.
    offered: Option<Update>,
    /// Result line for a check asked for by hand.
    pub(crate) note: Option<String>,
    /// Looking in Downloads for the file the browser is fetching.
    watch_generation: u64,
    /// Identifies the active download/install task so stale completions cannot overwrite rollback.
    download_generation: u64,
    /// Files in Downloads refused as they are now: not compared again.
    refused: Arc<Mutex<std::collections::HashSet<update::FileStamp>>>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs())
}

fn current_exe() -> std::io::Result<PathBuf> {
    std::env::current_exe().and_then(|exe| exe.canonicalize().or(Ok(exe)))
}

/// Only stamped Windows builds update themselves: a dev build is always "older".
pub(crate) fn can_self_update() -> bool {
    cfg!(windows) && option_env!("PAPKA_VERSION").is_some()
        && !filemanager_core::path_utils::TEST_PROFILE
}

impl Updates {
    pub(crate) fn load_from_values(values: &std::collections::HashMap<String, String>) -> Updates {
        let value = |key: &str| values.get(key).cloned();
        Updates {
            channel: value(CHANNEL_KEY).map_or(Channel::Stable, |key| Channel::from_key(&key)),
            auto: !filemanager_core::path_utils::TEST_PROFILE && value(AUTO_KEY).is_none_or(|flag| flag != "0"),
            skipped: value(SKIPPED_KEY),
            ..Updates::default()
        }
    }

    pub(crate) fn has_offered_page(&self) -> bool {
        self.offered.is_some()
    }

    pub(crate) fn tab_focus(&mut self, reverse: bool) {
        let actions = dialog_actions(&self.phase, self.offered.is_some());
        if actions.is_empty() {
            self.dialog_focus = None;
            return;
        }
        let next = match self.dialog_focus.and_then(|current| actions.iter().position(|&a| a == current)) {
            None => actions.last().copied(),
            Some(index) => {
                let step = if reverse { actions.len() - 1 } else { 1 };
                actions.get((index + step) % actions.len()).copied()
            }
        };
        self.dialog_focus = next;
    }

    pub(crate) fn previous_exists() -> bool {
        !filemanager_core::path_utils::TEST_PROFILE && current_exe().is_ok_and(|exe| update::previous_path(&exe).exists())
    }
}

impl Explorer {
    fn remember(&self, key: &str, value: &str) {
        if let Some(store) = &self.workspaces { let _ = store.set_value(key, value); }
    }

    /// A quiet check soon after start, then daily while the app stays open.
    pub(crate) fn start_update_checks(&mut self, cx: &mut Context<Self>) {
        if !can_self_update() { return; }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(8)).await;
            loop {
                let alive = this.update(cx, |this, cx| {
                    let last = this.workspaces.as_ref().and_then(|store| store.value(CHECKED_KEY).ok().flatten())
                        .and_then(|text| text.parse::<u64>().ok()).unwrap_or(0);
                    // Downloads cost nothing to look at: every hour.
                    // GitHub once a day.
                    let due = now().saturating_sub(last) >= DAY;
                    if this.updates.auto && matches!(this.updates.phase, Phase::Idle) {
                        this.check_updates_from(false, due, cx);
                    }
                }).is_ok();
                if !alive { break; }
                cx.background_executor().timer(Duration::from_secs(60 * 60)).await;
            }
        }).detach();
    }

    pub(crate) fn check_updates(&mut self, manual: bool, cx: &mut Context<Self>) {
        self.check_updates_from(manual, true, cx);
    }

    /// Looks in Downloads (a file the browser fetched) and — when
    /// `online` — on GitHub itself.
    fn check_updates_from(&mut self, manual: bool, online: bool, cx: &mut Context<Self>) {
        if filemanager_core::path_utils::TEST_PROFILE {
            if manual { self.updates.note = Some("Самообновление отключено в тестовой сборке".into()); cx.notify(); }
            return;
        }
        match &self.updates.phase {
            Phase::Checking | Phase::Downloading { .. } => return,
            // Installed (or rolled back) but not restarted yet: this process
            // still reports the old version, so a check would offer the same
            // update again. The pending restart is what is left to do.
            Phase::Ready(_) | Phase::RolledBack => {
                if manual {
                    self.updates.dialog = true;
                    self.updates.dialog_focus = None;
                    self.about_open = false;
                    cx.notify();
                }
                return;
            }
            _ => {}
        }
        self.updates.phase = Phase::Checking;
        self.updates.dialog_focus = None;
        self.updates.note = None;
        let channel = self.updates.channel;
        // A skipped version is passed over, not allowed to hide newer ones.
        let skipped = (!manual).then(|| self.updates.skipped.clone()).flatten();
        // A check asked for by hand looks at every file again.
        if manual { if let Ok(mut known) = self.updates.refused.lock() { known.clear(); } }
        let refused_files = self.updates.refused.clone();
        let task = cx.background_spawn(async move {
            // Every source is asked; the newest offer wins.
            let mut best: Option<Update> = None;
            let mut consider = |found: Update| {
                if skipped.as_deref() == Some(found.version.as_str()) { return; }
                if best.as_ref().is_none_or(|best| update::compare_versions(&found.version, &best.version).is_gt()) {
                    best = Some(found);
                }
            };
            // A file waiting in Downloads is worth a request of its own:
            // it is compared with the release it claims to be.
            let known = refused_files.lock().map(|known| known.clone()).unwrap_or_default();
            let downloads = update::downloads_dir();
            let waiting = downloads.as_ref()
                .is_some_and(|downloads| !update::fresh_candidates(downloads, VERSION, &update::exe_version, &known).is_empty());
            let list = (online || waiting).then(|| update::fetch(&update::releases_url(), &mut |_, _| {}));
            let mut refused = None;
            if let Some(downloads) = downloads.as_ref().filter(|_| waiting) {
                let found = update::downloaded_offer_for(channel, downloads, VERSION, &update::exe_version,
                    list.as_ref().and_then(|list| list.as_deref().ok()), &update::fetch, &known);
                if let Ok(mut known) = refused_files.lock() { known.extend(found.refused); }
                match found.offer {
                    Some(Ok(found)) => consider(found),
                    Some(Err(error)) => refused = Some(error.to_string()),
                    None => {}
                }
            }
            let online_result = list.filter(|_| online)
                .map(|list| list.and_then(|list| update::check_in(&list, VERSION, channel, &update::fetch)));
            if let Some(Ok(Some(found))) = &online_result { consider(found.clone()); }
            if let Some(found) = best { return Outcome::Found(found); }
            match online_result {
                None | Some(Ok(_)) => match refused {
                    Some(reason) if manual => Outcome::Failed(format!("файл из «Загрузок» отклонён: {reason}")),
                    _ => Outcome::Latest,
                },
                Some(Err(error)) if error.kind() == std::io::ErrorKind::InvalidData => Outcome::Failed(error.to_string()),
                Some(Err(error)) => Outcome::Blocked(error.to_string()),
            }
        });
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |this, cx| {

                // Something else moved on meanwhile (a rollback): keep it.
                if !matches!(this.updates.phase, Phase::Checking) { return; }
                this.updates.phase = Phase::Idle;
                this.updates.dialog_focus = None;
                if channel != this.updates.channel {
                    cx.notify();
                    return;
                }
                if online { this.remember(CHECKED_KEY, &now().to_string()); }
                match outcome {
                    Outcome::Found(found) if manual || this.updates.skipped.as_deref() != Some(found.version.as_str()) => {
                        this.updates.dialog = manual;
                        if manual { this.about_open = false; }
                        this.updates.phase = Phase::Available(found);
                    }
                    Outcome::Found(_) | Outcome::Latest => if manual {
                        this.updates.note = Some(format!("Установлена последняя версия ({})", channel.label().to_lowercase()));
                    },
                    Outcome::Blocked(reason) => if manual {
                        this.about_open = false;
                        this.updates.dialog = true;
                        this.updates.phase = Phase::Blocked(reason);
                    },
                    Outcome::Failed(reason) => if manual { this.updates.note = Some(format!("Проверка обновлений: {reason}")); },
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    pub(crate) fn close_update_dialog(&mut self, cx: &mut Context<Self>) {
        self.updates.dialog = false;
        self.updates.dialog_focus = None;
        cx.notify();
    }

    pub(crate) fn activate_update_focus(&mut self, cx: &mut Context<Self>) {
        let Some(action) = self.updates.dialog_focus else { return };
        if !dialog_actions(&self.updates.phase, self.updates.offered.is_some()).contains(&action) {
            self.updates.dialog_focus = None;
            cx.notify();
            return;
        }
        match action {
            UpdateAction::Skip => self.skip_update(cx),
            UpdateAction::Close => self.close_update_dialog(cx),
            UpdateAction::Update | UpdateAction::Retry => self.download_update(cx),
            UpdateAction::Restart => self.restart_for_update(cx),
            UpdateAction::DownloadBrowser => self.download_in_browser(cx),
            UpdateAction::OpenPage => {
                if let Some(found) = &self.updates.offered {
                    cx.open_url(&found.page);
                }
            }
        }
    }

    /// Opens the release in the browser (the one program allowed out) and
    /// watches Downloads until the file arrives.
    pub(crate) fn download_in_browser(&mut self, cx: &mut Context<Self>) {
        let channel = self.updates.channel;
        cx.open_url(&update::browser_url(channel));
        self.updates.dialog = false;
        self.updates.dialog_focus = None;
        self.updates.phase = Phase::Idle;
        self.status = "Скачайте Papka.exe в браузере — Папка заметит его в «Загрузках» и предложит установить".into();
        self.updates.watch_generation = self.updates.watch_generation.wrapping_add(1);
        let watch_gen = self.updates.watch_generation;
        cx.spawn(async move |this, cx| {
            let started = std::time::Instant::now();
            while started.elapsed() < WATCH {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let Ok(refused_files) = this.update(cx, |this, _| {
                    (this.updates.watch_generation == watch_gen && this.updates.channel == channel)
                        .then(|| this.updates.refused.clone())
                }) else { break; };
                if refused_files.is_none() { break; }
                let found = cx.background_spawn(async move {
                    let refused_files = refused_files?;
                    let known = refused_files.lock().map(|known| known.clone()).unwrap_or_default();
                    let downloads = update::downloads_dir()?;
                    if update::fresh_candidates(&downloads, VERSION, &update::exe_version, &known).is_empty() { return None; }
                    // GitHub is usually out of reach here; if it answers
                    // after all, the file is compared with its release.
                    let list = update::fetch(&update::releases_url(), &mut |_, _| {}).ok();
                    let found = update::downloaded_offer_for(channel, &downloads, VERSION, &update::exe_version, list.as_deref(), &update::fetch, &known);
                    if let Ok(mut known) = refused_files.lock() { known.extend(found.refused); }
                    found.offer
                }).await;
                let stop = this.update(cx, |this, cx| {
                    if this.updates.watch_generation != watch_gen || this.updates.channel != channel { return true; }
                    let found = match found {
                        None => return false,
                        Some(Err(error)) => {
                            this.status = format!("Файл из «Загрузок» отклонён: {error}");
                            cx.notify();
                            return true;
                        }
                        Some(Ok(found)) => found,
                    };
                    if matches!(this.updates.phase, Phase::Idle | Phase::Blocked(_)) {
                        this.status = format!("Найдена скачанная версия {}", found.version);
                        this.updates.phase = Phase::Available(found);
                        this.updates.dialog = true;
                        this.updates.dialog_focus = None;
                        cx.notify();
                    }
                    true
                }).unwrap_or(true);
                if stop { break; }
            }
        }).detach();
        cx.notify();
    }

    pub(crate) fn skip_update(&mut self, cx: &mut Context<Self>) {
        if let Phase::Available(found) = &self.updates.phase {
            self.remember(SKIPPED_KEY, &found.version);
            self.updates.skipped = Some(found.version.clone());
        }
        self.updates.phase = Phase::Idle;
        self.updates.dialog = false;
        self.updates.dialog_focus = None;
        cx.notify();
    }

    pub(crate) fn download_update(&mut self, cx: &mut Context<Self>) {
        if filemanager_core::path_utils::TEST_PROFILE { return; }
        let found = match &self.updates.phase {
            Phase::Available(found) => found.clone(),
            Phase::Failed(_) => match self.updates.offered.clone() { Some(found) => found, None => return },
            _ => return,
        };
        self.updates.offered = Some(found.clone());
        self.updates.dialog_focus = None;
        if !cfg!(windows) {
            self.updates.phase = Phase::Failed("Обновление устанавливается только в Windows-версии".into());
            cx.notify();
            return;
        }
        self.updates.download_generation = self.updates.download_generation.wrapping_add(1);
        let download_gen = self.updates.download_generation;
        self.updates.phase = Phase::Downloading { update: found.clone(), done: 0, total: None };
        let progress = Arc::new(Mutex::new((0u64, None::<u64>)));
        let shown = progress.clone();
        let job = found.clone();
        let task = cx.background_spawn(async move {
            let exe = current_exe()?;
            let bytes = update::get(&job.exe_url, &mut |done, total| {
                if let Ok(mut progress) = progress.lock() { *progress = (done, total); }
            })?;
            update::install(&exe, &bytes, &job.sha256)
        });
        // Progress is read on a timer: the download runs off the UI thread.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            let (done, total) = shown.lock().map_or((0, None), |progress| *progress);
            let running = this.update(cx, |this, cx| {
                if this.updates.download_generation != download_gen { return false; }
                if let Phase::Downloading { done: shown_done, total: shown_total, .. } = &mut this.updates.phase {
                    *shown_done = done;
                    *shown_total = total;
                    cx.notify();
                    true
                } else { false }
            }).unwrap_or(false);
            if !running { break; }
        }).detach();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.updates.download_generation != download_gen
                    || !matches!(this.updates.phase, Phase::Downloading { .. }) {
                    return;
                }
                this.updates.phase = match result {
                    Ok(()) => {
                        this.status = format!("Версия {} установлена и запустится при следующем старте", found.version);
                        Phase::Ready(found)
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied =>
                        Phase::Failed("Нет прав на запись в папку программы. Скачайте новую версию со страницы выпуска.".into()),
                    Err(error) => Phase::Failed(format!("Обновление не установлено: {error}")),
                };
                this.updates.dialog = true;
                this.updates.dialog_focus = None;
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    /// Saves the session, starts the installed EXE and closes this one.
    pub(crate) fn restart_for_update(&mut self, cx: &mut Context<Self>) {
        if !self.prepare_exit(false,cx) {
            self.updates.dialog = false;
            self.updates.dialog_focus = None;
            return;
        }
        let mut handoff = None;
        let result = current_exe().and_then(|exe| {
            handoff = self.writable_store()?.prepare_restart(&self.browser)?;
            let mut command = std::process::Command::new(exe);
            if let Some(key) = &handoff { command.arg("--resume-window").arg(key); }
            command.spawn()
        });
        match result {
            Ok(_) => cx.quit(),
            Err(error) => {
                if let (Some(store), Some(key)) = (&self.workspaces, handoff) {
                    let _ = store.cancel_restart(&key);
                }
                self.updates.dialog = false;
                self.updates.dialog_focus = None;
                self.status = format!("Не удалось перезапустить: {error}. Запустите Papka заново вручную");
                cx.notify();
            }
        }
    }

    pub(crate) fn rollback_update(&mut self, cx: &mut Context<Self>) {
        if filemanager_core::path_utils::TEST_PROFILE { return; }
        if matches!(self.updates.phase, Phase::Downloading { .. } | Phase::Checking) {
            self.updates.note = Some("Дождитесь завершения текущей проверки или загрузки обновления".into());
            cx.notify();
            return;
        }
        match current_exe().and_then(|exe| update::rollback(&exe)) {
            Ok(()) => {
                self.updates.download_generation = self.updates.download_generation.wrapping_add(1);
                self.updates.phase = Phase::RolledBack;
                self.updates.dialog = true;
                self.updates.dialog_focus = None;
            }
            Err(error) => self.updates.note = Some(format!("Откат не выполнен: {error}")),
        }
        cx.notify();
    }

    pub(crate) fn set_update_preferences(&mut self, auto: bool, channel: Channel) {
        if self.updates.channel != channel
            && matches!(self.updates.phase, Phase::Available(_) | Phase::Failed(_) | Phase::Blocked(_)) {
            // Another source may offer a different version. A download in
            // progress or an installed update is left alone.
            self.updates.phase = Phase::Idle;
            self.updates.offered = None;
            self.updates.dialog = false;
            self.updates.dialog_focus = None;
        }
        let auto = auto && !filemanager_core::path_utils::TEST_PROFILE;
        self.updates.auto = auto;
        self.updates.channel = channel;
    }

    /// Title bar pill: something to act on.
    pub(crate) fn update_badge(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let label = match &self.updates.phase {
            Phase::Available(found) => format!("Обновление {}", found.version),
            Phase::Downloading { done, total, .. } => match total {
                Some(total) if *total > 0 => format!("Загрузка {}%", done * 100 / total),
                _ => "Загрузка…".into(),
            },
            Phase::Ready(_) | Phase::RolledBack => "Перезапустить".into(),
            _ => return None,
        };
        Some(div().id("update-badge").mr_1().h(px(22.)).px_2().flex().items_center().gap_1()
            .rounded(px(ui::CONTROL_RADIUS)).border_1().border_color(accent_alpha(0x40))
            .cursor_pointer().bg(rgb(ACCENT_SOFT)).text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT))
            .hover(|s| s.bg(rgb(HOVER))).active(|s| s.opacity(0.8))
            .tooltip(|window, cx| gpui_component::tooltip::Tooltip::new("Открыть сведения об обновлении").build(window, cx))
            .child(gpui::svg().path("fm/download.svg").size(px(12.)).text_color(rgb(ACCENT)))
            .child(label)
            .on_click(cx.listener(|this, _, _, cx| {
                this.updates.dialog = true;
                this.updates.dialog_focus = None;
                this.about_open = false;
                cx.notify();
            }))
            .into_any_element())
    }

    pub(crate) fn update_dialog(&self, state: &UpdateDialogState, popup: crate::popup_motion::Phase, window: &gpui::Window, cx: &mut Context<Self>) -> AnyElement {
        use crate::view::{text_button, ButtonKind};
        let (card_width, card_height) = crate::ui_tokens::dialog_geometry(
            window.viewport_size().width / px(1.),
            window.viewport_size().height / px(1.),
            460.,
            520.,
        );
        let button = |id: &'static str, label: &'static str, action: UpdateAction| {
            let primary = action.is_primary();
            text_button(id, label, if primary { ButtonKind::Primary } else { ButtonKind::Ghost })
                .when(state.focus == Some(action), |button| button.border_2().border_color(focus_ring(primary)))
        };
        let close = |this: &mut Explorer, cx: &mut Context<Explorer>| { this.close_update_dialog(cx); };
        let mut card = div().id("update-card").w(px(card_width)).max_h(px(card_height)).min_h_0().overflow_y_scroll()
            .p_4().flex().flex_col().gap_3().rounded(px(crate::ui_tokens::OVERLAY_RADIUS))
            .bg(rgb(RAISED)).border_1().border_color(rgb(BORDER_STRONG)).shadow(crate::theme::overlay_shadow(true))
            .text_size(px(crate::ui_tokens::BODY_TEXT)).text_color(rgb(TEXT))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let heading = |text: String| div().text_size(px(crate::ui_tokens::DIALOG_TITLE_TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).child(text);
        let notes = |found: &Update| {
            let mut list = div().id("update-notes").max_h(px(220.)).overflow_y_scroll().flex().flex_col().gap_1()
                .text_size(px(crate::ui_tokens::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED));
            if found.notes.is_empty() { list = list.child("Описание изменений не приложено."); }
            for note in found.notes.iter().take(40) { list = list.child(format!("•  {note}")); }
            list
        };
        let footer = || div().pt_2p5().border_t_1().border_color(rgb(BORDER)).flex().flex_wrap().gap_2().justify_end();
        let current = format!("Сейчас установлена {VERSION}");
        match &state.phase {
            Phase::Available(found) => {
                card = card.child(heading(format!("Доступна версия {}{}", found.version, if found.prerelease { " (бета)" } else { "" })))
                    .child(div().text_size(px(crate::ui_tokens::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM)).child(current))
                    .when(!found.exe_url.starts_with("https://"), |card| card.child(div().text_size(px(crate::ui_tokens::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM))
                        .child(format!("Файл: {}", found.exe_url))))
                    .when(found.origin == Origin::DownloadedVerified, |card| card.child(div().text_size(px(crate::ui_tokens::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED))
                        .child("Файл сверен с выпуском на GitHub: контрольная сумма совпала.")))
                    .when(found.origin == Origin::DownloadedUnverified, |card| card.child(div().text_size(px(crate::ui_tokens::SECONDARY_TEXT)).text_color(rgb(DANGER))
                        .child("Файл не удалось сверить с выпуском: GitHub недоступен. Устанавливайте его, только если сами скачали его со страницы Papka.")))
                    .child(notes(found))
                    .child(footer()
                        .child(button("update-skip", "Пропустить версию", UpdateAction::Skip).on_click(cx.listener(|this, _, _, cx| this.skip_update(cx))))
                        .child(button("update-later", "Позже", UpdateAction::Close).on_click(cx.listener(move |this, _, _, cx| close(this, cx))))
                        .child(button("update-now", "Обновить", UpdateAction::Update).on_click(cx.listener(|this, _, _, cx| this.download_update(cx)))));
            }
            Phase::Downloading { update: found, done, total } => {
                let fraction = total.filter(|total| *total > 0).map_or(0., |total| *done as f32 / total as f32).clamp(0., 1.);
                card = card.child(heading(format!("Загрузка версии {}", found.version)))
                    .child(div().h(px(6.)).w_full().rounded_full().bg(rgb(SURFACE))
                        .child(div().h_full().rounded_full().bg(rgb(ACCENT)).w(gpui::relative(fraction))))
                    .child(div().text_size(px(crate::ui_tokens::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM)).child(match total {
                        Some(total) => format!("{} из {}", filemanager_core::format::format_size(*done), filemanager_core::format::format_size(*total)),
                        None => filemanager_core::format::format_size(*done),
                    }))
                    .child(div().text_size(px(crate::ui_tokens::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED)).child("Можно продолжать работу: файл проверяется по контрольной сумме и заменяет программу только целиком."));
            }
            Phase::Ready(found) => {
                card = card.child(heading(format!("Версия {} установлена", found.version)))
                    .child(div().text_size(px(crate::ui_tokens::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED))
                        .child("Она запустится после перезапуска. Вкладки и панели сохранятся. Прежняя версия оставлена рядом — её можно вернуть в «О программе»."))
                    .when_some(self.updates.note.clone(), |card, note| card.child(div().text_size(px(crate::ui_tokens::SECONDARY_TEXT)).text_color(rgb(TEXT_DIM)).child(note)))
                    .child(footer()
                        .child(button("update-later", "Позже", UpdateAction::Close).on_click(cx.listener(move |this, _, _, cx| close(this, cx))))
                        .child(button("update-restart", "Перезапустить", UpdateAction::Restart).on_click(cx.listener(|this, _, _, cx| this.restart_for_update(cx)))));
            }
            Phase::Blocked(reason) => {
                card = card.child(heading("Нет доступа к GitHub".into()))
                    .child(div().text_size(px(crate::ui_tokens::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED)).child(
                        "Похоже, выход в интернет разрешён только браузеру. Скачайте Papka.exe в браузере — Папка заметит файл в «Загрузках» и предложит установить его."))
                    .child(div().text_size(px(crate::ui_tokens::CAPTION_TEXT)).text_color(rgb(TEXT_DIM)).child(reason.clone()))
                    .child(footer()
                        .child(button("update-later", "Закрыть", UpdateAction::Close).on_click(cx.listener(move |this, _, _, cx| close(this, cx))))
                        .child(button("update-browser", "Скачать в браузере", UpdateAction::DownloadBrowser).on_click(cx.listener(|this, _, _, cx| this.download_in_browser(cx)))));
            }
            Phase::RolledBack => {
                card = card.child(heading("Предыдущая версия возвращена".into()))
                    .child(div().text_size(px(crate::ui_tokens::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED)).child("Она запустится после перезапуска. Откат можно отменить тем же способом."))
                    .child(footer()
                        .child(button("update-later", "Позже", UpdateAction::Close).on_click(cx.listener(move |this, _, _, cx| close(this, cx))))
                        .child(button("update-restart", "Перезапустить", UpdateAction::Restart).on_click(cx.listener(|this, _, _, cx| this.restart_for_update(cx)))));
            }
            Phase::Failed(error) => {
                card = card.child(heading("Обновление не удалось".into()))
                    .child(div().text_size(px(crate::ui_tokens::SECONDARY_TEXT)).text_color(rgb(DANGER)).child(error.clone()))
                    .child(footer()
                        .when(state.has_page, |row| row.child(button("update-page", "Страница выпуска", UpdateAction::OpenPage)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(found) = &this.updates.offered { cx.open_url(&found.page); }
                            }))))
                        .child(button("update-later", "Закрыть", UpdateAction::Close).on_click(cx.listener(move |this, _, _, cx| close(this, cx))))
                        .child(button("update-retry", "Повторить", UpdateAction::Retry).on_click(cx.listener(|this, _, _, cx| this.download_update(cx)))));
            }
            Phase::Idle | Phase::Checking => return div().into_any_element(),
        }
        let backdrop = crate::popup_motion::backdrop("update-backdrop").flex().items_center().justify_center()
            .p(px(crate::ui_tokens::POPUP_MARGIN))
            .bg(crate::theme::modal_backdrop())
            .opacity(popup.alpha)
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                // A running download keeps its dialog closable but not cancelled.
                close(this, cx);
            }))
            .child(card.mt(px(-8. * (1. - popup.alpha))))
            .when(popup.closing, |view| view.child(crate::popup_motion::shield()));
        backdrop.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_update() -> Update {
        Update {
            version: "0.2.0".into(),
            commit: "0000000".into(),
            prerelease: false,
            exe_url: "https://example.invalid/Papka.exe".into(),
            page: "https://example.invalid/release".into(),
            sha256: "00".into(),
            notes: Vec::new(),
            origin: Origin::Release,
        }
    }

    #[test]
    fn update_dialog_focus_cycles_and_clears_across_phases() {
        let mut updates = Updates::default();
        updates.phase = Phase::Available(sample_update());
        updates.tab_focus(false);
        assert_eq!(updates.dialog_focus, Some(UpdateAction::Update));
        updates.tab_focus(false);
        assert_eq!(updates.dialog_focus, Some(UpdateAction::Skip));
        updates.tab_focus(false);
        assert_eq!(updates.dialog_focus, Some(UpdateAction::Close));
        updates.tab_focus(true);
        assert_eq!(updates.dialog_focus, Some(UpdateAction::Skip));

        updates.phase = Phase::Ready(sample_update());
        updates.tab_focus(false);
        assert_eq!(updates.dialog_focus, Some(UpdateAction::Restart));
        updates.tab_focus(true);
        assert_eq!(updates.dialog_focus, Some(UpdateAction::Close));

        updates.phase = Phase::Failed("err".into());
        updates.offered = None;
        updates.dialog_focus = Some(UpdateAction::OpenPage);
        updates.tab_focus(false);
        assert_eq!(updates.dialog_focus, Some(UpdateAction::Retry));
        updates.tab_focus(true);
        assert_eq!(updates.dialog_focus, Some(UpdateAction::Close));

        updates.offered = Some(sample_update());
        updates.dialog_focus = None;
        updates.tab_focus(false);
        assert_eq!(updates.dialog_focus, Some(UpdateAction::Retry));
        updates.tab_focus(false);
        assert_eq!(updates.dialog_focus, Some(UpdateAction::OpenPage));
        updates.tab_focus(false);
        assert_eq!(updates.dialog_focus, Some(UpdateAction::Close));

        updates.phase = Phase::Downloading { update: sample_update(), done: 10, total: Some(100) };
        updates.tab_focus(false);
        assert_eq!(updates.dialog_focus, None);
    }
}
