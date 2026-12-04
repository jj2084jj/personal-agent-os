//! Markdown renderer for agent replies and streaming output: fenced code blocks
//! (including in-progress streaming fences with language badge + individual copy button),
//! headings, blockquotes, unordered/numbered lists, paragraphs, and inline **bold** / `code`.
//! Every block uses `selectable_text` so users can drag-highlight any substring and press `Cmd+C`.

use crate::input::selectable_text;
use crate::tokens::{RADIUS_INPUT_MD, RADIUS_PILL};
use gpui::{
    AnyElement, App, ClipboardItem, ElementId, FontWeight, HighlightStyle, Hsla, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, StyledText, Window, div, px,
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

fn render_code_block(
    prefix: &str,
    block_idx: usize,
    lang: &str,
    body: String,
    c: &Colors,
    window: Option<&mut Window>,
    cx: Option<&mut App>,
) -> AnyElement {
    let copy_body = body.clone();
    let lang_label = if lang.trim().is_empty() { "code".to_string() } else { lang.trim().to_string() };
    let copy_id = SharedString::from(format!("{prefix}-copy-code-{block_idx}"));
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
                .child(
                    div()
                        .id(copy_id)
                        .px_2()
                        .py_0p5()
                        .rounded(px(RADIUS_PILL))
                        .border_1()
                        .border_color(c.border)
                        .text_xs()
                        .text_color(c.text)
                        .cursor_pointer()
                        .child("코드 복사")
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_body.clone()));
                        }),
                ),
        )
        .child(div().w_full().min_w_0().flex_shrink_0().px_3().py_2().text_sm().font_family(c.mono).child(body_el))
        .into_any_element()
}

/// Stateless block splitter (kept for unit tests without a GPUI `Window`).
pub fn render(src: &str, c: &Colors) -> Vec<AnyElement> {
    render_internal("md", src, c, None, None)
}

/// Interactive Markdown renderer with full drag-to-select (`Cmd+C`) and per-code-block copy buttons.
pub fn render_selectable(prefix: &str, src: &str, c: &Colors, window: &mut Window, cx: &mut App) -> Vec<AnyElement> {
    render_internal(prefix, src, c, Some(window), Some(cx))
}

fn render_internal(
    prefix: &str,
    src: &str,
    c: &Colors,
    mut window: Option<&mut Window>,
    mut cx: Option<&mut App>,
) -> Vec<AnyElement> {
    let mut out: Vec<AnyElement> = vec![];
    let mut para: Vec<&str> = vec![];
    let mut code: Option<(String, Vec<&str>)> = None;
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

    let flush = |para: &mut Vec<&str>,
                 out: &mut Vec<AnyElement>,
                 seq: &mut usize,
                 window: &mut Option<&mut Window>,
                 cx: &mut Option<&mut App>| {
        if !para.is_empty() {
            let joined = para.join("\n");
            let child = mk_inline(seq, &joined, window, cx);
            out.push(div().w_full().min_w_0().flex_shrink_0().child(child).into_any_element());
            para.clear();
        }
    };

    for line in src.lines() {
        if let Some((lang, block)) = code.as_mut() {
            if line.trim_start().starts_with("```") {
                let body = block.join("\n");
                let lang_owned = lang.clone();
                let idx = seq;
                seq += 1;
                out.push(render_code_block(
                    prefix,
                    idx,
                    &lang_owned,
                    body,
                    c,
                    window.as_deref_mut(),
                    cx.as_deref_mut(),
                ));
                code = None;
            } else {
                block.push(line);
            }
            continue;
        }
        let trimmed = line.trim_start();
        if let Some(fence_rest) = trimmed.strip_prefix("```") {
            flush(&mut para, &mut out, &mut seq, &mut window, &mut cx);
            code = Some((fence_rest.trim().to_string(), vec![]));
        } else if let Some(h) =
            trimmed.strip_prefix("### ").or(trimmed.strip_prefix("## ")).or(trimmed.strip_prefix("# "))
        {
            flush(&mut para, &mut out, &mut seq, &mut window, &mut cx);
            let child = mk_inline(&mut seq, h, &mut window, &mut cx);
            out.push(
                div()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .mt_1()
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(17.))
                    .child(child)
                    .into_any_element(),
            );
        } else if let Some(quote) = trimmed.strip_prefix("> ") {
            flush(&mut para, &mut out, &mut seq, &mut window, &mut cx);
            let child = mk_inline(&mut seq, quote, &mut window, &mut cx);
            out.push(
                div()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .pl_3()
                    .border_l_2()
                    .border_color(c.border)
                    .text_color(c.muted)
                    .child(child)
                    .into_any_element(),
            );
        } else if let Some(item) = trimmed.strip_prefix("- ").or(trimmed.strip_prefix("* ")) {
            flush(&mut para, &mut out, &mut seq, &mut window, &mut cx);
            let child = mk_inline(&mut seq, item, &mut window, &mut cx);
            out.push(
                div()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .flex()
                    .gap_2()
                    .pl_2()
                    .child(div().flex_none().text_color(c.muted).child("•"))
                    .child(div().flex_1().min_w_0().child(child))
                    .into_any_element(),
            );
        } else if let Some((n, item)) =
            trimmed.split_once(". ").filter(|(n, _)| !n.is_empty() && n.chars().all(|ch| ch.is_ascii_digit()))
        {
            flush(&mut para, &mut out, &mut seq, &mut window, &mut cx);
            let child = mk_inline(&mut seq, item, &mut window, &mut cx);
            out.push(
                div()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .flex()
                    .gap_2()
                    .pl_2()
                    .child(div().flex_none().text_color(c.muted).child(format!("{n}.")))
                    .child(div().flex_1().min_w_0().child(child))
                    .into_any_element(),
            );
        } else if trimmed.is_empty() {
            flush(&mut para, &mut out, &mut seq, &mut window, &mut cx);
        } else {
            para.push(line);
        }
    }
    // Render unterminated streaming fences cleanly as a live code block instead of raw backticks (`UX-06`).
    if let Some((lang, block)) = code {
        let idx = seq;
        seq += 1;
        out.push(render_code_block(prefix, idx, &lang, block.join("\n"), c, window.as_deref_mut(), cx.as_deref_mut()));
    }
    flush(&mut para, &mut out, &mut seq, &mut window, &mut cx);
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
}
