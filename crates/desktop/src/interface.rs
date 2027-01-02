//! Palette/preferences overlays and selection gestures.
use crate::ui_tokens as ui;
use crate::{
    Explorer,
    theme::{self, *},
};
use filemanager_core::interface::{CommandId, CommandSpec, Preferences, commands};
use gpui::{ AnyElement, Context, Entity, Focusable, Window, div, prelude::*, px};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{ElementExt, InteractiveElementExt};
use gpui_component::input::{Input, InputState};

pub(crate) struct Palette {
    pub input: Entity<InputState>,
    pub query: String,
    pub selected: usize,
    /// Keeps the chosen command visible in the height-limited list.
    pub scroll: gpui::ScrollHandle,
    /// Ctrl+P: folders to jump to instead of commands.
    pub folders: Option<crate::jump::Folders>,
}
/// Keyboard rows of the settings window, in the order arrows walk them.
const SETTING_FLAGS: [&str; 11] = [
    "Тема",
    "Боковая панель",
    "Панель сведений",
    "Показывать скрытые файлы и папки",
    "Значки программ у файлов, как в Проводнике",
    "Показывать только последнюю версию файла",
    "Звёздочка избранного у папок",
    "Проверять обновления раз в день",
    "Записывать историю изменений файлов",
    "Компактные панели",
    "Прозрачный фон окна (Mica)",
];
/// The order arrows walk the rows in, as they are shown.
const SETTING_ORDER: [usize; 11] = [0, 10, 1, 2, 9, 3, 4, 5, 6, 8, 7];

fn flag_value(s: &Settings, index: usize) -> bool {
    match index {
        0 => s.draft.light,
        1 => s.draft.show_sidebar,
        2 => s.draft.show_inspector,
        3 => s.draft.show_hidden,
        4 => s.system_icons,
        5 => s.stack_versions,
        6 => s.favorite_stars,
        8 => s.history_recording,
        9 => s.compact_panels,
        10 => s.window_glass,
        _ => s.update_auto,
    }
}

fn toggle_flag(s: &mut Settings, index: usize) {
    // Selecting a manual theme intentionally leaves the system mode.
    if index == 0 {
        if s.system_theme { s.system_theme = false; s.draft.light = false; }
        else if s.draft.light { s.system_theme = true; }
        else { s.draft.light = true; }
        return;
    }
    let flag = match index {
        0 => &mut s.draft.light,
        1 => &mut s.draft.show_sidebar,
        2 => &mut s.draft.show_inspector,
        3 => &mut s.draft.show_hidden,
        4 => &mut s.system_icons,
        5 => &mut s.stack_versions,
        6 => &mut s.favorite_stars,
        8 => &mut s.history_recording,
        9 => &mut s.compact_panels,
        10 => &mut s.window_glass,
        _ => &mut s.update_auto,
    };
    *flag = !*flag;
}

pub(crate) struct Settings {
    pub help_only: bool,
    pub page: usize,
    scroll: [gpui::ScrollHandle; 3],
    // The groups include variable-height notes and are not direct children
    // of the viewport. Measure flags in content coordinates, not row counts.
    flag_bounds: std::rc::Rc<[std::cell::Cell<(gpui::Pixels, gpui::Pixels)>; SETTING_FLAGS.len()]>,
    filters: Vec<(Entity<InputState>, Entity<InputState>)>,
    pub focus: gpui::FocusHandle,
    pub selected: usize,
    pub draft: Preferences,
    /// Accent schemes being chosen for the dark and the light theme.
    pub accent_dark: usize,
    pub accent_light: usize,
    pub update_auto: bool,
    pub update_channel: filemanager_core::update::Channel,
    pub system_icons: bool,
    pub stack_versions: bool,
    pub favorite_stars: bool,
    pub history_recording: bool,
    /// «Оформление»: theme by Windows, glass frame, row density, folder colour, tile size.
    pub system_theme: bool,
    pub density: usize,
    pub compact_panels: bool,
    pub window_glass: bool,
    pub folder_color: usize,
    pub tile_size: usize,
    /// «Анимации»: index into `appearance::ANIMATION_CHOICES` (0: on).
    pub animations: usize,
    pub saving: bool,
    pub error: Option<String>,
}

impl Settings {
    fn reveal_flag(&self) {
        let scroll = &self.scroll[0];
        let (top, bottom) = self.flag_bounds[self.selected].get();
        let height = scroll.bounds().size.height;
        let y = (-scroll.offset().y).min(top).max(bottom - height);
        scroll.set_offset(gpui::point(px(0.), -y.clamp(px(0.), scroll.max_offset().y)));
    }
}

enum HelpScroll { Line(f32), Page(f32), Home, End }

/// Only the read-only shortcuts page takes these commands. In the Filters
/// page, Home, End and the arrows still belong to the text input.
fn scroll_help<A>(scroll: &gpui::ScrollHandle, step: HelpScroll)
    -> impl Fn(&A, &mut Window, &mut gpui::App) + use<A>
{
    let scroll = scroll.clone();
    move |_, window, _| {
        let line = px(ui::SETTINGS_ROW_HEIGHT);
        let page = (scroll.bounds().size.height - line).max(line);
        let limit = scroll.max_offset().y;
        let y = match step {
            HelpScroll::Line(d) => -scroll.offset().y + line * d,
            HelpScroll::Page(d) => -scroll.offset().y + page * d,
            HelpScroll::Home => px(0.),
            HelpScroll::End => limit,
        };
        scroll.set_offset(gpui::point(px(0.), -y.clamp(px(0.), limit)));
        window.refresh();
    }
}

/// Move among available commands without wrapping or activating a disabled one.
fn next_enabled(enabled:&[bool], selected:usize, delta:isize)->Option<usize>{
    if enabled.is_empty() {return None;}
    let start=selected.min(enabled.len()-1);
    let found=if delta<0 {(0..start).rev().find(|&i|enabled[i])}
        else {(start+1..enabled.len()).find(|&i|enabled[i])};
    found.or_else(||enabled[start].then_some(start))
        .or_else(||enabled.iter().position(|&on|on))
}

#[cfg(test)]
mod palette_cursor_tests {
    use super::*;
    #[test]
    fn skips_disabled_commands_and_stays_at_boundaries(){
        let available=[false,true,false,true,false];
        assert_eq!(next_enabled(&available,1,1),Some(3));
        assert_eq!(next_enabled(&available,3,-1),Some(1));
        assert_eq!(next_enabled(&available,3,1),Some(3));
        assert_eq!(next_enabled(&available,1,-1),Some(1));
        assert_eq!(next_enabled(&[false,false],0,1),None);
        assert_eq!(next_enabled(&[],0,1),None);
    }
}

