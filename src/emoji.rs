//! The emoji the pickers offer, in WhatsApp's categories, with search by name.
//!
//! Only emoji that are one character (plus the optional emoji-style marker) are offered:
//! egui draws each character on its own, so sequences such as families, skin tones and
//! flags would show up as several pictures side by side.

use emojis::{Emoji, Group};

/// One category: a label, the emoji on its tab, and its emoji in Unicode order.
pub struct Section {
    pub label: &'static str,
    pub tab: &'static str,
    pub list: Vec<&'static Emoji>,
}

/// Whether the text is a single character, not counting U+FE0F (the emoji-style marker).
pub fn single(s: &str) -> bool {
    let mut cs = s.chars().filter(|c| *c != '\u{fe0f}');
    cs.next().is_some() && cs.next().is_none()
}

/// Label and tab emoji for a category.
fn label(g: Group) -> (&'static str, &'static str) {
    match g {
        Group::SmileysAndEmotion => ("Smileys & emotion", "😀"),
        Group::PeopleAndBody => ("People", "👋"),
        Group::AnimalsAndNature => ("Animals & nature", "🐻"),
        Group::FoodAndDrink => ("Food & drink", "🍔"),
        Group::TravelAndPlaces => ("Travel & places", "✈️"),
        Group::Activities => ("Activities", "⚽"),
        Group::Objects => ("Objects", "💡"),
        Group::Symbols => ("Symbols", "💟"),
        Group::Flags => ("Flags", "🏁"),
    }
}

/// Every category with the emoji `drawable` accepts (the app asks the font).
pub fn sections(mut drawable: impl FnMut(&str) -> bool) -> Vec<Section> {
    Group::iter()
        .map(|g| {
            let (label, tab) = label(g);
            let list = g.emojis().filter(|e| single(e.as_str()) && drawable(e.as_str())).collect();
            Section { label, tab, list }
        })
        .filter(|s| !s.list.is_empty())
        .collect()
}

/// How well `q` (already lowercase, trimmed) matches an emoji: lower is better, `None` is no
/// match. Every word of the query has to match the start of a word in the name or a
/// shortcode, so "red he" finds the red heart.
pub fn rank(q: &str, name: &str, shortcodes: &[&str]) -> Option<u8> {
    if q.is_empty() {
        return Some(0);
    }
    let name = name.to_lowercase();
    if shortcodes.iter().any(|s| *s == q) || name == q {
        return Some(0);
    }
    if shortcodes.iter().any(|s| s.starts_with(q)) || name.starts_with(q) {
        return Some(1);
    }
    let words: Vec<&str> = name.split([' ', '-', ':', ',']).chain(shortcodes.iter().flat_map(|s| s.split('_'))).filter(|w| !w.is_empty()).collect();
    let all = q.split_whitespace().all(|qw| words.iter().any(|w| w.starts_with(qw)));
    if all {
        return Some(2);
    }
    (q.len() >= 3 && (name.contains(q) || shortcodes.iter().any(|s| s.contains(q)))).then_some(3)
}

/// The emoji of `sections` that match the query, best first (at most `max`). Among equally
/// good matches the closest wins: ":hea" is the heart before the heart eyes.
pub fn search(sections: &[Section], q: &str, max: usize) -> Vec<&'static Emoji> {
    let q = q.trim().to_lowercase();
    let mut hits: Vec<(u8, usize, usize, &'static Emoji)> = sections
        .iter()
        .flat_map(|s| s.list.iter())
        .enumerate()
        .filter_map(|(i, e)| {
            let codes: Vec<&str> = e.shortcodes().collect();
            let r = rank(&q, e.name(), &codes)?;
            let name = e.name().to_lowercase();
            let starts = codes.iter().copied().chain(std::iter::once(name.as_str())).filter(|s| s.starts_with(&q)).map(str::len);
            Some((r, starts.min().unwrap_or(name.len() + 100), i, *e))
        })
        .collect();
    hits.sort_by_key(|(r, close, i, _)| (*r, *close, *i));
    hits.into_iter().take(max).map(|(.., e)| e).collect()
}

/// The ":name" being typed at the end of `draft`, for emoji suggestions: at least two letters
/// after a colon that starts a word, like WhatsApp Desktop.
pub fn typed_code(draft: &str) -> Option<&str> {
    let tail = draft.rsplit(char::is_whitespace).next()?;
    let q = tail.strip_prefix(':')?;
    let ok = q.chars().count() >= 2 && q.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == '+');
    ok.then_some(q)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_single_characters() {
        assert!(single("😀"));
        assert!(single("❤️"));
        assert!(!single("👍🏽"));
        assert!(!single("🇮🇱"));
        assert!(!single("👨‍👩‍👧"));
        assert!(!single(""));
        let all = sections(|_| true);
        assert!(all.iter().map(|s| s.list.len()).sum::<usize>() > 1000);
        assert!(all.iter().all(|s| s.list.iter().all(|e| single(e.as_str()))));
        assert_eq!(all[0].list[0].as_str(), "😀");
    }

    #[test]
    fn finds_by_name_and_shortcode() {
        let all = sections(|_| true);
        let first = |q: &str| search(&all, q, 5).first().map(|e| e.as_str().to_string());
        assert_eq!(first("heart").as_deref(), Some("❤️"));
        assert_eq!(first("joy").as_deref(), Some("😂"));
        assert_eq!(first("thumbs").as_deref(), Some("👍"));
        assert_eq!(first("hea").as_deref(), Some("❤️"));
        assert_eq!(first("smile").as_deref(), Some("😄"));
        assert!(search(&all, "red he", 20).iter().any(|e| e.as_str() == "❤️"));
        assert!(search(&all, "zzzz", 5).is_empty());
        assert_eq!(rank("", "anything", &[]), Some(0));
    }

    #[test]
    fn colon_codes() {
        assert_eq!(typed_code("hi :hea"), Some("hea"));
        assert_eq!(typed_code(":+1"), Some("+1"));
        assert_eq!(typed_code("hi :h"), None);
        assert_eq!(typed_code("10:30"), None);
        assert_eq!(typed_code("hi :hea "), None);
        assert_eq!(typed_code("see: this"), None);
    }
}
