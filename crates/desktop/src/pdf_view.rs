//! Paint and hit-test the same normalized PDF glyphs on the fitted page.
use filemanager_core::pdf_text::{Glyph, Page};
use gpui::{Bounds, IntoElement, Pixels, Point, Styled, canvas, point, px, size};
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct PdfView {
    pub expanded: bool,
    pub started: bool,
    pub finished: bool,
    pub page: Option<Arc<Page>>,
    anchor: Option<usize>,
    head: usize,
    dragging: bool,
}

fn fitted(frame: Bounds<Pixels>, zoom: f32, pan: Point<f32>, aspect: f32) -> Bounds<Pixels> {
    if !aspect.is_finite() || aspect <= 0. {
        return Bounds::default();
    }
    let available = frame.size.map(|p| p * zoom);
    let w = available.width.min(available.height * aspect);
    let h = w / aspect;
    Bounds::new(
        frame.origin
            + point(
                px(pan.x) + (available.width - w) * 0.5,
                px(pan.y) + (available.height - h) * 0.5,
            ),
        size(w, h),
    )
}

fn bounds(page: Bounds<Pixels>, glyph: &Glyph) -> Bounds<Pixels> {
    let [l, t, r, b] = glyph.rect;
    let (w, h) = (page.size.width, page.size.height);
    Bounds::new(
        page.origin + point(w * l, h * t),
        size(w * (r - l), h * (b - t)),
    )
}

impl PdfView {
    pub fn reset_page(&mut self) {
        *self = Self {
            expanded: self.expanded,
            ..Default::default()
        };
    }
    pub fn hint(&self) -> &'static str {
        if !self.finished {
            "Загрузка текста страницы…"
        } else if self.page.is_none() {
            "Текст недоступен · Колесо — масштаб"
        } else {
            "Выделите текст · Ctrl+C — копировать · Колесо — масштаб · Alt с мышью — перемещение"
        }
    }
    fn range(&self) -> Option<std::ops::RangeInclusive<usize>> {
        let a = self.anchor?;
        let end = a.max(self.head);
        (end < self.page.as_ref()?.glyphs.len()).then_some(a.min(self.head)..=end)
    }
    pub fn selected(&self) -> Option<String> {
        let page = self.page.as_ref()?;
        let range = self.range()?;
        page.text
            .get(page.glyphs.get(*range.start())?.start..page.glyphs.get(*range.end())?.end)
            .map(str::to_owned)
    }
    pub fn all(&mut self) -> bool {
        let Some(last) = self
            .page
            .as_ref()
            .and_then(|p| p.glyphs.len().checked_sub(1))
        else {
            return false;
        };
        self.anchor = Some(0);
        self.head = last;
        self.dragging = false;
        true
    }
    pub fn release(&mut self) {
        self.dragging = false;
    }
    pub fn pointer(
        &mut self,
        frame: Bounds<Pixels>,
        zoom: f32,
        pan: Point<f32>,
        at: Point<Pixels>,
        down: bool,
    ) -> bool {
        if !self.expanded || (!down && !self.dragging) {
            return false;
        }
        let Some(page) = &self.page else { return false };
        let area = fitted(frame, zoom, pan, page.aspect);
        if down {
            self.anchor = None;
            self.dragging = false;
        }
        let hit = page
            .glyphs
            .iter()
            .enumerate()
            .filter_map(|(i, g)| {
                let b = bounds(area, g);
                if down && !b.contains(&at) {
                    return None;
                }
                let dx = (at.x - b.center().x) / px(1.);
                let dy = (at.y - at.y.clamp(b.top(), b.bottom())) / px(1.);
                Some((i, dx * dx + dy * dy * 16.))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let Some((index, _)) = hit else { return false };
        if down {
            self.anchor = Some(index);
            self.dragging = true;
        }
        self.head = index;
        true
    }
    pub fn overlay(&self, zoom: f32, pan: Point<f32>) -> impl IntoElement + use<> {
        let page = self.page.clone();
        let range = self.range();
        canvas(
            |_, _, _| (),
            move |frame, _, window, _| {
                let (Some(page), Some(range)) = (page, range) else {
                    return;
                };
                let area = fitted(frame, zoom, pan, page.aspect);
                let color = crate::theme::accent_alpha(0x66);
                for glyph in &page.glyphs[range] {
                    let b = bounds(area, glyph);
                    if frame.intersects(&b) {
                        window.paint_quad(gpui::fill(b, color));
                    }
                }
            },
        )
        .absolute()
        .inset_0()
    }
}

#[test]
fn zoom_and_pan_share_the_selection_transform() {
    let mut view = PdfView {
        expanded: true,
        page: Some(Arc::new(Page {
            aspect: 0.5,
            text: "Я А".into(),
            glyphs: vec![
                Glyph {
                    rect: [0.1, 0.2, 0.2, 0.3],
                    start: 0,
                    end: 2,
                },
                Glyph {
                    rect: [0.3, 0.2, 0.4, 0.3],
                    start: 3,
                    end: 5,
                },
            ],
        })),
        ..Default::default()
    };
    let frame = Bounds::new(point(px(10.), px(20.)), size(px(400.), px(400.)));
    let pan = point(-100., -80.);
    assert!(view.pointer(frame, 2., pan, point(px(250.), px(140.)), true));
    assert!(view.pointer(frame, 2., pan, point(px(170.), px(140.)), false));
    assert_eq!(view.selected().as_deref(), Some("Я А"));
    view.reset_page();
    assert!(view.expanded && view.selected().is_none());
}

#[test]
fn stale_selection_does_not_index_a_replacement_page() {
    let view = PdfView {
        page: Some(Arc::new(Page {
            aspect: 1.,
            text: "x".into(),
            glyphs: vec![Glyph {
                rect: [0., 0., 1., 1.],
                start: 0,
                end: 1,
            }],
        })),
        anchor: Some(4),
        head: 6,
        ..Default::default()
    };
    assert!(view.range().is_none());
    assert!(view.selected().is_none());
}
