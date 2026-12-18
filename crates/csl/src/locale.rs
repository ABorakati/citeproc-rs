// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2019 Corporation for Digital Scholarship

use crate::error::{InvalidCsl, PartitionResults, StyleError};
use crate::style::{DateForm, DatePart, Formatting, TextCase};
use crate::terms::*;
use crate::variables::NumberVariable;
use crate::{attr::*, Atom, CslError, Severity};
use crate::{AttrChecker, FromNode, FromNodeResult, ParseInfo, SmartString};
use crate::FnvHashMap;
use roxmltree::{Document, Node};
use std::str::FromStr;

mod lang;
#[cfg(any(test, kani))]
#[path = "kani_ordinals.rs"]
mod kani_ordinals;
pub use self::lang::{IsoCountry, IsoLang, Lang, LocaleSource};

pub const EN_US: &str = include_str!("locales-en-US.xml");

#[derive(Default, Debug, Clone, Hash, Eq, PartialEq)]
pub struct LocaleOptionsNode {
    pub limit_day_ordinals_to_day_1: Option<bool>,
    pub punctuation_in_quote: Option<bool>,
}

impl LocaleOptionsNode {
    fn merge(&mut self, other: &Self) {
        self.limit_day_ordinals_to_day_1 = other
            .limit_day_ordinals_to_day_1
            .or(self.limit_day_ordinals_to_day_1);
        self.punctuation_in_quote = other.punctuation_in_quote.or(self.punctuation_in_quote);
    }
}
#[derive(Debug, Clone, Hash, Eq, PartialEq)]
pub struct LocaleOptions {
    pub limit_ordinals_to_day_1: bool,
    pub punctuation_in_quote: bool,
}

impl LocaleOptions {
    pub fn from_merged(node: &LocaleOptionsNode) -> Self {
        let mut this = Self::default();
        if let Some(x) = node.limit_day_ordinals_to_day_1 {
            this.limit_ordinals_to_day_1 = x;
        }
        if let Some(x) = node.punctuation_in_quote {
            this.punctuation_in_quote = x;
        }
        this
    }
}

impl Default for LocaleOptions {
    fn default() -> Self {
        LocaleOptions {
            limit_ordinals_to_day_1: false,
            punctuation_in_quote: false,
        }
    }
}

pub type DateMapping = FnvHashMap<DateForm, LocaleDate>;

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Locale {
    pub version: String,
    pub lang: Option<Lang>,
    pub options_node: LocaleOptionsNode,
    pub simple_terms: FnvHashMap<SimpleTermSelector, TermPlurality>,
    pub gendered_terms: FnvHashMap<GenderedTermSelector, GenderedTerm>,
    pub ordinal_terms: FnvHashMap<OrdinalTermSelector, String>,
    pub role_terms: FnvHashMap<RoleTermSelector, TermPlurality>,
    /// Open-ended storage for custom / future `<term name="...">` entries not in the fixed enums.
    pub custom_terms: FnvHashMap<(Atom, TermFormExtended), TermPlurality>,
    pub dates: DateMapping,
}

impl FromStr for Locale {
    type Err = StyleError;
    fn from_str(xml: &str) -> Result<Self, Self::Err> {
        Locale::parse(xml)
    }
}

impl Locale {
    pub fn parse(xml: &str) -> Result<Self, StyleError> {
        let converted;
        let xml_str = if xml.trim_start().starts_with('{') {
            converted = crate::xml_json::xml_json_to_xml(xml)?;
            converted.as_str()
        } else {
            xml
        };
        let doc = Document::parse(xml_str)?;
        crate::check_nesting_depth(&doc.root_element())?;
        let info = ParseInfo::default();
        let locale = Locale::from_node(&doc.root_element(), &info)?;
        Ok(locale)
    }
}

/// This is always bound to the prefix "xml:"
const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";
// const CSL_NAMESPACE: &str = "http://purl.org/net/xbiblio/csl";

pub(crate) const LANG_ATTR: (&str, &str) = (XML_NAMESPACE, "lang");

impl FromNode for Lang {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        let lang = attribute_required(node, (XML_NAMESPACE, "lang"), info)?;
        Ok(lang)
    }
}

impl AttrChecker for Lang {
    fn filter_attribute(_attr: &str) -> bool {
        // unreachable
        false
    }
    fn filter_attribute_full(a: &roxmltree::Attribute) -> bool {
        a.name() == "lang" && a.namespace() == Some(XML_NAMESPACE)
    }
}

