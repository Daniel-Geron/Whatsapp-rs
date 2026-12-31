//! Text boxes for Hebrew and mixed text: egui draws them, and what it does with the arrow keys, the
//! mouse, the cursor and what's selected (it takes every row to go from left to right) is done here.

use super::*;
use egui::text::CCursorRange;
use egui::vec2;

/// Lays `text` out for a text box, in one look or in `looks` (which parts look how, all of it).
/// (`lines` stays empty for one without right-to-left letters: egui does those by itself.)
fn lay_box(p: &Painter, text: &str, font: &FontId, color: Color32, looks: Option<Vec<(Range<usize>, TextFormat)>>, width: f32, multiline: bool, lines: &mut Vec<Line>) -> Arc<Galley> {
    lines.clear();
    let fmt = TextFormat::simple(font.clone(), color);
    let looks = looks.filter(|l| !l.is_empty()).unwrap_or_else(|| vec![(0..text.len(), fmt.clone())]);
    if has_rtl(text) {
        let width = if width.is_finite() && width > 1.0 { width } else { 0.0 };
        let rows = rows(text, if multiline { width } else { 0.0 }, &|s| measured(p, text, &looks, s), &[]);
        if let Some((mut g, all)) = lay(p, text, &rows, &looks, width, multiline) {
            // where egui thinks the cursor is at the end of a row is `size.x`
            for (row, line) in g.rows.iter_mut().zip(&all) {
                let x = row.pos.x;
                Arc::make_mut(&mut row.row).size.x = line.signs.last().map_or(0.0, |s| s.end() - x);
            }
            g.rect = g.rect.union(Rect::from_min_max(pos2(0.0, 0.0), pos2(width, g.rect.bottom())));
            g.mesh_bounds = g.mesh_bounds.union(g.rect);
            *lines = all;
            return Arc::new(g);
        }
    }
    let sections = looks.into_iter().map(|(r, f)| LayoutSection::new(ByteIndex(r.start)..ByteIndex(r.end), f)).collect();
    let mut job = LayoutJob { text: text.to_owned(), sections, ..Default::default() };
    job.wrap.max_width = if multiline { width.max(1.0) } else { f32::INFINITY };
    job.keep_trailing_whitespace = true;
    p.layout_job(job)
}

/// Where the cursor is: (row, x), and whether the letter it stands at goes from right to left.
///
/// Where two directions meet, one place in the text is two places on screen: after "Dan" in
/// "שלום Dan שלום" is at the right of that word, and before the space that follows is at its left.
/// `prefer_next_row` says which it is: with the letter that comes after the cursor, or else with
/// the one before it.
fn caret(g: &Galley, lines: &[Line], at: CCursor) -> (usize, f32, bool) {
    let l = g.layout_from_cursor(at);
    let r = l.row.min(g.rows.len().saturating_sub(1));
    let k = l.column.0;
    let start = g.rows.get(r).map_or(0.0, |row| row.pos.x);
    let Some(line) = lines.get(r) else { return (r, start, false) };
    let before = line.signs.iter().find(|s| s.from < k && k <= s.to);
    let after = line.signs.iter().find(|s| s.from <= k && k < s.to);
    match (before, after) {
        (Some(s), None) => (r, s.end(), s.rtl),
        (Some(s), Some(_)) if !at.prefer_next_row => (r, s.end(), s.rtl),
        (_, Some(s)) => (r, s.start(), s.rtl),
        (None, None) => (r, start, line.rtl),
    }
}

/// One step to the right (or left) on screen, over one sign: in mixed text that isn't always the
/// next one.
fn sideways(g: &Galley, lines: &[Line], at: CCursor, right: bool, total: usize) -> CCursor {
    let (r, x, _) = caret(g, lines, at);
    let (Some(line), Some(&base)) = (lines.get(r), row_starts(g).get(r)) else { return at };
    let ahead = |s: &&Sign| s.right - s.left > 0.1 && if right { s.left > x - 0.05 } else { s.right < x + 0.05 };
    let near = |s: &&Sign| if right { s.left - x } else { x - s.right };
    let n = g.rows[r].glyphs.len();
    let newline = g.rows[r].ends_with_newline;
    let next_row = CCursor { index: CharIndex((base + n + usize::from(newline)).min(total)), prefer_next_row: true };
    match line.signs.iter().filter(ahead).min_by(|a, b| near(a).total_cmp(&near(b))) {
        Some(s) if right == s.rtl => CCursor { index: CharIndex(base + s.from), prefer_next_row: true },
        // (after the last space of a row that goes on below is where the next one starts)
        Some(s) if s.to == n && !newline && r + 1 < g.rows.len() => next_row,
        Some(s) => CCursor { index: CharIndex(base + s.to), prefer_next_row: false },
        // at the side of the row: on the one after it or before it, whichever comes there
        None if right != line.rtl => next_row,
        None => CCursor::new(base.saturating_sub(1)),
    }
}

