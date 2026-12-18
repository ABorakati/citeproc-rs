// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2019 Corporation for Digital Scholarship

use crate::SmartString;
use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum LocaleSource {
    Inline(Option<Lang>),
    File(Lang),
}

/// A parsable representation of `xml:lang`.
///
/// See http://www.datypic.com/sc/xsd/t-xsd_language.html
#[derive(Debug, Clone, Eq, PartialEq, Hash, PartialOrd, Ord)]
pub enum Lang {
    /// ISO 639 language code, + optional hyphen and 2-letter ISO 3166 country code.
    ///
    /// i.e. `en` or `en-US`
    Iso(IsoLang, Option<IsoCountry>),
    /// IANA-assigned language codes
    Iana(SmartString),
    /// Agreed upon language ID (max 8 characters). You'll absolutely have to provide your own
    /// locale file.
    Unofficial(SmartString),
}

impl Default for Lang {
    fn default() -> Self {
        Lang::en_us()
    }
}

impl fmt::Display for Lang {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Lang::Iso(l, None) => write!(f, "{}", l),
            Lang::Iso(l, Some(c)) => write!(f, "{}-{}", l, c),
            Lang::Iana(u) => write!(f, "i-{}", u),
            Lang::Unofficial(u) => write!(f, "x-{}", u),
        }
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for Lang {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        FromStr::from_str(&s).map_err(serde::de::Error::custom)
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for Lang {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

impl Lang {
    pub fn en_us() -> Self {
        Lang::Iso(IsoLang::English, Some(IsoCountry::US))
    }
    pub fn klingon() -> Self {
        Lang::Iso(IsoLang::Klingon, None)
    }
    #[cfg(test)]
    pub fn en_au() -> Self {
        Lang::Iso(IsoLang::English, Some(IsoCountry::AU))
    }
    pub fn iter(&self) -> impl Iterator<Item = LocaleSource> {
        use std::iter::once;
        self.inline_iter()
            .map(Some)
            .chain(once(None))
            .map(LocaleSource::Inline)
            .chain(self.file_iter().map(LocaleSource::File))
    }
    pub fn iter_fetchable_langs(&self) -> impl Iterator<Item = Lang> {
        self.iter().filter_map(|source| match source {
            LocaleSource::File(l) => Some(l),
            _ => None,
        })
    }
    fn file_iter(&self) -> FileIter {
        FileIter {
            current: Some(self.clone()),
        }
    }
    fn inline_iter(&self) -> InlineIter {
        // A language-only locale such as `de` resolves to its primary dialect `de-DE` (spec,
        // Locale Fallback step 1; `CSL.localeResolve` in citeproc-js), so inline `<locale>`s for
        // `de-DE` apply before those for bare `de`.
        let start = match self {
            Lang::Iso(lang, None) => match primary_dialect_country(lang) {
                Some(Some(primary)) => Lang::Iso(lang.clone(), Some(primary)),
                _ => self.clone(),
            },
            _ => self.clone(),
        };
        InlineIter {
            current: Some(start),
        }
    }

    /// Useful for title-casing.
    pub fn is_english(&self) -> bool {
        match self {
            Lang::Iso(IsoLang::English, _) => true,
            _ => false,
        }
    }
}

use crate::attr::GetAttribute;
use crate::error::UnknownAttributeValue;
use crate::version::Features;
impl GetAttribute for Lang {
    fn get_attr(s: &str, _: &Features) -> Result<Self, UnknownAttributeValue> {
        Lang::from_str(s).map_err(|_| UnknownAttributeValue::new(s))
    }
}

#[test]
fn test_inline_iter() {
    let de_at = Lang::Iso(IsoLang::Deutsch, Some(IsoCountry::AT));
    let de_de = Lang::Iso(IsoLang::Deutsch, Some(IsoCountry::DE));
    let de = Lang::Iso(IsoLang::Deutsch, None);
    assert_eq!(
        de_at.inline_iter().collect::<Vec<_>>(),
        &[de_at, de_de.clone(), de.clone()]
    );
    assert_eq!(
        de_de.inline_iter().collect::<Vec<_>>(),
        &[de_de.clone(), de.clone()]
    );
    // a bare language resolves to its primary dialect first
    assert_eq!(de.inline_iter().collect::<Vec<_>>(), &[de_de, de]);
}

#[test]
fn test_file_iter() {
    let de_at = Lang::Iso(IsoLang::Deutsch, Some(IsoCountry::AT));
    let de_de = Lang::Iso(IsoLang::Deutsch, Some(IsoCountry::DE));
    let en_us = Lang::Iso(IsoLang::English, Some(IsoCountry::US));
    assert_eq!(
        de_at.file_iter().collect::<Vec<_>>(),
        &[de_at, de_de, en_us]
    );
}

#[test]
fn test_french() {
    let fr_fr = Lang::Iso(IsoLang::French, Some(IsoCountry::FR));
    let fr = Lang::Iso(IsoLang::French, None);
    let en_us = Lang::Iso(IsoLang::English, Some(IsoCountry::US));
    assert_eq!(
        fr_fr.iter().collect::<Vec<_>>(),
        &[
            LocaleSource::Inline(Some(fr_fr.clone())),
            LocaleSource::Inline(Some(fr)),
            LocaleSource::Inline(None),
            LocaleSource::File(fr_fr),
            LocaleSource::File(en_us),
        ]
    );
}

/// Language codes for `Lang::Iso`.
///
/// The 3-character codes are ISO 639-3.
#[derive(Debug, Clone, Eq, PartialEq, Hash, PartialOrd, Ord)]
pub enum IsoLang {
    English,
    Deutsch,
    Portuguese,
    Chinese,
    French,
    Spanish,
    Japanese,
    Arabic,

    // For non-English garbage parses, see locale_TitleCaseGarbageLangEmptyLocale
    Klingon,
    /// The rest are not part of the fallback relation, so just treat them as strings.
    ///
    /// Also we save allocations for some popular languages!
    Other(SmartString),
}

impl FromStr for IsoLang {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s {
            "en" | "eng" => IsoLang::English,
            "de" | "deu" => IsoLang::Deutsch,
            "pt" | "por" => IsoLang::Portuguese,
            "zh" | "zho" => IsoLang::Chinese,
            "fr" | "fra" => IsoLang::French,
            "es" | "spa" => IsoLang::Spanish,
            "ja" | "jpn" => IsoLang::Japanese,
            "ar" | "ara" => IsoLang::Arabic,
            "tlh" => IsoLang::Klingon,
            _ => IsoLang::Other(SmartString::from(s)),
        })
    }
}

