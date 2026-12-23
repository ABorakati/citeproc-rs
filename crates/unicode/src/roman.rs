// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! Strict classical Roman numeral formatting and parsing (range `1..=3999`).

const NUMERALS: [(u32, &str, &str); 13] = [
    (1000, "M", "m"),
    (900, "CM", "cm"),
    (500, "D", "d"),
    (400, "CD", "cd"),
    (100, "C", "c"),
    (90, "XC", "xc"),
    (50, "L", "l"),
    (40, "XL", "xl"),
    (10, "X", "x"),
    (9, "IX", "ix"),
    (5, "V", "v"),
    (4, "IV", "iv"),
    (1, "I", "i"),
];

fn format(mut n: u32, upper: bool) -> Option<String> {
    if !(1..=3999).contains(&n) {
        return None;
    }
    let mut out = String::new();
    for &(value, capitals, small) in &NUMERALS {
        while n >= value {
            n -= value;
            out.push_str(if upper { capitals } else { small });
        }
    }
    Some(out)
}

/// Format a positive integer as a lowercase Roman numeral (`1..=3999`).
///
/// Returns `None` for `0` or values greater than `3999`.
pub fn to_roman_lower(n: u32) -> Option<String> {
    format(n, false)
}

/// Format a positive integer as an uppercase Roman numeral (`1..=3999`).
///
/// Returns `None` for `0` or values greater than `3999`.
pub fn to_roman_upper(n: u32) -> Option<String> {
    format(n, true)
}

/// Parse a strictly well-formed classical Roman numeral (`1..=3999`).
///
/// Requires uniform case (either all-uppercase like `"MCMXCIX"` or
/// all-lowercase like `"xlii"`) and canonical subtractive form. Rejects empty
/// strings, whitespace, mixed case (e.g. `"Mix"`, `"iV"`), non-canonical forms
/// (e.g. `"IIII"`, `"VV"`, `"IC"`), and ordinary words (e.g. `"DIM"`, `"MID"`,
/// `"CIVIL"`, `"VIVID"`).
pub fn parse_roman(s: &str) -> Option<u32> {
    // The longest numeral, MMMDCCCLXXXVIII, has 15 letters.
    if s.is_empty() || s.len() > 15 {
        return None;
    }
    let upper = s.as_bytes()[0].is_ascii_uppercase();
    let folded = s.to_ascii_uppercase();
    let mut rest = folded.as_str();
    let mut value = 0;
    for &(numeral, capitals, _) in &NUMERALS {
        while let Some(tail) = rest.strip_prefix(capitals) {
            value += numeral;
            rest = tail;
        }
    }
    // Only the canonical spelling of the value, in one case, is accepted.
    if rest.is_empty() && format(value, upper).as_deref() == Some(s) {
        Some(value)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_known_values() {
        assert_eq!(to_roman_lower(0), None);
        assert_eq!(to_roman_upper(0), None);
        assert_eq!(to_roman_lower(4000), None);
        assert_eq!(to_roman_upper(4000), None);
        assert_eq!(to_roman_lower(u32::MAX), None);

        let cases = [
            (1, "i", "I"),
            (4, "iv", "IV"),
            (9, "ix", "IX"),
            (14, "xiv", "XIV"),
            (23, "xxiii", "XXIII"),
            (42, "xlii", "XLII"),
            (99, "xcix", "XCIX"),
            (400, "cd", "CD"),
            (944, "cmxliv", "CMXLIV"),
            (1999, "mcmxcix", "MCMXCIX"),
            (2026, "mmxxvi", "MMXXVI"),
            (3999, "mmmcmxcix", "MMMCMXCIX"),
        ];

        for (n, lower, upper) in cases {
            assert_eq!(to_roman_lower(n).as_deref(), Some(lower));
            assert_eq!(to_roman_upper(n).as_deref(), Some(upper));
            assert_eq!(parse_roman(lower), Some(n));
            assert_eq!(parse_roman(upper), Some(n));
        }
    }

    #[test]
    fn full_range_round_trip() {
        for n in 1..=3999 {
            let lower = to_roman_lower(n).expect("valid lower");
            let upper = to_roman_upper(n).expect("valid upper");
            assert_eq!(parse_roman(&lower), Some(n));
            assert_eq!(parse_roman(&upper), Some(n));
        }
    }

    #[test]
    fn reject_invalid_and_ordinary_words() {
        let invalid = [
            "",
            " ",
            " IV",
            "IV ",
            "0",
            "42",
            "IIII",
            "iiii",
            "VV",
            "LL",
            "DD",
            "MMMM",
            "IIV",
            "IC",
            "IL",
            "XM",
            "VX",
            "CLL",
            "MCMC",
            "iV",
            "Iv",
            "Xi",
            "Mix",
            "Div",
            "DIM",
            "dim",
            "MID",
            "mid",
            "LID",
            "CIVIL",
            "civil",
            "VIVID",
            "vivid",
            "MIMIC",
            "Spam!",
            "hello",
        ];
        for s in invalid {
            assert_eq!(parse_roman(s), None, "expected {s:?} to be rejected");
        }
    }
}
