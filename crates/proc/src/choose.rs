// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2018 Corporation for Digital Scholarship

use crate::prelude::*;

use crate::ir::ConditionalDisambIR;
use citeproc_io::DateOrRange;
use csl::{AnyVariable, DateVariable};
use csl::{Choose, Cond, CondSet, Conditions, CslType, Element, Else, IfThen, Match, Position};
use std::sync::Arc;

impl<'c, O, I> Proc<'c, O, I> for Arc<Choose>
where
    O: OutputFormat,
    I: OutputFormat,
{
    fn intermediate(
        &self,
        db: &dyn IrDatabase,
        state: &mut IrState,
        ctx: &CiteContext<'c, O, I>,
        arena: &mut IrArena<O>,
    ) -> NodeId {
        let maybe_leave_unresolved =
            |unresolved: bool, sub_node: NodeId, arena: &mut IrArena<O>| {
                if unresolved {
                    let gv = match arena.get(sub_node).unwrap().get().1 {
                        GroupVars::Missing => GroupVars::UnresolvedMissing,
                        GroupVars::Plain => GroupVars::UnresolvedPlain,
                        other => other,
                    };
                    let cond = arena.new_node((
                        IR::ConditionalDisamb(ConditionalDisambIR {
                            choose: self.clone(),
                            done: false,
                        }),
                        gv,
                    ));
                    cond.append(sub_node, arena);
                    cond
                } else {
                    sub_node
                }
            };
        // XXX: should you treat conditional evaluations as a "variable test"?
        let Choose(ref head, ref rest, ref last) = **self;
        let mut disamb = false;
        let mut found;
        {
            let BranchEval {
                disambiguate,
                content,
            } = eval_ifthen(db, head, state, ctx, arena);
            found = content;
            disamb = disamb || disambiguate;
        }
        // check the <if> element
        if let Some(content) = found {
            return maybe_leave_unresolved(disamb, content, arena);
        } else {
            // check the <else-if> elements
            for branch in rest.iter() {
                if found.is_some() {
                    break;
                }
                let BranchEval {
                    disambiguate,
                    content,
                } = eval_ifthen(db, branch, state, ctx, arena);
                found = content;
                disamb = disamb || disambiguate;
            }
        }
        // did any of the <else-if> elements match?
        if let Some(content) = found {
            maybe_leave_unresolved(disamb, content, arena)
        } else {
            // if not, <else>
            let Else(ref els) = last;
            let content = sequence(
                db,
                state,
                ctx,
                arena,
                els,
                false,
                Some(&|| IrSeq {
                    // Crucial: choose DOES inherit delimiters.
                    should_inherit_delim: true,
                    ..Default::default()
                }),
            );
            flatten_nested_choose_ir(content, arena);
            maybe_leave_unresolved(disamb, content, arena)
        }
    }
}

impl Disambiguation<Markup> for Choose {
    fn ref_ir(
        &self,
        db: &dyn IrDatabase,
        ctx: &RefContext<Markup>,
        state: &mut IrState,
        stack: Formatting,
    ) -> (RefIR, GroupVars) {
        let Choose(head, rest, last) = self;
        let els = if let Some(els) = eval_ifthen_ref(head, ctx, &mut state.disamb_count).0 {
            els
        } else if let Some(els) = rest
            .iter()
            .find_map(|branch| eval_ifthen_ref(branch, ctx, &mut state.disamb_count).0)
        {
            els
        } else {
            &last.0
        };
        let (mut ir, gv) = ref_sequence(
            db,
            state,
            ctx,
            els,
            false,
            Some(stack),
            Some(&|| RefIrSeq {
                should_inherit_delim: true,
                ..Default::default()
            }),
        );
        flatten_nested_choose_ref_ir(&mut ir);
        (ir, gv)
    }
}

/// Returns true if `seq` is a bare `<choose>` branch wrapper that carries no
/// own formatting, affixes, delimiter, quotes, display, text-case, or implicit
/// conditional state, and only exists to hold branch elements inheriting the
/// enclosing group's delimiter.
fn is_bare_choose_seq(seq: &IrSeq) -> bool {
    seq.should_inherit_delim
        && seq.delimiter.is_none()
        && seq.formatting.is_none()
        && seq.affixes.is_none()
        && seq.quotes.is_none()
        && seq.display.is_none()
        && seq.text_case == TextCase::None
        && !seq.strip_periods
        && seq.dropped_gv.is_none()
        && !seq.is_layout
}