impl IsoLang {
    fn short_code(&self) -> String {
        let s = match self {
            IsoLang::English => "en",
            IsoLang::Deutsch => "de",
            IsoLang::Portuguese => "pt",
            IsoLang::Spanish => "es",
            IsoLang::French => "fr",
            IsoLang::Chinese => "zh",
            IsoLang::Japanese => "ja",
            IsoLang::Arabic => "ar",
            IsoLang::Klingon => "tlh",
            IsoLang::Other(ref o) => &o,
        };
        String::from(s)
    }
}

impl fmt::Display for IsoLang {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}", self.short_code())
    }
}

/// Countries for use `Lang::Iso` dialects.
///
/// These countries are used to do dialect fallback. Countries not used in that can be represented
/// as `IsoCountry::Other`. If a country is in the list, you don't need to allocate to refer to it,
/// so there are some non-participating countries in the list simply because it's faster.
#[derive(Debug, Clone, Eq, PartialEq, Hash, PartialOrd, Ord)]
pub enum IsoCountry {
    /// United States
    US,
    /// Great Britain
    GB,
    /// Australia
    AU,
    /// Deutschland
    DE,
    /// Austria
    AT,
    /// Switzerland
    CH,
    /// China
    CN,
    /// Taiwan
    TW,
    /// Portugal
    PT,
    /// Brazil
    BR,
    /// Japan
    JP,
    /// Spain
    ES,
    /// France
    FR,
    /// Canada
    CA,
    Other(SmartString),
}

