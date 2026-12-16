//! Unicode superscript characters, handled the way citeproc-js handles them.
//!
//! citeproc-js leaves field text as it is and converts superscript characters only when it writes
//! the output (`text_escape` with `CSL.SUPERSCRIPTS_REGEXP`): in HTML each character becomes its own
//! `<sup>` element, in RTF a `\super` group, and plain text keeps the character. Subscript
//! characters (`H₂O`) are never converted. This covers terms and affixes too (French ordinals `ᵉ`).

#[cfg(all(test, not(miri)))]
use crate::unicode::sup_sub::lookup_decomposition;

/// If citeproc-js writes `c` as a superscript, the text it puts inside the superscript
/// (`'ʳ'` gives `"r"`, `'™'` gives `"TM"`).
#[inline]
#[allow(dead_code)]
pub fn citeproc_js_superscript(c: char) -> Option<&'static str> {
    crate::simd::citeproc_js_superscript(c)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn superscripts_match_citeproc_js() {
        assert_eq!(citeproc_js_superscript('ʳ'), Some("r"));
        assert_eq!(citeproc_js_superscript('ᵉ'), Some("e"));
        assert_eq!(citeproc_js_superscript('²'), Some("2"));
        assert_eq!(citeproc_js_superscript('™'), Some("TM"));
        assert_eq!(citeproc_js_superscript('₂'), None);
        assert_eq!(citeproc_js_superscript('ᶜ'), None);
        assert_eq!(citeproc_js_superscript('a'), None);
        let count: u32 = CITEPROC_JS_SUPERSCRIPTS
            .iter()
            .map(|&(a, b)| b as u32 - a as u32 + 1)
            .sum();
        assert_eq!(count, 104);
    }

    #[cfg(not(miri))]
    #[test]
    fn superscript_bitmap_exhaustive_parity() {
        let ref_superscript = |c: char| -> Option<&'static str> {
            if (c as u32) < 0xAA {
                return None;
            }
            CITEPROC_JS_SUPERSCRIPTS
                .iter()
                .any(|&(from, upto)| c >= from && c <= upto)
                .then(|| lookup_decomposition(c))
        };
        let mut matched = 0u32;
        for c in '\0'..=char::MAX {
            let got = citeproc_js_superscript(c);
            let want = ref_superscript(c);
            assert_eq!(got, want, "mismatch at U+{:04X}", c as u32);
            if got.is_some() {
                matched += 1;
            }
        }
        assert_eq!(matched, 104);
    }
}
