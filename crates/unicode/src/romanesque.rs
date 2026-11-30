// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! Zero-regex Romanesque script predicates matching `citeproc-js` (`load.js:682-687`).
//!
//! `citeproc-js` classifies scripts as "Romanesque" (Western/LTR+RTL alphabetic/abjad/abugida
//! scripts that use spaces between family/given names, given-name initialization, and leaf
//! italic styling) vs "non-Romanesque" (CJK, Devanagari, etc., which concatenate family+given
//! without spaces, do not initialize given names, and suppress leaf `@font-style`).
//!
//! Specifically, `citeproc-js` includes Latin, Cyrillic, Greek, Hebrew (excluding `\u{05d5}`
//! Hebrew Vav, which is the prefixed `"and"` conjunction), Arabic, and Thai, while excluding
//! Devanagari and CJK scripts.

/// Core Romanesque character set matching the negated class of `CSL.ROMANESQUE_NOT_REGEXP`
/// and the character class of `CSL.ALL_ROMANESQUE_REGEXP` in `citeproc-js`:
/// `[a-zA-Z\u0e01-\u0e5b\u00c0-\u017f\u0370-\u03ff\u0400-\u052f\u0590-\u05d4\u05d6-\u05ff\u1f00-\u1fff\u0600-\u06ff\u200c\u200d\u200e\u0218\u0219\u021a\u021b\u202a-\u202e]`.
#[inline]
pub const fn is_romanesque_core(c: char) -> bool {
    matches!(
        c,
        'a'..='z'
            | 'A'..='Z'
            | '\u{00c0}'..='\u{017f}' // Latin-1 Supplement letters + Latin Extended-A
            | '\u{0218}'..='\u{021b}' // Romanian Ș, ș, Ț, ț
            | '\u{0370}'..='\u{03ff}' // Greek and Coptic
            | '\u{0400}'..='\u{052f}' // Cyrillic + Cyrillic Supplement
            | '\u{0590}'..='\u{05d4}' // Hebrew (up to He; excludes U+05D5 Vav)
            | '\u{05d6}'..='\u{05ff}' // Hebrew (Zayin onwards)
            | '\u{0600}'..='\u{06ff}' // Arabic (letters, marks, digits)
            | '\u{0e01}'..='\u{0e5b}' // Thai (consonants, vowels, tone marks, digits)
            | '\u{1f00}'..='\u{1fff}' // Greek Extended
            | '\u{200c}'..='\u{200e}' // ZWNJ, ZWJ, LRM
            | '\u{202a}'..='\u{202e}' // Bidi embedding/override controls
    )
}

/// Match a single character against `CSL.ROMANESQUE_REGEXP`:
/// `[-0-9a-zA-Z\u0e01-\u0e5b\u00c0-\u017f\u0370-\u03ff\u0400-\u052f\u0590-\u05d4\u05d6-\u05ff\u1f00-\u1fff\u0600-\u06ff\u200c\u200d\u200e\u0218\u0219\u021a\u021b\u202a-\u202e]`.
#[inline]
pub const fn is_romanesque_char(c: char) -> bool {
    is_romanesque_core(c) || matches!(c, '-' | '0'..='9')
}

/// Match `s.match(CSL.ROMANESQUE_REGEXP)` in `citeproc-js`.
///
/// Used by `citeproc-js` for both:
/// - Name Romanesque detection (`CSL.NameOutput.prototype._isRomanesque`)
/// - Leaf `@font-style` suppression (`queue.js:297-301`)
#[inline]
pub fn has_romanesque_char(s: &str) -> bool {
    s.chars().any(is_romanesque_char)
}

/// Match `CSL.STARTSWITH_ROMANESQUE_REGEXP` in `citeproc-js`:
/// `/^[&a-zA-Z\u0e01-\u0e5b\u00c0-\u017f\u0370-\u03ff\u0400-\u052f\u0590-\u05d4\u05d6-\u05ff\u1f00-\u1fff\u0600-\u06ff\u200c\u200d\u200e\u0218\u0219\u021a\u021b\u202a-\u202e]/`.
///
/// Note: `\u{05d5}` (Hebrew Vav) and ASCII whitespace/punctuation (other than `&`) are excluded.
#[inline]
pub fn starts_with_romanesque(s: &str) -> bool {
    s.chars()
        .next()
        .is_some_and(|c| c == '&' || is_romanesque_core(c))
}