/// Where the characters `sel` are, as few rectangles as possible.
fn marked(g: &Galley, lines: &[Line], sel: Range<usize>) -> Vec<Rect> {
    let mut out = vec![];
    for ((row, line), base) in g.rows.iter().zip(lines).zip(row_starts(g)) {
        let mut spans: Vec<(f32, f32)> = line.signs.iter().filter(|s| s.from + base < sel.end && sel.start < s.to + base).map(|s| (s.left, s.right)).collect();
        // a newline that's selected shows as a little at the end of its row
        let n = row.glyphs.len();
        if row.ends_with_newline && sel.contains(&(base + n)) {
            let (l, r) = line.signs.iter().fold((row.pos.x, row.pos.x), |(l, r), s| (l.min(s.left), r.max(s.right)));
            spans.push(if line.rtl { (l - 5.0, l) } else { (r, r + 5.0) });
        }
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut all: Vec<(f32, f32)> = vec![];
        for s in spans {
            match all.last_mut() {
                Some(m) if s.0 <= m.1 + 0.5 => m.1 = m.1.max(s.1),
                _ => all.push(s),
            }
        }
        out.extend(all.into_iter().map(|(l, r)| Rect::from_min_max(pos2(l, row.pos.y), pos2(r, row.pos.y + row.size.y))));
    }
    out
}

/// Backspace and Delete next to an emoji made of several characters (❤️, 👍🏽, 👨‍👩‍👧) remove all of it:
/// egui removes one character, and what's left of it is another emoji or can't be seen. Returns
/// whether something was removed.
fn delete_sign(ui: &egui::Ui, id: egui::Id, text: &mut String) -> bool {
    let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), id) else { return false };
    let Some(at) = st.cursor.char_range().and_then(|r| r.single()).map(|c| c.index.0) else { return false };
    let byte = text.char_indices().nth(at).map_or(text.len(), |c| c.0);
    let mut gone: Option<Range<usize>> = None;
    ui.input_mut(|i| {
        i.events.retain(|e| {
            let egui::Event::Key { key, pressed: true, modifiers, .. } = e else { return true };
            if gone.is_some() || !modifiers.is_none() {
                return true;
            }
            let sign = match key {
                // (a letter's vowel points go one by one)
                egui::Key::Backspace => text[..byte].graphemes(true).next_back().filter(|g| !g.starts_with(char::is_alphabetic)).map(|g| byte - g.len()..byte),
                egui::Key::Delete => text[byte..].graphemes(true).next().map(|g| byte..byte + g.len()),
                _ => None,
            };
            gone = sign.filter(|r| text[r.clone()].chars().nth(1).is_some());
            gone.is_none()
        });
    });
    let Some(r) = gone else { return false };
    let at = CCursor::new(text[..r.start].chars().count());
    text.replace_range(r, "");
    st.cursor.set_char_range(Some(CCursorRange::one(at)));
    st.store(ui.ctx(), id);
    true
}

/// A cursor that got inside a sign goes to its end, or to its start if that's where it came from.
fn outside(text: &str, c: CCursor, was: Option<usize>) -> CCursor {
    let mut n = 0;
    for g in text.graphemes(true) {
        let to = n + g.chars().count();
        if c.index.0 <= n {
            break;
        }
        if c.index.0 < to {
            let back = was.is_some_and(|w| c.index.0 < w);
            return CCursor { index: CharIndex(if back { n } else { to }), ..c };
        }
        n = to;
    }
    c
}

enum Move {
    Side(bool),
    Rows(i32),
}

/// A text box that handles Hebrew / mixed text: shows it in the right order, puts the cursor
/// where you click, moves it the way the arrow keys point, and marks what's selected. Emoji count as
/// one character for the cursor and for deleting. Also returns the number of laid-out rows.
pub fn text_edit(
    ui: &mut egui::Ui,
    text: &mut String,
    font: FontId,
    multiline: bool,
    salt: &str,
    cfg: impl FnOnce(egui::TextEdit) -> egui::TextEdit,
) -> (egui::Response, usize) {
    text_edit_styled(ui, text, font, multiline, salt, None, cfg)
}

