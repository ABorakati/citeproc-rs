// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2020 Corporation for Digital Scholarship

//! Spec:
//!
//! > Date variables called via the variable attribute are returned in the YYYYMMDD format,
//! with zeros substituted for any missing date-parts (e.g. 20001200 for December 2000). As a
//! result, less specific dates precede more specific dates in ascending sorts, e.g. “2000, May
//! 2000, May 1st 2000”. Negative years are sorted inversely, e.g. “100BC, 50BC, 50AD, 100AD”.
//! Seasons are ignored for sorting, as the chronological order of the seasons differs between the
//! northern and southern hemispheres. In the case of date ranges, the start date is used for the
//! primary sort, and the end date is used for a secondary sort, e.g. “2000–2001, 2000–2005,
//! 2002–2003, 2002–2009”. Date ranges are placed after single dates when they share the same
//! (start) date, e.g. “2000, 2000–2002”. ...
//!
//! Basically, everything would be very easy without the BC/AD sorting and the ranges coming later
//! parts. But given these, we have to parse dates again.
//!
//! The approach of this section is to write dates and numbers into a string, with special unicode
//! characters delimiting them and a known format between those special characters, so the string
//! can be parsed into runs of string-number-string-date (etc).

// From the BMP(0) unicode private use area
// Delimits a date so it can be parsed when doing a natural sort comparison
pub const DATE_START: char = '\u{E000}';
pub const DATE_START_STR: &str = "\u{E000}";
pub const DATE_END: char = '\u{E001}';
pub const DATE_END_STR: &str = "\u{E001}";

// Delimits a number so it can be compared
pub const NUM_START: char = '\u{E002}';
pub const NUM_START_STR: &str = "\u{E002}";
pub const NUM_END: char = '\u{E003}';
pub const NUM_END_STR: &str = "\u{E003}";

// Delimits a citation number so it can be recognised as such
pub const CITATION_NUM_START: char = '\u{E004}';
pub const CITATION_NUM_START_STR: &str = "\u{E004}";
pub const CITATION_NUM_END: char = '\u{E005}';
pub const CITATION_NUM_END_STR: &str = "\u{E005}";

pub fn date_affixes() -> Affixes {
    Affixes {
        prefix: DATE_START_STR.into(),
        suffix: DATE_END_STR.into(),
    }
}

pub fn num_affixes() -> Affixes {
    Affixes {
        prefix: NUM_START_STR.into(),
        suffix: NUM_END_STR.into(),
    }
}

pub fn citation_number_affixes() -> Affixes {
    Affixes {
        prefix: CITATION_NUM_START_STR.into(),
        suffix: CITATION_NUM_END_STR.into(),
    }
}

pub fn extract_citation_number(s: &str) -> Option<u32> {
    let mut iter = TokenIterator { remain: s };
    if let Some(Token::CitationNumber(cnum)) = iter.next() {
        return Some(cnum);
    }
    None
}

#[test]
fn extract_cnum() {
    let mut string = String::new();
    string.push_str(CITATION_NUM_START_STR);
    string.push_str("00000008");
    string.push_str(CITATION_NUM_END_STR);
    assert_eq!(extract_citation_number(&string), Some(8));
}

#[derive(PartialEq, Eq, Debug)]
struct CmpDate<'a> {
    year: Option<i32>,
    rest: &'a str,
}

impl<'a> CmpDate<'a> {
    /// Returns true if this date is the zero sentinel used for the absent end date of a single
    /// date (e.g. `Date::new(0, 0, 0)` -> `P000000000_00`).
    fn is_empty_end_sentinel(&self) -> bool {
        self.year == Some(0) && self.rest.bytes().all(|b| b == b'0')
    }
}

impl<'a> Ord for CmpDate<'a> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.year
            .cmp(&other.year)
            .then_with(|| self.rest.cmp(other.rest))
    }
}

impl<'a> PartialOrd for CmpDate<'a> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(PartialEq, Eq, Debug)]
enum CmpRange<'a> {
    Single(CmpDate<'a>),
    Range(CmpDate<'a>, CmpDate<'a>),
}

