use crate::*;

/// What the details panel shows for the selected item. All of it is read
/// off the UI thread; `request` tells a late answer from the current one.
#[derive(Default)]
pub(crate) struct InspectorState {
    pub(crate) path: Option<PathBuf>,
    pub(crate) request: u64,
    pub(crate) loading: bool,
    pub(crate) dirty: bool,
    pub(crate) selection: crate::preview_selection::Selection,
    pub(crate) preview: Option<(String, String)>,
    /// Shell thumbnail (PNG in the cache) for the selected file, if any.
    pub(crate) thumbnail: Option<PathBuf>,
    pub(crate) thumbnail_ready: bool,
    pub(crate) thumbnail_failed: bool,
    pub(crate) details_busy: bool,
    pub(crate) thumbnail_busy: bool,
    thumbnail_owner: Arc<()>,
    pub(crate) details_visible: bool,
    pub(crate) show_changes: bool,
    pub(crate) include_hidden: bool,
    pub(crate) folder: Option<FolderBrief>,
    /// Other files that are versions of the selected document, newest first.
    pub(crate) version_source: std::sync::Weak<browser::Listing>,
    version_busy: bool,
    pub(crate) versions: Vec<filemanager_core::versions::Member>,
}

/// The folder preview samples only immediate local children. A sample
/// never supplies a recursive size or claims to cover a larger folder.
pub(crate) struct FolderBrief {
    pub files: usize,
    pub folders: usize,
    pub truncated: bool,
    pub latest: Vec<browser::Entry>,
    pub types: String,
}

