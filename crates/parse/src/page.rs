// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2026 Zinc Contributors

//! Page-range and year-range formatting, ported from `citeproc-js/src/util_page.js`
//! (and `util_number.js` range-mangling rules).
//!
//! Supports all CSL `page-range-format` values (`expanded`, `minimal`, `minimal-two`,
//! `chicago`, `chicago-15`, `chicago-16`), alphanumeric prefixes (`S12-S15`, `A101-A108`,
//! `8n11564-8n1568`), Roman numeral ranges (`xxv-xxviii`), escaped hyphens (`\-`),
//! multi-ranges (`12-15, 20-25`, `142-145 & 235`), locale-specific range delimiters,
//! and year-range collapsing with OSCOLA century-crossing protection.

use std::str::FromStr;

/// CSL `page-range-format` / `year-range-format` options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PageRangeFormat {
    /// Expand abbreviated ranges to full numbers (e.g., `110-5` -> `110–115`, `N110-N5` -> `N110–N115`).
    Expanded,
    /// Omit all repeated leading digits (e.g., `101-108` -> `101–8`, `321-325` -> `321–5`).
    Minimal,
    /// Omit repeated leading digits while keeping at least two digits (e.g., `101-108` -> `101–08`).
    MinimalTwo,
    /// Alias for Chicago Manual of Style 15th edition (`Chicago15`), matching CSL 1.0.1 & `citeproc-js`.
    Chicago,
    /// Chicago Manual of Style 15th edition rules.
    Chicago15,
    /// Chicago Manual of Style 16th/17th edition rules.
    Chicago16,
}

impl PageRangeFormat {
    /// Parse a CSL `page-range-format` attribute string.
    pub fn from_csl_str(s: &str) -> Option<Self> {
        match s.trim() {
            "expanded" => Some(Self::Expanded),
            "minimal" => Some(Self::Minimal),
            "minimal-two" => Some(Self::MinimalTwo),
            "chicago" => Some(Self::Chicago),
            "chicago-15" => Some(Self::Chicago15),
            "chicago-16" => Some(Self::Chicago16),
            _ => None,
        }
    }
}

impl FromStr for PageRangeFormat {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_csl_str(s).ok_or(())
    }
}

/// Parsed alphanumeric page atom matching `citeproc-js`:
/// `([0-9]*[a-zA-Z]+0*)?([0-9]+[a-z]*)`
#[derive(Debug, Clone, PartialEq, Eq)]
struct PageAtom<'a> {
    prefix: &'a str,
    digits: &'a str,
    suffix: &'a str,
}

impl<'a> PageAtom<'a> {
    /// Parse a single alphanumeric token into `(prefix, digits, suffix)`.
    /// Returns `None` if the token does not match `([0-9]*[a-zA-Z]+0*)?([0-9]+[a-z]*)`.
    fn parse(token: &'a str) -> Option<Self> {
        if token.is_empty() || !token.is_ascii() {
            return None;
        }
        let bytes = token.as_bytes();
        let len = bytes.len();

        // Find optional leading `[0-9]*[a-zA-Z]+0*`.
        let mut i = 0;
        while i < len && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let alpha_start = i;
        while i < len && bytes[i].is_ascii_alphabetic() {
            i += 1;
        }

        let prefix_end = if i > alpha_start {
            // We saw `[0-9]*[a-zA-Z]+`. Consume greedy `0*`, but must leave at least one digit for `[0-9]+`.
            let zero_start = i;
            while i < len && bytes[i] == b'0' {
                i += 1;
            }
            if i < len && bytes[i].is_ascii_digit() {
                i
            } else if i > zero_start {
                // Backtrack one zero so `[0-9]+` matches at least one digit.
                i - 1
            } else {
                // No digits follow the letters: backtrack so the optional prefix is empty
                // and `[0-9]+[a-z]*` can match tokens like `12a`.
                0
            }
        } else {
            // No letters before digits; prefix is empty.
            0
        };

        let prefix = &token[..prefix_end];

        // Now match `[0-9]+`.
        let digits_start = prefix_end;
        let mut j = digits_start;
        while j < len && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if j == digits_start {
            return None;
        }
        let digits = &token[digits_start..j];

        // Now match `[a-z]*` (trailing lowercase letters only, matching citeproc-js).
        let suffix_start = j;
        while j < len && bytes[j].is_ascii_lowercase() {
            j += 1;
        }
        if j != len {
            return None;
        }
        let suffix = &token[suffix_start..];

        Some(PageAtom {
            prefix,
            digits,
            suffix,
        })
    }
}

