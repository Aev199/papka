//! Pure interface policy; no GUI or filesystem actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preferences {
    pub light: bool,
    pub show_hidden: bool,
    pub show_sidebar: bool,
    pub show_inspector: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            light: false,
            show_hidden: false,
            show_sidebar: true,
            show_inspector: false,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandId {
    Back,
    Forward,
    Up,
    NewTab,
    CloseTab,
    Split,
    SplitRight, SplitDown, ClosePane, ExpandPane, RestorePane, BalancePanes, ReopenTab, ReopenWindow, ReturnToPin,
    NextPane, PreviousPane, PaneLeft, PaneRight, PaneUp, PaneDown, NextTab, PreviousTab,
    Refresh,
    Find,
    Address,
    Rename,
    NewFolder,
    NewFile,
    MeasureSize,
    CopyPath,
    CopyToOther,
    MoveToOther,
    Terminal,
    TerminalAdmin,
    ToggleHidden,
    Sidebar,
    Inspector,
    List,
    Columns,
    Thumbnails,
    PinTab,
    Settings,
    Tour,
    Compare,
    /// Ctrl+P: quick jump to a folder.
    Jump,
    /// Sets (None: removes) the label of the selection.
    SetLabel(Option<crate::labels::Label>),
    /// Shows only items with the label in the active pane (None: all).
    FilterLabel(Option<crate::labels::Label>),
}
#[derive(Clone, Copy)]
pub struct CommandSpec {
    pub id: CommandId,
    pub label: &'static str,
    pub shortcut: &'static str,
    /// Section of the palette, in display order, as in Atlas.
    pub group: &'static str,
}
impl CommandSpec {
    pub fn enabled(&self, has_selection: bool, busy: bool) -> bool {
        match self.id {
            CommandId::Rename => has_selection && !busy,
            CommandId::NewFolder | CommandId::NewFile => !busy,
            CommandId::CopyToOther | CommandId::MoveToOther => has_selection && !busy,
            CommandId::MeasureSize | CommandId::SetLabel(_) => has_selection,
            _ => true,
        }
    }
}
pub fn commands(query: &str) -> Vec<CommandSpec> {
    command_catalog(query, false)
}

