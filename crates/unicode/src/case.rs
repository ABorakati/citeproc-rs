// Ported from ICU4X `icu_casemap` (`internals.rs`, `titlecase.rs` and
// `greek_to_me`), under the Unicode License v3.

//! Full Unicode case mapping, with the rules of each language.

use std::borrow::Cow;

use crate::props::Properties;
use crate::tables::{
    CASE_RECORDS, CASE_STRINGS, CASE_TOP, GREEK_1F00, GREEK_370, GREEK_EXTRAS,
};
use crate::trie;

/// The languages whose case rules differ.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CaseLocale {
    Root,
    Turkish,
    Lithuanian,
    Greek,
    Dutch,
    Armenian,
}

impl CaseLocale {
    /// The rules of a two-letter language code, in lowercase.
    pub fn of_language(language: &[u8]) -> Self {
        match language {
            b"tr" | b"az" => Self::Turkish,
            b"lt" => Self::Lithuanian,
            b"el" => Self::Greek,
            b"nl" => Self::Dutch,
            b"hy" => Self::Armenian,
            _ => Self::Root,
        }
    }
}

/// The column of `CASE_RECORDS`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Lower = 0,
    Upper = 1,
    Title = 2,
    Fold = 3,
    FoldTurkic = 4,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DotType {
    NoDot,
    SoftDotted,
    Above,
    OtherAccent,
}

/// What the tables say of one character.
#[derive(Clone, Copy)]
struct CaseData(u32);

impl CaseData {
    #[inline]
    fn of(c: char) -> Self {
        CaseData(trie::get_char(&CASE_TOP, c))
    }

    fn dot_type(self) -> DotType {
        match (self.0 >> 16) & 3 {
            0 => DotType::NoDot,
            1 => DotType::SoftDotted,
            2 => DotType::Above,
            _ => DotType::OtherAccent,
        }
    }

    fn is_cased(self) -> bool {
        self.0 & (1 << 18) != 0
    }

    fn is_ignorable(self) -> bool {
        self.0 & (1 << 19) != 0
    }

    /// Appends the mapping of `c`, whose data this is, taken on its own.
    #[inline]
    fn map(self, c: char, kind: Kind, out: &mut String) {
        let mapping = CASE_RECORDS[(self.0 & 0xFFFF) as usize][kind as usize];
        if mapping & (1 << 24) != 0 {
            out.push_str(CASE_STRINGS[(mapping & 0x00FF_FFFF) as usize]);
        } else {
            // A signed 24-bit distance to the mapped character.
            let delta = ((mapping << 8) as i32) >> 8;
            out.push(char::from_u32((c as i32 + delta) as u32).unwrap_or(c));
        }
    }
}

fn dot_type(c: char) -> DotType {
    CaseData::of(c).dot_type()
}

/// The text around the character being mapped.
#[derive(Clone, Copy)]
struct Context<'a> {
    before: &'a str,
    after: &'a str,
}

impl Context<'_> {
    fn preceded_by_soft_dotted(self) -> bool {
        for c in self.before.chars().rev() {
            match dot_type(c) {
                DotType::SoftDotted => return true,
                DotType::OtherAccent => continue,
                _ => return false,
            }
        }
        false
    }

    /// In a titlecased segment the `I` must not start the string.
    fn preceded_by_capital_i(self, i_must_not_start_string: bool) -> bool {
        let mut iter = self.before.chars().rev();
        while let Some(c) = iter.next() {
            if c == 'I' {
                return !i_must_not_start_string || iter.next().is_some();
            }
            if dot_type(c) != DotType::OtherAccent {
                break;
            }
        }
        false
    }

    fn preceded_by_cased_letter(self) -> bool {
        for c in self.before.chars().rev() {
            let data = CaseData::of(c);
            if !data.is_ignorable() {
                return data.is_cased();
            }
        }
        false
    }

    fn followed_by_cased_letter(self) -> bool {
        for c in self.after.chars() {
            let data = CaseData::of(c);
            if !data.is_ignorable() {
                return data.is_cased();
            }
        }
        false
    }

    fn followed_by_more_above(self) -> bool {
        for c in self.after.chars() {
            match dot_type(c) {
                DotType::Above => return true,
                DotType::OtherAccent => continue,
                _ => return false,
            }
        }
        false
    }

    fn followed_by_dot_above(self) -> bool {
        for c in self.after.chars() {
            if c == '\u{307}' {
                return true;
            }
            if dot_type(c) != DotType::OtherAccent {
                return false;
            }
        }
        false
    }
}

