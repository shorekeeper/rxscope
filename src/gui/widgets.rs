//! Control implementations.
//! Each control declares its own subtree, so a caller cannot leave the container stack unbalanced. Values are passed by mutable reference and the return value reports whether the frame changed them, which is what the caller needs in order to react without diffing the settings.
//! Every text argument is a localization key. An unknown key resolves to itself, so a run time string may be passed through the same call without harm, and widget identity is derived from the key rather than from the resolved text: changing language must not reset focus, folding or scroll position.
//! Fixed size chrome is declared without shrink, which is the layout default. Only the label column of a field opts into shrinking, so a narrow settings panel compresses the text and never the control next to it.

#![allow(dead_code)]

use crate::config::ConfigEnum;
use crate::font::{FontId, FontSystem};
use crate::platform::{CursorKind, Key};
use crate::render::{Color, Rect};

use super::layout::{Align, Dim, Direction, Edges, LayoutNode, Style};
use super::{ButtonKind, CaptionHit, Frame, Icon, Item, Span, TextAlign, WindowButton};

/// What one frame of a text field produced.
/// Two facts rather than one, because the callers want different ones and a single boolean would force the field to guess which.
struct FieldResult {
    changed: bool,
    submitted: bool,
}

/// Quantum a slider snaps to, derived from the displayed precision. Snapping to what is shown removes the case where a value reads as one number and behaves as another.
fn step_for(decimals: usize) -> f32 {
    match decimals {
        0 => 1.0,
        1 => 0.1,
        2 => 0.01,
        3 => 0.001,
        _ => 0.0001,
    }
}

fn quantize(value: f32, origin: f32, step: f32) -> f32 {
    if step <= 0.0 {
        return value;
    }
    origin + ((value - origin) / step).round() * step
}

/// The value alone, without its unit.
/// What a field is seeded with, because the unit is a label rather than part of the number and typing over it would only have to be parsed away again.
fn value_text(value: f32, decimals: usize) -> String {
    format!("{:.*}", decimals, value)
}

/// Reads a number typed into a slider cell.
/// The stated range and quantum are applied, so a value typed and a value dragged are the same set: an entry between two steps is snapped and one outside the range is clamped. Text that is not a number is refused rather than guessed at, which is what makes committing on a press elsewhere safe.
fn parse_value(text: &str, min: f32, max: f32, step: f32) -> Option<f32> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    // A comma is what most keyboard layouts in Europe produce for a decimal point, and the two cannot be confused here: a cell holds one number and no group separators.
    let mut cleaned = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        match ch {
            ',' => cleaned.push('.'),
            ' ' | '\'' | '_' => {}
            other => cleaned.push(other),
        }
    }
    let value: f32 = cleaned.parse().ok()?;
    if !value.is_finite() {
        return None;
    }
    Some(quantize(value.clamp(min, max), min, step))
}

/// What one frame of typing produced.
struct EditOutcome {
    changed: bool,
    submitted: bool,
    cancelled: bool,
}

/// Amount one wheel notch moves a slider.
fn wheel_step(range: f32, step: f32) -> f32 {
    let wanted = range * 0.01;
    let snapped = (wanted / step).round() * step;
    snapped.max(step)
}

/// Pulls a value onto nought when it lands within a detent of it.
fn detent_zero(value: f32, min: f32, max: f32, width: f32) -> f32 {
    if min < 0.0 && max > 0.0 && value.abs() < width {
        0.0
    } else {
        value
    }
}

/// Travel of the zero detent, in pixels of pointer movement.
const DETENT_PIXELS: f32 = 1.5;

/// Letters that form editing chords with control, as the platform reports them: upper case ASCII codes.
const KEY_A: u8 = b'A';
const KEY_C: u8 = b'C';
const KEY_V: u8 = b'V';
const KEY_X: u8 = b'X';
const KEY_Y: u8 = b'Y';
const KEY_Z: u8 = b'Z';

/// Longest text one paste inserts into a line, in bytes. A line is measured in full on every frame it is shown, so its length has to stay bounded.
const PASTE_LIMIT: usize = 4096;

/// Caret and selection anchor of an editable line as byte offsets into its current text, both on character boundaries. A caret beyond the end is the retained way of saying "at the end, nothing selected".
fn caret_range(state: &super::Retained, text: &str) -> (usize, usize) {
    if state.cursor > text.len() {
        return (text.len(), text.len());
    }
    (super::snap(text, state.cursor), super::snap(text, state.select_from))
}

/// Character boundary before an offset, or nought.
fn step_back(text: &str, at: usize) -> usize {
    let mut at = at.saturating_sub(1);
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// Character boundary after an offset, or the end.
fn step_forward(text: &str, at: usize) -> usize {
    let mut at = (at + 1).min(text.len());
    while at < text.len() && !text.is_char_boundary(at) {
        at += 1;
    }
    at
}

/// Removes the selected range and leaves the caret where it began. Returns whether anything was removed.
fn erase_selection(buffer: &mut String, cursor: &mut usize, anchor: &mut usize) -> bool {
    let (low, high) = ((*cursor).min(*anchor), (*cursor).max(*anchor));
    buffer.replace_range(low..high, "");
    (*cursor, *anchor) = (low, low);
    low < high
}

/// Clipboard text made fit for a one line field: surrounding blank space is dropped, line breaks and tabs become spaces, other control characters are removed and the result is cut at `PASTE_LIMIT`.
fn single_line(text: &str) -> String {
    let mut line = String::with_capacity(text.len().min(PASTE_LIMIT));
    for ch in text.trim().chars() {
        if line.len() + ch.len_utf8() > PASTE_LIMIT {
            break;
        }
        match ch {
            '\n' | '\t' => line.push(' '),
            c if c < ' ' || c == '\u{7f}' => {}
            c => line.push(c),
        }
    }
    line
}

/// Range of the word around a byte offset on a character boundary: the run of letters, digits and underscores that touches the offset, or the one character at it where there is no such run.
fn word_around(text: &str, at: usize) -> (usize, usize) {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let start = text[..at].char_indices().rev().take_while(|(_, c)| is_word(*c)).last().map_or(at, |(i, _)| i);
    let end = text[at..].char_indices().find(|(_, c)| !is_word(*c)).map_or(text.len(), |(i, _)| at + i);
    if start == end { (at, step_forward(text, at)) } else { (start, end) }
}

/// Reads a number typed into a cell: a finite real. A comma is read as the decimal point; blanks, apostrophes and underscores between digits are dropped.
fn parse_number(text: &str) -> Option<f64> {
    let cleaned: String = text
        .trim()
        .chars()
        .filter(|c| !matches!(c, ' ' | '\'' | '_'))
        .map(|c| if c == ',' { '.' } else { c })
        .collect();
    cleaned.parse::<f64>().ok().filter(|x| x.is_finite())
}

/// Text a cell shows for a number: the shortest decimal that reads back as the same value, in exponent form outside 1e-4 to 1e9.
fn number_text(x: f64) -> String {
    if x == 0.0 {
        return "0".to_string();
    }
    if (1.0e-4..1.0e9).contains(&x.abs()) { format!("{}", x) } else { format!("{:e}", x) }
}

/// Index of the palette cell at a position measured from the corner of the first cell. Cells are `cell` pixels square and `PALETTE_COLUMNS` to a row; `count` is how many there are.
fn palette_cell(x: f32, y: f32, cell: f32, count: usize) -> Option<usize> {
    if !(x >= 0.0 && y >= 0.0 && cell > 0.0) {
        return None;
    }
    let (column, row) = ((x / cell) as usize, (y / cell) as usize);
    let index = row.saturating_mul(super::PALETTE_COLUMNS).saturating_add(column);
    (column < super::PALETTE_COLUMNS && index < count).then_some(index)
}

/// Place a dragged row of a list comes to, and where its handle then rests.
/// `extents` are the heights of the rows in order, each with the gap behind it, and `index` is the place of the dragged row. `rest` is the pointer position along the list at which the handle rests under the pointer, and `pointer` the position now. The row passes a neighbour once the pointer is more than half the height of that neighbour past the rest; the rest then moves on by that height, which is how far the row itself moved.
fn drag_target(extents: &[f32], index: usize, rest: f32, pointer: f32) -> (usize, f32) {
    if index >= extents.len() {
        return (index, rest);
    }
    let (mut to, mut rest) = (index, rest);
    // One direction only: after a step down the row above is the one just passed, whose height the list as it was declared states elsewhere.
    if pointer > rest {
        while to + 1 < extents.len() && pointer - rest > extents[to + 1] * 0.5 {
            rest += extents[to + 1];
            to += 1;
        }
    } else {
        while to > 0 && rest - pointer > extents[to - 1] * 0.5 {
            rest -= extents[to - 1];
            to -= 1;
        }
    }
    (to, rest)
}

/// Shares of the common step the leading and the trailing edge of a selection mark move by.
const LEAD: f32 = 1.8;
const TRAIL: f32 = 0.6;

/// Moves a selection mark that reaches from `lo` to `hi` toward the stretch `want`. The edge that leads in the direction of travel moves faster than the one that trails, so the mark stretches toward its target and shrinks onto it on arrival. `step` is the share of the remaining way an edge would cover at the common speed; one or more lands the mark at once. An edge within half a pixel of its place is put on it. Returns true while the mark is not at rest.
fn stretch(lo: &mut f32, hi: &mut f32, want: (f32, f32), step: f32) -> bool {
    if step >= 1.0 {
        (*lo, *hi) = want;
        return false;
    }
    let forward = (want.0 - *lo) + (want.1 - *hi) > 0.0;
    let (lead, trail) = ((step * LEAD).min(1.0), step * TRAIL);
    let (rate_lo, rate_hi) = if forward { (trail, lead) } else { (lead, trail) };
    *lo += (want.0 - *lo) * rate_lo;
    *hi += (want.1 - *hi) * rate_hi;
    if (want.0 - *lo).abs() < 0.5 {
        *lo = want.0;
    }
    if (want.1 - *hi).abs() < 0.5 {
        *hi = want.1;
    }
    *lo != want.0 || *hi != want.1
}

/// Interval and step of a parameter slider.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SliderRange {
    pub min: f64,
    pub max: f64,
    /// Distance between the values the slider stops at, counted from `min`. Nought lets it move freely.
    pub step: f64,
}

