//! Russian wording for errors that come from the core (which keeps English
//! for the CLI and logs). Unknown text is shown unchanged.

const PHRASES: &[(&str, &str)] = &[
    ("Unsupported Windows reparse type", "Неподдерживаемый тип reparse point Windows"),
    ("Cannot inspect Windows reparse type", "Не удалось определить тип reparse point Windows"),
    ("Filesystem notification queue overflowed; history may be incomplete", "слишком много изменений сразу, часть истории могла не записаться"),
    ("Filesystem notifications lost events; history may be incomplete", "часть уведомлений потеряна, история может быть неполной"),
    ("Filesystem event batch overflowed; history may be incomplete", "слишком много изменений сразу, часть истории могла не записаться"),
    ("Pending notifications overflowed; history may be incomplete", "слишком много изменений сразу, часть истории могла не записаться"),
    ("History observation failed for", "не удалось записать историю для"),
    ("Filesystem notification failed", "ошибка уведомлений файловой системы"),
    ("Too many visible directories to watch (maximum 32)", "до 32 папок одновременно. Чтобы обновить все, нажмите F5"),
    ("Filesystem watcher unavailable", "уведомления файловой системы недоступны"),
    ("Created file or folder changed since the action; undo refused", "Созданный файл или папка изменились после операции, отмена запрещена"),
    ("File changed since replace confirmation", "Файл изменился после проверки. Сравните версии заново и повторите передачу"),
    ("Destination already exists", "Объект с таким именем уже существует, замена запрещена"),
    ("No-overwrite moves are implemented for Windows only", "Безопасный перенос без перезаписи работает только в Windows"),
    ("Cannot move or copy a folder inside itself", "Нельзя переместить или скопировать папку внутрь самой себя"),
    ("Source was changed/replaced since preparation; operation refused", "Источник изменился после подготовки, операция отменена"),
    ("Source changed between preflight and opening its handle; copy refused", "Источник изменился перед копированием, операция отменена"),
    ("Source changed while copying; destination was not published", "Источник изменился во время копирования, копия не создана"),
    ("Source length changed while copying; destination was not published", "Размер источника изменился во время копирования, копия не создана"),
    ("Source changed during folder copy", "Папка изменилась во время копирования"),
    ("Copy cancelled", "Копирование отменено"),
    ("Symbolic links are not supported in folder operations", "Символические ссылки в папках не поддерживаются"),
    ("Symbolic links must be handled separately", "Символические ссылки не поддерживаются"),
    ("Windows junctions and reparse points are not supported", "Точки соединения Windows не поддерживаются"),
    ("Unsupported file type in folder operation", "Неподдерживаемый тип файла в папке"),
    ("Unsupported source type", "Неподдерживаемый тип источника"),
    ("Source is not a regular file", "Источник не является обычным файлом"),
    ("Cannot operate on a filesystem root", "Нельзя выполнять операции с корнем диска"),
    ("Cannot stage a filesystem root", "Корень диска нельзя отложить для переноса"),
    ("Folder has more than 100,000 items; narrow the operation", "В папке больше 100 000 элементов, выберите меньшую часть"),
    ("Another Papka window is modifying files; retry after it finishes", "Другое окно Papka изменяет файлы, повторите после завершения"),
    ("No filesystem changes while another executor is active", "Другое окно выполняет операции, изменения отложены"),
    ("Cannot lock operation journal; filesystem action refused", "Журнал операций занят, действие отменено"),
    ("Destination changed or was replaced; undo refused", "Объект изменён после операции, отмена невозможна"),
    ("Original path was occupied", "Исходное имя уже занято"),
    ("Undo is available only for moves and renames", "Отмена доступна только для переноса и переименования"),
    ("Reserved Windows device name", "Зарезервированное имя устройства Windows"),
    ("Invalid Windows file or folder name", "Недопустимое имя файла или папки"),
    ("Destination parent is not a directory", "Папка назначения недоступна"),
    ("Index limit reached; change rolled back", "Достигнут предел индекса, изменения отменены"),
    ("Too many files to index; choose a smaller folder", "Слишком много файлов для индекса, выберите папку поменьше"),
    ("This folder has no Recycle Bin; the item was not deleted", "здесь нет Корзины Windows, файл не удалён"),
    ("Access is denied.", "Доступ запрещён."),
    ("Permission denied", "Доступ запрещён"),
    ("No such file or directory", "Файл или папка не найдены"),
    ("The system cannot find the file specified.", "Файл не найден."),
    ("The system cannot find the path specified.", "Путь не найден."),
];

