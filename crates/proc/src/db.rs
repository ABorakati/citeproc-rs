// This Source Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2019 Corporation for Digital Scholarship

use csl::FnvHashMap;
use std::sync::Arc;

use crate::cluster;
use crate::disamb::names::NameDisambPass;
use crate::disamb::{
    CachedNfa, Dfa, DirectNfaKey, DisambName, DisambNameData, EdgeData, FirstEdgeIndex,
    FreeCondSets, StyleDirectDeps,
};
use crate::prelude::*;
use crate::sort::BibNumber;
use crate::{CiteContext, DisambPass, IrState, Proc, IR};
use citeproc_db::{CiteData, ClusterData, ClusterId, ClusterNumber};
#[cfg(test)]
use citeproc_db::IntraNote;
use citeproc_io::output::{markup::Markup, OutputFormat};
use citeproc_io::{Cite, Name, Reference};
use csl::GivenNameDisambiguationRule as GNDR;
use csl::{Atom, Bibliography, Position, SortKey};
use smallvec::SmallVec;

pub trait ImplementationDetails: Send + Sync {
    fn get_formatter(&self) -> Markup;
    fn lookup_cluster_id(&self, symbol: ClusterId) -> Option<SmartString>;
}

/// The bibliography as rendered for output: each entry's text, and its offset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedBibliography {
    pub entries: Arc<FnvHashMap<Atom, Arc<MarkupOutput>>>,
    pub offsets: Arc<FnvHashMap<Atom, usize>>,
    pub trailing: Arc<FnvHashMap<Atom, usize>>,
}

pub trait IrDatabase:
    CiteDatabase + LocaleDatabase + StyleDatabase + ImplementationDetails + Send + Sync
{
    fn ref_dfa(&self, key: Atom) -> Option<Arc<Dfa>>;
    fn all_ref_dfas(&self) -> Arc<FnvHashMap<Atom, Arc<Dfa>>>;
    fn ref_first_edges_of(&self, key: Atom) -> crate::disamb::FirstEdges;
    /// For every disambiguation participant, what a cite's first edge must be for its DFA to
    /// accept the cite. Matching a cite against every reference (`is_unambiguous`,
    /// `refs_accepting_cite`) skips the references that fail this test, which is most of them, so
    /// a document of N references no longer runs N full matches per cite.
    fn ref_first_edges(&self) -> Arc<FirstEdgeIndex>;
    /// Per-first-edge candidate list wrapper over [`ref_first_edges`]. Bucket invalidation isolates
    /// author edits to only the affected surname buckets instead of invalidating all N cites.
    fn ref_candidates_for_first_edge(&self, first: Option<EdgeData>) -> Arc<Vec<Atom>>;
    /// Whether any participant's DFA exceeded its budget (asked once per cite otherwise).
    fn any_ref_dfa_exceeded(&self) -> bool;

    /// Precomputed quote localization tables for `default_locale`.
    fn default_localized_quotes(&self) -> citeproc_io::output::LocalizedQuotes;
    /// Precomputed effective locale atom when a reference does not override `language`.
    fn default_effective_locale(&self) -> Option<Atom>;

    /// Static summary of dynamic citation-context dependencies and whether any
    /// `disambiguate="true"`/`"false"` condition exists in `<citation>` or `<bibliography>`.
    fn style_direct_deps(&self) -> (StyleDirectDeps, bool);
    fn style_has_disambiguate_cond(&self) -> bool;
    fn style_uses_explicit_year_suffix(&self) -> bool;

    /// Memoized single-context fallback NFA for references whose full-style DFA exceeded budget.
    fn direct_ref_nfa(&self, key: DirectNfaKey) -> Option<Arc<CachedNfa>>;

    /// Memoized name block of a reference rendered in a citation context that uses the style's
    /// own citation name settings (see `make_identical_name_formatter`).
    fn identical_name_formatter(&self, key: DirectNfaKey, index: u32) -> Option<Arc<RefNameIR>>;
    /// Memoized name variants of one interned name (`NameVariantMatcher::from_disamb_name`).
    fn name_variant_matcher(&self, id: DisambName) -> Arc<NameVariantMatcher>;

    // Cache the most expensive thing, dfa.accepts_data() on the same edge streams over and over
    fn edge_stream_matches_ref(&self, edges: Vec<EdgeData>, ref_id: Atom) -> bool;

    // If these don't run any additional disambiguation, they just clone the
    // previous ir's Arc.
    fn ir_gen0(&self, key: CiteId) -> Arc<IrGen>;
    fn ir_gen2_add_given_name(&self, key: CiteId) -> Arc<IrGen>;
    fn ir_gen2_matching_refs(&self, id: CiteId) -> Arc<Vec<Atom>>;
    fn year_suffixes(&self) -> Arc<FnvHashMap<Atom, u32>>;
    /// Per-reference ambiguity key `(rendered_text, name_block_counts)` used by
    /// [`disamb_group_flagged`], memoized so incremental edits and parallel pre-warming avoid
    /// recomputing unchanged references.
    fn ambiguity_key_for(&self, ref_id: Atom) -> Option<Arc<(SmartString, String)>>;
    /// True when at least two references participate in disambiguation. Prevents
    /// adding/removing a reference in an already-populated document from invalidating every cite.
    fn has_multiple_disamb_participants(&self) -> bool;
    /// References that `citeproc-js` registers with `disambig.disambiguate` set, because a group
    /// of items sharing an ambiguity key reached `disExtraText`. See [`disamb_group_flagged`].
    fn disamb_group_flagged(&self) -> Arc<csl::FnvHashSet<Atom>>;
    /// Per-reference wrapper over [`disamb_group_flagged`] so adding/editing one colliding ref
    /// does not invalidate `ir_fully_disambiguated` for unaffected references.
    fn ref_is_disamb_group_flagged(&self, ref_id: Atom) -> bool;
    /// Map from each cited `ref_id` to its first `CiteId` in document order (single O(N) pass).
    fn first_cite_by_ref(&self) -> Arc<FnvHashMap<Atom, CiteId>>;
    /// Per-reference first `CiteId` wrapper so edits to other refs remain isolated.
    fn first_cite_for_ref(&self, ref_id: Atom) -> Option<CiteId>;
    /// Whether the reference's first cite (or bibliography ghost cite) triggered
    /// `disambiguate="true"`. Keeps `bib_item_gen0` cached when unchanged.
    fn ref_used_disambiguate_true(&self, ref_id: Atom) -> bool;
    fn year_suffix_for(&self, ref_id: Atom) -> Option<u32>;
    fn ir_fully_disambiguated(&self, key: CiteId) -> Arc<IrGen>;
    fn built_cluster(&self, key: ClusterId) -> Arc<MarkupOutput>;

    /// render the `<intext>` element on demand
    fn intext(&self, key: CiteId) -> Option<Arc<IrGen>>;

    fn bib_item_gen0(&self, ref_id: Atom) -> Option<Arc<IrGen>>;
    /// Memoized per-reference formatted bibliography entry `(output, offset, trailing_spaces)`
    /// for styles without `subsequent-author-substitute`, enabling O(1) incremental updates.
    fn bib_item_rendered(&self, ref_id: Atom) -> Option<(Arc<MarkupOutput>, usize, usize)>;
    /// Memoized per-reference formatted bibliography entry for styles with
    /// `subsequent-author-substitute`, keyed by `(ref_id, prev_ref_id)`. Falls back to
    /// `bib_item_rendered(ref_id)` without cloning `IrGen` when SAS does not match.
    fn bib_item_rendered_sas(
        &self,
        ref_id: Atom,
        prev_ref_id: Option<Atom>,
    ) -> Option<(Arc<MarkupOutput>, usize, usize)>;
    /// Per-reference bibliography number (derived from `sorted_refs`) so adding/removing a
    /// reference only invalidates bibliography entries whose number actually changed.
    fn ref_bib_number_for(&self, ref_id: Atom) -> Option<u32>;
    /// True if `<bibliography>` layout (or any macro reachable from it) reads `citation-number`.
    fn style_bib_uses_citation_number(&self) -> bool;
    /// True if `<citation>` layout (or any macro reachable from it) reads `citation-number`.
    fn style_cite_uses_citation_number(&self) -> bool;
    fn bib_item(&self, ref_id: Atom) -> Arc<MarkupOutput>;
    fn get_bibliography_map(&self) -> Arc<FnvHashMap<Atom, Arc<MarkupOutput>>>;
    /// The offset (the length of the left margin, as `citeproc-js` counts it) of each entry in
    /// [`IrDatabase::get_bibliography_map`].
    fn get_bibliography_offsets(&self) -> Arc<FnvHashMap<Atom, usize>>;
    /// The number of spaces each entry in [`IrDatabase::get_bibliography_map`] ends with in
    /// plain text (`citeproc-js`'s text output ends a style's final space after the last
    /// display div).
    fn get_bibliography_trailing(&self) -> Arc<FnvHashMap<Atom, usize>>;
    fn bibliography_rendered(&self) -> RenderedBibliography;

    fn branch_runs(&self) -> Arc<FreeCondSets>;

    /// Deduplicated `(NameVariable, Name)` configurations reachable from `<citation>`,
    /// computed with macro memoization so large styles with deep macro DAGs do not blow up.
    fn unique_name_configurations(&self) -> Arc<Vec<(csl::NameVariable, csl::Name)>>;

    /// Per-reference extracted person names for global name disambiguation. Keeps
    /// non-author edits (e.g. title/page/DOI) from invalidating `all_person_names` or
    /// `disambiguated_person_names`.
    fn ref_person_names(&self, ref_id: Atom) -> Arc<Vec<DisambNameData>>;

    /// For all refs, for all name configurations, for each name, produce one DisambNameData.
    fn all_person_names(&self) -> Arc<Vec<DisambNameData>>;

    /// Per-`(NameEl, PersonName, primary)` rendered disambiguation variants, memoized so editing
    /// one author or adding one reference reuses N-1 cached name renderings in O(1).
    fn rendered_name_variants(
        &self,
        el: csl::Name,
        person: citeproc_io::PersonName,
        primary: bool,
    ) -> Arc<SmallVec<[EdgeData; 3]>>;

    /// Compact global name disambiguation table keyed by `(NameEl, PersonName, primary)`.
    fn global_name_disamb_passes(&self) -> Arc<crate::disamb::names::GlobalNameDisamb>;

    /// The *Data indexed here are ratcheted as far as was required to do global name
    /// disambiguation.
    fn disambiguated_person_names(&self) -> Arc<FnvHashMap<DisambName, NameDisambPass>>;

    /// Per-name lookup wrapper over [`global_name_disamb_passes`] so editing one author only
    /// invalidates cites/bib entries whose own global disambiguation pass actually changed.
    fn disambiguated_person_name(&self, data: &DisambNameData) -> Option<NameDisambPass>;

    /// The DisambNameData here correspond to "global identity" -- so each DisambName points to
    /// exactly one Ref/NameEl/Variable/PersonName. Even if there are two identical NameEls
    /// rendering the same name, that's fine, because they would each have the same global
    /// disambiguation done.
    ///
    /// After global disambiguation, any modifications to DisambNameData are stored within the IR.
    fn disamb_name(&self, e: &DisambNameData) -> DisambName;
    fn lookup_disamb_name(&self, id: DisambName) -> DisambNameData;

    // Sorting

    // Includes intra-cluster sorting
    fn clusters_cites_sorted(&self) -> Arc<Vec<ClusterData>>;

    fn cluster_data_sorted(&self, id: ClusterId) -> Option<ClusterData>;

    /// Masks changes in note number
    fn cluster_cites_sorted(&self, id: ClusterId) -> Option<Arc<Vec<CiteId>>>;

    /// Cite positions are mixed in with sorting. You cannot tell the positions of cites within a
    /// cluster until the sorting macros are called. So any cite sorting macros have to be given a
    /// stable, arbitrary/unspecified default position. We'll use Position::First.
    fn cite_positions(&self) -> Arc<FnvHashMap<CiteId, (Position, Option<u32>)>>;

    /// The first element is a [`Position`]; first, ibid, subsequent, etc
    ///
    /// The second is the 'First Reference Note Number' -- the number of the footnote containing the first cite
    /// referring to this cite's reference. This is None for a [`Position::First`].
    fn cite_position(&self, key: CiteId) -> (Position, Option<u32>);

    /// First-cited footnote number(s) per reference ID (may contain >1 entry after a
    /// non-monotonic chapter note reset), used to prevent `EdgeData::Frnn` from falsely
    /// colliding references first cited in distinct notes (matching `citeproc-js`
    /// `api_cite.js:972-980`).
    fn ref_first_note_numbers(&self) -> Arc<FnvHashMap<Atom, SmallVec<[u32; 2]>>>;

    /// Per-nameset `citeproc-js` givenname expansion levels (`0 | 1 | 2`) computed from
    /// subsequent-position `by-cite` citation disambiguation, mirrored onto first-position
    /// citations and bibliography entries (matching `citeproc-js` `api_cite.js:962-965, 1568-1579`).
    fn citation_givenname_levels(&self, ref_id: Atom) -> Arc<Vec<(csl::NameVariable, Vec<u8>)>>;

    /// Per-nameset `citeproc-js` `disambig.names[pos]` counts computed from citation
    /// `disambiguate-add-names` expansion, mirrored onto bibliography entries whose
    /// `<bibliography>` enables `et-al` (matching `citeproc-js` `api_cite.js:1561-1567`,
    /// `util_names_constraints.js:55-76`).
    fn citation_add_names_counts(&self, ref_id: Atom) -> Arc<Vec<(csl::NameVariable, Option<usize>)>>;

    fn bib_sort_key(&self, ref_id: Atom) -> Option<Arc<crate::sort::Demoting>>;
    fn style_bib_sort_uses_citation_number(&self) -> bool;
    fn style_cite_sort_uses_citation_number(&self) -> bool;

    fn sorted_refs(&self) -> Arc<(Vec<Atom>, FnvHashMap<Atom, BibNumber>)>;
    fn bibliography_no_sort(&self) -> bool;
    fn set_bibliography_no_sort(&mut self, val: bool);

    /// `citeproc-js` `setSuppressTrailingPunctuation`: when set, citation clusters are built
    /// without the `<citation><layout suffix>` (`CSL.getCitationCluster`, citeproc_commonjs.js
    /// 8045-8053 and 8238).
    fn suppress_trailing_punctuation(&self) -> bool;
    fn set_suppress_trailing_punctuation(&mut self, val: bool);

    fn bib_number(&self, id: CiteId) -> Option<BibNumber>;
}

pub fn safe_default(db: &mut dyn IrDatabase) {
    db.set_bibliography_no_sort(false);
    db.set_suppress_trailing_punctuation(false);
}

pub(crate) fn unique_name_configurations(
    db: &dyn IrDatabase,
) -> Arc<Vec<(csl::NameVariable, csl::Name)>> {
    use csl::{Element, Name as NameEl, NameVariable, Style, TextElement, TextSource};
    use csl::FnvHashSet;

    fn collect(
        style: &Style,
        ctx_name: &NameEl,
        inherited: &NameEl,
        el: &Element,
        visited_macros: &mut FnvHashSet<(SmartString, NameEl)>,
        seen: &mut FnvHashSet<(NameVariable, NameEl)>,
        out: &mut Vec<(NameVariable, NameEl)>,
    ) {
        match el {
            Element::Names(n) => {
                // Match `NamesInheritance::override_with` (`lib.rs:168`): if `<names>` supplies
                // its own `<name>` child, merge from root `ctx_name`; otherwise inherit from the
                // enclosing `<names>` (or `ctx_name` at top level).
                let effective = match &n.name {
                    Some(name) => ctx_name.merge(name),
                    None => inherited.clone(),
                };
                for &var in &n.variables {
                    if seen.insert((var, effective.clone())) {
                        out.push((var, effective.clone()));
                    }
                }
                if let Some(subs) = &n.substitute {
                    for e in &subs.0 {
                        collect(style, ctx_name, &effective, e, visited_macros, seen, out);
                    }
                }
            }
            Element::Group(g) => {
                for e in &g.elements {
                    collect(style, ctx_name, inherited, e, visited_macros, seen, out);
                }
            }
            Element::Choose(c) => {
                let csl::style::Choose(ref iff, ref elseifs, ref elsee) = **c;
                for e in &iff.1 {
                    collect(style, ctx_name, inherited, e, visited_macros, seen, out);
                }
                for elseif in elseifs {
                    for e in &elseif.1 {
                        collect(style, ctx_name, inherited, e, visited_macros, seen, out);
                    }
                }
                for e in &elsee.0 {
                    collect(style, ctx_name, inherited, e, visited_macros, seen, out);
                }
            }
            Element::Text(TextElement {
                source: TextSource::Macro(m),
                ..
            }) => {
                if !visited_macros.insert((m.clone(), inherited.clone())) {
                    return;
                }
                if let Some(mac) = style.macros.get(m) {
                    for e in mac {
                        collect(style, ctx_name, inherited, e, visited_macros, seen, out);
                    }
                }
            }
            _ => {}
        }
    }

    let style = db.style();
    let ctx_name = style.name_citation();
    let mut visited_macros = FnvHashSet::default();
    let mut seen = FnvHashSet::default();
    let mut out = Vec::new();
    for el in &style.citation.layout.elements {
        collect(
            &style,
            &ctx_name,
            &ctx_name,
            el,
            &mut visited_macros,
            &mut seen,
            &mut out,
        );
    }
    // Also collect `<names>` configurations reachable from `<bibliography>` so global
    // givenname disambiguation rules (`all-names*`, `primary-name*`) apply to bibliography
    // `<name>` elements whose inherited options differ from `<citation>` (e.g. `offa`,
    // `austrian-legal`, `institut-francais-darcheologie-orientale-*`), matching `citeproc-js`.
    if let Some(bib) = style.bibliography.as_ref() {
        let bib_ctx_name = style.name_bibliography();
        let mut bib_visited_macros = FnvHashSet::default();
        for el in &bib.layout.elements {
            collect(
                &style,
                &bib_ctx_name,
                &bib_ctx_name,
                el,
                &mut bib_visited_macros,
                &mut seen,
                &mut out,
            );
        }
    }
    // Also collect sort-key `<names>` configurations (`name-as-sort-order="all"` plus any
    // `names-min`/`names-use-first`/`names-use-last` overrides from `<key macro="..."/>`)
    // so global givenname disambiguation (`primary-name*`, `all-names*`) applies during
    // citation and bibliography macro sorting, matching `citeproc-js` (`util_names_disambig.js`).
    let mut collect_sort_configs = |sort_opt: Option<&csl::Sort>, base_ctx_name: &NameEl| {
        let Some(sort) = sort_opt else {
            return;
        };
        for key in &sort.keys {
            let csl::SortSource::Macro(ref macro_name) = key.sort_source else {
                continue;
            };
            let sort_override = NameEl {
                et_al_min: key.names_min,
                et_al_subsequent_min: key.names_min,
                et_al_use_first: key.names_use_first,
                et_al_subsequent_use_first: key.names_use_first,
                et_al_use_last: key.names_use_last,
                name_as_sort_order: Some(csl::NameAsSortOrder::All),
                ..Default::default()
            };
            let mut key_visited = FnvHashSet::default();
            let mut key_seen = FnvHashSet::default();
            let mut key_out = Vec::new();
            if let Some(mac) = style.macros.get(macro_name) {
                for el in mac {
                    collect(
                        &style,
                        base_ctx_name,
                        base_ctx_name,
                        el,
                        &mut key_visited,
                        &mut key_seen,
                        &mut key_out,
                    );
                }
            }
            for (var, name_el) in key_out {
                let merged = name_el.merge(&sort_override);
                if seen.insert((var, merged.clone())) {
                    out.push((var, merged));
                }
            }
        }
    };
    collect_sort_configs(style.citation.sort.as_ref(), &ctx_name);
    if let Some(bib) = style.bibliography.as_ref() {
        let bib_ctx_name = style.name_bibliography();
        collect_sort_configs(bib.sort.as_ref(), &bib_ctx_name);
    }
    Arc::new(out)
}

pub(crate) fn ref_person_names(db: &dyn IrDatabase, ref_id: Atom) -> Arc<Vec<DisambNameData>> {
    let style = db.style();
    let rule = style.citation.givenname_disambiguation_rule;
    let name_configurations = db.unique_name_configurations();
    let primary_only =
        rule == GNDR::PrimaryName || rule == GNDR::PrimaryNameWithInitials;
    let mut collector = Vec::new();
    if let Some(refr) = db.reference(ref_id.clone()) {
        for (var, el) in name_configurations.iter() {
            if let Some(names) = refr.name.get(var) {
                let mut seen_one = false;
                // fullstyles_APA.txt
                let all_same_family_name = primary_only
                    && el.form == Some(csl::NameForm::Short)
                    && crate::disamb::names::all_same_family_name(names);
                for name in names {
                    let primary = !seen_one;
                    if primary_only && !primary {
                        break;
                    }
                    if let Name::Person(val) = name {
                        collector.push(DisambNameData {
                            ref_id: ref_id.clone(),
                            var: *var,
                            el: el.clone(),
                            value: val.clone(),
                            primary,
                            all_same_family_name,
                        });
                    }
                    seen_one = true;
                }
            }
        }
    }
    Arc::new(collector)
}

pub(crate) fn all_person_names(db: &dyn IrDatabase) -> Arc<Vec<DisambNameData>> {
    let refs = db.disamb_participants();
    let mut collector = Vec::with_capacity(refs.len() * 2);
    for ref_id in refs.iter() {
        let per_ref = db.ref_person_names(ref_id.clone());
        collector.extend(per_ref.iter().cloned());
    }
    Arc::new(collector)
}

pub(crate) fn has_multiple_disamb_participants(db: &dyn IrDatabase) -> bool {
    db.disamb_participants().len() > 1
}

pub(crate) fn ref_is_disamb_group_flagged(db: &dyn IrDatabase, ref_id: Atom) -> bool {
    db.disamb_group_flagged().contains(&ref_id)
}

use crate::disamb::{compute_style_direct_deps, create_dfa, create_direct_ref_nfa};

pub(crate) fn style_direct_deps(db: &dyn IrDatabase) -> (StyleDirectDeps, bool) {
    compute_style_direct_deps(&db.style())
}

pub(crate) fn style_has_disambiguate_cond(db: &dyn IrDatabase) -> bool {
    db.style_direct_deps().1
}

pub(crate) fn style_uses_explicit_year_suffix(db: &dyn IrDatabase) -> bool {
    crate::helpers::style_uses_explicit_year_suffix(&db.style())
}

pub(crate) fn direct_ref_nfa(db: &dyn IrDatabase, key: DirectNfaKey) -> Option<Arc<CachedNfa>> {
    db.reference(key.ref_id.clone())
        .map(|refr| Arc::new(create_direct_ref_nfa(db, &refr, &key)))
}

pub(crate) fn default_localized_quotes(
    db: &dyn IrDatabase,
) -> citeproc_io::output::LocalizedQuotes {
    citeproc_io::output::LocalizedQuotes::from_locale(&db.default_locale())
}

pub(crate) fn default_effective_locale(db: &dyn IrDatabase) -> Option<Atom> {
    let style = db.style();
    let locale = db.default_locale();
    style
        .default_locale
        .as_ref()
        .or_else(|| locale.lang.as_ref())
        .map(|l| Atom::from(l.to_string()))
}

pub(crate) fn effective_locale_for(db: &dyn IrDatabase, refr: &Reference) -> Option<Atom> {
    if let Some(ref lang) = refr.language {
        Some(Atom::from(lang.to_string()))
    } else {
        db.default_effective_locale()
    }
}

