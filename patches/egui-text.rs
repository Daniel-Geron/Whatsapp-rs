
// ---- whatsapp-rs patch (appended to egui's src/text_selection/text_cursor_state.rs by build.ps1,
// and also compiled into the app for selecting text in messages) ----
/// What a double-click selects, the way Windows apps do it: one whole word and the spaces after
/// it. (egui also took the word next door when clicking near a word's edge.) `i` is a char index:
/// the character that was clicked if `exact`, else a cursor position, where the word on either
/// side counts. Returns a range of char indices.
pub fn word_range(text: &str, i: usize, exact: bool) -> core::ops::Range<usize> {
    use unicode_segmentation::UnicodeSegmentation as _;
    // (start, end, is a word, is spaces)
    let mut segs: Vec<(usize, usize, bool, bool)> = Vec::new();
    let mut at = 0;
    for s in text.split_word_bounds() {
        let n = s.chars().count();
        let line_break = s.contains(['\n', '\r']);
        segs.push((at, at + n, s.chars().any(|c| c.is_alphanumeric() || c == '_'), !line_break && s.chars().all(char::is_whitespace)));
        at += n;
    }
    let Some(last) = segs.len().checked_sub(1) else { return 0..0 };
    let mut k = segs.iter().position(|s| i < s.1).unwrap_or(last);
    if !exact && k > 0 && segs[k].0 == i && !segs[k].2 && (segs[k - 1].2 || text.chars().nth(i) == Some('\n')) {
        k -= 1;
    }
    // on the spaces after a word: that word
    while k > 0 && segs[k].3 && !text.chars().nth(segs[k - 1].0).is_some_and(|c| c == '\n' || c == '\r') {
        k -= 1;
    }
    let start = segs[k].0;
    let mut end = segs[k].1;
    for s in &segs[k + 1..] {
        if !s.3 {
            break;
        }
        end = s.1;
    }
    start..end
}

/// Where each character is drawn (in galley coordinates), and whether it runs left to right.
/// The app's galleys hold right-to-left text in reading order, so each glyph is at the x where
/// the cursor goes before it: a right-to-left character is to the left of that.
pub fn char_spans(g: &epaint::Galley) -> Vec<(epaint::emath::Rect, bool)> {
    use epaint::emath::pos2;
    let mut out = vec![];
    for row in &g.rows {
        let gl = &row.row.glyphs;
        let (top, bottom) = (row.pos.y, row.pos.y + row.size.y);
        for (i, a) in gl.iter().enumerate() {
            // left-to-right if the text moves right around it
            let ltr = gl.get(i + 1).is_some_and(|n| n.pos.x > a.pos.x) || i.checked_sub(1).is_some_and(|p| gl[p].pos.x < a.pos.x) || gl.len() == 1;
            let (l, r) = if ltr { (a.pos.x, a.pos.x + a.advance_width) } else { (a.pos.x - a.advance_width, a.pos.x) };
            out.push((epaint::emath::Rect::from_min_max(pos2(l + row.pos.x, top), pos2(r + row.pos.x, bottom)), ltr));
        }
        if row.ends_with_newline {
            out.push((epaint::emath::Rect::NOTHING, true));
        }
    }
    out
}

/// Cursor index (in chars) closest to `p` (galley coordinates), and whether a character of the
/// same row follows it.
pub fn cursor_at(g: &epaint::Galley, p: epaint::emath::Vec2) -> (usize, bool) {
    // on a character: before it if on its leading half (the left half of a left-to-right one,
    // the right half of a right-to-left one), else after it. Where English meets Hebrew two
    // cursor positions share an x, so going by the nearest x alone can pick the wrong one.
    let pt = p.to_pos2();
    let on = char_spans(g).into_iter().enumerate().find(|(_, (r, _))| r.width() >= 1.0 && r.contains(pt)).map(|(i, (r, ltr))| if (pt.x < r.center().x) == ltr { i } else { i + 1 });
    let mut base = 0;
    let mut best = (f32::INFINITY, 0usize, false);
    for row in &g.rows {
        let n = row.glyphs.len();
        let (top, bottom) = (row.pos.y, row.pos.y + row.size.y);
        if let Some(c) = on.filter(|_| (top..=bottom).contains(&p.y)) {
            if (base..=base + n).contains(&c) {
                return (c, c < base + n);
            }
        }
        let dy = if p.y < top { top - p.y } else if p.y > bottom { p.y - bottom } else { 0.0 };
        for k in 0..=n {
            let x = row.pos.x + row.x_offset(epaint::text::CharIndex(k));
            let d = dy * 1000.0 + (x - p.x).abs();
            if d < best.0 {
                best = (d, base + k, k < n);
            }
        }
        base += n + usize::from(row.ends_with_newline);
    }
    (best.1, best.2)
}

/// `Galley::cursor_from_pos` for text boxes, which only knows left-to-right text.
#[allow(dead_code)]
pub fn cursor_from_pos(g: &epaint::Galley, p: epaint::emath::Vec2) -> epaint::text::cursor::CCursor {
    if char_spans(g).iter().all(|(r, ltr)| *ltr || r.width() <= 0.0) {
        return g.cursor_from_pos(p);
    }
    let (i, prefer_next_row) = cursor_at(g, p);
    epaint::text::cursor::CCursor { prefer_next_row, ..epaint::text::cursor::CCursor::new(i) }
}
