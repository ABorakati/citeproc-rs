// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2018 Corporation for Digital Scholarship

use crate::NumberLike;
use crate::String;
use std::borrow::Cow;

pub mod roman;

#[derive(Debug, Hash, PartialEq, Eq, PartialOrd, Ord, Clone)]
pub enum NumericValue<'a> {
    Tokens(
        Cow<'a, str>,
        Vec<NumericToken>,
        /* is_num i.e. parsed perfectly */ bool,
    ),
    /// For values that could not be parsed.
    Str(Cow<'a, str>),
}

#[derive(Debug, Hash, PartialEq, Eq, PartialOrd, Ord, Clone)]
pub enum NumericValueOwned {
    Tokens(Vec<NumericToken>),
    Str(String),
}
impl From<NumericValue<'_>> for NumericValueOwned {
    fn from(other: NumericValue) -> Self {
        match other {
            NumericValue::Tokens(_, tk, _) => NumericValueOwned::Tokens(tk.clone()),
            NumericValue::Str(s) => NumericValueOwned::Str(String::from(s.as_ref())),
        }
    }
}

#[derive(Debug, Hash, PartialEq, Eq, PartialOrd, Ord, Clone)]
pub enum NumericToken {
    Num(u32),
    Roman(u32, /* uppercase */ bool),
    Affixed(String, u32, String),
    Str(String),
    Comma,
    Hyphen,
    Ampersand,
    And,
    CommaAnd,
}

use self::NumericToken::*;

impl NumericToken {
    pub fn get_num(&self) -> Option<u32> {
        match *self {
            Num(u) => Some(u),
            Roman(u, _) => Some(u),
            _ => None,
        }
    }
}

/// Either a parsed vector of numeric tokens, or the raw string input.
///
/// Relevant parts of the Spec:
///
/// * [`<choose is-numeric="...">`](https://docs.citationstyles.org/en/stable/specification.html#choose)
/// * [`<number>`](https://docs.citationstyles.org/en/stable/specification.html#number)
///
/// We parse:
///
/// ```text
/// "2, 4"         => Tokens([Num(2), Comma, Num(4)])
/// "2-4, 5"       => Tokens([Num(2), Hyphen, Num(4), Comma, Num(5)])
/// "2 -4    , 5"  => Tokens([Num(2), Hyphen, Num(4), Comma, Num(5)])
/// "2nd"          => Tokens([Affixed("2nd")])
/// "L2"           => Tokens([Affixed("L2")])
/// "L2tp"         => Tokens([Affixed("L2tp")])
/// "2nd-4th"      => Tokens([Affixed("2nd"), Hyphen, Affixed("4th")])
/// ```
///
/// We don't parse:
///
/// ```text
/// "2nd edition"  => Err("edition") -> not numeric -> Str("2nd edition")
/// "-5"           => Err("-5") -> not numeric -> Str("-5")
/// "5,,7"         => Err(",7") -> not numeric -> Str("5,,7")
/// "5 7 9 11"     => Err("7 9 11") -> not numeric -> Str("5 7 9 11")
/// "5,"           => Err("") -> not numeric -> Str("5,")
/// ```
///
/// It's a number, then a { comma|hyphen|ampersand } with any whitespace, then another number, and
/// so on. All numbers are unsigned.

