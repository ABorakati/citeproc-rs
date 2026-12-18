// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2018 Corporation for Digital Scholarship

use super::MonthForm;
use crate::error::*;
use crate::version::Features;
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};
use std::str::FromStr;

use super::attr::{EnumGetAttribute, EnumParseError, EnumProperty, GetAttribute};
use super::variables::{NameVariable, NumberVariable};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum TextTermSelector {
    Simple(SimpleTermSelector),
    Gendered(GenderedTermSelector),
    Role(RoleTermSelector),
    /// `<text term="ordinal"/>`, `ordinal-NN` and `long-ordinal-NN`: looked up by name only, like
    /// any other term (citeproc-js `getTerm`). The suffix selection machinery used by
    /// `<number form="ordinal">` is not involved.
    Ordinal(OrdinalTerm),
}

// It's awkward to check if a term is equal to a TTS. So implement PartialEq for some convenient
// `tts == MiscTerm::NoDate` etc

macro_rules! tts_eq {
    ($Term:ident, |$t:ident| $SelPat:pat => $eq:expr) => {
        impl PartialEq<$Term> for TextTermSelector {
            fn eq(&self, $t: &$Term) -> bool {
                match self {
                    $SelPat => $eq,
                    _ => false,
                }
            }
        }
    };
}

tts_eq!(MiscTerm, |x| Self::Simple(SimpleTermSelector::Misc(t, _)) => x == t);
tts_eq!(Category, |x| Self::Simple(SimpleTermSelector::Category(t, _)) => x == t);
tts_eq!(QuoteTerm, |x| Self::Simple(SimpleTermSelector::Quote(t)) => x == t);
tts_eq!(NumberVariable, |x| Self::Gendered(GenderedTermSelector::Number(t, _)) => x == t);
tts_eq!(LocatorType, |x| Self::Gendered(GenderedTermSelector::Locator(t, _)) => x == t);
tts_eq!(MonthTerm, |x| Self::Gendered(GenderedTermSelector::Month(t, _)) => x == t);
tts_eq!(SeasonTerm, |x| Self::Gendered(GenderedTermSelector::Season(t, _)) => x == t);
tts_eq!(RoleTerm, |x| Self::Role(RoleTermSelector(t, _)) => x == t);

pub enum AnyTermName {
    Number(NumberVariable),
    Month(MonthTerm),
    Loc(LocatorType),

    Misc(MiscTerm),
    Category(Category),
    Season(SeasonTerm),
    Quote(QuoteTerm),

    Role(RoleTerm),

    Ordinal(OrdinalTerm),

    /// CSL-M numbered custom terms (`number-00` .. `number-99`)
    Numbered(u8),
}

impl EnumGetAttribute for MonthTerm {}
impl EnumGetAttribute for LocatorType {}
impl EnumGetAttribute for MiscTerm {}
impl EnumGetAttribute for Category {}
impl EnumGetAttribute for SeasonTerm {}
impl EnumGetAttribute for QuoteTerm {}
impl EnumGetAttribute for RoleTerm {}
impl EnumGetAttribute for OrdinalTerm {}
impl EnumGetAttribute for OrdinalMatch {}
impl EnumGetAttribute for Gender {}
impl EnumGetAttribute for TermForm {}
impl EnumGetAttribute for TermFormExtended {}
impl EnumGetAttribute for TermPlurality {}

impl AnyTermName {
    fn lookup_exact(s: &str, features: &Features) -> Option<Self> {
        if let Ok(v) = MiscTerm::get_attr(s, features) {
            return Some(AnyTermName::Misc(v));
        } else if let Ok(v) = MonthTerm::get_attr(s, features) {
            return Some(AnyTermName::Month(v));
        } else if let Ok(v) = NumberVariable::get_attr(s, features) {
            return Some(AnyTermName::Number(v));
        } else if let Ok(v) = LocatorType::get_attr(s, features) {
            return Some(AnyTermName::Loc(v));
        } else if let Ok(v) = SeasonTerm::get_attr(s, features) {
            return Some(AnyTermName::Season(v));
        } else if let Ok(v) = QuoteTerm::get_attr(s, features) {
            return Some(AnyTermName::Quote(v));
        } else if let Ok(v) = RoleTerm::get_attr(s, features) {
            return Some(AnyTermName::Role(v));
        } else if let Ok(v) = OrdinalTerm::get_attr(s, features) {
            return Some(AnyTermName::Ordinal(v));
        } else if let Ok(v) = Category::get_attr(s, features) {
            return Some(AnyTermName::Category(v));
        } else if let Some(rest) = s.strip_prefix("number-") {
            if let Ok(n) = rest.parse::<u8>() {
                return Some(AnyTermName::Numbered(n));
            }
        }
        None
    }
}

impl GetAttribute for AnyTermName {
    fn get_attr(s: &str, features: &Features) -> Result<Self, UnknownAttributeValue> {
        if let Some(v) = Self::lookup_exact(s, features) {
            return Ok(v);
        }
        if s.bytes().any(|b| b.is_ascii_uppercase()) {
            let lower = s.to_ascii_lowercase();
            if let Some(v) = Self::lookup_exact(&lower, features) {
                return Ok(v);
            }
        }
        Err(UnknownAttributeValue::new(s))
    }
}

/// TermSelector is used
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum SimpleTermSelector {
    Misc(MiscTerm, TermFormExtended),
    Category(Category, TermForm),
    Quote(QuoteTerm),
    /// CSL-M numbered custom terms (`number-00` .. `number-99`)
    Numbered(u8, TermFormExtended),
}

