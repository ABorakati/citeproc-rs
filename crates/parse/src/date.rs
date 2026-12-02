// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2026 Zinc Contributors

//! Raw date, ISO 8601, EDTF, natural-language, and Japanese imperial era date
//! parser, ported from `citeproc-js/src/util_dateparser.js`.
//!
//! Never panics on malformed or unexpected input; unparseable strings gracefully
//! fall back to [`ParsedDate::Literal`].

/// A single structured date point parsed from a raw date string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDatePart {
    /// Year (negative for BCE/BC, e.g., `-44` for 44 BCE / `-0044`).
    pub year: i32,
    /// Calendar month `1..=12`, if present.
    pub month: Option<u8>,
    /// Day of month `1..=31`, if present.
    pub day: Option<u8>,
    /// CSL season `1..=4` (`1` = Spring, `2` = Summer, `3` = Autumn/Fall, `4` = Winter),
    /// parsed from natural language or EDTF season codes `21..=24` (and CSL `13..=18`).
    pub season: Option<u8>,
    /// Whether the date is uncertain/approximate (`?`, `~`, `%`, `ca.`, `c.`, `circa`).
    pub circa: bool,
}

/// Result of parsing a raw date string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedDate {
    /// A single date point.
    Single(ParsedDatePart),
    /// A closed date range `(start, end)`.
    Range(ParsedDatePart, ParsedDatePart),
    /// An open-ended date range (e.g., `2004/`, `2004/..`, `2004-`).
    OpenRange(ParsedDatePart),
    /// Unparseable or explicitly quoted literal date text.
    Literal { text: String, circa: bool },
}

/// Intermediate mutable accumulator for one side of a date or date range.
#[derive(Debug, Default, Clone)]
struct PartialDate {
    year: Option<i32>,
    month: Option<u8>,
    day: Option<u8>,
    season: Option<u8>,
    circa: bool,
    pending_number: Option<i32>,
    pending_era: Option<Era>,
    saw_bc: bool,
    saw_ad: bool,
    invalid: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Era {
    Bc,
    Ad,
}

impl PartialDate {
    fn is_empty(&self) -> bool {
        self.year.is_none()
            && self.month.is_none()
            && self.day.is_none()
            && self.season.is_none()
            && self.pending_number.is_none()
    }

    fn finalize_pending(&mut self) {
        if let Some(num) = self.pending_number.take() {
            if let Some(era) = self.pending_era.take() {
                let y = match era {
                    Era::Bc => -num.abs(),
                    Era::Ad => num.abs(),
                };
                self.year = Some(y);
                if era == Era::Bc {
                    self.saw_bc = true;
                } else {
                    self.saw_ad = true;
                }
            } else if self.day.is_none() && (1..=31).contains(&num) {
                self.day = Some(num as u8);
            } else if self.year.is_none() {
                self.year = Some(num);
            } else {
                self.invalid = true;
            }
        }
    }