impl<'a> NumericValue<'a> {
    pub fn num(i: u32) -> Self {
        NumericValue::Tokens(format!("{}", i).into(), vec![Num(i)], true)
    }
    pub fn page_first(&self) -> Option<Self> {
        let first = crate::extra::extract_page_first(self.verbatim().trim())?;
        if first.is_empty() {
            return None;
        }
        let parsed = match NumericValue::parse_full(&first, "and") {
            NumericValue::Tokens(_, ts, is_num) => {
                NumericValue::Tokens(Cow::Owned(first), ts, is_num)
            }
            NumericValue::Str(_) => NumericValue::Str(Cow::Owned(first)),
        };
        Some(parsed)
    }
    pub fn is_numeric(&self) -> bool {
        citeproc_parse::number::is_numeric(self.verbatim())
    }
    /// Determine whether the raw numeric string tests true for CSL-M `is-multiple`
    /// (`citeproc-js` 1.4.56/1.4.58).
    pub fn is_multiple_value(&self) -> bool {
        citeproc_parse::number::is_multiple(self.verbatim())
    }
    pub fn is_multiple(&self, var: csl::NumberVariable) -> bool {
        // “contextual” - (default), the term plurality matches that of the variable
        // content. Content is considered plural when it contains multiple numbers (e.g.
        // “page 1”, “pages 1-3”, “volume 2”, “volumes 2 & 4”), or, in the case of the
        // “number-of-pages” and “number-of-volumes” variables, when the number is higher
        // than 1 (“1 volume” and “3 volumes”).
        //
        // citeproc-js (`processNumber`, citeproc_commonjs.js:20396-20413, :20444-20470,
        // :20773-20775) only makes a value plural when it is numeric, and a
        // quantity is plural when it is numeric and `parseInt(value, 10) > 1`.
        let multiple = match *self {
            NumericValue::Tokens(_, ref ts, _) => ts.len() > 1,
            NumericValue::Str(ref s) => citeproc_parse::number::is_plural_number(s),
        };
        multiple
            || (var.is_quantity()
                && self.is_numeric()
                && js_parse_int(self.verbatim()).map_or(false, |n| n > 1))
    }
    pub fn verbatim(&self) -> &str {
        match self {
            NumericValue::Tokens(verb, _, _isnum) => verb,
            NumericValue::Str(s) => s,
        }
    }
}

/// Determine whether a string tests true for CSL-M `<if is-multiple="...">`,
/// backed by `citeproc_parse::number::is_multiple` (`citeproc-js` 1.4.56/1.4.58).
pub fn is_multiple_str(s: &str) -> bool {
    citeproc_parse::number::is_multiple(s)
}

/// JavaScript `parseInt(value, 10)` for a non-negative integer prefix.
fn js_parse_int(value: &str) -> Option<u64> {
    let t = value.trim_start();
    let digits = t.bytes().take_while(|b| b.is_ascii_digit()).count();
    t[..digits].parse().ok()
}

/// Determine whether a string tests true for CSL `<if is-numeric="...">`,
/// backed by `citeproc_parse::number::is_numeric`.
pub fn is_numeric_str(s: &str) -> bool {
    citeproc_parse::number::is_numeric(s)
}

/// Parse embedded locator labels and segments from a locator string,
/// backed by `citeproc_parse::number::parse_locator_labels`.
pub fn parse_locator_labels(
    input: &str,
    default_label: Option<&str>,
) -> Vec<citeproc_parse::LocatorSegment> {
    citeproc_parse::number::parse_locator_labels(input, default_label)
}

// Parsing

impl<'a> NumericValue<'a> {
    fn parse_full(input: &'a str, and_term: &'a str) -> Self {
        if let Some((remainder, mut parsed)) = num_tokens(input, and_term) {
            if remainder.is_empty() {
                if parsed
                    .iter()
                    .any(|x| matches!(x, Num(_) | Roman(..) | Affixed(..)))
                {
                    NumericValue::Tokens(input.into(), parsed, true)
                } else {
                    NumericValue::Str(input.into())
                }
            } else if !parsed.is_empty() {
                // Use as much as we can, slap the rest on as a block.
                // Also, cement that it can't be numeric even if it was partially parsed.
                parsed.push(Str(remainder.into()));
                NumericValue::Tokens(input.into(), parsed, false)
            } else {
                NumericValue::Str(input.into())
            }
        } else {
            NumericValue::Str(input.into())
        }
    }
    #[cfg(test)]
    fn parse(input: &'a str) -> Self {
        NumericValue::parse_full(input, "and")
    }
    pub fn from_localized(and_term: &'a str) -> impl Fn(&'a NumberLike) -> NumericValue<'a> + 'a {
        move |like| match like {
            // locator_WithLeadingSpace
            NumberLike::Str(input) => NumericValue::parse_full(input.trim(), and_term),
            NumberLike::Num(n) => NumericValue::num(*n),
        }
    }
}

fn take_space1(inp: &str) -> Option<&str> {
    let bytes = inp.as_bytes();
    let mut i = 0;
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    if i > 0 {
        Some(&inp[i..])
    } else {
        None
    }
}

