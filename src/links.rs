//! Links in messages: finding them in text, and fetching a page's preview (title,
//! description, picture) when we send one, like WhatsApp does on the sender's side.

use crate::store::LinkPreview;
use std::ops::Range;
use std::time::Duration;

/// Every link in `text`: (byte range in `text`, the URL to open).
pub fn find(text: &str) -> Vec<(Range<usize>, String)> {
    let mut out = vec![];
    let mut start = None;
    for (i, c) in text.char_indices().chain(std::iter::once((text.len(), ' '))) {
        if c.is_whitespace() {
            if let Some(s) = start.take() {
                if let Some(l) = link_in(text, s, i) {
                    out.push(l);
                }
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    out
}

/// The first link in `text`, as a URL to open.
pub fn first(text: &str) -> Option<String> {
    find(text).into_iter().next().map(|(_, u)| u)
}

/// Opens a link in the browser, if it is a web link. Links come from other people's
/// messages, so anything else (file:, search-ms:, an app's own scheme) is ignored.
pub fn open(url: &str) {
    if crate::sys::test_note("opened.txt", url) {
        return;
    }
    if is_web(url) {
        let _ = open::that_detached(url);
    } else {
        log::warn!("not opening a non-web link");
    }
}

fn is_web(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    let rest = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://"));
    rest.is_some_and(|r| !r.is_empty() && !r.starts_with('/') && !url.chars().any(|c| c.is_control() || c.is_whitespace() || c == '"'))
}

fn link_in(text: &str, s: usize, e: usize) -> Option<(Range<usize>, String)> {
    let word = &text[s..e];
    let lead = word.find(|c: char| !matches!(c, '(' | '<' | '[' | '"' | '\'' | '«')).unwrap_or(word.len());
    let w = &word[lead..];
    let lower = w.get(..8).unwrap_or(w).to_ascii_lowercase();
    let bare = !(lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("www."));
    // trailing punctuation belongs to the sentence; a ')' only when the link has no '('
    let mut end = w.len();
    while let Some(c) = w[..end].chars().next_back() {
        let strip = matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' | ']' | '>' | '»') || (c == ')' && !w[..end].contains('('));
        if !strip {
            break;
        }
        end -= c.len_utf8();
    }
    let w = &w[..end];
    if bare && !bare_domain(w) {
        return None;
    }
    let host_start = w.find("//").map_or(0, |i| i + 2);
    if w.len() <= host_start + 3 || !w[host_start..].contains('.') {
        return None;
    }
    let url = if bare || lower.starts_with("www.") { format!("https://{w}") } else { w.to_string() };
    Some((s + lead..s + lead + end, url))
}

/// "github.com/x" with no "https://": linked when it ends in a common top-level domain,
/// so "e.g." or "file.txt" stay text.
fn bare_domain(w: &str) -> bool {
    const TLDS: &[&str] = &[
        "com", "net", "org", "io", "dev", "app", "co", "il", "uk", "de", "fr", "es", "it", "nl", "eu", "us", "ca", "au", "ru", "jp",
        "in", "br", "me", "ly", "gg", "tv", "fm", "info", "edu", "gov", "xyz", "ai", "so", "to", "be", "ch", "se", "no", "pl", "gl",
        "link", "site", "online", "store", "shop", "blog", "news", "page", "wiki",
    ];
    let host = w.split(['/', '?', '#']).next().unwrap_or(w);
    let host = host.split(':').next().unwrap_or(host).to_ascii_lowercase();
    let Some((name, tld)) = host.rsplit_once('.') else { return false };
    !name.is_empty()
        && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        && !host.contains("..")
        && TLDS.contains(&tld)
}

/// "www.example.com" from a URL, for showing under a preview.
pub fn domain(url: &str) -> String {
    let rest = url.split_once("//").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    host.rsplit('@').next().unwrap_or(host).to_string()
}

/// Fetches a page and builds its preview, or None when it has nothing to show.
pub fn fetch(url: &str) -> Option<LinkPreview> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(8)))
        // sites hand their preview tags to WhatsApp's fetcher, sometimes only to it
        .user_agent("WhatsApp/2.24.6.77 A")
        .build()
        .into();
    let mut resp = agent.get(url).header("Accept-Language", "en-US,en;q=0.8").call().ok()?;
    let ctype = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    let body = resp.body_mut().with_config().limit(if ctype.starts_with("image/") { 8 << 20 } else { 2 << 20 }).read_to_vec().ok()?;
    if ctype.starts_with("image/") {
        let thumb = thumb(&body)?;
        return Some(LinkPreview { url: url.to_string(), title: domain(url), description: String::new(), thumb });
    }
    if !ctype.contains("html") && !ctype.is_empty() {
        return None;
    }
    let html = String::from_utf8_lossy(&body);
    let meta = Meta::parse(&html);
    let title = meta.get(&["og:title", "twitter:title"]).or_else(|| meta.title.clone()).unwrap_or_default();
    let description = meta.get(&["og:description", "twitter:description", "description"]).unwrap_or_default();
    let image = meta.get(&["og:image:secure_url", "og:image", "og:image:url", "twitter:image", "twitter:image:src"]);
    if title.is_empty() && description.is_empty() {
        return None;
    }
    let thumb = image
        .map(|i| absolute(url, &i))
        .and_then(|i| agent.get(&i).call().ok())
        .and_then(|mut r| r.body_mut().with_config().limit(8 << 20).read_to_vec().ok())
        .and_then(|b| thumb(&b))
        .unwrap_or_default();
    Some(LinkPreview { url: url.to_string(), title: clip(&title, 200), description: clip(&description, 300), thumb })
}

