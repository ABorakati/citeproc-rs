#[allow(clippy::all)]
#[rustfmt::skip]
pub(crate) mod sup_sub;

mod trie_set;

#[allow(clippy::all)]
#[rustfmt::skip]
#[allow(dead_code)]
mod latin_cyrillic;
use self::latin_cyrillic::{ARABIC, COMMON, CYRILLIC, GREEK, LATIN};

pub fn char_is_latin_cyrillic(c: char) -> bool {
    LATIN.contains_char(c)
        || COMMON.contains_char(c)
        || CYRILLIC.contains_char(c)
        || GREEK.contains_char(c)
        || ARABIC.contains_char(c)
        // Match citeproc-js `CSL.ROMANESQUE_REGEXP` (includes Hebrew [excluding U+05D5 Vav],
        // Arabic marks/letters, Thai, Romanian Ș/Ț, and bidi controls, while excluding
        // Devanagari and CJK).
        || citeproc_unicode::is_romanesque_char(c)
}

pub fn is_latin_cyrillic(s: &str) -> bool {
    s.chars().all(|c| char_is_latin_cyrillic(c))
}

#[test]
fn test_is_latin_cyrillic() {
    assert!(is_latin_cyrillic(" @")); // Common only
    assert!(is_latin_cyrillic("ÀÖ hello world")); // Latin only
    assert!(is_latin_cyrillic("'҇ԯ")); // Cyrillic only
    assert!(is_latin_cyrillic("ÀÖ '҇ԯ@ ")); // Latin and Cyrillic and Common

    // Extras that should be Romanesque
    assert!(is_latin_cyrillic("ἀἕἘ")); // Greek
    assert!(is_latin_cyrillic("Άγρας")); // Greek
    assert!(is_latin_cyrillic("وآخرون")); // Arabic
    assert!(is_latin_cyrillic("مُحَمَّد")); // Arabic with combining marks (harakat)
    assert!(is_latin_cyrillic("כהן")); // Hebrew
    assert!(is_latin_cyrillic("สุขสม")); // Thai

    // Non-Romanesque
    assert!(!is_latin_cyrillic("शर्मा")); // Devanagari
    assert!(!is_latin_cyrillic("⺙⺛⻳")); // Han
    assert!(!is_latin_cyrillic("⺙.⺛⻳")); // Han with common
    assert!(!is_latin_cyrillic("휴전 상태를 유지해야 한다")); // Hangeul with common
}