    fn to_part(&self) -> Option<ParsedDatePart> {
        if self.invalid {
            return None;
        }
        let year = self.year?;
        // Per `util_dateparser.js:531`: year + day without month (or season) is invalid.
        if self.day.is_some() && self.month.is_none() {
            return None;
        }
        if let Some(m) = self.month {
            if !(1..=12).contains(&m) {
                return None;
            }
        }
        if let Some(d) = self.day {
            if !(1..=31).contains(&d) {
                return None;
            }
        }
        if let Some(s) = self.season {
            if !(1..=4).contains(&s) {
                return None;
            }
        }
        Some(ParsedDatePart {
            year,
            month: self.month,
            day: self.day,
            season: self.season,
            circa: self.circa,
        })
    }
}

/// Map a numeric month/season code into `(month, season)`.
/// - `1..=12` -> calendar month
/// - `21..=24` -> EDTF seasons 1..=4 (Spring, Summer, Autumn, Winter)
/// - `13..=16` -> CSL legacy seasons 1..=4
/// - `17..=20` -> CSL Down Under seasons 1..=4 (Spring, Summer, Autumn, Winter)
fn decode_month_or_season(n: u32) -> Option<(Option<u8>, Option<u8>)> {
    match n {
        1..=12 => Some((Some(n as u8), None)),
        21..=24 => Some((None, Some((n - 20) as u8))),
        13..=16 => Some((None, Some((n - 12) as u8))),
        17..=20 => Some((None, Some((n - 16) as u8))),
        _ => None,
    }
}

/// Japanese imperial eras, as citeproc-js knows them (`epochPairs`,
/// citeproc_commonjs.js:3132-3137). citeproc-js has no Reiwa (令和).
const JAPANESE_ERAS: &[(&str, i32)] = &[
    ("\u{660E}\u{6CBB}", 1867), // 明治 Meiji
    ("\u{5927}\u{6B63}", 1911), // 大正 Taisho
    ("\u{662D}\u{548C}", 1925), // 昭和 Showa
    ("\u{5E73}\u{6210}", 1988), // 平成 Heisei
];

/// Normalizes a Japanese kanji / imperial-era date string the way citeproc-js's
/// `parseDateToObject` does before it tokenizes (citeproc_commonjs.js:3443-3486).
///
/// Only raw date strings (`issued: {"raw": ...}` or a bare string) go through this;
/// `date-parts` and `literal` dates never reach the parser.
fn normalize_japanese_date(input: &str) -> String {
    // citeproc-js decides on `kanjiMonthDay = /(月|年)/` alone (:3163, :3443); 日 and 〜
    // without 月 or 年 leave the string untouched.
    if !input.contains(['\u{5E74}', '\u{6708}']) {
        return input.to_string();
    }

    // JavaScript's `\s`: Unicode White_Space without U+0085, plus U+FEFF.
    let is_js_space = |c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{FEFF}';
    let s: String = input
        .chars()
        .filter(|&c| !is_js_space(c) && c != '\u{65E5}') // whitespace, 日 (:3445-3446)
        .map(|c| match c {
            '\u{5E74}' | '\u{6708}' => '-', // 年, 月 (:3447)
            '\u{301C}' => '/',               // 〜 (:3448)
            c => c,
        })
        .collect();
    let s = s.replace("-/", "/"); // (:3449)
    // Exactly one trailing `-` (:3450).
    let s = s.strip_suffix('-').unwrap_or(&s);

    // Era name + digits becomes the Gregorian year (:3453-3478).
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    'scan: while let Some(c) = rest.chars().next() {
        for &(era, base_year) in JAPANESE_ERAS {
            if let Some(after) = rest.strip_prefix(era) {
                let digits = after.bytes().take_while(u8::is_ascii_digit).count();
                if let Ok(era_year) = after[..digits].parse::<i32>() {
                    out.push_str(&base_year.saturating_add(era_year).to_string());
                    rest = &after[digits..];
                    continue 'scan;
                }
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }

    // One more trailing `-` (:3479), one trailing `.` (:3483), and the first remaining `.`
    // (:3486, there is no space left for its `(?! )` to see).
    let s = out.strip_suffix('-').unwrap_or(&out);
    let s = s.strip_suffix('.').unwrap_or(s);
    s.replacen('.', "", 1)
}

/// Strip trailing ISO 8601 time (`T12:34:56Z`) or space-separated clock time (`10:10:56`).
fn strip_time_component(s: &str) -> &str {
    // Strip `T[0-9]...` when preceded by a digit (ISO 8601 timestamp).
    if let Some(t_pos) = s.find('T') {
        if t_pos > 0
            && s.as_bytes()[t_pos - 1].is_ascii_digit()
            && s.as_bytes()
                .get(t_pos + 1)
                .is_some_and(|b| b.is_ascii_digit())
        {
            return s[..t_pos].trim_end();
        }
    }
    // Strip `\s*[0-9]{2}:[0-9]{2}(?::[0-9]+)?`.
    let bytes = s.as_bytes();
    for i in 0..bytes.len() {
        if i + 4 < bytes.len()
            && bytes[i].is_ascii_digit()
            && bytes[i + 1].is_ascii_digit()
            && bytes[i + 2] == b':'
            && bytes[i + 3].is_ascii_digit()
            && bytes[i + 4].is_ascii_digit()
        {
            return s[..i].trim_end();
        }
    }
    s
}

/// Strip EDTF uncertainty markers (`?`, `~`, `%`) from the start and end of a slice,
/// returning `(cleaned, saw_fuzzy)`.
fn strip_fuzzy_markers(s: &str) -> (&str, bool) {
    let mut cur = s.trim();
    let mut fuzzy = false;
    loop {
        if let Some(rest) = cur.strip_prefix(['?', '~', '%']) {
            fuzzy = true;
            cur = rest.trim_start();
        } else if let Some(rest) = cur.strip_suffix(['?', '~', '%']) {
            fuzzy = true;
            cur = rest.trim_end();
        } else {
            break;
        }
    }
    (cur, fuzzy)
}

/// Parse a numeric-only ISO / EDTF / slash-separated single date (no range separator).
/// Handles:
/// - `YYYY`, `YYYY-MM`, `YYYY-MM-DD` (including EDTF seasons `21..=24` and CSL `13..=18`)
/// - `-YYYY`, `-YYYY-MM`, `-YYYY-MM-DD`, `-5` (negative/BCE years)
/// - `Y`, `YY`, `YYY` (1-3 digit standalone years, e.g., `20`, `500`)
/// - `YYYY/MM/DD`, `MM/DD/YYYY`, `DD/MM/YYYY`, `MM-DD-YYYY`, `DD-MM-YYYY`, `M-YYYY`
/// - EDTF uncertainty markers `?`, `~`, `%` anywhere at part boundaries.
fn parse_edtf_or_numeric_single(input: &str) -> Option<ParsedDatePart> {
    let no_time = strip_time_component(input.trim());
    let (cleaned, mut circa) = strip_fuzzy_markers(no_time);
    if cleaned.is_empty() {
        return None;
    }

    // Optional leading minus/plus for signed years (e.g., `-0044`, `+2020`, `-5`, `-0044-03-15`).
    let (negative, body) = if let Some(rest) = cleaned.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = cleaned.strip_prefix('+') {
        (false, rest)
    } else {
        (false, cleaned)
    };
    if body.is_empty() {
        return None;
    }

    // Detect delimiter: either `-` or `/` (not mixed inside a single numeric date).
    let has_dash = body.contains('-');
    let has_slash = body.contains('/');
    if has_dash && has_slash {
        return None;
    }
    let delim = if has_slash { '/' } else { '-' };

    let raw_parts: Vec<&str> = body.split(delim).collect();
    if raw_parts.is_empty() || raw_parts.len() > 3 {
        return None;
    }

    // Strip per-part fuzzy markers and parse as non-negative integers.
    let mut parts: Vec<(&str, u32)> = Vec::with_capacity(raw_parts.len());
    for rp in raw_parts {
        let (p, p_fuzzy) = strip_fuzzy_markers(rp);
        if p_fuzzy {
            circa = true;
        }
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let val = p.parse::<u32>().ok()?;
        parts.push((p, val));
    }

    match parts.len() {
        1 => {
            let (s0, v0) = parts[0];
            if s0.len() > 4 {
                return None;
            }
            let year = i32::try_from(v0).ok()?;
            let year = if negative { -year } else { year };
            Some(ParsedDatePart {
                year,
                month: None,
                day: None,
                season: None,
                circa,
            })
        }
        2 => {
            let (s0, v0) = parts[0];
            let (s1, v1) = parts[1];
            // Must have one 4-digit year and one 1-2 digit month/season (`YYYY-MM` or `MM-YYYY`).
            // Note: `2001-2003` or `2001/2003` has TWO 4-digit numbers -> that's a RANGE, not a single date!
            if s0.len() == 4 && s1.len() <= 2 {
                let (month, season) = decode_month_or_season(v1)?;
                let year = i32::try_from(v0).ok()?;
                let year = if negative { -year } else { year };
                Some(ParsedDatePart {
                    year,
                    month,
                    day: None,
                    season,
                    circa,
                })
            } else if s1.len() == 4 && s0.len() <= 2 && !negative {
                let (month, season) = decode_month_or_season(v0)?;
                let year = i32::try_from(v1).ok()?;
                Some(ParsedDatePart {
                    year,
                    month,
                    day: None,
                    season,
                    circa,
                })
            } else {
                None
            }
        }
        3 => {
            let (s0, v0) = parts[0];
            let (s1, v1) = parts[1];
            let (s2, v2) = parts[2];

            if s0.len() == 4 && s1.len() <= 2 && s2.len() <= 2 {
                // `YYYY-MM-DD` (or `YYYY/MM/DD`)
                let year = i32::try_from(v0).ok()?;
                let year = if negative { -year } else { year };
                let (month, season) = if v1 == 0 {
                    (None, None)
                } else {
                    decode_month_or_season(v1)?
                };
                let day = if v2 == 0 {
                    None
                } else if v2 <= 31 {
                    Some(v2 as u8)
                } else {
                    return None;
                };
                if day.is_some() && month.is_none() {
                    return None;
                }
                Some(ParsedDatePart {
                    year,
                    month,
                    day,
                    season,
                    circa,
                })
            } else if s2.len() == 4 && s0.len() <= 2 && s1.len() <= 2 && !negative {
                // `MM/DD/YYYY` (default month-first per `util_dateparser.js:565`),
                // swapping to `DD/MM/YYYY` if first component > 12 (`util_dateparser.js:268`).
                let year = i32::try_from(v2).ok()?;
                let (m_raw, d_raw) = if v0 > 12 { (v1, v0) } else { (v0, v1) };
                let (month, season) = if m_raw == 0 {
                    (None, None)
                } else {
                    decode_month_or_season(m_raw)?
                };
                let day = if d_raw == 0 {
                    None
                } else if d_raw <= 31 {
                    Some(d_raw as u8)
                } else {
                    return None;
                };
                if day.is_some() && month.is_none() {
                    return None;
                }
                Some(ParsedDatePart {
                    year,
                    month,
                    day,
                    season,
                    circa,
                })
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Try parsing an EDTF / ISO 8601 single date, closed range (`A/B`, `A_B`, `YYYY-YYYY`),
/// or open range (`A/`, `A/..`, `A-`).
fn try_parse_edtf(s: &str) -> Option<ParsedDate> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }

    // 1. Open range ending with `/` or `/..` (e.g., `2004/`, `2004/..`, `2004-05/`, `2004?/`).
    if let Some(left) = trimmed
        .strip_suffix("/..")
        .or_else(|| trimmed.strip_suffix('/'))
    {
        if !left.is_empty() {
            if let Some(start) = parse_edtf_or_numeric_single(left) {
                return Some(ParsedDate::OpenRange(start));
            }
        }
    }

    // 2. Open range ending with `-` (e.g., `2004-`, `2004-05-`, `2004?-`), as long as it is
    //    not just a bare `-`.
    if let Some(left) = trimmed.strip_suffix('-') {
        if !left.is_empty() && !left.ends_with('-') {
            if let Some(start) = parse_edtf_or_numeric_single(left) {
                return Some(ParsedDate::OpenRange(start));
            }
        }
    }

    // 3. Underscore range (`1897_1912`, per `util_dateparser.js:398` and
    //    `bugreports_UnderscoreDateRangeDelimiter.txt`).
    if let Some(pos) = trimmed.find('_') {
        let left = trimmed[..pos].trim();
        let right = trimmed[pos + 1..].trim();
        if !left.is_empty() && !right.is_empty() {
            if let (Some(mut start), Some(mut end)) = (
                parse_edtf_or_numeric_single(left),
                parse_edtf_or_numeric_single(right),
            ) {
                if start.circa || end.circa {
                    start.circa = true;
                    end.circa = true;
                }
                return Some(ParsedDate::Range(start, end));
            }
        }
    }

    // 4. Slash-delimited EDTF range (`2020-05/2020-06`, `2001/2003`, `-0100/-0050`, `2004-21/2004-22`).
    //    Note: a single slash date like `2019/03/28` has 2 slashes, so check slash count == 1.
    if trimmed.matches('/').count() == 1 {
        let pos = trimmed.find('/')?;
        let left = trimmed[..pos].trim();
        let right = trimmed[pos + 1..].trim();
        if !left.is_empty() && !right.is_empty() {
            // Distinguish `2001/2003` (range) from `2020/05` (single date):
            // if right has 1-2 digits and left is a 4-digit year, treat as single date (fall through).
            let (left_clean, _) = strip_fuzzy_markers(left);
            let (right_clean, _) = strip_fuzzy_markers(right);
            let looks_like_year_month = left_clean.len() == 4
                && left_clean.bytes().all(|b| b.is_ascii_digit())
                && right_clean.len() <= 2
                && right_clean.bytes().all(|b| b.is_ascii_digit());
            if !looks_like_year_month {
                if let (Some(mut start), Some(mut end)) = (
                    parse_edtf_or_numeric_single(left),
                    parse_edtf_or_numeric_single(right),
                ) {
                    if start.circa || end.circa {
                        start.circa = true;
                        end.circa = true;
                    }
                    return Some(ParsedDate::Range(start, end));
                }
            }
        }
    }

    // 5. Hyphen-separated range of two 4-digit years (`2001-2003`, `2001 - 2003`) or
    //    two slash-dates (`05/15/1990 - 05/20/1990`).
    if let Some(pos) = find_numeric_range_hyphen(trimmed) {
        let left = trimmed[..pos].trim();
        let right = trimmed[pos + 1..].trim();
        if let (Some(mut start), Some(mut end)) = (
            parse_edtf_or_numeric_single(left),
            parse_edtf_or_numeric_single(right),
        ) {
            if start.circa || end.circa {
                start.circa = true;
                end.circa = true;
            }
            return Some(ParsedDate::Range(start, end));
        }
    }

    // 6. Single EDTF / ISO / numeric date.
    if let Some(part) = parse_edtf_or_numeric_single(trimmed) {
        return Some(ParsedDate::Single(part));
    }

    None
}

/// Find a hyphen acting as a range separator between two numeric dates (e.g., `2001-2003`
/// or `05/15/1990 - 05/20/1990`), avoiding intra-date hyphens like `2020-05-01` and
/// leading minus signs like `-0044`.
fn find_numeric_range_hyphen(s: &str) -> Option<usize> {
    // Prefer an explicit spaced hyphen ` - ` (e.g., `2020-05-01 - 2020-05-03`, `05/15/1990 - 05/20/1990`).
    if let Some(pos) = s.find(" - ") {
        return Some(pos + 1);
    }

    // If string contains `/` (e.g. `05/15/1990-05/20/1990`), any non-leading `-` is a range sep.
    if s.contains('/') {
        for (i, &b) in s.as_bytes().iter().enumerate().skip(1) {
            if b == b'-' {
                return Some(i);
            }
        }
        return None;
    }

    // Otherwise check for `[?~%]?[0-9]{4}[?~%]?\s*-\s*[?~%]?[0-9]{4}[?~%]?`.
    let bytes = s.as_bytes();
    for i in 1..bytes.len().saturating_sub(1) {
        if bytes[i] == b'-' {
            let (left, _) = strip_fuzzy_markers(&s[..i]);
            let (right, _) = strip_fuzzy_markers(&s[i + 1..]);
            let left_digits = left.strip_prefix(['-', '+']).unwrap_or(left);
            let right_digits = right.strip_prefix(['-', '+']).unwrap_or(right);
            if left_digits.len() == 4
                && left_digits.bytes().all(|b| b.is_ascii_digit())
                && right_digits.len() == 4
                && right_digits.bytes().all(|b| b.is_ascii_digit())
            {
                return Some(i);
            }
        }
    }
    None
}

/// Match a month name or abbreviation (`1..=12`) or season name (`1..=4`).
/// Matches prefixes of length >= 3 (e.g., `"jan"`, `"sept"`, `"oct"`, `"may"`, `"spring"`,
/// `"autumn"`, `"fall"`, `"winter"`, `"summer"`) plus common European/Turkish forms.
fn match_month_or_season_word(word: &str) -> Option<(Option<u8>, Option<u8>)> {
    let lower = word.to_lowercase();
    let w = lower.trim_end_matches('.');
    if w.len() < 3 {
        return None;
    }

    const MONTHS: &[(&str, u8)] = &[
        ("january", 1),
        ("february", 2),
        ("march", 3),
        ("april", 4),
        ("may", 5),
        ("june", 6),
        ("july", 7),
        ("august", 8),
        ("september", 9),
        ("october", 10),
        ("november", 11),
        ("december", 12),
    ];

    for &(full, num) in MONTHS {
        if full.starts_with(w) {
            return Some((Some(num), None));
        }
    }

    const SEASONS: &[(&str, u8)] = &[
        ("spring", 1),
        ("summer", 2),
        ("autumn", 3),
        ("fall", 3),
        ("winter", 4),
    ];

    for &(full, num) in SEASONS {
        if full.starts_with(w) {
            return Some((None, Some(num)));
        }
    }

    None
}

/// Strip an English ordinal suffix (`1st`, `2nd`, `3rd`, `4th`, `21st`) from a day number token.
fn parse_day_or_number_token(tok: &str) -> Option<(&str, i32)> {
    let lower = tok.to_lowercase();
    let stripped = lower
        .strip_suffix("st")
        .or_else(|| lower.strip_suffix("nd"))
        .or_else(|| lower.strip_suffix("rd"))
        .or_else(|| lower.strip_suffix("th"))
        .unwrap_or(&lower);
    if stripped.is_empty() || !stripped.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let val = stripped.parse::<i32>().ok()?;
    Some((&tok[..stripped.len()], val))
}

/// Parse one side of a natural-language date into a [`PartialDate`].
fn parse_natural_side(side: &str) -> PartialDate {
    let mut acc = PartialDate::default();
    let no_time = strip_time_component(side.trim());
    let cleaned = no_time.replace([',', ';'], " ");

    for raw_tok in cleaned.split_whitespace() {
        let (tok, fuzzy) = strip_fuzzy_markers(raw_tok);
        if fuzzy {
            acc.circa = true;
        }
        if tok.is_empty() {
            continue;
        }

        // Check embedded numeric date token like `2020-05-01` or `05/15/2020`.
        if (tok.contains('-') || tok.contains('/'))
            && tok.bytes().any(|b| b.is_ascii_digit())
            && !tok.starts_with('-')
        {
            if let Some(p) = parse_edtf_or_numeric_single(tok) {
                acc.year = Some(p.year);
                if p.month.is_some() {
                    acc.month = p.month;
                }
                if p.day.is_some() {
                    acc.day = p.day;
                }
                if p.season.is_some() {
                    acc.season = p.season;
                }
                if p.circa {
                    acc.circa = true;
                }
                continue;
            }
        }

        // Drop periods inside abbreviations (`b.c.`, `a.d.`, `c.e.`, `b.c.e.`, `ca.`, `c.`).
        let no_dots: String = tok.chars().filter(|&c| c != '.').collect();
        let lower = no_dots.to_lowercase();

        // Fuzzy / circa markers: `ca.`, `c.`, `circa`, `approx.`
        if matches!(lower.as_str(), "c" | "ca" | "circa" | "approx" | "approximately") {
            acc.circa = true;
            continue;
        }

        // Era markers: BC / BCE / AD / CE
        if matches!(lower.as_str(), "bc" | "bce") {
            acc.saw_bc = true;
            if let Some(num) = acc.pending_number.take() {
                acc.year = Some(-num.abs());
            } else if let Some(y) = acc.year {
                acc.year = Some(-y.abs());
            } else {
                acc.pending_era = Some(Era::Bc);
            }
            continue;
        }
        if matches!(lower.as_str(), "ad" | "ce") {
            acc.saw_ad = true;
            if let Some(num) = acc.pending_number.take() {
                acc.year = Some(num.abs());
            } else if let Some(y) = acc.year {
                acc.year = Some(y.abs());
            } else {
                acc.pending_era = Some(Era::Ad);
            }
            continue;
        }

        // Handle glued number+era like `44BC`, `44BCE`, `100AD`, `100CE`.
        if let Some(digits) = lower
            .strip_suffix("bce")
            .or_else(|| lower.strip_suffix("bc"))
        {
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                if let Ok(num) = digits.parse::<i32>() {
                    acc.year = Some(-num.abs());
                    acc.saw_bc = true;
                    continue;
                }
            }
        }
        if let Some(digits) = lower
            .strip_suffix("ce")
            .or_else(|| lower.strip_suffix("ad"))
        {
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                if let Ok(num) = digits.parse::<i32>() {
                    acc.year = Some(num.abs());
                    acc.saw_ad = true;
                    continue;
                }
            }
        }

        // Signed year token (e.g., `-44`, `-0044`, `+0500`, `+2020`).
        if let Some(rest) = tok.strip_prefix('-') {
            if !rest.is_empty() && rest.len() <= 4 && rest.bytes().all(|b| b.is_ascii_digit()) {
                if let Ok(num) = rest.parse::<i32>() {
                    acc.year = Some(-num.abs());
                    continue;
                }
            }
        }
        if let Some(rest) = tok.strip_prefix('+') {
            if !rest.is_empty() && rest.len() <= 4 && rest.bytes().all(|b| b.is_ascii_digit()) {
                if let Ok(num) = rest.parse::<i32>() {
                    acc.year = Some(num.abs());
                    continue;
                }
            }
        }

        // Month or season word
        if let Some((month, season)) = match_month_or_season_word(tok) {
            if let Some(m) = month {
                acc.month = Some(m);
            }
            if let Some(s) = season {
                acc.season = Some(s);
            }
            continue;
        }

        // Pure digits or ordinal day (`1`, `12`, `28`, `1990`, `1st`, `23rd`)
        if let Some((digit_slice, num)) = parse_day_or_number_token(tok) {
            if digit_slice.len() == 4 && digit_slice.len() == tok.len() {
                let y = if acc.pending_era == Some(Era::Bc) {
                    acc.pending_era = None;
                    acc.saw_bc = true;
                    -num.abs()
                } else {
                    acc.pending_era = None;
                    num
                };
                acc.year = Some(y);
            } else if let Some(era) = acc.pending_era.take() {
                let y = match era {
                    Era::Bc => {
                        acc.saw_bc = true;
                        -num.abs()
                    }
                    Era::Ad => {
                        acc.saw_ad = true;
                        num.abs()
                    }
                };
                acc.year = Some(y);
            } else if let Some(prev) = acc.pending_number.replace(num) {
                // Two non-4-digit numbers on the same side:
                // - `"12 May 500"`: `prev` is day (1..=31), `num` stays pending as year
                // - `"500 May 12"`: `prev` is year (> 31), `num` (1..=31) stays pending as day
                if acc.day.is_none() && (1..=31).contains(&prev) {
                    acc.day = Some(prev as u8);
                } else if acc.year.is_none() && (1..=31).contains(&num) {
                    acc.year = Some(prev);
                } else {
                    acc.invalid = true;
                }
            }
            continue;
        }

        // Ignore harmless prepositions/punctuation (`of`, `the`); reject arbitrary unknown words
        // so strings like `"Bogus 2020"` or `"in press"` stay literals if needed.
        // Note: in `util_dateparser.js:490`, academic terms (`michaelmas`, `trinity`, `hilary`, `easter`)
        // were noted as cruft; any other unknown word with no month/year fails naturally.
        if matches!(lower.as_str(), "of" | "the" | "to") {
            continue;
        }
        acc.invalid = true;
    }

    acc
}

/// Split a natural-language string on a single range delimiter (`/` or `-`),
/// returning `(left, right)`.
fn split_natural_range(s: &str) -> Option<(&str, &str)> {
    // Prefer `/` when present as a range separator (e.g., `Spring/Summer 2020`, `May/June 2020`).
    if s.matches('/').count() == 1 {
        let pos = s.find('/')?;
        return Some((&s[..pos], &s[pos + 1..]));
    }

    // Prefer spaced hyphen ` - ` (e.g., `2020-05-01 - June 2020`, `Spring 1999 - Summer 2001`).
    if let Some(pos) = s.find(" - ") {
        let left_lower = s[..pos].trim().replace('.', "").to_lowercase();
        if !matches!(left_lower.as_str(), "c" | "ca" | "circa" | "approx") {
            return Some((&s[..pos], &s[pos + 3..]));
        }
    }

    // Otherwise find a `-` (ignoring a leading minus sign at index 0 or immediately after circa).
    for (i, &b) in s.as_bytes().iter().enumerate().skip(1) {
        if b == b'-' {
            let left_trim = s[..i].trim();
            let left_lower = left_trim.replace('.', "").to_lowercase();
            if matches!(left_lower.as_str(), "c" | "ca" | "circa" | "approx") {
                continue;
            }
            return Some((&s[..i], &s[i + 1..]));
        }
    }

    None
}

/// Parse a raw date string into a structured [`ParsedDate`].
///
/// Supports:
/// - ISO 8601 (`"2020-05-01"`, `"2020-05"`, `"2020-05-01T12:00:00Z"`, `"2020-05/2020-06"`)
/// - EDTF (`"2004?"`, `"2004~"`, `"2004-06~"`, `"2004-21"` seasons 21..=24, `"2004/"`,
///   `"2004/.."`, `"-0044"` BCE)
/// - Slash/hyphen/underscore ranges (`"2001/2003"`, `"2001-2003"`, `"1897_1912"`,
///   `"May 1-3, 2020"`, `"Spring 1999 - Summer 2001"`, `"Spring/Summer 2020"`)
/// - Natural-language dates (`"Summer 2020"`, `"12 Jan 2020"`, `"Jan. 12, 2020"`,
///   `"Oct 28, 1958"`, `"ca. 1990"`, `"c. 1990"`, `"44 BC"`, `"44 BCE"`, `"100 AD"`, `"100 CE"`)
/// - Japanese kanji & imperial-era dates (`"明治30年5月1日"`, `"2020年5月1日"`, `"7月1964"`)
/// - Quoted literals (`"\"Some Literal\""`) and graceful fallback to [`ParsedDate::Literal`]
///
/// Never panics on any input.
pub fn parse_raw_date(raw: &str) -> ParsedDate {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ParsedDate::Literal {
            text: raw.to_string(),
            circa: false,
        };
    }

    // Explicitly quoted literal (`util_dateparser.js:379-382`).
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        return ParsedDate::Literal {
            text: trimmed[1..trimmed.len() - 1].to_string(),
            circa: false,
        };
    }