/// `and` between numbers needs whitespace on both sides (`S12–S15` is a range even where the
/// localized term for `and` is an en dash), and may follow a comma.
fn sep_and<'a>(inp: &'a str, and_term: &str) -> Option<(&'a str, NumericToken)> {
    let after_spaces = inp.trim_start_matches(' ');
    let (after_ws, comma) = if let Some(after_comma) = after_spaces.strip_prefix(',') {
        (take_space1(after_comma)?, true)
    } else {
        (take_space1(inp)?, false)
    };
    let after_and = if !and_term.is_empty() {
        after_ws
            .strip_prefix(and_term)
            .or_else(|| after_ws.strip_prefix("and"))
    } else {
        after_ws.strip_prefix("and")
    }?;
    let rem = take_space1(after_and)?;
    Some((rem, if comma { CommaAnd } else { And }))
}

fn sep_punctuation(inp: &str) -> Option<(&str, NumericToken)> {
    let s = inp.trim_start_matches(' ');
    let mut chars = s.chars();
    let tok = match chars.next()? {
        ',' => Comma,
        '-' | '\u{2013}' => Hyphen,
        '&' => Ampersand,
        _ => return None,
    };
    let rem = chars.as_str().trim_start_matches(' ');
    Some((rem, tok))
}

fn sep<'a>(inp: &'a str, and_term: &str) -> Option<(&'a str, NumericToken)> {
    sep_and(inp, and_term).or_else(|| sep_punctuation(inp))
}

fn take_digits(inp: &str) -> Option<(&str, &str)> {
    let bytes = inp.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i > 0 {
        Some((&inp[i..], &inp[..i]))
    } else {
        None
    }
}

/// Parses and counts leading zeros
fn from_digits(digits: &str) -> Option<u32> {
    digits.parse::<u32>().ok()
}

fn int(inp: &str) -> Option<(&str, NumericToken)> {
    let (rem, digits) = take_digits(inp)?;
    let parsed = from_digits(digits)?;
    Some((rem, NumericToken::Num(parsed)))
}

// Try to parse affixed versions first, because
// 2b => Affixed("2b")
// not   Num(2), Err("b")

fn is_escapable(c: char) -> bool {
    matches!(c, '\\' | ' ' | ',' | '&' | '-' | '\u{2013}')
}

// Let people use \- etc to avoid making a separator
fn esc(inp: &str, is_normal: impl Fn(char) -> bool) -> Option<(&str, &str)> {
    if inp.is_empty() {
        return None;
    }
    let mut pos = 0;
    while pos < inp.len() {
        let ch = inp[pos..].chars().next()?;
        if is_normal(ch) {
            pos += ch.len_utf8();
        } else if ch == '\\' {
            let after_bs = pos + 1;
            let esc_ch = inp[after_bs..].chars().next()?;
            if is_escapable(esc_ch) {
                pos = after_bs + esc_ch.len_utf8();
            } else {
                return None;
            }
        } else {
            break;
        }
    }
    if pos == 0 {
        None
    } else {
        Some((&inp[pos..], &inp[..pos]))
    }
}

/// Undo the backslash escaping
/// Any unrecognized escapes are not unescaped. So `\& => &` but `\a => \a`.
fn unescape(inp: &str) -> String {
    let mut out = String::new();
    let mut after_backslash = false;
    for (i, ch) in inp.char_indices() {
        if ch == '\\'
            && !after_backslash
            && inp[i..].chars().nth(0).map_or(false, |c| {
                c == ' ' || c == ',' || c == '-' || c == '&' || c == '\\' || c == '\u{2013}'
            })
        {
            after_backslash = true;
        } else {
            out.push(ch);
            after_backslash = false;
        }
    }
    out
}

fn num_pre(inp: &str) -> Option<(&str, &str)> {
    // Note! Does not exclude zero. So this will pick up a leading zero prefix.
    esc(inp, |c| {
        !matches!(
            c,
            '\\' | ' ' | ',' | '&' | '-' | '\u{2013}' | '1'..='9'
        )
    })
}

fn non_sep(inp: &str) -> Option<(&str, &str)> {
    esc(inp, |c| !matches!(c, ' ' | ',' | '&' | '-' | '\u{2013}'))
}

