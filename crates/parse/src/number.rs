// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2026 Zinc Contributors

//! Numeric detection, pluralization, locator label extraction, and numeric
//! range/list tokenization, ported from `citeproc-js` v2.4.63
//! (`src/util_number.js`, `src/util_static_locator.js`, `src/load.js`, `src/attributes.js`).

/// A parsed segment of a locator string (potentially with an embedded label).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocatorSegment {
    /// Canonical CSL locator term name (e.g., `"page"`, `"section"`, `"chapter"`,
    /// `"figure"`, `"sub-verbo"`), or `None` if neither an embedded label nor
    /// `default_label` was provided.
    pub label: Option<String>,
    /// The matched label text from the input string when an explicit embedded
    /// label was present (e.g., `"sec."`, `"pp."`, `"§"`, `"sub verbo"`).
    pub raw_label: Option<String>,
    /// The locator value text for this segment (e.g., `"12"`, `"4-5"`, `"10-12"`).
    pub value: String,
    /// Trailing separator joining this segment to the next (e.g., `", "`, `"; "`, `" "`, or `""`).
    pub separator: String,
    /// Whether this segment's value is plural (e.g., range or multiple numbers).
    pub is_plural: bool,
    /// Whether this segment's value tests as numeric under CSL `is-numeric` rules.
    pub is_numeric: bool,
    /// Whether this segment began with an explicit embedded label in the input.
    pub explicit_label: bool,
}

/// A single tokenized element of a numeric / page / locator field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NumberPart {
    /// Leading alphanumeric particle/prefix before digits (e.g., `"S"` in `"S12"`,
    /// `"L"` in `"L100"`), empty if none.
    pub prefix: String,
    /// Core value text (e.g., `"12"`, `"100"`, `"ix"`, `"12a-c"`).
    pub value: String,
    /// Trailing separator joining this part to the next (e.g., `"-"`, `"–"`, `", "`,
    /// `" & "`, `" and "`, `"; "`, or `""`).
    pub separator: String,
    /// Whether the separator was an escaped hyphen (`\-`).
    pub escaped_hyphen: bool,
    /// Whether this part begins an active numeric range (unescaped `-`, or `–` when `is_page`).
    pub is_range_start: bool,
}

/// Return the longest-first locator label slice matching the first byte of `s`.
/// Complete `citeproc-js` locator label abbreviation table (`LOCATOR_LABELS_REGEXP`,
/// `STATUTE_SUBDIV_STRINGS`, `LOCATOR_LABELS_MAP`) extended with standard plural and
/// symbol variants.
#[inline]
fn locator_labels_for_byte(b: u8) -> &'static [(&'static str, &'static str)] {
    match b {
        b'a' => &[
            ("amend.", "amendment"),
            ("annot.", "annotation"),
            ("apps.", "appendix"),
            ("arts.", "article-locator"),
            ("add.", "addendum"),
            ("app.", "appendix"),
            ("art.", "article-locator"),
        ],
        b'b' => &[
            ("bibliog.", "bibliography"),
            ("bks.", "book"),
            ("bk.", "book"),
        ],
        b'c' => &[
            ("chaps.", "chapter"),
            ("chap.", "chapter"),
            ("cols.", "column"),
            ("cmt.", "comment"),
            ("col.", "column"),
            ("ch.", "chapter"),
            ("cl.", "clause"),
        ],
        b'd' => &[
            ("dept.", "department"),
            ("dec.", "decision"),
            ("div.", "division"),
        ],
        b'e' => &[("ex.", "example")],
        b'f' => &[
            ("figs.", "figure"),
            ("fols.", "folio"),
            ("fig.", "figure"),
            ("fld.", "field"),
            ("fol.", "folio"),
        ],
        b'h' => &[("hypo.", "hypothetical")],
        b'i' => &[("illus.", "illustration"), ("intro.", "introduction")],
        b'l' => &[("ll.", "line"), ("l.", "line")],
        b'n' => &[
            ("nos.", "issue"),
            ("nn.", "note"),
            ("no.", "issue"),
            ("n.", "note"),
        ],
        b'o' => &[("op.", "opus")],
        b'p' => &[
            ("paras.", "paragraph"),
            ("princ.", "principle"),
            ("para.", "paragraph"),
            ("pmbl.", "preamble"),
            ("pts.", "part"),
            ("pub.", "publication"),
            ("pp.", "page"),
            ("pt.", "part"),
            ("p.", "page"),
        ],
        b'r' => &[("rn.", "randnummer"), ("r.", "rule")],
        b's' => &[
            ("sub verbo", "sub-verbo"),
            ("subpara.", "subparagraph"),
            ("subdiv.", "subdivision"),
            ("subsec.", "subsection"),
            ("sched.", "schedule"),
            ("subch.", "subchapter"),
            ("s.vv.", "sub-verbo"),
            ("secs.", "section"),
            ("supp.", "supplement"),
            ("s.v.", "sub-verbo"),
            ("sec.", "section"),
            ("ser.", "series"),
            ("svv.", "sub-verbo"),
            ("ss.", "section"),
            ("sv.", "sub-verbo"),
            ("s.", "section"),
        ],
        b't' => &[("tbl.", "table"), ("tit.", "title-locator")],
        b'v' => &[
            ("vols.", "volume"),
            ("vol.", "volume"),
            ("vrs.", "verse"),
            ("vv.", "verse"),
            ("v.", "verse"),
        ],
        0xC2 => &[
            ("§§", "section"),
            ("§", "section"),
            ("¶¶", "paragraph"),
            ("¶", "paragraph"),
        ],
        _ => &[],
    }
}