pub(crate) fn ref_dfa(db: &dyn IrDatabase, key: Atom) -> Option<Arc<Dfa>> {
    if let Some(refr) = db.reference(key) {
        Some(Arc::new(create_dfa::<Markup>(db, &refr)))
    } else {
        None
    }
}

/// In a large library of an ibid style most references end up needing their DFA, which the pruned
/// runs behind the first edges would be computed twice for, so take the edges from the DFA there.
/// In a small one few references can clash, and `is_unambiguous` then never asks for their DFAs.
/// Either way gives the same output: the edges only choose which DFAs to try.
const EAGER_DFA_PARTICIPANTS: usize = 32;

pub(crate) fn ref_first_edges_of(db: &dyn IrDatabase, key: Atom) -> crate::disamb::FirstEdges {
    if db.disamb_participants().len() >= EAGER_DFA_PARTICIPANTS && db.style_direct_deps().0.has_ibid
    {
        return db
            .ref_dfa(key)
            .map_or_else(Default::default, |d| d.first_edges());
    }
    db.reference(key)
        .map_or_else(Default::default, |r| crate::disamb::compute_ref_first_edges(db, &r))
}

pub(crate) fn ref_first_edges(db: &dyn IrDatabase) -> Arc<FirstEdgeIndex> {
    let entries = db
        .disamb_participants()
        .iter()
        .map(|key| (key.clone(), db.ref_first_edges_of(key.clone())))
        .collect::<Vec<_>>();
    Arc::new(FirstEdgeIndex::build(entries))
}

pub(crate) fn ref_candidates_for_first_edge(
    db: &dyn IrDatabase,
    first: Option<EdgeData>,
) -> Arc<Vec<Atom>> {
    let first_edges = db.ref_first_edges();
    Arc::new(
        first_edges
            .candidates(first.as_ref())
            .into_iter()
            .cloned()
            .collect(),
    )
}

pub(crate) fn any_ref_dfa_exceeded(db: &dyn IrDatabase) -> bool {
    db.disamb_participants()
        .iter()
        .any(|k| db.ref_dfa(k.clone()).map_or(false, |d| d.exceeded_budget))
}

pub(crate) fn all_ref_dfas(db: &dyn IrDatabase) -> Arc<FnvHashMap<Atom, Arc<Dfa>>> {
    let map = db
        .disamb_participants()
        .iter()
        .filter_map(|key| db.ref_dfa(key.clone()).map(|v| (key.clone(), v)))
        .collect();
    Arc::new(map)
}

pub(crate) fn branch_runs(db: &dyn IrDatabase) -> Arc<FreeCondSets> {
    use crate::disamb::get_free_conds;
    Arc::new(get_free_conds(db))
}

pub(crate) fn year_suffix_for(db: &dyn IrDatabase, ref_id: Atom) -> Option<u32> {
    let ys = db.year_suffixes();
    ys.get(&ref_id).cloned()
}

/// This deviates from citeproc-js in one important way.
///
/// Since there are no 'groups of ambiguous cites', it is not quite simple
/// to have separate numbering for different such 'groups'.
///
/// .             'Doe 2007,  Doe 2007,  Smith 2008,  Smith 2008'
/// should become 'Doe 2007a, Doe 2007b, Smith 2008a, Smith 2008b'
///
/// The best way to do this is:
///
/// 1. Store the set of 'refs_accepting_cite'
/// 2. Find the distinct transitive closures of the `A.refs intersects B.refs` relation
///    a. Groups = {}
///    b. For each cite A with more than its own, find, if any, a Group whose total refs intersects A.refs
///    c. If found G, add A to that group, and G.total_refs = G.total_refs UNION A.refs
pub(crate) fn year_suffixes(db: &dyn IrDatabase) -> Arc<FnvHashMap<Atom, u32>> {
    let style = db.style();
    if !style.citation.disambiguate_add_year_suffix {
        return Arc::new(FnvHashMap::default());
    }

    // Disjoint-Set Union (Union-Find) for O(N * alpha(N)) transitive closure of ambiguity groups.
    let mut id_to_idx: FnvHashMap<Atom, usize> = FnvHashMap::default();
    let mut idx_to_id: Vec<Atom> = Vec::new();
    let mut parent: Vec<usize> = Vec::new();

    let intern = |id: &Atom,
                  id_to_idx: &mut FnvHashMap<Atom, usize>,
                  idx_to_id: &mut Vec<Atom>,
                  parent: &mut Vec<usize>|
     -> usize {
        if let Some(&i) = id_to_idx.get(id) {
            i
        } else {
            let i = idx_to_id.len();
            idx_to_id.push(id.clone());
            parent.push(i);
            id_to_idx.insert(id.clone(), i);
            i
        }
    };

    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }

    fn union(parent: &mut [usize], a: usize, b: usize) {
        let ra = find(parent, a);
        let rb = find(parent, b);
        if ra != rb {
            parent[rb] = ra;
        }
    }

    let sorted_refs = db.sorted_refs();
    let (refs, bib_numbers) = &*sorted_refs;
    let mut any_ambig = false;
    for id in refs.iter() {
        let cite = db.ghost_cite(id.clone());
        let cite_id = db.cite(CiteData::BibliographyGhost { cite });
        let matching = db.ir_gen2_matching_refs(cite_id);
        if matching.len() > 1 {
            any_ambig = true;
            let root = intern(id, &mut id_to_idx, &mut idx_to_id, &mut parent);
            for other in matching.iter() {
                let o = intern(other, &mut id_to_idx, &mut idx_to_id, &mut parent);
                union(&mut parent, root, o);
            }
        }
    }

    if !any_ambig {
        return Arc::new(FnvHashMap::default());
    }

    let mut groups: FnvHashMap<usize, Vec<Atom>> = FnvHashMap::default();
    for i in 0..idx_to_id.len() {
        let r = find(&mut parent, i);
        groups.entry(r).or_default().push(idx_to_id[i].clone());
    }

    let mut suffixes = FnvHashMap::default();
    for mut vec in groups.into_values() {
        if vec.len() <= 1 {
            continue;
        }
        vec.sort_by_key(|ref_id| ref_bib_number(bib_numbers, ref_id));
        let mut i = 1; // "a" = 1
        for ref_id in &vec {
            if !suffixes.contains_key(ref_id) {
                suffixes.insert(ref_id.clone(), i);
                i += 1;
            }
        }
    }
    Arc::new(suffixes)
}

/// The `citeproc-js` ambiguity key of a reference (`CSL.getAmbiguousCite`, JS:7862-7935, called
/// from `CSL.Registry.prototype.doinserts`, JS:23151): the cite rendered in the subsequent,
/// near-note position with no disambiguation and no first-reference-note-number (JS:7894-7903
/// adds it only for scan renders of by-cite styles), as a string. Also returns the number of
/// names of every `<names>` block evaluated (`CSL.getMaxVals`, JS:12991-13007), which
/// `CSL.Disambiguation.prototype.initVars` (JS:24345-24432) sorts a group by.
pub(crate) fn ambiguity_key_for(
    db: &dyn IrDatabase,
    ref_id: Atom,
) -> Option<Arc<(SmartString, String)>> {
    let style = db.style();
    let locale = db.default_locale();
    let fmt = db.get_formatter();
    let refr = db.reference(ref_id.clone())?;
    let cite = db.ghost_cite(ref_id);
    let ghost_id = db.cite(CiteData::BibliographyGhost { cite: cite.clone() });
    let bib_number = if db.style_cite_uses_citation_number() {
        db.bib_number(ghost_id).map(|x| x.get())
    } else {
        None
    };
    let (names_delimiter, name_el) = db.name_info_citation();
    let uses_explicit_ys = db.style_uses_explicit_year_suffix();
    let ctx = CiteContext {
        reference: &refr,
        format: fmt.clone(),
        cite_id: Some(ghost_id),
        cite: &cite,
        position: (Position::NearNote, None),
        disamb_pass: None,
        style: &style,
        locale: &locale,
        bib_number,
        in_bibliography: false,
        names_delimiter,
        name_citation: name_el,
        sort_key: None,
        year_suffix: None,
        uses_explicit_year_suffix: Some(uses_explicit_ys),
        quotes: db.default_localized_quotes(),
        effective_locale: effective_locale_for(db, &refr),
        is_english: crate::cite_context::compute_is_english(&style, &refr),
        ref_var_masks: refr.present_var_masks(),
    };
    let mut state = IrState::new();
    let mut arena = IrArena::with_capacity(32);
    let root = style
        .citation
        .intermediate(db, &mut state, &ctx, &mut arena);
    let tree = IrTree::new(root, arena);
    let text = tree
        .tree_ref()
        .flatten(&fmt, None)
        .map(|built| fmt.output(built, false))
        .unwrap_or_default();
    let counts: Vec<String> = list_all_name_blocks(tree.tree_ref())
        .into_iter()
        .filter_map(|nid| match tree.arena.get(nid).map(|n| &n.get().0) {
            Some(IR::Name(nir)) => Some(nir.disamb_names.len().to_string()),
            _ => None,
        })
        .collect();
    Some(Arc::new((text, counts.join(","))))
}

/// The references `citeproc-js` registers with `disambig.disambiguate` set, which makes
/// `<if disambiguate="true">` render its branch for every cite of the item (JS:15817-15836).
///
/// `citeproc-js` does not disambiguate cite by cite. `CSL.Registry.prototype.setdisambigs`
/// (JS:23324-23346) runs `CSL.Disambiguation.prototype.run` (JS:23940-23956) once per group of
/// registry items that share an ambiguity key ([`ambiguity_key_with`]). A style that tests
/// `disambiguate="true"` in its subsequent branch renders nothing there for any item, so every
/// cited item lands in one group, and the whole group takes the `disambiguate="true"` branch as
/// soon as `disExtraText` (JS:24145-24204) runs on it:
///
/// - With a `disNames` mode (`CSL.Disambiguation.prototype.configModes`, JS:24448-24474),
///   `runDisambig` (JS:23956-23984) takes the first item of the group (sorted by number of names,
///   then id, JS:24380-24394). While it clashes with nobody, `disNames` resolves it alone (cases
///   [a] and [b], JS:24077-24096) and it keeps `disambiguate` unset. Once the first item clashes
///   with another one, names cannot help any more, the rest of the group moves on to
///   `disExtraText` (case [e], JS:24120-24146) and all of it is registered with `disambiguate`.
/// - Without one, the group is a single list: it is done at once only if it has two items that do
///   not clash (JS:24154), otherwise every item is registered with `disambiguate`.
///
/// With `disambiguate-add-year-suffix`, `disYears` consumes the list before `disExtraText` (the
/// default mode order, JS:24463-24470), so nothing is added here.
///
/// Not ported: every item of a run is registered with a clone of one shared `betterbase`
/// (JS:24475-24520), which each resolved `disNames` step extends (`captureStepToBase`,
/// JS:24523-24537) and whose `disambiguate` counter rises with every further `disExtraText`
/// pass. Members of the group therefore also end with the group's given-name levels and with a
/// `disambiguate` level above 1 when their list needed more passes.
pub(crate) fn disamb_group_flagged(db: &dyn IrDatabase) -> Arc<csl::FnvHashSet<Atom>> {
    let style = db.style();
    let mut flagged = csl::FnvHashSet::default();
    if !db.style_has_disambiguate_cond() || style.citation.disambiguate_add_year_suffix {
        return Arc::new(flagged);
    }
    let has_names_mode = style.citation.disambiguate_add_names
        || (style.citation.disambiguate_add_givenname
            && style.citation.givenname_disambiguation_rule == GNDR::ByCite);

    let mut group_idx: FnvHashMap<SmartString, usize> = FnvHashMap::default();
    let mut groups: Vec<Vec<(String, Atom)>> = Vec::new();
    for ref_id in db.disamb_participants().iter() {
        let Some(ak) = db.ambiguity_key_for(ref_id.clone()) else {
            continue;
        };
        let (ref key, ref names) = *ak;
        if let Some(&idx) = group_idx.get(key) {
            groups[idx].push((names.clone(), ref_id.clone()));
        } else {
            let idx = groups.len();
            group_idx.insert(key.clone(), idx);
            groups.push(vec![(names.clone(), ref_id.clone())]);
        }
    }

    let clashing = |a: &Atom| -> Arc<Vec<Atom>> {
        let cite = db.ghost_cite(a.clone());
        let ghost_id = db.cite(CiteData::BibliographyGhost { cite });
        db.ir_gen2_matching_refs(ghost_id)
    };
    for mut members in groups {
        if members.len() < 2 {
            continue;
        }
        members.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| (*a.1).cmp(&*b.1)));
        let flagged_from = if has_names_mode {
            (0..members.len() - 1).find(|&start| {
                let matching = clashing(&members[start].1);
                if matching.len() > 8 && members.len() - start > 8 {
                    let set: csl::FnvHashSet<&Atom> = matching.iter().collect();
                    members[start + 1..].iter().any(|(_, other)| set.contains(other))
                } else {
                    members[start + 1..]
                        .iter()
                        .any(|(_, other)| matching.contains(other))
                }
            })
        } else if members.len() > 2 || clashing(&members[0].1).contains(&members[1].1) {
            Some(0)
        } else {
            None
        };
        if let Some(from) = flagged_from {
            flagged.extend(members[from..].iter().map(|(_, id)| id.clone()));
        }
    }
    Arc::new(flagged)
}

// Not cached
fn ref_bib_number(bib_numbers: &FnvHashMap<Atom, BibNumber>, ref_id: &Atom) -> u32 {
    let ret = bib_numbers.get(ref_id).cloned();
    if let Some(ret) = ret {
        ret.get()
    } else {
        error!(
            "called ref_bib_number on a ref_id {} that is unknown/not in the bibliography",
            ref_id
        );
        // Let's not fail, just give it one after the rest.
        u32::MAX
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct IrGen {
    pub(crate) tree: IrTree<Markup>,
    pub(crate) state: IrState,
    pub(crate) used_disambiguate_true: bool,
    pub(crate) disambiguation_finished: bool,
}

use std::fmt;
impl fmt::Debug for IrGen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut dbg = f.debug_struct("IrGen");
        dbg.field("tree", &self.tree);
        dbg.field("state", &self.state);
        dbg.finish()
    }
}

impl IrGen {
    pub(crate) fn new(tree: IrTree<Markup>, state: IrState, disambiguation_finished: bool) -> Self {
        IrGen {
            tree,
            state,
            used_disambiguate_true: false,
            disambiguation_finished,
        }
    }
    pub(crate) fn tree(&self) -> &IrTree {
        &self.tree
    }
    pub(crate) fn tree_ref(&self) -> IrTreeRef<'_> {
        self.tree.tree_ref()
    }
    pub(crate) fn tree_mut(&mut self) -> &mut IrTree {
        &mut self.tree
    }
}

fn ref_not_found(db: &dyn IrDatabase, ref_id: &Atom, log: bool) -> Arc<IrGen> {
    if log {
        info!("citeproc-rs: reference {} not found", ref_id);
    }
    let mut arena = IrArena::new();
    let root = arena.new_node((
        IR::Rendered(Some(CiteEdgeData::Output(db.get_formatter().plain("???")))),
        GroupVars::Plain,
    ));
    Arc::new(IrGen::new(IrTree::new(root, arena), IrState::new(), true))
}

// IR gen0 depends on:
// style
// cite
// reference
// cite_position
//  -
// bib_number
//  - sorted_refs
macro_rules! preamble {
    ($style:ident, $locale:ident, $cite:ident, $refr:ident, $ctx:ident, $db:expr, $id:expr, $pass:expr) => {{
        $style = $db.style();
        $locale = $db.default_locale();
        // Avoid making bibliography ghosts all depend any positional / note num info
        let cite_stuff = match $db.lookup_cite($id) {
            CiteData::RealCite { cite, .. } => (cite, $db.cite_position($id)),
            // Subsequent because: disambiguate_BasedOnEtAlSubsequent.txt
            // The position being Some(1) is so the ghost entries don't emit nothing where every
            // normal reference would emit a first-reference-note-number. You'll never see this
            // value as output.
            CiteData::BibliographyGhost { cite, .. } => (cite, (Position::Subsequent, Some(1))),
        };
        $cite = cite_stuff.0;
        let position = cite_stuff.1;
        $refr = match $db.reference($cite.ref_id.clone()) {
            None => return ref_not_found($db, &$cite.ref_id, true),
            Some(r) => r,
        };
        let (names_delimiter, name_el) = $db.name_info_citation();
        $ctx = CiteContext {
            reference: &$refr,
            format: $db.get_formatter(),
            cite_id: Some($id),
            cite: &$cite,
            position,
            disamb_pass: $pass,
            style: &$style,
            locale: &$locale,
            bib_number: if $db.style_cite_uses_citation_number() {
                $db.bib_number($id).map(|x| x.get())
            } else {
                None
            },
            in_bibliography: false,
            names_delimiter,
            name_citation: name_el,
            sort_key: None,
            year_suffix: None,
            uses_explicit_year_suffix: Some($db.style_uses_explicit_year_suffix()),
            quotes: $db.default_localized_quotes(),
            effective_locale: effective_locale_for($db, &$refr),
            is_english: crate::cite_context::compute_is_english(&$style, &$refr),
            ref_var_masks: $refr.present_var_masks(),
        };
    }};
}


/// Checks whether `ref_id` could have produced `edges` at `cite_ctx` (or at
/// `Position::First`/`Position::Subsequent` for cross-position clashes when the style
/// distinguishes positions) using the canonicalized, memoized `direct_ref_nfa` query.
fn direct_ref_matches_cite(
    db: &dyn IrDatabase,
    ref_id: &Atom,
    cite_ctx: &CiteContext<'_, Markup>,
    edges: &[EdgeData],
) -> bool {
    let (deps, _) = db.style_direct_deps();
    let base_key = DirectNfaKey::from_cite_context(ref_id.clone(), cite_ctx);
    let canonical = deps.canonicalize_key(base_key.clone());
    if db
        .direct_ref_nfa(canonical.clone())
        .map_or(false, |nfa| nfa.accepts_data(edges))
    {
        return true;
    }
    if deps.pos_first_or_subsequent || deps.pos_any_fine {
        for alt_pos in [Position::First, Position::Subsequent] {
            if alt_pos == base_key.position {
                continue;
            }
            let mut alt_key = base_key.clone();
            alt_key.position = alt_pos;
            if alt_pos == Position::First {
                alt_key.has_frnn = false;
            }
            let alt_canonical = deps.canonicalize_key(alt_key);
            if alt_canonical != canonical
                && db
                    .direct_ref_nfa(alt_canonical)
                    .map_or(false, |nfa| nfa.accepts_data(edges))
            {
                return true;
            }
        }
    }
    false
}

/// Returns the effective `first-reference-note-number` for a cite during disambiguation
/// matching, so `EdgeData::Frnn` only collides references that share the same first-cited
/// note number (matching `citeproc-js` `api_cite.js:972-980`).
fn cite_frnn_for_disamb(
    db: &dyn IrDatabase,
    cite_id: Option<CiteId>,
    ctx: Option<&CiteContext<'_, Markup>>,
) -> Option<u32> {
    let id = cite_id.or_else(|| ctx.and_then(|c| c.cite_id))?;
    match db.lookup_cite(id) {
        CiteData::RealCite { .. } => ctx
            .map(|c| c.position.1)
            .unwrap_or_else(|| db.cite_position(id).1),
        CiteData::BibliographyGhost { cite } => db
            .ref_first_note_numbers()
            .get(&cite.ref_id)
            .and_then(|ns| ns.first().copied()),
    }
}

/// Checks whether reference `ref_id` could have produced `edges`.
/// Uses the cached bounded DFA in the fast path; when the DFA exceeded budget, falls back
/// cleanly to the cached single-context NFA against `cite_ctx`.
fn ref_matches_cite_edges(
    db: &dyn IrDatabase,
    ref_id: &Atom,
    edges: &[EdgeData],
    cite_id: Option<CiteId>,
    disamb_pass: Option<DisambPass>,
    cite_ctx: Option<&CiteContext<'_, Markup>>,
) -> bool {
    let Some(dfa) = db.ref_dfa(ref_id.clone()) else {
        return false;
    };
    if dfa.accepts_data(edges) {
        return true;
    }
    if dfa.exceeded_budget {
        if let Some(ctx) = cite_ctx {
            if direct_ref_matches_cite(db, ref_id, ctx, edges) {
                return true;
            }
        } else if let Some(id) = cite_id {
            let style = db.style();
            let locale = db.default_locale();
            let cite = id.lookup(db);
            if let Some(refr) = db.reference(cite.ref_id.clone()) {
                let position = match db.lookup_cite(id) {
                    CiteData::RealCite { .. } => db.cite_position(id),
                    CiteData::BibliographyGhost { .. } => (Position::Subsequent, Some(1)),
                };
                let (names_delimiter, name_el) = db.name_info_citation();
                let ctx = CiteContext {
                    reference: &refr,
                    format: db.get_formatter(),
                    cite_id: Some(id),
                    cite: &cite,
                    position,
                    disamb_pass,
                    style: &style,
                    locale: &locale,
                    bib_number: if db.style_cite_uses_citation_number() {
                        db.bib_number(id).map(|x| x.get())
                    } else {
                        None
                    },
                    in_bibliography: false,
                    names_delimiter,
                    name_citation: name_el,
                    sort_key: None,
                    year_suffix: None,
                    uses_explicit_year_suffix: Some(db.style_uses_explicit_year_suffix()),
                    quotes: db.default_localized_quotes(),
                    effective_locale: effective_locale_for(db, &refr),
                    is_english: crate::cite_context::compute_is_english(&style, &refr),
                    ref_var_masks: refr.present_var_masks(),
                };
                if direct_ref_matches_cite(db, ref_id, &ctx, edges) {
                    return true;
                }
            }
        }
    }
    false
}

