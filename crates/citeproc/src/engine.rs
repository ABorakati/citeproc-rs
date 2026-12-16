// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2026 Zinc Contributors

//! High-level `citeproc-js` (`CSL.Engine`)-compatible Rust API and bundled locale fetchers.
//!
//! 100% pure Rust, zero filesystem access, and `wasm32-unknown-unknown`-compatible.

use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;

use citeproc_db::{CiteDatabase, LocaleDatabase, LocaleFetchError, LocaleFetcher};
use citeproc_io::output::markup::{FormatOptions, Markup};
use citeproc_io::{Cite, CiteMode, ClusterMode, Locator, Locators, NumberLike, Reference};
use csl::{
    AnyVariable, Atom, CslType, Features, GenderedTermSelector, GetAttribute, Lang, Locale,
    LocatorType, MiscTerm, NumberVariable, SimpleTermSelector, Style, StyleClass, StyleError,
    TermForm, TermFormExtended, TextTermSelector,
};
use serde::{Deserialize, Serialize};

use crate::api::{
    Cluster, ClusterPosition, IncludeUncited, PreviewCluster, PreviewPosition, ReorderingError,
    SecondFieldAlign, SupportedFormat,
};
use crate::processor::Processor;

// ---------------------------------------------------------------------------
// Locale Fetchers (pure Rust, zero FS, wasm32-compatible)
// ---------------------------------------------------------------------------

/// `LocaleFetcher` backed by the embedded CSL locales in `citeproc-locales`
/// (when the `bundled-locales` feature is enabled), with a graceful fallback to
/// `csl::locale::EN_US` if a bundled CSL 1.0.2 locale XML fails to parse under the
/// current `csl::Locale::parse` implementation.
#[derive(Debug, Default, Clone, Copy)]
pub struct BundledLocaleFetcher;

impl BundledLocaleFetcher {
    pub const fn new() -> Self {
        Self
    }
}

impl LocaleFetcher for BundledLocaleFetcher {
    fn fetch_string(&self, lang: &Lang) -> Result<Option<String>, LocaleFetchError> {
        let tag = lang.to_string();

        #[cfg(feature = "bundled-locales")]
        {
            if let Some(xml) = citeproc_locales::locale_xml(&tag) {
                if citeproc_db::parse_locale_cached(xml).is_ok() {
                    return Ok(Some(xml.to_owned()));
                }
                log::debug!(
                    "bundled locale XML for `{}` failed csl::Locale::parse; falling back to built-in en-US",
                    tag
                );
                return Ok(Some(csl::locale::EN_US.to_owned()));
            }
            if *lang == Lang::en_us() {
                return Ok(Some(csl::locale::EN_US.to_owned()));
            }
            Ok(None)
        }

        #[cfg(not(feature = "bundled-locales"))]
        {
            if *lang == Lang::en_us() || tag.eq_ignore_ascii_case("en") {
                Ok(Some(csl::locale::EN_US.to_owned()))
            } else {
                Ok(None)
            }
        }
    }
}

/// In-memory `LocaleFetcher` backed by a caller-provided map of BCP-47 tag -> locale XML.
/// Performs case-insensitive normalization (`_` -> `-`) and matches exact normalized tags
/// (plus bare primary subtags like `"fr"` -> `"fr-FR"` without remapping region-qualified tags).
#[derive(Debug, Default, Clone)]
pub struct MapLocaleFetcher {
    locales: HashMap<String, Arc<String>>,
}

impl MapLocaleFetcher {
    pub fn new(locales: HashMap<String, String>) -> Self {
        let mut normalized = HashMap::with_capacity(locales.len());
        for (k, v) in locales {
            if v.trim().is_empty() {
                continue;
            }
            let key = normalize_lang_tag(&k);
            if !key.is_empty() {
                normalized.insert(key, Arc::new(v));
            }
        }
        Self {
            locales: normalized,
        }
    }

    /// Constructs a `MapLocaleFetcher` from pre-allocated `Arc<String>` locale XMLs,
    /// avoiding redundant string cloning when backed by a shared cache.
    pub fn from_arc_map(locales: HashMap<String, Arc<String>>) -> Self {
        let mut normalized = HashMap::with_capacity(locales.len());
        for (k, v) in locales {
            if v.trim().is_empty() {
                continue;
            }
            let key = normalize_lang_tag(&k);
            if !key.is_empty() {
                normalized.insert(key, v);
            }
        }
        Self {
            locales: normalized,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.locales.is_empty()
    }

    fn lookup_xml(&self, tag: &str) -> Option<&str> {
        let norm = normalize_lang_tag(tag);
        if let Some(xml) = self.locales.get(&norm) {
            return Some(xml.as_str());
        }
        // Only fall back to the primary dialect when the requested tag is a bare primary
        // subtag (e.g. "fr" -> "fr-FR"), never remapping a region-qualified tag like
        // "en-GB" -> "en-US" which would shadow exact bundled locales in `ChainedLocaleFetcher`.
        #[cfg(feature = "bundled-locales")]
        if !norm.contains('-') {
            if let Some(base) = citeproc_locales::lang_base(&norm) {
                let base_norm = normalize_lang_tag(base);
                if let Some(xml) = self.locales.get(&base_norm) {
                    return Some(xml.as_str());
                }
            }
        }
        None
    }
}

impl LocaleFetcher for MapLocaleFetcher {
    fn fetch_string(&self, lang: &Lang) -> Result<Option<String>, LocaleFetchError> {
        let tag = lang.to_string();
        if let Some(xml) = self.lookup_xml(&tag) {
            if citeproc_db::parse_locale_cached(xml).is_ok() {
                return Ok(Some(xml.to_owned()));
            }
            log::debug!(
                "custom locale XML for `{}` failed csl::Locale::parse; deferring to fallback fetcher",
                tag
            );
        }
        Ok(None)
    }
}

/// `LocaleFetcher` that queries an ordered chain of fetchers, returning the first
/// `Ok(Some(xml))` match. Typically used to check caller-provided custom locales first
/// and fall back to [`BundledLocaleFetcher`].
pub struct ChainedLocaleFetcher {
    fetchers: Vec<Arc<dyn LocaleFetcher>>,
}

impl ChainedLocaleFetcher {
    pub fn new(fetchers: Vec<Arc<dyn LocaleFetcher>>) -> Self {
        Self { fetchers }
    }

    /// Queries `primary` first, then falls back to [`BundledLocaleFetcher`].
    pub fn with_bundled_fallback(primary: Arc<dyn LocaleFetcher>) -> Self {
        Self {
            fetchers: vec![primary, Arc::new(BundledLocaleFetcher::new())],
        }
    }

    /// Queries a caller-provided `lang -> xml` map first, then falls back to [`BundledLocaleFetcher`].
    pub fn with_custom_map(locales: HashMap<String, String>) -> Self {
        if locales.is_empty() {
            Self {
                fetchers: vec![Arc::new(BundledLocaleFetcher::new())],
            }
        } else {
            Self {
                fetchers: vec![
                    Arc::new(MapLocaleFetcher::new(locales)),
                    Arc::new(BundledLocaleFetcher::new()),
                ],
            }
        }
    }

    /// Queries a caller-provided `lang -> Arc<xml>` map first, then falls back to [`BundledLocaleFetcher`].
    pub fn with_custom_arc_map(locales: HashMap<String, Arc<String>>) -> Self {
        if locales.is_empty() {
            Self {
                fetchers: vec![Arc::new(BundledLocaleFetcher::new())],
            }
        } else {
            Self {
                fetchers: vec![
                    Arc::new(MapLocaleFetcher::from_arc_map(locales)),
                    Arc::new(BundledLocaleFetcher::new()),
                ],
            }
        }
    }
}

impl LocaleFetcher for ChainedLocaleFetcher {
    fn fetch_string(&self, lang: &Lang) -> Result<Option<String>, LocaleFetchError> {
        for fetcher in &self.fetchers {
            match fetcher.fetch_string(lang) {
                Ok(Some(xml)) => return Ok(Some(xml)),
                Ok(None) => continue,
                Err(err) => {
                    log::debug!("locale fetcher error for `{}`: {:?}", lang, err);
                    continue;
                }
            }
        }
        Ok(None)
    }
}

/// Maps a language tag (or bare primary subtag) to its primary CSL dialect tag
/// (e.g. `"fr"` -> `Some("fr-FR")`, `"en"` -> `Some("en-US")`) when `bundled-locales` is enabled.
pub fn lang_base(lang: &str) -> Option<&'static str> {
    #[cfg(feature = "bundled-locales")]
    {
        citeproc_locales::lang_base(lang)
    }
    #[cfg(not(feature = "bundled-locales"))]
    {
        let _ = lang;
        None
    }
}

pub(crate) fn normalize_lang_tag(tag: &str) -> String {
    tag.trim()
        .chars()
        .map(|c| {
            if c == '_' {
                '-'
            } else {
                c.to_ascii_lowercase()
            }
        })
        .collect()
}

pub(crate) fn parse_lang_lenient(lang: &str) -> Result<Lang, EngineError> {
    let trimmed = lang.trim();
    if trimmed.is_empty() {
        return Err(EngineError::InvalidLocale(lang.to_owned()));
    }
    let normalized = trimmed.replace('_', "-");
    if let Ok(parsed) = Lang::from_str(&normalized) {
        return Ok(parsed);
    }
    #[cfg(feature = "bundled-locales")]
    if let Some(base) = citeproc_locales::lang_base(&normalized) {
        if let Ok(parsed) = Lang::from_str(base) {
            return Ok(parsed);
        }
    }
    // Try primary subtag if region/script subtag wasn't recognized by `csl::Lang`.
    if let Some((primary, _)) = normalized.split_once('-') {
        if let Ok(parsed) = Lang::from_str(primary) {
            return Ok(parsed);
        }
    }
    Err(EngineError::InvalidLocale(lang.to_owned()))
}

// ---------------------------------------------------------------------------
// Engine Types
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum EngineError {
    StyleParse(StyleError),
    InvalidLocale(String),
    Reordering(ReorderingError),
    NonExistentCluster(String),
    InvalidInput(String),
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EngineError::StyleParse(e) => write!(f, "CSL style parse error: {}", e),
            EngineError::InvalidLocale(s) => write!(f, "invalid locale tag: {}", s),
            EngineError::Reordering(e) => write!(f, "cluster reordering error: {}", e),
            EngineError::NonExistentCluster(s) => write!(f, "non-existent cluster: {}", s),
            EngineError::InvalidInput(s) => write!(f, "invalid input: {}", s),
        }
    }
}

impl std::error::Error for EngineError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            EngineError::StyleParse(e) => Some(e),
            EngineError::Reordering(e) => Some(e),
            EngineError::InvalidLocale(_)
            | EngineError::NonExistentCluster(_)
            | EngineError::InvalidInput(_) => None,
        }
    }
}

impl From<StyleError> for EngineError {
    fn from(e: StyleError) -> Self {
        EngineError::StyleParse(e)
    }
}

impl From<ReorderingError> for EngineError {
    fn from(e: ReorderingError) -> Self {
        EngineError::Reordering(e)
    }
}

/// Output format supported by [`Engine`], matching `citeproc-js` (`html`, `text`/`plain`, `rtf`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormatKind {
    #[default]
    Html,
    #[serde(alias = "text")]
    Plain,
    Rtf,
}

impl From<OutputFormatKind> for SupportedFormat {
    fn from(kind: OutputFormatKind) -> Self {
        match kind {
            OutputFormatKind::Html => SupportedFormat::Html,
            OutputFormatKind::Plain => SupportedFormat::Plain,
            OutputFormatKind::Rtf => SupportedFormat::Rtf,
        }
    }
}