impl SliderRange {
    /// The value of the interval nearest to `x` that lies on a step. A value that is not a number gives the lower limit. The limits are taken to be in ascending order.
    pub fn snap(&self, x: f64) -> f64 {
        if !(x > self.min) {
            return self.min;
        }
        let x = x.min(self.max);
        if !(self.step > 0.0) {
            return x;
        }
        let stepped = self.min + ((x - self.min) / self.step).round() * self.step;
        // The nearest step may lie beyond the upper limit; the one before it is inside.
        if stepped > self.max { stepped - self.step } else { stepped }
    }
}

/// Breaks text into lines at word boundaries, as byte ranges into the input.
/// Ranges rather than owned strings, so a panel of a few dozen hints does not allocate one string per line on every frame.
/// The character fit is the hard bound and the break is then moved back to the last space inside it: a word split in half is harder to read than a short line, and the whole reason for wrapping is that the alternative loses the end of the sentence altogether.
fn wrap_words(
    fonts: &mut FontSystem,
    text: &str,
    font: FontId,
    px: f32,
    width: f32,
    out: &mut Vec<(usize, usize)>,
) {
    out.clear();
    if text.is_empty() {
        return;
    }
    if width <= 1.0 || fonts.measure(text, font, px) <= width {
        out.push((0, text.len()));
        return;
    }

    let mut start = 0usize;
    while start < text.len() {
        let rest = &text[start..];
        let cut = fonts.fit(rest, font, px, width);
        if cut >= rest.len() {
            out.push((start, text.len()));
            break;
        }

        let mut end = cut;
        if cut > 0 {
            if let Some(space) = rest[..cut].rfind(' ') {
                if space > 0 {
                    end = space;
                }
            }
        }
        if end == 0 {
            // A single word wider than the line, or a line narrower than one character. One character is taken so the loop cannot stall.
            end = rest.chars().next().map(|c| c.len_utf8()).unwrap_or(rest.len());
        }
        out.push((start, start + end));

        // The break consumes the space it landed on, so a line never starts with one.
        let mut next = start + end;
        while next < text.len() && text.as_bytes()[next] == b' ' {
            next += 1;
        }
        if next <= start {
            break;
        }
        start = next;
    }
}

impl<'a> Frame<'a> {
    // ------------------------------------------------------------ containers

    /// Plain container. The caller must call end.
    pub fn begin(&mut self, style: Style) {
        self.ui.push(style, Item::None);
    }

    /// Container with a background and a border.
    pub fn begin_frame(&mut self, style: Style, fill: Color, border: Color) {
        let border_px = self.ui.theme.border_px;
        self.ui.push(style, Item::Frame { fill, border, border_px });
    }

    /// Container that clips whatever its children draw outside its bounds.
    pub fn begin_clipped(&mut self, style: Style, fill: Color, border: Color) {
        let border_px = self.ui.theme.border_px;
        let index = self.ui.push(style, Item::Frame { fill, border, border_px });
        self.ui.nodes[index].clip = true;
    }

    pub fn end(&mut self) {
        self.ui.pop();
    }

    /// Empty node of a stated width, for aligning a row against a gutter.
    pub fn strut(&mut self, width_px: f32) {
        let w = width_px.max(0.0);
        self.ui.add(Style::row().width_px(w), [w, 0.0], Item::None);
    }

    /// Surface with a fixed title strip. The title key also scopes widget identity, so the same key can repeat in another panel.
    pub fn begin_panel(&mut self, title: &str, style: Style) {
        // A data panel takes no inner padding: the spectrum has to reach the frame, otherwise the axis gutters sit inside a second margin.
        let content = Style::column().grow(1.0);
        self.begin_titled(title, style, false, true, content);
    }

    pub fn end_panel(&mut self) {
        self.ui.pop();
        self.ui.pop();
        self.ui.pop_scope();
    }

    /// Boxed group with a foldable header. Returns true while the group is unfolded; end_group must be called either way.
    pub fn begin_group(&mut self, title: &str) -> bool {
        let gap = self.ui.m(self.ui.theme.gap);
        let pad = self.ui.m(self.ui.theme.group_padding);
        let content = Style::column().gap(gap).padding(pad);
        self.begin_titled(title, Style::column(), true, true, content)
    }

    pub fn end_group(&mut self) {
        self.ui.pop();
        self.ui.pop();
        self.ui.pop_scope();
    }

    /// Collapsible surface with a caller supplied size.
    pub fn begin_group_titled(&mut self, title: &str, style: Style, open: bool) -> bool {
        let content = Style::column().grow(1.0);
        self.begin_titled(title, style, true, open, content)
    }

    /// Shared body of the titled containers.
    /// Two nodes are pushed: the box, whose padding is the border alone so the header spans the full width, and a content container that carries the inset the children need. A single node cannot do both.
    fn begin_titled(
        &mut self,
        title: &str,
        style: Style,
        collapsible: bool,
        default_open: bool,
        content: Style,
    ) -> bool {
        let fill = self.ui.theme.surface_dark;
        let border = self.ui.theme.border_strong;
        let border_px = self.ui.theme.border_px;
        let header_h = self.ui.m(self.ui.theme.header_height);

        self.ui.push_scope(title);
        let id = if collapsible { self.ui.id("##header") } else { 0 };

        let mut open = default_open;
        if collapsible {
            self.ui.register_focusable(id);
            let entry = self.ui.retained_of(id);
            open = if entry.seen { entry.open } else { default_open };
            if self.ui.clicked(id, CursorKind::Hand, false) || self.activated(id) {
                open = !open;
            }
            let slot = self.ui.retained_mut(id);
            slot.open = open;
            slot.seen = true;
        }

        let outer = Style {
            direction: Direction::Column,
            padding: Edges::all(self.ui.line(border_px)),
            ..style
        };
        self.ui.push(outer, Item::Frame { fill, border, border_px });

        let span = self.ui.intern_key(title);
        let header = self.ui.add(
            Style::row().height_px(header_h),
            [0.0, header_h],
            Item::Header { text: span, id, collapsible, open, active: false },
        );
        self.ui.last_header = header;

        self.ui.push(content, Item::None);
        open
    }

    /// Marks the group being declared as holding something switched on.
    /// Called after the header rather than passed into it, because a section knows what counts as active and the container does not. Called outside the test on the folded state as well, since the folded case is the only one where the mark carries information.
    pub fn mark_active(&mut self, active: bool) {
        if !active || !self.ui.theme.group_activity {
            return;
        }
        let at = self.ui.last_header;
        if let Some(Item::Header { active: flag, .. }) = self.ui.items.get_mut(at) {
            *flag = true;
        }
    }

    /// Vertically scrolling container.
    pub fn begin_scroll(&mut self, name: &str, mut style: Style) {
        let id = self.ui.id(name);
        let rect = self.ui.prev_rect(id);

        let wheel = self.ui.input.wheel;
        // Claim: a focused slider under the pointer takes the wheel. The claim is tested rather than cleared: it holds only while that slider has the focus and the pointer.
        let (mx, my) = self.ui.input.mouse;
        let claim = self.ui.wheel_claim;
        let claimed = claim != 0 && claim == self.ui.focus && self.ui.prev_rect(claim).contains(mx, my);
        if wheel != 0.0 && !claimed && self.ui.hovered(id, rect) {
            let step = self.ui.m(self.ui.theme.row_height * 3.0);
            let content = self.ui.retained_of(id).content;
            let max = (content - rect.h).max(0.0);
            let entry = self.ui.retained_mut(id);
            entry.scroll = (entry.scroll - wheel * step).clamp(0.0, max);
        }

        // The indicator overlays the right edge, so the content is kept clear of it. The reservation is the bar plus a gutter rather than the bar alone: with the two touching, a value right aligned against that edge reads as truncated whether or not it is.
        let reserved = self.ui.m(self.ui.theme.scrollbar) + self.ui.m(self.ui.theme.scrollbar_gap);
        style.padding.right = style.padding.right.max(reserved);
        style.direction = Direction::Column;
        style.scroll = true;

        let offset = self.ui.retained_of(id).scroll;
        let index = self.ui.push(style, Item::None);
        self.ui.nodes[index].clip = true;
        self.ui.nodes[index].scrollable = true;
        self.ui.nodes[index].scroll = offset;
        self.ui.scroll_nodes.push((index, id));
    }

    pub fn end_scroll(&mut self) {
        self.ui.pop();
    }

    /// Scroll offset and view height of a scrolling container in pixels, as the previous frame left them. Both are nought before its first layout.
    /// For a caller that declares only the rows inside the view. Called in the identity scope the container is declared in.
    pub fn scroll_view(&self, name: &str) -> (f32, f32) {
        let id = self.ui.id(name);
        (self.ui.retained_of(id).scroll, self.ui.prev_rect(id).h)
    }

    /// Moves a scrolling container to an offset along its main axis, in pixels. The offset is bounded by the extent of the content when the frame ends. Called in the identity scope the container is declared in, before the container is declared in the same frame.
    pub fn scroll_to(&mut self, name: &str, offset: f32) {
        let id = self.ui.id(name);
        self.ui.retained_mut(id).scroll = offset.max(0.0);
    }

    /// Moves a scrolling container to the end of its content.
    /// The request is honoured when the frame ends, against the content extent measured in that frame, so content declared in the same frame is included and the view shows it from the next frame on.
    pub fn scroll_to_end(&mut self, name: &str) {
        let id = self.ui.id(name);
        self.ui.retained_mut(id).pin_end = true;
    }

    /// Opens a subtree whose controls are shown but refuse input.
    pub fn begin_disabled(&mut self, disabled: bool) {
        self.ui.begin_disabled(disabled);
    }

    pub fn end_disabled(&mut self) {
        self.ui.end_disabled();
    }

