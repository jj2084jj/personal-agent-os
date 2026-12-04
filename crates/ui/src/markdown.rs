//! Markdown renderer for agent replies and streaming output: fenced code blocks
//! (including in-progress streaming fences with language badge + individual copy button),
//! headings (H1/H2/H3 hierarchy), blockquotes, unordered/numbered lists, GFM pipe tables,
//! paragraphs, and inline **bold** / `code`.
//! Every block uses `selectable_text` so users can drag-highlight any substring and press `Cmd+C`.

use crate::input::selectable_text;
use crate::tokens::{RADIUS_INPUT_MD, RADIUS_PILL};
use gpui::{
    AnyElement, App, ClipboardItem, ElementId, FontWeight, HighlightStyle, Hsla, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, StyledText, Window, div, px, relative,
};
use std::ops::Range;

#[derive(Clone, Copy)]
pub struct Colors {
    pub code_bg: Hsla,
    pub border: Hsla,
    pub muted: Hsla,
    pub text: Hsla,
    pub selection_bg: Hsla,
    pub mono: &'static str,
}

/// Parsed block-level Markdown AST node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Heading { level: u8, text: String },
    Paragraph(String),
    Blockquote(String),
    UnorderedItem(String),
    OrderedItem { number: String, text: String },
    CodeBlock { lang: String, body: String },
    Table { headers: Vec<String>, rows: Vec<Vec<String>> },
}

fn parse_heading(trimmed: &str) -> Option<(u8, &str)> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = trimmed[hashes..].strip_prefix(' ')?;
    Some((hashes as u8, rest))
}

fn is_table_line(trimmed: &str) -> bool {
    trimmed.starts_with('|') && trimmed.matches('|').count() >= 2
}

fn parse_table_cells(trimmed: &str) -> Vec<String> {
    let inner = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    inner.split('|').map(|cell| cell.trim().to_string()).collect()
}

fn is_table_separator(trimmed: &str) -> bool {
    if !is_table_line(trimmed) {
        return false;
    }
    let cells = parse_table_cells(trimmed);
    !cells.is_empty()
        && cells.iter().all(|cell| {
            let s = cell.trim();
            !s.is_empty() && s.contains('-') && s.chars().all(|ch| matches!(ch, '-' | ':' | ' '))
        })
}

/// Parse Markdown source into block-level nodes, including streaming fences and GFM pipe tables.
pub fn parse_blocks(src: &str) -> Vec<Block> {
    let lines: Vec<&str> = src.lines().collect();
    let mut blocks: Vec<Block> = vec![];
    let mut para: Vec<&str> = vec![];
    let mut code: Option<(String, Vec<&str>)> = None;

    let flush_para = |para: &mut Vec<&str>, blocks: &mut Vec<Block>| {
        if !para.is_empty() {
            blocks.push(Block::Paragraph(para.join("\n")));
            para.clear();
        }
    };

    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if let Some((lang, block)) = code.as_mut() {
            if line.trim_start().starts_with("```") {
                blocks.push(Block::CodeBlock { lang: lang.clone(), body: block.join("\n") });
                code = None;
            } else {
                block.push(line);
            }
            i += 1;
            continue;
        }

        let trimmed = line.trim_start();
        if let Some(fence_rest) = trimmed.strip_prefix("```") {
            flush_para(&mut para, &mut blocks);
            code = Some((fence_rest.trim().to_string(), vec![]));
            i += 1;
        } else if is_table_line(trimmed.trim_end()) && i + 1 < lines.len() && is_table_separator(lines[i + 1].trim()) {
            flush_para(&mut para, &mut blocks);
            let headers = parse_table_cells(trimmed.trim_end());
            i += 2;
            let mut rows = vec![];
            while i < lines.len() {
                let row_trimmed = lines[i].trim();
                if row_trimmed.is_empty() || row_trimmed.starts_with("```") || !is_table_line(row_trimmed) {
                    break;
                }
                rows.push(parse_table_cells(row_trimmed));
                i += 1;
            }
            blocks.push(Block::Table { headers, rows });
        } else if let Some((level, text)) = parse_heading(trimmed) {
            flush_para(&mut para, &mut blocks);
            blocks.push(Block::Heading { level, text: text.to_string() });
            i += 1;
        } else if let Some(quote) = trimmed.strip_prefix("> ") {
            flush_para(&mut para, &mut blocks);
            blocks.push(Block::Blockquote(quote.to_string()));
            i += 1;
        } else if let Some(item) = trimmed.strip_prefix("- ").or(trimmed.strip_prefix("* ")) {
            flush_para(&mut para, &mut blocks);
            blocks.push(Block::UnorderedItem(item.to_string()));
            i += 1;
        } else if let Some((n, item)) =
            trimmed.split_once(". ").filter(|(n, _)| !n.is_empty() && n.chars().all(|ch| ch.is_ascii_digit()))
        {
            flush_para(&mut para, &mut blocks);
            blocks.push(Block::OrderedItem { number: n.to_string(), text: item.to_string() });
            i += 1;
        } else if trimmed.is_empty() {
            flush_para(&mut para, &mut blocks);
            i += 1;
        } else {
            para.push(line);
            i += 1;
        }
    }

    // Render unterminated streaming fences cleanly as a live code block instead of raw backticks (`UX-06`).
    if let Some((lang, block)) = code {
        blocks.push(Block::CodeBlock { lang, body: block.join("\n") });
    }
    flush_para(&mut para, &mut blocks);
    blocks
}

