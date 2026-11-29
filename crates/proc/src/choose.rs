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
                    let gv = arena.get(sub_node).unwrap().get().1;
                    let cond = arena.new_node((
                        IR::ConditionalDisamb(ConditionalDisambIR {
                            choose: self.clone(),
                            done: false,
                        }),
                        gv, // TODO: should this be unresolved?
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
        if let Some(els) = eval_ifthen_ref(head, ctx, &mut state.disamb_count).0 {
            return ref_sequence(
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
        }
        for branch in rest {
            if let Some(els) = eval_ifthen_ref(branch, ctx, &mut state.disamb_count).0 {
                return ref_sequence(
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
            }
        }
        ref_sequence(
            db,
            state,
            ctx,
            &last.0,
            false,
            Some(stack),
            Some(&|| RefIrSeq {
                should_inherit_delim: true,
                ..Default::default()
            }),
        )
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
    let (matched, disambiguate) = eval_conditions(conditions, ctx, /* phony, not used */ 0);
    let content = if matched {
        Some(sequence(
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
        ))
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
    let disambiguate = conditions.iter().any(|c| {
        c.conds.contains(&Cond::Disambiguate(true)) || c.conds.contains(&Cond::Disambiguate(false))
    });

    (run_matcher(&mut tests, match_type), disambiguate)
}

fn eval_condset<'c, Ck>(cond_set: &'c CondSet, checker: &Ck, current_count: u32) -> bool
where
    Ck: CondChecker,
{
    let features = checker.features();

    let mut iter_all = cond_set.conds.iter().filter_map(|cond| {
        Some(match cond {
            Cond::Variable(var) => checker.has_variable(*var),
            Cond::IsNumeric(var) => checker.is_numeric(*var),
            Cond::Disambiguate(d) => *d == checker.is_disambiguate(current_count),
            Cond::Type(typ) => checker.custom_type().is_none() && checker.csl_type() == *typ,
            // None in a bibliography
            Cond::Position(pos) => checker.position().map_or(false, |p| p.matches(*pos)),
            Cond::Locator(typ) => checker.locator_type() == Some(*typ),
            Cond::IsUncertainDate(dvar) => checker.is_uncertain_date(*dvar),

            Cond::HasYearOnly(_) | Cond::HasMonthOrSeason(_) | Cond::HasDay(_)
                if !features.condition_date_parts =>
            {
                return None;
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
            Cond::Jurisdiction(j) => checker.matches_jurisdiction(j),
            Cond::Country(c) => checker.matches_country(c),
            Cond::CourtClass(cc) => checker.matches_court_class(cc),
            Cond::Locale(loc) => checker.matches_locale(loc),
            Cond::Number(n) => checker.matches_number_cond(n),
            Cond::Page(p) => checker.matches_page_cond(p),

            Cond::CustomType(t) => checker
                .custom_type()
                .map_or(false, |ct| ct.eq_ignore_ascii_case(t.as_ref())),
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
    });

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
        lazy_static::lazy_static! {
            static ref NO_FEATURES: Features = {
                Features::new()
            };
        };
        &*NO_FEATURES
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
}
