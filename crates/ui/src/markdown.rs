//! Small Markdown subset for agent replies: fenced code blocks, headings, list
//! items, paragraphs, and inline **bold** / `code`. Anything else shows as text.
//! ponytail: no tables, links, or nested lists; add a real parser if replies need them.

use gpui::{
    AnyElement, FontWeight, HighlightStyle, Hsla, IntoElement, ParentElement, SharedString, Styled, StyledText, div, px,
};
use std::ops::Range;

pub struct Colors {
    pub code_bg: Hsla,
    pub muted: Hsla,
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

fn text(line: &str, c: &Colors) -> AnyElement {
    let (s, h) = inline(line, c);
    StyledText::new(SharedString::from(s)).with_highlights(h).into_any_element()
}

pub fn render(src: &str, c: &Colors) -> Vec<AnyElement> {
    let mut out: Vec<AnyElement> = vec![];
    let mut para: Vec<&str> = vec![];
    let mut code: Option<Vec<&str>> = None;
    let flush = |para: &mut Vec<&str>, out: &mut Vec<AnyElement>| {
        if !para.is_empty() {
            out.push(div().w_full().min_w_0().child(text(&para.join("\n"), c)).into_any_element());
            para.clear();
        }
    };
    for line in src.lines() {
        if let Some(block) = code.as_mut() {
            if line.trim_start().starts_with("```") {
                let body = block.join("\n");
                out.push(
                    div()
                        .w_full()
                        .min_w_0()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .bg(c.code_bg)
                        .text_sm()
                        .font_family(c.mono)
                        .child(body)
                        .into_any_element(),
                );
                code = None;
            } else {
                block.push(line);
            }
            continue;
        }
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            flush(&mut para, &mut out);
            code = Some(vec![]);
        } else if let Some(h) =
            trimmed.strip_prefix("### ").or(trimmed.strip_prefix("## ")).or(trimmed.strip_prefix("# "))
        {
            flush(&mut para, &mut out);
            out.push(
                div().mt_1().font_weight(FontWeight::BOLD).text_size(px(17.)).child(text(h, c)).into_any_element(),
            );
        } else if let Some(item) = trimmed.strip_prefix("- ").or(trimmed.strip_prefix("* ")) {
            flush(&mut para, &mut out);
            out.push(
                div()
                    .flex()
                    .gap_2()
                    .pl_2()
                    .child(div().flex_none().text_color(c.muted).child("•"))
                    .child(div().flex_1().min_w_0().child(text(item, c)))
                    .into_any_element(),
            );
        } else if let Some((n, item)) =
            trimmed.split_once(". ").filter(|(n, _)| !n.is_empty() && n.chars().all(|ch| ch.is_ascii_digit()))
        {
            flush(&mut para, &mut out);
            out.push(
                div()
                    .flex()
                    .gap_2()
                    .pl_2()
                    .child(div().flex_none().text_color(c.muted).child(format!("{n}.")))
                    .child(div().flex_1().min_w_0().child(text(item, c)))
                    .into_any_element(),
            );
        } else if trimmed.is_empty() {
            flush(&mut para, &mut out);
        } else {
            para.push(line);
        }
    }
    if let Some(block) = code {
        para.extend(std::iter::once("```").chain(block)); // unterminated fence: show as text
    }
    flush(&mut para, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colors() -> Colors {
        Colors { code_bg: gpui::black(), muted: gpui::black(), mono: "Menlo" }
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
    fn blocks() {
        let n =
            render("# Title\n\npara line\nsecond\n\n- a\n- b\n1. one\n```rust\nfn x() {}\n```\nend", &colors()).len();
        // heading, paragraph, 2 bullets, 1 numbered, code block, trailing paragraph
        assert_eq!(n, 7);
    }
}
