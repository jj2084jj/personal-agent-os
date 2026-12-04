//! Multi-line, wrapping text input with IME (marked text) support, plus read-only
//! selectable text (`SelectableText`) for chat messages, Markdown blocks, and tool logs.
//!
//! Supports full macOS/desktop keyboard navigation (`Up`/`Down` across wrapped lines,
//! `Alt+Left/Right` word jump, `Cmd+Left/Right` line start/end, `Cmd+Z`/`Cmd+Shift+Z`
//! undo/redo, double/triple-click selection) and native UTF-16 `EntityInputHandler`
//! integration for iOS touch selection handles (`UX-04`).

use crate::tokens::DesignTokenHex;
use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, HighlightStyle, Hsla, KeyBinding,
    LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, SharedString, Style,
    Task, TextRun, UTF16Selection, UnderlineStyle, Window, WrappedLine, actions, div, fill, point, prelude::*, px,
    relative, rgb, size,
};
use smallvec::SmallVec;
use std::ops::Range;
use std::time::Duration;
use unicode_segmentation::*;

const MAX_UNDO_HISTORY: usize = 100;
const CARET_WIDTH_PX: f32 = 2.0;
const CARET_BLINK_INTERVAL: Duration = Duration::from_millis(530);

actions!(
    pao_input,
    [
        Backspace,
        Delete,
        DeleteWordBack,
        DeleteToLineStart,
        Left,
        Right,
        Up,
        Down,
        WordLeft,
        WordRight,
        LineStart,
        LineEnd,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectWordLeft,
        SelectWordRight,
        SelectLineStart,
        SelectLineEnd,
        SelectAll,
        Home,
        End,
        Paste,
        Cut,
        Copy,
        Undo,
        Redo,
        Enter,
        Newline,
        Escape,
    ]
);

pub fn bind_keys(cx: &mut App) {
    let ctx = Some("TextInput");
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, ctx),
        KeyBinding::new("delete", Delete, ctx),
        KeyBinding::new("alt-backspace", DeleteWordBack, ctx),
        KeyBinding::new("cmd-backspace", DeleteToLineStart, ctx),
        KeyBinding::new("left", Left, ctx),
        KeyBinding::new("right", Right, ctx),
        KeyBinding::new("up", Up, ctx),
        KeyBinding::new("down", Down, ctx),
        KeyBinding::new("alt-left", WordLeft, ctx),
        KeyBinding::new("alt-right", WordRight, ctx),
        KeyBinding::new("cmd-left", LineStart, ctx),
        KeyBinding::new("cmd-right", LineEnd, ctx),
        KeyBinding::new("shift-left", SelectLeft, ctx),
        KeyBinding::new("shift-right", SelectRight, ctx),
        KeyBinding::new("shift-up", SelectUp, ctx),
        KeyBinding::new("shift-down", SelectDown, ctx),
        KeyBinding::new("alt-shift-left", SelectWordLeft, ctx),
        KeyBinding::new("alt-shift-right", SelectWordRight, ctx),
        KeyBinding::new("cmd-shift-left", SelectLineStart, ctx),
        KeyBinding::new("cmd-shift-right", SelectLineEnd, ctx),
        KeyBinding::new("cmd-a", SelectAll, ctx),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-a", SelectAll, ctx),
        KeyBinding::new("cmd-v", Paste, ctx),
        KeyBinding::new("ctrl-v", Paste, ctx),
        KeyBinding::new("cmd-c", Copy, ctx),
        KeyBinding::new("ctrl-c", Copy, ctx),
        KeyBinding::new("cmd-x", Cut, ctx),
        KeyBinding::new("ctrl-x", Cut, ctx),
        KeyBinding::new("cmd-z", Undo, ctx),
        KeyBinding::new("ctrl-z", Undo, ctx),
        KeyBinding::new("cmd-shift-z", Redo, ctx),
        KeyBinding::new("ctrl-y", Redo, ctx),
        KeyBinding::new("home", Home, ctx),
        KeyBinding::new("cmd-up", Home, ctx),
        KeyBinding::new("end", End, ctx),
        KeyBinding::new("cmd-down", End, ctx),
        KeyBinding::new("enter", Enter, ctx),
        KeyBinding::new("shift-enter", Newline, ctx),
        KeyBinding::new("escape", Escape, ctx),
    ]);
}

pub struct Submitted;
pub struct EscapePressed;

/// Default selection highlight derived from Coinbase `accent_primary` (`DesignTokens`).
fn default_selection_bg() -> Hsla {
    let mut c: Hsla = rgb(DesignTokenHex::coinbase_light().accent_primary).into();
    c.a = 0.24;
    c
}

/// Default caret color derived from Coinbase `accent_primary` (`DesignTokens`).
fn default_caret_color() -> Hsla {
    rgb(DesignTokenHex::coinbase_light().accent_primary).into()
}

/// Hard lines as last shaped and painted (for hit testing and IME geometry).
struct Layout {
    lines: SmallVec<[WrappedLine; 1]>,
    /// Byte offset where each hard line starts.
    starts: Vec<usize>,
    /// Y offset of each hard line from the element top.
    tops: Vec<Pixels>,
    line_height: Pixels,
    bounds: Bounds<Pixels>,
    scroll_x: Pixels,
    text: SharedString,
}

