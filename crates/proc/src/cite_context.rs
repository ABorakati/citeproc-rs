// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2018 Corporation for Digital Scholarship

use crate::prelude::*;

use super::DisambPass;
use crate::choose::CondChecker;
use crate::SmartString;
use citeproc_io::output::markup::Markup;
use citeproc_io::{Cite, DateOrRange, Locator, Name, NumericValue, Reference};
use csl::Features;
use csl::Locale;
use csl::*;
use csl::{CslType, LocatorType, Name as NameEl, Position, SortKey, Style, VariableForm};
use std::borrow::Cow;
use std::sync::Arc;

#[derive(Clone)]
pub struct CiteContext<
    'c,
    Output: OutputFormat + Sized = Markup,
    Input: OutputFormat + Sized = Output,
> {
    pub reference: &'c Reference,
    pub format: Output,
    pub cite_id: Option<CiteId>,
    pub style: &'c Style,
    pub locale: &'c Locale,
    pub name_citation: Arc<NameEl>,
    pub names_delimiter: Option<SmartString>,

    pub position: (Position, Option<u32>),

    pub disamb_pass: Option<DisambPass>,

    // These fields are synchronised with fields on EdgeData and IR.
    pub cite: &'c Cite<Input>,
    pub bib_number: Option<u32>,

    pub in_bibliography: bool,
    pub sort_key: Option<SortKey>,

    /// It isn't easy to sort by year-suffix. Year-suffix disambiguation requires a representation
    /// of the style's output (Called ir_gen2 in citeproc-rs). This requires knowing a cite's
    /// position, not only for position="X" testing, but for the et-al-subsequent-min, etc. Cite
    /// positions depend on cite sorting. If the sort depends on the year-suffix, the computation
    /// is cyclical. Technically, if none of the style used any position testing (i.e. the style is
    /// independent of the position variable), then it could be possible, by recognising this and
    /// using Position::First for everything, removing the part of the cycle where positions depend
    /// on sorting.
    ///
    /// (Would need FreeWalker's conds for Names blocks to mix in Position only when
    /// et-al-subsequent-* are used. Also, should not be reference-specific, so none of the
    /// normally-dependent variables can be used.)
    pub year_suffix: Option<u32>,
    /// Precomputed `style_uses_explicit_year_suffix(style)` from Salsa (`None` falls back to walk).
    pub uses_explicit_year_suffix: Option<bool>,
    pub quotes: citeproc_io::output::LocalizedQuotes,
    pub effective_locale: Option<csl::Atom>,
    pub is_english: bool,
    pub ref_var_masks: ([u64; 4], u64),
}

pub(crate) fn compute_effective_locale(
    style: &Style,
    locale: &Locale,
    refr: &Reference,
) -> Option<csl::Atom> {
    refr.language
        .as_ref()
        .or_else(|| style.default_locale.as_ref())
        .or_else(|| locale.lang.as_ref())
        .map(|l| csl::Atom::from(l.to_string()))
}

pub(crate) fn compute_is_english(style: &Style, refr: &Reference) -> bool {
    let default_is_english = style
        .default_locale
        .as_ref()
        .map_or(true, |x| x.is_english());
    refr.language
        .as_ref()
        .map_or(default_is_english, |l| l.is_english())
}

use std::fmt;
impl<'c, O: OutputFormat, I: OutputFormat> fmt::Debug for CiteContext<'c, O, I> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("CiteContext")
            .field("ref_id", &AsRef::<str>::as_ref(&self.reference.id))
            .field("position", &self.position)
            .field("bib_number", &self.bib_number)
            .field("in_bibliography", &self.in_bibliography)
            .field("sort_key", &self.sort_key)
            .field("disamb_pass", &self.disamb_pass)
            .field("sort_key", &self.sort_key)
            .field("year_suffix", &self.year_suffix)
            .finish()
    }
}

// helper methods to access both cite and reference properties via Variables

impl<'c, O: OutputFormat, I: OutputFormat> CiteContext<'c, O, I> {
    pub fn change_format<O2: OutputFormat>(&self, new_fmt: O2) -> CiteContext<'c, O2, I> {
        CiteContext {
            format: new_fmt,
            reference: self.reference,
            cite_id: self.cite_id,
            cite: self.cite,
            style: self.style,
            locale: self.locale,
            name_citation: self.name_citation.clone(),
            names_delimiter: self.names_delimiter.clone(),
            position: self.position,
            disamb_pass: self.disamb_pass,
            bib_number: self.bib_number,
            in_bibliography: self.in_bibliography,
            sort_key: self.sort_key.clone(),
            year_suffix: self.year_suffix,
            uses_explicit_year_suffix: self.uses_explicit_year_suffix,
            quotes: self.quotes.clone(),
            effective_locale: self.effective_locale.clone(),
            is_english: self.is_english,
            ref_var_masks: self.ref_var_masks,
        }
    }
}

