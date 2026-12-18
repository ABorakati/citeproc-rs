use crate::choose::CondChecker;
use crate::cite_context::RenderContext;
use crate::prelude::*;
use citeproc_io::output::markup::Markup;
use citeproc_io::{DateOrRange, NumericValue, Reference};
use csl::{style::*, terms::*, variables::*, Features, Locale, Name as NameEl};
use std::cell::RefCell;
use std::sync::Arc;

use crate::disamb::names::RefNameIR;
use crate::disamb::{FreeCond, RefFreeVars, SharedNfa};
use crate::ref_ir::RefIR;
use crate::GroupVars;
use csl::{FnvHashMap, FnvHashSet};
use smallvec::SmallVec;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct MacroCacheKey {
    pub text_ptr: usize,
    pub position: Position,
    pub child_stack: Formatting,
    pub names_seen: bool,
    pub loc_key: Option<(Option<LocatorType>, bool, bool)>,
    pub frnn_key: bool,
    pub ys_key: bool,
}

pub(crate) struct MacroCacheEntry {
    pub suppressed_before: FnvHashSet<AnyVariable>,
    pub added_suppressed: SmallVec<[AnyVariable; 2]>,
    pub names_seen_after: bool,
    pub ir: RefIR,
    pub gv: GroupVars,
}

/// Per-reference memoization table for `<text macro="..."/>` evaluations during
/// `create_ref_ir_pruned`, masking out dynamic context dimensions that a macro's
/// statically-pruned `RefFreeVars` proves it never observes.
pub(crate) struct RefMacroCache {
    pub pos_macro_fvs: Vec<(Position, FnvHashMap<SmartString, RefFreeVars>)>,
    pub entries: RefCell<FnvHashMap<MacroCacheKey, SmallVec<[MacroCacheEntry; 1]>>>,
}

impl RefMacroCache {
    pub(crate) fn macro_free_vars(&self, pos: Position, name: &SmartString) -> Option<RefFreeVars> {
        self.pos_macro_fvs
            .iter()
            .find(|(p, _)| *p == pos)
            .and_then(|(_, map)| map.get(name).copied())
    }
}

/// Maximum number of `disambiguate="true"` increments explored per branch run.
pub const MAX_DISAMB_COUNT: u32 = 8;

/// Cache key for memoizing `Names::ref_ir` across the multiple `RunSpec` evaluations of a single
/// reference (e.g. APA 7 evaluates 26 locator × year-suffix contexts where `author-short` is
/// identical across all 26 runs).
#[derive(Clone, PartialEq, Eq)]
pub struct NameNfaCacheKey {
    pub names_ptr: usize,
    pub position: Position,
    pub stack: Formatting,
    pub strip_periods: bool,
    pub suppressed_vars: SmallVec<[NameVariable; 4]>,
    pub names_inheritance: crate::NamesInheritance,
}

#[derive(Default)]
pub struct NameNfaCache {
    entries: Vec<(NameNfaCacheKey, Vec<(RefNameIR, SharedNfa)>)>,
}

impl NameNfaCache {
    pub fn get(&self, key: &NameNfaCacheKey) -> Option<&[(RefNameIR, SharedNfa)]> {
        self.entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_slice())
    }

    pub fn insert(&mut self, key: NameNfaCacheKey, val: Vec<(RefNameIR, SharedNfa)>) {
        self.entries.push((key, val));
    }
}

pub(crate) const OBS_POSITION: u8 = 1;
pub(crate) const OBS_LOCATOR: u8 = 2;
pub(crate) const OBS_YEAR_SUFFIX: u8 = 4;
pub(crate) const OBS_FRNN: u8 = 8;
pub(crate) const OBS_DISAMB: u8 = 16;