impl SimpleTermSelector {
    pub fn fallback(self) -> Box<dyn Iterator<Item = Self>> {
        match self {
            SimpleTermSelector::Misc(t, form) => {
                Box::new(form.fallback().map(move |x| SimpleTermSelector::Misc(t, x)))
            }
            SimpleTermSelector::Category(t, form) => Box::new(
                form.fallback()
                    .map(move |x| SimpleTermSelector::Category(t, x)),
            ),
            SimpleTermSelector::Quote(t) => Box::new(
                // Quotes don't do fallback. Not spec'd, but what on earth is the long form of a
                // close quote mark? "', she said sarcastically."?
                std::iter::once(SimpleTermSelector::Quote(t)),
            ),
            SimpleTermSelector::Numbered(n, form) => Box::new(
                form.fallback()
                    .map(move |x| SimpleTermSelector::Numbered(n, x)),
            ),
        }
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct OrdinalTermSelector(pub OrdinalTerm, pub Gender);

struct OrdinalTermIter(Option<OrdinalTerm>);

impl Iterator for OrdinalTermIter {
    type Item = OrdinalTerm;
    fn next(&mut self) -> Option<Self::Item> {
        let next = if let Some(x) = self.0 {
            match x {
                // The end
                OrdinalTerm::Ordinal => None,
                // Second last
                OrdinalTerm::Mod100(_, OrdinalMatch::LastDigit) => Some(OrdinalTerm::Ordinal),
                OrdinalTerm::Mod100(n, OrdinalMatch::LastTwoDigits) => {
                    Some(OrdinalTerm::Mod100(n % 10, OrdinalMatch::LastDigit))
                }
                // `whole-number` carries the complete number, which only ever matches a term
                // with exactly that number. The next level is keyed by its last two digits.
                OrdinalTerm::Mod100(n, OrdinalMatch::WholeNumber) => {
                    Some(OrdinalTerm::Mod100(n % 100, OrdinalMatch::LastTwoDigits))
                }
                // The rest are LongOrdinal*, which should fall back with LongOrdinal01 -> Mod100(1), etc.
                t => Some(OrdinalTerm::Mod100(t.to_number(), OrdinalMatch::WholeNumber)),
            }
        } else {
            None
        };
        mem::replace(&mut self.0, next)
    }
}

impl OrdinalTerm {
    pub fn fallback(self) -> impl Iterator<Item = Self> {
        OrdinalTermIter(Some(self))
    }
}

impl OrdinalTermSelector {
    /// Gender fallbacks in citeproc-js order. `terms[name]` without a plain form is filled from
    /// the feminine form, else the masculine one (JS:9591-9616, locale loading), so a plain
    /// lookup of `ordinal` or `long-ordinal-NN` finds a gendered-only term. The `ordinal-NN`
    /// (`Mod100`) terms are matched through `ordinals101` for the requested gender and
    /// `neuter` only (JS:20013-20025), so they get no such fallback.
    pub fn fallback(self) -> impl Iterator<Item = OrdinalTermSelector> {
        let OrdinalTermSelector(term, gender) = self;
        term.fallback().flat_map(move |term| {
            let plain_filled = !matches!(term, OrdinalTerm::Mod100(..));
            let mut genders = vec![gender, Gender::Neuter];
            if plain_filled {
                genders.push(Gender::Feminine);
                genders.push(Gender::Masculine);
            }
            genders
                .into_iter()
                .map(move |g| OrdinalTermSelector(term, g))
        })
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum GenderedTermSelector {
    /// Edition is the only MiscTerm that can have a gender, so it's here instead
    Number(NumberVariable, TermForm),
    Locator(LocatorType, TermForm),
    Month(MonthTerm, TermForm),
    Season(SeasonTerm, TermForm),
}

impl GenderedTermSelector {
    pub fn from_number_variable(
        loc_type: Option<LocatorType>,
        var: NumberVariable,
        form: TermForm,
    ) -> Option<GenderedTermSelector> {
        match var {
            NumberVariable::Locator => match loc_type {
                None => None,
                Some(l) => Some(GenderedTermSelector::Locator(l, form)),
            },
            v => Some(GenderedTermSelector::Number(v, form)),
        }
    }

    pub fn from_month_u32(month_or_season: u32, form: MonthForm) -> Option<Self> {
        let term_form = match form {
            MonthForm::Long => TermForm::Long,
            MonthForm::Short => TermForm::Short,
            // Not going to be using the terms anyway
            _ => return None,
        };
        if month_or_season == 0 || month_or_season > 16 {
            return None;
        }
        let sel = if month_or_season > 12 {
            // it's a season; 1 -> Spring, etc
            let season = month_or_season - 12;
            GenderedTermSelector::Season(
                match season {
                    1 => SeasonTerm::Season01,
                    2 => SeasonTerm::Season02,
                    3 => SeasonTerm::Season03,
                    4 => SeasonTerm::Season04,
                    _ => return None,
                },
                term_form,
            )
        } else {
            GenderedTermSelector::Month(
                MonthTerm::from_u32(month_or_season).expect("we know it's a month now"),
                term_form,
            )
        };
        Some(sel)
    }

    pub fn normalise(self) -> Self {
        use GenderedTermSelector::*;
        match self {
            Number(NumberVariable::Page, x) => Locator(LocatorType::Page, x),
            Number(NumberVariable::Issue, x) => Locator(LocatorType::Issue, x),
            Number(NumberVariable::Volume, x) => Locator(LocatorType::Volume, x),
            Number(NumberVariable::Part, x) | Number(NumberVariable::PartNumber, x) => {
                Locator(LocatorType::Part, x)
            }
            Number(NumberVariable::PrintingNumber, x) => Number(NumberVariable::Printing, x),
            Number(NumberVariable::Section, x) => Locator(LocatorType::Section, x),
            Number(NumberVariable::Supplement, x)
            | Number(NumberVariable::SupplementNumber, x) => Locator(LocatorType::Supplement, x),
            Locator(LocatorType::Version, x) => Number(NumberVariable::Version, x),
            g => g,
        }
    }

    pub fn fallback(self) -> Box<dyn Iterator<Item = Self>> {
        match self {
            GenderedTermSelector::Number(t, form) => Box::new(
                form.fallback()
                    .map(move |x| GenderedTermSelector::Number(t, x)),
            ),
            GenderedTermSelector::Locator(t, form) => Box::new(
                form.fallback()
                    .map(move |x| GenderedTermSelector::Locator(t, x)),
            ),
            GenderedTermSelector::Month(t, form) => Box::new(
                form.fallback()
                    .map(move |x| GenderedTermSelector::Month(t, x)),
            ),
            GenderedTermSelector::Season(t, form) => Box::new(
                form.fallback()
                    .map(move |x| GenderedTermSelector::Season(t, x)),
            ),
        }
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct RoleTermSelector(pub RoleTerm, pub TermFormExtended);

impl RoleTermSelector {
    pub fn fallback(self) -> Box<dyn Iterator<Item = Self>> {
        Box::new(self.1.fallback().map(move |x| RoleTermSelector(self.0, x)))
    }
    pub fn from_name_variable(var: NameVariable, form: TermFormExtended) -> Option<Self> {
        let term = RoleTerm::from_name_var(var);
        term.map(|t| RoleTermSelector(t, form))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenderedTerm(pub TermPlurality, pub Gender);

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum TermForm {
    Long,
    Short,
    Symbol,
    Verb,
    VerbShort,
    /// CSL-M static form (e.g. `<label variable="locator" form="static"/>`)
    Static,
}

impl TermForm {
    pub const fn as_str(&self) -> &'static str {
        match self {
            TermForm::Long => "long",
            TermForm::Short => "short",
            TermForm::Symbol => "symbol",
            TermForm::Verb => "verb",
            TermForm::VerbShort => "verb-short",
            TermForm::Static => "static",
        }
    }
}

impl AsRef<str> for TermForm {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl FromStr for TermForm {
    type Err = EnumParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "long" => Ok(TermForm::Long),
            "short" => Ok(TermForm::Short),
            "symbol" => Ok(TermForm::Symbol),
            "verb" => Ok(TermForm::Verb),
            "verb-short" => Ok(TermForm::VerbShort),
            "static" => Ok(TermForm::Static),
            _ => Err(EnumParseError::VariantNotFound),
        }
    }
}

impl EnumProperty for TermForm {}

impl Default for TermForm {
    fn default() -> Self {
        TermForm::Long
    }
}

pub struct TermFallbackIter(Option<TermForm>);

impl TermForm {
    pub fn fallback(self) -> TermFallbackIter {
        TermFallbackIter(Some(self))
    }
}

impl Iterator for TermFallbackIter {
    type Item = TermForm;
    fn next(&mut self) -> Option<TermForm> {
        use self::TermForm::*;
        let next = match self.0 {
            Some(VerbShort) => Some(Verb),
            Some(Verb) => Some(Long),
            Some(Static) => Some(Long),
            Some(Symbol) => Some(Short),
            Some(Short) => Some(Long),
            _ => None,
        };
        mem::replace(&mut self.0, next)
    }
}
/// Includes the extra Verb and VerbShort variants
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum TermFormExtended {
    Long,
    Short,
    Symbol,
    Verb,
    VerbShort,
    /// CSL-M static form
    Static,
}

impl TermFormExtended {
    pub const fn as_str(&self) -> &'static str {
        match self {
            TermFormExtended::Long => "long",
            TermFormExtended::Short => "short",
            TermFormExtended::Symbol => "symbol",
            TermFormExtended::Verb => "verb",
            TermFormExtended::VerbShort => "verb-short",
            TermFormExtended::Static => "static",
        }
    }
}

impl AsRef<str> for TermFormExtended {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl FromStr for TermFormExtended {
    type Err = EnumParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "long" => Ok(TermFormExtended::Long),
            "short" => Ok(TermFormExtended::Short),
            "symbol" => Ok(TermFormExtended::Symbol),
            "verb" => Ok(TermFormExtended::Verb),
            "verb-short" => Ok(TermFormExtended::VerbShort),
            "static" => Ok(TermFormExtended::Static),
            _ => Err(EnumParseError::VariantNotFound),
        }
    }
}

impl EnumProperty for TermFormExtended {}

impl Default for TermFormExtended {
    fn default() -> Self {
        TermFormExtended::Long
    }
}

pub struct TermFallbackExtendedIter(Option<TermFormExtended>);

impl TermFormExtended {
    pub fn fallback(self) -> TermFallbackExtendedIter {
        TermFallbackExtendedIter(Some(self))
    }
}

use std::mem;

impl Iterator for TermFallbackExtendedIter {
    type Item = TermFormExtended;
    fn next(&mut self) -> Option<TermFormExtended> {
        use self::TermFormExtended::*;
        let next = match self.0 {
            Some(VerbShort) => Some(Verb),
            Some(Symbol) => Some(Short),
            Some(Verb) => Some(Long),
            Some(Static) => Some(Long),
            Some(Short) => Some(Long),
            _ => None,
        };
        mem::replace(&mut self.0, next)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TermPlurality {
    Pluralized { single: String, multiple: String },
    Invariant(String),
}

impl TermPlurality {
    pub const fn as_str(&self) -> &'static str {
        match self {
            TermPlurality::Pluralized { .. } => "pluralized",
            TermPlurality::Invariant(..) => "invariant",
        }
    }
}

impl AsRef<str> for TermPlurality {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl FromStr for TermPlurality {
    type Err = EnumParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "pluralized" => Ok(TermPlurality::Pluralized { single: Default::default(), multiple: Default::default() }),
            "invariant" => Ok(TermPlurality::Invariant(Default::default())),
            _ => Err(EnumParseError::VariantNotFound),
        }
    }
}

impl EnumProperty for TermPlurality {}

impl TermPlurality {
    pub fn get(&self, plural: bool) -> &str {
        if plural {
            self.plural()
        } else {
            self.singular()
        }
    }
    pub fn plural(&self) -> &str {
        match self {
            TermPlurality::Invariant(s) => &s,
            TermPlurality::Pluralized { multiple, .. } => &multiple,
        }
    }
    pub fn singular(&self) -> &str {
        match self {
            TermPlurality::Invariant(s) => &s,
            TermPlurality::Pluralized { single, .. } => &single,
        }
    }
    pub fn no_plural_allowed(&self) -> Option<&str> {
        match self {
            TermPlurality::Invariant(s) => Some(&s),
            _ => None,
        }
    }
}

/// Represents a gender for the purpose of *defining* or *selecting* a term.
///
/// `gender="feminine"` is an output property of a term:
///
///   * you only define `<term name="edition">` once per locale, and that localization has a
///   specific gender.
///
/// `gender-form="feminine"` is part of the selector:
///
///   * you can define multiple `<term name="ordinal-01">`s, each with a different `gender-form`,
///   such that when the style needs an ordinal with a specific gender, it can fetch one.
///
/// So, for `{ "issue": 1 }`:
///
/// ```xml
/// <term name="issue" gender="feminine">issue</term>
/// <term name="ordinal-01" gender-form="feminine">FFF</term>
/// <term name="ordinal-01" gender-form="masculine">MMM</term>
/// ...
/// <number variable="issue" form="ordinal" suffix=" " />
/// <label variable="issue" />
/// ```

/// Produces `1FFF issue`, because:
///
/// 1. `cs:number` wants to render the number `1` as an ordinal, so it needs to know the underlying
///    gender of the variable's associated noun.
/// 2. `cs:number` looks up `GenderedTermSelector::Locator(LocatorType::Issue, TermForm::Long)` and
///    gets back `GenderedTerm(TermPlurality::Invariant("issue"), Gender::Feminine)`
/// 3. It then needs an ordinal to match `Gender::Feminine`, so it looks up, in order:
///
///    1. `OrdinalTermSelector(Mod100(1), Feminine, LastDigit)` and finds a match with content
///       `FFF`.
///    2. Would also look up OridnalMatch::LastTwoDigits Neuter
///
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum Gender {
    Masculine,
    Feminine,
    /// (Neuter is the default if left unspecified)
    Neuter,
}

impl Gender {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Gender::Masculine => "masculine",
            Gender::Feminine => "feminine",
            Gender::Neuter => "neuter",
        }
    }
}

impl AsRef<str> for Gender {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl FromStr for Gender {
    type Err = EnumParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "masculine" => Ok(Gender::Masculine),
            "feminine" => Ok(Gender::Feminine),
            "neuter" => Ok(Gender::Neuter),
            _ => Err(EnumParseError::VariantNotFound),
        }
    }
}

impl EnumProperty for Gender {}

impl Default for Gender {
    fn default() -> Self {
        Gender::Neuter
    }
}

/// [Spec](https://docs.citationstyles.org/en/stable/specification.html#ordinal-suffixes)
/// LastTwoDigits is the default
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum OrdinalMatch {
    /// Default for `Mod100(n) if n < 10`. Matches 9, 29, 109, 129.
    LastDigit,
    /// Default for `Mod100(n) if n >= 10`. Matches 9, 109.
    LastTwoDigits,
    /// Not a default. Matches 9.
    WholeNumber,
}

impl OrdinalMatch {
    pub const fn as_str(&self) -> &'static str {
        match self {
            OrdinalMatch::LastDigit => "last-digit",
            OrdinalMatch::LastTwoDigits => "last-two-digits",
            OrdinalMatch::WholeNumber => "whole-number",
        }
    }
}