/// Converts a cite IR tree into a disambiguation `EdgeData` stream, omitting
/// affixes and formatting tags on `IR::Seq` nodes whose children emit no edges
/// (such as `<text macro="title-short" prefix=", "/>` wrapping an unresolved
/// empty `<if disambiguate="true">` branch).
fn tree_to_edge_stream(tree: IrTreeRef<Markup>, fmt: &Markup) -> Vec<EdgeData> {
    fn append_node_edges(
        node: NodeId,
        arena: &IrArena<Markup>,
        edges: &mut Vec<EdgeData>,
        fmt: &Markup,
        formatting: Formatting,
        inherit_delim: Option<&str>,
    ) {
        let (me, gv) = match arena.get(node) {
            Some(x) => x.get(),
            None => return,
        };
        let tree = IrTreeRef { node, arena };
        match me {
            IR::Rendered(None) => {}
            IR::Rendered(Some(ed)) => edges.push(ed.to_edge_data(fmt, formatting)),
            IR::YearSuffix(_ys) => {
                if !tree.is_empty() {
                    edges.push(EdgeData::YearSuffix);
                }
            }
            IR::Name(_) | IR::NameCounter(_) | IR::Substitute => {
                for child in node.children(arena) {
                    append_node_edges(child, arena, edges, fmt, formatting, None);
                }
            }
            IR::ConditionalDisamb(_) => {
                for child in node.children(arena) {
                    append_node_edges(child, arena, edges, fmt, formatting, inherit_delim);
                }
            }
            IR::Seq(seq) => {
                if !gv.should_render_tree(seq.is_implicit_conditional()) {
                    return;
                }
                let mut children = node.children(arena).peekable();
                if children.peek().is_none() {
                    return;
                }
                let delimiter = inherit_delim
                    .filter(|_| seq.should_inherit_delim)
                    .or(seq.delimiter.as_opt_str());
                let sub_formatting = seq
                    .formatting
                    .map(|mine| formatting.override_with(mine))
                    .unwrap_or(formatting);

                let start_len = edges.len();
                if let Some(affixes) = seq.affixes.as_ref() {
                    if !affixes.prefix.is_empty() {
                        edges.push(EdgeData::Output(affixes.prefix.as_str().into()));
                    }
                }
                let tag_stack = if seq.formatting.is_some() || seq.display.is_some() {
                    let stack = fmt.tag_stack(seq.formatting.unwrap_or_default(), seq.display);
                    let mut open_tags = SmartString::new();
                    fmt.stack_preorder(&mut open_tags, &stack);
                    if !open_tags.is_empty() {
                        edges.push(EdgeData::Output(open_tags));
                    }
                    Some(stack)
                } else {
                    None
                };

                let body_start = edges.len();
                let mut seen = false;
                for child in children {
                    let delim_pos = edges.len();
                    let pushed_delim = if seen {
                        if let Some(delim) = delimiter {
                            edges.push(EdgeData::Output(fmt.output_in_context(
                                fmt.plain(delim),
                                sub_formatting,
                                None,
                            )));
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    let before_child = edges.len();
                    append_node_edges(child, arena, edges, fmt, sub_formatting, delimiter);
                    if edges.len() > before_child {
                        seen = true;
                    } else if pushed_delim {
                        edges.truncate(delim_pos);
                    }
                }
                if edges.len() == body_start {
                    edges.truncate(start_len);
                    return;
                }

                if let Some(stack) = tag_stack {
                    let mut close_tags = SmartString::new();
                    fmt.stack_postorder(&mut close_tags, &stack);
                    if !close_tags.is_empty() {
                        edges.push(EdgeData::Output(close_tags));
                    }
                }
                if let Some(affixes) = seq.affixes.as_ref() {
                    if !affixes.suffix.is_empty() {
                        edges.push(EdgeData::Output(affixes.suffix.as_str().into()));
                    }
                }
            }
        }
    }

    let mut edges = Vec::new();
    append_node_edges(tree.node, tree.arena, &mut edges, fmt, Formatting::default(), None);
    edges
}

/// Returns the first `EdgeData` that `tree_to_edge_stream(tree, fmt)` would emit without
/// allocating a `Vec<EdgeData>` or scanning subsequent nodes once the first active edge is known.
fn tree_first_edge(tree: IrTreeRef<Markup>, fmt: &Markup) -> Option<EdgeData> {
    enum Pending<'a> {
        None,
        Str(&'a str),
        Tag(SmartString),
    }

    fn find_first<'a>(
        node: NodeId,
        arena: &'a IrArena<Markup>,
        fmt: &Markup,
        formatting: Formatting,
        inherit_delim: Option<&str>,
        pending: &Pending<'a>,
    ) -> Option<EdgeData> {
        let (me, gv) = arena.get(node)?.get();
        let tree = IrTreeRef { node, arena };
        match me {
            IR::Rendered(None) => None,
            IR::Rendered(Some(ed)) => Some(match pending {
                Pending::None => ed.to_edge_data(fmt, formatting),
                Pending::Str(s) => EdgeData::Output((*s).into()),
                Pending::Tag(t) => EdgeData::Output(t.clone()),
            }),
            IR::YearSuffix(_) => {
                if !tree.is_empty() {
                    Some(match pending {
                        Pending::None => EdgeData::YearSuffix,
                        Pending::Str(s) => EdgeData::Output((*s).into()),
                        Pending::Tag(t) => EdgeData::Output(t.clone()),
                    })
                } else {
                    None
                }
            }
            IR::Name(_) | IR::NameCounter(_) | IR::Substitute => {
                for child in node.children(arena) {
                    if let Some(edge) = find_first(child, arena, fmt, formatting, None, pending) {
                        return Some(edge);
                    }
                }
                None
            }
            IR::ConditionalDisamb(_) => {
                for child in node.children(arena) {
                    if let Some(edge) =
                        find_first(child, arena, fmt, formatting, inherit_delim, pending)
                    {
                        return Some(edge);
                    }
                }
                None
            }
            IR::Seq(seq) => {
                if !gv.should_render_tree(seq.is_implicit_conditional()) {
                    return None;
                }
                let mut children = node.children(arena).peekable();
                if children.peek().is_none() {
                    return None;
                }
                let delimiter = inherit_delim
                    .filter(|_| seq.should_inherit_delim)
                    .or(seq.delimiter.as_opt_str());
                let sub_formatting = seq
                    .formatting
                    .map(|mine| formatting.override_with(mine))
                    .unwrap_or(formatting);

                let local_pending;
                let active_pending = if matches!(pending, Pending::None) {
                    if let Some(prefix) = seq
                        .affixes
                        .as_ref()
                        .map(|a| a.prefix.as_str())
                        .filter(|p| !p.is_empty())
                    {
                        local_pending = Pending::Str(prefix);
                        &local_pending
                    } else if seq.formatting.is_some() || seq.display.is_some() {
                        let stack =
                            fmt.tag_stack(seq.formatting.unwrap_or_default(), seq.display);
                        let mut open_tags = SmartString::new();
                        fmt.stack_preorder(&mut open_tags, &stack);
                        if !open_tags.is_empty() {
                            local_pending = Pending::Tag(open_tags);
                            &local_pending
                        } else {
                            pending
                        }
                    } else {
                        pending
                    }
                } else {
                    pending
                };

                for child in children {
                    if let Some(edge) =
                        find_first(child, arena, fmt, sub_formatting, delimiter, active_pending)
                    {
                        return Some(edge);
                    }
                }
                None
            }
        }
    }

    let first = find_first(
        tree.node,
        tree.arena,
        fmt,
        Formatting::default(),
        None,
        &Pending::None,
    );
    #[cfg(debug_assertions)]
    debug_assert_eq!(
        first,
        tree_to_edge_stream(tree, fmt).into_iter().next(),
        "tree_first_edge mismatch"
    );
    first
}

fn is_unambiguous(
    db: &dyn IrDatabase,
    tree: IrTreeRef,
    self_id: &Atom,
    cite_ctx: Option<&CiteContext<'_, Markup>>,
) -> bool {
    if !db.has_multiple_disamb_participants() {
        return true;
    }
    let fmt = db.get_formatter();
    let first = tree_first_edge(tree, &fmt);
    let candidates = db.ref_candidates_for_first_edge(first);
    if !candidates.iter().any(|k| k != self_id) {
        return true;
    }
    let edges = tree_to_edge_stream(tree, &fmt);
    let frnn_filter = if edges.contains(&EdgeData::Frnn) {
        cite_frnn_for_disamb(db, None, cite_ctx).map(|n| (n, db.ref_first_note_numbers()))
    } else {
        None
    };

    for k in candidates.iter() {
        if k == self_id {
            continue;
        }
        if let Some((frnn, ref first_notes)) = frnn_filter {
            if !first_notes.get(k).map_or(false, |ns| ns.contains(&frnn)) {
                continue;
            }
        }
        if ref_matches_cite_edges(
            db,
            k,
            &edges,
            cite_ctx.and_then(|c| c.cite_id),
            cite_ctx.and_then(|c| c.disamb_pass),
            cite_ctx,
        ) {
            return false;
        }
    }
    true
}

pub(crate) fn edge_stream_matches_ref(
    db: &dyn IrDatabase,
    edges: Vec<EdgeData>,
    ref_id: Atom,
) -> bool {
    if let Some(dfa) = db.ref_dfa(ref_id) {
        dfa.accepts_data(&edges)
    } else {
        false
    }
}

/// Returns the set of Reference IDs that could have produced a cite's IR
fn refs_accepting_cite(
    db: &dyn IrDatabase,
    tree: IrTreeRef,
    cite_id: Option<CiteId>,
    ref_id: &Atom,
    disamb_pass: Option<DisambPass>,
    cite_ctx: Option<&CiteContext<'_, Markup>>,
) -> Vec<Atom> {
    let fmt = db.get_formatter();
    let first = tree_first_edge(tree, &fmt);
    let candidates = db.ref_candidates_for_first_edge(first);
    if !candidates.iter().any(|k| k != ref_id) {
        return vec![ref_id.clone()];
    }
    let edges = tree_to_edge_stream(tree, &fmt);
    let frnn_filter = if edges.contains(&EdgeData::Frnn) {
        cite_frnn_for_disamb(db, cite_id, cite_ctx).map(|n| (n, db.ref_first_note_numbers()))
    } else {
        None
    };

    let has_other_candidate = candidates.iter().any(|k| {
        k != ref_id
            && frnn_filter
                .as_ref()
                .map_or(true, |(frnn, first_notes)| {
                    first_notes.get(k).map_or(false, |ns| ns.contains(frnn))
                })
    });
    if !has_other_candidate {
        return vec![ref_id.clone()];
    }

    let ret: Vec<Atom> = candidates
        .iter()
        .filter_map(|k| {
            if k != ref_id {
                if let Some((frnn, ref first_notes)) = frnn_filter {
                    if !first_notes.get(k).map_or(false, |ns| ns.contains(&frnn)) {
                        return None;
                    }
                }
            }
            let acc = ref_matches_cite_edges(db, k, &edges, cite_id, disamb_pass, cite_ctx);
            if log_enabled!(log::Level::Trace) && k != ref_id && acc {
                trace!(
                    "{:?}: matched other reference {} during pass {:?}",
                    cite_id,
                    k,
                    disamb_pass
                );
            }
            if acc {
                Some(k.clone())
            } else {
                None
            }
        })
        .collect();

    if !ret.contains(ref_id) {
        if let Some(dfa) = db.ref_dfa(ref_id.clone()) {
            error!(
                "{:?}: own reference {} did not match during pass {:?}:\n{}\n{:?}",
                cite_id,
                ref_id,
                disamb_pass,
                dfa.debug_graph(db),
                edges
            );
        }
    }
    ret
}

///
/// 1. We assume you only get clashes from the exact same name_el (even if it could be slightly
///    different but produce clashing results).
///
/// 2. We construct the specific RefContext that would have produced the <names/> that would have
///    made the Names NFA that accepted this cite's IR. This is the 'exact same name_el' referred
///    to in step 1. (This is technically redundant, but it's not possible to pull it back out of a
///    minimised DFA.) We know the structure of the NFA, so we can avoid constructing one by just
///    having a Vec<Edge> of options.
///
///    This step is done by `make_identical_name_formatter`.
///
/// 3. We can then use this narrowed-down matcher to test, locally, whether name expansions are narrowing
///    down the cite's ambiguity, without having to zip in and out or use a mutex.

fn make_identical_name_formatter<'a>(
    db: &dyn IrDatabase,
    ref_id: Atom,
    cite_ctx: &'a CiteContext<'a, Markup>,
    index: u32,
) -> Option<RefNameIR> {
    // The reference's IR only depends on the reference and on the citation-context fields in
    // `DirectNfaKey` (`RefContext::from_cite_context`), so the usual case (the citation's own
    // name settings) is memoized per reference, as citeproc-js keeps one name registry entry per
    // item (`CSL.Registry.prototype.namereg`) instead of re-rendering every ambiguous reference for
    // every cite. Without this, a group of `k` ambiguous references re-rendered each of them for
    // each of its `k` cites.
    let (names_delimiter, name_el) = db.name_info_citation();
    if cite_ctx.names_delimiter == names_delimiter
        && (Arc::ptr_eq(&cite_ctx.name_citation, &name_el) || *cite_ctx.name_citation == *name_el)
    {
        let (deps, _) = db.style_direct_deps();
        let key = deps.canonicalize_key(DirectNfaKey::from_cite_context(ref_id, cite_ctx));
        return db.identical_name_formatter(key, index).map(|nir| (*nir).clone());
    }
    let refr = db.reference(ref_id)?;
    let mut ref_ctx = RefContext::from_cite_context(&refr, cite_ctx);
    ref_ctx.skip_name_nfa = true;
    nth_name_block(db, &ref_ctx, index)
}

/// Memoized [`make_identical_name_formatter`] for citation contexts using the style's own
/// citation name settings: the same `RefContext` that `RefContext::from_cite_context` builds.
pub(crate) fn identical_name_formatter(
    db: &dyn IrDatabase,
    key: DirectNfaKey,
    index: u32,
) -> Option<Arc<RefNameIR>> {
    let refr = db.reference(key.ref_id.clone())?;
    let style = db.style();
    let locale = db.default_locale();
    let fmt = db.get_formatter();
    let (names_delimiter, name_el) = db.name_info_citation();
    let has_disamb_cond = db.style_has_disambiguate_cond();
    let mut ref_ctx = RefContext::from_parts_with_disamb_flag(
        &fmt,
        &style,
        &locale,
        &refr,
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
    ref_ctx.skip_name_nfa = true;
    ref_ctx.uses_explicit_year_suffix = Some(db.style_uses_explicit_year_suffix());
    nth_name_block(db, &ref_ctx, index).map(Arc::new)
}

pub(crate) fn name_variant_matcher(db: &dyn IrDatabase, id: DisambName) -> Arc<NameVariantMatcher> {
    Arc::new(NameVariantMatcher::from_disamb_name(db, id.lookup(db)))
}

fn nth_name_block(
    db: &dyn IrDatabase,
    ref_ctx: &RefContext<'_, Markup>,
    index: u32,
) -> Option<RefNameIR> {
    use crate::disamb::create_single_ref_ir;
    let ref_ir = create_single_ref_ir::<Markup>(db, ref_ctx);
    fn find_name_block<'a>(ref_ir: &'a RefIR, nth: &mut u32) -> Option<&'a RefNameIR> {
        match ref_ir {
            RefIR::Edge(_) => None,
            RefIR::Name(nir, ref _nfa) => {
                if *nth == 0 {
                    Some(nir)
                } else {
                    *nth = nth.saturating_sub(1);
                    None
                }
            }
            RefIR::Seq(seq) => {
                // assumes it's the first one that appears
                seq.contents
                    .iter()
                    .filter_map(|x| find_name_block(x, nth))
                    .nth(0)
            }
        }
    }
    trace!("searching for the nth {} name block", index);
    let mut nth = index;
    find_name_block(&ref_ir, &mut nth).cloned()
}

fn list_all_name_blocks(tree: IrTreeRef) -> Vec<NodeId> {
    fn list_all_name_blocks_inner(tree: IrTreeRef, vec: &mut Vec<NodeId>) {
        let me = match tree.get_node() {
            Some(x) => x.get(),
            None => return,
        };
        match me.0 {
            IR::NameCounter(_) | IR::YearSuffix(..) | IR::Rendered(_) => {}
            IR::Name(_) => {
                vec.push(tree.node);
            }
            IR::ConditionalDisamb(_) | IR::Seq(_) | IR::Substitute => {
                // assumes it's the first one that appears
                for child in tree.children() {
                    list_all_name_blocks_inner(child, vec);
                }
            }
        }
    }
    let mut vec = Vec::new();
    list_all_name_blocks_inner(tree, &mut vec);
    vec
}

fn list_all_cond_disambs(tree: IrTreeRef) -> Vec<NodeId> {
    fn list_all_cd_inner(tree: IrTreeRef, vec: &mut Vec<NodeId>) {
        let me = match tree.get_node() {
            Some(x) => x.get(),
            None => return,
        };
        match &me.0 {
            IR::NameCounter(_) | IR::YearSuffix(..) | IR::Rendered(_) | IR::Name(_) => {
                return;
            }
            IR::ConditionalDisamb(_c) => {
                vec.push(tree.node);
            }
            IR::Seq(_) | IR::Substitute => {}
        }
        tree.children()
            .for_each(|child| list_all_cd_inner(child, vec));
    }
    let mut vec = Vec::new();
    list_all_cd_inner(tree, &mut vec);
    vec
}

use crate::disamb::names::{DisambNameRatchet, NameIR, NameVariantMatcher, RefNameIR};

fn get_nir_mut(nid: NodeId, arena: &mut IrArena<Markup>) -> &mut NameIR<Markup> {
    arena.get_mut(nid).unwrap().get_mut().0.unwrap_name_ir_mut()
}
fn get_ys_mut(yid: NodeId, arena: &mut IrArena<Markup>) -> (&mut YearSuffix, &mut GroupVars) {
    let both = arena.get_mut(yid).unwrap().get_mut();
    (both.0.unwrap_year_suffix_mut(), &mut both.1)
}

fn disambiguate_add_names(
    db: &dyn IrDatabase,
    tree: &mut IrTree,
    ctx: &mut CiteContext<'_, Markup>,
    also_expand: bool,
) -> bool {
    ctx.disamb_pass = Some(DisambPass::AddNames);

    let name_refs = list_all_name_blocks(tree.tree_ref());
    if name_refs.is_empty() {
        return false;
    }

    let fmt = &db.get_formatter();
    // We're going to assume, for a bit of a boost, that you can't ever match a ref not in
    // initial_refs after adding names. We'll see how that holds up.
    let initial_refs = refs_accepting_cite(
        db,
        tree.tree_ref(),
        ctx.cite_id,
        &ctx.reference.id,
        ctx.disamb_pass,
        Some(ctx),
    );
    let mut best = initial_refs.len() as u16;

    debug!(
        "attempting to disambiguate {:?} ({}) with {:?}",
        ctx.cite_id, &ctx.reference.id, ctx.disamb_pass
    );

    for (n, nid) in name_refs.into_iter().enumerate() {
        if best <= 1 {
            return true;
        }
        if !get_nir_mut(nid, &mut tree.arena).can_add_names() {
            continue;
        }
        let mut dfas = Vec::with_capacity(best as usize);
        let mut any_exceeded = false;
        for k in &initial_refs {
            let dfa = db
                .ref_dfa(k.clone())
                .expect("disamb_participants should all exist");
            if dfa.exceeded_budget {
                any_exceeded = true;
            }
            dfas.push((k, dfa));
        }

        let total_ambiguity_number = |tree: IrTreeRef<Markup>, cite_ctx: &CiteContext<'_, Markup>| -> u16 {
            // unlock the nir briefly, so we can access it during tree_to_edge_stream
            let edges = tree_to_edge_stream(tree, fmt);
            let count = dfas
                .iter()
                .filter(|(k, dfa)| {
                    if dfa.accepts_data(&edges) {
                        true
                    } else if any_exceeded && dfa.exceeded_budget {
                        direct_ref_matches_cite(db, k, cite_ctx, &edges)
                    } else {
                        false
                    }
                })
                .count() as u16;
            if count == 0 {
                warn!("should not get to zero matching refs");
            }
            count
        };

        // So we can roll back to { bump = 0 }
        let nir = get_nir_mut(nid, &mut tree.arena);
        nir.achieved_count(best);

        let is_sort_key = ctx.sort_key.is_some();
        let label_after_name = nir
            .names_inheritance
            .label
            .as_ref()
            .map_or(false, |x| x.after_name);
        // Probably use an Atom for this buddy
        let built_label = nir.built_label.clone();

        let prebuilt_matchers = also_expand.then(|| {
            let nir_len = get_nir_mut(nid, &mut tree.arena).disamb_names.len();
            build_name_matchers(db, ctx, &initial_refs, n as u32, nir_len)
        });

        while best > 1 {
            let nir = get_nir_mut(nid, &mut tree.arena);
            nir.achieved_count(best);
            // TODO: reuse backing storage when doing this, with a scratch Vec<O::Build>.
            if let Some(built_names) = nir.add_name(db, ctx) {
                let seq = NameIR::rendered_ntbs_to_node(
                    built_names,
                    &mut tree.arena,
                    is_sort_key,
                    label_after_name,
                    built_label.as_ref(),
                );
                tree.replace_single_child(nid, seq);
            } else {
                break;
            }
            tree.recompute_group_vars();
            let mut new_count = total_ambiguity_number(tree.tree_ref(), ctx);
            // `by-cite`: showing one more name comes first; its given names (and those of the
            // names before it) are only raised if the cite is still ambiguous, one name at a
            // time, stopping at the first that tells the cite apart (`incrementDisambig`,
            // citeproc_commonjs.js:24273-24297).
            if let (Some(double_vec), true) = (prebuilt_matchers.as_ref(), new_count > 1) {
                let nir = get_nir_mut(nid, &mut tree.arena);
                let visible = nir
                    .visible_name_count(&ctx.format, ctx.position.0)
                    .min(nir.disamb_names.len());
                for person in 0..visible {
                    let nir = get_nir_mut(nid, &mut tree.arena);
                    let Some(expanded) =
                        expand_one_name_ir_with_matchers(db, ctx, double_vec, nir, Some(person))
                    else {
                        continue;
                    };
                    let seq = NameIR::rendered_ntbs_to_node(
                        expanded,
                        &mut tree.arena,
                        is_sort_key,
                        label_after_name,
                        built_label.as_ref(),
                    );
                    tree.replace_single_child(nid, seq);
                    tree.recompute_group_vars();
                    new_count = total_ambiguity_number(tree.tree_ref(), ctx);
                    if new_count <= 1 {
                        break;
                    }
                }
            }
            get_nir_mut(nid, &mut tree.arena).achieved_count(new_count);
            best = std::cmp::min(best, new_count);
        }
        // TODO: simply save the node id of the rolled-back nir, and restore it to position.
        if let Some(rolled_back) = get_nir_mut(nid, &mut tree.arena).rollback(db, ctx) {
            let new_seq = NameIR::rendered_ntbs_to_node(
                rolled_back,
                &mut tree.arena,
                is_sort_key,
                label_after_name,
                built_label.as_ref(),
            );
            tree.replace_single_child(nid, new_seq);
        }
        tree.recompute_group_vars();
        best = total_ambiguity_number(tree.tree_ref(), ctx);
    }
    best <= 1
}

fn build_name_matchers(
    db: &dyn IrDatabase,
    ctx: &CiteContext<'_, Markup>,
    refs_accepting: &[Atom],
    index: u32,
    cap_hint: usize,
) -> Vec<Vec<Arc<NameVariantMatcher>>> {
    let mut double_vec: Vec<Vec<Arc<NameVariantMatcher>>> = Vec::new();
    for r in refs_accepting {
        if let Some(rnir) = make_identical_name_formatter(db, r.clone(), ctx, index) {
            let len = rnir.disamb_name_ids.len();
            if len > double_vec.len() {
                double_vec.resize_with(len, || Vec::with_capacity(cap_hint));
            }
            for (n, id) in rnir.disamb_name_ids.into_iter().enumerate() {
                // This is ad-hoc RefIR, so we don't want it to have global disamb applied already.
                // disambiguage_AndreaEg2
                let matcher = db.name_variant_matcher(id);
                if let Some(slot) = double_vec.get_mut(n) {
                    slot.push(matcher);
                }
            }
        }
    }
    double_vec
}