impl FromNode for Locale {
    fn select_child(node: &Node) -> bool {
        node.has_tag_name("locale")
    }
    const CHILD_DESC: &'static str = "locale";
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        let lang: Option<Lang> = FromNode::from_node(node, info)?;

        if node.tag_name().name() != "locale" {
            return Err(CslError(vec![InvalidCsl {
                severity: Severity::Error,
                range: node.range(),
                message: format!(
                    "root node must be a `<locale>` node, was `<{}>` instead",
                    node.tag_name().name()
                ),
                hint: "".into(),
            }]));
        }

        // TODO: one slot for each date form, avoid allocations?
        let dates_vec = node
            .children()
            .filter(|el| el.has_tag_name("date"))
            .map(|el| LocaleDate::from_node(&el, info))
            .partition_results()?;

        let mut dates = FnvHashMap::default();
        for date in dates_vec.into_iter() {
            dates.insert(date.form, date);
        }

        let mut simple_terms = FnvHashMap::default();
        let mut gendered_terms = FnvHashMap::default();
        let mut ordinal_terms = FnvHashMap::default();
        let mut role_terms = FnvHashMap::default();
        let mut custom_terms = FnvHashMap::default();

        let options_node = node
            .children()
            .filter(|el| el.has_tag_name("style-options"))
            .nth(0)
            .map(|o_node| LocaleOptionsNode::from_node(&o_node, info))
            .unwrap_or_else(|| Ok(LocaleOptionsNode::default()))?;

        let terms_node = node.children().filter(|el| el.has_tag_name("terms")).nth(0);
        if let Some(tn) = terms_node {
            for n in tn.children().filter(|el| el.has_tag_name("term")) {
                match TermEl::from_node(&n, info) {
                    Ok(TermEl::Simple(sel, con)) => {
                        simple_terms.insert(sel, con);
                    }
                    Ok(TermEl::Gendered(sel, con)) => {
                        gendered_terms.insert(sel.normalise(), con);
                    }
                    Ok(TermEl::Ordinal(sel, con)) => {
                        ordinal_terms.insert(sel, con);
                    }
                    Ok(TermEl::Role(sel, con)) => {
                        role_terms.insert(sel, con);
                    }
                    Ok(TermEl::Custom(name, form, con)) => {
                        custom_terms.insert((name, form), con);
                    }
                    Err(e) => {
                        warn!("ignoring malformed <term> in locale: {}", e);
                    }
                }
            }
        }

        Ok(Locale {
            version: "1.0".into(),
            lang,
            options_node,
            simple_terms,
            gendered_terms,
            ordinal_terms,
            role_terms,
            custom_terms,
            dates,
        })
    }
}

/// A date element defined inside a `<cs:locale>`
#[derive(Debug, Eq, Clone, PartialEq)]
pub struct LocaleDate {
    pub form: DateForm,
    pub date_parts: Vec<DatePart>,
    pub delimiter: Option<SmartString>,
    pub text_case: TextCase,
    pub formatting: Option<Formatting>,
}

impl FromNode for LocaleDate {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        let elements = node
            .children()
            .filter(|n| n.is_element() && n.has_tag_name("date-part"))
            .map(|el| DatePart::from_node_dp(&el, true, info))
            .partition_results()?;
        Ok(LocaleDate {
            form: attribute_required(node, "form", info)?,
            date_parts: elements,
            formatting: Option::from_node(node, info)?,
            delimiter: attribute_option(node, "delimiter", info)?,
            text_case: TextCase::from_node(node, info)?,
        })
    }
}

// Intermediate type for transforming a list of many terms into 5 different hashmaps
enum TermEl {
    Simple(SimpleTermSelector, TermPlurality),
    Gendered(GenderedTermSelector, GenderedTerm),
    Ordinal(OrdinalTermSelector, String),
    Role(RoleTermSelector, TermPlurality),
    Custom(Atom, TermFormExtended, TermPlurality),
}