impl AsRef<str> for OrdinalMatch {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl FromStr for OrdinalMatch {
    type Err = EnumParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "last-digit" => Ok(OrdinalMatch::LastDigit),
            "last-two-digits" => Ok(OrdinalMatch::LastTwoDigits),
            "whole-number" => Ok(OrdinalMatch::WholeNumber),
            _ => Err(EnumParseError::VariantNotFound),
        }
    }
}

impl EnumProperty for OrdinalMatch {}

impl Default for OrdinalMatch {
    fn default() -> Self {
        OrdinalMatch::LastDigit
    }
}

/// [Spec](https://docs.citationstyles.org/en/stable/specification.html#locators)
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
#[non_exhaustive]
#[repr(u32)]
pub enum LocatorType {
    Book,
    Chapter,
    Column,
    Figure,
    Folio,
    Issue,
    Line,
    Note,
    Opus,
    Page,
    Paragraph,
    Part,
    Section,
    // hyphenated is when it's a variable matcher, spaced is as a term name
    #[cfg_attr(feature = "serde", serde(rename = "sub-verbo", alias = "sub verbo"))]
    SubVerbo,
    Verse,
    Volume,

    // CSL 1.0.2 locators
    Act,
    Appendix,
    ArticleLocator,
    Canon,
    Elocation,
    Equation,
    Rule,
    Scene,
    Supplement,
    Table,
    Timestamp,
    TitleLocator,

    // CSL-M / legal locators (un-gated)
    Article,
    Subparagraph,
    Subsection,
    Schedule,
    Title,
    Unpublished,
    Addendum,
    Amendment,
    Annotation,
    Bibliography,
    Clause,
    Comment,
    Decision,
    Department,
    Example,
    Field,
    Hypothetical,
    Illustration,
    Introduction,
    Preamble,
    Principle,
    Publication,
    Randnummer,
    #[cfg_attr(feature = "serde", serde(rename = "series", alias = "series,"))]
    Series,
    Subchapter,
    Subdivision,
    Version,
}