/// Splice direct child bare `<choose>` sequences into `node` so that nested
/// `<choose>` elements inside `<group delimiter="...">` all sit directly under
/// a single delimiter-inheriting sequence (matching `citeproc-js`, where
/// `<choose>` never opens a new output group level).
fn flatten_nested_choose_ir<O: OutputFormat>(node: NodeId, arena: &mut IrArena<O>) {
    let is_choose_seq = match arena.get(node) {
        Some(n) => matches!(&n.get().0, IR::Seq(seq) if seq.should_inherit_delim),
        None => return,
    };
    if !is_choose_seq {
        return;
    }
    let children: Vec<NodeId> = node.children(arena).collect();
    for child in children {
        let is_cond_disamb = matches!(
            arena.get(child).map(|n| &n.get().0),
            Some(IR::ConditionalDisamb(_))
        );
        if is_cond_disamb {
            let grandchildren: Vec<NodeId> = child.children(arena).collect();
            for gc in grandchildren {
                flatten_nested_choose_ir(gc, arena);
            }
            continue;
        }
        let child_splice_gv = match arena.get(child) {
            Some(n) => match &n.get().0 {
                IR::Seq(seq) if is_bare_choose_seq(seq) => Some(n.get().1),
                _ => None,
            },
            None => None,
        };
        if let Some(child_gv) = child_splice_gv {
            let grandchildren: Vec<NodeId> = child.children(arena).collect();
            let grandchildren_gv = grandchildren.iter().fold(GroupVars::Plain, |acc, &gc| {
                let gv = arena
                    .get(gc)
                    .map(|n| n.get().1)
                    .unwrap_or(GroupVars::Plain);
                acc.neighbour(gv)
            });
            for gc in grandchildren {
                child.insert_before(gc, arena);
            }
            // If the inner `<choose>` dropped a Missing variable sibling during
            // `sequence()`, preserve its Missing GroupVars so any later
            // `overall_group_vars` recomputation still sees it.
            if child_gv != grandchildren_gv {
                let marker = arena.new_node((IR::Rendered(None), child_gv));
                child.insert_before(marker, arena);
            }
            child.remove(arena);
        }
    }
}

fn is_bare_choose_ref_seq(seq: &RefIrSeq) -> bool {
    seq.should_inherit_delim
        && seq.delimiter.is_none()
        && seq.formatting.is_none()
        && seq.affixes.is_none()
        && seq.quotes.is_none()
        && seq.text_case == TextCase::None
}

fn flatten_nested_choose_ref_ir(ir: &mut RefIR) {
    if let RefIR::Seq(ref mut seq) = ir {
        if !seq.should_inherit_delim {
            return;
        }
        let has_nested = seq
            .contents
            .iter()
            .any(|c| matches!(c, RefIR::Seq(inner) if is_bare_choose_ref_seq(inner)));
        if !has_nested {
            return;
        }
        let seq = std::rc::Rc::make_mut(seq);
        let old = std::mem::take(&mut seq.contents);
        let mut flattened = Vec::with_capacity(old.len());
        for item in old {
            match item {
                RefIR::Seq(inner) if is_bare_choose_ref_seq(&inner) => {
                    match std::rc::Rc::try_unwrap(inner) {
                        Ok(s) => flattened.extend(s.contents),
                        Err(rc) => flattened.extend(rc.contents.iter().cloned()),
                    }
                }
                other => flattened.push(other),
            }
        }
        seq.contents = flattened;
        seq.recompute_flags();
    }
}

struct BranchEval {
    // the bools indicate if disambiguate was set
    disambiguate: bool,
    content: Option<NodeId>,
}

fn eval_ifthen<'c, O, I>(
    db: &dyn IrDatabase,
    branch: &'c IfThen,
    state: &mut IrState,
    ctx: &CiteContext<'c, O, I>,
    arena: &mut IrArena<O>,
) -> BranchEval
where
    O: OutputFormat,
    I: OutputFormat,
{
    let IfThen(ref conditions, ref elements) = *branch;
    let checker = CiteCondChecker(ctx);
    let (matched, disambiguate) = eval_conditions(conditions, &checker, state.disamb_count);
    if disambiguate
        && ctx.disamb_pass == Some(crate::DisambPass::Conditionals)
        && state.disamb_count > 1
    {
        state.disamb_count -= 1;
    }
    let content = if matched {
        let node = sequence(
            db,
            state,
            ctx,
            arena,
            elements,
            false,
            Some(&|| IrSeq {
                // Crucial: choose DOES inherit delimiters.
                should_inherit_delim: true,
                ..Default::default()
            }),
        );
        flatten_nested_choose_ir(node, arena);
        Some(node)
    } else {
        None
    };
    BranchEval {
        disambiguate,
        content,
    }
}

fn eval_ifthen_ref<'c, Ck>(
    branch: &'c IfThen,
    checker: &Ck,
    disamb_count: &mut u32,
) -> (Option<&'c [Element]>, bool)
where
    Ck: CondChecker,
{
    let IfThen(ref conditions, ref elements) = *branch;
    let (matched, disambiguate) = eval_conditions(conditions, checker, *disamb_count);
    if disambiguate {
        *disamb_count += 1;
    }
    let content = if matched {
        Some(elements.as_slice())
    } else {
        None
    };
    (content, disambiguate)
}

fn run_matcher<I: Iterator<Item = bool>>(bools: &mut I, match_type: &Match) -> bool {
    match *match_type {
        Match::Any => bools.any(|b| b),
        Match::Nand => bools.any(|b| !b),
        Match::All => bools.all(|b| b),
        Match::None => bools.all(|b| !b),
    }
}

/// first bool is the match result;
/// second bool is disambiguate=true
///
/// Pass current_count = std::u32::MAX if you don't want a RefContext to return true from
/// is_disambiguate()
pub fn eval_conditions<'c, Ck>(
    conditions: &'c Conditions,
    checker: &Ck,
    current_count: u32,
) -> (bool, bool)
where
    Ck: CondChecker,
{
    let Conditions(ref match_type, ref conditions) = *conditions;
    let mut tests = conditions
        .iter()
        .map(|c| eval_condset(c, checker, current_count));
    let disambiguate = conditions.iter().any(|c| c.compiled.has_disambiguate);

    (run_matcher(&mut tests, match_type), disambiguate)
}

