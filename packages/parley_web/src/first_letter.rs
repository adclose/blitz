//! The text that `::first-letter` applies to

use std::ops::Range;

use icu_properties::CodePointMapData;
use icu_properties::props::GeneralCategory;
use icu_segmenter::GraphemeClusterSegmenter;

fn category(c: char) -> GeneralCategory {
    CodePointMapData::<GeneralCategory>::new().get(c)
}

fn is_punctuation(c: char) -> bool {
    use GeneralCategory::*;

    matches!(
        category(c),
        ConnectorPunctuation
            | DashPunctuation
            | OpenPunctuation
            | ClosePunctuation
            | InitialPunctuation
            | FinalPunctuation
            | OtherPunctuation
    )
}

/// Opening punctuation and dashes after a letter belong to what follows.
fn is_punctuation_after_letter(c: char) -> bool {
    use GeneralCategory::*;

    is_punctuation(c) && !matches!(category(c), OpenPunctuation | DashPunctuation)
}

fn is_space(c: char) -> bool {
    let is_ideographic = c == '\u{3000}';
    (category(c) == GeneralCategory::SpaceSeparator && !is_ideographic) || c.is_ascii_whitespace()
}

/// The length of the punctuation at the start of `text`, with spaces between it
fn punctuation_len(
    text: &str,
    is_punctuation: impl Fn(char) -> bool,
    is_space: impl Fn(char) -> bool,
) -> usize {
    let mut len = 0;
    for (index, c) in text.char_indices() {
        if is_punctuation(c) {
            len = index + c.len_utf8();
        } else if !is_space(c) {
            break;
        }
    }
    len
}

/// The byte range of the first letter in `text`, with the punctuation around it. See
/// <https://drafts.csswg.org/css-pseudo-4/#first-letter-pattern>.
pub fn first_letter(text: &str) -> Option<Range<usize>> {
    let start = text.len()
        - text
            .trim_start_matches(|c: char| c.is_ascii_whitespace())
            .len();
    let text = &text[start..];
    if text.starts_with(is_space) {
        return None;
    }
    let punctuation = punctuation_len(text, is_punctuation, is_space);
    let rest = text[punctuation..].trim_start_matches(is_space);
    if rest.is_empty() {
        return (punctuation > 0).then_some(start..start + punctuation);
    }
    let mut boundaries = GraphemeClusterSegmenter::new().segment_str(rest);
    let letter = boundaries.nth(1).unwrap_or(rest.len());
    let is_wide_space = |c| is_space(c) && !c.is_ascii_whitespace() && c != '\u{a0}';
    let after = punctuation_len(&rest[letter..], is_punctuation_after_letter, is_wide_space);
    let end = text.len() - rest.len() + letter + after;
    Some(start..start + end)
}

#[cfg(test)]
mod tests {
    use super::first_letter;

    #[test]
    fn letters_have_the_punctuation_around_them() {
        let letter = |text: &'static str| first_letter(text).map(|range| &text[range]);
        assert_eq!(letter("Once"), Some("O"));
        assert_eq!(letter("  \n Once"), Some("O"));
        assert_eq!(letter("\u{201c}Once\u{201d}"), Some("\u{201c}O"));
        assert_eq!(letter("A. B"), Some("A."));
        assert_eq!(letter("e\u{301}t\u{e9}"), Some("e\u{301}"));
        assert_eq!(letter("(\u{ab}1\u{bb}) x"), Some("(\u{ab}1\u{bb})"));
        assert_eq!(letter("+1"), Some("+"));
        assert_eq!(letter("\u{ab} T \u{bb}"), Some("\u{ab} T"));
        assert_eq!(letter("T(x"), Some("T"));
        assert_eq!(letter("T\u{2003}.x"), Some("T\u{2003}."));
        assert_eq!(letter("- "), Some("-"));
        assert_eq!(letter("  "), None);
        assert_eq!(letter("\u{a0}A"), None);
    }
}