impl From<SupportedFormat> for OutputFormatKind {
    fn from(fmt: SupportedFormat) -> Self {
        match fmt {
            SupportedFormat::Html => OutputFormatKind::Html,
            SupportedFormat::Plain => OutputFormatKind::Plain,
            SupportedFormat::Rtf => OutputFormatKind::Rtf,
        }
    }
}

impl FromStr for OutputFormatKind {
    type Err = EngineError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "html" => Ok(OutputFormatKind::Html),
            "plain" | "text" => Ok(OutputFormatKind::Plain),
            "rtf" => Ok(OutputFormatKind::Rtf),
            other => Err(EngineError::InvalidInput(format!(
                "unsupported output format: {}",
                other
            ))),
        }
    }
}

/// Single cite entry inside a [`ClusterInput`], mirroring `citeproc-js` citation items.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CiteInput {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locator: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suffix: Option<String>,
    #[serde(default, rename = "suppress-author")]
    pub suppress_author: bool,
    #[serde(default, rename = "author-only")]
    pub author_only: bool,
}

impl CiteInput {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            ..Default::default()
        }
    }

    pub fn to_cite(&self) -> Cite<Markup> {
        let locators = self
            .locator
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|loc_val| {
                let (loc_type, custom_prefix) = map_locator_label(self.label.as_deref());
                let full_val = match custom_prefix {
                    Some(lbl) => format!("{} {}", lbl, loc_val),
                    None => loc_val.to_owned(),
                };
                Locators::Single(Locator {
                    locator: NumberLike::Str(full_val),
                    loc_type,
                })
            });

        let mode = if self.author_only {
            Some(CiteMode::AuthorOnly)
        } else if self.suppress_author {
            Some(CiteMode::SuppressAuthor)
        } else {
            None
        };

        Cite {
            ref_id: Atom::from(self.id.as_str()),
            prefix: self.prefix.as_deref().filter(|s| !s.is_empty()).map(Into::into),
            suffix: self.suffix.as_deref().filter(|s| !s.is_empty()).map(Into::into),
            locators,
            mode,
        }
    }
}

/// Maps a CSL locator label string (including common abbreviations) to `csl::LocatorType`.
/// If the label is unrecognized, returns `(LocatorType::Page, Some(raw_label))` so the caller
/// can preserve the verbatim label rather than silently dropping it.
pub(crate) fn map_locator_label(label: Option<&str>) -> (LocatorType, Option<&str>) {
    let raw = match label.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s,
        None => return (LocatorType::Page, None),
    };
    let lower = raw.to_ascii_lowercase();
    if let Ok(parsed) = LocatorType::from_str(&lower) {
        return (parsed, None);
    }
    let mapped = match lower.as_str() {
        "p" | "p." | "pp" | "pp." | "pages" => Some(LocatorType::Page),
        "bk" | "bk." | "books" => Some(LocatorType::Book),
        "ch" | "ch." | "chap" | "chap." | "chapters" => Some(LocatorType::Chapter),
        "col" | "col." | "columns" => Some(LocatorType::Column),
        "fig" | "fig." | "figures" => Some(LocatorType::Figure),
        "f" | "f." | "fol" | "fol." | "folios" => Some(LocatorType::Folio),
        "iss" | "iss." | "no" | "no." | "issues" => Some(LocatorType::Issue),
        "l" | "l." | "ll" | "ll." | "lines" => Some(LocatorType::Line),
        "n" | "n." | "notes" => Some(LocatorType::Note),
        "op" | "op." | "opera" => Some(LocatorType::Opus),
        "para" | "para." | "par" | "par." | "paragraphs" | "¶" | "¶¶" => {
            Some(LocatorType::Paragraph)
        }
        "pt" | "pt." | "parts" => Some(LocatorType::Part),
        "sec" | "sec." | "sect" | "sect." | "sections" | "§" | "§§" => Some(LocatorType::Section),
        "sv" | "s.v." | "sub_verbo" | "sub verbis" => Some(LocatorType::SubVerbo),
        "v" | "v." | "vv" | "vv." | "verses" => Some(LocatorType::Verse),
        "vol" | "vol." | "volumes" => Some(LocatorType::Volume),
        "act" | "act." => Some(LocatorType::Act),
        "app" | "app." => Some(LocatorType::Appendix),
        "art" | "art." => Some(LocatorType::Article),
        "eq" | "eq." => Some(LocatorType::Equation),
        "r" | "r." => Some(LocatorType::Rule),
        "sc" | "sc." => Some(LocatorType::Scene),
        "tbl" | "tbl." => Some(LocatorType::Table),
        "tit" | "tit." => Some(LocatorType::Title),
        "ts" => Some(LocatorType::Timestamp),
        "suppl" | "suppl." => Some(LocatorType::Supplement),
        _ => None,
    };
    match mapped {
        Some(lt) => (lt, None),
        None => (LocatorType::Page, Some(raw)),
    }
}

/// Parses a leading locator label matching `citeproc-js`'s `CSL.LOCATOR_LABELS_REGEXP`
/// and `CSL.LOCATOR_LABELS_MAP` (`citeproc_commonjs.js:99, 203-249`).
///
/// Matches a leading lowercase ASCII abbreviation followed immediately by `'.'`, one or
/// more whitespace characters, and a non-empty remainder.
fn parse_js_leading_locator_label(loc_val: &str) -> Option<(&'static str, LocatorType, &str)> {
    let dot_pos = loc_val.bytes().take_while(|b| b.is_ascii_lowercase()).count();
    if dot_pos == 0 {
        return None;
    }
    let after_dot = loc_val[dot_pos..].strip_prefix('.')?;
    let rem = after_dot.trim_start_matches(char::is_whitespace);
    if rem.len() == after_dot.len() || rem.is_empty() {
        return None;
    }
    let (term_name, loc_type) = match &loc_val[..dot_pos] {
        "vrs" => ("verse", LocatorType::Verse),
        "sv" => ("sub-verbo", LocatorType::SubVerbo),
        "subpara" => ("subparagraph", LocatorType::Subparagraph),
        "op" => ("opus", LocatorType::Opus),
        "app" => ("appendix", LocatorType::Appendix),
        "art" => ("article-locator", LocatorType::ArticleLocator),
        "bk" => ("book", LocatorType::Book),
        "ch" => ("chapter", LocatorType::Chapter),
        "col" => ("column", LocatorType::Column),
        "fig" => ("figure", LocatorType::Figure),
        "fol" => ("folio", LocatorType::Folio),
        "n" => ("note", LocatorType::Note),
        "l" => ("line", LocatorType::Line),
        "no" => ("issue", LocatorType::Issue),
        "p" | "pp" => ("page", LocatorType::Page),
        "para" => ("paragraph", LocatorType::Paragraph),
        "pt" => ("part", LocatorType::Part),
        "r" => ("rule", LocatorType::Rule),
        "sched" => ("schedule", LocatorType::Schedule),
        "sec" => ("section", LocatorType::Section),
        "subsec" => ("subsection", LocatorType::Subsection),
        "supp" => ("supplement", LocatorType::Supplement),
        "tbl" => ("table", LocatorType::Table),
        "tit" => ("title-locator", LocatorType::TitleLocator),
        "vol" => ("volume", LocatorType::Volume),
        _ => return None,
    };
    Some((term_name, loc_type, rem))
}

/// Mirrors `citeproc_proc::number::lookup_locator_term` for verifying that the active
/// default locale defines the parsed locator term (`this.getTerm(tryLabel)`).
fn lookup_locator_term<'a>(
    locale: &'a Locale,
    canonical_name: &str,
    form: TermForm,
    plural: bool,
) -> Option<&'a str> {
    let form_ext = match form {
        TermForm::Long => TermFormExtended::Long,
        TermForm::Short => TermFormExtended::Short,
        TermForm::Symbol => TermFormExtended::Symbol,
        TermForm::Verb => TermFormExtended::Verb,
        TermForm::VerbShort => TermFormExtended::VerbShort,
        TermForm::Static => TermFormExtended::Short,
    };

    let lookup_lt = |lt: LocatorType| {
        locale
            .get_text_term(
                TextTermSelector::Gendered(GenderedTermSelector::Locator(lt, form)),
                plural,
            )
            .filter(|s| !s.is_empty())
    };
    let lookup_misc = |mt: MiscTerm| {
        locale
            .get_text_term(
                TextTermSelector::Simple(SimpleTermSelector::Misc(mt, form_ext)),
                plural,
            )
            .filter(|s| !s.is_empty())
    };

    if let Ok(lt) = LocatorType::from_str(canonical_name) {
        if let Some(term) = lookup_lt(lt) {
            return Some(term);
        }
        match lt {
            LocatorType::ArticleLocator => {
                if let Some(term) =
                    lookup_lt(LocatorType::Article).or_else(|| lookup_misc(MiscTerm::Article))
                {
                    return Some(term);
                }
            }
            LocatorType::TitleLocator => {
                if let Some(term) = lookup_lt(LocatorType::Title) {
                    return Some(term);
                }
            }
            _ => {}
        }
    }

    if let Ok(nv) = NumberVariable::from_str(canonical_name) {
        if let Some(term) = locale
            .get_text_term(
                TextTermSelector::Gendered(GenderedTermSelector::Number(nv, form)),
                plural,
            )
            .filter(|s| !s.is_empty())
        {
            return Some(term);
        }
    }

    if let Ok(mt) = MiscTerm::from_str(canonical_name) {
        if let Some(term) = lookup_misc(mt) {
            return Some(term);
        }
    }

    locale
        .get_custom_term(&Atom::from(canonical_name), form_ext, plural)
        .filter(|s| !s.is_empty())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClusterModeInput {
    AuthorOnly,
    SuppressAuthor,
    Composite,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClusterProperties {
    /// 0 for in-text citations; 1-based footnote index for note citations.
    #[serde(default, alias = "note")]
    pub note_index: u32,
    #[serde(default)]
    pub unsorted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<ClusterModeInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub infix: Option<String>,
}

/// Citation cluster input mirroring `citeproc-js` citation objects.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ClusterInput {
    #[serde(default, rename = "citationID", alias = "id")]
    pub citation_id: Option<String>,
    #[serde(default, rename = "citationItems", alias = "cites")]
    pub citation_items: Vec<CiteInput>,
    #[serde(default)]
    pub properties: ClusterProperties,
}

impl ClusterInput {
    pub fn new(
        citation_id: impl Into<Option<String>>,
        citation_items: Vec<CiteInput>,
        note_index: u32,
    ) -> Self {
        Self {
            citation_id: citation_id.into(),
            citation_items,
            properties: ClusterProperties {
                note_index,
                ..Default::default()
            },
        }
    }

    pub fn in_text(citation_id: impl Into<String>, citation_items: Vec<CiteInput>) -> Self {
        Self::new(Some(citation_id.into()), citation_items, 0)
    }

    pub fn note(
        citation_id: impl Into<String>,
        citation_items: Vec<CiteInput>,
        note_index: u32,
    ) -> Self {
        Self::new(Some(citation_id.into()), citation_items, note_index)
    }

    fn to_cluster_mode(&self) -> Option<ClusterMode> {
        match self.properties.mode {
            Some(ClusterModeInput::AuthorOnly) => Some(ClusterMode::AuthorOnly),
            Some(ClusterModeInput::SuppressAuthor) => {
                Some(ClusterMode::SuppressAuthor { suppress_first: 1 })
            }
            Some(ClusterModeInput::Composite) => Some(ClusterMode::Composite {
                infix: self.properties.infix.as_deref().map(Into::into),
                suppress_first: 1,
            }),
            None => None,
        }
    }
}

/// Return value of [`Engine::process_citation_cluster`], matching `citeproc-js`'s
/// `[{ bibchange }, [[index, text, id], ...]]`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ClusterResult {
    pub bib_change: bool,
    /// `(cluster_index, rendered_text, citation_id)` sorted by `cluster_index`.
    pub updates: Vec<(usize, String, String)>,
}

