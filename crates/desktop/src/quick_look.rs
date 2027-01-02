//! Quick look on Space, as in macOS and QuickLook for Windows: a large
//! preview over the window that follows the selection. Pictures show as
//! they are, drawings by the picture inside the DWG, text by its start,
//! documents by the Windows thumbnail of their first page.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use gpui::{AppContext, Context};

use crate::Explorer;

pub(crate) struct PreparedTable {
    pub table: filemanager_core::table::Table,
    pub widths: Vec<f32>,
    pub total_width: f32,
    pub clean_rows: Vec<Vec<String>>,
}

impl std::ops::Deref for PreparedTable {
    type Target = filemanager_core::table::Table;
    fn deref(&self) -> &Self::Target {
        &self.table
    }
}

impl PreparedTable {
    pub(crate) fn new(table: filemanager_core::table::Table) -> Self {
        let columns = table.rows.iter().map(Vec::len).max().unwrap_or(0);
        let widths: Vec<f32> = (0..columns)
            .map(|column| {
                let chars = table
                    .rows
                    .iter()
                    .take(60)
                    .filter_map(|row| row.get(column))
                    .map(|cell| cell.lines().next().unwrap_or("").chars().count())
                    .max()
                    .unwrap_or(0);
                (chars.clamp(4, 40) as f32) * 7.5 + 16.
            })
            .collect();
        let total_width: f32 = widths.iter().sum::<f32>() + 40.;
        let clean_rows: Vec<Vec<String>> = table
            .rows
            .iter()
            .map(|row| {
                (0..columns)
                    .map(|col| {
                        row.get(col)
                            .map(|cell| cell.replace('\n', " "))
                            .unwrap_or_default()
                    })
                    .collect()
            })
            .collect();
        Self { table, widths, total_width, clean_rows }
    }
}

#[derive(Clone)]
pub(crate) enum QuickContent {
    Loading,
    Image(PathBuf),
    Text(Arc<crate::code_highlight::TextPreview>),
    Markdown(Arc<crate::markdown_preview::Document>),
    Word(Arc<filemanager_core::word_text::Preview>),
    Message(String),
    /// A CSV file or a sheet of a workbook.
    Table(Arc<PreparedTable>),
    /// A page of a PDF, drawn by Windows.
    Pdf { image: PathBuf, page: u32, pages: u32 },
}

impl QuickContent {
    #[cfg(test)]
    pub(crate) fn text(path: &Path, source: String) -> Self {
        Self::text_preview(path, source, false)
    }

    pub(crate) fn text_preview(path: &Path, source: String, truncated: bool) -> Self {
        Self::Text(Arc::new(crate::code_highlight::TextPreview::new(path, source, truncated)))
    }
}

pub(crate) struct QuickLook {
    pub(crate) path: PathBuf,
    pub(crate) content: QuickContent,
    pub(crate) selection: crate::preview_selection::Selection,
    pub(crate) pdf: crate::pdf_view::PdfView,
    pub(crate) markdown_raw: bool,
    pub(crate) sheet_scroll: gpui::ScrollHandle,
    /// Identity of the rendered body. A pending request changes the target
    /// path, but must not reset the outgoing document's scroll position.
    pub(crate) presentation: usize,
    /// Kept beneath the incoming body until its fade completes.
    pub(crate) previous: Option<QuickContent>,
    /// A picture or a page enlarged: 1 fits the window.
    pub(crate) zoom: f32,
    /// Where the enlarged picture's corner sits in its frame.
    pub(crate) pan: gpui::Point<f32>,
    /// The frame, as last drawn: zoom keeps the point under the cursor.
    pub(crate) frame: gpui::Bounds<gpui::Pixels>,
    /// The pointer while the picture is dragged.
    pub(crate) grab: Option<gpui::Point<gpui::Pixels>>,
    /// The only strong owner. Workers observe retirement on page change,
    /// close, or drop; reopening the same path gets a different identity.
    request: Arc<()>,
    transition: PreviewTransition,
    shell: crate::layout_motion::Tween,
    request_pending: bool,
    pending_content: Option<QuickContent>,
    closing: bool,
    pub(crate) previous_pose: (f32,gpui::Point<f32>),
}