impl<'a, O: OutputFormat, I: OutputFormat> RenderContext for CiteContext<'a, O, I> {
    fn style(&self) -> &Style {
        self.style
    }
    fn reference(&self) -> &Reference {
        self.reference
    }
    fn locale(&self) -> &Locale {
        self.locale
    }

    fn get_number(&self, var: NumberVariable) -> Option<NumericValue<'_>> {
        // TODO: always use the default locale
        let and_term = self.locale.and_term(None).unwrap_or("and");
        let get = |v: NumberVariable| {
            self.reference()
                .number
                .get(&v)
                .map(NumericValue::from_localized(and_term))
        };
        match var {
            NumberVariable::Locator => self
                .cite
                .locators
                .as_ref()
                // You'd need new CSL syntax to render more than one locator properly.
                // For now we'll just ignore any more than the one.
                .and_then(|ls| ls.single())
                .map(Locator::value)
                .map(NumericValue::from_localized(and_term)),
            NumberVariable::FirstReferenceNoteNumber => self.position.1.map(NumericValue::num),
            NumberVariable::CitationNumber => self.bib_number.map(NumericValue::num),
            NumberVariable::PageFirst => get(NumberVariable::Page).and_then(|pp| pp.page_first()),
            _ => get(var),
        }
    }
}

pub trait RenderContext {
    fn style(&self) -> &Style;
    fn reference(&self) -> &Reference;
    fn locale(&self) -> &Locale;
    fn get_number(&self, var: NumberVariable) -> Option<NumericValue<'_>>;

    fn cite_lang(&self) -> Option<&Lang> {
        let refr = self.reference();
        refr.language.as_ref()
    }

    /// Common functionality between CiteContext and RefContext.
    fn get_ordinary(&self, var: Variable, form: VariableForm) -> Option<Cow<'_, str>> {
        let refr = self.reference();
        let get = |v: Variable| refr.ordinary.get(&v).map(|s| s.as_str()).map(Cow::Borrowed);
        match (var, form) {
            (Variable::Title, VariableForm::Short) => {
                get(Variable::TitleShort).or_else(|| get(Variable::Title))
            }
            (Variable::ContainerTitleShort, _) => {
                get(Variable::ContainerTitleShort).or_else(|| get(Variable::JournalAbbreviation))
            }
            (Variable::ContainerTitle, VariableForm::Short) => get(Variable::ContainerTitleShort)
                .or_else(|| get(Variable::JournalAbbreviation))
                .or_else(|| get(Variable::ContainerTitle)),
            (Variable::CitationLabel, _) if refr.ordinary.get(&var).is_none() => {
                let tri = crate::citation_label::Trigraph::default();
                Some(Cow::Owned(tri.make_label(self.reference())))
            }
            (Variable::URL, VariableForm::Short) => get(Variable::URL).map(|u| match u {
                Cow::Borrowed(s) => shorten_url(s),
                Cow::Owned(s) => Cow::Owned(shorten_url(&s).into_owned()),
            }),
            (Variable::Language, _) => get(Variable::Language)
                .or_else(|| refr.language.as_ref().map(|l| Cow::Owned(l.to_string()))),
            _ => get(var),
        }
    }

    /// Just makes sure NameVariable::Dummy can't produce anything
    fn get_name(&self, var: NameVariable) -> Option<&[Name]> {
        match var {
            NameVariable::Dummy => None,
            _ => self.reference().name.get(&var).map(|x| x.as_slice()),
        }
    }
}

// Implemented here privately so we don't use it by mistake.
// It's meant to be used only by CiteContext::has_variable, which wraps it and prevents
// testing variables that only exist on the Cite.
fn ref_has_variable(refr: &Reference, var: AnyVariable) -> bool {
    match var {
        AnyVariable::Ordinary(Variable::Language) => {
            refr.ordinary.contains_key(&Variable::Language) || refr.language.is_some()
        }
        AnyVariable::Ordinary(v) => refr.ordinary.contains_key(&v),
        AnyVariable::Number(v) => refr.number.contains_key(&v),
        AnyVariable::Name(v) => refr.name.contains_key(&v),
        AnyVariable::Date(v) => refr.date.contains_key(&v),
    }
}