impl Explorer {
    pub(crate) fn interface_modal(&self) -> bool {
        self.palette.is_some() || self.settings.is_some() || self.close_error.is_some() || self.confirm_recycle.is_some() || self.transfers.pending.is_some() || self.creating_folder || self.saving_workspace || self.project_to_delete.is_some() || self.tour.is_some() || self.comparison.is_some()
            || self.about_open || self.updates.dialog || self.bulk_rename.is_some() || !self.bulk_rename_errors.is_empty() || self.version_editing.is_some()
    }
    fn can_open_interface(&self) -> bool {
        self.renaming.is_none()
            && !self.creating_folder
            && !self.saving_workspace
            && self.project_to_delete.is_none()
            && self.close_error.is_none()
            && self.tour.is_none()
            && self.comparison.is_none()
            && self.version_editing.is_none()
            && self.confirm_recycle.is_none()
            && self.transfers.pending.is_none()
            && !self.updates.dialog
            && self.bulk_rename.is_none()
            && self.bulk_rename_errors.is_empty()
    }
    pub(crate) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_palette_mode("Команда или сочетание клавиш…", None, window, cx);
    }
    pub(crate) fn open_palette_mode(&mut self, placeholder: &'static str, folders: Option<crate::jump::Folders>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_open_interface() || self.settings.is_some() {
            return;
        }
        self.about_open = false;
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        cx.subscribe_in(
            &input,
            window,
            |this, input, event, window, cx| {
                // The closing overlay retains its input entity for painting.
                // Its delayed events must never act on a newly opened palette.
                if !this.palette.as_ref().is_some_and(|p|p.input.entity_id()==input.entity_id()){return;}
                match event {
                gpui_component::input::InputEvent::Change => {
                    let query = input.read(cx).value().to_string();
                    let selected = if this.palette.as_ref().is_some_and(|p|p.folders.is_none()) {
                        commands(&query).iter().position(|c|this.command_enabled(c)).unwrap_or(0)
                    } else {0};
                    if let Some(palette) = this.palette.as_mut() {
                        palette.query = query;
                        palette.selected = selected;
                        if let Some(folders)=palette.folders.as_mut(){folders.selected_by_user=false;}
                        palette.scroll.scroll_to_item(0);
                    }
                    this.probe_jump_path(cx);
                    cx.notify();
                }
                gpui_component::input::InputEvent::PressEnter { .. } => {
                    this.palette_enter(window, cx)
                }
                _ => {}
                }
            },
        )
        .detach();
        window.focus(&input.focus_handle(cx), cx);
        let selected = if folders.is_none() {commands("").iter().position(|c|self.command_enabled(c)).unwrap_or(0)}else{0};
        self.palette = Some(Palette {
            input,
            query: String::new(),
            selected,
            scroll: gpui::ScrollHandle::new(),
            folders,
        });
        self.context_menu = None;
        cx.notify();
    }
    pub(crate) fn palette_move(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.palette.as_ref().is_some_and(|palette| palette.folders.is_some()) {
            let count = self.jump_results().len();
            if let Some(palette) = self.palette.as_mut() {
                palette.selected = palette.selected.saturating_add_signed(delta).min(count.saturating_sub(1));
                if count>0 {
                    if let Some(folders)=palette.folders.as_mut(){folders.selected_by_user=true;}
                }
                palette.scroll.scroll_to_item(palette.selected);
            }
            cx.notify();
            return;
        }
        if let Some(palette) = self.palette.as_ref() {
            let results = commands(&palette.query);
            let enabled: Vec<_> = results.iter().map(|c|self.command_enabled(c)).collect();
            let Some(selected) = next_enabled(&enabled,palette.selected,delta) else {return;};
            let Some(palette) = self.palette.as_mut() else {return;};
            palette.selected = selected;
            // The list also holds one header per section before its commands.
            let mut headers = 0;
            let mut group = "";
            for command in results.iter().take(palette.selected + 1) {
                if command.group != group {
                    group = command.group;
                    headers += 1;
                }
            }
            palette.scroll.scroll_to_item(palette.selected + headers);
            cx.notify();
        }
    }
    pub(crate) fn layout_enabled(&self, command: CommandId) -> bool {
        if self.motion.layout.closing.is_some() { return false; }
        let multiple = self.browser.groups.len() > 1;
        match command {
            CommandId::RestorePane => self.browser.can_restore_pane(),
            CommandId::ExpandPane => multiple && !self.search.active,
            CommandId::BalancePanes => multiple && !self.search.active && self.expanded_pane.is_none(),
            CommandId::ClosePane => multiple,
            _ => false,
        }
    }

    pub(crate) fn layout_command(&mut self, command: CommandId, window: &mut Window, cx: &mut Context<Self>) {
        if self.interface_modal() || !self.can_open_interface() || self.quick_look.is_some()
            || !self.layout_enabled(command) { return; }
        self.context_menu = None;
        match command {
            CommandId::ExpandPane => {
                self.expanded_pane = self.expanded_pane.is_none().then_some(self.browser.active);
                self.pane_bounds.clear();
                self.dock_hover = None;
            }
            CommandId::BalancePanes => self.browser.balance_panes(),
            CommandId::RestorePane => {
                self.remember_navigation_view();
                if self.browser.restore_pane() {
                    self.expanded_pane = None;
                    self.prune_group_state();
                    self.request_navigation_restore();
                }
            }
            CommandId::ClosePane => self.close_active_group(cx),
            _ => return,
        }
        self.address_editing = None;
        self.leave_filter_input(window, cx);
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn command_enabled(&self, command: &CommandSpec) -> bool {
        if !command.enabled(
            self.selected.is_some() || !self.marked.is_empty(),
            self.transfers.busy,
        ) {
            return false;
        }
        match command.id {
            CommandId::ReopenTab => self.browser.can_reopen_tab(),
            CommandId::ReturnToPin => self.browser.active_tab().pin_path.as_ref()
                .is_some_and(|p| p != &self.browser.active_pane().path),
            CommandId::CloseTab => (self.browser.active_group().tabs.len() > 1 || self.browser.groups.len()>1) && !self.browser.active().pinned,
            CommandId::Split | CommandId::SplitRight | CommandId::SplitDown =>
                self.browser.groups.len() < filemanager_core::panes::MAX_GROUPS &&
                self.browser.tab_count() < filemanager_core::panes::MAX_TABS,
            CommandId::ExpandPane | CommandId::BalancePanes | CommandId::RestorePane | CommandId::ClosePane =>
                self.layout_enabled(command.id),
            CommandId::CopyToOther | CommandId::MoveToOther => self.browser.other_group(self.browser.active).is_some(),
            CommandId::Back => self.browser.active().active().can_go_back(),
            CommandId::Forward => self.browser.active().active().can_go_forward(),
            CommandId::Up => self.browser.active().active().path.parent().is_some(),
            _ => true,
        }
    }
    pub(crate) fn palette_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(palette) = self.palette.as_ref() else {
            return;
        };
        if palette.folders.is_some() {
            if let Some(path) = self.jump_enter_target() {
                self.jump_to(path, false, window, cx);
            }
            return;
        }
        if let Some(command) = commands(&palette.query).get(palette.selected) {
            self.execute_command(*command, window, cx);
        }
    }
    fn execute_command(
        &mut self,
        command: CommandSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.command_enabled(&command) {
            return;
        }
        self.motion.surfaces.retire_interface(self.palette.take(),None);
        window.focus(&self.focus_handle, cx);
        use CommandId::*;
        match command.id {
            Back => self.go_back(false, cx),
            Forward => self.go_back(true, cx),
            Up => self.go_up(cx),
            NewTab => self.add_tab(cx),
            CloseTab => self.close_tab_at(self.browser.active_group().active_tab, cx),
            Split => self.split_active(window, cx),
            SplitRight => self.split_group(self.browser.active,crate::Edge::Right,None,window,cx),
            SplitDown => self.split_group(self.browser.active,crate::Edge::Bottom,None,window,cx),
            ClosePane | ExpandPane | RestorePane | BalancePanes => self.layout_command(command.id, window, cx),
            ReopenTab => self.reopen_tab(cx),
            ReopenWindow => self.reopen_window(cx),
            ReturnToPin => self.return_to_pin(self.browser.active, self.browser.active_group().active_tab, cx),
            NextPane => self.cycle_pane(false,window,cx),
            PreviousPane => self.cycle_pane(true,window,cx),
            PaneLeft => self.directional_pane(crate::Edge::Left,window,cx),
            PaneRight => self.directional_pane(crate::Edge::Right,window,cx),
            PaneUp => self.directional_pane(crate::Edge::Top,window,cx),
            PaneDown => self.directional_pane(crate::Edge::Bottom,window,cx),
            NextTab => self.key_next_tab(&crate::keys::NextTab,window,cx),
            PreviousTab => self.key_prev_tab(&crate::keys::PrevTab,window,cx),
            Refresh => self.refresh_visible_directories(cx),
            Find => self.key_find(&crate::keys::Find, window, cx),
            Address => self.key_address(&crate::keys::AddressBar, window, cx),
            Rename => self.begin_rename(window, cx),
            NewFolder => self.begin_new_folder(window, cx),
            NewFile => self.begin_new_file(window, cx),
            MeasureSize => self.measure_selection(cx),
            CopyPath => self.key_copy_path(&crate::keys::CopyPath, window, cx),
            CopyToOther => self.transfer_to_other(true, cx),
            MoveToOther => self.transfer_to_other(false, cx),
            Terminal => self.open_terminal(false, cx),
            TerminalAdmin => self.open_terminal(true, cx),
            ToggleHidden => self.key_toggle_hidden(&crate::keys::ToggleHidden, window, cx),
            Sidebar => self.key_toggle_sidebar(&crate::keys::ToggleSidebar, window, cx),
            Inspector => self.key_toggle_inspector(&crate::keys::ToggleInspector, window, cx),
            List => self.set_view(false, false, cx),
            Columns => self.set_view(true, false, cx),
            Thumbnails => self.set_view(false, true, cx),
            PinTab => {
                self.browser.toggle_pin(self.browser.active, self.browser.active_group().active_tab);
                cx.notify();
            }
            Settings => self.open_settings(window, cx),
            Tour => self.open_tour(cx),
            Compare => self.open_comparison(cx),
            Jump => self.open_jump(window, cx),
            SetLabel(label) => { let paths = self.selection(); self.set_label(paths, label, cx); }
            FilterLabel(label) => self.set_label_filter(label, cx),
        }
    }
    pub(crate) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_open_interface() || self.palette.is_some() || self.settings.is_some() {
            return;
        }
        self.about_open = false;
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let filters = (0..crate::kind_filter::GROUP_COUNT).map(|index| {
            let group = self.kinds.custom.get(index).cloned().unwrap_or_default();
            let name = cx.new(|cx| InputState::new(window, cx).placeholder("Название"));
            let values = cx.new(|cx| InputState::new(window, cx).placeholder("Расширения"));
            name.update(cx, |input, cx| input.set_value(group.name, window, cx));
            values.update(cx, |input, cx| input.set_value(group.extensions.join(", "), window, cx));
            (name, values)
        }).collect();
        self.settings_open_serial = self.settings_open_serial.wrapping_add(1);
        self.settings_page_serial = self.settings_page_serial.wrapping_add(1);
        self.settings = Some(Settings {
            help_only: false,
            filters,
            page: 0,
            scroll: Default::default(),
            flag_bounds: Default::default(),
            focus,
            selected: 0,
            draft: Preferences {
                // The user's own choice, not what Windows shows right now.
                light: if self.system_theme { self.light_preference } else { theme::is_light() },
                show_hidden: self.show_hidden,
                show_sidebar: self.show_sidebar,
                show_inspector: self.show_inspector,
            },
            accent_dark: theme::accents().0,
            accent_light: theme::accents().1,
            update_auto: self.updates.auto,
            update_channel: self.updates.channel,
            system_icons: self.icons.enabled,
            stack_versions: self.stack_versions,
            favorite_stars: self.favorite_stars,
            history_recording: !self.history_paused,
            system_theme: self.system_theme,
            density: crate::appearance::density(),
            compact_panels: self.compact_panels,
            window_glass: theme::window_glass(),
            folder_color: theme::folder_color(),
            tile_size: crate::thumbs::size(),
            animations: if theme::animations() { 0 } else { 1 },
            saving: false,
            error: None,
        });
        self.context_menu = None;
        cx.notify();
    }
    pub(crate) fn dismiss_interface(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // Other modal windows have their own dismissal and focus restoration.
        if self.settings.is_none() && self.palette.is_none() {
            return false;
        }
        if self.settings.as_ref().is_some_and(|s| s.saving) {
            return true;
        }
        self.motion.surfaces.retire_interface(self.palette.take(),None);
        self.motion.surfaces.retire_interface(None,self.settings.take());
        window.focus(&self.focus_handle, cx);
        cx.notify();
        true
    }
    pub(crate) fn change_settings_page(&mut self, delta: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(settings) = self.settings.as_mut().filter(|s| !s.saving && !s.help_only) {
            settings.page = (settings.page + delta) % 3;
            self.settings_page_serial = self.settings_page_serial.wrapping_add(1);
            window.focus(&settings.focus, cx);
            cx.notify();
        }
    }

    pub(crate) fn settings_move(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(s) = self.settings.as_mut().filter(|s| !s.saving && s.page == 0) {
            let at = SETTING_ORDER.iter().position(|&index| index == s.selected).unwrap_or(0);
            s.selected = SETTING_ORDER[at.saturating_add_signed(delta).min(SETTING_ORDER.len() - 1)];
            s.reveal_flag();
            cx.notify();
        }
    }
    pub(crate) fn settings_toggle(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.settings.as_mut().filter(|s| !s.saving && s.page == 0) {
            s.reveal_flag();
            let index = s.selected;
            toggle_flag(s, index);
            cx.notify();
        }
    }
    pub(crate) fn apply_settings(&mut self, cx: &mut Context<Self>) {
        let Some(settings) = self.settings.as_mut() else {
            return;
        };
        if settings.saving || settings.help_only {
            return;
        }
        let mut groups = Vec::<crate::kind_filter::ExtensionGroup>::new();
        for (index, (name, values)) in settings.filters.iter().enumerate() {
            let parsed = crate::kind_filter::ExtensionGroup::parse(
                name.read(cx).value().as_ref(), values.read(cx).value().as_ref());
            let result = parsed.and_then(|group| {
                if !group.name.is_empty() && (groups.iter().any(|g| g.name.to_lowercase() == group.name.to_lowercase())
                    || filemanager_core::kinds::Kind::ALL.iter().any(|k| k.name().to_lowercase() == group.name.to_lowercase())) {
                    return Err("Название уже используется");
                }
                Ok(group)
            });
            match result {
                Ok(group) => groups.push(group),
                Err(message) => {
                    settings.page = 1;
                    settings.error = Some(format!("Группа {} — {message}", index + 1));
                    cx.notify();
                    return;
                }
            }
        }
        let encoded = crate::kind_filter::KindFilters::encode(&groups);
        settings.saving = true;
        settings.error = None;
        let prefs = settings.draft;
        let (accent_dark, accent_light) = (settings.accent_dark, settings.accent_light);
        let (update_auto, update_channel) = (settings.update_auto && !filemanager_core::path_utils::TEST_PROFILE, settings.update_channel);
        let system_icons = settings.system_icons;
        let stack_versions = settings.stack_versions;
        let favorite_stars = settings.favorite_stars;
        let history_recording = settings.history_recording;
        let recording = self.history_recording.clone();
        let look = crate::appearance::Look { system_theme: settings.system_theme, density: settings.density,
            compact_panels: settings.compact_panels, window_glass: settings.window_glass,
            folder_color: settings.folder_color, tile_size: settings.tile_size, animations: settings.animations == 0 };
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_spawn(async move {
                    let store = filemanager_core::workspace::WorkspaceStore::open(
                        filemanager_core::workspace::WorkspaceStore::default_path(),
                    )?;
                    store.save_preferences_with_values(&prefs, &[
                        (theme::ACCENT_DARK_KEY, theme::ACCENT_SCHEMES[accent_dark].key),
                        (theme::ACCENT_LIGHT_KEY, theme::ACCENT_SCHEMES[accent_light].key),
                        ("history_recording", if history_recording { "1" } else { "0" }),
                        (crate::kind_filter::CUSTOM_KEY, &encoded),
                        (crate::appearance::COMPACT_KEY, if look.compact_panels { "1" } else { "0" }),
                        (crate::appearance::WINDOW_GLASS_KEY, if look.window_glass { "1" } else { "0" }),
                        (crate::appearance::ANIMATIONS_KEY, if look.animations { "1" } else { "0" }),
                        (crate::appearance::SYSTEM_THEME_KEY, if look.system_theme { "1" } else { "0" }),
                        (crate::appearance::DENSITY_KEY, &look.density.to_string()),
                        (theme::FOLDER_COLOR_KEY, &look.folder_color.to_string()),
                        (crate::appearance::TILE_SIZE_KEY, &look.tile_size.to_string()),
                        (crate::updates::AUTO_KEY, if update_auto { "1" } else { "0" }),
                        (crate::updates::CHANNEL_KEY, update_channel.key()),
                        (crate::icons::ENABLED_KEY, if system_icons { "1" } else { "0" }),
                        (crate::STACK_VERSIONS, if stack_versions { "1" } else { "0" }),
                        (crate::FAVORITE_STARS, if favorite_stars { "1" } else { "0" }),
                    ])?;
                    // Wait for any old observation off the UI thread. Merely
                    // detaching the watcher would leave inspector jobs writing.
                    *filemanager_core::guard::lock(&recording) = history_recording;
                    Ok::<(), std::io::Error>(())
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if let Err(error) = result {
                    if let Some(settings) = this.settings.as_mut() {
                        settings.saving = false;
                        settings.error = Some(format!("Не удалось сохранить настройки: {error}"));
                    }
                } else {
                    this.kinds.update_groups(groups);
                    this.set_update_preferences(update_auto, update_channel);
                    this.set_system_icons(system_icons);
                    this.set_stack_versions(stack_versions);
                    this.set_favorite_stars(favorite_stars);
                    this.history_paused = !history_recording;
                    this.watched_root = history_recording.then(|| this.browser.active().active().path.clone());
                    this.last_watch_key = None;
                    let visible = if this.search.active { Vec::new() } else { this.visible_directories() };
                    this.configure_live_watch(&visible);
                    if this.show_hidden != prefs.show_hidden {
                        this.show_hidden = prefs.show_hidden;
                        if !this.show_hidden { this.reconcile_filter_selection(); }
                    }
                    this.show_sidebar = prefs.show_sidebar;
                    this.show_inspector = prefs.show_inspector;
                    theme::set_accents(accent_dark, accent_light);
                    this.light_preference = prefs.light;
                    this.set_look(look);
                    this.apply_theme(cx);
                    this.motion.surfaces.retire_interface(None,this.settings.take());
                    this.interface_focus_pending = true;
                    this.status = "Настройки сохранены".into();
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub(crate) fn interface_overlay(&self, palette:Option<&Palette>, settings:Option<&Settings>, phase:crate::popup_motion::Phase, window:&Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (top,available,list_height) = ui::palette_geometry(window.viewport_size().height / px(1.));
        let body = if let Some(palette) = palette.filter(|palette| palette.folders.is_some()) {
            let (list, footer) = self.jump_list(palette, list_height, cx);
            div().flex().flex_col().p_0()
                .child(div().h(px(ui::PALETTE_HEADER_HEIGHT)).px_2().flex().items_center().border_b_1().border_color(rgb(BORDER))
                    .child(crate::jump::field(palette)))
                .child(list)
                .child(div().h(px(ui::PALETTE_FOOTER_HEIGHT)).px_4().flex().items_center().gap_4().border_t_1().border_color(rgb(BORDER))
                    .text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_DIM))
                    .child(div().flex_1().child(footer))
                    .child("↑ ↓ выбор")
                    .child("Enter перейти")
                    .child("Ctrl+щелчок — в новой вкладке")
                    .child("Esc закрыть"))
        } else if let Some(palette) = palette {
            // Atlas: search field on top, commands in sections with icons
            // and shortcut keys, key hints at the bottom.
            let results = commands(&palette.query);
            // Section headings occupy one command row too. The initial viewport
            // therefore ends at a row boundary even with several sections.
            let mut list = div().id("palette-list").min_h_0().max_h(px(ui::command_list_height(list_height))).overflow_y_scroll()
                .track_scroll(&palette.scroll);
            if results.is_empty() {
                list = list.child(div().px_4().py_3().text_color(rgb(TEXT_MUTED)).child("Команды не найдены"));
            }
            let count = results.len();
            let mut group = "";
            for (index, command) in results.into_iter().enumerate() {
                if command.group != group {
                    group = command.group;
                    list = list.child(
                        div().h(px(ui::PALETTE_ROW_HEIGHT)).flex_none().flex().items_center().px_4()
                            .text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_DIM)).child(group),
                    );
                }
                let enabled = self.command_enabled(&command);
                let chosen = index == palette.selected;
                let fg = TEXT;
                list = list.child(
                    div()
                        .id(("palette-command", index))
                        .mx_1()
                        .h(px(ui::PALETTE_ROW_HEIGHT)).flex_none()
                        .px_3()
                        .flex()
                        .items_center()
                        .gap_3()
                        .relative()
                        .rounded(px(ui::CONTROL_RADIUS))
                        // A quiet highlight with the accent mark, not a filled bar.
                        .when(chosen, |row| row.bg(rgb(ACCENT_SOFT)).child(crate::view::focus_mark()))
                        .text_color(rgb(fg))
                        .when(!enabled, |row| row.text_color(rgb(TEXT_DIM)))
                        .when(enabled, |row| {
                            row.cursor_pointer().when(!chosen, |row| row.hover(|s| s.bg(rgb(HOVER))))
                        })
                        .child(gpui::svg().path(command_icon(command.id)).size(px(ui::SMALL_ICON_SIZE)).flex_none()
                            .text_color(rgb(if chosen { ACCENT } else { TEXT_MUTED })))
                        .child(div().flex_1().min_w_0().truncate().child(command.label))
                        .when(!command.shortcut.is_empty(), |row| row.child(crate::view::kbd_chip(command.shortcut)))
                        .when(enabled, |row|row.on_click(cx.listener(move |this, _, window, cx| {
                            this.execute_command(command, window, cx)
                        }))),
                );
            }
            div()
                .flex()
                .flex_col()
                .p_0()
                .child(
                    div().h(px(ui::PALETTE_HEADER_HEIGHT)).px_2().flex().items_center().border_b_1().border_color(rgb(BORDER))
                        .child(Input::new(&palette.input).appearance(false)
                            .prefix(gpui::svg().path("fm/search.svg").size(px(ui::SMALL_ICON_SIZE)).text_color(rgb(TEXT_MUTED)))),
                )
                .child(list)
                .child(
                    div().h(px(ui::PALETTE_FOOTER_HEIGHT)).px_4().flex().items_center().gap_4().border_t_1().border_color(rgb(BORDER))
                        .text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_DIM))
                        .child(div().flex_1().child(format!("Команд: {count}")))
                        .child("↑ ↓ выбор")
                        .child("Enter выполнить")
                        .child("Esc закрыть"),
                )
        } else if let Some(settings) = settings {
            let kbd = crate::view::kbd_chip;
            // A toggle switch row; arrows walk them, Space toggles.
            let check = |index: usize, cx: &mut Context<Self>| {
                let on = flag_value(settings, index);
                let bounds = settings.flag_bounds.clone();
                let scroll = settings.scroll[0].clone();
                let row = div().id(("preference", index)).relative().h(px(ui::SETTINGS_ROW_HEIGHT)).px_2p5().rounded(px(ui::CONTROL_RADIUS)).cursor_pointer()
                    .flex().items_center().gap_2();
                #[cfg(all(test, target_os = "linux"))]
                let row = row.when(index == settings.selected, |row| row.child(crate::layout_smoke::probe("setting-focus")));
                row.on_prepaint(move |rect, _, _| {
                    let origin = scroll.bounds().top() + scroll.offset().y;
                    bounds[index].set((rect.top() - origin, rect.bottom() - origin));
                })
                    .when(index == settings.selected, |row| row.bg(rgb(ACCENT_SOFT)).child(crate::view::focus_mark()))
                    .when(index != settings.selected, |row| row.hover(|row| row.bg(rgb(HOVER))))
                    .child(div().flex_1().min_w_0().truncate().child(SETTING_FLAGS[index]))
                    .when(index==3,|row|row.child(kbd("Ctrl+H")))
                    .child(crate::button_motion::toggle_switch(("setting-switch", index).into(), self.settings_open_serial, on))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(s) = this.settings.as_mut().filter(|s| !s.saving && !s.help_only) {
                            s.selected = index;
                            toggle_flag(s, index);
                            cx.notify();
                        }
                    }))
            };
            // Calm elevated section groups: uppercase caption above a crisp surface card.
            let group = |title: &'static str, card: gpui::Div| div().flex().flex_col().gap_1()
                .child(div().px_1().text_size(px(ui::CAPTION_TEXT)).font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT_DIM)).child(title))
                .child(card.p_1().rounded(px(ui::PANEL_RADIUS)).bg(rgb(SURFACE)).border_1().border_color(rgb(BORDER)));
            let mut body = div().flex().flex_col().gap_2().text_size(px(ui::BODY_TEXT));

            // Appearance, with the accent colours chosen separately for each theme.
            let choices = |id: &'static str, label: &'static str, names: &[&'static str], chosen: usize, pick: fn(&mut Settings, usize), cx: &mut Context<Self>| {
                div().h(px(ui::SETTINGS_ROW_HEIGHT)).px_2p5().flex().items_center().gap_1()
                    .child(div().flex_1().child(label))
                    .children(names.iter().enumerate().map(|(index, name)| {
                        let on = index == chosen;
                        crate::view::choice_chip((id, index), *name, on)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(s) = this.settings.as_mut().filter(|s| !s.saving && !s.help_only) { pick(s, index); cx.notify(); }
                            }))
                    }))
            };
            let theme_index = if settings.system_theme { 0 } else if settings.draft.light { 1 } else { 2 };
            let bounds = settings.flag_bounds.clone();
            let scroll = settings.scroll[0].clone();
            let theme_row = choices("theme-mode", "Тема", &["Системная", "Светлая", "Тёмная"], theme_index,
                |s, i| {
                    s.selected = 0;
                    s.system_theme = i == 0;
                    if i != 0 { s.draft.light = i == 1; }
                }, cx).id("theme-preference").relative().rounded(px(ui::CONTROL_RADIUS))
                .when(settings.selected == 0, |row| row.bg(rgb(ACCENT_SOFT)).child(crate::view::focus_mark()))
                .on_prepaint(move |rect, _, _| {
                    let origin = scroll.bounds().top() + scroll.offset().y;
                    bounds[0].set((rect.top() - origin, rect.bottom() - origin));
                });
            #[cfg(all(test, target_os = "linux"))]
            let theme_row = theme_row.when(settings.selected == 0, |row| row.child(crate::layout_smoke::probe("setting-focus")));
            let mut look = div().flex().flex_col()
                .child(theme_row)
                .child(check(10, cx).tooltip(|window, cx| gpui_component::tooltip::Tooltip::new(
                    "Рамка окна получает оттенок размытых обоев. В Windows 11 с версии 22H2 основой служит Mica Alt. Список файлов остаётся непрозрачным."
                ).build(window, cx)))
                .child(check(1, cx)).child(check(2, cx)).child(check(9, cx));
            for (light, label, chosen) in [(false, "Акцент тёмной темы", settings.accent_dark), (true, "Акцент светлой темы", settings.accent_light)] {
                let swatches = theme::ACCENT_SCHEMES.iter().enumerate().map(|(index, scheme)| {
                    let colour = if light { scheme.light[0] } else { scheme.dark[0] };
                    let active = index == chosen;
                    div().id((if light { "accent-light" } else { "accent-dark" }, index))
                        .size(px(22.)).flex_none().rounded_full().cursor_pointer()
                        .flex().items_center().justify_center()
                        .when(active, |ring| ring.border_2().border_color(rgb(TEXT)))
                        .when(!active, |ring| ring.hover(|s| s.bg(rgb(HOVER))))
                        .child(div().size(px(14.)).rounded_full().bg(gpui::rgb(colour)))
                        .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(scheme.label).build(window, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(s) = this.settings.as_mut().filter(|s| !s.saving && !s.help_only) {
                                if light { s.accent_light = index; } else { s.accent_dark = index; }
                                cx.notify();
                            }
                        }))
                });
                look = look.child(div().h(px(ui::SETTINGS_ROW_HEIGHT)).px_2p5().flex().items_center().gap_2()
                    .child(div().flex_1().child(label))
                    .child(div().flex().gap_1().children(swatches)));
            }
            // Row density and tile size: a row of choices each.
            look = look.child(choices("density", "Плотность строк", &crate::appearance::DENSITIES, settings.density, |s, i| s.density = i, cx));
            look = look.child(choices("animations", "Анимации", &crate::appearance::ANIMATION_CHOICES, settings.animations, |s, i| s.animations = i, cx));
            let folder_swatches = theme::FOLDER_COLORS.iter().enumerate().map(|(index, (name, dark, light))| {
                let colour = if theme::is_light() { *light } else { *dark };
                let active = index == settings.folder_color;
                div().id(("folder-color", index)).size(px(22.)).flex_none().rounded_full().cursor_pointer()
                    .flex().items_center().justify_center()
                    .when(active, |dot| dot.border_2().border_color(rgb(TEXT)))
                    .when(!active, |dot| dot.hover(|s| s.bg(rgb(HOVER))))
                    .child(gpui::svg().path("fm/folder-fill.svg").size(px(ui::SMALL_ICON_SIZE)).text_color(gpui::rgb(colour)))
                    .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(*name).build(window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(s) = this.settings.as_mut().filter(|s| !s.saving && !s.help_only) { s.folder_color = index; cx.notify(); }
                    }))
            });
            look = look.child(div().h(px(ui::SETTINGS_ROW_HEIGHT)).px_2p5().flex().items_center().gap_2()
                .child(div().flex_1().child("Цвет папок"))
                .child(div().flex().gap_1().children(folder_swatches)));
            look = look.child(choices("tile-size", "Размер миниатюр", &crate::thumbs::SIZES, settings.tile_size, |s, i| s.tile_size = i, cx));
            if settings.page == 0 {
                #[cfg(all(test, target_os = "linux"))]
                let look = look.child(crate::layout_smoke::probe("settings-general-only"));
                let files_card = div().flex().flex_col().gap_0p5()
                    .child(check(3, cx)).child(check(4, cx)).child(check(5, cx))
                    .child(self.version_rules_row(cx)).child(check(6, cx)).child(check(8, cx))
                    .child(div().px_2p5().pb_1().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_DIM))
                        .child("История хранится локально. При отключении новые изменения не записываются, прежние записи сохраняются."));

                // Updates: daily checks and the channel.
                use filemanager_core::update::Channel;
                let channel = settings.update_channel;
                let chip = |id: &'static str, label: &'static str, chosen: bool| crate::view::choice_chip(id, label, chosen);
                let updates_card = div().flex().flex_col().gap_0p5()
                    .child(check(7, cx))
                    .child(div().h(px(ui::SETTINGS_ROW_HEIGHT)).px_2p5().flex().items_center().gap_2()
                        .child(div().flex_1().child("Канал"))
                        .children([Channel::Stable, Channel::Beta].into_iter().map(|option| {
                            chip(option.key(), option.label(), option == channel)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(s) = this.settings.as_mut().filter(|s| !s.saving && !s.help_only) { s.update_channel = option; cx.notify(); }
                                }))
                        })))
                    .child(div().px_2p5().pb_1().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_DIM))
                        .child("Если программе закрыт интернет, обновление берётся из файла Papka.exe, скачанного браузером в «Загрузки»."));
                body = body.child(group("ОФОРМЛЕНИЕ", look))
                    .child(group("ФАЙЛЫ", files_card))
                    .child(group("ОБНОВЛЕНИЯ", updates_card));
            } else if settings.page == 1 {
                let filters_card = div().flex().flex_col().gap_1().p_2()
                    .child(div().pb_1().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(TEXT_MUTED))
                        .child("Задайте имя и расширения через запятую. Например, «Расчёты» и «p3d, p2dx, mgt». Очистите оба поля, чтобы удалить группу."))
                    .children(settings.filters.iter().enumerate().map(|(index, (name, values))| {
                        div().flex().items_center().gap_2().py_0p5().flex_none()
                            .child(div().w(px(14.)).text_color(rgb(TEXT_DIM)).child((index + 1).to_string()))
                            .child(div().w(px(155.)).flex_none().child(Input::new(name).readonly(settings.saving)))
                            .child(div().flex_1().min_w_0().child(Input::new(values).readonly(settings.saving)))
                    }))
                    .child(div().pt_2().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_DIM))
                        .child("Выбор группы — кнопка фильтра внизу окна. Папки остаются видимыми. Изменённый фильтр нужно выбрать заново."));
                body = body.child(group("ГРУППЫ РАСШИРЕНИЙ", filters_card));
            } else if settings.page == 2 {
                let row = |label: &'static str, keys: &'static str| {
                    let line = div().flex().flex_none().items_center().gap_2().px_2p5().py_1();
                    #[cfg(all(test, target_os = "linux"))]
                    let line = line.relative().child(crate::layout_smoke::probe("shortcut-row"));
                    line.child(div().flex_1().min_w_0().child(label))
                        .child(kbd(keys))
                };
                for (title, rows) in filemanager_core::interface::shortcut_help() {
                    let card = div().flex().flex_col().children(rows.into_iter().map(|(label, keys)| row(label, keys)));
                    body = body.child(group(title, card));
                }
            }
            let scroll = &settings.scroll[settings.page];
            let tabs = ["Общие", "Фильтры", "Клавиши"].into_iter().enumerate().map(|(page, title)| {
                let active = settings.page == page;
                div().id(("settings-tab", page)).h(px(ui::CHOICE_HEIGHT)).px_2p5().flex().items_center()
                    .rounded(px(ui::CONTROL_RADIUS)).cursor_pointer().text_size(px(ui::SECONDARY_TEXT))
                    .when(active, |tab| tab.bg(rgb(SURFACE)).border_1().border_color(rgb(BORDER_STRONG))
                        .font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(TEXT)))
                    .when(!active, |tab| tab.text_color(rgb(TEXT_MUTED))
                        .hover(|s| s.bg(rgb(HOVER)).text_color(rgb(TEXT))))
                    .child(title)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(s) = this.settings.as_mut().filter(|s| !s.saving && !s.help_only) {
                            if s.page != page {
                                s.page = page;
                                this.settings_page_serial = this.settings_page_serial.wrapping_add(1);
                            }
                            window.focus(&s.focus, cx);
                            cx.notify();
                        }
                    }))
            }).collect::<Vec<_>>();
            div().flex().flex_col().gap_3().min_h_0().text_size(px(ui::BODY_TEXT))
                .child(div().flex().items_center().gap_2().flex_none()
                    .child(div().flex_1().text_size(px(ui::DIALOG_TITLE_TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).child(if settings.help_only { "Горячие клавиши" } else { "Настройки" }))
                    .when(!settings.help_only, |bar| bar.child(
                        div().p(px(2.)).rounded(px(ui::PANEL_RADIUS)).bg(rgb(PANEL)).border_1().border_color(rgb(BORDER))
                            .flex().items_center().gap_0p5().children(tabs))))
                .child(div().id(("settings-options", settings.page)).relative().flex_1().min_h_0()
                    .child(div().id("settings-viewport").size_full().flex().flex_col()
                        .overflow_y_scroll().track_scroll(scroll).lock_scroll_axis()
                        .pr(px(12.)).child(crate::disclosure_motion::fade_in(
                            ("settings-page-fade", settings.page).into(),
                            self.settings_page_serial,
                            body.flex_none().into_any_element(),
                        )))
                    .vertical_scrollbar(scroll))
                .when_some(settings.error.clone(), |body, error| body.child(div().text_size(px(ui::SECONDARY_TEXT)).text_color(rgb(DANGER)).child(error)))
                .child(div().pt_1().border_t_1().border_color(rgb(BORDER)).flex().flex_none().items_center().gap_2()
                    .child(div().flex_1().text_size(px(ui::CAPTION_TEXT)).text_color(rgb(TEXT_DIM))
                        .child(match settings.page { 1 => "Фильтры применяются после сохранения", 2 => "↑ ↓ · PgUp/PgDn · Home/End · Esc закрыть", _ => "↑ ↓ выбор · Пробел переключить · Enter сохранить" }))
                    .child(crate::view::text_button("cancel-settings", if settings.help_only { "Закрыть" } else { "Отмена" }, crate::view::ButtonKind::Ghost)
                        .on_click(cx.listener(|this, _, window, cx| { this.dismiss_interface(window, cx); })))
                    .when(!settings.help_only, |bar| bar.child(crate::view::text_button("apply-settings", if settings.saving { "Сохранение…" } else { "Сохранить" },
                        crate::view::ButtonKind::Primary)
                        .on_click(cx.listener(|this, _, _, cx| this.apply_settings(cx))))))
        } else {
            return None;
        };
        Some(
            crate::popup_motion::backdrop("interface-overlay")
                .key_context(if palette.is_some() {
                    "CommandPalette"
                } else {
                    "SettingsOverlay"
                })
                .when_some(settings, |overlay, s| {
                    overlay.track_focus(&s.focus).when(s.page == 2 && !s.saving, |overlay| {
                        use crate::keys::*;
                        let scroll = &s.scroll[2];
                        overlay.on_action(scroll_help::<SelectPrev>(scroll, HelpScroll::Line(-1.)))
                            .on_action(scroll_help::<SelectNext>(scroll, HelpScroll::Line(1.)))
                            .on_action(scroll_help::<SelectPageUp>(scroll, HelpScroll::Page(-1.)))
                            .on_action(scroll_help::<SelectPageDown>(scroll, HelpScroll::Page(1.)))
                            .on_action(scroll_help::<SelectFirst>(scroll, HelpScroll::Home))
                            .on_action(scroll_help::<SelectLast>(scroll, HelpScroll::End))
                    })
                })
                .flex()
                .items_start()
                .justify_center()
                .pt(px(top)).px(px(ui::POPUP_MARGIN))
                .bg(theme::modal_backdrop()).opacity(phase.alpha)
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        if this.palette.is_some() || this.settings.as_ref().is_some_and(|s| s.help_only) {
                            this.dismiss_interface(window, cx);
                        }
                    }),
                )
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(|_, _, _, cx| cx.stop_propagation()),
                )
                .child(
                    body.id("interface-body").w(px(if palette.is_some() { 560. } else { 580. }))
                        .max_w_full()
                        // The settings scroll on a small screen.
                        .when(palette.is_none(), |body| body.p_4().h(px(available.min(620.))).flex().flex_col())
                        .when(palette.is_some(), |body| body.max_h(px(available)).overflow_hidden())
                        .rounded(px(ui::OVERLAY_RADIUS))
                        .bg(rgb(if palette.is_none() && theme::is_light() { PANEL } else { RAISED }))
                        .border_1()
                        .border_color(rgb(BORDER_STRONG))
                        .shadow(crate::theme::overlay_shadow(true))
                        .mt(px(-6.*(1.-phase.alpha)))
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(gpui::MouseButton::Right, |_, _, cx| cx.stop_propagation()),
                )
                .when(phase.closing,|overlay|overlay.child(crate::popup_motion::shield()))
                .into_any_element(),
        )
    }
}

