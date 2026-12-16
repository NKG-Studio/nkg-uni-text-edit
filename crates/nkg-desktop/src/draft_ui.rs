use crate::draft::Draft;
use eframe::egui::{self, Color32, Event, FontId, Galley, Key, Pos2, Rect, Sense, pos2, vec2};
use std::{borrow::Cow, collections::VecDeque, ops::Range, sync::Arc};

// Independent tiles make a seek independent of both file size and line length. Prefer a
// nearby line break; a line longer than a tile gets an additional soft wrap at its edge.
const TILE: u64 = 4096;
const LOOK_BACK: usize = 512;
const CLIPBOARD_LIMIT: u64 = 64 * 1024 * 1024;
type Result<T, E = String> = std::result::Result<T, E>;

fn fill(draft: &Draft, mut start: u64, mut dst: &mut [u8]) -> Result<()> {
    while !dst.is_empty() {
        let n = draft.read(start, dst)?;
        if n == 0 {
            return Err("读取编辑内容时意外到达文件末尾".into());
        }
        start += n as u64;
        dst = &mut dst[n..];
    }
    Ok(())
}

// Map invalid bytes individually, and treat CRLF as one caret stop. Only the display is
// decoded; edits and clipboard reads always address the original logical byte stream.
fn unit(bytes: &[u8]) -> (char, usize) {
    match bytes[0] {
        b'\r' => ('\n', 1 + usize::from(bytes.get(1) == Some(&b'\n'))),
        n @ 0..=127 => (char::from(n), 1),
        n => {
            let width = match n {
                0xc2..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf4 => 4,
                _ => 0,
            };
            if width != 0
                && let Some(ch) = bytes
                    .get(..width)
                    .and_then(|s| std::str::from_utf8(s).ok())
                    .and_then(|s| s.chars().next())
            {
                (ch, width)
            } else {
                (char::REPLACEMENT_CHARACTER, 1)
            }
        }
    }
}

fn floor_boundary(draft: &Draft, offset: u64) -> Result<u64> {
    let offset = offset.min(draft.len());
    if offset == 0 || offset == draft.len() {
        return Ok(offset);
    }
    let start = offset.saturating_sub(3);
    let mut bytes = [0; 7];
    let len = (draft.len() - start).min(7) as usize;
    fill(draft, start, &mut bytes[..len])?;
    let mut i = 0;
    while start + (i as u64) < offset {
        let n = unit(&bytes[i..len]).1;
        if start + ((i + n) as u64) > offset {
            break;
        }
        i += n;
    }
    Ok(start + i as u64)
}

fn next_boundary(draft: &Draft, offset: u64) -> Result<u64> {
    let len = (draft.len() - offset).min(4) as usize;
    if len == 0 {
        return Ok(offset);
    }
    let mut bytes = [0; 4];
    fill(draft, offset, &mut bytes[..len])?;
    Ok(offset + unit(&bytes[..len]).1 as u64)
}

fn tile_start(draft: &Draft, index: u64) -> Result<u64> {
    if index == 0 {
        return Ok(0);
    }
    let nominal = index * TILE;
    let start = nominal - LOOK_BACK as u64;
    let mut bytes = [0; LOOK_BACK + 1];
    // Only called for a real tile: nominal < len. The lookahead keeps CRLF intact.
    fill(draft, start, &mut bytes)?;
    if let Some(i) = (0..LOOK_BACK)
        .rev()
        .find(|&i| bytes[i] == b'\n' || (bytes[i] == b'\r' && bytes[i + 1] != b'\n'))
    {
        Ok(start + i as u64 + 1)
    } else {
        floor_boundary(draft, nominal)
    }
}

fn last_index(draft: &Draft) -> u64 {
    draft.len().saturating_sub(1) / TILE
}

#[derive(Clone, Copy, Default)]
struct Caret {
    byte: u64,
    // The end of one wrapped row and the start of the next share an offset.
    upstream: bool,
}

impl From<u64> for Caret {
    fn from(byte: u64) -> Self {
        Self {
            byte,
            upstream: false,
        }
    }
}

struct Page {
    index: u64,
    start: u64,
    end: u64,
    galley: Arc<Galley>,
    offsets: Vec<u16>, // displayed character -> relative source byte
    starts: Vec<u16>,  // visual row -> displayed character
    newline: Option<&'static str>,
}

