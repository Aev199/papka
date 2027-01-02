//! Zip and 7z archives opened as folders (see core `archive`). Inside one
//! everything is read-only: files leave it by extraction — copying,
//! dragging or pasting them into a real folder, or opening them.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use filemanager_core::operations::CopyControl;

use filemanager_core::archive;
use filemanager_core::browser;
use gpui::{AppContext, Context};

use crate::Explorer;

/// Said when a change inside an archive is asked for.
pub(crate) const READ_ONLY: &str = "Архив открыт только для чтения: извлеките файлы (перетащите или Ctrl+C → Ctrl+V в папку)";

/// Temporary copies of opened files: one folder per opening, removed a day
/// later at start (see `main`).
pub(crate) const TEMP_PREFIX: &str = "papka-archive-";

/// Match scan_directory's natural folder prefix once on the listing worker.
/// Leave files in place relative to one another; views sort their own indices.
pub(crate) fn for_display(mut listing: browser::Listing) -> browser::Listing {
    listing.entries.sort_by(|a, b| {
        if a.is_directory && b.is_directory { filemanager_core::sort::natural_cmp(&a.name, &b.name) }
        else { b.is_directory.cmp(&a.is_directory) }
    });
    listing
}

/// The archive and inner paths of `paths`, when all are in one archive.
pub(super) fn one_archive(paths: &[PathBuf]) -> Option<(PathBuf, Vec<String>)> {
    let mut found: Option<PathBuf> = None;
    let mut inner = Vec::new();
    for path in paths {
        let (archive, item) = archive::split(path)?;
        if item.is_empty() { return None; }
        if found.as_ref().is_some_and(|found| found != &archive) { return None; }
        found = Some(archive);
        inner.push(item);
    }
    found.map(|archive| (archive, inner))
}