    // Preprocess Japanese kanji / imperial era dates and normalize dashes.
    // Time components (`T...`, `HH:MM:SS`) are stripped per-side so timestamp ranges stay intact.
    let jp_norm = normalize_japanese_date(trimmed);
    let normalized = jp_norm.replace(['\u{2013}', '\u{2014}'], "-");

    // Fast path: ISO 8601 / EDTF / pure numeric dates and ranges.
    if let Some(parsed) = try_parse_edtf(&normalized) {
        return parsed;
    }

    // Natural-language range check (`May 1-3, 2020`, `Spring 1999 - Summer 2001`, `100-50 BC`, `May 2020/`).
    if let Some((left_str, right_str)) = split_natural_range(&normalized) {
        let mut left = parse_natural_side(left_str);
        let mut right = parse_natural_side(right_str);

        // Open natural-language range (e.g., `May 2020/` or `May 2020-`).
        if right_str.trim().is_empty() || right_str.trim() == ".." {
            left.finalize_pending();
            if let Some(start) = left.to_part() {
                return ParsedDate::OpenRange(start);
            }
        } else if !left.is_empty() && !right.is_empty() {
            // Propagate BC/AD era across bare numeric range like `100-50 BC` or `500-400 BCE`.
            if right.saw_bc && !left.saw_bc && !left.saw_ad {
                if let Some(n) = left.pending_number.take() {
                    left.year = Some(-n.abs());
                } else if let Some(y) = left.year {
                    left.year = Some(-y.abs());
                }
            } else if right.saw_ad && !left.saw_bc && !left.saw_ad {
                if let Some(n) = left.pending_number.take() {
                    left.year = Some(n.abs());
                }
            }

            left.finalize_pending();
            right.finalize_pending();

            // Propagate circa across range (matching `util_dateparser.js` date-level circa).
            if left.circa || right.circa {
                left.circa = true;
                right.circa = true;
            }

            // Backfill missing parts across sides of the range (`util_dateparser.js:518-527`).
            if left.year.is_some() && right.year.is_none() {
                right.year = left.year;
            } else if left.year.is_none() && right.year.is_some() {
                left.year = right.year;
            }
            if left.month.is_some() && right.month.is_none() && right.season.is_none() {
                right.month = left.month;
            } else if left.month.is_none() && left.season.is_none() && right.month.is_some() {
                left.month = right.month;
            }

            if let (Some(start), Some(end)) = (left.to_part(), right.to_part()) {
                return ParsedDate::Range(start, end);
            }
        }
    }

