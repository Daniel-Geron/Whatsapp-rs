//! Right-to-left text (Hebrew, Arabic) for egui.
//!
//! egui shapes text with harfrust, which guesses ONE direction per shaped run from its first
//! strong character, and it doesn't run the Unicode bidi algorithm. So a Hebrew word on its
//! own comes out right, but mixed lines ("פגישה עם Dan 12:30") don't.
//!
//! The fix: run the bidi algorithm ourselves, split each line into directional runs in visual
//! order, and give every run its own `LayoutJob` section. Then harfrust shapes each run with
//! the correct direction. RTL runs are passed in logical order (harfrust reverses them), and
//! RTL runs without RTL letters (spaces, punctuation) are reversed by hand.
//! Line wrapping happens *before* reordering, so wrapped Hebrew reads top-to-bottom correctly.

use egui::epaint::text::{ByteIndex, CharIndex, LayoutSection};
use egui::text::{CCursor, LayoutJob, TextWrapping};
use egui::{Align, Color32, Context, FontFamily, FontId, Galley, Painter, Rect, TextFormat, Vec2, pos2};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use unicode_bidi::{Level, ParagraphBidiInfo};
use unicode_segmentation::UnicodeSegmentation;

mod textbox;
pub use textbox::{text_edit, text_edit_styled};

fn is_rtl_char(c: char) -> bool {
    matches!(c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF)
}

pub fn has_rtl(s: &str) -> bool {
    s.chars().any(is_rtl_char)
}

/// The direction of the first letter that has one (true: right to left).
fn strong(s: &str) -> Option<bool> {
    s.chars().find_map(|c| if is_rtl_char(c) { Some(true) } else { c.is_alphabetic().then_some(false) })
}

/// True if the first strong character is right-to-left.
pub fn starts_rtl(s: &str) -> bool {
    strong(s) == Some(true)
}

fn mirror(c: char) -> char {
    match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '<' => '>',
        '>' => '<',
        c => c,
    }
}

/// Appends a section without merging it into the previous one. `LayoutJob::append` merges
/// sections with equal formats, which would glue the directional runs back into one shaping
/// run (whose direction harfrust would then guess wrongly).
fn push(job: &mut LayoutJob, s: &str, fmt: &TextFormat) {
    let start = job.text.len();
    job.text.push_str(s);
    job.sections.push(LayoutSection::new(ByteIndex(start)..ByteIndex(job.text.len()), fmt.clone()));
}

/// Which of its files a family takes a letter from: egui draws letters of different files as
/// pieces of their own, but doesn't say which those are.
fn file_of(ctx: &Context, family: &FontFamily, c: char) -> u8 {
    use skrifa::MetadataProvider;
    thread_local! {
        static SEEN: RefCell<HashMap<FontFamily, HashMap<char, u8>>> = RefCell::default();
    }
    // (marks that say which way to read and the like can't be seen)
    if matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}') {
        return 0;
    }
    if let Some(i) = SEEN.with_borrow(|s| s.get(family)?.get(&c).copied()) {
        return i;
    }
    // (a tab and thin spaces are drawn as spaces)
    let drawn = if matches!(c, '\t' | '\u{2009}' | '\u{202f}') { ' ' } else { c };
    let found = ctx.fonts(|f| {
        let all = f.definitions();
        let has = |name: &String| {
            let Some(d) = all.font_data.get(name) else { return false };
            skrifa::FontRef::from_index((*d.font).as_ref(), d.index).is_ok_and(|f| f.charmap().map(drawn).is_some_and(|g| g != skrifa::GlyphId::NOTDEF))
        };
        Some(all.families.get(family)?.iter().position(has).unwrap_or(0) as u8)
    });
    let Some(i) = found else { return 0 };
    SEEN.with_borrow_mut(|s| s.entry(family.clone()).or_default().insert(c, i));
    i
}

/// Appends a piece of one direction. egui draws the letters of every font file by themselves and
/// puts these pieces from left to right, so in right-to-left text a piece with an emoji in it, or
/// in a font without Hebrew letters, has to be turned here.
fn push_run(ctx: &Context, job: &mut LayoutJob, s: &str, fmt: &TextFormat, rtl: bool) {
    if !rtl {
        push(job, s, fmt);
        return;
    }
    let mut pieces: Vec<(u8, Range<usize>)> = vec![];
    for (i, g) in s.grapheme_indices(true) {
        let file = g.chars().next().map_or(0, |c| file_of(ctx, &fmt.font_id.family, c));
        match pieces.last_mut() {
            Some((last, r)) if *last == file => r.end = i + g.len(),
            _ => pieces.push((file, i..i + g.len())),
        }
    }
    for (_, r) in pieces.into_iter().rev() {
        let t = &s[r];
        if has_rtl(t) { push(job, t, fmt) } else { push(job, &reversed(t), fmt) }
    }
}

/// Spaces, signs and emoji of a right-to-left line, as egui needs them. (A flag or a hand with a
/// skin color is several characters that belong together.)
fn reversed(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for g in s.graphemes(true).rev() {
        out.extend(g.chars().map(mirror));
    }
    out
}

/// The directions of a paragraph's letters. (They take all of it: where English words go on in the
/// next row of a Hebrew paragraph, a comma between them is still one of theirs.)
struct Order<'a>(Option<ParagraphBidiInfo<'a>>);

