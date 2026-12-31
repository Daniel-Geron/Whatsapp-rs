//! WhatsApp's text formatting: *bold*, _italic_, ~strikethrough~, `inline code`, ```monospace```
//! blocks, and lines that start with "> " (a quote), "- " or "* " (a bulleted list) or "1. " (a
//! numbered list); plus @mentions shown as names.

use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    /// in a ```monospace``` block
    pub mono: bool,
    /// `inline code`
    pub code: bool,
}

/// What a line starts with that makes it more than text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lead {
    /// "> ": a quote (the marks aren't shown; a bar is)
    Quote,
    /// "- " or "* ": an item of a bulleted list (shown as "• ")
    Bullet,
    /// "1. ": an item of a numbered list
    Number,
}

/// A piece of the text as it's typed. [`parts`] gives them all, one after the other.
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    /// letters, and how they look
    Text(Range<usize>, Style),
    /// a formatting mark (`*`, "```", …), which a message doesn't show
    Mark(Range<usize>),
    /// what a line starts with
    Lead(Range<usize>, Lead),
}

/// How a line of a message is set off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Block {
    pub quote: bool,
    /// An item of a list: how many characters its bullet or number is, with the space after it
    /// (its other rows start that much further in). 0: not in a list.
    pub list: usize,
}

/// Text with the markers taken out, and what each part looks like.
#[derive(Debug, Default, PartialEq)]
pub struct Rich {
    pub text: String,
    /// Styled parts (byte ranges in `text`); plain text isn't listed.
    pub spans: Vec<(Range<usize>, Style)>,
    /// "@Name" parts: (byte range in `text`, the person's JID).
    pub mentions: Vec<(Range<usize>, String)>,
    /// The lines that are quotes or list items: (which line of `text`, how).
    pub blocks: Vec<(usize, Block)>,
}

/// Parses `text`. `mention` turns the digits after an "@" into (name, JID) when they name
/// someone; otherwise the "@digits" stay as they are.
pub fn parse(text: &str, mention: impl Fn(&str) -> Option<(String, String)>) -> Rich {
    let mut out = Rich::default();
    for part in parts(text) {
        match part {
            Part::Mark(_) => {}
            Part::Lead(r, lead) => {
                let line = out.text.matches('\n').count();
                let at = match out.blocks.last_mut() {
                    Some((l, b)) if *l == line => b,
                    _ => {
                        out.blocks.push((line, Block::default()));
                        &mut out.blocks.last_mut().unwrap().1
                    }
                };
                match lead {
                    Lead::Quote => at.quote = true,
                    Lead::Bullet => {
                        out.text.push_str("• ");
                        at.list = 2;
                    }
                    Lead::Number => {
                        out.text.push_str(&text[r.clone()]);
                        at.list = text[r].chars().count();
                    }
                }
            }
            Part::Text(r, style) => {
                let start = out.text.len();
                if style.mono || style.code {
                    out.text.push_str(&text[r]);
                } else {
                    mentions(&text[r], &mention, &mut out);
                }
                if style != Style::default() && out.text.len() > start {
                    match out.spans.last_mut() {
                        Some((r, st)) if r.end == start && *st == style => r.end = out.text.len(),
                        _ => out.spans.push((start..out.text.len(), style)),
                    }
                }
            }
        }
    }
    out
}

/// The text without formatting markers (for previews and notifications).
pub fn plain(text: &str) -> String {
    if !text.contains(['*', '_', '~', '`', '>', '-']) && !text.contains(". ") {
        return text.to_string();
    }
    parse(text, |_| None).text
}

