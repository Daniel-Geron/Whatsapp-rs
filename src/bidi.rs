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

use egui::epaint::text::{ByteIndex, LayoutSection};
use egui::text::{LayoutJob, TextWrapping};
use egui::{Align, Color32, FontId, Galley, Painter, TextFormat};
use std::sync::Arc;
use unicode_bidi::BidiInfo;
use unicode_segmentation::UnicodeSegmentation;

fn is_rtl_char(c: char) -> bool {
    matches!(c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF)
}

pub fn has_rtl(s: &str) -> bool {
    s.chars().any(is_rtl_char)
}

/// True if the first strong character is right-to-left.
pub fn starts_rtl(s: &str) -> bool {
    for c in s.chars() {
        if is_rtl_char(c) {
            return true;
        }
        if c.is_alphabetic() {
            return false;
        }
    }
    false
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

/// Reverses a neutral run for RTL display, keeping every grapheme cluster (emoji with
/// variation selectors, skin tones, ZWJ sequences, flags) intact.
fn reverse(s: &str) -> String {
    s.graphemes(true).rev().map(|g| {
        let mut c = g.chars();
        match (c.next(), c.next()) {
            (Some(ch), None) => mirror(ch).to_string(),
            _ => g.to_string(),
        }
    }).collect()
}

/// Emoji and other symbols that come from a fallback font (Segoe UI Emoji / Symbol).
fn is_symbol(g: &str) -> bool {
    g.chars().any(|c| matches!(c as u32, 0x2190..=0x2BFF | 0x3030 | 0x303D | 0x3297 | 0x3299 | 0x1F000..=0x1FAFF | 0xFE0F | 0x200D))
}

/// Appends one directional run (in logical order) so it comes out in visual order.
///
/// egui splits a section wherever the font changes (an emoji inside Hebrew text) and lays
/// those pieces out left to right, reversing only the text inside each piece. So an RTL run
/// is split at every emoji here, and its pieces are pushed right-to-left ourselves: a piece
/// with Hebrew letters as is (the shaper reverses it), any other piece reversed by hand.
fn push_run(job: &mut LayoutJob, s: &str, rtl: bool, fmt: &TextFormat) {
    if !rtl {
        push(job, s, fmt);
        return;
    }
    let mut pieces: Vec<String> = vec![];
    let mut cur = String::new();
    for g in s.graphemes(true) {
        if is_symbol(g) {
            if !cur.is_empty() {
                pieces.push(std::mem::take(&mut cur));
            }
            pieces.push(g.to_string());
        } else {
            cur.push_str(g);
        }
    }
    if !cur.is_empty() {
        pieces.push(cur);
    }
    for p in pieces.iter().rev() {
        if has_rtl(p) { push(job, p, fmt) } else { push(job, &reverse(p), fmt) }
    }
}

/// Char indices where grapheme clusters start, plus the total char count.
fn boundaries(text: &str) -> Vec<usize> {
    let mut v = vec![];
    let mut n = 0;
    for g in text.graphemes(true) {
        v.push(n);
        n += g.chars().count();
    }
    v.push(n);
    v
}

/// Appends a section without merging it into the previous one. `LayoutJob::append` merges
/// sections with equal formats, which would glue the directional runs back into one shaping
/// run (whose direction harfrust would then guess wrongly).
fn push(job: &mut LayoutJob, s: &str, fmt: &TextFormat) {
    let start = job.text.len();
    job.text.push_str(s);
    job.sections.push(LayoutSection::new(ByteIndex(start)..ByteIndex(job.text.len()), fmt.clone()));
}

/// Appends a single line (no '\n') in visual order.
fn append_line(job: &mut LayoutJob, line: &str, fmt: &TextFormat, rtl: bool) {
    if line.is_empty() {
        return;
    }
    if !has_rtl(line) {
        push(job, line, fmt);
        return;
    }
    let base = if rtl { unicode_bidi::Level::rtl() } else { unicode_bidi::Level::ltr() };
    let info = BidiInfo::new(line, Some(base));
    let Some(para) = info.paragraphs.first() else {
        push(job, line, fmt);
        return;
    };
    let (levels, runs) = info.visual_runs(para, para.range.clone());
    for run in runs {
        let s = &line[run.clone()];
        push_run(job, s, levels[run.start].is_rtl(), fmt);
    }
}

/// Greedy word wrap on the *logical* text. Adds an ellipsis if cut.
fn wrap(p: &Painter, text: &str, font: &FontId, width: f32, max_rows: usize) -> Vec<String> {
    let measure = |s: &str| p.layout_no_wrap(s.to_string(), font.clone(), Color32::WHITE).size().x;
    let mut lines: Vec<String> = vec![];
    let mut truncated = false;
    'outer: for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split(' ') {
            let cand = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if line.is_empty() || measure(&cand) <= width {
                line = cand;
            } else {
                lines.push(std::mem::take(&mut line));
                if lines.len() >= max_rows {
                    truncated = true;
                    break 'outer;
                }
                line = word.to_string();
            }
        }
        lines.push(line);
        if lines.len() >= max_rows {
            truncated = text.split('\n').count() > lines.len() || truncated;
            break;
        }
    }
    lines.truncate(max_rows.max(1));
    if let Some(last) = lines.last_mut() {
        if truncated || measure(last) > width {
            let mut chars: Vec<char> = last.chars().collect();
            while !chars.is_empty() && measure(&format!("{}…", chars.iter().collect::<String>())) > width {
                chars.pop();
            }
            *last = format!("{}…", chars.iter().collect::<String>().trim_end());
        }
    }
    lines
}