/// Filter value in a [`BibFilterCondition`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum BibFilterValue {
    Bool(bool),
    Str(String),
    List(Vec<String>),
}

/// Single `{ field, value }` condition inside a [`BibSectionFilter`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BibFilterCondition {
    pub field: String,
    pub value: BibFilterValue,
}

impl BibFilterCondition {
    pub fn eq_str(field: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            value: BibFilterValue::Str(value.into()),
        }
    }

    pub fn present(field: impl Into<String>, expected: bool) -> Self {
        Self {
            field: field.into(),
            value: BibFilterValue::Bool(expected),
        }
    }
}

/// Selective bibliography filter matching `citeproc-js`'s `bibsection` argument to
/// `makeBibliography(bibsection)`:
///
/// - `include`: opt-in, OR-ed across conditions
/// - `exclude`: opt-out, OR-ed across conditions (ignored if `include` is `Some`)
/// - `select`: opt-in, AND-ed across conditions (ignored if `include` or `exclude` is `Some`)
/// - `quash`: stop criteria, AND-ed across conditions (always applied after the above)
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BibSectionFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include: Option<Vec<BibFilterCondition>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude: Option<Vec<BibFilterCondition>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub select: Option<Vec<BibFilterCondition>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quash: Option<Vec<BibFilterCondition>>,
}

/// Bibliography formatting parameters returned by [`Engine::make_bibliography`],
/// matching `citeproc-js`'s `params` object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BibliographyParams {
    pub bibstart: String,
    pub bibend: String,
    pub entry_ids: Vec<Vec<String>>,
    pub hanging_indent: bool,
    pub second_field_align: Option<SecondFieldAlign>,
    pub line_spacing: u32,
    pub entry_spacing: u32,
    pub max_offset: usize,
}

/// Result returned by [`Engine::make_bibliography`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BibliographyResult {
    pub params: BibliographyParams,
    pub entries: Vec<String>,
}

// ---------------------------------------------------------------------------
// Engine
// ---------------------------------------------------------------------------

/// High-level `citeproc-js` (`CSL.Engine`)-compatible CSL processor.
pub struct Engine {
    processor: Processor,
    format: OutputFormatKind,
    format_options: FormatOptions,
    /// Current document cluster sequence as `(citation_id, note_index)`.
    cluster_order: Vec<(String, u32)>,
    /// Explicit uncited item list set by [`Engine::update_uncited_items`], if any.
    explicit_uncited: Option<Vec<String>>,
    /// True once any document cluster mutation (`process_citation_cluster`, `set_clusters`,
    /// `rebuild_processor_state`, `restore_processor_state`) has occurred, preventing an empty
    /// cluster list from re-enabling standalone `IncludeUncited::All` mode.
    has_document_state: bool,
}

impl Engine {
    /// Creates a new `Engine` from a CSL style XML string.
    ///
    /// Locale precedence matches `citeproc-js`'s `new CSL.Engine(sys, style, lang, forceLang)`:
    /// - When `force_lang` is `true` and `lang` is `Some`, `lang` overrides the style's `default-locale`.
    /// - When `force_lang` is `false`, the style's `default-locale` takes precedence if present;
    ///   otherwise `lang` is used, falling back to `en-US`.
    /// - When `fetcher` is `None`, [`BundledLocaleFetcher`] is used.
    pub fn new(
        style_xml: &str,
        lang: Option<&str>,
        force_lang: bool,
        fetcher: Option<Arc<dyn LocaleFetcher>>,
    ) -> Result<Self, EngineError> {
        let style = Style::parse_with_opts(
            style_xml,
            csl::ParseOptions {
                allow_no_info: true,
                ..Default::default()
            },
        )?;
        Self::from_parsed_style(Arc::new(style), lang, force_lang, fetcher)
    }

    /// Creates a new `Engine` from an already-parsed `Arc<Style>`, skipping XML parsing.
    pub fn from_parsed_style(
        style: Arc<Style>,
        lang: Option<&str>,
        force_lang: bool,
        fetcher: Option<Arc<dyn LocaleFetcher>>,
    ) -> Result<Self, EngineError> {
        let parsed_lang = match lang.map(str::trim).filter(|s| !s.is_empty()) {
            Some(l) => Some(parse_lang_lenient(l)?),
            None => None,
        };

        let locale_override = if force_lang {
            parsed_lang
        } else if style.default_locale.is_some() {
            None
        } else {
            parsed_lang
        };

        let format = OutputFormatKind::Html;
        // Match `citeproc-js` (`development_extensions.wrap_url_and_doi = false` by default).
        let format_options = FormatOptions {
            link_anchors: false,
        };
        let processor = Processor::from_parsed_style(
            style,
            locale_override,
            fetcher,
            format.into(),
            format_options,
            false,
        );

        Ok(Self {
            processor,
            format,
            format_options,
            cluster_order: Vec::new(),
            explicit_uncited: None,
            has_document_state: false,
        })
    }

    /// Returns the style class (`StyleClass::InText` or `StyleClass::Note`),
    /// matching `citeproc-js`'s `engine.opt.xclass`.
    pub fn xclass(&self) -> StyleClass {
        self.processor.get_style().class
    }

    /// Returns the active output format.
    pub fn output_format(&self) -> OutputFormatKind {
        self.format
    }

    /// Sets the output format (`Html`, `Plain`, or `Rtf`).
    pub fn set_output_format(&mut self, format: OutputFormatKind) {
        self.format = format;
        self.processor
            .set_output_format(format.into(), self.format_options);
    }

    /// Updates markup formatting options (such as hyperlink anchor generation).
    pub fn set_format_options(&mut self, options: FormatOptions) {
        self.format_options = options;
        self.processor
            .set_output_format(self.format.into(), self.format_options);
    }

    /// Mirrors `citeproc-js`'s `setSuppressTrailingPunctuation`: citation clusters are built
    /// without the `<citation><layout suffix>`. Nothing is stripped from the rendered text.
    pub fn set_suppress_trailing_punctuation(&mut self, suppress: bool) {
        self.processor.set_suppress_trailing_punctuation(suppress);
    }

    /// Replaces the engine's known references with `items`.
    ///
    /// If no citation clusters have been processed and [`Self::update_uncited_items`] has not
    /// been called, all loaded items are eligible for [`Self::make_bibliography`] (matching
    /// `citeproc-js`'s `updateItems` + `makeBibliography` workflow).
    pub fn update_items(&mut self, items: impl IntoIterator<Item = Reference>) {
        let refs: Vec<Reference> = items.into_iter().collect();
        self.processor.reset_references(refs);
        self.sync_uncited();
    }

    /// Adds or updates references without removing previously loaded references.
    pub fn extend_items(&mut self, items: impl IntoIterator<Item = Reference>) {
        let refs: Vec<Reference> = items.into_iter().collect();
        self.processor.extend_references(refs);
        self.sync_uncited();
    }

    /// Sets the explicit list of uncited reference IDs to include in the bibliography
    /// (passing an empty slice clears previously set uncited items).
    pub fn update_uncited_items(&mut self, ids: &[String]) {
        self.explicit_uncited = Some(ids.to_vec());
        self.sync_uncited();
    }

    /// Processes a single citation cluster in document context (`pre` before it, `post` after it),
    /// returning whether the bibliography changed and all updated `(index, text, citation_id)` triples.
    ///
    /// Matches `citeproc-js`'s forgiving note-index handling: out-of-order note indices emit a
    /// warning and proceed rather than failing.
    pub fn process_citation_cluster(
        &mut self,
        cluster: ClusterInput,
        pre: &[(String, u32)],
        post: &[(String, u32)],
    ) -> Result<ClusterResult, EngineError> {
        let citation_id = cluster
            .citation_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| self.processor.random_cluster_id_str().to_string());

        let note_index = cluster.properties.note_index;
        let mode = cluster.to_cluster_mode();
        let cites: Vec<Cite<Markup>> = cluster
            .citation_items
            .iter()
            .map(|item| self.cite_input_to_cite(item))
            .collect();

        let target_cid = self.processor.cluster_id(&citation_id);
        self.processor
            .insert_cluster(Cluster::new(target_cid, cites, mode));

        let total = pre.len() + 1 + post.len();
        let mut new_order = Vec::with_capacity(total);
        let mut positions = Vec::with_capacity(total);
        let mut index_by_cid = HashMap::with_capacity(total);

        for (pre_id, pre_note) in pre {
            let cid = self.processor.cluster_id(pre_id);
            let idx = new_order.len();
            index_by_cid.insert(cid, (idx, pre_id.clone()));
            new_order.push((pre_id.clone(), *pre_note));
            positions.push(make_cluster_position(cid, *pre_note));
        }

        let target_idx = new_order.len();
        index_by_cid.insert(target_cid, (target_idx, citation_id.clone()));
        new_order.push((citation_id.clone(), note_index));
        positions.push(make_cluster_position(target_cid, note_index));

        for (post_id, post_note) in post {
            let cid = self.processor.cluster_id(post_id);
            let idx = new_order.len();
            index_by_cid.insert(cid, (idx, post_id.clone()));
            new_order.push((post_id.clone(), *post_note));
            positions.push(make_cluster_position(cid, *post_note));
        }

        self.processor
            .set_cluster_order_forgiving(&positions)
            .map_err(|err| self.map_reordering_error(err, &index_by_cid))?;

        self.cluster_order = new_order;
        self.has_document_state = true;
        self.sync_uncited();

        let summary = self.processor.batched_updates();
        let bib_change = summary.bibliography.is_some();

        let mut updates: Vec<(usize, String, String)> = Vec::with_capacity(summary.clusters.len() + 1);
        let mut saw_target = false;
        for (cid, rendered) in summary.clusters {
            if let Some((idx, str_id)) = index_by_cid.get(&cid) {
                if *idx == target_idx {
                    saw_target = true;
                }
                updates.push((
                    *idx,
                    rendered.to_string(),
                    str_id.clone(),
                ));
            }
        }

        if !saw_target {
            if let Some(rendered) = self.processor.get_cluster(target_cid) {
                updates.push((
                    target_idx,
                    rendered.to_string(),
                    citation_id,
                ));
            }
        }

        updates.sort_by_key(|(idx, _, _)| *idx);