fn expand_one_name_ir_with_matchers(
    db: &dyn IrDatabase,
    ctx: &CiteContext<'_, Markup>,
    double_vec: &[Vec<Arc<NameVariantMatcher>>],
    nir: &mut NameIR<Markup>,
    // Only expand the `n`-th person of the block (`by-cite` expands one name at a time).
    only_person: Option<usize>,
) -> Option<Vec<MarkupBuild>> {
    let style = db.style();
    let fmt = db.get_formatter();
    let nps = crate::names::name_part_space(&db.default_lang());
    use crate::disamb::names::MatchKey;

    let name_ambiguity_number =
        |edge: &EdgeData, _match_key: Option<&MatchKey>, slot: &[Arc<NameVariantMatcher>]| -> u32 {
            slot.iter()
                .filter(|matcher| matcher.accepts(edge, None))
                .count() as u32
        };

    let mut n = 0usize;
    let mut any_changed = false;
    for dnr in nir.disamb_names.iter_mut() {
        if let DisambNameRatchet::Person(ratchet) = dnr {
            let mut peek = ratchet.iter;
            if only_person.map_or(true, |o| o == n) && peek.next().is_some() {
                if let Some(ref slot) = double_vec.get(n) {
                    // First, get the initial count
                    /* TODO: store format stack */
                    let mut edge = ratchet.data.single_name_edge_with(
                        &style,
                        &fmt,
                        nps,
                        Formatting::default(),
                        false,
                    );
                    let key = ratchet.data.family_match_key();
                    let mut min = name_ambiguity_number(&edge, key.as_ref(), slot);
                    trace!("nan for {}-th ({:?}) initially {}", n, edge, min);
                    let mut stage_dn = ratchet.data.clone();
                    // Then, try to improve it
                    let mut iter = ratchet.iter;
                    while min > 1 {
                        if let Some(next) = iter.next() {
                            stage_dn.apply_upto_pass(next);
                            edge = stage_dn.single_name_edge_with(
                                &style,
                                &fmt,
                                nps,
                                Formatting::default(),
                                false,
                            );
                            let new_count = name_ambiguity_number(&edge, key.as_ref(), slot);
                            if new_count < min {
                                // save the improvement
                                min = new_count;
                                ratchet.data = stage_dn.clone();
                                ratchet.iter = iter;
                                any_changed = true;
                                // Track the exact `citeproc-js` `disambig_settings.givens` level
                                // (`util_names_disambig.js:82-87`, `util_names_render.js:718-757`):
                                // when `initialize-with` is present (even if `initialize="false"`),
                                // expanding `form="short"` -> `form="long"` stays at level 1.
                                ratchet.givenname_level = match next {
                                    NameDisambPass::Initial => ratchet.givenname_level,
                                    NameDisambPass::WithFormLongWithInitials => {
                                        ratchet.givenname_level.max(1)
                                    }
                                    NameDisambPass::WithFormLong => {
                                        if stage_dn.el.initialize_with.is_some() {
                                            ratchet.givenname_level.max(1)
                                        } else {
                                            2
                                        }
                                    }
                                    NameDisambPass::WithInitializeFalse => 2,
                                };
                            }
                            trace!("nan for {}-th ({:?}) got to {}", n, edge, min);
                        } else {
                            break;
                        }
                    }
                } else {
                    // We've gone past the end of the slots.
                    // None of the ambiguous references had this many names
                    // so it's impossible to improve disamb by expanding this one (though adding it would
                    // help. Since this name block was ambiguous, we know this name wasn't
                    // initially rendered.)
                }
            }
            n += 1;
        }
    }
    if !any_changed {
        return None;
    }
    // Not `ctx.disamb_pass`: during `disambiguate-add-names` that would make the render report
    // "nothing new" (`names_to_builds`' `max_recorded` check) whenever only given names changed.
    nir.intermediate_custom(&ctx.format, ctx.position.0, ctx.sort_key.is_some(), None, None)
}

fn disambiguate_add_givennames(
    db: &dyn IrDatabase,
    tree: &mut IrTree,
    ctx: &mut CiteContext<'_, Markup>,
    also_add: bool,
) -> bool {
    ctx.disamb_pass = Some(DisambPass::AddGivenName(
        ctx.style.citation.givenname_disambiguation_rule,
    ));
    let name_refs = list_all_name_blocks(tree.tree_ref());
    if name_refs.is_empty() {
        return false;
    }
    if !name_refs
        .iter()
        .any(|&nid| get_nir_mut(nid, &mut tree.arena).can_expand_givennames())
    {
        return false;
    }
    let _fmt = db.get_formatter();
    let refs = refs_accepting_cite(
        db,
        tree.tree_ref(),
        ctx.cite_id,
        &ctx.reference.id,
        ctx.disamb_pass,
        Some(ctx),
    );

    let is_sort_key = ctx.sort_key.is_some();
    let add_names = ctx.style.citation.disambiguate_add_names;
    let mut changed_any = false;
    let mut resolved = false;
    'blocks: for (n, nid) in name_refs.into_iter().enumerate() {
        let nir = get_nir_mut(nid, &mut tree.arena);
        if !nir.can_expand_givennames() {
            continue;
        }

        let label_after_name = nir
            .names_inheritance
            .label
            .as_ref()
            .map_or(false, |x| x.after_name);
        let built_label = nir.built_label.clone();

        // `by-cite`: citeproc-js walks the names of the cite one at a time and stops at the first
        // step that tells the cite apart (`CSL.Disambiguation.prototype.incrementDisambig` /
        // `disNames`, citeproc_commonjs.js:24243-24340, 24046-24143): the given names of the
        // first name of each name set are raised first, and later names of a name set are only
        // reached when `disambiguate-add-names` moves on to them (:24289-24297). Without
        // `disambiguate-add-names` the pointer never leaves the first name (`this.gname` stays 0).
        let persons = get_nir_mut(nid, &mut tree.arena)
            .disamb_names
            .iter()
            .filter(|dnr| matches!(dnr, DisambNameRatchet::Person(_)))
            .count();
        // With `disambiguate-add-names` the pointer reaches a later name only once it is shown
        // (`this.base.names[this.gnameset] += 1`, :24290-24292); names that `et-al` hides are
        // handled, one at a time, by the add-names pass once it shows them.
        let reachable = if add_names {
            get_nir_mut(nid, &mut tree.arena)
                .visible_name_count(&ctx.format, ctx.position.0)
                .min(persons)
        } else {
            persons.min(1)
        };
        let double_vec = build_name_matchers(db, ctx, &refs, n as u32, persons);
        for person in 0..reachable {
            let nir = get_nir_mut(nid, &mut tree.arena);
            if let Some(expanded) =
                expand_one_name_ir_with_matchers(db, ctx, &double_vec, nir, Some(person))
            {
                let seq = NameIR::rendered_ntbs_to_node(
                    expanded,
                    &mut tree.arena,
                    is_sort_key,
                    label_after_name,
                    built_label.as_ref(),
                );
                tree.replace_single_child(nid, seq);
                tree.recompute_group_vars();
                changed_any = true;
                let still = refs_accepting_cite(
                    db,
                    tree.tree_ref(),
                    ctx.cite_id,
                    &ctx.reference.id,
                    ctx.disamb_pass,
                    Some(ctx),
                );
                if still.len() <= 1 {
                    resolved = true;
                    break 'blocks;
                }
            }
        }
    }
    if also_add && !resolved && tree_can_add_names(tree.tree_ref()) {
        disambiguate_add_names(db, tree, ctx, true);
        changed_any = true;
    }
    changed_any
}

fn disambiguate_add_year_suffix(
    tree: &mut IrTree,
    ctx: &CiteContext<'_, Markup>,
    suffix: u32,
) -> bool {
    // First see if we can do it with an explicit one
    let hooks = tree.tree_ref().list_year_suffix_hooks();
    let mut added_suffix = false;
    for &yid in &hooks {
        let (ys, _) = get_ys_mut(yid, &mut tree.arena);
        let sum: IrSum<Markup> = match &ys.hook {
            YearSuffixHook::Explicit(_) => ys.hook.render(ctx, suffix),
            _ => continue,
        };
        let gv = sum.1;
        let node = tree.arena.new_node(sum);
        tree.replace_single_child(yid, node);
        let (ys, ys_gv) = get_ys_mut(yid, &mut tree.arena);
        *ys_gv = gv;
        ys.suffix_num = Some(suffix);
        added_suffix = true;
    }
    if added_suffix {
        tree.recompute_group_vars();
        return true;
    }

    // Then attempt to do it for the ones that are embedded in date output
    for yid in hooks {
        let (ys, _) = get_ys_mut(yid, &mut tree.arena);
        let sum: IrSum<Markup> = match &ys.hook {
            // This produces GroupVars::Important
            YearSuffixHook::Plain(_) => ys.hook.render(ctx, suffix),
            _ => continue,
        };
        let gv = sum.1;
        let node = tree.arena.new_node(sum);
        yid.append(node, &mut tree.arena);
        let (ys, ys_gv) = get_ys_mut(yid, &mut tree.arena);
        *ys_gv = gv;
        ys.suffix_num = Some(suffix);
        added_suffix = true;
        break;
    }

    if added_suffix {
        tree.recompute_group_vars();
    }
    added_suffix
}

#[inline(never)]
fn disambiguate_true(
    db: &dyn IrDatabase,
    tree: &mut IrTree,
    state: &mut IrState,
    ctx: &CiteContext<'_, Markup>,
    // Set when the reference's `citeproc-js` ambiguity group reached `disExtraText`
    // (`disamb_group_flagged`): the cite takes the `disambiguate="true"` branch even if it
    // clashes with nothing itself.
    group_flagged: bool,
) -> bool {
    debug!(
        "attempting to disambiguate {:?} ({}) with {:?}",
        ctx.cite_id, &ctx.reference.id, ctx.disamb_pass
    );
    let cond_refs = list_all_cond_disambs(tree.tree_ref());
    if cond_refs.is_empty() {
        return false;
    }
    let un = is_unambiguous(db, tree.tree_ref(), &ctx.reference.id, Some(ctx));
    if un && !group_flagged {
        return false;
    }

    // Snapshot any gen2 name-block expansions (`add-names` bumps and `by-cite` givenname
    // levels) so re-rendering the citation from scratch with a fresh `IrState` preserves them
    // while avoiding stale variable/locator suppressions leaked from discarded `<else>`
    // branches (e.g., `law-citation-manual`, `universitat-bern-institut-fur-theaterwissenschaft`).
    let gen2_names: Vec<(csl::NameVariable, u16, Vec<u8>)> = list_all_name_blocks(tree.tree_ref())
        .into_iter()
        .filter_map(|nid| {
            if let Some(IR::Name(nir)) = tree.arena.get(nid).map(|n| &n.get().0) {
                let levels = nir
                    .disamb_names
                    .iter()
                    .filter_map(|dnr| match dnr {
                        DisambNameRatchet::Person(r) => Some(r.givenname_level),
                        _ => None,
                    })
                    .collect();
                Some((nir.variable(), nir.name_counter.bump, levels))
            } else {
                None
            }
        })
        .collect();
    let has_gen2_expansions = gen2_names
        .iter()
        .any(|(_, bump, levels)| *bump > 0 || levels.iter().any(|&l| l > 0));

    let max_budget = cond_refs.len().max(1).min(16) as u32;
    let is_sort_key = ctx.sort_key.is_some();
    for budget in 1..=max_budget {
        let mut fresh_state = IrState::new();
        fresh_state.disamb_count = 1 + budget;
        let mut fresh_arena = IrArena::new();
        let fresh_root = ctx
            .style
            .citation
            .intermediate(db, &mut fresh_state, ctx, &mut fresh_arena);
        let mut fresh_tree = IrTree {
            root: fresh_root,
            arena: fresh_arena,
        };
        if has_gen2_expansions {
            let mut changed_any = false;
            for (block_idx, nid) in list_all_name_blocks(fresh_tree.tree_ref())
                .into_iter()
                .enumerate()
            {
                let nir = get_nir_mut(nid, &mut fresh_tree.arena);
                let Some((var, bump, levels)) = gen2_names.get(block_idx) else {
                    continue;
                };
                if *var != nir.variable() {
                    continue;
                }
                let mut block_changed = false;
                if *bump > nir.name_counter.bump {
                    nir.name_counter.bump = *bump;
                    block_changed = true;
                }
                let mut person_idx = 0usize;
                for dnr in nir.disamb_names.iter_mut() {
                    if let DisambNameRatchet::Person(ratchet) = dnr {
                        if let Some(&lvl) = levels.get(person_idx) {
                            if lvl > 0 && ratchet.data.apply_givenname_level(lvl) {
                                ratchet.givenname_level = ratchet.givenname_level.max(lvl);
                                block_changed = true;
                            }
                        }
                        person_idx += 1;
                    }
                }
                if block_changed {
                    let label_after_name = nir
                        .names_inheritance
                        .label
                        .as_ref()
                        .map_or(false, |x| x.after_name);
                    let built_label = nir.built_label.clone();
                    if let Some(rendered) = nir.intermediate_custom(
                        &ctx.format,
                        ctx.position.0,
                        is_sort_key,
                        ctx.disamb_pass,
                        None,
                    ) {
                        let seq = NameIR::rendered_ntbs_to_node(
                            rendered,
                            &mut fresh_tree.arena,
                            is_sort_key,
                            label_after_name,
                            built_label.as_ref(),
                        );
                        fresh_tree.replace_single_child(nid, seq);
                        changed_any = true;
                    }
                }
            }
            if changed_any {
                fresh_tree.recompute_group_vars();
            }
        }
        let exhausted = fresh_state.disamb_count == 1;
        let unambiguous = is_unambiguous(db, fresh_tree.tree_ref(), &ctx.reference.id, Some(ctx));
        // Match `citeproc-js` (`CSL.Disambiguation.prototype.disExtraText`, `incrementDisambig`):
        // each `disambiguate="true"` level is judged with the names fully expanded, but only
        // the level itself is kept, so an expansion that is never rendered ends the search.
        let resolved_by_expansion = !unambiguous
            && expanded_names_probe_is_unambiguous(db, &fresh_tree, ctx);
        *tree = fresh_tree;
        *state = fresh_state;
        if unambiguous || resolved_by_expansion {
            debug!("successfully disambiguated with Cond (budget={})", budget);
            break;
        }
        if !exhausted {
            break;
        }
    }
    true
}

/// Renders a copy of `tree` with every name block expanded as far as
/// `disambiguate-add-names` / by-cite `disambiguate-add-givenname` allow, and reports whether
/// the copy identifies the cited reference. The copy is discarded.
fn expanded_names_probe_is_unambiguous(
    db: &dyn IrDatabase,
    tree: &IrTree,
    ctx: &CiteContext<'_, Markup>,
) -> bool {
    let add_names = ctx.style.citation.disambiguate_add_names;
    let add_givens = ctx.style.citation.disambiguate_add_givenname
        && ctx.style.citation.givenname_disambiguation_rule == GNDR::ByCite;
    if !add_names && !add_givens {
        return false;
    }
    let mut probe = tree.clone();
    let is_sort_key = ctx.sort_key.is_some();
    let mut changed_any = false;
    for nid in list_all_name_blocks(probe.tree_ref()) {
        let nir = get_nir_mut(nid, &mut probe.arena);
        let label_after_name = nir
            .names_inheritance
            .label
            .as_ref()
            .map_or(false, |x| x.after_name);
        let built_label = nir.built_label.clone();
        let mut rendered = None;
        if add_givens {
            for dnr in nir.disamb_names.iter_mut() {
                if let DisambNameRatchet::Person(ratchet) = dnr {
                    let mut passes = ratchet.iter;
                    while let Some(pass) = passes.next() {
                        ratchet.data.apply_upto_pass(pass);
                    }
                }
            }
            rendered = nir.intermediate_custom(&ctx.format, ctx.position.0, is_sort_key, None, None);
        }
        if add_names {
            let max_bump = nir.disamb_names.len().min(u16::MAX as usize) as u16;
            if nir.name_counter.bump < max_bump {
                nir.name_counter.bump = max_bump;
                if let Some(built) = nir.intermediate_custom(
                    &ctx.format,
                    ctx.position.0,
                    is_sort_key,
                    Some(DisambPass::AddNames),
                    None,
                ) {
                    rendered = Some(built);
                }
            }
        }
        if let Some(rendered) = rendered {
            let seq = NameIR::rendered_ntbs_to_node(
                rendered,
                &mut probe.arena,
                is_sort_key,
                label_after_name,
                built_label.as_ref(),
            );
            probe.replace_single_child(nid, seq);
            changed_any = true;
        }
    }
    if !changed_any {
        return false;
    }
    probe.recompute_group_vars();
    is_unambiguous(db, probe.tree_ref(), &ctx.reference.id, Some(ctx))
}

pub(crate) fn ir_gen0(db: &dyn IrDatabase, id: CiteId) -> Arc<IrGen> {
    let style;
    let locale;
    let cite;
    let refr;
    let ctx;
    preamble!(style, locale, cite, refr, ctx, db, id, None);
    let mut state = IrState::new();
    let mut arena = IrArena::with_capacity(32);
    let root = style
        .citation
        .intermediate(db, &mut state, &ctx, &mut arena);
    let irgen = IrGen::new(IrTree::new(root, arena), state, false);
    log::debug!("ir_gen0: {}", irgen.tree);
    Arc::new(irgen)
}

pub(crate) fn ir_gen2_matching_refs(db: &dyn IrDatabase, id: CiteId) -> Arc<Vec<Atom>> {
    let style = db.style();
    let gndr = style.citation.givenname_disambiguation_rule;
    let cite = id.lookup(db);
    let gen2 = db.ir_gen2_add_given_name(id);
    if gen2.disambiguation_finished {
        return Arc::new(vec![cite.ref_id.clone()]);
    }
    let refs = refs_accepting_cite(
        db,
        gen2.tree_ref(),
        Some(id),
        &cite.ref_id,
        Some(DisambPass::AddGivenName(gndr)),
        None,
    );
    Arc::new(refs)
}

fn tree_can_add_names(tree: IrTreeRef) -> bool {
    list_all_name_blocks(tree).into_iter().any(|nid| {
        matches!(
            tree.arena.get(nid).map(|n| &n.get().0),
            Some(IR::Name(nir)) if nir.can_add_names()
        )
    })
}

fn tree_can_expand_givennames(tree: IrTreeRef) -> bool {
    list_all_name_blocks(tree).into_iter().any(|nid| {
        matches!(
            tree.arena.get(nid).map(|n| &n.get().0),
            Some(IR::Name(nir)) if nir.can_expand_givennames()
        )
    })
}

struct IrGenCow {
    arc: Arc<IrGen>,
}

impl IrGenCow {
    fn to_mut(&mut self) -> &mut IrGen {
        Arc::make_mut(&mut self.arc)
    }
    fn into_arc(self) -> Arc<IrGen> {
        self.arc
    }
}

use std::ops::Deref;
impl Deref for IrGenCow {
    type Target = IrGen;
    fn deref(&self) -> &Self::Target {
        self.arc.deref()
    }
}

impl IrGenCow {
    fn new(arc: Arc<IrGen>) -> Self {
        Self { arc }
    }
    /// Returned true indicates the cite is now unambiguous.
    fn disambiguate_add_names(&mut self, db: &dyn IrDatabase, ctx: &mut CiteContext<Markup>) {
        if self.disambiguation_finished {
            return;
        }
        // citeproc-js raises the given names of a name before it shows another one
        // (`incrementDisambig`, citeproc_commonjs.js:24273-24297), so `by-cite` leaves adding
        // names to `disambiguate_add_given_name` when that can expand something first.
        if ctx.style.citation.disambiguate_add_givenname
            && ctx.style.citation.givenname_disambiguation_rule == GNDR::ByCite
            && tree_can_expand_givennames(self.tree_ref())
        {
            return;
        }
        if ctx.style.citation.disambiguate_add_names && tree_can_add_names(self.tree_ref()) {
            // Clone ir0; disambiguate by adding names
            let cloned = self.to_mut();
            cloned.disambiguation_finished =
                disambiguate_add_names(db, cloned.tree_mut(), ctx, false);
        }
    }

    fn disambiguate_add_given_name(&mut self, db: &dyn IrDatabase, ctx: &mut CiteContext<Markup>) {
        if self.disambiguation_finished {
            return;
        }
        // citeproc-js only raises given names per cite for `by-cite` (`this.givensMax` is only
        // set then, citeproc_commonjs.js:24424-24427); every other rule is settled globally by
        // `global_name_disamb_passes` (`CSL.Registry.NameReg`), never from the clashes of one cite.
        if ctx.style.citation.givenname_disambiguation_rule != GNDR::ByCite {
            return;
        }
        if ctx.style.citation.disambiguate_add_givenname
            && tree_can_expand_givennames(self.tree_ref())
        {
            let cloned = self.to_mut();
            let also_add_names = ctx.style.citation.disambiguate_add_names;
            if disambiguate_add_givennames(db, cloned.tree_mut(), ctx, also_add_names) {
                self.update_is_ambiguous(db, ctx);
            }
        }
    }
    fn disambiguate_add_year_suffix(
        &mut self,
        db: &dyn IrDatabase,
        ctx: &mut CiteContext<Markup>,
        has_disamb_cond: bool,
    ) {
        // the other disambiguate_ routines would exit here if disambiguation_finished was true,
        // but whether we apply year suffixes is actually unconditional at this point.
        // Year suffixes have been produced already through db.year_suffix_for(refId).
        if ctx.style.citation.disambiguate_add_year_suffix {
            let year_suffix = match db.year_suffix_for(ctx.cite.ref_id.clone()) {
                Some(y) => y,
                _ => return,
            };
            let cloned = self.to_mut();
            ctx.disamb_pass = Some(DisambPass::AddYearSuffix(year_suffix));
            let added = disambiguate_add_year_suffix(cloned.tree_mut(), &ctx, year_suffix);
            if added {
                // Unique per-reference year suffixes resolve the ambiguity even though
                // `EdgeData::YearSuffix` is a generic placeholder in other refs' DFAs.
                cloned.disambiguation_finished = true;
            } else if has_disamb_cond && !self.disambiguation_finished {
                self.update_is_ambiguous(db, ctx);
            }
        }
    }

    fn update_is_ambiguous(&mut self, db: &dyn IrDatabase, ctx: &CiteContext<Markup>) {
        let gen = self.arc.deref();
        let unambiguous = is_unambiguous(db, gen.tree_ref(), &ctx.reference.id, Some(ctx));
        if unambiguous != self.disambiguation_finished {
            self.to_mut().disambiguation_finished = unambiguous;
        }
    }

    fn disambiguate_conditionals(&mut self, db: &dyn IrDatabase, ctx: &mut CiteContext<Markup>) {
        // `disYears` runs before `disExtraText` (`CSL.Disambiguation.prototype.configModes`,
        // JS:24448-24474) and registers every item left in its list, so a reference in a
        // year-suffix group never reaches `disExtraText`, whether or not the cite shows the suffix.
        if ctx.style.citation.disambiguate_add_year_suffix
            && db.year_suffix_for(ctx.reference.id.clone()).is_some()
        {
            return;
        }
        let group_flagged = db.ref_is_disamb_group_flagged(ctx.reference.id.clone());
        if self.disambiguation_finished && !group_flagged {
            return;
        }
        let cloned = self.to_mut();
        ctx.disamb_pass = Some(DisambPass::Conditionals);
        if disambiguate_true(db, &mut cloned.tree, &mut cloned.state, &ctx, group_flagged) {
            cloned.used_disambiguate_true = true;
        }
    }
}

fn apply_givenname_levels_to_tree(
    tree: &mut IrTree,
    ctx: &CiteContext<'_, Markup>,
    levels: &[(csl::NameVariable, Vec<u8>)],
) -> bool {
    if levels.is_empty() {
        return false;
    }
    let name_blocks = list_all_name_blocks(tree.tree_ref());
    let is_sort_key = ctx.sort_key.is_some();
    let mut changed_any = false;
    for (block_idx, nid) in name_blocks.into_iter().enumerate() {
        let nir = get_nir_mut(nid, &mut tree.arena);
        let var = nir.variable();
        // Match `citeproc-js` (`util_names_disambig.js:8-10`, `api_cite.js:1571`):
        // `disambig_settings.givens[pos]` is strictly positional by nameset index `pos`,
        // so a second `<names>` block in the bibliography (when citation only had 1)
        // never inherits block 0's expanded givenname level.
        let target_levels = levels
            .get(block_idx)
            .filter(|(v, _)| *v == var)
            .map(|(_, ls)| ls.as_slice());
        let Some(target_levels) = target_levels else {
            continue;
        };
        let mut person_idx = 0usize;
        let mut block_changed = false;
        for dnr in nir.disamb_names.iter_mut() {
            if let DisambNameRatchet::Person(ratchet) = dnr {
                if let Some(&lvl) = target_levels.get(person_idx) {
                    if ratchet.data.apply_givenname_level(lvl) {
                        block_changed = true;
                    }
                }
                person_idx += 1;
            }
        }
        if block_changed {
            let label_after_name = nir
                .names_inheritance
                .label
                .as_ref()
                .map_or(false, |x| x.after_name);
            let built_label = nir.built_label.clone();
            if let Some(rendered) = nir.intermediate_custom(
                &ctx.format,
                ctx.position.0,
                is_sort_key,
                ctx.disamb_pass,
                None,
            ) {
                let seq = NameIR::rendered_ntbs_to_node(
                    rendered,
                    &mut tree.arena,
                    is_sort_key,
                    label_after_name,
                    built_label.as_ref(),
                );
                tree.replace_single_child(nid, seq);
                changed_any = true;
            }
        }
    }
    if changed_any {
        tree.recompute_group_vars();
    }
    changed_any
}