/// Builds a layout job for `text`, wrapped to `width` and at most `max_rows` rows.
/// RTL paragraphs get right alignment (draw them at the right edge, see [`draw_x`]).
pub fn job(p: &Painter, text: &str, fmt: TextFormat, width: f32, max_rows: usize) -> LayoutJob {
    let mut job = LayoutJob::default();
    let max_rows = max_rows.max(1);
    if !has_rtl(text) {
        job.append(text, 0.0, fmt);
        job.wrap = TextWrapping {
            max_width: width.max(1.0),
            max_rows,
            break_anywhere: max_rows == 1,
            overflow_character: Some('…'),
        };
        return job;
    }
    let lines = wrap(p, text, &fmt.font_id, width.max(1.0), max_rows);
    // one base direction for the whole text, so wrapped rows keep the paragraph's direction
    let rtl = starts_rtl(text);
    for (i, l) in lines.iter().enumerate() {
        if i > 0 {
            push(&mut job, "\n", &fmt);
        }
        append_line(&mut job, l, &fmt, rtl);
    }
    if rtl {
        job.halign = Align::RIGHT;
    }
    job.wrap.max_width = f32::INFINITY;
    job
}

pub fn galley(p: &Painter, text: &str, font: FontId, color: Color32, width: f32, max_rows: usize) -> Arc<Galley> {
    p.layout_job(job(p, text, TextFormat::simple(font, color), width, max_rows))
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
}