fn num_alpha_num(inp: &str) -> Option<(&str, NumericToken)> {
    enum Blk {
        Num(usize, u32),
        Alpha(usize),
    }

    enum Acc {
        Len(usize),
        LenNum {
            prefix: usize,
            num_len: usize,
            num: u32,
            post_num_len: usize,
        },
    }

    // Split it into a sequence of numeric / non-numerics, and save the last numeric one
    let mut cur = inp;
    let mut acc: Option<Acc> = None;

    loop {
        let (rem, blk) = if let Some((rem, alpha)) = num_pre(cur) {
            (rem, Blk::Alpha(alpha.len()))
        } else if let Some((rem, digits)) = take_digits(cur) {
            if let Some(n) = from_digits(digits) {
                (rem, Blk::Num(digits.len(), n))
            } else {
                break;
            }
        } else {
            break;
        };

        if rem.len() == cur.len() {
            break;
        }
        cur = rem;

        acc = Some(match (acc, blk) {
            (None, Blk::Num(new_num_len, new_num)) => Acc::LenNum {
                prefix: 0,
                num_len: new_num_len,
                num: new_num,
                post_num_len: 0,
            },
            (None, Blk::Alpha(len)) => Acc::Len(len),
            (Some(Acc::Len(prefix)), Blk::Num(new_num_len, new_num)) => Acc::LenNum {
                prefix,
                num_len: new_num_len,
                num: new_num,
                post_num_len: 0,
            },
            (
                Some(Acc::LenNum {
                    prefix,
                    num_len: old_num_len,
                    num: _,
                    post_num_len,
                }),
                Blk::Num(new_num_len, new_num),
            ) => Acc::LenNum {
                prefix: prefix + old_num_len + post_num_len,
                num_len: new_num_len,
                num: new_num,
                post_num_len: 0,
            },
            (Some(Acc::Len(prefix)), Blk::Alpha(len)) => Acc::Len(prefix + len),
            (
                Some(Acc::LenNum {
                    prefix,
                    num_len,
                    num,
                    post_num_len,
                }),
                Blk::Alpha(len),
            ) => Acc::LenNum {
                prefix,
                num_len,
                num,
                post_num_len: post_num_len + len,
            },
        });
    }

    match acc? {
        Acc::Len(_len) => None,
        Acc::LenNum {
            prefix,
            num_len,
            num,
            post_num_len,
        } => {
            let token = if prefix == 0 && post_num_len == 0 {
                Num(num)
            } else {
                let pre = unescape(&inp[..prefix]);
                let suf = unescape(&inp[prefix + num_len..prefix + num_len + post_num_len]);
                Affixed(pre, num, suf)
            };
            Some((cur, token))
        }
    }
}

#[test]
fn test_affixed() {
    assert_eq!(num_alpha_num("123"), Some(("", nn(123))));
    assert_eq!(num_alpha_num("123n110"), Some(("", afxd("123n", 110, ""))));
}

fn roman_numeral(inp: &str) -> Option<(&str, NumericToken)> {
    let (rest, potential) = non_sep(inp)?;
    let rom = roman::from(potential)?;
    Some((
        rest,
        NumericToken::Roman(
            rom,
            potential.chars().next().map_or(false, |x| x.is_uppercase()),
        ),
    ))
}

fn num_ish(inp: &str) -> Option<(&str, NumericToken)> {
    roman_numeral(inp)
        .or_else(|| num_alpha_num(inp))
        .or_else(|| int(inp))
}

fn num_tokens<'a>(inp: &'a str, and_term: &str) -> Option<(&'a str, Vec<NumericToken>)> {
    let (mut cur, first) = num_ish(inp)?;
    let mut tokens = vec![first];
    while let Some((after_sep, sep_tok)) = sep(cur, and_term) {
        if let Some((after_num, num_tok)) = num_ish(after_sep) {
            tokens.push(sep_tok);
            tokens.push(num_tok);
            cur = after_num;
        } else {
            break;
        }
    }
    Some((cur, tokens))
}