const PREVIEW_FADE: Duration = crate::motion_policy::PREVIEW_FADE;

#[derive(Clone, Copy)]
enum PreviewTransition {
    Stable,
    FadeIn(Instant),
}

/// `sample` is the render contract: use `shell_alpha` for backdrop/card,
/// `content_alpha` for newly loaded content, and show a small loading mark
/// when `loading` is true. Keep requesting frames while `active`; remove the
/// QuickLook state when `finished` is true.
impl QuickLook {
    pub(crate) fn sample(&mut self, now: Instant, animations: bool) -> (f32, f32, bool, bool, bool) {
        let closing=self.closing();
        let (shell_alpha,shell_active)=self.shell.sample(if closing {0.}else{1.},!animations,now,crate::motion_policy::PANE_CLOSE_MS);
        let content_active=matches!(self.transition,PreviewTransition::FadeIn(at) if animations && now.saturating_duration_since(at)<crate::motion_policy::diagnostic_span(PREVIEW_FADE));
        if matches!(self.transition,PreviewTransition::FadeIn(_)) && !content_active {self.transition=PreviewTransition::Stable;}
        let active=shell_active || content_active;
        let finished=closing && !shell_active;
        let content_alpha = match self.transition {
            PreviewTransition::FadeIn(started) => if animations {
                ((now - started).as_secs_f32() / crate::motion_policy::diagnostic_span(PREVIEW_FADE).as_secs_f32()).clamp(0., 1.)
            } else { 1. },
            _ => 1.,
        };
        if !matches!(self.transition, PreviewTransition::FadeIn(_)) || content_alpha >= 1. {
            self.previous = None;
        }
        (shell_alpha, content_alpha, self.request_pending, active, finished)
    }

    pub(crate) fn closing(&self) -> bool { self.closing }
    pub(crate) fn ready(&self) -> bool { !self.request_pending && !self.closing }

    pub(super) fn stage(&mut self,content:QuickContent) {
        if image_path(&content).is_some() {self.pending_content=Some(content);self.request_pending=true;}
        else {self.present(content,Instant::now());}
    }
    fn present(&mut self,content:QuickContent,now:Instant) {
        self.previous=if matches!(self.content,QuickContent::Loading){None}else{Some(self.content.clone())};
        self.previous_pose=(self.zoom,self.pan);
        self.presentation = self.presentation.wrapping_add(1);
        if let QuickContent::Table(table) = &content {
            self.sheet_scroll.scroll_to_item(table.sheet);
        }
        self.pdf.reset_page();
        self.selection.clear();
        self.content=content;self.pending_content=None;self.request_pending=false;
        self.zoom=1.;self.pan=gpui::point(0.,0.);self.grab=None;
        self.transition=PreviewTransition::FadeIn(now);
    }
    fn begin_load(&mut self) {
        self.pdf.reset_page();
        self.selection.clear();
        self.request_pending = true;
        self.pending_content = None;
        self.next_request();
    }
}

impl QuickLook {
    pub(super) fn new(path: PathBuf, content: QuickContent) -> Self {
        let loading = matches!(&content, QuickContent::Loading);
        let transition = if loading { PreviewTransition::Stable } else { PreviewTransition::FadeIn(Instant::now()) };
        Self { path, content, selection: Default::default(), pdf:Default::default(), markdown_raw: false, sheet_scroll:Default::default(), previous: None, zoom: 1., pan: gpui::point(0., 0.), frame: gpui::Bounds::default(), grab: None,
            request: Arc::new(()), transition,
            request_pending: loading, shell:crate::layout_motion::Tween::default(), pending_content:None, closing:false,
            presentation: 0,
            previous_pose:(1.,gpui::point(0.,0.)) }
    }

    fn next_request(&mut self) {
        self.request = Arc::new(());
    }