impl LocatorType {
    pub const fn as_str(&self) -> &'static str {
        match self {
            LocatorType::Book => "book",
            LocatorType::Chapter => "chapter",
            LocatorType::Column => "column",
            LocatorType::Figure => "figure",
            LocatorType::Folio => "folio",
            LocatorType::Issue => "issue",
            LocatorType::Line => "line",
            LocatorType::Note => "note",
            LocatorType::Opus => "opus",
            LocatorType::Page => "page",
            LocatorType::Paragraph => "paragraph",
            LocatorType::Part => "part",
            LocatorType::Section => "section",
            LocatorType::SubVerbo => "sub verbo",
            LocatorType::Verse => "verse",
            LocatorType::Volume => "volume",
            LocatorType::Act => "act",
            LocatorType::Appendix => "appendix",
            LocatorType::ArticleLocator => "article-locator",
            LocatorType::Canon => "canon",
            LocatorType::Elocation => "elocation",
            LocatorType::Equation => "equation",
            LocatorType::Rule => "rule",
            LocatorType::Scene => "scene",
            LocatorType::Supplement => "supplement",
            LocatorType::Table => "table",
            LocatorType::Timestamp => "timestamp",
            LocatorType::TitleLocator => "title-locator",
            LocatorType::Article => "article",
            LocatorType::Subparagraph => "subparagraph",
            LocatorType::Subsection => "subsection",
            LocatorType::Schedule => "schedule",
            LocatorType::Title => "title",
            LocatorType::Unpublished => "unpublished",
            LocatorType::Addendum => "addendum",
            LocatorType::Amendment => "amendment",
            LocatorType::Annotation => "annotation",
            LocatorType::Bibliography => "bibliography",
            LocatorType::Clause => "clause",
            LocatorType::Comment => "comment",
            LocatorType::Decision => "decision",
            LocatorType::Department => "department",
            LocatorType::Example => "example",
            LocatorType::Field => "field",
            LocatorType::Hypothetical => "hypothetical",
            LocatorType::Illustration => "illustration",
            LocatorType::Introduction => "introduction",
            LocatorType::Preamble => "preamble",
            LocatorType::Principle => "principle",
            LocatorType::Publication => "publication",
            LocatorType::Randnummer => "randnummer",
            LocatorType::Series => "series,",
            LocatorType::Subchapter => "subchapter",
            LocatorType::Subdivision => "subdivision",
            LocatorType::Version => "version",
        }
    }
}

impl AsRef<str> for LocatorType {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl FromStr for LocatorType {
    type Err = EnumParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "book" => Ok(LocatorType::Book),
            "chapter" => Ok(LocatorType::Chapter),
            "column" => Ok(LocatorType::Column),
            "figure" => Ok(LocatorType::Figure),
            "folio" => Ok(LocatorType::Folio),
            "issue" => Ok(LocatorType::Issue),
            "line" => Ok(LocatorType::Line),
            "note" => Ok(LocatorType::Note),
            "opus" => Ok(LocatorType::Opus),
            "page" => Ok(LocatorType::Page),
            "paragraph" => Ok(LocatorType::Paragraph),
            "part" => Ok(LocatorType::Part),
            "section" => Ok(LocatorType::Section),
            "sub-verbo" | "sub verbo" => Ok(LocatorType::SubVerbo),
            "verse" => Ok(LocatorType::Verse),
            "volume" => Ok(LocatorType::Volume),
            "act" => Ok(LocatorType::Act),
            "appendix" => Ok(LocatorType::Appendix),
            "article-locator" => Ok(LocatorType::ArticleLocator),
            "canon" => Ok(LocatorType::Canon),
            "elocation" => Ok(LocatorType::Elocation),
            "equation" => Ok(LocatorType::Equation),
            "rule" => Ok(LocatorType::Rule),
            "scene" => Ok(LocatorType::Scene),
            "supplement" => Ok(LocatorType::Supplement),
            "table" => Ok(LocatorType::Table),
            "timestamp" => Ok(LocatorType::Timestamp),
            "title-locator" => Ok(LocatorType::TitleLocator),
            "article" => Ok(LocatorType::Article),
            "subparagraph" => Ok(LocatorType::Subparagraph),
            "subsection" => Ok(LocatorType::Subsection),
            "schedule" => Ok(LocatorType::Schedule),
            "title" => Ok(LocatorType::Title),
            "unpublished" => Ok(LocatorType::Unpublished),
            "addendum" => Ok(LocatorType::Addendum),
            "amendment" => Ok(LocatorType::Amendment),
            "annotation" => Ok(LocatorType::Annotation),
            "bibliography" => Ok(LocatorType::Bibliography),
            "clause" => Ok(LocatorType::Clause),
            "comment" => Ok(LocatorType::Comment),
            "decision" => Ok(LocatorType::Decision),
            "department" => Ok(LocatorType::Department),
            "example" => Ok(LocatorType::Example),
            "field" => Ok(LocatorType::Field),
            "hypothetical" => Ok(LocatorType::Hypothetical),
            "illustration" => Ok(LocatorType::Illustration),
            "introduction" => Ok(LocatorType::Introduction),
            "preamble" => Ok(LocatorType::Preamble),
            "principle" => Ok(LocatorType::Principle),
            "publication" => Ok(LocatorType::Publication),
            "randnummer" => Ok(LocatorType::Randnummer),
            "series" | "series," => Ok(LocatorType::Series),
            "subchapter" => Ok(LocatorType::Subchapter),
            "subdivision" => Ok(LocatorType::Subdivision),
            "version" => Ok(LocatorType::Version),
            _ => Err(EnumParseError::VariantNotFound),
        }
    }
}

impl EnumProperty for LocatorType {}

impl Default for LocatorType {
    fn default() -> Self {
        LocatorType::Page
    }
}

/// [Spec](https://docs.citationstyles.org/en/stable/specification.html#quotes)
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum QuoteTerm {
    OpenQuote,
    CloseQuote,
    OpenInnerQuote,
    CloseInnerQuote,
}

impl QuoteTerm {
    pub const fn as_str(&self) -> &'static str {
        match self {
            QuoteTerm::OpenQuote => "open-quote",
            QuoteTerm::CloseQuote => "close-quote",
            QuoteTerm::OpenInnerQuote => "open-inner-quote",
            QuoteTerm::CloseInnerQuote => "close-inner-quote",
        }
    }
}

impl AsRef<str> for QuoteTerm {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl FromStr for QuoteTerm {
    type Err = EnumParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "open-quote" => Ok(QuoteTerm::OpenQuote),
            "close-quote" => Ok(QuoteTerm::CloseQuote),
            "open-inner-quote" => Ok(QuoteTerm::OpenInnerQuote),
            "close-inner-quote" => Ok(QuoteTerm::CloseInnerQuote),
            _ => Err(EnumParseError::VariantNotFound),
        }
    }
}

impl EnumProperty for QuoteTerm {}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
// Strum's auto kebab_case doesn't hyphenate to "season-01", so manual it is
pub enum SeasonTerm {
    Season01,
    Season02,
    Season03,
    Season04,
}

impl SeasonTerm {
    pub const fn as_str(&self) -> &'static str {
        match self {
            SeasonTerm::Season01 => "season-01",
            SeasonTerm::Season02 => "season-02",
            SeasonTerm::Season03 => "season-03",
            SeasonTerm::Season04 => "season-04",
        }
    }
}

impl AsRef<str> for SeasonTerm {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl FromStr for SeasonTerm {
    type Err = EnumParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "season-01" => Ok(SeasonTerm::Season01),
            "season-02" => Ok(SeasonTerm::Season02),
            "season-03" => Ok(SeasonTerm::Season03),
            "season-04" => Ok(SeasonTerm::Season04),
            _ => Err(EnumParseError::VariantNotFound),
        }
    }
}

impl EnumProperty for SeasonTerm {}

/// Yes, this differs slightly from NameVariable.
/// It includes "editortranslator" for the names special case.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RoleTerm {
    Author,
    CollectionEditor,
    Composer,
    ContainerAuthor,
    Director,
    Editor,
    EditorialDirector,
    EditorTranslator,
    Illustrator,
    Interviewer,
    OriginalAuthor,
    Recipient,
    ReviewedAuthor,
    Translator,

    // From CSL 1.0.2 / CSL-JSON schema / citeproc-js
    Curator,
    ScriptWriter,
    Performer,
    Producer,
    ExecutiveProducer,
    Guest,
    Narrator,
    Chair,
    Compiler,
    Contributor,
    SeriesCreator,
    Organizer,
    Host,
    Commenter,
    AltTranslator,
}