fn is_roman_numeral_token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes().all(|b| {
            matches!(
                b,
                b'i' | b'v' | b'x' | b'l' | b'c' | b'd' | b'm' | b'I' | b'V' | b'X' | b'L' | b'C'
                    | b'D' | b'M'
            )
        })
}

/// Minimize `end` relative to `begin` keeping at least `min_chars` characters.
/// Exact port of `minimize_internal` in `citeproc-js/src/util_page.js`.
fn minimize_internal(begin: &str, end: &str, min_chars: usize, is_year: bool) -> String {
    let b = begin.as_bytes();
    let e = end.as_bytes();
    if b.len() != e.len() {
        return end.to_string();
    }

    let mut cut = 0usize;
    let total = b.len();
    for i in 0..total {
        let remaining = total - cut;
        if b[i] == e[i] && remaining > min_chars {
            cut += 1;
        } else {
            if min_chars > 0 && is_year && remaining == 3 {
                // OSCOLA 1.3.2: do not drop only the millennium digit for 4-digit year ranges
                // crossing a century (e.g., 1895-1901 stays 1895–1901, not 1895–901).
                return end.to_string();
            }
            break;
        }
    }
    end[cut..].to_string()
}

/// Chicago 15th edition collapsing rule (`chicago` / `chicago-15`).
/// Port of `chicago15` in `citeproc-js/src/util_page.js`, except for a first page of 10000 or
/// more, where citeproc-js keeps `end % 1000` (`10000-20000` gives `10000–0`) and this keeps the
/// digits the two pages do not share (see `docs/citeproc-js-differences.md`).
fn collapse_chicago15(begin: u128, end: u128) -> String {
    if begin > 100 && !begin.is_multiple_of(100) && (begin / 100) == (end / 100) {
        return (end % 100).to_string();
    }
    if begin >= 10_000 {
        let end_str = end.to_string();
        for exp in 3..end_str.len() {
            if let Some(divisor) = 10u128.checked_pow(exp as u32) {
                if (begin / divisor) == (end / divisor) {
                    return (end % divisor).to_string();
                }
            }
        }
    }
    end.to_string()
}

/// Chicago 16th/17th edition collapsing rule (`chicago-16`).
/// Exact port of `chicago16` in `citeproc-js/src/util_page.js`.
fn collapse_chicago16(begin: u128, end: u128) -> String {
    if begin > 100 && !begin.is_multiple_of(100) {
        let end_str = end.to_string();
        for exp in 2..end_str.len() {
            if let Some(divisor) = 10u128.checked_pow(exp as u32) {
                if (begin / divisor) == (end / divisor) {
                    return (end % divisor).to_string();
                }
            }
        }
    }
    end.to_string()
}