pub(crate) fn readable_paths(text: &str) -> String {
    text.replace(r"\\?\UNC\", r"\\").replace(r"\\?\", "")
}

pub fn localize(text: &str) -> String {
    // Verbatim Windows paths (\\?\C:\..., \\?\UNC\server\...) read as plain ones.
    let mut out = readable_paths(text);
    for (english, russian) in PHRASES {
        if out.contains(english) {
            out = out.replace(english, russian);
        }
    }
    out
}

/// Translate diagnostics only, never the two filenames on either side of →.
pub fn bulk_rename_error(message: &str) -> String {
    match message {
        "Unmatched template brace" => "Лишняя закрывающая скобка } в шаблоне",
        "Unclosed template token" => "Добавьте закрывающую скобку }",
        "Use only {stem}, {lower}, {upper}, {ext}, {n}, {n:03}, {date} and {replace:old=new} template tokens" =>
            "Неизвестный токен (например {stem}, {ext}, {n:03})",
        "Invalid padding width in {n:03}" => "В {n:03} ширина должна быть от 1 до 8",
        "Use {replace:old=new} syntax" => "Укажите замену в виде {replace:старое=новое}",
        "Search text in {replace:old=new} cannot be empty" => "Текст для поиска в {replace:…=…} не может быть пустым",
        "Select between 1 and 1000 items" => "Выберите от 1 до 1 000 элементов",
        "Template exceeds 1024 UTF-16 units" => "Сократите шаблон до 1 024 единиц UTF-16",
        "Filename cannot be represented in the template" => "Имя не удаётся подставить в шаблон",
        "Group source changed since selection" => "Элемент изменился. Закройте окно, обновите папку и выберите группу заново",
        "The same source appears more than once" => "Элемент выбран несколько раз",
        "Generated names collide" => "Имена совпадают. Проверьте нумерацию {n}",
        "Parent and child cannot be renamed in the same group" => "Переименуйте папку и её содержимое отдельно",
        _ => return localize(message),
    }.into()
}

/// A missing destination is normal for permanent deletion, recycling and
/// several Undo actions. Never infer a Recycle Bin route from a null path.
pub(crate) fn journal_folders(entry: &crate::InterruptedAction) -> Vec<(&'static str, std::path::PathBuf)> {
    use filemanager_core::path_utils::{normalize_extended_path, same_path};
    let mut folders = Vec::new();
    let source = normalize_extended_path(&entry.source);
    let (from_label, from) = match entry.action.as_str() {
        "create_folder" | "create_file" => ("Папка", Some(source.as_path())),
        "undo_recycle" => ("Откуда", None),
        _ => ("Откуда", source.parent()),
    };
    if let Some(folder) = from.filter(|p| p.is_absolute()) {
        folders.push((from_label, folder.to_owned()));
    }
    if let Some(target) = entry.destination.as_ref().map(|p| normalize_extended_path(p))
        && let Some(folder) = target.parent().filter(|p| p.is_absolute())
        && !folders.iter().any(|(_, p)| same_path(p, folder)) {
        folders.push(("Куда", folder.to_owned()));
    }
    folders
}

pub(crate) fn check_both_paths(entry: &crate::InterruptedAction) -> bool {
    matches!(entry.status.as_str(), "failed" | "interrupted")
        && matches!(entry.phase.as_deref(), Some("move_source_to_bin" | "move_source_permanent"
            | "undo_copy_to_bin" | "undo_copy_permanent"
            | "move_recycling_source" | "undo_recycling_copy"))
}

pub fn operation_labels(entry: &crate::InterruptedAction) -> (String,Option<String>) {
    let action = match entry.action.as_str() {
        "copy" => "Копирование",
        "move" => "Перемещение",
        "rename" => "Переименование",
        "recycle" => "В Корзину",
        "delete" => "Безвозвратное удаление",
        "create_folder" => "Создание папки",
        "create_file" => "Создание файла",
        "undo_copy" => "Отмена копирования",
        "undo_move" => "Отмена перемещения",
        "undo_rename" => "Отмена переименования",
        "undo_recycle" => "Восстановление из Корзины",
        "undo_create_folder" => "Отмена создания папки",
        "undo_create_file" => "Отмена создания файла",
        other => other,
    };
    let state = match entry.status.as_str() {
        "queued" => "в очереди",
        "running" => "выполняется",
        "done" => "завершено",
        "interrupted" | "failed" if entry.phase.as_deref() == Some("replace_backup_restored") => "прежний файл восстановлен",
        "failed" => "ошибка",
        "interrupted" => "прервано",
        other => other,
    };
    let target = entry.destination.as_ref().map(|path| format!("Куда: {}",readable_paths(&path.display().to_string())));
    (format!("#{} · {action} · {state}",entry.id),target)
}

const OPENED_FOLDER: &str = "Открыта папка ";

pub fn opened_folder(path: &std::path::Path) -> String {
    format!("{OPENED_FOLDER}{}",path.display())
}

/// The single-line bar clips on the right. Name the destination before
/// its parent; keep the complete address in the tooltip. Never translate
/// an error phrase that happens to be part of a successful folder name.
pub fn status_labels(text: &str) -> (String,String) {
    let Some(path) = text.strip_prefix(OPENED_FOLDER) else {
        let full = localize(text);
        return (full.clone(),full);
    };
    let address = readable_paths(path);
    let full = format!("{OPENED_FOLDER}{address}");
    let caption = folder_tail(&address).map_or_else(|| full.clone(),|tail|format!("Открыта: {tail}"));
    (caption,full)
}

pub(crate) fn folder_tail(address: &str) -> Option<String> {
    let mut parts = address.rsplit(['\\','/']).filter(|s| !s.is_empty());
    match (parts.next(),parts.next(),parts.next()) {
        (Some(leaf),Some(parent),Some(_)) => Some(format!("{leaf} · {parent}")),
        _ => None, // drive or share root, or an already short address
    }
}

/// The source comes from the pending operation, not the active pane.
pub fn deletion_origin(folder: &std::path::Path) -> (String,String) {
    let full = readable_paths(&folder.display().to_string());
    let tail = folder_tail(&full).unwrap_or_else(||full.clone());
    (format!("Из папки: {tail}"),full)
}

// Checkpoints describe intent. Legacy rows never recorded the removal strategy.
pub(crate) fn cleanup_phase(phase: &str) -> &str {
    match phase {
        "move_source_to_bin" => "Этап: перенос исходника в Корзину",
        "move_source_permanent" => "Этап: безвозвратное удаление исходника",
        "undo_copy_to_bin" => "Этап: перенос копии в Корзину",
        "undo_copy_permanent" => "Этап: безвозвратное удаление копии",
        "move_recycling_source" => "Этап: удаление исходника (способ не записан)",
        "undo_recycling_copy" => "Этап: удаление копии (способ не записан)",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn cleanup_does_not_promise_recovery_for_legacy_or_permanent_removal() {
        for key in ["move_recycling_source", "undo_recycling_copy"] {
            assert!(super::cleanup_phase(key).contains("способ не записан"));
        }
        for prefix in ["move_source", "undo_copy"] {
            assert!(super::cleanup_phase(&format!("{prefix}_permanent")).contains("безвозвратное"));
            assert!(super::cleanup_phase(&format!("{prefix}_to_bin")).contains("Корзину"));
        }
    }

    #[test]
    fn the_journal_never_substitutes_a_recycle_bin_for_undo_or_unknown_targets() {
        let mut entry=crate::InterruptedAction{id:7,action:"undo_create_file".into(),source:"a.txt".into(),destination:None,
            status:"interrupted".into(),phase:None,error:None,recovery:None,backup_path:None,backup_identity:None,backup_state:None};
        assert_eq!(super::operation_labels(&entry),("#7 · Отмена создания файла · прервано".into(),None));
        let root = std::env::temp_dir();
        entry.source = root.join("a");
        entry.destination = Some(root.join("b"));
        assert_eq!(super::journal_folders(&entry), vec![("Откуда",root.clone())]);
        entry.destination = Some(root.join("other/b"));
        assert_eq!(super::journal_folders(&entry)[1], ("Куда",root.join("other")));
        entry.phase = Some("move_source_permanent".into());
        assert!(super::check_both_paths(&entry));
        entry.phase = Some("move_recycling_source".into());
        assert!(super::check_both_paths(&entry));
        entry.phase = Some("undo_recycling_copy".into());
        assert!(super::check_both_paths(&entry));
        entry.status = "done".into();
        assert!(!super::check_both_paths(&entry));
        entry.action = "create_file".into();
        entry.source = root.clone();
        entry.destination = Some(root.join("new.txt"));
        assert_eq!(super::journal_folders(&entry), vec![("Папка", root.clone())]);
        entry.phase = None;
        entry.action="rename".into();
        entry.destination=Some(r"\\?\UNC\srv\share\Destination already exists.txt".into());
        entry.status="failed".into();
        assert_eq!(super::operation_labels(&entry),("#7 · Переименование · ошибка".into(),
            Some(r"Куда: \\srv\share\Destination already exists.txt".into())));
        entry.action="future_action".into();
        entry.destination=None;
        entry.status="done".into();
        assert_eq!(super::operation_labels(&entry),("#7 · future_action · завершено".into(),None));
    }

    #[test]
    fn deleting_matching_names_preserves_project_context_and_the_full_unc_path() {
        for project in ["Восток","Запад"] {
            let path = format!(r"\\?\UNC\srv\share\{project}\РД");
            let (label,full) = super::deletion_origin(std::path::Path::new(&path));
            assert_eq!(label, format!("Из папки: РД · {project}"));
            assert_eq!(full, format!(r"\\srv\share\{project}\РД"));
        }
        let root = r"\\srv\share";
        assert_eq!(super::deletion_origin(std::path::Path::new(root)), (format!("Из папки: {root}"),root.to_owned()));
    }

    #[test]
    fn bulk_errors_are_actionable_without_rewriting_similarly_named_files() {
        assert_eq!(super::bulk_rename_error("Generated names collide"),"Имена совпадают. Проверьте нумерацию {n}");
        assert!(super::bulk_rename_error("Destination already exists").contains("уже существует"));
        assert!(super::bulk_rename_error("Reserved Windows device name").contains("Зарезервированное"));
        for pattern in ["{broken}","{unclosed","unmatched}"] {
            let err = filemanager_core::bulk_rename::preview(&["drawing.dwg".into()],pattern).unwrap_err();
            let localized = super::bulk_rename_error(&err.to_string());
            assert!(localized.contains("{stem}") || localized.contains("скобк"),"{localized}");
        }
        assert_eq!(super::localize("Generated names collide.txt"),"Generated names collide.txt");
        assert_eq!(super::bulk_rename_error("OS error 87"),"OS error 87");
    }

    #[test]
    fn address_feedback_leads_with_the_destination_but_keeps_the_full_path() {
        for (raw,shown,full) in [
            (r"\\?\D:\Проекты\Шифр-2026\РД\Чертежи\", "Открыта: Чертежи · РД", r"D:\Проекты\Шифр-2026\РД\Чертежи\"),
            (r"\\?\UNC\srv\share\Запад\РД", "Открыта: РД · Запад", r"\\srv\share\Запад\РД"),
            (r"\\srv\share\Восток\РД", "Открыта: РД · Восток",r"\\srv\share\Восток\РД"),
            (r"D:\Пуск\Destination already exists", "Открыта: Destination already exists · Пуск",r"D:\Пуск\Destination already exists"),
        ] {
            let (caption,tip) = super::status_labels(&format!("Открыта папка {raw}"));
            assert_eq!(caption,shown);
            assert_eq!(tip,format!("Открыта папка {full}"));
        }
        for plain in [r"Открыта папка D:\",r"Открыта папка \\srv\share","В буфере: 3",
            r"Не удалось открыть сетевую папку: \\srv\share\РД"] {
            let (caption,tip) = super::status_labels(plain);
            assert_eq!(caption,plain);
            assert_eq!(tip,plain);
        }
    }

    #[test]
    fn replaces_known_phrases_only() {
        assert_eq!(
            super::localize("Ошибка: notes.txt: Destination already exists"),
            "Ошибка: notes.txt: Объект с таким именем уже существует, замена запрещена"
        );
        assert_eq!(super::localize("something else"), "something else");
        assert_eq!(super::localize(r"Unsupported Windows reparse type (tag=0x80000014): \\?\UNC\srv\share\file.pdf"),
            r"Неподдерживаемый тип reparse point Windows (tag=0x80000014): \\srv\share\file.pdf");
        assert_eq!(super::localize(r"Ошибка: \\?\C:\a.txt"), r"Ошибка: C:\a.txt");
        assert_eq!(super::localize(r"\\?\UNC\srv\share\x"), r"\\srv\share\x");
    }
}
