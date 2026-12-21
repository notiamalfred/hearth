//! Markdown parsing (`pulldown-cmark`) and native egui rendering with highlighted code blocks.

use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, CornerRadius, FontId, Stroke, Ui};
use egui_extras::syntax_highlighting::{CodeTheme, highlight};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use crate::theme::Palette;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SpanStyle {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strikethrough: bool,
    pub link: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub style: SpanStyle,
}

impl Span {
    fn new(text: impl Into<String>, style: SpanStyle) -> Self {
        Self {
            text: text.into(),
            style,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Paragraph(Vec<Span>),
    Heading {
        level: u8,
        spans: Vec<Span>,
    },
    CodeBlock {
        lang: String,
        code: String,
    },
    List {
        ordered: bool,
        start: u64,
        items: Vec<Vec<Block>>,
    },
    Quote(Vec<Block>),
    Table {
        headers: Vec<Vec<Span>>,
        rows: Vec<Vec<Vec<Span>>>,
    },
    Rule,
}

/// Parse Markdown into a small block AST.
pub fn parse(source: &str) -> Vec<Block> {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let events: Vec<Event<'_>> = Parser::new_ext(source, options).collect();
    let mut index = 0;
    parse_blocks(&events, &mut index, None)
}

fn parse_blocks(events: &[Event<'_>], index: &mut usize, stop: Option<&TagEnd>) -> Vec<Block> {
    let mut blocks = Vec::new();
    while *index < events.len() {
        if let Some(expected) = stop
            && is_matching_end(&events[*index], expected)
        {
            *index += 1;
            break;
        }
        if is_inline_event(&events[*index]) {
            let spans = parse_inline_run(events, index, stop);
            if !spans.is_empty() {
                blocks.push(Block::Paragraph(spans));
            }
            continue;
        }
        match &events[*index] {
            Event::Start(Tag::Paragraph) => {
                *index += 1;
                let spans = parse_inline(events, index, &TagEnd::Paragraph);
                if !spans.is_empty() {
                    blocks.push(Block::Paragraph(spans));
                }
            }
            Event::Start(Tag::Heading { level, .. }) => {
                let level_num = heading_level(*level);
                let end = TagEnd::Heading(*level);
                *index += 1;
                let spans = parse_inline(events, index, &end);
                blocks.push(Block::Heading {
                    level: level_num,
                    spans,
                });
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => info
                        .split_whitespace()
                        .next()
                        .unwrap_or_default()
                        .to_lowercase(),
                    CodeBlockKind::Indented => String::new(),
                };
                *index += 1;
                let mut code = String::new();
                while *index < events.len() {
                    match &events[*index] {
                        Event::End(TagEnd::CodeBlock) => {
                            *index += 1;
                            break;
                        }
                        Event::Text(text) => {
                            code.push_str(text);
                            *index += 1;
                        }
                        _ => *index += 1,
                    }
                }
                blocks.push(Block::CodeBlock { lang, code });
            }
            Event::Start(Tag::BlockQuote(_)) => {
                *index += 1;
                let inner = parse_blocks(events, index, Some(&TagEnd::BlockQuote(None)));
                blocks.push(Block::Quote(inner));
            }
            Event::Start(Tag::List(start)) => {
                let ordered = start.is_some();
                let start_num = start.unwrap_or(1);
                *index += 1;
                let mut items = Vec::new();
                while *index < events.len() {
                    match &events[*index] {
                        Event::Start(Tag::Item) => {
                            *index += 1;
                            items.push(parse_blocks(events, index, Some(&TagEnd::Item)));
                        }
                        Event::End(TagEnd::List(_)) => {
                            *index += 1;
                            break;
                        }
                        _ => *index += 1,
                    }
                }
                blocks.push(Block::List {
                    ordered,
                    start: start_num,
                    items,
                });
            }
            Event::Start(Tag::Table(_)) => {
                *index += 1;
                let mut headers = Vec::new();
                let mut rows = Vec::new();
                while *index < events.len() {
                    match &events[*index] {
                        Event::Start(Tag::TableHead) => {
                            *index += 1;
                            while *index < events.len() {
                                match &events[*index] {
                                    Event::Start(Tag::TableCell) => {
                                        *index += 1;
                                        headers.push(parse_inline(
                                            events,
                                            index,
                                            &TagEnd::TableCell,
                                        ));
                                    }
                                    Event::End(TagEnd::TableHead) => {
                                        *index += 1;
                                        break;
                                    }
                                    _ => *index += 1,
                                }
                            }
                        }
                        Event::Start(Tag::TableRow) => {
                            *index += 1;
                            let mut row = Vec::new();
                            while *index < events.len() {
                                match &events[*index] {
                                    Event::Start(Tag::TableCell) => {
                                        *index += 1;
                                        row.push(parse_inline(events, index, &TagEnd::TableCell));
                                    }
                                    Event::End(TagEnd::TableRow) => {
                                        *index += 1;
                                        break;
                                    }
                                    _ => *index += 1,
                                }
                            }
                            rows.push(row);
                        }
                        Event::End(TagEnd::Table) => {
                            *index += 1;
                            break;
                        }
                        _ => *index += 1,
                    }
                }
                blocks.push(Block::Table { headers, rows });
            }
            Event::Rule => {
                *index += 1;
                blocks.push(Block::Rule);
            }
            Event::Start(Tag::HtmlBlock) => {
                *index += 1;
                let mut text = String::new();
                while *index < events.len() {
                    match &events[*index] {
                        Event::End(TagEnd::HtmlBlock) => {
                            *index += 1;
                            break;
                        }
                        Event::Text(t) | Event::Html(t) => {
                            text.push_str(t);
                            *index += 1;
                        }
                        _ => *index += 1,
                    }
                }
                if !text.trim().is_empty() {
                    blocks.push(Block::Paragraph(vec![Span::new(
                        text.trim(),
                        SpanStyle::default(),
                    )]));
                }
            }
            Event::Text(text) => {
                *index += 1;
                blocks.push(Block::Paragraph(vec![Span::new(
                    text.to_string(),
                    SpanStyle::default(),
                )]));
            }
            Event::Start(other) => {
                // Skip unknown block-level structures but keep balanced children parseable.
                let end = TagEnd::from(other.clone());
                *index += 1;
                let inner = parse_blocks(events, index, Some(&end));
                blocks.extend(inner);
            }
            Event::End(_) => *index += 1,
            _ => *index += 1,
        }
    }
    blocks
}

fn parse_inline(events: &[Event<'_>], index: &mut usize, stop: &TagEnd) -> Vec<Span> {
    parse_inline_inner(events, index, Some(stop), true, false)
}

fn parse_inline_run(events: &[Event<'_>], index: &mut usize, stop: Option<&TagEnd>) -> Vec<Span> {
    parse_inline_inner(events, index, stop, false, true)
}

fn is_inline_event(event: &Event<'_>) -> bool {
    matches!(
        event,
        Event::Start(
            Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. } | Tag::Image { .. }
        ) | Event::End(
            TagEnd::Emphasis
                | TagEnd::Strong
                | TagEnd::Strikethrough
                | TagEnd::Link
                | TagEnd::Image
        ) | Event::Text(_)
            | Event::Code(_)
            | Event::InlineMath(_)
            | Event::DisplayMath(_)
            | Event::InlineHtml(_)
            | Event::SoftBreak
            | Event::HardBreak
            | Event::TaskListMarker(_)
    )
}

fn is_block_boundary(event: &Event<'_>) -> bool {
    matches!(
        event,
        Event::Start(
            Tag::Paragraph
                | Tag::Heading { .. }
                | Tag::BlockQuote(_)
                | Tag::CodeBlock(_)
                | Tag::HtmlBlock
                | Tag::List(_)
                | Tag::Item
                | Tag::Table(_)
                | Tag::TableHead
                | Tag::TableRow
                | Tag::TableCell
        ) | Event::End(
            TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::BlockQuote(_)
                | TagEnd::CodeBlock
                | TagEnd::HtmlBlock
                | TagEnd::List(_)
                | TagEnd::Item
                | TagEnd::Table
                | TagEnd::TableHead
                | TagEnd::TableRow
                | TagEnd::TableCell
        ) | Event::Rule
    )
}

fn parse_inline_inner(
    events: &[Event<'_>],
    index: &mut usize,
    stop: Option<&TagEnd>,
    consume_stop: bool,
    stop_at_block: bool,
) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut style = SpanStyle::default();
    let mut stack: Vec<InlineKind> = Vec::new();
    while *index < events.len() {
        if let Some(expected) = stop
            && is_matching_end(&events[*index], expected)
        {
            if consume_stop {
                *index += 1;
            }
            break;
        }
        if stop_at_block && is_block_boundary(&events[*index]) {
            break;
        }
        match &events[*index] {
            Event::Start(Tag::Emphasis) => {
                style.italic = true;
                stack.push(InlineKind::Emphasis);
                *index += 1;
            }
            Event::Start(Tag::Strong) => {
                style.bold = true;
                stack.push(InlineKind::Strong);
                *index += 1;
            }
            Event::Start(Tag::Strikethrough) => {
                style.strikethrough = true;
                stack.push(InlineKind::Strikethrough);
                *index += 1;
            }
            Event::Start(Tag::Link { .. }) => {
                style.link = true;
                stack.push(InlineKind::Link);
                *index += 1;
            }
            Event::Start(Tag::Image { .. }) => {
                style.link = true;
                stack.push(InlineKind::Image);
                *index += 1;
            }
            Event::Start(_) => {
                *index += 1;
            }
            Event::End(end) => {
                match end {
                    TagEnd::Emphasis => {
                        style.italic = false;
                        pop_kind(&mut stack, InlineKind::Emphasis);
                    }
                    TagEnd::Strong => {
                        style.bold = false;
                        pop_kind(&mut stack, InlineKind::Strong);
                    }
                    TagEnd::Strikethrough => {
                        style.strikethrough = false;
                        pop_kind(&mut stack, InlineKind::Strikethrough);
                    }
                    TagEnd::Link => {
                        style.link = false;
                        pop_kind(&mut stack, InlineKind::Link);
                    }
                    TagEnd::Image => {
                        style.link = false;
                        pop_kind(&mut stack, InlineKind::Image);
                    }
                    _ => {}
                }
                *index += 1;
            }
            Event::Text(text) => {
                if !text.is_empty() {
                    spans.push(Span::new(text.to_string(), style.clone()));
                }
                *index += 1;
            }
            Event::Code(code) => {
                let mut code_style = style.clone();
                code_style.code = true;
                spans.push(Span::new(code.to_string(), code_style));
                *index += 1;
            }
            Event::InlineMath(math) | Event::DisplayMath(math) => {
                let mut math_style = style.clone();
                math_style.code = true;
                spans.push(Span::new(math.to_string(), math_style));
                *index += 1;
            }
            Event::InlineHtml(html) => {
                let lower = html.to_ascii_lowercase();
                if lower == "<br>" || lower == "<br/>" || lower == "<br />" {
                    spans.push(Span::new("\n", style.clone()));
                } else if !html.is_empty() {
                    spans.push(Span::new(html.to_string(), style.clone()));
                }
                *index += 1;
            }
            Event::SoftBreak => {
                spans.push(Span::new(" ", style.clone()));
                *index += 1;
            }
            Event::HardBreak => {
                spans.push(Span::new("\n", style.clone()));
                *index += 1;
            }
            Event::TaskListMarker(checked) => {
                spans.push(Span::new(if *checked { "☑ " } else { "☐ " }, style.clone()));
                *index += 1;
            }
            Event::Rule => {
                spans.push(Span::new("—", style.clone()));
                *index += 1;
            }
            _ => *index += 1,
        }
    }
    spans
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InlineKind {
    Emphasis,
    Strong,
    Strikethrough,
    Link,
    Image,
}

fn pop_kind(stack: &mut Vec<InlineKind>, kind: InlineKind) {
    if let Some(pos) = stack.iter().rposition(|k| *k == kind) {
        stack.remove(pos);
    }
}

fn heading_level(level: pulldown_cmark::HeadingLevel) -> u8 {
    match level {
        pulldown_cmark::HeadingLevel::H1 => 1,
        pulldown_cmark::HeadingLevel::H2 => 2,
        pulldown_cmark::HeadingLevel::H3 => 3,
        pulldown_cmark::HeadingLevel::H4 => 4,
        pulldown_cmark::HeadingLevel::H5 => 5,
        pulldown_cmark::HeadingLevel::H6 => 6,
    }
}

fn is_matching_end(event: &Event<'_>, expected: &TagEnd) -> bool {
    let Event::End(actual) = event else {
        return false;
    };
    matches!(
        (actual, expected),
        (TagEnd::Paragraph, TagEnd::Paragraph)
            | (TagEnd::Heading(_), TagEnd::Heading(_))
            | (TagEnd::BlockQuote(_), TagEnd::BlockQuote(_))
            | (TagEnd::CodeBlock, TagEnd::CodeBlock)
            | (TagEnd::HtmlBlock, TagEnd::HtmlBlock)
            | (TagEnd::List(_), TagEnd::List(_))
            | (TagEnd::Item, TagEnd::Item)
            | (TagEnd::Table, TagEnd::Table)
            | (TagEnd::TableHead, TagEnd::TableHead)
            | (TagEnd::TableRow, TagEnd::TableRow)
            | (TagEnd::TableCell, TagEnd::TableCell)
    )
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: u8, y: u8| -> u8 {
        let x = f32::from(x);
        let y = f32::from(y);
        (x + (y - x) * t).round().clamp(0.0, 255.0) as u8
    };
    Color32::from_rgb(lerp(a.r(), b.r()), lerp(a.g(), b.g()), lerp(a.b(), b.b()))
}

fn body_color(pal: &Palette) -> Color32 {
    mix(pal.text_primary, pal.bg_main, 0.16)
}

fn inline_job(
    spans: &[Span],
    size: f32,
    pal: &Palette,
    base_color: Color32,
    strong_color: Color32,
    bold: bool,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    for span in spans {
        let is_bold = span.style.bold || bold;
        let span_size = if span.style.bold && !bold {
            size + 0.5
        } else {
            size
        };
        let mut format = TextFormat {
            font_id: FontId::proportional(span_size),
            color: if is_bold { strong_color } else { base_color },
            italics: span.style.italic,
            strikethrough: if span.style.strikethrough {
                Stroke::new(1.0, pal.text_muted)
            } else {
                Stroke::NONE
            },
            underline: Stroke::NONE,
            ..Default::default()
        };
        if span.style.code {
            format.font_id = FontId::monospace((size - 1.5).max(10.0));
            format.background = pal.code_bg;
            format.color = pal.text_primary;
        }
        if span.style.link {
            format.color = pal.accent;
            format.underline = Stroke::new(1.0, pal.accent);
        }
        job.append(&span.text, 0.0, format);
    }
    job
}

/// Render Markdown blocks into `ui`. Returns `true` if any code Copy button was clicked.
pub fn render(ui: &mut Ui, blocks: &[Block], pal: &Palette, font_scale: f32) -> bool {
    let mut copied = false;
    for block in blocks {
        copied |= render_block(ui, block, pal, font_scale);
    }
    copied
}

fn render_block(ui: &mut Ui, block: &Block, pal: &Palette, font_scale: f32) -> bool {
    let mut copied = false;
    match block {
        Block::Paragraph(spans) => {
            let job = inline_job(
                spans,
                14.5 * font_scale,
                pal,
                body_color(pal),
                pal.text_primary,
                false,
            );
            ui.add(egui::Label::new(job).wrap());
            ui.add_space(4.0);
        }
        Block::Heading { level, spans } => {
            let size = match level {
                1 => 23.0,
                2 => 19.5,
                3 => 17.0,
                4 => 15.5,
                _ => 14.5,
            } * font_scale;
            ui.add_space(6.0);
            let job = inline_job(spans, size, pal, pal.text_primary, pal.text_primary, true);
            ui.add(egui::Label::new(job).wrap());
            ui.add_space(2.0);
        }
        Block::CodeBlock { lang, code } => {
            copied |= render_code_block(ui, lang, code, pal, font_scale);
        }
        Block::List {
            ordered,
            start,
            items,
        } => {
            for (idx, item_blocks) in items.iter().enumerate() {
                let marker = if *ordered {
                    format!("{}.", start + idx as u64)
                } else {
                    "•".to_string()
                };
                ui.horizontal_top(|ui| {
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(marker)
                            .color(pal.text_muted)
                            .size(14.0 * font_scale),
                    );
                    ui.vertical(|ui| {
                        for inner in item_blocks {
                            copied |= render_block(ui, inner, pal, font_scale);
                        }
                    });
                });
            }
            ui.add_space(4.0);
        }
        Block::Quote(inner) => {
            egui::Frame::new()
                .fill(pal.quote_bg)
                .stroke(Stroke::new(1.0, pal.border))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(egui::Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    for child in inner {
                        copied |= render_block(ui, child, pal, font_scale);
                    }
                });
            ui.add_space(6.0);
        }
        Block::Table { headers, rows } => {
            egui::ScrollArea::horizontal()
                .id_salt(ui.next_auto_id())
                .show(ui, |ui| {
                    egui::Grid::new(ui.next_auto_id())
                        .striped(true)
                        .spacing([18.0, 7.0])
                        .min_col_width(64.0)
                        .show(ui, |ui| {
                            if !headers.is_empty() {
                                for cell in headers {
                                    let job = inline_job(
                                        cell,
                                        13.0 * font_scale,
                                        pal,
                                        pal.text_primary,
                                        pal.text_primary,
                                        true,
                                    );
                                    ui.add(
                                        egui::Label::new(job).wrap_mode(egui::TextWrapMode::Extend),
                                    );
                                }
                                ui.end_row();
                            }
                            for row in rows {
                                for cell in row {
                                    let job = inline_job(
                                        cell,
                                        13.0 * font_scale,
                                        pal,
                                        body_color(pal),
                                        pal.text_primary,
                                        false,
                                    );
                                    ui.add(
                                        egui::Label::new(job).wrap_mode(egui::TextWrapMode::Extend),
                                    );
                                }
                                ui.end_row();
                            }
                        });
                });
            ui.add_space(6.0);
        }
        Block::Rule => {
            ui.separator();
            ui.add_space(4.0);
        }
    }
    copied
}

fn render_code_block(ui: &mut Ui, lang: &str, code: &str, pal: &Palette, font_scale: f32) -> bool {
    let mut copied = false;
    egui::Frame::new()
        .fill(pal.code_bg)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::same(0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::Frame::new()
                .fill(pal.code_header)
                .corner_radius(CornerRadius {
                    nw: 10,
                    ne: 10,
                    sw: 0,
                    se: 0,
                })
                .inner_margin(egui::Margin::symmetric(12, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let label = if lang.is_empty() { "code" } else { lang };
                        ui.label(
                            egui::RichText::new(label)
                                .monospace()
                                .size(11.5 * font_scale)
                                .color(pal.text_secondary),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if crate::widgets::small_button(ui, "Copy code", pal, true).clicked() {
                                ui.ctx().copy_text(code.to_string());
                                copied = true;
                            }
                        });
                    });
                });
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    egui::ScrollArea::horizontal()
                        .id_salt(ui.next_auto_id())
                        .show(ui, |ui| {
                            let code_theme = CodeTheme::from_style(ui.style());
                            let language = if lang.is_empty() { "text" } else { lang };
                            let job = highlight(ui.ctx(), ui.style(), &code_theme, code, language);
                            ui.add(egui::Label::new(job).selectable(true));
                        });
                });
        });
    ui.add_space(6.0);
    copied
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_heading_list_table_and_code() {
        let source = "## Title\n\n- one\n- two\n\n| A | B |\n| - | - |\n| 1 | 2 |\n\n```rust\nfn main() {}\n```\n";
        let blocks = parse(source);
        assert!(matches!(blocks[0], Block::Heading { level: 2, .. }));
        assert!(matches!(blocks[1], Block::List { ordered: false, .. }));
        assert!(matches!(blocks[2], Block::Table { .. }));
        assert!(
            matches!(&blocks[3], Block::CodeBlock { lang, code } if lang == "rust" && code.contains("fn main"))
        );
    }

    #[test]
    fn parses_inline_styles_and_links() {
        let blocks = parse("plain **bold** *ital* `code` [link](https://example.invalid)");
        let Block::Paragraph(spans) = &blocks[0] else {
            panic!("expected paragraph");
        };
        assert!(
            spans
                .iter()
                .any(|s| s.text.contains("bold") && s.style.bold)
        );
        assert!(
            spans
                .iter()
                .any(|s| s.text.contains("ital") && s.style.italic)
        );
        assert!(
            spans
                .iter()
                .any(|s| s.text.contains("code") && s.style.code)
        );
        assert!(
            spans
                .iter()
                .any(|s| s.text.contains("link") && s.style.link)
        );
    }

    #[test]
    fn parses_quote_and_rule() {
        let blocks = parse("> quoted\n\n---\n");
        assert!(matches!(blocks[0], Block::Quote(_)));
        assert!(blocks.iter().any(|b| matches!(b, Block::Rule)));
    }

    #[test]
    fn parses_tight_list_items_with_inline_markup() {
        let source = "- **bold** item with `code` and [link](https://example.invalid)\n- second item\n\nAfter paragraph\n\n```rust\nfn x() {}\n```\n";
        let blocks = parse(source);
        let Block::List { items, .. } = &blocks[0] else {
            panic!("expected list, got {blocks:?}");
        };
        assert_eq!(items.len(), 2);
        let first_spans = match &items[0][0] {
            Block::Paragraph(spans) => spans,
            other => panic!("expected paragraph in item, got {other:?}"),
        };
        assert!(first_spans.iter().any(|s| s.text == "bold" && s.style.bold));
        assert!(first_spans.iter().any(|s| s.text == "code" && s.style.code));
        assert!(first_spans.iter().any(|s| s.text == "link" && s.style.link));
        assert!(matches!(blocks[1], Block::Paragraph(_)));
        assert!(matches!(blocks[2], Block::CodeBlock { .. }));
    }

    #[test]
    fn inline_format_sections_gate_strikethrough_and_distinguish_bold() {
        let pal = Palette::light();
        let spans = vec![
            Span::new("plain", SpanStyle::default()),
            Span::new(
                "bold",
                SpanStyle {
                    bold: true,
                    ..Default::default()
                },
            ),
            Span::new(
                "gone",
                SpanStyle {
                    strikethrough: true,
                    ..Default::default()
                },
            ),
        ];
        let job = inline_job(
            &spans,
            14.0,
            &pal,
            body_color(&pal),
            pal.text_primary,
            false,
        );
        assert_eq!(job.sections.len(), 3);
        assert_eq!(job.sections[0].format.strikethrough, Stroke::NONE);
        assert_eq!(job.sections[1].format.strikethrough, Stroke::NONE);
        assert_ne!(job.sections[2].format.strikethrough, Stroke::NONE);
        assert!(job.sections[1].format.font_id.size > job.sections[0].format.font_id.size);
        assert_ne!(job.sections[1].format.color, job.sections[0].format.color);
    }

    #[test]
    fn inline_html_br_becomes_newline_and_other_tags_are_preserved() {
        let blocks = parse("a<br>b and <kbd>Ctrl</kbd>");
        let Block::Paragraph(spans) = &blocks[0] else {
            panic!("expected paragraph");
        };
        let text: String = spans.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(text, "a\nb and <kbd>Ctrl</kbd>");
    }
}