/// Look up a locator label abbreviation or symbol (e.g., `"p."`, `"pp."`, `"sec."`,
/// `"chap."`, `"sub verbo"`, `"s.v."`, `"§"`, `"¶"`) and return its canonical CSL term name.
pub fn lookup_locator_label(abbrev: &str) -> Option<&'static str> {
    let trimmed = abbrev.trim();
    let &first = trimmed.as_bytes().first()?;
    for &(key, term) in locator_labels_for_byte(first) {
        if key == trimmed {
            return Some(term);
        }
    }
    None
}

/// Normalize a caller-supplied default label string (e.g., `"sub verbo"` -> `"sub-verbo"`,
/// `"article"` -> `"article-locator"`, `"title"` -> `"title-locator"`).
fn normalize_default_label(label: &str) -> String {
    let trimmed = label.trim();
    match trimmed {
        "sub verbo" => "sub-verbo".to_string(),
        _ => trimmed.to_string(),
    }
}

/// Check if `s` starts with a recognized locator label followed by a valid boundary
/// (whitespace for word/dotted abbreviations; whitespace or alphanumeric for `§`/`¶` symbols).
/// Returns `(raw_label, canonical_term, rest_after_label_and_ws)`.
#[inline]
fn match_leading_locator_label(s: &str) -> Option<(&'static str, &'static str, &str)> {
    let &first = s.as_bytes().first()?;
    let candidates = locator_labels_for_byte(first);
    if candidates.is_empty() {
        return None;
    }
    if first == 0xC2 {
        for &(key, term) in candidates {
            if let Some(rest) = s.strip_prefix(key) {
                // Symbols may be followed by whitespace or directly by a number/letter (e.g. `§10` or `§ 10`).
                if rest.is_empty() {
                    continue;
                }
                let next_ch = rest.chars().next()?;
                if next_ch.is_whitespace() || next_ch.is_alphanumeric() {
                    let trimmed_rest = rest.trim_start();
                    if !trimmed_rest.is_empty() {
                        return Some((key, term, trimmed_rest));
                    }
                }
            }
        }
    } else {
        for &(key, term) in candidates {
            if let Some(rest) = s.strip_prefix(key) {
                // Dotted/word abbreviations must be followed by at least one whitespace character
                // and non-empty content.
                if let Some(first_ch) = rest.chars().next() {
                    if first_ch.is_whitespace() {
                        let trimmed_rest = rest.trim_start();
                        if !trimmed_rest.is_empty() {
                            return Some((key, term, trimmed_rest));
                        }
                    }
                }
            }
        }
    }
    None
}