pub(crate) fn extract_givenname_levels_from_gen2(
    gen2: &IrGen,
) -> Vec<(csl::NameVariable, Vec<u8>)> {
    let name_blocks = list_all_name_blocks(gen2.tree_ref());
    let mut out = Vec::with_capacity(name_blocks.len());
    for nid in name_blocks {
        if let Some(IR::Name(nir)) = gen2.tree.arena.get(nid).map(|n| &n.get().0) {
            let mut levels = Vec::with_capacity(nir.disamb_names.len());
            for dnr in &nir.disamb_names {
                if let DisambNameRatchet::Person(ratchet) = dnr {
                    levels.push(ratchet.givenname_level);
                }
            }
            out.push((nir.variable(), levels));
        }
    }
    out
}

pub(crate) fn extract_add_names_counts_from_gen2(
    gen2: &IrGen,
) -> Vec<(csl::NameVariable, Option<usize>)> {
    let name_blocks = list_all_name_blocks(gen2.tree_ref());
    let mut out = Vec::with_capacity(name_blocks.len());
    for nid in name_blocks {
        if let Some(IR::Name(nir)) = gen2.tree.arena.get(nid).map(|n| &n.get().0) {
            let target = if nir.name_counter.bump > 0 {
                let first = nir.names_inheritance.name.et_al_use_first.unwrap_or(1);
                let use_first = nir
                    .names_inheritance
                    .name
                    .et_al_subsequent_use_first
                    .unwrap_or(first) as usize;
                let expanded =
                    (use_first + nir.name_counter.bump as usize).min(nir.disamb_names.len());
                Some(expanded)
            } else {
                None
            };
            out.push((nir.variable(), target));
        }
    }
    out
}

pub(crate) fn citation_givenname_levels(
    db: &dyn IrDatabase,
    ref_id: Atom,
) -> Arc<Vec<(csl::NameVariable, Vec<u8>)>> {
    let style = db.style();
    if !style.citation.disambiguate_add_givenname
        || style.citation.givenname_disambiguation_rule != GNDR::ByCite
        || db.reference(ref_id.clone()).is_none()
    {
        return Arc::new(Vec::new());
    }
    let cite = db.ghost_cite(ref_id);
    let ghost_id = db.cite(CiteData::BibliographyGhost { cite });
    let gen2 = db.ir_gen2_add_given_name(ghost_id);
    Arc::new(extract_givenname_levels_from_gen2(&gen2))
}

pub(crate) fn citation_add_names_counts(
    db: &dyn IrDatabase,
    ref_id: Atom,
) -> Arc<Vec<(csl::NameVariable, Option<usize>)>> {
    let style = db.style();
    if !style.citation.disambiguate_add_names || db.reference(ref_id.clone()).is_none() {
        return Arc::new(Vec::new());
    }
    let cite = db.ghost_cite(ref_id);
    let ghost_id = db.cite(CiteData::BibliographyGhost { cite });
    let gen2 = db.ir_gen2_add_given_name(ghost_id);
    Arc::new(extract_add_names_counts_from_gen2(&gen2))
}

fn apply_add_names_counts_to_tree(
    tree: &mut IrTree,
    ctx: &CiteContext<'_, Markup>,
    counts: &[(csl::NameVariable, Option<usize>)],
) -> bool {
    if counts.is_empty() || counts.iter().all(|(_, c)| c.is_none()) {
        return false;
    }
    let name_blocks = list_all_name_blocks(tree.tree_ref());
    let is_sort_key = ctx.sort_key.is_some();
    let mut changed_any = false;
    for (block_idx, nid) in name_blocks.into_iter().enumerate() {
        let nir = get_nir_mut(nid, &mut tree.arena);
        let var = nir.variable();
        let Some(target_count) = counts
            .get(block_idx)
            .filter(|(v, _)| *v == var)
            .and_then(|(_, c)| *c)
        else {
            continue;
        };
        if !nir.names_inheritance.name.enable_et_al() {
            continue;
        }
        let bib_et_al_min = nir
            .names_inheritance
            .name
            .et_al_min
            .unwrap_or(0) as usize;
        if bib_et_al_min == 0 || nir.disamb_names.len() < bib_et_al_min {
            continue;
        }
        let bib_use_first = nir.names_inheritance.name.et_al_use_first.unwrap_or(1) as usize;
        // Match `util_names_constraints.js:55-76`:
        let clamped_target = if nir.names_inheritance.name.et_al_use_last == Some(true) {
            target_count.min(bib_et_al_min.saturating_sub(2))
        } else {
            target_count
        };
        if clamped_target <= bib_use_first {
            continue;
        }
        let desired_bump = (clamped_target - bib_use_first) as u16;
        if desired_bump <= nir.name_counter.bump {
            continue;
        }
        nir.name_counter.bump = desired_bump;
        let label_after_name = nir
            .names_inheritance
            .label
            .as_ref()
            .map_or(false, |x| x.after_name);
        let built_label = nir.built_label.clone();
        if let Some(rendered) = nir.intermediate_custom(
            &ctx.format,
            ctx.position.0,
            is_sort_key,
            None,
            None,
        ) {
            let seq = NameIR::rendered_ntbs_to_node(
                rendered,
                &mut tree.arena,
                is_sort_key,
                label_after_name,
                built_label.as_ref(),
            );
            tree.replace_single_child(nid, seq);
            changed_any = true;
        }
    }
    if changed_any {
        tree.recompute_group_vars();
    }
    changed_any
}

/// The cite as citeproc-js renders it to tell references apart (`CSL.getAmbiguousCite`,
/// citeproc_commonjs.js:7909-7958): a bare subsequent cite of the same reference,
/// whatever position and locator the real one has, disambiguated like any cite. Grouped sorting
/// takes the author string from this form (:7281-7292). `None` if the reference is missing.
pub(crate) fn ir_ambiguity_form(db: &dyn IrDatabase, id: CiteId) -> Option<IrGen> {
    let style = db.style();
    let locale = db.default_locale();
    let cite = Cite::basic(id.lookup(db).ref_id.clone());
    let refr = db.reference(cite.ref_id.clone())?;
    let (names_delimiter, name_el) = db.name_info_citation();
    let mut ctx = CiteContext {
        reference: &refr,
        format: db.get_formatter(),
        cite_id: Some(id),
        cite: &cite,
        position: (Position::Subsequent, Some(1)),
        disamb_pass: None,
        style: &style,
        locale: &locale,
        bib_number: if db.style_cite_uses_citation_number() {
            db.bib_number(id).map(|x| x.get())
        } else {
            None
        },
        in_bibliography: false,
        names_delimiter,
        name_citation: name_el,
        sort_key: None,
        year_suffix: None,
        uses_explicit_year_suffix: Some(db.style_uses_explicit_year_suffix()),
        quotes: db.default_localized_quotes(),
        effective_locale: effective_locale_for(db, &refr),
        is_english: crate::cite_context::compute_is_english(&style, &refr),
        ref_var_masks: refr.present_var_masks(),
    };
    let mut state = IrState::new();
    let mut arena = IrArena::with_capacity(32);
    let root = style
        .citation
        .intermediate(db, &mut state, &ctx, &mut arena);
    let mut irgen = IrGenCow::new(Arc::new(IrGen::new(IrTree::new(root, arena), state, false)));
    if style.citation.disambiguate_add_names || style.citation.disambiguate_add_givenname {
        irgen.update_is_ambiguous(db, &ctx);
        irgen.disambiguate_add_names(db, &mut ctx);
        irgen.disambiguate_add_given_name(db, &mut ctx);
    }
    if style.citation.disambiguate_add_givenname
        && style.citation.givenname_disambiguation_rule == GNDR::ByCite
    {
        let levels = db.citation_givenname_levels(ctx.reference.id.clone());
        if !levels.is_empty() {
            apply_givenname_levels_to_tree(irgen.to_mut().tree_mut(), &ctx, &levels);
        }
    }
    Some(Arc::unwrap_or_clone(irgen.into_arc()))
}

/// Starts with ir_gen0, and disambiguates through add_names and add_givenname
pub(crate) fn ir_gen2_add_given_name(db: &dyn IrDatabase, id: CiteId) -> Arc<IrGen> {
    let style_check = db.style();
    let has_disamb_cond = db.style_has_disambiguate_cond();
    if !style_check.citation.disambiguate_add_names
        && !style_check.citation.disambiguate_add_givenname
        && !has_disamb_cond
    {
        return db.ir_gen0(id);
    }

    let style;
    let locale;
    let cite;
    let refr;
    let mut ctx;
    preamble!(style, locale, cite, refr, ctx, db, id, None);

    let mut irgen = IrGenCow::new(db.ir_gen0(id));
    irgen.update_is_ambiguous(db, &ctx);
    irgen.disambiguate_add_names(db, &mut ctx);
    irgen.disambiguate_add_given_name(db, &mut ctx);
    // Match `citeproc-js` (`api_cite.js:962-965`, `util_names_render.js:733-738`):
    // in `by-cite` mode, givenname expansions determined on the subsequent citation form
    // also apply to first-position citations of the same item without ever shrinking them
    // (e.g. `archiv-fur-die-civilistische-praxis`, where `position="first"` includes page
    // numbers while `position="subsequent"` collides on author + FRNN).
    if style.citation.disambiguate_add_givenname
        && style.citation.givenname_disambiguation_rule == GNDR::ByCite
        && matches!(db.lookup_cite(id), CiteData::RealCite { .. })
        && ctx.position.0 == Position::First
    {
        let levels = db.citation_givenname_levels(ctx.reference.id.clone());
        if !levels.is_empty() {
            let cloned = irgen.to_mut();
            if apply_givenname_levels_to_tree(cloned.tree_mut(), &ctx, &levels) {
                irgen.update_is_ambiguous(db, &ctx);
            }
        }
    }
    log::debug!("ir_gen2_add_given_name: {}", irgen.deref().tree);
    irgen.into_arc()
}

pub(crate) fn ir_fully_disambiguated(db: &dyn IrDatabase, id: CiteId) -> Arc<IrGen> {
    let style_check = db.style();
    let has_disamb_cond = db.style_has_disambiguate_cond();
    if !style_check.citation.disambiguate_add_year_suffix && !has_disamb_cond {
        return db.ir_gen2_add_given_name(id);
    }

    let style;
    let locale;
    let cite;
    let refr;
    let mut ctx;
    preamble!(style, locale, cite, refr, ctx, db, id, None);

    // Start with the given names done.
    let mut irgen = IrGenCow::new(db.ir_gen2_add_given_name(id));
    irgen.disambiguate_add_year_suffix(db, &mut ctx, has_disamb_cond);
    log::debug!("ir_add_year_suffix: {}", irgen.deref().tree);
    if has_disamb_cond {
        irgen.disambiguate_conditionals(db, &mut ctx);
    }
    log::debug!("ir_fully_disambiguated: {}", irgen.deref().tree);
    irgen.into_arc()
}

pub(crate) fn get_piq(db: &dyn IrDatabase) -> bool {
    // We pant PIQ to be global in a document, not change within a cluster because one cite
    // decided to use a different language. Use the default locale to get it.
    let default_locale = db.default_locale();
    default_locale
        .options_node
        .punctuation_in_quote
        .unwrap_or(false)
}

pub(crate) fn built_cluster(
    db: &dyn IrDatabase,
    cluster_id: ClusterId,
) -> Arc<<Markup as OutputFormat>::Output> {
    let fmt = db.get_formatter();
    let string = cluster::built_cluster_before_output(db, cluster_id, &fmt).output(&fmt, get_piq(db));
    Arc::new(string)
}

pub fn built_cluster_preview(
    db: &dyn IrDatabase,
    cluster_id: ClusterId,
    fmt: &Markup,
) -> Arc<<Markup as OutputFormat>::Output> {
    let string = cluster::built_cluster_before_output(db, cluster_id, &fmt).output(&fmt, get_piq(db));
    Arc::new(string)
}

#[test]
pub fn test_preview_unicode_escape_issue_91() {
    use crate::test::{test_style_layout, MockProcessor};
    use citeproc_io::{NumberLike, Reference};
    use csl::{CslType, NameVariable, NumberVariable, Variable};

    // ugh. this should be easier.

    let mut proc = MockProcessor::rtf();

    let style = test_style_layout(
        r#"
        <group delimiter=", ">
        <text prefix="text: " variable="title" />
        <names prefix="name: " variable="author" />
        <number prefix="number: " variable="page" />
        </group>
    "#,
    );
    proc.set_style_text(&style);

    let mut r = Reference::empty("id".into(), CslType::Book);
    r.ordinary.insert(Variable::Title, "Čotar".into());
    r.name.insert(
        NameVariable::Author,
        vec![citeproc_io::Name::Person(citeproc_io::PersonName {
            family: Some("Čotar".into()),
            ..Default::default()
        })],
    );
    r.number
        .insert(NumberVariable::Page, NumberLike::Str("Čotar".into()));
    proc.insert_references(vec![r]);

    let mut interner = citeproc_db::ClusterInterner::new();
    let cluster = interner.get_or_intern("cluster");
    proc.init_clusters(vec![(
        cluster,
        ClusterNumber::Note(IntraNote::Single(1)),
        vec![Cite::basic("id")],
    )]);

    // check the rtf (default)
    let built = proc.built_cluster(cluster);
    println!("{}", built);
    assert_eq!(
        built.as_str(),
        "text: \\uc0\\u268{}otar, name: \\uc0\\u268{}otar, number: \\uc0\\u268{}otar"
    );

    let plain = Markup::plain();
    let preview = built_cluster_preview(&proc, cluster, &plain);
    println!("{}", preview);
    assert_eq!(preview.as_str(), "text: Čotar, name: Čotar, number: Čotar");
}

pub(crate) fn cluster_cites_sorted(
    db: &dyn IrDatabase,
    cluster_id: ClusterId,
) -> Option<Arc<Vec<CiteId>>> {
    db.cluster_data_sorted(cluster_id)
        .map(|data| data.cites.clone())
}

/// None if the reference being cited does not exist
pub fn with_cite_context<T>(
    db: &dyn IrDatabase,
    id: CiteId,
    bib_number: Option<u32>,
    sort_key: Option<SortKey>,
    default_position: bool,
    year_suffix: Option<u32>,
    f: impl FnOnce(CiteContext) -> T,
) -> Option<T> {
    let style = db.style();
    let locale = db.default_locale();
    let cite = id.lookup(db);
    let refr = db.reference(cite.ref_id.clone())?;
    let (names_delimiter, name_el) = db.name_info_citation();
    let ctx = CiteContext {
        reference: &refr,
        format: db.get_formatter(),
        cite_id: Some(id),
        cite: &cite,
        position: if default_position {
            (Position::First, None)
        } else {
            db.cite_position(id)
        },
        disamb_pass: None,
        style: &style,
        locale: &locale,
        bib_number,
        in_bibliography: false,
        names_delimiter,
        name_citation: name_el,
        sort_key,
        year_suffix,
        uses_explicit_year_suffix: Some(db.style_uses_explicit_year_suffix()),
        quotes: db.default_localized_quotes(),
        effective_locale: effective_locale_for(db, &refr),
        is_english: crate::cite_context::compute_is_english(&style, &refr),
        ref_var_masks: refr.present_var_masks(),
    };
    Some(f(ctx))
}

// TODO: intermediate layer before bib_item, which is before subsequent-author-substitute. Then
// mutate.

pub fn with_bib_context<T>(
    db: &dyn IrDatabase,
    ref_id: Atom,
    refr: Option<&Reference>,
    bib_number: Option<u32>,
    sort_key: Option<SortKey>,
    year_suffix: Option<u32>,
    ref_present: impl FnOnce(&Bibliography, CiteContext) -> Option<T>,
    ref_missing: impl FnOnce(&Bibliography, CiteContext, bool) -> Option<T>,
) -> Option<T> {
    let style = db.style();
    let bib = style.bibliography.as_ref()?;
    let locale = db.default_locale();
    let cite = Cite::basic(ref_id.clone());
    let null_ref = citeproc_io::Reference::empty("empty_ref".into(), csl::CslType::Article);
    let (refr, is_ref_missing) = if let Some(r) = refr {
        (r, false)
    } else {
        (&null_ref, true)
    };
    let (names_delimiter, name_el) = db.name_info_bibliography();
    let ctx = CiteContext {
        reference: &refr,
        format: db.get_formatter(),
        cite_id: None,
        cite: &cite,
        position: (Position::First, None),
        disamb_pass: None,
        style: &style,
        locale: &locale,
        bib_number,
        in_bibliography: true,
        names_delimiter,
        name_citation: name_el,
        sort_key,
        year_suffix,
        uses_explicit_year_suffix: Some(db.style_uses_explicit_year_suffix()),
        quotes: db.default_localized_quotes(),
        effective_locale: effective_locale_for(db, &refr),
        is_english: crate::cite_context::compute_is_english(&style, &refr),
        ref_var_masks: refr.present_var_masks(),
    };
    if is_ref_missing {
        ref_missing(bib, ctx, false)
    } else {
        ref_present(bib, ctx.clone()).or_else(|| ref_missing(bib, ctx, true))
    }
}

pub(crate) fn ref_bib_number_for(db: &dyn IrDatabase, ref_id: Atom) -> Option<u32> {
    let sorted_refs_arc = db.sorted_refs();
    sorted_refs_arc.1.get(&ref_id).map(|bn| bn.get())
}

fn elements_use_citation_number(style: &csl::Style, els: &[csl::Element]) -> bool {
    use csl::{
        AnyVariable, Choose, Cond, Conditions, Element, IfThen, NumberVariable, StandardVariable,
        Style, TextElement, TextSource,
    };
    use csl::FnvHashSet;

    fn conds_use_cnum(conds: &Conditions) -> bool {
        conds.1.iter().any(|cs| {
            cs.conds.iter().any(|c| {
                matches!(
                    c,
                    Cond::Variable(AnyVariable::Number(NumberVariable::CitationNumber))
                        | Cond::IsNumeric(AnyVariable::Number(NumberVariable::CitationNumber))
                        | Cond::IsMultiple(AnyVariable::Number(NumberVariable::CitationNumber))
                )
            })
        })
    }

    fn walk<'a>(style: &'a Style, els: &'a [Element], visited: &mut FnvHashSet<&'a SmartString>) -> bool {
        for el in els {
            match el {
                Element::Text(TextElement {
                    source: TextSource::Variable(StandardVariable::Number(NumberVariable::CitationNumber), _),
                    ..
                }) => return true,
                Element::Number(n) if n.variable == NumberVariable::CitationNumber => return true,
                Element::Label(l) if l.variable == NumberVariable::CitationNumber => return true,
                Element::Text(TextElement {
                    source: TextSource::Macro(m),
                    ..
                }) => {
                    if visited.insert(m) {
                        if let Some(mac) = style.macros.get(m) {
                            if walk(style, mac, visited) {
                                return true;
                            }
                        }
                    }
                }
                Element::Group(g) => {
                    if walk(style, &g.elements, visited) {
                        return true;
                    }
                }
                Element::Choose(c) => {
                    let Choose(head, rest, last) = &**c;
                    for IfThen(conds, body) in std::iter::once(head).chain(rest.iter()) {
                        if conds_use_cnum(conds) || walk(style, body, visited) {
                            return true;
                        }
                    }
                    if walk(style, &last.0, visited) {
                        return true;
                    }
                }
                Element::Names(n) => {
                    if let Some(subst) = &n.substitute {
                        if walk(style, &subst.0, visited) {
                            return true;
                        }
                    }
                }
                _ => {}
            }
        }
        false
    }

    let mut visited = FnvHashSet::default();
    walk(style, els, &mut visited)
}

pub(crate) fn style_bib_uses_citation_number(db: &dyn IrDatabase) -> bool {
    let style = db.style();
    let Some(bib) = style.bibliography.as_ref() else {
        return false;
    };
    elements_use_citation_number(&style, &bib.layout.elements)
}

pub(crate) fn style_cite_uses_citation_number(db: &dyn IrDatabase) -> bool {
    let style = db.style();
    elements_use_citation_number(&style, &style.citation.layout.elements)
        || style
            .intext
            .as_ref()
            .map_or(false, |it| elements_use_citation_number(&style, &it.layout.elements))
}

pub(crate) fn bib_item_gen0(db: &dyn IrDatabase, ref_id: Atom) -> Option<Arc<IrGen>> {
    let bib_number = if db.style_bib_uses_citation_number() {
        db.ref_bib_number_for(ref_id.clone())
    } else {
        // Style's `<bibliography>` never reads `citation-number`; avoid depending on `sorted_refs`
        // so inserting/removing/reordering other references never invalidates this entry.
        Some(1)
    };

    let refr_arc = db.reference(ref_id.clone());

    bib_item_gen0_acontextual(db, ref_id, refr_arc.as_deref(), bib_number)
}

pub(crate) fn bib_item_rendered(
    db: &dyn IrDatabase,
    ref_id: Atom,
) -> Option<(Arc<MarkupOutput>, usize, usize)> {
    let fmt = db.get_formatter();
    let style = db.style();
    let piq = get_piq(db);
    let has_sas = style
        .bibliography
        .as_ref()
        .and_then(|b| b.subsequent_author_substitute.as_ref())
        .is_some();
    let flat = if !has_sas {
        let bib_number = if db.style_bib_uses_citation_number() {
            db.ref_bib_number_for(ref_id.clone())
        } else {
            // Style's `<bibliography>` never reads `citation-number`; avoid depending on
            // `sorted_refs` so inserting/removing/reordering other references never invalidates
            // this entry.
            Some(1)
        };
        let refr_arc = db.reference(ref_id.clone());
        let mut gen0 = build_bib_item_gen0(db, ref_id, refr_arc.as_deref(), bib_number)?;
        cluster::bib::bib_entry_roots_owned(&fmt, gen0.tree_mut(), style.bibliography.as_ref())
            .unwrap_or_else(|| fmt.plain(""))
    } else {
        let gen0 = db.bib_item_gen0(ref_id)?;
        cluster::bib::bib_entry_roots(&fmt, gen0.tree_ref(), style.bibliography.as_ref())
            .unwrap_or_else(|| fmt.plain(""))
    };
    let (string, offset, spaces) = fmt.output_bib_entry(flat, piq);
    if string.is_empty() {
        None
    } else {
        Some((Arc::new(string), offset, spaces))
    }
}