// Greek uppercasing drops accents and keeps or adds the dialytika.

const TONOS: char = '\u{0301}';
const DIALYTIKA: char = '\u{0308}';

#[derive(Clone, Copy, Default)]
struct GreekDiacritics {
    accented: bool,
    dialytika: bool,
    ypogegrammeni: bool,
}

#[derive(Clone, Copy)]
enum GreekLetter {
    /// The capital of the vowel, and the diacritics on it.
    Vowel(char, GreekDiacritics),
    Consonant { rho: bool },
}

fn greek_letter(c: char) -> Option<GreekLetter> {
    let code = c as usize;
    let packed = if (0x370..=0x3FF).contains(&code) {
        *GREEK_370.get(code - 0x370)?
    } else if (0x1f00..0x1fff).contains(&code) {
        *GREEK_1F00.get(code - 0x1f00)?
    } else {
        GREEK_EXTRAS.iter().find(|extra| extra.0 == c)?.1
    };
    if packed == 0 {
        None
    } else if packed & 0x80 != 0 {
        Some(GreekLetter::Consonant {
            rho: packed == 0x81,
        })
    } else {
        let vowel = match packed & 0b1111 {
            2 => 'Ε',
            3 => 'Η',
            4 => 'Ι',
            5 => 'Ο',
            6 => 'Υ',
            7 => 'Ω',
            8 => 'ϒ',
            _ => 'Α',
        };
        let diacritics = GreekDiacritics {
            accented: packed & 0x40 != 0,
            dialytika: packed & 0x20 != 0,
            ypogegrammeni: packed & 0x10 != 0,
        };
        Some(GreekLetter::Vowel(vowel, diacritics))
    }
}

/// Grave, acute, perispomeni and what looks like it.
fn is_greek_accent(c: char) -> bool {
    matches!(
        c,
        '\u{0300}' | TONOS | '\u{0342}' | '\u{0302}' | '\u{0303}' | '\u{0311}'
    )
}

/// Macron, breve, breathings and koronis.
fn is_greek_breathing_or_length(c: char) -> bool {
    matches!(c, '\u{0304}' | '\u{0306}' | '\u{0313}' | '\u{0314}' | '\u{0343}')
}

fn is_greek_diacritic_except_ypogegrammeni(c: char) -> bool {
    is_greek_accent(c) || is_greek_breathing_or_length(c) || matches!(c, DIALYTIKA | '\u{0344}')
}

impl GreekDiacritics {
    /// Adds the diacritics that `after` starts with.
    fn consume(&mut self, after: &str) {
        for c in after.chars() {
            match c {
                _ if is_greek_accent(c) => self.accented = true,
                '\u{0344}' => {
                    self.dialytika = true;
                    self.accented = true;
                }
                DIALYTIKA => self.dialytika = true,
                '\u{0345}' => self.ypogegrammeni = true,
                _ if is_greek_breathing_or_length(c) => (),
                _ => break,
            }
        }
    }
}

fn preceded_by_greek_letter(before: &str) -> bool {
    for c in before.chars().rev() {
        if is_greek_diacritic_except_ypogegrammeni(c) || c == '\u{0345}' {
            continue;
        }
        return greek_letter(c).is_some();
    }
    false
}

/// The vowel that `before` ends with: its own diacritics, and those that follow
/// it as combining characters.
fn preceding_greek_vowel(before: &str) -> Option<(GreekDiacritics, GreekDiacritics)> {
    let mut combining = GreekDiacritics::default();
    for c in before.chars().rev() {
        match c {
            _ if is_greek_accent(c) => combining.accented = true,
            '\u{0344}' => {
                combining.dialytika = true;
                combining.accented = true;
            }
            DIALYTIKA => combining.dialytika = true,
            _ if is_greek_breathing_or_length(c) => continue,
            _ => {
                return match greek_letter(c) {
                    Some(GreekLetter::Vowel(_, precomposed)) => Some((precomposed, combining)),
                    _ => None,
                };
            }
        }
    }
    None
}