impl FromNode for TermEl {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        use crate::terms::AnyTermName::*;
        let raw_name = node
            .attribute("name")
            .ok_or_else(|| InvalidCsl::missing(node, "name"))?;
        let content = TermPlurality::from_node(node, info)?;
        let name = match AnyTermName::get_attr(raw_name, &info.features) {
            Ok(n) => n,
            Err(_) => {
                let form: TermFormExtended = attribute_optional_forgiving(node, "form", info);
                return Ok(TermEl::Custom(Atom::from(raw_name), form, content));
            }
        };
        match name {
            Number(v) => Ok(TermEl::Gendered(
                GenderedTermSelector::Number(v, attribute_optional_forgiving(node, "form", info)),
                GenderedTerm(content, attribute_optional_forgiving(node, "gender", info)),
            )),
            Month(mt) => Ok(TermEl::Gendered(
                GenderedTermSelector::Month(mt, attribute_optional_forgiving(node, "form", info)),
                GenderedTerm(content, attribute_optional_forgiving(node, "gender", info)),
            )),
            Season(t) => Ok(TermEl::Gendered(
                GenderedTermSelector::Season(t, attribute_optional_forgiving(node, "form", info)),
                GenderedTerm(content, attribute_optional_forgiving(node, "gender", info)),
            )),
            Loc(lt) => Ok(TermEl::Gendered(
                GenderedTermSelector::Locator(lt, attribute_optional_forgiving(node, "form", info)),
                GenderedTerm(content, attribute_optional_forgiving(node, "gender", info)),
            )),
            Misc(t) => Ok(TermEl::Simple(
                SimpleTermSelector::Misc(t, attribute_optional_forgiving(node, "form", info)),
                content,
            )),
            Category(t) => Ok(TermEl::Simple(
                SimpleTermSelector::Category(t, attribute_optional_forgiving(node, "form", info)),
                content,
            )),
            Quote(t) => {
                let form: TermFormExtended = attribute_optional_forgiving(node, "form", info);
                if form == TermFormExtended::Long {
                    Ok(TermEl::Simple(SimpleTermSelector::Quote(t), content))
                } else {
                    Ok(TermEl::Custom(Atom::from(raw_name), form, content))
                }
            }
            Numbered(n) => Ok(TermEl::Simple(
                SimpleTermSelector::Numbered(n, attribute_optional_forgiving(node, "form", info)),
                content,
            )),
            Role(t) => Ok(TermEl::Role(
                RoleTermSelector(t, attribute_optional_forgiving(node, "form", info)),
                content,
            )),
            Ordinal(mut t) => {
                let a = match content {
                    TermPlurality::Invariant(a) => a,
                    TermPlurality::Pluralized { single, .. } => single,
                };
                if let OrdinalTerm::Mod100(_, ref mut m) = t {
                    if let Some(overrider) = attribute_option_forgiving(node, "match", info) {
                        *m = overrider;
                    }
                }
                Ok(TermEl::Ordinal(
                    OrdinalTermSelector(t, attribute_optional_forgiving(node, "gender-form", info)),
                    a,
                ))
            }
        }
    }
}

impl FromNode for LocaleOptionsNode {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        Ok(LocaleOptionsNode {
            limit_day_ordinals_to_day_1: attribute_option(
                node,
                "limit-day-ordinals-to-day-1",
                info,
            )?,
            punctuation_in_quote: attribute_option(node, "punctuation-in-quote", info)?,
        })
    }
}

impl Locale {
    /// May return Some("") if the term is defined but empty. Not all code renders None in that
    /// case, so each call site should decide whether to slap .filter(|x| !x.is_empty()) after
    /// .get_text_term().
    pub fn get_text_term(&self, sel: TextTermSelector, plural: bool) -> Option<&str> {
        use crate::terms::TextTermSelector::*;
        match sel {
            Simple(ref ts) => ts
                .fallback()
                .filter_map(|sel| self.simple_terms.get(&sel))
                .next()
                .map(|r| r.get(plural)),
            Gendered(ref ts) => ts
                .normalise()
                .fallback()
                .filter_map(|sel| self.gendered_terms.get(&sel))
                .next()
                .map(|r| r.0.get(plural)),
            Role(ref ts) => ts
                .fallback()
                .filter_map(|sel| self.role_terms.get(&sel))
                .next()
                .map(|r| r.get(plural)),
            Ordinal(term) => self.get_named_ordinal_term(term),
        }
    }