pub(crate) fn file_types(counts: HashMap<String,usize>) -> String {
    let mut counts: Vec<_> = counts.into_iter().collect();
    counts.sort_unstable_by(|a,b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let rest: usize = counts.iter().skip(3).map(|(_,n)| n).sum();
    let mut labels: Vec<_> = counts.into_iter().take(3).map(|(ext,n)| {
        let ext = if ext.is_empty() { "без расширения".into() } else { ext.to_uppercase() };
        format!("{ext} × {n}")
    }).collect();
    if rest > 0 { labels.push(format!("ещё {rest}")); }
    labels.join(" · ")
}

impl FolderBrief {
    pub fn repeats_total(&self, size: &filemanager_core::folder_size::FolderSize) -> bool {
        size.complete && !self.truncated && self.files as u64 == size.files && self.folders as u64 == size.folders
    }

    pub fn from_listing(listing: browser::Listing, show_hidden: bool) -> Self {
        let mut folders = 0;
        let mut types = HashMap::new();
        let mut files = Vec::new();
        for e in listing.entries {
            if e.hidden && !show_hidden { continue; }
            if e.is_directory { folders += 1; continue; }
            *types.entry(e.extension().unwrap_or_default()).or_insert(0) += 1;
            files.push(e);
        }
        let total = files.len();
        files.retain(|e| e.modified.is_some() && !e.is_symlink);
        files.sort_by_key(|e| std::cmp::Reverse(e.modified));
        files.truncate(3);
        Self { files: total, folders, truncated: listing.truncated, latest: files, types: file_types(types) }
    }
}

impl InspectorState {
    /// Reset only for a new selection or an explicit refresh. A retired
    /// metadata worker must not invalidate another worker's current picture.
    pub(crate) fn refresh_selection(&mut self,selected:Option<PathBuf>)->bool {
        if self.path==selected && (!self.dirty || self.loading) {return false;}
        // Cancel the old Shell helper, but keep the slot until it exits.
        if Arc::weak_count(&self.thumbnail_owner) != 0 {
            self.thumbnail_owner = Arc::new(());
        }
        self.dirty=false;
        self.request=self.request.wrapping_add(1);
        self.path=selected;
        self.selection.clear();
        self.preview=None;self.thumbnail=None;
        self.thumbnail_ready=false;self.thumbnail_failed=false;
        self.folder=None;self.versions.clear();self.version_source=Default::default();
        self.loading=self.path.is_some();
        true
    }

    pub(crate) fn next_details_request(&mut self)->Option<(u64,PathBuf)> {
        if self.details_busy {return None;}
        let path=self.path.clone()?;
        self.details_busy=true;
        Some((self.request,path))
    }
}

#[cfg(test)]
mod state_tests {
    use super::*;
    #[test]
    fn folder_brief_is_bounded_and_respects_hidden_files() {
        let entry = |name: &str, n: u64| browser::Entry {
            path: name.into(), name: name.into(), hidden: n == 9, is_directory: n == 0,
            size: n, modified: Some(std::time::UNIX_EPOCH + Duration::from_secs(n)),
            is_symlink: false, origin: None,
        };
        let brief = FolderBrief::from_listing(browser::Listing { truncated: true,
            entries: vec![entry("child",0),entry("a.dwg",1),entry("b.DWG",3),entry("c.pdf",4),
                          entry("d.xlsx",2),entry("secret.xlsx",9)] }, false);
        assert_eq!((brief.files,brief.folders), (4,1));
        assert!(brief.truncated);
        assert_eq!(brief.types,"DWG × 2 · PDF × 1 · XLSX × 1");
        assert_eq!(brief.latest.iter().map(|e|e.name.as_str()).collect::<Vec<_>>(), ["c.pdf","b.DWG","d.xlsx"]);
    }

    #[test]
    fn only_matching_complete_totals_are_redundant() {
        use filemanager_core::folder_size::FolderSize;
        let mut brief = FolderBrief { files: 4, folders: 1, truncated: false,
            latest: Vec::new(), types: String::new() };
        let size = FolderSize { files: 4, folders: 1, bytes: 8, complete: true };
        assert!(brief.repeats_total(&size));
        assert!(!brief.repeats_total(&FolderSize { files: 6, ..size }));
        assert!(!brief.repeats_total(&FolderSize { complete: false, ..size }));
        brief.truncated = true;
        assert!(!brief.repeats_total(&size));
    }

    #[test]
    fn retiring_an_inspector_thumbnail_cancels_it_without_releasing_its_slot_early() {
        let mut state = InspectorState::default();
        let a = Some(PathBuf::from("a.pdf"));
        state.refresh_selection(a.clone());
        state.thumbnail_busy = true;
        let worker = Arc::downgrade(&state.thumbnail_owner);
        assert!(!state.refresh_selection(a.clone()));
        assert_eq!(worker.strong_count(), 1);
        state.refresh_selection(Some(PathBuf::from("b.txt")));
        state.refresh_selection(a);
        assert_eq!(worker.strong_count(), 0);
        assert!(state.thumbnail_busy);
    }

    #[test]
    fn retired_metadata_worker_keeps_current_thumbnail_and_generation(){
        let mut state=InspectorState::default();
        state.refresh_selection(Some(PathBuf::from("a.pdf")));
        let (old,_) = state.next_details_request().unwrap();
        state.refresh_selection(Some(PathBuf::from("b.pdf")));
        assert!(state.next_details_request().is_none());
        state.thumbnail=Some(PathBuf::from("b.png"));state.thumbnail_ready=true;
        let current=state.request;
        assert_ne!(old,current);
        // The old task frees its worker slot; scheduling B is not a refresh.
        state.details_busy=false;
        assert_eq!(state.next_details_request(),Some((current,PathBuf::from("b.pdf"))));
        assert_eq!(state.thumbnail,Some(PathBuf::from("b.png")));
        assert!(state.thumbnail_ready);
        assert!(!state.refresh_selection(Some(PathBuf::from("b.pdf"))));
    }
    #[test]
    fn explicit_refresh_invalidates_thumbnail_and_deselection_stops_pending_details(){
        let mut state=InspectorState::default();
        state.refresh_selection(Some(PathBuf::from("b.pdf")));
        let before=state.request;
        state.loading=false;state.dirty=true;state.thumbnail=Some(PathBuf::from("b.png"));
        assert!(state.refresh_selection(Some(PathBuf::from("b.pdf"))));
        assert_ne!(before,state.request);assert!(state.thumbnail.is_none());
        assert!(state.refresh_selection(None));
        assert!(!state.loading);assert!(state.next_details_request().is_none());
    }
}

impl Explorer {
    pub(crate) fn load_selected_thumbnail(&mut self, cx: &mut Context<Self>) {
        if !self.inspector.details_visible || self.inspector.path != self.selected || self.inspector.thumbnail_busy || self.inspector.thumbnail.is_some() || self.inspector.thumbnail_failed {
            return;
        }
        let Some(path) = self.selected.clone().filter(|p| wants_shell_thumbnail(p) && !filemanager_core::archive::is_inside(p)) else {
            return;
        };
        let request = self.inspector.request;
        self.inspector.thumbnail_busy = true;
        let worker = Arc::downgrade(&self.inspector.thumbnail_owner);
        let selected = path.clone();
        let task = cx.background_spawn(async move {
            std::env::current_exe().and_then(|exe| {
                filemanager_core::preview_host::isolated_thumbnail_while(
                    &exe, &path, 320, || worker.strong_count() != 0,
                )
            })
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.inspector.thumbnail_busy = false;
                if this.inspector.request != request || this.selected.as_ref() != Some(&selected) {
                    this.load_selected_thumbnail(cx);
                    return;
                }
                this.inspector.thumbnail_failed = result.is_err();
                this.inspector.thumbnail = result.ok();
                this.inspector.thumbnail_ready = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// Start the entrance only when GPUI has decoded the thumbnail, not when
    /// the Shell helper merely returned a cache path.
    pub(crate) fn prepare_inspector_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.show_inspector || self.operation_review || self.marked.len() > 1
            || self.inspector.path != self.selected || self.inspector.thumbnail_ready
            || self.inspector.thumbnail_failed { return; }
        let Some(path) = self.inspector.thumbnail.clone() else { return; };
        let resource = gpui::Resource::Path(path.into());
        let Some(result) = window.use_asset::<gpui::ImgResourceLoader>(&resource,cx) else { return; };
        if result.is_ok() {
            self.inspector.thumbnail_ready = true;
            if let Some(selected) = &self.selected {
                self.motion.picture_arrived(format!("inspector:{}", selected.display()));
                if crate::theme::animations() { self.motion.late_frame.set(true); }
            }
        } else {
            self.inspector.thumbnail = None;
            self.inspector.thumbnail_failed = true;
        }
    }

    pub(crate) fn open_document_preview(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.preview_launch_busy {
            return;
        }
        self.document_preview.take();
        self.preview_launch_busy = true;
        self.preview_launch_generation = self.preview_launch_generation.wrapping_add(1);
        let generation = self.preview_launch_generation;
        self.status = "Открывается предпросмотр документа…".into();
        let task = cx.background_spawn(async move {
            std::env::current_exe().and_then(|exe| {
                filemanager_core::preview_host::PreviewProcess::document(&exe, &path)
            })
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.preview_launch_busy = false;
                if this.preview_launch_generation != generation {
                    return;
                }
                match result {
                    Ok(child) => {
                        this.document_preview = Some(child);
                        this.status =
                            "Предпросмотр открыт в отдельном окне. Его можно закрыть здесь.".into();
                        this.watch_document_preview(generation, cx);
                    }
                    Err(error) => this.status = format!("Предпросмотр недоступен: {error}"),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    /// Notices when the user closes the preview window themselves (or the
    /// handler fails), so the panel stops offering "close" for a dead window.
    fn watch_document_preview(&mut self, generation: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                let keep_watching = weak
                    .update(cx, |this, cx| {
                        if this.preview_launch_generation != generation {
                            return false;
                        }
                        let Some(preview) = this.document_preview.as_mut() else {
                            return false;
                        };
                        match preview.exited() {
                            Ok(None) => true,
                            Ok(Some(status)) => {
                                this.document_preview = None;
                                this.status = if status.success() {
                                    "Окно предпросмотра закрыто".into()
                                } else {
                                    "Предпросмотр завершился с ошибкой обработчика; файл можно открыть обычной командой".into()
                                };
                                cx.notify();
                                false
                            }
                            Err(error) => {
                                this.document_preview = None;
                                this.status = format!("Состояние предпросмотра неизвестно: {error}");
                                cx.notify();
                                false
                            }
                        }
                    })
                    .unwrap_or(false);
                if !keep_watching {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn close_document_preview(&mut self, cx: &mut Context<Self>) {
        self.preview_launch_generation = self.preview_launch_generation.wrapping_add(1);
        self.document_preview.take();
        self.status = "Предпросмотр закрыт".into();
        cx.notify();
    }
}

// Track the listing separately: sibling changes must not reload a preview or
// clear selected text. Retire a stale result even when the path is unchanged.
impl Explorer {
    pub(crate) fn refresh_version_list(&mut self, cx: &mut Context<Self>) {
        if !self.inspector.details_visible || self.inspector.loading { return; }
        let Some(path) = self.selected.clone() else { return };
        let Some(list) = path.parent().and_then(|p|self.dirs.cache.get(p)).cloned() else {
            self.inspector.versions.clear();
            self.inspector.version_source = Default::default();
            return;
        };
        let source = Arc::downgrade(&list);
        if source.ptr_eq(&self.inspector.version_source) { return; }
        self.inspector.versions.clear();
        if self.inspector.version_busy { return; }
        self.inspector.version_source = source.clone();
        if list.truncated || matches!(self.inspector.preview.as_ref().map(|v| v.0.as_str()),
            None | Some("folder" | "archive" | "Файл недоступен")) { return; }
        self.inspector.version_busy = true;
        let request = self.inspector.request;
        let selected = path.clone();
        let task = cx.background_spawn(async move {
            filemanager_core::versions::listed_family(&path,&list)
        });
        cx.spawn(async move |weak,cx| {
            let versions = task.await;
            let _ = weak.update(cx, |this,cx| {
                this.inspector.version_busy = false;
                if this.inspector.request == request && this.inspector.version_source.ptr_eq(&source)
                    && this.selected.as_ref() == Some(&selected)
                    && selected.parent().and_then(|p| this.dirs.cache.get(p))
                        .is_some_and(|current| source.ptr_eq(&Arc::downgrade(current))) {
                    this.inspector.versions = versions;
                }
                cx.notify();
            });
        }).detach();
    }
}
