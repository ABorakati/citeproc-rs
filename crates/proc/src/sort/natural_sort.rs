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

use citeproc_unicode::LocaleCollator;
use csl::Affixes;
use nom::{
    branch::alt,
    bytes::complete::{take_while, take_while1, take_while_m_n},
    character::complete::char,
    combinator::{map, map_res, opt},
    sequence::delimited,
    IResult,
};
use std::cmp::Ordering;
use std::str::FromStr;

fn take_8_digits(inp: &str) -> IResult<&str, u32> {
    map_res(
        take_while_m_n(1, 8, |c: char| c.is_ascii_digit()),
        u32::from_str,
    )(inp)
}

fn year_prefix(inp: &str) -> IResult<&str, char> {
    alt((char('+'), char('-')))(inp)
}

/// Parses a `citeproc_unicode::encode_sort_year` token (`N{10digits}_` or `P{9digits}_`).
fn encoded_year(inp: &str) -> IResult<&str, i32> {
    let (rem1, tag) = alt((char('N'), char('P')))(inp)?;
    let (rem2, y) = take_while1(|c: char| c.is_ascii_digit())(rem1)?;
    let (rem3, _) = char('_')(rem2)?;
    let parsed = i64::from_str(y).map_err(|_| {
        nom::Err::Error(nom::error::Error::new(inp, nom::error::ErrorKind::Digit))
    })?;
    let val = if tag == 'N' {
        const NEG_OFFSET: i64 = (i32::MAX as i64) + 1;
        (parsed - NEG_OFFSET).clamp(i32::MIN as i64, i32::MAX as i64) as i32
    } else {
        parsed.clamp(i32::MIN as i64, i32::MAX as i64) as i32
    };
    Ok((rem3, val))
}

fn signed_year(inp: &str) -> IResult<&str, i32> {
    let (rem1, pref) = opt(year_prefix)(inp)?;
    let (rem2, y) = take_while1(|c: char| c.is_ascii_digit())(rem1)?;
    let (rem3, _) = char('_')(rem2)?;
    let parsed = i32::from_str(y).map_err(|_| {
        nom::Err::Error(nom::error::Error::new(inp, nom::error::ErrorKind::Digit))
    })?;
    Ok((
        rem3,
        match pref {
            Some('-') => parsed.saturating_neg(),
            _ => parsed,
        },
    ))
}

fn year(inp: &str) -> IResult<&str, i32> {
    alt((encoded_year, signed_year))(inp)
}

fn date(inp: &str) -> IResult<&str, CmpDate<'_>> {
    let (rem1, year) = opt(year)(inp)?;
    fn still_date(c: char) -> bool {
        c != DATE_END && c != '/'
    }
    let (rem2, rest) = take_while(still_date)(rem1)?;
    Ok((rem2, CmpDate { year, rest }))
}

fn range(inp: &str) -> IResult<&str, Token<'_>> {
    let (rem1, _) = char(DATE_START)(inp)?;
    let (rem2, first) = date(rem1)?;
    fn and_ymd(inp: &str) -> IResult<&str, CmpDate<'_>> {
        let (rem1, _) = char('/')(inp)?;
        Ok(date(rem1)?)
    }
    let (rem3, d2) = opt(and_ymd)(rem2)?;
    let (rem4, _) = char(DATE_END)(rem3)?;
    Ok((
        rem4,
        Token::Date(match d2 {
            None => CmpRange::Single(first),
            Some(d) => CmpRange::Range(first, d),
        }),
    ))
}

fn citation_number(inp: &str) -> IResult<&str, Token<'_>> {
    delimited(
        char(CITATION_NUM_START),
        map(take_8_digits, Token::CitationNumber),
        char(CITATION_NUM_END),
    )(inp)
}

fn num(inp: &str) -> IResult<&str, Token<'_>> {
    delimited(char(NUM_START), map(take_8_digits, Token::Num), char(NUM_END))(inp)
}

fn str_token(inp: &str) -> IResult<&str, Token<'_>> {
    fn normal(c: char) -> bool {
        !(c == DATE_START || c == NUM_START || c == CITATION_NUM_START)
    }
    map(take_while1(normal), Token::Str)(inp)
}

fn token(inp: &str) -> IResult<&str, Token<'_>> {
    alt((str_token, citation_number, num, range))(inp)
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
        if let Ok((remainder, token)) = token(self.remain) {
            self.remain = remainder;
            Some(token)
        } else {
            None
        }
    }
}

use citeproc_io::SmartString;
use smallvec::SmallVec;

#[derive(Debug, Clone, Copy)]
struct SpanCmpDate {
    year: Option<i32>,
    rest_start: u32,
    rest_end: u32,
}

impl SpanCmpDate {
    #[inline]
    fn as_cmp_date<'a>(self, raw: &'a str) -> CmpDate<'a> {
        CmpDate {
            year: self.year,
            rest: &raw[self.rest_start as usize..self.rest_end as usize],
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum SpanCmpRange {
    Single(SpanCmpDate),
    Range(SpanCmpDate, SpanCmpDate),
}

impl SpanCmpRange {
    #[inline]
    fn as_cmp_range<'a>(self, raw: &'a str) -> CmpRange<'a> {
        match self {
            SpanCmpRange::Single(d) => CmpRange::Single(d.as_cmp_date(raw)),
            SpanCmpRange::Range(d1, d2) => CmpRange::Range(d1.as_cmp_date(raw), d2.as_cmp_date(raw)),
        }
    }
}