        Ok(ClusterResult {
            bib_change,
            updates,
        })
    }

    /// Appends a citation cluster to the end of the current document order.
    pub fn append_citation_cluster(
        &mut self,
        cluster: ClusterInput,
    ) -> Result<Vec<(usize, String, String)>, EngineError> {
        let pre = self.cluster_order.clone();
        let res = self.process_citation_cluster(cluster, &pre, &[])?;
        Ok(res.updates)
    }

    /// Previews a citation cluster at the given `(pre, post)` position without mutating
    /// the engine's document state or active output format.
    pub fn preview_citation_cluster(
        &mut self,
        cluster: ClusterInput,
        pre: &[(String, u32)],
        post: &[(String, u32)],
        format: Option<OutputFormatKind>,
    ) -> Result<String, EngineError> {
        let mode = cluster.to_cluster_mode();
        let cites: Vec<Cite<Markup>> = cluster
            .citation_items
            .iter()
            .map(|item| self.cite_input_to_cite(item))
            .collect();
        let preview = PreviewCluster::new(cites, mode);

        let mut positions = Vec::with_capacity(pre.len() + 1 + post.len());
        let mut id_lookup = HashMap::with_capacity(pre.len() + post.len());

        for (idx, (pre_id, pre_note)) in pre.iter().enumerate() {
            let cid = self.processor.cluster_id(pre_id);
            id_lookup.insert(cid, (idx, pre_id.clone()));
            positions.push(make_cluster_position(cid, *pre_note));
        }

        let preview_note = cluster.properties.note_index;
        positions.push(if preview_note == 0 {
            ClusterPosition::preview_in_text()
        } else {
            ClusterPosition::preview_note(preview_note)
        });

        for (offset, (post_id, post_note)) in post.iter().enumerate() {
            let cid = self.processor.cluster_id(post_id);
            id_lookup.insert(cid, (pre.len() + 1 + offset, post_id.clone()));
            positions.push(make_cluster_position(cid, *post_note));
        }

        let rendered = self
            .processor
            .preview_citation_cluster_forgiving(
                preview,
                PreviewPosition::MarkWithZero(&positions),
                format.map(Into::into),
            )
            .map_err(|err| self.map_reordering_error(err, &id_lookup))?;

        Ok(rendered.to_string())
    }

    /// Formats a standalone citation cluster from `items` without modifying the document's
    /// active citation list, matching `citeproc-js`'s `makeCitationCluster`.
    pub fn make_citation_cluster(&mut self, items: Vec<CiteInput>) -> Result<String, EngineError> {
        if items.is_empty() {
            return Ok(String::new());
        }
        let note_index = if self.xclass() == StyleClass::Note {
            1
        } else {
            0
        };
        let cluster = ClusterInput::new(None, items, note_index);
        self.preview_citation_cluster(cluster, &[], &[], None)
    }

    fn load_clusters_batch(
        &mut self,
        clusters: Vec<ClusterInput>,
        uncited: Option<&[String]>,
    ) -> Result<Vec<citeproc_db::ClusterId>, EngineError> {
        // Resolve cluster IDs and deterministically deduplicate duplicate `citation_id`s
        // (keeping the last occurrence so `clusters_ordered` never contains duplicate IDs).
        let mut resolved: Vec<Option<(String, citeproc_db::ClusterId, u32, Cluster)>> =
            Vec::with_capacity(clusters.len());
        let mut seen_pos: HashMap<citeproc_db::ClusterId, usize> =
            HashMap::with_capacity(clusters.len());

        for c in clusters {
            let citation_id = c
                .citation_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| self.processor.random_cluster_id_str().to_string());
            let note_index = c.properties.note_index;
            let mode = c.to_cluster_mode();
            let cites: Vec<Cite<Markup>> = c
                .citation_items
                .iter()
                .map(|item| self.cite_input_to_cite(item))
                .collect();
            let cid = self.processor.cluster_id(&citation_id);

            if let Some(prev_idx) = seen_pos.insert(cid, resolved.len()) {
                log::warn!(
                    "duplicate citation_id `{}` in batch; keeping last occurrence",
                    citation_id
                );
                resolved[prev_idx] = None;
            }
            resolved.push(Some((
                citation_id,
                cid,
                note_index,
                Cluster::new(cid, cites, mode),
            )));
        }

        let count = seen_pos.len();
        let mut internal_clusters = Vec::with_capacity(count);
        let mut order = Vec::with_capacity(count);
        let mut positions = Vec::with_capacity(count);
        let mut cids = Vec::with_capacity(count);

        for entry in resolved.into_iter().flatten() {
            let (citation_id, cid, note_index, cluster) = entry;
            internal_clusters.push(cluster);
            order.push((citation_id, note_index));
            positions.push(make_cluster_position(cid, note_index));
            cids.push(cid);
        }

        self.processor.init_clusters(internal_clusters);
        self.processor.set_cluster_order_forgiving(&positions)?;
        self.cluster_order = order;
        self.has_document_state = true;
        self.explicit_uncited = uncited.map(|ids| ids.to_vec());
        self.sync_uncited();

        Ok(cids)
    }

    /// Batch-loads a complete ordered list of document clusters and an optional list of uncited
    /// reference IDs, refreshing diff baselines for subsequent incremental updates.
    pub fn set_clusters(
        &mut self,
        clusters: Vec<ClusterInput>,
        uncited: Option<&[String]>,
    ) -> Result<(), EngineError> {
        let _ = self.load_clusters_batch(clusters, uncited)?;
        self.processor.reset_last_clusters();
        let _ = self.processor.compute();
        self.processor.refresh_bibliography_baseline();
        Ok(())
    }

    /// Rebuilds the processor state from a complete ordered list of document clusters and
    /// an optional list of uncited reference IDs, returning `(citation_id, note_index, rendered)`
    /// triples in document order.
    pub fn rebuild_processor_state(
        &mut self,
        clusters: Vec<ClusterInput>,
        uncited: Option<&[String]>,
    ) -> Result<Vec<(String, u32, String)>, EngineError> {
        self.rebuild_processor_state_with_bib(clusters, uncited, true)
    }

    /// Same as [`Engine::rebuild_processor_state`], allowing callers that will not emit a
    /// bibliography (or will immediately build it explicitly) to skip eagerly refreshing the
    /// bibliography diff baseline.
    pub(crate) fn rebuild_processor_state_with_bib(
        &mut self,
        clusters: Vec<ClusterInput>,
        uncited: Option<&[String]>,
        refresh_bib: bool,
    ) -> Result<Vec<(String, u32, String)>, EngineError> {
        let cids = self.load_clusters_batch(clusters, uncited)?;

        // Single-shot compute of all clusters and optionally refresh diff baselines for subsequent
        // `process_citation_cluster` calls.
        self.processor.reset_last_clusters();
        let computed = self.processor.compute();
        if refresh_bib {
            self.processor.refresh_bibliography_baseline();
        }
        let computed_map: HashMap<citeproc_db::ClusterId, Arc<citeproc_io::SmartString>> =
            computed.into_iter().collect();

        let mut out = Vec::with_capacity(self.cluster_order.len());
        for (cid, (citation_id, note_index)) in cids.into_iter().zip(self.cluster_order.iter()) {
            let rendered = if let Some(s) = computed_map.get(&cid) {
                s.to_string()
            } else {
                self.processor
                    .get_cluster(cid)
                    .map(|s| s.to_string())
                    .unwrap_or_default()
            };
            out.push((citation_id.clone(), *note_index, rendered));
        }

        Ok(out)
    }

    /// Restores processor state from a saved list of clusters (deprecated in `citeproc-js`
    /// in favor of [`Engine::rebuild_processor_state`]).
    pub fn restore_processor_state(
        &mut self,
        clusters: Vec<ClusterInput>,
    ) -> Result<Vec<(String, u32, String)>, EngineError> {
        self.rebuild_processor_state(clusters, None)
    }

    /// Generates the formatted bibliography and its formatting metadata, optionally filtered
    /// by a `citeproc-js`-compatible [`BibSectionFilter`].
    ///
    /// Returns `None` if the active style does not define a `<bibliography>` element.
    pub fn make_bibliography(
        &mut self,
        filter: Option<&BibSectionFilter>,
    ) -> Option<BibliographyResult> {
        let style = self.processor.get_style();
        let bib_spec = style.bibliography.as_ref()?;

        self.sync_uncited();
        let all_entries = self.processor.get_bibliography();

        let mut kept_entries = Vec::with_capacity(all_entries.len());
        for entry in all_entries {
            if let Some(section) = filter {
                let refr = self.processor.get_reference(entry.id.clone());
                if !matches_bib_section(section, entry.id.as_ref(), refr.as_deref()) {
                    continue;
                }
            }
            kept_entries.push(entry);
        }

        let max_offset = self
            .processor
            .bibliography_max_offset(kept_entries.iter().map(|e| &e.id));

        let (bibstart, bibend) = match self.format {
            OutputFormatKind::Html => ("<div class=\"csl-bib-body\">\n".to_owned(), "</div>".to_owned()),
            OutputFormatKind::Plain => (String::new(), String::new()),
            OutputFormatKind::Rtf => ("{\\rtf ".to_owned(), "}".to_owned()),
        };

        let mut entry_ids = Vec::with_capacity(kept_entries.len());
        let mut entries = Vec::with_capacity(kept_entries.len());
        for entry in kept_entries {
            entry_ids.push(vec![entry.id.to_string()]);
            let formatted = match self.format {
                OutputFormatKind::Html => {
                    format!("  <div class=\"csl-entry\">{}</div>\n", entry.value)
                }
                OutputFormatKind::Plain => format!("{}\n", entry.value),
                OutputFormatKind::Rtf => entry.value.to_string(),
            };
            entries.push(formatted);
        }

        let second_field_align = bib_spec.second_field_align.as_ref().map(|s| match s {
            csl::style::SecondFieldAlign::Flush => SecondFieldAlign::Flush,
            csl::style::SecondFieldAlign::Margin => SecondFieldAlign::Margin,
        });

        Some(BibliographyResult {
            params: BibliographyParams {
                bibstart,
                bibend,
                entry_ids,
                hanging_indent: bib_spec.hanging_indent,
                second_field_align,
                line_spacing: bib_spec.line_spacing,
                entry_spacing: bib_spec.entry_spacing,
                max_offset,
            },
            entries,
        })
    }

    /// Provides read-only access to the underlying low-level [`Processor`].
    pub fn processor(&self) -> &Processor {
        &self.processor
    }

    /// Provides mutable access to the underlying low-level [`Processor`].
    pub fn processor_mut(&mut self) -> &mut Processor {
        &mut self.processor
    }

    fn sync_uncited(&mut self) {
        if let Some(ref ids) = self.explicit_uncited {
            if ids.is_empty() {
                self.processor.include_uncited(IncludeUncited::None);
            } else {
                self.processor
                    .include_uncited(IncludeUncited::Specific(ids.clone()));
            }
        } else if !self.has_document_state && self.cluster_order.is_empty() {
            // Standalone bibliography workflow: `update_items(...)` then `make_bibliography()`.
            self.processor.include_uncited(IncludeUncited::All);
        } else {
            self.processor.include_uncited(IncludeUncited::None);
        }
    }

    fn map_reordering_error(
        &self,
        err: ReorderingError,
        id_lookup: &HashMap<citeproc_db::ClusterId, (usize, String)>,
    ) -> EngineError {
        match err {
            ReorderingError::NonExistentCluster(cid) => {
                if let Some((_, name)) = id_lookup.get(&cid) {
                    EngineError::NonExistentCluster(name.clone())
                } else {
                    EngineError::Reordering(err)
                }
            }
            other => EngineError::Reordering(other),
        }
    }

    fn cite_input_to_cite(&self, input: &CiteInput) -> Cite<Markup> {
        let label_allows_parse = match input.label.as_deref().map(str::trim).filter(|s| !s.is_empty())
        {
            None => true,
            Some("page") => true,
            Some(_) => false,
        };
        let is_legal_skip = self
            .processor
            .reference(Atom::from(input.id.as_str()))
            .map_or(false, |r| {
                matches!(
                    r.csl_type,
                    CslType::Bill
                        | CslType::Gazette
                        | CslType::Legislation
                        | CslType::Regulation
                        | CslType::Treaty
                )
            });

        if label_allows_parse && !is_legal_skip {
            if let Some(trimmed_loc) = input
                .locator
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if let Some((term_name, parsed_lt, rest)) =
                    parse_js_leading_locator_label(trimmed_loc)
                {
                    if lookup_locator_term(
                        &self.processor.default_locale(),
                        term_name,
                        TermForm::Long,
                        false,
                    )
                    .is_some()
                    {
                        let mut cite = input.to_cite();
                        cite.locators = Some(Locators::Single(Locator {
                            locator: NumberLike::Str(rest.trim_end().to_owned()),
                            loc_type: parsed_lt,
                        }));
                        return cite;
                    }
                }
            }
        }
        input.to_cite()
    }
}

fn make_cluster_position(cid: citeproc_db::ClusterId, note_index: u32) -> ClusterPosition {
    if note_index == 0 {
        ClusterPosition::in_text(cid)
    } else {
        ClusterPosition::note(cid, note_index)
    }
}

// ---------------------------------------------------------------------------
// BibSectionFilter evaluation (exact citeproc-js semantics)
// ---------------------------------------------------------------------------