    fn accepts(&self, request: &Weak<()>) -> bool {
        !self.closing && request.ptr_eq(&Arc::downgrade(&self.request))
    }

    /// Enlarges by `factor` around `at` (window position); 1 fits again.
    pub(crate) fn zoom_at(&mut self, factor: f32, at: gpui::Point<gpui::Pixels>) {
        let zoom = (self.zoom * factor).clamp(1., 10.);
        let cursor = gpui::point((at.x - self.frame.origin.x) / gpui::px(1.), (at.y - self.frame.origin.y) / gpui::px(1.));
        // The picture point under the cursor stays under it.
        let scale = zoom / self.zoom;
        self.pan = gpui::point(cursor.x - (cursor.x - self.pan.x) * scale, cursor.y - (cursor.y - self.pan.y) * scale);
        self.zoom = zoom;
        self.clamp_pan();
    }

    pub(crate) fn drag_to(&mut self, at: gpui::Point<gpui::Pixels>) {
        let Some(from) = self.grab.replace(at) else { return };
        self.pan = gpui::point(self.pan.x + (at.x - from.x) / gpui::px(1.), self.pan.y + (at.y - from.y) / gpui::px(1.));
        self.clamp_pan();
    }

    /// The enlarged picture never leaves a gap at the frame's edges.
    fn clamp_pan(&mut self) {
        if self.zoom <= 1. { self.zoom = 1.; self.pan = gpui::point(0., 0.); return; }
        let (w, h) = (self.frame.size.width / gpui::px(1.), self.frame.size.height / gpui::px(1.));
        self.pan = gpui::point(self.pan.x.clamp(w - w * self.zoom, 0.), self.pan.y.clamp(h - h * self.zoom, 0.));
    }

    pub(crate) fn zoomable(&self) -> bool {
        matches!(self.content, QuickContent::Image(_) | QuickContent::Pdf { .. })
    }
}

const TEXT_LIMIT: usize = 64 * 1024;
/// Cells of a table shown at most.
const TABLE_ROWS: usize = 200;
const TABLE_COLUMNS: usize = 30;
/// Width a PDF page is drawn at, in pixels.
const PDF_WIDTH: u32 = 1400;

/// Page `page` of a PDF as a PNG file in the thumbnail cache.
fn pdf_page(path: &Path, page: u32, current: &dyn Fn() -> bool) -> QuickContent {
    match filemanager_core::pdf::render_page(path, page, PDF_WIDTH) {
        _ if !current() => QuickContent::Loading, // retired during the native render
        Ok((pages, png)) => {
            let page = page.min(pages.saturating_sub(1));
            match filemanager_core::thumbnail::cache_pdf_page(page, &png) {
                Ok(image) => QuickContent::Pdf { image, page, pages },
                Err(error) => QuickContent::Message(format!("Страницу не удалось сохранить: {error}")),
            }
        }
        // Without the Windows PDF engine: the first page from the thumbnail.
        Err(_) => document_thumbnail(path, current),
    }
}

fn document_thumbnail(path: &Path, current: &dyn Fn() -> bool) -> QuickContent {
    std::env::current_exe()
        .and_then(|exe| filemanager_core::preview_host::isolated_thumbnail_while(&exe, path, filemanager_core::thumbnail::MAX_EDGE, current))
        .map(QuickContent::Image)
        .unwrap_or_else(|_| QuickContent::Message("Для этого файла Windows не дала картинку. «Подробный предпросмотр» откроет его целиком.".into()))
}

pub(super) fn table(path: &Path, sheet: usize) -> QuickContent {
    match filemanager_core::table::read(path, sheet, TABLE_ROWS, TABLE_COLUMNS) {
        // Only a standalone empty table can dispense with the sheet rail.
        Ok(table) if table.rows.is_empty() && table.sheets.len() < 2 => QuickContent::Message("Лист пуст".into()),
        Ok(table) => QuickContent::Table(Arc::new(PreparedTable::new(table))),
        Err(error) => QuickContent::Message(format!("Таблицу прочитать не удалось: {error}")),
    }
}

fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn is_picture(path: &Path) -> bool {
    matches!(extension(path).as_str(), "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp")
}

/// Documents that have a preview window too.
pub(crate) fn is_document(path: &Path) -> bool {
    matches!(extension(path).as_str(), "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "rtf" | "odt" | "ods" | "odp")
}

/// Text when the start of the file reads as text, else `None`.
fn read_text(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(TEXT_LIMIT as u64).read_to_end(&mut bytes).ok()?;
    if let Err(e) = std::str::from_utf8(&bytes) {
        if bytes.len() == TEXT_LIMIT as usize && e.error_len().is_none() { bytes.truncate(e.valid_up_to()); }
    }
    if let Some(text) = filemanager_core::search::legacy_preview(path,&bytes) { return Some(text); }
    if bytes.contains(&0) { return None; }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let odd = text.chars().filter(|c| *c == '\u{FFFD}' || (c.is_control() && !c.is_whitespace())).count();
    (odd * 50 <= text.chars().count().max(1)).then_some(text)
}

fn load(path: &Path, current: &dyn Fn() -> bool) -> QuickContent {
    // This runs on the background executor. Do not pass an empty document
    // to a decoder or present an inaccessible folder as having zero items.
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) => return QuickContent::Message(match error.kind() {
            std::io::ErrorKind::NotFound => "Объект больше не найден. Обновите список клавишей F5.",
            std::io::ErrorKind::PermissionDenied => "Нет доступа для просмотра.",
            _ => "Не удалось прочитать сведения об объекте.",
        }.into()),
    };
    if !current() { return QuickContent::Loading; }
    if metadata.is_dir() {
        let count = std::fs::read_dir(path).and_then(|mut rows|
            rows.try_fold(0usize, |n, row| {
                if !current() { return Err(std::io::ErrorKind::Interrupted.into()); }
                row.map(|_| n + 1)
            }));
        return QuickContent::Message(match count {
            Ok(0) => "Папка пуста".into(),
            Ok(n) => format!("Элементов в папке — {n}"),
            Err(_) => "Не удалось прочитать содержимое папки.".into(),
        });
    }
    if metadata.is_file() && metadata.len() == 0 {
        return QuickContent::Message("Файл пуст".into());
    }
    if extension(path) == "dwg" {
        return match filemanager_core::thumbnail::thumbnail(path, filemanager_core::thumbnail::MAX_EDGE) {
            Ok(png) => QuickContent::Image(png),
            Err(_) => QuickContent::Message("Встроенное изображение недоступно. Откройте чертёж в CAD-программе.".into()),
        };
    }
    if filemanager_core::table::is_table(path) {
        return table(path, 0);
    }
    if extension(path) == "pdf" {
        return pdf_page(path, 0, current);
    }
    if filemanager_core::word_text::supports(path) {
        return match filemanager_core::word_text::read(path) {
            Ok(preview) => QuickContent::Word(Arc::new(preview)),
            Err(error) => QuickContent::Message(format!("Текст документа прочитать не удалось: {error}. «Подробный предпросмотр» использует обработчик Windows.")),
        };
    }
    if is_document(path) || matches!(extension(path).as_str(), "tif" | "tiff" | "heic" | "psd" | "svg" | "mp4" | "mov" | "avi" | "mkv") {
        return document_thumbnail(path, current);
    }
    match read_text(path) {
        Some(text) if crate::markdown_preview::supports(path) => {
            QuickContent::Markdown(Arc::new(crate::markdown_preview::Document::parse(
                text, metadata.len() > TEXT_LIMIT as u64)))
        }
        Some(text) => QuickContent::text_preview(path, text, metadata.len() > TEXT_LIMIT as u64),
        None => QuickContent::Message("Быстрый просмотр для этого типа файлов недоступен.".into()),
    }
}

fn image_path(content:&QuickContent)->Option<&PathBuf> {
    match content {QuickContent::Image(path)=>Some(path),QuickContent::Pdf{image,..}=>Some(image),_=>None}
}

