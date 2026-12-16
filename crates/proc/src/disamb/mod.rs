// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2019 Corporation for Digital Scholarship

//! The aim of this module is to disambiguate names and cites.
//!
//! This is done by constructing a finite automaton to represent all the different possible outputs
//! a Reference could produce when formatting any particular citation. If a cite's own output
//! matches more than one of these, it is ambiguous.
//!
//! If the Conditions are satisfied, then the contents are rendered, i.e. an edge is added.
//! If the conditions are unsatisfied, then no edge is added.
//! No epsilon edges are added, because we use multiple passes over the IR to do that.
//! If you used an epsilon to represent 'branch not taken', then
//!
//! ```txt
//! if cond
//!   A
//! if !cond
//!   B
//! ```
//!
//! would result in
//!
//!
//! ```txt
//! * ---- A ---> . ---- B ---> $
//!   \___ e __/^   \___ e __/^
//! ```
//!
//! equivalent to `A or AB or B or nothing`, when in fact it should be `A or B`.
//!
//! So we do two passes, one where cond is true for the whole style, and one where cond is
//! false for the whole style.
//!
//! ```txt
//! * ---- A ---> $
//! * ---- B ---> $
//! ```
//!
//! This is a valid NFA, as NFAs can have multiple start states in addition to multiple accepting
//! states. Now we minimise this NFA into a DFA that can pretty quickly calculate if a cite matches
//! or not.
//!
//! ```txt
//! * ---- A ---> $
//!   \___ B __/^
//! ```
//!
//! So a cite where `cond` is true matches the `A` path, and a cite where it is false matches `B`.
//!
//! One important optimisation is that not every `cond` can change between cites. Most variables
//! are set in stone for a particular reference. So we pick out the ones that *can* change, and
//! produce one possibility for each combination contemplated by the style.
//!

use crate::prelude::*;
use citeproc_io::output::markup::Markup;
use citeproc_io::Reference;
use fnv::FnvHashMap;

// first so the macros are defined before the other modules
#[cfg(test)]
#[macro_use]
pub(crate) mod test;

mod finite_automata;
mod free;
pub(crate) mod implementation;
// pub(crate) mod knowledge;
pub(crate) mod names;
mod ref_context;

pub use free::{FreeCond, FreeCondSets, MAX_BRANCH_RUNS};
pub use names::{DisambName, DisambNameData};
pub use ref_context::{NameNfaCache, NameNfaCacheKey, RefContext, MAX_DISAMB_COUNT};
pub(crate) use ref_context::{
    OBS_DISAMB, OBS_FRNN, OBS_LOCATOR, OBS_POSITION, OBS_YEAR_SUFFIX,
};

pub use finite_automata::{
    CachedNfa, Dfa, EdgeData, FirstEdgeIndex, FirstEdges, Nfa, NfaEdge, SharedNfa, MAX_DFA_STATES,
    MAX_NFA_NODES,
};

use crate::choose::CondChecker;
use csl::{
    variables::*, BodyDate, Choose, Cond, CondSet, Conditions, IfThen, IsIndependent, LabelElement,
    LocatorType, Match, Names, NumberElement, Position, TextElement, TextSource, VariableForm,
};

pub fn get_free_conds(db: &dyn IrDatabase) -> FreeCondSets {
    let mut walker = FreeCondWalker::new(db);
    walker.walk_citation(&db.style())
}

struct FreeCondWalker<'a> {
    db: &'a dyn IrDatabase,
    state: IrState,
    macro_cache: FnvHashMap<SmartString, FreeCondSets>,
    active_macros: Vec<SmartString>,
}

impl<'a> FreeCondWalker<'a> {
    fn new(db: &'a dyn IrDatabase) -> Self {
        FreeCondWalker {
            db,
            state: IrState::new(),
            macro_cache: FnvHashMap::default(),
            active_macros: Vec::new(),
        }
    }
}

impl<'a> StyleWalker for FreeCondWalker<'a> {
    type Output = FreeCondSets;
    type Checker = crate::choose::UselessCondChecker;

    fn default(&mut self) -> Self::Output {
        FreeCondSets::default()
    }
    /// For joining 2+ side-by-side FreeCondSets. This is the `sequence` for get_free_conds.
    fn fold(&mut self, elements: &[Element], _fold_type: WalkerFoldType) -> Self::Output {
        // TODO: keep track of which empty variables caused GroupVars to not render, if
        // they are indeed free variables.
        // XXX: include layout parts?
        let mut all = fnv_set_with_cap(elements.len());
        all.insert(FreeCond::empty());
        let mut f = FreeCondSets(all);
        for el in elements {
            f.cross_product(self.element(el));
        }
        f
    }

    fn text_macro(&mut self, text: &TextElement, name: &SmartString) -> Self::Output {
        if let Some(cached) = self.macro_cache.get(name) {
            return cached.clone();
        }
        if self.active_macros.iter().any(|m| m == name) {
            return self.default();
        }
        let style = self.db.style();
        let macro_elements = match style.macros.get(name) {
            Some(els) => els,
            None => {
                log::warn!("undefined macro referenced in free cond walker: {}", name);
                return self.default();
            }
        };

        if !self.state.push_macro(name) {
            return self.default();
        }
        self.active_macros.push(name.clone());
        let ret = self.fold(macro_elements, WalkerFoldType::Macro(text));
        self.state.pop_macro(name);
        self.active_macros.pop();
        self.macro_cache.insert(name.clone(), ret.clone());
        ret
    }

    fn text_variable(
        &mut self,
        _text: &TextElement,
        sv: StandardVariable,
        _form: VariableForm,
    ) -> Self::Output {
        let mut implicit_var_test = FreeCondSets::mult_identity();
        if sv.is_independent() {
            let cond = Cond::Variable((&sv).into());
            implicit_var_test.scalar_multiply_cond(cond, true);
        } else if sv == StandardVariable::Ordinary(Variable::CitationLabel) {
            // citation labels typically have a year on the end, so we add year suffixes
            // to them
            let cond = Cond::Variable(AnyVariable::Ordinary(Variable::YearSuffix));
            implicit_var_test.scalar_multiply_cond(cond, true);
        }
        implicit_var_test
    }

    fn date(&mut self, _date: &BodyDate) -> Self::Output {
        let mut base = FreeCondSets::mult_identity();
        let cond = Cond::Variable(AnyVariable::Ordinary(Variable::YearSuffix));
        base.scalar_multiply_cond(cond, true);
        base
    }

    fn names(&mut self, names: &Names) -> Self::Output {
        let mut base = if let Some(subst) = &names.substitute {
            // TODO: drill down into the substitute logic here
            self.fold(&subst.0, WalkerFoldType::Substitute)
        } else {
            FreeCondSets::mult_identity()
        };
        // Position may be involved for NASO and primary disambiguation
        let cond = Cond::Position(Position::First);
        base.scalar_multiply_cond(cond, true);
        base
    }

    fn number(&mut self, number: &NumberElement) -> Self::Output {
        let num_var = number.variable;
        if num_var.is_independent() {
            let mut implicit_var_test = FreeCondSets::mult_identity();
            let cond = Cond::Variable(AnyVariable::Number(num_var));
            implicit_var_test.scalar_multiply_cond(cond, true);
            implicit_var_test
        } else {
            FreeCondSets::mult_identity()
        }
    }
    fn label(&mut self, label: &LabelElement) -> Self::Output {
        let num_var = label.variable;
        if num_var.is_independent() {
            let mut implicit_var_test = FreeCondSets::mult_identity();
            let cond = Cond::Variable(AnyVariable::Number(num_var));
            implicit_var_test.scalar_multiply_cond(cond, true);
            implicit_var_test
        } else {
            FreeCondSets::mult_identity()
        }
    }