/// Match `CSL.ENDSWITH_ROMANESQUE_REGEXP` in `citeproc-js`:
/// `/[.;:&a-zA-Z\u0e01-\u0e5b\u00c0-\u017f\u0370-\u03ff\u0400-\u052f\u0590-\u05d4\u05d6-\u05ff\u1f00-\u1fff\u0600-\u06ff\u200c\u200d\u200e\u0218\u0219\u021a\u021b\u202a-\u202e]$/`.
#[inline]
pub fn ends_with_romanesque(s: &str) -> bool {
    s.chars()
        .next_back()
        .is_some_and(|c| matches!(c, '.' | ';' | ':' | '&') || is_romanesque_core(c))
}

/// Caseless Romanesque script characters included in group 1 of `CSL.NAME_INITIAL_REGEXP`
/// in `citeproc-js`: Hebrew (excluding `\u{05d5}` Vav), Arabic, and Thai.
///
/// Unlike cased scripts (Latin, Cyrillic, Greek), these scripts have `char::is_uppercase() == false`,
/// yet `citeproc-js` initializes their given names because `c === c.toUpperCase()` holds and their
/// Unicode blocks are listed in `CSL.NAME_INITIAL_REGEXP`.
#[inline]
pub const fn is_caseless_romanesque_initial(c: char) -> bool {
    matches!(
        c,
        '\u{0590}'..='\u{05d4}'
            | '\u{05d6}'..='\u{05ff}'
            | '\u{0600}'..='\u{06ff}'
            | '\u{0e01}'..='\u{0e5b}'
    )
}

/// Whether `c` can start an initializable given-name token: either a Unicode uppercase letter
/// or a caseless Romanesque script character (Arabic, Hebrew [excluding Vav], Thai).
#[inline]
pub fn is_name_initial_start(c: char) -> bool {
    c.is_uppercase() || is_caseless_romanesque_initial(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn romanesque_scripts_match_citeproc_js() {
        // Latin, Cyrillic, Greek, Arabic, Hebrew, Thai -> Romanesque
        assert!(has_romanesque_char("Smith"));
        assert!(has_romanesque_char("Nguyễn"));
        assert!(has_romanesque_char("Ștefan"));
        assert!(has_romanesque_char("Иванов"));
        assert!(has_romanesque_char("Ράις"));
        assert!(has_romanesque_char("الحسن"));
        assert!(has_romanesque_char("مُحَمَّد"));
        assert!(has_romanesque_char("כהן"));
        assert!(has_romanesque_char("וייס")); // contains yod/samekh after leading vav
        assert!(has_romanesque_char("สุขสม"));
        assert!(has_romanesque_char("COVID-19 パンデミック"));
        assert!(has_romanesque_char("123"));
        assert!(has_romanesque_char("-"));

        // Devanagari, CJK (Han, Hiragana, Katakana, Hangul), standalone Hebrew Vav -> non-Romanesque
        assert!(!has_romanesque_char("शर्मा"));
        assert!(!has_romanesque_char("अमित"));
        assert!(!has_romanesque_char("山田"));
        assert!(!has_romanesque_char("太郎"));
        assert!(!has_romanesque_char("김철수"));
        assert!(!has_romanesque_char("ひらがな"));
        assert!(!has_romanesque_char("カタカナ"));
        assert!(!has_romanesque_char("ו")); // Hebrew Vav U+05D5 excluded
        assert!(!has_romanesque_char(""));
        assert!(!has_romanesque_char("   "));
    }

    #[test]
    fn starts_with_and_name_initial_start() {
        assert!(starts_with_romanesque("&"));
        assert!(starts_with_romanesque("and"));
        assert!(starts_with_romanesque("وآخرون")); // Arabic waw U+0648 IS Romanesque
        assert!(starts_with_romanesque("דוד"));
        assert!(starts_with_romanesque("สมชาย"));
        assert!(!starts_with_romanesque("ו\u{2008}")); // Hebrew vav U+05D5 excluded
        assert!(!starts_with_romanesque(" و")); // leading space excluded
        assert!(!starts_with_romanesque("व")); // Devanagari excluded
        assert!(!starts_with_romanesque("等")); // CJK excluded

        assert!(is_name_initial_start('A'));
        assert!(is_name_initial_start('É'));
        assert!(is_name_initial_start('И'));
        assert!(is_name_initial_start('Α'));
        assert!(is_name_initial_start('م')); // Arabic
        assert!(is_name_initial_start('أ')); // Arabic
        assert!(is_name_initial_start('ד')); // Hebrew
        assert!(is_name_initial_start('ส')); // Thai
        assert!(is_name_initial_start('เ')); // Thai leading vowel U+0E40
        assert!(!is_name_initial_start('a'));
        assert!(!is_name_initial_start('é'));
        assert!(!is_name_initial_start('ו')); // Hebrew Vav U+05D5
        assert!(!is_name_initial_start('अ')); // Devanagari
        assert!(!is_name_initial_start('太')); // CJK
        assert!(!is_name_initial_start('철')); // Hangul
    }
}