impl<'a> Ord for CmpRange<'a> {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (CmpRange::Single(a), CmpRange::Single(b)) => a.cmp(b),
            (CmpRange::Single(a), CmpRange::Range(b, c)) => {
                if c.is_empty_end_sentinel() {
                    a.cmp(b)
                } else {
                    a.cmp(b).then(Ordering::Less)
                }
            }
            (CmpRange::Range(a, b), CmpRange::Single(c)) => {
                if b.is_empty_end_sentinel() {
                    a.cmp(c)
                } else {
                    a.cmp(c).then(Ordering::Greater)
                }
            }
            (CmpRange::Range(a, b), CmpRange::Range(c, d)) => a.cmp(c).then_with(|| {
                match (b.is_empty_end_sentinel(), d.is_empty_end_sentinel()) {
                    (true, true) => Ordering::Equal,
                    (true, false) => Ordering::Less,
                    (false, true) => Ordering::Greater,
                    (false, false) => b.cmp(d),
                }
            }),
        }
    }
}

impl<'a> PartialOrd for CmpRange<'a> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct OwnedCmpDate {
    year: Option<i32>,
    rest: SmartString,
}

impl OwnedCmpDate {
    /// Returns true if this date is the zero sentinel used for the absent end date of a single
    /// date (e.g. `Date::new(0, 0, 0)` -> `P000000000_00`).
    fn is_empty_end_sentinel(&self) -> bool {
        self.year == Some(0) && self.rest.bytes().all(|b| b == b'0')
    }
}

impl Ord for OwnedCmpDate {
    fn cmp(&self, other: &Self) -> Ordering {
        self.year
            .cmp(&other.year)
            .then_with(|| self.rest.cmp(&other.rest))
    }
}