fn temp_folder() -> std::io::Result<PathBuf> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_millis());
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let folder = std::env::temp_dir().join(format!("{TEMP_PREFIX}{}-{stamp}-{seq}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    Ok(folder)
}

impl Explorer {
    /// Whether any of `paths` is inside an archive.
    pub(crate) fn any_in_archive(paths: &[PathBuf]) -> bool {
        paths.iter().any(|path| archive::is_inside(path))
    }

    /// Refuses a change in an archive folder, with a hint.
    pub(crate) fn refuse_in_archive(&mut self, folder: &Path, cx: &mut Context<Self>) -> bool {
        if archive::is_inside(folder) || (archive::is_archive_name(folder) && folder.is_file()) {
            self.status = READ_ONLY.into();
            cx.notify();
            return true;
        }
        false
    }

    /// Reserve the existing exclusive transfer slot. Copy/move requests
    /// wait and deletion cannot race the archive's source or staging tree.
    fn begin_archive_transfer(&mut self, target: PathBuf, cx: &mut Context<Self>) -> Option<Arc<CopyControl>> {
        if self.transfers.occupied() {
            self.status = "Выполняется другая операция, дождитесь её завершения".into();
            cx.notify();
            return None;
        }
        let control = Arc::new(CopyControl::default());
        self.transfers.busy = true;
        self.transfers.copying = true;
        self.transfers.control = Some(control.clone());
        self.start_transfer_progress("Распаковка", target, cx);
        self.status = "Подготовка распаковки…".into();
        Some(control)
    }

    fn finish_archive_transfer(&mut self, archive: PathBuf, target: PathBuf,
        result: std::io::Result<Vec<PathBuf>>, cx: &mut Context<Self>) {
        self.transfers.busy = false;
        self.transfers.copying = false;
        self.transfers.control = None;
        self.transfers.fraction = None;
        let published = match &result {
            Ok(created) => created.len(),
            Err(error) => archive::published_before_error(error),
        };
        if published > 0 {
            // Extraction has no safe rollback receipt. Ctrl+Z must not
            // accidentally undo the copy that preceded this extraction.
            self.record_undo(crate::Undo {
                receipts: Vec::new(), unavailable: true,
                label: format!("распаковка «{}»",filemanager_core::browser::display_name(&archive)),
            });
        }
        let (mut title, failures) = match result {
            Ok(created) => {
                let title = format!("Извлечено: {}", created.len());
                self.motion.flash(created.iter().cloned());
                if self.pane_path(self.active_side()) == target {
                    self.selected = created.first().cloned();
                    self.marked = if created.len() > 1 { created.into_iter().collect() } else { Default::default() };
                }
                (title, Vec::new())
            }
            Err(error) if crate::transfers::is_cancellation(&error) =>
                ("Распаковка отменена".into(), Vec::new()),
            Err(error) => ("Ошибка распаковки".into(),
                vec![crate::transfers::Failure {
                    route: crate::transfers::extraction_route(&target),
                    path: archive, error: error.to_string(),
                }]),
        };
        self.forget_sizes(&target);
        self.load_directory(target.clone(), true, cx);
        if published > 0 { title.push_str(". Отмена недоступна."); }
        self.status = title.clone();
        // Do not retry through the unrelated copy/move machinery.
        if let Some(id) = self.transfers.finish(title, target, failures) {
            cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(std::time::Duration::from_secs(6)).await;
                let _ = weak.update(cx, |this, cx| { this.transfers.dismiss(id); cx.notify(); });
            }).detach();
        }
        self.start_queued(cx);
        cx.notify();
    }

    /// Copies selected archive entries out into a real directory.
    pub(crate) fn extract_into(&mut self, paths: Vec<PathBuf>, target: PathBuf, cx: &mut Context<Self>) {
        if self.refuse_in_archive(&target, cx) { return; }
        let Some((archive_path, items)) = one_archive(&paths) else {
            self.status = "Извлекать можно файлы одного архива за раз".into();
            cx.notify();
            return;
        };
        let Some(control) = self.begin_archive_transfer(target.clone(), cx) else { return };
        let folder = target.clone();
        let source = archive_path.clone();
        let task = cx.background_spawn(async move { archive::extract_controlled(&source, &items, &folder, &control) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| this.finish_archive_transfer(archive_path, target, result, cx));
        }).detach();
        cx.notify();
    }

    /// The whole archive into a new, numbered folder beside the archive.
    pub(crate) fn extract_archive_here(&mut self, archive_path: PathBuf, cx: &mut Context<Self>) {
        let Some(parent) = archive_path.parent().map(Path::to_path_buf) else { return };
        if self.refuse_in_archive(&parent, cx) { return; }
        let Some(control) = self.begin_archive_transfer(parent.clone(), cx) else { return };
        let source = archive_path.clone();
        let folder = parent.clone();
        let task = cx.background_spawn(async move {
            archive::extract_archive_to_folder(&source, &folder, &control).map(|path| vec![path])
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| this.finish_archive_transfer(archive_path, parent, result, cx));
        }).detach();
        cx.notify();
    }

    /// Packs selected real files and folders into a new `.zip` archive beside them.
    pub(crate) fn create_zip_from(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() { return; }
        if Self::any_in_archive(&paths) {
            self.status = READ_ONLY.into();
            cx.notify();
            return;
        }
        let Some(target) = paths[0].parent().map(Path::to_path_buf) else { return };
        if !paths.iter().all(|p| p.parent() == Some(target.as_path())) {
            self.status = "Упаковать можно файлы из одной папки".into();
            cx.notify();
            return;
        }
        if self.refuse_in_archive(&target, cx) { return; }
        if self.transfers.occupied() {
            self.status = "Выполняется другая операция, дождитесь её завершения".into();
            cx.notify();
            return;
        }
        let single_is_dir = paths.len() == 1 && self.dirs.cache.get(&target)
            .and_then(|listing| listing.entries.iter().find(|e| e.path == paths[0]))
            .is_some_and(|e| e.is_directory);
        let archive_name = archive::default_zip_name(&paths, single_is_dir);
        let control = Arc::new(CopyControl::default());
        self.transfers.busy = true;
        self.transfers.copying = true;
        self.transfers.control = Some(control.clone());
        self.start_transfer_progress("Упаковка", target.clone(), cx);
        self.status = format!("Упаковка в {archive_name}…");

        let folder = target.clone();
        let name_for_task = archive_name.clone();
        let task = cx.background_spawn(async move {
            archive::create_zip(&paths, &folder, &name_for_task, &control)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.transfers.busy = false;
                this.transfers.copying = false;
                this.transfers.control = None;
                this.transfers.fraction = None;
                let (title, failures) = match result {
                    Ok(created) => {
                        let title = format!("Создан архив: {} · Ctrl+Z недоступен", browser::display_name(&created));
                        this.record_undo(crate::Undo {
                            receipts: Vec::new(),
                            unavailable: true,
                            label: format!("архив «{}»", browser::display_name(&created)),
                        });
                        this.motion.flash([created.clone()]);
                        (title, Vec::new())
                    }
                    Err(error) if crate::transfers::is_cancellation(&error) => {
                        ("Упаковка отменена".into(), Vec::new())
                    }
                    Err(error) => (
                        "Ошибка упаковки".into(),
                        vec![crate::transfers::Failure {
                            route: crate::transfers::packing_route(&target),
                            path: target.join(&archive_name),
                            error: crate::messages::localize(&error.to_string()),
                        }],
                    ),
                };
                this.forget_sizes(&target);
                this.load_directory(target.clone(), true, cx);
                this.status = title.clone();
                if let Some(id) = this.transfers.finish(title, target, failures) {
                    cx.spawn(async move |weak, cx| {
                        cx.background_executor().timer(std::time::Duration::from_secs(6)).await;
                        let _ = weak.update(cx, |this, cx| { this.transfers.dismiss(id); cx.notify(); });
                    }).detach();
                }
                this.start_queued(cx);
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    /// A file in an archive opens from a temporary copy.
    pub(crate) fn open_from_archive(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some((archive_path, items)) = one_archive(std::slice::from_ref(&path)) else { return };
        self.status = format!("Открываем «{}» из архива…", browser::display_name(&path));
        let task = cx.background_spawn(async move {
            let folder = temp_folder()?;
            let created = archive::extract(&archive_path, &items, &folder)?;
            let file = created.into_iter().next().ok_or_else(|| std::io::Error::other("файл не извлечён"))?;
            open::that(&file)?;
            Ok::<_, std::io::Error>(file)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.status = match result {
                    Ok(_) => format!("Открыта копия из архива: изменения в ней в архив не попадут"),
                    Err(error) => format!("Не удалось открыть из архива: {error}"),
                };
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    /// Ctrl+C inside an archive: the files are extracted to a temporary
    /// folder and those copies go to the clipboard, for Papka and Explorer.
    pub(crate) fn clipboard_from_archive(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some((archive_path, items)) = one_archive(&paths) else {
            self.status = "Копировать можно файлы одного архива за раз".into();
            cx.notify();
            return;
        };
        self.archive_clipboard_gen = self.archive_clipboard_gen.wrapping_add(1);
        let generation = self.archive_clipboard_gen;
        let sequence = filemanager_core::clipboard::sequence();
        self.status = "Извлечение для буфера обмена…".into();
        let task = cx.background_spawn(async move {
            let folder = temp_folder()?;
            let files = archive::extract(&archive_path, &items, &folder)?;
            if filemanager_core::clipboard::sequence() != sequence {
                return Ok::<_, std::io::Error>(None);
            }
            filemanager_core::clipboard::write_files(&files, false)?;
            Ok(Some(files.len()))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.archive_clipboard_gen != generation { return; }
                this.status = match result {
                    Ok(Some(count)) => format!("Скопировано из архива: {count} — вставьте в папку (Ctrl+V)"),
                    Ok(None) => "Буфер обмена изменился во время извлечения — копирование из архива пропущено".into(),
                    Err(error) => format!("Не удалось скопировать из архива: {error}"),
                };
                cx.notify();
            });
        }).detach();
        cx.notify();
    }
}