impl Page {
    fn load(ui: &egui::Ui, draft: &Draft, index: u64, width: f32, font: &FontId) -> Result<Self> {
        let last = index == last_index(draft);
        let start = tile_start(draft, index)?;
        let end = if last {
            draft.len()
        } else {
            tile_start(draft, index + 1)?
        };
        let count = (end - start) as usize;
        let mut bytes = [0; TILE as usize + LOOK_BACK + 4];
        fill(draft, start, &mut bytes[..count])?;
        let mut text = String::with_capacity(count);
        let mut offsets = Vec::with_capacity(count + 1);
        let mut newline = None;
        let mut i = 0;
        while i < count {
            let (ch, n) = unit(&bytes[i..count]);
            if ch == '\n' && newline.is_none() {
                newline = Some(if n == 2 {
                    "\r\n"
                } else if bytes[i] == b'\r' {
                    "\r"
                } else {
                    "\n"
                });
            }
            offsets.push(i as u16);
            text.push(ch);
            i += n;
        }
        offsets.push(count as u16);
        let drop_empty_tail = !last && text.ends_with('\n');
        let mut job =
            egui::text::LayoutJob::simple(text, font.clone(), Color32::PLACEHOLDER, width);
        job.keep_trailing_whitespace = true;
        let galley = ui.painter().layout_job(job);
        let mut starts = Vec::with_capacity(galley.rows.len());
        let mut col = 0;
        for row in &galley.rows[..galley.rows.len() - usize::from(drop_empty_tail)] {
            starts.push(col as u16);
            col += row.char_count_including_newline().0;
        }
        Ok(Self {
            index,
            start,
            end,
            galley,
            offsets,
            starts,
            newline,
        })
    }

    fn byte(&self, col: usize) -> u64 {
        self.start + u64::from(self.offsets[col])
    }
}

#[derive(Clone)]
struct Row {
    page: Arc<Page>,
    n: usize,
}

impl Row {
    fn col(&self) -> usize {
        self.page.starts[self.n] as usize
    }
    fn start(&self) -> u64 {
        self.page.byte(self.col())
    }
    fn shape(&self) -> &egui::epaint::text::PlacedRow {
        &self.page.galley.rows[self.n]
    }
    fn end(&self) -> Caret {
        Caret {
            byte: self.page.byte(self.col() + self.shape().glyphs.len()),
            upstream: !self.shape().glyphs.is_empty(),
        }
    }
    fn hit(&self, x: f32) -> Caret {
        let col = self.shape().char_at(x - self.shape().pos.x).0;
        Caret {
            byte: self.page.byte(self.col() + col),
            upstream: col != 0 && col == self.shape().glyphs.len(),
        }
    }
    fn x(&self, byte: u64) -> f32 {
        let col = self.col();
        let glyphs = self.shape().glyphs.len();
        let i = self.page.offsets[col..col + glyphs]
            .partition_point(|&off| self.page.start + u64::from(off) < byte);
        self.shape().pos.x + self.shape().x_offset(i.into())
    }
}

#[derive(Default)]
struct Cache {
    key: Option<(u64, f32)>,
    font_marker: Option<Arc<Galley>>,
    newline_hint: Option<&'static str>,
    pages: VecDeque<Arc<Page>>,
}

struct Layout<'a> {
    ui: &'a egui::Ui,
    rect: Rect,
    font: FontId,
    cache: &'a mut Cache,
}

