//! Selection in read-only previews. Offsets refer to rendered UTF-8, never
//! Markdown markup, line numbers or previous frames of a crossfade.
use gpui::{
    Div, HighlightStyle, MouseButton, Pixels, Point, StyledText, TextLayout, div, prelude::*,
};
use std::{cell::RefCell, ops::Range, rc::Rc};

#[derive(Default, Clone)]
pub(crate) struct Selection(Rc<RefCell<State>>);

#[derive(Default)]
struct State {
    text: String,
    anchor: usize,
    head: usize,
    dragging: bool,
}

impl State {
    fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
}

impl Selection {
    pub fn clear(&self) {
        *self.0.borrow_mut() = State::default();
    }

    pub fn selected(&self) -> Option<String> {
        let s = self.0.borrow();
        s.text
            .get(s.range())
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    }

    pub fn all(&self) -> bool {
        let mut s = self.0.borrow_mut();
        s.anchor = 0;
        s.head = s.text.len();
        s.dragging = false;
        s.head > 0
    }

    pub fn frame(&self) -> Frame {
        self.0.borrow_mut().text.clear();
        Frame {
            selection: self.clone(),
            blocks: Default::default(),
        }
    }
}

pub(crate) struct Frame {
    selection: Selection,
    blocks: RefCell<Vec<(usize, TextLayout)>>,
}

impl Frame {
    pub fn plain(&self, text: String) -> StyledText {
        self.styled(text, Vec::new(), '\n')
    }

    pub fn styled(
        &self,
        text: String,
        spans: Vec<(Range<usize>, HighlightStyle)>,
        separator: char,
    ) -> StyledText {
        let mut s = self.selection.0.borrow_mut();
        let mut blocks = self.blocks.borrow_mut();
        if !blocks.is_empty() {
            s.text.push(separator);
        }
        let start = s.text.len();
        s.text.push_str(&text);
        let range = s.range();
        let local =
            range.start.saturating_sub(start)..range.end.saturating_sub(start).min(text.len());
        let element = StyledText::new(text);
        blocks.push((start, element.layout().clone()));
        if local.is_empty() || s.text.get(start + local.start..start + local.end).is_none() {
            return element.with_highlights(spans);
        }
        let mark = HighlightStyle {
            background_color: Some(gpui::rgb_to_hsla(crate::theme::accent_alpha(0x70))),
            ..Default::default()
        };
        element.with_highlights(gpui::combine_highlights(spans, [(local, mark)]))
    }

    fn index(&self, point: Point<Pixels>) -> usize {
        let blocks = self.blocks.borrow();
        let Some((start, layout)) = blocks.iter().min_by_key(|(_, layout)| {
            let b = layout.bounds();
            let dx = (point.x - point.x.clamp(b.left(), b.right())).abs();
            let dy = (point.y - point.y.clamp(b.top(), b.bottom())).abs();
            (dy, dx)
        }) else {
            return 0;
        };
        let i = start + layout.index_for_position(point).unwrap_or_else(|i| i);
        let s = self.selection.0.borrow();
        s.text.floor_char_boundary(i.min(s.text.len()))
    }

    pub fn wrap(self, content: impl IntoElement) -> Div {
        let frame = Rc::new(self);
        let down = frame.clone();
        let drag = frame.clone();
        let up = frame.selection.clone();
        let outside = up.clone();
        let area = div().size_full().cursor_text().child(content);
        #[cfg(all(test, target_os = "linux"))]
        let area = area
            .relative()
            .child(crate::layout_smoke::probe("selectable-text"));
        area.on_mouse_down(MouseButton::Left, move |e, w, cx| {
            let i = down.index(e.position);
            let mut s = down.selection.0.borrow_mut();
            if !e.modifiers.shift {
                s.anchor = i;
            }
            s.head = i;
            s.dragging = true;
            w.refresh();
            cx.stop_propagation();
        })
        .on_mouse_move(move |e, w, cx| {
            if e.pressed_button != Some(MouseButton::Left) || !drag.selection.0.borrow().dragging {
                return;
            }
            let i = drag.index(e.position);
            let mut s = drag.selection.0.borrow_mut();
            if i != s.head {
                s.head = i;
                w.refresh();
            }
            cx.stop_propagation();
        })
        .on_mouse_up(MouseButton::Left, move |e, w, _| {
            if frame.selection.0.borrow().dragging {
                let i = frame.index(e.position);
                let mut s = frame.selection.0.borrow_mut();
                s.head = i;
                s.dragging = false;
                w.refresh();
            }
        })
        .on_mouse_up_out(MouseButton::Left, move |_, _, _| {
            up.0.borrow_mut().dragging = false
        })
        .on_mouse_down_out(move |_, w, _| {
            let mut s = outside.0.borrow_mut();
            if s.head != s.anchor {
                s.anchor = 0;
                s.head = 0;
                w.refresh();
            }
        })
    }
}