#[derive(Debug)]
enum PreToken {
    Str(citeproc_unicode::CollationSortKey),
    Num(u32),
    CitationNumber,
    Date(SpanCmpRange),
}

impl PreToken {
    #[inline]
    fn cmp_with(a: &Self, raw_a: &str, b: &Self, raw_b: &str) -> Option<Ordering> {
        match (a, b) {
            (PreToken::Str(ka), PreToken::Str(kb)) => Some(ka.cmp(kb)),
            (PreToken::Date(da), PreToken::Date(db)) => {
                Some(da.as_cmp_range(raw_a).cmp(&db.as_cmp_range(raw_b)))
            }
            (PreToken::Num(na), PreToken::Num(nb)) => Some(na.cmp(nb)),
            (PreToken::Date(_), PreToken::Str(_)) | (PreToken::Num(_), PreToken::Str(_)) => {
                Some(Ordering::Less)
            }
            (PreToken::Str(_), PreToken::Date(_)) | (PreToken::Str(_), PreToken::Num(_)) => {
                Some(Ordering::Greater)
            }
            (PreToken::CitationNumber, PreToken::CitationNumber) => None,
            _ => None,
        }
    }
}

fn parse_spanned_date_token<'a>(
    base: &'a str,
    remain: &'a str,
) -> Option<(&'a str, SpanCmpRange)> {
    let rem1 = remain.strip_prefix(DATE_START)?;
    let (after_y1, yr1) = opt(year)(rem1).ok()?;
    let r1_start = base.len() - after_y1.len();
    let split1 = after_y1
        .find(|c: char| c == DATE_END || c == '/')
        .unwrap_or(after_y1.len());
    let (rest1, after_r1) = after_y1.split_at(split1);
    let r1_end = r1_start + rest1.len();
    let first = SpanCmpDate {
        year: yr1,
        rest_start: r1_start as u32,
        rest_end: r1_end as u32,
    };
    if let Some(after_slash) = after_r1.strip_prefix('/') {
        let (after_y2, yr2) = opt(year)(after_slash).ok()?;
        let r2_start = base.len() - after_y2.len();
        let split2 = after_y2
            .find(|c: char| c == DATE_END || c == '/')
            .unwrap_or(after_y2.len());
        let (rest2, after_r2) = after_y2.split_at(split2);
        let r2_end = r2_start + rest2.len();
        let after_end = after_r2.strip_prefix(DATE_END)?;
        Some((
            after_end,
            SpanCmpRange::Range(
                first,
                SpanCmpDate {
                    year: yr2,
                    rest_start: r2_start as u32,
                    rest_end: r2_end as u32,
                },
            ),
        ))
    } else {
        let after_end = after_r1.strip_prefix(DATE_END)?;
        Some((after_end, SpanCmpRange::Single(first)))
    }
}

fn pretokenize(raw: &str, collator: &LocaleCollator) -> Option<SmallVec<[PreToken; 2]>> {
    if raw.len() > u32::MAX as usize {
        return None;
    }
    let mut out = SmallVec::new();
    let mut remain = raw;
    while !remain.is_empty() {
        if remain.starts_with(DATE_START) {
            let (next_rem, span_range) = parse_spanned_date_token(raw, remain)?;
            remain = next_rem;
            out.push(PreToken::Date(span_range));
        } else {
            let (next_rem, tok) = token(remain).ok()?;
            remain = next_rem;
            let pre_tok = match tok {
                Token::Str(s) => PreToken::Str(collator.sort_key(s)),
                Token::Num(n) => PreToken::Num(n),
                Token::CitationNumber(_) => PreToken::CitationNumber,
                Token::Date(_) => return None,
            };
            out.push(pre_tok);
        }
    }
    Some(out)
}

#[derive(Debug)]
pub struct NaturalCmp {
    raw: SmartString,
    pre: Option<SmallVec<[PreToken; 2]>>,
}

impl PartialEq for NaturalCmp {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
    }
}

impl Eq for NaturalCmp {}

impl NaturalCmp {
    pub fn new(s: SmartString) -> Option<Self> {
        if s.is_empty() {
            None
        } else {
            Some(NaturalCmp { raw: s, pre: None })
        }
    }

    pub fn with_collator(s: SmartString, collator: &LocaleCollator) -> Option<Self> {
        if s.is_empty() {
            return None;
        }
        let pre = pretokenize(&s, collator);
        Some(NaturalCmp { raw: s, pre })
    }

    pub fn cmp_with(&self, other: &Self, collator: &LocaleCollator) -> Ordering {
        if let (Some(pa), Some(pb)) = (&self.pre, &other.pre) {
            for (a_t, b_t) in pa.iter().zip(pb.iter()) {
                if let Some(ord) = PreToken::cmp_with(a_t, &self.raw, b_t, &other.raw) {
                    if ord != Ordering::Equal {
                        debug_assert_eq!(ord, natural_cmp_with(&self.raw, &other.raw, collator));
                        return ord;
                    }
                }
            }
            let ord = pa.len().cmp(&pb.len());
            debug_assert_eq!(ord, natural_cmp_with(&self.raw, &other.raw, collator));
            return ord;
        }
        natural_cmp_with(&self.raw, &other.raw, collator)
    }
}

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