/// Format a single matched numeric page pair `(left, right)`.
fn format_page_pair(
    left: &PageAtom<'_>,
    right: &PageAtom<'_>,
    format: Option<PageRangeFormat>,
    range_delimiter: &str,
) -> String {
    // Per CSL spec and citeproc-js `util_number.js:651`, prefixes must match identically
    // (both empty or both equal). Mismatched prefixes are not valid page ranges and retain
    // a plain ASCII hyphen with surrounding spaces collapsed.
    if left.prefix != right.prefix {
        return format!(
            "{}{}{}-{}{}{}",
            left.prefix, left.digits, left.suffix, right.prefix, right.digits, right.suffix
        );
    }

    let left_full_num = format!("{}{}", left.digits, left.suffix);
    let right_raw_num = format!("{}{}", right.digits, right.suffix);

    let begin_val = match left.digits.parse::<u128>() {
        Ok(v) => v,
        Err(_) => {
            return format!(
                "{}{}{}{}{}",
                left.prefix, left_full_num, range_delimiter, right.prefix, right_raw_num
            );
        }
    };
    let raw_end_val = match right.digits.parse::<u128>() {
        Ok(v) => v,
        Err(_) => {
            return format!(
                "{}{}{}{}{}",
                left.prefix, left_full_num, range_delimiter, right.prefix, right_raw_num
            );
        }
    };

    // When no `page-range-format` option is set, citeproc-js does not expand abbreviated
    // ranges (e.g., `110-5` -> `110–5`, per `page_NoOption.txt` and `util_number.js:658`),
    // and does not collapse expanded ranges; it only standardizes the delimiter.
    let Some(fmt) = format else {
        return format!(
            "{}{}{}{}{}",
            left.prefix, left_full_num, range_delimiter, right.prefix, right_raw_num
        );
    };

    // If trailing alpha suffixes are present (e.g., `12a-15b`), do not collapse digits,
    // only standardize the delimiter.
    if !left.suffix.is_empty() || !right.suffix.is_empty() {
        return format!(
            "{}{}{}{}{}",
            left.prefix, left_full_num, range_delimiter, right.prefix, right_raw_num
        );
    }

    // Step 1: Expand abbreviated second number (`util_page.js:59-65`).
    let expanded_end_str = if right.digits.len() < left.digits.len() {
        let prefix_len = left.digits.len() - right.digits.len();
        format!("{}{}", &left.digits[..prefix_len], right.digits)
    } else {
        right.digits.to_string()
    };

    let expanded_end_val = match expanded_end_str.parse::<u128>() {
        Ok(v) => v,
        Err(_) => raw_end_val,
    };

    // Only apply expansion/collapsing if begin < expanded_end (`util_page.js:62`).
    if begin_val >= expanded_end_val {
        return format!(
            "{}{}{}{}{}",
            left.prefix, left.digits, range_delimiter, right.prefix, right.digits
        );
    }

    // Step 2: Apply the requested format.
    match fmt {
        PageRangeFormat::Expanded => {
            // Expanded format retains the prefix on both ends (e.g. `N110–N115`, `S12–S15`).
            format!(
                "{}{}{}{}{}",
                left.prefix, left.digits, range_delimiter, left.prefix, expanded_end_str
            )
        }
        PageRangeFormat::Minimal => {
            // Collapsing formats omit the repeated prefix on the second end (`util_page.js:80`).
            let collapsed = minimize_internal(left.digits, &expanded_end_str, 0, false);
            format!("{}{}{}{}", left.prefix, left.digits, range_delimiter, collapsed)
        }
        PageRangeFormat::MinimalTwo => {
            let collapsed = minimize_internal(left.digits, &expanded_end_str, 2, false);
            format!("{}{}{}{}", left.prefix, left.digits, range_delimiter, collapsed)
        }
        PageRangeFormat::Chicago | PageRangeFormat::Chicago15 => {
            let collapsed = collapse_chicago15(begin_val, expanded_end_val);
            format!("{}{}{}{}", left.prefix, left.digits, range_delimiter, collapsed)
        }
        PageRangeFormat::Chicago16 => {
            let collapsed = collapse_chicago16(begin_val, expanded_end_val);
            format!("{}{}{}{}", left.prefix, left.digits, range_delimiter, collapsed)
        }
    }
}

/// Check if `s` begins with a range delimiter (`-`, `\u{2013}`, or `range_delimiter`).
/// Returns the byte length of the matched delimiter.
fn match_range_delim(s: &str, range_delimiter: &str) -> Option<usize> {
    if !range_delimiter.is_empty()
        && !range_delimiter
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c.is_whitespace())
        && s.starts_with(range_delimiter)
    {
        return Some(range_delimiter.len());
    }
    if s.starts_with('-') {
        return Some(1);
    }
    if s.starts_with('\u{2013}') {
        return Some('\u{2013}'.len_utf8());
    }
    None
}