    fn choose(&mut self, choose: &Choose) -> Self::Output {
        use std::borrow::Cow;
        use std::iter;
        let Choose(ifthen, elseifs, else_) = choose;
        fn flatten_conditions(conds: &Conditions) -> (&Match, Cow<'_, fnv::FnvHashSet<Cond>>) {
            let Conditions(ifc_match, ifc_cond_sets) = conds;
            if ifc_cond_sets.len() == 1 && *ifc_match == Match::All {
                (
                    &ifc_cond_sets[0].match_type,
                    Cow::Borrowed(&ifc_cond_sets[0].conds),
                )
            } else {
                // CSL-M multi-condition <conditions> or non-All outer matcher:
                // flatten conservatively without panicking.
                let mut merged = fnv_set_with_cap(ifc_cond_sets.len());
                for cs in ifc_cond_sets {
                    merged.extend(cs.conds.iter().cloned());
                }
                (ifc_match, Cow::Owned(merged))
            }
        }
        let branches: Vec<((&Match, Cow<'_, fnv::FnvHashSet<Cond>>), FreeCondSets)> =
            iter::once(ifthen)
                .chain(elseifs.iter())
                .map(|IfThen(if_conditions, if_els)| {
                    (
                        flatten_conditions(if_conditions),
                        self.fold(if_els, WalkerFoldType::IfThen),
                    )
                })
                .collect();
        FreeCondSets::all_branches_raw(
            branches
                .iter()
                .map(|((m, conds), inner)| (*m, conds.as_ref(), inner.clone())),
            if !else_.0.is_empty() {
                Some(self.fold(&else_.0, WalkerFoldType::Else))
            } else {
                None
            },
        )
    }
}

const ALL_LOCATORS: [LocatorType; 55] = [
    // CSL 1.0.1 standard locators
    LocatorType::Page,
    LocatorType::Book,
    LocatorType::Chapter,
    LocatorType::Column,
    LocatorType::Figure,
    LocatorType::Folio,
    LocatorType::Issue,
    LocatorType::Line,
    LocatorType::Note,
    LocatorType::Opus,
    LocatorType::Paragraph,
    LocatorType::Part,
    LocatorType::Section,
    LocatorType::SubVerbo,
    LocatorType::Verse,
    LocatorType::Volume,
    // CSL 1.0.2 locators
    LocatorType::Act,
    LocatorType::Appendix,
    LocatorType::ArticleLocator,
    LocatorType::Canon,
    LocatorType::Elocation,
    LocatorType::Equation,
    LocatorType::Rule,
    LocatorType::Scene,
    LocatorType::Supplement,
    LocatorType::Table,
    LocatorType::Timestamp,
    LocatorType::TitleLocator,
    // CSL-M / legal locators
    LocatorType::Article,
    LocatorType::Subparagraph,
    LocatorType::Subsection,
    LocatorType::Schedule,
    LocatorType::Title,
    LocatorType::Unpublished,
    LocatorType::Addendum,
    LocatorType::Amendment,
    LocatorType::Annotation,
    LocatorType::Bibliography,
    LocatorType::Clause,
    LocatorType::Comment,
    LocatorType::Decision,
    LocatorType::Department,
    LocatorType::Example,
    LocatorType::Field,
    LocatorType::Hypothetical,
    LocatorType::Illustration,
    LocatorType::Introduction,
    LocatorType::Preamble,
    LocatorType::Principle,
    LocatorType::Publication,
    LocatorType::Randnummer,
    LocatorType::Series,
    LocatorType::Subchapter,
    LocatorType::Subdivision,
    LocatorType::Version,
];

fn locator_bit(lt: LocatorType) -> u64 {
    match lt {
        LocatorType::Page => 1 << 0,
        LocatorType::Book => 1 << 1,
        LocatorType::Chapter => 1 << 2,
        LocatorType::Column => 1 << 3,
        LocatorType::Figure => 1 << 4,
        LocatorType::Folio => 1 << 5,
        LocatorType::Issue => 1 << 6,
        LocatorType::Line => 1 << 7,
        LocatorType::Note => 1 << 8,
        LocatorType::Opus => 1 << 9,
        LocatorType::Paragraph => 1 << 10,
        LocatorType::Part => 1 << 11,
        LocatorType::Section => 1 << 12,
        LocatorType::SubVerbo => 1 << 13,
        LocatorType::Verse => 1 << 14,
        LocatorType::Volume => 1 << 15,
        LocatorType::Act => 1 << 16,
        LocatorType::Appendix => 1 << 17,
        LocatorType::ArticleLocator => 1 << 18,
        LocatorType::Canon => 1 << 19,
        LocatorType::Elocation => 1 << 20,
        LocatorType::Equation => 1 << 21,
        LocatorType::Rule => 1 << 22,
        LocatorType::Scene => 1 << 23,
        LocatorType::Supplement => 1 << 24,
        LocatorType::Table => 1 << 25,
        LocatorType::Timestamp => 1 << 26,
        LocatorType::TitleLocator => 1 << 27,
        LocatorType::Article => 1 << 28,
        LocatorType::Subparagraph => 1 << 29,
        LocatorType::Subsection => 1 << 30,
        LocatorType::Schedule => 1 << 31,
        LocatorType::Title => 1 << 32,
        LocatorType::Unpublished => 1 << 33,
        LocatorType::Addendum => 1 << 34,
        LocatorType::Amendment => 1 << 35,
        LocatorType::Annotation => 1 << 36,
        LocatorType::Bibliography => 1 << 37,
        LocatorType::Clause => 1 << 38,
        LocatorType::Comment => 1 << 39,
        LocatorType::Decision => 1 << 40,
        LocatorType::Department => 1 << 41,
        LocatorType::Example => 1 << 42,
        LocatorType::Field => 1 << 43,
        LocatorType::Hypothetical => 1 << 44,
        LocatorType::Illustration => 1 << 45,
        LocatorType::Introduction => 1 << 46,
        LocatorType::Preamble => 1 << 47,
        LocatorType::Principle => 1 << 48,
        LocatorType::Publication => 1 << 49,
        LocatorType::Randnummer => 1 << 50,
        LocatorType::Series => 1 << 51,
        LocatorType::Subchapter => 1 << 52,
        LocatorType::Subdivision => 1 << 53,
        LocatorType::Version => 1 << 54,
        _ => 0,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RefFreeVars {
    pub(crate) pos_first: bool,
    pub(crate) pos_subsequent: bool,
    pub(crate) pos_ibid: bool,
    pub(crate) pos_ibid_with_locator: bool,
    pub(crate) pos_near_note: bool,
    pub(crate) pos_far_note: bool,
    pub(crate) uses_locator: bool,
    pub(crate) uses_locator_is_numeric: bool,
    pub(crate) uses_locator_is_multiple: bool,
    pub(crate) tested_locators: u64,
    pub(crate) uses_frnn: bool,
    pub(crate) uses_year_suffix: bool,
    pub(crate) uses_disambiguate: bool,
    pub(crate) has_cycle: bool,
}

impl RefFreeVars {
    fn merge(&mut self, other: RefFreeVars) {
        self.pos_first |= other.pos_first;
        self.pos_subsequent |= other.pos_subsequent;
        self.pos_ibid |= other.pos_ibid;
        self.pos_ibid_with_locator |= other.pos_ibid_with_locator;
        self.pos_near_note |= other.pos_near_note;
        self.pos_far_note |= other.pos_far_note;
        self.uses_locator |= other.uses_locator;
        self.uses_locator_is_numeric |= other.uses_locator_is_numeric;
        self.uses_locator_is_multiple |= other.uses_locator_is_multiple;
        self.tested_locators |= other.tested_locators;
        self.uses_frnn |= other.uses_frnn;
        self.uses_year_suffix |= other.uses_year_suffix;
        self.uses_disambiguate |= other.uses_disambiguate;
        self.has_cycle |= other.has_cycle;
    }

    fn record_position(&mut self, p: Position) {
        match p {
            Position::First => self.pos_first = true,
            Position::Subsequent => self.pos_subsequent = true,
            Position::Ibid => self.pos_ibid = true,
            Position::IbidNear => {
                self.pos_ibid = true;
                self.pos_near_note = true;
            }
            Position::IbidWithLocator => {
                self.pos_ibid_with_locator = true;
                self.uses_locator = true;
            }
            Position::IbidWithLocatorNear => {
                self.pos_ibid_with_locator = true;
                self.pos_near_note = true;
                self.uses_locator = true;
            }
            Position::NearNote => self.pos_near_note = true,
            Position::FarNote => self.pos_far_note = true,
            Position::ContainerSubsequent => {}
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tri {
    Known(bool),
    Dynamic,
}

struct RefFreeVarsWalker<'a> {
    checker: &'a RefContext<'a, Markup>,
    fixed_position: Option<Position>,
    allow_year_suffix: bool,
    macro_cache: FnvHashMap<SmartString, RefFreeVars>,
    active_macros: Vec<SmartString>,
}

impl<'a> RefFreeVarsWalker<'a> {
    fn new(checker: &'a RefContext<'a, Markup>, fixed_position: Option<Position>) -> Self {
        RefFreeVarsWalker {
            checker,
            fixed_position,
            allow_year_suffix: checker.style.citation.disambiguate_add_year_suffix,
            macro_cache: FnvHashMap::default(),
            active_macros: Vec::new(),
        }
    }

    fn eval_cond_partial(&self, cond: &Cond, dyn_vars: &mut RefFreeVars) -> Option<Tri> {
        let features = self.checker.features();
        Some(match cond {
            Cond::Position(pos) => {
                if let Some(fixed) = self.fixed_position {
                    Tri::Known(fixed.matches(*pos))
                } else {
                    dyn_vars.record_position(*pos);
                    Tri::Dynamic
                }
            }
            Cond::Locator(lt) => {
                dyn_vars.uses_locator = true;
                dyn_vars.tested_locators |= locator_bit(*lt);
                Tri::Dynamic
            }
            Cond::Disambiguate(_) => {
                dyn_vars.uses_disambiguate = true;
                Tri::Dynamic
            }
            Cond::Variable(AnyVariable::Number(NumberVariable::Locator)) => {
                dyn_vars.uses_locator = true;
                Tri::Dynamic
            }
            Cond::IsNumeric(AnyVariable::Number(NumberVariable::Locator)) => {
                dyn_vars.uses_locator = true;
                dyn_vars.uses_locator_is_numeric = true;
                Tri::Dynamic
            }
            Cond::IsMultiple(AnyVariable::Number(NumberVariable::Locator)) => {
                dyn_vars.uses_locator = true;
                dyn_vars.uses_locator_is_multiple = true;
                Tri::Dynamic
            }
            Cond::Variable(AnyVariable::Number(NumberVariable::FirstReferenceNoteNumber))
            | Cond::IsNumeric(AnyVariable::Number(NumberVariable::FirstReferenceNoteNumber)) => {
                if self.fixed_position == Some(Position::First) {
                    Tri::Known(false)
                } else {
                    dyn_vars.uses_frnn = true;
                    dyn_vars.pos_subsequent = true;
                    Tri::Dynamic
                }
            }
            Cond::Variable(AnyVariable::Ordinary(Variable::YearSuffix))
            | Cond::IsNumeric(AnyVariable::Ordinary(Variable::YearSuffix)) => {
                if self.allow_year_suffix {
                    dyn_vars.uses_year_suffix = true;
                    Tri::Dynamic
                } else {
                    Tri::Known(false)
                }
            }
            Cond::Variable(var) => Tri::Known(self.checker.has_variable(*var)),
            Cond::IsNumeric(var) => Tri::Known(self.checker.is_numeric(*var)),
            Cond::Type(typ) => {
                Tri::Known(self.checker.custom_type().is_none() && self.checker.csl_type() == *typ)
            }
            Cond::IsUncertainDate(dvar) => Tri::Known(self.checker.is_uncertain_date(*dvar)),
            Cond::HasYearOnly(_) | Cond::HasMonthOrSeason(_) | Cond::HasDay(_)
                if !features.condition_date_parts =>
            {
                return None;
            }
            Cond::HasYearOnly(dvar) => Tri::Known(self.checker.has_year_only(*dvar)),
            Cond::HasMonthOrSeason(dvar) => Tri::Known(self.checker.has_month_or_season(*dvar)),
            Cond::HasDay(dvar) => Tri::Known(self.checker.has_day(*dvar)),
            Cond::IsMultiple(var) => Tri::Known(self.checker.is_multiple(*var)),
            Cond::IsPlural(nvar) => Tri::Known(self.checker.is_plural(*nvar)),
            Cond::Context(ctx) => Tri::Known(self.checker.context_matches(*ctx)),
            Cond::ContainerSubsequent(expected) => {
                if let Some(fixed) = self.fixed_position {
                    Tri::Known(*expected == fixed.matches(Position::ContainerSubsequent))
                } else {
                    Tri::Known(!*expected)
                }
            }
            Cond::Jurisdiction(j) => Tri::Known(self.checker.matches_jurisdiction(j)),
            Cond::Country(c) => Tri::Known(self.checker.matches_country(c)),
            Cond::CourtClass(cc) => Tri::Known(self.checker.matches_court_class(cc)),
            Cond::Locale(loc) => Tri::Known(self.checker.matches_locale(loc)),
            Cond::Number(n) => Tri::Known(self.checker.matches_number_cond(n)),
            Cond::Page(p) => Tri::Known(self.checker.matches_page_cond(p)),
            Cond::CustomType(t) => Tri::Known(
                self.checker
                    .custom_type()
                    .map_or(false, |ct| ct.eq_ignore_ascii_case(t.as_ref())),
            ),
            Cond::CustomVariable(v) => Tri::Known(
                self.checker
                    .get_custom_variable(v.as_ref())
                    .map_or(false, |s| !s.is_empty()),
            ),
            Cond::CustomIsNumeric(v) => Tri::Known(
                self.checker
                    .get_custom_variable(v.as_ref())
                    .map_or(false, |s| citeproc_parse::number::is_numeric(s)),
            ),
            Cond::CustomCondition(attr, val) if attr.as_ref() == "is-multiple" => Tri::Known(
                self.checker
                    .get_custom_variable(val.as_ref())
                    .map_or(false, |s| citeproc_parse::number::is_multiple(s)),
            ),
            Cond::ContainerMultiple(expected) => Tri::Known(!*expected),
            Cond::HasSubunit(expected) => Tri::Known(!*expected),
            Cond::SubJurisdiction(_)
            | Cond::CiteForm(_)
            | Cond::CustomLocator(_)
            | Cond::CustomPosition(_)
            | Cond::CustomIsPlural(_)
            | Cond::CustomCondition(_, _) => Tri::Known(false),
        })
    }

    fn combine_tri(match_type: &Match, tris: impl Iterator<Item = Tri>) -> Tri {
        let mut has_true = false;
        let mut has_false = false;
        let mut has_dynamic = false;
        for t in tris {
            match t {
                Tri::Known(true) => has_true = true,
                Tri::Known(false) => has_false = true,
                Tri::Dynamic => has_dynamic = true,
            }
        }
        match match_type {
            Match::All => {
                if has_false {
                    Tri::Known(false)
                } else if has_dynamic {
                    Tri::Dynamic
                } else {
                    Tri::Known(true)
                }
            }
            Match::Any => {
                if has_true {
                    Tri::Known(true)
                } else if has_dynamic {
                    Tri::Dynamic
                } else {
                    Tri::Known(false)
                }
            }
            Match::None => {
                if has_true {
                    Tri::Known(false)
                } else if has_dynamic {
                    Tri::Dynamic
                } else {
                    Tri::Known(true)
                }
            }
            Match::Nand => {
                if has_false {
                    Tri::Known(true)
                } else if has_dynamic {
                    Tri::Dynamic
                } else {
                    Tri::Known(false)
                }
            }
        }
    }

    fn eval_condset_partial(&self, cs: &CondSet) -> (Tri, RefFreeVars) {
        let mut dyn_vars = RefFreeVars::default();
        let mut tris = Vec::with_capacity(cs.conds.len());
        for cond in &cs.conds {
            if let Some(t) = self.eval_cond_partial(cond, &mut dyn_vars) {
                tris.push(t);
            }
        }
        let tri = Self::combine_tri(&cs.match_type, tris.into_iter());
        match tri {
            // `eval_conditions` increments `disamb_count` whenever a `<if>`/`<else-if>`
            // syntactically contains `disambiguate="..."`, even when another condition
            // short-circuits the branch to `Known(false)`. Preserve `uses_disambiguate`.
            Tri::Known(_) => (
                tri,
                RefFreeVars {
                    uses_disambiguate: dyn_vars.uses_disambiguate,
                    ..Default::default()
                },
            ),
            Tri::Dynamic => (Tri::Dynamic, dyn_vars),
        }
    }

    fn eval_conditions_partial(&self, conds: &Conditions) -> (Tri, RefFreeVars) {
        let Conditions(match_type, cond_sets) = conds;
        let mut dyn_vars = RefFreeVars::default();
        let mut any_disamb = false;
        let mut tris = Vec::with_capacity(cond_sets.len());
        for cs in cond_sets {
            let (t, dv) = self.eval_condset_partial(cs);
            any_disamb |= dv.uses_disambiguate;
            if t == Tri::Dynamic {
                dyn_vars.merge(dv);
            }
            tris.push(t);
        }
        let tri = Self::combine_tri(match_type, tris.into_iter());
        match tri {
            Tri::Known(_) => (
                tri,
                RefFreeVars {
                    uses_disambiguate: any_disamb,
                    ..Default::default()
                },
            ),
            Tri::Dynamic => {
                dyn_vars.uses_disambiguate |= any_disamb;
                (Tri::Dynamic, dyn_vars)
            }
        }
    }

    fn walk_elements(&mut self, elements: &[Element]) -> RefFreeVars {
        let mut acc = RefFreeVars::default();
        for el in elements {
            acc.merge(self.walk_element(el));
        }
        acc
    }

    fn walk_element(&mut self, element: &Element) -> RefFreeVars {
        match element {
            Element::Group(g) => self.walk_elements(&g.elements),
            Element::Choose(c) => {
                let Choose(head, rest, last) = &**c;
                let mut acc = RefFreeVars::default();
                for IfThen(conds, body) in std::iter::once(head).chain(rest.iter()) {
                    let (tri, dyn_vars) = self.eval_conditions_partial(conds);
                    match tri {
                        Tri::Known(false) => {
                            // Statically unreachable body, but `eval_ifthen_ref` still evaluates
                            // this branch's conditions and bumps `disamb_count` if it tests
                            // `disambiguate="..."`.
                            acc.uses_disambiguate |= dyn_vars.uses_disambiguate;
                            continue;
                        }
                        Tri::Known(true) => {
                            // Statically always taken; remaining else-if/else are unreachable
                            acc.uses_disambiguate |= dyn_vars.uses_disambiguate;
                            acc.merge(self.walk_elements(body));
                            return acc;
                        }
                        Tri::Dynamic => {
                            acc.merge(dyn_vars);
                            acc.merge(self.walk_elements(body));
                        }
                    }
                }
                acc.merge(self.walk_elements(&last.0));
                acc
            }
            Element::Text(text) => match &text.source {
                TextSource::Macro(name) => {
                    if let Some(&cached) = self.macro_cache.get(name) {
                        return cached;
                    }
                    if self.active_macros.iter().any(|m| m == name) {
                        return RefFreeVars {
                            has_cycle: true,
                            ..Default::default()
                        };
                    }
                    let Some(macro_elements) = self.checker.style.macros.get(name) else {
                        return RefFreeVars::default();
                    };
                    self.active_macros.push(name.clone());
                    let res = self.walk_elements(macro_elements);
                    self.active_macros.pop();
                    self.macro_cache.insert(name.clone(), res);
                    res
                }
                TextSource::Variable(sv, _) => {
                    let mut v = RefFreeVars::default();
                    match sv {
                        StandardVariable::Number(NumberVariable::Locator) => {
                            v.uses_locator = true;
                        }
                        StandardVariable::Number(NumberVariable::FirstReferenceNoteNumber) => {
                            if self.fixed_position != Some(Position::First) {
                                v.uses_frnn = true;
                                v.pos_subsequent = true;
                            }
                        }
                        StandardVariable::Ordinary(Variable::YearSuffix)
                        | StandardVariable::Ordinary(Variable::CitationLabel) => {
                            if self.allow_year_suffix {
                                v.uses_year_suffix = true;
                            }
                        }
                        _ => {}
                    }
                    v
                }
                _ => RefFreeVars::default(),
            },
            Element::Date(_) => {
                let mut v = RefFreeVars::default();
                if self.allow_year_suffix {
                    v.uses_year_suffix = true;
                }
                v
            }
            Element::Number(num) => {
                let mut v = RefFreeVars::default();
                match num.variable {
                    NumberVariable::Locator => v.uses_locator = true,
                    NumberVariable::FirstReferenceNoteNumber => {
                        if self.fixed_position != Some(Position::First) {
                            v.uses_frnn = true;
                            v.pos_subsequent = true;
                        }
                    }
                    _ => {}
                }
                v
            }
            Element::Label(lab) => {
                let mut v = RefFreeVars::default();
                match lab.variable {
                    NumberVariable::Locator => v.uses_locator = true,
                    NumberVariable::FirstReferenceNoteNumber => {
                        if self.fixed_position != Some(Position::First) {
                            v.uses_frnn = true;
                            v.pos_subsequent = true;
                        }
                    }
                    _ => {}
                }
                v
            }
            Element::Names(names) => {
                let mut v = RefFreeVars::default();
                let has_subsequent_et_al = self.checker.name_el.et_al_subsequent_min.is_some()
                    || self.checker.name_el.et_al_subsequent_use_first.is_some()
                    || names.name.as_ref().map_or(false, |n| {
                        n.et_al_subsequent_min.is_some() || n.et_al_subsequent_use_first.is_some()
                    });
                if has_subsequent_et_al {
                    v.pos_first = true;
                    v.pos_subsequent = true;
                }
                if let Some(subst) = &names.substitute {
                    // Always walk substitute conservatively: primary name variables may be
                    // suppressed by earlier substitute blocks, and macro results are memoized.
                    v.merge(self.walk_elements(&subst.0));
                }
                v
            }
        }
    }
}

fn run_spec_to_free_cond(
    pos: Position,
    loc: Option<LocatorType>,
    year_suffix: bool,
) -> FreeCond {
    let mut fc = match pos {
        Position::First => FreeCond::FIRST,
        Position::Subsequent => FreeCond::SUBSEQUENT,
        Position::Ibid => FreeCond::IBID,
        Position::IbidNear => FreeCond::IBID | FreeCond::NEAR_NOTE,
        Position::IbidWithLocator => FreeCond::IBID_WITH_LOCATOR,
        Position::IbidWithLocatorNear => FreeCond::IBID_WITH_LOCATOR | FreeCond::NEAR_NOTE,
        Position::NearNote => FreeCond::NEAR_NOTE,
        Position::FarNote => FreeCond::FAR_NOTE,
        Position::ContainerSubsequent => FreeCond::SUBSEQUENT,
    };
    if let Some(lt) = loc {
        fc |= FreeCond::LOCATOR;
        fc |= match lt {
            LocatorType::Book => FreeCond::LT_BOOK,
            LocatorType::Chapter => FreeCond::LT_CHAPTER,
            LocatorType::Column => FreeCond::LT_COLUMN,
            LocatorType::Figure => FreeCond::LT_FIGURE,
            LocatorType::Folio => FreeCond::LT_FOLIO,
            LocatorType::Issue => FreeCond::LT_ISSUE,
            LocatorType::Line => FreeCond::LT_LINE,
            LocatorType::Note => FreeCond::LT_NOTE,
            LocatorType::Opus => FreeCond::LT_OPUS,
            LocatorType::Page => FreeCond::LT_PAGE,
            LocatorType::Paragraph => FreeCond::LT_PARAGRAPH,
            LocatorType::Part => FreeCond::LT_PART,
            LocatorType::Section => FreeCond::LT_SECTION,
            LocatorType::SubVerbo => FreeCond::LT_SUBVERBO,
            LocatorType::Verse => FreeCond::LT_VERSE,
            LocatorType::Volume => FreeCond::LT_VOLUME,
            _ => FreeCond::empty(),
        };
    } else {
        fc |= FreeCond::LOCATOR_FALSE;
    }
    if year_suffix {
        fc |= FreeCond::YEAR_SUFFIX;
    } else {
        fc |= FreeCond::YEAR_SUFFIX_FALSE;
    }
    fc
}

pub trait Disambiguation<O: OutputFormat = Markup> {
    fn ref_ir(
        &self,
        _db: &dyn IrDatabase,
        _ctx: &RefContext<O>,
        _state: &mut IrState,
        _stack: Formatting,
    ) -> (RefIR, GroupVars);
}

/// Creates a Dfa that will match any cite that could have been made by a particular reference.
/// A cite's output matching more than one reference's Dfa is our definition of "ambiguous".
pub fn create_dfa<O: OutputFormat>(db: &dyn IrDatabase, refr: &Reference) -> Dfa {
    let (runs, runs_exceeded) = create_ref_ir_pruned::<Markup>(db, refr);
    let mut nfa = Nfa::new();
    let fmt = db.get_formatter();
    // `create_ref_ir_pruned` already deduplicates identical `RefIR` trees.
    for (_fc, ir) in &runs {
        let first = nfa.graph.add_node(());
        nfa.start.insert(first);
        let last = add_to_graph(&fmt, &mut nfa, ir, first, None);
        nfa.accepting.insert(last);
        if nfa.graph.node_count() > MAX_NFA_NODES {
            return Dfa::empty_exceeded();
        }
    }
    nfa.to_dfa_capped(MAX_DFA_STATES, runs_exceeded)
}

pub fn create_single_ref_ir<O: OutputFormat>(db: &dyn IrDatabase, ctx: &RefContext) -> RefIR {
    let style = ctx.style;
    let mut state = IrState::new();
    let (ir, _gv) =
        Disambiguation::<Markup>::ref_ir(style, db, ctx, &mut state, Formatting::default());
    ir
}

/// Salsa cache key for single-context fallback NFA construction (`direct_ref_nfa`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DirectNfaKey {
    pub ref_id: csl::Atom,
    pub position: Position,
    pub locator_type: Option<LocatorType>,
    pub locator_is_numeric: bool,
    pub locator_is_multiple: bool,
    pub has_frnn: bool,
}

impl DirectNfaKey {
    pub fn from_cite_context(ref_id: csl::Atom, ctx: &CiteContext<'_, Markup>) -> Self {
        use citeproc_io::{Locator, Locators, NumericValue};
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
        let locator_type = ctx.cite.locators.as_ref().and_then(|locs| match locs {
            Locators::Single(l) => Some(l.loc_type),
            Locators::Multiple { .. } => None,
        });
        DirectNfaKey {
            ref_id,
            position: ctx.position.0,
            locator_type,
            locator_is_numeric,
            locator_is_multiple,
            has_frnn: ctx.position.1.is_some(),
        }
    }
}

/// Static summary of which dynamic citation-context fields a style can observe,
/// used to canonicalize [`DirectNfaKey`] without changing semantics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StyleDirectDeps {
    pub pos_first_or_subsequent: bool,
    pub pos_any_fine: bool,
    pub has_ibid: bool,
    pub uses_locator: bool,
    pub uses_locator_is_numeric: bool,
    pub uses_locator_is_multiple: bool,
    pub tested_locators: u64,
    pub tests_nonstandard_locator: bool,
    pub uses_frnn: bool,
}

impl StyleDirectDeps {
    /// Normalizes irrelevant key dimensions to canonical values so equivalent contexts
    /// share a single Salsa-cached `direct_ref_nfa`.
    pub fn canonicalize_key(&self, mut key: DirectNfaKey) -> DirectNfaKey {
        if !self.uses_frnn {
            key.has_frnn = false;
        }
        if !self.uses_locator_is_numeric {
            key.locator_is_numeric = false;
        }
        if !self.uses_locator_is_multiple {
            key.locator_is_multiple = false;
        }
        if !self.uses_locator && self.tested_locators == 0 && !self.tests_nonstandard_locator {
            key.locator_type = None;
            key.locator_is_numeric = false;
            key.locator_is_multiple = false;
        } else if let Some(lt) = key.locator_type {
            if !self.tests_nonstandard_locator {
                let bit = locator_bit(lt);
                if bit == 0 || (self.tested_locators & bit) == 0 {
                    if let Some(&canonical_lt) = ALL_LOCATORS
                        .iter()
                        .find(|&&cand| (self.tested_locators & locator_bit(cand)) == 0)
                    {
                        key.locator_type = Some(canonical_lt);
                    }
                }
            }
        }
        if !self.pos_any_fine {
            if !self.pos_first_or_subsequent {
                key.position = Position::First;
            } else if key.position != Position::First {
                key.position = Position::Subsequent;
            }
        }
        key
    }
}

/// Computes `(StyleDirectDeps, has_disambiguate_cond)` for a style in a single memoized walk.
/// `has_disambiguate_cond` is true if any `disambiguate="true"` / `disambiguate="false"`
/// condition is reachable from `<citation>` or `<bibliography>`.
pub fn compute_style_direct_deps(style: &csl::Style) -> (StyleDirectDeps, bool) {
    use fnv::FnvHashSet;

    fn scan_conds(
        conds: &Conditions,
        deps: &mut StyleDirectDeps,
        has_disamb: &mut bool,
        record_deps: bool,
    ) {
        for cs in &conds.1 {
            for cond in &cs.conds {
                match cond {
                    Cond::Disambiguate(_) => {
                        *has_disamb = true;
                    }
                    Cond::Position(pos) if record_deps => match pos {
                        Position::First | Position::Subsequent => {
                            deps.pos_first_or_subsequent = true;
                        }
                        Position::Ibid
                        | Position::IbidNear
                        | Position::IbidWithLocator
                        | Position::IbidWithLocatorNear => {
                            deps.pos_any_fine = true;
                            deps.has_ibid = true;
                        }
                        Position::NearNote
                        | Position::FarNote
                        | Position::ContainerSubsequent => {
                            deps.pos_any_fine = true;
                        }
                    },
                    Cond::ContainerSubsequent(_) if record_deps => {
                        deps.pos_any_fine = true;
                    }
                    Cond::Locator(lt) if record_deps => {
                        deps.uses_locator = true;
                        let bit = locator_bit(*lt);
                        if bit != 0 {
                            deps.tested_locators |= bit;
                        } else {
                            deps.tests_nonstandard_locator = true;
                        }
                    }
                    Cond::Variable(AnyVariable::Number(NumberVariable::Locator)) if record_deps => {
                        deps.uses_locator = true;
                    }
                    Cond::IsNumeric(AnyVariable::Number(NumberVariable::Locator))
                        if record_deps =>
                    {
                        deps.uses_locator = true;
                        deps.uses_locator_is_numeric = true;
                    }
                    Cond::IsMultiple(AnyVariable::Number(NumberVariable::Locator))
                        if record_deps =>
                    {
                        deps.uses_locator = true;
                        deps.uses_locator_is_multiple = true;
                    }
                    Cond::Variable(AnyVariable::Number(NumberVariable::FirstReferenceNoteNumber))
                    | Cond::IsNumeric(AnyVariable::Number(
                        NumberVariable::FirstReferenceNoteNumber,
                    )) if record_deps => {
                        deps.uses_frnn = true;
                    }
                    _ => {}
                }
            }
        }
    }

    fn walk_els<'a>(
        style: &'a csl::Style,
        elements: &'a [Element],
        visited: &mut FnvHashSet<&'a SmartString>,
        deps: &mut StyleDirectDeps,
        has_disamb: &mut bool,
        record_deps: bool,
    ) {
        for el in elements {
            match el {
                Element::Group(g) => {
                    walk_els(style, &g.elements, visited, deps, has_disamb, record_deps);
                }
                Element::Choose(c) => {
                    let Choose(head, rest, last) = &**c;
                    for IfThen(conds, body) in std::iter::once(head).chain(rest.iter()) {
                        scan_conds(conds, deps, has_disamb, record_deps);
                        walk_els(style, body, visited, deps, has_disamb, record_deps);
                    }
                    walk_els(style, &last.0, visited, deps, has_disamb, record_deps);
                }
                Element::Text(t) => match &t.source {
                    TextSource::Macro(name) => {
                        if visited.insert(name) {
                            if let Some(mac) = style.macros.get(name) {
                                walk_els(style, mac, visited, deps, has_disamb, record_deps);
                            }
                        }
                    }
                    TextSource::Variable(sv, _) if record_deps => match sv {
                        StandardVariable::Number(NumberVariable::Locator) => {
                            deps.uses_locator = true;
                        }
                        StandardVariable::Number(NumberVariable::FirstReferenceNoteNumber) => {
                            deps.uses_frnn = true;
                        }
                        _ => {}
                    },
                    _ => {}
                },
                Element::Number(num) if record_deps => match num.variable {
                    NumberVariable::Locator => deps.uses_locator = true,
                    NumberVariable::FirstReferenceNoteNumber => deps.uses_frnn = true,
                    _ => {}
                },
                Element::Label(lab) if record_deps => match lab.variable {
                    NumberVariable::Locator => deps.uses_locator = true,
                    NumberVariable::FirstReferenceNoteNumber => deps.uses_frnn = true,
                    _ => {}
                },
                Element::Names(names) => {
                    if record_deps {
                        if names.name.as_ref().map_or(false, |n| {
                            n.et_al_subsequent_min.is_some()
                                || n.et_al_subsequent_use_first.is_some()
                        }) {
                            deps.pos_first_or_subsequent = true;
                        }
                    }
                    if let Some(subst) = &names.substitute {
                        walk_els(style, &subst.0, visited, deps, has_disamb, record_deps);
                    }
                }
                _ => {}
            }
        }
    }

    let mut deps = StyleDirectDeps::default();
    let mut has_disamb = false;

    let (_, cit_name_el) = style.name_info_citation();
    if cit_name_el.et_al_subsequent_min.is_some()
        || cit_name_el.et_al_subsequent_use_first.is_some()
    {
        deps.pos_first_or_subsequent = true;
    }

    let mut cit_visited = FnvHashSet::default();
    walk_els(
        style,
        &style.citation.layout.elements,
        &mut cit_visited,
        &mut deps,
        &mut has_disamb,
        true,
    );

    if !has_disamb {
        if let Some(bib) = style.bibliography.as_ref() {
            let mut bib_visited = FnvHashSet::default();
            walk_els(
                style,
                &bib.layout.elements,
                &mut bib_visited,
                &mut deps,
                &mut has_disamb,
                false,
            );
        }
    }

    (deps, has_disamb)
}

/// Builds a pre-closed single-context NFA for `other_ref` strictly at `key`'s
/// concrete `(position, locator_type, locator_is_numeric, has_frnn)`.
/// Designed to be memoized via `IrDatabase::direct_ref_nfa`.
pub fn create_direct_ref_nfa(
    db: &dyn IrDatabase,
    other_ref: &Reference,
    key: &DirectNfaKey,
) -> CachedNfa {
    let style = db.style();
    let locale = db.default_locale();
    let fmt = db.get_formatter();
    let (names_delimiter, name_el) = db.name_info_citation();
    let has_disamb_cond = db.style_has_disambiguate_cond();

    let ysh_explicit_edge = EdgeData::YearSuffixExplicit;
    let ysh_plain_edge = EdgeData::YearSuffixPlain;
    let ysh_edge = EdgeData::YearSuffix;

    let name_nfa_cache = std::cell::RefCell::new(NameNfaCache::default());
    let uses_explicit_ys = db.style_uses_explicit_year_suffix();
    let mut base_ctx = RefContext::from_parts_with_disamb_flag(
        &fmt,
        &style,
        &locale,
        other_ref,
        key.position,
        key.locator_type,
        key.locator_is_numeric,
        key.locator_is_multiple,
        key.has_frnn,
        false,
        names_delimiter,
        name_el,
        CiteOrBib::Citation,
        has_disamb_cond,
    );
    base_ctx.name_nfa_cache = Some(&name_nfa_cache);
    base_ctx.uses_explicit_year_suffix = Some(uses_explicit_ys);

    let year_suffix_opts: &[bool] = if style.citation.disambiguate_add_year_suffix {
        &[false, true]
    } else {
        &[false]
    };

    let mut unique_irs: Vec<RefIR> = Vec::new();
    let mut unique_hashes: Vec<u64> = Vec::new();
    for &ys in year_suffix_opts {
        let mut ctx = base_ctx.clone();
        ctx.year_suffix = ys;
        let max_c = ctx.disamb_count.min(MAX_DISAMB_COUNT);
        for c in 0..=max_c {
            ctx.disamb_count = c;
            let mut state = IrState::new();
            let (mut ir, _gv) = Disambiguation::<Markup>::ref_ir(
                &*style,
                db,
                &ctx,
                &mut state,
                Formatting::default(),
            );
            ir.keep_first_ysh(&ysh_explicit_edge, &ysh_plain_edge, &ysh_edge);
            let h = ir.structural_hash();
            if !unique_hashes
                .iter()
                .enumerate()
                .any(|(i, &eh)| eh == h && unique_irs[i] == ir)
            {
                unique_hashes.push(h);
                unique_irs.push(ir);
            }
        }
    }

    let mut nfa = Nfa::new();
    for ir in &unique_irs {
        let first = nfa.graph.add_node(());
        nfa.start.insert(first);
        let last = add_to_graph(&fmt, &mut nfa, ir, first, None);
        nfa.accepting.insert(last);
    }
    CachedNfa::from_nfa(nfa)
}

/// Direct single-context fallback matcher: evaluates `other_ref` strictly at `cite_ctx`'s
/// concrete `(position, locator_type, locator_is_numeric, has_frnn)` using the Salsa-cached
/// `direct_ref_nfa` query.
pub fn direct_ref_matches_edges(
    db: &dyn IrDatabase,
    other_ref: &Reference,
    cite_ctx: &CiteContext<'_, Markup>,
    edges: &[EdgeData],
) -> bool {
    let (deps, _) = db.style_direct_deps();
    let key = deps.canonicalize_key(DirectNfaKey::from_cite_context(
        other_ref.id.clone(),
        cite_ctx,
    ));
    db.direct_ref_nfa(key)
        .map_or(false, |nfa| nfa.accepts_data(edges))
}

/// Computes per-reference statically-pruned `RefIR` runs capped at `MAX_BRANCH_RUNS`.
/// Returns `(runs, runs_exceeded_budget)`.
fn create_ref_ir_pruned<O: OutputFormat>(
    db: &dyn IrDatabase,
    refr: &Reference,
) -> (Vec<(FreeCond, RefIR)>, bool) {
    create_ref_ir_pruned_inner::<O>(db, refr, false)
}

fn create_ref_ir_pruned_inner<O: OutputFormat>(
    db: &dyn IrDatabase,
    refr: &Reference,
    first_edge_only: bool,
) -> (Vec<(FreeCond, RefIR)>, bool) {
    let style = db.style();
    let locale = db.default_locale();
    let fmt = db.get_formatter();
    let (names_delimiter, name_el) = db.name_info_citation();
    let ysh_explicit_edge = EdgeData::YearSuffixExplicit;
    let ysh_plain_edge = EdgeData::YearSuffixPlain;
    let ysh_edge = EdgeData::YearSuffix;

    // Static checker context for 3-valued partial evaluation of `<choose>` branches.
    let static_ctx = RefContext::from_parts_with_disamb_flag(
        &fmt,
        &style,
        &locale,
        refr,
        Position::First,
        None,
        false,
        false,
        false,
        false,
        names_delimiter,
        name_el,
        CiteOrBib::Citation,
        false,
    );

    // Stage 1: discover which citation positions are actually reachable for this reference.
    let stage1 = {
        let mut walker = RefFreeVarsWalker::new(&static_ctx, None);
        walker.walk_elements(&style.citation.layout.elements)
    };

    let mut positions: Vec<Position> = Vec::with_capacity(6);
    positions.push(Position::First);
    if stage1.pos_subsequent || stage1.pos_first {
        positions.push(Position::Subsequent);
    }
    if stage1.pos_near_note {
        positions.push(Position::NearNote);
    }
    if stage1.pos_far_note {
        positions.push(Position::FarNote);
    }
    if stage1.pos_ibid {
        positions.push(Position::Ibid);
        if stage1.pos_near_note {
            positions.push(Position::IbidNear);
        }
    }
    if stage1.pos_ibid_with_locator {
        positions.push(Position::IbidWithLocator);
        if stage1.pos_near_note {
            positions.push(Position::IbidWithLocatorNear);
        }
    }

    // Stage 2: for each reachable position, prune `<choose>` branches further with that position
    // fixed, then enumerate combinations in two tiers:
    //   Tier 1: baseline spec for EVERY reachable position first (with `locator: None`, or the
    //           first locator for `IbidWithLocator*`) so no position (e.g. `Position::Subsequent`)
    //           is ever starved by locator permutations on `Position::First`.
    //   Tier 2: all remaining locator / numeric / multiple / frnn / year-suffix permutations.
    type RunSpec = (Position, Option<LocatorType>, bool, bool, bool, bool, bool);
    let mut tier1_specs: Vec<RunSpec> = Vec::new();
    let mut tier2_specs: Vec<RunSpec> = Vec::new();
    let mut pos_macro_fvs: Vec<(Position, FnvHashMap<SmartString, RefFreeVars>)> =
        Vec::with_capacity(positions.len());

    for &pos in &positions {
        let (vars, macro_fvs) = {
            let mut walker = RefFreeVarsWalker::new(&static_ctx, Some(pos));
            let vars = walker.walk_elements(&style.citation.layout.elements);
            (vars, walker.macro_cache)
        };
        pos_macro_fvs.push((pos, macro_fvs));

        let mut locators: Vec<Option<LocatorType>> = Vec::new();
        if !matches!(
            pos,
            Position::IbidWithLocator | Position::IbidWithLocatorNear
        ) {
            locators.push(None);
        }
        for &lt in &ALL_LOCATORS {
            if (vars.tested_locators & locator_bit(lt)) != 0 {
                locators.push(Some(lt));
            }
        }
        if vars.uses_locator
            || vars.tested_locators != 0
            || matches!(
                pos,
                Position::IbidWithLocator | Position::IbidWithLocatorNear
            )
        {
            if let Some(&fallback_lt) = ALL_LOCATORS
                .iter()
                .find(|&&lt| (vars.tested_locators & locator_bit(lt)) == 0)
            {
                locators.push(Some(fallback_lt));
            }
        }

        let year_suffix_opts: &[bool] =
            if style.citation.disambiguate_add_year_suffix && vars.uses_year_suffix {
                &[false, true]
            } else {
                &[false]
            };

        let frnn_opts: &[bool] = if pos == Position::First {
            &[false]
        } else if vars.uses_frnn {
            &[true, false]
        } else {
            &[true]
        };

        let primary_loc = locators.first().copied().unwrap_or(None);
        let primary_frnn = frnn_opts[0];

        for &ys in year_suffix_opts {
            for &frnn in frnn_opts {
                for &loc in &locators {
                    let loc_num_opts: &[bool] = if loc.is_some() && vars.uses_locator_is_numeric {
                        &[false, true]
                    } else {
                        &[false]
                    };
                    let loc_mult_opts: &[bool] = if loc.is_some() && vars.uses_locator_is_multiple {
                        &[false, true]
                    } else {
                        &[false]
                    };
                    for &loc_num in loc_num_opts {
                        for &loc_mult in loc_mult_opts {
                            let spec = (
                                pos,
                                loc,
                                loc_num,
                                loc_mult,
                                frnn,
                                ys,
                                vars.uses_disambiguate,
                            );
                            if loc == primary_loc
                                && frnn == primary_frnn
                                && !loc_num
                                && !loc_mult
                            {
                                tier1_specs.push(spec);
                            } else {
                                tier2_specs.push(spec);
                            }
                        }
                    }
                }
            }
        }
    }

    // Deduplicate identical `RefIR` trees *as* they are generated so duplicate locator branches
    // collapse naturally instead of exhausting `MAX_BRANCH_RUNS`, while capping total raw
    // evaluations to keep huge styles bounded and fast.
    const MAX_RAW_EVALS: usize = MAX_BRANCH_RUNS * 4;
    let has_disamb_cond = db.style_has_disambiguate_cond();
    let cap = MAX_BRANCH_RUNS.min(tier1_specs.len() + tier2_specs.len());
    let mut vec: Vec<(FreeCond, RefIR)> = Vec::with_capacity(cap);
    let mut seen_hashes: Vec<u64> = Vec::with_capacity(cap);
    let mut runs_exceeded = false;
    let mut raw_evals = 0usize;

    let macro_cache = ref_context::RefMacroCache {
        pos_macro_fvs,
        entries: std::cell::RefCell::new(FnvHashMap::default()),
    };
    let name_nfa_cache = std::cell::RefCell::new(NameNfaCache::default());
    let uses_explicit_ys = db.style_uses_explicit_year_suffix();

    'specs: for (pos, loc, loc_num, loc_mult, has_frnn, ys, pos_uses_disamb) in
        tier1_specs.into_iter().chain(tier2_specs.into_iter())
    {
        if vec.len() >= MAX_BRANCH_RUNS || raw_evals >= MAX_RAW_EVALS {
            runs_exceeded = true;
            break 'specs;
        }
        let fc = run_spec_to_free_cond(pos, loc, ys);
        let mut ctx = static_ctx.clone();
        ctx.position = pos;
        ctx.locator_type = loc;
        ctx.locator_is_numeric = loc_num;
        ctx.locator_is_multiple = loc_mult;
        ctx.has_frnn = has_frnn;
        ctx.year_suffix = ys;
        ctx.macro_cache = Some(&macro_cache);
        ctx.name_nfa_cache = Some(&name_nfa_cache);
        ctx.uses_explicit_year_suffix = Some(uses_explicit_ys);
        ctx.first_edge_only = first_edge_only;
        if has_disamb_cond && pos_uses_disamb {
            ctx.count_disambiguate_branches(CiteOrBib::Citation);
        }
        let count = ctx.disamb_count;
        for c in 0..=count {
            if vec.len() >= MAX_BRANCH_RUNS || raw_evals >= MAX_RAW_EVALS {
                runs_exceeded = true;
                break 'specs;
            }
            raw_evals += 1;
            let mut cloned = ctx.clone();
            cloned.disamb_count = c;
            let mut state = IrState::new();
            let (mut ir, _gv) = Disambiguation::<Markup>::ref_ir(
                &*style,
                db,
                &cloned,
                &mut state,
                Formatting::default(),
            );
            ir.keep_first_ysh(&ysh_explicit_edge, &ysh_plain_edge, &ysh_edge);
            let h = ir.structural_hash();
            if !seen_hashes
                .iter()
                .enumerate()
                .any(|(i, &eh)| eh == h && vec[i].1 == ir)
            {
                seen_hashes.push(h);
                vec.push((fc, ir));
            }
        }
    }

    vec.sort_by_key(|(fc, _)| fc.bits());
    (vec, runs_exceeded)
}

pub fn compute_ref_first_edges(db: &dyn IrDatabase, refr: &Reference) -> FirstEdges {
    let style = db.style();
    let locale = db.default_locale();
    let fmt = db.get_formatter();
    let (names_delimiter, name_el) = db.name_info_citation();
    let name_nfa_cache = std::cell::RefCell::new(NameNfaCache::default());
    let mut ctx = RefContext::from_parts_with_disamb_flag(
        &fmt,
        &style,
        &locale,
        refr,
        Position::First,
        None,
        false,
        false,
        false,
        false,
        names_delimiter,
        name_el,
        CiteOrBib::Citation,
        false,
    );
    ctx.first_edge_only = true;
    ctx.uses_explicit_year_suffix = Some(db.style_uses_explicit_year_suffix());
    ctx.name_nfa_cache = Some(&name_nfa_cache);
    ctx.observed_dyn.set(0);

    let mut state = IrState::new();
    let (mut ir, _gv) =
        Disambiguation::<Markup>::ref_ir(&*style, db, &ctx, &mut state, Formatting::default());

    if ctx.observed_dyn.get() == 0 {
        let ysh_explicit_edge = EdgeData::YearSuffixExplicit;
        let ysh_plain_edge = EdgeData::YearSuffixPlain;
        let ysh_edge = EdgeData::YearSuffix;
        ir.keep_first_ysh(&ysh_explicit_edge, &ysh_plain_edge, &ysh_edge);
        let mut fe = FirstEdges::default();
        if extract_first_edges_from_ref_ir(&fmt, &ir, None, &mut fe) {
            fe.set_always();
        } else {
            fe.canonicalize();
        }
        #[cfg(debug_assertions)]
        {
            let (runs, runs_exceeded) = create_ref_ir_pruned_inner::<Markup>(db, refr, true);
            if !runs_exceeded {
                let mut expected_fe = FirstEdges::default();
                let mut always = false;
                for (_fc, run_ir) in &runs {
                    if extract_first_edges_from_ref_ir(&fmt, run_ir, None, &mut expected_fe) {
                        expected_fe.set_always();
                        always = true;
                        break;
                    }
                }
                if !always {
                    expected_fe.canonicalize();
                }
                debug_assert_eq!(
                    fe, expected_fe,
                    "single-pass compute_ref_first_edges mismatch for ref={}",
                    refr.id
                );
            }
        }
        return fe;
    }

    let (runs, runs_exceeded) = create_ref_ir_pruned_inner::<Markup>(db, refr, true);
    let mut fe = FirstEdges::default();
    if runs_exceeded {
        fe.set_always();
        return fe;
    }
    for (_fc, ir) in &runs {
        if extract_first_edges_from_ref_ir(&fmt, ir, None, &mut fe) {
            fe.set_always();
            return fe;
        }
    }
    fe.canonicalize();
    fe
}

pub(crate) fn nfa_can_match_empty(nfa: &Nfa) -> bool {
    use petgraph::visit::EdgeRef;
    use smallvec::SmallVec;
    if nfa.is_empty() {
        return true;
    }
    if nfa.start.is_empty() || nfa.accepting.is_empty() {
        return false;
    }
    let mut has_eps = false;
    for &s in &nfa.start {
        if nfa.accepting.contains(&s) {
            return true;
        }
        if !has_eps && nfa.graph.edges(s).any(|e| *e.weight() == NfaEdge::Epsilon) {
            has_eps = true;
        }
    }
    if !has_eps {
        return false;
    }
    let n = nfa.graph.node_count();
    let mut visited = vec![false; n];
    let mut stack: SmallVec<[NodeIndex; 8]> = SmallVec::new();
    for &s in &nfa.start {
        let idx = s.index();
        if idx < n && !visited[idx] {
            visited[idx] = true;
            stack.push(s);
        }
    }
    while let Some(u) = stack.pop() {
        for edge in nfa.graph.edges(u) {
            if *edge.weight() == NfaEdge::Epsilon {
                let v = edge.target();
                if nfa.accepting.contains(&v) {
                    return true;
                }
                let idx = v.index();
                if idx < n && !visited[idx] {
                    visited[idx] = true;
                    stack.push(v);
                }
            }
        }
    }
    false
}

pub(crate) fn ref_ir_can_be_empty(
    fmt: &Markup,
    ir: &RefIR,
    override_delim: Option<&str>,
    explicit_ys: bool,
) -> bool {
    match ir {
        RefIR::Edge(None) => true,
        RefIR::Edge(Some(e)) => explicit_ys && matches!(e, EdgeData::YearSuffixPlain),
        RefIR::Name(_, nfa) => nfa_can_match_empty(nfa),
        RefIR::Seq(seq) => {
            if !seq.contents.iter().any(ref_ir_has_edges) {
                return true;
            }
            if let Some(a) = seq.affixes.as_ref() {
                if !a.prefix.is_empty() || !a.suffix.is_empty() {
                    return false;
                }
            }
            let effective_delim = override_delim
                .filter(|_| seq.should_inherit_delim)
                .or(seq.delimiter.as_opt_str());
            let own_formatting = if seq.should_inherit_delim {
                None
            } else {
                seq.formatting
            };
            if let Some(f) = own_formatting {
                let stack = fmt.tag_stack(f, None);
                let mut tags = SmartString::new();
                fmt.stack_preorder(&mut tags, &stack);
                if !tags.is_empty() {
                    return false;
                }
                tags.clear();
                fmt.stack_postorder(&mut tags, &stack);
                if !tags.is_empty() {
                    return false;
                }
            }
            let mut seen = false;
            for x in &seq.contents {
                if !ref_ir_has_edges(x) {
                    continue;
                }
                if seen && effective_delim.is_some() {
                    return false;
                }
                seen = true;
                if !ref_ir_can_be_empty(fmt, x, effective_delim, explicit_ys) {
                    return false;
                }
            }
            true
        }
    }
}

fn extract_first_edges_from_ref_ir(
    fmt: &Markup,
    ir: &RefIR,
    override_delim: Option<&str>,
    fe: &mut FirstEdges,
) -> bool {
    use petgraph::visit::EdgeRef;
    use smallvec::SmallVec;
    match ir {
        RefIR::Edge(None) => true,
        RefIR::Edge(Some(e)) => {
            fe.push_edge(e);
            false
        }
        RefIR::Seq(seq) => {
            if !seq.contents.iter().any(ref_ir_has_edges) {
                return true;
            }
            let effective_delim = override_delim
                .filter(|_| seq.should_inherit_delim)
                .or(seq.delimiter.as_opt_str());
            let own_formatting = if seq.should_inherit_delim {
                None
            } else {
                seq.formatting
            };
            if let Some(a) = seq.affixes.as_ref() {
                if !a.prefix.is_empty() {
                    let edge = EdgeData::Output(a.prefix.as_str().into());
                    fe.push_edge(&edge);
                    return false;
                }
            }
            let stack = fmt.tag_stack(own_formatting.unwrap_or_default(), None);
            let mut open_tags = SmartString::new();
            fmt.stack_preorder(&mut open_tags, &stack);
            if !open_tags.is_empty() {
                let edge = EdgeData::Output(open_tags);
                fe.push_edge(&edge);
                return false;
            }
            let mut seen = false;
            for x in &seq.contents {
                if !ref_ir_has_edges(x) {
                    continue;
                }
                if seen {
                    if let Some(d) = effective_delim {
                        let out =
                            fmt.output_in_context(fmt.plain(d), Default::default(), None);
                        let edge = EdgeData::Output(out);
                        fe.push_edge(&edge);
                        return false;
                    }
                }
                seen = true;
                if !extract_first_edges_from_ref_ir(fmt, x, effective_delim, fe) {
                    return false;
                }
            }
            let mut close_tags = SmartString::new();
            fmt.stack_postorder(&mut close_tags, &stack);
            if !close_tags.is_empty() {
                let edge = EdgeData::Output(close_tags);
                fe.push_edge(&edge);
                return false;
            }
            if let Some(a) = seq.affixes.as_ref() {
                if !a.suffix.is_empty() {
                    let edge = EdgeData::Output(a.suffix.as_str().into());
                    fe.push_edge(&edge);
                    return false;
                }
            }
            true
        }
        RefIR::Name(_, name_nfa) => {
            let n = name_nfa.graph.node_count();
            let mut visited = vec![false; n];
            let mut stack: SmallVec<[NodeIndex; 8]> = SmallVec::new();
            for &s in &name_nfa.start {
                let idx = s.index();
                if idx < n && !visited[idx] {
                    visited[idx] = true;
                    stack.push(s);
                }
            }
            let mut can_accept_empty = false;
            while let Some(u) = stack.pop() {
                if name_nfa.accepting.contains(&u) {
                    can_accept_empty = true;
                }
                for edge in name_nfa.graph.edges(u) {
                    match edge.weight() {
                        NfaEdge::Epsilon => {
                            let v = edge.target();
                            let idx = v.index();
                            if idx < n && !visited[idx] {
                                visited[idx] = true;
                                stack.push(v);
                            }
                        }
                        NfaEdge::Token(weight) => {
                            fe.push_edge(weight);
                        }
                    }
                }
            }
            can_accept_empty
        }
    }
}

/// Sorts the list so that it can be determined not to have changed by Salsa. Also emits a FreeCond
/// so we don't have to re-allocate/collect the list after sorting to exclude it.
pub fn create_ref_ir<O: OutputFormat>(
    db: &dyn IrDatabase,
    refr: &Reference,
) -> Vec<(FreeCond, RefIR)> {
    create_ref_ir_pruned::<O>(db, refr).0
}

use petgraph::graph::NodeIndex;

pub fn graph_with_stack(
    fmt: &Markup,
    nfa: &mut Nfa,
    formatting: Option<Formatting>,
    affixes: Option<&Affixes>,
    mut spot: NodeIndex,
    f: impl FnOnce(&mut Nfa, NodeIndex) -> NodeIndex,
) -> NodeIndex {
    let stack = fmt.tag_stack(formatting.unwrap_or_else(Default::default), None);
    let mut open_tags = SmartString::new();
    let mut close_tags = SmartString::new();
    fmt.stack_preorder(&mut open_tags, &stack);
    fmt.stack_postorder(&mut close_tags, &stack);
    let mkedge = |s: SmartString| {
        RefIR::Edge(if !s.is_empty() {
            Some(EdgeData::Output(s))
        } else {
            None
        })
    };
    let mkedge_affix = |s: &str| {
        RefIR::Edge(if !s.is_empty() {
            // Match `IrSeq::append_edges` (`ir.rs`), which pushes raw affix strings.
            Some(EdgeData::Output(s.into()))
        } else {
            None
        })
    };
    let open_tags = &mkedge(open_tags);
    let close_tags = &mkedge(close_tags);
    if let Some(pre) = affixes.as_ref().map(|a| mkedge_affix(&*a.prefix)) {
        spot = add_to_graph(fmt, nfa, &pre, spot, None);
    }
    spot = add_to_graph(fmt, nfa, open_tags, spot, None);
    spot = f(nfa, spot);
    spot = add_to_graph(fmt, nfa, close_tags, spot, None);
    if let Some(suf) = affixes.as_ref().map(|a| mkedge_affix(&*a.suffix)) {
        spot = add_to_graph(fmt, nfa, &suf, spot, None);
    }
    spot
}

fn ref_ir_has_edges(ir: &RefIR) -> bool {
    match ir {
        RefIR::Edge(None) => false,
        RefIR::Edge(Some(_)) => true,
        RefIR::Name(_, nfa) => !nfa.is_empty(),
        RefIR::Seq(seq) => seq.contents.iter().any(ref_ir_has_edges),
    }
}

pub fn add_to_graph(
    fmt: &Markup,
    nfa: &mut Nfa,
    ir: &RefIR,
    spot: NodeIndex,
    override_delim: Option<&str>,
) -> NodeIndex {
    match ir {
        RefIR::Edge(None) => spot,
        RefIR::Edge(Some(e)) => {
            let to = nfa.graph.add_node(());
            nfa.graph.add_edge(spot, to, NfaEdge::Token(e.clone()));
            to
        }
        RefIR::Seq(ref seq) => {
            if !seq.contents.iter().any(ref_ir_has_edges) {
                return spot;
            }
            let RefIrSeq {
                formatting,
                ref contents,
                ref affixes,
                ref delimiter,
                should_inherit_delim,
                // TODO: use these
                quotes: _,
                text_case: _,
            } = *seq;
            let affixes = affixes.as_ref();
            let mkedge = |s: &str| {
                // Match `IrSeq::append_edges` (`ir.rs`), which emits an edge for every
                // `Some(delimiter)` including `delimiter=""`.
                RefIR::Edge(Some(EdgeData::Output(fmt.output_in_context(
                    fmt.plain(s),
                    Default::default(),
                    None,
                ))))
            };
            let effective_delim = override_delim
                .filter(|_| should_inherit_delim)
                .or(delimiter.as_opt_str());
            let delim = effective_delim.map(|d| mkedge(d));
            // `<choose>` sequences (`should_inherit_delim == true`) have no own XML formatting.
            let own_formatting = if should_inherit_delim {
                None
            } else {
                formatting
            };
            graph_with_stack(fmt, nfa, own_formatting, affixes, spot, |nfa, mut spot| {
                let mut seen = false;
                for x in contents {
                    if !ref_ir_has_edges(x) {
                        continue;
                    }
                    if seen {
                        if let Some(d) = &delim {
                            spot = add_to_graph(fmt, nfa, d, spot, None);
                        }
                    }
                    seen = true;
                    spot = add_to_graph(fmt, nfa, x, spot, effective_delim);
                }
                spot
            })
        }
        RefIR::Name(_nvar, name_nfa) => {
            // Graft `name_nfa` onto `nfa` with a dense Vec mapping (zero HashMap allocations).
            let mut node_mapping: Vec<Option<NodeIndex>> = vec![None; name_nfa.graph.node_count()];
            let mut get_node = |nfa: &mut Nfa, incoming: NodeIndex| -> NodeIndex {
                let slot = &mut node_mapping[incoming.index()];
                match *slot {
                    Some(mapped) => mapped,
                    None => {
                        let created = nfa.graph.add_node(());
                        *slot = Some(created);
                        created
                    }
                }
            };
            for edge in name_nfa.graph.raw_edges() {
                let src = get_node(nfa, edge.source());
                let dst = get_node(nfa, edge.target());
                nfa.graph.add_edge(src, dst, edge.weight.clone());
            }
            for &start_node in &name_nfa.start {
                let start_node = get_node(nfa, start_node);
                nfa.graph.add_edge(spot, start_node, NfaEdge::Epsilon);
            }
            let finish = nfa.graph.add_node(());
            for &acc_node in &name_nfa.accepting {
                let acc_node = get_node(nfa, acc_node);
                nfa.graph.add_edge(acc_node, finish, NfaEdge::Epsilon);
            }
            finish
        }
    }
}

#[test]
fn test_determinism() {
    env_logger::init();
    use crate::test::MockProcessor;
    let db = MockProcessor::new();
    let fmt = db.get_formatter();
    let aa = || EdgeData::Output("aa".into());
    let bb = || EdgeData::Output("bb".into());

    let make_dfa = || {
        let mut nfa = Nfa::new();
        for ir in &[RefIR::Edge(Some(aa())), RefIR::Edge(Some(bb()))] {
            let first = nfa.graph.add_node(());
            nfa.start.insert(first);
            let last = add_to_graph(&fmt, &mut nfa, ir, first, None);
            nfa.accepting.insert(last);
        }
        nfa.brzozowski_minimise()
    };

    let mut count = 0;
    for _ in 0..100 {
        let dfa = make_dfa();
        debug!("{}", dfa.debug_graph(&db));
        if dfa.accepts_data(&[aa()]) {
            count += 1;
        }
    }
    assert_eq!(count, 100);
}