impl FromStr for IsoCountry {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s {
            "US" => IsoCountry::US,
            "GB" => IsoCountry::GB,
            "AU" => IsoCountry::AU,
            "DE" => IsoCountry::DE,
            "AT" => IsoCountry::AT,
            "CH" => IsoCountry::CH,
            "CN" => IsoCountry::CN,
            "TW" => IsoCountry::TW,
            "PT" => IsoCountry::PT,
            "BR" => IsoCountry::BR,
            "JP" => IsoCountry::JP,
            "ES" => IsoCountry::ES,
            "FR" => IsoCountry::FR,
            "CA" => IsoCountry::CA,
            _ => IsoCountry::Other(SmartString::from(s)),
        })
    }
}

impl fmt::Display for IsoCountry {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            IsoCountry::Other(ref o) => write!(f, "{}", o),
            _ => write!(f, "{:?}", self),
        }
    }
}

struct FileIter {
    current: Option<Lang>,
}

struct InlineIter {
    current: Option<Lang>,
}

use std::mem;

/// Returns the primary CSL dialect country subtag for an ISO language, if one exists.
///
/// Mirrors `CSL.LANG_BASES` and bundled CSL locales:
/// - `Some(Some(country))`: primary dialect is `lang-COUNTRY` (e.g. `de -> de-DE`, `es -> es-ES`, `nl -> nl-NL`).
/// - `Some(None)`: primary dialect is bare `lang` (e.g. `ar`, `eu`, `la`).
/// - `None`: no known primary dialect (falls straight back to `en-US`).
fn primary_dialect_country(lang: &IsoLang) -> Option<Option<IsoCountry>> {
    use self::IsoCountry as C;
    use self::IsoLang as L;
    match lang {
        L::English => Some(Some(C::US)),
        L::Deutsch => Some(Some(C::DE)),
        L::French => Some(Some(C::FR)),
        L::Portuguese => Some(Some(C::PT)),
        L::Spanish => Some(Some(C::ES)),
        L::Chinese => Some(Some(C::CN)),
        L::Japanese => Some(Some(C::JP)),
        L::Arabic => Some(None),
        L::Klingon => None,
        L::Other(code) => match code.as_str() {
            "af" => Some(Some(C::Other("ZA".into()))),
            "bal" | "brh" | "pa" => Some(Some(C::Other("PK".into()))),
            "bg" => Some(Some(C::Other("BG".into()))),
            "ca" => Some(Some(C::Other("AD".into()))),
            "cs" => Some(Some(C::Other("CZ".into()))),
            "cy" => Some(Some(C::GB)),
            "da" => Some(Some(C::Other("DK".into()))),
            "el" => Some(Some(C::Other("GR".into()))),
            "et" => Some(Some(C::Other("EE".into()))),
            "eu" | "la" => Some(None),
            "fa" => Some(Some(C::Other("IR".into()))),
            "fi" => Some(Some(C::Other("FI".into()))),
            "gl" => Some(Some(C::ES)),
            "he" => Some(Some(C::Other("IL".into()))),
            "hi" => Some(Some(C::Other("IN".into()))),
            "hr" => Some(Some(C::Other("HR".into()))),
            "hu" => Some(Some(C::Other("HU".into()))),
            "hy" => Some(Some(C::Other("AM".into()))),
            "id" => Some(Some(C::Other("ID".into()))),
            "is" => Some(Some(C::Other("IS".into()))),
            "it" | "lij" => Some(Some(C::Other("IT".into()))),
            "km" => Some(Some(C::Other("KH".into()))),
            "ko" => Some(Some(C::Other("KR".into()))),
            "lt" => Some(Some(C::Other("LT".into()))),
            "lv" => Some(Some(C::Other("LV".into()))),
            "mn" => Some(Some(C::Other("MN".into()))),
            "ms" => Some(Some(C::Other("MY".into()))),
            "nb" | "nn" => Some(Some(C::Other("NO".into()))),
            "nl" => Some(Some(C::Other("NL".into()))),
            "pl" => Some(Some(C::Other("PL".into()))),
            "ro" => Some(Some(C::Other("RO".into()))),
            "ru" => Some(Some(C::Other("RU".into()))),
            "sk" => Some(Some(C::Other("SK".into()))),
            "sl" => Some(Some(C::Other("SI".into()))),
            "sr" => Some(Some(C::Other("Cyrl-RS".into()))),
            "sv" => Some(Some(C::Other("SE".into()))),
            "th" => Some(Some(C::Other("TH".into()))),
            "tl" => Some(Some(C::Other("PH".into()))),
            "tr" => Some(Some(C::Other("TR".into()))),
            "uk" => Some(Some(C::Other("UA".into()))),
            "vi" => Some(Some(C::Other("VN".into()))),
            _ => None,
        },
    }
}