impl RoleTerm {
    pub const fn as_str(&self) -> &'static str {
        match self {
            RoleTerm::Author => "author",
            RoleTerm::CollectionEditor => "collection-editor",
            RoleTerm::Composer => "composer",
            RoleTerm::ContainerAuthor => "container-author",
            RoleTerm::Director => "director",
            RoleTerm::Editor => "editor",
            RoleTerm::EditorialDirector => "editorial-director",
            RoleTerm::EditorTranslator => "editor-translator",
            RoleTerm::Illustrator => "illustrator",
            RoleTerm::Interviewer => "interviewer",
            RoleTerm::OriginalAuthor => "original-author",
            RoleTerm::Recipient => "recipient",
            RoleTerm::ReviewedAuthor => "reviewed-author",
            RoleTerm::Translator => "translator",
            RoleTerm::Curator => "curator",
            RoleTerm::ScriptWriter => "script-writer",
            RoleTerm::Performer => "performer",
            RoleTerm::Producer => "producer",
            RoleTerm::ExecutiveProducer => "executive-producer",
            RoleTerm::Guest => "guest",
            RoleTerm::Narrator => "narrator",
            RoleTerm::Chair => "chair",
            RoleTerm::Compiler => "compiler",
            RoleTerm::Contributor => "contributor",
            RoleTerm::SeriesCreator => "series-creator",
            RoleTerm::Organizer => "organizer",
            RoleTerm::Host => "host",
            RoleTerm::Commenter => "commenter",
            RoleTerm::AltTranslator => "alt-translator",
        }
    }
}

impl AsRef<str> for RoleTerm {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl FromStr for RoleTerm {
    type Err = EnumParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "author" => Ok(RoleTerm::Author),
            "collection-editor" => Ok(RoleTerm::CollectionEditor),
            "composer" => Ok(RoleTerm::Composer),
            "container-author" => Ok(RoleTerm::ContainerAuthor),
            "director" => Ok(RoleTerm::Director),
            "editor" => Ok(RoleTerm::Editor),
            "editorial-director" => Ok(RoleTerm::EditorialDirector),
            "editortranslator" | "editor-translator" => Ok(RoleTerm::EditorTranslator),
            "illustrator" => Ok(RoleTerm::Illustrator),
            "interviewer" => Ok(RoleTerm::Interviewer),
            "original-author" => Ok(RoleTerm::OriginalAuthor),
            "recipient" => Ok(RoleTerm::Recipient),
            "reviewed-author" => Ok(RoleTerm::ReviewedAuthor),
            "translator" => Ok(RoleTerm::Translator),
            "curator" => Ok(RoleTerm::Curator),
            "script-writer" => Ok(RoleTerm::ScriptWriter),
            "performer" => Ok(RoleTerm::Performer),
            "producer" => Ok(RoleTerm::Producer),
            "executive-producer" => Ok(RoleTerm::ExecutiveProducer),
            "guest" => Ok(RoleTerm::Guest),
            "narrator" => Ok(RoleTerm::Narrator),
            "chair" => Ok(RoleTerm::Chair),
            "compiler" => Ok(RoleTerm::Compiler),
            "contributor" => Ok(RoleTerm::Contributor),
            "series-creator" => Ok(RoleTerm::SeriesCreator),
            "organizer" => Ok(RoleTerm::Organizer),
            "host" => Ok(RoleTerm::Host),
            "commenter" => Ok(RoleTerm::Commenter),
            "alt-translator" => Ok(RoleTerm::AltTranslator),
            _ => Err(EnumParseError::VariantNotFound),
        }
    }
}

impl EnumProperty for RoleTerm {}

impl RoleTerm {
    pub fn from_name_var(var: NameVariable) -> Option<Self> {
        // TODO: how do we get RoleTerm::EditorTranslator?
        Some(match var {
            NameVariable::Author => RoleTerm::Author,
            NameVariable::CollectionEditor => RoleTerm::CollectionEditor,
            NameVariable::Composer => RoleTerm::Composer,
            NameVariable::ContainerAuthor => RoleTerm::ContainerAuthor,
            NameVariable::Director => RoleTerm::Director,
            NameVariable::Editor => RoleTerm::Editor,
            NameVariable::EditorialDirector => RoleTerm::EditorialDirector,
            NameVariable::EditorTranslator => RoleTerm::EditorTranslator,
            NameVariable::Illustrator => RoleTerm::Illustrator,
            NameVariable::Interviewer => RoleTerm::Interviewer,
            NameVariable::OriginalAuthor => RoleTerm::OriginalAuthor,
            NameVariable::Recipient => RoleTerm::Recipient,
            NameVariable::ReviewedAuthor => RoleTerm::ReviewedAuthor,
            NameVariable::Translator => RoleTerm::Translator,
            NameVariable::Curator => RoleTerm::Curator,
            NameVariable::ScriptWriter => RoleTerm::ScriptWriter,
            NameVariable::Performer => RoleTerm::Performer,
            NameVariable::Producer => RoleTerm::Producer,
            NameVariable::ExecutiveProducer => RoleTerm::ExecutiveProducer,
            NameVariable::Guest => RoleTerm::Guest,
            NameVariable::Narrator => RoleTerm::Narrator,
            NameVariable::Chair => RoleTerm::Chair,
            NameVariable::Compiler => RoleTerm::Compiler,
            NameVariable::Contributor => RoleTerm::Contributor,
            NameVariable::SeriesCreator => RoleTerm::SeriesCreator,
            NameVariable::Organizer => RoleTerm::Organizer,
            NameVariable::Host => RoleTerm::Host,
            NameVariable::Commenter => RoleTerm::Commenter,
            NameVariable::AltTranslator => RoleTerm::AltTranslator,
            // CSL-M only
            NameVariable::Authority => {
                warn!("unimplemented: CSL-M authority role term");
                return None;
            }
            // CSL-M only
            NameVariable::Dummy => return None,
        })
    }
}

/// This is all the "miscellaneous" terms from the spec, EXCEPT `edition`. Edition is the only one
/// that matches "terms accompanying the number variables" in [option (a)
/// here](https://docs.citationstyles.org/en/stable/specification.html#gender-specific-ordinals)

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
#[non_exhaustive]
pub enum Category {
    Anthropology,
    Astronomy,
    Biology,
    Botany,
    Chemistry,
    Communications,
    Engineering,
    /// Used for generic styles like Harvard and APA
    GenericBase,
    Geography,
    Geology,
    History,
    Humanities,
    Law,
    Linguistics,
    Literature,
    Math,
    Medicine,
    Philosophy,
    Physics,
    /// Accepts both kebab-case and snake_case as the snake_case is anomalous
    PoliticalScience,
    Psychology,
    Science,
    /// Accepts both kebab-case and snake_case as the snake_case is anomalous
    SocialScience,
    Sociology,
    Theology,
    Zoology,
}

impl Category {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Category::Anthropology => "anthropology",
            Category::Astronomy => "astronomy",
            Category::Biology => "biology",
            Category::Botany => "botany",
            Category::Chemistry => "chemistry",
            Category::Communications => "communications",
            Category::Engineering => "engineering",
            Category::GenericBase => "generic-base",
            Category::Geography => "geography",
            Category::Geology => "geology",
            Category::History => "history",
            Category::Humanities => "humanities",
            Category::Law => "law",
            Category::Linguistics => "linguistics",
            Category::Literature => "literature",
            Category::Math => "math",
            Category::Medicine => "medicine",
            Category::Philosophy => "philosophy",
            Category::Physics => "physics",
            Category::PoliticalScience => "political_science",
            Category::Psychology => "psychology",
            Category::Science => "science",
            Category::SocialScience => "social_science",
            Category::Sociology => "sociology",
            Category::Theology => "theology",
            Category::Zoology => "zoology",
        }
    }
}