impl<'a> Order<'a> {
    /// `text`: without a '\n'. `rtl`: the direction of the paragraph itself.
    fn new(text: &'a str, rtl: bool) -> Order<'a> {
        Order((rtl || has_rtl(text)).then(|| ParagraphBidiInfo::new(text, Some(if rtl { Level::rtl() } else { Level::ltr() }))))
    }

    /// The pieces of one row, from left to right: (which bytes of the text, is right-to-left).
    fn runs(&self, row: Range<usize>) -> Vec<(Range<usize>, bool)> {
        if row.is_empty() {
            return vec![];
        }
        let Some(info) = &self.0 else { return vec![(row, false)] };
        let (levels, runs) = info.visual_runs(row);
        runs.into_iter().map(|r| { let back = levels[r.start].is_rtl(); (r, back) }).collect()
    }
}

/// How wide a text is.
fn width_of(p: &Painter, font: &FontId, s: &str) -> f32 {
    if s.is_empty() { 0.0 } else { p.layout_no_wrap(s.to_owned(), font.clone(), Color32::WHITE).size().x }
}

/// How many bytes at the start of `s` fit in `width`: at least one sign, and none cut in two.
fn fitting(s: &str, width: f32, measure: &dyn Fn(&str) -> f32) -> usize {
    let ends: Vec<usize> = s.grapheme_indices(true).map(|(i, g)| i + g.len()).collect();
    let n = ends.partition_point(|&e| measure(&s[..e]) <= width);
    ends.get(n.saturating_sub(1)).copied().unwrap_or(s.len())
}

/// Greedy word wrap on the *logical* text: its paragraphs, and which parts of each are a row. Adds
/// an ellipsis if cut.
fn wrap(p: &Painter, text: &str, font: &FontId, width: f32, max_rows: usize) -> Vec<(String, Vec<Range<usize>>)> {
    let measure = |s: &str| width_of(p, font, s);
    let mut out: Vec<(String, Vec<Range<usize>>)> = vec![];
    let mut left = max_rows.max(1);
    let mut more = false;
    let mut paras = text.split('\n');
    while let Some(para) = paras.next().filter(|_| !more) {
        let mut rows = vec![];
        let (mut start, mut end, mut at) = (0, 0, 0);
        for word in para.split(' ') {
            let to = at + word.len();
            if start < end && measure(&para[start..to]) <= width {
                end = to;
            } else {
                if start < end {
                    rows.push(start..end);
                    left -= 1;
                }
                if left == 0 {
                    more = true;
                    break;
                }
                (start, end) = (at, to);
            }
            // a word that's longer than a row goes on in the next one
            while left > 1 && measure(&para[start..end]) > width {
                let to = start + fitting(&para[start..end], width, &measure);
                if to == end {
                    break;
                }
                rows.push(start..to);
                left -= 1;
                start = to;
            }
            at = to + 1;
        }
        if left > 0 {
            rows.push(start..end);
            left -= 1;
        }
        out.push((para.to_string(), rows));
        more |= left == 0 && paras.clone().any(|p| !p.trim().is_empty());
        if left == 0 {
            break;
        }
    }
    if let Some((para, rows)) = out.last_mut() {
        if let Some(last) = rows.last_mut().filter(|r| more || measure(&para[(*r).clone()]) > width) {
            let row = &para[last.clone()];
            let ends: Vec<usize> = row.grapheme_indices(true).map(|(i, g)| i + g.len()).collect();
            let n = ends.partition_point(|&e| measure(&format!("{}…", &row[..e])) <= width);
            let shown = row[..n.checked_sub(1).map_or(0, |i| ends[i])].trim_end().len();
            para.truncate(last.start + shown);
            para.push('…');
            last.end = para.len();
        }
    }
    out
}

/// How egui itself wraps a text (one that only goes from left to right).
fn wrapping(width: f32, max_rows: usize) -> TextWrapping {
    let max_rows = max_rows.max(1);
    TextWrapping { max_width: width.max(1.0), max_rows, break_anywhere: max_rows == 1, overflow_character: Some('…') }
}

/// Builds a layout job for `text`, wrapped to `width` and at most `max_rows` rows.
/// RTL text gets right alignment (draw it at the right edge, see [`draw_x`]).
pub fn job(p: &Painter, text: &str, fmt: TextFormat, width: f32, max_rows: usize) -> LayoutJob {
    let mut job = LayoutJob::default();
    if !has_rtl(text) {
        job.append(text, 0.0, fmt);
        job.wrap = wrapping(width, max_rows);
        return job;
    }
    // egui has one side for a whole text, but every paragraph is in its own order
    let rtl = starts_rtl(text);
    let mut dir = rtl;
    for (para, rows) in wrap(p, text, &fmt.font_id, width.max(1.0), max_rows) {
        dir = strong(&para).unwrap_or(dir);
        let order = Order::new(&para, dir);
        for row in rows {
            if !job.sections.is_empty() {
                push(&mut job, "\n", &fmt);
            }
            for (r, back) in order.runs(row) {
                push_run(p.ctx(), &mut job, &para[r], &fmt, back);
            }
        }
    }
    if rtl {
        job.halign = Align::RIGHT;
    }
    job.wrap.max_width = f32::INFINITY;
    job
}

pub fn galley(p: &Painter, text: &str, font: FontId, color: Color32, width: f32, max_rows: usize) -> Arc<Galley> {
    let fmt = TextFormat::simple(font, color);
    if max_rows == usize::MAX && has_rtl(text) {
        // all of it is shown, so it can be selected too, like the text of a message
        if let Some(g) = reading(p, text, &[(0..text.len(), fmt.clone())], width, max_rows, &[]) {
            return g;
        }
    }
    p.layout_job(job(p, text, fmt, width, max_rows))
}

/// Text someone else chose (a name, a file name) for an ordinary egui label or button, which
/// would otherwise show the Latin parts of Hebrew text backwards ("docx" as "xcod").
pub fn label(ui: &egui::Ui, text: &str, font: FontId, color: Color32, width: f32, max_rows: usize) -> egui::WidgetText {
    let mut job = job(ui.painter(), text, TextFormat::simple(font, color), width, max_rows);
    if max_rows == 1 {
        // sits where the widget puts it, like any other label
        job.halign = Align::LEFT;
    }
    ui.painter().layout_job(job).into()
}

/// X coordinate to pass to `Painter::galley` so the text sits inside [left, right].
pub fn draw_x(g: &Galley, left: f32, right: f32) -> f32 {
    if g.job.halign == Align::RIGHT { right } else { left }
}

// ------------------------------------------------------------------ where the letters are

/// A character of a row, or several that are one sign (a hand with a skin color, a letter with its
/// vowel points), and where it is.
#[derive(Clone, Copy, Debug)]
struct Sign {
    /// its characters' numbers in the row
    from: usize,
    to: usize,
    left: f32,
    right: f32,
    rtl: bool,
}

impl Sign {
    /// Its edge where reading it begins, …
    fn start(&self) -> f32 {
        if self.rtl { self.right } else { self.left }
    }
    /// … and where it ends.
    fn end(&self) -> f32 {
        if self.rtl { self.left } else { self.right }
    }
}

/// A row of a text: its signs in the order they're read in.
#[derive(Clone, Debug, Default)]
struct Line {
    signs: Vec<Sign>,
    rtl: bool,
}

/// How wide a sign is. (A long text asks for every letter in every frame, so they're kept.)
fn sign_width(p: &Painter, font: &FontId, s: &str) -> f32 {
    #[derive(Default)]
    struct Seen {
        scale: f32,
        fonts: HashMap<(u32, FontFamily), HashMap<String, f32>>,
    }
    thread_local! {
        static SEEN: RefCell<Seen> = RefCell::default();
    }
    SEEN.with_borrow_mut(|seen| {
        if seen.scale != p.pixels_per_point() {
            *seen = Seen { scale: p.pixels_per_point(), ..Default::default() };
        }
        let widths = seen.fonts.entry((font.size.to_bits(), font.family.clone())).or_default();
        if let Some(w) = widths.get(s) {
            return *w;
        }
        let w = width_of(p, font, s);
        widths.insert(s.to_owned(), w);
        w
    })
}

/// Which lines go right to left: by their first letter. One without letters goes on like the one
/// before it.
fn directions(text: &str) -> Vec<bool> {
    let mut last = starts_rtl(text);
    text.split('\n')
        .map(|l| {
            last = strong(l).unwrap_or(last);
            last
        })
        .collect()
}

/// Cuts a line into rows that fit, each with the spaces that come after it: the first row in
/// `width`, the others in `rest`.
fn rows_of(line: &str, width: f32, rest: f32, measure: &dyn Fn(&str) -> f32) -> Vec<Range<usize>> {
    let mut rows: Vec<Range<usize>> = vec![];
    let (mut start, mut end) = (0, 0);
    let room = |rows: &Vec<Range<usize>>| if rows.is_empty() { width } else { rest };
    for word in line.split_inclusive(' ') {
        let to = end + word.len();
        if end > start && measure(line[start..to].trim_end()) > room(&rows) {
            rows.push(start..end);
            start = end;
        }
        // too long for any row: it breaks anywhere
        while measure(line[start..to].trim_end()) > room(&rows) {
            let cut = start + fitting(&line[start..to], room(&rows), measure);
            if cut >= to {
                break;
            }
            rows.push(start..cut);
            start = cut;
        }
        end = to;
    }
    rows.push(start..line.len());
    rows
}

/// A row of a text, before it has a place.
struct Row {
    /// which bytes of the text
    bytes: Range<usize>,
    newline: bool,
    rtl: bool,
    /// from left to right: (which bytes of the text, right to left)
    runs: Vec<(Range<usize>, bool)>,
    /// how far it is from the side it starts at (a quote's, a list's)
    indent: f32,
}

/// How far in a line's rows start: its first row, and the others. (Lines that aren't listed
/// start at the side.)
type Indents = [(f32, f32)];

/// The rows of a text, in the order it's read in. `width` 0: it isn't wrapped.
fn rows(text: &str, width: f32, measure: &dyn Fn(&str) -> f32, indents: &Indents) -> Vec<Row> {
    let mut out = vec![];
    let mut at = 0;
    for (n, (para, rtl)) in text.split('\n').zip(directions(text)).enumerate() {
        let order = Order::new(para, rtl);
        let (first, rest) = indents.get(n).copied().unwrap_or_default();
        let cut = if width > 0.0 { rows_of(para, (width - first).max(1.0), (width - rest).max(1.0), measure) } else { vec![0..para.len()] };
        for (k, r) in cut.into_iter().enumerate() {
            let newline = r.end == para.len() && at + r.end < text.len();
            let runs = order.runs(r.clone()).into_iter().map(|(x, back)| (at + x.start..at + x.end, back)).collect();
            out.push(Row { bytes: at + r.start..at + r.end, newline, rtl, runs, indent: if k == 0 { first } else { rest } });
        }
        at += para.len() + 1;
    }
    out
}

/// Which parts of a text (bytes, one after the other) look how.
type Looks = [(Range<usize>, TextFormat)];

/// Lays the rows of `text` out.
///
/// A row has one glyph for every character, in the order the text is *read* in, at the place where
/// reading it begins: that's how egui finds its cursor, and how the app finds what's selected. So the
/// text is laid out in the order it's seen in (the right picture), and then the lists of glyphs are
/// made anew. Where all of it is also comes back.
///
/// Right-to-left rows are at the left of the place `width`. The spaces at the end of a row go over
/// its edge, unless the text is not `wrapped`: then they push it.
/// `None`: egui made other rows of it (that shouldn't happen).
fn lay(p: &Painter, text: &str, rows: &[Row], looks: &Looks, width: f32, wrapped: bool) -> Option<(Galley, Vec<Line>)> {
    let base = &looks.first()?.1;
    // the pieces of every row that look the same, from left to right
    let pieces = |row: &Row| -> Vec<(Range<usize>, bool, &TextFormat)> {
        let of = |(r, back): &(Range<usize>, bool)| {
            let mut all: Vec<_> = looks.iter().map(|(l, f)| (l.start.max(r.start)..l.end.min(r.end), *back, f)).filter(|x| !x.0.is_empty()).collect();
            if *back {
                all.reverse();
            }
            all
        };
        row.runs.iter().flat_map(of).collect()
    };
    let pieces: Vec<_> = rows.iter().map(pieces).collect();
    let mut job = LayoutJob::default();
    for (i, row) in pieces.iter().enumerate() {
        push(&mut job, if i == 0 { "" } else { "\n" }, base);
        for (r, back, f) in row {
            push_run(p.ctx(), &mut job, &text[r.clone()], f, *back);
        }
    }
    job.wrap.max_width = f32::INFINITY;
    job.keep_trailing_whitespace = true;
    let visual = p.layout_job(job);
    if visual.rows.len() != rows.len() {
        return None;
    }

    let ppp = p.pixels_per_point();
    let mut g: Galley = (*visual).clone();
    let mut lines = vec![];
    let (mut near, mut far) = (f32::INFINITY, f32::NEG_INFINITY);
    for ((Row { bytes, newline, rtl, indent, .. }, pieces), placed) in rows.iter().zip(&pieces).zip(&mut g.rows) {
        let t = &text[bytes.clone()];
        let content = placed.row.size.x;
        // where every sign is, from where the row starts
        let mut signs: Vec<Sign> = vec![];
        let mut x = 0.0;
        for (r, back, f) in pieces {
            let s = &text[r.clone()];
            let wide = width_of(p, &f.font_id, s);
            let parts: Vec<(usize, f32)> = s.graphemes(true).map(|g| (g.chars().count(), sign_width(p, &f.font_id, g))).collect();
            let sum: f32 = parts.iter().map(|p| p.1).sum();
            let k = if sum > 0.0 { wide / sum } else { 1.0 };
            let mut from = text[bytes.start..r.start].chars().count();
            let mut read = 0.0;
            for (n, w) in parts {
                let w = w * k;
                let left = if *back { x + wide - read - w } else { x + read };
                signs.push(Sign { from, to: from + n, left, right: left + w, rtl: *back });
                read += w;
                from += n;
            }
            x += wide;
        }
        signs.sort_by_key(|s| s.from);
        let scale = if x > 0.0 { content / x } else { 1.0 };
        for s in &mut signs {
            (s.left, s.right) = (s.left * scale, s.right * scale);
        }

        // (the spaces at its end)
        let words = t.trim_end_matches(' ').chars().count();
        let spare: f32 = if wrapped { signs.iter().filter(|s| s.from >= words).map(|s| s.right - s.left).sum() } else { 0.0 };
        let mut x = if *rtl { width - content - indent } else { *indent };
        if !wrapped {
            x = x.max(0.0);
        }
        let x = (x * ppp).round() / ppp;
        placed.pos.x = x;
        placed.ends_with_newline = *newline;
        near = near.min(if *rtl { x + spare } else { x });
        far = far.max(if *rtl { x + content } else { x + content - spare });

        let row = Arc::make_mut(&mut placed.row);
        row.size.x = content - spare;
        // The glyph list is replaced below, so the painter can no longer tell which vertices
        // belong to color emoji (and would tint them with the text color): bake their color now.
        let colored: Vec<usize> = row
            .visuals
            .glyph_vertex_range
            .clone()
            .filter(|&v| {
                let i = row.glyphs.partition_point(|g| g.first_vertex as usize <= v);
                i.checked_sub(1).and_then(|i| row.glyphs.get(i)).is_some_and(|g| g.is_color && !g.uv_rect.is_nothing())
            })
            .collect();
        for v in colored {
            let v = &mut row.visuals.mesh.vertices[v];
            v.color = Color32::from_white_alpha(v.color.a());
        }
        if let Some(template) = row.glyphs.first().copied() {
            let end = row.visuals.glyph_vertex_range.end as u32;
            let chars: Vec<char> = t.chars().collect();
            row.glyphs = signs
                .iter()
                .flat_map(|s| (s.from..s.to).map(move |i| (i, s)))
                .map(|(i, s)| {
                    let mut gl = template;
                    gl.chr = chars[i];
                    // (all of a sign's width is its first character's)
                    let first = i == s.from;
                    gl.pos.x = if first { s.start() } else { s.end() };
                    gl.advance_width = if first { s.right - s.left } else { 0.0 };
                    gl.first_vertex = end;
                    // (nothing of the picture is this glyph's, so this is free to say which way it
                    // goes: see `span`)
                    gl.is_color = s.rtl;
                    gl
                })
                .collect();
        } else {
            row.glyphs.clear();
        }
        for s in &mut signs {
            (s.left, s.right) = (s.left + x, s.right + x);
        }
        lines.push(Line { signs, rtl: *rtl });
    }
    let bottom = g.rows.last().map_or(0.0, |r| r.pos.y + r.row.size.y);
    g.rect = Rect::from_min_max(pos2(near.min(far), 0.0), pos2(far, bottom));
    g.mesh_bounds = g.rows.iter().map(|r| r.visuals.mesh_bounds.translate(r.pos.to_vec2())).fold(g.rect, Rect::union);
    let sections = looks.iter().map(|(r, f)| LayoutSection::new(ByteIndex(r.start)..ByteIndex(r.end), f.clone())).collect();
    g.job = Arc::new(LayoutJob { text: text.to_owned(), sections, ..Default::default() });
    Some((g, lines))
}

/// Every row's first character.
fn row_starts(g: &Galley) -> Vec<usize> {
    let mut next = 0;
    g.rows
        .iter()
        .map(|r| {
            let first = next;
            next += r.glyphs.len() + usize::from(r.ends_with_newline);
            first
        })
        .collect()
}

/// The place in row `r` nearest to `x`: beside the sign that's there.
fn nearest(g: &Galley, lines: &[Line], r: usize, x: f32) -> CCursor {
    let base = row_starts(g).get(r).copied().unwrap_or_default();
    let at = |k: usize, next: bool| CCursor { index: CharIndex(base + k), prefer_next_row: next };
    let Some(line) = lines.get(r) else { return at(0, true) };
    let left = line.signs.iter().map(|s| s.left).fold(f32::INFINITY, f32::min);
    let right = line.signs.iter().map(|s| s.right).fold(f32::NEG_INFINITY, f32::max);
    if x <= left || x >= right {
        // beside the row: where it starts, or where it ends
        if (x <= left) != line.rtl {
            return at(0, true);
        }
        let soft = r + 1 < g.rows.len() && !g.rows[r].ends_with_newline;
        // (of a row that goes on below: not after the space there, which can't be seen)
        return match line.signs.last() {
            Some(s) if soft && g.rows[r].glyphs.get(s.from).is_some_and(|g| g.chr == ' ') => at(s.from, false),
            s => at(s.map_or(0, |s| s.to), false),
        };
    }
    let far = |s: &&Sign| (s.left - x).max(x - s.right).max(0.0);
    let Some(s) = line.signs.iter().filter(|s| s.right > s.left).min_by(|a, b| far(a).total_cmp(&far(b))) else { return at(0, true) };
    if (x < (s.left + s.right) / 2.0) == s.rtl { at(s.to, false) } else { at(s.from, true) }
}

/// The place in the text nearest to `p` (in the galley's coordinates).
fn place_at(g: &Galley, lines: &[Line], p: Vec2) -> CCursor {
    let r = g.rows.iter().position(|r| p.y < r.pos.y + r.size.y).unwrap_or(g.rows.len().saturating_sub(1));
    nearest(g, lines, r, p.x)
}

// ------------------------------------------------------------------ messages

/// What a click on part of a message opens.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Url(String),
    /// A mentioned person's JID.
    Person(String),
}