/// Lays out formatted text (see `crate::format`): bold, italic, strikethrough, monospace,
/// @mentions, and links (found here). Also returns the clickable parts as (character range
/// in the galley's text, target), for [`link_at`].
pub fn galley_rich(p: &Painter, rich: &crate::format::Rich, font: FontId, colors: &RichColors, width: f32, max_rows: usize) -> (Arc<Galley>, Vec<(std::ops::Range<usize>, Target)>) {
    let mut job = job(p, &rich.text, TextFormat::simple(font.clone(), colors.text), width, max_rows);
    // where the parts ended up: the same bytes, unless right-to-left text was reordered
    let same = job.text == rich.text;
    let mut used: Vec<std::ops::Range<usize>> = vec![];
    let mut locate = |r: &std::ops::Range<usize>| -> Option<std::ops::Range<usize>> {
        if same {
            return Some(r.clone());
        }
        let found = find_wrapped(&job.text, &rich.text[r.clone()], &used)?;
        used.push(found.clone());
        Some(found)
    };
    let styled: Vec<(std::ops::Range<usize>, crate::format::Style)> = rich.spans.iter().filter_map(|(r, st)| locate(r).map(|r| (r, *st))).collect();
    let mentions: Vec<(std::ops::Range<usize>, String)> = rich.mentions.iter().filter_map(|(r, j)| locate(r).map(|r| (r, j.clone()))).collect();
    let links: Vec<(std::ops::Range<usize>, String)> = crate::links::find(&job.text).into_iter().filter(|(r, _)| !mentions.iter().any(|(m, _)| m.start < r.end && r.start < m.end)).collect();
    if styled.is_empty() && mentions.is_empty() && links.is_empty() {
        if !has_rtl(&rich.text) {
            return (p.layout_job(job), vec![]);
        }
        return logical_rich(p, rich, &font, colors.text, width, max_rows, job, vec![]);
    }
    let edges: Vec<usize> = styled.iter().map(|x| &x.0).chain(mentions.iter().map(|x| &x.0)).chain(links.iter().map(|x| &x.0)).flat_map(|r| [r.start, r.end]).collect();
    let mut sections = vec![];
    for sec in std::mem::take(&mut job.sections) {
        let (a, b) = (sec.byte_range.start.0, sec.byte_range.end.0);
        let mut cuts = vec![a, b];
        cuts.extend(edges.iter().copied().filter(|&c| c > a && c < b));
        cuts.sort_unstable();
        cuts.dedup();
        for (i, w) in cuts.windows(2).enumerate() {
            let mut piece = sec.clone();
            piece.byte_range = ByteIndex(w[0])..ByteIndex(w[1]);
            if i > 0 {
                piece.leading_space = 0.0;
            }
            let inside = |r: &std::ops::Range<usize>| r.start <= w[0] && w[1] <= r.end;
            let f = &mut piece.format;
            for (_, st) in styled.iter().filter(|(r, _)| inside(r)) {
                if st.bold {
                    f.font_id = crate::theme::bold(font.size);
                }
                if st.mono {
                    f.font_id = FontId::monospace(font.size * 0.95);
                }
                f.italics |= st.italic;
                if st.strike {
                    f.strikethrough = egui::Stroke::new(1.0, colors.text);
                }
            }
            if mentions.iter().any(|(r, _)| inside(r)) {
                f.color = colors.mention;
            } else if links.iter().any(|(r, _)| inside(r)) {
                f.color = colors.link;
                f.underline = egui::Stroke::new(1.0, colors.link);
            }
            sections.push(piece);
        }
    }
    job.sections = sections;
    let chars = |b: usize| job.text[..b].chars().count();
    let mut targets: Vec<(std::ops::Range<usize>, Target)> = links.into_iter().map(|(r, u)| (chars(r.start)..chars(r.end), Target::Url(u))).collect();
    targets.extend(mentions.into_iter().map(|(r, j)| (chars(r.start)..chars(r.end), Target::Person(j))));
    if !has_rtl(&rich.text) {
        return (p.layout_job(job), targets);
    }
    logical_rich(p, rich, &font, colors.text, width, max_rows, job, targets)
}

/// Right-to-left text in a message: lays it out in visual order, then gives the galley one glyph
/// per character in reading order (see [`logical_glyphs`]) so selecting and copying it works.
/// The clickable parts are then in reading-order character indices.
#[allow(clippy::too_many_arguments)]
fn logical_rich(p: &Painter, rich: &crate::format::Rich, font: &FontId, color: Color32, width: f32, max_rows: usize, job: LayoutJob, visual_targets: Vec<(std::ops::Range<usize>, Target)>) -> (Arc<Galley>, Vec<(std::ops::Range<usize>, Target)>) {
    let lines = wrap(p, &rich.text, font, width.max(1.0), max_rows.max(1));
    let visual = p.layout_job(job);
    let rtl = starts_rtl(&rich.text);
    let rows: Vec<(String, bool, bool)> = lines.iter().enumerate().map(|(i, l)| (l.clone(), i + 1 < lines.len(), rtl)).collect();
    // the same characters, with wrapped spaces as line breaks (no "…" from cutting it short)
    let same_chars = lines.iter().map(|l| l.chars().count()).sum::<usize>() + lines.len().saturating_sub(1) == rich.text.chars().count();
    if visual.rows.len() != rows.len() || !same_chars {
        return (visual, visual_targets);
    }
    let runs: Vec<_> = lines.iter().map(|l| line_runs(l, rtl)).collect();
    let measure = |s: &str| -> f32 { if s.is_empty() { 0.0 } else { p.layout_no_wrap(s.to_owned(), font.clone(), color).size().x } };
    let mut g = logical_glyphs(&visual, &rows, &runs, &measure, 0.0);
    let mut j = (*g.job).clone();
    j.text = rich.text.clone();
    j.sections = vec![LayoutSection::new(ByteIndex(0)..ByteIndex(j.text.len()), TextFormat::simple(font.clone(), color))];
    g.job = Arc::new(j);
    let chars = |b: usize| rich.text[..b].chars().count();
    let mentions: Vec<(std::ops::Range<usize>, Target)> = rich.mentions.iter().map(|(r, j)| (chars(r.start)..chars(r.end), Target::Person(j.clone()))).collect();
    let mut targets: Vec<(std::ops::Range<usize>, Target)> = crate::links::find(&rich.text)
        .into_iter()
        .map(|(r, u)| (chars(r.start)..chars(r.end), Target::Url(u)))
        .filter(|(r, _)| !mentions.iter().any(|(m, _)| m.start < r.end && r.start < m.end))
        .collect();
    targets.extend(mentions);
    (Arc::new(g), targets)
}