/// Format a page range string according to CSL `page-range-format` and `range_delimiter`.
///
/// Handles single ranges, comma/semicolon/ampersand multi-ranges (`12-15, 20-25`,
/// `142-145 & 235`), alphanumeric prefixes (`S12-S15`, `A101-A108`, `8n11564-8n1568`),
/// Roman numeral ranges (`xxv-xxviii`), escaped hyphens (`\-`), and arbitrary
/// locale-specific range delimiters (e.g., en-dash `–`, non-breaking hyphen `‑`).
///
/// Never panics on any UTF-8 input.
pub fn format_page_range(
    input: &str,
    format: Option<PageRangeFormat>,
    range_delimiter: &str,
) -> String {
    if input.is_empty() {
        return String::new();
    }

    let mut out = String::with_capacity(input.len() + 8);
    let bytes = input.as_bytes();
    let len = input.len();
    let mut pos = 0usize;

    while pos < len {
        // Handle escaped hyphen `\-`: emit literal `-` and do not treat as range delimiter.
        if bytes[pos] == b'\\' && pos + 1 < len && bytes[pos + 1] == b'-' {
            out.push('-');
            pos += 2;
            continue;
        }

        // Check for start of an ASCII alphanumeric token that might begin a range.
        if bytes[pos].is_ascii_alphanumeric() {
            let tok1_start = pos;
            let mut tok1_end = pos;
            while tok1_end < len && bytes[tok1_end].is_ascii_alphanumeric() {
                tok1_end += 1;
            }
            let tok1 = &input[tok1_start..tok1_end];

            // Look ahead past optional whitespace for an unescaped range delimiter.
            let mut ws1_end = tok1_end;
            while ws1_end < len && bytes[ws1_end].is_ascii_whitespace() {
                ws1_end += 1;
            }

            if let Some(delim_len) = match_range_delim(&input[ws1_end..], range_delimiter) {
                let after_delim = ws1_end + delim_len;
                let mut ws2_end = after_delim;
                while ws2_end < len && bytes[ws2_end].is_ascii_whitespace() {
                    ws2_end += 1;
                }

                if ws2_end < len && bytes[ws2_end].is_ascii_alphanumeric() {
                    let tok2_start = ws2_end;
                    let mut tok2_end = tok2_start;
                    while tok2_end < len && bytes[tok2_end].is_ascii_alphanumeric() {
                        tok2_end += 1;
                    }
                    let tok2 = &input[tok2_start..tok2_end];

                    // Case 1: Both tokens are numeric page atoms.
                    if let (Some(atom1), Some(atom2)) = (PageAtom::parse(tok1), PageAtom::parse(tok2))
                    {
                        out.push_str(&format_page_pair(&atom1, &atom2, format, range_delimiter));
                        pos = tok2_end;
                        continue;
                    }

                    // Case 2: Both tokens are pure Roman numerals (e.g. `xxv-xxviii`, `cvi-cix`).
                    if is_roman_numeral_token(tok1) && is_roman_numeral_token(tok2) {
                        out.push_str(tok1);
                        out.push_str(range_delimiter);
                        out.push_str(tok2);
                        pos = tok2_end;
                        continue;
                    }
                }
            }

            // Not a valid range starting at `tok1`; emit `tok1` verbatim.
            out.push_str(tok1);
            pos = tok1_end;
            continue;
        }

        // Copy next Unicode scalar verbatim.
        if let Some(ch) = input[pos..].chars().next() {
            out.push(ch);
            pos += ch.len_utf8();
        } else {
            break;
        }
    }

    out
}