impl Iterator for FileIter {
    type Item = Lang;
    fn next(&mut self) -> Option<Lang> {
        use self::IsoCountry::*;
        use self::IsoLang::*;
        use self::Lang::*;
        let next = self.current.as_ref().and_then(|curr| match curr {
            // Technically speaking most countries' English dialects are closer to en-GB than en-US,
            // but predictably implementing the spec is more important.
            Iso(English, Some(US)) => None,
            Iso(lang, co) => {
                if let Some(primary) = primary_dialect_country(lang) {
                    if *co != primary {
                        return Some(Iso(lang.clone(), primary));
                    }
                }
                Some(Iso(English, Some(US)))
            }
            _ => Some(Iso(English, Some(US))),
        });
        mem::replace(&mut self.current, next)
    }
}

/// `localeConfigure` (JS:9351-9356) applies the style's `<locale>` elements for `""`, the bare
/// language, the base dialect of the language (`CSL.LANG_BASES`) and the language itself, each
/// over the one before. This is the same order, most specific first.
impl Iterator for InlineIter {
    type Item = Lang;
    fn next(&mut self) -> Option<Lang> {
        use self::Lang::*;
        let curr = self.current.take()?;
        self.current = match &curr {
            Iso(lang, Some(country)) => match primary_dialect_country(lang) {
                // the base dialect comes after the dialect and before the bare language
                Some(Some(primary)) if primary != *country => Some(Iso(lang.clone(), Some(primary))),
                _ => Some(Iso(lang.clone(), None)),
            },
            _ => None,
        };
        Some(curr)
    }
}

impl FromStr for Lang {
    type Err = String;
    fn from_str(input: &str) -> Result<Self, Self::Err> {
        if let Some((remainder, parsed)) = parse_lang(input) {
            if remainder.is_empty() {
                Ok(parsed)
            } else {
                Err("".into())
            }
        } else {
            Err("".into())
        }
    }
}

impl Lang {
    // Error contains a half-parsed version and any trailing garbage
    pub fn parse(input: &str) -> Result<Self, (&str, Option<Self>)> {
        if let Some((remainder, parsed)) = parse_lang_garbage(input) {
            if remainder.is_empty() {
                Ok(parsed)
            } else {
                Err((remainder, Some(parsed)))
            }
        } else {
            Err((input, None))
        }
    }
}

fn take_ascii_m_n(
    inp: &str,
    min: usize,
    max: usize,
    pred: impl Fn(u8) -> bool,
) -> Option<(&str, &str)> {
    let bytes = inp.as_bytes();
    let mut len = 0;
    while len < bytes.len() && len < max && pred(bytes[len]) {
        len += 1;
    }
    if len >= min {
        Some((&inp[len..], &inp[..len]))
    } else {
        None
    }
}

