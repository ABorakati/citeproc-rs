// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! Strict classical Roman numeral formatting and parsing (range `1..=3999`).

use roman_numerals_rs::RomanNumeral;

/// Format a positive integer as a lowercase Roman numeral (`1..=3999`).
///
/// Returns `None` for `0` or values greater than `3999`.
pub fn to_roman_lower(n: u32) -> Option<String> {
    let roman = RomanNumeral::try_from(n).ok()?;
    Some(roman.to_lowercase())
}

/// Format a positive integer as an uppercase Roman numeral (`1..=3999`).
///
/// Returns `None` for `0` or values greater than `3999`.
pub fn to_roman_upper(n: u32) -> Option<String> {
    let roman = RomanNumeral::try_from(n).ok()?;
    Some(roman.to_uppercase())
}

/// Parse a strictly well-formed classical Roman numeral (`1..=3999`).
///
/// Requires uniform case (either all-uppercase like `"MCMXCIX"` or
/// all-lowercase like `"xlii"`) and canonical subtractive form. Rejects empty
/// strings, whitespace, mixed case (e.g. `"Mix"`, `"iV"`), non-canonical forms
/// (e.g. `"IIII"`, `"VV"`, `"IC"`), and ordinary words (e.g. `"DIM"`, `"MID"`,
/// `"CIVIL"`, `"VIVID"`).
pub fn parse_roman(s: &str) -> Option<u32> {
    if s.is_empty() {
        return None;
    }
    let roman: RomanNumeral = s.parse().ok()?;
    let val = u32::from(roman.as_u16());
    if !(1..=3999).contains(&val) {
        return None;
    }
    if roman.to_uppercase() == s || roman.to_lowercase() == s {
        Some(val)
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