impl PartialOrd for OwnedCmpDate {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<'a> From<CmpDate<'a>> for OwnedCmpDate {
    fn from(d: CmpDate<'a>) -> Self {
        Self {
            year: d.year,
            rest: SmartString::from(d.rest),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum OwnedCmpRange {
    Single(OwnedCmpDate),
    Range(OwnedCmpDate, OwnedCmpDate),
}

impl Ord for OwnedCmpRange {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (OwnedCmpRange::Single(a), OwnedCmpRange::Single(b)) => a.cmp(b),
            (OwnedCmpRange::Single(a), OwnedCmpRange::Range(b, c)) => {
                if c.is_empty_end_sentinel() {
                    a.cmp(b)
                } else {
                    a.cmp(b).then(Ordering::Less)
                }
            }
            (OwnedCmpRange::Range(a, b), OwnedCmpRange::Single(c)) => {
                if b.is_empty_end_sentinel() {
                    a.cmp(c)
                } else {
                    a.cmp(c).then(Ordering::Greater)
                }
            }
            (OwnedCmpRange::Range(a, b), OwnedCmpRange::Range(c, d)) => a.cmp(c).then_with(|| {
                match (b.is_empty_end_sentinel(), d.is_empty_end_sentinel()) {
                    (true, true) => Ordering::Equal,
                    (true, false) => Ordering::Less,
                    (false, true) => Ordering::Greater,
                    (false, false) => b.cmp(d),
                }
            }),
        }
    }
}

impl PartialOrd for OwnedCmpRange {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<'a> From<CmpRange<'a>> for OwnedCmpRange {
    fn from(r: CmpRange<'a>) -> Self {
        match r {
            CmpRange::Single(a) => OwnedCmpRange::Single(a.into()),
            CmpRange::Range(a, b) => OwnedCmpRange::Range(a.into(), b.into()),
        }
    }
}

use citeproc_unicode::{CollationSortKey, LocaleCollator};
use csl::Affixes;
use smallvec::SmallVec;
use std::cmp::Ordering;
use std::str::FromStr;

fn take_8_digits(inp: &str) -> Option<(&str, u32)> {
    let count = inp
        .bytes()
        .take(8)
        .take_while(|b| b.is_ascii_digit())
        .count();
    if count == 0 {
        return None;
    }
    let val = u32::from_str(&inp[..count]).ok()?;
    Some((&inp[count..], val))
}

/// Parses a `citeproc_unicode::encode_sort_year` token (`N{10digits}_` or `P{9digits}_`).
fn encoded_year(inp: &str) -> Option<(&str, i32)> {
    let (tag, rem1) = if let Some(rest) = inp.strip_prefix('N') {
        ('N', rest)
    } else if let Some(rest) = inp.strip_prefix('P') {
        ('P', rest)
    } else {
        return None;
    };
    let digits_len = rem1.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_len == 0 {
        return None;
    }
    let y = &rem1[..digits_len];
    let rem3 = rem1[digits_len..].strip_prefix('_')?;
    let parsed = i64::from_str(y).ok()?;
    let val = if tag == 'N' {
        const NEG_OFFSET: i64 = (i32::MAX as i64) + 1;
        (parsed - NEG_OFFSET).clamp(i32::MIN as i64, i32::MAX as i64) as i32
    } else {
        parsed.clamp(i32::MIN as i64, i32::MAX as i64) as i32
    };
    Some((rem3, val))
}

fn signed_year(inp: &str) -> Option<(&str, i32)> {
    let (pref, rem1) = if let Some(rest) = inp.strip_prefix('+') {
        (Some('+'), rest)
    } else if let Some(rest) = inp.strip_prefix('-') {
        (Some('-'), rest)
    } else {
        (None, inp)
    };
    let digits_len = rem1.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_len == 0 {
        return None;
    }
    let y = &rem1[..digits_len];
    let rem3 = rem1[digits_len..].strip_prefix('_')?;
    let parsed = i32::from_str(y).ok()?;
    Some((
        rem3,
        match pref {
            Some('-') => parsed.saturating_neg(),
            _ => parsed,
        },
    ))
}

fn year(inp: &str) -> Option<(&str, i32)> {
    encoded_year(inp).or_else(|| signed_year(inp))
}

fn date(inp: &str) -> (&str, CmpDate<'_>) {
    let (rem1, year) = match year(inp) {
        Some((rem, y)) => (rem, Some(y)),
        None => (inp, None),
    };
    let end = rem1
        .find(|c| c == DATE_END || c == '/')
        .unwrap_or(rem1.len());
    let (rest, rem2) = rem1.split_at(end);
    (rem2, CmpDate { year, rest })
}

fn range(inp: &str) -> Option<(&str, Token<'_>)> {
    let rem1 = inp.strip_prefix(DATE_START)?;
    let (rem2, first) = date(rem1);
    let (rem3, d2) = if let Some(after_slash) = rem2.strip_prefix('/') {
        let (r, d) = date(after_slash);
        (r, Some(d))
    } else {
        (rem2, None)
    };
    let rem4 = rem3.strip_prefix(DATE_END)?;
    Some((
        rem4,
        Token::Date(match d2 {
            None => CmpRange::Single(first),
            Some(d) => CmpRange::Range(first, d),
        }),
    ))
}

fn citation_number(inp: &str) -> Option<(&str, Token<'_>)> {
    let rem1 = inp.strip_prefix(CITATION_NUM_START)?;
    let (rem2, val) = take_8_digits(rem1)?;
    let rem3 = rem2.strip_prefix(CITATION_NUM_END)?;
    Some((rem3, Token::CitationNumber(val)))
}

fn num(inp: &str) -> Option<(&str, Token<'_>)> {
    let rem1 = inp.strip_prefix(NUM_START)?;
    let (rem2, val) = take_8_digits(rem1)?;
    let rem3 = rem2.strip_prefix(NUM_END)?;
    Some((rem3, Token::Num(val)))
}

fn str_token(inp: &str) -> Option<(&str, Token<'_>)> {
    let end = inp
        .find(|c| c == DATE_START || c == NUM_START || c == CITATION_NUM_START)
        .unwrap_or(inp.len());
    if end == 0 {
        return None;
    }
    let (tok, rem) = inp.split_at(end);
    Some((rem, Token::Str(tok)))
}

fn token(inp: &str) -> Option<(&str, Token<'_>)> {
    str_token(inp)
        .or_else(|| citation_number(inp))
        .or_else(|| num(inp))
        .or_else(|| range(inp))
}

struct TokenIterator<'a> {
    remain: &'a str,
}

#[derive(PartialEq, Debug)]
enum Token<'a> {
    Str(&'a str),
    Num(u32),
    CitationNumber(u32),
    Date(CmpRange<'a>),
}

impl<'a> Token<'a> {
    #[cfg(test)]
    fn cmp_with(&self, other: &Self, collator: &LocaleCollator) -> Option<Ordering> {
        match (self, other) {
            (Token::Str(a), Token::Str(b)) => Some(collator.compare(a, b)),
            (Token::Date(a), Token::Date(b)) => Some(a.cmp(b)),
            (Token::Num(a), Token::Num(b)) => Some(a.cmp(b)),
            // Dates and numbers precede alphabetic strings (e.g. "2000" < "n.d.").
            (Token::Date(_), Token::Str(_)) | (Token::Num(_), Token::Str(_)) => {
                Some(Ordering::Less)
            }
            (Token::Str(_), Token::Date(_)) | (Token::Str(_), Token::Num(_)) => {
                Some(Ordering::Greater)
            }
            // Don't compare cnums here. If we've extracted it and it goes first, then it's already
            // been compared.
            (Token::CitationNumber(_), Token::CitationNumber(_)) => None,
            _ => None,
        }
    }
}

impl<'a> Iterator for TokenIterator<'a> {
    type Item = Token<'a>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.remain.is_empty() {
            return None;
        }
        if let Some((remainder, token)) = token(self.remain) {
            self.remain = remainder;
            Some(token)
        } else {
            None
        }
    }
}

use citeproc_io::SmartString;

#[derive(Clone, PartialEq, Eq, Debug)]
enum NaturalToken {
    Str(CollationSortKey),
    Num(u32),
    CitationNumber(u32),
    Date(OwnedCmpRange),
}

impl NaturalToken {
    fn cmp_opt(&self, other: &Self) -> Option<Ordering> {
        match (self, other) {
            (NaturalToken::Str(a), NaturalToken::Str(b)) => Some(a.cmp(b)),
            (NaturalToken::Date(a), NaturalToken::Date(b)) => Some(a.cmp(b)),
            (NaturalToken::Num(a), NaturalToken::Num(b)) => Some(a.cmp(b)),
            // Dates and numbers precede alphabetic strings (e.g. "2000" < "n.d.").
            (NaturalToken::Date(_), NaturalToken::Str(_))
            | (NaturalToken::Num(_), NaturalToken::Str(_)) => Some(Ordering::Less),
            (NaturalToken::Str(_), NaturalToken::Date(_))
            | (NaturalToken::Str(_), NaturalToken::Num(_)) => Some(Ordering::Greater),
            // Don't compare cnums here. If we've extracted it and it goes first, then it's already
            // been compared.
            (NaturalToken::CitationNumber(_), NaturalToken::CitationNumber(_)) => None,
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NaturalCmp {
    tokens: SmallVec<[NaturalToken; 4]>,
}

impl NaturalCmp {
    pub fn with_collator(s: &str, collator: &LocaleCollator) -> Option<Self> {
        if s.is_empty() {
            return None;
        }
        let tokens = (TokenIterator { remain: s })
            .map(|t| match t {
                Token::Str(st) => NaturalToken::Str(collator.sort_key(st)),
                Token::Num(n) => NaturalToken::Num(n),
                Token::CitationNumber(n) => NaturalToken::CitationNumber(n),
                Token::Date(d) => NaturalToken::Date(d.into()),
            })
            .collect();
        Some(NaturalCmp { tokens })
    }

    pub fn cmp_keys(&self, other: &Self) -> Ordering {
        for (a_t, b_t) in self.tokens.iter().zip(other.tokens.iter()) {
            if let Some(ord) = a_t.cmp_opt(b_t) {
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
        self.tokens.len().cmp(&other.tokens.len())
    }
}

#[cfg(test)]
pub fn natural_cmp_with(a: &str, b: &str, collator: &LocaleCollator) -> Ordering {
    let mut a_i = TokenIterator { remain: a };
    let mut b_i = TokenIterator { remain: b };
    loop {
        match (a_i.next(), b_i.next()) {
            (Some(a_t), Some(b_t)) => {
                if let Some(ord) = a_t.cmp_with(&b_t, collator) {
                    if ord != Ordering::Equal {
                        return ord;
                    }
                }
            }
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
        }
    }
}

#[test]
fn natural_cmp_strings() {
    let collator = LocaleCollator::new("en-US");
    let natural_cmp = |a: &str, b: &str| natural_cmp_with(a, b, &collator);

    assert_eq!(natural_cmp("a", "z"), Ordering::Less, "a - z");
    assert_eq!(natural_cmp("z", "a"), Ordering::Greater, "z - a");
    assert_eq!(
        natural_cmp("a\u{E000}2009_0407\u{E001}", "a\u{E000}2008_0407\u{E001}"),
        Ordering::Greater,
        "2009 > 2008"
    );
    assert_eq!(
        natural_cmp("a\u{E000}2009_0507\u{E001}", "a\u{E000}2009_0407\u{E001}"),
        Ordering::Greater
    );
    assert_eq!(
        natural_cmp("a\u{E000}-0100_\u{E001}", "a\u{E000}0100_\u{E001}"),
        Ordering::Less,
        "100BC < 100AD"
    );

    // Encoded BCE/CE years via citeproc_unicode::encode_sort_year
    let bce100 = format!(
        "\u{E000}{}_0713/{}_00\u{E001}",
        citeproc_unicode::encode_sort_year(-100),
        citeproc_unicode::encode_sort_year(0)
    );
    let bce100_to_50 = format!(
        "\u{E000}{}_0713/{}_00\u{E001}",
        citeproc_unicode::encode_sort_year(-100),
        citeproc_unicode::encode_sort_year(-50)
    );
    let bce44 = format!(
        "\u{E000}{}_0315/{}_00\u{E001}",
        citeproc_unicode::encode_sort_year(-44),
        citeproc_unicode::encode_sort_year(0)
    );
    let ce100 = format!(
        "\u{E000}{}_00/{}_00\u{E001}",
        citeproc_unicode::encode_sort_year(100),
        citeproc_unicode::encode_sort_year(0)
    );
    assert_eq!(natural_cmp(&bce100, &bce44), Ordering::Less, "100BC < 44BC");
    assert_eq!(natural_cmp(&bce44, &ce100), Ordering::Less, "44BC < 100AD");
    assert_eq!(
        natural_cmp(&bce100, &bce100_to_50),
        Ordering::Less,
        "single 100BC < range 100BC-50BC"
    );

    // 2000, May 2000, May 1st 2000
    assert_eq!(
        natural_cmp("a\u{E000}2000_\u{E001}", "a\u{E000}2000_04\u{E001}"),
        Ordering::Less,
        "2000 < May 2000"
    );
    assert_eq!(
        natural_cmp("a\u{E000}2000_04\u{E001}", "a\u{E000}2000_0401\u{E001}"),
        Ordering::Less,
        "May 2000 < May 1st 2000"
    );

    assert_eq!(
        natural_cmp(
            "a\u{E000}2009_0407/0000_0000\u{E001}",
            "a\u{E000}2009_0407/2010_0509\u{E001}"
        ),
        Ordering::Less,
        "2009 < 2009/2010"
    );

    assert_eq!(
        natural_cmp(
            "\u{e000}-044_0315/0000_00\u{e001}",
            "\u{e000}-100_0713/0000_00\u{e001}"
        ),
        Ordering::Greater,
        "44BC > 100BC"
    );

    // Numbers
    assert_eq!(
        natural_cmp("\u{E002}1000\u{E003}", "\u{E002}1000\u{E003}"),
        Ordering::Equal,
        "1000 == 1000"
    );
    assert_eq!(
        natural_cmp("\u{E002}1000\u{E003}", "\u{E002}2000\u{E003}"),
        Ordering::Less,
        "1000 < 2000"
    );

    // Case-insensitive UCA comparison
    assert_eq!(natural_cmp("Aaa", "ABC"), Ordering::Less);
    assert_eq!(natural_cmp("AAA", "Aaa"), Ordering::Equal);
}

#[test]
fn natural_cmp_with_collator_parity() {
    use citeproc_unicode::CollationOptions;
    let collator = LocaleCollator::with_options("en-US", CollationOptions::citeproc_js());
    let samples = [
        "",
        "a",
        "z",
        "AAA",
        "Aaa",
        "ABC",
        "a\u{E000}2008_0407\u{E001}",
        "a\u{E000}2009_0407\u{E001}",
        "a\u{E000}2009_0407/2010_0509\u{E001}",
        "\u{e000}-044_0315/0000_00\u{e001}",
        "\u{e000}-100_0713/0000_00\u{e001}",
        "\u{E002}1000\u{E003}",
        "\u{E002}2000\u{E003}",
        "n.d.",
    ];
    for &a in &samples {
        for &b in &samples {
            let expected = natural_cmp_with(a, b, &collator);
            let ka = NaturalCmp::with_collator(a, &collator);
            let kb = NaturalCmp::with_collator(b, &collator);
            let actual = match (&ka, &kb) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Less,
                (Some(_), None) => Ordering::Greater,
                (Some(x), Some(y)) => x.cmp_keys(y),
            };
            assert_eq!(actual, expected, "mismatch for {a:?} vs {b:?}");
        }
    }
}