/// Escape bare hyphens in docket numbers (`citeproc-js` 1.4.57, `util_number.js:793`).
///
/// Equivalent to `val.replace(/[\\]*-/g, "\\-")`: collapses any run of backslashes
/// preceding `-` into a single `\-` so docket numbers like `"12-345"` are preserved
/// with literal hyphens rather than converted into en-dash ranges.
pub fn escape_docket_hyphens(val: &str) -> String {
    let mut out = String::with_capacity(val.len() + 4);
    let bytes = val.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        if bytes[i] == b'\\' {
            let bs_start = i;
            while i < len && bytes[i] == b'\\' {
                i += 1;
            }
            if i < len && bytes[i] == b'-' {
                out.push_str(r"\-");
                i += 1;
            } else {
                out.push_str(&val[bs_start..i]);
            }
        } else if bytes[i] == b'-' {
            out.push_str(r"\-");
            i += 1;
        } else if let Some(ch) = val[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

/// Split an element's leading alphanumeric particle from its core numeric value,
/// matching `util_number.js:272`:
/// `^([0-9]*[a-zA-Z]+0*)?([0-9]+(?:[a-zA-Z]*|[-,a-zA-Z]+))$`
fn split_particle_and_value(val: &str) -> (&str, &str) {
    if val.is_empty() || !val.is_ascii() {
        return ("", val);
    }
    let bytes = val.as_bytes();
    let len = bytes.len();

    // Try matching optional prefix `[0-9]*[a-zA-Z]+0*`.
    let mut i = 0;
    while i < len && bytes[i].is_ascii_digit() {
        i += 1;
    }
    let alpha_start = i;
    while i < len && bytes[i].is_ascii_alphabetic() {
        i += 1;
    }

    let prefix_end = if i > alpha_start {
        let zero_start = i;
        while i < len && bytes[i] == b'0' {
            i += 1;
        }
        if i < len && bytes[i].is_ascii_digit() {
            i
        } else if i > zero_start {
            i - 1
        } else {
            return ("", val);
        }
    } else {
        0
    };

    // Remainder must match `[0-9]+(?:[a-zA-Z]*|[-,a-zA-Z]+)`.
    let mut j = prefix_end;
    let digits_start = j;
    while j < len && bytes[j].is_ascii_digit() {
        j += 1;
    }
    if j == digits_start {
        return ("", val);
    }
    while j < len && (bytes[j].is_ascii_alphabetic() || bytes[j] == b'-' || bytes[j] == b',') {
        j += 1;
    }
    if j != len {
        return ("", val);
    }

    (&val[..prefix_end], &val[prefix_end..])
}

/// Check if a value matches `citeproc-js` `util_number.js:449` `mCurrentLabel`:
/// `/^(?:[0-9]+|[ixv]+)([-,:a-zA-Z]*|-[-0-9]+)$/`
fn matches_numeric_master(val: &str) -> bool {
    if val.is_empty() || !val.is_ascii() {
        return false;
    }
    let bytes = val.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    if bytes[0].is_ascii_digit() {
        while i < len && bytes[i].is_ascii_digit() {
            i += 1;
        }
    } else if matches!(bytes[0], b'i' | b'x' | b'v') {
        while i < len && matches!(bytes[i], b'i' | b'x' | b'v') {
            i += 1;
        }
    } else {
        return false;
    }

    if i == len {
        return true;
    }

    // Tail: either `[-,:a-zA-Z]*` or `-[-0-9]+`.
    let tail = &bytes[i..];
    if tail[0] == b'-'
        && tail.len() >= 2
        && tail[1..].iter().all(|&b| b == b'-' || b.is_ascii_digit())
    {
        return true;
    }
    tail.iter()
        .all(|&b| b.is_ascii_alphabetic() || matches!(b, b'-' | b',' | b':'))
}

/// Check if a value is a pure slash-delimited numeric string (`^[0-9]+(?:/[0-9]+)+$`),
/// per `util_number.js:882` and `condition_SlashDelimitedNumbers.txt`.
fn is_slash_delimited_number(val: &str) -> bool {
    let mut parts = val.split('/');
    let Some(first) = parts.next() else {
        return false;
    };
    if first.is_empty() || !first.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let mut count = 1usize;
    for part in parts {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        count += 1;
    }
    count >= 2
}

/// Check if a value is a collapsible numeric or Roman numeral atom (`util_number.js:448,464`).
fn is_collapsible_atom(val: &str) -> bool {
    if val.is_empty() || !val.is_ascii() {
        return false;
    }
    if val.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    val.bytes().all(|b| {
        matches!(
            b,
            b'i' | b'v' | b'x' | b'l' | b'c' | b'm' | b'I' | b'V' | b'X' | b'L' | b'C' | b'M'
        )
    })
}

/// Match a joiner delimiter at the start of `s`, mirroring `util_number.js:181-188`:
/// - `,\s+and\s+` or `\s+and\s+`
/// - `\s*&\s*`
/// - `;\s+`
/// - `,\s+`
/// - `\s*\\*[-\u{2013}]+\s*`
///
/// Returns `(byte_len, raw_separator, is_escaped_hyphen, is_active_range_dash)`.
fn match_number_joiner(s: &str, is_page: bool) -> Option<(usize, String, bool, bool)> {
    let bytes = s.as_bytes();
    let len = bytes.len();
    if len == 0 {
        return None;
    }

    // 1. `,\s+and\s+`
    if bytes[0] == b',' {
        let mut i = 1;
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i > 1 && s[i..].starts_with("and") {
            let after_and = i + 3;
            let mut j = after_and;
            while j < len && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j > after_and {
                return Some((j, s[..j].to_string(), false, false));
            }
        }
        // `,\s+`
        if i > 1 {
            return Some((i, s[..i].to_string(), false, false));
        }
    }

    // 2. `;\s+`
    if bytes[0] == b';' {
        let mut i = 1;
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i > 1 {
            return Some((i, s[..i].to_string(), false, false));
        }
    }

    // 3. `\s+and\s+`
    if bytes[0].is_ascii_whitespace() {
        let mut i = 0;
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if s[i..].starts_with("and") {
            let after_and = i + 3;
            let mut j = after_and;
            while j < len && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j > after_and {
                return Some((j, s[..j].to_string(), false, false));
            }
        }
    }

    // 4. `\s*&\s*`
    {
        let mut i = 0;
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < len && bytes[i] == b'&' {
            let mut j = i + 1;
            while j < len && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            return Some((j, "&".to_string(), false, false));
        }
    }

    // 5. `\s*\\*[-\u{2013}]+\s*`
    {
        let mut i = 0;
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let bs_start = i;
        while i < len && bytes[i] == b'\\' {
            i += 1;
        }
        let had_backslash = i > bs_start;

        let dash_start = i;
        let mut saw_ascii_hyphen = false;
        let mut saw_en_dash = false;
        while i < len {
            if bytes[i] == b'-' {
                saw_ascii_hyphen = true;
                i += 1;
            } else if s[i..].starts_with('\u{2013}') {
                saw_en_dash = true;
                i += '\u{2013}'.len_utf8();
            } else {
                break;
            }
        }

        if i > dash_start {
            let mut j = i;
            while j < len && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if had_backslash {
                // Escaped hyphen (`\-`): literal hyphen inside a single token, NOT a split joiner.
                return None;
            }
            if saw_en_dash && !saw_ascii_hyphen {
                // citeproc-js 1.4.60: en-dash equivalence to hyphen is limited to `page`.
                if is_page {
                    return Some((j, "-".to_string(), false, true));
                } else {
                    return Some((j, "\u{2013}".to_string(), false, false));
                }
            }
            // Unescaped ASCII hyphen (or mixed).
            return Some((j, "-".to_string(), false, true));
        }
    }

    None
}

/// Check if `(prev_val, sep, next_val)` is a subsection range like `12a-c` that
/// `citeproc-js` (`fixupSubsections`, `util_number.js:285-297`) recombines into
/// a single numeric token.
fn is_subsection_pair(prev_val: &str, sep: &str, escaped: bool, next_val: &str) -> bool {
    if sep != "-" || escaped {
        return false;
    }
    if next_val.is_empty()
        || !next_val
            .bytes()
            .all(|b| b.is_ascii_alphabetic() || b == b',')
    {
        return false;
    }
    // `prev_val` must match `[0-9]+[,a-zA-Z]+$` (digits followed by at least one letter/comma).
    let bytes = prev_val.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == 0 || i == bytes.len() {
        return false;
    }
    bytes[i..]
        .iter()
        .all(|&b| b.is_ascii_alphabetic() || b == b',')
}

/// Tokenize a numeric/page/locator string into structured [`NumberPart`] items,
/// preserving leading alphanumeric prefixes, suffixes, and separators cleanly.
///
/// Honors `citeproc-js` 1.4.60: en-dash (`\u{2013}`) equivalence to ASCII hyphen
/// is enabled only when `is_page` is `true`.
pub fn split_number_parts(input: &str, is_page: bool) -> Vec<NumberPart> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    // Raw tokenization into `(chunk, sep, escaped_hyphen, is_range_start)`.
    let mut raw: Vec<(String, String, bool, bool)> = Vec::new();
    let mut cur_start = 0usize;
    let mut pos = 0usize;
    let mut chunk_escaped_hyphen = false;
    let len = trimmed.len();
    let bytes = trimmed.as_bytes();

    while pos < len {
        // Skip escaped hyphens (`\-`, `\\-`, `\–`) in place so they stay inside the current token.
        if bytes[pos] == b'\\' {
            let mut k = pos;
            while k < len && bytes[k] == b'\\' {
                k += 1;
            }
            let dash_start = k;
            while k < len {
                if bytes[k] == b'-' {
                    k += 1;
                } else if trimmed[k..].starts_with('\u{2013}') {
                    k += '\u{2013}'.len_utf8();
                } else {
                    break;
                }
            }
            if k > dash_start {
                chunk_escaped_hyphen = true;
                pos = k;
                continue;
            }
        }
        if let Some((jlen, sep, escaped, is_range)) = match_number_joiner(&trimmed[pos..], is_page)
        {
            // Only split on a joiner if it is not at the very beginning (e.g. negative number)
            // and there is remaining content after the joiner.
            if pos > cur_start && pos + jlen < len {
                let chunk = trimmed[cur_start..pos].to_string();
                raw.push((chunk, sep, escaped || chunk_escaped_hyphen, is_range));
                chunk_escaped_hyphen = false;
                pos += jlen;
                cur_start = pos;
                continue;
            }
        }
        if let Some(ch) = trimmed[pos..].chars().next() {
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    if cur_start <= len {
        raw.push((
            trimmed[cur_start..].to_string(),
            String::new(),
            chunk_escaped_hyphen,
            false,
        ));
    }

    // Normalize ampersand spacing (`util_number.js:333-338`):
    // `&` between ASCII letters stays `&` (e.g. `A&B`); otherwise `" & "`.
    for idx in 0..raw.len().saturating_sub(1) {
        if raw[idx].1 == "&" {
            let left = &raw[idx].0;
            let between_letters = left.bytes().last().is_some_and(|b| b.is_ascii_alphabetic())
                && left.bytes().next().is_some_and(|b| b.is_ascii_alphabetic());
            if !between_letters {
                raw[idx].1 = " & ".to_string();
            }
        }
    }

    // Recombine subsection ranges like `12a-c` (`util_number.js:285-297`).
    let mut i = raw.len().saturating_sub(1);
    while i > 0 {
        let prev_idx = i - 1;
        if is_subsection_pair(
            &raw[prev_idx].0,
            &raw[prev_idx].1,
            raw[prev_idx].2,
            &raw[i].0,
        ) {
            let next = raw.remove(i);
            raw[prev_idx].0.push('-');
            raw[prev_idx].0.push_str(&next.0);
            raw[prev_idx].1 = next.1;
            raw[prev_idx].2 = next.2;
            raw[prev_idx].3 = next.3;
        }
        i = prev_idx;
    }

    // Build final `NumberPart` structs splitting alphanumeric prefixes.
    raw.into_iter()
        .map(|(chunk, separator, escaped_hyphen, is_range_start)| {
            let (prefix, value) = split_particle_and_value(&chunk);
            NumberPart {
                prefix: prefix.to_string(),
                value: value.to_string(),
                separator,
                escaped_hyphen,
                is_range_start,
            }
        })
        .collect()
}

/// Variable-aware wrapper around [`split_number_parts`] that applies both:
/// - `citeproc-js` 1.4.57: bare hyphen preservation in `legal_case` `number` (docket numbers), and
/// - `citeproc-js` 1.4.60: en-dash equivalence restricted to `page` / `page-first`.
pub fn split_number_parts_for_variable(
    input: &str,
    variable: &str,
    item_type: Option<&str>,
) -> Vec<NumberPart> {
    let is_page = matches!(variable, "page" | "page-first");
    if variable == "number" && item_type == Some("legal_case") {
        let escaped = escape_docket_hyphens(input);
        split_number_parts(&escaped, false)
    } else {
        split_number_parts(input, is_page)
    }
}

/// Extract the first page number token for CSL `page-first` (e.g., `"22-45"` -> `"22"`,
/// `"10–20"` -> `"10"`, `"S12-S15"` -> `"S12"`).
pub fn page_first(input: &str) -> Option<String> {
    let parts = split_number_parts(input, true);
    let first = parts.first()?;
    let combined = format!("{}{}", first.prefix, first.value);
    if combined.is_empty() {
        None
    } else {
        Some(combined)
    }
}

/// Determine whether a field value tests true for CSL `<if is-numeric="...">`.
///
/// Exact port of `citeproc-js` `processNumber` numeric rules:
/// - Pure digits (`"4"`, `"123"`), lowercase Roman numerals (`"ix"`, `"iv"`),
///   alphanumeric prefixed numbers (`"L100"`, `"e678"`, `"2b"`, `"L2d"`, `"2nd"`),
///   slash-delimited numbers (`"123/456/789"`), ranges and lists (`"1-2"`, `"1998-VIII"`,
///   `"12, 15"`), and leading-label locators (`"p. 5"`) return `true`.
/// - Strings with spaces (`"2nd volume"`, `"Volume 10"`, `"12 15"`,
///   `"version: 2002, amended effective June 1, 2010, and January 1, 2017"`),
///   non-numeric words (`"annotated edition"`, `"Michaelson-Morely"`), and ambiguous
///   non-`[ixv]` letters (`"cm"`) return `false`.
pub fn is_numeric(val: &str) -> bool {
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return false;
    }
    if is_slash_delimited_number(trimmed) {
        return true;
    }

    // Strip a recognized leading locator label if present (e.g., `"p. 5"`, `"sec. 4-5"`).
    let effective = match match_leading_locator_label(trimmed) {
        Some((_, _, rest)) => rest,
        None => trimmed,
    };

    if is_slash_delimited_number(effective) {
        return true;
    }

    let parts = split_number_parts(effective, true);
    let Some(first) = parts.first() else {
        return false;
    };
    // Pipe-delimited docket numbers like `"91 Civ. 5442 (RPP)|91 Civ. 5471"` (`util_number.js:868-880`)
    if parts.len() == 1
        && effective.contains('|')
        && effective.split('|').all(|seg| !seg.trim().is_empty())
    {
        return true;
    }
    if first.escaped_hyphen {
        let unescaped = first.value.replace(r"\-", "-").replace("\\\u{2013}", "-");
        matches_numeric_master(&unescaped)
    } else {
        matches_numeric_master(&first.value)
    }
}

/// Multilingual conjunction and range-word list from `citeproc-js` 1.4.58
/// (`src/attributes.js:644`, `CSL.Attributes["@is-multiple"]`).
const IS_MULTIPLE_WORDS: &[&str] = &[
    "tot en met",
    "līdz",
    "oraz",
    "and",
    "bis",
    "έως",
    "και",
    "och",
    "až",
    "do",
    "en",
    "et",
    "in",
    "ir",
    "ja",
    "og",
    "sa",
    "to",
    "un",
    "und",
    "és",
    "și",
    "i",
    "u",
    "y",
    "à",
    "e",
    "a",
    "и",
    "-",
    "\u{2013}",
];

/// Determine whether a string tests true for CSL-M `<if is-multiple="...">`.
///
/// Exact port of `citeproc-js` 1.4.56 & 1.4.58 (`src/attributes.js:644`):
/// returns `true` if `val` contains comma-space (`,\s`), ampersand (`&`),
/// em-dash (`—`), or a whitespace-bounded conjunction/range marker
/// (` and `, ` to `, ` - `, ` – `, ` und `, ` et `, ` bis `, ` tot en met `, etc.).
pub fn is_multiple(val: &str) -> bool {
    if val.is_empty() {
        return false;
    }
    if val.contains('&') || val.contains('\u{2014}') {
        return true;
    }

    let mut chars = val.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        // Check `,\s`
        if ch == ',' {
            if let Some(&(_, next_ch)) = chars.peek() {
                if next_ch.is_whitespace() {
                    return true;
                }
            }
            continue;
        }
        // Check `\s(?:word)\s`
        if ch.is_whitespace() {
            let after_ws = idx + ch.len_utf8();
            let rest = &val[after_ws..];
            for &word in IS_MULTIPLE_WORDS {
                if let Some(after_word) = rest.strip_prefix(word) {
                    if let Some(trail_ch) = after_word.chars().next() {
                        if trail_ch.is_whitespace() {
                            return true;
                        }
                    }
                }
            }
        }
    }

    false
}

/// Determine whether a numeric/page/locator value should trigger plural label form
/// (`<label plural="contextual">`), ported from `citeproc-js/src/util_number.js`.
///
/// Returns `true` for numeric or Roman numeral ranges (`"1-2"`, `"i-ix"`, `"4–6"`, `"10–20"`)
/// and multi-number lists (`"12, 15"`, `"12 & 15"`, `"12 and 15"`, `"12; 15"`), and `false`
/// for single numbers (`"42"`), recombined subsections (`"12a-c"`), escaped hyphens
/// (`"3\\-B"`), slash-delimited numbers (`"123/456/789"`), and non-numeric values
/// (`"Michaelson-Morely"`, `"186, 8 April 1544"`).
pub fn is_plural_number(val: &str) -> bool {
    let trimmed = val.trim();
    if trimmed.is_empty() || is_slash_delimited_number(trimmed) {
        return false;
    }

    let effective = match match_leading_locator_label(trimmed) {
        Some((_, _, rest)) => rest,
        None => trimmed,
    };

    if is_slash_delimited_number(effective) {
        return false;
    }

    let parts = split_number_parts(effective, true);
    if parts.len() <= 1 {
        return false;
    }
    if !matches_numeric_master(&parts[0].value) {
        return false;
    }
    if parts.iter().any(|p| p.escaped_hyphen) {
        return false;
    }
    let master_prefix = &parts[0].prefix;
    if parts
        .iter()
        .skip(1)
        .any(|p| !p.prefix.is_empty() && p.prefix != *master_prefix)
    {
        return false;
    }

    // All elements in the group must be collapsible numeric/Roman atoms (`util_number.js:463-475`).
    parts.iter().all(|p| is_collapsible_atom(&p.value))
}

/// Find the next embedded locator label boundary inside `s` (after at least one character
/// of content), returning `(sep_start, sep_end, raw_label, canonical_term, rest_after_label)`.
///
/// Matches boundaries after `, `, `; `, or ` ` followed by a recognized locator label
/// (e.g., `", sec. 4-5"`, `"; pp. 10-12"`, `" fig. 333"`, `", § 10"`).
fn find_next_embedded_label(s: &str) -> Option<(usize, usize, &'static str, &'static str, &str)> {
    let mut iter = s.char_indices().peekable();
    while let Some((idx, ch)) = iter.next() {
        if idx == 0 {
            continue;
        }
        // Candidate separator starts at `,`, `;`, or whitespace.
        let sep_end = if ch == ',' || ch == ';' {
            let mut end = idx + ch.len_utf8();
            while let Some(&(next_idx, next_ch)) = iter.peek() {
                if next_ch.is_whitespace() {
                    end = next_idx + next_ch.len_utf8();
                    iter.next();
                } else {
                    break;
                }
            }
            if end == idx + ch.len_utf8() {
                continue;
            }
            end
        } else if ch.is_whitespace() {
            let mut end = idx + ch.len_utf8();
            while let Some(&(next_idx, next_ch)) = iter.peek() {
                if next_ch.is_whitespace() {
                    end = next_idx + next_ch.len_utf8();
                    iter.next();
                } else {
                    break;
                }
            }
            end
        } else {
            continue;
        };

        if let Some((raw_label, term, rest)) = match_leading_locator_label(&s[sep_end..]) {
            // Guard against splitting inside prose like `"8 April 1544"`:
            // Only split on a bare space (without `,`/`;`) if the preceding chunk ends with
            // a digit/alphanumeric and the following value starts with a digit or Roman numeral
            // or the label is a dotted/symbol locator abbreviation.
            let is_punct_sep = ch == ',' || ch == ';';
            let prev_ok = s[..idx].trim_end().chars().last().is_some_and(|c| c.is_alphanumeric());
            if is_punct_sep || prev_ok {
                return Some((idx, sep_end, raw_label, term, rest));
            }
        }
    }
    None
}

/// Parse embedded locator labels out of a locator string (e.g., `"12, sec. 4-5"`,
/// `"p. 5"`, `"ch. 2, pp. 10-12"`, `"367-368, fig. 333"`, `"vol. 1, fol. 186, 8 April 1544"`).
///
/// Ported from `citeproc-js` `LOCATOR_LABELS_REGEXP` + `STATUTE_SUBDIV_STRINGS` +
/// `util_number.js` / `util_static_locator.js`.
pub fn parse_locator_labels(input: &str, default_label: Option<&str>) -> Vec<LocatorSegment> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let default_norm = default_label
        .map(normalize_default_label)
        .filter(|s| !s.is_empty());

    let mut segments: Vec<LocatorSegment> = Vec::new();

    // Check if the very start of the locator has an explicit embedded label.
    let (mut cur_label, mut cur_raw_label, mut cur_explicit, mut remaining) =
        if let Some((raw_lbl, term, rest)) = match_leading_locator_label(trimmed) {
            (Some(term.to_string()), Some(raw_lbl.to_string()), true, rest)
        } else {
            (default_norm, None, false, trimmed)
        };

    loop {
        if let Some((sep_start, sep_end, next_raw, next_term, next_rest)) =
            find_next_embedded_label(remaining)
        {
            let value_str = remaining[..sep_start].trim().to_string();
            let separator = remaining[sep_start..sep_end].to_string();
            let numeric = is_numeric(&value_str);
            let plural = is_plural_number(&value_str);

            segments.push(LocatorSegment {
                label: cur_label,
                raw_label: cur_raw_label,
                value: value_str,
                separator,
                is_plural: plural,
                is_numeric: numeric,
                explicit_label: cur_explicit,
            });

            cur_label = Some(next_term.to_string());
            cur_raw_label = Some(next_raw.to_string());
            cur_explicit = true;
            remaining = next_rest;
        } else {
            let value_str = remaining.trim().to_string();
            let numeric = is_numeric(&value_str);
            let plural = is_plural_number(&value_str);

            segments.push(LocatorSegment {
                label: cur_label,
                raw_label: cur_raw_label,
                value: value_str,
                separator: String::new(),
                is_plural: plural,
                is_numeric: numeric,
                explicit_label: cur_explicit,
            });
            break;
        }
    }

    segments
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_numeric_citeproc_js_suite() {
        // From `condition_IsNumericStrictPages.txt` & `condition_IsNumeric.txt`
        assert!(is_numeric("4"));
        assert!(is_numeric("123"));
        assert!(is_numeric("ix"));
        assert!(is_numeric("L100"));
        assert!(is_numeric("e678"));
        assert!(is_numeric("2b"));
        assert!(is_numeric("L2d"));
        assert!(is_numeric("2nd"));
        assert!(is_numeric("1998-VIII"));
        assert!(is_numeric("123/456/789")); // `condition_SlashDelimitedNumbers.txt`
        assert!(is_numeric("1-2"));
        assert!(is_numeric("i-ix"));
        assert!(is_numeric(r"3\-B"));
        assert!(is_numeric("12a-c"));
        assert!(is_numeric("p. 5"));

        // Non-numeric cases
        assert!(!is_numeric(""));
        assert!(!is_numeric("   "));
        assert!(!is_numeric("cm")); // `condition_IsNumericStrictPages.txt`
        assert!(!is_numeric("Volume 10"));
        assert!(!is_numeric("Volume 2"));
        assert!(!is_numeric("Second vol."));
        assert!(!is_numeric("2nd volume"));
        assert!(!is_numeric("2nd page"));
        assert!(!is_numeric("annotated edition")); // `number_IsNumericWithAlpha.txt`
        assert!(!is_numeric("Michaelson-Morely"));
        assert!(!is_numeric("12 15"));
        // `number_SpacesMakeIsNumericFalse.txt`
        assert!(!is_numeric(
            "version: 2002, amended effective June 1, 2010, and January 1, 2017"
        ));
        assert!(!is_numeric("WHO/EMP/2020.1"));
        assert!(!is_numeric("2020.1"));
        assert!(!is_numeric("[1.2.3]"));
    }

    #[test]
    fn test_is_multiple_citeproc_js_rules() {
        // 1.4.56 rules: comma-space, space-and-space, ampersand
        assert!(is_multiple("1, 2"));
        assert!(is_multiple("New York, London"));
        assert!(is_multiple("1 and 2"));
        assert!(is_multiple("1 & 2"));
        assert!(is_multiple("A&B"));

        // 1.4.58 rules: multilingual range/conjunction words & dashes
        assert!(is_multiple("1 - 2"));
        assert!(is_multiple("1 \u{2013} 2"));
        assert!(is_multiple("1\u{2014}2"));
        assert!(is_multiple("1 to 5"));
        assert!(is_multiple("1 bis 5"));
        assert!(is_multiple("1 und 2"));
        assert!(is_multiple("1 et 2"));
        assert!(is_multiple("1 tot en met 5"));
        assert!(is_multiple("1 až 5"));
        assert!(is_multiple("1 и 2"));

        // Single values
        assert!(!is_multiple(""));
        assert!(!is_multiple("42"));
        assert!(!is_multiple("New York"));
        assert!(!is_multiple("Smith-Jones"));
        assert!(!is_multiple("1,2")); // comma without space
    }

    #[test]
    fn test_is_plural_number() {
        assert!(is_plural_number("1-2"));
        assert!(is_plural_number("i-ix"));
        assert!(is_plural_number("4\u{2013}6"));
        assert!(is_plural_number("10\u{2013}20"));
        assert!(is_plural_number("12, 15"));
        assert!(is_plural_number("12 & 15"));
        assert!(is_plural_number("12 and 15"));
        assert!(is_plural_number("12; 15"));

        // Singular / non-plural
        assert!(!is_plural_number(""));
        assert!(!is_plural_number("42"));
        assert!(!is_plural_number("12a-c"));
        assert!(!is_plural_number(r"3\-B")); // `number_PlainHyphenOrEnDashAlwaysPlural.txt`
        assert!(!is_plural_number("Michaelson-Morely"));
        assert!(!is_plural_number("123/456/789"));
        assert!(!is_plural_number("186, 8 April 1544"));
    }

    #[test]
    fn test_lookup_locator_labels() {
        let cases = [
            ("p.", "page"),
            ("pp.", "page"),
            ("sec.", "section"),
            ("secs.", "section"),
            ("s.", "section"),
            ("ss.", "section"),
            ("§", "section"),
            ("§§", "section"),
            ("para.", "paragraph"),
            ("paras.", "paragraph"),
            ("¶", "paragraph"),
            ("¶¶", "paragraph"),
            ("ch.", "chapter"),
            ("chap.", "chapter"),
            ("chaps.", "chapter"),
            ("vol.", "volume"),
            ("vols.", "volume"),
            ("bk.", "book"),
            ("fig.", "figure"),
            ("fol.", "folio"),
            ("l.", "line"),
            ("ll.", "line"),
            ("n.", "note"),
            ("nn.", "note"),
            ("no.", "issue"),
            ("nos.", "issue"),
            ("op.", "opus"),
            ("pt.", "part"),
            ("pts.", "part"),
            ("sub verbo", "sub-verbo"),
            ("s.v.", "sub-verbo"),
            ("sv.", "sub-verbo"),
            ("v.", "verse"),
            ("vv.", "verse"),
            ("vrs.", "verse"),
            ("col.", "column"),
            ("cols.", "column"),
            ("art.", "article-locator"),
            ("app.", "appendix"),
            ("subpara.", "subparagraph"),
            ("subsec.", "subsection"),
            ("sched.", "schedule"),
            ("tit.", "title-locator"),
            ("tbl.", "table"),
        ];
        for (abbrev, expected) in cases {
            assert_eq!(
                lookup_locator_label(abbrev),
                Some(expected),
                "lookup failed for {abbrev}"
            );
        }
        assert_eq!(lookup_locator_label("unknown."), None);
    }

    #[test]
    fn test_parse_locator_labels() {
        // Simple leading label
        let segs = parse_locator_labels("p. 5", None);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].label.as_deref(), Some("page"));
        assert_eq!(segs[0].raw_label.as_deref(), Some("p."));
        assert_eq!(segs[0].value, "5");
        assert!(!segs[0].is_plural);
        assert!(segs[0].is_numeric);
        assert!(segs[0].explicit_label);

        // Embedded label after default-labeled segment: `"12, sec. 4-5"`
        let segs = parse_locator_labels("12, sec. 4-5", Some("page"));
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].label.as_deref(), Some("page"));
        assert_eq!(segs[0].value, "12");
        assert_eq!(segs[0].separator, ", ");
        assert!(!segs[0].is_plural);
        assert!(!segs[0].explicit_label);
        assert_eq!(segs[1].label.as_deref(), Some("section"));
        assert_eq!(segs[1].raw_label.as_deref(), Some("sec."));
        assert_eq!(segs[1].value, "4-5");
        assert!(segs[1].is_plural);
        assert!(segs[1].explicit_label);

        // Multiple explicit labels: `"ch. 2, pp. 10-12"`
        let segs = parse_locator_labels("ch. 2, pp. 10-12", None);
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].label.as_deref(), Some("chapter"));
        assert_eq!(segs[0].value, "2");
        assert!(!segs[0].is_plural);
        assert_eq!(segs[1].label.as_deref(), Some("page"));
        assert_eq!(segs[1].value, "10-12");
        assert!(segs[1].is_plural);

        // `locator_SingularEmbeddedLabelAfterPlural.txt`: `"367-368, fig. 333"`
        let segs = parse_locator_labels("367-368, fig. 333", Some("page"));
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].label.as_deref(), Some("page"));
        assert!(segs[0].is_plural);
        assert_eq!(segs[1].label.as_deref(), Some("figure"));
        assert!(!segs[1].is_plural);

        // `locator_TrickyEntryForPlurals.txt`: `"vol. 1, fol. 186, 8 April 1544"`
        let segs = parse_locator_labels("vol. 1, fol. 186, 8 April 1544", None);
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].label.as_deref(), Some("volume"));
        assert_eq!(segs[0].value, "1");
        assert_eq!(segs[1].label.as_deref(), Some("folio"));
        assert_eq!(segs[1].value, "186, 8 April 1544");
        assert!(!segs[1].is_plural);

        // Symbols and multi-word `sub verbo`
        let segs = parse_locator_labels("§§ 10-12, ¶ 4", None);
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].label.as_deref(), Some("section"));
        assert!(segs[0].is_plural);
        assert_eq!(segs[1].label.as_deref(), Some("paragraph"));
        assert!(!segs[1].is_plural);

        let segs = parse_locator_labels("sub verbo habeas corpus", None);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].label.as_deref(), Some("sub-verbo"));
        assert_eq!(segs[0].value, "habeas corpus");

        // Leading space (`locator_WithLeadingSpace.txt`)
        let segs = parse_locator_labels(" 666", Some("page"));
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].value, "666");

        // Compact symbol without space & space-separated embedded label
        let segs = parse_locator_labels("§10", None);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].label.as_deref(), Some("section"));
        assert_eq!(segs[0].value, "10");

        let segs = parse_locator_labels("12 sec. 4", Some("page"));
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].label.as_deref(), Some("page"));
        assert_eq!(segs[0].value, "12");
        assert_eq!(segs[1].label.as_deref(), Some("section"));
        assert_eq!(segs[1].value, "4");

        // Unlabeled comma list stays a single plural segment
        let segs = parse_locator_labels("12, 14, 16", Some("page"));
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].value, "12, 14, 16");
        assert!(segs[0].is_plural);

        // Bare label without value does not panic or drop text
        let segs = parse_locator_labels("p.", None);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].value, "p.");
        assert!(!segs[0].explicit_label);
    }

    #[test]
    fn test_split_number_parts_1_4_60_and_1_4_57() {
        // 1.4.60: en-dash equivalence ONLY for `page`
        let page_parts = split_number_parts("10\u{2013}20", true);
        assert_eq!(page_parts.len(), 2);
        assert_eq!(page_parts[0].value, "10");
        assert_eq!(page_parts[0].separator, "-");
        assert!(page_parts[0].is_range_start);
        assert_eq!(page_parts[1].value, "20");

        let non_page_parts = split_number_parts("10\u{2013}20", false);
        assert_eq!(non_page_parts.len(), 2);
        assert_eq!(non_page_parts[0].separator, "\u{2013}");
        assert!(!non_page_parts[0].is_range_start);

        // 1.4.57: bare hyphen preservation in legal_case docket numbers (single token, not split)
        assert_eq!(escape_docket_hyphens("12-345"), r"12\-345");
        assert_eq!(escape_docket_hyphens(r"12\\-345"), r"12\-345");
        let docket_parts =
            split_number_parts_for_variable("12-345", "number", Some("legal_case"));
        assert_eq!(docket_parts.len(), 1);
        assert_eq!(docket_parts[0].value, r"12\-345");
        assert!(docket_parts[0].escaped_hyphen);
        assert!(!docket_parts[0].is_range_start);

        // Escaped hyphens stay inside a single token: `"3\-foo bar"` is NOT numeric
        assert!(!is_numeric(r"3\-foo bar"));
        assert_eq!(page_first(r"54\-57").as_deref(), Some(r"54\-57"));

        // Pipe-delimited docket numbers test numeric (`util_number.js:868-880`)
        assert!(is_numeric("91 Civ. 5442 (RPP)|91 Civ. 5471"));
        assert!(!is_numeric("|"));

        // Prefix mismatch & escaped hyphen in later parts suppress plurality
        assert!(is_plural_number("S12-S15"));
        assert!(is_plural_number("S12-15"));
        assert!(!is_plural_number("S12-A15"));
        assert!(!is_plural_number("12-A15"));
        assert!(!is_plural_number(r"12, 3\-4"));

        // Multi-part with prefixes and ampersand
        let parts = split_number_parts("S12-S15 & A20", true);
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0].prefix, "S");
        assert_eq!(parts[0].value, "12");
        assert_eq!(parts[0].separator, "-");
        assert_eq!(parts[1].prefix, "S");
        assert_eq!(parts[1].value, "15");
        assert_eq!(parts[1].separator, " & ");
        assert_eq!(parts[2].prefix, "A");
        assert_eq!(parts[2].value, "20");

        // Subsection recombination: `12a-c`
        let sub = split_number_parts("12a-c", true);
        assert_eq!(sub.len(), 1);
        assert_eq!(sub[0].value, "12a-c");

        // `page_first`
        assert_eq!(page_first("22-45").as_deref(), Some("22"));
        assert_eq!(page_first("10\u{2013}20").as_deref(), Some("10"));
        assert_eq!(page_first("S12-S15").as_deref(), Some("S12"));
    }
}