fn subtag_boundary(inp: &str) -> bool {
    inp.is_empty() || inp.starts_with('-')
}

fn iso_lang(inp: &str) -> Option<(&str, IsoLang)> {
    let (rest, lang) = take_ascii_m_n(inp, 2, 3, |b| b.is_ascii_alphabetic())?;
    if !subtag_boundary(rest) {
        return None;
    }
    let lower = lang.to_ascii_lowercase();
    Some((rest, IsoLang::from_str(&lower).unwrap()))
}

fn iso_script(inp: &str) -> Option<(&str, &str)> {
    let after_dash = inp.strip_prefix('-')?;
    let (rest, script) = take_ascii_m_n(after_dash, 4, 4, |b| b.is_ascii_alphabetic())?;
    if !subtag_boundary(rest) {
        return None;
    }
    Some((rest, script))
}

fn iso_region(inp: &str) -> Option<(&str, &str)> {
    let after_dash = inp.strip_prefix('-')?;
    if let Some((rest, region)) = take_ascii_m_n(after_dash, 2, 2, |b| b.is_ascii_alphabetic()) {
        if subtag_boundary(rest) {
            return Some((rest, region));
        }
    }
    let (rest, region) = take_ascii_m_n(after_dash, 3, 3, |b| b.is_ascii_digit())?;
    if !subtag_boundary(rest) {
        return None;
    }
    Some((rest, region))
}

/// Matches a BCP-47 variant, extension (`-u-...`, `-t-...`, etc.), or private-use (`-x-...`) subtag chain.
fn bcp47_tail_subtag(inp: &str) -> Option<&str> {
    // Singleton extension or private-use: `-[0-9A-Za-z]` followed by one or more `-[0-9A-Za-z]{1,8}`
    if let Some(after_dash) = inp.strip_prefix('-') {
        if let Some((mut rest, _)) =
            take_ascii_m_n(after_dash, 1, 1, |b| b.is_ascii_alphanumeric())
        {
            if let Some(after_seg_dash) = rest.strip_prefix('-') {
                if let Some((r, _)) =
                    take_ascii_m_n(after_seg_dash, 1, 8, |b| b.is_ascii_alphanumeric())
                {
                    rest = r;
                    while let Some(next_dash) = rest.strip_prefix('-') {
                        if let Some((r2, _)) =
                            take_ascii_m_n(next_dash, 1, 8, |b| b.is_ascii_alphanumeric())
                        {
                            rest = r2;
                        } else {
                            break;
                        }
                    }
                    return Some(rest);
                }
            }
        }
        // Variant subtag: 5..=8 alnum or digit followed by 3 alnum
        if let Some((rest, seg)) =
            take_ascii_m_n(after_dash, 4, 8, |b| b.is_ascii_alphanumeric())
        {
            if seg.len() >= 5 || (seg.len() == 4 && seg.as_bytes()[0].is_ascii_digit()) {
                return Some(rest);
            }
        }
    }
    None
}

fn parse_iana(inp: &str) -> Option<(&str, Lang)> {
    let lang = inp.strip_prefix("i-")?;
    Some(("", Lang::Iana(SmartString::from(lang))))
}

fn parse_unofficial(inp: &str) -> Option<(&str, Lang)> {
    let after_prefix = inp.strip_prefix("x-")?;
    let (mut rest, first) =
        take_ascii_m_n(after_prefix, 1, 8, |b| b.is_ascii_alphanumeric())?;
    let mut s = SmartString::from(first);
    while let Some(after_dash) = rest.strip_prefix('-') {
        if let Some((r, seg)) = take_ascii_m_n(after_dash, 1, 8, |b| b.is_ascii_alphanumeric()) {
            s.push('-');
            s.push_str(seg);
            rest = r;
        } else {
            break;
        }
    }
    Some((rest, Lang::Unofficial(s)))
}