/// Format a year range `(start, end)` according to CSL `year-range-format` /
/// `page-range-format` and `range_delimiter`.
///
/// Implements `citeproc-js`'s `year_mangler` behavior, including OSCOLA section 1.3.2
/// protection for `minimal-two` ranges crossing a century (e.g., `1895-1901` stays
/// `1895–1901` rather than `1895–901`, while `1995-1998` collapses to `1995–98`).
pub fn format_year_range(
    start: i32,
    end: i32,
    format: Option<PageRangeFormat>,
    range_delimiter: &str,
) -> String {
    if start <= 0 || end <= 0 || start >= end {
        return format!("{start}{range_delimiter}{end}");
    }

    let begin_str = start.to_string();
    let end_str = end.to_string();
    let begin_u = start as u128;
    let end_u = end as u128;

    let formatted_end = match format {
        None | Some(PageRangeFormat::Expanded) => end_str,
        Some(PageRangeFormat::Minimal) => minimize_internal(&begin_str, &end_str, 0, true),
        Some(PageRangeFormat::MinimalTwo) => minimize_internal(&begin_str, &end_str, 2, true),
        Some(PageRangeFormat::Chicago | PageRangeFormat::Chicago15) => {
            collapse_chicago15(begin_u, end_u)
        }
        Some(PageRangeFormat::Chicago16) => collapse_chicago16(begin_u, end_u),
    };

    format!("{begin_str}{range_delimiter}{formatted_end}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const EN_DASH: &str = "\u{2013}";

    #[test]
    fn test_page_chicago_15_csl_suite() {
        // Every single case from csl-test-suite `page_Chicago.txt`
        let cases = [
            ("101-108", "101\u{2013}8"),
            ("3-10", "3\u{2013}10"),
            ("71-72", "71\u{2013}72"),
            ("96-117", "96\u{2013}117"),
            ("100-4", "100\u{2013}104"),
            ("600-13", "600\u{2013}613"),
            ("1100-23", "1100\u{2013}1123"),
            ("107-108", "107\u{2013}8"),
            ("505-17", "505\u{2013}17"),
            ("1002-1006", "1002\u{2013}6"),
            ("321-325", "321\u{2013}25"),
            ("415-532", "415\u{2013}532"),
            ("1536-538", "1536\u{2013}38"),
            ("11564-11568", "11564\u{2013}68"),
            ("11564-11578", "11564\u{2013}78"),
            ("13792-13803", "13792\u{2013}803"),
            ("1496-504", "1496\u{2013}1504"),
            ("2787-816", "2787\u{2013}2816"),
            ("11153-12359", "11153\u{2013}2359"),
        ];
        for (input, expected) in cases {
            assert_eq!(
                format_page_range(input, Some(PageRangeFormat::Chicago), EN_DASH),
                expected,
                "chicago failed on {input}"
            );
            assert_eq!(
                format_page_range(input, Some(PageRangeFormat::Chicago15), EN_DASH),
                expected,
                "chicago-15 failed on {input}"
            );
        }
    }

    #[test]
    fn test_page_chicago_16_csl_suite() {
        // Every single case from csl-test-suite `page_Chicago16.txt`
        let cases = [
            ("3-10", "3\u{2013}10"),
            ("71-72", "71\u{2013}72"),
            ("71-2", "71\u{2013}72"),
            ("96-117", "96\u{2013}117"),
            ("100-104", "100\u{2013}104"),
            ("1100-1113", "1100\u{2013}1113"),
            ("1100-13", "1100\u{2013}1113"),
            ("101-108", "101\u{2013}8"),
            ("808-833", "808\u{2013}33"),
            ("1103-1104", "1103\u{2013}4"),
            ("321-328", "321\u{2013}28"),
            ("321-8", "321\u{2013}28"),
            ("498-532", "498\u{2013}532"),
            ("1087-1089", "1087\u{2013}89"),
            ("1087-89", "1087\u{2013}89"),
            ("1496-1500", "1496\u{2013}500"),
            ("11564-11615", "11564\u{2013}615"),
            ("12991-123001", "12991\u{2013}123001"),
            ("xxv-xxviii", "xxv\u{2013}xxviii"),
            ("cvi-cix", "cvi\u{2013}cix"),
        ];
        for (input, expected) in cases {
            assert_eq!(
                format_page_range(input, Some(PageRangeFormat::Chicago16), EN_DASH),
                expected,
                "chicago-16 failed on {input}"
            );
        }
    }

    #[test]
    fn test_page_chicago_15_vs_16_edge_cases() {
        assert_eq!(
            format_page_range("100-109", Some(PageRangeFormat::Chicago15), EN_DASH),
            "100\u{2013}109"
        );
        assert_eq!(
            format_page_range("100-109", Some(PageRangeFormat::Chicago16), EN_DASH),
            "100\u{2013}109"
        );
        assert_eq!(
            format_page_range("110-115", Some(PageRangeFormat::Chicago15), EN_DASH),
            "110\u{2013}15"
        );
        assert_eq!(
            format_page_range("110-115", Some(PageRangeFormat::Chicago16), EN_DASH),
            "110\u{2013}15"
        );
        assert_eq!(
            format_page_range("10000-10004", Some(PageRangeFormat::Chicago15), EN_DASH),
            "10000\u{2013}4"
        );
        assert_eq!(
            format_page_range("10000-10004", Some(PageRangeFormat::Chicago16), EN_DASH),
            "10000\u{2013}10004"
        );
        // 1496-1504 differs between Chicago 15 and 16
        assert_eq!(
            format_page_range("1496-1504", Some(PageRangeFormat::Chicago15), EN_DASH),
            "1496\u{2013}1504"
        );
        assert_eq!(
            format_page_range("1496-1504", Some(PageRangeFormat::Chicago16), EN_DASH),
            "1496\u{2013}504"
        );
    }

    #[test]
    fn test_page_chicago_weird_csl_suite() {
        // csl-test-suite `page_ChicagoWeird.txt`
        assert_eq!(
            format_page_range("8n11564-8n1568", Some(PageRangeFormat::Chicago), EN_DASH),
            "8n11564\u{2013}68"
        );
        assert_eq!(
            format_page_range("n11564-n1568", Some(PageRangeFormat::Chicago), EN_DASH),
            "n11564\u{2013}68"
        );
        assert_eq!(
            format_page_range("n11564-1568", Some(PageRangeFormat::Chicago), EN_DASH),
            "n11564-1568"
        );
    }

    #[test]
    fn test_page_expand_csl_suite() {
        // Every single case from csl-test-suite `page_Expand.txt`
        let cases = [
            ("110-5", "110\u{2013}115"),
            ("N110 - 5", "N110-5"),
            ("N110 - N5", "N110\u{2013}N115"),
            ("110 - N6", "110-N6"),
            ("N110 - P5", "N110-P5"),
            ("123N110 - N5", "123N110-N5"),
            ("123N110 - N5, 456K200 - 99", "123N110-N5, 456K200-99"),
            ("123N110 - N5, 000c23 - 22", "123N110-N5, 000c23-22"),
        ];
        for (input, expected) in cases {
            assert_eq!(
                format_page_range(input, Some(PageRangeFormat::Expanded), EN_DASH),
                expected,
                "expanded failed on {input}"
            );
        }
    }

    #[test]
    fn test_page_minimal_csl_suite() {
        // Every single case from csl-test-suite `page_Minimal.txt`
        let cases = [
            ("101-108", "101\u{2013}8"),
            ("3-10", "3\u{2013}10"),
            ("71-72", "71\u{2013}2"),
            ("96-117", "96\u{2013}117"),
            ("100-4", "100\u{2013}4"),
            ("600-13", "600\u{2013}13"),
            ("1100-23", "1100\u{2013}23"),
            ("107-108", "107\u{2013}8"),
            ("505-17", "505\u{2013}17"),
            ("1002-1006", "1002\u{2013}6"),
            ("321-325", "321\u{2013}5"),
            ("415-532", "415\u{2013}532"),
            ("1536-538", "1536\u{2013}8"),
            ("11564-11568", "11564\u{2013}8"),
            ("11564-11578", "11564\u{2013}78"),
            ("13792-13803", "13792\u{2013}803"),
            ("1496-504", "1496\u{2013}504"),
            ("2787-816", "2787\u{2013}816"),
            ("n11564 - n1568", "n11564\u{2013}8"),
            ("n11564 - 1568", "n11564-1568"),
        ];
        for (input, expected) in cases {
            assert_eq!(
                format_page_range(input, Some(PageRangeFormat::Minimal), EN_DASH),
                expected,
                "minimal failed on {input}"
            );
        }
    }

    #[test]
    fn test_page_minimal_two() {
        assert_eq!(
            format_page_range("101-108", Some(PageRangeFormat::MinimalTwo), EN_DASH),
            "101\u{2013}08"
        );
        assert_eq!(
            format_page_range("100-104", Some(PageRangeFormat::MinimalTwo), EN_DASH),
            "100\u{2013}04"
        );
        assert_eq!(
            format_page_range("321-328", Some(PageRangeFormat::MinimalTwo), EN_DASH),
            "321\u{2013}28"
        );
        assert_eq!(
            format_page_range("71-72", Some(PageRangeFormat::MinimalTwo), EN_DASH),
            "71\u{2013}72"
        );
        assert_eq!(
            format_page_range("1895-1901", Some(PageRangeFormat::MinimalTwo), EN_DASH),
            "1895\u{2013}901"
        );
    }

    #[test]
    fn test_page_no_option_and_locale_delimiter() {
        // csl-test-suite `page_NoOption.txt`
        assert_eq!(format_page_range("110-5", None, EN_DASH), "110\u{2013}5");
        assert_eq!(format_page_range("42-45", None, EN_DASH), "42\u{2013}45");

        // csl-test-suite `page_WithLocaleAndWeirdDelimiter.txt` (French non-breaking hyphen U+2011)
        assert_eq!(
            format_page_range("253-257", Some(PageRangeFormat::Chicago), "\u{2011}"),
            "253\u{2011}57"
        );
    }

    #[test]
    fn test_page_alphanumeric_escaped_and_multi_ranges() {
        assert_eq!(
            format_page_range("S12-S15", Some(PageRangeFormat::Expanded), EN_DASH),
            "S12\u{2013}S15"
        );
        assert_eq!(
            format_page_range("S12-S15", Some(PageRangeFormat::Minimal), EN_DASH),
            "S12\u{2013}5"
        );
        assert_eq!(
            format_page_range("A101-A108", Some(PageRangeFormat::Chicago), EN_DASH),
            "A101\u{2013}8"
        );
        assert_eq!(
            format_page_range("A101-A108", Some(PageRangeFormat::Expanded), EN_DASH),
            "A101\u{2013}A108"
        );
        // Escaped hyphens
        assert_eq!(
            format_page_range(r"3\-B", Some(PageRangeFormat::Chicago), EN_DASH),
            "3-B"
        );
        assert_eq!(
            format_page_range(r"1\-10, 20-25", Some(PageRangeFormat::Expanded), EN_DASH),
            "1-10, 20\u{2013}25"
        );
        // Multi-ranges with comma & ampersand
        assert_eq!(
            format_page_range("12-15, 20-25", Some(PageRangeFormat::Expanded), EN_DASH),
            "12\u{2013}15, 20\u{2013}25"
        );
        assert_eq!(
            format_page_range("142-145 & 235", Some(PageRangeFormat::Chicago), EN_DASH),
            "142\u{2013}45 & 235"
        );
        // Non-numeric hyphenated words untouched
        assert_eq!(
            format_page_range("Michaelson-Morely", Some(PageRangeFormat::Chicago), EN_DASH),
            "Michaelson-Morely"
        );
        // Input already using en-dash or locale non-breaking hyphen
        assert_eq!(
            format_page_range("101\u{2013}108", Some(PageRangeFormat::Chicago), EN_DASH),
            "101\u{2013}8"
        );
        assert_eq!(
            format_page_range("253\u{2011}257", Some(PageRangeFormat::Chicago), "\u{2011}"),
            "253\u{2011}57"
        );
        // Trailing alpha suffixes & leading zeros
        assert_eq!(
            format_page_range("12a-15b", Some(PageRangeFormat::Chicago), EN_DASH),
            "12a\u{2013}15b"
        );
        assert_eq!(
            format_page_range("S01-S05", Some(PageRangeFormat::Expanded), EN_DASH),
            "S01\u{2013}S05"
        );
        assert_eq!(
            format_page_range("S01-S05", Some(PageRangeFormat::Minimal), EN_DASH),
            "S01\u{2013}5"
        );
    }

    #[test]
    fn test_format_year_range() {
        // OSCOLA 1.3.2 century-crossing rule for minimal-two
        assert_eq!(
            format_year_range(1995, 1998, Some(PageRangeFormat::MinimalTwo), EN_DASH),
            "1995\u{2013}98"
        );
        assert_eq!(
            format_year_range(1895, 1901, Some(PageRangeFormat::MinimalTwo), EN_DASH),
            "1895\u{2013}1901"
        );
        assert_eq!(
            format_year_range(1995, 2001, Some(PageRangeFormat::MinimalTwo), EN_DASH),
            "1995\u{2013}2001"
        );
        assert_eq!(
            format_year_range(2001, 2005, Some(PageRangeFormat::MinimalTwo), EN_DASH),
            "2001\u{2013}05"
        );
        assert_eq!(
            format_year_range(1995, 1998, Some(PageRangeFormat::Chicago), EN_DASH),
            "1995\u{2013}98"
        );
        assert_eq!(
            format_year_range(1995, 1998, Some(PageRangeFormat::Expanded), EN_DASH),
            "1995\u{2013}1998"
        );
        assert_eq!(
            format_year_range(1995, 1998, None, EN_DASH),
            "1995\u{2013}1998"
        );
        // Negative / descending years do not panic or collapse
        assert_eq!(
            format_year_range(-500, -400, Some(PageRangeFormat::MinimalTwo), EN_DASH),
            "-500\u{2013}-400"
        );
    }

    #[test]
    fn test_malformed_and_huge_inputs_never_panic() {
        assert_eq!(format_page_range("", Some(PageRangeFormat::Chicago), EN_DASH), "");
        assert_eq!(format_page_range("-", Some(PageRangeFormat::Chicago), EN_DASH), "-");
        assert_eq!(
            format_page_range("9999999999999999999999999999999999999999-9999999999999999999999999999999999999999", Some(PageRangeFormat::Chicago), EN_DASH),
            "9999999999999999999999999999999999999999\u{2013}9999999999999999999999999999999999999999"
        );
        assert_eq!(
            format_page_range("日本語 101-108", Some(PageRangeFormat::Chicago), EN_DASH),
            "日本語 101\u{2013}8"
        );
    }
}

#[cfg(any(test, kani))]
#[path = "kani_page_range.rs"]
mod kani_page_range;