/// Plain text plus highlight ranges for `**bold**` and `` `code` ``.
pub fn inline(line: &str, c: &Colors) -> (String, Vec<(Range<usize>, HighlightStyle)>) {
    let mut out = String::new();
    let mut highlights = vec![];
    let mut rest = line;
    while !rest.is_empty() {
        let bold = rest.find("**");
        let code = rest.find('`');
        let (marker, style): (&str, HighlightStyle) = match (bold, code) {
            (Some(b), Some(k)) if k < b => {
                ("`", HighlightStyle { background_color: Some(c.code_bg), ..Default::default() })
            }
            (Some(_), _) => ("**", HighlightStyle { font_weight: Some(FontWeight::BOLD), ..Default::default() }),
            (None, Some(_)) => ("`", HighlightStyle { background_color: Some(c.code_bg), ..Default::default() }),
            (None, None) => {
                out.push_str(rest);
                break;
            }
        };
        let start = rest.find(marker).expect("found above");
        let after = &rest[start + marker.len()..];
        match after.find(marker) {
            Some(end) if end > 0 => {
                out.push_str(&rest[..start]);
                let from = out.len();
                out.push_str(&after[..end]);
                highlights.push((from..out.len(), style));
                rest = &after[end + marker.len()..];
            }
            _ => {
                // Unpaired marker: keep it literally.
                out.push_str(&rest[..start + marker.len()]);
                rest = after;
            }
        }
    }
    (out, highlights)
}

fn static_text(line: &str, c: &Colors) -> AnyElement {
    let (s, h) = inline(line, c);
    StyledText::new(SharedString::from(s)).with_highlights(h).into_any_element()
}

