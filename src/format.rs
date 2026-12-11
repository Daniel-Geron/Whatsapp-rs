//! WhatsApp's text formatting: *bold*, _italic_, ~strikethrough~, `inline code` and
//! ```monospace``` blocks, plus @mentions shown as names.

use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub mono: bool,
}

/// Text with the markers taken out, and what each part looks like.
#[derive(Debug, Default, PartialEq)]
pub struct Rich {
    pub text: String,
    /// Styled parts (byte ranges in `text`); plain text isn't listed.
    pub spans: Vec<(Range<usize>, Style)>,
    /// "@Name" parts: (byte range in `text`, the person's JID).
    pub mentions: Vec<(Range<usize>, String)>,
}

/// Parses `text`. `mention` turns the digits after an "@" into (name, JID) when they name
/// someone; otherwise the "@digits" stay as they are.
pub fn parse(text: &str, mention: impl Fn(&str) -> Option<(String, String)>) -> Rich {
    let mut pieces: Vec<(String, Style)> = vec![];
    // ```blocks``` first: nothing inside them is formatting
    let parts: Vec<&str> = text.split("```").collect();
    for (i, part) in parts.iter().enumerate() {
        let closed = i % 2 == 1 && i + 1 < parts.len();
        if closed {
            pieces.push((part.to_string(), Style { mono: true, ..Default::default() }));
        } else {
            if i % 2 == 1 {
                // an unclosed ``` stays as typed
                pieces.push(("```".into(), Style::default()));
            }
            walk(part, Style::default(), &mut pieces);
        }
    }
    let mut out = Rich::default();
    for (s, style) in pieces {
        if s.is_empty() {
            continue;
        }
        let start = out.text.len();
        if style.mono {
            out.text.push_str(&s);
        } else {
            mentions(&s, &mention, &mut out);
        }
        if style != Style::default() {
            match out.spans.last_mut() {
                Some((r, st)) if r.end == start && *st == style => r.end = out.text.len(),
                _ => out.spans.push((start..out.text.len(), style)),
            }
        }
    }
    out
}

/// The text without formatting markers (for previews and notifications).
pub fn plain(text: &str) -> String {
    if !text.contains(['*', '_', '~', '`']) {
        return text.to_string();
    }
    parse(text, |_| None).text
}

fn is_marker(c: char) -> bool {
    matches!(c, '*' | '_' | '~' | '`')
}

/// Where a marker may open or close: the edge of the text, a space, or punctuation.
fn edge(c: Option<char>) -> bool {
    c.is_none_or(|c| c.is_whitespace() || (c.is_ascii_punctuation() && !is_marker(c)) || matches!(c, '«' | '»' | '“' | '”' | '…'))
}

fn walk(s: &str, style: Style, out: &mut Vec<(String, Style)>) {
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    // links are left alone: their underscores and tildes aren't formatting
    let links = crate::links::find(s);
    let mut buf = String::new();
    let mut k = 0;
    while k < chars.len() {
        let (at, c) = chars[k];
        if let Some((r, _)) = links.iter().find(|(r, _)| r.start == at) {
            buf.push_str(&s[r.clone()]);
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
                if !buf.is_empty() {
                    out.push((std::mem::take(&mut buf), style));
                }
                let inner = &s[chars[k + 1].0..chars[m].0];
                let mut st = style;
                match c {
                    '*' => st.bold = true,
                    '_' => st.italic = true,
                    '~' => st.strike = true,
                    _ => st.mono = true,
                }
                if c == '`' {
                    out.push((inner.to_string(), st));
                } else {
                    walk(inner, st, out);
                }
                k = m + 1;
                continue;
            }
        }
        buf.push(c);
        k += 1;
    }
    if !buf.is_empty() {
        out.push((buf, style));
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn st(bold: bool, italic: bool, strike: bool, mono: bool) -> Style {
        Style { bold, italic, strike, mono }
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
        assert_eq!(r.spans, [(0..4, st(true, true, false, false)), (5..15, st(false, false, false, true))]);
    }

    #[test]
    fn leaves_ordinary_text_alone() {
        for t in ["snake_case_name", "2*3*4", "a * b * c", "*open", "price: 5*", "* not bold*", "https://x.com/a_b_c_d", "**", "```unclosed"] {
            let r = parse(t, |_| None);
            assert_eq!(r.text, t, "{t}");
            assert!(r.spans.is_empty(), "{t}");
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
}