impl AsRef<str> for Category {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl FromStr for Category {
    type Err = EnumParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "anthropology" => Ok(Category::Anthropology),
            "astronomy" => Ok(Category::Astronomy),
            "biology" => Ok(Category::Biology),
            "botany" => Ok(Category::Botany),
            "chemistry" => Ok(Category::Chemistry),
            "communications" => Ok(Category::Communications),
            "engineering" => Ok(Category::Engineering),
            "generic-base" => Ok(Category::GenericBase),
            "geography" => Ok(Category::Geography),
            "geology" => Ok(Category::Geology),
            "history" => Ok(Category::History),
            "humanities" => Ok(Category::Humanities),
            "law" => Ok(Category::Law),
            "linguistics" => Ok(Category::Linguistics),
            "literature" => Ok(Category::Literature),
            "math" => Ok(Category::Math),
            "medicine" => Ok(Category::Medicine),
            "philosophy" => Ok(Category::Philosophy),
            "physics" => Ok(Category::Physics),
            "political-science" | "political_science" => Ok(Category::PoliticalScience),
            "psychology" => Ok(Category::Psychology),
            "science" => Ok(Category::Science),
            "social-science" | "social_science" => Ok(Category::SocialScience),
            "sociology" => Ok(Category::Sociology),
            "theology" => Ok(Category::Theology),
            "zoology" => Ok(Category::Zoology),
            _ => Err(EnumParseError::VariantNotFound),
        }
    }
}

impl EnumProperty for Category {}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MiscTerm {
    Accessed,
    Ad,
    AdvanceOnlinePublication,
    Album,
    And,
    AndOthers,
    Anonymous,
    At,
    AudioRecording,
    AvailableAt,
    Bc,
    Bce,
    By,
    Ce,
    Circa,
    Cited,
    Colon,
    Comma,
    // Edition and Version are gendered NumberVariable terms
    EtAl,
    Film,
    Forthcoming,
    From,
    Henceforth,
    Ibid,
    In,
    InPress,
    Internet,
    Interview,
    Letter,
    LocCit,
    NoDate,
    NoPlace,
    NoPublisher,
    On,
    Online,
    OpCit,
    OriginalWorkPublished,
    PersonalCommunication,
    Podcast,
    PodcastEpisode,
    Preprint,
    PresentedAt,
    RadioBroadcast,
    RadioSeries,
    RadioSeriesEpisode,
    Reference,
    Retrieved,
    ReviewOf,
    Scale,
    Semicolon,
    SpecialIssue,
    SpecialSection,
    TelevisionBroadcast,
    TelevisionSeries,
    TelevisionSeriesEpisode,
    Video,
    WorkingPaper,

    // CSL 1.0.2 item-type terms (book, chapter, figure are in LocatorType; interview is above)
    Article,
    ArticleJournal,
    ArticleMagazine,
    ArticleNewspaper,
    Bill,
    Broadcast,
    Classic,
    Collection,
    Dataset,
    Document,
    Entry,
    EntryDictionary,
    EntryEncyclopedia,
    Event,
    Graphic,
    Hearing,
    LegalCase,
    Legislation,
    Manuscript,
    Map,
    MotionPicture,
    MusicalScore,
    Pamphlet,
    PaperConference,
    Patent,
    Performance,
    Periodical,
    Post,
    PostWeblog,
    Regulation,
    Report,
    Review,
    ReviewBook,
    Software,
    Song,
    Speech,
    Standard,
    Thesis,
    Treaty,
    Webpage,

    // not technically in the list in either spec:

    // https://github.com/Juris-M/citeproc-js/blob/30ceaf50a0ef86517a9a8cd46362e450133c7f91/src/util_number.js#L522-L545
    // https://github.com/Juris-M/citeproc-js/blob/30ceaf50a0ef86517a9a8cd46362e450133c7f91/src/node_datepart.js#L164-L176
    PageRangeDelimiter,
    YearRangeDelimiter,
}

impl MiscTerm {
    pub const fn as_str(&self) -> &'static str {
        match self {
            MiscTerm::Accessed => "accessed",
            MiscTerm::Ad => "ad",
            MiscTerm::AdvanceOnlinePublication => "advance-online-publication",
            MiscTerm::Album => "album",
            MiscTerm::And => "and",
            MiscTerm::AndOthers => "and others",
            MiscTerm::Anonymous => "anonymous",
            MiscTerm::At => "at",
            MiscTerm::AudioRecording => "audio-recording",
            MiscTerm::AvailableAt => "available at",
            MiscTerm::Bc => "bc",
            MiscTerm::Bce => "bce",
            MiscTerm::By => "by",
            MiscTerm::Ce => "ce",
            MiscTerm::Circa => "circa",
            MiscTerm::Cited => "cited",
            MiscTerm::Colon => "colon",
            MiscTerm::Comma => "comma",
            MiscTerm::EtAl => "et-al",
            MiscTerm::Film => "film",
            MiscTerm::Forthcoming => "forthcoming",
            MiscTerm::From => "from",
            MiscTerm::Henceforth => "henceforth",
            MiscTerm::Ibid => "ibid",
            MiscTerm::In => "in",
            MiscTerm::InPress => "in press",
            MiscTerm::Internet => "internet",
            MiscTerm::Interview => "interview",
            MiscTerm::Letter => "letter",
            MiscTerm::LocCit => "loc-cit",
            MiscTerm::NoDate => "no date",
            MiscTerm::NoPlace => "no-place",
            MiscTerm::NoPublisher => "no-publisher",
            MiscTerm::On => "on",
            MiscTerm::Online => "online",
            MiscTerm::OpCit => "op-cit",
            MiscTerm::OriginalWorkPublished => "original-work-published",
            MiscTerm::PersonalCommunication => "personal_communication",
            MiscTerm::Podcast => "podcast",
            MiscTerm::PodcastEpisode => "podcast-episode",
            MiscTerm::Preprint => "preprint",
            MiscTerm::PresentedAt => "presented at",
            MiscTerm::RadioBroadcast => "radio-broadcast",
            MiscTerm::RadioSeries => "radio-series",
            MiscTerm::RadioSeriesEpisode => "radio-series-episode",
            MiscTerm::Reference => "reference",
            MiscTerm::Retrieved => "retrieved",
            MiscTerm::ReviewOf => "review-of",
            MiscTerm::Scale => "scale",
            MiscTerm::Semicolon => "semicolon",
            MiscTerm::SpecialIssue => "special-issue",
            MiscTerm::SpecialSection => "special-section",
            MiscTerm::TelevisionBroadcast => "television-broadcast",
            MiscTerm::TelevisionSeries => "television-series",
            MiscTerm::TelevisionSeriesEpisode => "television-series-episode",
            MiscTerm::Video => "video",
            MiscTerm::WorkingPaper => "working-paper",
            MiscTerm::Article => "article",
            MiscTerm::ArticleJournal => "article-journal",
            MiscTerm::ArticleMagazine => "article-magazine",
            MiscTerm::ArticleNewspaper => "article-newspaper",
            MiscTerm::Bill => "bill",
            MiscTerm::Broadcast => "broadcast",
            MiscTerm::Classic => "classic",
            MiscTerm::Collection => "collection",
            MiscTerm::Dataset => "dataset",
            MiscTerm::Document => "document",
            MiscTerm::Entry => "entry",
            MiscTerm::EntryDictionary => "entry-dictionary",
            MiscTerm::EntryEncyclopedia => "entry-encyclopedia",
            MiscTerm::Event => "event",
            MiscTerm::Graphic => "graphic",
            MiscTerm::Hearing => "hearing",
            MiscTerm::LegalCase => "legal_case",
            MiscTerm::Legislation => "legislation",
            MiscTerm::Manuscript => "manuscript",
            MiscTerm::Map => "map",
            MiscTerm::MotionPicture => "motion_picture",
            MiscTerm::MusicalScore => "musical_score",
            MiscTerm::Pamphlet => "pamphlet",
            MiscTerm::PaperConference => "paper-conference",
            MiscTerm::Patent => "patent",
            MiscTerm::Performance => "performance",
            MiscTerm::Periodical => "periodical",
            MiscTerm::Post => "post",
            MiscTerm::PostWeblog => "post-weblog",
            MiscTerm::Regulation => "regulation",
            MiscTerm::Report => "report",
            MiscTerm::Review => "review",
            MiscTerm::ReviewBook => "review-book",
            MiscTerm::Software => "software",
            MiscTerm::Song => "song",
            MiscTerm::Speech => "speech",
            MiscTerm::Standard => "standard",
            MiscTerm::Thesis => "thesis",
            MiscTerm::Treaty => "treaty",
            MiscTerm::Webpage => "webpage",
            MiscTerm::PageRangeDelimiter => "page-range-delimiter",
            MiscTerm::YearRangeDelimiter => "year-range-delimiter",
        }
    }
}