    /// `<text term="ordinal|ordinal-NN|long-ordinal-NN"/>`: the term of exactly that name, with
    /// no suffix matching. Plain terms may be defined only in a gendered form, in which case the
    /// feminine and then masculine form stand in (citeproc-js fills these at locale load time).
    fn get_named_ordinal_term(&self, term: OrdinalTerm) -> Option<&str> {
        let genders: &[Gender] = match term {
            OrdinalTerm::Mod100(..) => &[Gender::Neuter],
            _ => &[Gender::Neuter, Gender::Feminine, Gender::Masculine],
        };
        match term {
            OrdinalTerm::Mod100(n, _) => {
                // `match` only controls how a number is matched; any term of this name is it.
                [
                    OrdinalMatch::LastDigit,
                    OrdinalMatch::LastTwoDigits,
                    OrdinalMatch::WholeNumber,
                ]
                .iter()
                .find_map(|m| {
                    self.ordinal_terms
                        .get(&OrdinalTermSelector(OrdinalTerm::Mod100(n, *m), Gender::Neuter))
                })
                .map(String::as_str)
            }
            _ => genders
                .iter()
                .find_map(|g| self.ordinal_terms.get(&OrdinalTermSelector(term, *g)))
                .map(String::as_str),
        }
    }

    /// `<number form="long-ordinal">` for 1 to 10: the `long-ordinal-NN` term only, falling back
    /// through genders but not to the ordinal suffix terms; the caller falls back to the ordinary
    /// ordinal form (number and suffix) when this is `None`.
    pub fn get_long_ordinal_term(&self, n: u32, gender: Gender) -> Option<&str> {
        if n == 0 || n > 10 {
            return None;
        }
        let term = OrdinalTerm::from_number_long(n);
        OrdinalTermSelector(term, gender)
            .fallback()
            .take_while(|sel| sel.0 == term)
            .find_map(|sel| self.ordinal_terms.get(&sel))
            .map(String::as_str)
    }

    /// Whether the original CSL 1.0 ordinal scheme applies: no `ordinal` term is defined, but
    /// `ordinal-01` to `ordinal-04` are.
    fn uses_legacy_ordinals(&self) -> bool {
        let has_ordinal = [Gender::Neuter, Gender::Feminine, Gender::Masculine]
            .iter()
            .any(|g| {
                self.ordinal_terms
                    .contains_key(&OrdinalTermSelector(OrdinalTerm::Ordinal, *g))
            });
        !has_ordinal && (1..=4).all(|k| self.legacy_ordinal_term(k, Gender::Neuter).is_some())
    }

    fn legacy_ordinal_term(&self, k: u32, gender: Gender) -> Option<&str> {
        [gender, Gender::Neuter].iter().find_map(|g| {
            [
                OrdinalMatch::LastDigit,
                OrdinalMatch::LastTwoDigits,
                OrdinalMatch::WholeNumber,
            ]
            .iter()
            .find_map(|m| {
                self.ordinal_terms
                    .get(&OrdinalTermSelector(OrdinalTerm::Mod100(k, *m), *g))
            })
            .map(String::as_str)
        })
    }

    /// The suffix for `<number form="ordinal">`. Implements the 1.0.1 matching terms
    /// (`ordinal`, `ordinal-NN` with `match`), or the original CSL 1.0 scheme when the locale
    /// defines `ordinal-01` to `ordinal-04` but no `ordinal` term.
    pub fn get_ordinal_suffix(&self, n: u32, gender: Gender) -> Option<&str> {
        if self.uses_legacy_ordinals() {
            let (last, last_two) = (n % 10, n % 100);
            let k = match last {
                1 if last_two != 11 => 1,
                2 if last_two != 12 => 2,
                3 if last_two != 13 => 3,
                _ => 4,
            };
            return self.legacy_ordinal_term(k, gender);
        }
        self.get_ordinal_term(OrdinalTermSelector(
            OrdinalTerm::from_number_for_selector(n, false),
            gender,
        ))
    }

    pub fn get_custom_term(
        &self,
        name: &Atom,
        form: TermFormExtended,
        plural: bool,
    ) -> Option<&str> {
        form.fallback()
            .filter_map(|f| self.custom_terms.get(&(name.clone(), f)))
            .next()
            .map(|r| r.get(plural))
    }

    pub fn get_ordinal_term(&self, selector: OrdinalTermSelector) -> Option<&str> {
        let mut found = None;
        for sel in selector.fallback() {
            debug!("{:?}", sel);
            if let f @ Some(_) = self.ordinal_terms.get(&sel) {
                debug!("{:?}", f);
                found = f.map(|s| s.as_str());
                break;
            }
        }
        found
    }

    pub fn get_gendered_term(&self, selector: GenderedTermSelector) -> Option<&GenderedTerm> {
        let mut found = None;
        for sel in selector.normalise().fallback() {
            if let f @ Some(_) = self.gendered_terms.get(&sel) {
                found = f;
                break;
            }
        }
        found
    }