pub(crate) fn bib_item_rendered_sas(
    db: &dyn IrDatabase,
    ref_id: Atom,
    prev_ref_id: Option<Atom>,
) -> Option<(Arc<MarkupOutput>, usize, usize)> {
    let style = db.style();
    let sas = style.bibliography.as_ref().and_then(|bib| {
        bib.subsequent_author_substitute
            .as_ref()
            .map(|x| (x.as_ref(), bib.subsequent_author_substitute_rule))
    });
    let Some((sas_str, sas_rule)) = sas else {
        return db.bib_item_rendered(ref_id);
    };
    let Some(prev_id) = prev_ref_id else {
        return db.bib_item_rendered(ref_id);
    };
    let mut gen0 = db.bib_item_gen0(ref_id.clone())?;
    let Some(current_name_block) = gen0.tree_ref().first_names_or_substitute_block() else {
        return db.bib_item_rendered(ref_id);
    };
    let Some(prev_gen0) = db.bib_item_gen0(prev_id) else {
        return db.bib_item_rendered(ref_id);
    };
    let Some(prev_block) = prev_gen0.tree_ref().first_names_or_substitute_block() else {
        return db.bib_item_rendered(ref_id);
    };

    let fmt = db.get_formatter();
    if !transforms::subsequent_author_substitute_matches(
        &fmt,
        prev_gen0.tree_ref().with_node(prev_block),
        gen0.tree_ref().with_node(current_name_block),
        sas_rule,
    ) {
        return db.bib_item_rendered(ref_id);
    }

    let mutated = Arc::make_mut(&mut gen0);
    let did = transforms::subsequent_author_substitute_node(
        &fmt,
        prev_gen0.tree_ref().with_node(prev_block),
        current_name_block,
        &mut mutated.tree.arena,
        sas_str,
        sas_rule,
    );
    if did {
        mutated.tree_mut().recompute_group_vars();
    }
    let piq = get_piq(db);
    let flat = cluster::bib::bib_entry_roots(&fmt, gen0.tree_ref(), style.bibliography.as_ref())
        .unwrap_or_else(|| fmt.plain(""));
    let (string, offset, spaces) = fmt.output_bib_entry(flat, piq);
    if string.is_empty() {
        None
    } else {
        Some((Arc::new(string), offset, spaces))
    }
}

fn format_single_bib_item(
    ir_gen: Option<&IrGen>,
    fmt: &Markup,
    bib: Option<&csl::Bibliography>,
    piq: bool,
) -> SmartString {
    ir_gen
        .and_then(|ir_gen| {
            let flat = cluster::bib::bib_entry_roots(fmt, ir_gen.tree_ref(), bib)?;
            let string = fmt.output(flat, piq);
            if string.is_empty() {
                return None;
            }
            Some(string)
        })
        .unwrap_or_else(|| CSL_STYLE_ERROR.into())
}

pub(crate) fn bib_item(db: &dyn IrDatabase, ref_id: Atom) -> Arc<MarkupOutput> {
    let fmt = db.get_formatter();
    let gen0_arc = db.bib_item_gen0(ref_id);
    let style = db.style();
    Arc::new(format_single_bib_item(
        gen0_arc.as_deref(),
        &fmt,
        style.bibliography.as_ref(),
        get_piq(db),
    ))
}

/// Similar to bib_item, but uses a given Reference instead of a ref_id known to the db
/// And doesn't cache. And allows custom fmt arg.
pub fn bib_item_preview(
    db: &dyn IrDatabase,
    ref_id: Atom,
    refr: &Reference,
    fmt: &Markup,
) -> SmartString {
    // Pretend it's the first item in the bibliography
    let style = db.style();
    build_bib_item_gen0(db, ref_id, Some(refr), Some(1))
        .and_then(|mut gen0| {
            let flat = cluster::bib::bib_entry_roots_owned(
                fmt,
                gen0.tree_mut(),
                style.bibliography.as_ref(),
            )?;
            let string = fmt.output(flat, get_piq(db));
            if string.is_empty() {
                None
            } else {
                Some(string)
            }
        })
        .unwrap_or_else(|| CSL_STYLE_ERROR.into())
}

fn bib_item_gen0_acontextual(
    db: &dyn IrDatabase,
    ref_id: Atom,
    refr: Option<&Reference>,
    bib_number: Option<u32>,
) -> Option<Arc<IrGen>> {
    build_bib_item_gen0(db, ref_id, refr, bib_number).map(Arc::new)
}

fn build_bib_item_gen0(
    db: &dyn IrDatabase,
    ref_id: Atom,
    refr: Option<&Reference>,
    bib_number: Option<u32>,
) -> Option<IrGen> {
    with_bib_context(
        db,
        ref_id.clone(),
        refr,
        bib_number,
        None,
        None,
        |bib, mut ctx| {
            if db.style_has_disambiguate_cond()
                && db.ref_used_disambiguate_true(ref_id.clone())
            {
                ctx.disamb_pass = Some(DisambPass::Conditionals);
            }
            let mut state = IrState::new();
            let mut arena = IrArena::with_capacity(64);
            let root = bib.intermediate(db, &mut state, &ctx, &mut arena);
            let mut tree = IrTree { root, arena };

            // Immediately apply year suffixes.
            // Early-gen cites determine whether these exist -- but in the bibliography, we are already
            // aware of this, so they just need to be mirrored.
            //
            // Explicit vs. implicit year-suffix rule: if the style explicitly uses
            // `<text variable="year-suffix"/>` anywhere, `should_add_year_suffix_hook()`
            // suppresses implicit `YearSuffixHook::Plain` hooks on date year parts across both
            // citations and bibliography.
            log::debug!("bib_ir_gen0: {}", tree);
            if ctx.style.citation.disambiguate_add_names {
                let counts = db.citation_add_names_counts(ref_id.clone());
                if !counts.is_empty() {
                    apply_add_names_counts_to_tree(&mut tree, &ctx, &counts);
                    log::debug!("bib_ir add_names: {}", tree);
                }
            }
            if ctx.style.citation.disambiguate_add_givenname
                && ctx.style.citation.givenname_disambiguation_rule == GNDR::ByCite
            {
                let levels = db.citation_givenname_levels(ref_id.clone());
                if !levels.is_empty() {
                    ctx.disamb_pass = Some(DisambPass::AddGivenName(GNDR::ByCite));
                    apply_givenname_levels_to_tree(&mut tree, &ctx, &levels);
                    log::debug!("bib_ir add_givenname: {}", tree);
                }
            }
            if let Some(suffix) = db.year_suffix_for(ref_id.clone()) {
                ctx.disamb_pass = Some(DisambPass::AddYearSuffix(suffix));
                disambiguate_add_year_suffix(&mut tree, &ctx, suffix);
                log::debug!("bib_ir add_year_suffix: {}", tree);
            }
            tree.capitalize_first_term_of_cluster(&ctx.format);

            if tree.tree_ref().is_empty() {
                log::warn!("tree empty for bibliography ref {}", &ref_id);
                None
            } else {
                // Disambiguation is over already
                Some(IrGen::new(tree, state, true))
            }
        },
        |_bib, ctx, _just_empty_output| {
            let mut state = IrState::new();

            // Re the ? operator here: sort_omittedBibRefMixedNonNumericStyle.txt
            // If no citation-number found, simply exclude it from the bibliography.
            let (el_ref, maybe_delim) =
                transforms::style_is_mixed_numeric(ctx.style, CiteOrBib::Bibliography)?;
            // Render it as "1. [CSL STYLE ERROR ...]"
            let tree = {
                let mut arena = IrArena::new();
                let msg = ctx.format.plain(CSL_STYLE_ERROR);
                let msg_node = arena.new_node((
                    IR::Rendered(Some(CiteEdgeData::Output(msg))),
                    GroupVars::Important,
                ));
                let n = el_ref.intermediate(db, &mut state, &ctx, &mut arena);
                let seq = IrSeq {
                    delimiter: maybe_delim.map(Into::into),
                    ..Default::default()
                };
                let seq_node = arena.new_node((IR::Seq(Box::new(seq)), GroupVars::Important));
                seq_node.append(n, &mut arena);
                seq_node.append(msg_node, &mut arena);
                IrTree {
                    root: seq_node,
                    arena,
                }
            };

            // Disambiguation is over already
            Some(IrGen::new(tree, state, true))
        },
    )
}

pub(crate) fn first_cite_by_ref(db: &dyn IrDatabase) -> Arc<FnvHashMap<Atom, CiteId>> {
    let all_cites = db.all_cite_ids();
    let mut map =
        FnvHashMap::with_capacity_and_hasher(all_cites.len(), csl::FnvBuildHasher::default());
    for &cite_id in all_cites.iter() {
        let cite = cite_id.lookup(db);
        map.entry(cite.ref_id.clone()).or_insert(cite_id);
    }
    Arc::new(map)
}

pub(crate) fn first_cite_for_ref(db: &dyn IrDatabase, ref_id: Atom) -> Option<CiteId> {
    db.first_cite_by_ref().get(&ref_id).copied()
}

/// citeproc-js (`@disambiguate="true"`, JS:15822-15825) reads the registry's per-item
/// `disambig.disambiguate` in the bibliography, which exists for uncited items too:
/// an item without a real cite uses its bibliography ghost cite.
pub(crate) fn ref_used_disambiguate_true(db: &dyn IrDatabase, ref_id: Atom) -> bool {
    let id = match db.first_cite_for_ref(ref_id.clone()) {
        Some(id) => id,
        None => {
            let cite = db.ghost_cite(ref_id);
            db.cite(CiteData::BibliographyGhost { cite })
        }
    };
    db.ir_fully_disambiguated(id).used_disambiguate_true
}

pub(crate) fn get_bibliography_map(
    db: &dyn IrDatabase,
) -> Arc<FnvHashMap<Atom, Arc<MarkupOutput>>> {
    db.bibliography_rendered().entries
}

pub(crate) fn get_bibliography_offsets(db: &dyn IrDatabase) -> Arc<FnvHashMap<Atom, usize>> {
    db.bibliography_rendered().offsets
}

pub(crate) fn get_bibliography_trailing(db: &dyn IrDatabase) -> Arc<FnvHashMap<Atom, usize>> {
    db.bibliography_rendered().trailing
}

pub(crate) fn bibliography_rendered(db: &dyn IrDatabase) -> RenderedBibliography {
    let style = db.style();
    let sorted_refs = db.sorted_refs();
    let has_sas = style
        .bibliography
        .as_ref()
        .and_then(|bib| bib.subsequent_author_substitute.as_ref())
        .is_some();

    let n = sorted_refs.0.len();
    let mut m = FnvHashMap::with_capacity_and_hasher(n, csl::FnvBuildHasher::default());
    let mut offsets = FnvHashMap::with_capacity_and_hasher(n, csl::FnvBuildHasher::default());
    let mut trailing = FnvHashMap::with_capacity_and_hasher(n, csl::FnvBuildHasher::default());

    if !has_sas {
        for key in sorted_refs.0.iter() {
            if let Some((string, offset, spaces)) = db.bib_item_rendered(key.clone()) {
                m.insert(key.clone(), string);
                offsets.insert(key.clone(), offset);
                trailing.insert(key.clone(), spaces);
            }
        }
    } else {
        // Track the immediately preceding reference whose `bib_item_gen0` exists (matching
        // the sequential SAS pass, where missing/empty `bib_item_gen0` entries are skipped
        // without resetting `prev`, while non-empty entries without a name block reset `prev`
        // inside `bib_item_rendered_sas`).
        let mut prev_key: Option<Atom> = None;
        for key in sorted_refs.0.iter() {
            if db.bib_item_gen0(key.clone()).is_some() {
                if let Some((string, offset, spaces)) =
                    db.bib_item_rendered_sas(key.clone(), prev_key.clone())
                {
                    m.insert(key.clone(), string);
                    offsets.insert(key.clone(), offset);
                    trailing.insert(key.clone(), spaces);
                }
                prev_key = Some(key.clone());
            }
        }
    }

    RenderedBibliography {
        entries: Arc::new(m),
        offsets: Arc::new(offsets),
        trailing: Arc::new(trailing),
    }
}

// See https://github.com/jgm/pandoc-citeproc/blob/e36c73ac45c54dec381920e92b199787601713d1/src/Text/CSL/Reference.hs#L910
pub(crate) fn cite_positions(
    db: &dyn IrDatabase,
) -> Arc<FnvHashMap<CiteId, (Position, Option<u32>)>> {
    let clusters = db.clusters_cites_sorted();

    let mut map = FnvHashMap::default();

    let style = db.style();
    let near_note_distance = style.citation.near_note_distance;

    // Separate position streams for in-text (`noteIndex == 0`) vs footnote (`noteIndex > 0`)
    // citations, matching `citeproc-js` (`api_cite.js:270-277, 357-362`, `position_IbidInText`).
    let mut first_seen_note: FnvHashMap<Atom, ClusterNumber> = FnvHashMap::default();
    let mut last_seen_note: FnvHashMap<Atom, ClusterNumber> = FnvHashMap::default();
    let mut first_seen_in_text: FnvHashMap<Atom, u32> = FnvHashMap::default();
    let mut last_seen_in_text: FnvHashMap<Atom, u32> = FnvHashMap::default();

    let mut last_note_num: Option<u32> = None;
    let mut clusters_in_last_note: Vec<ClusterId> = Vec::new();

    let mut prev_in_text: Option<&ClusterData> = None;
    let mut prev_note: Option<&ClusterData> = None;

    for cluster in clusters.iter() {
        // Non-monotonic note reset (citeproc-js api_cite.js:368-373): when note numbering
        // restarts (e.g. a new chapter/section with a strictly smaller note number), reset
        // note position tracking state.
        if let ClusterNumber::Note(this_intra) = cluster.number {
            let this_n = this_intra.note_number();
            if let Some(prev_n) = last_note_num {
                if this_n < prev_n {
                    first_seen_note.clear();
                    last_seen_note.clear();
                    prev_note = None;
                    clusters_in_last_note.clear();
                    last_note_num = None;
                }
            }
        }

        let prev_in_group = if let ClusterNumber::Note(_) = cluster.number {
            !clusters_in_last_note.is_empty()
        } else {
            false
        };
        let is_near = |other_note_num: u32| -> bool {
            match cluster.number {
                ClusterNumber::Note(this_intra) => this_intra
                    .note_number()
                    .checked_sub(other_note_num)
                    .map_or(false, |d| d <= near_note_distance),
                _ => false,
            }
        };
        for (j, &cite_id) in cluster.cites.iter().enumerate() {
            let cite = cite_id.lookup(db);
            let prev_cite = if j > 0 {
                cluster.cites.get(j - 1).map(|&prev_id| prev_id.lookup(db))
            } else {
                None
            };
            enum Where {
                SameCluster(Arc<Cite<Markup>>),
                // Note Number here, so we can selectively apply near-note
                // There could be a bunch of non-cluster footnotes in between,
                // so we can't just assume two neighbouring clusters are actually next to each
                // other in the document.
                PrevCluster(Arc<Cite<Markup>>, Option<u32>),
            }
            let matching_prev: Option<Position> = if j > 0 {
                prev_cite.and_then(|p| {
                    if p.ref_id == cite.ref_id {
                        Some(Where::SameCluster(p))
                    } else {
                        None
                    }
                })
            } else {
                match cluster.number {
                    ClusterNumber::OutsideFlow => None,
                    ClusterNumber::InText(_) => prev_in_text.and_then(|prev_cluster| {
                        // Match citeproc-js (`api_cite.js:558-566`): all in-text clusters share
                        // `noteIndex == 0`, so `prevCitation.noteIndex == thisCitation.noteIndex`
                        // holds and ibid checks the immediately preceding cite (`prev_cluster.cites.last()`).
                        prev_cluster.cites.last().and_then(|&pid| {
                            let last_cite = pid.lookup(db);
                            if last_cite.ref_id == cite.ref_id {
                                // citeproc-js compares locators against the FIRST cite of the
                                // previous citation (`citations[j-1].sortedItems[0][1]`).
                                let first_cite = prev_cluster.cites.first().unwrap().lookup(db);
                                Some(Where::PrevCluster(first_cite, None))
                            } else {
                                None
                            }
                        })
                    }),
                    ClusterNumber::Note(this_intra) => prev_note.and_then(|prev_cluster| {
                        let prev_n = match prev_cluster.number {
                            ClusterNumber::Note(intra) => intra.note_number(),
                            _ => return None,
                        };
                        let this_n = this_intra.note_number();
                        if this_n == prev_n {
                            // Same-note multi-cluster ibid (citeproc-js api_cite.js:558-566):
                            // check only the immediately preceding cite (`prev_cluster.cites.last()`).
                            prev_cluster.cites.last().and_then(|&pid| {
                                let last_cite = pid.lookup(db);
                                if last_cite.ref_id == cite.ref_id {
                                    // Locator comes from the previous citation's first cite.
                                    let first_cite =
                                        prev_cluster.cites.first().unwrap().lookup(db);
                                    Some(Where::PrevCluster(first_cite, Some(prev_n)))
                                } else {
                                    None
                                }
                            })
                        } else if this_n.checked_sub(prev_n) == Some(1) {
                            // Consecutive note (no intervening prose footnotes).
                            // citeproc-js (`citationsInNote[prevNote] === 1`) gives ibid only
                            // when the previous note holds exactly one cite in total (across all
                            // its clusters), and that cite refers to this item.
                            let total_in_prev_note: usize = if prev_in_group {
                                clusters_in_last_note
                                    .iter()
                                    .filter_map(|&cluster_id| db.cluster_cites_sorted(cluster_id))
                                    .map(|cites| cites.len())
                                    .sum()
                            } else {
                                prev_cluster.cites.len()
                            };
                            if total_in_prev_note == 1 {
                                prev_cluster.cites.first().and_then(|&pid| {
                                    let pc = pid.lookup(db);
                                    if pc.ref_id == cite.ref_id {
                                        Some(Where::PrevCluster(pc, Some(prev_n)))
                                    } else {
                                        None
                                    }
                                })
                            } else {
                                None
                            }
                        } else {
                            // Intervening prose footnotes (`this_n - prev_n > 1`): no ibid.
                            None
                        }
                    }),
                }
            }
            .map(|prev| {
                enum Num {
                    SameCluster,
                    PrevButInText,
                    PrevNote(u32),
                }
                let nn = match &prev {
                    Where::SameCluster(_) => Num::SameCluster,
                    Where::PrevCluster(_, None) => Num::PrevButInText,
                    Where::PrevCluster(_, Some(n)) => Num::PrevNote(*n),
                };
                let near = match nn {
                    Num::SameCluster => true,
                    // citeproc-js sets near-note for every non-first cite outside notes
                    // (`api_cite.js`: `else if (item[1].position !== CSL.POSITION_FIRST)`).
                    Num::PrevButInText => true,
                    Num::PrevNote(n) => is_near(n),
                };
                let prev = match &prev {
                    Where::SameCluster(prev) | Where::PrevCluster(prev, _) => prev,
                };
                match (prev.locators.as_ref(), cite.locators.as_ref(), near) {
                    // no locators
                    (None, None, false) => Position::Ibid,
                    (None, None, true) => Position::IbidNear,
                    // prev no locator, cur has locator
                    (None, Some(_cur), false) => Position::IbidWithLocator,
                    (None, Some(_cur), true) => Position::IbidWithLocatorNear,
                    // Despite "position can only be subsequent", we get
                    // near/far note, as they imply subsequent.
                    (Some(_pre), None, x) => {
                        if x {
                            Position::NearNote
                        } else {
                            Position::FarNote
                        }
                    }
                    // both have locator, but it's the same locator
                    (Some(pre), Some(cur), x) if pre == cur => {
                        if x {
                            Position::IbidNear
                        } else {
                            Position::Ibid
                        }
                    }
                    (_, _, x) => {
                        if x {
                            Position::IbidWithLocatorNear
                        } else {
                            Position::IbidWithLocator
                        }
                    }
                }
            });
            match cluster.number {
                ClusterNumber::Note(this_intranote) => {
                    if let Some(ClusterNumber::Note(first_note_number)) =
                        first_seen_note.get(&cite.ref_id).cloned()
                    {
                        let first_num = first_note_number.note_number();
                        // Suppress FRNN when citing in the same note as the first reference
                        // (citeproc-js api_cite.js:655-657).
                        // citeproc-js fills `first-reference-note-number` only in
                        // `CSL.POSITION` update mode, i.e. when the style tests `position`
                        // (`Style::tracks_position`); otherwise the variable stays empty
                        // whatever the class (api_cite.js:7282, 7581-7582).
                        let frnn = if !style.tracks_position
                            || this_intranote.note_number() == first_num
                        {
                            None
                        } else {
                            Some(first_num)
                        };
                        let last_num = last_seen_note
                            .get(&cite.ref_id)
                            .and_then(|cn| match cn {
                                ClusterNumber::Note(intra) => Some(intra.note_number()),
                                _ => None,
                            })
                            .unwrap_or(first_num);
                        if let Some(pos) = matching_prev {
                            map.insert(cite_id, (pos, frnn));
                        } else if is_near(last_num) {
                            map.insert(cite_id, (Position::NearNote, frnn));
                        } else {
                            map.insert(cite_id, (Position::FarNote, frnn));
                        }
                        last_seen_note.insert(cite.ref_id.clone(), cluster.number);
                    } else {
                        first_seen_note.insert(cite.ref_id.clone(), cluster.number);
                        last_seen_note.insert(cite.ref_id.clone(), cluster.number);
                        map.insert(cite_id, (Position::First, None));
                    }
                }
                ClusterNumber::InText(itnum) => {
                    if first_seen_in_text.contains_key(&cite.ref_id) {
                        // Outside notes citeproc-js marks every non-first cite near-note, so it
                        // is never far-note (`api_cite.js`, near-note assignment for
                        // `noteIndex == 0`; `attributes.js`: far-note = subsequent && !near-note).
                        let pos = matching_prev.unwrap_or(Position::NearNote);
                        map.insert(cite_id, (pos, None));
                        last_seen_in_text.insert(cite.ref_id.clone(), itnum);
                    } else {
                        first_seen_in_text.insert(cite.ref_id.clone(), itnum);
                        last_seen_in_text.insert(cite.ref_id.clone(), itnum);
                        map.insert(cite_id, (Position::First, None));
                    }
                }
                ClusterNumber::OutsideFlow => {
                    map.insert(cite_id, (Position::First, None));
                }
            }
        }

        match cluster.number {
            ClusterNumber::Note(n) => {
                let n = n.note_number();
                if last_note_num != Some(n) {
                    last_note_num = Some(n);
                    clusters_in_last_note.clear();
                }
                clusters_in_last_note.push(cluster.id);
                prev_note = Some(cluster);
            }
            ClusterNumber::InText(_) => {
                prev_in_text = Some(cluster);
            }
            ClusterNumber::OutsideFlow => {}
        }
    }

    Arc::new(map)
}

pub(crate) fn cite_position(db: &dyn IrDatabase, key: CiteId) -> (Position, Option<u32>) {
    if let Some(x) = db.cite_positions().get(&key) {
        *x
    } else {
        // Assume this cite is a ghost cite.
        (Position::Subsequent, None)
    }
}

pub(crate) fn ref_first_note_numbers(
    db: &dyn IrDatabase,
) -> Arc<FnvHashMap<Atom, SmallVec<[u32; 2]>>> {
    let clusters = db.clusters_cites_sorted();
    let positions = db.cite_positions();
    let mut map: FnvHashMap<Atom, SmallVec<[u32; 2]>> = FnvHashMap::default();
    for cluster in clusters.iter() {
        if let ClusterNumber::Note(intra) = cluster.number {
            let note_num = intra.note_number();
            for &cite_id in cluster.cites.iter() {
                if matches!(positions.get(&cite_id), Some((Position::First, _))) {
                    let cite = cite_id.lookup(db);
                    let entry = map.entry(cite.ref_id.clone()).or_default();
                    if !entry.contains(&note_num) {
                        entry.push(note_num);
                    }
                }
            }
        }
    }
    Arc::new(map)
}