/// A [`text_edit`] whose text looks the way `looks` says (it gets the text and its color, and
/// says which parts look how). While something is selected in it, where that starts on screen is
/// kept as a temporary `Rect` under `Id::new(("bidi_edit", salt)).with("picked")`.
pub fn text_edit_styled(
    ui: &mut egui::Ui,
    text: &mut String,
    font: FontId,
    multiline: bool,
    salt: &str,
    looks: Option<&dyn Fn(&str, Color32) -> Vec<(Range<usize>, TextFormat)>>,
    cfg: impl FnOnce(egui::TextEdit) -> egui::TextEdit,
) -> (egui::Response, usize) {
    // global, so callers can find it (e.g. the composer checks focus before the ScrollArea)
    let id = egui::Id::new(("bidi_edit", salt));
    let focused = ui.memory(|m| m.has_focus(id));
    let deleted = focused && delete_sign(ui, id, text);
    // then the arrows, the mouse, the cursor and what's selected are done here: egui takes every
    // row to go from left to right
    let own = has_rtl(text);
    let before = egui::TextEdit::load_state(ui.ctx(), id);
    let was = before.as_ref().and_then(|s| s.cursor.char_range());
    let mut moves: Vec<(Move, bool)> = vec![];
    // (whoever asks for the keys after this gets them all)
    let events = (own && focused).then(|| ui.input(|i| i.events.clone()));
    if events.is_some() {
        // Ctrl+arrow goes by words, in the direction the line is read in
        let line = text.chars().take(was.map_or(0, |r| r.primary.index.0)).filter(|c| *c == '\n').count();
        let back = directions(text).get(line).copied().unwrap_or(false);
        ui.input_mut(|i| {
            i.events.retain_mut(|e| {
                use egui::Key::*;
                let egui::Event::Key { key, pressed, modifiers, .. } = e else { return true };
                let words = modifiers.ctrl || modifiers.alt || modifiers.command;
                let m = match key {
                    ArrowLeft | ArrowRight if words => {
                        if back {
                            *key = if *key == ArrowLeft { ArrowRight } else { ArrowLeft };
                        }
                        return true;
                    }
                    ArrowLeft | ArrowRight => Move::Side(*key == ArrowRight),
                    ArrowUp if multiline && !words => Move::Rows(-1),
                    ArrowDown if multiline && !words => Move::Rows(1),
                    _ => return true,
                };
                if *pressed {
                    moves.push((m, modifiers.shift));
                }
                false
            });
        });
    }
    let style = ui.style().clone();
    if own {
        let v = ui.visuals_mut();
        v.text_cursor.stroke.color = Color32::TRANSPARENT;
        v.text_cursor.blink = false;
        v.selection.bg_fill = Color32::TRANSPARENT;
    }
    let layer = ui.layer_id();
    let first = ui.ctx().graphics_mut(|g| g.entry(layer).next_idx().0);
    let mut lines = vec![];
    let out = {
        let mut lay = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, w: f32| {
            let color = ui.visuals().text_color();
            let styled = looks.map(|f| f(buf.as_str(), color));
            lay_box(ui.painter(), buf.as_str(), &font, color, styled, w, multiline, &mut lines)
        };
        let te = if multiline { egui::TextEdit::multiline(text) } else { egui::TextEdit::singleline(text) };
        cfg(te.id(id).font(font.clone()).layouter(&mut lay)).show(ui)
    };
    ui.set_style(style);
    if let Some(e) = events {
        ui.input_mut(|i| i.events = e);
    }
    let mut resp = out.response.response;
    if deleted {
        resp.mark_changed();
    }
    let g = out.galley;
    let height = g.rows.len();
    let shown = out.state.cursor.char_range();
    let mut st = out.state;
    let mut range = shown;
    let mut touched = false;
    if own {
        // the same as egui does with the mouse, with the right idea of where the letters are
        if let Some(p) = resp.interact_pointer_pos().filter(|_| !resp.changed()) {
            let mut b = before.unwrap_or_default();
            if b.cursor.pointer_interaction(ui, &resp, place_at(&g, &lines, p - out.galley_pos), &g, ui.ctx().is_being_dragged(id)) {
                st.cursor = b.cursor;
                range = st.cursor.char_range();
                touched = true;
            }
        }
        // the cursor is with the letter that was just typed; where a key took it, with the next
        // one; and otherwise it stays with the one it was with (egui forgets which that is)
        if let Some(c) = range.as_mut().map(|r| &mut r.primary).filter(|_| !touched) {
            let same = was.map(|w| w.primary).filter(|w| w.index == c.index && !resp.changed());
            let to = same.unwrap_or(CCursor { prefer_next_row: !resp.changed(), ..*c });
            if same.is_some() || g.layout_from_cursor(to).row == g.layout_from_cursor(*c).row {
                *c = to;
            }
        }
    }
    if let Some(r) = range.as_mut() {
        r.primary = outside(text, r.primary, was.map(|w| w.primary.index.0));
        r.secondary = outside(text, r.secondary, was.map(|w| w.primary.index.0));
    }
    let total = text.chars().count();
    for (m, shift) in moves {
        let Some(r) = range else { break };
        let (to, h_pos) = match m {
            Move::Side(right) if !shift && !r.is_empty() => {
                // to that side of what's selected
                let (p, s) = (caret(&g, &lines, r.primary), caret(&g, &lines, r.secondary));
                let ahead = if p.0 != s.0 { (p.0 > s.0) == right } else { (p.1 > s.1) == right };
                (if ahead { r.primary } else { r.secondary }, None)
            }
            Move::Side(right) => (sideways(&g, &lines, r.primary, right, total), None),
            Move::Rows(by) => {
                let (row, x, _) = caret(&g, &lines, r.primary);
                let x = r.h_pos.unwrap_or(x);
                let to = row as i32 + by;
                let c = if to < 0 {
                    CCursor::new(0)
                } else if to as usize >= g.rows.len() {
                    CCursor::new(total)
                } else {
                    nearest(&g, &lines, to as usize, x)
                };
                (c, Some(x))
            }
        };
        range = Some(CCursorRange { primary: to, secondary: if shift { r.secondary } else { to }, h_pos });
    }
    // (cursors on either side of a row's break count as the same, but aren't on screen)
    let full = |r: Option<CCursorRange>| r.map(|r| (r.primary.index, r.primary.prefer_next_row, r.secondary.index, r.h_pos.map(f32::to_bits)));
    let moved = full(range) != full(was);
    if moved {
        ui.ctx().request_repaint();
    }
    if touched || full(range) != full(shown) {
        st.cursor.set_char_range(range);
        st.store(ui.ctx(), id);
    }
    // where what's selected starts (for a bar of buttons above it)
    // (as it was when this frame began: a press on those buttons takes the keyboard from the box)
    let picked = range.filter(|r| !r.is_empty() && looks.is_some() && focused).map(|r| {
        let [a, b] = r.sorted_cursors();
        let rects = if lines.is_empty() {
            let (ra, rb) = (g.pos_from_cursor(a), g.pos_from_cursor(b));
            if (ra.top() - rb.top()).abs() < 1.0 { vec![ra.union(rb)] } else { vec![Rect::from_min_max(ra.min, pos2(g.rect.right(), ra.bottom()))] }
        } else {
            marked(&g, &lines, a.index.0..b.index.0)
        };
        rects.into_iter().reduce(|x, y| if y.top() < x.top() - 0.5 { y } else if (y.top() - x.top()).abs() < 0.5 { x.union(y) } else { x }).unwrap_or(Rect::NOTHING).translate(out.galley_pos.to_vec2())
    });
    ui.data_mut(|d| match picked {
        Some(r) => {
            d.insert_temp(id.with("picked"), r);
        }
        None => {
            d.remove::<Rect>(id.with("picked"));
        }
    });
    let Some(r) = range.filter(|_| own && !lines.is_empty() && ui.memory(|m| m.has_focus(id))) else { return (resp, height) };

    // what's selected goes behind the letters
    let shift = out.galley_pos.to_vec2();
    if !r.is_empty() {
        let [a, b] = r.sorted_cursors();
        let fill = ui.visuals().selection.bg_fill;
        let mut marks: Vec<egui::Shape> = marked(&g, &lines, a.index.0..b.index.0).into_iter().map(|m| egui::Shape::rect_filled(m.translate(shift), 0.0, fill)).collect();
        ui.ctx().graphics_mut(|all| {
            let list = all.entry(layer);
            let mine = |s: &egui::epaint::ClippedShape| matches!(&s.shape, egui::Shape::Text(t) if Arc::ptr_eq(&t.galley, &g));
            let at = list.all_entries().skip(first).position(mine);
            if let Some(i) = at {
                list.mutate_shape(egui::layers::ShapeIdx(first + i), |s| {
                    marks.push(std::mem::replace(&mut s.shape, egui::Shape::Noop));
                    s.shape = egui::Shape::Vec(marks);
                });
            }
        });
    }

    let (row, x, back) = caret(&g, &lines, r.primary);
    let (top, high) = g.rows.get(row).map_or((0.0, font.size), |r| (r.pos.y, r.size.y));
    let place = Rect::from_min_size(pos2(x, top), vec2(0.0, high)).translate(shift);
    if moved && !touched {
        ui.scroll_to_rect(place, None);
    }
    // blinking starts over when it moves, or something's typed
    let now = ui.input(|i| i.time);
    let key = (r.primary.index.0, r.primary.prefer_next_row, total);
    let since = ui.data_mut(|d| {
        let last = d.get_temp_mut_or_insert_with(id.with("caret"), || (key, now));
        if last.0 != key || resp.is_pointer_button_down_on() {
            *last = (key, now);
        }
        last.1
    });
    if ui.input(|i| i.focused) {
        let look = ui.visuals().text_cursor.clone();
        let (on, all) = (look.on_duration as f64, (look.on_duration + look.off_duration) as f64);
        let t = if look.blink { (now - since) % all } else { 0.0 };
        if t < on {
            // It's on the side of its place where there's no letter yet: on the last one that was
            // typed, it'd hide a letter as narrow as י.
            let ppp = ui.pixels_per_point();
            let w = (look.stroke.width * ppp).round().max(1.0) / ppp;
            let clip = out.text_clip_rect.expand2(vec2(w, 1.5));
            let left = (place.left() * ppp).round() / ppp - if back { w } else { 0.0 };
            let left = left.clamp(clip.left(), (clip.right() - w).max(clip.left()));
            ui.painter_at(clip).rect_filled(Rect::from_min_max(pos2(left, place.top() - 1.5), pos2(left + w, place.bottom() + 1.5)), 0.0, look.stroke.color);
        }
        if look.blink {
            ui.ctx().request_repaint_after_secs((if t < on { on - t } else { all - t }) as f32);
        }
    }
    (resp, height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Key, Modifiers, PointerButton, Pos2};

    fn context() -> Context {
        let ctx = Context::default();
        crate::theme::setup_fonts(&ctx);
        ctx
    }

    /// A text box 300 wide, and what's done in it.
    struct Typing {
        ctx: Context,
        text: String,
        multiline: bool,
        time: f64,
        rect: Rect,
        id: egui::Id,
        caret: Option<Rect>,
        marks: Vec<Rect>,
        wake: f64,
    }

    impl Typing {
        fn new(text: &str, multiline: bool) -> Typing {
            let mut t = Typing { ctx: context(), text: text.into(), multiline, time: 0.0, rect: Rect::NOTHING, id: egui::Id::new(("bidi_edit", "box")), caret: None, marks: vec![], wake: 0.0 };
            t.frame(vec![]);
            t.ctx.memory_mut(|m| m.request_focus(t.id));
            t.frame(vec![]);
            t
        }

        fn frame(&mut self, events: Vec<Event>) {
            self.time += 0.02;
            let input = egui::RawInput { time: Some(self.time), events, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 400.0))), ..Default::default() };
            let (text, multiline) = (&mut self.text, self.multiline);
            let mut rect = Rect::NOTHING;
            let mut looks = None;
            let mut keys = (0, 0);
            let mut out = self.ctx.run_ui(input, |ui| {
                let arrows = |ui: &egui::Ui| ui.input(|i| i.events.iter().filter(|e| matches!(e, Event::Key { key: Key::ArrowLeft | Key::ArrowRight, .. })).count());
                keys.0 = arrows(ui);
                rect = text_edit(ui, text, crate::theme::font(15.0), multiline, "box", |t| t.frame(egui::Frame::NONE).margin(egui::Margin::ZERO).desired_width(300.0)).0.rect;
                keys.1 = arrows(ui);
                looks = Some((ui.visuals().text_cursor.stroke.color, ui.visuals().selection.bg_fill));
            });
            out.textures_delta.clear();
            assert_eq!(keys.0, keys.1, "whoever comes after the box sees the same keys");
            self.rect = rect;
            let (line, fill) = looks.unwrap();
            fn flat(s: &egui::Shape, all: &mut Vec<(Rect, Color32)>) {
                match s {
                    egui::Shape::Vec(v) => v.iter().for_each(|s| flat(s, all)),
                    egui::Shape::Rect(r) => all.push((r.rect, r.fill)),
                    _ => {}
                }
            }
            let mut all = vec![];
            out.shapes.iter().for_each(|s| flat(&s.shape, &mut all));
            self.caret = all.iter().find(|r| r.1 == line && r.0.width() < 4.0).map(|r| r.0);
            self.marks = all.iter().filter(|r| r.1 == fill).map(|r| r.0).collect();
            self.wake = out.viewport_output.values().map(|v| v.repaint_delay.as_secs_f64()).fold(f64::INFINITY, f64::min);
        }

        fn keys(&mut self, key: Key, modifiers: Modifiers, times: usize) {
            for _ in 0..times {
                self.frame(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
            }
        }

        fn write(&mut self, s: &str) {
            for c in s.chars() {
                self.frame(vec![Event::Text(c.to_string())]);
            }
        }

        fn mouse(&mut self, at: Pos2, pressed: bool, modifiers: Modifiers) {
            self.frame(vec![Event::PointerMoved(at), Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers }]);
        }

        fn click(&mut self, at: Pos2) {
            self.time += 5.0;
            self.mouse(at, true, Modifiers::NONE);
            self.mouse(at, false, Modifiers::NONE);
        }

        fn range(&self) -> CCursorRange {
            egui::TextEdit::load_state(&self.ctx, self.id).unwrap().cursor.char_range().unwrap()
        }

        fn at(&self) -> usize {
            self.range().primary.index.0
        }

        fn selected(&self) -> String {
            self.range().slice_str(&self.text).to_string()
        }

        /// Where the text is now.
        fn laid(&self) -> (Arc<Galley>, Vec<Line>) {
            // (somewhere else: a box that isn't shown for a frame loses the focus)
            let mut got = None;
            let mut out = context().run_ui(Default::default(), |ui| {
                let mut lines = vec![];
                let g = lay_box(ui.painter(), &self.text, &crate::theme::font(15.0), Color32::WHITE, None, 300.0, self.multiline, &mut lines);
                got = Some((g, lines));
            });
            out.textures_delta.clear();
            got.unwrap()
        }

        /// The left and right edge on screen of the first `what` in the text.
        fn edges(&self, what: &str) -> (f32, f32) {
            let from = self.text[..self.text.find(what).unwrap()].chars().count();
            let (g, lines) = self.laid();
            let all = marked(&g, &lines, from..from + what.chars().count());
            assert_eq!(all.len(), 1, "{what}");
            (all[0].left() + self.rect.left(), all[0].right() + self.rect.left())
        }

        /// Whether the caret is right beside this place, on its right or on its left.
        fn beside(&self, x: f32, right: bool) -> bool {
            let c = self.caret.expect("a caret");
            (if right { c.left() } else { c.right() } - x).abs() < 1.1
        }
    }

    #[test]
    fn the_cursor_is_beside_what_was_typed() {
        let mut t = Typing::new("", false);
        t.write("לוי");
        assert_eq!(t.text, "לוי");
        // at the right side of the box, and the caret at the left of the last letter, not on it
        assert!((t.edges("לוי").1 - t.rect.right()).abs() < 1.0);
        assert!(t.beside(t.edges("י").0, false), "{:?}", t.caret);
        t.write(" Dan");
        assert!(t.beside(t.edges("n").1, true), "after an English word it's at its right");
        t.write(" ");
        assert!(t.beside(t.edges("Dan ").0, false), "and after a space the Hebrew goes on at its left");
        t.write("כן");
        assert!(t.beside(t.edges("ן").0, false));
        assert_eq!(t.text, "לוי Dan כן");
        // the same in an English line
        let mut t = Typing::new("", false);
        t.write("Hi דן");
        assert!((t.edges("Hi").0 - t.rect.left()).abs() < 1.0);
        assert!(t.beside(t.edges("ן").0, false));
        t.write("!");
        assert!(t.beside(t.edges("!").1, true));
    }

    #[test]
    fn arrows_go_where_they_point() {
        for text in ["אב cd הו", "ab גד ef", "שלום (Dan) 12:30, טוב? 🎉 כן", "א👍🏽ב ❤️ c", "אב"] {
            let mut t = Typing::new(text, false);
            t.keys(Key::Home, Modifiers::NONE, 1);
            let start = t.caret.unwrap().center().x;
            let away = if starts_rtl(text) { (Key::ArrowLeft, Key::ArrowRight) } else { (Key::ArrowRight, Key::ArrowLeft) };
            let signs = text.graphemes(true).count();
            // over one letter at a time, to the other side …
            let mut seen = vec![start];
            for _ in 0..signs {
                t.keys(away.0, Modifiers::NONE, 1);
                seen.push(t.caret.unwrap().center().x);
            }
            let one_way = |v: &[f32]| v.windows(2).all(|w| if away.0 == Key::ArrowRight { w[1] > w[0] + 0.9 } else { w[1] < w[0] - 0.9 });
            assert!(one_way(&seen), "{text}: {seen:?}");
            let (l, r) = if away.0 == Key::ArrowRight { (start, seen[signs]) } else { (seen[signs], start) };
            let wide = t.edges(text);
            assert!((l - wide.0).abs() < 2.5 && (r - wide.1).abs() < 2.5, "{text}: from side to side, {l} {r} {wide:?}");
            // … and back
            let mut back = vec![seen[signs]];
            for _ in 0..signs {
                t.keys(away.1, Modifiers::NONE, 1);
                back.push(t.caret.unwrap().center().x);
            }
            back.reverse();
            assert!(one_way(&back), "{text}: {back:?}");
            // never into an emoji
            let edges: Vec<usize> = text.graphemes(true).scan(0, |n, g| { *n += g.chars().count(); Some(*n) }).collect();
            assert!(t.at() == 0 || edges.contains(&t.at()), "{text}: {}", t.at());
        }
    }

    #[test]
    fn an_english_word_in_a_hebrew_line_can_be_changed() {
        let mut t = Typing::new("שלום Dan עולם", true);
        // the keyboard: from the end of the line over עולם, and over Dan
        t.keys(Key::End, Modifiers::NONE, 1);
        t.keys(Key::ArrowRight, Modifiers::NONE, 5 + 3);
        assert!(t.beside(t.edges("n").1, true) && t.at() == 8, "{}", t.at());
        t.write("ny");
        assert_eq!(t.text, "שלום Danny עולם");
        assert!(t.beside(t.edges("Danny").1, true), "it's still at the right of the word");
        // the mouse: a click at each side of the word
        let y = t.rect.center().y;
        t.click(pos2(t.edges("y").1 - 1.0, y));
        assert_eq!(t.at(), 10);
        t.write("s");
        assert_eq!(t.text, "שלום Dannys עולם");
        t.click(pos2(t.edges("D").0 + 1.0, y));
        assert_eq!(t.at(), 5);
        t.write(">");
        assert_eq!(t.text, "שלום >Dannys עולם");
        // beside the text: its start and its end
        t.click(pos2(t.rect.left() + 2.0, y));
        assert_eq!(t.at(), t.text.chars().count());
        // on each letter's sides
        let (g, lines) = t.laid();
        for s in &lines[0].signs {
            let (l, r) = (nearest(&g, &lines, 0, s.left + 0.1), nearest(&g, &lines, 0, s.right - 0.1));
            let want = if s.rtl { (s.to, s.from) } else { (s.from, s.to) };
            assert_eq!((l.index.0, r.index.0), want);
            // and there it's shown
            assert!((caret(&g, &lines, l).1 - s.left).abs() < 0.01 && (caret(&g, &lines, r).1 - s.right).abs() < 0.01);
        }
    }

    #[test]
    fn selecting() {
        let mut t = Typing::new("שלום Dan עולם", true);
        t.keys(Key::Home, Modifiers::NONE, 1);
        t.keys(Key::ArrowLeft, Modifiers::SHIFT, 4);
        assert_eq!(t.selected(), "שלום");
        assert_eq!(t.marks.len(), 1);
        let word = t.edges("שלום");
        assert!((t.marks[0].left() - word.0).abs() < 1.1 && (t.marks[0].right() - word.1).abs() < 1.1);
        // letting go of it: to the side the key points at
        t.keys(Key::ArrowLeft, Modifiers::NONE, 1);
        assert!(t.range().is_empty() && t.at() == 4 && t.marks.is_empty());
        // a double click takes a word, a triple click the line
        let y = t.rect.center().y;
        let (l, r) = t.edges("Dan");
        let mid = pos2((l + r) / 2.0, y);
        t.click(mid);
        t.time -= 5.0;
        t.click(mid);
        assert_eq!(t.selected(), "Dan ");
        t.time -= 5.0;
        t.click(mid);
        assert_eq!(t.selected(), t.text);
        // dragging from one side of the box to the other takes all of it
        t.time += 5.0;
        t.mouse(pos2(t.rect.right() - 1.0, y), true, Modifiers::NONE);
        for k in 1..=4 {
            t.frame(vec![Event::PointerMoved(pos2(t.rect.right() - 1.0 - k as f32 * 74.0, y))]);
        }
        t.mouse(pos2(t.rect.left() + 1.0, y), false, Modifiers::NONE);
        assert_eq!(t.selected(), t.text);
        // Ctrl+arrow goes by words, the way it points
        t.keys(Key::Home, Modifiers::NONE, 1);
        t.keys(Key::ArrowLeft, Modifiers::CTRL | Modifiers::COMMAND, 1);
        assert!(t.at() == 4 || t.at() == 5, "{}", t.at());
        // typing replaces it
        t.keys(Key::A, Modifiers::CTRL | Modifiers::COMMAND, 1);
        t.write("כ");
        assert_eq!(t.text, "כ");
    }

    #[test]
    fn rows() {
        let text = "מילה ועוד מילה ".repeat(12) + "\nEnglish\n\nסוף";
        let mut t = Typing::new(&text, true);
        let (g, lines) = t.laid();
        assert!(g.rows.len() > 5 && lines.len() == g.rows.len());
        assert_eq!(g.rows.iter().map(|r| r.glyphs.iter().map(|g| g.chr).collect::<String>() + if r.ends_with_newline { "\n" } else { "" }).collect::<String>(), text);
        assert!(lines.iter().flat_map(|l| &l.signs).all(|s| s.right <= 300.5));
        // up and down keep to their place
        t.keys(Key::Home, Modifiers::CTRL | Modifiers::COMMAND, 1);
        t.keys(Key::ArrowLeft, Modifiers::NONE, 3);
        let x = t.caret.unwrap().center().x;
        for _ in 0..3 {
            let y = t.caret.unwrap().center().y;
            t.keys(Key::ArrowDown, Modifiers::NONE, 1);
            let c = t.caret.unwrap().center();
            assert!((c.x - x).abs() < 9.0 && c.y > y + 5.0, "{c:?} {x} {y}");
        }
        t.keys(Key::ArrowUp, Modifiers::NONE, 3);
        assert_eq!(t.at(), 3);
        // over the end of a row to the next one, and back
        let first: usize = g.rows[0].glyphs.len();
        t.keys(Key::ArrowLeft, Modifiers::NONE, first - 3);
        assert!(t.at() == first && (t.caret.unwrap().right() - t.rect.right()).abs() < 2.5, "{} {:?}", t.at(), t.caret);
        t.keys(Key::ArrowRight, Modifiers::NONE, 1);
        assert_eq!(t.at(), first - 1);
        // to the very end
        t.keys(Key::ArrowDown, Modifiers::NONE, g.rows.len());
        assert_eq!(t.at(), text.chars().count());
        // a selection over several rows marks all of them
        t.keys(Key::A, Modifiers::CTRL | Modifiers::COMMAND, 1);
        assert_eq!(t.marks.len(), g.rows.len(), "{:?}", t.marks);
        assert!(t.marks[1].width() > 200.0);
        // a word that's too long is cut
        let t = Typing::new(&format!("א {}", "x".repeat(200)), true);
        let (g, _) = t.laid();
        assert!(g.rows.len() > 3 && g.rect.width() <= 301.0);
    }

    #[test]
    fn emoji_are_one_sign() {
        let mut t = Typing::new("היי 👍🏽❤️", false);
        t.keys(Key::End, Modifiers::NONE, 1);
        t.keys(Key::Backspace, Modifiers::NONE, 1);
        assert_eq!(t.text, "היי 👍🏽");
        t.keys(Key::Backspace, Modifiers::NONE, 1);
        assert_eq!(t.text, "היי ");
        // in English text too
        let mut t = Typing::new("a👨‍👩‍👧b", false);
        t.keys(Key::Home, Modifiers::NONE, 1);
        t.keys(Key::ArrowRight, Modifiers::NONE, 2);
        assert_eq!(t.at(), 6);
        t.keys(Key::ArrowLeft, Modifiers::NONE, 1);
        assert_eq!(t.at(), 1);
        t.keys(Key::Delete, Modifiers::NONE, 1);
        assert_eq!(t.text, "ab");
        // vowel points go one by one
        let mut t = Typing::new("שָׁ", false);
        t.keys(Key::End, Modifiers::NONE, 1);
        t.keys(Key::Backspace, Modifiers::NONE, 1);
        assert_eq!(t.text.chars().count(), 2);
    }

    /// A double click takes the word and the space after it, wherever on it that is; a triple click
    /// the line; and dragging on from there goes letter by letter.
    #[test]
    fn clicks_on_words() {
        for (text, word, letter) in [("hello brave world", "brave ", 'b'), ("hello brave world", "brave ", 'e'), ("שלום עולם יפה", "עולם ", 'ע'), ("שלום עולם יפה", "עולם ", 'ם'), ("שלום brave יפה", "brave ", 'e')] {
            let mut t = Typing::new(text, true);
            let from = text.find(word).unwrap();
            let at = from + word.find(letter).unwrap();
            // near the end of that letter
            let n = text[..at].chars().count();
            let mut place = None;
            let mut out = context().run_ui(Default::default(), |ui| {
                let g = lay_box(ui.painter(), text, &crate::theme::font(15.0), Color32::WHITE, None, 300.0, true, &mut vec![]);
                let (l, r, rtl) = span(&g.rows[0], &g.rows[0].glyphs[n]);
                place = Some(pos2(if rtl { l + 1.0 } else { r - 1.0 }, g.rows[0].rect().center().y));
            });
            out.textures_delta.clear();
            let p = place.unwrap() + t.rect.min.to_vec2();
            t.click(p);
            t.time -= 5.0;
            t.mouse(p, true, Modifiers::NONE);
            assert_eq!(t.selected(), word, "while the button is still down");
            t.mouse(p, false, Modifiers::NONE);
            assert_eq!(t.selected(), word, "after letting go");
            t.time -= 5.0;
            t.click(p);
            assert_eq!(t.selected(), text, "triple click");
            // dragging from there to the start
            t.time += 5.0;
            let start = pos2(if starts_rtl(text) { t.rect.right() } else { t.rect.left() }, p.y);
            t.mouse(p, true, Modifiers::NONE);
            t.frame(vec![Event::PointerMoved(p.lerp(start, 0.5))]);
            t.frame(vec![Event::PointerMoved(start)]);
            t.mouse(start, false, Modifiers::NONE);
            assert_eq!(t.selected(), text.chars().take(n + 1).collect::<String>(), "dragging");
        }
    }
}