/// The first place `needle` occurs in `hay` (a space in it may have become a line break)
/// that doesn't overlap `used`.
fn find_wrapped(hay: &str, needle: &str, used: &[std::ops::Range<usize>]) -> Option<std::ops::Range<usize>> {
    if needle.is_empty() {
        return None;
    }
    let first = needle.chars().next()?;
    for (i, _) in hay.match_indices(first) {
        let mut h = hay[i..].chars();
        let mut len = 0;
        let ok = needle.chars().all(|n| match h.next() {
            Some(c) if c == n || (n == ' ' && c == '\n') => {
                len += c.len_utf8();
                true
            }
            _ => false,
        });
        let r = i..i + len;
        if ok && !used.iter().any(|u| u.start < r.end && r.start < u.end) {
            return Some(r);
        }
    }
    None
}

/// Where each character of a galley is drawn (relative to the galley), by character index; line
/// breaks get an empty rect. A glyph's x is where the cursor goes before its character: its left
/// edge in left-to-right text, its right edge in right-to-left text (see [`logical_glyphs`]).
pub fn char_rects(g: &Galley) -> Vec<egui::Rect> {
    char_spans(g).into_iter().map(|(r, _)| r).collect()
}

/// The link under `pos` (relative to where the galley is drawn), if any.
pub fn link_at<'a>(g: &Galley, links: &'a [(std::ops::Range<usize>, Target)], pos: egui::Vec2) -> Option<&'a Target> {
    if links.is_empty() {
        return None;
    }
    let c = char_rects(g).iter().position(|r| r.contains(pos.to_pos2()))?;
    links.iter().find(|(lr, _)| lr.contains(&c)).map(|(_, t)| t)
}

/// X coordinate to pass to `Painter::galley` so the text sits inside [left, right].
pub fn draw_x(g: &Galley, left: f32, right: f32) -> f32 {
    if g.job.halign == Align::RIGHT { right } else { left }
}

/// Visual runs of one line, left to right: (byte range in `line`, is right-to-left).
fn line_runs(line: &str, rtl: bool) -> Vec<(std::ops::Range<usize>, bool)> {
    if !has_rtl(line) {
        return vec![(0..line.len(), false)];
    }
    let base = if rtl { unicode_bidi::Level::rtl() } else { unicode_bidi::Level::ltr() };
    let info = BidiInfo::new(line, Some(base));
    let Some(para) = info.paragraphs.first() else {
        return vec![(0..line.len(), false)];
    };
    let (levels, runs) = info.visual_runs(para, para.range.clone());
    runs.into_iter().map(|r| { let l = levels[r.start].is_rtl(); (r, l) }).collect()
}