pub(crate) struct Marquee {
    folder: std::path::PathBuf,
    pub(crate) side: crate::GroupId,
    tab: usize,
    listing: std::sync::Arc<filemanager_core::browser::Listing>,
    indices: std::sync::Arc<Vec<usize>>,
    bounds: gpui::Bounds<gpui::Pixels>,
    scroll: f32,
    sort: filemanager_core::sort::SortSpec,
    hidden: bool,
    miller: bool,
    tiles: Option<filemanager_core::selection::TileGrid>,
    row_height: f32,
    filter: String,
    start: gpui::Point<gpui::Pixels>,
    current: gpui::Point<gpui::Pixels>,
    selected: Option<std::path::PathBuf>,
    marked: Vec<std::path::PathBuf>,
    anchor: Option<std::path::PathBuf>,
    blank_press: usize,
    additive: bool,
    moved: bool,
}
impl Explorer {
    fn marquee_grid(&self,side:crate::GroupId)->Option<filemanager_core::selection::TileGrid> {
        self.thumbs_view(side).then(||filemanager_core::selection::TileGrid{
            columns:crate::thumbs::columns(self.pane_width_for(side)),
            tile:(crate::thumbs::tile_width(),crate::thumbs::tile_height()),
            gap:crate::thumbs::TILE_GAP,padding:(8.,8.),
        })
    }
    pub(crate) fn begin_marquee(
        &mut self,
        folder: &std::path::Path,
        side: crate::GroupId,
        event: &gpui::MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.interface_modal()
            || !self.can_open_interface()
            || self.search.active
            || self.renaming.is_some()
            || self.pane_path(side) != folder
        {
            return;
        }
        // First focus the other pane normally; its effective filter must settle
        // before a gesture captures indices. This start must not cross views.
        if self.active_side() != side && !self.filter.is_empty() {
            return;
        }
        let Some(handle) = self.scroll_handles.get(&(side,folder.to_path_buf())) else {
            return;
        };
        let state = handle.0.borrow();
        let bounds = state.base_handle.bounds();
        let scroll = (-state.base_handle.offset().y / px(1.)).max(0.);
        drop(state);
        if !bounds.contains(&event.position) {
            return;
        }
        let Some((listing, indices)) = self.folder_view(side, folder) else {
            return;
        };
        let local=((event.position.x-bounds.origin.x)/px(1.),(event.position.y-bounds.origin.y)/px(1.));
        let tiles=self.marquee_grid(side);
        // Tiles retain file drag; blank cells, padding and gaps start a rectangle.
        // Rows retain their existing right-gutter gesture.
        let over_item=tiles.map_or_else(||crate::layout::row_index(local.1,scroll)<indices.len()
            && event.position.x<bounds.right()-px(12.),|grid|grid.item_at(indices.len(),local,scroll).is_some());
        if over_item {return;}
        self.motion.cancel_plate();
        let switched = self.active_side() != side;
        self.browser.focus(side);
        if switched {
            // The other pane's selection must not stay active here, even
            // when the gesture ends without moving.
            self.selected = None;
            self.marked.clear();
            self.anchor = None;
        }
        let selected = if switched {
            None
        } else {
            self.selected.clone()
        };
        let marked = if switched {
            Vec::new()
        } else {
            self.marked.to_vec()
        };
        let anchor = if switched { None } else { self.anchor.clone() };
        self.marquee = Some(Marquee {
            folder: folder.to_path_buf(),
            side,
            tab: self.browser.active_group().active_tab,
            listing,
            indices,
            bounds,
            scroll,
            sort: self.sort_for(side),
            hidden: self.show_hidden,
            miller: self.miller(side),
            tiles,
            row_height:crate::layout::row_height(),
            filter: self.filter.clone(),
            start: event.position,
            current: event.position,
            selected,
            marked,
            anchor,
            blank_press: if event.modifiers == gpui::Modifiers::default()
                && event.position.x < bounds.right()-px(12.) { event.click_count } else { 0 },
            additive: event.modifiers.control,
            moved: false,
        });
        self.context_menu = None;
        window.focus(&self.focus_handle, cx);
        cx.stop_propagation();
        cx.notify();
    }
    pub(crate) fn validate_marquee(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(folder) = self.marquee.as_ref().map(|m| m.folder.clone()) else {
            return false;
        };
        let view = self.folder_view(self.browser.active, &folder);
        let Some(m) = self.marquee.as_ref() else {
            return false;
        };
        let same_location = self.browser.active_group().active_tab == m.tab
            && self.active_side() == m.side
            && self.pane_path(m.side) == m.folder;
        let same_view = view.is_some_and(|(listing, indices)| {
            std::sync::Arc::ptr_eq(&listing, &m.listing)
                && std::sync::Arc::ptr_eq(&indices, &m.indices)
        });
        let valid = same_location
            && same_view
            && !self.interface_modal()
            && !self.search.active
            && self.sort_for(m.side) == m.sort
            && self.show_hidden == m.hidden
            && self.miller(m.side) == m.miller
            && self.marquee_grid(m.side) == m.tiles
            && crate::layout::row_height() == m.row_height
            && self.filter == m.filter
            && self
                .dirs.cache
                .get(&m.folder)
                .is_some_and(|l| std::sync::Arc::ptr_eq(l, &m.listing))
            && self.scroll_handles.get(&(m.side,m.folder.clone())).is_some_and(|h| {
                let s = h.0.borrow();
                s.base_handle.bounds() == m.bounds
                    && (-s.base_handle.offset().y / px(1.)).max(0.) == m.scroll
            });
        if !valid {
            self.marquee = None;
            if same_location {
                self.selected = None;
                self.marked.clear();
                self.anchor = None;
            }
            cx.notify();
        }
        valid
    }
    pub(crate) fn move_marquee(&mut self, event: &gpui::MouseMoveEvent, cx: &mut Context<Self>) {
        if !self.validate_marquee(cx) {
            return;
        }
        if !event.dragging() {
            self.marquee = None;
            cx.notify();
            return;
        }
        let m = self.marquee.as_mut().unwrap();
        m.current = gpui::point(
            event.position.x.clamp(m.bounds.left(), m.bounds.right()),
            event.position.y.clamp(m.bounds.top(), m.bounds.bottom()),
        );
        if !m.moved
            && (m.current.x - m.start.x).abs() < px(3.)
            && (m.current.y - m.start.y).abs() < px(3.)
        {
            return;
        }
        m.moved = true;
        let hits=m.tiles.map_or_else(||{
            if m.current.x==m.start.x {return Vec::new();}
            filemanager_core::selection::marquee_rows(m.indices.len(),m.row_height,
                (m.start.y-m.bounds.top())/px(1.),(m.current.y-m.bounds.top())/px(1.),
                m.bounds.size.height/px(1.),m.scroll).collect::<Vec<_>>()
        },|grid|grid.marquee(m.indices.len(),
            ((m.start.x-m.bounds.left())/px(1.),(m.start.y-m.bounds.top())/px(1.)),
            ((m.current.x-m.bounds.left())/px(1.),(m.current.y-m.bounds.top())/px(1.)),
            (m.bounds.size.width/px(1.),m.bounds.size.height/px(1.)),m.scroll));
        self.marked=if m.additive {
            let mut chosen:std::collections::HashSet<std::path::PathBuf>=if m.marked.is_empty(){
                m.selected.iter().cloned().collect()
            }else{m.marked.iter().cloned().collect()};
            for index in hits {chosen.insert(m.listing.entries[m.indices[index]].path.clone());}
            m.indices.iter().map(|&i|&m.listing.entries[i].path)
                .filter(|path|chosen.contains(*path)).cloned().collect()
        }else{
            hits.into_iter().map(|i|m.listing.entries[m.indices[i]].path.clone()).collect()
        };
        self.selected = self.marked.first().cloned();
        self.anchor = self.selected.clone();
        cx.stop_propagation();
        cx.notify();
    }
    pub(crate) fn blank_release(&mut self, side: crate::GroupId, folder: &std::path::Path, count: usize, cx: &mut Context<Self>) {
        if side != self.active_side() || self.pane_path(side) != folder || self.interface_modal()
            || self.renaming.is_some() || self.search.active || self.file_drag { return; }
        let key = (self.browser.active_tab().id(),folder.to_owned());
        if count == 2 && self.blank_click.take().as_ref() == Some(&key) {
            self.go_up(cx);
        } else {
            self.blank_click = (count == 1).then_some(key);
        }
    }