pub(crate) fn intext(db: &dyn IrDatabase, id: CiteId) -> Option<Arc<IrGen>> {
    let style = db.style();
    style.intext.as_ref().map(|intext| {
        let style;
        let locale;
        let cite;
        let refr;
        let ctx;
        preamble!(style, locale, cite, refr, ctx, db, id, None);
        let mut state = IrState::new();
        let mut arena = IrArena::new();
        let root = intext.intermediate(db, &mut state, &ctx, &mut arena);
        // disambiguation cannot be done on <intext>
        let irgen = IrGen::new(IrTree::new(root, arena), state, true);
        Arc::new(irgen)
    })
}

#[cfg(test)]
#[path = "kani_cite_positions.rs"]
mod kani_cite_positions;

#[cfg(test)]
mod phase6_audit_tests {
    use super::*;
    use crate::test::MockProcessor;
    use citeproc_io::{Date, DateOrRange, Locator, Locators, Name, PersonName, Reference};
    use csl::{CslType, DateVariable, LocatorType, NameForm, NameVariable, Variable};

    fn mk_person(family: &str, given: &str) -> Name {
        Name::Person(PersonName {
            family: Some(family.into()),
            given: Some(given.into()),
            is_latin_cyrillic: true,
            ..Default::default()
        })
    }

    fn mk_note_style(near_note_distance: u32) -> String {
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
  <citation near-note-distance="{}">
    <layout delimiter="; ">
      <text variable="title"/>
      <!-- a position test puts the style in citeproc-js CSL.POSITION mode (tracks_position) -->
      <choose><if position="first"><text value=""/></if></choose>
    </layout>
  </citation>
</style>"#,
            near_note_distance
        )
    }

    fn mk_basic_ref(id: &str, title: &str) -> Reference {
        let mut r = Reference::empty(id.into(), CslType::Book);
        r.ordinary.insert(Variable::Title, title.into());
        r
    }

    #[test]
    fn test_positions_near_note_tracks_last_seen() {
        let mut db = MockProcessor::new();
        db.set_style_text(&mk_note_style(5));
        db.insert_references(vec![mk_basic_ref("a", "A"), mk_basic_ref("b", "B")]);
        let clusters = vec![
            (ClusterId::new(1), ClusterNumber::Note(IntraNote::Single(1)), vec![Cite::basic("a")]),
            (ClusterId::new(2), ClusterNumber::Note(IntraNote::Single(5)), vec![Cite::basic("b")]),
            (ClusterId::new(3), ClusterNumber::Note(IntraNote::Single(6)), vec![Cite::basic("a")]),
            (ClusterId::new(4), ClusterNumber::Note(IntraNote::Single(8)), vec![Cite::basic("b")]),
            // 10 - 1 = 9 > 5 (first_seen), but 10 - 6 = 4 <= 5 (last_seen) => NearNote with FRNN 1!
            (ClusterId::new(5), ClusterNumber::Note(IntraNote::Single(10)), vec![Cite::basic("a")]),
            (ClusterId::new(6), ClusterNumber::Note(IntraNote::Single(12)), vec![Cite::basic("b")]),
            // 17 - 10 = 7 > 5 (last_seen) => FarNote with FRNN 1!
            (ClusterId::new(7), ClusterNumber::Note(IntraNote::Single(17)), vec![Cite::basic("a")]),
        ];
        db.init_clusters(clusters);
        db.set_clusters_ordered(Arc::new((1..=7).map(ClusterId::new).collect()));

        let poss = db.cite_positions();
        let c = |n: u32| db.cluster_cites(ClusterId::new(n))[0];
        assert_eq!(poss[&c(1)], (Position::First, None));
        assert_eq!(poss[&c(3)], (Position::NearNote, Some(1)));
        assert_eq!(poss[&c(5)], (Position::NearNote, Some(1)));
        assert_eq!(poss[&c(7)], (Position::FarNote, Some(1)));
    }

    #[test]
    fn test_positions_no_ibid_across_intervening_prose_footnote() {
        let mut db = MockProcessor::new();
        db.set_style_text(&mk_note_style(5));
        db.insert_references(vec![mk_basic_ref("a", "A")]);
        // Note 2 is a prose footnote (no cluster) between note 1 and note 3.
        db.init_clusters(vec![
            (ClusterId::new(1), ClusterNumber::Note(IntraNote::Single(1)), vec![Cite::basic("a")]),
            (ClusterId::new(2), ClusterNumber::Note(IntraNote::Single(3)), vec![Cite::basic("a")]),
            (ClusterId::new(3), ClusterNumber::Note(IntraNote::Single(4)), vec![Cite::basic("a")]),
        ]);
        db.set_clusters_ordered(Arc::new(vec![
            ClusterId::new(1),
            ClusterId::new(2),
            ClusterId::new(3),
        ]));

        let poss = db.cite_positions();
        let c = |n: u32| db.cluster_cites(ClusterId::new(n))[0];
        assert_eq!(poss[&c(1)], (Position::First, None));
        // Must NOT be Ibid across intervening note 2!
        assert_eq!(poss[&c(2)], (Position::NearNote, Some(1)));
        // Consecutive note 3 -> 4 IS IbidNear.
        assert_eq!(poss[&c(3)], (Position::IbidNear, Some(1)));
    }

    #[test]
    fn test_positions_same_note_suppresses_frnn() {
        let mut db = MockProcessor::new();
        db.set_style_text(&mk_note_style(5));
        db.insert_references(vec![mk_basic_ref("a", "A"), mk_basic_ref("b", "B")]);
        db.init_clusters(vec![
            (
                ClusterId::new(1),
                ClusterNumber::Note(IntraNote::Multi(2, 1)),
                vec![Cite::basic("a"), Cite::basic("b"), Cite::basic("a")],
            ),
            (
                ClusterId::new(2),
                ClusterNumber::Note(IntraNote::Multi(2, 2)),
                vec![Cite::basic("a")],
            ),
            (
                ClusterId::new(3),
                ClusterNumber::Note(IntraNote::Single(3)),
                vec![Cite::basic("b")],
            ),
        ]);
        db.set_clusters_ordered(Arc::new(vec![
            ClusterId::new(1),
            ClusterId::new(2),
            ClusterId::new(3),
        ]));

        let poss = db.cite_positions();
        let c1 = db.cluster_cites(ClusterId::new(1));
        let c2 = db.cluster_cites(ClusterId::new(2));
        let c3 = db.cluster_cites(ClusterId::new(3));
        assert_eq!(poss[&c1[0]], (Position::First, None));
        assert_eq!(poss[&c1[1]], (Position::First, None));
        // Second cite of "a" in the same note 2 suppresses FRNN (None, not Some(2)).
        assert_eq!(poss[&c1[2]], (Position::NearNote, None));
        // Separate cluster in same note 2 following "a" is IbidNear with suppressed FRNN.
        assert_eq!(poss[&c2[0]], (Position::IbidNear, None));
        // Next note 3 gets FRNN Some(2).
        assert_eq!(poss[&c3[0]], (Position::NearNote, Some(2)));
    }

    #[test]
    fn test_positions_same_note_multi_cluster_ibid() {
        let mut db = MockProcessor::new();
        db.set_style_text(&mk_note_style(5));
        db.insert_references(vec![mk_basic_ref("a", "A"), mk_basic_ref("b", "B")]);
        let mut b_with_loc = Cite::basic("b");
        b_with_loc.locators = Some(Locators::Single(Locator {
            locator: citeproc_io::NumberLike::Str("5".into()),
            loc_type: LocatorType::Page,
        }));
        db.init_clusters(vec![
            (ClusterId::new(1), ClusterNumber::Note(IntraNote::Single(1)), vec![Cite::basic("a")]),
            (
                ClusterId::new(2),
                ClusterNumber::Note(IntraNote::Multi(4, 1)),
                vec![Cite::basic("a"), Cite::basic("b")],
            ),
            (
                ClusterId::new(3),
                ClusterNumber::Note(IntraNote::Multi(4, 2)),
                vec![b_with_loc],
            ),
            (
                ClusterId::new(4),
                ClusterNumber::Note(IntraNote::Multi(4, 3)),
                vec![Cite::basic("a")],
            ),
            (
                ClusterId::new(5),
                ClusterNumber::Note(IntraNote::Single(5)),
                vec![Cite::basic("a")],
            ),
        ]);
        db.set_clusters_ordered(Arc::new((1..=5).map(ClusterId::new).collect()));

        let poss = db.cite_positions();
        let c2 = db.cluster_cites(ClusterId::new(2));
        let c3 = db.cluster_cites(ClusterId::new(3));
        let c4 = db.cluster_cites(ClusterId::new(4));
        let c5 = db.cluster_cites(ClusterId::new(5));
        assert_eq!(poss[&c2[0]], (Position::NearNote, Some(1)));
        assert_eq!(poss[&c2[1]], (Position::First, None));
        // Same-note multi-cluster matches prev_cluster.cites.last() == "b" with new locator.
        assert_eq!(poss[&c3[0]], (Position::IbidWithLocatorNear, None));
        // Prev cluster in same note ended with "b", so "a" is NearNote (not ibid), FRNN Some(1).
        assert_eq!(poss[&c4[0]], (Position::NearNote, Some(1)));
        // Note 4 had mixed items (a and b), so note 5 is NearNote (not ibid).
        assert_eq!(poss[&c5[0]], (Position::NearNote, Some(1)));
    }

    #[test]
    fn test_positions_non_monotonic_note_reset() {
        let mut db = MockProcessor::new();
        db.set_style_text(&mk_note_style(5));
        db.insert_references(vec![mk_basic_ref("a", "A"), mk_basic_ref("b", "B")]);
        // Chapter 1: notes 1, 2, 5; Chapter 2 restarts at notes 1, 2, 3.
        db.init_clusters(vec![
            (ClusterId::new(1), ClusterNumber::Note(IntraNote::Single(1)), vec![Cite::basic("a")]),
            (ClusterId::new(2), ClusterNumber::Note(IntraNote::Single(2)), vec![Cite::basic("a")]),
            (ClusterId::new(3), ClusterNumber::Note(IntraNote::Single(5)), vec![Cite::basic("b")]),
            (ClusterId::new(4), ClusterNumber::Note(IntraNote::Single(1)), vec![Cite::basic("a")]),
            (ClusterId::new(5), ClusterNumber::Note(IntraNote::Single(2)), vec![Cite::basic("a")]),
            (ClusterId::new(6), ClusterNumber::Note(IntraNote::Single(3)), vec![Cite::basic("b")]),
        ]);
        db.set_clusters_ordered(Arc::new((1..=6).map(ClusterId::new).collect()));

        let poss = db.cite_positions();
        let c = |n: u32| db.cluster_cites(ClusterId::new(n))[0];
        assert_eq!(poss[&c(1)], (Position::First, None));
        assert_eq!(poss[&c(2)], (Position::IbidNear, Some(1)));
        assert_eq!(poss[&c(3)], (Position::First, None));
        // After note number dropped from 5 -> 1, tracking resets cleanly.
        assert_eq!(poss[&c(4)], (Position::First, None));
        assert_eq!(poss[&c(5)], (Position::IbidNear, Some(1)));
        assert_eq!(poss[&c(6)], (Position::First, None));
    }

    #[test]
    fn test_year_suffix_prevents_disambiguate_true_conditional() {
        let mut db = MockProcessor::new();
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation disambiguate-add-year-suffix="true">
    <layout delimiter="; ">
      <group delimiter=" ">
        <names variable="author"><name form="short"/></names>
        <date variable="issued"><date-part name="year"/></date>
      </group>
      <choose>
        <if disambiguate="true">
          <text variable="title" prefix=", "/>
        </if>
      </choose>
    </layout>
  </citation>
</style>"#,
        );
        let mk = |id: &str, title: &str| {
            let mut r = Reference::empty(id.into(), CslType::Interview);
            r.ordinary.insert(Variable::Title, title.into());
            r.name.insert(NameVariable::Author, vec![mk_person("Smith", "Jane")]);
            r.date
                .insert(DateVariable::Issued, DateOrRange::Single(Date::new(2020, 0, 0)));
            r
        };
        db.insert_references(vec![mk("r1", "Alpha"), mk("r2", "Beta")]);
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("r1"), Cite::basic("r2")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));

        let out = db.built_cluster(ClusterId::new(1));
        assert_eq!(out.as_str(), "Smith 2020a; Smith 2020b");
    }

    #[test]
    fn test_givenname_disamb_prevents_disambiguate_true_conditional() {
        let mut db = MockProcessor::new();
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation disambiguate-add-givenname="true" givenname-disambiguation-rule="by-cite">
    <layout delimiter="; ">
      <group delimiter=" ">
        <names variable="author"><name form="short"/></names>
        <date variable="issued"><date-part name="year"/></date>
      </group>
      <choose>
        <if disambiguate="true">
          <text variable="title" prefix=", "/>
        </if>
      </choose>
    </layout>
  </citation>
</style>"#,
        );
        let mk = |id: &str, given: &str, title: &str| {
            let mut r = Reference::empty(id.into(), CslType::Book);
            r.ordinary.insert(Variable::Title, title.into());
            r.name.insert(NameVariable::Author, vec![mk_person("Smith", given)]);
            r.date
                .insert(DateVariable::Issued, DateOrRange::Single(Date::new(2020, 0, 0)));
            r
        };
        db.insert_references(vec![mk("r1", "Alice", "Alpha"), mk("r2", "Bob", "Beta")]);
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("r1"), Cite::basic("r2")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));

        let out = db.built_cluster(ClusterId::new(1));
        assert_eq!(out.as_str(), "Alice Smith 2020; Bob Smith 2020");
    }

    #[test]
    fn test_bib_disambiguate_true_expands_directly() {
        let mut db = MockProcessor::new();
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation>
    <layout delimiter="; ">
      <group delimiter=" ">
        <names variable="author"><name form="short"/></names>
        <date variable="issued"><date-part name="year"/></date>
      </group>
      <choose>
        <if disambiguate="true">
          <text variable="title" prefix=", "/>
        </if>
      </choose>
    </layout>
  </citation>
  <bibliography>
    <layout suffix=".">
      <group delimiter=" ">
        <names variable="author"><name/></names>
        <date variable="issued"><date-part name="year"/></date>
      </group>
      <choose>
        <if disambiguate="true">
          <text variable="title" prefix=" [DISAMB: " suffix="]"/>
        </if>
      </choose>
    </layout>
  </bibliography>
</style>"#,
        );
        let mk = |id: &str, family: &str, year: i32, title: &str| {
            let mut r = Reference::empty(id.into(), CslType::Book);
            r.ordinary.insert(Variable::Title, title.into());
            r.name.insert(NameVariable::Author, vec![mk_person(family, "Jane")]);
            r.date
                .insert(DateVariable::Issued, DateOrRange::Single(Date::new(year, 0, 0)));
            r
        };
        db.insert_references(vec![
            mk("s1", "Smith", 2020, "Alpha"),
            mk("s2", "Smith", 2020, "Beta"),
            mk("j1", "Jones", 2021, "Gamma"),
        ]);
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("s1"), Cite::basic("s2"), Cite::basic("j1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));

        let bib = db.get_bibliography_map();
        assert_eq!(bib[&Atom::from("s1")].as_str(), "Jane Smith 2020 [DISAMB: Alpha].");
        assert_eq!(bib[&Atom::from("s2")].as_str(), "Jane Smith 2020 [DISAMB: Beta].");
        // Unambiguous Jones must NOT expand <if disambiguate="true"> in bibliography.
        assert_eq!(bib[&Atom::from("j1")].as_str(), "Jane Jones 2021.");
    }

    #[test]
    fn test_unique_name_configurations_substitute_own_name_merges_from_ctx_name() {
        let mut db = MockProcessor::new();
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation>
    <layout>
      <names variable="author">
        <name form="short"/>
        <substitute>
          <names variable="editor">
            <name initialize-with=". "/>
          </names>
        </substitute>
      </names>
    </layout>
  </citation>
</style>"#,
        );
        let configs = db.unique_name_configurations();
        let editor_cfg = configs
            .iter()
            .find(|(var, _)| *var == NameVariable::Editor)
            .expect("editor config should be collected");
        // Substitute <names variable="editor"> has its own <name>, so it merges from
        // style.name_citation() (NOT inheriting `form="short"` from outer author <name>).
        assert_ne!(editor_cfg.1.form, Some(NameForm::Short));
        assert_eq!(editor_cfg.1.initialize_with.as_deref(), Some(". "));
    }

    #[test]
    fn test_sas_three_consecutive_substituted_and_et_al_mismatch() {
        let mut db = MockProcessor::new();
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation><layout><text variable="title"/></layout></citation>
  <bibliography subsequent-author-substitute="---" et-al-min="3" et-al-use-first="2">
    <layout suffix=".">
      <group delimiter=". ">
        <names variable="author">
          <name/>
          <substitute>
            <text variable="container-title"/>
          </substitute>
        </names>
        <text variable="title"/>
      </group>
    </layout>
  </bibliography>
</style>"#,
        );
        let mk_anon = |id: &str, title: &str| {
            let mut r = Reference::empty(id.into(), CslType::ArticleNewspaper);
            r.ordinary.insert(Variable::ContainerTitle, "The Times".into());
            r.ordinary.insert(Variable::Title, title.into());
            r
        };
        let mut r_three = Reference::empty("r3a".into(), CslType::Book);
        r_three.ordinary.insert(Variable::Title, "Three Authors".into());
        r_three.name.insert(
            NameVariable::Author,
            vec![
                mk_person("Smith", "A"),
                mk_person("Jones", "B"),
                mk_person("Brown", "C"),
            ],
        );
        let mut r_two = Reference::empty("r2a".into(), CslType::Book);
        r_two.ordinary.insert(Variable::Title, "Two Authors".into());
        r_two.name.insert(
            NameVariable::Author,
            vec![mk_person("Smith", "A"), mk_person("Jones", "B")],
        );
        db.insert_references(vec![
            mk_anon("t1", "First"),
            mk_anon("t2", "Second"),
            mk_anon("t3", "Third"),
            r_three,
            r_two,
        ]);
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![
                Cite::basic("t1"),
                Cite::basic("t2"),
                Cite::basic("t3"),
                Cite::basic("r3a"),
                Cite::basic("r2a"),
            ],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));

        let bib = db.get_bibliography_map();
        assert_eq!(bib[&Atom::from("t1")].as_str(), "The Times. First.");
        assert_eq!(bib[&Atom::from("t2")].as_str(), "---. Second.");
        // 3rd consecutive substituted non-name entry must ALSO be substituted (not alternate).
        assert_eq!(bib[&Atom::from("t3")].as_str(), "---. Third.");
        // `A Smith, B Jones, et al.` followed by `A Smith, B Jones` must NOT substitute.
        assert!(bib[&Atom::from("r3a")].contains("et al."));
        assert!(
            !bib[&Atom::from("r2a")].starts_with("---"),
            "Smith & Jones must not match Smith, Jones, et al.: got {}",
            bib[&Atom::from("r2a")]
        );
    }

    #[test]
    fn test_frnn_disambiguates_distinct_first_reference_notes_oscola() {
        // Reproduces `zinc/oscola/citation`: two works by Brandt & Ruiz first cited in
        // DIFFERENT notes (note 2 vs note 4) must NOT trigger `<if disambiguate="true">`
        // on subsequent cites referencing `(n 2)`, while two works first cited in the SAME
        // note (note 1) DO collide and trigger `<if disambiguate="true">`.
        let mut db = MockProcessor::new();
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
  <citation>
    <layout delimiter="; " suffix=".">
      <choose>
        <if position="subsequent">
          <group delimiter=" ">
            <group delimiter=", ">
              <names variable="author"><name form="short" and="text"/></names>
              <choose>
                <if disambiguate="true">
                  <text variable="title" quotes="true"/>
                </if>
              </choose>
            </group>
            <text variable="first-reference-note-number" prefix="(n " suffix=")"/>
          </group>
        </if>
        <else>
          <group delimiter=", ">
            <names variable="author"><name and="text"/></names>
            <text variable="title" quotes="true"/>
          </group>
        </else>
      </choose>
    </layout>
  </citation>
</style>"#,
        );
        let mk = |id: &str, authors: Vec<Name>, title: &str| {
            let mut r = Reference::empty(id.into(), CslType::ArticleJournal);
            r.name.insert(NameVariable::Author, authors);
            r.ordinary.insert(Variable::Title, title.into());
            r
        };
        db.insert_references(vec![
            mk("same1", vec![mk_person("Doe", "John")], "First Same"),
            mk("same2", vec![mk_person("Doe", "John")], "Second Same"),
            mk(
                "br1",
                vec![mk_person("Brandt", "Lars"), mk_person("Ruiz", "Marisol")],
                "Renal Outcomes",
            ),
            mk(
                "br2",
                vec![mk_person("Brandt", "Lars"), mk_person("Ruiz", "Marisol")],
                "Cardiac Outcomes",
            ),
        ]);
        db.init_clusters(vec![
            (
                ClusterId::new(1),
                ClusterNumber::Note(IntraNote::Single(1)),
                vec![Cite::basic("same1"), Cite::basic("same2")],
            ),
            (
                ClusterId::new(2),
                ClusterNumber::Note(IntraNote::Single(2)),
                vec![Cite::basic("br1")],
            ),
            (
                ClusterId::new(3),
                ClusterNumber::Note(IntraNote::Single(3)),
                vec![Cite::basic("br1")],
            ),
            (
                ClusterId::new(4),
                ClusterNumber::Note(IntraNote::Single(4)),
                vec![Cite::basic("br1"), Cite::basic("br2")],
            ),
            (
                ClusterId::new(5),
                ClusterNumber::Note(IntraNote::Single(5)),
                vec![Cite::basic("same1")],
            ),
        ]);
        db.set_clusters_ordered(Arc::new((1..=5).map(ClusterId::new).collect()));

        assert_eq!(
            db.built_cluster(ClusterId::new(3)).as_str(),
            "Brandt and Ruiz (n 2)."
        );
        assert_eq!(
            db.built_cluster(ClusterId::new(4)).as_str(),
            "Brandt and Ruiz (n 2); Lars Brandt and Marisol Ruiz, \u{201C}Cardiac Outcomes.\u{201D}"
        );
        // Same-note first references DO still disambiguate (`Backref2` invariant).
        assert_eq!(
            db.built_cluster(ClusterId::new(5)).as_str(),
            "Doe, \u{201C}First Same\u{201D} (n 1)."
        );
    }

    #[test]
    fn test_by_cite_givenname_expands_bibliography_and_first_note_cites() {
        // Reproduces `antarctic-science/bibliography` (`Ahmed, Omar.` vs `Ahmed, O.`)
        // and `archiv-fur-die-civilistische-praxis` (citation + bibliography expansion).
        let mut db = MockProcessor::new();
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation disambiguate-add-givenname="true">
    <layout prefix="(" suffix=")" delimiter="; ">
      <group delimiter=" ">
        <names variable="author"><name form="short"/></names>
        <date variable="issued"><date-part name="year"/></date>
      </group>
    </layout>
  </citation>
  <bibliography>
    <sort><key variable="author"/></sort>
    <layout suffix=".">
      <group delimiter=". ">
        <names variable="author">
          <name name-as-sort-order="all" sort-separator=", " initialize-with="."/>
        </names>
        <date variable="issued"><date-part name="year"/></date>
      </group>
    </layout>
  </bibliography>
</style>"#,
        );
        let mk = |id: &str, family: &str, given: &str, year: i32| {
            let mut r = Reference::empty(id.into(), CslType::ArticleJournal);
            r.name
                .insert(NameVariable::Author, vec![mk_person(family, given)]);
            r.date
                .insert(DateVariable::Issued, DateOrRange::Single(Date::new(year, 0, 0)));
            r
        };
        db.insert_references(vec![
            mk("a1", "Ahmed", "Sara", 2016),
            mk("a2", "Ahmed", "Omar", 2016),
            mk("p1", "Patel", "Nisha", 2013),
        ]);
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("a1"), Cite::basic("a2"), Cite::basic("p1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));

        let bib = db.get_bibliography_map();
        assert_eq!(bib[&Atom::from("a1")].as_str(), "Ahmed, Sara. 2016.");
        assert_eq!(bib[&Atom::from("a2")].as_str(), "Ahmed, Omar. 2016.");
        assert_eq!(bib[&Atom::from("p1")].as_str(), "Patel, N. 2013.");
    }

    #[test]
    fn test_primary_name_with_initials_without_initialize_with_expands_initials() {
        // Reproduces `drug-development-research`: `givenname-disambiguation-rule="primary-name-with-initials"`
        // on `<name form="short"/>` (without `initialize-with`) expands to `S Ahmed` / `O Ahmed`
        // instead of falling through to year suffixes `2016a` / `2016b`.
        let mut db = MockProcessor::new();
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation disambiguate-add-givenname="true" disambiguate-add-year-suffix="true" givenname-disambiguation-rule="primary-name-with-initials">
    <layout prefix="[" suffix="]" delimiter="; ">
      <group delimiter=" ">
        <names variable="author"><name form="short"/></names>
        <date variable="issued"><date-part name="year"/></date>
      </group>
    </layout>
  </citation>
</style>"#,
        );
        let mk = |id: &str, given: &str| {
            let mut r = Reference::empty(id.into(), CslType::ArticleJournal);
            r.name
                .insert(NameVariable::Author, vec![mk_person("Ahmed", given)]);
            r.date
                .insert(DateVariable::Issued, DateOrRange::Single(Date::new(2016, 0, 0)));
            r
        };
        db.insert_references(vec![mk("a1", "Sara"), mk("a2", "Omar")]);
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("a1"), Cite::basic("a2")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));

        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "[S Ahmed 2016; O Ahmed 2016]"
        );
    }

    #[test]
    fn test_by_cite_givenname_mirroring_levels_and_positional_blocks() {
        // 1. `nys-nydanske-sprogstudier` pattern: `<style initialize-with=".">` + citation
        // `<name form="short" initialize="false"/>` disambiguates at citeproc-js level 1,
        // so bibliography `<name/>` (default level 1) remains `Ahmed, O.` rather than `Ahmed, Omar.`.
        let mut db = MockProcessor::new();
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0" initialize-with=".">
  <citation disambiguate-add-givenname="true" disambiguate-add-year-suffix="true">
    <layout prefix="(" suffix=")" delimiter=", ">
      <group delimiter=" ">
        <names variable="author"><name form="short" initialize="false"/></names>
        <date variable="issued"><date-part name="year"/></date>
      </group>
    </layout>
  </citation>
  <bibliography>
    <layout suffix=".">
      <names variable="author"><name name-as-sort-order="first"/></names>
    </layout>
  </bibliography>
</style>"#,
        );
        let mk = |id: &str, given: &str| {
            let mut r = Reference::empty(id.into(), CslType::ArticleJournal);
            r.name
                .insert(NameVariable::Author, vec![mk_person("Ahmed", given)]);
            r.date
                .insert(DateVariable::Issued, DateOrRange::Single(Date::new(2016, 0, 0)));
            r
        };
        db.insert_references(vec![mk("a1", "Sara"), mk("a2", "Omar")]);
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("a1"), Cite::basic("a2")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(Sara Ahmed 2016, Omar Ahmed 2016)"
        );
        let bib = db.get_bibliography_map();
        assert_eq!(bib[&Atom::from("a1")].as_str(), "Ahmed, S.");
        assert_eq!(bib[&Atom::from("a2")].as_str(), "Ahmed, O.");

        // 2. Positional-only mirroring + level 1 without `initialize-with` on bib block 0
        // (`leidraad` + `deutsches-archaologisches-institut` pattern):
        // citation has `initialize-with="."` -> level 1; bib block 0 omits `initialize-with` ->
        // full given name `Sara Ahmed`, while bib block 1 stays initialized `S. Ahmed`.
        let mut db2 = MockProcessor::new();
        db2.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation initialize-with="." disambiguate-add-givenname="true" disambiguate-add-year-suffix="true">
    <layout delimiter="; ">
      <group delimiter=" ">
        <names variable="author"><name form="short"/></names>
        <date variable="issued"><date-part name="year"/></date>
      </group>
    </layout>
  </citation>
  <bibliography>
    <layout>
      <names variable="author" suffix=" | "><name form="short"/></names>
      <names variable="author"><name form="long" initialize-with="."/></names>
    </layout>
  </bibliography>