/// Galley for a `TextEdit` holding RTL text.
///
/// egui's text edit maps the cursor through `galley.rows[..].glyphs[i]` = the i-th *logical*
/// character. So: lay the text out in visual order (correct picture), then replace every row's
/// glyph list with one glyph per logical character whose x is where the cursor goes *before*
/// that character (its left edge for LTR, its right edge for RTL). RTL rows are right-aligned.
fn edit_galley(ui: &egui::Ui, text: &str, font: FontId, color: Color32, width: f32, multiline: bool) -> Arc<Galley> {
    let fmt = TextFormat::simple(font.clone(), color);
    if !has_rtl(text) {
        let mut job = LayoutJob::single_section(text.to_owned(), fmt);
        job.wrap.max_width = if multiline { width } else { f32::INFINITY };
        job.keep_trailing_whitespace = true;
        return ui.fonts_mut(|f| f.layout_job(job));
    }
    let width = if width.is_finite() && width > 1.0 { width } else { 0.0 };
    let measure = |s: &str| -> f32 {
        if s.is_empty() { 0.0 } else { ui.fonts_mut(|f| f.layout_no_wrap(s.to_owned(), font.clone(), color)).size().x }
    };

    // logical rows: (text, ends with '\n', right-to-left paragraph)
    let text_rtl = starts_rtl(text);
    let paras: Vec<&str> = text.split('\n').collect();
    let mut rows: Vec<(String, bool, bool)> = vec![];
    for (pi, para) in paras.iter().enumerate() {
        let strong = para.chars().any(|c| is_rtl_char(c) || c.is_alphabetic());
        let rtl = if strong { starts_rtl(para) } else { text_rtl };
        let mut pieces: Vec<String> = vec![];
        if multiline && width > 0.0 {
            let mut cur = String::new();
            for tok in para.split_inclusive(' ') {
                let cand = format!("{cur}{tok}");
                if cur.is_empty() || measure(cand.trim_end()) <= width {
                    cur = cand;
                } else {
                    pieces.push(std::mem::replace(&mut cur, tok.to_string()));
                }
            }
            pieces.push(cur);
        } else {
            pieces.push(para.to_string());
        }
        let n = pieces.len();
        let last_para = pi + 1 == paras.len();
        for (k, p) in pieces.into_iter().enumerate() {
            rows.push((p, k + 1 == n && !last_para, rtl));
        }
    }

    let mut job = LayoutJob::default();
    let mut all_runs = vec![];
    for (i, (t, _, rtl)) in rows.iter().enumerate() {
        if i > 0 {
            push(&mut job, "\n", &fmt);
        }
        let runs = line_runs(t, *rtl);
        for (r, is_rtl) in &runs {
            let s = &t[r.clone()];
            push_run(&mut job, s, *is_rtl, &fmt);
        }
        all_runs.push(runs);
    }
    job.wrap.max_width = f32::INFINITY;
    job.keep_trailing_whitespace = true;
    let visual = ui.fonts_mut(|f| f.layout_job(job));
    if visual.rows.len() != rows.len() {
        // shouldn't happen; fall back to plain logical layout
        let mut job = LayoutJob::single_section(text.to_owned(), fmt);
        job.wrap.max_width = if multiline { width.max(1.0) } else { f32::INFINITY };
        return ui.fonts_mut(|f| f.layout_job(job));
    }

    let mut g = logical_glyphs(&visual, &rows, &all_runs, &measure, width);
    g.job = Arc::new(LayoutJob::single_section(text.to_owned(), fmt));
    Arc::new(g)
}

/// A `TextEdit::layouter` that shows mixed Hebrew/English correctly (see [`edit_galley`]).
pub fn layouter(font: FontId, multiline: bool) -> impl FnMut(&egui::Ui, &dyn egui::TextBuffer, f32) -> Arc<Galley> {
    move |ui, buf, w| {
        let color = ui.visuals().text_color();
        edit_galley(ui, buf.as_str(), font.clone(), color, w, multiline)
    }
}