fn eval_condset<'c, Ck>(cond_set: &'c CondSet, checker: &Ck, current_count: u32) -> bool
where
    Ck: CondChecker,
{
    let c = &cond_set.compiled;
    if !c.has_slow_conds {
        if let Some((var_bits, type_bit)) = checker.fast_cond_state() {
            let total = (c.has_type_cond as u32) + (c.var_cond_count as u32);
            let type_hit = (c.has_type_cond && (c.type_mask & type_bit) != 0) as u32;
            let var_hits = (c.var_mask[0] & var_bits[0]).count_ones()
                + (c.var_mask[1] & var_bits[1]).count_ones()
                + (c.var_mask[2] & var_bits[2]).count_ones()
                + (c.var_mask[3] & var_bits[3]).count_ones();
            let hits = type_hit + var_hits;
            let fast_ans = match cond_set.match_type {
                Match::All => hits == total,
                Match::Any => hits > 0,
                Match::None => hits == 0,
                Match::Nand => hits < total,
            };
            debug_assert_eq!(fast_ans, eval_condset_slow(cond_set, checker, current_count));
            return fast_ans;
        }
    }
    eval_condset_slow(cond_set, checker, current_count)
}

fn eval_condset_slow<'c, Ck>(cond_set: &'c CondSet, checker: &Ck, current_count: u32) -> bool
where
    Ck: CondChecker,
{
    let features = checker.features();

    // Match citeproc-js (`attributes.js:182-202`, `517-537`): an item has at most
    // one `type`, one `country`, and one `jurisdiction`, so space-separated values
    // within `@type`, `@country`, or `@jurisdiction` are ALWAYS composed as a single
    // `any` test before combining with the enclosing `match` (`all` / `any` / `none` / `nand`).
    let mut type_match: Option<bool> = None;
    let mut country_match: Option<bool> = None;
    let mut jurisdiction_match: Option<bool> = None;

    for cond in &cond_set.conds {
        match cond {
            Cond::Type(typ) => {
                let matched = checker.custom_type().is_none() && checker.csl_type() == *typ;
                type_match = Some(type_match.unwrap_or(false) || matched);
            }
            Cond::CustomType(t) => {
                let matched = checker
                    .custom_type()
                    .map_or(false, |ct| ct.eq_ignore_ascii_case(t.as_ref()));
                type_match = Some(type_match.unwrap_or(false) || matched);
            }
            Cond::Country(c) => {
                let matched = checker.matches_country(c);
                country_match = Some(country_match.unwrap_or(false) || matched);
            }
            Cond::Jurisdiction(j) => {
                let matched = j
                    .split_whitespace()
                    .any(|part| checker.matches_jurisdiction(part));
                jurisdiction_match = Some(jurisdiction_match.unwrap_or(false) || matched);
            }
            _ => {}
        }
    }

    let mut iter_all = cond_set
        .conds
        .iter()
        .filter_map(|cond| {
            Some(match cond {
                Cond::Type(_)
                | Cond::CustomType(_)
                | Cond::Country(_)
                | Cond::Jurisdiction(_) => return None,
                Cond::Variable(var) => checker.has_variable(*var),
                Cond::IsNumeric(var) => checker.is_numeric(*var),
                Cond::Disambiguate(d) => *d == checker.is_disambiguate(current_count),
                // None in a bibliography
                Cond::Position(pos) => checker.position().map_or(false, |p| p.matches(*pos)),
                // Match citeproc-js `CSL.Attributes["@locator"]` (citeproc_commonjs.js:15901-15921):
                // the test reads `state.tmp.shadow_numbers.locator.label`, which only exists when
                // the cite carries a locator (`CSL.Engine.prototype.processNumber`, :20106, returns
                // before setting a label when `item.locator` is absent, and a label-less locator
                // gets the embedded `p.` label in `normalizeFieldValue`, :20162). So with no
                // locator (e.g. in a bibliography) no `locator="..."` test matches, `page` included.
                Cond::Locator(typ) => checker.locator_type() == Some(*typ),
                Cond::IsUncertainDate(dvar) => checker.is_uncertain_date(*dvar),

                Cond::HasYearOnly(_) | Cond::HasMonthOrSeason(_) | Cond::HasDay(_)
                    if !features.condition_date_parts =>
                {
                    false
                }
                Cond::HasYearOnly(dvar) => checker.has_year_only(*dvar),
                Cond::HasMonthOrSeason(dvar) => checker.has_month_or_season(*dvar),
                Cond::HasDay(dvar) => checker.has_day(*dvar),
                Cond::IsMultiple(var) => checker.is_multiple(*var),
                Cond::IsPlural(nvar) => checker.is_plural(*nvar),
                Cond::Context(ctx) => checker.context_matches(*ctx),
                Cond::ContainerSubsequent(expected) => {
                    *expected
                        == checker
                            .position()
                            .map_or(false, |p| p.matches(Position::ContainerSubsequent))
                }
                Cond::CourtClass(cc) => checker.matches_court_class(cc),
                Cond::Locale(loc) => checker.matches_locale(loc),
                Cond::Number(n) => checker.matches_number_cond(n),
                Cond::Page(p) => checker.matches_page_cond(p),

                Cond::CustomVariable(v) => checker
                    .get_custom_variable(v.as_ref())
                    .map_or(false, |s| !s.is_empty()),
                Cond::CustomIsNumeric(v) => checker
                    .get_custom_variable(v.as_ref())
                    .map_or(false, |s| citeproc_parse::number::is_numeric(s)),
                Cond::CustomCondition(attr, val) if attr.as_ref() == "is-multiple" => checker
                    .get_custom_variable(val.as_ref())
                    .map_or(false, |s| citeproc_parse::number::is_multiple(s)),

                // CSL-M and forward-compatible custom conditions not yet modeled on Reference/Cite:
                // evaluate conservatively as false rather than panicking or vacuously matching.
                Cond::ContainerMultiple(expected) => !*expected,
                Cond::HasSubunit(expected) => !*expected,
                Cond::SubJurisdiction(_)
                | Cond::CiteForm(_)
                | Cond::CustomLocator(_)
                | Cond::CustomPosition(_)
                | Cond::CustomIsPlural(_)
                | Cond::CustomCondition(_, _) => false,
            })
        })
        .chain(type_match.into_iter())
        .chain(country_match.into_iter())
        .chain(jurisdiction_match.into_iter());

    run_matcher(&mut iter_all, &cond_set.match_type)
}