/// Colors for [`galley_rich`].
pub struct RichColors {
    pub text: Color32,
    pub link: Color32,
    pub mention: Color32,
    /// behind `inline code`
    pub code: Color32,
}

/// How wide the bar beside a quote is, and how far in from it the quote's text starts.
const QUOTE_BAR: f32 = 3.0;
const QUOTE_IN: f32 = 11.0;

/// How a style looks: the font and the rest. (For a message, and for the text box it's typed in.)
fn styled(f: &mut TextFormat, st: crate::format::Style, size: f32, color: Color32, code: Color32) {
    if st.bold {
        f.font_id = crate::theme::bold(size);
    }
    if st.mono || st.code {
        f.font_id = FontId::monospace(size * 0.95);
    }
    if st.code {
        f.background = code;
        f.background_corner_radius = egui::CornerRadius::same(3);
        f.expand_bg = 1.5;
    }
    f.italics |= st.italic;
    if st.strike {
        f.strikethrough = egui::Stroke::new(1.0, color);
    }
}

/// Lays out formatted text (see `crate::format`): bold, italic, strikethrough, monospace, inline
/// code, quotes, lists, @mentions, and links (found here). Also returns the clickable parts as
/// (character range in the galley's text, target), for [`link_at`], and the bars beside its
/// quotes (relative to where the galley is drawn).
pub fn galley_rich(p: &Painter, rich: &crate::format::Rich, font: FontId, colors: &RichColors, width: f32, max_rows: usize) -> (Arc<Galley>, Vec<(Range<usize>, Target)>, Vec<Rect>) {
    let text = &rich.text;
    let mut targets: Vec<(Range<usize>, Target)> = crate::links::find(text).into_iter().map(|(r, u)| (r, Target::Url(u))).collect();
    targets.retain(|(r, _)| !rich.mentions.iter().any(|(m, _)| m.start < r.end && r.start < m.end));
    targets.extend(rich.mentions.iter().map(|(r, j)| (r.clone(), Target::Person(j.clone()))));

    // the parts that look the same
    let mut cuts: Vec<usize> = rich.spans.iter().map(|s| &s.0).chain(targets.iter().map(|t| &t.0)).flat_map(|r| [r.start, r.end]).chain([0, text.len()]).collect();
    cuts.sort_unstable();
    cuts.dedup();
    let plain = TextFormat::simple(font.clone(), colors.text);
    let look = |w: &[usize]| {
        let inside = |r: &Range<usize>| r.start <= w[0] && w[1] <= r.end;
        let mut f = plain.clone();
        for (_, st) in rich.spans.iter().filter(|(r, _)| inside(r)) {
            styled(&mut f, *st, font.size, colors.text, colors.code);
        }
        match targets.iter().find(|(r, _)| inside(r)) {
            Some((_, Target::Person(_))) => f.color = colors.mention,
            Some((_, Target::Url(_))) => {
                f.color = colors.link;
                f.underline = egui::Stroke::new(1.0, colors.link);
            }
            None => {}
        }
        (w[0]..w[1], f)
    };
    let mut looks: Vec<(Range<usize>, TextFormat)> = cuts.windows(2).map(look).collect();
    if looks.is_empty() {
        looks.push((0..0, plain));
    }

    // quotes start further in, and so do the rows of a list item after its first
    let mut indents: Vec<(f32, f32)> = vec![];
    if let Some(last) = rich.blocks.last() {
        indents.resize(last.0 + 1, (0.0, 0.0));
        let lines: Vec<&str> = text.split('\n').collect();
        for (n, b) in &rich.blocks {
            let q = if b.quote { QUOTE_IN } else { 0.0 };
            let mark: String = lines.get(*n).map_or(String::new(), |l| l.chars().take(b.list).collect());
            indents[*n] = (q, q + width_of(p, &font, &mark));
        }
    }

    let g = (has_rtl(text) || !indents.is_empty()).then(|| reading(p, text, &looks, width, max_rows, &indents)).flatten();
    let g = g.unwrap_or_else(|| {
        // (egui does it by itself)
        let sections = looks.into_iter().map(|(r, f)| LayoutSection::new(ByteIndex(r.start)..ByteIndex(r.end), f)).collect();
        p.layout_job(LayoutJob { text: text.clone(), sections, wrap: wrapping(width, max_rows), ..Default::default() })
    });
    let bars = quote_bars(&g, rich);
    let chars = |b: usize| text[..b].chars().count();
    (g, targets.into_iter().map(|(r, t)| (chars(r.start)..chars(r.end), t)).collect(), bars)
}