    pub(crate) fn finish_marquee(&mut self, cx: &mut Context<Self>) {
        if !self.validate_marquee(cx) {
            return;
        }
        let m = self.marquee.take().unwrap();
        if !m.moved && !m.additive {
            self.selected = None;
            self.marked.clear();
            self.anchor = None;
            self.blank_release(m.side, &m.folder, m.blank_press, cx);
        } else { self.blank_click = None; }
        cx.stop_propagation();
        cx.notify();
    }
    pub(crate) fn escape_marquee(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.validate_marquee(cx) {
            return false;
        }
        let m = self.marquee.take().unwrap();
        self.selected = m.selected;
        self.marked = m.marked.into();
        self.anchor = m.anchor;
        cx.notify();
        true
    }
    pub(crate) fn marquee_rectangle(&self) -> Option<AnyElement> {
        let m = self.marquee.as_ref().filter(|m| m.moved)?;
        Some(
            div()
                .absolute()
                .left(m.start.x.min(m.current.x))
                .top(m.start.y.min(m.current.y))
                .w((m.start.x - m.current.x).abs())
                .h((m.start.y - m.current.y).abs())
                .bg(crate::theme::accent_alpha(0x22))
                .border_1()
                .border_color(rgb(ACCENT))
                .into_any_element(),
        )
    }
}