fn matches_bib_section(section: &BibSectionFilter, id: &str, refr: Option<&Reference>) -> bool {
    let mut include = true;

    if let Some(ref specs) = section.include {
        // Opt-in: OR-ed across specs.
        include = specs
            .iter()
            .any(|spec| eval_condition(spec, id, refr));
    } else if let Some(ref specs) = section.exclude {
        // Opt-out: OR-ed across specs.
        if specs.iter().any(|spec| eval_condition(spec, id, refr)) {
            include = false;
        }
    } else if let Some(ref specs) = section.select {
        // Multi-condition opt-in: AND-ed across specs.
        include = specs.iter().all(|spec| eval_condition(spec, id, refr));
    }

    if let Some(ref specs) = section.quash {
        // Stop criteria: AND-ed across specs.
        if !specs.is_empty() && specs.iter().all(|spec| eval_condition(spec, id, refr)) {
            include = false;
        }
    }

    include
}

fn eval_condition(spec: &BibFilterCondition, id: &str, refr: Option<&Reference>) -> bool {
    let values = extract_field_values(&spec.field, id, refr);
    match &spec.value {
        BibFilterValue::Bool(expected) => {
            let present = !values.is_empty();
            if *expected {
                present
            } else {
                !present
            }
        }
        BibFilterValue::Str(s) => {
            if s.is_empty() {
                values.is_empty()
            } else {
                values.iter().any(|v| v == s)
            }
        }
        BibFilterValue::List(list) => {
            if list.is_empty() {
                values.is_empty()
            } else {
                list.iter().any(|target| values.iter().any(|v| v == target))
            }
        }
    }
}