/// Uppercases `c` by the Greek rules, or returns `false` if they don't cover it.
fn greek_upper(c: char, context: Context<'_>, out: &mut String) -> bool {
    if is_greek_diacritic_except_ypogegrammeni(c) && preceded_by_greek_letter(context.before) {
        return true;
    }
    match greek_letter(c) {
        Some(GreekLetter::Vowel(vowel, mut precomposed)) => {
            let mut diacritics = precomposed;
            diacritics.consume(context.after);
            // Add a dialytika to the second vowel of a pair that loses the
            // accent which told them apart.
            if !diacritics.dialytika && (vowel == 'Ι' || vowel == 'Υ') {
                if let Some((own, combining)) = preceding_greek_vowel(context.before) {
                    if !combining.dialytika && !own.dialytika {
                        if combining.accented {
                            diacritics.dialytika = true;
                        } else {
                            precomposed.dialytika = own.accented;
                        }
                    }
                }
            }
            match vowel {
                'Η' => {
                    // The disjunctive "or" keeps its accent.
                    if diacritics.accented
                        && !context.followed_by_cased_letter()
                        && !context.preceded_by_cased_letter()
                        && !diacritics.ypogegrammeni
                    {
                        if precomposed.accented {
                            out.push('Ή');
                        } else {
                            out.push('Η');
                            out.push(TONOS);
                        }
                    } else {
                        out.push('Η');
                    }
                }
                'Ι' if precomposed.dialytika => {
                    diacritics.dialytika = false;
                    out.push('Ϊ');
                }
                'Υ' if precomposed.dialytika => {
                    diacritics.dialytika = false;
                    out.push('Ϋ');
                }
                _ => out.push(vowel),
            }
            if diacritics.dialytika {
                out.push(DIALYTIKA);
            }
            if precomposed.ypogegrammeni {
                out.push('Ι');
            }
            true
        }
        Some(GreekLetter::Consonant { rho: true }) => {
            out.push('Ρ');
            true
        }
        _ => false,
    }
}

/// Appends the lowercase, uppercase or (in a titlecased segment) titlecase
/// mapping of `c` in its context.
fn map_in_context(
    c: char,
    context: Context<'_>,
    locale: CaseLocale,
    kind: Kind,
    in_title: bool,
    out: &mut String,
) {
    if kind == Kind::Lower {
        if locale == CaseLocale::Lithuanian {
            let dotted = match c {
                'I' if context.followed_by_more_above() => Some("i\u{307}"),
                'J' if context.followed_by_more_above() => Some("j\u{307}"),
                '\u{12e}' if context.followed_by_more_above() => Some("\u{12f}\u{307}"),
                '\u{cc}' => Some("i\u{307}\u{300}"),
                '\u{cd}' => Some("i\u{307}\u{301}"),
                '\u{128}' => Some("i\u{307}\u{303}"),
                _ => None,
            };
            if let Some(dotted) = dotted {
                out.push_str(dotted);
                return;
            }
        }
        if locale == CaseLocale::Turkish {
            if c == '\u{130}' {
                out.push('i');
                return;
            } else if c == '\u{307}' && context.preceded_by_capital_i(in_title) {
                return;
            } else if c == 'I' && !context.followed_by_dot_above() {
                out.push('\u{131}');
                return;
            }
        }
        if c == '\u{130}' {
            out.push_str("i\u{307}");
            return;
        }
        if c == '\u{3a3}'
            && context.preceded_by_cased_letter()
            && !context.followed_by_cased_letter()
        {
            out.push('\u{3c2}');
            return;
        }
    } else {
        if locale == CaseLocale::Turkish && c == 'i' {
            out.push('İ');
            return;
        }
        if locale == CaseLocale::Lithuanian && c == '\u{307}' && context.preceded_by_soft_dotted() {
            return;
        }
        if c == 'և' {
            out.push_str(match (locale, in_title) {
                (CaseLocale::Armenian, false) => "ԵՎ",
                (CaseLocale::Armenian, true) => "Եվ",
                (_, false) => "ԵՒ",
                (_, true) => "Եւ",
            });
            return;
        }
    }
    CaseData::of(c).map(c, kind, out);
}