#[test]
fn test_num_token_parser() {
    assert_eq!(num_ish("2"), Some(("", nn(2))));
    assert_eq!(num_ish("2b"), Some(("", afxd("", 2, "b"))));
    assert_eq!(sep("- ", "et"), Some(("", Hyphen)));
    assert_eq!(sep(", ", "et"), Some(("", Comma)));
    assert_eq!(
        num_tokens("2, 3", "et"),
        Some(("", vec![nn(2), Comma, nn(3)]))
    );
    assert_eq!(
        num_tokens("2 - 5, 9", "et"),
        Some(("", vec![nn(2), Hyphen, nn(5), Comma, nn(9)]))
    );
    assert_eq!(
        num_tokens("2 - 5, 9, edition", "et"),
        Some((", edition", vec![nn(2), Hyphen, nn(5), Comma, nn(9),]))
    );
}

#[cfg(test)]
fn afxd(p: &str, n: u32, s: &str) -> NumericToken {
    Affixed(p.into(), n, s.into())
}

#[cfg(test)]
fn nn(n: u32) -> NumericToken {
    Num(n)
}

#[cfg(test)]
macro_rules! test_parse {
    ($inp:literal, @noparse) => {
        assert_eq!(
            NumericValue::parse($inp),
            NumericValue::Str($inp.into()),
        )
    };
    ($inp:literal, [ $($x:expr),+ ]) => {
        assert_eq!(
            NumericValue::parse($inp),
            NumericValue::Tokens($inp.into(), vec![ $($x),* ], true)
        )
    };
    ($inp:literal, [ $($x:expr),+ ], false) => {
        assert_eq!(
            NumericValue::parse($inp),
            NumericValue::Tokens($inp.into(), vec![ $($x),* ], false)
        )
    };
}

#[test]
fn test_numeric_value() {
    test_parse!("2-5, 9", [nn(2), Hyphen, nn(5), Comma, nn(9)]);
    test_parse!("[1.2.3]", [afxd("[1.2.", 3, "]")]);
    test_parse!(
        "[3], (5), [17.1.89(4(1))(2)(a)(i)]",
        [
            afxd("[", 3, "]"),
            Comma,
            afxd("(", 5, ")"),
            Comma,
            afxd("[17.1.89(4(1))(", 2, ")(a)(i)]")
        ]
    );
    test_parse!("1998-VIII", [nn(1998), Hyphen, Roman(8, true)]);
    // Random extra text is parsed into units
    test_parse!(
        "2 - 5, 9, edition, iv",
        [
            nn(2),
            Hyphen,
            nn(5),
            Comma,
            nn(9),
            Str(", edition, iv".into())
        ],
        false
    );
}

#[test]
fn test_weird_affixes() {
    test_parse!("123N110", [afxd("123N", 110, "")]);
    // The leading zeroes should be included in the prefix
    test_parse!("0110", [afxd("0", 110, "")]);
    test_parse!("N0110", [afxd("N0", 110, "")]);
}

#[test]
fn test_numeric_escape() {
    test_parse!("3\\-B", [afxd("", 3, "-B")]);
}

#[test]
fn test_integer_overflow() {
    // https://github.com/cormacrelf/citeproc-rs/issues/93
    // This shouldn't panic when parsing an overflowing integer,
    // it should just see it as a string.
    test_parse!("071124114012001-???", @noparse);
}

#[test]
fn test_page_first() {
    assert_eq!(
        NumericValue::parse("2-5, 9").page_first().unwrap(),
        NumericValue::num(2)
    );
    assert_eq!(
        NumericValue::parse("e418-e427").page_first().unwrap(),
        NumericValue::Tokens("e418".into(), vec![afxd("e", 418, "")], true)
    );
    assert_eq!(
        NumericValue::parse("e123").page_first().unwrap(),
        NumericValue::Tokens("e123".into(), vec![afxd("e", 123, "")], true)
    );
    assert_eq!(
        NumericValue::parse("e000145").page_first().unwrap(),
        NumericValue::Tokens("e000145".into(), vec![afxd("e000", 145, "")], true)
    );
    assert_eq!(
        NumericValue::parse("S12-S15").page_first().unwrap(),
        NumericValue::Tokens("S12".into(), vec![afxd("S", 12, "")], true)
    );
    assert_eq!(
        NumericValue::parse("xiv-xx").page_first().unwrap(),
        NumericValue::Tokens("xiv".into(), vec![Roman(14, false)], true)
    );
    assert_eq!(
        NumericValue::parse("A-B").page_first().unwrap(),
        NumericValue::Str("A".into())
    );
    assert_eq!(
        NumericValue::parse("54\\-57").page_first().unwrap(),
        NumericValue::Tokens("54\\-57".into(), vec![afxd("54-", 57, "")], true)
    );
    assert_eq!(NumericValue::parse("").page_first(), None);
}