/// Replaces each row's glyph list of a galley laid out in visual order with one glyph per
/// *logical* character, at the x where the cursor goes before it (see [`edit_galley`]), so egui's
/// cursor, selection and copy work on the text in reading order. `rows`: (row text, ends with
/// a line break, right-to-left), the same rows as `visual`'s.
fn logical_glyphs(visual: &Galley, rows: &[(String, bool, bool)], all_runs: &[Vec<(std::ops::Range<usize>, bool)>], measure: &dyn Fn(&str) -> f32, width: f32) -> Galley {
    let mut g: Galley = (*visual).clone();
    let mut right = g.rect.right();
    for (i, (t, newline, rtl)) in rows.iter().enumerate() {
        let placed = &mut g.rows[i];
        let content_w = placed.row.size.x;
        let byte_to_char: Vec<usize> = {
            let mut v = vec![0; t.len() + 1];
            for (ci, (bi, _)) in t.char_indices().enumerate() {
                v[bi] = ci;
            }
            v
        };
        let n = t.chars().count();
        let mut geo = vec![(0.0f32, 0.0f32, false); n];
        let mut x = 0.0;
        for (r, is_rtl) in &all_runs[i] {
            let s = &t[r.clone()];
            let run_w = measure(s);
            // one width per grapheme cluster: an emoji made of several chars is one glyph, and
            // its trailing chars get zero width at the cluster's far edge
            let gs: Vec<(&str, f32)> = s.graphemes(true).map(|g| (g, measure(g))).collect();
            let sum: f32 = gs.iter().map(|g| g.1).sum();
            let k = if sum > 0.0 { run_w / sum } else { 1.0 };
            let mut ci = byte_to_char[r.start];
            let mut acc = 0.0;
            for (g, w) in gs {
                let w = w * k;
                let left = if *is_rtl { x + run_w - acc - w } else { x + acc };
                for (j, _) in g.chars().enumerate() {
                    geo[ci] = match (j, *is_rtl) {
                        (0, _) => (left, w, *is_rtl),
                        (_, true) => (left, 0.0, true),
                        (_, false) => (left + w, 0.0, false),
                    };
                    ci += 1;
                }
                acc += w;
            }
            x += run_w;
        }
        let scale = if x > 0.0 { content_w / x } else { 1.0 };
        let off = if *rtl && width > content_w { width - content_w } else { 0.0 };
        placed.pos.x += off;
        right = right.max(placed.pos.x + content_w);
        placed.ends_with_newline = *newline;
        let row = Arc::make_mut(&mut placed.row);
        // The glyph list is replaced below, so the painter can no longer tell which vertices
        // belong to color emoji (and would tint them with the text color): bake their color now.
        let colored: Vec<usize> = row
            .visuals
            .glyph_vertex_range
            .clone()
            .filter(|&v| {
                let gi = row.glyphs.partition_point(|g| g.first_vertex as usize <= v);
                gi.checked_sub(1).and_then(|gi| row.glyphs.get(gi)).is_some_and(|g| g.is_color && !g.uv_rect.is_nothing())
            })
            .collect();
        for v in colored {
            let vx = &mut row.visuals.mesh.vertices[v];
            vx.color = Color32::from_white_alpha(vx.color.a());
        }
        if let Some(template) = row.glyphs.first().copied() {
            let vend = row.visuals.glyph_vertex_range.end as u32;
            row.glyphs = geo
                .iter()
                .zip(t.chars())
                .map(|(&(l, w, r), c)| {
                    let mut gl = template;
                    gl.chr = c;
                    gl.pos.x = if r { (l + w) * scale } else { l * scale };
                    gl.advance_width = w * scale;
                    gl.first_vertex = vend;
                    gl
                })
                .collect();
        } else {
            row.glyphs.clear();
        }
        // x_offset(end of row) is `size.x`: the logical end of an RTL row is its left edge
        if *rtl {
            row.size.x = 0.0;
        }
    }
    g.rect.max.x = right.max(width);
    g.rect.min.x = g.rect.min.x.min(0.0);
    g.mesh_bounds = g.mesh_bounds.union(g.rect);
    g
}

// also part of egui itself, for text boxes (see build.ps1)
#[path = "../patches/egui-text.rs"]
mod egui_text;
use egui_text::char_spans;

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
pub fn unit_at(g: &Galley, p: egui::Vec2, unit: Unit) -> std::ops::Range<usize> {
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
pub fn cursor_at(g: &Galley, p: egui::Vec2) -> usize {
    egui_text::cursor_at(g, p).0
}

/// Backspace / Delete next to an emoji made of several chars (❤️, 👍🏽, 👨‍👩‍👧) removes the whole
/// emoji: egui removes one char per key press, leaving invisible pieces behind.
fn delete_clusters(ui: &egui::Ui, id: egui::Id, text: &mut String) {
    let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), id) else { return };
    let Some(range) = st.cursor.char_range() else { return };
    if range.primary.index != range.secondary.index {
        return;
    }
    let at = range.primary.index.0;
    let bounds = boundaries(text);
    let mut done = false;
    ui.input_mut(|i| {
        i.events.retain(|e| {
            let egui::Event::Key { key, pressed: true, modifiers, .. } = e else { return true };
            if done || !modifiers.is_none() || !matches!(key, egui::Key::Backspace | egui::Key::Delete) {
                return true;
            }
            let span = if *key == egui::Key::Backspace {
                bounds.iter().rev().find(|&&b| b < at).map(|&b| b..at)
            } else {
                bounds.iter().find(|&&b| b > at).map(|&b| at..b)
            };
            let Some(span) = span.filter(|s| s.len() > 1) else { return true };
            let start = text.char_indices().nth(span.start).map_or(text.len(), |(b, _)| b);
            let end = text.char_indices().nth(span.end).map_or(text.len(), |(b, _)| b);
            text.replace_range(start..end, "");
            st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(span.start))));
            done = true;
            false
        });
    });
    if done {
        st.store(ui.ctx(), id);
    }
}