use csl::Features;
use csl::LocatorType;
use csl::{Context, NameVariable};

pub struct UselessCondChecker;
impl CondChecker for UselessCondChecker {
    fn has_variable(&self, _var: AnyVariable) -> bool {
        false
    }
    fn is_numeric(&self, _var: AnyVariable) -> bool {
        false
    }
    fn is_disambiguate(&self, _: u32) -> bool {
        false
    }
    fn csl_type(&self) -> CslType {
        CslType::Book
    }
    fn locator_type(&self) -> Option<LocatorType> {
        None
    }
    fn get_date(&self, _dvar: DateVariable) -> Option<&DateOrRange> {
        None
    }
    fn position(&self) -> Option<Position> {
        None
    }
    fn features(&self) -> &csl::version::Features {
        static NO_FEATURES: std::sync::OnceLock<Features> = std::sync::OnceLock::new();
        NO_FEATURES.get_or_init(Features::new)
    }
}

/// Conditional checker wrapper around `&CiteContext` that matches `citeproc-js`
/// (`attributes.js:394-432`) for `<if variable="citation-label">`: only an explicit
/// `citation-label` field on the item tests true (not the on-demand trigraph fallback).
pub(crate) struct CiteCondChecker<'a, 'c, O: OutputFormat, I: OutputFormat>(
    pub(crate) &'a CiteContext<'c, O, I>,
);

impl<'a, 'c, O: OutputFormat, I: OutputFormat> CondChecker for CiteCondChecker<'a, 'c, O, I> {
    fn has_variable(&self, var: AnyVariable) -> bool {
        if var == AnyVariable::Ordinary(csl::Variable::CitationLabel) {
            return self
                .0
                .reference
                .ordinary
                .get(&csl::Variable::CitationLabel)
                .map_or(false, |s| !s.is_empty());
        }
        self.0.has_variable(var)
    }
    fn is_numeric(&self, var: AnyVariable) -> bool {
        self.0.is_numeric(var)
    }
    fn is_multiple(&self, var: AnyVariable) -> bool {
        self.0.is_multiple(var)
    }
    fn is_plural(&self, var: NameVariable) -> bool {
        self.0.is_plural(var)
    }
    fn context_matches(&self, ctx: Context) -> bool {
        self.0.context_matches(ctx)
    }
    fn matches_jurisdiction(&self, j: &str) -> bool {
        self.0.matches_jurisdiction(j)
    }
    fn matches_country(&self, c: &str) -> bool {
        self.0.matches_country(c)
    }
    fn matches_court_class(&self, cc: &str) -> bool {
        self.0.matches_court_class(cc)
    }
    fn matches_locale(&self, loc: &str) -> bool {
        self.0.matches_locale(loc)
    }
    fn matches_number_cond(&self, n: &str) -> bool {
        self.0.matches_number_cond(n)
    }
    fn matches_page_cond(&self, p: &str) -> bool {
        self.0.matches_page_cond(p)
    }
    fn is_disambiguate(&self, current_count: u32) -> bool {
        // Convention for `IrState::disamb_count` during `DisambPass::Conditionals`:
        // `0` = unlimited, `1` = budget exhausted, `1 + k` = `k` activations remaining.
        current_count != 1 && self.0.is_disambiguate(current_count)
    }
    fn csl_type(&self) -> CslType {
        self.0.csl_type()
    }
    fn custom_type(&self) -> Option<&str> {
        self.0.custom_type()
    }
    fn get_custom_variable(&self, name: &str) -> Option<&str> {
        self.0.get_custom_variable(name)
    }
    fn locator_type(&self) -> Option<LocatorType> {
        self.0.locator_type()
    }
    fn get_date(&self, dvar: DateVariable) -> Option<&DateOrRange> {
        self.0.get_date(dvar)
    }
    fn position(&self) -> Option<Position> {
        self.0.position()
    }
    fn features(&self) -> &Features {
        self.0.features()
    }
    fn fast_cond_state(&self) -> Option<([u64; 4], u64)> {
        let (mut vars, type_bit) = self.0.fast_cond_state()?;
        let (w, m) = AnyVariable::Ordinary(csl::Variable::CitationLabel).bit_index();
        if (vars[w] & m) != 0
            && self
                .0
                .reference
                .ordinary
                .get(&csl::Variable::CitationLabel)
                .map_or(true, |s| s.is_empty())
        {
            vars[w] &= !m;
        }
        Some((vars, type_bit))
    }
}