/// The bars beside the quotes of a laid-out message: one beside every run of quoted lines, at the
/// side they start at.
fn quote_bars(g: &Galley, rich: &crate::format::Rich) -> Vec<Rect> {
    if !rich.blocks.iter().any(|(_, b)| b.quote) {
        return vec![];
    }
    let dirs = directions(&g.job.text);
    let quoted = |n: usize| rich.blocks.iter().any(|(l, b)| *l == n && b.quote);
    let mut bars: Vec<(usize, Rect)> = vec![];
    let mut line = 0;
    for row in &g.rows {
        if quoted(line) {
            let rtl = dirs.get(line).copied().unwrap_or(false);
            let x = if rtl { g.rect.right() - QUOTE_BAR } else { g.rect.left() };
            let r = Rect::from_min_size(pos2(x, row.pos.y), egui::vec2(QUOTE_BAR, row.size.y));
            match bars.last_mut() {
                Some((l, b)) if (*l == line || *l + 1 == line) && b.left() == x => {
                    *b = b.union(r);
                    *l = line;
                }
                _ => bars.push((line, r)),
            }
        }
        if row.ends_with_newline {
            line += 1;
        }
    }
    bars.into_iter().map(|b| b.1).collect()
}

/// The looks of a text being typed: its formatting shows as it will in the message, and the marks
/// stay, fainter. (For [`text_edit_styled`].)
pub fn typed_looks(text: &str, font: &FontId, color: Color32, faint: Color32, code: Color32) -> Vec<(Range<usize>, TextFormat)> {
    use crate::format::{Lead, Part};
    let plain = TextFormat::simple(font.clone(), color);
    let mut out: Vec<(Range<usize>, TextFormat)> = crate::format::parts(text)
        .into_iter()
        .map(|part| match part {
            Part::Text(r, st) => {
                let mut f = plain.clone();
                styled(&mut f, st, font.size, color, code);
                (r, f)
            }
            Part::Lead(r, Lead::Number) => (r, plain.clone()),
            Part::Mark(r) | Part::Lead(r, _) => (r, TextFormat::simple(font.clone(), faint)),
        })
        .collect();
    if out.is_empty() {
        out.push((0..text.len(), plain));
    }
    out
}