    /// Button that opens a floating panel under it. Returns true while the panel is open; the widgets declared from then until `end_popover` are its content, stacked in a column with the padding, the gap and the width of `style`. `end_popover` is called either way.
    /// The panel stands under the button, or above it where there is no room below, and is as high as its content. It is modal, as an open list is: nothing outside it takes the pointer or is a stop of the keyboard traversal. A press outside it, a press on the button and escape close it, and the press does nothing else. A panel whose button is not declared in a frame is closed.
    /// One panel is open at a time and panels do not nest. The key is the caption of the button and scopes the identity of the content.
    pub fn begin_popover(&mut self, key: &str, style: Style) -> bool {
        let id = self.ui.id(key);
        let enabled = self.ui.enabled();
        self.ui.register_focusable(id);
        let was_open = self.ui.retained_of(id).open && enabled;
        let mut open = was_open;
        if self.ui.clicked(id, CursorKind::Arrow, false) || self.activated(id) {
            open = !open;
        }
        // A list open inside the panel takes its own presses, and a cell being typed into its own escape.
        if open && self.ui.float_owner == id && self.ui.popup_owner == 0 {
            let (x, y) = self.ui.input.mouse;
            let inside = self.ui.float_rect.contains(x, y) || self.ui.prev_rect(id).contains(x, y);
            let escaped = self.ui.edit.is_none() && self.ui.input.key_pressed(Key::Escape);
            if (self.ui.input.left_pressed() && !inside) || escaped {
                open = false;
                self.ui.input.consume_left();
            }
        }
        if was_open && !open {
            // What held the focus inside the panel is no longer declared.
            if self.ui.focus != id {
                self.ui.focus = 0;
                self.ui.focus_is_text = false;
            }
            self.ui.edit = None;
        }
        let slot = self.ui.retained_mut(id);
        slot.open = open;
        slot.seen = true;

        let px = self.ui.ui_px;
        let text_w = {
            let text = self.ui.tr(key);
            self.fonts.measure(text, FontId::Ui, px)
        };
        let pad = self.ui.m(self.ui.theme.padding);
        let h = self.ui.m(self.ui.theme.row_height);
        let span = self.ui.intern_key(key);
        let w = (text_w + pad * 3.5).round();
        let glow = self.ui.highlight(id);
        let item = Item::Button { text: span, id, kind: ButtonKind::Normal, selected: open, glow, enabled };
        let anchor = self.ui.add(Style::row().width_px(w).height_px(h), [w, h], item);

        self.ui.push_scope(key);
        if !open {
            return false;
        }

        // The root of the panel has no parent, so the tree of the window neither lays it out nor draws it.
        let (fill, border, border_px) = (self.ui.theme.surface, self.ui.theme.accent, self.ui.theme.border_px);
        let node = self.ui.nodes.len();
        self.ui.nodes.push(LayoutNode::new(Style { direction: Direction::Column, ..style }, None, [0.0, 0.0]));
        self.ui.items.push(Item::Frame { fill, border, border_px });
        self.ui.nodes[node].clip = true;
        self.ui.stack.push(node);

        // Rows inside are as wide as the panel, whatever the side panel is.
        let field_px = self.ui.field_px;
        if let Dim::Px(width) = style.width {
            self.ui.field_px = (width - style.padding.left - style.padding.right).max(self.ui.m(80.0));
        }
        self.ui.float = Some(super::Float { owner: id, anchor, node, field_px });
        self.ui.in_float = true;
        true
    }

    pub fn end_popover(&mut self) {
        if self.ui.in_float {
            self.ui.in_float = false;
            if let Some(float) = self.ui.float {
                self.ui.field_px = float.field_px;
            }
            self.ui.pop();
        }
        self.ui.pop_scope();
    }

    // ---------------------------------------------------------------- atoms

    pub fn label(&mut self, key: &str) {
        let color = self.ui.theme.text;
        self.label_styled(key, color, FontId::Ui, TextAlign::Left, Style::row().shrink(1.0));
    }

    pub fn label_dim(&mut self, key: &str) {
        let color = self.ui.theme.text_dim;
        self.label_styled(key, color, FontId::Ui, TextAlign::Left, Style::row().shrink(1.0));
    }

    /// Explanatory line inside a group.
    /// Smaller and weaker than a label. A hint set in the same size competes with the caption above it for the same attention, and the operator has to read both to find out which is which.
    /// Broken across lines rather than cut. A hint is the longest string in the panel and is the first thing a translation makes longer; a sentence with its tail replaced by a marker states nothing at all, whereas three short lines state the whole of it.
    pub fn hint(&mut self, key: &str) {
        if !self.ui.theme.hints {
            return;
        }
        let color = self.ui.theme.text_faint;
        let size = self.hint_px();
        let width = self.ui.field_width();

        // The text is copied out so the node list and the string arena may be written while it is being measured.
        let mut text = std::mem::take(&mut self.ui.hint_text);
        text.clear();
        text.push_str(self.ui.tr(key));

        let mut lines = std::mem::take(&mut self.ui.wrap);
        wrap_words(self.fonts, &text, FontId::Ui, size, width, &mut lines);

        if lines.len() <= 1 {
            self.label_sized(
                &text,
                color,
                FontId::Ui,
                size,
                TextAlign::Left,
                Style::row().shrink(1.0),
            );
        } else {
            self.begin(Style::column());
            for index in 0..lines.len() {
                let (a, b) = lines[index];
                self.label_sized(
                    &text[a..b],
                    color,
                    FontId::Ui,
                    size,
                    TextAlign::Left,
                    Style::row().shrink(1.0),
                );
            }
            self.end();
        }

        self.ui.wrap = lines;
        self.ui.hint_text = text;
    }

    pub fn label_mono(&mut self, key: &str, color: Color, align: TextAlign, style: Style) {
        self.label_styled(key, color, FontId::Mono, align, style);
    }

    pub fn label_styled(
        &mut self,
        key: &str,
        color: Color,
        font: FontId,
        align: TextAlign,
        style: Style,
    ) {
        let size = self.ui.ui_px;
        self.label_sized(key, color, font, size, align, style);
    }

    /// Label in a stated font and size. The size is in pixels and is used as given; a caller that wants it to follow the interface scale multiplies the scale in.
    pub fn label_sized(
        &mut self,
        key: &str,
        color: Color,
        font: FontId,
        size: f32,
        align: TextAlign,
        style: Style,
    ) {
        let (w, h) = {
            let text = self.ui.tr(key);
            (self.fonts.measure(text, font, size), self.fonts.line_height(font, size))
        };
        let span = self.ui.intern_key(key);
        self.ui.add(style, [w, h], Item::Label { text: span, color, font, size, align });
    }

    fn hint_px(&self) -> f32 {
        (self.ui.ui_px * self.ui.theme.hint_scale).round().max(8.0)
    }

    /// Flexible empty cell, used to push the following widgets to the end.
    pub fn spacer(&mut self, grow: f32) {
        self.ui.add(Style::row().grow(grow), [0.0, 0.0], Item::None);
    }

    pub fn gap(&mut self, logical: f32) {
        let v = self.ui.m(logical);
        self.ui.add(Style::row().width_px(v).height_px(v), [v, v], Item::None);
    }

    pub fn separator(&mut self) {
        let h = self.ui.m(self.ui.theme.gap * 2.0);
        self.ui.add(Style::row().height_px(h), [0.0, h], Item::Separator { vertical: false });
    }

    pub fn separator_vertical(&mut self) {
        let w = self.ui.m(self.ui.theme.gap * 2.0);
        self.ui.add(Style::row().width_px(w), [w, 0.0], Item::Separator { vertical: true });
    }

    /// Reserves an area for the application to draw into after the widget pass. The tag identifies it in the rectangle lookup.
    pub fn custom(&mut self, tag: u32, style: Style) {
        self.ui.add(style, [0.0, 0.0], Item::Custom { tag });
    }

    // -------------------------------------------------------------- chrome

    /// Draggable region of the caption strip.
    /// The window proc reports the whole client area as client, so which part of it moves the window is a layout question and is answered here: the zone occupies whatever the toolbar has left over, so a button placed on the strip is a button and the space between buttons is a handle.
    pub fn caption(&mut self, name: &str, style: Style) -> CaptionHit {
        let id = self.ui.id(name);
        let rect = self.ui.prev_rect(id);
        let hovered = self.ui.hovered(id, rect);
        let mut hit = CaptionHit::default();

        if hovered {
            // The second click of a pair arrives as a press and a double click in the same frame, so the double is tested first.
            if self.ui.input.double_click {
                hit.double = true;
                self.ui.input.consume_left();
            } else if self.ui.input.left_pressed() {
                hit.drag = true;
                self.ui.input.consume_left();
            }
        }

        self.ui.add(style, [0.0, 0.0], Item::Caption { id });
        hit
    }

    /// Window command button. Carries no text, only a drawn mark.
    pub fn window_button(&mut self, name: &str, kind: WindowButton) -> bool {
        let id = self.ui.id(name);
        let clicked = self.ui.clicked(id, CursorKind::Hand, false);
        let w = self.ui.m(self.ui.theme.caption_height * 1.6);
        self.ui.add(
            Style::row().width_px(w).align_self(Align::Stretch),
            [w, 0.0],
            Item::WindowChrome { id, kind },
        );
        clicked
    }

    // -------------------------------------------------------------- controls

    pub fn button(&mut self, key: &str) -> bool {
        self.button_kind(key, ButtonKind::Normal, false)
    }

    /// Borderless button, for dense rows where a frame would add noise.
    pub fn button_flat(&mut self, key: &str) -> bool {
        self.button_kind(key, ButtonKind::Flat, false)
    }

    /// Button laid out with the style of the caller instead of the width of its caption, for grids of keys and buttons that fill a row. The intrinsic size is still the caption with its padding and one control row, which a style without a stated size falls back to.
    pub fn button_styled(&mut self, key: &str, style: Style) -> bool {
        let id = self.ui.id(key);
        let enabled = self.ui.enabled();
        self.ui.register_focusable(id);
        let clicked = self.ui.clicked(id, CursorKind::Arrow, false) || self.activated(id);

        let px = self.ui.ui_px;
        let text_w = {
            let text = self.ui.tr(key);
            self.fonts.measure(text, FontId::Ui, px)
        };
        let pad = self.ui.m(self.ui.theme.padding);
        let h = self.ui.m(self.ui.theme.row_height);
        let span = self.ui.intern_key(key);
        let glow = self.ui.highlight(id);
        let item = Item::Button { text: span, id, kind: ButtonKind::Normal, selected: false, glow, enabled };
        self.ui.add(style, [(text_w + pad * 3.5).round(), h], item);
        clicked
    }

    /// Cell of a segmented grid, laid out with the style of the caller. `selected` marks the cell that states the current value.
    /// Grid: the caller declares the cells inside a frame filled with the line colour, with a gap and a padding of one line, and gives every cell a whole pixel width; the fill of the frame then shows as the lines between the cells.
    /// Not a stop of the keyboard traversal: a grid holds many cells, and each would be a press to get past.
    pub fn button_cell(&mut self, key: &str, selected: bool, style: Style) -> bool {
        let id = self.ui.id(key);
        let enabled = self.ui.enabled();
        let clicked = self.ui.clicked(id, CursorKind::Hand, false);

        let px = self.ui.ui_px;
        let text_w = {
            let text = self.ui.tr(key);
            self.fonts.measure(text, FontId::Ui, px)
        };
        let h = self.ui.m(self.ui.theme.row_height);
        let span = self.ui.intern_key(key);
        let glow = self.ui.highlight(id);
        let item = Item::Button { text: span, id, kind: ButtonKind::Cell, selected, glow, enabled };
        self.ui.add(style, [text_w, h], item);
        clicked
    }