/// Owning variant of [`CiteCondChecker`] for walkers whose `StyleWalker::get_checker`
/// returns a reference.
pub(crate) struct OwnedCiteCondChecker<'c, O: OutputFormat, I: OutputFormat>(
    pub(crate) CiteContext<'c, O, I>,
);

impl<'c, O: OutputFormat, I: OutputFormat> CondChecker for OwnedCiteCondChecker<'c, O, I> {
    fn has_variable(&self, var: AnyVariable) -> bool {
        CiteCondChecker(&self.0).has_variable(var)
    }
    fn is_numeric(&self, var: AnyVariable) -> bool {
        self.0.is_numeric(var)
    }
    fn is_multiple(&self, var: AnyVariable) -> bool {
        self.0.is_multiple(var)
    }
    fn is_plural(&self, var: NameVariable) -> bool {
        self.0.is_plural(var)
    }
    fn context_matches(&self, ctx: Context) -> bool {
        self.0.context_matches(ctx)
    }
    fn matches_jurisdiction(&self, j: &str) -> bool {
        self.0.matches_jurisdiction(j)
    }
    fn matches_country(&self, c: &str) -> bool {
        self.0.matches_country(c)
    }
    fn matches_court_class(&self, cc: &str) -> bool {
        self.0.matches_court_class(cc)
    }
    fn matches_locale(&self, loc: &str) -> bool {
        self.0.matches_locale(loc)
    }
    fn matches_number_cond(&self, n: &str) -> bool {
        self.0.matches_number_cond(n)
    }
    fn matches_page_cond(&self, p: &str) -> bool {
        self.0.matches_page_cond(p)
    }
    fn is_disambiguate(&self, current_count: u32) -> bool {
        self.0.is_disambiguate(current_count)
    }
    fn csl_type(&self) -> CslType {
        self.0.csl_type()
    }
    fn custom_type(&self) -> Option<&str> {
        self.0.custom_type()
    }
    fn get_custom_variable(&self, name: &str) -> Option<&str> {
        self.0.get_custom_variable(name)
    }
    fn locator_type(&self) -> Option<LocatorType> {
        self.0.locator_type()
    }
    fn get_date(&self, dvar: DateVariable) -> Option<&DateOrRange> {
        self.0.get_date(dvar)
    }
    fn position(&self) -> Option<Position> {
        self.0.position()
    }
    fn features(&self) -> &Features {
        self.0.features()
    }
    fn fast_cond_state(&self) -> Option<([u64; 4], u64)> {
        CiteCondChecker(&self.0).fast_cond_state()
    }
}

pub trait CondChecker {
    /// Note this will be subtly different from `RenderContext::get_ordinary().is_some()`
    fn has_variable(&self, var: AnyVariable) -> bool;
    fn is_numeric(&self, var: AnyVariable) -> bool;
    fn is_multiple(&self, _var: AnyVariable) -> bool {
        false
    }
    fn is_plural(&self, _var: NameVariable) -> bool {
        false
    }
    fn context_matches(&self, _ctx: Context) -> bool {
        false
    }
    fn matches_jurisdiction(&self, _j: &str) -> bool {
        false
    }
    fn matches_country(&self, _c: &str) -> bool {
        false
    }
    fn matches_court_class(&self, _cc: &str) -> bool {
        false
    }
    fn matches_locale(&self, _loc: &str) -> bool {
        false
    }
    fn matches_number_cond(&self, _n: &str) -> bool {
        false
    }
    fn matches_page_cond(&self, _p: &str) -> bool {
        false
    }
    /// Count is for references only, so IRs can slowly increase the disamb count and incrementally
    /// enable disambiguate="true" (not technically part of the spec, but seems worthwhile); see
    /// disambiguate_IncrementalExtraText.txt
    fn is_disambiguate(&self, current_count: u32) -> bool;
    fn csl_type(&self) -> CslType;
    fn custom_type(&self) -> Option<&str> {
        None
    }
    fn get_custom_variable(&self, _name: &str) -> Option<&str> {
        None
    }
    fn locator_type(&self) -> Option<LocatorType>;
    fn get_date(&self, dvar: DateVariable) -> Option<&DateOrRange>;
    fn position(&self) -> Option<Position>;
    fn features(&self) -> &Features;
    fn fast_cond_state(&self) -> Option<([u64; 4], u64)> {
        None
    }
    fn has_year_only(&self, dvar: DateVariable) -> bool {
        self.get_date(dvar)
            .map(|dor| match dor {
                DateOrRange::Single(d) => d.month == 0 && d.day == 0,
                DateOrRange::Range(d1, d2) => {
                    d1.month == 0 && d1.day == 0 && d2.month == 0 && d2.day == 0
                }
                _ => false,
            })
            .unwrap_or(false)
    }
    fn has_month_or_season(&self, dvar: DateVariable) -> bool {
        self.get_date(dvar)
            .map(|dor| match dor {
                DateOrRange::Single(d) => d.month != 0,
                DateOrRange::Range(d1, d2) => {
                    // XXX: is OR the right operator here?
                    d1.month != 0 || d2.month != 0
                }
                _ => false,
            })
            .unwrap_or(false)
    }
    fn has_day(&self, dvar: DateVariable) -> bool {
        self.get_date(dvar)
            .map(|dor| match dor {
                DateOrRange::Single(d) => d.day != 0,
                DateOrRange::Range(d1, d2) => {
                    // XXX: is OR the right operator here?
                    d1.day != 0 || d2.day != 0
                }
                _ => false,
            })
            .unwrap_or(false)
    }
    /// This comes from CSL-JSON { circa: true }
    fn is_uncertain_date(&self, dvar: DateVariable) -> bool {
        self.get_date(dvar)
            .map_or(false, |dor| dor.is_uncertain_date())
    }
}