fn selectable_inline(
    id: impl Into<ElementId>,
    line: &str,
    c: &Colors,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let (s, h) = inline(line, c);
    selectable_text(id, s, h, c.selection_bg, window, cx).into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_code_block(
    prefix: &str,
    block_idx: usize,
    lang: &str,
    body: String,
    c: &Colors,
    compact: bool,
    window: Option<&mut Window>,
    cx: Option<&mut App>,
) -> AnyElement {
    let copy_body = body.clone();
    let lang_label = if lang.trim().is_empty() { "code".to_string() } else { lang.trim().to_string() };
    let copy_id = SharedString::from(format!("{prefix}-copy-code-{block_idx}"));
    let scroll_id = SharedString::from(format!("{prefix}-code-scroll-{block_idx}"));
    let body_el: AnyElement = match (window, cx) {
        (Some(w), Some(app)) => selectable_text(
            SharedString::from(format!("{prefix}-code-{block_idx}")),
            body,
            vec![],
            c.selection_bg,
            w,
            app,
        )
        .into_any_element(),
        _ => div().child(body).into_any_element(),
    };

    let copy_btn = div()
        .id(copy_id)
        .rounded(px(RADIUS_PILL))
        .border_1()
        .border_color(c.border)
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .text_color(c.text)
        .cursor_pointer()
        .active(|s| s.opacity(0.72))
        .child("코드 복사")
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copy_body.clone()));
        });
    let copy_btn = if compact { copy_btn.min_h(px(36.)).px_3() } else { copy_btn.px_2().py_0p5() };

    let code_body = div()
        .id(scroll_id)
        .w_full()
        .min_w_0()
        .overflow_x_scroll()
        .px_3()
        .py_2()
        .font_family(c.mono)
        .line_height(relative(1.45))
        .child(body_el);
    let code_body = if compact { code_body.text_size(px(12.5)) } else { code_body.text_sm() };

    div()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .rounded(px(RADIUS_INPUT_MD))
        .border_1()
        .border_color(c.border)
        .bg(c.code_bg)
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(c.border)
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(div().text_xs().font_family(c.mono).text_color(c.muted).child(lang_label))
                .child(copy_btn),
        )
        .child(code_body)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_table(
    prefix: &str,
    block_idx: usize,
    headers: &[String],
    rows: &[Vec<String>],
    c: &Colors,
    compact: bool,
    seq: &mut usize,
    window: &mut Option<&mut Window>,
    cx: &mut Option<&mut App>,
) -> AnyElement {
    let scroll_id = SharedString::from(format!("{prefix}-table-scroll-{block_idx}"));
    let col_count = headers.len().max(1);
    let cell_min_w = if compact { 96.0 } else { 112.0 };

    let mk_cell_text =
        |seq: &mut usize, cell: &str, window: &mut Option<&mut Window>, cx: &mut Option<&mut App>| -> AnyElement {
            let id = SharedString::from(format!("{prefix}-tbl-{}", *seq));
            *seq += 1;
            match (window.as_deref_mut(), cx.as_deref_mut()) {
                (Some(w), Some(app)) => selectable_inline(id, cell, c, w, app),
                _ => static_text(cell, c),
            }
        };

    let mut header_row = div().w_full().flex().flex_row().bg(c.code_bg);
    if !rows.is_empty() {
        header_row = header_row.border_b_1().border_color(c.border);
    }
    for (col_idx, header) in headers.iter().enumerate() {
        let mut cell = div()
            .flex_1()
            .min_w(px(cell_min_w))
            .px_3()
            .py_2()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(c.text)
            .line_height(relative(1.4));
        cell = if compact { cell.text_size(px(12.5)) } else { cell.text_sm() };
        if col_idx + 1 < col_count {
            cell = cell.border_r_1().border_color(c.border);
        }
        let child = mk_cell_text(seq, header, window, cx);
        header_row = header_row.child(cell.child(child));
    }

    let mut table_body = div().w_full().flex().flex_col().child(header_row);
    for (row_idx, row) in rows.iter().enumerate() {
        let mut row_el = div().w_full().flex().flex_row();
        if row_idx + 1 < rows.len() {
            row_el = row_el.border_b_1().border_color(c.border);
        }
        for col_idx in 0..col_count {
            let text = row.get(col_idx).map(String::as_str).unwrap_or("");
            let mut cell =
                div().flex_1().min_w(px(cell_min_w)).px_3().py_1p5().text_color(c.text).line_height(relative(1.45));
            cell = if compact { cell.text_size(px(12.5)) } else { cell.text_sm() };
            if col_idx + 1 < col_count {
                cell = cell.border_r_1().border_color(c.border);
            }
            let child = mk_cell_text(seq, text, window, cx);
            row_el = row_el.child(cell.child(child));
        }
        table_body = table_body.child(row_el);
    }

    div()
        .id(scroll_id)
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .overflow_x_scroll()
        .rounded(px(RADIUS_INPUT_MD))
        .border_1()
        .border_color(c.border)
        .child(table_body)
        .into_any_element()
}

