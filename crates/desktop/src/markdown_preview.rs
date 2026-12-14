//! Read-only GFM preview. Never resolve embedded resources or execute HTML.
use crate::theme::*;
use crate::preview_selection::Frame;
use gpui::{div, prelude::*, px, Div, FontStyle, FontWeight, HighlightStyle, StyledText};
use markdown::mdast::Node;
use std::path::Path;

pub(crate) fn supports(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext|
        matches!(ext.to_ascii_lowercase().as_str(), "md" | "markdown" | "mdown" | "mkd"))
}

pub(crate) struct Document {
    pub source: String,
    pub truncated: bool,
    root: Option<Node>,
}

impl Document {
    pub fn parse(source: String, truncated: bool) -> Self {
        let root = markdown::to_mdast(source.trim_start_matches('\u{feff}'), &markdown::ParseOptions::gfm()).ok();
        Self { source, truncated, root }
    }

    pub fn render(&self, raw: bool, frame: &Frame) -> Div {
        let body = div().text_color(rgb(TEXT)).text_size(px(15.)).line_height(px(23.));
        if let Some(root) = self.root.as_ref().filter(|_| !raw) {
            return body.flex().flex_col().gap_2().children(root.children().into_iter().flatten().map(|n| block(n, frame)));
        }
        body.font_family("Consolas").text_size(px(14.)).child(frame.plain(self.source.clone()))
    }
}

fn children(node: &Node) -> impl Iterator<Item = &Node> {
    node.children().into_iter().flatten()
}

fn block(node: &Node, frame: &Frame) -> Div {
    let row = div().flex_none().min_w_0();
    match node {
        Node::Heading(h) => {
            let size = match h.depth { 1 => 25., 2 => 21., 3 => 18., _ => 16. };
            row.pt_2().font_weight(FontWeight::BOLD).text_size(px(size)).line_height(px(size + 8.)).child(inline(node, frame))
        }
        Node::Code(code) => row.p_3().rounded_sm().bg(rgb(PANEL)).font_family("Consolas")
            .text_size(px(14.)).child(frame.plain(code.value.clone())),
        Node::Blockquote(_) => row.pl_3().border_l_2().border_color(rgb(ACCENT)).text_color(rgb(TEXT_MUTED))
            .flex().flex_col().children(children(node).map(|n| block(n, frame))),
        Node::ThematicBreak(_) => row.h(px(1.)).bg(rgb(BORDER)),
        Node::List(list) => row.flex().flex_col().gap_1().children(list.children.iter().enumerate().map(|(i,item)| {
            let checked = match item { Node::ListItem(v) => v.checked, _ => None };
            let marker = match checked {
                Some(true) => "☑".to_owned(),
                Some(false) => "☐".to_owned(),
                None if list.ordered => format!("{}.", list.start.unwrap_or(1) as usize + i),
                None => "•".to_owned(),
            };
            div().flex().items_start().gap_2().child(div().text_color(rgb(ACCENT)).child(marker))
                .child(div().flex_1().min_w_0().flex().flex_col().children(children(item).map(|n| block(n, frame))))
        })),
        Node::Table(table) => {
            let width = table.children.iter().map(|r| children(r).count()).max().unwrap_or(1).max(1);
            row.flex().flex_col().children(table.children.iter().enumerate().map(|(index,r)| {
                div().flex().flex_none().border_b_1().border_color(rgb(BORDER))
                    .when(index == 0, |r| r.bg(rgb(PANEL)).font_weight(FontWeight::SEMIBOLD))
                    .children(children(r).map(|cell| div().w(gpui::relative(1. / width as f32))
                        .min_w_0().px_2().py_1().child(inline(cell, frame))))
            }))
        }
        _ => row.child(inline(node, frame)),
    }
}

fn inline(node: &Node, frame: &Frame) -> StyledText {
    let mut text = String::new();
    let mut spans = Vec::new();
    append(node, &mut text, &mut spans, HighlightStyle::default());
    frame.styled(text, spans, '\n')
}

fn append(node: &Node, text: &mut String, spans: &mut Vec<(std::ops::Range<usize>, HighlightStyle)>, mut style: HighlightStyle) {
    let start = text.len();
    match node {
        Node::Text(value) => text.push_str(&value.value),
        Node::InlineCode(value) => {
            style.background_color = Some(gpui::rgb_to_hsla(rgb(HOVER)));
            text.push_str(&value.value);
        }
        Node::Break(_) => text.push('\n'),
        Node::Image(image) => text.push_str(&format!("[{}]", image.alt)),
        Node::ImageReference(image) => text.push_str(&format!("[{}]", image.alt)),
        Node::Html(html) => text.push_str(&html.value),
        _ => {
            match node {
                Node::Strong(_) => style.font_weight = Some(FontWeight::BOLD),
                Node::Emphasis(_) => style.font_style = Some(FontStyle::Italic),
                Node::Link(_) | Node::LinkReference(_) => style.color = Some(gpui::rgb_to_hsla(rgb(ACCENT))),
                Node::Delete(_) => style.strikethrough = Some(Default::default()),
                _ => {}
            }
            for child in children(node) {
                append(child, text, spans, style.clone());
            }
            return;
        }
    }
    if text.len() > start { spans.push((start..text.len(), style)); }
}

#[test]
fn formatted_markdown_keeps_the_original_and_table() {
    let raw = "# Раздел\n\n- [x] **Проверено**\n\n| ИГЭ | E |\n| --- | --- |\n| 22 | 24 |";
    let doc = Document::parse(raw.to_owned(), false);
    assert_eq!(doc.source, raw);
    let root = doc.root.as_ref().unwrap();
    assert!(children(root).any(|node| matches!(node, Node::Table(_))));
    assert!(supports(Path::new("README.MD")));
}