fn command_catalog(query: &str, reference: bool) -> Vec<CommandSpec> {
    use CommandId::*;
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    const TABS: &str = "Вкладки и панели";
    const NAVIGATION: &str = "Навигация";
    const FILES: &str = "Файлы";
    const VIEW: &str = "Вид";
    const LABELS: &str = "Метки";
    use crate::labels::Label;
    const SET: [(&str, &str); 5] = [
        ("Метка «В работе»", "Alt+1"), ("Метка «На согласовании»", "Alt+2"), ("Метка «Выдано»", "Alt+3"),
        ("Метка «Устарело»", "Alt+4"), ("Метка «Важно»", "Alt+5"),
    ];
    const FILTER: [&str; 5] = [
        "Показать только «В работе»", "Показать только «На согласовании»", "Показать только «Выдано»",
        "Показать только «Устарело»", "Показать только «Важно»",
    ];
    let labels = Label::ALL.into_iter().zip(SET).map(|(label, (name, keys))| (SetLabel(Some(label)), name, keys, LABELS))
        .chain([(SetLabel(None), "Снять метку", "Alt+0", LABELS)])
        .chain(Label::ALL.into_iter().zip(FILTER).map(|(label, name)| (FilterLabel(Some(label)), name, "", LABELS)))
        .chain([(FilterLabel(None), "Показать все файлы, без отбора по метке", "", LABELS)]);
    [
        (NewTab, "Новая вкладка", "Ctrl+T", TABS),
        (CloseTab, "Закрыть вкладку", "Ctrl+W", TABS),
        (PinTab, "Закрепить или открепить вкладку", "", TABS),
        (Split, "Разделить окно", "Ctrl+\\", TABS),
        (SplitRight, "Разделить вправо", "Ctrl+Shift+S", TABS),
        (SplitDown, "Разделить вниз", "Ctrl+Alt+S", TABS),
        (ExpandPane, "Развернуть панель или вернуть раскладку", "F11", TABS),
        (RestorePane, "Вернуть закрытую панель", "Ctrl+Shift+R", TABS),
        (BalancePanes, "Выровнять панели", "Ctrl+Shift+E", TABS),
        (ClosePane, "Закрыть панель", "Ctrl+Shift+W", TABS),
        (ReopenTab, "Вернуть закрытую вкладку", "Ctrl+Shift+T", TABS),
        (ReopenWindow, "Вернуть закрытое окно", "Ctrl+Alt+W", TABS),
        (ReturnToPin, "К закреплённой папке", "Alt+Home", TABS),
        (NextPane, "Следующая панель", "Tab", TABS),
        (PreviousPane, "Предыдущая панель", "Shift+Tab", TABS),
        (PaneLeft, "Панель слева", "Ctrl+Shift+←", TABS),
        (PaneRight, "Панель справа", "Ctrl+Shift+→", TABS),
        (PaneUp, "Панель сверху", "Ctrl+Shift+↑", TABS),
        (PaneDown, "Панель снизу", "Ctrl+Shift+↓", TABS),
        (NextTab, "Следующая вкладка", "Ctrl+Tab", TABS),
        (PreviousTab, "Предыдущая вкладка", "Ctrl+Shift+Tab", TABS),
        (Back, "Назад", "Alt+←", NAVIGATION),
        (Forward, "Вперёд", "Alt+→", NAVIGATION),
        (Up, "Вверх", "Alt+↑", NAVIGATION),
        (Jump, "Быстрый переход к папке", "Ctrl+P", NAVIGATION),
        (Address, "Перейти по пути", "Ctrl+L", NAVIGATION),
        (Find, "Поиск файлов", "Ctrl+F", NAVIGATION),
        (Refresh, "Обновить папку", "F5", NAVIGATION),
        (NewFolder, "Новая папка", "Ctrl+Shift+N", FILES),
        (NewFile, "Новый текстовый файл", "Ctrl+N", FILES),
        (MeasureSize, "Посчитать размер выделения", "Shift+Пробел", FILES),
        (CopyPath, "Копировать путь", "Ctrl+Shift+C", FILES),
        (CopyToOther, "Копировать во вторую панель", "Alt+C", FILES),
        (MoveToOther, "Переместить во вторую панель", "Alt+M", FILES),
        (Terminal, "Терминал в этой папке", "F10", FILES),
        (TerminalAdmin, "Терминал от администратора", "Ctrl+F10", FILES),
        (Rename, "Переименовать выбранное", "F2", FILES),
        (Compare, "Сравнить с соседней панелью", "", FILES),
        (ToggleHidden, "Показать скрытые файлы и папки", "Ctrl+H", VIEW),
        (Sidebar, "Боковая панель", "Ctrl+B", VIEW),
        (Inspector, "Панель сведений", "Ctrl+I", VIEW),
        (List, "Вид список", "Ctrl+1", VIEW),
        (Columns, "Вид колонки", "Ctrl+2", VIEW),
        (Thumbnails, "Вид миниатюры", "Ctrl+3", VIEW),
        (Settings, "Настройки", "Ctrl+,", VIEW),
        (Tour, "Основные приёмы", "", VIEW),
    ]
    .into_iter()
    .chain(labels)
    .map(|(id, label, shortcut, group)| CommandSpec {
        id,
        label,
        shortcut,
        group,
    })
    .filter(|cmd| {
        // Keep the initial palette compact. Tab context actions are also
        // searchable by name or chord and always included in F1.
        if !reference && words.is_empty() && matches!(cmd.id, ReopenWindow | ReturnToPin) {
            return false;
        }
        let label = cmd.label.to_lowercase();
        // A word typed in the wrong keyboard layout ("dbl" for "вид") also matches.
        words.iter().all(|w| label.contains(w.as_str()) || label.contains(&to_russian_layout(w)) || cmd.shortcut.to_lowercase() == *w)
    })
    .collect()
}