/// Moves a cursor that ended up inside an emoji to the emoji's edge, in the direction it moved.
fn snap_cursor(ui: &egui::Ui, id: egui::Id, text: &str, before: Option<usize>) {
    let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), id) else { return };
    let Some(mut range) = st.cursor.char_range() else { return };
    let bounds = boundaries(text);
    let snap = |i: usize| -> usize {
        if bounds.binary_search(&i).is_ok() {
            return i;
        }
        if before.is_some_and(|b| i < b) {
            bounds.iter().rev().find(|&&b| b < i).copied().unwrap_or(0)
        } else {
            bounds.iter().find(|&&b| b > i).copied().unwrap_or(i)
        }
    };
    let (p, s) = (snap(range.primary.index.0), snap(range.secondary.index.0));
    if p != range.primary.index.0 || s != range.secondary.index.0 {
        range.primary = egui::text::CCursor::new(p);
        range.secondary = egui::text::CCursor::new(s);
        st.cursor.set_char_range(Some(range));
        st.store(ui.ctx(), id);
        ui.ctx().request_repaint();
    }
}

/// A text box that handles Hebrew / mixed text: shows it in the right order, places the cursor
/// where you click, and makes ←/→ move visually in right-to-left text. Emoji count as one
/// character for the cursor and for deleting. Also returns the number of laid-out rows.
pub fn text_edit(
    ui: &mut egui::Ui,
    text: &mut String,
    font: FontId,
    multiline: bool,
    salt: &str,
    cfg: impl FnOnce(egui::TextEdit) -> egui::TextEdit,
) -> (egui::Response, usize) {
    // global, so callers can find it (e.g. the composer checks focus before the ScrollArea)
    let id = egui::Id::new(("bidi_edit", salt));
    let focused = ui.memory(|m| m.has_focus(id));
    if focused {
        delete_clusters(ui, id, text);
    }
    let before = egui::TextEdit::load_state(ui.ctx(), id).and_then(|s| s.cursor.char_range()).map(|r| r.primary.index.0);
    if starts_rtl(text) && focused {
        ui.input_mut(|i| {
            for e in &mut i.events {
                if let egui::Event::Key { key, .. } = e {
                    *key = match *key {
                        egui::Key::ArrowLeft => egui::Key::ArrowRight,
                        egui::Key::ArrowRight => egui::Key::ArrowLeft,
                        k => k,
                    };
                }
            }
        });
    }
    let mut lay = layouter(font.clone(), multiline);
    let te = if multiline { egui::TextEdit::multiline(text) } else { egui::TextEdit::singleline(text) };
    let out = cfg(te.id(id).font(font).layouter(&mut lay)).show(ui);
    snap_cursor(ui, id, text, before);
    (out.response.response, out.galley.rows.len())
}