fn parse_iso(inp: &str) -> Option<(&str, Lang)> {
    let (rest, lang) = iso_lang(inp)?;
    let (rest, script) = match iso_script(rest) {
        Some((r, s)) => (r, Some(s)),
        None => (rest, None),
    };
    let (mut rest, region) = match iso_region(rest) {
        Some((r, rg)) => (r, Some(rg)),
        None => (rest, None),
    };
    while let Some(r) = bcp47_tail_subtag(rest) {
        rest = r;
    }

    let country = match (script, region) {
        (Some(sc), Some(rg)) => {
            let mut combined = SmartString::from(sc);
            combined.push('-');
            combined.push_str(rg);
            Some(IsoCountry::Other(combined))
        }
        (Some(sc), None) => Some(IsoCountry::Other(SmartString::from(sc))),
        (None, Some(rg)) => {
            if rg.len() == 2 && rg.bytes().all(|b| b.is_ascii_alphabetic()) {
                let upper = rg.to_ascii_uppercase();
                Some(IsoCountry::from_str(&upper).unwrap())
            } else {
                Some(IsoCountry::Other(SmartString::from(rg)))
            }
        }
        (None, None) => None,
    };
    Some((rest, Lang::Iso(lang, country)))
}

fn parse_iso_garbage(inp: &str) -> Option<(&str, Lang)> {
    let (rest, iso) = iso_lang(inp)?;
    let rest = rest.strip_prefix('-')?;
    Some((rest, Lang::Iso(iso, None)))
}

fn parse_lang(inp: &str) -> Option<(&str, Lang)> {
    parse_unofficial(inp)
        .or_else(|| parse_iana(inp))
        .or_else(|| parse_iso(inp))
}

fn parse_lang_garbage(inp: &str) -> Option<(&str, Lang)> {
    parse_unofficial(inp)
        .or_else(|| parse_iana(inp))
        .or_else(|| parse_iso(inp))
        .or_else(|| parse_iso_garbage(inp))
}

#[test]
fn lang_from_str() {
    let de_at = Lang::Iso(IsoLang::Deutsch, Some(IsoCountry::AT));
    let de = Lang::Iso(IsoLang::Deutsch, None);
    let iana = Lang::Iana("Navajo".into());
    let unofficial = Lang::Unofficial("Newspeak".into());
    assert_eq!(Lang::from_str("de-AT"), Ok(de_at));
    assert_eq!(Lang::from_str("de"), Ok(de));
    assert_eq!(Lang::from_str("i-Navajo"), Ok(iana));
    assert_eq!(Lang::from_str("x-Newspeak"), Ok(unofficial));

    // Script + region (official CSL locales)
    let sr_cyrl = Lang::from_str("sr-Cyrl-RS").expect("sr-Cyrl-RS");
    assert_eq!(sr_cyrl.to_string(), "sr-Cyrl-RS");
    let sr_latn = Lang::from_str("sr-Latn-RS").expect("sr-Latn-RS");
    assert_eq!(sr_latn.to_string(), "sr-Latn-RS");

    // Extended private-use subtags (csl-suite & citeproc-js)
    assert_eq!(Lang::from_str("en-US-x-sort-ja-alalc97"), Ok(Lang::en_us()));
    assert_eq!(Lang::from_str("en-US-x-sort-ja-Hrkt"), Ok(Lang::en_us()));
    assert_eq!(
        Lang::from_str("en-US-x-sort-ja-alalc97-x-sec-en-x-pri-ja-alalc97"),
        Ok(Lang::en_us())
    );
    assert_eq!(
        Lang::from_str("fr-FR-x-translat-ja-Latn-hepburn"),
        Ok(Lang::Iso(IsoLang::French, Some(IsoCountry::FR)))
    );
    assert_eq!(
        Lang::from_str("ko-x-translat-en"),
        Ok(Lang::Iso(IsoLang::Other("ko".into()), None))
    );

    // ISO 639-3 Spanish is `spa`
    assert_eq!(Lang::from_str("spa"), Ok(Lang::Iso(IsoLang::Spanish, None)));
    assert_eq!(
        Lang::from_str("spa-MX"),
        Ok(Lang::Iso(IsoLang::Spanish, Some(IsoCountry::Other("MX".into()))))
    );

    // Non-language garbage must still fail
    assert!(Lang::from_str("English").is_err());
    assert!(Lang::from_str("garbage").is_err());
}