    pub fn get_simple_term(&self, selector: SimpleTermSelector) -> Option<&TermPlurality> {
        let mut found = None;
        for sel in selector.fallback() {
            if let f @ Some(_) = self.simple_terms.get(&sel) {
                found = f;
                break;
            }
        }
        found
    }

    pub fn and_term(&self, form: Option<TermFormExtended>) -> Option<&str> {
        let form = form.unwrap_or(TermFormExtended::Long);
        self.get_simple_term(SimpleTermSelector::Misc(MiscTerm::And, form))
            .map(|term_plurality| term_plurality.singular())
    }

    pub fn et_al_term(
        &self,
        element: Option<&crate::NameEtAl>,
    ) -> Option<(String, Option<Formatting>)> {
        let mut term = MiscTerm::EtAl;
        let mut default = "et al";
        let mut formatting = None;
        if let Some(el) = element {
            if el.term == "and others" {
                term = MiscTerm::AndOthers;
                default = "and others";
            }
            formatting = el.formatting;
        }
        let txt = self
            .get_text_term(
                TextTermSelector::Simple(SimpleTermSelector::Misc(term, TermFormExtended::Long)),
                false,
            )
            .unwrap_or(default);
        if txt.is_empty() {
            return None;
        }
        Some((txt.into(), formatting))
    }

    pub fn get_month_gender(&self, month: MonthTerm) -> Gender {
        let selector = GenderedTermSelector::Month(month, TermForm::Long);
        // Don't use fallback, just the long form
        if let Some(GenderedTerm(_, gender)) = self.gendered_terms.get(&selector) {
            *gender
        } else {
            Gender::Neuter
        }
    }

    pub fn get_num_gender(&self, var: NumberVariable, locator_type: LocatorType) -> Gender {
        let selector = if var == NumberVariable::Locator {
            GenderedTermSelector::Locator(locator_type, TermForm::Long).normalise()
        } else {
            GenderedTermSelector::Number(var, TermForm::Long).normalise()
        };
        // Don't use fallback, just the long form
        if let Some(GenderedTerm(_, gender)) = self.gendered_terms.get(&selector) {
            *gender
        } else {
            Gender::Neuter
        }
    }