    fn button_kind(&mut self, key: &str, kind: ButtonKind, selected: bool) -> bool {
        let id = self.ui.id(key);
        let enabled = self.ui.enabled();
        // Reachable by keyboard and not by pointer, which is not a contradiction: a press has already stated its target, so focus there would only leave an outline behind, whereas a button the traversal cannot reach is a command that needs a hand off the transceiver.
        // A tab is not a stop. The strip has its own shortcuts, and six of them before every panel is six presses the operator repeats each time.
        if kind != ButtonKind::Tab {
            self.ui.register_focusable(id);
        }
        let clicked = self.ui.clicked(id, CursorKind::Arrow, false) || self.activated(id);

        let px = self.ui.ui_px;
        let text_w = {
            let text = self.ui.tr(key);
            self.fonts.measure(text, FontId::Ui, px)
        };
        let pad = self.ui.m(self.ui.theme.padding);
        let h = self.ui.m(self.ui.theme.row_height);
        let span = self.ui.intern_key(key);
        // A bordered button carries more room beside its caption than a flat entry, which has no edge for the text to crowd.
        let side = if kind == ButtonKind::Normal { pad * 1.75 } else { pad };
        let w = (text_w + side * 2.0).round();

        // A tab strip has to hold every entry, and a translation can make the set wider than the window. Letting the entries compress elides the captions; refusing to compress pushes the last of them off the edge, where it cannot be reached at all.
        let style = match kind {
            ButtonKind::Tab => Style::row()
                .width_px(w)
                .height_px(h)
                .shrink(1.0)
                .min_w(self.ui.m(28.0)),
            // An entry of a page list takes the width of the list and is a little higher than a control row.
            ButtonKind::Nav => Style::row().height_px(h + self.ui.m(6.0)),
            _ => Style::row().width_px(w).height_px(h),
        };
        let glow = self.ui.highlight(id);
        self.ui.add(style, [w, h], Item::Button { text: span, id, kind, selected, glow, enabled });
        clicked
    }