impl Layout<'_> {
    fn page(&mut self, draft: &Draft, index: u64) -> Result<Arc<Page>> {
        let width = self.rect.width().max(1.0);
        let key = (draft.revision(), width);
        if self.cache.key.as_ref() != Some(&key) {
            self.cache.pages.clear();
            self.cache.key = Some(key);
        }
        if let Some(p) = self.cache.pages.iter().find(|p| p.index == index) {
            return Ok(p.clone());
        }
        let page = Arc::new(Page::load(self.ui, draft, index, width, &self.font)?);
        if page.newline.is_some() && (index == 0 || self.cache.newline_hint.is_none()) {
            self.cache.newline_hint = page.newline;
        }
        if self.cache.pages.len() == 8 {
            self.cache.pages.pop_front();
        }
        self.cache.pages.push_back(page.clone());
        Ok(page)
    }

    fn locate(&mut self, draft: &Draft, caret: Caret) -> Result<Row> {
        let byte = caret.byte.min(draft.len());
        let mut p = self.page(draft, (byte / TILE).min(last_index(draft)))?;
        if byte >= p.end && p.index < last_index(draft) {
            p = self.page(draft, p.index + 1)?;
        }
        if caret.upstream && byte == p.start && p.index > 0 {
            let prev = self.page(draft, p.index - 1)?;
            let n = prev.starts.len() - 1;
            if !prev.galley.rows[n].ends_with_newline {
                return Ok(Row { page: prev, n });
            }
        }
        let mut n = p
            .starts
            .partition_point(|&col| p.byte(col as usize) <= byte)
            .saturating_sub(1);
        if caret.upstream
            && n > 0
            && p.byte(p.starts[n] as usize) == byte
            && !p.galley.rows[n - 1].ends_with_newline
        {
            n -= 1;
        }
        Ok(Row { page: p, n })
    }

    fn shift(&mut self, draft: &Draft, mut row: Row, mut delta: isize) -> Result<Row> {
        while delta > 0 {
            let here = row.page.starts.len() - 1 - row.n;
            if delta as usize <= here {
                row.n += delta as usize;
                break;
            }
            row.n += here;
            if row.page.index == last_index(draft) {
                break;
            }
            delta -= here as isize + 1;
            row = Row {
                page: self.page(draft, row.page.index + 1)?,
                n: 0,
            };
        }
        while delta < 0 {
            if delta.unsigned_abs() <= row.n {
                row.n -= delta.unsigned_abs();
                break;
            }
            delta += row.n as isize + 1;
            row.n = 0;
            if row.page.index == 0 {
                break;
            }
            row.page = self.page(draft, row.page.index - 1)?;
            row.n = row.page.starts.len() - 1;
        }
        Ok(row)
    }

    // Visit only the visible rows, putting each galley on screen once even when many
    // of its rows are visible. The final empty row of a non-final tile is never visited.
    fn visible(
        &mut self,
        draft: &Draft,
        mut row: Row,
        mut visit: impl FnMut(&Row, Pos2, bool) -> bool,
    ) -> Result<()> {
        let mut y = self.rect.top();
        while y < self.rect.bottom() {
            let origin = pos2(self.rect.left(), y - row.shape().min_y());
            let first = row.n;
            while row.n < row.page.starts.len() && y < self.rect.bottom() {
                let bottom = origin.y + row.shape().max_y();
                if !visit(&row, origin, row.n == first) {
                    return Ok(());
                }
                y = bottom;
                row.n += 1;
            }
            if y >= self.rect.bottom() || row.page.index == last_index(draft) {
                break;
            }
            row = Row {
                page: self.page(draft, row.page.index + 1)?,
                n: 0,
            };
        }
        Ok(())
    }

    fn hit(&mut self, draft: &Draft, top: Row, pointer: Pos2) -> Result<Caret> {
        let x = pointer.x - self.rect.left();
        let mut hit = top.hit(x);
        self.visible(draft, top, |row, origin, _| {
            hit = row.hit(x);
            pointer.y >= origin.y + row.shape().max_y()
        })?;
        Ok(hit)
    }

    fn newline(&mut self, draft: &Draft, caret: Caret) -> Result<&'static str> {
        if let Some(s) = self.locate(draft, caret)?.page.newline {
            return Ok(s);
        }
        Ok(self
            .page(draft, 0)?
            .newline
            .or(self.cache.newline_hint)
            .unwrap_or("\n"))
    }
}

fn clipboard_text(draft: &Draft, range: Range<u64>) -> Result<String> {
    let n = range.end - range.start;
    if n > CLIPBOARD_LIMIT {
        return Err(
            "所选内容超过系统剪贴板的 64 MiB 安全上限，未复制或剪切。仍可直接删除或替换选区。"
                .into(),
        );
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(n as usize)
        .map_err(|_| "剪贴板可用内存不足，未复制或剪切")?;
    bytes.resize(n as usize, 0);
    fill(draft, range.start, &mut bytes)?;
    String::from_utf8(bytes)
        .map_err(|_| "选区含有无效 UTF-8 字节，不能无损复制到文本剪贴板，未复制或剪切".into())
}

// egui-winit normalizes CRLF to LF on paste. Restore the document's newline style
// without changing existing CR or CRLF sequences supplied by other integrations.
fn pasted<'a>(text: &'a str, newline: &str) -> Cow<'a, str> {
    if newline == "\n" {
        return Cow::Borrowed(text);
    }
    let needs_conversion = |i: usize| i == 0 || text.as_bytes()[i - 1] != b'\r';
    let count = text
        .match_indices('\n')
        .filter(|(i, _)| needs_conversion(*i))
        .count();
    if count == 0 {
        return Cow::Borrowed(text);
    }
    let mut result = String::with_capacity(text.len() + count * (newline.len() - 1));
    let mut start = 0;
    for (i, _) in text.match_indices('\n') {
        if needs_conversion(i) {
            result.push_str(&text[start..i]);
            result.push_str(newline);
            start = i + 1;
        }
    }
    result.push_str(&text[start..]);
    Cow::Owned(result)
}