impl Explorer {
    /// Use the same async asset/cache as `img`: a path alone is not a ready picture.
    pub(crate) fn prepare_quick_look(&mut self,window:&mut gpui::Window,cx:&mut Context<Self>) {
        let Some(look)=self.quick_look.as_mut().filter(|look|!look.closing()) else{return};
        let Some(path)=look.pending_content.as_ref().and_then(image_path) else{return};
        let resource=gpui::Resource::Path(path.clone().into());
        let Some(result)=window.use_asset::<gpui::ImgResourceLoader>(&resource,cx) else{return};
        let content=match result {
            Ok(_)=>look.pending_content.take().unwrap(),
            Err(_)=>QuickContent::Message("Изображение прочитать не удалось: файл повреждён или недоступен.".into()),
        };
        look.present(content,Instant::now());
    }

    pub(crate) fn prepare_pdf_text(&mut self, cx:&mut Context<Self>) {
        let Some(look)=self.quick_look.as_mut() else {return};
        if look.closing || look.request_pending || !look.pdf.expanded || look.pdf.started {return}
        let QuickContent::Pdf{page,..}=look.content else{return};
        look.pdf.started=true;
        let path=look.path.clone();
        let request=Arc::downgrade(&look.request);
        let worker=request.clone();
        let task=cx.background_spawn(async move {
            let exe=std::env::current_exe().ok()?;
            filemanager_core::preview_host::pdf_text_while(&exe,&path,page,|| worker.strong_count()!=0).map(Arc::new)
        });
        cx.spawn(async move |weak,cx|{
            let layer=task.await;
            let _=weak.update(cx,|ui,cx|{
                if let Some(look)=ui.quick_look.as_mut().filter(|l|l.accepts(&request)) {
                    look.pdf.page=layer;
                    look.pdf.finished=true;
                    cx.notify();
                }
            });
        }).detach();
    }

    pub(crate) fn expand_pdf(&mut self,path:&Path,cx:&mut Context<Self>) {
        if self.quick_look_target()!=Some(path) {return;}
        if self.quick_look.as_ref().is_none_or(|look| look.closing() || look.path != path) {
            self.show_quick_look(path.to_owned(),cx);
            return;
        }
        if let Some(look)=self.quick_look.as_mut().filter(|l|l.path==path) {
            look.pdf.expanded=!look.pdf.expanded;
            look.pdf.release();
            cx.notify();
        }
    }

    fn quick_look_target(&self) -> Option<&Path> {
        if self.search.active { return self.search.current_hit().map(|hit| hit.path.as_path()); }
        self.selected.as_deref()
    }

    pub(super) fn current_preview_path(&self) -> Option<&Path> {
        let look = self.quick_look.as_ref()?;
        if look.closing() || self.quick_look_target() != Some(&look.path) { return None; }
        Some(&look.path)
    }

    /// A button from the previous frame can still be clicked after the
    /// cursor, query or preview has changed. Never launch its old target.
    pub(super) fn take_current_preview(&mut self, expected: &Path, cx: &mut Context<Self>) -> bool {
        if self.current_preview_path() != Some(expected) { return false; }
        self.quick_look = None;
        cx.notify();
        true
    }

    /// Space: open the quick look for the selection, or close it.
    pub(crate) fn toggle_quick_look(&mut self, cx: &mut Context<Self>) {
        if self.quick_look.as_ref().is_some_and(|look|!look.closing()) { self.close_quick_look(cx); return; }
        if let Some(path) = self.quick_look_target() { self.show_quick_look(path.to_owned(), cx); }
    }

    /// Starts the closing fade. The renderer removes the state when
    /// `QuickLook::sample` reports `finished`.
    pub(crate) fn close_quick_look(&mut self, cx: &mut Context<Self>) {
        if let Some(look) = self.quick_look.as_mut() {
            if look.closing() { return; }
            look.next_request(); // invalidate any load still in flight
            look.closing = true;
            look.pending_content = None;
            look.request_pending = false;
            cx.notify();
        }
    }