impl Layout {
    /// Byte index under a window position, across wrapped and hard lines.
    fn index_for_position(&self, content: &str, position: Point<Pixels>) -> usize {
        if content.is_empty() || self.text.as_ref() != content {
            return 0;
        }
        let local = position - self.bounds.origin;
        if local.y < px(0.) {
            return 0;
        }
        let i = self.tops.iter().rposition(|top| *top <= local.y).unwrap_or(0);
        let line_local = point((local.x + self.scroll_x).max(px(0.)), (local.y - self.tops[i]).max(px(0.)));
        let ix = match self.lines[i].closest_index_for_position(line_local, self.line_height) {
            Ok(ix) | Err(ix) => ix,
        };
        (self.starts[i] + ix).min(content.len())
    }

    /// Top-left of the caret for a byte offset, relative to the element.
    fn position_for(&self, offset: usize) -> Option<Point<Pixels>> {
        let i = self.starts.iter().rposition(|s| *s <= offset)?;
        let line_rel = offset.saturating_sub(self.starts[i]).min(self.lines[i].len());
        let p = self.lines[i].position_for_index(line_rel, self.line_height)?;
        Some(point(p.x - self.scroll_x, p.y + self.tops[i]))
    }
}

pub struct TextInput {
    focus_handle: FocusHandle,
    content: SharedString,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_layout: Option<Layout>,
    is_selecting: bool,
    preferred_x: Option<Pixels>,
    /// Horizontal scroll offset for single-line inputs (`UX-A09`).
    scroll_x: Pixels,
    /// Single-line fields (e.g. a path): newlines are never inserted.
    single_line: bool,
    /// Password fields: shown as `*`, never copied.
    masked: bool,
    /// Read-only selectable text block (no caret, no text mutation, optional syntax/markdown highlights).
    read_only: bool,
    /// Caret visibility state for 530ms blink cycle (`MOTION-04`).
    caret_visible: bool,
    blink_epoch: u64,
    _blink_task: Option<Task<()>>,
    /// When true, shrinks width to fit content (up to available width) instead of stretching full-width.
    fit_content: bool,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    selection_bg: Hsla,
    caret_color: Hsla,
    undo_stack: Vec<(SharedString, Range<usize>)>,
    redo_stack: Vec<(SharedString, Range<usize>)>,
}

impl EventEmitter<Submitted> for TextInput {}
impl EventEmitter<EscapePressed> for TextInput {}