#[cfg(test)]
mod tests {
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
                    let colors = RichColors { text: Color32::WHITE, link: Color32::WHITE, mention: Color32::WHITE };
                    let (g, _) = galley_rich(ui.painter(), &rich, FontId::proportional(size), &colors, 500.0, 1);
                    let gl = &g.rows[0].row.glyphs;
                    ys = (gl[0].pos.y, gl[gl.len() - 1].pos.y);
                });
                out.textures_delta.clear();
            }
            println!("size {size}: ui baseline {} mono baseline {} -> offset factor {}", ys.0, ys.1, (ys.0 - ys.1) / size);
        }
    }

    use super::*;

    fn runs(line: &str, rtl: bool) -> Vec<String> {
        let mut job = LayoutJob::default();
        append_line(&mut job, line, &TextFormat::default(), rtl);
        job.sections.iter().map(|s| job.text[s.byte_range.start.0..s.byte_range.end.0].to_string()).collect()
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
    }

    #[test]
    fn emoji_stay_whole() {
        // ❤️ is two chars, 👍🏽 two, 👨‍👩‍👧 five: each is one cursor step
        assert_eq!(boundaries("a❤️👍🏽👨‍👩‍👧"), vec![0, 1, 3, 5, 10]);
        // reversing a neutral run keeps every emoji's chars in order, and mirrors brackets
        assert_eq!(reverse(" ❤️ (👍🏽)"), "(👍🏽) ❤️ ");
        // an emoji at the end of a Hebrew sentence isn't split apart
        let r = runs("שלום ❤️", true).concat();
        assert!(r.contains("❤️"), "{r:?}");
        // emoji inside Hebrew are their own pieces, in visual (right-to-left) order: egui only
        // reverses text within a piece, and splits pieces at every font change
        assert_eq!(runs("שלום לכולם ❤️ מה נשמע? 👍🏽", true), vec!["👍🏽", " מה נשמע? ", "❤️", "שלום לכולם "]);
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

    /// Double-clicking and dragging in a real text box and triple-clicking, with mouse events.
    #[test]
    fn text_box_double_click() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::font_definitions());
        let mut t = 0.0;
        for (text, at, want) in [("hello brave world", 8, "brave "), ("hello brave world", 10, "brave "), ("שלום עולם יפה", 6, "עולם ")] {
            let mut s = text.to_string();
            let id = egui::Id::new(("bidi_edit", text));
            let mut place = egui::Pos2::ZERO;
            t += 5.0;
            let mut frame = |events: Vec<egui::Event>, place: &mut egui::Pos2| {
                t += 0.05;
                let input = egui::RawInput { time: Some(t), events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 200.0))), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    let (r, _) = text_edit(ui, &mut s, FontId::proportional(15.0), true, text, |t| t.frame(egui::Frame::NONE).margin(egui::Margin::ZERO).desired_width(400.0));
                    let g = edit_galley(ui, text, FontId::proportional(15.0), Color32::WHITE, 400.0, true);
                    // near the trailing edge of that character
                    let (c, ltr) = char_spans(&g)[at];
                    *place = r.rect.min + egui::vec2(if ltr { c.right() - 1.0 } else { c.left() + 1.0 }, c.center().y);
                });
                out.textures_delta.clear();
            };
            frame(vec![], &mut place);
            frame(vec![], &mut place);
            let b = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            let sel = || {
                let r = egui::TextEdit::load_state(&ctx, id).unwrap().cursor.char_range().unwrap().as_sorted_char_range();
                text.chars().skip(r.start.0).take(r.end.0 - r.start.0).collect::<String>()
            };
            let p = place;
            frame(vec![egui::Event::PointerMoved(p)], &mut place);
            frame(vec![b(p, true)], &mut place);
            frame(vec![b(p, false)], &mut place);
            frame(vec![b(p, true)], &mut place);
            assert_eq!(sel(), want, "while the button is still down");
            frame(vec![b(p, false)], &mut place);
            assert_eq!(sel(), want, "after letting go");
            frame(vec![b(p, true)], &mut place);
            frame(vec![b(p, false)], &mut place);
            assert_eq!(sel(), text, "triple-click");
            // dragging from there to the start
            t += 5.0;
            let mut frame = |events: Vec<egui::Event>| {
                t += 0.05;
                let input = egui::RawInput { time: Some(t), events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 200.0))), ..Default::default() };
                ctx.run_ui(input, |ui| {
                    text_edit(ui, &mut s, FontId::proportional(15.0), true, text, |t| t.frame(egui::Frame::NONE).margin(egui::Margin::ZERO).desired_width(400.0));
                })
                .textures_delta
                .clear();
            };
            let start = egui::pos2(if has_rtl(text) { 400.0 } else { 0.0 }, p.y);
            frame(vec![b(p, true)]);
            frame(vec![egui::Event::PointerMoved(p.lerp(start, 0.5))]);
            frame(vec![egui::Event::PointerMoved(start)]);
            frame(vec![b(start, false)]);
            assert_eq!(sel(), text.chars().take(at + 1).collect::<String>(), "dragging");
        }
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
        ];
        for _ in 0..2 {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                for text in texts {
                    let rich = crate::format::parse(text, |_| None);
                    let colors = RichColors { text: Color32::WHITE, link: Color32::WHITE, mention: Color32::WHITE };
                    let (g, links) = galley_rich(ui.painter(), &rich, FontId::proportional(14.5), &colors, 160.0, usize::MAX);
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
}