    /// Tab strip. Returns true when the selection changed.
    /// The selection is stated by one bar that slides and stretches between positions rather than by a mark appearing under each tab in turn. A mark that jumps states where the selection is; one that travels states where it came from, which is what an operator switching between two views is actually tracking.
    pub fn tabs(&mut self, name: &str, index: &mut usize, items: &[&str]) -> bool {
        if items.is_empty() {
            return false;
        }
        let gap = self.ui.m(self.ui.theme.gap);
        let pad = self.ui.m(self.ui.theme.padding);

        self.ui.push_scope(name);

        // The target is the selected tab as it was laid out on the previous frame, held as an offset inside the strip so that moving the whole strip does not displace the bar. Both rectangles come from the same frame, which is what makes the offset self consistent across a resize.
        let strip_id = self.ui.id("##strip");
        let strip_rect = self.ui.prev_rect(strip_id);
        let target = {
            let key = items[(*index).min(items.len() - 1)];
            self.ui.prev_rect(self.ui.id(key))
        };

        let mut bar_x = 0.0f32;
        let mut bar_w = 0.0f32;
        if !strip_rect.is_empty() && !target.is_empty() {
            let want_x = target.x - strip_rect.x;
            let want_w = target.w;
            // The same time constant the toggle uses. Both are a mark of a control moving to a new position, so one constant is enough, and two would invite the operator to make them disagree.
            // A full step is the unanimated case: the bar lands on the selected tab within the frame of the press.
            let step = if self.ui.theme.animate {
                (self.ui.dt * self.ui.theme.toggle_speed).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let slot = self.ui.retained_mut(strip_id);
            if !slot.seen {
                slot.seen = true;
                slot.bar_x = want_x;
                slot.bar_w = want_w;
            } else {
                // The edge that leads in the direction of travel runs ahead of the trailing one. At rest the stated geometry is stored as it is, so the bar keeps no rounding residue.
                let (mut lo, mut hi) = (slot.bar_x, slot.bar_x + slot.bar_w);
                let moving = stretch(&mut lo, &mut hi, (want_x, want_x + want_w), step);
                (slot.bar_x, slot.bar_w) = if moving { (lo, hi - lo) } else { (want_x, want_w) };
            }
            bar_x = slot.bar_x;
            bar_w = slot.bar_w;
        }

        self.ui.push(
            Style::row().gap(gap).padding_xy(pad, 0.0).align(Align::Stretch),
            Item::TabBar { id: strip_id, x: bar_x, w: bar_w },
        );

        let mut changed = false;
        for (i, item) in items.iter().enumerate() {
            if self.button_kind(item, ButtonKind::Tab, i == *index) && *index != i {
                *index = i;
                changed = true;
            }
        }
        self.end();
        self.ui.pop_scope();
        changed
    }

    /// Vertical list of pages, as wide as the container it is declared in. Returns true when the selection changed.
    /// One mark slides between the entries, as the bar of a tab strip does. The target is the selected entry as the previous frame laid it out, held as an offset inside the list.
    pub fn nav(&mut self, name: &str, index: &mut usize, items: &[&str]) -> bool {
        let gap = self.ui.m(2.0);
        self.ui.push_scope(name);

        // The retained fields of the tab bar hold the offset from the top and the height here.
        let list_id = self.ui.id("##list");
        let list_rect = self.ui.prev_rect(list_id);
        let target = match items.get((*index).min(items.len().saturating_sub(1))) {
            Some(key) => self.ui.prev_rect(self.ui.id(key)),
            None => Rect::default(),
        };
        let (mut bar_y, mut bar_h) = (0.0f32, 0.0f32);
        if !list_rect.is_empty() && !target.is_empty() {
            let (want_y, want_h) = (target.y - list_rect.y, target.h);
            let step = if self.ui.theme.animate {
                (self.ui.dt * self.ui.theme.toggle_speed).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let slot = self.ui.retained_mut(list_id);
            if !slot.seen {
                slot.seen = true;
                (slot.bar_x, slot.bar_w) = (want_y, want_h);
            } else {
                let (mut lo, mut hi) = (slot.bar_x, slot.bar_x + slot.bar_w);
                let moving = stretch(&mut lo, &mut hi, (want_y, want_y + want_h), step);
                (slot.bar_x, slot.bar_w) = if moving { (lo, hi - lo) } else { (want_y, want_h) };
            }
            (bar_y, bar_h) = (slot.bar_x, slot.bar_w);
        }
        self.ui.push(Style::column().gap(gap), Item::NavBar { id: list_id, y: bar_y, h: bar_h });
        let mut changed = false;
        for (i, item) in items.iter().enumerate() {
            if self.button_kind(item, ButtonKind::Nav, i == *index) && *index != i {
                *index = i;
                changed = true;
            }
        }
        self.end();
        self.ui.pop_scope();
        changed
    }

    pub fn checkbox(&mut self, key: &str, value: &mut bool) -> bool {
        let id = self.ui.id(key);
        let enabled = self.ui.enabled();
        let clicked = self.ui.clicked(id, CursorKind::Hand, true);
        self.ui.register_focusable(id);
        let clicked = clicked || self.activated(id);
        if clicked {
            *value = !*value;
        }

        let px = self.ui.ui_px;
        let text_w = {
            let text = self.ui.tr(key);
            self.fonts.measure(text, FontId::Ui, px)
        };
        let side = self.ui.m(self.ui.theme.checkbox);
        let gap = self.ui.m(self.ui.theme.gap);
        let h = self.ui.m(self.ui.theme.row_height);
        let span = self.ui.intern_key(key);

        let w = side + gap + text_w;
        self.ui.add(
            Style::row().height_px(h).min_w(side).shrink(1.0),
            [w, h],
            Item::Checkbox { text: span, id, checked: *value, enabled },
        );
        clicked
    }

    /// Sliding switch laid out as a labelled row.
    pub fn toggle(&mut self, key: &str, value: &mut bool) -> bool {
        let id = self.ui.id(key);
        let enabled = self.ui.enabled();
        let clicked = self.ui.clicked(id, CursorKind::Hand, true);
        self.ui.register_focusable(id);
        let clicked = clicked || self.activated(id);
        if clicked {
            *value = !*value;
        }
        let anim = self.ui.animate(id, if *value { 1.0 } else { 0.0 });

        let h = self.ui.m(self.ui.theme.row_height);
        let tw = self.ui.m(self.ui.theme.toggle_width);
        self.begin_field(key);
        self.ui.add(
            Style::row().width_px(tw).height_px(h),
            [tw, h],
            Item::Toggle { id, on: *value, anim, enabled },
        );
        self.spacer(1.0);
        self.end();
        clicked
    }

    /// Opens a labelled row.
    /// The label column is as wide as the widest label of the enclosing scope, measured over the previous frame, and bounded by a share of the row rather than by a constant. A constant is a bet on one wording: a translation that runs half again as long loses the end of every caption, and on a wide panel the constant wastes the space that would have held it. The share leaves the control its own floor whatever the language does, and the panel widens on the next frame to cover the rest.
    fn begin_field(&mut self, key: &str) {
        let gap = self.ui.m(self.ui.theme.gap);
        let h = self.ui.m(self.ui.theme.row_height);
        let px = self.ui.ui_px;

        let measured = {
            let text = self.ui.tr(key);
            self.fonts.measure(text, FontId::Ui, px)
        };
        let column = self.ui.label_column_width(measured);

        self.begin(Style::row().height_px(h).gap(gap).align(Align::Center));
        let color = if self.ui.enabled() {
            self.ui.theme.text_dim
        } else {
            self.ui.theme.text_disabled
        };
        self.label_styled(
            key,
            color,
            FontId::Ui,
            TextAlign::Left,
            Style::row()
                .width_px(column)
                .shrink(1.0)
                .min_w(self.ui.m(24.0))
                .height_px(h),
        );
    }

    fn format_value(&self, value: f32, decimals: usize, unit: &str) -> String {
        if unit.is_empty() {
            format!("{:.*}", decimals, value)
        } else {
            format!("{:.*} {}", decimals, value, self.ui.tr(unit))
        }
    }

    /// Width of the numeric cell of a slider.
    /// Taken from the two endpoints rather than from the value on screen. With a fixed decimal count no intermediate value can be longer than the longer endpoint, so this is exact, and it is the only way the track stops changing length while the control is being dragged.
    fn value_cell_width(&mut self, min: f32, max: f32, decimals: usize, unit: &str) -> f32 {
        let px = self.ui.ui_px;
        let low = self.format_value(min, decimals, unit);
        let high = self.format_value(max, decimals, unit);
        let measured = self
            .fonts
            .measure(&low, FontId::Mono, px)
            .max(self.fonts.measure(&high, FontId::Mono, px));

        if self.ui.theme.value_column {
            self.ui.value_column_width(measured)
        } else {
            measured
        }
    }

    /// Continuous value with a track, a knob and a numeric readout.
    pub fn slider(
        &mut self,
        key: &str,
        value: &mut f32,
        min: f32,
        max: f32,
        decimals: usize,
        unit: &str,
    ) -> bool {
        let id = self.ui.id(key);
        let enabled = self.ui.enabled();
        let range = (max - min).max(1e-9);
        let step = step_for(decimals);
        let rect = self.ui.prev_rect(id);
        let hovered = self.ui.hovered(id, rect);
        let mut changed = false;

        if hovered {
            self.ui.hot = id;
            self.ui.cursor = CursorKind::ResizeHorizontal;
        }

        let mods = self.ui.input.mods;
        let speed = if mods.shift && mods.ctrl {
            0.02
        } else if mods.shift {
            0.20
        } else if mods.ctrl {
            4.0
        } else {
            1.0
        };

        if self.ui.active == id {
            if self.ui.input.left_down() {
                let state = self.ui.retained_of(id);
                let travel = self.ui.input.mouse.0 - state.grab_x;
                let per_pixel = state.units_px * speed;
                let raw = state.grab + travel * per_pixel;
                let mut next = quantize(raw.clamp(min, max), min, step);
                next = detent_zero(next, min, max, per_pixel * DETENT_PIXELS);
                if (next - *value).abs() > step * 0.5 {
                    *value = next;
                    changed = true;
                }
            } else {
                self.ui.active = 0;
            }
        } else if hovered && self.ui.input.left_pressed() {
            self.ui.active = id;
            self.ui.focus = id;
            self.ui.focus_is_text = false;

            let pointer = self.ui.input.mouse.0;
            let track = rect.w.max(1.0);
            let knob_x = rect.x + track * ((*value - min) / range).clamp(0.0, 1.0);
            let slack = self.ui.m(self.ui.theme.slider_grab);

            let mut anchor = *value;
            if (pointer - knob_x).abs() > slack {
                let t = ((pointer - rect.x) / track).clamp(0.0, 1.0);
                anchor = quantize(min + t * range, min, step).clamp(min, max);
                if (anchor - *value).abs() > step * 0.5 {
                    *value = anchor;
                    changed = true;
                }
            }

            let units_px = range / track;
            let slot = self.ui.retained_mut(id);
            slot.grab = anchor;
            slot.grab_x = pointer;
            slot.units_px = units_px;
        }

        let wheel = self.ui.input.wheel;
        // Wheel: acts on the slider that holds the focus only. Without the condition, scrolling the panel changes every slider the pointer passes over.
        let wheel_here = hovered && self.ui.focus == id;
        if wheel_here {
            self.ui.wheel_claim = id;
        }
        if wheel_here && wheel != 0.0 {
            let notch = wheel_step(range, step) * speed;
            let mut next = quantize((*value + wheel * notch).clamp(min, max), min, step);
            next = detent_zero(next, min, max, notch * 0.5);
            if (next - *value).abs() > step * 0.5 {
                *value = next;
                changed = true;
            }
        }

        // The arrows step by the quantum the value is displayed at, which is the finest move that changes what the operator reads. Page is ten of them, so crossing a range is a dozen presses rather than a hundred.
        // The extremes are deliberately not bound. The keys carry no label in the interface, so they are found by accident, and finding them on the monitor volume is loud.
        self.ui.register_focusable(id);
        if self.ui.theme.keyboard_focus && self.ui.focus == id && enabled {
            let mut delta = 0.0f32;
            for press in self.ui.input.keys.clone() {
                match press.key {
                    Key::Left | Key::Down => delta -= step,
                    Key::Right | Key::Up => delta += step,
                    Key::PageDown => delta -= step * 10.0,
                    Key::PageUp => delta += step * 10.0,
                    _ => {}
                }
            }
            if delta != 0.0 {
                let next = quantize((*value + delta).clamp(min, max), min, step);
                if (next - *value).abs() > step * 0.5 {
                    *value = next;
                    changed = true;
                }
            }
        }

        *value = value.clamp(min, max);

        // The numeric cell is a target as well as a statement. The identity is derived from the slider rather than from a key of its own, so the two cannot drift apart when the caller renames one of them.
        let cell_id = super::mix(id, super::fnv("##cell"));
        let entry = self.ui.theme.numeric_entry && enabled;
        let mut editing = entry && self.ui.editing(cell_id);
        let mut buffer = String::new();

        if entry {
            let rect = self.ui.prev_rect(cell_id);
            let hovered = self.ui.hovered(cell_id, rect);
            if hovered {
                self.ui.hot = cell_id;
                self.ui.cursor = CursorKind::Text;
            }

            if !editing && hovered && self.ui.input.double_click {
                // Seeded from the shown value without its unit, so the field opens on what the operator was reading and a value committed unchanged is the value that was already there.
                buffer = value_text(*value, decimals);
                // Opened with the whole number selected, so typing replaces it and an arrow key keeps it.
                let at = buffer.len();
                let slot = self.ui.retained_mut(cell_id);
                (slot.cursor, slot.select_from) = (at, 0);
                self.ui.focus = cell_id;
                self.ui.focus_is_text = true;
                // Registered at once: a focus on a widget the frame did not register is dropped when the frame ends.
                self.ui.register_focusable(cell_id);
                editing = true;
                // Consumed, so a second cell the pointer happens to cover does not open as well.
                self.ui.input.double_click = false;
            } else if editing {
                buffer = self.ui.edit.take().map(|(_, text)| text).unwrap_or_default();
                // A cell being typed into is a stop, so the traversal leaves it for the control after its own slider rather than for the top of the panel. Only while it is live: two stops on every row is one too many.
                self.ui.register_focusable(cell_id);

                // The keys are read only while the focus is still here. Something else took it, most often the traversal, and processing them as well would have one press act on two controls.
                let mine = self.ui.focus == cell_id;
                let outcome = if mine {
                    self.ui.focus_is_text = true;
                    self.edit_pointer(cell_id, &buffer, rect, hovered, true);
                    self.edit_keys(cell_id, &mut buffer)
                } else {
                    EditOutcome { changed: false, submitted: false, cancelled: false }
                };
                // A press elsewhere commits, and so does a focus that moved on. An operator who typed a number and left meant the number, and text that is not a number leaves the setting alone, so neither is destructive.
                let commit = outcome.submitted
                    || !mine
                    || (self.ui.input.left_pressed() && !hovered);
                if commit || outcome.cancelled {
                    editing = false;
                    if self.ui.focus == cell_id {
                        self.ui.focus = 0;
                        self.ui.focus_is_text = false;
                    }
                }
                if commit {
                    match parse_value(&buffer, min, max, step) {
                        Some(next) => {
                            if (next - *value).abs() > step * 0.5 {
                                *value = next;
                                changed = true;
                            }
                        }
                        None => crate::log_debug!(
                            "gui",
                            "'{}' is not a value for {}",
                            buffer.trim(),
                            key
                        ),
                    }
                }
            }
        }
        if editing {
            self.ui.edit = Some((cell_id, buffer.clone()));
        } else if self.ui.editing(cell_id) {
            // The cell was live and is no longer, which includes the case of the setting being switched off while a field was open.
            self.ui.edit = None;
        }

        // After the typing rather than before it, so a value committed this frame moves the knob on this frame.
        let fraction = (*value - min) / range;
        let readout = self.format_value(*value, decimals, unit);
        let cell = self.value_cell_width(min, max, decimals, unit);
        let gap = self.ui.m(self.ui.theme.gap);
        let h = self.ui.m(self.ui.theme.row_height);

        self.begin_field(key);
        self.ui.add(
            Style::row().grow(1.0).shrink(1.0).min_w(self.ui.m(32.0)).height_px(h),
            [0.0, h],
            Item::SliderTrack { id, fraction, enabled },
        );
        if entry || editing {
            let text = if editing { buffer.as_str() } else { readout.as_str() };
            let span = self.ui.intern(text);
            let cell_rect = self.ui.prev_rect(cell_id);
            let (cursor, select, scroll) = self.caret_view(cell_id, text, cell_rect, editing);
            self.ui.add(
                Style::row().width_px(cell + gap).height_px(h),
                [cell, h],
                Item::Value { text: span, id: cell_id, editing, cursor, select, scroll, enabled },
            );
        } else {
            let color = if enabled { self.ui.theme.text } else { self.ui.theme.text_disabled };
            self.label_styled(
                &readout,
                color,
                FontId::Mono,
                TextAlign::Right,
                Style::row().width_px(cell + gap).height_px(h),
            );
        }
        self.end();
        changed
    }

    /// Integer variant, so counts and sizes do not need a float detour.
    pub fn slider_u32(
        &mut self,
        key: &str,
        value: &mut u32,
        min: u32,
        max: u32,
        unit: &str,
    ) -> bool {
        let mut v = *value as f32;
        if self.slider(key, &mut v, min as f32, max as f32, 0, unit) {
            let rounded = v.round().clamp(min as f32, max as f32) as u32;
            if rounded != *value {
                *value = rounded;
                return true;
            }
        }
        false
    }

    /// Drop down list.
    pub fn combo(&mut self, key: &str, index: &mut usize, items: &[&str]) -> bool {
        if items.is_empty() {
            return false;
        }
        let id = self.ui.id(key);
        let enabled = self.ui.enabled();
        let mut open = self.ui.retained_of(id).open && enabled;
        let mut changed = false;

        let box_rect = self.ui.prev_rect(id);
        let popup_full = self.ui.popup_rect;
        let popup_seen = self.ui.popup_visible;
        let over_box = self.ui.hovered(id, box_rect);

        if open {
            let row = self.ui.m(self.ui.theme.row_height);
            let border = self.ui.line(self.ui.theme.border_px);
            // Containment against what is on screen, so a press on a row that has not appeared yet dismisses the list rather than choosing something unseen. The row itself is measured from the full geometry, which does not move while the list reveals.
            let over_popup = !popup_seen.is_empty()
                && popup_seen.contains(self.ui.input.mouse.0, self.ui.input.mouse.1);

            if over_popup || over_box {
                self.ui.hot = id;
                self.ui.cursor = CursorKind::Hand;
            }
            self.ui.input.consume_wheel();

            if self.ui.input.left_pressed() {
                if over_popup {
                    let row_index =
                        ((self.ui.input.mouse.1 - popup_full.y - border) / row).floor();
                    if row_index >= 0.0 && (row_index as usize) < items.len() {
                        let pick = row_index as usize;
                        if pick != *index {
                            *index = pick;
                            changed = true;
                        }
                    }
                }
                open = false;
                self.ui.input.consume_left();
            }

            if self.ui.input.key_pressed(Key::Escape) {
                open = false;
            }
        } else if over_box && self.ui.input.left_pressed() {
            open = true;
            self.ui.focus = id;
            self.ui.focus_is_text = false;
            self.ui.input.consume_left();
        } else if over_box {
            self.ui.hot = id;
            self.ui.cursor = CursorKind::Hand;
        }

        // Selection moves without opening, which is the whole point of a list being a control rather than a menu: the next device is one press away. No wrap, because a list of a few dozen entries that jumps from the end to the start reads as having lost the place.
        self.ui.register_focusable(id);
        if self.ui.theme.keyboard_focus && self.ui.focus == id && enabled {
            for press in self.ui.input.keys.clone() {
                match press.key {
                    Key::Space | Key::Enter if !press.repeat => open = !open,
                    Key::Down => {
                        if *index + 1 < items.len() {
                            *index += 1;
                            changed = true;
                        }
                    }
                    Key::Up => {
                        if *index > 0 {
                            *index -= 1;
                            changed = true;
                        }
                    }
                    _ => {}
                }
            }
        }

        {
            // A phase left over from a list that stopped being declared belongs to a panel that has since been away, not to a dismissal in progress. Letting it decay would flash a half open list on the frame the panel returns.
            let now = self.ui.time;
            let stale = (self.ui.dt * 2.0).max(0.05);
            let slot = self.ui.retained_mut(id);
            if !open && now - slot.last_seen > stale {
                slot.anim = 0.0;
            }
            slot.last_seen = now;
            slot.open = open;
            slot.seen = true;
        }
        let anim = self.ui.animate(id, if open { 1.0 } else { 0.0 });

        let current = items[(*index).min(items.len() - 1)];
        let span = self.ui.intern_key(current);
        let h = self.ui.m(self.ui.theme.row_height);

        self.begin_field(key);
        self.ui.add(
            Style::row().grow(1.0).shrink(1.0).min_w(self.ui.m(40.0)).height_px(h),
            [0.0, h],
            Item::Combo { text: span, id, open, anim, enabled },
        );
        self.end();

        // Emitted while anything is still moving, which is what gives the dismissal frames something to draw.
        if open || anim > 1e-4 {
            let spans: Vec<Span> = items.iter().map(|s| self.ui.intern_key(s)).collect();
            self.ui.popup = Some(super::Popup {
                owner: id,
                items: spans,
                colors: Vec::new(),
                selected: *index,
                open,
                anim,
            });
        }
        changed
    }

    /// Combo bound to a configuration enum.
    pub fn enum_combo<T: ConfigEnum>(&mut self, key: &str, value: &mut T) -> bool {
        let variants = T::variants();
        if variants.is_empty() {
            return false;
        }
        let current = value.to_config();
        let mut index = variants.iter().position(|v| *v == current).unwrap_or(0);

        let labels: Vec<String> = variants.iter().map(|v| format!("enum.{}", v)).collect();
        let refs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();

        if self.combo(key, &mut index, &refs) {
            if let Some(next) = T::from_config(variants[index]) {
                *value = next;
                return true;
            }
        }
        false
    }

    /// Left edge and width of the text of an editable line whose node occupies `rect`. The drawing pass insets the text by the same amount.
    fn text_area(&self, rect: Rect) -> (f32, f32) {
        let pad = self.ui.m(self.ui.theme.padding * 0.5);
        (rect.x + pad, (rect.w - pad * 2.0).max(0.0))
    }

    /// Byte offset of the character boundary nearest to a distance from the start of the text of an editable line, in pixels.
    fn offset_at(&self, text: &str, x: f32) -> usize {
        let px = self.ui.ui_px;
        let cut = self.fonts.fit(text, FontId::Mono, px, x.max(0.0));
        if cut >= text.len() {
            return text.len();
        }
        // The fit ends before the character the distance falls into. Past the middle of that character the boundary behind it is nearer.
        let next = step_forward(text, cut);
        let before = self.fonts.measure(&text[..cut], FontId::Mono, px);
        let after = self.fonts.measure(&text[..next], FontId::Mono, px);
        if x - before > after - x { next } else { cut }
    }

    /// Applies the pointer to the caret of an editable line.
    /// A press places the caret at the boundary under the pointer. With shift held on a line that had the focus it moves the caret alone, which extends the selection. A drag moves the caret with the pointer; past an edge of the field it reaches into the text scrolled out there. A double click selects the word under the pointer.
    /// `rect` is the rectangle of the previous frame, and `held` tells whether the line had the focus before the press of this frame.
    fn edit_pointer(&mut self, id: u64, text: &str, rect: Rect, hovered: bool, held: bool) {
        let state = self.ui.retained_of(id);
        let (mut cursor, mut anchor) = caret_range(&state, text);
        let before = (cursor, anchor);
        let (origin, _) = self.text_area(rect);
        let pointer = self.ui.input.mouse.0 - (origin - state.scroll).round();

        if hovered && self.ui.input.left_pressed() {
            self.ui.active = id;
            let at = self.offset_at(text, pointer);
            if self.ui.input.double_click {
                (anchor, cursor) = word_around(text, at);
            } else if held && self.ui.input.mods.shift {
                cursor = at;
            } else {
                (cursor, anchor) = (at, at);
            }
        } else if self.ui.active == id {
            if !self.ui.input.left_down() {
                self.ui.active = 0;
            } else if self.ui.input.delta != (0.0, 0.0) {
                // Only travel moves the caret, so a button held after a double click does not undo the selection it made.
                cursor = self.offset_at(text, pointer);
            }
        }

        if (cursor, anchor) != before {
            let slot = self.ui.retained_mut(id);
            (slot.cursor, slot.select_from) = (cursor, anchor);
            self.ui.undo.close_run(id);
        }
    }

    /// Caret, selection anchor and scroll offset an editable line is drawn with. While the line is `live` the offset follows the caret, so the caret stays inside the field; otherwise the line shows its start.
    fn caret_view(&mut self, id: u64, text: &str, rect: Rect, live: bool) -> (usize, usize, f32) {
        let state = self.ui.retained_of(id);
        let (cursor, anchor) = caret_range(&state, text);
        let (_, width) = self.text_area(rect);
        let mut scroll = 0.0f32;
        // Before the first layout the width is unknown.
        if live && width > 0.0 {
            let px = self.ui.ui_px;
            let room = (width - self.ui.m(4.0)).max(0.0);
            let caret_x = self.fonts.measure(&text[..cursor], FontId::Mono, px);
            let full = self.fonts.measure(text, FontId::Mono, px);
            scroll = state.scroll.max(caret_x - room).min(caret_x).clamp(0.0, (full - room).max(0.0));
        }
        self.ui.retained_mut(id).scroll = scroll;
        (cursor, anchor, scroll)
    }

    /// True when the focused widget was operated from the keyboard.
    /// Space and enter both, because the two are the same gesture on a control that holds no text and an operator arriving from either convention presses one of them. A repeat is ignored: a held key must not flip a switch several dozen times.
    fn activated(&self, id: u64) -> bool {
        if !self.ui.theme.keyboard_focus || self.ui.focus != id || !self.ui.enabled() {
            return false;
        }
        self.ui
            .input
            .keys
            .iter()
            .any(|p| !p.repeat && matches!(p.key, Key::Space | Key::Enter))
    }

    /// Applies one frame of typing to a buffer.
    /// Shared by the text field and by the numeric cell, because the two differ in what they do with the result rather than in how a caret moves: a second implementation would be a second place for the caret and the drawing to disagree about where it sits.
    /// Focus is released on both endings, so a caller does not have to remember which of the two it is looking at.
    fn edit_keys(&mut self, id: u64, buffer: &mut String) -> EditOutcome {
        let mut out = EditOutcome { changed: false, submitted: false, cancelled: false };
        // The selection runs between the caret and an anchor. Typing, pasting and deleting replace it; a movement key extends it while shift is held and drops it otherwise.
        let (mut cursor, mut anchor) = caret_range(&self.ui.retained_of(id), buffer);
        // Also records a text the caller replaced since the last edit.
        self.ui.undo.sync(id, buffer, cursor, anchor);
        let mut last_typed = None;

        for ch in self.ui.input.text.clone() {
            // The window delivers printable characters only; the test keeps the editor correct against a source that does not filter.
            if ch >= ' ' && ch != '\u{7f}' {
                erase_selection(buffer, &mut cursor, &mut anchor);
                buffer.insert(cursor, ch);
                cursor += ch.len_utf8();
                anchor = cursor;
                out.changed = true;
                last_typed = Some(ch);
            }
        }
        // Typed characters are recorded before the keys act, so a chord that follows them in one frame steps back over them alone. From here the flag counts the changes the keys make.
        let by_typing = std::mem::take(&mut out.changed);
        if by_typing {
            self.ui.undo.record(buffer, cursor, anchor, last_typed);
        }
        let before_keys = (cursor, anchor);
        let mut restored = false;
        for press in self.ui.input.keys.clone() {
            let (low, high) = (cursor.min(anchor), cursor.max(anchor));
            let extend = press.mods.shift;

            // Control with alt is how the right alt key of many layouts reports itself, and it types text rather than forming a chord.
            if press.mods.ctrl && !press.mods.alt {
                if let Key::Letter(code) = press.key {
                    match code {
                        KEY_A => (anchor, cursor) = (0, buffer.len()),
                        KEY_Z | KEY_Y => {
                            let redo = code == KEY_Y || press.mods.shift;
                            let step = if redo { self.ui.undo.redo() } else { self.ui.undo.undo() };
                            if let Some((text, caret, mark)) = step {
                                buffer.clear();
                                buffer.push_str(text);
                                (cursor, anchor) = (caret, mark);
                                (out.changed, restored) = (true, true);
                            }
                        }
                        KEY_C | KEY_X if low < high => {
                            self.ui.set_clipboard_text(&buffer[low..high]);
                            if code == KEY_X {
                                out.changed |= erase_selection(buffer, &mut cursor, &mut anchor);
                            }
                        }
                        KEY_V => {
                            let line = self.ui.clipboard_text().map(|text| single_line(&text));
                            if let Some(line) = line.filter(|line| !line.is_empty()) {
                                erase_selection(buffer, &mut cursor, &mut anchor);
                                buffer.insert_str(cursor, &line);
                                cursor += line.len();
                                anchor = cursor;
                                out.changed = true;
                            }
                        }
                        _ => {}
                    }
                    continue;
                }
            }

            match press.key {
                Key::Backspace | Key::Delete => {
                    // With nothing selected the neighbouring character is.
                    if low == high {
                        anchor = if press.key == Key::Backspace {
                            step_back(buffer, cursor)
                        } else {
                            step_forward(buffer, cursor)
                        };
                    }
                    out.changed |= erase_selection(buffer, &mut cursor, &mut anchor);
                }
                Key::Left | Key::Right | Key::Home | Key::End => {
                    // An unshifted arrow leaves a selection at the edge it points to instead of stepping past it.
                    cursor = match press.key {
                        Key::Left if !extend && low < high => low,
                        Key::Right if !extend && low < high => high,
                        Key::Left => step_back(buffer, cursor),
                        Key::Right => step_forward(buffer, cursor),
                        Key::Home => 0,
                        _ => buffer.len(),
                    };
                    if !extend {
                        anchor = cursor;
                    }
                }
                Key::Enter => out.submitted = true,
                Key::Escape => out.cancelled = true,
                _ => {}
            }
        }

        // A change the keys made is a step of its own, and a restored step is not recorded again. A caret the keys moved without an edit ends the run of typing, so characters typed elsewhere start a new step.
        if out.changed && !restored {
            self.ui.undo.record(buffer, cursor, anchor, None);
        } else if !out.changed && (cursor, anchor) != before_keys {
            self.ui.undo.close_run(id);
        }
        out.changed |= by_typing;

        let slot = self.ui.retained_mut(id);
        (slot.cursor, slot.select_from) = (cursor, anchor);
        if out.submitted || out.cancelled {
            self.ui.focus = 0;
            self.ui.focus_is_text = false;
        }
        out
    }

    /// Single line text field.
    /// Reports whether the buffer changed.
    pub fn text_edit(&mut self, key: &str, buffer: &mut String) -> bool {
        self.text_field(key, buffer).changed
    }

    /// Single line field that reports the enter key.
    /// Held apart from the plain field because the two mean different things to the caller. A path is applied as it is typed and a frequency is not: a receiver that retuned on every keystroke would visit four wrong frequencies on the way to the right one, and the last of them would be whatever the operator happened to have typed when they stopped.
    pub fn text_submit(&mut self, key: &str, buffer: &mut String) -> bool {
        self.text_field(key, buffer).submitted
    }

    fn text_field(&mut self, key: &str, buffer: &mut String) -> FieldResult {
        let id = self.ui.id(key);
        let enabled = self.ui.enabled();
        self.ui.register_focusable(id);
        let rect = self.ui.prev_rect(id);
        let hovered = self.ui.hovered(id, rect);
        if hovered {
            self.ui.hot = id;
            self.ui.cursor = CursorKind::Text;
        }
        let held = self.ui.focus == id;
        if hovered && self.ui.input.left_pressed() {
            self.ui.focus = id;
            self.ui.focus_is_text = true;
        } else if !hovered && self.ui.input.left_pressed() && held {
            self.ui.focus = 0;
            self.ui.focus_is_text = false;
        }
        self.edit_pointer(id, buffer, rect, hovered, held);

        let mut changed = false;
        let mut submitted = false;
        if enabled && self.ui.focus == id {
            // Stated on every frame rather than only on the click that took the focus, because the traversal can hand it over as well and a field reached by tab has to suppress the shortcuts just the same.
            self.ui.focus_is_text = true;
            let outcome = self.edit_keys(id, buffer);
            changed = outcome.changed;
            submitted = outcome.submitted;
        }
        let live = enabled && self.ui.focus == id;
        let (cursor, select, scroll) = self.caret_view(id, buffer, rect, live);

        let span = self.ui.intern(buffer);
        let h = self.ui.m(self.ui.theme.row_height);
        self.begin_field(key);
        self.ui.add(
            Style::row().grow(1.0).shrink(1.0).min_w(self.ui.m(40.0)).height_px(h),
            [0.0, h],
            Item::TextEdit { text: span, hint: Span::default(), id, cursor, select, scroll, enabled },
        );
        self.end();
        FieldResult { changed, submitted }
    }

    /// Single line text field without a label, laid out with the style of the caller, for rows that hold several controls. While the buffer is empty the field shows `hint` in a faint colour, as a statement of what an empty field stands for; the hint is drawn as given and is not a localization key. Returns whether the buffer changed and whether enter was pressed; enter gives the focus up.
    pub fn text_line(&mut self, name: &str, buffer: &mut String, hint: &str, style: Style) -> (bool, bool) {
        let id = self.ui.id(name);
        let enabled = self.ui.enabled();
        self.ui.register_focusable(id);
        let rect = self.ui.prev_rect(id);
        let hovered = self.ui.hovered(id, rect);
        if hovered {
            self.ui.hot = id;
            self.ui.cursor = CursorKind::Text;
        }
        let held = self.ui.focus == id;
        if hovered && self.ui.input.left_pressed() {
            self.ui.focus = id;
            self.ui.focus_is_text = true;
        } else if !hovered && self.ui.input.left_pressed() && held {
            self.ui.focus = 0;
            self.ui.focus_is_text = false;
        }
        self.edit_pointer(id, buffer, rect, hovered, held);

        let (mut changed, mut submitted) = (false, false);
        if enabled && self.ui.focus == id {
            self.ui.focus_is_text = true;
            let outcome = self.edit_keys(id, buffer);
            (changed, submitted) = (outcome.changed, outcome.submitted);
        }
        let live = enabled && self.ui.focus == id;
        let (cursor, select, scroll) = self.caret_view(id, buffer, rect, live);
        let span = self.ui.intern(buffer);
        let h = self.ui.m(self.ui.theme.row_height);
        let hint = self.ui.intern(hint);
        self.ui.add(style, [0.0, h], Item::TextEdit { text: span, hint, id, cursor, select, scroll, enabled });
        (changed, submitted)
    }

    /// Gives the keyboard focus to an editable line and puts its caret at the end. Called in the identity scope of the line, before the line is declared in the same frame: a focus on a line the frame does not declare is dropped when the frame ends.
    pub fn focus_text(&mut self, name: &str) {
        let id = self.ui.id(name);
        self.ui.focus = id;
        self.ui.focus_is_text = true;
        self.ui.retained_mut(id).cursor = usize::MAX;
    }

    /// Opens a labelled row for controls the caller declares itself; `end` closes it. The label shares the column of the other rows of the group.
    pub fn begin_labelled(&mut self, key: &str) {
        self.begin_field(key);
    }

    /// Borderless square button that shows a drawn mark, one control row high and wide. It is not a stop of the keyboard traversal: a row of a list carries several, and each would be a press to get past.
    pub fn icon_button(&mut self, name: &str, icon: Icon) -> bool {
        let id = self.ui.id(name);
        let enabled = self.ui.enabled();
        let clicked = self.ui.clicked(id, CursorKind::Hand, false);
        let side = self.ui.m(self.ui.theme.row_height);
        self.ui.add(Style::row().width_px(side).height_px(side), [side, side], Item::Icon { id, icon, enabled });
        clicked
    }

    /// Handle that moves a row of a list by dragging.
    /// `index` is the place of the row and `extents` the height of every row of the list in pixels, in order, each with the gap to the next row included. Returns the place the row is to move to once the pointer has travelled more than half the height of a neighbour past where the handle rests; neighbours passed in one frame are passed together. The caller moves the row and the handle follows it. The identity scope of the row has to move with the row instead of staying with the place.
    pub fn grip(&mut self, name: &str, index: usize, extents: &[f32]) -> Option<usize> {
        let id = self.ui.id(name);
        let enabled = self.ui.enabled();
        let hovered = self.ui.hovered(id, self.ui.prev_rect(id));
        if hovered {
            self.ui.hot = id;
            self.ui.cursor = CursorKind::ResizeVertical;
        }

        let pointer = self.ui.input.mouse.1;
        let mut target = None;
        if self.ui.active == id {
            self.ui.cursor = CursorKind::ResizeVertical;
            if self.ui.input.left_down() {
                // The retained position is where the pointer is while the handle rests under it; it moves on with every step taken.
                let (to, rest) = drag_target(extents, index, self.ui.retained_of(id).grab_x, pointer);
                if to != index {
                    self.ui.retained_mut(id).grab_x = rest;
                    target = Some(to);
                }
            } else {
                self.ui.active = 0;
            }
        } else if hovered && self.ui.input.left_pressed() {
            self.ui.active = id;
            self.ui.focus = 0;
            self.ui.focus_is_text = false;
            self.ui.retained_mut(id).grab_x = pointer;
        }

        let (w, h) = (self.ui.m(14.0), self.ui.m(self.ui.theme.row_height));
        self.ui.add(Style::row().width_px(w).height_px(h), [w, h], Item::Icon { id, icon: Icon::Grip, enabled });
        target
    }

    /// Colour sample that opens a palette to choose from.
    /// The sample shows `color` whether or not the palette holds it. A press on a cell of the palette stores that colour; a press anywhere else, or escape, closes the palette. Returns true when the colour changed.
    pub fn swatch(&mut self, name: &str, color: &mut Color, palette: &[Color]) -> bool {
        if palette.is_empty() {
            return false;
        }
        let id = self.ui.id(name);
        let enabled = self.ui.enabled();
        let mut open = self.ui.retained_of(id).open && enabled;
        let mut changed = false;
        let over_box = self.ui.hovered(id, self.ui.prev_rect(id));
        let (full, seen) = (self.ui.popup_rect, self.ui.popup_visible);
        let mouse = self.ui.input.mouse;

        if open {
            let cell = self.ui.m(self.ui.theme.row_height);
            let border = self.ui.line(self.ui.theme.border_px);
            // Containment against what is on screen, as for a list: a cell that has not appeared yet cannot be chosen.
            let over_popup = !seen.is_empty() && seen.contains(mouse.0, mouse.1);
            if over_popup || over_box {
                self.ui.hot = id;
                self.ui.cursor = CursorKind::Hand;
            }
            self.ui.input.consume_wheel();
            if self.ui.input.left_pressed() {
                let pick = palette_cell(mouse.0 - full.x - border, mouse.1 - full.y - border, cell, palette.len());
                if let (true, Some(pick)) = (over_popup, pick) {
                    changed = palette[pick] != *color;
                    *color = palette[pick];
                }
                open = false;
                self.ui.input.consume_left();
            }
            if self.ui.input.key_pressed(Key::Escape) {
                open = false;
            }
        } else if over_box {
            self.ui.hot = id;
            self.ui.cursor = CursorKind::Hand;
            if self.ui.input.left_pressed() {
                open = true;
                self.ui.focus = 0;
                self.ui.focus_is_text = false;
                self.ui.input.consume_left();
            }
        }

        {
            // A phase left over from a palette that stopped being declared is dropped, for the reason given at the combo list.
            let now = self.ui.time;
            let stale = (self.ui.dt * 2.0).max(0.05);
            let slot = self.ui.retained_mut(id);
            if !open && now - slot.last_seen > stale {
                slot.anim = 0.0;
            }
            slot.last_seen = now;
            slot.open = open;
            slot.seen = true;
        }
        let anim = self.ui.animate(id, if open { 1.0 } else { 0.0 });

        let side = self.ui.m(self.ui.theme.row_height);
        let shown = *color;
        self.ui.add(
            Style::row().width_px(side).height_px(side),
            [side, side],
            Item::Swatch { id, color: shown, open, enabled },
        );
        if open || anim > 1e-4 {
            self.ui.popup = Some(super::Popup {
                owner: id,
                items: Vec::new(),
                colors: palette.to_vec(),
                selected: palette.iter().position(|c| *c == shown).unwrap_or(usize::MAX),
                open,
                anim,
            });
        }
        changed
    }

    /// Number shown as text that turns into a field when it is pressed.
    /// The field opens with the whole number selected. Enter, a press elsewhere and a focus that moved on commit what was typed; escape drops it. Text that is not a finite number leaves the value as it was. While another cell is being typed into, a press commits that one and a second press opens this one. Returns true when the value changed.
    pub fn number_cell(&mut self, name: &str, value: &mut f64, style: Style) -> bool {
        let id = self.ui.id(name);
        let enabled = self.ui.enabled();
        let rect = self.ui.prev_rect(id);
        let hovered = self.ui.hovered(id, rect);
        if hovered {
            self.ui.hot = id;
            self.ui.cursor = CursorKind::Text;
        }

        let mut changed = false;
        let mut editing = enabled && self.ui.editing(id);
        let mut buffer = String::new();
        if editing {
            buffer = self.ui.edit.take().map(|(_, text)| text).unwrap_or_default();
            // The pointer and the keys are read only while the focus is still here; a focus that moved on commits.
            let mine = self.ui.focus == id;
            let mut outcome = EditOutcome { changed: false, submitted: false, cancelled: false };
            if mine {
                self.ui.focus_is_text = true;
                self.edit_pointer(id, &buffer, rect, hovered, true);
                outcome = self.edit_keys(id, &mut buffer);
            }
            let commit = outcome.submitted || !mine || (self.ui.input.left_pressed() && !hovered);
            if commit || outcome.cancelled {
                editing = false;
                if self.ui.focus == id {
                    self.ui.focus = 0;
                    self.ui.focus_is_text = false;
                }
            }
            if commit {
                if let Some(typed) = parse_number(&buffer) {
                    changed = typed != *value;
                    *value = typed;
                }
            }
        } else if hovered && self.ui.input.left_pressed() && self.ui.edit.is_none() {
            buffer = number_text(*value);
            let end = buffer.len();
            let slot = self.ui.retained_mut(id);
            (slot.cursor, slot.select_from) = (end, 0);
            self.ui.focus = id;
            self.ui.focus_is_text = true;
            editing = true;
        } else if self.ui.editing(id) {
            // The cell was live and may no longer be: its scope was disabled.
            self.ui.edit = None;
        }
        if editing {
            // A stop of the traversal only while it is typed into, and from the frame it opens in: a focus on a widget the frame did not register is dropped when the frame ends.
            self.ui.register_focusable(id);
            self.ui.edit = Some((id, buffer.clone()));
        }

        let shown = if editing { buffer } else { number_text(*value) };
        let (cursor, select, scroll) = self.caret_view(id, &shown, rect, editing);
        let span = self.ui.intern(&shown);
        let h = self.ui.m(self.ui.theme.row_height);
        self.ui.add(style, [0.0, h], Item::Value { text: span, id, editing, cursor, select, scroll, enabled });
        changed
    }

    /// Slider of a parameter: a play button, the lower limit, the track, the upper limit and the step, the three numbers editable in place.
    /// The value changes only when the track is operated: by a drag, a press beside the knob or the arrow and page keys. It then stops at the steps of `range`; a value set from elsewhere may lie between steps or outside the interval and is left there. Limits typed out of order are swapped on the next frame.
    /// The button toggles `playing` and does nothing else: advancing the value with time is left to the caller, who knows what the motion is to be. Returns true when the value changed.
    pub fn param_slider(
        &mut self,
        name: &str,
        value: &mut f64,
        range: &mut SliderRange,
        playing: &mut bool,
    ) -> bool {
        if range.min > range.max {
            std::mem::swap(&mut range.min, &mut range.max);
        }
        range.step = range.step.abs();
        let before = *value;
        let h = self.ui.m(self.ui.theme.row_height);
        let gap = self.ui.m(self.ui.theme.gap);
        let cell = Style::row().width_px(self.ui.m(52.0)).shrink(1.0).min_w(self.ui.m(28.0)).height_px(h);

        self.ui.push_scope(name);
        self.begin(Style::row().height_px(h).gap(gap).align(Align::Center));
        if self.icon_button("play", if *playing { Icon::Pause } else { Icon::Play }) {
            *playing = !*playing;
        }
        self.number_cell("min", &mut range.min, cell);

        let id = self.ui.id("track");
        let enabled = self.ui.enabled();
        self.ui.register_focusable(id);
        let rect = self.ui.prev_rect(id);
        let hovered = self.ui.hovered(id, rect);
        if hovered {
            self.ui.hot = id;
            self.ui.cursor = CursorKind::ResizeHorizontal;
        }

        let span = range.max - range.min;
        let usable = span > 0.0 && span.is_finite();
        let (pointer, width) = (self.ui.input.mouse.0, rect.w.max(1.0));
        let fraction_of = |v: f64| if usable { ((v - range.min) / span).clamp(0.0, 1.0) as f32 } else { 0.0 };
        // Value under a horizontal position of the track.
        let value_at = |x: f32| range.snap(range.min + span * ((x - rect.x) / width).clamp(0.0, 1.0) as f64);

        let mut next = *value;
        if self.ui.active == id {
            if !self.ui.input.left_down() {
                self.ui.active = 0;
            } else if usable && self.ui.input.delta.0 != 0.0 {
                // The knob keeps the distance from the pointer it had when it was grabbed. Without travel the value stays, so a press alone does not pull a value between steps onto one.
                next = value_at(pointer - self.ui.retained_of(id).grab_x);
            }
        } else if hovered && self.ui.input.left_pressed() {
            self.ui.active = id;
            self.ui.focus = id;
            self.ui.focus_is_text = false;
            // A press on the knob holds it where it is; a press beside it brings the knob under the pointer.
            let knob = rect.x + width * fraction_of(*value);
            let on_knob = (pointer - knob).abs() <= self.ui.m(self.ui.theme.slider_grab);
            self.ui.retained_mut(id).grab_x = if on_knob { pointer - knob } else { 0.0 };
            if usable && !on_knob {
                next = value_at(pointer);
            }
        }

        if self.ui.theme.keyboard_focus && self.ui.focus == id && enabled && usable {
            // An arrow moves by one step, or by a hundredth of the interval where the slider moves freely; a page key by ten of those.
            let unit = if range.step > 0.0 { range.step } else { span / 100.0 };
            let mut moves = 0.0f64;
            for press in &self.ui.input.keys {
                match press.key {
                    Key::Left | Key::Down => moves -= 1.0,
                    Key::Right | Key::Up => moves += 1.0,
                    Key::PageDown => moves -= 10.0,
                    Key::PageUp => moves += 10.0,
                    _ => {}
                }
            }
            if moves != 0.0 {
                next = range.snap(*value + moves * unit);
            }
        }
        if next.is_finite() {
            *value = next;
        }

        let fraction = fraction_of(*value);
        self.ui.add(
            Style::row().grow(1.0).shrink(1.0).min_w(self.ui.m(40.0)).height_px(h),
            [0.0, h],
            Item::SliderTrack { id, fraction, enabled },
        );
        self.number_cell("max", &mut range.max, cell);
        self.label_dim("step");
        self.number_cell("step", &mut range.step, cell);
        self.end();
        self.ui.pop_scope();
        *value != before
    }

    /// Drag handle between two areas.
    pub fn splitter(&mut self, name: &str, vertical: bool) -> f32 {
        let id = self.ui.id(name);
        let rect = self.ui.prev_rect(id);
        let hovered = self.ui.hovered(id, rect);
        let cursor_kind = if vertical {
            CursorKind::ResizeHorizontal
        } else {
            CursorKind::ResizeVertical
        };
        if hovered {
            self.ui.hot = id;
            self.ui.cursor = cursor_kind;
        }

        let mut delta = 0.0f32;
        if self.ui.active == id {
            self.ui.cursor = cursor_kind;
            if self.ui.input.left_down() {
                delta = if vertical { self.ui.input.delta.0 } else { self.ui.input.delta.1 };
            } else {
                self.ui.active = 0;
            }
        } else if hovered && self.ui.input.left_pressed() {
            self.ui.active = id;
        }

        let thickness = self.ui.m(self.ui.theme.splitter);
        let style = if vertical {
            Style::row().width_px(thickness)
        } else {
            Style::row().height_px(thickness)
        };
        self.ui.add(style, [thickness, thickness], Item::Splitter { id, vertical });
        delta
    }

    /// Value shown as text without a control, for read only readouts.
    /// Deliberately outside the numeric column: a readout carries free text such as a device name, and letting it set the column width would take the track width away from every slider in the group.
    pub fn readout(&mut self, key: &str, value: &str) {
        let h = self.ui.m(self.ui.theme.row_height);
        self.begin_field(key);
        let color = self.ui.theme.text;
        self.label_styled(
            value,
            color,
            FontId::Mono,
            TextAlign::Left,
            Style::row().grow(1.0).shrink(1.0).height_px(h),
        );
        self.end();
    }
}