impl AsRef<str> for MiscTerm {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl FromStr for MiscTerm {
    type Err = EnumParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "accessed" => Ok(MiscTerm::Accessed),
            "ad" => Ok(MiscTerm::Ad),
            "advance-online-publication" => Ok(MiscTerm::AdvanceOnlinePublication),
            "album" => Ok(MiscTerm::Album),
            "and" => Ok(MiscTerm::And),
            "and others" => Ok(MiscTerm::AndOthers),
            "anonymous" => Ok(MiscTerm::Anonymous),
            "at" => Ok(MiscTerm::At),
            "audio-recording" => Ok(MiscTerm::AudioRecording),
            "available at" => Ok(MiscTerm::AvailableAt),
            "bc" => Ok(MiscTerm::Bc),
            "bce" => Ok(MiscTerm::Bce),
            "by" => Ok(MiscTerm::By),
            "ce" => Ok(MiscTerm::Ce),
            "circa" => Ok(MiscTerm::Circa),
            "cited" => Ok(MiscTerm::Cited),
            "colon" => Ok(MiscTerm::Colon),
            "comma" => Ok(MiscTerm::Comma),
            "et-al" => Ok(MiscTerm::EtAl),
            "film" => Ok(MiscTerm::Film),
            "forthcoming" => Ok(MiscTerm::Forthcoming),
            "from" => Ok(MiscTerm::From),
            "henceforth" => Ok(MiscTerm::Henceforth),
            "ibid" => Ok(MiscTerm::Ibid),
            "in" => Ok(MiscTerm::In),
            "in press" => Ok(MiscTerm::InPress),
            "internet" => Ok(MiscTerm::Internet),
            "interview" => Ok(MiscTerm::Interview),
            "letter" => Ok(MiscTerm::Letter),
            "loc-cit" => Ok(MiscTerm::LocCit),
            "no date" => Ok(MiscTerm::NoDate),
            "no-place" => Ok(MiscTerm::NoPlace),
            "no-publisher" => Ok(MiscTerm::NoPublisher),
            "on" => Ok(MiscTerm::On),
            "online" => Ok(MiscTerm::Online),
            "op-cit" => Ok(MiscTerm::OpCit),
            "original-work-published" => Ok(MiscTerm::OriginalWorkPublished),
            "personal-communication" | "personal_communication" => Ok(MiscTerm::PersonalCommunication),
            "podcast" => Ok(MiscTerm::Podcast),
            "podcast-episode" => Ok(MiscTerm::PodcastEpisode),
            "preprint" => Ok(MiscTerm::Preprint),
            "presented at" => Ok(MiscTerm::PresentedAt),
            "radio-broadcast" => Ok(MiscTerm::RadioBroadcast),
            "radio-series" => Ok(MiscTerm::RadioSeries),
            "radio-series-episode" => Ok(MiscTerm::RadioSeriesEpisode),
            "reference" => Ok(MiscTerm::Reference),
            "retrieved" => Ok(MiscTerm::Retrieved),
            "review-of" => Ok(MiscTerm::ReviewOf),
            "scale" => Ok(MiscTerm::Scale),
            "semicolon" => Ok(MiscTerm::Semicolon),
            "special-issue" => Ok(MiscTerm::SpecialIssue),
            "special-section" => Ok(MiscTerm::SpecialSection),
            "television-broadcast" => Ok(MiscTerm::TelevisionBroadcast),
            "television-series" => Ok(MiscTerm::TelevisionSeries),
            "television-series-episode" => Ok(MiscTerm::TelevisionSeriesEpisode),
            "video" => Ok(MiscTerm::Video),
            "working-paper" => Ok(MiscTerm::WorkingPaper),
            "article" => Ok(MiscTerm::Article),
            "article-journal" => Ok(MiscTerm::ArticleJournal),
            "article-magazine" => Ok(MiscTerm::ArticleMagazine),
            "article-newspaper" => Ok(MiscTerm::ArticleNewspaper),
            "bill" => Ok(MiscTerm::Bill),
            "broadcast" => Ok(MiscTerm::Broadcast),
            "classic" => Ok(MiscTerm::Classic),
            "collection" => Ok(MiscTerm::Collection),
            "dataset" => Ok(MiscTerm::Dataset),
            "document" => Ok(MiscTerm::Document),
            "entry" => Ok(MiscTerm::Entry),
            "entry-dictionary" => Ok(MiscTerm::EntryDictionary),
            "entry-encyclopedia" => Ok(MiscTerm::EntryEncyclopedia),
            "event" => Ok(MiscTerm::Event),
            "graphic" => Ok(MiscTerm::Graphic),
            "hearing" => Ok(MiscTerm::Hearing),
            "legal_case" => Ok(MiscTerm::LegalCase),
            "legislation" => Ok(MiscTerm::Legislation),
            "manuscript" => Ok(MiscTerm::Manuscript),
            "map" => Ok(MiscTerm::Map),
            "motion_picture" => Ok(MiscTerm::MotionPicture),
            "musical_score" => Ok(MiscTerm::MusicalScore),
            "pamphlet" => Ok(MiscTerm::Pamphlet),
            "paper-conference" => Ok(MiscTerm::PaperConference),
            "patent" => Ok(MiscTerm::Patent),
            "performance" => Ok(MiscTerm::Performance),
            "periodical" => Ok(MiscTerm::Periodical),
            "post" => Ok(MiscTerm::Post),
            "post-weblog" => Ok(MiscTerm::PostWeblog),
            "regulation" => Ok(MiscTerm::Regulation),
            "report" => Ok(MiscTerm::Report),
            "review" => Ok(MiscTerm::Review),
            "review-book" => Ok(MiscTerm::ReviewBook),
            "software" => Ok(MiscTerm::Software),
            "song" => Ok(MiscTerm::Song),
            "speech" => Ok(MiscTerm::Speech),
            "standard" => Ok(MiscTerm::Standard),
            "thesis" => Ok(MiscTerm::Thesis),
            "treaty" => Ok(MiscTerm::Treaty),
            "webpage" => Ok(MiscTerm::Webpage),
            "page-range-delimiter" => Ok(MiscTerm::PageRangeDelimiter),
            "year-range-delimiter" => Ok(MiscTerm::YearRangeDelimiter),
            _ => Err(EnumParseError::VariantNotFound),
        }
    }
}

impl EnumProperty for MiscTerm {}

/// [Spec](https://docs.citationstyles.org/en/stable/specification.html#months)
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MonthTerm {
    Month01,
    Month02,
    Month03,
    Month04,
    Month05,
    Month06,
    Month07,
    Month08,
    Month09,
    Month10,
    Month11,
    Month12,
}