    /// Keeps the quick look on the selected file as the selection moves.
    pub(crate) fn follow_quick_look(&mut self, cx: &mut Context<Self>) {
        let Some(look) = &self.quick_look else { return };
        if look.closing() { return; }
        match self.quick_look_target() {
            Some(path) if path != look.path => self.show_quick_look(path.to_owned(), cx),
            Some(_) => {}
            None => self.close_quick_look(cx),
        }
    }

    /// A PDF owns its page keys even at the ends, while waiting for a
    /// replacement page, or when Windows supplied only a single thumbnail.
    pub(crate) fn quick_look_owns_pages(&self) -> bool {
        self.quick_look.as_ref().is_some_and(|look|
            look.path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("pdf")))
    }

    /// PageDown / PageUp and the arrows under a PDF: another page.
    pub(crate) fn quick_look_page(&mut self, delta: i64, cx: &mut Context<Self>) {
        let Some(look) = &self.quick_look else { return };
        if look.closing() || look.request_pending { return; }
        let QuickContent::Pdf { page, pages, .. } = look.content else { return };
        let next = (page as i64 + delta).clamp(0, pages.saturating_sub(1) as i64) as u32;
        if next == page { return; }
        let path = look.path.clone();
        self.reload_quick_look(path, move |path, current| pdf_page(path, next, current), cx);
    }

    /// A click on a sheet name under a table.
    pub(crate) fn quick_look_sheet(&mut self, sheet: usize, cx: &mut Context<Self>) {
        let Some(look) = self.quick_look.as_ref().filter(|look| !look.closing() && !look.request_pending) else { return };
        let QuickContent::Table(book) = &look.content else { return; };
        if sheet == book.sheet || sheet >= book.sheets.len() { return; }
        let path = look.path.clone();
        self.reload_quick_look(path, move |path, _| table(path, sheet), cx);
    }

    /// Loads other content for the shown file, keeping the old one meanwhile.
    fn reload_quick_look(&mut self, path: PathBuf, load: impl FnOnce(&Path, &dyn Fn() -> bool) -> QuickContent + Send + 'static, cx: &mut Context<Self>) {
        let Some(look) = self.quick_look.as_mut() else { return };
        look.begin_load();
        let request = Arc::downgrade(&look.request);
        let worker = request.clone();
        let task = cx.background_spawn(async move {
            let current = || worker.strong_count() != 0;
            current().then(|| load(&path, &current))
        });
        cx.spawn(async move |this, cx| {
            let Some(content) = task.await else { return };
            let _ = this.update(cx, |this, cx| {
                if let Some(look) = this.quick_look.as_mut().filter(|look| look.accepts(&request)) {
                    look.stage(content);
                    cx.notify();
                }
            });
        }).detach();
    }

    fn show_quick_look(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        // Keep the visible pose and crossfade until the replacement is ready.
        if let Some(look) = self.quick_look.as_mut() {
            look.path = path.clone();
            look.closing = false;
        } else {
            self.quick_look = Some(QuickLook::new(path.clone(), QuickContent::Loading));
        }
        // Choose the frame before the first paint. Page changes use reload_quick_look
        // directly, retaining a manual collapse until the next document opens.
        let look = self.quick_look.as_mut().unwrap();
        look.pdf.expanded = extension(&path) == "pdf";
        if is_picture(&path) {
            look.begin_load();
            look.stage(QuickContent::Image(path));
        } else {
            self.reload_quick_look(path, load, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]mod motion_tests {
    use super::*;
    #[test]
    fn outgoing_text_keeps_its_parsed_document() {
        let mut look = QuickLook::new("one.py".into(), QuickContent::text(Path::new("one.py"), "@проверка".into()));
        let QuickContent::Text(first) = look.content.clone() else { panic!() };
        look.path = "two.json".into();
        look.begin_load();
        look.stage(QuickContent::text(&look.path, "{}".into()));
        let Some(QuickContent::Text(old)) = &look.previous else { panic!() };
        assert!(Arc::ptr_eq(old,&first));
        assert_eq!(old.language, Some("Python"));
        assert_eq!(old.styles().len(), 1);
        assert!(matches!(&look.content,QuickContent::Text(new) if new.language == Some("JSON")));
    }

    #[test]fn close_continues_from_visible_shell_and_disabled_motion_finishes(){
        let mut look=QuickLook::new(PathBuf::from("a.txt"),QuickContent::text(Path::new("file.txt"),"a".into()));let now=Instant::now();
        assert_eq!(look.sample(now,true).0,0.);
        let mid=now+Duration::from_millis(50);let before=look.sample(mid,true).0;
        look.closing=true;assert_eq!(look.sample(mid,true).0,before);
        let end=look.sample(mid+Duration::from_millis(150),true);assert_eq!(end.0,0.);assert!(end.4);
        assert!(look.sample(mid,false).4);
    }
    #[test]fn image_loading_keeps_visible_content_and_pose_until_ready(){
        let mut look=QuickLook::new(PathBuf::from("a.txt"),QuickContent::text(Path::new("file.txt"),"old".into()));
        look.zoom=2.;look.pan=gpui::point(-40.,-30.);let now=Instant::now();
        look.begin_load();look.stage(QuickContent::Image(PathBuf::from("large.png")));
        assert!(matches!(&look.content,QuickContent::Text(t) if t.text=="old"));assert!(look.request_pending);
        assert_eq!(look.zoom,2.);assert_eq!(look.pan,gpui::point(-40.,-30.));
        let ready=look.pending_content.take().unwrap();look.present(ready,now);
        assert_eq!(look.previous_pose,(2.,gpui::point(-40.,-30.)));assert_eq!(look.zoom,1.);assert!(!look.request_pending);
        look.sample(now+PREVIEW_FADE,true);assert!(look.previous.is_none());
    }
    #[test]fn closing_does_not_interrupt_incoming_crossfade(){
        let mut look=QuickLook::new(PathBuf::from("a.txt"),QuickContent::text(Path::new("file.txt"),"old".into()));let now=Instant::now();
        look.present(QuickContent::text(Path::new("file.txt"),"new".into()),now);let mid=now+PREVIEW_FADE/2;
        let before=look.sample(mid,true).1;look.closing=true;
        assert_eq!(look.sample(mid,true).1,before);assert!(look.previous.is_some());
        look.closing=false;assert!(!look.sample(mid,true).4);
    }
    #[test]
    fn switching_a_b_a_retires_old_workers_even_for_the_same_path() {
        let mut look = QuickLook::new("a.pdf".into(), QuickContent::Loading);
        let first = Arc::downgrade(&look.request);
        assert!(look.accepts(&first));
        look.path = "b.txt".into();
        look.begin_load();
        let middle = Arc::downgrade(&look.request);
        look.path = "a.pdf".into();
        look.begin_load();
        let latest = Arc::downgrade(&look.request);
        assert!(!look.accepts(&first) && !look.accepts(&middle));
        assert_eq!((first.strong_count(), middle.strong_count()), (0, 0));
        assert!(look.accepts(&latest));
        look.next_request(); // close
        assert_eq!(latest.strong_count(), 0);
        let last = Arc::downgrade(&look.request);
        drop(look);
        assert_eq!(last.strong_count(), 0);
    }

    #[test]fn previous_content_survives_incoming_fade_and_request_ids_are_unique(){
        let mut a=QuickLook::new(PathBuf::from("a.txt"),QuickContent::text(Path::new("file.txt"),"a".into()));
        let b=QuickLook::new(PathBuf::from("a.txt"),QuickContent::Loading);assert!(!a.accepts(&Arc::downgrade(&b.request)));
        let now=Instant::now();a.previous=Some(QuickContent::text(Path::new("file.txt"),"old".into()));a.transition=PreviewTransition::FadeIn(now);
        assert_eq!(a.sample(now,true).1,0.);assert!(a.previous.is_some());
        assert_eq!(a.sample(now+PREVIEW_FADE,true).1,1.);assert!(a.previous.is_none());
    }
}