    pub fn merge(&mut self, with: &Self) {
        fn extend<K: Clone + Eq + std::hash::Hash, V: Clone>(
            map: &mut FnvHashMap<K, V>,
            other: &FnvHashMap<K, V>,
        ) {
            map.extend(other.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        // When merging a locale of a different primary language over a fallback locale
        // (e.g. `en-US` <- `sv-SE`), clear stale forms of any term that `with` defines
        // so target-language form fallback (`short -> long`) is not shadowed by an
        // unrelated language's `short`/`symbol`/`verb` term (e.g. `sv-SE` defines
        // `anonymous` long = `anonym` without `short`; it must not inherit `en-US` `anon.`).
        let is_different_language = match (&self.lang, &with.lang) {
            (Some(Lang::Iso(l1, _)), Some(Lang::Iso(l2, _))) => l1 != l2,
            (Some(l1), Some(l2)) => l1 != l2,
            _ => false,
        };
        if with.lang.is_some() {
            self.lang = with.lang.clone();
        }
        if is_different_language {
            if !with.simple_terms.is_empty() {
                use crate::FnvHashSet;
                #[derive(Eq, PartialEq, Hash)]
                enum SimpleBase {
                    Misc(MiscTerm),
                    Category(Category),
                    Quote(QuoteTerm),
                    Numbered(u8),
                }
                let base_of = |sel: &SimpleTermSelector| match *sel {
                    SimpleTermSelector::Misc(t, _) => SimpleBase::Misc(t),
                    SimpleTermSelector::Category(t, _) => SimpleBase::Category(t),
                    SimpleTermSelector::Quote(t) => SimpleBase::Quote(t),
                    SimpleTermSelector::Numbered(n, _) => SimpleBase::Numbered(n),
                };
                let defined: FnvHashSet<_> = with.simple_terms.keys().map(base_of).collect();
                self.simple_terms.retain(|k, _| !defined.contains(&base_of(k)));
            }
            if !with.gendered_terms.is_empty() {
                use crate::FnvHashSet;
                #[derive(Eq, PartialEq, Hash)]
                enum GenderedBase {
                    Number(NumberVariable),
                    Locator(LocatorType),
                    Month(MonthTerm),
                    Season(SeasonTerm),
                }
                let base_of = |sel: &GenderedTermSelector| match *sel {
                    GenderedTermSelector::Number(v, _) => GenderedBase::Number(v),
                    GenderedTermSelector::Locator(l, _) => GenderedBase::Locator(l),
                    GenderedTermSelector::Month(m, _) => GenderedBase::Month(m),
                    GenderedTermSelector::Season(s, _) => GenderedBase::Season(s),
                };
                let defined: FnvHashSet<_> = with.gendered_terms.keys().map(base_of).collect();
                self.gendered_terms.retain(|k, _| !defined.contains(&base_of(k)));
            }
            if !with.role_terms.is_empty() {
                use crate::FnvHashSet;
                let defined: FnvHashSet<_> = with.role_terms.keys().map(|k| k.0).collect();
                self.role_terms.retain(|k, _| !defined.contains(&k.0));
            }
            if !with.custom_terms.is_empty() {
                use crate::FnvHashSet;
                let defined: FnvHashSet<_> =
                    with.custom_terms.keys().map(|(name, _)| name.clone()).collect();
                self.custom_terms
                    .retain(|(name, _), _| !defined.contains(name));
            }
        }
        extend(&mut self.simple_terms, &with.simple_terms);
        extend(&mut self.gendered_terms, &with.gendered_terms);
        extend(&mut self.role_terms, &with.role_terms);
        extend(&mut self.custom_terms, &with.custom_terms);
        extend(&mut self.dates, &with.dates);
        // Per CSL spec, defining suffix ordinals (`ordinal` / `ordinal-01`..) in a higher-priority
        // locale replaces the suffix ordinal set from lower-priority locales, while keeping
        // `long-ordinal-*` terms independent (and a partial `long-ordinal-*` override must NOT
        // wipe suffix ordinals or other `long-ordinal-*` terms).
        if !with.ordinal_terms.is_empty() {
            let has_suffix_ordinals = with
                .ordinal_terms
                .keys()
                .any(|sel| matches!(sel.0, OrdinalTerm::Ordinal | OrdinalTerm::Mod100(..)));
            // citeproc-js only resets the inherited ordinals when the overriding locale defines
            // `ordinal` itself (JS:9470-9476); a locale that adds the CSL 1.0 set `ordinal-01` to
            // `ordinal-04` without `ordinal` is merged into the inherited terms. (JS-PARITY: the
            // spec says any ordinal definition replaces all.)
            let has_ordinal = with
                .ordinal_terms
                .keys()
                .any(|sel| matches!(sel.0, OrdinalTerm::Ordinal));
            let adds_legacy_set =
                !has_ordinal && (1..=4).all(|k| with.legacy_ordinal_term(k, Gender::Neuter).is_some());
            if has_suffix_ordinals && !adds_legacy_set {
                self.ordinal_terms.retain(|sel, _| {
                    !matches!(sel.0, OrdinalTerm::Ordinal | OrdinalTerm::Mod100(..))
                });
            }
            extend(&mut self.ordinal_terms, &with.ordinal_terms);
        }
        self.options_node.merge(&with.options_node);
    }
}

#[cfg(test)]
mod merge_tests {
    use super::*;

    #[test]
    fn merge_preserves_lang_on_language_agnostic_override() {
        let mut base = Locale::parse(EN_US).expect("EN_US parses cleanly");
        assert_eq!(base.lang, Some(Lang::en_us()));

        let agnostic = Locale::parse(
            r#"<locale xmlns="http://purl.org/net/xbiblio/csl">
                <terms><term name="and">&amp;</term></terms>
            </locale>"#,
        )
        .unwrap();
        assert_eq!(agnostic.lang, None);

        base.merge(&agnostic);
        assert_eq!(base.lang, Some(Lang::en_us()));
    }

    #[test]
    fn merge_partial_long_ordinal_does_not_wipe_suffix_ordinals() {
        let mut base = Locale::parse(EN_US).expect("EN_US parses cleanly");
        assert!(base
            .ordinal_terms
            .contains_key(&OrdinalTermSelector(OrdinalTerm::Ordinal, Gender::Neuter)));
        assert!(base
            .ordinal_terms
            .contains_key(&OrdinalTermSelector(OrdinalTerm::LongOrdinal02, Gender::Neuter)));

        let partial = Locale::parse(
            r#"<locale xmlns="http://purl.org/net/xbiblio/csl">
                <terms><term name="long-ordinal-01">1st-long</term></terms>
            </locale>"#,
        )
        .unwrap();

        base.merge(&partial);
        assert_eq!(
            base.ordinal_terms
                .get(&OrdinalTermSelector(OrdinalTerm::LongOrdinal01, Gender::Neuter))
                .map(String::as_str),
            Some("1st-long")
        );
        // Other long ordinals and suffix ordinals must survive
        assert_eq!(
            base.ordinal_terms
                .get(&OrdinalTermSelector(OrdinalTerm::LongOrdinal02, Gender::Neuter))
                .map(String::as_str),
            Some("second")
        );
        assert_eq!(
            base.ordinal_terms
                .get(&OrdinalTermSelector(OrdinalTerm::Ordinal, Gender::Neuter))
                .map(String::as_str),
            Some("th")
        );
    }

    #[test]
    fn merge_suffix_ordinals_replaces_suffixes_but_keeps_long_ordinals() {
        let mut base = Locale::parse(EN_US).expect("EN_US parses cleanly");
        let suffix_override = Locale::parse(
            r#"<locale xmlns="http://purl.org/net/xbiblio/csl" xml:lang="de-DE">
                <terms><term name="ordinal">.</term></terms>
            </locale>"#,
        )
        .unwrap();

        base.merge(&suffix_override);
        assert_eq!(base.lang.as_ref().map(|l| l.to_string()).as_deref(), Some("de-DE"));
        assert_eq!(
            base.ordinal_terms
                .get(&OrdinalTermSelector(OrdinalTerm::Ordinal, Gender::Neuter))
                .map(String::as_str),
            Some(".")
        );
        // Old English ordinal-01 ("st") was cleared
        assert!(!base.ordinal_terms.keys().any(|sel| {
            matches!(sel.0, OrdinalTerm::Mod100(1, _))
        }));
        // Long ordinals were preserved
        assert!(base
            .ordinal_terms
            .contains_key(&OrdinalTermSelector(OrdinalTerm::LongOrdinal01, Gender::Neuter)));
    }

    #[test]
    fn merge_different_language_clears_stale_short_form_from_en_us() {
        let mut base = Locale::parse(EN_US).expect("EN_US parses cleanly");
        assert_eq!(
            base.get_text_term(
                TextTermSelector::Simple(SimpleTermSelector::Misc(
                    MiscTerm::Anonymous,
                    TermFormExtended::Short
                )),
                false,
            ),
            Some("anon.")
        );

        // Swedish locale defines `anonymous` long="anonym" with no short form
        let sv = Locale::parse(
            r#"<locale xmlns="http://purl.org/net/xbiblio/csl" xml:lang="sv-SE">
                <terms>
                    <term name="anonymous">anonym</term>
                    <term name="page">sida</term>
                    <term name="page" form="short">s.</term>
                </terms>
            </locale>"#,
        )
        .unwrap();
        base.merge(&sv);
        // Must fall back to Swedish long form "anonym", NOT stale English "anon."
        assert_eq!(
            base.get_text_term(
                TextTermSelector::Simple(SimpleTermSelector::Misc(
                    MiscTerm::Anonymous,
                    TermFormExtended::Short
                )),
                false,
            ),
            Some("anonym")
        );

        // Same-language inline override defining only `page` long must keep `page` short = "s."
        let sv_inline = Locale::parse(
            r#"<locale xmlns="http://purl.org/net/xbiblio/csl" xml:lang="sv-SE">
                <terms>
                    <term name="page">sid.</term>
                </terms>
            </locale>"#,
        )
        .unwrap();
        base.merge(&sv_inline);
        assert_eq!(
            base.get_text_term(
                TextTermSelector::Gendered(GenderedTermSelector::Locator(
                    LocatorType::Page,
                    TermForm::Short
                )),
                false,
            ),
            Some("s.")
        );
    }

    fn parse_terms(terms: &str) -> Locale {
        Locale::parse(&format!(
            r#"<locale xmlns="http://purl.org/net/xbiblio/csl" xml:lang="en-US"><terms>{}</terms></locale>"#,
            terms
        ))
        .unwrap()
    }

    fn suffix(l: &Locale, n: u32) -> Option<String> {
        l.get_ordinal_suffix(n, Gender::Neuter).map(String::from)
    }

    #[test]
    fn whole_number_matches_only_the_exact_number() {
        let l = parse_terms(
            r#"<term name="ordinal">o</term>
               <term name="ordinal-01" match="whole-number">A</term>
               <term name="ordinal-12" match="whole-number">B</term>"#,
        );
        assert_eq!(suffix(&l, 1).as_deref(), Some("A"));
        assert_eq!(suffix(&l, 101).as_deref(), Some("o"));
        assert_eq!(suffix(&l, 12).as_deref(), Some("B"));
        assert_eq!(suffix(&l, 112).as_deref(), Some("o"));
    }

    #[test]
    fn legacy_ordinals_when_no_ordinal_term() {
        let l = parse_terms(
            r#"<term name="ordinal-01">a</term><term name="ordinal-02">b</term>
               <term name="ordinal-03">c</term><term name="ordinal-04">d</term>"#,
        );
        let got: Vec<_> = [1, 2, 3, 4, 10, 11, 12, 13, 21, 22, 23, 101, 111, 112]
            .iter()
            .map(|&n| suffix(&l, n).unwrap())
            .collect();
        assert_eq!(
            got,
            ["a", "b", "c", "d", "d", "d", "d", "d", "a", "b", "c", "a", "d", "d"]
        );
        // with `ordinal` defined the 1.0.1 scheme applies: 5 has no matching term
        let l = parse_terms(
            r#"<term name="ordinal">o</term><term name="ordinal-01">a</term>
               <term name="ordinal-02">b</term><term name="ordinal-03">c</term>
               <term name="ordinal-04">d</term>"#,
        );
        assert_eq!(suffix(&l, 5).as_deref(), Some("o"));
        assert_eq!(suffix(&l, 4).as_deref(), Some("d"));
    }

    #[test]
    fn complete_legacy_set_merges_into_inherited_ordinals() {
        // citeproc-js only resets inherited ordinals when `ordinal` is redefined
        let mut base = Locale::parse(EN_US).unwrap();
        base.merge(&parse_terms(
            r#"<term name="ordinal-01">a</term><term name="ordinal-02">b</term>
               <term name="ordinal-03">c</term><term name="ordinal-04">d</term>"#,
        ));
        assert_eq!(suffix(&base, 5).as_deref(), Some("th"));
        assert_eq!(suffix(&base, 1).as_deref(), Some("a"));
    }

    #[test]
    fn long_ordinal_without_term_is_none() {
        let l = parse_terms(r#"<term name="long-ordinal-02">second</term>"#);
        assert_eq!(l.get_long_ordinal_term(2, Gender::Neuter), Some("second"));
        assert_eq!(l.get_long_ordinal_term(4, Gender::Neuter), None);
        assert_eq!(l.get_long_ordinal_term(11, Gender::Neuter), None);
    }

    #[test]
    fn ordinal_text_terms_resolve_by_name() {
        let l = Locale::parse(EN_US).unwrap();
        let get = |t| l.get_text_term(TextTermSelector::Ordinal(t), false);
        assert_eq!(get(OrdinalTerm::Ordinal), Some("th"));
        assert_eq!(get(OrdinalTerm::Mod100(1, OrdinalMatch::LastDigit)), Some("st"));
        assert_eq!(get(OrdinalTerm::Mod100(11, OrdinalMatch::LastTwoDigits)), Some("th"));
        assert_eq!(get(OrdinalTerm::LongOrdinal03), Some("third"));
        assert_eq!(get(OrdinalTerm::Mod100(4, OrdinalMatch::LastDigit)), None);
    }

    #[test]
    fn non_long_quote_term_does_not_clobber_default_quotes() {
        let mut base = Locale::parse(EN_US).expect("EN_US parses cleanly");
        assert_eq!(
            base.get_text_term(
                TextTermSelector::Simple(SimpleTermSelector::Quote(QuoteTerm::OpenQuote)),
                false,
            ),
            Some("“")
        );

        let override_symbol = Locale::parse(
            r#"<locale xmlns="http://purl.org/net/xbiblio/csl" xml:lang="en-US">
                <terms>
                    <term name="open-quote" form="symbol">'</term>
                    <term name="close-quote" form="symbol">'</term>
                </terms>
            </locale>"#,
        )
        .unwrap();
        base.merge(&override_symbol);

        // Long (default) open-quote / close-quote must remain `“` / `”`
        assert_eq!(
            base.get_text_term(
                TextTermSelector::Simple(SimpleTermSelector::Quote(QuoteTerm::OpenQuote)),
                false,
            ),
            Some("“")
        );
        assert_eq!(
            base.get_text_term(
                TextTermSelector::Simple(SimpleTermSelector::Quote(QuoteTerm::CloseQuote)),
                false,
            ),
            Some("”")
        );
    }
}
