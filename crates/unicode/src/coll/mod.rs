//! Collation: ICU4X's algorithm over the tables of `tables.rs`.

mod char16trie;
mod comparison;
pub(crate) mod data;
mod elements;

pub(crate) use comparison::{CaseFirst, Collator};

use crate::locale::{fallback, DataLocale, Locale};
use crate::tables::{
    DIACRITICS, DIACRITICS_IDS, METADATA, METADATA_IDS, REORDERINGS, REORDERING_IDS,
    ROOT_DIACRITICS, TAILORINGS, TAILORING_IDS,
};
use crate::CollationStrength;

const TAILORED_MASK: u32 = 1 << 3;
const TAILORED_DIACRITICS_MASK: u32 = 1 << 4;
const REORDERING_MASK: u32 = 1 << 5;
const LITHUANIAN_DOT_ABOVE_MASK: u32 = 1 << 6;
const BACKWARD_SECOND_LEVEL_MASK: u32 = 1 << 7;
const CASE_FIRST_MASK: u32 = 1 << 9;
const UPPER_FIRST_MASK: u32 = 1 << 10;

/// The `-u-co-` values that ICU4X knows. It ignores any other.
const COLLATION_TYPES: &[&str] = &[
    "compat", "dict", "ducet", "emoji", "eor", "phonebk", "phonetic", "pinyin", "search",
    "searchjl", "standard", "stroke", "trad", "unihan", "zhuyin",
];

/// The index that `ids` gives `locale` and the collation type, or the first
/// locale of its fallback chain that has one.
fn lookup(ids: &[(&str, &str, u16)], locale: &DataLocale, collation: &str) -> Option<usize> {
    fallback(locale, |locale| {
        let text = locale.to_text();
        let at = ids
            .binary_search_by(|id| id.0.cmp(&text).then_with(|| id.1.cmp(collation)))
            .ok()?;
        Some(ids[at].2 as usize)
    })
}

/// The collator for `locale`, or `None` if its data is incomplete.
pub(crate) fn collator(
    locale: &Locale,
    strength: CollationStrength,
    shifted: bool,
    numeric: bool,
) -> Option<Collator> {
    let collation = locale
        .collation
        .as_deref()
        .filter(|c| COLLATION_TYPES.contains(c))
        .unwrap_or("");
    // A table without this collation type gives its default one.
    let find = |ids: &[(&str, &str, u16)]| {
        lookup(ids, &locale.id, collation).or_else(|| lookup(ids, &locale.id, ""))
    };
    let metadata = METADATA[find(&METADATA_IDS)?];
    let tailoring = if metadata & TAILORED_MASK != 0 {
        &TAILORINGS[find(&TAILORING_IDS)?]
    } else {
        &crate::tables::ROOT
    };
    let reordering = if metadata & REORDERING_MASK != 0 {
        Some(&REORDERINGS[find(&REORDERING_IDS)?])
    } else {
        None
    };
    let diacritics = if metadata & TAILORED_DIACRITICS_MASK != 0 {
        DIACRITICS[lookup(&DIACRITICS_IDS, &locale.id, collation)?]
    } else {
        ROOT_DIACRITICS
    };
    let case_first = match locale.case_first.as_deref() {
        Some("upper") => CaseFirst::Upper,
        Some("lower") => CaseFirst::Lower,
        Some("false") => CaseFirst::Off,
        _ if metadata & CASE_FIRST_MASK == 0 => CaseFirst::Off,
        _ if metadata & UPPER_FIRST_MASK != 0 => CaseFirst::Upper,
        _ => CaseFirst::Lower,
    };
    Some(Collator {
        tailoring,
        diacritics,
        reordering,
        strength,
        shifted,
        case_first,
        backward_second: metadata & BACKWARD_SECOND_LEVEL_MASK != 0,
        numeric,
        lithuanian_dot_above: metadata & LITHUANIAN_DOT_ABOVE_MASK != 0,
    })
}