#[derive(Clone)]
pub struct RefContext<'a, O: OutputFormat = Markup> {
    pub format: &'a O,
    pub style: &'a Style,
    pub locale: &'a Locale,
    pub reference: &'a Reference,
    pub locator_type: Option<LocatorType>,
    pub locator_is_numeric: bool,
    pub locator_is_multiple: bool,
    pub position: Position,
    pub has_frnn: bool,
    pub year_suffix: bool,
    pub names_delimiter: Option<SmartString>,
    pub name_el: Arc<NameEl>,
    pub disamb_count: u32,
    pub(crate) macro_cache: Option<&'a RefMacroCache>,
    /// Optional per-reference memo cache for `Names::ref_ir` across branch runs.
    pub name_nfa_cache: Option<&'a RefCell<NameNfaCache>>,
    /// When true (e.g. `make_identical_name_formatter`), skip building Name NFAs and emit a
    /// minimal non-empty stub NFA while preserving `RefNameIR` metadata.
    pub skip_name_nfa: bool,
    /// Precomputed `style_uses_explicit_year_suffix(style)` from Salsa (`None` falls back to walk).
    pub uses_explicit_year_suffix: Option<bool>,
    pub quotes: citeproc_io::output::LocalizedQuotes,
    pub effective_locale: Option<csl::Atom>,
    pub is_english: bool,
    pub ref_var_masks: ([u64; 4], u64),
    pub first_edge_only: bool,
    pub(crate) observed_dyn: std::cell::Cell<u8>,
}

impl From<FreeCond> for Position {
    fn from(pos: FreeCond) -> Self {
        // An ibid in the same or the previous note is also near-note (CSL 1.0.2 `position`;
        // citeproc-js attributes.js), so check the combined positions first.
        if pos.contains(FreeCond::IBID_WITH_LOCATOR | FreeCond::NEAR_NOTE) {
            Position::IbidWithLocatorNear
        } else if pos.contains(FreeCond::IBID_WITH_LOCATOR) {
            Position::IbidWithLocator
        } else if pos.contains(FreeCond::IBID | FreeCond::NEAR_NOTE) {
            Position::IbidNear
        } else if pos.contains(FreeCond::IBID) {
            Position::Ibid
        } else if pos.contains(FreeCond::NEAR_NOTE) {
            Position::NearNote
        } else if pos.contains(FreeCond::FAR_NOTE) {
            Position::FarNote
        } else if pos.contains(FreeCond::SUBSEQUENT) || pos.contains(FreeCond::FIRST_FALSE) {
            Position::Subsequent
        } else {
            // TODO: check this
            Position::First
        }
        // if not mentioned, it doesn't matter!
    }
}