fn borrow_if_same(src: &str, out: String) -> Cow<'_, str> {
    if out == src {
        Cow::Borrowed(src)
    } else {
        Cow::Owned(out)
    }
}

fn map_all(src: &str, locale: CaseLocale, kind: Kind) -> Cow<'_, str> {
    let greek = locale == CaseLocale::Greek && kind == Kind::Upper;
    let mut out = String::with_capacity(src.len());
    for (i, c) in src.char_indices() {
        let context = Context {
            before: &src[..i],
            after: &src[i + c.len_utf8()..],
        };
        if greek && greek_upper(c, context, &mut out) {
            continue;
        }
        map_in_context(c, context, locale, kind, false, &mut out);
    }
    borrow_if_same(src, out)
}

pub(crate) fn lowercase(src: &str, locale: CaseLocale) -> Cow<'_, str> {
    map_all(src, locale, Kind::Lower)
}

pub(crate) fn uppercase(src: &str, locale: CaseLocale) -> Cow<'_, str> {
    map_all(src, locale, Kind::Upper)
}

/// Full case folding; `turkic` selects the dotted and dotless i of `tr`/`az`.
pub(crate) fn fold(src: &str, turkic: bool) -> Cow<'_, str> {
    let kind = if turkic { Kind::FoldTurkic } else { Kind::Fold };
    let mut out = String::with_capacity(src.len());
    for c in src.chars() {
        CaseData::of(c).map(c, kind, &mut out);
    }
    borrow_if_same(src, out)
}

const ACUTE: char = '\u{301}';

/// The number of characters of an `ij` digraph that starts `s`, both letters of
/// which Dutch titlecases.
fn dutch_ij_length(s: &str) -> Option<usize> {
    let mut chars = s.chars();
    let (rest, has_acute, count) = match chars.next() {
        Some('i' | 'I') => {
            let rest = chars.as_str();
            if chars.next() == Some(ACUTE) {
                (chars.as_str(), true, 2)
            } else {
                (rest, false, 1)
            }
        }
        Some('í' | 'Í') => (chars.as_str(), true, 1),
        _ => return None,
    };

    let mut chars = rest.chars();
    if !matches!(chars.next(), Some('j' | 'J')) {
        return None;
    }
    let mut j_has_acute = false;
    for c in chars {
        if c == ACUTE {
            j_has_acute = true;
            continue;
        }
        match dot_type(c) {
            DotType::NoDot | DotType::SoftDotted => break,
            _ => return None,
        }
    }
    // Both acute, or neither.
    if j_has_acute == has_acute {
        Some(count + 1)
    } else {
        None
    }
}

/// Titlecases the first letter, number, symbol or private use character of
/// `src` and lowercases what follows it.
pub(crate) fn titlecase(src: &str, locale: CaseLocale) -> Cow<'_, str> {
    let head = src
        .char_indices()
        .find(|(_, c)| Properties::of(*c).is_title_head())
        .map_or(src.len(), |(i, _)| i);
    let rest = &src[head..];
    let mut out = String::with_capacity(src.len());
    out.push_str(&src[..head]);
    let mut dutch = if locale == CaseLocale::Dutch {
        dutch_ij_length(rest)
    } else {
        None
    };
    let mut kind = Kind::Title;
    for (i, c) in rest.char_indices() {
        let context = Context {
            before: &rest[..i],
            after: &rest[i + c.len_utf8()..],
        };
        map_in_context(c, context, locale, kind, true, &mut out);
        if let Some(count) = dutch {
            if count > 1 {
                dutch = Some(count - 1);
                continue;
            }
            dutch = None;
        }
        kind = Kind::Lower;
    }
    borrow_if_same(src, out)
}