/// Lays out a text with right-to-left letters in it that can be selected and copied: the galley has
/// the text as it's read, and a place for each of its characters (see [`char_rects`]). Every
/// paragraph is at its own side, as on the phone; draw all of it at [`draw_x`].
fn reading(p: &Painter, text: &str, looks: &Looks, width: f32, max_rows: usize, indents: &Indents) -> Option<Arc<Galley>> {
    let measure = |s: &str| measured(p, text, looks, s);
    let mut rows = rows(text, width.max(1.0), &measure, indents);
    rows.truncate(max_rows.max(1));
    let ppp = p.pixels_per_point();
    let wide = (rows.iter().map(|r| measure(text[r.bytes.clone()].trim_end_matches(' ')) + r.indent).fold(0.0, f32::max) * ppp).ceil() / ppp;
    let (mut g, _) = lay(p, text, &rows, looks, wide, true)?;
    if !indents.is_empty() {
        // (what's in front of a row that starts further in is part of the text too)
        g.rect = g.rect.union(Rect::from_min_max(pos2(0.0, 0.0), pos2(wide, g.rect.bottom())));
    }
    if starts_rtl(text) {
        // (its right side is where it's drawn)
        Arc::make_mut(&mut g.job).halign = Align::RIGHT;
        let left = egui::vec2(-wide, 0.0);
        g.rows.iter_mut().for_each(|r| r.pos += left);
        (g.rect, g.mesh_bounds) = (g.rect.translate(left), g.mesh_bounds.translate(left));
    } else {
        // what comes after the last row (the time) goes beside all of a right-to-left one
        for (row, _) in g.rows.iter_mut().zip(&rows).filter(|r| r.1.rtl) {
            Arc::make_mut(&mut row.row).size.x = wide;
        }
    }
    Some(Arc::new(g))
}

/// How wide a part `s` of `text` is, where each part of that has its own font.
fn measured(p: &Painter, text: &str, looks: &Looks, s: &str) -> f32 {
    let at = s.as_ptr() as usize - text.as_ptr() as usize;
    looks.iter().map(|(r, f)| (r.start.max(at)..r.end.min(at + s.len()), f)).filter(|x| !x.0.is_empty()).map(|(r, f)| width_of(p, &f.font_id, &text[r])).sum()
}

/// Where a glyph is drawn: its left and right side, and whether it goes from right to left. In a
/// text laid out here a right-to-left one is at the left of its place (see [`lay`]).
fn span(row: &egui::epaint::text::PlacedRow, gl: &egui::epaint::text::Glyph) -> (f32, f32, bool) {
    let x = row.pos.x + gl.pos.x;
    let rtl = gl.is_color && gl.first_vertex as usize >= row.visuals.glyph_vertex_range.end;
    if rtl { (x - gl.advance_width, x, true) } else { (x, x + gl.advance_width, false) }
}

/// Where each character of a message's text is drawn (relative to the galley), by character index;
/// line breaks get an empty rect.
pub fn char_rects(g: &Galley) -> Vec<Rect> {
    let mut out = vec![];
    for row in &g.rows {
        out.extend(row.glyphs.iter().map(|gl| {
            let (left, right, _) = span(row, gl);
            Rect::from_min_max(pos2(left, row.pos.y), pos2(right, row.pos.y + row.size.y))
        }));
        if row.ends_with_newline {
            out.push(Rect::NOTHING);
        }
    }
    out
}

/// The rows of a message's text.
fn lines_of(g: &Galley) -> Vec<Line> {
    // (which characters begin a sign)
    let first: Vec<bool> = g.job.text.graphemes(true).flat_map(|s| s.chars().enumerate().map(|(i, _)| i == 0)).collect();
    let mut dirs = directions(&g.job.text).into_iter();
    let mut dir = dirs.next().unwrap_or(false);
    let row = |(row, base): (&egui::epaint::text::PlacedRow, usize)| {
        let mut signs: Vec<Sign> = vec![];
        for (i, gl) in row.glyphs.iter().enumerate() {
            let (left, right, rtl) = span(row, gl);
            match signs.last_mut() {
                Some(s) if first.get(base + i) == Some(&false) => (s.to, s.left, s.right) = (i + 1, s.left.min(left), s.right.max(right)),
                _ => signs.push(Sign { from: i, to: i + 1, left, right, rtl }),
            }
        }
        let rtl = dir;
        if row.ends_with_newline {
            dir = dirs.next().unwrap_or(rtl);
        }
        Line { signs, rtl }
    };
    g.rows.iter().zip(row_starts(g)).map(row).collect()
}

/// The link under `pos` (relative to where the galley is drawn), if any.
pub fn link_at<'a>(g: &Galley, links: &'a [(Range<usize>, Target)], pos: Vec2) -> Option<&'a Target> {
    if links.is_empty() {
        return None;
    }
    let c = char_rects(g).iter().position(|r| r.contains(pos.to_pos2()))?;
    links.iter().find(|(lr, _)| lr.contains(&c)).map(|(_, t)| t)
}

// also part of egui itself, for text boxes (see build.ps1)
#[path = "../patches/egui-text.rs"]
mod egui_text;

/// How much a click selects, and dragging after it extends by.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Unit {
    Char,
    Word,
    Paragraph,
}

impl Unit {
    /// From which click in a row it is.
    pub fn of_clicks(n: u32) -> Unit {
        match n {
            0 | 1 => Unit::Char,
            2 => Unit::Word,
            _ => Unit::Paragraph,
        }
    }
}