#[cfg(test)]
mod phase3_choose_and_locale_tests {
    use crate::prelude::*;
    use crate::test::MockProcessor;
    use citeproc_db::{ClusterId, ClusterNumber};
    use citeproc_io::{Cite, Reference};
    use csl::{Atom, CslType, Lang, Variable};
    use std::sync::Arc;

    #[test]
    fn textcase_locale_unicode_turkish_and_invalid_language() {
        let mut db = MockProcessor::new();
        let mut r1 = Reference::empty("ITEM-1".into(), CslType::Book);
        r1.ordinary.insert(Variable::Title, "ia and ıb EN".into());
        let mut r2 = Reference::empty("ITEM-2".into(), CslType::Book);
        r2.ordinary.insert(Variable::Title, "ia and ıb EN".into());
        r2.language = Some(Lang::parse("en").unwrap());
        let mut r3 = Reference::empty("ITEM-3".into(), CslType::Book);
        r3.ordinary.insert(Variable::Title, "ic and ıd TR".into());
        r3.language = Some(Lang::parse("tr").unwrap());
        let mut r4 = Reference::empty("ITEM-4".into(), CslType::Book);
        r4.ordinary.insert(
            Variable::Title,
            "bad language code that passes in node.js".into(),
        );
        r4.language = Some(Lang::klingon());

        db.insert_references(vec![r1, r2, r3, r4]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="note" default-locale="en" version="1.0">
              <citation>
                <layout delimiter=" | ">
                  <text variable="title" text-case="uppercase"/>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::Note(citeproc_db::IntraNote::Single(1)),
            vec![
                Cite::basic("ITEM-1"),
                Cite::basic("ITEM-2"),
                Cite::basic("ITEM-3"),
                Cite::basic("ITEM-4"),
            ],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        let out = db.built_cluster(ClusterId::new(1));
        assert_eq!(
            out.as_str(),
            "IA AND IB EN | IA AND IB EN | İC AND ID TR | BAD LANGUAGE CODE THAT PASSES IN NODE.JS"
        );
    }

    #[test]
    fn custom_type_and_custom_variable_in_choose_render_and_sort() {
        let mut db = MockProcessor::new();
        let mut r1 = Reference::empty("r1".into(), CslType::Document);
        r1.custom_type = Some(Atom::from("preprint-custom"));
        r1.custom.insert(Atom::from("custom-rank"), "20".into());

        let mut r2 = Reference::empty("r2".into(), CslType::Document);
        r2.custom_type = Some(Atom::from("preprint-custom"));
        r2.custom.insert(Atom::from("custom-rank"), "3".into());

        db.insert_references(vec![r1, r2]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout delimiter="; ">
                  <choose>
                    <if type="document">
                      <text value="WRONG-DOC"/>
                    </if>
                    <else-if type="preprint-custom" variable="custom-rank" is-numeric="custom-rank">
                      <text variable="custom-rank" prefix="rank="/>
                    </else-if>
                  </choose>
                </layout>
              </citation>
              <bibliography>
                <sort>
                  <key variable="custom-rank"/>
                </sort>
                <layout>
                  <text variable="custom-rank"/>
                </layout>
              </bibliography>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("r1"), Cite::basic("r2")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        let out = db.built_cluster(ClusterId::new(1));
        assert_eq!(out.as_str(), "rank=20; rank=3");
        let sorted = db.sorted_refs();
        let ids: Vec<&str> = sorted.0.iter().map(|a| a.as_ref()).collect();
        assert_eq!(ids, vec!["r2", "r1"]);
    }

    #[test]
    fn multi_type_condition_without_match_any_matches_any_type() {
        // Reproduces BUG #2 from accident-analysis-and-prevention.csl & acta-paediatrica.csl:
        // `<else-if type="post post-weblog webpage">` omits `match="any"` (defaults to `match="all"`).
        let mut db = MockProcessor::new();
        let mut web = Reference::empty("w1".into(), CslType::Webpage);
        web.ordinary
            .insert(Variable::Title, "Guidance on data sharing".into());
        web.ordinary
            .insert(Variable::URL, "https://example.org/guidance".into());

        let mut book = Reference::empty("b1".into(), CslType::Book);
        book.ordinary.insert(Variable::Title, "Some Book".into());
        book.ordinary
            .insert(Variable::URL, "https://example.org/book".into());

        db.insert_references(vec![web, book]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout delimiter=" | ">
                  <choose>
                    <if type="post post-weblog webpage">
                      <group delimiter=" ">
                        <text value="URL"/>
                        <text variable="URL"/>
                      </group>
                    </if>
                    <else-if type="book chapter" variable="URL">
                      <text value="BOOK-URL"/>
                    </else-if>
                  </choose>
                  <choose>
                    <if type="post webpage" match="none">
                      <text value=" [not-web]"/>
                    </if>
                  </choose>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("w1"), Cite::basic("b1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        let out = db.built_cluster(ClusterId::new(1));
        assert_eq!(
            out.as_str(),
            "URL <a href=\"https://example.org/guidance\">https://example.org/guidance</a> | BOOK-URL [not-web]"
        );
    }

    #[test]
    fn nested_choose_inside_delimited_group_inherits_delimiter() {
        // Reproduces BUG #5a from apa-fr-provost.csl (`legal_case` container-title macro):
        // `<group delimiter=" " prefix=", "><choose><if ...><choose><else>...</else></choose></if></choose></group>`
        let mut db = MockProcessor::new();
        let mut case = Reference::empty("c1".into(), CslType::LegalCase);
        case.ordinary
            .insert(Variable::Title, "Smith v Jones".into());
        case.ordinary
            .insert(Variable::ContainerTitle, "Law Reports".into());
        case.number.insert(
            csl::NumberVariable::Volume,
            citeproc_io::NumberLike::Str("1".into()),
        );
        case.number.insert(
            csl::NumberVariable::Page,
            citeproc_io::NumberLike::Str("45".into()),
        );
        db.insert_references(vec![case]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout>
                  <text variable="title"/>
                </layout>
              </citation>
              <bibliography>
                <layout suffix=".">
                  <text variable="title"/>
                  <group delimiter=" " prefix=", ">
                    <choose>
                      <if variable="container-title">
                        <choose>
                          <if type="legislation"/>
                          <else>
                            <text variable="volume"/>
                            <text variable="container-title"/>
                            <group delimiter=" ">
                              <text term="section" form="symbol"/>
                              <text variable="section"/>
                            </group>
                            <text variable="page"/>
                          </else>
                        </choose>
                      </if>
                    </choose>
                  </group>
                </layout>
              </bibliography>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("c1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        let bib = db.get_bibliography_map();
        let entry = bib.get(&Atom::from("c1")).unwrap();
        assert_eq!(entry.as_str(), "Smith v Jones, 1 Law Reports 45.");
    }

    #[test]
    fn macro_text_case_title_affix_scope_and_strip_periods_and_page_quotes() {
        let mut db = MockProcessor::new();
        let mut r1 = Reference::empty("r1".into(), CslType::Book);
        r1.ordinary
            .insert(Variable::Title, "a tale of two cities".into());
        r1.ordinary
            .insert(Variable::ContainerTitle, "J. Med. Sci.".into());
        r1.number.insert(
            csl::NumberVariable::Page,
            citeproc_io::NumberLike::Str("p. 12".into()),
        );

        let mut r2 = Reference::empty("r2".into(), CslType::Book);
        r2.ordinary
            .insert(Variable::Title, "istanbul izmir".into());
        r2.language = Some(Lang::parse("tr").unwrap());

        db.insert_references(vec![r1, r2]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <macro name="title-m">
                <text variable="title"/>
              </macro>
              <macro name="abbrev-m">
                <text variable="container-title"/>
              </macro>
              <citation>
                <layout delimiter=" | ">
                  <text variable="title" prefix="see " text-case="title"/>
                  <text macro="abbrev-m" prefix=" / " strip-periods="true"/>
                  <text variable="page" prefix=" / " quotes="true" strip-periods="true"/>
                  <text variable="title" prefix=" / " text-case="uppercase"/>
                  <text macro="title-m" prefix=" / " text-case="uppercase"/>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("r1"), Cite::basic("r2")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        let out = db.built_cluster(ClusterId::new(1));
        assert_eq!(
            out.as_str(),
            "see A Tale of Two Cities / J Med Sci / \u{201C}p 12\u{201D} / A TALE OF TWO CITIES / a tale of two cities | see istanbul izmir / İSTANBUL İZMİR / istanbul izmir"
        );
    }

    #[test]
    fn disabled_condition_date_parts_not_vacuously_true_and_multi_jurisdiction() {
        let mut db = MockProcessor::new();
        let mut r1 = Reference::empty("r1".into(), CslType::LegalCase);
        r1.ordinary.insert(Variable::Title, "Case One".into());
        r1.ordinary.insert(Variable::Jurisdiction, "gb".into());
        db.insert_references(vec![r1]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout>
                  <choose>
                    <if jurisdiction="us gb">
                      <text value="JURIS-OK"/>
                    </if>
                    <else>
                      <text value="JURIS-FAIL"/>
                    </else>
                  </choose>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("r1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(db.built_cluster(ClusterId::new(1)).as_str(), "JURIS-OK");

        // Direct CondSet check: disabled `condition_date_parts` must evaluate to false, not vacuously true
        let mut conds = csl::FnvHashSet::default();
        conds.insert(csl::Cond::HasYearOnly(csl::DateVariable::Issued));
        let cond_set = csl::CondSet::new(csl::Match::All, conds);
        assert!(!super::eval_condset(
            &cond_set,
            &super::UselessCondChecker,
            0
        ));
    }

    #[test]
    fn locator_condition_is_false_without_a_locator_matching_citeproc_js() {
        // Reproduces the `new-harts-rules-*`, `oxford-journals-scimed-*` and
        // `the-journal-of-ecclesiastical-history` bibliographies. citeproc-js 1.4.63 output:
        //   legislation: `Data Protection Act 2018, <i>UK Public General Acts</i>, vol. 2.`
        //   legal_case:  `Smith v Jones, <i>Law Reports</i>, 1.45.`
        // `locator="column page"` / `locator="page"` never match when there is no locator
        // (`CSL.Attributes["@locator"]`, citeproc_commonjs.js:15901), so `label-volume` renders
        // for the statute and the volume and page of the case join through `variable="page"`.
        let mut db = MockProcessor::new();
        let mut stat = Reference::empty("stat1".into(), CslType::Legislation);
        stat.ordinary
            .insert(Variable::Title, "Data Protection Act 2018".into());
        stat.ordinary
            .insert(Variable::ContainerTitle, "UK Public General Acts".into());
        stat.number.insert(
            csl::NumberVariable::Volume,
            citeproc_io::NumberLike::Str("2".into()),
        );
        let mut case = Reference::empty("case1".into(), CslType::LegalCase);
        case.ordinary.insert(Variable::Title, "Smith v Jones".into());
        case.ordinary
            .insert(Variable::ContainerTitle, "Law Reports".into());
        case.number.insert(
            csl::NumberVariable::Volume,
            citeproc_io::NumberLike::Str("1".into()),
        );
        case.number.insert(
            csl::NumberVariable::Page,
            citeproc_io::NumberLike::Str("45".into()),
        );
        db.insert_references(vec![stat, case]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout><text variable="title"/></layout>
              </citation>
              <bibliography>
                <layout suffix=".">
                  <group delimiter=", ">
                    <text variable="title"/>
                    <group delimiter=", ">
                      <text variable="container-title" font-style="italic"/>
                      <choose>
                        <if locator="column page" match="any"/>
                        <else-if variable="page"/>
                        <else>
                          <group delimiter=" ">
                            <label variable="volume" form="short"/>
                            <text variable="volume"/>
                          </group>
                        </else>
                      </choose>
                    </group>
                    <group delimiter=".">
                      <choose>
                        <if is-numeric="volume" locator="page">
                          <text variable="volume"/>
                          <text variable="locator"/>
                        </if>
                        <else-if is-numeric="volume" variable="page">
                          <text variable="volume"/>
                          <text variable="page"/>
                        </else-if>
                      </choose>
                    </group>
                  </group>
                </layout>
              </bibliography>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("stat1"), Cite::basic("case1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        let bib = db.get_bibliography_map();
        assert_eq!(
            bib.get(&Atom::from("stat1")).unwrap().as_str(),
            "Data Protection Act 2018, <i>UK Public General Acts</i>, vol. 2."
        );
        assert_eq!(
            bib.get(&Atom::from("case1")).unwrap().as_str(),
            "Smith v Jones, <i>Law Reports</i>, 1.45."
        );
    }

    #[test]
    fn citation_label_variable_condition_only_matches_explicit_field() {
        // Reproduces `instituto-universitario-militar`: `<if variable="citation-label">`
        // must evaluate false when `citation-label` is absent on the item (do not treat
        // the on-demand trigraph generator as a present variable in conditionals).
        let mut db = MockProcessor::new();
        let mut r1 = Reference::empty("r1".into(), CslType::Book);
        r1.ordinary.insert(Variable::Title, "No Explicit Label".into());
        let mut r2 = Reference::empty("r2".into(), CslType::Book);
        r2.ordinary.insert(Variable::Title, "Has Explicit Label".into());
        r2.ordinary.insert(Variable::CitationLabel, "WHO20".into());
        db.insert_references(vec![r1, r2]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout delimiter=" | ">
                  <choose>
                    <if variable="citation-label">
                      <text variable="citation-label" prefix="[" suffix="]"/>
                    </if>
                    <else>
                      <text variable="title"/>
                    </else>
                  </choose>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("r1"), Cite::basic("r2")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "No Explicit Label | [WHO20]"
        );
    }
}