impl MonthTerm {
    pub const fn as_str(&self) -> &'static str {
        match self {
            MonthTerm::Month01 => "month-01",
            MonthTerm::Month02 => "month-02",
            MonthTerm::Month03 => "month-03",
            MonthTerm::Month04 => "month-04",
            MonthTerm::Month05 => "month-05",
            MonthTerm::Month06 => "month-06",
            MonthTerm::Month07 => "month-07",
            MonthTerm::Month08 => "month-08",
            MonthTerm::Month09 => "month-09",
            MonthTerm::Month10 => "month-10",
            MonthTerm::Month11 => "month-11",
            MonthTerm::Month12 => "month-12",
        }
    }
}

impl AsRef<str> for MonthTerm {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl FromStr for MonthTerm {
    type Err = EnumParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "month-01" => Ok(MonthTerm::Month01),
            "month-02" => Ok(MonthTerm::Month02),
            "month-03" => Ok(MonthTerm::Month03),
            "month-04" => Ok(MonthTerm::Month04),
            "month-05" => Ok(MonthTerm::Month05),
            "month-06" => Ok(MonthTerm::Month06),
            "month-07" => Ok(MonthTerm::Month07),
            "month-08" => Ok(MonthTerm::Month08),
            "month-09" => Ok(MonthTerm::Month09),
            "month-10" => Ok(MonthTerm::Month10),
            "month-11" => Ok(MonthTerm::Month11),
            "month-12" => Ok(MonthTerm::Month12),
            _ => Err(EnumParseError::VariantNotFound),
        }
    }
}

impl EnumProperty for MonthTerm {}

impl MonthTerm {
    pub fn from_u32(m: u32) -> Option<Self> {
        use self::MonthTerm::*;
        match m {
            1 => Some(Month01),
            2 => Some(Month02),
            3 => Some(Month03),
            4 => Some(Month04),
            5 => Some(Month05),
            6 => Some(Month06),
            7 => Some(Month07),
            8 => Some(Month08),
            9 => Some(Month09),
            10 => Some(Month10),
            11 => Some(Month11),
            12 => Some(Month12),
            _ => None,
        }
    }
}

/// [Spec](https://docs.citationstyles.org/en/stable/specification.html#quotes)
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum OrdinalTerm {
    Ordinal,
    Mod100(u32, OrdinalMatch),
    LongOrdinal01,
    LongOrdinal02,
    LongOrdinal03,
    LongOrdinal04,
    LongOrdinal05,
    LongOrdinal06,
    LongOrdinal07,
    LongOrdinal08,
    LongOrdinal09,
    LongOrdinal10,
}

impl EnumProperty for OrdinalTerm {}

impl OrdinalTerm {
    /// Returns 0 for OrdinalTerm::Ordinal, and clipped by the match property for Mod100
    /// (`whole-number` is not clipped). Useful for fallback to ordinal terms.
    pub fn to_number(&self) -> u32 {
        match self {
            OrdinalTerm::Ordinal => 0,
            OrdinalTerm::Mod100(n, m) => match m {
                OrdinalMatch::LastDigit => n % 10,
                OrdinalMatch::LastTwoDigits => n % 100,
                OrdinalMatch::WholeNumber => *n,
            },
            OrdinalTerm::LongOrdinal01 => 1,
            OrdinalTerm::LongOrdinal02 => 2,
            OrdinalTerm::LongOrdinal03 => 3,
            OrdinalTerm::LongOrdinal04 => 4,
            OrdinalTerm::LongOrdinal05 => 5,
            OrdinalTerm::LongOrdinal06 => 6,
            OrdinalTerm::LongOrdinal07 => 7,
            OrdinalTerm::LongOrdinal08 => 8,
            OrdinalTerm::LongOrdinal09 => 9,
            OrdinalTerm::LongOrdinal10 => 10,
        }
    }
    pub fn from_number_long(n: u32) -> Self {
        match n {
            1 => OrdinalTerm::LongOrdinal01,
            2 => OrdinalTerm::LongOrdinal02,
            3 => OrdinalTerm::LongOrdinal03,
            4 => OrdinalTerm::LongOrdinal04,
            5 => OrdinalTerm::LongOrdinal05,
            6 => OrdinalTerm::LongOrdinal06,
            7 => OrdinalTerm::LongOrdinal07,
            8 => OrdinalTerm::LongOrdinal08,
            9 => OrdinalTerm::LongOrdinal09,
            10 => OrdinalTerm::LongOrdinal10,
            // Less code than panicking
            _ => OrdinalTerm::Ordinal,
        }
    }
    pub fn from_number_for_selector(n: u32, long: bool) -> Self {
        if long && n > 0 && n <= 10 {
            OrdinalTerm::from_number_long(n)
        } else {
            // Not reduced: `whole-number` only matches the exact number (ordinal-12 does not
            // match 112).
            OrdinalTerm::Mod100(n, OrdinalMatch::WholeNumber)
        }
    }
}

// impl std::convert::AsRef<str> for OrdinalTerm {
//     fn as_ref(&self) -> &str {
//         use self::OrdinalTerm::*;
//         match *self {
//             Ordinal => "ordinal",
//             LongOrdinal01 => "long-ordinal-01",
//             LongOrdinal02 => "long-ordinal-02",
//             LongOrdinal03 => "long-ordinal-03",
//             LongOrdinal04 => "long-ordinal-04",
//             LongOrdinal05 => "long-ordinal-05",
//             LongOrdinal06 => "long-ordinal-06",
//             LongOrdinal07 => "long-ordinal-07",
//             LongOrdinal08 => "long-ordinal-08",
//             LongOrdinal09 => "long-ordinal-09",
//             LongOrdinal10 => "long-ordinal-10",
//             Mod100(u) => {
//                 format!("ordinal-{:02}", u).as_ref()
//             },
//         }
//     }
// }

/// For Mod100, gives the default OrdinalMatch only; that must be parsed separately and overwritten
/// if present.
impl FromStr for OrdinalTerm {
    type Err = UnknownAttributeValue;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        use self::OrdinalTerm::*;
        match s {
            "ordinal" => Ok(Ordinal),
            "long-ordinal-01" => Ok(LongOrdinal01),
            "long-ordinal-02" => Ok(LongOrdinal02),
            "long-ordinal-03" => Ok(LongOrdinal03),
            "long-ordinal-04" => Ok(LongOrdinal04),
            "long-ordinal-05" => Ok(LongOrdinal05),
            "long-ordinal-06" => Ok(LongOrdinal06),
            "long-ordinal-07" => Ok(LongOrdinal07),
            "long-ordinal-08" => Ok(LongOrdinal08),
            "long-ordinal-09" => Ok(LongOrdinal09),
            "long-ordinal-10" => Ok(LongOrdinal10),
            _ => {
                if let Some(n) = parse_two_digit_ordinal(s) {
                    Ok(OrdinalTerm::Mod100(n, OrdinalMatch::default_for(n)))
                } else {
                    Err(UnknownAttributeValue::new(s))
                }
            }
        }
    }
}

fn parse_two_digit_ordinal(inp: &str) -> Option<u32> {
    let rest = inp.strip_prefix("ordinal-")?;
    let bytes = rest.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_digit() && bytes[1].is_ascii_digit() {
        Some(u32::from(bytes[0] - b'0') * 10 + u32::from(bytes[1] - b'0'))
    } else {
        None
    }
}

#[cfg(test)]
#[test]
fn test_ordinals() {
    assert_eq!(
        Ok(OrdinalTerm::Mod100(34, OrdinalMatch::default_for(34))),
        OrdinalTerm::from_str("ordinal-34")
    );
    assert_eq!(
        OrdinalTerm::from_str("long-ordinal-08"),
        Ok(OrdinalTerm::LongOrdinal08)
    );
    assert!(OrdinalTerm::from_str("ordinal-129").is_err());
}
