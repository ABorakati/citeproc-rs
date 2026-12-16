//! Unicode superscript characters, handled the way citeproc-js handles them.
//!
//! citeproc-js leaves field text as it is and converts superscript characters only when it writes
//! the output (`text_escape` with `CSL.SUPERSCRIPTS_REGEXP`): in HTML each character becomes its own
//! `<sup>` element, in RTF a `\super` group, and plain text keeps the character. Subscript
//! characters (`H₂O`) are never converted. This covers terms and affixes too (French ordinals `ᵉ`).

use crate::unicode::sup_sub::lookup_decomposition;

/// The characters in citeproc-js's `CSL.SUPERSCRIPTS` table, as inclusive ranges.
const CITEPROC_JS_SUPERSCRIPTS: &[(char, char)] = &[
    ('\u{AA}', '\u{AA}'),
    ('\u{B2}', '\u{B3}'),
    ('\u{B9}', '\u{BA}'),
    ('\u{2B0}', '\u{2B8}'),
    ('\u{2C0}', '\u{2C1}'),
    ('\u{2E0}', '\u{2E4}'),
    ('\u{6E5}', '\u{6E6}'),
    ('\u{1D2C}', '\u{1D2E}'),
    ('\u{1D30}', '\u{1D3A}'),
    ('\u{1D3C}', '\u{1D4D}'),
    ('\u{1D4F}', '\u{1D61}'),
    ('\u{2070}', '\u{2071}'),
    ('\u{2074}', '\u{207F}'),
    ('\u{2120}', '\u{2120}'),
    ('\u{2122}', '\u{2122}'),
    ('\u{3192}', '\u{319F}'),
];

const MAX_SUPERSCRIPT_CP: u32 = 0x319F;
const PAGE_COUNT: usize = (MAX_SUPERSCRIPT_CP as usize >> 8) + 1;

const fn build_superscript_bitset() -> ([u8; PAGE_COUNT], [[u64; 4]; 8]) {
    let mut slots = [0u8; PAGE_COUNT];
    let mut pages = [[0u64; 4]; 8];
    let mut next_slot: u8 = 1;

    let mut i = 0;
    while i < CITEPROC_JS_SUPERSCRIPTS.len() {
        let (from, upto) = CITEPROC_JS_SUPERSCRIPTS[i];
        let mut cp = from as u32;
        let end = upto as u32;
        while cp <= end {
            let page = (cp >> 8) as usize;
            let low = (cp & 0xFF) as usize;
            let mut slot = slots[page];
            if slot == 0 {
                slot = next_slot;
                slots[page] = slot;
                next_slot += 1;
            }
            pages[slot as usize][low >> 6] |= 1u64 << (low & 63);
            cp += 1;
        }
        i += 1;
    }
    (slots, pages)
}

const SUPERSCRIPT_TABLES: ([u8; 50], [[u64; 4]; 8]) = build_superscript_bitset();
const SUPERSCRIPT_PAGE_SLOT: [u8; 50] = SUPERSCRIPT_TABLES.0;
const SUPERSCRIPT_PAGES: [[u64; 4]; 8] = SUPERSCRIPT_TABLES.1;

/// If citeproc-js writes `c` as a superscript, the text it puts inside the superscript
/// (`'ʳ'` gives `"r"`, `'™'` gives `"TM"`).
#[inline]
pub fn citeproc_js_superscript(c: char) -> Option<&'static str> {
    let cp = c as u32;
    if cp < 0xAA || cp > MAX_SUPERSCRIPT_CP {
        return None;
    }
    let page = (cp >> 8) as usize;
    let slot = SUPERSCRIPT_PAGE_SLOT[page];
    if slot == 0 {
        return None;
    }
    let low = (cp & 0xFF) as usize;
    let is_sup = ((SUPERSCRIPT_PAGES[slot as usize][low >> 6] >> (low & 63)) & 1) != 0;
    if is_sup {
        Some(lookup_decomposition(c))
    } else {
        None
    }
}

#[test]
fn superscripts_match_citeproc_js() {
    assert_eq!(citeproc_js_superscript('ʳ'), Some("r"));
    assert_eq!(citeproc_js_superscript('ᵉ'), Some("e"));
    assert_eq!(citeproc_js_superscript('²'), Some("2"));
    assert_eq!(citeproc_js_superscript('™'), Some("TM"));
    // Not in citeproc-js's table: subscripts and the newer superscript letters.
    assert_eq!(citeproc_js_superscript('₂'), None);
    assert_eq!(citeproc_js_superscript('ᶜ'), None);
    assert_eq!(citeproc_js_superscript('a'), None);
    let count: u32 = CITEPROC_JS_SUPERSCRIPTS
        .iter()
        .map(|&(a, b)| b as u32 - a as u32 + 1)
        .sum();
    assert_eq!(count, 104);

    // Exhaustive equivalence over all Unicode scalar values.
    for cp in 0..=0x10FFFFu32 {
        if let Some(c) = char::from_u32(cp) {
            let expected = CITEPROC_JS_SUPERSCRIPTS
                .iter()
                .any(|&(from, upto)| c >= from && c <= upto)
                .then(|| lookup_decomposition(c));
            assert_eq!(citeproc_js_superscript(c), expected, "U+{:04X}", cp);
        }
    }
}