impl<'a, O, I> CondChecker for CiteContext<'a, O, I>
where
    O: OutputFormat,
    I: OutputFormat,
{
    fn has_variable(&self, var: AnyVariable) -> bool {
        match var {
            AnyVariable::Name(NameVariable::Dummy) => false,
            // TODO: finish this list
            AnyVariable::Number(v) => match v {
                NumberVariable::Locator => self.cite.locators.is_some(),
                NumberVariable::FirstReferenceNoteNumber => self.position.1.is_some(),
                NumberVariable::CitationNumber => self.bib_number.is_some(),
                // PageFirst is covered in get_number
                _ => self.get_number(v).is_some(),
            },
            _ => ref_has_variable(self.reference, var),
        }
    }

    /// Tests whether a variable is numeric.
    ///
    /// There are a few deviations in other implementations, notably:
    ///
    /// * `citeproc-js` always returns `false` for "page-first", even if "page" is numeric
    /// * `citeproc-js` represents version numbers as numerics, which differs from the spec. I'm
    ///   not aware of any version numbers that actually are numbers. Semver hyphens, for example,
    ///   are literal hyphens, not number ranges.
    ///   By not representing them as numbers, `is-numeric="version"` won't work.
    fn is_numeric(&self, var: AnyVariable) -> bool {
        match var {
            AnyVariable::Number(num) => self
                .get_number(num)
                .map(|r| r.is_numeric())
                .unwrap_or(false),
            AnyVariable::Ordinary(v) => self
                .reference
                .ordinary
                .get(&v)
                .map_or(false, |s| citeproc_parse::number::is_numeric(s)),
            _ => false,
        }
    }

    fn is_multiple(&self, var: AnyVariable) -> bool {
        match var {
            AnyVariable::Number(num) => self
                .get_number(num)
                .map_or(false, |r| citeproc_parse::number::is_multiple(r.verbatim())),
            AnyVariable::Ordinary(v) => self
                .reference
                .ordinary
                .get(&v)
                .map_or(false, |s| citeproc_parse::number::is_multiple(s)),
            AnyVariable::Name(v) => self.get_name(v).map_or(false, |ns| ns.len() > 1),
            AnyVariable::Date(d) => matches!(self.get_date(d), Some(DateOrRange::Range(_, _))),
        }
    }

    fn is_plural(&self, var: NameVariable) -> bool {
        self.get_name(var).map_or(false, |ns| ns.len() > 1)
    }

    fn context_matches(&self, ctx: Context) -> bool {
        match ctx {
            Context::Citation => !self.in_bibliography,
            Context::Bibliography => self.in_bibliography,
            Context::Alternative => false,
        }
    }

    fn matches_jurisdiction(&self, j: &str) -> bool {
        self.reference
            .ordinary
            .get(&Variable::Jurisdiction)
            .map_or(false, |val| {
                val.eq_ignore_ascii_case(j)
                    || (val.len() > j.len()
                        && val[..j.len()].eq_ignore_ascii_case(j)
                        && val.as_bytes()[j.len()] == b':')
            })
    }

    fn matches_country(&self, c: &str) -> bool {
        self.reference
            .ordinary
            .get(&Variable::Country)
            .map_or_else(
                || self.matches_jurisdiction(c),
                |val| val.eq_ignore_ascii_case(c),
            )
    }

    fn matches_court_class(&self, cc: &str) -> bool {
        self.reference
            .ordinary
            .get(&Variable::CourtClass)
            .map_or(false, |val| val.eq_ignore_ascii_case(cc))
    }

    fn matches_locale(&self, loc: &str) -> bool {
        let target = self
            .cite_lang()
            .or_else(|| self.locale.lang.as_ref())
            .or_else(|| self.style.default_locale.as_ref());
        target.map_or(false, |lang| {
            let s = lang.to_string();
            s.eq_ignore_ascii_case(loc)
                || (s.len() > loc.len()
                    && s[..loc.len()].eq_ignore_ascii_case(loc)
                    && matches!(s.as_bytes()[loc.len()], b'-' | b'_'))
        })
    }

    fn matches_number_cond(&self, n: &str) -> bool {
        self.get_number(NumberVariable::Number)
            .map_or(false, |v| v.verbatim() == n)
    }

    fn matches_page_cond(&self, p: &str) -> bool {
        self.get_number(NumberVariable::Page)
            .map_or(false, |v| v.verbatim() == p)
    }

    fn csl_type(&self) -> CslType {
        self.reference.csl_type
    }
    fn custom_type(&self) -> Option<&str> {
        self.reference.custom_type.as_deref()
    }
    fn get_custom_variable(&self, name: &str) -> Option<&str> {
        self.reference.custom(name)
    }
    fn locator_type(&self) -> Option<LocatorType> {
        self.cite
            .locators
            .as_ref()
            .and_then(|l| l.single().map(|l| l.type_of()))
    }
    fn get_date(&self, dvar: DateVariable) -> Option<&DateOrRange> {
        self.reference.date.get(&dvar)
    }
    fn position(&self) -> Option<Position> {
        if self.in_bibliography {
            return None;
        }
        Some(self.position.0)
    }
    fn is_disambiguate(&self, _current_count: u32) -> bool {
        // ignore count as that's for references
        self.disamb_pass == Some(DisambPass::Conditionals)
    }
    fn features(&self) -> &Features {
        &self.style.features
    }
    fn fast_cond_state(&self) -> Option<([u64; 4], u64)> {
        let (mut vars, _non_empty_ord) = self.ref_var_masks;
        let type_bit = if self.reference.custom_type.is_some() {
            0
        } else {
            self.reference.csl_type.bit_mask()
        };
        #[inline]
        fn set_var_bit(vars: &mut [u64; 4], var: AnyVariable, present: bool) {
            let (word, mask) = var.bit_index();
            if present {
                vars[word] |= mask;
            } else {
                vars[word] &= !mask;
            }
        }
        if self.reference.language.is_some() {
            set_var_bit(&mut vars, AnyVariable::Ordinary(Variable::Language), true);
        }
        set_var_bit(&mut vars, AnyVariable::Name(NameVariable::Dummy), false);
        set_var_bit(
            &mut vars,
            AnyVariable::Number(NumberVariable::Locator),
            self.cite.locators.is_some(),
        );
        set_var_bit(
            &mut vars,
            AnyVariable::Number(NumberVariable::FirstReferenceNoteNumber),
            self.position.1.is_some(),
        );
        set_var_bit(
            &mut vars,
            AnyVariable::Number(NumberVariable::CitationNumber),
            self.bib_number.is_some(),
        );
        Some((vars, type_bit))
    }
}