/// Icon of a palette command, from the same set as the toolbar.
fn command_icon(id: CommandId) -> &'static str {
    use CommandId::*;
    match id {
        NewTab => "fm/plus.svg",
        CloseTab => "fm/x.svg",
        PinTab => "fm/layers.svg",
        Split | SplitRight | SplitDown | ClosePane | NextPane | PreviousPane | PaneLeft | PaneRight | PaneUp | PaneDown => "fm/split.svg",
        ExpandPane | BalancePanes => "fm/workspace.svg",
        ReopenTab | ReopenWindow | ReturnToPin | RestorePane => "fm/undo.svg",
        NextTab | PreviousTab => "fm/layers.svg",
        Back => "fm/arrow-left.svg",
        Forward => "fm/arrow-right.svg",
        Up => "fm/arrow-up.svg",
        Address => "fm/external.svg",
        Find => "fm/search.svg",
        Refresh => "fm/refresh.svg",
        NewFolder => "fm/folder-plus.svg",
        NewFile => "fm/file-plus.svg",
        MeasureSize => "fm/drive.svg",
        CopyPath => "fm/clipboard.svg",
        CopyToOther => "fm/copy.svg",
        MoveToOther => "fm/move.svg",
        Terminal | TerminalAdmin => "fm/terminal.svg",
        Rename => "fm/pencil.svg",
        ToggleHidden => "fm/eye.svg",
        Sidebar => "fm/panel-left.svg",
        Inspector => "fm/panel-right.svg",
        List => "fm/list.svg",
        Columns => "fm/columns.svg",
        Thumbnails => "fm/grid.svg",
        Settings => "fm/settings.svg",
        Tour => "fm/help.svg",
        Compare => "fm/split.svg",
        Jump => "fm/folder-fill.svg",
        SetLabel(_) => "fm/tag.svg",
        FilterLabel(_) => "fm/eye.svg",
    }
}