#[derive(Default)]
struct Selection {
    caret: Caret,
    anchor: u64,
    preferred_x: Option<f32>,
}

impl Selection {
    fn range(&self) -> Range<u64> {
        self.anchor.min(self.caret.byte)..self.anchor.max(self.caret.byte)
    }
    fn go(&mut self, target: Caret, extend: bool) {
        self.caret = target;
        if !extend {
            self.anchor = target.byte;
        }
        self.preferred_x = None;
    }
    fn replace(&mut self, draft: &mut Draft, range: Range<u64>, text: &str) -> Result<()> {
        if range.is_empty() && text.is_empty() {
            return Ok(());
        }
        let start = range.start;
        draft.replace(range, text)?;
        self.go(
            floor_boundary(draft, start + text.len() as u64)?.into(),
            false,
        );
        Ok(())
    }

    fn event(
        &mut self,
        layout: &mut Layout<'_>,
        draft: &mut Draft,
        event: Event,
        rows: isize,
        preedit: &mut String,
    ) -> Result<bool> {
        let range = self.range();
        match event {
            Event::Copy | Event::Cut => {
                if range.is_empty() {
                    return Ok(false);
                }
                layout
                    .ui
                    .ctx()
                    .copy_text(clipboard_text(draft, range.clone())?);
                if event == Event::Cut {
                    self.replace(draft, range, "")?;
                } else {
                    return Ok(false);
                }
            }
            Event::Text(text) if !text.is_empty() && text != "\r" && text != "\n" => {
                self.replace(draft, range, &text)?
            }
            Event::Paste(text) if !text.is_empty() => {
                let style = layout.newline(draft, self.caret)?;
                self.replace(draft, range, &pasted(&text, style))?;
            }
            Event::Ime(egui::ImeEvent::Preedit { text, .. }) => {
                *preedit = text;
                return Ok(true);
            }
            Event::Ime(egui::ImeEvent::Commit(text)) => {
                preedit.clear();
                if !text.is_empty() {
                    self.replace(draft, range, &text)?;
                }
            }
            Event::Key {
                key,
                pressed: true,
                modifiers: m,
                ..
            } => match key {
                Key::A if m.command => {
                    self.anchor = 0;
                    self.go(draft.len().into(), true);
                }
                Key::Z | Key::Y if m.command => {
                    let pos = if key == Key::Y || m.shift {
                        draft.redo()
                    } else {
                        draft.undo()
                    };
                    if let Some(pos) = pos {
                        self.go(floor_boundary(draft, pos)?.into(), false);
                    }
                }
                Key::Enter if !m.command => {
                    let newline = layout.newline(draft, self.caret)?;
                    self.replace(draft, range, newline)?;
                }
                Key::Tab if !m.command => self.replace(draft, range, "\t")?,
                Key::Delete | Key::Backspace => {
                    let span = if !range.is_empty() {
                        range
                    } else if key == Key::Backspace {
                        floor_boundary(draft, self.caret.byte.saturating_sub(1))?..self.caret.byte
                    } else {
                        self.caret.byte..next_boundary(draft, self.caret.byte)?
                    };
                    self.replace(draft, span, "")?;
                }
                Key::ArrowLeft | Key::ArrowRight => {
                    let right = key == Key::ArrowRight;
                    let byte = if !m.shift && !range.is_empty() {
                        if right { range.end } else { range.start }
                    } else if right {
                        next_boundary(draft, self.caret.byte)?
                    } else {
                        floor_boundary(draft, self.caret.byte.saturating_sub(1))?
                    };
                    self.go(byte.into(), m.shift);
                }
                Key::Home | Key::End => {
                    let end = key == Key::End;
                    let target = if m.command {
                        (if end { draft.len() } else { 0 }).into()
                    } else {
                        let row = layout.locate(draft, self.caret)?;
                        if end { row.end() } else { row.start().into() }
                    };
                    self.go(target, m.shift);
                }
                Key::ArrowUp | Key::ArrowDown | Key::PageUp | Key::PageDown => {
                    let row = layout.locate(draft, self.caret)?;
                    let x = self.preferred_x.unwrap_or_else(|| row.x(self.caret.byte));
                    let delta = match key {
                        Key::ArrowUp => -1,
                        Key::ArrowDown => 1,
                        Key::PageUp => -rows,
                        _ => rows,
                    };
                    let dest = layout.shift(draft, row, delta)?;
                    self.go(dest.hit(x), m.shift);
                    self.preferred_x = Some(x);
                }
                _ => return Ok(false),
            },
            _ => return Ok(false),
        }
        preedit.clear();
        Ok(true)
    }
}