/// Stateless block splitter (kept for unit tests without a GPUI `Window`).
pub fn render(src: &str, c: &Colors) -> Vec<AnyElement> {
    render_internal("md", src, c, false, None, None)
}

/// Interactive Markdown renderer with full drag-to-select (`Cmd+C`) and per-code-block copy buttons.
pub fn render_selectable(prefix: &str, src: &str, c: &Colors, window: &mut Window, cx: &mut App) -> Vec<AnyElement> {
    render_internal(prefix, src, c, false, Some(window), Some(cx))
}

/// Interactive Markdown renderer with explicit compact-viewport layout tuning (360px code font & touch targets).
pub fn render_selectable_compact(
    prefix: &str,
    src: &str,
    c: &Colors,
    compact: bool,
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    render_internal(prefix, src, c, compact, Some(window), Some(cx))
}

fn render_internal(
    prefix: &str,
    src: &str,
    c: &Colors,
    compact: bool,
    mut window: Option<&mut Window>,
    mut cx: Option<&mut App>,
) -> Vec<AnyElement> {
    let blocks = parse_blocks(src);
    let mut out: Vec<AnyElement> = Vec::with_capacity(blocks.len());
    let mut seq: usize = 0;

    let mk_inline =
        |seq: &mut usize, line: &str, window: &mut Option<&mut Window>, cx: &mut Option<&mut App>| -> AnyElement {
            let id = SharedString::from(format!("{prefix}-blk-{}", *seq));
            *seq += 1;
            match (window.as_deref_mut(), cx.as_deref_mut()) {
                (Some(w), Some(app)) => selectable_inline(id, line, c, w, app),
                _ => static_text(line, c),
            }
        };

    for block in blocks {
        match block {
            Block::Heading { level, text } => {
                let child = mk_inline(&mut seq, &text, &mut window, &mut cx);
                let heading = match level {
                    1 => div().mt_2().text_size(px(22.)),
                    2 => div().mt_1p5().text_size(px(19.)),
                    _ => div().mt_1().text_size(px(17.)),
                };
                out.push(
                    heading
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .font_weight(FontWeight::BOLD)
                        .line_height(relative(1.35))
                        .child(child)
                        .into_any_element(),
                );
            }
            Block::Paragraph(text) => {
                let child = mk_inline(&mut seq, &text, &mut window, &mut cx);
                out.push(
                    div().w_full().min_w_0().flex_shrink_0().line_height(relative(1.5)).child(child).into_any_element(),
                );
            }
            Block::Blockquote(text) => {
                let child = mk_inline(&mut seq, &text, &mut window, &mut cx);
                out.push(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .pl_3()
                        .border_l_2()
                        .border_color(c.border)
                        .text_color(c.muted)
                        .line_height(relative(1.5))
                        .child(child)
                        .into_any_element(),
                );
            }
            Block::UnorderedItem(item) => {
                let child = mk_inline(&mut seq, &item, &mut window, &mut cx);
                out.push(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .flex()
                        .gap_2()
                        .pl_2()
                        .line_height(relative(1.5))
                        .child(div().flex_none().text_color(c.muted).child("•"))
                        .child(div().flex_1().min_w_0().child(child))
                        .into_any_element(),
                );
            }
            Block::OrderedItem { number, text } => {
                let child = mk_inline(&mut seq, &text, &mut window, &mut cx);
                out.push(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .flex()
                        .gap_2()
                        .pl_2()
                        .line_height(relative(1.5))
                        .child(div().flex_none().text_color(c.muted).child(format!("{number}.")))
                        .child(div().flex_1().min_w_0().child(child))
                        .into_any_element(),
                );
            }
            Block::CodeBlock { lang, body } => {
                let idx = seq;
                seq += 1;
                out.push(render_code_block(
                    prefix,
                    idx,
                    &lang,
                    body,
                    c,
                    compact,
                    window.as_deref_mut(),
                    cx.as_deref_mut(),
                ));
            }
            Block::Table { headers, rows } => {
                let idx = seq;
                seq += 1;
                out.push(render_table(prefix, idx, &headers, &rows, c, compact, &mut seq, &mut window, &mut cx));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colors() -> Colors {
        Colors {
            code_bg: gpui::black(),
            border: gpui::black(),
            muted: gpui::black(),
            text: gpui::white(),
            selection_bg: gpui::black(),
            mono: "Menlo",
        }
    }

    #[test]
    fn inline_bold_and_code() {
        let (s, h) = inline("run `ls -la` then **check** it", &colors());
        assert_eq!(s, "run ls -la then check it");
        assert_eq!(h.iter().map(|(r, _)| &s[r.clone()]).collect::<Vec<_>>(), ["ls -la", "check"]);
        let (s, h) = inline("a ** b and ` c", &colors());
        assert_eq!(s, "a ** b and ` c");
        assert!(h.is_empty());
        let (s, _) = inline("한글 **굵게** 끝", &colors());
        assert_eq!(s, "한글 굵게 끝");
    }

    #[test]
    fn blocks_including_unterminated_streaming_fence() {
        let n =
            render("# Title\n\npara line\nsecond\n\n- a\n- b\n1. one\n```rust\nfn x() {}\n```\nend", &colors()).len();
        // heading, paragraph, 2 bullets, 1 numbered, code block, trailing paragraph
        assert_eq!(n, 7);

        let streaming = render("Intro\n\n```python\nprint('streaming')", &colors()).len();
        assert_eq!(streaming, 2);
    }

    #[test]
    fn parse_headings_h1_h2_h3_hierarchy() {
        let blocks = parse_blocks("# Main Title\n## Section\n### Sub\n#### Deep\n#NotHeading");
        assert_eq!(
            blocks,
            vec![
                Block::Heading { level: 1, text: "Main Title".into() },
                Block::Heading { level: 2, text: "Section".into() },
                Block::Heading { level: 3, text: "Sub".into() },
                Block::Heading { level: 4, text: "Deep".into() },
                Block::Paragraph("#NotHeading".into()),
            ]
        );
    }

    #[test]
    fn parse_code_block_closed_and_streaming() {
        let closed = parse_blocks("```rust\nlet x = 1;\nlet y = 2;\n```");
        assert_eq!(closed, vec![Block::CodeBlock { lang: "rust".into(), body: "let x = 1;\nlet y = 2;".into() }]);

        let streaming = parse_blocks("```ts\nconst a = 42;");
        assert_eq!(streaming, vec![Block::CodeBlock { lang: "ts".into(), body: "const a = 42;".into() }]);
    }

    #[test]
    fn parse_markdown_table_with_headers_and_rows() {
        let src = "\
| 항목 | 상태 | 비고 |
| --- | :---: | ---: |
| 360px | 통과 | 가로 스크롤 |
| 표 | **지원** | `GFM` |

다음 문단";
        let blocks = parse_blocks(src);
        assert_eq!(
            blocks,
            vec![
                Block::Table {
                    headers: vec!["항목".into(), "상태".into(), "비고".into()],
                    rows: vec![
                        vec!["360px".into(), "통과".into(), "가로 스크롤".into()],
                        vec!["표".into(), "**지원**".into(), "`GFM`".into()],
                    ],
                },
                Block::Paragraph("다음 문단".into()),
            ]
        );
        assert_eq!(render(src, &colors()).len(), 2);

        // Pipe line without separator falls back to paragraph
        let non_table = parse_blocks("| just | pipes |\nordinary line");
        assert_eq!(non_table, vec![Block::Paragraph("| just | pipes |\nordinary line".into())]);
    }
}