fn extract_field_values(field: &str, id: &str, refr: Option<&Reference>) -> Vec<String> {
    match field {
        "id" => return vec![id.to_owned()],
        "type" => {
            return refr
                .map(|r| match r.custom_type.as_deref() {
                    Some(ct) if ct.is_empty() => Vec::new(),
                    Some(ct) => vec![ct.to_owned()],
                    None => vec![r.csl_type.as_ref().to_owned()],
                })
                .unwrap_or_default();
        }
        "language" => {
            return refr
                .and_then(|r| r.language.as_ref())
                .map(|l| vec![l.to_string()])
                .unwrap_or_default();
        }
        _ => {}
    }

    let refr = match refr {
        Some(r) => r,
        None => return Vec::new(),
    };

    let features = Features::default();
    let var = match AnyVariable::get_attr(field, &features) {
        Ok(v) => v,
        Err(_) => {
            return match refr.custom(field) {
                Some(val) if !val.is_empty() => vec![val.to_owned()],
                _ => Vec::new(),
            };
        }
    };

    match var {
        AnyVariable::Ordinary(v) => match refr.ordinary.get(&v) {
            Some(val) if !val.is_empty() => vec![val.clone()],
            _ => Vec::new(),
        },
        AnyVariable::Number(v) => match refr.number.get(&v) {
            Some(NumberLike::Str(s)) if !s.is_empty() => vec![s.clone()],
            Some(NumberLike::Num(n)) => vec![n.to_string()],
            _ => Vec::new(),
        },
        AnyVariable::Name(v) => match refr.name.get(&v) {
            Some(names) if !names.is_empty() => {
                let mut out = Vec::with_capacity(names.len());
                for name in names {
                    match name {
                        citeproc_io::Name::Literal { literal, .. } => {
                            if !literal.is_empty() {
                                out.push(literal.to_string());
                            }
                        }
                        citeproc_io::Name::Person(p) => {
                            if let Some(ref fam) = p.family {
                                if !fam.is_empty() {
                                    out.push(fam.to_string());
                                }
                            }
                            if let Some(ref giv) = p.given {
                                if !giv.is_empty() {
                                    out.push(giv.to_string());
                                }
                            }
                        }
                    }
                }
                out
            }
            _ => Vec::new(),
        },
        AnyVariable::Date(v) => match refr.date.get(&v) {
            Some(citeproc_io::DateOrRange::Literal { literal, .. }) if !literal.is_empty() => {
                vec![literal.to_string()]
            }
            Some(citeproc_io::DateOrRange::Single(d)) => vec![d.year.to_string()],
            Some(citeproc_io::DateOrRange::Range(start, _)) => vec![start.year.to_string()],
            _ => Vec::new(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use csl::{CslType, Locale, Variable};

    const AUTHOR_DATE_STYLE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info>
    <title>Test Author-Date</title>
    <id>http://example.com/test-author-date</id>
    <updated>2026-01-01T00:00:00Z</updated>
  </info>
  <citation>
    <layout prefix="(" suffix=")" delimiter="; ">
      <group delimiter=", ">
        <names variable="author">
          <name form="short"/>
        </names>
        <date variable="issued">
          <date-part name="year"/>
        </date>
      </group>
    </layout>
  </citation>
  <bibliography hanging-indent="true" entry-spacing="1" line-spacing="2">
    <sort>
      <key variable="title"/>
    </sort>
    <layout suffix=".">
      <group delimiter=". ">
        <names variable="author">
          <name/>
        </names>
        <text variable="title" font-style="italic"/>
        <date variable="issued">
          <date-part name="year"/>
        </date>
      </group>
    </layout>
  </bibliography>
</style>"#;

    const NUMERIC_FLUSH_STYLE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info>
    <title>Test Numeric Flush</title>
    <id>http://example.com/test-numeric-flush</id>
    <updated>2026-01-01T00:00:00Z</updated>
  </info>
  <citation>
    <layout prefix="[" suffix="]" delimiter=", ">
      <text variable="citation-number"/>
    </layout>
  </citation>
  <bibliography second-field-align="flush" entry-spacing="0" line-spacing="1">
    <layout>
      <text variable="citation-number" suffix=". "/>
      <text variable="title"/>
    </layout>
  </bibliography>
</style>"#;

    const NOTE_STYLE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
  <info>
    <title>Test Note</title>
    <id>http://example.com/test-note</id>
    <updated>2026-01-01T00:00:00Z</updated>
  </info>
  <citation>
    <layout delimiter="; " suffix=".">
      <choose>
        <if position="ibid">
          <text value="Ibid"/>
        </if>
        <else-if position="subsequent">
          <group delimiter=", ">
            <text variable="title"/>
            <text value="subsequent"/>
          </group>
        </else-if>
        <else>
          <text variable="title"/>
        </else>
      </choose>
    </layout>
  </citation>
</style>"#;

    fn make_ref(id: &str, csl_type: CslType, family: &str, title: &str, year: i32) -> Reference {
        let mut r = Reference::empty(Atom::from(id), csl_type);
        r.ordinary.insert(Variable::Title, title.to_owned());
        r.name.insert(
            csl::NameVariable::Author,
            vec![citeproc_io::Name::Person(citeproc_io::PersonName {
                family: Some(family.into()),
                given: Some("Alex".into()),
                ..Default::default()
            })],
        );
        r.date.insert(
            csl::DateVariable::Issued,
            citeproc_io::DateOrRange::Single(citeproc_io::Date::new(year, 0, 0)),
        );
        r
    }

    #[test]
    fn bundled_locale_fetcher_resolves_and_never_panics() {
        use csl::{DateForm, MiscTerm, SimpleTermSelector, TermFormExtended};

        let fetcher = BundledLocaleFetcher::new();
        let en = fetcher.fetch_string(&Lang::en_us()).unwrap();
        assert!(en.is_some());
        let en_locale = Locale::parse(en.as_deref().unwrap()).expect("en-US locale must parse");
        assert_eq!(en_locale.lang, Some(Lang::en_us()));
        assert_eq!(
            en_locale
                .simple_terms
                .get(&SimpleTermSelector::Misc(MiscTerm::And, TermFormExtended::Long))
                .map(|t| t.singular()),
            Some("and")
        );
        assert_eq!(
            en_locale
                .simple_terms
                .get(&SimpleTermSelector::Misc(MiscTerm::EtAl, TermFormExtended::Long))
                .map(|t| t.singular()),
            Some("et al.")
        );
        assert!(
            en_locale
                .dates
                .get(&DateForm::Text)
                .map_or(false, |d| !d.date_parts.is_empty()),
            "en-US locale must define a text date format"
        );
        assert!(
            en_locale
                .dates
                .get(&DateForm::Numeric)
                .map_or(false, |d| !d.date_parts.is_empty()),
            "en-US locale must define a numeric date format"
        );

        let de = Lang::from_str("de-DE").unwrap();
        let de_xml = fetcher.fetch_string(&de).unwrap();
        #[cfg(feature = "bundled-locales")]
        {
            assert!(de_xml.is_some());
            let de_locale =
                Locale::parse(de_xml.as_deref().unwrap()).expect("de-DE locale must parse");
            assert_eq!(de_locale.lang, Some(de.clone()));
            assert_eq!(
                de_locale
                    .simple_terms
                    .get(&SimpleTermSelector::Misc(MiscTerm::And, TermFormExtended::Long))
                    .map(|t| t.singular()),
                Some("und")
            );
            assert_eq!(
                de_locale
                    .simple_terms
                    .get(&SimpleTermSelector::Misc(MiscTerm::Ibid, TermFormExtended::Long))
                    .map(|t| t.singular()),
                Some("ebd.")
            );
            assert!(
                de_locale
                    .dates
                    .get(&DateForm::Text)
                    .map_or(false, |d| !d.date_parts.is_empty()),
                "de-DE locale must define a text date format"
            );
            assert!(
                de_locale
                    .dates
                    .get(&DateForm::Numeric)
                    .map_or(false, |d| !d.date_parts.is_empty()),
                "de-DE locale must define a numeric date format"
            );
        }
        #[cfg(not(feature = "bundled-locales"))]
        {
            assert!(de_xml.is_none());
        }

        // Unknown language returns Ok(None) cleanly
        let unknown = Lang::klingon();
        assert!(fetcher.fetch_string(&unknown).unwrap().is_none());
    }

    #[test]
    fn chained_locale_fetcher_prefers_custom_then_bundled() {
        let custom_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<locale xmlns="http://purl.org/net/xbiblio/csl" version="1.0" xml:lang="en-US">
  <terms><term name="and">CUSTOM_AND</term></terms>
</locale>"#;
        let mut map = HashMap::new();
        map.insert("en_US".to_owned(), custom_xml.to_owned());
        let chained = ChainedLocaleFetcher::with_custom_map(map);

        let fetched = chained.fetch_string(&Lang::en_us()).unwrap().unwrap();
        assert!(fetched.contains("CUSTOM_AND"));
    }

    #[test]
    fn engine_citation_clusters_and_bibliography_filters() {
        let mut engine = Engine::new(AUTHOR_DATE_STYLE, Some("en-US"), false, None).unwrap();
        assert_eq!(engine.xclass(), StyleClass::InText);

        let r1 = make_ref("r1", CslType::Book, "Smith", "Alpha Book", 2020);
        let r2 = make_ref("r2", CslType::ArticleJournal, "Jones", "Beta Article", 2021);
        let r3 = make_ref("r3", CslType::Report, "Clark", "Gamma Report", 2022);
        engine.update_items(vec![r1, r2, r3]);

        // Process two clusters incrementally
        let res1 = engine
            .process_citation_cluster(
                ClusterInput::in_text("c1", vec![CiteInput::new("r1")]),
                &[],
                &[],
            )
            .unwrap();
        assert!(res1.bib_change);
        assert_eq!(res1.updates, vec![(0, "(Smith, 2020)".into(), "c1".into())]);

        let appended = engine
            .append_citation_cluster(ClusterInput::in_text("c2", vec![CiteInput::new("r2")]))
            .unwrap();
        assert_eq!(appended, vec![(1, "(Jones, 2021)".into(), "c2".into())]);

        // Uncited r3 should NOT appear until added via update_uncited_items
        let bib = engine.make_bibliography(None).unwrap();
        assert_eq!(bib.entries.len(), 2);
        assert_eq!(bib.params.entry_ids, vec![vec!["r1"], vec!["r2"]]);
        assert!(bib.params.hanging_indent);
        assert_eq!(bib.params.line_spacing, 2);
        assert_eq!(bib.params.entry_spacing, 1);

        // Add uncited r3
        engine.update_uncited_items(&["r3".to_owned()]);
        let bib_all = engine.make_bibliography(None).unwrap();
        assert_eq!(bib_all.entries.len(), 3);

        // Include filter (OR)
        let filter_inc = BibSectionFilter {
            include: Some(vec![BibFilterCondition::eq_str("type", "book")]),
            ..Default::default()
        };
        let bib_inc = engine.make_bibliography(Some(&filter_inc)).unwrap();
        assert_eq!(bib_inc.params.entry_ids, vec![vec!["r1"]]);

        // Exclude filter (OR)
        let filter_exc = BibSectionFilter {
            exclude: Some(vec![BibFilterCondition::eq_str("type", "report")]),
            ..Default::default()
        };
        let bib_exc = engine.make_bibliography(Some(&filter_exc)).unwrap();
        assert_eq!(bib_exc.params.entry_ids, vec![vec!["r1"], vec!["r2"]]);

        // Select (AND) + Quash (AND)
        let filter_sel_quash = BibSectionFilter {
            select: Some(vec![BibFilterCondition::present("title", true)]),
            quash: Some(vec![
                BibFilterCondition::eq_str("type", "article-journal"),
                BibFilterCondition::eq_str("id", "r2"),
            ]),
            ..Default::default()
        };
        let bib_sq = engine.make_bibliography(Some(&filter_sel_quash)).unwrap();
        assert_eq!(bib_sq.params.entry_ids, vec![vec!["r1"], vec!["r3"]]);
    }

    #[test]
    fn engine_max_offset_computes_longest_left_margin() {
        let mut engine = Engine::new(NUMERIC_FLUSH_STYLE, None, false, None).unwrap();
        let refs: Vec<Reference> = (1..=12)
            .map(|i| {
                make_ref(
                    &format!("r{i}"),
                    CslType::Book,
                    "Author",
                    &format!("Title {i}"),
                    2020,
                )
            })
            .collect();
        engine.update_items(refs);

        // Standalone bibliography without explicit clusters works via update_items
        let bib = engine.make_bibliography(None).unwrap();
        assert_eq!(bib.entries.len(), 12);
        assert_eq!(bib.params.second_field_align, Some(SecondFieldAlign::Flush));
        // Longest left-margin is "12. " => 4 characters (vs "1. " => 3)
        assert_eq!(bib.params.max_offset, 4);

        // Also check Processor::get_bibliography_meta directly
        let meta = engine.processor().get_bibliography_meta().unwrap();
        assert_eq!(meta.max_offset, 4);
    }

    #[test]
    fn engine_preview_is_non_mutating_and_supports_format_override() {
        let mut engine = Engine::new(AUTHOR_DATE_STYLE, None, false, None).unwrap();
        engine.update_items(vec![
            make_ref("r1", CslType::Book, "Smith", "Alpha", 2020),
            make_ref("r2", CslType::Book, "Jones", "Beta", 2021),
        ]);
        engine
            .process_citation_cluster(
                ClusterInput::in_text("c1", vec![CiteInput::new("r1")]),
                &[],
                &[],
            )
            .unwrap();

        let preview = engine
            .preview_citation_cluster(
                ClusterInput::in_text("preview-tmp", vec![CiteInput::new("r2")]),
                &[("c1".into(), 0)],
                &[],
                Some(OutputFormatKind::Plain),
            )
            .unwrap();
        assert_eq!(preview, "(Jones, 2021)");
        assert_eq!(engine.output_format(), OutputFormatKind::Html);

        // Document state is untouched: bibliography still contains only r1
        let bib = engine.make_bibliography(None).unwrap();
        assert_eq!(bib.params.entry_ids, vec![vec!["r1"]]);
    }

    #[test]
    fn engine_forgiving_out_of_order_notes_and_suppress_trailing_punc() {
        let mut engine = Engine::new(NOTE_STYLE, None, false, None).unwrap();
        assert_eq!(engine.xclass(), StyleClass::Note);
        engine.update_items(vec![
            make_ref("r1", CslType::Book, "Smith", "First Book", 2020),
            make_ref("r2", CslType::Book, "Jones", "Second Book", 2021),
        ]);

        // Out-of-order note numbers [3, 1] should succeed in Engine (matching citeproc-js)
        let _ = engine
            .process_citation_cluster(
                ClusterInput::note("n1", vec![CiteInput::new("r1")], 3),
                &[],
                &[],
            )
            .unwrap();
        let res = engine
            .process_citation_cluster(
                ClusterInput::note("n2", vec![CiteInput::new("r2")], 1),
                &[("n1".into(), 3)],
                &[],
            )
            .unwrap();
        assert!(res.updates.iter().any(|(_, txt, id)| id == "n2" && txt == "Second Book."));

        // Suppress trailing punctuation
        engine.set_suppress_trailing_punctuation(true);
        let standalone = engine
            .make_citation_cluster(vec![CiteInput::new("r1")])
            .unwrap();
        assert_eq!(standalone, "First Book");
    }

    #[test]
    fn engine_rebuild_and_restore_processor_state() {
        let mut engine = Engine::new(NOTE_STYLE, None, false, None).unwrap();
        engine.update_items(vec![
            make_ref("r1", CslType::Book, "Smith", "Alpha", 2020),
            make_ref("r2", CslType::Book, "Jones", "Beta", 2021),
        ]);

        let rebuilt = engine
            .rebuild_processor_state(
                vec![
                    ClusterInput::note("c1", vec![CiteInput::new("r1")], 1),
                    ClusterInput::note("c2", vec![CiteInput::new("r1")], 2),
                ],
                None,
            )
            .unwrap();
        assert_eq!(rebuilt.len(), 2);
        assert_eq!(rebuilt[0], ("c1".into(), 1, "Alpha.".into()));
        assert_eq!(rebuilt[1], ("c2".into(), 2, "Ibid.".into()));

        // Restore with empty resets cleanly
        let restored = engine.restore_processor_state(vec![]).unwrap();
        assert!(restored.is_empty());
    }

    #[test]
    fn map_locale_fetcher_does_not_shadow_bundled_exact_locales() {
        let custom_en_us = r#"<?xml version="1.0" encoding="utf-8"?>
<locale xmlns="http://purl.org/net/xbiblio/csl" version="1.0" xml:lang="en-US">
  <terms><term name="and">CUSTOM_EN_US_AND</term></terms>
</locale>"#;
        let mut map = HashMap::new();
        map.insert("en-US".to_owned(), Arc::new(custom_en_us.to_owned()));
        let chained = ChainedLocaleFetcher::with_custom_arc_map(map);

        // Exact custom locale is returned for en-US.
        let en_us = chained.fetch_string(&Lang::en_us()).unwrap().unwrap();
        assert!(en_us.contains("CUSTOM_EN_US_AND"));

        // Exact bundled locale en-GB MUST NOT be shadowed by custom en-US!
        #[cfg(feature = "bundled-locales")]
        {
            let en_gb_lang = Lang::from_str("en-GB").unwrap();
            let en_gb = chained.fetch_string(&en_gb_lang).unwrap().unwrap();
            assert!(
                !en_gb.contains("CUSTOM_EN_US_AND"),
                "custom en-US must not shadow bundled en-GB"
            );
            assert!(
                en_gb.contains("xml:lang=\"en-GB\""),
                "expected bundled en-GB XML, got: {}",
                &en_gb[..en_gb.len().min(120)]
            );
        }
    }

    #[test]
    fn empty_batch_does_not_enable_include_uncited_all_and_clears_explicit_uncited() {
        let mut engine = Engine::new(AUTHOR_DATE_STYLE, Some("en-US"), false, None).unwrap();
        engine.update_items(vec![
            make_ref("r1", CslType::Book, "Smith", "Alpha Book", 2020),
            make_ref("r2", CslType::Book, "Jones", "Beta Book", 2021),
        ]);

        // 1. Empty rebuild_processor_state must yield an EMPTY bibliography (not full library).
        let rebuilt = engine.rebuild_processor_state(vec![], None).unwrap();
        assert!(rebuilt.is_empty());
        let bib = engine.make_bibliography(None).unwrap();
        assert!(
            bib.entries.is_empty(),
            "empty batch must not turn IncludeUncited::All on; got {:?}",
            bib.params.entry_ids
        );

        // 2. Explicit uncited is applied when supplied, then CLEARED when next batch passes None.
        engine
            .set_clusters(vec![], Some(&["r1".to_owned()]))
            .unwrap();
        let bib_uncited = engine.make_bibliography(None).unwrap();
        assert_eq!(bib_uncited.params.entry_ids, vec![vec!["r1"]]);

        engine.set_clusters(vec![], None).unwrap();
        let bib_cleared = engine.make_bibliography(None).unwrap();
        assert!(
            bib_cleared.entries.is_empty(),
            "old explicit_uncited leaked after set_clusters(..., None): {:?}",
            bib_cleared.params.entry_ids
        );

        // 3. restore_processor_state(vec![]) after citing r1 must also yield an empty bibliography.
        engine
            .process_citation_cluster(
                ClusterInput::in_text("c1", vec![CiteInput::new("r1")]),
                &[],
                &[],
            )
            .unwrap();
        assert_eq!(engine.make_bibliography(None).unwrap().entries.len(), 1);
        engine.restore_processor_state(vec![]).unwrap();
        assert!(engine.make_bibliography(None).unwrap().entries.is_empty());
    }

    #[test]
    fn batch_deduplicates_duplicate_citation_ids_and_refreshes_diff_baselines() {
        let mut engine = Engine::new(AUTHOR_DATE_STYLE, Some("en-US"), false, None).unwrap();
        engine.update_items(vec![
            make_ref("r1", CslType::Book, "Smith", "Alpha Book", 2020),
            make_ref("r2", CslType::Book, "Jones", "Beta Book", 2021),
        ]);

        // Duplicate citation_id "dup" keeps the last occurrence deterministically without
        // pushing duplicate ClusterIds into clusters_ordered.
        let rebuilt = engine
            .rebuild_processor_state(
                vec![
                    ClusterInput::in_text("dup", vec![CiteInput::new("r1")]),
                    ClusterInput::in_text("dup", vec![CiteInput::new("r2")]),
                ],
                None,
            )
            .unwrap();
        assert_eq!(rebuilt.len(), 1);
        assert_eq!(rebuilt[0], ("dup".into(), 0, "(Jones, 2021)".into()));
        assert_eq!(
            engine.make_bibliography(None).unwrap().params.entry_ids,
            vec![vec!["r2"]]
        );

        // Subsequent process_citation_cluster citing the SAME item r2 should see:
        // - bib_change == false (because rebuild_processor_state refreshed last_bibliography)
        // - updates only containing c2 (because rebuild_processor_state refreshed last_clusters)
        let res_same = engine
            .process_citation_cluster(
                ClusterInput::in_text("c2", vec![CiteInput::new("r2")]),
                &[("dup".into(), 0)],
                &[],
            )
            .unwrap();
        assert!(!res_same.bib_change, "expected bib_change == false for already-cited item");
        assert_eq!(res_same.updates, vec![(1, "(Jones, 2021)".into(), "c2".into())]);

        // Now test set_clusters baseline refresh too.
        engine
            .set_clusters(vec![ClusterInput::in_text("s1", vec![CiteInput::new("r1")])], None)
            .unwrap();
        let res_after_set = engine
            .process_citation_cluster(
                ClusterInput::in_text("s2", vec![CiteInput::new("r1")]),
                &[("s1".into(), 0)],
                &[],
            )
            .unwrap();
        assert!(
            !res_after_set.bib_change,
            "expected bib_change == false after set_clusters baseline refresh"
        );
        assert_eq!(
            res_after_set.updates,
            vec![(1, "(Smith, 2020)".into(), "s2".into())]
        );
    }

    #[test]
    fn bib_section_filter_supports_custom_type_and_custom_fields() {
        let mut engine = Engine::new(AUTHOR_DATE_STYLE, Some("en-US"), false, None).unwrap();
        let mut r1 = make_ref("r1", CslType::Document, "Smith", "Alpha", 2020);
        r1.custom_type = Some(Atom::from("clinical-guideline"));
        r1.custom.insert(Atom::from("categories"), "oncology".to_owned());

        let mut r2 = make_ref("r2", CslType::Book, "Jones", "Beta", 2021);
        r2.custom.insert(Atom::from("categories"), "surgery".to_owned());

        engine.update_items(vec![r1, r2]);

        let by_custom_type = BibSectionFilter {
            include: Some(vec![BibFilterCondition::eq_str("type", "clinical-guideline")]),
            ..Default::default()
        };
        let bib1 = engine.make_bibliography(Some(&by_custom_type)).unwrap();
        assert_eq!(bib1.params.entry_ids, vec![vec!["r1"]]);

        let by_custom_field = BibSectionFilter {
            include: Some(vec![BibFilterCondition::eq_str("categories", "surgery")]),
            ..Default::default()
        };
        let bib2 = engine.make_bibliography(Some(&by_custom_field)).unwrap();
        assert_eq!(bib2.params.entry_ids, vec![vec!["r2"]]);
    }

    // ----------------------------------------------------------------------------------
    // `setSuppressTrailingPunctuation`: citeproc-js 1.4.63 (`CSL.getCitationCluster`,
    // citeproc_commonjs.js:8045-8053 and :8238) only skips assigning the `<layout suffix>` to
    // the last cite of the cluster. Nothing is stripped from the rendered text: the layout prefix,
    // the delimiters, and cite-item affixes (even ones ending in `.`) are untouched, and a
    // layout suffix that is not punctuation (e.g. `)`) is skipped too. The expected strings
    // below come from running citeproc-js 1.4.63 on the same styles and items.
    // ----------------------------------------------------------------------------------

    fn suppress_style(key: &str) -> String {
        const AY: &str = r#"<group delimiter=" "><names variable="author"><name form="short"/></names><date variable="issued"><date-part name="year"/></date></group>"#;
        const AYQ: &str = r#"<group delimiter=", "><names variable="author"><name form="short"/></names><text variable="title" quotes="true"/></group>"#;
        const AYI: &str = r#"<group delimiter=", "><names variable="author"><name form="short"/></names><text variable="title" font-style="italic"/></group>"#;
        const AYL: &str = r#"<group delimiter=", "><names variable="author"><name form="short"/></names><date variable="issued"><date-part name="year"/></date><group delimiter=" "><label variable="locator" form="short"/><text variable="locator"/></group></group>"#;
        let (class, layout, body) = match key {
            "paren" => ("in-text", r#"prefix="(" suffix=")" delimiter="; ""#, AY),
            "period" => ("in-text", r#"suffix="." delimiter="; ""#, AY),
            "commaSp" => ("in-text", r#"suffix=", " delimiter="; ""#, AY),
            "bracket" => ("in-text", r#"prefix="[" suffix="]" delimiter=", ""#, AY),
            "parenPeriod" => ("in-text", r#"prefix="(" suffix=".)" delimiter="; ""#, AY),
            "quote" => ("in-text", r#"suffix="." delimiter="; ""#, AYQ),
            "quoteParen" => ("in-text", r#"prefix="(" suffix=")" delimiter="; ""#, AYQ),
            "italicPeriod" => ("in-text", r#"suffix="." delimiter="; " font-style="italic""#, AYI),
            "semi" => ("in-text", r#"suffix=";" delimiter=", ""#, AY),
            "noAffix" => ("in-text", r#"delimiter="; ""#, AY),
            "locParenPeriod" => ("in-text", r#"prefix="(" suffix=")." delimiter="; ""#, AYL),
            "note" => ("note", r#"suffix="." delimiter="; ""#, AYQ),
            "noteParen" => ("note", r#"prefix="(" suffix=")" delimiter="; ""#, AY),
            other => panic!("unknown style {}", other),
        };
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="{class}" version="1.0">
  <info><title>t</title><id>http://example.com/t</id><updated>2026-01-01T00:00:00Z</updated></info>
  <citation><layout {layout}>{body}</layout></citation>
  <bibliography><layout><text variable="title"/></layout></bibliography>
</style>"#
        )
    }

    fn suppress_cites(scenario: &str) -> Vec<CiteInput> {
        let item1 = CiteInput::new("ITEM-1");
        let item2 = CiteInput::new("ITEM-2");
        match scenario {
            "one" => vec![item1],
            "two" => vec![item1, item2],
            "suf" => vec![CiteInput {
                suffix: Some(" and more".into()),
                ..item1
            }],
            "sufPeriod" => vec![CiteInput {
                suffix: Some(", passim.".into()),
                ..item1
            }],
            "sufQuote" => vec![CiteInput {
                suffix: Some(" \u{201C}end.\u{201D}".into()),
                ..item1
            }],
            "twoSufPunc" => vec![
                CiteInput {
                    suffix: Some(";".into()),
                    ..item1
                },
                CiteInput {
                    suffix: Some(",".into()),
                    ..item2
                },
            ],
            other => panic!("unknown scenario {}", other),
        }
    }

    fn suppress_engine(style_key: &str, suppress: bool) -> Engine {
        let mut engine = Engine::new(&suppress_style(style_key), Some("en-US"), false, None).unwrap();
        engine.update_items(vec![
            make_ref("ITEM-1", CslType::Book, "Doe", "Alpha", 2020),
            make_ref("ITEM-2", CslType::ArticleJournal, "Roe", "Beta", 2019),
        ]);
        engine.set_suppress_trailing_punctuation(suppress);
        engine
    }

    fn suppress_render(style_key: &str, scenario: &str, format: OutputFormatKind) -> String {
        let mut engine = suppress_engine(style_key, true);
        engine.set_output_format(format);
        let note_index = if engine.xclass() == StyleClass::Note { 1 } else { 0 };
        let cluster = ClusterInput::new("c1".to_owned(), suppress_cites(scenario), note_index);
        let res = engine.process_citation_cluster(cluster, &[], &[]).unwrap();
        res.updates
            .into_iter()
            .find(|(_, _, id)| id == "c1")
            .map(|(_, text, _)| text)
            .unwrap()
    }

    #[test]
    fn suppress_trailing_punctuation_skips_only_the_layout_suffix_like_citeproc_js() {
        // (style, scenario, citeproc-js html, citeproc-js text)
        let cases: &[(&str, &str, &str, &str)] = &[
            ("paren", "one", r#"(Doe 2020"#, r#"(Doe 2020"#),
            ("paren", "two", r#"(Doe 2020; Roe 2019"#, r#"(Doe 2020; Roe 2019"#),
            ("paren", "suf", r#"(Doe 2020 and more"#, r#"(Doe 2020 and more"#),
            ("paren", "sufPeriod", r#"(Doe 2020, passim."#, r#"(Doe 2020, passim."#),
            ("paren", "sufQuote", r#"(Doe 2020 “end.”"#, r#"(Doe 2020 “end.”"#),
            ("paren", "twoSufPunc", r#"(Doe 2020; Roe 2019,"#, r#"(Doe 2020; Roe 2019,"#),
            ("period", "one", r#"Doe 2020"#, r#"Doe 2020"#),
            ("period", "two", r#"Doe 2020; Roe 2019"#, r#"Doe 2020; Roe 2019"#),
            ("period", "suf", r#"Doe 2020 and more"#, r#"Doe 2020 and more"#),
            ("period", "sufPeriod", r#"Doe 2020, passim."#, r#"Doe 2020, passim."#),
            ("period", "sufQuote", r#"Doe 2020 “end.”"#, r#"Doe 2020 “end.”"#),
            ("period", "twoSufPunc", r#"Doe 2020; Roe 2019,"#, r#"Doe 2020; Roe 2019,"#),
            ("commaSp", "one", r#"Doe 2020"#, r#"Doe 2020"#),
            ("commaSp", "two", r#"Doe 2020; Roe 2019"#, r#"Doe 2020; Roe 2019"#),
            ("commaSp", "suf", r#"Doe 2020 and more"#, r#"Doe 2020 and more"#),
            ("commaSp", "sufPeriod", r#"Doe 2020, passim."#, r#"Doe 2020, passim."#),
            ("commaSp", "sufQuote", r#"Doe 2020 “end.”"#, r#"Doe 2020 “end.”"#),
            ("commaSp", "twoSufPunc", r#"Doe 2020; Roe 2019,"#, r#"Doe 2020; Roe 2019,"#),
            ("bracket", "one", r#"[Doe 2020"#, r#"[Doe 2020"#),
            ("bracket", "two", r#"[Doe 2020, Roe 2019"#, r#"[Doe 2020, Roe 2019"#),
            ("bracket", "suf", r#"[Doe 2020 and more"#, r#"[Doe 2020 and more"#),
            ("bracket", "sufPeriod", r#"[Doe 2020, passim."#, r#"[Doe 2020, passim."#),
            ("bracket", "sufQuote", r#"[Doe 2020 “end.”"#, r#"[Doe 2020 “end.”"#),
            ("bracket", "twoSufPunc", r#"[Doe 2020; Roe 2019,"#, r#"[Doe 2020; Roe 2019,"#),
            ("parenPeriod", "one", r#"(Doe 2020"#, r#"(Doe 2020"#),
            ("parenPeriod", "two", r#"(Doe 2020; Roe 2019"#, r#"(Doe 2020; Roe 2019"#),
            ("parenPeriod", "suf", r#"(Doe 2020 and more"#, r#"(Doe 2020 and more"#),
            ("parenPeriod", "sufPeriod", r#"(Doe 2020, passim."#, r#"(Doe 2020, passim."#),
            ("parenPeriod", "sufQuote", r#"(Doe 2020 “end.”"#, r#"(Doe 2020 “end.”"#),
            ("parenPeriod", "twoSufPunc", r#"(Doe 2020; Roe 2019,"#, r#"(Doe 2020; Roe 2019,"#),
            ("quote", "one", r#"Doe, “Alpha”"#, r#"Doe, “Alpha”"#),
            ("quote", "two", r#"Doe, “Alpha”; Roe, “Beta”"#, r#"Doe, “Alpha”; Roe, “Beta”"#),
            ("quote", "suf", r#"Doe, “Alpha” and more"#, r#"Doe, “Alpha” and more"#),
            ("quote", "sufPeriod", r#"Doe, “Alpha”, passim."#, r#"Doe, “Alpha”, passim."#),
            ("quote", "sufQuote", r#"Doe, “Alpha” “end.”"#, r#"Doe, “Alpha” “end.”"#),
            ("quote", "twoSufPunc", r#"Doe, “Alpha”; Roe, “Beta”,"#, r#"Doe, “Alpha”; Roe, “Beta”,"#),
            ("quoteParen", "one", r#"(Doe, “Alpha”"#, r#"(Doe, “Alpha”"#),
            ("quoteParen", "two", r#"(Doe, “Alpha”; Roe, “Beta”"#, r#"(Doe, “Alpha”; Roe, “Beta”"#),
            ("quoteParen", "suf", r#"(Doe, “Alpha” and more"#, r#"(Doe, “Alpha” and more"#),
            ("quoteParen", "sufPeriod", r#"(Doe, “Alpha”, passim."#, r#"(Doe, “Alpha”, passim."#),
            ("quoteParen", "sufQuote", r#"(Doe, “Alpha” “end.”"#, r#"(Doe, “Alpha” “end.”"#),
            ("quoteParen", "twoSufPunc", r#"(Doe, “Alpha”; Roe, “Beta”,"#, r#"(Doe, “Alpha”; Roe, “Beta”,"#),
            ("italicPeriod", "one", r#"<i>Doe, <i>Alpha</i></i>"#, r#"Doe, Alpha"#),
            ("italicPeriod", "two", r#"<i>Doe, <i>Alpha</i>; Roe, <i>Beta</i></i>"#, r#"Doe, Alpha; Roe, Beta"#),
            ("italicPeriod", "suf", r#"<i>Doe, <i>Alpha</i> and more</i>"#, r#"Doe, Alpha and more"#),
            ("italicPeriod", "sufPeriod", r#"<i>Doe, <i>Alpha</i>, passim.</i>"#, r#"Doe, Alpha, passim."#),
            ("italicPeriod", "sufQuote", r#"<i>Doe, <i>Alpha</i> “end.”</i>"#, r#"Doe, Alpha “end.”"#),
            ("italicPeriod", "twoSufPunc", r#"<i>Doe, <i>Alpha</i>; Roe, <i>Beta</i>,</i>"#, r#"Doe, Alpha; Roe, Beta,"#),
            ("semi", "one", r#"Doe 2020"#, r#"Doe 2020"#),
            ("semi", "two", r#"Doe 2020, Roe 2019"#, r#"Doe 2020, Roe 2019"#),
            ("semi", "suf", r#"Doe 2020 and more"#, r#"Doe 2020 and more"#),
            ("semi", "sufPeriod", r#"Doe 2020, passim."#, r#"Doe 2020, passim."#),
            ("semi", "sufQuote", r#"Doe 2020 “end.”"#, r#"Doe 2020 “end.”"#),
            ("semi", "twoSufPunc", r#"Doe 2020; Roe 2019,"#, r#"Doe 2020; Roe 2019,"#),
            ("noAffix", "one", r#"Doe 2020"#, r#"Doe 2020"#),
            ("noAffix", "two", r#"Doe 2020; Roe 2019"#, r#"Doe 2020; Roe 2019"#),
            ("noAffix", "suf", r#"Doe 2020 and more"#, r#"Doe 2020 and more"#),
            ("noAffix", "sufPeriod", r#"Doe 2020, passim."#, r#"Doe 2020, passim."#),
            ("noAffix", "sufQuote", r#"Doe 2020 “end.”"#, r#"Doe 2020 “end.”"#),
            ("noAffix", "twoSufPunc", r#"Doe 2020; Roe 2019,"#, r#"Doe 2020; Roe 2019,"#),
            ("locParenPeriod", "one", r#"(Doe, 2020"#, r#"(Doe, 2020"#),
            ("locParenPeriod", "two", r#"(Doe, 2020; Roe, 2019"#, r#"(Doe, 2020; Roe, 2019"#),
            ("locParenPeriod", "suf", r#"(Doe, 2020 and more"#, r#"(Doe, 2020 and more"#),
            ("locParenPeriod", "sufPeriod", r#"(Doe, 2020, passim."#, r#"(Doe, 2020, passim."#),
            ("locParenPeriod", "sufQuote", r#"(Doe, 2020 “end.”"#, r#"(Doe, 2020 “end.”"#),
            ("locParenPeriod", "twoSufPunc", r#"(Doe, 2020; Roe, 2019,"#, r#"(Doe, 2020; Roe, 2019,"#),
            ("note", "one", r#"Doe, “Alpha”"#, r#"Doe, “Alpha”"#),
            ("note", "two", r#"Doe, “Alpha”; Roe, “Beta”"#, r#"Doe, “Alpha”; Roe, “Beta”"#),
            ("note", "suf", r#"Doe, “Alpha” and more"#, r#"Doe, “Alpha” and more"#),
            ("note", "sufPeriod", r#"Doe, “Alpha”, passim."#, r#"Doe, “Alpha”, passim."#),
            ("note", "sufQuote", r#"Doe, “Alpha” “end.”"#, r#"Doe, “Alpha” “end.”"#),
            ("note", "twoSufPunc", r#"Doe, “Alpha”; Roe, “Beta”,"#, r#"Doe, “Alpha”; Roe, “Beta”,"#),
            ("noteParen", "one", r#"(Doe 2020"#, r#"(Doe 2020"#),
            ("noteParen", "two", r#"(Doe 2020; Roe 2019"#, r#"(Doe 2020; Roe 2019"#),
            ("noteParen", "suf", r#"(Doe 2020 and more"#, r#"(Doe 2020 and more"#),
            ("noteParen", "sufPeriod", r#"(Doe 2020, passim."#, r#"(Doe 2020, passim."#),
            ("noteParen", "sufQuote", r#"(Doe 2020 “end.”"#, r#"(Doe 2020 “end.”"#),
            ("noteParen", "twoSufPunc", r#"(Doe 2020; Roe 2019,"#, r#"(Doe 2020; Roe 2019,"#),
        ];
        let mut failures = Vec::new();
        for (style, scenario, html, plain) in cases {
            let got_html = suppress_render(style, scenario, OutputFormatKind::Html);
            let got_plain = suppress_render(style, scenario, OutputFormatKind::Plain);
            if got_html != *html || got_plain != *plain {
                failures.push(format!(
                    "{style}/{scenario}: html {got_html:?} (want {html:?}), plain {got_plain:?} (want {plain:?})"
                ));
            }
        }
        assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    }

    #[test]
    fn suppress_trailing_punctuation_toggles_on_and_off_for_later_clusters() {
        // citeproc-js reads `citation.opt.suppressTrailingPunctuation` each time it builds a
        // citation, so switching it back off restores the layout suffix.
        let mut engine = suppress_engine("period", false);
        let items = || vec![CiteInput::new("ITEM-1"), CiteInput::new("ITEM-2")];
        assert_eq!(engine.make_citation_cluster(items()).unwrap(), "Doe 2020; Roe 2019.");
        engine.set_suppress_trailing_punctuation(true);
        assert_eq!(engine.make_citation_cluster(items()).unwrap(), "Doe 2020; Roe 2019");
        engine.set_suppress_trailing_punctuation(false);
        assert_eq!(engine.make_citation_cluster(items()).unwrap(), "Doe 2020; Roe 2019.");
    }

    #[test]
    fn suppress_trailing_punctuation_applies_to_every_citation_entry_point() {
        // `rebuild_processor_state`, `process_citation_cluster` and previews share the layout path.
        let mut engine = suppress_engine("paren", true);
        let rebuilt = engine
            .rebuild_processor_state(
                vec![ClusterInput::in_text("c1", vec![CiteInput::new("ITEM-1")])],
                None,
            )
            .unwrap();
        assert_eq!(rebuilt, vec![("c1".to_owned(), 0, "(Doe 2020".to_owned())]);
        let preview = engine
            .preview_citation_cluster(
                ClusterInput::in_text("p", vec![CiteInput::new("ITEM-2")]),
                &[("c1".into(), 0)],
                &[],
                Some(OutputFormatKind::Plain),
            )
            .unwrap();
        assert_eq!(preview, "(Roe 2019");
    }

    #[test]
    fn leading_locator_label_parsing_matches_citeproc_js() {
        let style_no_label = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info><title>t</title><id>http://example.com/t1</id><updated>2026-01-01T00:00:00Z</updated></info>
  <citation><layout><text variable="locator"/></layout></citation>
</style>"#;
        let style_strip_periods = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info><title>t</title><id>http://example.com/t2</id><updated>2026-01-01T00:00:00Z</updated></info>
  <citation><layout><label variable="locator" form="short" strip-periods="true"/><text variable="locator"/></layout></citation>
</style>"#;
        let style_minimal = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0" page-range-format="minimal">
  <info><title>t</title><id>http://example.com/t3</id><updated>2026-01-01T00:00:00Z</updated></info>
  <citation><layout><group delimiter=" "><label variable="locator" form="short"/><text variable="locator"/></group></layout></citation>
</style>"#;

        let refs = vec![
            make_ref("book1", CslType::Book, "Smith", "Alpha", 2020),
            make_ref("leg1", CslType::Legislation, "Parliament", "Act", 2021),
        ];

        // 1. "p. 5" without <label> renders "5", whereas CslType::Legislation skips stripping.
        let mut eng1 = Engine::new(style_no_label, Some("en-US"), false, None).unwrap();
        eng1.update_items(refs.clone());
        let cite_p5 = CiteInput {
            locator: Some("p. 5".into()),
            ..CiteInput::new("book1")
        };
        let cite_leg = CiteInput {
            locator: Some("p. 5".into()),
            ..CiteInput::new("leg1")
        };
        assert_eq!(eng1.make_citation_cluster(vec![cite_p5.clone()]).unwrap(), "5");
        assert_eq!(eng1.make_citation_cluster(vec![cite_leg.clone()]).unwrap(), "p. 5");

        // Also check explicit label="page" still allows stripping, while label="section" does not.
        let cite_page_lbl = CiteInput {
            locator: Some("p. 5".into()),
            label: Some("page".into()),
            ..CiteInput::new("book1")
        };
        assert_eq!(eng1.make_citation_cluster(vec![cite_page_lbl]).unwrap(), "5");
        let cite_sec_lbl = CiteInput {
            locator: Some("p. 5".into()),
            label: Some("section".into()),
            ..CiteInput::new("book1")
        };
        assert_eq!(eng1.make_citation_cluster(vec![cite_sec_lbl]).unwrap(), "p. 5");

        // 2. "p. 5" and "ch. 2, pp. 10-12" with <label form="short" strip-periods="true"/>
        let mut eng2 = Engine::new(style_strip_periods, Some("en-US"), false, None).unwrap();
        eng2.update_items(refs.clone());
        let cite_ch_pp = CiteInput {
            locator: Some("ch. 2, pp. 10-12".into()),
            ..CiteInput::new("book1")
        };
        assert_eq!(eng2.make_citation_cluster(vec![cite_p5.clone()]).unwrap(), "p5");
        assert_eq!(
            eng2.make_citation_cluster(vec![cite_ch_pp.clone()]).unwrap(),
            "chap2, pp. 10\u{2013}12"
        );
        // Legislation skips stripping, keeping the literal embedded period.
        assert_eq!(eng2.make_citation_cluster(vec![cite_leg]).unwrap(), "p. 5");

        // Check process_citation_cluster and rebuild_processor_state entry points too.
        let res = eng2
            .process_citation_cluster(
                ClusterInput::in_text("c1", vec![cite_p5.clone()]),
                &[],
                &[],
            )
            .unwrap();
        assert_eq!(res.updates, vec![(0, "p5".to_owned(), "c1".to_owned())]);
        let rebuilt = eng2
            .rebuild_processor_state(
                vec![ClusterInput::in_text("c2", vec![cite_ch_pp.clone()])],
                None,
            )
            .unwrap();
        assert_eq!(
            rebuilt,
            vec![("c2".to_owned(), 0, "chap2, pp. 10\u{2013}12".to_owned())]
        );

        // 3. "ch. 2, pp. 10-12" under page-range-format="minimal" renders "chap. 2, pp. 10–12" (NOT 10–2).
        let mut eng3 = Engine::new(style_minimal, Some("en-US"), false, None).unwrap();
        eng3.update_items(refs);
        assert_eq!(
            eng3.make_citation_cluster(vec![cite_ch_pp]).unwrap(),
            "chap. 2, pp. 10\u{2013}12"
        );
        let cite_pp = CiteInput {
            locator: Some("pp. 10-12".into()),
            ..CiteInput::new("book1")
        };
        assert_eq!(
            eng3.make_citation_cluster(vec![cite_pp]).unwrap(),
            "pp. 10\u{2013}2"
        );
    }
}