/// The pieces of `text` as typed, one after the other, all of it.
pub fn parts(text: &str) -> Vec<Part> {
    let mut out = vec![];
    // ```blocks``` first: nothing inside them is formatting
    let pieces: Vec<&str> = text.split("```").collect();
    let closed = |i: usize| i % 2 == 1 && i + 1 < pieces.len();
    let mut at = 0;
    for (i, piece) in pieces.iter().enumerate() {
        if i > 0 {
            // the ``` before it: a mark when it opens or closes a block, else as typed
            let r = at - 3..at;
            if closed(i) || closed(i - 1) {
                out.push(Part::Mark(r));
            } else {
                text_part(&mut out, r, Style::default());
            }
        }
        let r = at..at + piece.len();
        if closed(i) {
            text_part(&mut out, r, Style { mono: true, ..Default::default() });
        } else {
            lines(text, r, i == 0, &mut out);
        }
        at += piece.len() + 3;
    }
    out
}

/// What makes a line a quote or a list item, at its start: (bytes, which).
pub fn lead(line: &str) -> Option<(usize, Lead)> {
    if line.starts_with("> ") {
        return Some((2, Lead::Quote));
    }
    if line.starts_with("- ") || line.starts_with("* ") {
        return Some((2, Lead::Bullet));
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    ((1..=3).contains(&digits) && line[digits..].starts_with(". ")).then_some((digits + 2, Lead::Number))
}

/// The lines of `span` (a part of `text` outside ``` blocks). `first_starts`: its first line is
/// the start of a line (it isn't right after a ``` block).
fn lines(text: &str, span: Range<usize>, first_starts: bool, out: &mut Vec<Part>) {
    let mut at = span.start;
    for (n, line) in text[span.clone()].split('\n').enumerate() {
        if n > 0 {
            text_part(out, at - 1..at, Style::default());
        }
        let mut from = at;
        if n > 0 || first_starts {
            // "> " and then maybe "- " too
            while let Some((len, l)) = lead(&text[from..at + line.len()]) {
                // (a quote of a quote is a quote that starts with "> ")
                if from > at && l == Lead::Quote {
                    break;
                }
                out.push(Part::Lead(from..from + len, l));
                from += len;
                if l != Lead::Quote {
                    break;
                }
            }
        }
        walk(text, from..at + line.len(), Style::default(), out);
        at += line.len() + 1;
    }
}

fn text_part(out: &mut Vec<Part>, r: Range<usize>, style: Style) {
    if r.is_empty() {
        return;
    }
    match out.last_mut() {
        Some(Part::Text(last, st)) if last.end == r.start && *st == style => last.end = r.end,
        _ => out.push(Part::Text(r, style)),
    }
}

fn is_marker(c: char) -> bool {
    matches!(c, '*' | '_' | '~' | '`')
}

/// Where a marker may open or close: the edge of the text, a space, or punctuation.
fn edge(c: Option<char>) -> bool {
    c.is_none_or(|c| c.is_whitespace() || (c.is_ascii_punctuation() && !is_marker(c)) || matches!(c, '«' | '»' | '“' | '”' | '…'))
}

fn walk(text: &str, span: Range<usize>, style: Style, out: &mut Vec<Part>) {
    let s = &text[span.clone()];
    let base = span.start;
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    // links are left alone: their underscores and tildes aren't formatting
    let links = crate::links::find(s);
    let mut from = 0;
    let mut k = 0;
    while k < chars.len() {
        let (at, c) = chars[k];
        if let Some((r, _)) = links.iter().find(|(r, _)| r.start == at) {
            while k < chars.len() && chars[k].0 < r.end {
                k += 1;
            }
            continue;
        }
        let prev = k.checked_sub(1).map(|p| chars[p].1);
        let next = chars.get(k + 1).map(|x| x.1);
        if is_marker(c) && edge(prev) && next.is_some_and(|n| !n.is_whitespace() && n != c) {
            // the closing marker: same line, after a non-space, before an edge
            let close = (k + 2..chars.len())
                .take_while(|&m| chars[m - 1].1 != '\n')
                .find(|&m| chars[m].1 == c && !chars[m - 1].1.is_whitespace() && edge(chars.get(m + 1).map(|x| x.1)));
            if let Some(m) = close {
                text_part(out, base + from..base + at, style);
                out.push(Part::Mark(base + at..base + at + 1));
                let inner = base + chars[k + 1].0..base + chars[m].0;
                let mut st = style;
                match c {
                    '*' => st.bold = true,
                    '_' => st.italic = true,
                    '~' => st.strike = true,
                    _ => st.code = true,
                }
                if c == '`' {
                    text_part(out, inner, st);
                } else {
                    walk(text, inner, st, out);
                }
                out.push(Part::Mark(base + chars[m].0..base + chars[m].0 + 1));
                k = m + 1;
                from = chars.get(k).map_or(s.len(), |x| x.0);
                continue;
            }
        }
        k += 1;
    }
    text_part(out, base + from..span.end, style);
}

/// Copies `s` into `out.text`, turning "@digits" that name someone into "@Name".
fn mentions(s: &str, mention: &impl Fn(&str) -> Option<(String, String)>, out: &mut Rich) {
    let mut rest = s;
    let mut prev: Option<char> = out.text.chars().next_back();
    while let Some(i) = rest.find('@') {
        let before = &rest[..i];
        let p = before.chars().next_back().or(prev);
        let digits: String = rest[i + 1..].chars().take_while(|c| c.is_ascii_digit()).collect();
        out.text.push_str(before);
        let after = rest[i + 1 + digits.len()..].chars().next();
        let found = (edge(p) && (5..=20).contains(&digits.len()) && !after.is_some_and(|c| c.is_alphanumeric())).then(|| mention(&digits)).flatten();
        match found {
            Some((name, jid)) => {
                let start = out.text.len();
                out.text.push('@');
                out.text.push_str(&name);
                out.mentions.push((start..out.text.len(), jid));
                rest = &rest[i + 1 + digits.len()..];
            }
            None => {
                out.text.push('@');
                rest = &rest[i + 1..];
            }
        }
        prev = Some('@');
    }
    out.text.push_str(rest);
}

/// What a new line does in a quote or a list: the next line starts the same way ("> ", "- ",
/// the next number); on an empty item, the list ends instead (its "- " goes). `at` is where the
/// cursor is (in characters). Gives the new text and cursor, or `None` for an ordinary new line.
pub fn next_line(text: &str, at: usize) -> Option<(String, usize)> {
    let byte = text.char_indices().nth(at).map_or(text.len(), |c| c.0);
    let start = text[..byte].rfind('\n').map_or(0, |i| i + 1);
    let end = text[byte..].find('\n').map_or(text.len(), |i| byte + i);
    let line = &text[start..end];
    // its leads: "> ", then maybe "- " or "1. "
    let mut len = 0;
    let mut next = String::new();
    while let Some((n, l)) = lead(&line[len..]) {
        if len > 0 && !next.ends_with("> ") {
            break;
        }
        match l {
            Lead::Number => {
                let k: u32 = line[len..len + n - 2].parse().unwrap_or(0);
                next.push_str(&format!("{}. ", k + 1));
            }
            _ => next.push_str(&line[len..len + n]),
        }
        len += n;
        if l != Lead::Quote {
            break;
        }
    }
    if len == 0 || byte < start + len {
        return None;
    }
    if line[len..].trim().is_empty() {
        // an empty item: the list (or quote) ends here
        let mut t = text.to_string();
        t.replace_range(start..end, "");
        return Some((t, text[..start].chars().count()));
    }
    let mut t = text.to_string();
    t.insert_str(byte, &format!("\n{next}"));
    Some((t, at + 1 + next.chars().count()))
}

/// Turns a line start on or off on the lines `a..b` (characters) touch: "> " for a quote, "- "
/// for a bulleted list, "1. ", "2. "… for a numbered one (one list takes the place of the other).
/// If all of those lines already have it, it goes. Gives the new text and what to select then
/// (all of those lines).
pub fn toggle_lead(text: &str, a: usize, b: usize, which: Lead) -> (String, usize, usize) {
    let byte = |c: usize| text.char_indices().nth(c).map_or(text.len(), |x| x.0);
    let (from, to) = (byte(a.min(b)), byte(a.max(b)));
    let start = text[..from].rfind('\n').map_or(0, |i| i + 1);
    let end = text[to..].find('\n').map_or(text.len(), |i| to + i);
    // (a line's quote, the list mark after it, the rest)
    let split = |line: &str| -> (usize, Option<(usize, Lead)>) {
        let q = if line.starts_with("> ") { 2 } else { 0 };
        (q, lead(&line[q..]).filter(|l| l.1 != Lead::Quote))
    };
    let lines: Vec<&str> = text[start..end].split('\n').collect();
    let has = |line: &&str| {
        let (q, l) = split(line);
        match which {
            Lead::Quote => q > 0,
            _ => l.is_some_and(|l| l.1 == which),
        }
    };
    let off = lines.iter().all(has);
    let mut n = 0;
    let out: Vec<String> = lines
        .iter()
        .map(|line| {
            let (q, l) = split(line);
            let rest = &line[q + l.map_or(0, |l| l.0)..];
            let quote = &line[..q];
            let list = &line[q..q + l.map_or(0, |l| l.0)];
            if line.trim().is_empty() && !off {
                return line.to_string();
            }
            match which {
                Lead::Quote if off => format!("{list}{rest}"),
                Lead::Quote => format!("> {list}{rest}"),
                _ if off => format!("{quote}{rest}"),
                Lead::Bullet => format!("{quote}- {rest}"),
                Lead::Number => {
                    n += 1;
                    format!("{quote}{n}. {rest}")
                }
            }
        })
        .collect();
    let joined = out.join("\n");
    let mut t = text.to_string();
    t.replace_range(start..end, &joined);
    let first = text[..start].chars().count();
    (t, first, first + joined.chars().count())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(bold: bool, italic: bool, strike: bool, code: bool) -> Style {
        Style { bold, italic, strike, code, mono: false }
    }

    #[test]
    fn markers_become_styles() {
        let r = parse("a *bold* and _it_ ~gone~ `x = 1` done", |_| None);
        assert_eq!(r.text, "a bold and it gone x = 1 done");
        let got: Vec<(&str, Style)> = r.spans.iter().map(|(rg, s)| (&r.text[rg.clone()], *s)).collect();
        assert_eq!(got, [("bold", st(true, false, false, false)), ("it", st(false, true, false, false)), ("gone", st(false, false, true, false)), ("x = 1", st(false, false, false, true))]);
    }

    #[test]
    fn nested_and_blocks() {
        let r = parse("*_both_* ```*not* bold```", |_| None);
        assert_eq!(r.text, "both *not* bold");
        let mono = Style { mono: true, ..Default::default() };
        assert_eq!(r.spans, [(0..4, st(true, true, false, false)), (5..15, mono)]);
    }

    #[test]
    fn leaves_ordinary_text_alone() {
        for t in ["snake_case_name", "2*3*4", "a * b * c", "*open", "price: 5*", "*not bold *", "https://x.com/a_b_c_d", "**", "```unclosed", "-5 degrees", ">not a quote", "1.5 kg", "2026: a year", "a - b", "x > y"] {
            let r = parse(t, |_| None);
            assert_eq!(r.text, t, "{t}");
            assert!(r.spans.is_empty(), "{t}");
            assert!(r.blocks.is_empty(), "{t}");
        }
        // only within one line
        assert_eq!(parse("*a\nb*", |_| None).text, "*a\nb*");
        assert_eq!(plain("*שלום* עולם!"), "שלום עולם!");
    }

    #[test]
    fn mentions_become_names() {
        let who = |d: &str| (d == "972501111111").then(|| ("Dana".to_string(), "972501111111@s.whatsapp.net".to_string()));
        let r = parse("hi @972501111111, and *@972501111111* but not @123456789 or a@972501111111", who);
        assert_eq!(r.text, "hi @Dana, and @Dana but not @123456789 or a@972501111111");
        assert_eq!(r.mentions.len(), 2);
        assert_eq!(&r.text[r.mentions[0].0.clone()], "@Dana");
        assert_eq!(r.spans, [(14..19, st(true, false, false, false))]);
    }

    #[test]
    fn quotes_and_lists() {
        let r = parse("Shopping:\n- milk\n* *eggs*\n1. one\n12. twelve\n> said _this_\n> - and that\nend", |_| None);
        assert_eq!(r.text, "Shopping:\n• milk\n• eggs\n1. one\n12. twelve\nsaid this\n• and that\nend");
        let q = |list| Block { quote: true, list };
        let l = |list| Block { quote: false, list };
        assert_eq!(r.blocks, [(1, l(2)), (2, l(2)), (3, l(3)), (4, l(4)), (5, q(0)), (6, q(2))]);
        let got: Vec<&str> = r.spans.iter().map(|(rg, _)| &r.text[rg.clone()]).collect();
        assert_eq!(got, ["eggs", "this"]);
        // not after a ``` block on the same line, and nothing inside one
        let r = parse("```a```- b\n```\n- c\n```", |_| None);
        assert_eq!(r.text, "a- b\n\n- c\n");
        assert!(r.blocks.is_empty());
        // a quote of a quote is a quote that starts with "> "
        assert_eq!(parse("> > x", |_| None).text, "> x");
    }

    #[test]
    fn the_parts_are_all_of_the_text() {
        for t in ["a *b* _c_ ~d~ `e` ```f``` g", "> - x *y*\n1. z\n```\nq\n```\n``` open", "- ", "> ", "", "*\n*", "``````"] {
            let mut at = 0;
            for p in parts(t) {
                let r = match p {
                    Part::Text(r, _) | Part::Mark(r) | Part::Lead(r, _) => r,
                };
                assert_eq!(r.start, at, "{t:?}");
                assert!(r.end > r.start, "{t:?}");
                at = r.end;
            }
            assert_eq!(at, t.len(), "{t:?}");
        }
    }

    #[test]
    fn enter_goes_on_with_the_list() {
        assert_eq!(next_line("- milk", 6), Some(("- milk\n- ".into(), 9)));
        assert_eq!(next_line("* milk", 6), Some(("* milk\n* ".into(), 9)));
        assert_eq!(next_line("x\n9. nine", 9), Some(("x\n9. nine\n10. ".into(), 14)));
        assert_eq!(next_line("> - so", 6), Some(("> - so\n> - ".into(), 11)));
        assert_eq!(next_line("> so", 4), Some(("> so\n> ".into(), 7)));
        // in the middle of an item, the rest goes to the next one
        assert_eq!(next_line("- milk", 4), Some(("- mi\n- lk".into(), 7)));
        // an empty item ends the list
        assert_eq!(next_line("- milk\n- ", 9), Some(("- milk\n".into(), 7)));
        // not a list, or the cursor in the mark
        assert_eq!(next_line("milk", 4), None);
        assert_eq!(next_line("- milk", 1), None);
    }

    #[test]
    fn buttons_put_line_starts_on_and_off() {
        assert_eq!(toggle_lead("a\nb\nc", 0, 3, Lead::Bullet), ("- a\n- b\nc".into(), 0, 7));
        assert_eq!(toggle_lead("- a\n- b\nc", 0, 7, Lead::Bullet), ("a\nb\nc".into(), 0, 3));
        assert_eq!(toggle_lead("- a\nb", 0, 5, Lead::Number), ("1. a\n2. b".into(), 0, 9));
        assert_eq!(toggle_lead("x\n1. a", 3, 3, Lead::Quote), ("x\n> 1. a".into(), 2, 8));
        assert_eq!(toggle_lead("> 1. a", 0, 0, Lead::Quote), ("1. a".into(), 0, 4));
        assert_eq!(toggle_lead("> a", 0, 0, Lead::Bullet), ("> - a".into(), 0, 5));
    }
}