#[test]
fn test_file_iter_primary_dialects_and_bare_subtags() {
    let to_tags = |s: &str| -> Vec<String> {
        Lang::from_str(s)
            .unwrap()
            .file_iter()
            .map(|l| l.to_string())
            .collect()
    };

    assert_eq!(to_tags("es-MX"), vec!["es-MX", "es-ES", "en-US"]);
    assert_eq!(to_tags("es"), vec!["es", "es-ES", "en-US"]);
    assert_eq!(to_tags("nl-BE"), vec!["nl-BE", "nl-NL", "en-US"]);
    assert_eq!(to_tags("it-CH"), vec!["it-CH", "it-IT", "en-US"]);
    assert_eq!(to_tags("sv-FI"), vec!["sv-FI", "sv-SE", "en-US"]);
    assert_eq!(to_tags("de"), vec!["de", "de-DE", "en-US"]);
    assert_eq!(to_tags("fr"), vec!["fr", "fr-FR", "en-US"]);
    assert_eq!(to_tags("pt"), vec!["pt", "pt-PT", "en-US"]);
    assert_eq!(to_tags("zh"), vec!["zh", "zh-CN", "en-US"]);
    assert_eq!(to_tags("sr"), vec!["sr", "sr-Cyrl-RS", "en-US"]);
    assert_eq!(to_tags("sr-Latn-RS"), vec!["sr-Latn-RS", "sr-Cyrl-RS", "en-US"]);
    assert_eq!(to_tags("sr-Cyrl-RS"), vec!["sr-Cyrl-RS", "en-US"]);
    assert_eq!(to_tags("ar-EG"), vec!["ar-EG", "ar", "en-US"]);
    assert_eq!(to_tags("ar"), vec!["ar", "en-US"]);
    assert_eq!(to_tags("en-US"), vec!["en-US"]);
    assert_eq!(to_tags("en"), vec!["en", "en-US"]);
}

#[test]
fn lang_parse_edge_cases() {
    assert_eq!(
        Lang::from_str("es-419"),
        Ok(Lang::Iso(IsoLang::Spanish, Some(IsoCountry::Other("419".into()))))
    );
    assert_eq!(
        Lang::from_str("de-1996"),
        Ok(Lang::Iso(IsoLang::Deutsch, None))
    );
    assert_eq!(
        Lang::from_str("de-CH-1996"),
        Ok(Lang::Iso(IsoLang::Deutsch, Some(IsoCountry::CH)))
    );
    assert_eq!(
        Lang::from_str("x-a-b"),
        Ok(Lang::Unofficial("a-b".into()))
    );
    assert_eq!(
        Lang::parse("en-foo"),
        Err(("-foo", Some(Lang::Iso(IsoLang::English, None))))
    );
    assert_eq!(
        Lang::parse("en-123456789"),
        Err(("9", Some(Lang::Iso(IsoLang::English, None))))
    );
    assert_eq!(Lang::parse("English"), Err(("English", None)));
    assert_eq!(Lang::parse("x-"), Err(("x-", None)));
    assert_eq!(IsoLang::from_str("eng"), Ok(IsoLang::English));
    assert_eq!(IsoLang::from_str("zz"), Ok(IsoLang::Other("zz".into())));
    assert_eq!(IsoCountry::from_str("US"), Ok(IsoCountry::US));
    assert_eq!(IsoCountry::from_str("ZZ"), Ok(IsoCountry::Other("ZZ".into())));
}