/// The chars that a click at `p` (galley coordinates) selects; empty for [`Unit::Char`].
pub fn unit_at(g: &Galley, p: Vec2, unit: Unit) -> Range<usize> {
    let text = &g.job.text;
    if unit == Unit::Char {
        let c = cursor_at(g, p);
        return c..c;
    }
    // the character at `p`, or the closest one on the closest row
    let dist = |v: f32, a: f32, b: f32| (a - v).max(v - b).max(0.0);
    let mut best = (f32::INFINITY, 0);
    for (i, r) in char_rects(g).into_iter().enumerate().filter(|(_, r)| r.width() > 0.0) {
        let d = dist(p.y, r.top(), r.bottom()) * 1000.0 + dist(p.x, r.left(), r.right());
        if d < best.0 {
            best = (d, i);
        }
    }
    let i = best.1;
    if unit == Unit::Word {
        return egui_text::word_range(text, i, true);
    }
    let (mut start, mut end, mut n) = (0, None, 0);
    for (k, c) in text.chars().enumerate() {
        if c == '\n' {
            if k < i {
                start = k + 1;
            } else if end.is_none() {
                end = Some(k);
            }
        }
        n = k + 1;
    }
    start..end.unwrap_or(n)
}

/// Cursor index (in chars) closest to `p` (galley coordinates).
pub fn cursor_at(g: &Galley, p: Vec2) -> usize {
    place_at(g, &lines_of(g), p).index.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> Context {
        let ctx = Context::default();
        crate::theme::setup_fonts(&ctx);
        ctx
    }

    /// Shows a text in a message `width` wide.
    fn message(p: &Painter, text: &str, width: f32) -> (Arc<Galley>, Vec<(Range<usize>, Target)>) {
        let colors = RichColors { text: Color32::WHITE, link: Color32::BLUE, mention: Color32::WHITE, code: Color32::GRAY };
        let (g, links, _) = galley_rich(p, &crate::format::parse(text, |_| None), FontId::proportional(14.5), &colors, width, usize::MAX);
        (g, links)
    }

    #[test]
    #[ignore = "measures the Windows fonts"]
    fn mono_baseline() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::font_definitions());
        for size in [14.5f32, 29.0] {
            let mut ys = (0.0, 0.0);
            for _ in 0..2 {
                let mut out = ctx.run_ui(Default::default(), |ui| {
                    let rich = crate::format::parse("ab `cd`", |_| None);
                    let colors = RichColors { text: Color32::WHITE, link: Color32::WHITE, mention: Color32::WHITE, code: Color32::GRAY };
                    let (g, _, _) = galley_rich(ui.painter(), &rich, FontId::proportional(size), &colors, 500.0, 1);
                    let gl = &g.rows[0].row.glyphs;
                    ys = (gl[0].pos.y, gl[gl.len() - 1].pos.y);
                });
                out.textures_delta.clear();
            }
            println!("size {size}: ui baseline {} mono baseline {} -> offset factor {}", ys.0, ys.1, (ys.0 - ys.1) / size);
        }
    }

    fn runs(line: &str, rtl: bool) -> Vec<&str> {
        Order::new(line, rtl).runs(0..line.len()).into_iter().map(|(r, _)| &line[r]).collect()
    }

    #[test]
    fn hebrew_file_names_keep_their_type() {
        // in the order drawn, left to right: the type is its own run and reads forwards
        for rtl in [true, false] {
            let r = runs("מסמך חשוב.docx", rtl);
            assert!(r.iter().any(|s| s.contains("docx")), "{r:?}");
            assert!(r.iter().all(|s| !(has_rtl(s) && s.contains("docx"))), "{r:?}");
        }
    }

    #[test]
    fn mixed_runs_stay_separate_and_visual() {
        // RTL paragraph: visual left-to-right is "12:30", " בשעה ", "Dan", " פגישה עם" (each RTL
        // run logical; the shaper reverses it)
        let r = runs("פגישה עם Dan בשעה 12:30", true);
        assert_eq!(r, vec!["12:30", " בשעה ", "Dan", "פגישה עם "]);
        // LTR paragraph with a Hebrew word inside
        let r = runs("Lunch at בית קפה today", false);
        assert_eq!(r, vec!["Lunch at ", "בית קפה", " today"]);
        assert_eq!(runs("plain", false), vec!["plain"]);
        // a Hebrew paragraph without Hebrew letters: the full stop is at its left
        assert_eq!(runs("ok (12).", true), vec![".", "ok (12)"]);
        // a row of it that ends in the middle of English words
        let text = "אמר hello, world, bye";
        let to = text.find(" world").unwrap();
        let r: Vec<&str> = Order::new(text, true).runs(0..to).into_iter().map(|(r, _)| &text[r]).collect();
        assert_eq!(r, vec!["hello,", "אמר "]);
    }

    #[test]
    fn emoji_stay_whole() {
        // turning signs around keeps every emoji's chars in order, and mirrors brackets
        assert_eq!(reversed(" ❤️ (👍🏽)"), "(👍🏽) ❤️ ");
        // emoji inside Hebrew are their own pieces, in visual (right-to-left) order: egui only
        // reverses text within a piece, and splits pieces at every font change
        context().run_ui(Default::default(), |ui| {
            let job = job(ui.painter(), "שלום לכולם ❤️ מה נשמע? 👍🏽", TextFormat::simple(crate::theme::font(14.0), Color32::WHITE), 2000.0, 1);
            let pieces: Vec<&str> = job.sections.iter().map(|s| &job.text[s.byte_range.start.0..s.byte_range.end.0]).collect();
            assert_eq!(pieces, vec!["👍🏽", " מה נשמע? ", "❤️", "שלום לכולם "]);
        })
        .textures_delta
        .clear();
    }

    #[test]
    fn double_click_selects_one_word() {
        let pick = |t: &str, i: usize, exact: bool| t.chars().skip(egui_text::word_range(t, i, exact).start).take(egui_text::word_range(t, i, exact).len()).collect::<String>();
        // anywhere on the word, its edges included, with the space after it as in other apps
        for i in 0..=5 {
            assert_eq!(pick("hello world", i, false), "hello ", "cursor {i}");
        }
        for i in 6..=11 {
            assert_eq!(pick("hello world", i, false), "world", "cursor {i}");
        }
        assert_eq!(pick("hello   world", 6, true), "hello   ");
        assert_eq!(pick("don't stop", 1, true), "don't ");
        assert_eq!(pick("say \"hi\" now", 5, true), "hi", "not the quotes");
        assert_eq!(pick("hello, world", 2, true), "hello");
        assert_eq!(pick("hello, world", 5, true), ", ");
        assert_eq!(pick("hello, world", 5, false), "hello");
        // Hebrew, with the marks that belong inside words
        assert_eq!(pick("הוא בצה\"ל היום", 5, true), "בצה\"ל ");
        assert_eq!(pick("ה-README של", 4, true), "README ");
        // an emoji is whole; line breaks stay out
        assert_eq!(pick("hi 👨‍👩‍👧 yo", 5, true), "👨‍👩‍👧 ");
        assert_eq!(pick("one\ntwo", 3, false), "one");
        assert_eq!(pick("one\n  two", 4, false), "  ");
        assert_eq!(pick("", 0, false), "");
        assert_eq!(pick("one", 3, false), "one");
    }

    /// Message text in any direction: the galley holds the text in reading order, every
    /// character has a place on screen, a point on a character puts the cursor next to it, and
    /// links are found where they're drawn.
    #[test]
    fn message_text_selects_in_reading_order() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::font_definitions());
        let texts = [
            "Call me when you can",
            "שלום מתוק, איך היה היום?",
            "היה טוב, סיימתי את ה-README של whatsapp-rs סוף סוף",
            "שלום לכולם ❤️ מה נשמע? 👍🏽",
            "תסתכל על https://example.com/page זה מגניב",
            "a long English line that has to wrap onto a few rows in a narrow bubble",
            "שורה ראשונה\nשורה שנייה עם English בתוכה",
            // one letter or number between Hebrew words, and Hebrew between English ones
            "יש לי 5 דקות, ואז a או b",
            "Lunch at בית קפה today, ok? טוב",
        ];
        for _ in 0..2 {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                for text in texts {
                    let (g, links) = message(ui.painter(), text, 160.0);
                    assert_eq!(g.job.text, text, "reading order");
                    let n = text.chars().count();
                    let rects = char_rects(&g);
                    assert_eq!(rects.len(), n, "{text:?}: one place per character");
                    let chars: Vec<char> = text.chars().collect();
                    for (i, r) in rects.iter().enumerate() {
                        if chars[i] == '\n' || r.width() < 1.0 {
                            continue; // line breaks; the trailing chars of an emoji
                        }
                        let c = cursor_at(&g, r.center().to_vec2());
                        assert!(c == i || c == i + 1, "{text:?}: char {i} {:?} at {r:?} gave cursor {c}", chars[i]);
                    }
                    // and none is where another one is (egui puts them on whole pixels)
                    for (i, a) in rects.iter().enumerate().filter(|(_, r)| r.is_positive()) {
                        for (k, b) in rects.iter().enumerate().skip(i + 1).filter(|(_, r)| r.is_positive()) {
                            let both = a.intersect(*b);
                            assert!(both.width() < 1.2 || both.height() < 0.5, "{text:?}: {i} {:?} at {a:?} and {k} {:?} at {b:?}", chars[i], chars[k]);
                        }
                    }
                    if text.contains("https://") {
                        let start = text.chars().position(|c| c == 'h').unwrap() + 3;
                        let hit = link_at(&g, &links, rects[start].center().to_vec2());
                        assert_eq!(hit, Some(&Target::Url("https://example.com/page".into())), "{text:?}");
                        let word = link_at(&g, &links, rects[1].center().to_vec2());
                        assert_eq!(word, None, "{text:?}: not a link");
                    }
                }
            });
            out.textures_delta.clear();
        }
    }

    /// The letters and signs of a row, from left to right.
    fn seen_in_row(g: &Galley, r: usize) -> String {
        let row = &g.rows[r];
        let mut all: Vec<(f32, char)> = row.glyphs.iter().filter(|g| g.advance_width > 0.0).map(|g| (span(row, g).0, g.chr)).collect();
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        all.into_iter().map(|a| a.1).collect()
    }

    /// Words and links that are longer than a row go on in the next one: nothing of them is lost or
    /// runs out of the bubble, and wherever a link is clicked, all of its address opens.
    #[test]
    fn long_words_and_links_in_messages() {
        let word = "ח".repeat(90);
        let link = "https://www.example.co.il/articles/very/long/address/that/does/not/fit/in/the/bubble?id=123456789&utm=abcdef";
        let texts = [format!("תראה {word} סוף"), word.clone(), format!("תסתכלו על זה {link}"), format!("{link} תסתכלו"), format!("*שלום* {link} _{word}_\n{word}")];
        let mut out = context().run_ui(Default::default(), |ui| {
            for text in &texts {
                let (g, links) = message(ui.painter(), text, 300.0);
                let shown = text.replace(['*', '_'], "");
                assert_eq!(g.job.text, shown);
                assert!(g.rows.len() > 1 && g.size().x <= 300.5, "{shown}: {} rows, {} wide", g.rows.len(), g.size().x);
                // (rows are only broken in words that need it)
                assert_eq!(g.rows.iter().map(|r| r.glyphs.iter().map(|g| g.chr).collect::<String>() + if r.ends_with_newline { "\n" } else { "" }).collect::<String>(), shown);
                let rects = char_rects(&g);
                assert_eq!(rects.len(), shown.chars().count());
                assert!(rects.iter().zip(shown.chars()).filter(|x| x.1 != '\n' && x.1 != ' ').all(|(r, _)| g.rect.expand(0.6).contains_rect(*r)), "{shown}");
                assert_eq!(links.len(), usize::from(text.contains("http")));
                for (range, target) in &links {
                    assert_eq!(target, &Target::Url(link.into()));
                    assert_eq!(shown.chars().skip(range.start).take(range.len()).collect::<String>(), link);
                    for i in range.clone() {
                        assert_eq!(link_at(&g, &links, rects[i].center().to_vec2()), Some(target), "{shown}: {i}");
                    }
                }
            }
            // a preview with a limit is cut short
            let g = galley(ui.painter(), &texts[0], crate::theme::font(14.0), Color32::WHITE, 200.0, 2);
            assert!(g.rows.len() == 2 && g.size().x <= 200.5 && g.job.text.contains('…'));
        });
        out.textures_delta.clear();
    }

    /// Hebrew in other fonts: egui puts the words of one that has no Hebrew letters from left to
    /// right. And letters are where they're drawn when some of them are wider.
    #[test]
    fn formatted_hebrew() {
        let mut out = context().run_ui(Default::default(), |ui| {
            for (text, right) in [
                ("`שלום לך (12) Dan`", "Dan (12) ךל םולש"),
                ("אמרתי *שלום Dan* לך", "ךל Dan םולש יתרמא"),
                ("_מה_ ~שלומך~ `x = 1` היום", "םויה x = 1 ךמולש המ"),
            ] {
                let (g, _) = message(ui.painter(), text, 2000.0);
                assert_eq!(alike(&seen_in_row(&g, 0)), alike(right));
                let ends = char_rects(&g).into_iter().filter(|r| r.is_positive()).fold(Rect::NOTHING, Rect::union);
                assert!((ends.width() - g.size().x).abs() < 0.6, "{} {}", ends.width(), g.size().x);
            }
            // a wide bold word in a row with narrow letters
            let text = "iiiiiiiiiiii *WWWWWWWW* אב";
            let (g, _) = message(ui.painter(), text, 2000.0);
            let wide = width_of(ui.painter(), &crate::theme::bold(14.5), "WWWWWWWW");
            let (start, n) = (g.job.text.find('W').unwrap(), 8);
            let on = char_rects(&g)[start..start + n].iter().fold(Rect::NOTHING, |a, b| a.union(*b));
            assert!((on.width() - wide).abs() < 1.0, "{} {wide}", on.width());
        });
        out.textures_delta.clear();
    }

    /// A quote starts further in, with a bar at its side; the rows of a list item after its first
    /// start where its text does. In Hebrew, from the right.
    #[test]
    fn quotes_and_lists_start_further_in() {
        let mut out = context().run_ui(Default::default(), |ui| {
            let colors = RichColors { text: Color32::WHITE, link: Color32::BLUE, mention: Color32::WHITE, code: Color32::GRAY };
            for (text, rtl) in [
                ("- one two three four five six seven eight nine ten\n> quoted words\nplain", false),
                ("- אחת שתיים שלוש ארבע חמש שש שבע שמונה תשע עשר\n> מילים מצוטטות\nרגיל", true),
            ] {
                let rich = crate::format::parse(text, |_| None);
                let (g, _, bars) = galley_rich(ui.painter(), &rich, FontId::proportional(14.5), &colors, 160.0, usize::MAX);
                assert_eq!(g.job.halign == Align::RIGHT, rtl);
                let lines = lines_of(&g);
                // where a row's text begins, on the side it's read from
                let start = |r: usize| {
                    let s = lines[r].signs.iter().filter(|s| g.rows[r].glyphs[s.from].chr != ' ');
                    if rtl { s.map(|s| s.right).fold(f32::MIN, f32::max) } else { s.map(|s| s.left).fold(f32::MAX, f32::min) }
                };
                let side = if rtl { g.rect.right() } else { g.rect.left() };
                let item = g.rows.iter().position(|r| r.ends_with_newline).unwrap() + 1;
                assert!(item >= 2, "{text}: the item is several rows");
                assert!((start(0) - side).abs() < 0.6, "{text}: the bullet is at the side");
                let r = char_rects(&g)[2];
                let words = if rtl { r.right() } else { r.left() };
                for row in 1..item {
                    assert!((start(row) - words).abs() < 0.6, "{text}: row {row} at {} not {words}", start(row));
                }
                let inward = if rtl { -QUOTE_IN } else { QUOTE_IN };
                assert!((start(item) - (side + inward)).abs() < 0.6, "{text}: the quote is further in");
                assert!((start(item + 1) - side).abs() < 0.6, "{text}: and the plain line isn't");
                assert_eq!(bars.len(), 1);
                assert!((if rtl { bars[0].right() } else { bars[0].left() } - side).abs() < 0.1);
                assert!((bars[0].center().y - g.rows[item].rect().center().y).abs() < 0.1);
                assert!(g.size().x <= 160.5);
            }
        });
        out.textures_delta.clear();
    }

    /// Hebrew and English lines in one message: each is in its own order, at its own side.
    #[test]
    fn every_line_has_its_own_direction() {
        let mut out = context().run_ui(Default::default(), |ui| {
            for (text, first) in [("Hi Dan, a line that is long!\nשלום, מה נשמע?\n12:30\nok.", false), ("שלום, שורה ארוכה מספיק של Dan!\nHi there, ok?\n(12)\nטוב.", true)] {
                let (g, _) = message(ui.painter(), text, 300.0);
                assert_eq!((g.rows.len(), g.job.halign == Align::RIGHT), (4, first));
                let (left, right) = if first { (-g.size().x, 0.0) } else { (0.0, g.size().x) };
                let lines = lines_of(&g);
                let sides: Vec<bool> = (0..4).map(|r| {
                    let (l, r) = lines[r].signs.iter().fold((f32::MAX, f32::MIN), |(l, r), s| (l.min(s.left), r.max(s.right)));
                    assert!(l > left - 0.6 && r < right + 0.6, "{l} {r} in {left} {right}");
                    assert!((l - left).abs() < 0.6 || (r - right).abs() < 1.1, "at one of the sides: {l} {r} in {left} {right}");
                    (l - left).abs() >= 0.6
                }).collect();
                // (the first line of each is the widest one)
                assert_eq!(sides[1..], if first { [false, false, true] } else { [true, true, false] }, "{text}");
                assert_eq!(lines.iter().map(|l| l.rtl).collect::<Vec<_>>(), if first { [true, false, false, true] } else { [false, true, true, false] });
                // the comma comes after its word, on the side the line goes to
                let of = |r: usize, c: char| lines[r].signs[text.split('\n').nth(r).unwrap().chars().position(|x| x == c).unwrap()];
                assert_eq!(of(0, ',').left < of(0, 'ש'.min(text.chars().next().unwrap())).left, first);
                assert_eq!(of(1, ',').left < lines[1].signs[0].left, !first);
                // beside a line is where it begins or ends
                let y = |r: usize| g.rows[r].rect().center().y;
                let base = row_starts(&g);
                for r in 0..4 {
                    let (n, rtl) = (g.rows[r].glyphs.len(), lines[r].rtl);
                    assert_eq!(cursor_at(&g, egui::vec2(right + 50.0, y(r))), base[r] + if rtl { 0 } else { n });
                    assert_eq!(cursor_at(&g, egui::vec2(left - 50.0, y(r))), base[r] + if rtl { n } else { 0 });
                }
                // room for the time beside the last line
                assert!(first || g.rows[1].rect().width() >= g.size().x - 1.1);
            }
        });
        out.textures_delta.clear();
    }

    /// The question of a poll in Hebrew can be selected as well; a text with a limit is only a picture.
    #[test]
    fn all_of_a_text_can_be_selected() {
        let mut out = context().run_ui(Default::default(), |ui| {
            let text = "מתי נוח לכם Monday או Tuesday? ".repeat(4);
            let g = galley(ui.painter(), text.trim(), crate::theme::bold(15.0), Color32::WHITE, 200.0, usize::MAX);
            assert!(g.rows.len() > 2 && g.job.halign == Align::RIGHT, "{}", g.rows.len());
            assert!(g.rect.right().abs() < 0.6 && g.rect.left() >= -200.6, "{:?}", g.rect);
            assert_eq!(g.job.text, text.trim());
            assert_eq!(unit_at(&g, char_rects(&g)[1].center().to_vec2(), Unit::Word), 0..4);
            assert_eq!(cursor_at(&g, egui::vec2(100.0, -5.0)), 0, "at the right of it is where it starts");
            assert_eq!(cursor_at(&g, egui::vec2(-300.0, 1000.0)), text.trim().chars().count());
        });
        out.textures_delta.clear();
    }

    /// What's seen of a line, from left to right (without the marks, which have no place of
    /// their own).
    fn seen(g: &Galley) -> String {
        let mut all: Vec<(f32, char)> = g.rows[0].row.glyphs.iter().filter(|g| g.advance_width > 0.0).map(|g| (g.pos.x, g.chr)).collect();
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        alike(&all.into_iter().map(|a| a.1).collect::<String>())
    }

    /// (egui says which character a glyph is for, not which way a bracket faces; and of a flag
    /// it names the first letter twice)
    fn alike(s: &str) -> String {
        s.chars().map(|c| if matches!(c, '(' | ')') { '|' } else if matches!(c, '\u{1f1e6}'..='\u{1f1ff}') { '#' } else { c }).collect()
    }

    /// Signs and emoji in a Hebrew line are where they're read, whatever font they come from.
    #[test]
    fn signs_in_hebrew_lines() {
        // (each as it's seen from left to right)
        let lines = [
            ("שורה בעברית", "תירבעב הרוש"),
            ("מבצע 🎉 היום", "םויה 🎉 עצבמ"),
            ("בוצע ✓ (50%) → הבא", "אבה → (50%) ✓ עצוב"),
            ("צ׳ק של ג׳ון", "ןו׳ג לש ק׳צ"),
            ("ארה״ב וצה\"ל", "ל\"הצו ב״הרא"),
            ("Hi שלום 🎉 עולם!", "Hi םלוע 🎉 םולש!"),
            ("مرحبا دنيا", "ايند ابحرم"),
            ("מחיר 50 ₪ בלבד", "דבלב ₪ 50 ריחמ"),
            ("דגל 🇮🇱 שלנו", "ונלש 🇮🇱 לגד"),
            // (the hand's color isn't a sign of its own)
            ("שלום Dan 👍🏽!", "!👍 Dan םולש"),
            ("סיימתי 👍🏽 סוף סוף", "ףוס ףוס 👍 יתמייס"),
        ];
        let fonts = [crate::theme::font(14.0), crate::theme::bold(14.0), crate::theme::font(22.0), FontId::monospace(14.0)];
        let mut wrong = vec![];
        let mut out = context().run_ui(Default::default(), |ui| {
            for f in &fonts {
                for (text, right) in lines {
                    let got = seen(&galley(ui.painter(), text, f.clone(), Color32::WHITE, 2000.0, 1));
                    if got != alike(right) {
                        wrong.push(format!("{:?} {text}: {got}", f.family));
                    }
                }
            }
        });
        out.textures_delta.clear();
        assert!(wrong.is_empty(), "{} of {}\n{}", wrong.len(), fonts.len() * lines.len(), wrong.join("\n"));
    }
}