/// A JPEG small enough to ride inside the message (WhatsApp's `jpegThumbnail`).
fn thumb(bytes: &[u8]) -> Option<Vec<u8>> {
    let img = crate::media::load(bytes)?;
    if img.width() < 16 || img.height() < 16 {
        return None;
    }
    let t = img.thumbnail(320, 320).to_rgb8();
    let mut out = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 72).encode_image(&t).ok()?;
    Some(out)
}

fn clip(s: &str, n: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= n { s } else { format!("{}…", s.chars().take(n).collect::<String>().trim_end()) }
}

fn absolute(page: &str, link: &str) -> String {
    if link.starts_with("http://") || link.starts_with("https://") {
        return link.to_string();
    }
    let scheme = page.split_once("//").map_or("https:", |(s, _)| s);
    if let Some(rest) = link.strip_prefix("//") {
        return format!("{scheme}//{rest}");
    }
    let origin = format!("{scheme}//{}", page.split_once("//").map_or(page, |(_, r)| r).split(['/', '?', '#']).next().unwrap_or(""));
    if link.starts_with('/') {
        return format!("{origin}{link}");
    }
    let base = page.rsplit_once('/').map_or(page, |(b, _)| b);
    if base.ends_with(':') || base.ends_with('/') { format!("{origin}/{link}") } else { format!("{base}/{link}") }
}

/// The page's `<meta>` tags and `<title>`.
#[derive(Default)]
struct Meta {
    tags: Vec<(String, String)>,
    title: Option<String>,
}

impl Meta {
    fn parse(html: &str) -> Meta {
        let mut m = Meta::default();
        let lower = html.to_ascii_lowercase();
        // the head is enough; past it, "<meta" is likely inside scripts
        let end = lower.find("</head>").unwrap_or(lower.len());
        let mut at = 0;
        while let Some(i) = lower[at..end].find("<meta") {
            let s = at + i;
            let Some(e) = lower[s..end].find('>') else { break };
            let tag = &html[s..s + e];
            let attrs = attrs(tag);
            let key = attrs.iter().find(|(k, _)| k == "property" || k == "name" || k == "itemprop").map(|(_, v)| v.to_ascii_lowercase());
            let content = attrs.iter().find(|(k, _)| k == "content").map(|(_, v)| v.clone());
            if let (Some(k), Some(c)) = (key, content) {
                m.tags.push((k, unescape(&c)));
            }
            at = s + e;
        }
        if let Some(s) = lower[..end].find("<title") {
            if let Some(gt) = lower[s..end].find('>') {
                let from = s + gt + 1;
                if let Some(e) = lower[from..].find("</title") {
                    m.title = Some(unescape(html[from..from + e].trim())).filter(|t| !t.is_empty());
                }
            }
        }
        m
    }

    fn get(&self, keys: &[&str]) -> Option<String> {
        keys.iter().find_map(|k| self.tags.iter().find(|(t, v)| t == k && !v.trim().is_empty()).map(|(_, v)| v.trim().to_string()))
    }
}