    // Natural-language single date (`Summer 2020`, `12 Jan 2020`, `Jan. 12, 2020`, `ca. 1990`, `44 BC`).
    let mut single = parse_natural_side(&normalized);
    single.finalize_pending();
    if let Some(part) = single.to_part() {
        return ParsedDate::Single(part);
    }

    // Graceful fallback to literal.
    ParsedDate::Literal {
        text: raw.to_string(),
        circa: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(
        year: i32,
        month: Option<u8>,
        day: Option<u8>,
        season: Option<u8>,
        circa: bool,
    ) -> ParsedDatePart {
        ParsedDatePart {
            year,
            month,
            day,
            season,
            circa,
        }
    }

    #[test]
    fn test_iso_and_timestamps() {
        assert_eq!(
            parse_raw_date("2020-05-01"),
            ParsedDate::Single(part(2020, Some(5), Some(1), None, false))
        );
        assert_eq!(
            parse_raw_date("2020-05"),
            ParsedDate::Single(part(2020, Some(5), None, None, false))
        );
        assert_eq!(
            parse_raw_date("2020"),
            ParsedDate::Single(part(2020, None, None, None, false))
        );
        assert_eq!(
            parse_raw_date("2016-01-22T23:53:33Z"),
            ParsedDate::Single(part(2016, Some(1), Some(22), None, false))
        );
        assert_eq!(
            parse_raw_date("2013-02-16 10:10:56"),
            ParsedDate::Single(part(2013, Some(2), Some(16), None, false))
        );
        assert_eq!(
            parse_raw_date("2020-05/2020-06"),
            ParsedDate::Range(
                part(2020, Some(5), None, None, false),
                part(2020, Some(6), None, None, false),
            )
        );
        assert_eq!(
            parse_raw_date("2019/03/28"),
            ParsedDate::Single(part(2019, Some(3), Some(28), None, false))
        );
        assert_eq!(
            parse_raw_date("01/01/1989"),
            ParsedDate::Single(part(1989, Some(1), Some(1), None, false))
        );
        assert_eq!(
            parse_raw_date("15/05/1990"),
            ParsedDate::Single(part(1990, Some(5), Some(15), None, false))
        );
        // 1-3 digit years (`bugreports_FailingIssuedDate.txt`)
        assert_eq!(
            parse_raw_date("20"),
            ParsedDate::Single(part(20, None, None, None, false))
        );
    }

    #[test]
    fn test_edtf_uncertainty_seasons_open_ranges_and_bce() {
        // Uncertain / approximate
        assert_eq!(
            parse_raw_date("2004?"),
            ParsedDate::Single(part(2004, None, None, None, true))
        );
        assert_eq!(
            parse_raw_date("2004~"),
            ParsedDate::Single(part(2004, None, None, None, true))
        );
        assert_eq!(
            parse_raw_date("2004-06~"),
            ParsedDate::Single(part(2004, Some(6), None, None, true))
        );
        assert_eq!(
            parse_raw_date("2004-06-15%"),
            ParsedDate::Single(part(2004, Some(6), Some(15), None, true))
        );

        // EDTF seasons 21..=24
        assert_eq!(
            parse_raw_date("2004-21"),
            ParsedDate::Single(part(2004, None, None, Some(1), false))
        );
        assert_eq!(
            parse_raw_date("2004-22"),
            ParsedDate::Single(part(2004, None, None, Some(2), false))
        );
        assert_eq!(
            parse_raw_date("2004-23"),
            ParsedDate::Single(part(2004, None, None, Some(3), false))
        );
        assert_eq!(
            parse_raw_date("2004-24"),
            ParsedDate::Single(part(2004, None, None, Some(4), false))
        );
        assert_eq!(
            parse_raw_date("2004-21/2004-22"),
            ParsedDate::Range(
                part(2004, None, None, Some(1), false),
                part(2004, None, None, Some(2), false),
            )
        );

        // Open ranges
        assert_eq!(
            parse_raw_date("2004/"),
            ParsedDate::OpenRange(part(2004, None, None, None, false))
        );
        assert_eq!(
            parse_raw_date("2004/.."),
            ParsedDate::OpenRange(part(2004, None, None, None, false))
        );
        assert_eq!(
            parse_raw_date("2004-05/"),
            ParsedDate::OpenRange(part(2004, Some(5), None, None, false))
        );
        assert_eq!(
            parse_raw_date("2004?/"),
            ParsedDate::OpenRange(part(2004, None, None, None, true))
        );

        // Negative / BCE years
        assert_eq!(
            parse_raw_date("-0044"),
            ParsedDate::Single(part(-44, None, None, None, false))
        );
        assert_eq!(
            parse_raw_date("-5"),
            ParsedDate::Single(part(-5, None, None, None, false))
        );
        assert_eq!(
            parse_raw_date("-0044-03-15"),
            ParsedDate::Single(part(-44, Some(3), Some(15), None, false))
        );
        assert_eq!(
            parse_raw_date("-0100/-0050"),
            ParsedDate::Range(
                part(-100, None, None, None, false),
                part(-50, None, None, None, false),
            )
        );
    }

    #[test]
    fn test_natural_language_dates_and_ranges() {
        assert_eq!(
            parse_raw_date("May 1-3, 2020"),
            ParsedDate::Range(
                part(2020, Some(5), Some(1), None, false),
                part(2020, Some(5), Some(3), None, false),
            )
        );
        assert_eq!(
            parse_raw_date("2001/2003"),
            ParsedDate::Range(
                part(2001, None, None, None, false),
                part(2003, None, None, None, false),
            )
        );
        assert_eq!(
            parse_raw_date("1897_1912"),
            ParsedDate::Range(
                part(1897, None, None, None, false),
                part(1912, None, None, None, false),
            )
        );
        assert_eq!(
            parse_raw_date("Summer 2020"),
            ParsedDate::Single(part(2020, None, None, Some(2), false))
        );
        assert_eq!(
            parse_raw_date("Spring 1999 - Summer 2001"),
            ParsedDate::Range(
                part(1999, None, None, Some(1), false),
                part(2001, None, None, Some(2), false),
            )
        );
        assert_eq!(
            parse_raw_date("Spring/Summer 2020"),
            ParsedDate::Range(
                part(2020, None, None, Some(1), false),
                part(2020, None, None, Some(2), false),
            )
        );
        assert_eq!(
            parse_raw_date("12 Jan 2020"),
            ParsedDate::Single(part(2020, Some(1), Some(12), None, false))
        );
        assert_eq!(
            parse_raw_date("Jan. 12, 2020"),
            ParsedDate::Single(part(2020, Some(1), Some(12), None, false))
        );
        assert_eq!(
            parse_raw_date("Oct 28, 1958"),
            ParsedDate::Single(part(1958, Some(10), Some(28), None, false))
        );
        assert_eq!(
            parse_raw_date("ca. 1990"),
            ParsedDate::Single(part(1990, None, None, None, true))
        );
        assert_eq!(
            parse_raw_date("c. 1990"),
            ParsedDate::Single(part(1990, None, None, None, true))
        );
        assert_eq!(
            parse_raw_date("44 BC"),
            ParsedDate::Single(part(-44, None, None, None, false))
        );
        assert_eq!(
            parse_raw_date("44 B.C.E."),
            ParsedDate::Single(part(-44, None, None, None, false))
        );
        assert_eq!(
            parse_raw_date("100 AD"),
            ParsedDate::Single(part(100, None, None, None, false))
        );
        assert_eq!(
            parse_raw_date("100 C.E."),
            ParsedDate::Single(part(100, None, None, None, false))
        );
        assert_eq!(
            parse_raw_date("500-400 BC"),
            ParsedDate::Range(
                part(-500, None, None, None, false),
                part(-400, None, None, None, false),
            )
        );
        assert_eq!(
            parse_raw_date("44 BC - 14 AD"),
            ParsedDate::Range(
                part(-44, None, None, None, false),
                part(14, None, None, None, false),
            )
        );
        assert_eq!(
            parse_raw_date("2020-05-01 - 2020-05-03"),
            ParsedDate::Range(
                part(2020, Some(5), Some(1), None, false),
                part(2020, Some(5), Some(3), None, false),
            )
        );
        assert_eq!(
            parse_raw_date("ca. 1990-1995"),
            ParsedDate::Range(
                part(1990, None, None, None, true),
                part(1995, None, None, None, true),
            )
        );
        assert_eq!(
            parse_raw_date("ca. -44"),
            ParsedDate::Single(part(-44, None, None, None, true))
        );
        assert_eq!(
            parse_raw_date("Autumn 2020"),
            ParsedDate::Single(part(2020, None, None, Some(3), false))
        );
        assert_eq!(
            parse_raw_date("May 1st, 2020"),
            ParsedDate::Single(part(2020, Some(5), Some(1), None, false))
        );
    }

    #[test]
    fn test_japanese_dates() {
        // 明治30年5月1日 -> 1867 + 30 = 1897-05-01
        assert_eq!(
            parse_raw_date("明治30年5月1日"),
            ParsedDate::Single(part(1897, Some(5), Some(1), None, false))
        );
        // `date_LoneJapaneseMonth.txt`
        assert_eq!(
            parse_raw_date("7月1964"),
            ParsedDate::Single(part(1964, Some(7), None, None, false))
        );
        // Kanji range
        assert_eq!(
            parse_raw_date("2020年5月1日〜2020年5月3日"),
            ParsedDate::Range(
                part(2020, Some(5), Some(1), None, false),
                part(2020, Some(5), Some(3), None, false),
            )
        );
    }

    /// `normalize_japanese_date` against the string citeproc-js 1.4.63 holds after
    /// `parseDateToObject`'s kanji block (citeproc_commonjs.js:3443-3486), produced by
    /// running that block verbatim.
    #[test]
    fn test_japanese_normalization_matches_citeproc_js() {
        for (input, expected) in [
            ("2020年5月3日", "2020-5-3"),
            ("2020年5月", "2020-5"),
            ("2020年", "2020"),
            // The gate is 月|年 only: 日 or 〜 alone leave the string untouched.
            ("3日", "3日"),
            ("〜", "〜"),
            ("5月3日", "5-3"),
            // No Reiwa in citeproc-js: its name stays text.
            ("令和2年5月", "令和2-5"),
            ("平成30年", "2018"),
            ("平成30年5月3日", "2018-5-3"),
            ("平成30", "平成30"),
            ("平成元年", "平成元"),
            ("明治30年5月1日", "1897-5-1"),
            ("昭和64年1月7日", "1989-1-7"),
            ("大正15年12月", "1926-12"),
            ("平成30年平成2年", "2018-1990"),
            ("2020年5月3日〜2020年6月4日", "2020-5-3/2020-6-4"),
            ("2020年5月〜", "2020-5/"),
            ("2020年 5月 3日", "2020-5-3"),
            ("7月1964", "7-1964"),
            // A `-` is stripped once right after the kanji replacement and once more after
            // the era step, so a third one survives.
            ("2020年-", "2020"),
            ("2020年--", "2020-"),
            ("2020年---", "2020--"),
            ("2020年5月3日-", "2020-5-3"),
            ("2020年5月3日--", "2020-5-3"),
            ("平成30年--", "2018-"),
            // One trailing `.`, then the first remaining `.`; `。` is never stripped.
            ("2020年5月3日.", "2020-5-3"),
            ("2020年5月3日..", "2020-5-3"),
            ("2020年5月3日.5", "2020-5-35"),
            ("2020年5月3日。", "2020-5-3。"),
            ("2020年5月.", "2020-5-"),
            ("2020年5月-.", "2020-5--"),
        ] {
            assert_eq!(normalize_japanese_date(input), expected, "input {:?}", input);
        }
    }

    /// Results of citeproc-js 1.4.63 `CSL.DateParser.parseDateToObject` for Japanese raw dates.
    #[test]
    fn test_japanese_raw_dates_match_citeproc_js() {
        // Reiwa is unknown to citeproc-js: the whole string stays a literal.
        for raw in ["令和2年5月", "令和2年", "令和元年", "平成30", "3日", "平成元年"] {
            assert_eq!(
                parse_raw_date(raw),
                ParsedDate::Literal {
                    text: raw.to_string(),
                    circa: false,
                },
                "input {:?}",
                raw
            );
        }
        assert_eq!(
            parse_raw_date("平成30年"),
            ParsedDate::Single(part(2018, None, None, None, false))
        );
        assert_eq!(
            parse_raw_date("平成30年5月3日"),
            ParsedDate::Single(part(2018, Some(5), Some(3), None, false))
        );
        assert_eq!(
            parse_raw_date("昭和64年1月7日"),
            ParsedDate::Single(part(1989, Some(1), Some(7), None, false))
        );
        assert_eq!(
            parse_raw_date("大正15年12月"),
            ParsedDate::Single(part(1926, Some(12), None, None, false))
        );
        assert_eq!(
            parse_raw_date("2020年5月3日--"),
            ParsedDate::Single(part(2020, Some(5), Some(3), None, false))
        );
        assert_eq!(
            parse_raw_date("2020年-"),
            ParsedDate::Single(part(2020, None, None, None, false))
        );
    }

    #[test]
    fn test_literals_and_malformed_inputs_never_panic() {
        assert_eq!(
            parse_raw_date("Bogus Date"),
            ParsedDate::Literal {
                text: "Bogus Date".to_string(),
                circa: false,
            }
        );
        assert_eq!(
            parse_raw_date("\"1999\""),
            ParsedDate::Literal {
                text: "1999".to_string(),
                circa: false,
            }
        );
        assert_eq!(
            parse_raw_date(""),
            ParsedDate::Literal {
                text: "".to_string(),
                circa: false,
            }
        );
        assert_eq!(
            parse_raw_date("2020-99-01"),
            ParsedDate::Literal {
                text: "2020-99-01".to_string(),
                circa: false,
            }
        );
        assert_eq!(
            parse_raw_date("2020 15"),
            ParsedDate::Literal {
                text: "2020 15".to_string(),
                circa: false,
            }
        );
        assert_eq!(
            parse_raw_date("四月 1, 1976"),
            ParsedDate::Literal {
                text: "四月 1, 1976".to_string(),
                circa: false,
            }
        );
        assert_eq!(
            parse_raw_date("---///???~~~"),
            ParsedDate::Literal {
                text: "---///???~~~".to_string(),
                circa: false,
            }
        );
    }

    #[test]
    fn test_audit_hardening_date_edge_cases() {
        // Down Under seasons 19..=20
        assert_eq!(
            parse_raw_date("2020-19"),
            ParsedDate::Single(part(2020, None, None, Some(3), false))
        );
        assert_eq!(
            parse_raw_date("2020-20"),
            ParsedDate::Single(part(2020, None, None, Some(4), false))
        );

        // Timestamp ranges strip T... per-side rather than truncating the range
        assert_eq!(
            parse_raw_date("2020-05-01T12:00:00Z/2020-05-03T18:30:00Z"),
            ParsedDate::Range(
                part(2020, Some(5), Some(1), None, false),
                part(2020, Some(5), Some(3), None, false),
            )
        );
        assert_eq!(
            parse_raw_date("2020-05-01T12:00:00Z - 2020-05-03T18:30:00Z"),
            ParsedDate::Range(
                part(2020, Some(5), Some(1), None, false),
                part(2020, Some(5), Some(3), None, false),
            )
        );
        assert_eq!(
            parse_raw_date("2013-02-16 10:10:56/2013-02-18 12:00:00"),
            ParsedDate::Range(
                part(2013, Some(2), Some(16), None, false),
                part(2013, Some(2), Some(18), None, false),
            )
        );

        // Leading `+` year and `00/00/YYYY`
        assert_eq!(
            parse_raw_date("+2020"),
            ParsedDate::Single(part(2020, None, None, None, false))
        );
        assert_eq!(
            parse_raw_date("+2020-05-12"),
            ParsedDate::Single(part(2020, Some(5), Some(12), None, false))
        );
        assert_eq!(
            parse_raw_date("00/00/2020"),
            ParsedDate::Single(part(2020, None, None, None, false))
        );
        assert_eq!(
            parse_raw_date("00-00-1999"),
            ParsedDate::Single(part(1999, None, None, None, false))
        );

        // 3-digit year before day (`"500 May 12"`)
        assert_eq!(
            parse_raw_date("500 May 12"),
            ParsedDate::Single(part(500, Some(5), Some(12), None, false))
        );

        // One trailing `.` on Japanese dates (citeproc_commonjs.js:3483)
        assert_eq!(
            parse_raw_date("2020年5月1日."),
            ParsedDate::Single(part(2020, Some(5), Some(1), None, false))
        );
        assert_eq!(
            parse_raw_date("明治30年5月1日."),
            ParsedDate::Single(part(1897, Some(5), Some(1), None, false))
        );
    }
}