/// Shorten a URL for `<text variable="URL" form="short"/>`, matching
/// `citeproc-js` (`node_text.js:318-323`):
/// 1. `value.replace(/(.*\.[^\/]+)\/.*/, "$1")`
/// 2. If the result contains `//www.`, strip the first `http://` or `https://`.
pub(crate) fn shorten_url(url: &str) -> Cow<'_, str> {
    let mut shortened = url;
    for (slash_idx, _) in url.rmatch_indices('/') {
        let before = &url[..slash_idx];
        let seg_start = before.rfind('/').map_or(0, |i| i + 1);
        let seg = &before[seg_start..];
        if seg.find('.').is_some_and(|dot| dot + 1 < seg.len()) {
            shortened = before;
            break;
        }
    }
    if shortened.contains("//www.") {
        let http = shortened.find("http://");
        let https = shortened.find("https://");
        let found = match (http, https) {
            (Some(a), Some(b)) => {
                if a <= b {
                    Some((a, 7))
                } else {
                    Some((b, 8))
                }
            }
            (Some(a), None) => Some((a, 7)),
            (None, Some(b)) => Some((b, 8)),
            (None, None) => None,
        };
        if let Some((pos, len)) = found {
            let mut out = String::with_capacity(shortened.len() - len);
            out.push_str(&shortened[..pos]);
            out.push_str(&shortened[pos + len..]);
            return Cow::Owned(out);
        }
    }
    Cow::Borrowed(shortened)
}

#[cfg(test)]
mod url_short_tests {
    use super::shorten_url;

    #[test]
    fn shorten_url_matches_citeproc_js() {
        assert_eq!(
            shorten_url("https://example.org/guidance/data-sharing"),
            "https://example.org"
        );
        assert_eq!(
            shorten_url("https://www.example.org/guidance/data-sharing"),
            "www.example.org"
        );
        assert_eq!(shorten_url("http://www.example.org/"), "www.example.org");
        assert_eq!(shorten_url("https://example.org"), "https://example.org");
        assert_eq!(
            shorten_url("https://example.org/foo.bar/baz"),
            "https://example.org/foo.bar"
        );
        assert_eq!(
            shorten_url("https://example.org/a/b/c.html"),
            "https://example.org"
        );
        assert_eq!(shorten_url("http://localhost/foo"), "http://localhost/foo");
        assert_eq!(
            shorten_url("https://sub.domain.co.uk/path?a=1&b=2"),
            "https://sub.domain.co.uk"
        );
        assert_eq!(shorten_url("www.example.org/foo/bar"), "www.example.org");
    }
}