</style>"#,
        );
        db2.insert_references(vec![mk("a1", "Sara"), mk("a2", "Omar")]);
        db2.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("a1"), Cite::basic("a2")],
        )]);
        db2.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        let bib2 = db2.get_bibliography_map();
        assert_eq!(bib2[&Atom::from("a1")].as_str(), "Sara Ahmed | S. Ahmed");
        assert_eq!(bib2[&Atom::from("a2")].as_str(), "Omar Ahmed | O. Ahmed");
    }

    #[test]
    fn test_add_names_mirrored_onto_bibliography_with_et_al() {
        let mut db = MockProcessor::new();
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation et-al-min="4" et-al-use-first="1" disambiguate-add-names="true" disambiguate-add-year-suffix="true">
    <layout prefix="(" suffix=")" delimiter="; ">
      <group delimiter=", ">
        <names variable="author"><name form="short" delimiter=", "/></names>
        <date variable="issued"><date-part name="year"/></date>
      </group>
    </layout>
  </citation>
  <bibliography et-al-min="4" et-al-use-first="1">
    <layout suffix=".">
      <names variable="author"><name name-as-sort-order="all" initialize-with="." delimiter=", "/></names>
    </layout>
  </bibliography>
</style>"#,
        );
        let mk = |id: &str, authors: &[(&str, &str)], year: i32| {
            let mut r = Reference::empty(id.into(), CslType::ArticleJournal);
            r.name.insert(
                NameVariable::Author,
                authors.iter().map(|(f, g)| mk_person(f, g)).collect(),
            );
            r.date
                .insert(DateVariable::Issued, DateOrRange::Single(Date::new(year, 0, 0)));
            r
        };
        db.insert_references(vec![
            mk("p1", &[("Patel", "Nisha"), ("Brown", "Alice"), ("Chen", "Li"), ("Davis", "Sam")], 2020),
            mk("p2", &[("Patel", "Nisha"), ("Green", "Bob"), ("Chen", "Li"), ("Davis", "Sam")], 2020),
            mk("p3", &[("Smith", "Jane"), ("Brown", "Alice"), ("Chen", "Li"), ("Davis", "Sam")], 2021),
        ]);
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("p1"), Cite::basic("p2"), Cite::basic("p3")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));

        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(Patel, Brown, et al., 2020; Patel, Green, et al., 2020; Smith et al., 2021)"
        );
        let bib = db.get_bibliography_map();
        assert_eq!(bib[&Atom::from("p1")].as_str(), "Patel, N., Brown, A., et al.");
        assert_eq!(bib[&Atom::from("p2")].as_str(), "Patel, N., Green, B., et al.");
        assert_eq!(bib[&Atom::from("p3")].as_str(), "Smith, J. et al.");
    }

    #[test]
    fn test_intext_ibid_checks_immediately_preceding_cite_in_multi_item_cluster() {
        let mut db = MockProcessor::new();
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation>
    <layout prefix="(" suffix=")" delimiter="; ">
      <choose>
        <if position="ibid-with-locator">
          <group delimiter=", ">
            <text term="ibid"/>
            <text variable="locator" prefix="p. "/>
          </group>
        </if>
        <else>
          <group delimiter=", ">
            <text variable="title"/>
            <text variable="locator" prefix="p. "/>
          </group>
        </else>
      </choose>
    </layout>
  </citation>
</style>"#,
        );
        db.insert_references(vec![mk_basic_ref("a", "Alpha"), mk_basic_ref("b", "Beta")]);
        let mut b_p45 = Cite::basic("b");
        b_p45.locators = Some(Locators::Single(Locator {
            locator: citeproc_io::NumberLike::Str("45".into()),
            loc_type: LocatorType::Page,
        }));
        let mut b_p48 = Cite::basic("b");
        b_p48.locators = Some(Locators::Single(Locator {
            locator: citeproc_io::NumberLike::Str("48".into()),
            loc_type: LocatorType::Page,
        }));
        db.init_clusters(vec![
            (ClusterId::new(1), ClusterNumber::InText(1), vec![Cite::basic("a"), b_p45]),
            (ClusterId::new(2), ClusterNumber::InText(2), vec![b_p48]),
        ]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1), ClusterId::new(2)]));
        assert_eq!(db.built_cluster(ClusterId::new(2)).as_str(), "(ibid., p. 48)");
    }

    #[test]
    fn test_affixed_unresolved_disambiguate_true_macro_still_triggers_disambiguation() {
        // Reproduces `journal-of-political-philosophy`: `<text macro="title-short" prefix=", "/>`
        // where `title-short` is empty until `disambiguate="true"` must not emit a phantom `", "`
        // edge before disambiguation.
        let mut db = MockProcessor::new();
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
  <macro name="title-short">
    <choose>
      <if disambiguate="true">
        <text variable="title"/>
      </if>
    </choose>
  </macro>
  <citation disambiguate-add-givenname="true">
    <layout suffix="." delimiter="; ">
      <choose>
        <if position="subsequent">
          <names variable="author"><name form="short" and="text"/></names>
          <text macro="title-short" prefix=", "/>
          <text value="op. cit." prefix=" "/>
        </if>
        <else>
          <group delimiter=", ">
            <names variable="author"><name and="text"/></names>
            <text variable="title"/>
          </group>
        </else>
      </choose>
    </layout>
  </citation>
</style>"#,
        );
        let mk = |id: &str, title: &str| {
            let mut r = Reference::empty(id.into(), CslType::ArticleJournal);
            r.name
                .insert(NameVariable::Author, vec![mk_person("Brandt", "Lars")]);
            r.ordinary.insert(Variable::Title, title.into());
            r
        };
        db.insert_references(vec![mk("r1", "Renal outcomes"), mk("r2", "Cardiac outcomes")]);
        db.init_clusters(vec![
            (
                ClusterId::new(1),
                ClusterNumber::Note(IntraNote::Single(1)),
                vec![Cite::basic("r1"), Cite::basic("r2")],
            ),
            (
                ClusterId::new(2),
                ClusterNumber::Note(IntraNote::Single(2)),
                vec![Cite::basic("r1")],
            ),
        ]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1), ClusterId::new(2)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(2)).as_str(),
            "Brandt, Renal outcomes op. cit."
        );
    }

    #[test]
    fn test_phase9_disambiguate_true_fresh_state_does_not_leak_else_suppressions() {
        // Reproduces `law-citation-manual` (locator suppressed in `<else>`) and
        // `universitat-bern-institut-fur-theaterwissenschaft` (substituted `author` suppressed in `<else>`).
        let mut db = MockProcessor::new();
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
  <macro name="primary">
    <names variable="composer">
      <name form="short" and="text"/>
      <substitute>
        <names variable="author"/>
        <text variable="title"/>
      </substitute>
    </names>
  </macro>
  <citation>
    <layout suffix="." delimiter="; ">
      <choose>
        <if position="subsequent">
          <choose>
            <if disambiguate="true">
              <group delimiter=", ">
                <group delimiter=": ">
                  <text macro="primary"/>
                  <text variable="title"/>
                </group>
                <text variable="locator" prefix="p. "/>
              </group>
            </if>
            <else>
              <group delimiter=", ">
                <text macro="primary"/>
                <text variable="locator" prefix="p. "/>
              </group>
            </else>
          </choose>
        </if>
        <else>
          <group delimiter=", ">
            <text macro="primary"/>
            <text variable="title"/>
          </group>
        </else>
      </choose>
    </layout>
  </citation>
</style>"#,
        );
        let mk = |id: &str, title: &str| {
            let mut r = Reference::empty(id.into(), CslType::ArticleJournal);
            r.name.insert(
                NameVariable::Author,
                vec![mk_person("Brandt", "Lars"), mk_person("Ruiz", "Marisol")],
            );
            r.ordinary.insert(Variable::Title, title.into());
            r
        };
        db.insert_references(vec![mk("r1", "Renal outcomes"), mk("r2", "Cardiac outcomes")]);
        let mut c2 = Cite::basic("r1");
        c2.locators = Some(citeproc_io::Locators::Single(citeproc_io::Locator {
            locator: citeproc_io::NumberLike::Str("48".into()),
            loc_type: csl::LocatorType::Page,
        }));
        db.init_clusters(vec![
            (
                ClusterId::new(1),
                ClusterNumber::Note(IntraNote::Single(1)),
                vec![Cite::basic("r1"), Cite::basic("r2")],
            ),
            (
                ClusterId::new(2),
                ClusterNumber::Note(IntraNote::Single(2)),
                vec![c2],
            ),
        ]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1), ClusterId::new(2)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(2)).as_str(),
            "Brandt and Ruiz: Renal outcomes, p. 48."
        );
    }

    #[test]
    fn test_phase9_multiple_explicit_year_suffix_hooks_all_render() {
        // Reproduces `journal-of-universal-computer-science/bibliography`:
        // every explicit `<text variable="year-suffix"/>` in a layout must render the suffix.
        let mut db = MockProcessor::new();
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation disambiguate-add-year-suffix="true">
    <layout prefix="[" suffix="]">
      <names variable="author"><name form="short"/></names>
      <date variable="issued" prefix=", "><date-part name="year"/></date>
      <text variable="year-suffix"/>
    </layout>
  </citation>
  <bibliography>
    <sort>
      <key variable="author"/>
      <key variable="title"/>
    </sort>
    <layout>
      <group prefix="[" suffix="] ">
        <names variable="author"><name form="short"/></names>
        <date variable="issued" prefix=", "><date-part name="year"/></date>
        <text variable="year-suffix"/>
      </group>
      <text variable="title"/>
      <group prefix=" (" suffix=")">
        <date variable="issued"><date-part name="year"/></date>
        <text variable="year-suffix"/>
      </group>
    </layout>
  </bibliography>
</style>"#,
        );
        let mk = |id: &str, title: &str| {
            let mut r = Reference::empty(id.into(), CslType::ArticleJournal);
            r.name
                .insert(NameVariable::Author, vec![mk_person("Ahmed", "Omar")]);
            r.ordinary.insert(Variable::Title, title.into());
            r.date.insert(
                DateVariable::Issued,
                DateOrRange::Single(Date::new(2016, 0, 0)),
            );
            r
        };
        db.insert_references(vec![mk("r1", "Alpha"), mk("r2", "Beta")]);
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("r1"), Cite::basic("r2")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.bib_item("r1".into()).as_str(),
            "[Ahmed, 2016a] Alpha (2016a)"
        );
        assert_eq!(
            db.bib_item("r2".into()).as_str(),
            "[Ahmed, 2016b] Beta (2016b)"
        );
    }

    /// Pinned to citeproc-js 1.4.63 (a bun script over `citeproc_commonjs.js` with this style and
    /// these clusters). Every item's subsequent-position cite renders empty, so all cited items
    /// share one ambiguity key (`CSL.getAmbiguousCite`, JS:7862, `doinserts`, JS:23151). Once
    /// two items first cited in the same note clash, `disExtraText` registers the whole group with
    /// `disambiguate` (JS:24145-24204), and `j1` and `j2` take the `disambiguate="true"` branch
    /// although neither clashes with anything.
    fn group_disambiguate_style(modes: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
  <citation {modes}>
    <layout suffix="." delimiter="; ">
      <choose>
        <if position="subsequent">
          <group delimiter=", ">
            <text variable="first-reference-note-number" prefix="See reference "/>
            <choose>
              <if disambiguate="true">
                <group delimiter=" ">
                  <names variable="author"><name form="short"/></names>
                  <date variable="issued" prefix="(" suffix=")"><date-part name="year"/></date>
                </group>
              </if>
            </choose>
          </group>
        </if>
        <else>
          <group delimiter=", ">
            <names variable="author"><name/></names>
            <text variable="title"/>
          </group>
        </else>
      </choose>
    </layout>
  </citation>
</style>"#
        )
    }

    fn group_disambiguate_db(modes: &str, second_note_for_t1: u32) -> MockProcessor {
        let mut db = MockProcessor::new();
        db.set_style_text(&group_disambiguate_style(modes));
        let mk = |id: &str, family: &str, given: &str, year: i32, title: &str| {
            let mut r = Reference::empty(id.into(), CslType::ArticleJournal);
            r.ordinary.insert(Variable::Title, title.into());
            r.name
                .insert(NameVariable::Author, vec![mk_person(family, given)]);
            r.date
                .insert(DateVariable::Issued, DateOrRange::Single(Date::new(year, 0, 0)));
            r
        };
        db.insert_references(vec![
            mk("j1", "Okonkwo", "Ifeoma", 2019, "Hepatic"),
            mk("j2", "Brandt", "Lars", 2018, "Renal"),
            mk("c1", "Lee", "Joon", 2021, "Indexing"),
            mk("t1", "Ferreira", "Lucia", 2016, "Dosing"),
        ]);
        let note = |n: u32| ClusterNumber::Note(IntraNote::Single(n));
        let mut clusters = vec![
            (ClusterId::new(1), note(1), vec![Cite::basic("j1")]),
            (ClusterId::new(2), note(2), vec![Cite::basic("j2")]),
        ];
        if second_note_for_t1 == 3 {
            clusters.push((
                ClusterId::new(3),
                note(3),
                vec![Cite::basic("c1"), Cite::basic("t1")],
            ));
        } else {
            clusters.push((ClusterId::new(3), note(3), vec![Cite::basic("c1")]));
            clusters.push((
                ClusterId::new(6),
                note(second_note_for_t1),
                vec![Cite::basic("t1")],
            ));
        }
        clusters.push((ClusterId::new(4), note(4), vec![Cite::basic("j1")]));
        clusters.push((ClusterId::new(5), note(5), vec![Cite::basic("j2")]));
        let order: Vec<ClusterId> = {
            let mut ids: Vec<(u32, ClusterId)> = clusters
                .iter()
                .map(|(id, n, _)| match n {
                    ClusterNumber::Note(IntraNote::Single(n)) => (*n, *id),
                    _ => unreachable!(),
                })
                .collect();
            ids.sort_by_key(|(n, _)| *n);
            ids.into_iter().map(|(_, id)| id).collect()
        };
        db.init_clusters(clusters);
        db.set_clusters_ordered(Arc::new(order));
        db
    }

    #[test]
    fn test_ambiguity_group_flags_items_that_clash_with_nobody() {
        for modes in [
            r#"disambiguate-add-names="true" disambiguate-add-givenname="true""#,
            "",
        ] {
            let db = group_disambiguate_db(modes, 3);
            assert_eq!(
                db.built_cluster(ClusterId::new(4)).as_str(),
                "See reference 1, Okonkwo (2019).",
                "modes: {modes:?}"
            );
            assert_eq!(
                db.built_cluster(ClusterId::new(5)).as_str(),
                "See reference 2, Brandt (2018).",
                "modes: {modes:?}"
            );
        }
    }

    #[test]
    fn test_ambiguity_group_without_clash_stays_unflagged() {
        // `c1` and `t1` first cited in different notes render differently ("See reference 3" vs
        // "See reference 6"), so no list reaches `disExtraText` and nobody is registered with
        // `disambiguate`. citeproc-js prints just the first-reference-note-number.
        let db = group_disambiguate_db(
            r#"disambiguate-add-names="true" disambiguate-add-givenname="true""#,
            6,
        );
        assert_eq!(db.built_cluster(ClusterId::new(4)).as_str(), "See reference 1.");
        assert_eq!(db.built_cluster(ClusterId::new(5)).as_str(), "See reference 2.");
    }

    #[test]
    fn test_year_suffix_group_never_reaches_dis_extra_text() {
        // Pinned to citeproc-js 1.4.63: `disYears` consumes the clashing list, so `r1` is not
        // registered with `disambiguate` and its subsequent cite omits the title, although the
        // subsequent branch shows no year-suffix (`Brandt, art. cit.`).
        let mut db = MockProcessor::new();
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
  <citation disambiguate-add-year-suffix="true">
    <layout suffix="." delimiter="; ">
      <choose>
        <if position="subsequent">
          <group delimiter=", ">
            <names variable="author"><name form="short"/></names>
            <choose>
              <if disambiguate="true">
                <text variable="title"/>
              </if>
            </choose>
            <text value="art. cit."/>
          </group>
        </if>
        <else>
          <group delimiter=", ">
            <names variable="author"><name/></names>
            <text variable="title"/>
            <date variable="issued"><date-part name="year"/></date>
          </group>
        </else>
      </choose>
    </layout>
  </citation>
</style>"#,
        );
        let mk = |id: &str, title: &str| {
            let mut r = Reference::empty(id.into(), CslType::ArticleJournal);
            r.ordinary.insert(Variable::Title, title.into());
            r.name
                .insert(NameVariable::Author, vec![mk_person("Brandt", "Lars")]);
            r.date
                .insert(DateVariable::Issued, DateOrRange::Single(Date::new(2018, 0, 0)));
            r
        };
        db.insert_references(vec![mk("r1", "Renal"), mk("r2", "Cardiac")]);
        let note = |n: u32| ClusterNumber::Note(IntraNote::Single(n));
        db.init_clusters(vec![
            (ClusterId::new(1), note(1), vec![Cite::basic("r1")]),
            (ClusterId::new(2), note(2), vec![Cite::basic("r2")]),
            (ClusterId::new(3), note(3), vec![Cite::basic("r1")]),
        ]);
        db.set_clusters_ordered(Arc::new((1..=3).map(ClusterId::new).collect()));
        assert_eq!(db.built_cluster(ClusterId::new(3)).as_str(), "Brandt, art. cit.");
    }

    #[test]
    fn test_bib_auto_capitalizes_leading_term_for_authorless_entry() {
        let mut db = MockProcessor::new();
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation>
    <layout prefix="(" suffix=")">
      <text variable="title"/>
    </layout>
  </citation>
  <bibliography>
    <layout suffix=".">
      <group delimiter=" ">
        <choose>
          <if variable="author">
            <names variable="author"><name/></names>
          </if>
        </choose>
        <group prefix="(" suffix=")"><text term="no date" form="short"/></group>
        <text variable="title"/>
      </group>
    </layout>
  </bibliography>
</style>"#,
        );
        let authorless_no_title = Reference::empty("nd_only".into(), CslType::Book);
        let mut authorless_with_title = Reference::empty("nd_title".into(), CslType::Book);
        authorless_with_title
            .ordinary
            .insert(Variable::Title, "Untitled Report".into());
        let mut authored = Reference::empty("authored".into(), CslType::Book);
        authored
            .name
            .insert(NameVariable::Author, vec![mk_person("Doe", "Jane")]);
        authored
            .ordinary
            .insert(Variable::Title, "Authored Report".into());

        db.insert_references(vec![authorless_no_title, authorless_with_title, authored]);
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![
                Cite::basic("nd_only"),
                Cite::basic("nd_title"),
                Cite::basic("authored"),
            ],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));

        assert_eq!(db.bib_item("nd_only".into()).as_str(), "(N.d.).");
        assert_eq!(
            db.bib_item("nd_title".into()).as_str(),
            "(N.d.) Untitled Report."
        );
        assert_eq!(
            db.bib_item("authored".into()).as_str(),
            "Jane Doe (n.d.) Authored Report."
        );
        let bib = db.get_bibliography_map();
        assert_eq!(bib[&Atom::from("nd_only")].as_str(), "(N.d.).");
    }
}