/// Attributes of one tag: (lowercase name, raw value).
fn attrs(tag: &str) -> Vec<(String, String)> {
    let b = tag.as_bytes();
    let mut out = vec![];
    let mut i = tag.find(char::is_whitespace).unwrap_or(tag.len());
    while i < b.len() {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        let ns = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'=' && b[i] != b'/' {
            i += 1;
        }
        let name = tag[ns..i].to_ascii_lowercase();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut val = String::new();
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let q = b[i];
                let vs = i + 1;
                let ve = tag[vs..].find(q as char).map_or(tag.len(), |e| vs + e);
                val = tag[vs..ve].to_string();
                i = ve + 1;
            } else {
                let vs = i;
                while i < b.len() && !b[i].is_ascii_whitespace() {
                    i += 1;
                }
                val = tag[vs..i].to_string();
            }
        }
        if name.is_empty() {
            i += 1;
            continue;
        }
        out.push((name, val));
    }
    out
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(semi) = rest[..rest.len().min(12)].find(';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..semi];
        let c = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => ent
                .strip_prefix("#x")
                .or_else(|| ent.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| ent.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match c {
            Some(c) => {
                out.push(c);
                rest = &rest[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_links_open() {
        for u in ["https://example.com", "http://a.io/x?y=1", "HTTPS://Example.com/"] {
            assert!(is_web(u), "{u}");
        }
        for u in ["file:///C:/Windows/System32/calc.exe", "ms-settings:privacy","search-ms:query=x", "javascript:alert(1)", "https://", "https:///x", "httpx://a.com", "https://a.com\"onclick", "\\\\server\\share"] {
            assert!(!is_web(u), "{u}");
        }
        // everything find() returns can be opened
        for (_, u) in find("see github.com/x, www.a.co and https://b.dev/p.") {
            assert!(is_web(&u), "{u}");
        }
    }

    #[test]
    fn finds_links_without_sentence_punctuation() {
        let t = "see https://x.com/a. and (www.ynet.co.il) or https://en.wikipedia.org/wiki/Rust_(language)!";
        let l = find(t);
        let urls: Vec<&str> = l.iter().map(|(_, u)| u.as_str()).collect();
        assert_eq!(urls, ["https://x.com/a", "https://www.ynet.co.il", "https://en.wikipedia.org/wiki/Rust_(language)"]);
        assert_eq!(&t[l[1].0.clone()], "www.ynet.co.il");
        assert!(find("nothing here, http:// or www. e.g. file.txt").is_empty());
        assert_eq!(first("at github.com/example/demo.").as_deref(), Some("https://github.com/example/demo"));
        assert_eq!(first("ynet.co.il!").as_deref(), Some("https://ynet.co.il"));
        assert_eq!(first("שלום https://example.com/דף").as_deref(), Some("https://example.com/דף"));
    }

    #[test]
    fn reads_preview_tags() {
        let html = r#"<html><head><title>Fallback &amp; co</title>
            <meta property="og:title" content="Big &quot;news&quot; &#8211; today">
            <meta name='description' content='plain desc'>
            <meta content="https://img.example/a.jpg" property=og:image />
            </head><body><meta property="og:title" content="nope"></body>"#;
        let m = Meta::parse(html);
        assert_eq!(m.get(&["og:title"]).as_deref(), Some("Big \"news\" – today"));
        assert_eq!(m.get(&["og:description", "description"]).as_deref(), Some("plain desc"));
        assert_eq!(m.get(&["og:image"]).as_deref(), Some("https://img.example/a.jpg"));
        assert_eq!(m.title.as_deref(), Some("Fallback & co"));
    }

    #[test]
    fn resolves_relative_images() {
        assert_eq!(absolute("https://a.com/x/y?q", "/i.png"), "https://a.com/i.png");
        assert_eq!(absolute("https://a.com/x/y", "//cdn.b/i.png"), "https://cdn.b/i.png");
        assert_eq!(absolute("https://a.com/x/y", "i.png"), "https://a.com/x/i.png");
        assert_eq!(absolute("https://a.com", "i.png"), "https://a.com/i.png");
        assert_eq!(domain("https://user@www.a.com:8080/p?q"), "www.a.com:8080");
    }

    #[test]
    #[ignore = "network"]
    fn live() {
        for u in ["https://www.youtube.com/watch?v=dQw4w9WgXcQ", "https://www.ynet.co.il", "https://github.com/rust-lang/rust", "https://en.wikipedia.org/wiki/Rust_(programming_language)", "https://x.com/rustlang", "https://www.reddit.com/r/rust/"] {
            let t = std::time::Instant::now();
            match fetch(u) {
                Some(l) => println!("{u} [{:?}]
  title: {}
  desc: {}
  thumb: {} bytes", t.elapsed(), l.title, l.description.chars().take(80).collect::<String>(), l.thumb.len()),
                None => println!("{u} [{:?}]: none", t.elapsed()),
            }
        }
    }
}