#[derive(Default)]
pub(super) struct DraftEditor {
    selection: Selection,
    cache: Cache,
    top: u64,
    jump_to: Option<u64>,
    wheel: f32,
    dragging: bool,
    grab: f32,
    preedit: String,
}

impl DraftEditor {
    pub(super) fn jump(&mut self, offset: u64) {
        self.jump_to = Some(offset);
        self.cache.pages.clear();
        self.cache.newline_hint = None;
        self.dragging = false;
        self.preedit.clear();
        self.wheel = 0.0;
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, draft: &mut Draft) -> Result<()> {
        let (id, full) = ui.allocate_space(ui.available_size().max(vec2(1.0, 1.0)));
        let bar = Rect::from_min_max(
            pos2((full.right() - 15.0).max(full.left()), full.top()),
            full.max,
        );
        let body = Rect::from_min_max(full.min, pos2(bar.left(), full.bottom()));
        let rect = body.shrink(3.0);
        if rect.width() < 1.0 || rect.height() < 1.0 {
            return Ok(());
        }
        let response = ui
            .interact(body, id, Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::Text);
        let scroll = ui.interact(bar, id.with("scroll"), Sense::click_and_drag());
        if response.hovered() {
            ui.output_mut(|o| o.mutable_text_under_cursor = true);
        }
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        // A galley from egui's own cache doubles as a generation marker: atlas resets
        // invalidate its UVs as well as ours. It also gives the exact pixel-rounded height.
        let marker = ui
            .painter()
            .layout_no_wrap(String::new(), font.clone(), Color32::PLACEHOLDER);
        if !self
            .cache
            .font_marker
            .as_ref()
            .is_some_and(|p| Arc::ptr_eq(p, &marker))
        {
            self.cache.pages.clear();
        }
        let height = marker.rows[0].height().max(1.0);
        self.cache.font_marker = Some(marker);
        let rows = (rect.height() / height).floor().max(1.0) as isize;
        let mut layout = Layout {
            ui,
            rect,
            font,
            cache: &mut self.cache,
        };
        if let Some(offset) = self.jump_to.take() {
            let pos = floor_boundary(draft, offset)?;
            self.selection.go(pos.into(), false);
            self.top = pos;
            response.request_focus();
        }
        let bottom = layout.locate(draft, draft.len().into())?;
        let mut max_top = layout.shift(draft, bottom, 1 - rows)?.start();
        let mut top = layout.locate(draft, self.top.min(max_top).into())?;
        let (pos, pressed, down, shift, dt) = ui.input(|i| {
            (
                i.pointer.interact_pos(),
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.modifiers.shift,
                i.stable_dt,
            )
        });
        if response.hovered() || scroll.hovered() || self.dragging {
            self.wheel -= ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta.y));
            let steps = (self.wheel / height).trunc() as isize;
            if steps != 0 {
                self.wheel %= height;
                top = layout.shift(draft, top, steps.clamp(-rows * 4, rows * 4))?;
            }
        }
        let thumb = |offset: u64, max: u64, len: u64| {
            let h = (bar.height() * (1.0 - max as f64 / len.max(1) as f64) as f32)
                .clamp(20.0_f32.min(bar.height()), bar.height());
            let y = bar.top()
                + (bar.height() - h) * (offset.min(max) as f64 / max.max(1) as f64) as f32;
            Rect::from_min_size(
                pos2(bar.left() + 2.0, y),
                vec2((bar.width() - 4.0).max(1.0), h),
            )
        };
        let handle = thumb(top.start(), max_top, draft.len());
        let travel = bar.height() - handle.height();
        if let Some(pos) = pos
            && (scroll.is_pointer_button_down_on() || scroll.clicked())
            && travel > 0.0
        {
            let y = handle.top();
            if pressed || scroll.clicked() {
                self.grab = if (y..=handle.bottom()).contains(&pos.y) {
                    pos.y - y
                } else {
                    handle.height() * 0.5
                };
            }
            let f = ((pos.y - bar.top() - self.grab) / travel).clamp(0.0, 1.0);
            top = layout.locate(draft, ((f64::from(f) * max_top as f64) as u64).into())?;
            response.request_focus();
        }
        if top.start() > max_top {
            top = layout.locate(draft, max_top.into())?;
        }
        if let Some(pos) = pos {
            if pressed && (response.contains_pointer() || response.is_pointer_button_down_on()) {
                response.request_focus();
                ui.memory_mut(|m| m.interrupt_ime());
                self.preedit.clear();
                let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(pos);
                self.selection
                    .go(layout.hit(draft, top.clone(), origin)?, shift);
                self.dragging = true;
            }
            if self.dragging {
                let gap = if pos.y < rect.top() + 8.0 {
                    pos.y - rect.top() - 8.0
                } else if pos.y > rect.bottom() - 8.0 {
                    pos.y - rect.bottom() + 8.0
                } else {
                    0.0
                };
                if down && response.dragged_by(egui::PointerButton::Primary) && gap != 0.0 {
                    let steps =
                        ((gap.abs() * dt.clamp(0.01, 0.1) * 2.0).ceil() as isize).clamp(1, rows);
                    top = layout.shift(draft, top, if gap < 0.0 { -steps } else { steps })?;
                    if top.start() > max_top {
                        top = layout.locate(draft, max_top.into())?;
                    }
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(45));
                }
                self.selection
                    .go(layout.hit(draft, top.clone(), pos)?, true);
            }
        }
        if !down {
            self.dragging = false;
        }
        self.top = top.start();
        let mut reveal = false;
        if response.has_focus() {
            let filter = egui::EventFilter {
                tab: true,
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: false,
            };
            ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
            // Move large pastes out of the input queue instead of cloning their strings.
            // Other widgets still see pointer events and unhandled application shortcuts.
            let events: Vec<_> = ui.input_mut(|i| {
                i.events
                    .extract_if(.., |e| match e {
                        Event::Text(_)
                        | Event::Paste(_)
                        | Event::Copy
                        | Event::Cut
                        | Event::Ime(_) => true,
                        Event::Key {
                            key,
                            pressed: true,
                            modifiers,
                            ..
                        } => match key {
                            Key::A | Key::Y | Key::Z => modifiers.command,
                            Key::Enter | Key::Tab => !modifiers.command,
                            Key::Home
                            | Key::End
                            | Key::ArrowLeft
                            | Key::ArrowRight
                            | Key::ArrowUp
                            | Key::ArrowDown
                            | Key::PageUp
                            | Key::PageDown
                            | Key::Backspace
                            | Key::Delete => true,
                            _ => false,
                        },
                        _ => false,
                    })
                    .collect()
            });
            for event in events {
                reveal |=
                    self.selection
                        .event(&mut layout, draft, event, rows, &mut self.preedit)?;
            }
        } else {
            self.preedit.clear();
        }
        if reveal {
            let bottom = layout.locate(draft, draft.len().into())?;
            max_top = layout.shift(draft, bottom, 1 - rows)?.start();
            top = layout.locate(draft, self.top.min(max_top).into())?;
            let target = layout.locate(draft, self.selection.caret)?;
            if target.start() < top.start() {
                top = target;
            } else {
                let end = layout.shift(draft, top.clone(), rows - 1)?;
                if target.start() > end.start() {
                    top = layout.shift(draft, target, 1 - rows)?;
                }
            }
            self.top = top.start();
        }
        let painter = ui.painter_at(rect);
        let range = self.selection.range();
        let caret_row = if response.has_focus() {
            Some(layout.locate(draft, self.selection.caret)?)
        } else {
            None
        };
        let mut caret_rect = None;
        // Paint the background pass first so selection color doesn't cover the glyphs.
        layout.visible(draft, top.clone(), |row, origin, _| {
            let shape = row.shape();
            let start = row.start();
            let end = row.end().byte;
            let bounds = shape.rect().translate(origin.to_vec2());
            if !range.is_empty()
                && range.start < end + u64::from(shape.ends_with_newline)
                && range.end > start
            {
                let left = origin.x + row.x(range.start);
                let right = if range.end > end {
                    rect.right()
                } else {
                    origin.x + row.x(range.end)
                };
                painter.rect_filled(
                    Rect::from_min_max(pos2(left, bounds.top()), pos2(right, bounds.bottom())),
                    0.0,
                    ui.visuals().selection.bg_fill,
                );
            }
            if caret_row
                .as_ref()
                .is_some_and(|c| c.page.index == row.page.index && c.n == row.n)
            {
                let x = (origin.x + row.x(self.selection.caret.byte)).min(rect.right() - 1.0);
                caret_rect = Some(Rect::from_min_max(
                    pos2(x, bounds.top()),
                    pos2(x + 1.0, bounds.bottom()),
                ));
            }
            true
        })?;
        layout.visible(draft, top, |row, origin, first| {
            if first {
                painter.galley(origin, row.page.galley.clone(), ui.visuals().text_color());
            }
            true
        })?;
        if response.has_focus() {
            let cursor = caret_rect.unwrap_or(Rect::from_min_size(rect.min, vec2(1.0, height)));
            let global = ui
                .ctx()
                .layer_transform_to_global(ui.layer_id())
                .unwrap_or_default();
            ui.output_mut(|o| {
                o.ime = Some(egui::output::IMEOutput {
                    rect: global * rect,
                    cursor_rect: global * cursor,
                    should_interrupt_composition: false,
                })
            });
            if caret_rect.is_some() {
                painter.vline(
                    cursor.left(),
                    cursor.y_range(),
                    ui.visuals().text_cursor.stroke,
                );
                if !self.preedit.is_empty() {
                    let galley = painter.layout_no_wrap(
                        self.preedit.clone(),
                        layout.font.clone(),
                        ui.visuals().text_color(),
                    );
                    let bounds = Rect::from_min_size(cursor.min, galley.size());
                    painter.rect_filled(bounds, 0.0, ui.visuals().extreme_bg_color);
                    painter.galley(cursor.min, galley, ui.visuals().text_color());
                    painter.hline(
                        bounds.x_range(),
                        bounds.bottom(),
                        ui.visuals().text_cursor.stroke,
                    );
                }
            }
        }
        ui.painter()
            .rect_filled(bar, 2.0, ui.visuals().extreme_bg_color);
        ui.painter().rect_filled(
            thumb(self.top, max_top, draft.len()),
            3.0,
            ui.style().interact(&scroll).fg_stroke.color,
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Modifiers, RawInput};
    use nkg_text_engine::TextDocument;
    use std::io::Write;
    use tempfile::NamedTempFile;

    fn document(bytes: &[u8]) -> (NamedTempFile, Draft) {
        let mut f = NamedTempFile::new().unwrap();
        f.write_all(bytes).unwrap();
        f.flush().unwrap();
        let draft = Draft::new(TextDocument::open(f.path()).unwrap());
        (f, draft)
    }

    fn frame(
        ctx: &Context,
        editor: &mut DraftEditor,
        draft: &mut Draft,
        events: Vec<Event>,
    ) -> egui::FullOutput {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 120.0))),
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| editor.show(ui, draft).unwrap())
    }

    fn key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            modifiers,
            physical_key: None,
            pressed: true,
            repeat: false,
        }
    }

    #[test]
    fn tile_boundaries_never_split_a_codepoint_or_crlf() {
        for token in ["界", "🦀", "\r\n"] {
            for split in 1..token.len() {
                let start = TILE as usize - split;
                let mut bytes = vec![b'x'; start];
                bytes.extend_from_slice(token.as_bytes());
                bytes.extend_from_slice(b"end");
                let (_f, draft) = document(&bytes);
                assert_eq!(tile_start(&draft, 1).unwrap(), start as u64);
                assert_eq!(floor_boundary(&draft, TILE).unwrap(), start as u64);
                assert_eq!(
                    next_boundary(&draft, start as u64).unwrap(),
                    (start + token.len()) as u64
                );
            }
        }
    }

    #[test]
    fn clipboard_rejection_does_not_modify_invalid_source_bytes() {
        let (_f, mut draft) = document(b"\xffA\x80\r\nB");
        assert!(clipboard_text(&draft, 0..3).is_err());
        assert!(clipboard_text(&draft, 0..CLIPBOARD_LIMIT + 1).is_err());
        let mut selection = Selection::default();
        selection.replace(&mut draft, 1..2, "文").unwrap();
        let mut out = [0; 8];
        fill(&draft, 0, &mut out).unwrap();
        assert_eq!(out, *b"\xff\xe6\x96\x87\x80\r\nB");
    }

    #[test]
    fn global_shift_selection_cut_paste_undo_and_redo() {
        let text = "跨窗口\r\n".repeat(1600);
        let (_f, mut draft) = document(text.as_bytes());
        let mut editor = DraftEditor::default();
        editor.jump("跨".len() as u64);
        let ctx = Context::default();
        let keys = Modifiers {
            command: true,
            shift: true,
            ..Default::default()
        };
        let cut = frame(
            &ctx,
            &mut editor,
            &mut draft,
            vec![key(Key::End, keys), Event::Cut],
        );
        assert!(
            cut.platform_output
                .commands
                .iter()
                .any(|c| matches!(c, egui::OutputCommand::CopyText(s) if s == &text["跨".len()..]))
        );
        assert_eq!(clipboard_text(&draft, 0..draft.len()).unwrap(), "跨");
        frame(
            &ctx,
            &mut editor,
            &mut draft,
            vec![key(Key::Z, Modifiers::COMMAND)],
        );
        assert_eq!(clipboard_text(&draft, 0..draft.len()).unwrap(), text);
        frame(
            &ctx,
            &mut editor,
            &mut draft,
            vec![
                key(Key::Y, Modifiers::COMMAND),
                key(Key::A, Modifiers::COMMAND),
                Event::Paste("新\n文".into()),
            ],
        );
        assert_eq!(clipboard_text(&draft, 0..draft.len()).unwrap(), "新\r\n文");
    }

    #[test]
    fn ime_preedit_is_transient_and_crlf_deletes_in_one_step() {
        let (_f, mut draft) = document(b"A\r\nB");
        let mut editor = DraftEditor::default();
        editor.jump(1);
        let ctx = Context::default();
        frame(
            &ctx,
            &mut editor,
            &mut draft,
            vec![Event::Ime(egui::ImeEvent::Preedit {
                text: "wen".into(),
                active_range_chars: None,
            })],
        );
        assert!(!draft.dirty());
        assert_eq!(editor.preedit, "wen");
        frame(
            &ctx,
            &mut editor,
            &mut draft,
            vec![
                Event::Ime(egui::ImeEvent::Commit("文".into())),
                key(Key::Enter, Modifiers::NONE),
            ],
        );
        assert_eq!(
            clipboard_text(&draft, 0..draft.len()).unwrap(),
            "A文\r\n\r\nB"
        );
        frame(
            &ctx,
            &mut editor,
            &mut draft,
            vec![
                key(Key::Backspace, Modifiers::NONE),
                key(Key::Delete, Modifiers::NONE),
            ],
        );
        assert_eq!(clipboard_text(&draft, 0..draft.len()).unwrap(), "A文B");
    }

    #[test]
    fn dragging_past_viewport_scrolls_and_keeps_original_anchor() {
        let text = "line of text\n".repeat(1800);
        let (_f, mut draft) = document(text.as_bytes());
        let mut editor = DraftEditor::default();
        let ctx = Context::default();
        editor.jump(0);
        frame(&ctx, &mut editor, &mut draft, vec![]);
        let pos = pos2(4.0, 5.0);
        let button = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        frame(
            &ctx,
            &mut editor,
            &mut draft,
            vec![Event::PointerMoved(pos), button(pos, true)],
        );
        let anchor = editor.selection.anchor;
        let outside = pos2(230.0, 225.0);
        frame(
            &ctx,
            &mut editor,
            &mut draft,
            vec![Event::PointerMoved(outside)],
        );
        let first = editor.selection.caret.byte;
        for _ in 0..4 {
            frame(&ctx, &mut editor, &mut draft, vec![]);
        }
        assert_eq!(editor.selection.anchor, anchor);
        assert!(editor.top > anchor && editor.selection.caret.byte > first);
        frame(&ctx, &mut editor, &mut draft, vec![button(outside, false)]);
        assert!(!editor.dragging);
    }

    #[test]
    fn seeking_and_editing_a_long_unbroken_line_keeps_layout_bounded() {
        let text = "abcd".repeat(40 * TILE as usize);
        let (_f, mut draft) = document(text.as_bytes());
        let ctx = Context::default();
        let mut editor = DraftEditor::default();
        let offset = 99 * TILE + 17;
        editor.jump(offset);
        frame(
            &ctx,
            &mut editor,
            &mut draft,
            vec![Event::Text("界".into())],
        );
        assert_eq!(editor.selection.caret.byte, offset + 3);
        assert_eq!(clipboard_text(&draft, offset..offset + 3).unwrap(), "界");
        assert!(editor.top > TILE && editor.cache.pages.len() <= 8);
        assert!(
            editor
                .cache
                .pages
                .iter()
                .all(|p| p.end - p.start <= TILE + LOOK_BACK as u64)
        );
    }
}