/// Read-only F1 and Settings → Keys reference. Palette shortcuts are reused
/// rather than copied, so a change to a command cannot leave stale help.
pub fn shortcut_help() -> Vec<(&'static str, Vec<(&'static str, &'static str)>)> {
    let commands = command_catalog("", true);
    let group = |name: &str| commands.iter().filter(|c| c.group == name && !c.shortcut.is_empty())
        .map(|c| (c.label, c.shortcut)).collect::<Vec<_>>();
    let mut navigation = vec![
        ("Открыть выбранное", "Enter"),
        ("На уровень выше из списка", "Backspace"),
        ("Войти в папку или выйти в колонках", "→ / ←"),
        ("Первая или последняя строка", "Home / End"),
        ("Страница списка", "PgUp / PgDn"),
        ("Фильтр текущей папки", "Начните вводить имя"),
        ("Искать введённое во вложенных папках", "Shift+Enter"),
    ];
    navigation.extend(group("Навигация"));
    let mut tabs = group("Вкладки и панели");
    tabs.push(("Предыдущая или следующая вкладка", "Ctrl+PgUp / PgDn"));
    let mut files = vec![
        ("Копировать, вырезать, вставить", "Ctrl+C / X / V"),
        ("Отложить для переноса", "Ctrl+Shift+D"),
        ("Удалить с подтверждением", "Delete"),
        ("Отменить последнюю обратимую операцию", "Ctrl+Z"),
    ];
    files.extend(group("Файлы"));
    let mut view = group("Вид");
    view.push(("Скрытые файлы (другое сочетание)", "Ctrl+."));
    vec![
        ("НАВИГАЦИЯ", navigation),
        ("ВКЛАДКИ И ПАНЕЛИ", tabs),
        ("ВЫДЕЛЕНИЕ", vec![
            ("Выделить всё", "Ctrl+A"),
            ("Расширить выделение", "Shift+↑ / ↓"),
            ("Продлить диапазон в миниатюрах", "Shift+← / →"),
            ("До начала или конца списка", "Shift+Home / End"),
            ("Выделить страницу", "Shift+PgUp / PgDn"),
        ]),
        ("ФАЙЛОВЫЕ ОПЕРАЦИИ", files),
        ("БЫСТРЫЙ ПРОСМОТР", vec![
            ("Открыть или закрыть просмотр, в том числе PDF и Markdown", "Пробел"),
            ("Соседний файл", "↑ / ↓"),
            ("Страница PDF", "PgUp / PgDn"),
            ("Копировать текст или файл, если текст не выделен", "Ctrl+C"),
            ("Закрыть просмотр или меню", "Esc"),
        ]),
        ("ВИД И НАСТРОЙКИ", view),
        ("МЕТКИ", group("Метки")),
        ("СПРАВКА И ВВОД ТЕКСТА", vec![
            ("Справка по клавишам", "F1"),
            ("Палитра команд", "Ctrl+K / Ctrl+Shift+P"),
            ("Сменить раздел в настройках", "Ctrl+Tab / Ctrl+Shift+Tab"),
            ("Начало или конец текста в поле", "Ctrl+Home / End"),
            ("Выделить до края текста", "Ctrl+Shift+Home / End"),
            ("Выделить слово в поле", "Ctrl+Shift+← / →"),
        ]),
    ]
}

/// Re-reads keys typed in the English QWERTY layout as the Russian ЙЦУКЕН
/// keys at the same positions.
pub fn to_russian_layout(text: &str) -> String {
    const EN: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,.`";
    const RU: &str = "йцукенгшщзхъфывапролджэячсмитьбюё";
    text.chars()
        .map(|c| EN.chars().position(|e| e == c).and_then(|i| RU.chars().nth(i)).unwrap_or(c))
        .collect()
}