#[test]
fn test_citeproc_parse_numeric_and_locator_helpers() {
    assert!(is_multiple_str("1, 2"));
    assert!(is_multiple_str("Smith & Jones"));
    assert!(is_multiple_str("1 and 2"));
    assert!(is_multiple_str("1 bis 5"));
    assert!(!is_multiple_str("42"));

    assert!(is_numeric_str("123/456/789"));
    assert!(is_numeric_str("p. 5"));
    assert!(!is_numeric_str("2nd edition"));
    assert!(!is_numeric_str("WHO/EMP/2020.1"));
    assert!(!NumericValue::parse("WHO/EMP/2020.1").is_numeric());
    assert!(!NumericValue::parse("2020.1").is_numeric());
    assert!(!NumericValue::parse("[1.2.3]").is_numeric());
    assert!(NumericValue::parse("123/456/789").is_numeric());
    assert!(NumericValue::parse("2nd").is_numeric());

    let nv = NumericValue::parse("pp. 12-15");
    assert!(nv.is_numeric());
    assert!(nv.is_multiple(csl::NumberVariable::Locator));

    let segs = parse_locator_labels("sec. 4-5, p. 12", Some("page"));
    assert_eq!(segs.len(), 2);
    assert_eq!(segs[0].label.as_deref(), Some("section"));
    assert_eq!(segs[0].value, "4-5");
    assert!(segs[0].is_plural);
    assert_eq!(segs[1].label.as_deref(), Some("page"));
    assert_eq!(segs[1].value, "12");
}

#[test]
fn test_numeric_edge_cases() {
    // sep_and with localized and_term, tabs, comma+and, and empty and_term
    assert_eq!(
        num_tokens("1 et 2", "et"),
        Some(("", vec![nn(1), And, nn(2)]))
    );
    assert_eq!(
        num_tokens("1, et 2", "et"),
        Some(("", vec![nn(1), CommaAnd, nn(2)]))
    );
    assert_eq!(
        num_tokens("1 \tand\t 2", "et"),
        Some(("", vec![nn(1), And, nn(2)]))
    );
    assert_eq!(
        num_tokens("1\t and\t 2", "et"),
        Some(("", vec![afxd("", 1, "\t"), And, nn(2)]))
    );
    assert_eq!(
        num_tokens("1 ,\tand\t2", "et"),
        Some(("", vec![nn(1), CommaAnd, nn(2)]))
    );
    assert_eq!(
        num_tokens("1 and 2", ""),
        Some(("", vec![nn(1), And, nn(2)]))
    );
    assert_eq!(
        num_tokens("S12\u{2013}S15", "\u{2013}"),
        Some(("", vec![afxd("S", 12, ""), Hyphen, afxd("S", 15, "")]))
    );

    // Zero handling
    test_parse!("0", [nn(0)]);
    test_parse!("000", [nn(0)]);
    test_parse!("007", [afxd("00", 7, "")]);
    test_parse!("0a", [nn(0), Str("a".into())], false);

    // Backslash escapes for \, ' ', ,, &, -, \u{2013}
    test_parse!("3\\–B", [afxd("", 3, "–B")]);
    test_parse!("3\\ B", [afxd("", 3, " B")]);
    test_parse!("3\\,B", [afxd("", 3, ",B")]);
    test_parse!("3\\&B", [afxd("", 3, "&B")]);
    test_parse!("3\\\\B", [afxd("", 3, "\\B")]);
    test_parse!("3\\", [nn(3), Str("\\".into())], false);
    test_parse!("3\\a", [nn(3), Str("\\a".into())], false);
}

