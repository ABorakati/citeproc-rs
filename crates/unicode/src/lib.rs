// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! Pure-Rust Unicode utilities for `citeproc-rs`:
//! - [`collation`]: Locale-aware UCA collation (ICU4X 2.x) and BCE/CE year sort-key encoding
//! - [`casemap`]: Locale-aware case mapping and `citeproc-js` v2.4.63 CSL text-case transformations
//! - [`roman`]: Strict Roman numeral formatting and parsing
//! - [`romanesque`]: Zero-regex Romanesque script predicates matching `citeproc-js`

pub mod casemap;
pub mod collation;
pub mod roman;
pub mod romanesque;

pub use casemap::{
    is_english_locale, to_lowercase, to_titlecase, to_uppercase, transform_chunks, transform_str,
    CaseChunk, StopWords, TextCaseMode, TextCaseOptions, DEFAULT_STOP_WORDS,
};
pub use collation::{
    encode_sort_year, CollationOptions, CollationSortKey, CollationStrength, LocaleCollator,
};
pub use roman::{parse_roman, to_roman_lower, to_roman_upper};
pub use romanesque::{
    ends_with_romanesque, has_romanesque_char, is_caseless_romanesque_initial,
    is_name_initial_start, is_romanesque_char, is_romanesque_core, starts_with_romanesque,
};

/// Returns `true` iff `c` belongs to the Unicode `General_Category=Punctuation` (`P`) group.
#[inline]
pub fn is_punctuation(c: char) -> bool {
    if c.is_ascii() {
        return matches!(
            c as u8,
            b'!' | b'"'
                | b'#'
                | b'%'
                | b'&'
                | b'\''
                | b'('
                | b')'
                | b'*'
                | b','
                | b'-'
                | b'.'
                | b'/'
                | b':'
                | b';'
                | b'?'
                | b'@'
                | b'['
                | b'\\'
                | b']'
                | b'_'
                | b'{'
                | b'}'
        );
    }
    icu_properties::props::GeneralCategoryGroup::Punctuation.contains(
        icu_properties::CodePointMapData::<icu_properties::props::GeneralCategory>::new().get(c),
    )
}

/// Returns `true` iff `s` contains at most one UAX #29 word segment.
#[inline]
pub fn has_at_most_one_word(s: &str) -> bool {
    use unicode_segmentation::UnicodeSegmentation;
    s.unicode_words().nth(1).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_and_unicode_punctuation_classification() {
        let punc_map =
            icu_properties::CodePointMapData::<icu_properties::props::GeneralCategory>::new();
        for code in 0u8..=127 {
            let c = code as char;
            let expected = icu_properties::props::GeneralCategoryGroup::Punctuation
                .contains(punc_map.get(c));
            assert_eq!(is_punctuation(c), expected, "ASCII {:?}", c);
        }
        assert!(is_punctuation('\u{2019}'));
        assert!(is_punctuation('\u{2014}'));
        assert!(!is_punctuation('$'));
        assert!(!is_punctuation('a'));
    }

    #[test]
    fn uax29_single_word_detection() {
        assert!(has_at_most_one_word(""));
        assert!(has_at_most_one_word("..."));
        assert!(has_at_most_one_word("Ed."));
        assert!(has_at_most_one_word("U.S."));
        assert!(has_at_most_one_word("p."));
        assert!(!has_at_most_one_word("two words"));
        assert!(!has_at_most_one_word("foo bar."));
    }
}