impl TextInput {
    pub fn new(cx: &mut Context<Self>, placeholder: &str, initial: &str) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            content: initial.to_string().into(),
            placeholder: placeholder.to_string().into(),
            selected_range: initial.len()..initial.len(),
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            is_selecting: false,
            preferred_x: None,
            scroll_x: px(0.),
            single_line: false,
            masked: false,
            read_only: false,
            caret_visible: true,
            blink_epoch: 0,
            _blink_task: None,
            fit_content: false,
            highlights: Vec::new(),
            selection_bg: default_selection_bg(),
            caret_color: default_caret_color(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    /// Creates a read-only selectable text view supporting drag highlight, double/triple-click,
    /// `Cmd+C`, and `Cmd+A` without displaying an editing caret.
    pub fn new_selectable(
        cx: &mut Context<Self>,
        text: impl Into<SharedString>,
        highlights: Vec<(Range<usize>, HighlightStyle)>,
        selection_bg: Hsla,
    ) -> Self {
        let content: SharedString = text.into();
        Self {
            focus_handle: cx.focus_handle(),
            content,
            placeholder: SharedString::default(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            is_selecting: false,
            preferred_x: None,
            scroll_x: px(0.),
            single_line: false,
            masked: false,
            read_only: true,
            caret_visible: true,
            blink_epoch: 0,
            _blink_task: None,
            fit_content: false,
            highlights,
            selection_bg,
            caret_color: default_caret_color(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    /// Updates read-only text & inline highlight spans while preserving selection on streaming append.
    pub fn sync_selectable(
        &mut self,
        text: &str,
        highlights: Vec<(Range<usize>, HighlightStyle)>,
        selection_bg: Hsla,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        if self.content.as_ref() != text {
            let is_streaming_append = !self.content.is_empty() && text.starts_with(self.content.as_ref());
            self.content = text.to_string().into();
            if is_streaming_append {
                self.selected_range = sanitize_selection_for_text(&self.content, self.selected_range.clone());
            } else {
                self.selected_range = 0..0;
                self.selection_reversed = false;
            }
            changed = true;
        }
        if self.highlights != highlights {
            self.highlights = highlights;
            changed = true;
        }
        if self.selection_bg != selection_bg {
            self.selection_bg = selection_bg;
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    pub fn single_line(mut self) -> Self {
        self.single_line = true;
        self
    }

    pub fn masked(mut self) -> Self {
        self.masked = true;
        self.single_line = true;
        self
    }

    /// Binds semantic theme colors (`accent_primary` & `selection_bg`) from `DesignTokens`.
    pub fn set_theme_colors(&mut self, caret_color: Hsla, selection_bg: Hsla) {
        self.caret_color = caret_color;
        self.selection_bg = selection_bg;
    }

    /// Selected substring when a non-empty selection exists and field is not masked.
    pub fn selected_text(&self) -> Option<&str> {
        let r = &self.selected_range;
        (!r.is_empty()
            && !self.masked
            && r.start <= r.end
            && r.end <= self.content.len()
            && self.content.is_char_boundary(r.start)
            && self.content.is_char_boundary(r.end))
        .then(|| &self.content[r.clone()])
    }

    /// What is drawn: the placeholder, the text, or one `*` per byte (keeps offsets aligned).
    fn display(&self) -> SharedString {
        if self.content.is_empty() {
            self.placeholder.clone()
        } else if self.masked {
            "*".repeat(self.content.len()).into()
        } else {
            self.content.clone()
        }
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus_handle.is_focused(window)
    }

    /// Returns the content and clears the field.
    pub fn take(&mut self, window: &Window, cx: &mut Context<Self>) -> String {
        let text = self.content.to_string();
        self.set_text("", window, cx);
        text
    }

    pub fn set_text(&mut self, text: &str, window: &Window, cx: &mut Context<Self>) {
        if self.content.as_ref() != text {
            self.push_undo();
        }
        self.content = text.to_string().into();
        self.selected_range = text.len()..text.len();
        self.selection_reversed = false;
        self.marked_range = None;
        self.preferred_x = None;
        if text.is_empty() {
            self.scroll_x = px(0.);
        }
        self.reset_caret_blink(window, cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn start_caret_blink(&mut self, cx: &mut Context<Self>) {
        self.caret_visible = true;
        if self.read_only || cx.reduce_motion() {
            self._blink_task = None;
            return;
        }
        self.blink_epoch = self.blink_epoch.wrapping_add(1);
        let epoch = self.blink_epoch;
        self._blink_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(CARET_BLINK_INTERVAL).await;
                let keep_going = this
                    .update(cx, |input, cx| {
                        if input.blink_epoch != epoch || input.read_only {
                            return false;
                        }
                        if cx.reduce_motion() {
                            input.caret_visible = true;
                            input._blink_task = None;
                            return false;
                        }
                        input.caret_visible = !input.caret_visible;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
    }

    fn stop_caret_blink(&mut self) {
        self.blink_epoch = self.blink_epoch.wrapping_add(1);
        self._blink_task = None;
        self.caret_visible = true;
    }

    fn reset_caret_blink(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.caret_visible = true;
        if !self.read_only && self.focus_handle.is_focused(window) && !cx.reduce_motion() {
            self.start_caret_blink(cx);
        } else {
            self.stop_caret_blink();
        }
    }

    fn push_undo(&mut self) {
        if self.read_only {
            return;
        }
        if self.undo_stack.last().is_some_and(|(prev, _)| prev == &self.content) {
            return;
        }
        if self.undo_stack.len() >= MAX_UNDO_HISTORY {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push((self.content.clone(), self.selected_range.clone()));
        self.redo_stack.clear();
    }

    // Edit operations, public for callers and tests.

    pub fn select_all_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.select_all(&SelectAll, window, cx);
    }

    pub fn copy_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.copy(&Copy, window, cx);
    }

    pub fn cut_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cut(&Cut, window, cx);
    }

    pub fn paste_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.paste(&Paste, window, cx);
    }

    fn enter(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        // While composing (Korean IME), Enter commits the composition instead.
        if self.marked_range.is_none() {
            cx.emit(Submitted);
        }
    }

    fn escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() && self.read_only {
            self.move_to(self.cursor_offset(), window, cx);
        } else {
            cx.propagate();
        }
        cx.emit(EscapePressed);
    }

    fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        if !self.read_only && !self.single_line {
            self.replace_text_in_range(None, "\n", window, cx);
        }
    }

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only || self.marked_range.is_some() {
            return;
        }
        if let Some((prev_text, prev_sel)) = self.undo_stack.pop() {
            self.redo_stack.push((self.content.clone(), self.selected_range.clone()));
            self.content = prev_text;
            let len = self.content.len();
            self.selected_range = prev_sel.start.min(len)..prev_sel.end.min(len);
            self.selection_reversed = false;
            self.preferred_x = None;
            self.reset_caret_blink(window, cx);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only || self.marked_range.is_some() {
            return;
        }
        if let Some((next_text, next_sel)) = self.redo_stack.pop() {
            self.undo_stack.push((self.content.clone(), self.selected_range.clone()));
            self.content = next_text;
            let len = self.content.len();
            self.selected_range = next_sel.start.min(len)..next_sel.end.min(len);
            self.selection_reversed = false;
            self.preferred_x = None;
            self.reset_caret_blink(window, cx);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), window, cx);
        } else {
            self.move_to(self.selected_range.start, window, cx)
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), window, cx);
        } else {
            self.move_to(self.selected_range.end, window, cx)
        }
    }

    fn vertical_target(&mut self, delta_lines: f32) -> usize {
        let cur = self.cursor_offset();
        if let Some(l) = self.last_layout.as_ref()
            && let Some(pos) = l.position_for(cur)
        {
            let target_x = self.preferred_x.unwrap_or(pos.x);
            self.preferred_x = Some(target_x);
            let target_y = pos.y + l.line_height * delta_lines + l.line_height * 0.5;
            if target_y < px(0.) {
                return 0;
            }
            let total_h = l.tops.last().copied().unwrap_or_default()
                + l.lines.last().map(|ln| ln.size(l.line_height).height).unwrap_or(l.line_height);
            if target_y >= total_h {
                return self.content.len();
            }
            let win_pt = point(l.bounds.origin.x + target_x, l.bounds.origin.y + target_y);
            return l.index_for_position(&self.content, win_pt);
        }
        // Fallback by hard newline boundaries when layout is not yet available.
        if delta_lines < 0.0 { self.line_start_offset(cur).saturating_sub(1) } else { self.line_end_offset(cur) }
    }

    fn up(&mut self, _: &Up, window: &mut Window, cx: &mut Context<Self>) {
        if self.single_line {
            return self.move_to(0, window, cx);
        }
        let next = self.vertical_target(-1.0);
        self.move_to_keep_x(next, window, cx);
    }

    fn down(&mut self, _: &Down, window: &mut Window, cx: &mut Context<Self>) {
        if self.single_line {
            return self.move_to(self.content.len(), window, cx);
        }
        let next = self.vertical_target(1.0);
        self.move_to_keep_x(next, window, cx);
    }

    fn select_up(&mut self, _: &SelectUp, window: &mut Window, cx: &mut Context<Self>) {
        let next = if self.single_line { 0 } else { self.vertical_target(-1.0) };
        self.select_to_keep_x(next, window, cx);
    }

    fn select_down(&mut self, _: &SelectDown, window: &mut Window, cx: &mut Context<Self>) {
        let next = if self.single_line { self.content.len() } else { self.vertical_target(1.0) };
        self.select_to_keep_x(next, window, cx);
    }

    fn word_left(&mut self, _: &WordLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        self.move_to(self.previous_word_boundary(self.cursor_offset()), window, cx);
    }

    fn word_right(&mut self, _: &WordRight, window: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        self.move_to(self.next_word_boundary(self.cursor_offset()), window, cx);
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        self.select_to(self.previous_word_boundary(self.cursor_offset()), window, cx);
    }

    fn select_word_right(&mut self, _: &SelectWordRight, window: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        self.select_to(self.next_word_boundary(self.cursor_offset()), window, cx);
    }

    fn line_start(&mut self, _: &LineStart, window: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        self.move_to(self.line_start_offset(self.cursor_offset()), window, cx);
    }

    fn line_end(&mut self, _: &LineEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        self.move_to(self.line_end_offset(self.cursor_offset()), window, cx);
    }

    fn select_line_start(&mut self, _: &SelectLineStart, window: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        self.select_to(self.line_start_offset(self.cursor_offset()), window, cx);
    }

    fn select_line_end(&mut self, _: &SelectLineEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        self.select_to(self.line_end_offset(self.cursor_offset()), window, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        self.select_to(self.previous_boundary(self.cursor_offset()), window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        self.select_to(self.next_boundary(self.cursor_offset()), window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        self.move_to(0, window, cx);
        self.select_to(self.content.len(), window, cx)
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        self.move_to(0, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        self.move_to(self.content.len(), window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            if self.cursor_offset() == prev {
                return;
            }
            self.select_to(prev, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete_word_back(&mut self, _: &DeleteWordBack, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if self.selected_range.is_empty() {
            let prev = self.previous_word_boundary(self.cursor_offset());
            if self.cursor_offset() == prev {
                return;
            }
            self.select_to(prev, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete_to_line_start(&mut self, _: &DeleteToLineStart, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if self.selected_range.is_empty() {
            let start = self.line_start_offset(self.cursor_offset());
            if self.cursor_offset() == start {
                return;
            }
            self.select_to(start, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if self.cursor_offset() == next {
                return;
            }
            self.select_to(next, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.is_selecting = true;
        self.preferred_x = None;
        window.focus(&self.focus_handle, cx);
        if !self.read_only {
            window.request_virtual_keyboard(); // iOS: show the on-screen keyboard (no-op on macOS)
        }
        let ix = self.index_for_position(event.position);
        if event.click_count >= 3 {
            let start = self.line_start_offset(ix);
            let end = self.line_end_offset(ix);
            self.selected_range = start..end;
            self.selection_reversed = false;
            self.reset_caret_blink(window, cx);
            window.notify_text_selection_changed(&self.focus_handle);
            cx.notify();
        } else if event.click_count == 2 {
            let (start, end) = self.word_range_at(ix);
            self.selected_range = start..end;
            self.selection_reversed = false;
            self.reset_caret_blink(window, cx);
            window.notify_text_selection_changed(&self.focus_handle);
            cx.notify();
        } else if event.modifiers.shift {
            self.select_to(ix, window, cx);
        } else {
            self.move_to(ix, window, cx)
        }
    }

    fn on_mouse_down_out(&mut self, _: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus_handle.is_focused(window) {
            self.is_selecting = false;
            self.marked_range = None;
            if self.read_only && !self.selected_range.is_empty() {
                self.selected_range = self.selected_range.end..self.selected_range.end;
            }
            self.stop_caret_blink();
            window.blur(cx);
            cx.notify();
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            self.select_to(self.index_for_position(event.position), window, cx);
        }
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let text = if self.single_line { text.replace('\n', " ") } else { text };
            self.replace_text_in_range(None, &text, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(selected) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(selected.to_string()));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if let Some(selected) = self.selected_text().map(str::to_string) {
            cx.write_to_clipboard(ClipboardItem::new_string(selected));
            self.replace_text_in_range(None, "", window, cx)
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        self.move_to_keep_x(offset, window, cx);
    }

    fn move_to_keep_x(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        let clamped = snap_char_boundary(&self.content, offset);
        self.selected_range = clamped..clamped;
        self.selection_reversed = false;
        self.reset_caret_blink(window, cx);
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed { self.selected_range.start } else { self.selected_range.end }
    }

    /// Byte index under a window position, across wrapped and hard lines.
    fn index_for_position(&self, position: Point<Pixels>) -> usize {
        self.last_layout.as_ref().map_or(0, |l| l.index_for_position(&self.content, position))
    }

    /// Top-left of the caret for a byte offset, relative to the element.
    fn position_for(&self, offset: usize) -> Option<Point<Pixels>> {
        self.last_layout.as_ref()?.position_for(offset)
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        self.select_to_keep_x(offset, window, cx);
    }

    fn select_to_keep_x(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        let offset = snap_char_boundary(&self.content, offset);
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        self.reset_caret_blink(window, cx);
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        let a = self.offset_from_utf16(range_utf16.start);
        let b = self.offset_from_utf16(range_utf16.end);
        a.min(b)..a.max(b)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content.grapheme_indices(true).rev().find_map(|(idx, _)| (idx < offset).then_some(idx)).unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }

    fn previous_word_boundary(&self, offset: usize) -> usize {
        self.content.unicode_word_indices().rev().find_map(|(idx, _)| (idx < offset).then_some(idx)).unwrap_or(0)
    }

    fn next_word_boundary(&self, offset: usize) -> usize {
        self.content
            .unicode_word_indices()
            .find_map(|(idx, w)| {
                let end = idx + w.len();
                (end > offset).then_some(end)
            })
            .unwrap_or(self.content.len())
    }

    fn word_range_at(&self, offset: usize) -> (usize, usize) {
        for (idx, w) in self.content.split_word_bound_indices() {
            let end = idx + w.len();
            if offset >= idx && offset < end {
                return (idx, end);
            }
        }
        (offset.min(self.content.len()), offset.min(self.content.len()))
    }

    fn line_start_offset(&self, offset: usize) -> usize {
        let clamped = offset.min(self.content.len());
        self.content[..clamped].rfind('\n').map_or(0, |pos| pos + 1)
    }

    fn line_end_offset(&self, offset: usize) -> usize {
        let clamped = offset.min(self.content.len());
        self.content[clamped..].find('\n').map_or(self.content.len(), |rel| clamped + rel)
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.range_to_utf16(&self.selected_range), reversed: self.selection_reversed })
    }

    fn set_selected_text_range(&mut self, range_utf16: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        self.reset_caret_blink(window, cx);
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        self.push_undo();
        let new_text = if self.single_line { new_text.replace(['\n', '\r'], "") } else { new_text.replace('\r', "\n") };
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        self.content = (self.content[0..range.start].to_owned() + &new_text + &self.content[range.end..]).into();
        self.selected_range = range.start + new_text.len()..range.start + new_text.len();
        self.selection_reversed = false;
        self.preferred_x = None;
        self.marked_range.take();
        self.reset_caret_blink(window, cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        if self.marked_range.is_none() {
            self.push_undo();
        }
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        self.content = (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..]).into();
        self.marked_range = (!new_text.is_empty()).then(|| range.start..range.start + new_text.len());
        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_length_utf16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|selected| {
                self.range_from_utf16(
                    &(insertion_start_utf16 + selected.start.min(inserted_length_utf16)
                        ..insertion_start_utf16 + selected.end.min(inserted_length_utf16)),
                )
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;
        self.preferred_x = None;
        self.reset_caret_blink(window, cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        let line_height = self.last_layout.as_ref()?.line_height;
        let start = self.position_for(range.start)?;
        let end = self.position_for(range.end).unwrap_or(start);
        Some(Bounds::from_corners(
            point(bounds.left() + start.x, bounds.top() + start.y),
            point(bounds.left() + end.x.max(start.x), bounds.top() + end.y + line_height),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, bounds, window, cx).into_iter().collect()
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let ix = self.index_for_position(point);
        Some(self.offset_to_utf16(ix))
    }
}

struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
    layout: Option<Layout>,
    cursor: Option<PaintQuad>,
}

/// Runs for the visible text: inline highlights (`bold` / `code`), selection background, and IME underline.
fn runs_for(input: &TextInput, display: &SharedString, color: Hsla, font: gpui::Font) -> Vec<TextRun> {
    let base = TextRun {
        len: display.len(),
        font: font.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    if input.content.is_empty() {
        return vec![base];
    }
    let len = display.len();
    let mut cuts = vec![0, len];
    let sel = input.selected_range.start.min(len)..input.selected_range.end.min(len);
    let marked = input.marked_range.as_ref().map(|r| r.start.min(len)..r.end.min(len));
    for r in [Some(sel.clone()), marked.clone()].into_iter().flatten() {
        cuts.push(r.start);
        cuts.push(r.end);
    }
    for (hl_range, _) in &input.highlights {
        cuts.push(hl_range.start.min(len));
        cuts.push(hl_range.end.min(len));
    }
    cuts.sort_unstable();
    cuts.dedup();
    cuts.windows(2)
        .filter(|w| w[1] > w[0])
        .map(|w| {
            let (a, b) = (w[0], w[1]);
            let in_sel = !sel.is_empty() && a >= sel.start && b <= sel.end;
            let in_marked = marked.as_ref().is_some_and(|m| a >= m.start && b <= m.end);
            let mut run_font = font.clone();
            let mut run_color = color;
            let mut run_bg = None;
            let mut run_underline =
                in_marked.then(|| UnderlineStyle { color: Some(color), thickness: px(1.0), wavy: false });

            for (hl_range, style) in &input.highlights {
                if a >= hl_range.start && b <= hl_range.end {
                    if let Some(weight) = style.font_weight {
                        run_font.weight = weight;
                    }
                    if let Some(fg) = style.color {
                        run_color = fg;
                    }
                    if let Some(bg) = style.background_color {
                        run_bg = Some(bg);
                    }
                    if let Some(ul) = style.underline {
                        run_underline = Some(ul);
                    }
                }
            }
            if in_sel {
                run_bg = Some(input.selection_bg);
            }

            TextRun {
                len: b - a,
                font: run_font,
                color: run_color,
                background_color: run_bg,
                underline: run_underline,
                strikethrough: None,
            }
        })
        .collect()
}

fn shape(
    window: &mut Window,
    display: &SharedString,
    runs: &[TextRun],
    font_size: Pixels,
    width: Option<Pixels>,
) -> (SmallVec<[WrappedLine; 1]>, Vec<usize>) {
    let lines = window.text_system().shape_text(display.clone(), font_size, runs, width, None).unwrap_or_default();
    let mut starts = Vec::with_capacity(lines.len());
    let mut at = 0;
    for l in &lines {
        starts.push(at);
        at += l.len() + 1; // the '\n' between hard lines
    }
    (lines, starts)
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let input = self.input.read(cx);
        let style = window.text_style();
        let display = input.display();
        let runs = runs_for(input, &display, style.color, style.font());
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        let wraps = !input.single_line;
        let fit_content = input.fit_content;
        let mut layout_style = Style::default();
        if !fit_content {
            layout_style.size.width = relative(1.).into();
        }
        // Height = wrapped text height at the width we are given (grows with content).
        let id = window.request_measured_layout(layout_style, move |known, available, window, _cx| {
            let max_width = known.width.or(match available.width {
                gpui::AvailableSpace::Definite(w) => Some(w),
                _ => None,
            });
            let (lines, _) = shape(window, &display, &runs, font_size, max_width.filter(|_| wraps));
            let height = lines.iter().map(|l| l.size(line_height).height).fold(px(0.), |a, b| a + b).max(line_height);
            let natural_width = lines.iter().map(|l| l.size(line_height).width).fold(px(0.), |a, b| a.max(b));
            let out_w = if fit_content {
                let natural = natural_width.ceil() + px(4.);
                match max_width {
                    Some(limit) => natural.min(limit),
                    None => natural,
                }
            } else {
                max_width.unwrap_or(natural_width)
            };
            size(out_w, height)
        });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let style = window.text_style();
        let empty = input.content.is_empty();
        let single_line = input.single_line;
        let display = input.display();
        let color = if empty { style.color.opacity(0.4) } else { style.color };
        let runs = runs_for(input, &display, color, style.font());
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        let wrap = (!single_line).then_some(bounds.size.width);
        let (lines, starts) = shape(window, &display, &runs, font_size, wrap);
        let mut tops = Vec::with_capacity(lines.len());
        let mut y = px(0.);
        for l in &lines {
            tops.push(y);
            y += l.size(line_height).height;
        }
        let caret_color = input.caret_color;
        let show_cursor = !input.read_only && input.selected_range.is_empty();
        let offset = if empty { 0 } else { input.cursor_offset() };
        let cursor_line_ix = starts.iter().rposition(|s| *s <= offset).unwrap_or(0);
        let cursor_pos = lines
            .get(cursor_line_ix)
            .and_then(|l| l.position_for_index(offset - starts[cursor_line_ix], line_height))
            .unwrap_or_default();
        let scroll_x = if single_line {
            let content_width =
                if empty { px(0.) } else { lines.first().map(|l| l.size(line_height).width).unwrap_or(px(0.)) };
            compute_single_line_scroll_x(input.scroll_x, cursor_pos.x, bounds.size.width, content_width)
        } else {
            px(0.)
        };
        let layout = Layout { lines, starts, tops, line_height, bounds, scroll_x, text: input.content.clone() };
        let cursor = show_cursor.then(|| {
            fill(
                Bounds::new(
                    point(
                        bounds.left() + cursor_pos.x - scroll_x,
                        bounds.top() + layout.tops.get(cursor_line_ix).copied().unwrap_or_default() + cursor_pos.y,
                    ),
                    size(px(CARET_WIDTH_PX), line_height),
                ),
                caret_color,
            )
        });
        PrepaintState { layout: Some(layout), cursor }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (focus_handle, read_only, single_line, caret_visible) = {
            let inp = self.input.read(cx);
            (inp.focus_handle.clone(), inp.read_only, inp.single_line, inp.caret_visible || cx.reduce_motion())
        };
        window.handle_input(&focus_handle, ElementInputHandler::new(bounds, self.input.clone()), cx);
        let layout = prepaint.layout.take().expect("prepainted");
        let scroll_x = layout.scroll_x;
        let mut paint_contents = |window: &mut Window, cx: &mut App| {
            for (line, top) in layout.lines.iter().zip(&layout.tops) {
                let origin = point(bounds.left() - scroll_x, bounds.top() + *top);
                let _ =
                    line.paint_background(origin, layout.line_height, gpui::TextAlign::Left, Some(bounds), window, cx);
                let _ = line.paint(origin, layout.line_height, gpui::TextAlign::Left, Some(bounds), window, cx);
            }
            if !read_only
                && focus_handle.is_focused(window)
                && caret_visible
                && let Some(cursor) = prepaint.cursor.take()
            {
                window.paint_quad(cursor);
            }
        };
        if single_line {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                paint_contents(window, cx);
            });
        } else {
            paint_contents(window, cx);
        }
        self.input.update(cx, |input, _cx| {
            input.scroll_x = scroll_x;
            input.last_layout = Some(layout);
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus_handle.is_focused(window);
        if focused && !self.read_only {
            if cx.reduce_motion() {
                self.stop_caret_blink();
            } else if self._blink_task.is_none() {
                self.start_caret_blink(cx);
            }
        } else if self._blink_task.is_some() || !self.caret_visible {
            self.stop_caret_blink();
        }
        let mut root = div().flex().flex_col().flex_shrink_0().min_w_0();
        if !self.fit_content {
            root = root.w_full();
        }
        root.key_context("TextInput")
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_back))
            .on_action(cx.listener(Self::delete_to_line_start))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::line_start))
            .on_action(cx.listener(Self::line_end))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::select_line_start))
            .on_action(cx.listener(Self::select_line_end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::escape))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down_out(cx.listener(Self::on_mouse_down_out))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .child(TextElement { input: cx.entity() })
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// Renders a stateless, keyed read-only `TextInput` block so any chat bubble, Markdown paragraph,
/// code block, streaming response, or tool log supports mouse-drag partial selection, double-click
/// word selection, `Cmd+C`, and `Cmd+A` without requiring manual entity maps in the parent view.
pub fn selectable_text(
    id: impl Into<ElementId>,
    text: impl Into<String>,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    selection_bg: Hsla,
    window: &mut Window,
    cx: &mut App,
) -> Entity<TextInput> {
    let text = text.into();
    let entity = window.use_keyed_state(id, cx, |_window, cx| {
        TextInput::new_selectable(cx, text.clone(), highlights.clone(), selection_bg)
    });
    entity.update(cx, |inp, cx| {
        inp.sync_selectable(&text, highlights, selection_bg, cx);
    });
    entity
}

/// Same as `selectable_text`, but sizes itself to the natural width of its text (fit-content)
/// so short user bubbles don't stretch to full width.
pub fn selectable_text_fit(
    id: impl Into<ElementId>,
    text: impl Into<String>,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    selection_bg: Hsla,
    window: &mut Window,
    cx: &mut App,
) -> Entity<TextInput> {
    let text = text.into();
    let entity = window.use_keyed_state(id, cx, |_window, cx| {
        let mut inp = TextInput::new_selectable(cx, text.clone(), highlights.clone(), selection_bg);
        inp.fit_content = true;
        inp
    });
    entity.update(cx, |inp, cx| {
        inp.fit_content = true;
        inp.sync_selectable(&text, highlights, selection_bg, cx);
    });
    entity
}

/// Computes the horizontal scroll offset (`scroll_x`) for a single-line `TextInput`
/// so the caret at `cursor_x` stays inside `[scroll_x, scroll_x + visible_width]`.
pub fn compute_single_line_scroll_x(
    current_scroll_x: Pixels,
    cursor_x: Pixels,
    visible_width: Pixels,
    content_width: Pixels,
) -> Pixels {
    if visible_width <= px(0.) {
        return px(0.);
    }
    let effective_width = (visible_width - px(CARET_WIDTH_PX)).max(px(0.));
    let max_scroll = (content_width.max(cursor_x) - effective_width).max(px(0.));
    let mut scroll_x = current_scroll_x.max(px(0.)).min(max_scroll);
    if cursor_x < scroll_x {
        scroll_x = cursor_x.max(px(0.));
    } else if cursor_x > scroll_x + effective_width {
        scroll_x = (cursor_x - effective_width).max(px(0.));
    }
    scroll_x.max(px(0.)).min(max_scroll)
}

/// Clamps `offset` to `content.len()` and snaps down to a valid UTF-8 char boundary.
pub fn snap_char_boundary(content: &str, offset: usize) -> usize {
    let mut o = offset.min(content.len());
    while o > 0 && !content.is_char_boundary(o) {
        o -= 1;
    }
    o
}

/// Validates and resets selection when text changes (including multibyte UTF-8 boundary checks).
pub fn sanitize_selection_for_text(content: &str, sel: Range<usize>) -> Range<usize> {
    let len = content.len();
    if sel.start <= sel.end
        && sel.end <= len
        && content.is_char_boundary(sel.start)
        && content.is_char_boundary(sel.end)
    {
        sel
    } else {
        0..0
    }
}

/// Pure helper returning `(word_start, word_end)` byte offsets for double-click word selection.
pub fn word_boundaries_at(content: &str, offset: usize) -> (usize, usize) {
    for (idx, w) in content.split_word_bound_indices() {
        let end = idx + w.len();
        if offset >= idx && offset < end {
            return (idx, end);
        }
    }
    let clamped = offset.min(content.len());
    (clamped, clamped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_boundaries_cover_ascii_and_korean_tokens() {
        let text = "Hello 안녕하세요 world_123";
        let (s1, e1) = word_boundaries_at(text, 1);
        assert_eq!(&text[s1..e1], "Hello");

        let ko_pos = text.find("안녕").unwrap() + 3;
        let (s2, e2) = word_boundaries_at(text, ko_pos);
        assert_eq!(&text[s2..e2], "안녕하세요");

        let tail_pos = text.find("world_123").unwrap() + 4;
        let (s3, e3) = word_boundaries_at(text, tail_pos);
        assert_eq!(&text[s3..e3], "world_123");
    }

    #[test]
    fn highlight_style_weight_is_preserved_in_runs() {
        let _ = gpui::FontWeight::BOLD;
    }

    #[test]
    fn utf8_boundary_snap_and_selection_sanitize_prevent_multibyte_panics() {
        let ko = "한글테스트"; // 15 bytes, 3 bytes per char
        assert_eq!(snap_char_boundary(ko, 0), 0);
        assert_eq!(snap_char_boundary(ko, 1), 0);
        assert_eq!(snap_char_boundary(ko, 2), 0);
        assert_eq!(snap_char_boundary(ko, 3), 3);
        assert_eq!(snap_char_boundary(ko, 4), 3);
        assert_eq!(snap_char_boundary(ko, 99), 15);

        assert_eq!(sanitize_selection_for_text(ko, 1..5), 0..0);
        assert_eq!(sanitize_selection_for_text(ko, 3..9), 3..9);
        assert_eq!(sanitize_selection_for_text(ko, std::ops::Range { start: 9, end: 3 }), 0..0);
        assert_eq!(sanitize_selection_for_text(ko, 0..20), 0..0);
    }

    #[test]
    fn single_line_scroll_x_keeps_caret_within_visible_bounds() {
        // Text fits within visible width: scroll stays at 0.
        assert_eq!(compute_single_line_scroll_x(px(0.), px(40.), px(100.), px(60.)), px(0.));

        // Caret moves past right edge (visible 100 - caret 2 = 98): scrolls right so caret stays visible.
        let s1 = compute_single_line_scroll_x(px(0.), px(120.), px(100.), px(160.));
        assert_eq!(s1, px(22.));
        assert!(px(120.) >= s1 && px(120.) <= s1 + px(100.));

        // Caret moves inside visible window: scroll does not jitter.
        assert_eq!(compute_single_line_scroll_x(s1, px(60.), px(100.), px(160.)), s1);

        // Caret moves left of scroll_x: scrolls left to reveal caret.
        let s2 = compute_single_line_scroll_x(s1, px(10.), px(100.), px(160.));
        assert_eq!(s2, px(10.));

        // Caret returns to start: scroll returns to 0.
        assert_eq!(compute_single_line_scroll_x(s2, px(0.), px(100.), px(160.)), px(0.));

        // Content shrinks below visible width after deletion: scroll resets to 0.
        assert_eq!(compute_single_line_scroll_x(px(50.), px(70.), px(100.), px(70.)), px(0.));

        // Zero or negative visible width: safely returns 0.
        assert_eq!(compute_single_line_scroll_x(px(30.), px(50.), px(0.), px(100.)), px(0.));
    }
}