impl<'c, O> RefContext<'c, O>
where
    O: OutputFormat,
{
    #[inline]
    pub(crate) fn observe_dyn(&self, bit: u8) {
        self.observed_dyn.set(self.observed_dyn.get() | bit);
    }

    pub fn from_cite_context(refr: &'c Reference, ctx: &'c CiteContext<'c, O>) -> Self {
        use citeproc_io::{Locator, Locators};
        let and_term = ctx.locale.and_term(None).unwrap_or("and");
        let locator_is_numeric = ctx
            .cite
            .locators
            .as_ref()
            .and_then(|ls| ls.single())
            .map(Locator::value)
            .map(NumericValue::from_localized(and_term))
            .map_or(false, |v| v.is_numeric());
        let locator_is_multiple = ctx
            .cite
            .locators
            .as_ref()
            .and_then(|ls| ls.single())
            .map(Locator::value)
            .map(NumericValue::from_localized(and_term))
            .map_or(false, |v| citeproc_parse::number::is_multiple(v.verbatim()));
        let mut ref_ctx = RefContext {
            format: &ctx.format,
            style: ctx.style,
            locale: ctx.locale,
            reference: refr,
            locator_type: ctx.cite.locators.as_ref().and_then(|locs| match locs {
                Locators::Single(l) => Some(l.loc_type),
                // XXX
                Locators::Multiple { .. } => None,
            }),
            locator_is_numeric,
            locator_is_multiple,
            position: ctx.position.0,
            has_frnn: ctx.position.1.is_some(),
            // XXX: technically Cites need to know this during the Conditionals pass as well,
            // so it should be promoted beyond that single DisambPass::AddYearSuffix(ys) variant.
            year_suffix: false,
            names_delimiter: ctx.names_delimiter.clone(),
            name_el: ctx.name_citation.clone(),
            disamb_count: 0,
            macro_cache: None,
            name_nfa_cache: None,
            skip_name_nfa: false,
            uses_explicit_year_suffix: ctx.uses_explicit_year_suffix,
            quotes: ctx.quotes.clone(),
            effective_locale: ctx.effective_locale.clone(),
            is_english: ctx.is_english,
            ref_var_masks: ctx.ref_var_masks,
            first_edge_only: false,
            observed_dyn: std::cell::Cell::new(0),
        };
        ref_ctx.count_disambiguate_branches(CiteOrBib::Citation);
        ref_ctx
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_parts(
        format: &'c O,
        style: &'c Style,
        locale: &'c Locale,
        reference: &'c Reference,
        position: Position,
        locator_type: Option<LocatorType>,
        locator_is_numeric: bool,
        has_frnn: bool,
        year_suffix: bool,
        names_delimiter: Option<SmartString>,
        name_el: Arc<NameEl>,
        location: CiteOrBib,
    ) -> Self {
        Self::from_parts_with_disamb_flag(
            format,
            style,
            locale,
            reference,
            position,
            locator_type,
            locator_is_numeric,
            false,
            has_frnn,
            year_suffix,
            names_delimiter,
            name_el,
            location,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_parts_with_disamb_flag(
        format: &'c O,
        style: &'c Style,
        locale: &'c Locale,
        reference: &'c Reference,
        position: Position,
        locator_type: Option<LocatorType>,
        locator_is_numeric: bool,
        locator_is_multiple: bool,
        has_frnn: bool,
        year_suffix: bool,
        names_delimiter: Option<SmartString>,
        name_el: Arc<NameEl>,
        location: CiteOrBib,
        count_disamb_branches: bool,
    ) -> Self {
        let quotes = citeproc_io::output::LocalizedQuotes::from_locale(locale);
        let ref_var_masks = reference.present_var_masks();
        let mut ctx = RefContext {
            format,
            style,
            locale,
            reference,
            locator_type,
            locator_is_numeric,
            locator_is_multiple,
            position,
            has_frnn,
            year_suffix,
            names_delimiter,
            name_el,
            disamb_count: 0,
            macro_cache: None,
            name_nfa_cache: None,
            skip_name_nfa: false,
            uses_explicit_year_suffix: None,
            quotes,
            effective_locale: None,
            is_english: true,
            ref_var_masks,
            first_edge_only: false,
            observed_dyn: std::cell::Cell::new(0),
        };
        let target_lang = ctx
            .cite_lang()
            .or_else(|| locale.lang.as_ref())
            .or_else(|| style.default_locale.as_ref());
        if let Some(lang) = target_lang {
            let s = lang.to_string();
            let b = s.as_bytes();
            ctx.is_english = b.eq_ignore_ascii_case(b"en")
                || (b.len() > 2 && b[..2].eq_ignore_ascii_case(b"en") && matches!(b[2], b'-' | b'_'));
            ctx.effective_locale = Some(csl::Atom::from(s.as_str()));
        }
        if count_disamb_branches {
            ctx.count_disambiguate_branches(location);
        }
        ctx
    }

    pub fn from_free_cond(
        fc: FreeCond,
        format: &'c O,
        style: &'c Style,
        locale: &'c Locale,
        reference: &'c Reference,
        location: CiteOrBib,
    ) -> Self {
        let name_info = match location {
            CiteOrBib::Citation => style.name_info_citation(),
            CiteOrBib::Bibliography => style.name_info_bibliography(),
        };
        let position = Position::from(fc);
        let has_frnn = position.matches(Position::Subsequent);
        Self::from_parts(
            format,
            style,
            locale,
            reference,
            position,
            fc.to_loc_type(),
            false,
            has_frnn,
            fc.contains(FreeCond::YEAR_SUFFIX),
            name_info.0,
            name_info.1,
            location,
        )
    }

    pub fn count_disambiguate_branches(&mut self, location: CiteOrBib) {
        let count = {
            let mut counter = DisambCounter::new(&self);
            match location {
                CiteOrBib::Citation => counter.walk_citation(self.style),
                CiteOrBib::Bibliography => counter.walk_bibliography(self.style).unwrap_or(0),
            }
        };
        self.disamb_count = count.min(MAX_DISAMB_COUNT);
    }
}

impl<'c, O: OutputFormat> RenderContext for RefContext<'c, O> {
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
        let and_term = self.locale.and_term(None).unwrap_or("and");
        let get = |v: NumberVariable| {
            self.reference()
                .number
                .get(&v)
                .map(NumericValue::from_localized(and_term))
        };
        match var {
            // citeproc-js (build.js:4309-4315) overwrites `page-first` with the first page of
            // `page` whenever `page` is set, and otherwise keeps an input `page-first`.
            NumberVariable::PageFirst => match get(NumberVariable::Page) {
                Some(pp) => pp.page_first(),
                None => get(NumberVariable::PageFirst),
            },

            // Should never be accessed, handled without using the actual NumericValue
            NumberVariable::FirstReferenceNoteNumber
            | NumberVariable::FirstContainerReferenceNoteNumber
            | NumberVariable::CitationNumber
            | NumberVariable::Locator
            | NumberVariable::LocatorExtra => None,

            _ => get(var),
        }
    }
}

impl<'c, O> CondChecker for RefContext<'c, O>
where
    O: OutputFormat,
{
    fn fast_cond_state(&self) -> Option<([u64; 4], u64)> {
        if self.first_edge_only {
            return None;
        }
        let (mut vars, _non_empty_ord) = self.ref_var_masks;
        let type_mask = if self.reference.custom_type.is_some() {
            0
        } else {
            self.reference.csl_type.bit_mask()
        };
        #[inline]
        fn set_bit(vars: &mut [u64; 4], var: AnyVariable, present: bool) {
            let (word, mask) = var.bit_index();
            if word < vars.len() {
                if present {
                    vars[word] |= mask;
                } else {
                    vars[word] &= !mask;
                }
            }
        }
        set_bit(
            &mut vars,
            AnyVariable::Number(NumberVariable::Locator),
            self.locator_type.is_some(),
        );
        set_bit(
            &mut vars,
            AnyVariable::Number(NumberVariable::FirstReferenceNoteNumber),
            self.has_frnn,
        );
        set_bit(
            &mut vars,
            AnyVariable::Number(NumberVariable::CitationNumber),
            true,
        );
        set_bit(
            &mut vars,
            AnyVariable::Number(NumberVariable::FirstContainerReferenceNoteNumber),
            false,
        );
        set_bit(
            &mut vars,
            AnyVariable::Number(NumberVariable::LocatorExtra),
            false,
        );
        set_bit(
            &mut vars,
            AnyVariable::Ordinary(Variable::CitationLabel),
            self.reference
                .ordinary
                .get(&Variable::CitationLabel)
                .map_or(false, |s| !s.is_empty()),
        );
        set_bit(
            &mut vars,
            AnyVariable::Ordinary(Variable::Hereinafter),
            false,
        );
        set_bit(
            &mut vars,
            AnyVariable::Ordinary(Variable::YearSuffix),
            self.year_suffix,
        );
        let (ja_w, ja_b) = AnyVariable::Ordinary(Variable::JournalAbbreviation).bit_index();
        if ja_w < vars.len() && (vars[ja_w] & ja_b) != 0 {
            let (cts_w, cts_b) = AnyVariable::Ordinary(Variable::ContainerTitleShort).bit_index();
            if cts_w < vars.len() {
                vars[cts_w] |= cts_b;
            }
        }
        set_bit(&mut vars, AnyVariable::Name(NameVariable::Dummy), false);
        Some((vars, type_mask))
    }

    fn has_variable(&self, var: AnyVariable) -> bool {
        match var {
            AnyVariable::Number(v) => match v {
                NumberVariable::Locator => {
                    self.observe_dyn(OBS_LOCATOR);
                    self.locator_type.is_some()
                }
                NumberVariable::PageFirst => self.get_number(NumberVariable::PageFirst).is_some(),
                NumberVariable::FirstReferenceNoteNumber => {
                    self.observe_dyn(OBS_FRNN);
                    self.has_frnn
                }
                NumberVariable::CitationNumber => true,
                _ => self.get_number(v).is_some(),
            },
            AnyVariable::Ordinary(v) => match v {
                // Match citeproc-js (`attributes.js:394-432`): `<if variable="citation-label">`
                // checks only for an explicit `citation-label` field on the item, not the
                // on-demand trigraph fallback used when rendering `<text variable="citation-label"/>`.
                Variable::CitationLabel => self
                    .reference
                    .ordinary
                    .get(&Variable::CitationLabel)
                    .map_or(false, |s| !s.is_empty()),
                Variable::Hereinafter => false,
                Variable::YearSuffix => {
                    if self.style.citation.disambiguate_add_year_suffix {
                        self.observe_dyn(OBS_YEAR_SUFFIX);
                    }
                    self.year_suffix
                }
                _ => self.get_ordinary(v, VariableForm::Long).is_some(),
            },
            AnyVariable::Date(v) => self.reference.date.contains_key(&v),
            AnyVariable::Name(NameVariable::Dummy) => false,
            AnyVariable::Name(v) => self.reference.name.contains_key(&v),
        }
    }

    fn is_numeric(&self, var: AnyVariable) -> bool {
        match &var {
            AnyVariable::Number(NumberVariable::Locator) => {
                self.observe_dyn(OBS_LOCATOR);
                self.locator_type.is_some() && self.locator_is_numeric
            }
            AnyVariable::Number(NumberVariable::FirstReferenceNoteNumber) => {
                self.observe_dyn(OBS_FRNN);
                self.has_frnn
            }
            AnyVariable::Number(NumberVariable::CitationNumber) => true,
            AnyVariable::Number(num) => self.get_number(*num).map_or(false, |r| r.is_numeric()),
            AnyVariable::Ordinary(Variable::YearSuffix) => {
                if self.style.citation.disambiguate_add_year_suffix {
                    self.observe_dyn(OBS_YEAR_SUFFIX);
                }
                self.reference
                    .ordinary
                    .get(&Variable::YearSuffix)
                    .map_or(false, |s| citeproc_parse::number::is_numeric(s))
            }
            AnyVariable::Ordinary(v) => self
                .reference
                .ordinary
                .get(v)
                .map_or(false, |s| citeproc_parse::number::is_numeric(s)),
            _ => false,
        }
    }

    fn is_multiple(&self, var: AnyVariable) -> bool {
        match var {
            AnyVariable::Number(NumberVariable::Locator) => {
                self.observe_dyn(OBS_LOCATOR);
                self.locator_type.is_some() && self.locator_is_multiple
            }
            AnyVariable::Number(NumberVariable::FirstReferenceNoteNumber) => {
                self.observe_dyn(OBS_FRNN);
                false
            }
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
        matches!(ctx, Context::Citation)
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
        self.effective_locale.as_ref().map_or(false, |lang| {
            let b = lang.as_bytes();
            let lb = loc.as_bytes();
            b.eq_ignore_ascii_case(lb)
                || (b.len() > lb.len()
                    && b[..lb.len()].eq_ignore_ascii_case(lb)
                    && matches!(b[lb.len()], b'-' | b'_'))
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
        self.observe_dyn(OBS_LOCATOR);
        self.locator_type
    }
    fn get_date(&self, dvar: DateVariable) -> Option<&DateOrRange> {
        self.reference.date.get(&dvar)
    }
    fn position(&self) -> Option<Position> {
        self.observe_dyn(OBS_POSITION);
        Some(self.position)
    }
    fn is_disambiguate(&self, current_count: u32) -> bool {
        self.observe_dyn(OBS_DISAMB);
        // See docs on is_disambiguate
        // current_count is mutated as IR is rolled out;
        // so for
        //    RefContext { disamb_count: 0 } => is_disambiguate is always false
        //    RefContext { disamb_count: 1 } => is_disambiguate is true for the first disambiguate="X" check only
        //    RefContext { disamb_count: 2 } => etc...
        //
        // Then, when you create one RefContext for each count up to the total number of checks in
        // the style, then your cites will match the DFA as they incrementally re-calculate with
        // disambiguate se to true.
        current_count < self.disamb_count
    }
    fn features(&self) -> &Features {
        &self.style.features
    }
}

struct DisambCounter<'a, O: OutputFormat> {
    ctx: &'a RefContext<'a, O>,
    macro_cache: FnvHashMap<SmartString, u32>,
    active_macros: Vec<SmartString>,
}

impl<'a, O: OutputFormat> DisambCounter<'a, O> {
    fn new(ctx: &'a RefContext<'a, O>) -> Self {
        DisambCounter {
            ctx,
            macro_cache: FnvHashMap::default(),
            active_macros: Vec::new(),
        }
    }
}

use csl::Choose;

impl<'a, O: OutputFormat> StyleWalker for DisambCounter<'a, O> {
    type Output = u32;
    type Checker = RefContext<'a, O>;
    fn default(&mut self) -> Self::Output {
        0
    }
    fn fold(&mut self, elements: &[Element], _fold_type: WalkerFoldType) -> Self::Output {
        elements
            .iter()
            .fold(0u32, |acc, el| acc.saturating_add(self.element(el)))
    }
    fn text_macro(&mut self, text: &TextElement, name: &SmartString) -> Self::Output {
        if let Some(&cached) = self.macro_cache.get(name) {
            return cached;
        }
        if self.active_macros.iter().any(|m| m == name) {
            return 0;
        }
        let Some(macro_elements) = self.ctx.style.macros.get(name) else {
            return 0;
        };
        self.active_macros.push(name.clone());
        let count = self.fold(macro_elements, WalkerFoldType::Macro(text));
        self.active_macros.pop();
        self.macro_cache.insert(name.clone(), count);
        count
    }
    fn names(&mut self, names: &Names) -> Self::Output {
        if let Some(subst) = &names.substitute {
            self.fold(&subst.0, WalkerFoldType::Substitute)
        } else {
            0
        }
    }
    fn choose(&mut self, choose: &Choose) -> Self::Output {
        let Choose(head, rest, last) = choose;
        let iter = std::iter::once(head).chain(rest.iter());
        let mut sum = 0u32;
        for branch in iter {
            // Run with a count of MAX so that eval_true means "true even without disambiguate set to
            // true", hence still works as a circuit-breaking "stop counting" mechanism.
            let (eval_true, is_disambiguate) =
                crate::choose::eval_conditions(&branch.0, self.ctx, u32::MAX);
            if is_disambiguate {
                sum = sum.saturating_add(1);
            }
            if eval_true {
                let count = self.fold(&branch.1, WalkerFoldType::IfThen);
                return sum.saturating_add(count);
            }
            if is_disambiguate {
                let count = self.fold(&branch.1, WalkerFoldType::IfThen);
                sum = sum.saturating_add(count);
            }
        }
        sum = sum.saturating_add(self.fold(&last.0, WalkerFoldType::Else));
        sum
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::disamb::FreeCond;

    use crate::test::with_test_citation;
    use citeproc_db::LocaleFetcher;
    use csl::Atom;
    use csl::Lang;

    #[test]
    fn test_counter() {
        fn count(fc: FreeCond, f: impl Fn(&mut Reference) + Copy) -> impl Fn(Style) -> u32 + Copy {
            move |style: Style| {
                let format = Markup::default();
                let locale = citeproc_db::PredefinedLocales::bundled_en_us()
                    .fetch_locale(&Lang::en_us())
                    .unwrap();
                use citeproc_io::Reference;
                let mut reference = Reference::empty(Atom::from("id"), CslType::Book);
                f(&mut reference);
                let ctx = RefContext::from_free_cond(
                    fc,
                    &format,
                    &style,
                    &locale,
                    &reference,
                    CiteOrBib::Citation,
                );
                let mut counter = DisambCounter::new(&ctx);
                counter.walk_citation(&style)
            }
        }
        let count_plain = count(FreeCond::empty(), |_| {});

        assert_eq!(
            with_test_citation(
                count_plain,
                r#"<choose><if disambiguate="true" /></choose>"#
            ),
            1
        );
        assert_eq!(
            with_test_citation(
                count_plain,
                r#"<choose>
                    <if position="subsequent" />
                    <else-if disambiguate="true" />
                </choose>"#
            ),
            1,
        );
        assert_eq!(
            with_test_citation(
                count_plain,
                r#"<choose>
                    <if position="subsequent" />
                    <else-if disambiguate="true" />
                    <else>
                        <choose>
                            <if disambiguate="true" />
                        </choose>
                    </else>
                </choose>"#,
            ),
            2,
        );
        assert_eq!(
            with_test_citation(
                count(FreeCond::SUBSEQUENT, |refr| {
                    refr.ordinary.insert(Variable::Title, "Something".into());
                }),
                r#"<choose>
                    <if position="subsequent" />
                    <else-if variable="title" />
                    <else-if disambiguate="true" />
                    <else>
                        <choose>
                            <if disambiguate="true" />
                        </choose>
                    </else>
                </choose>"#,
            ),
            0,
        );
        // Nested <if disambiguate="true"> inside a disambiguate="true" branch must be counted.
        assert_eq!(
            with_test_citation(
                count_plain,
                r#"<choose>
                    <if disambiguate="true">
                        <choose>
                            <if disambiguate="true" />
                        </choose>
                    </if>
                </choose>"#,
            ),
            2,
        );
        // <if disambiguate="true"> inside <names><substitute> must be counted.
        assert_eq!(
            with_test_citation(
                count_plain,
                r#"<names variable="author">
                    <substitute>
                        <choose>
                            <if disambiguate="true" />
                        </choose>
                    </substitute>
                </names>"#,
            ),
            1,
        );
    }

    #[test]
    fn test_ref_context_custom_vars_cnum_and_locator_is_multiple() {
        let format = Markup::default();
        let locale = citeproc_db::PredefinedLocales::bundled_en_us()
            .fetch_locale(&Lang::en_us())
            .unwrap();
        let style = Style::default();
        let mut refr = Reference::empty(Atom::from("id"), CslType::Book);
        refr.custom_type = Some("custom-legal".into());
        refr.custom.insert("my-field".into(), "hello".into());
        let (names_delimiter, name_el) = style.name_info_citation();
        let ctx = RefContext::from_parts_with_disamb_flag(
            &format,
            &style,
            &locale,
            &refr,
            Position::First,
            Some(LocatorType::Appendix),
            true,
            true,
            false,
            false,
            names_delimiter,
            name_el,
            CiteOrBib::Citation,
            true,
        );
        assert_eq!(ctx.custom_type(), Some("custom-legal"));
        assert_eq!(ctx.get_custom_variable("my-field"), Some("hello"));
        assert!(ctx.has_variable(AnyVariable::Number(NumberVariable::CitationNumber)));
        assert!(ctx.is_numeric(AnyVariable::Number(NumberVariable::CitationNumber)));
        assert!(ctx.is_multiple(AnyVariable::Number(NumberVariable::Locator)));
        assert_eq!(ctx.locator_type(), Some(LocatorType::Appendix));
    }

    #[test]
    fn test_ref_context_fast_cond_state() {
        let format = Markup::default();
        let locale = citeproc_db::PredefinedLocales::bundled_en_us()
            .fetch_locale(&Lang::en_us())
            .unwrap();
        let style = Style::default();
        let mut refr = Reference::empty(Atom::from("id"), CslType::ArticleJournal);
        refr.ordinary.insert(Variable::Title, "Title".into());
        refr.ordinary
            .insert(Variable::JournalAbbreviation, "J. Test".into());
        refr.ordinary.insert(Variable::CitationLabel, "".into());
        refr.ordinary
            .insert(Variable::Hereinafter, "ignored".into());
        refr.number
            .insert(NumberVariable::Volume, citeproc_io::NumberLike::Num(12));
        refr.date.insert(
            DateVariable::Issued,
            citeproc_io::DateOrRange::Single(citeproc_io::Date::new(2024, 0, 0)),
        );
        refr.name.insert(
            NameVariable::Author,
            vec![citeproc_io::Name::Person(citeproc_io::PersonName {
                family: Some("Doe".into()),
                ..Default::default()
            })],
        );

        let (names_delimiter, name_el) = style.name_info_citation();
        let ctx = RefContext::from_parts_with_disamb_flag(
            &format,
            &style,
            &locale,
            &refr,
            Position::Subsequent,
            Some(LocatorType::Page),
            true,
            false,
            true,
            true,
            names_delimiter,
            name_el,
            CiteOrBib::Citation,
            false,
        );

        assert!(ctx.is_english);
        assert!(ctx.effective_locale.is_some());
        let (vars, type_mask) = ctx.fast_cond_state().expect("fast_cond_state");
        assert_eq!(type_mask, CslType::ArticleJournal.bit_mask());

        let has_bit = |var: AnyVariable| -> bool {
            let (w, b) = var.bit_index();
            (vars[w] & b) != 0
        };

        for var in [
            AnyVariable::Ordinary(Variable::Title),
            AnyVariable::Ordinary(Variable::ContainerTitle),
            AnyVariable::Ordinary(Variable::ContainerTitleShort),
            AnyVariable::Ordinary(Variable::CitationLabel),
            AnyVariable::Ordinary(Variable::Hereinafter),
            AnyVariable::Ordinary(Variable::YearSuffix),
            AnyVariable::Number(NumberVariable::Locator),
            AnyVariable::Number(NumberVariable::FirstReferenceNoteNumber),
            AnyVariable::Number(NumberVariable::CitationNumber),
            AnyVariable::Number(NumberVariable::Volume),
            AnyVariable::Number(NumberVariable::Issue),
            AnyVariable::Date(DateVariable::Issued),
            AnyVariable::Date(DateVariable::Accessed),
            AnyVariable::Name(NameVariable::Author),
            AnyVariable::Name(NameVariable::Editor),
            AnyVariable::Name(NameVariable::Dummy),
        ] {
            assert_eq!(
                has_bit(var),
                ctx.has_variable(var),
                "fast_cond_state mismatch for {:?}",
                var
            );
        }
    }
}

