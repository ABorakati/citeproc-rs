// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2021 Corporation for Digital Scholarship

use std::sync::Arc;

use citeproc_db::ClusterId;
use citeproc_io::{Cite, ClusterMode};
use csl::{Collapse, FnvHashMap};

use crate::helpers::slice_group_by::{group_by, group_by_mut};

use crate::db::IrGen;
use crate::ir::transforms;
use crate::prelude::*;

pub(crate) mod bib;
mod layout;
use layout::{CiteRoot, DelimKind};
pub(crate) use layout::WhichStream;

pub fn built_cluster_before_output(
    db: &dyn IrDatabase,
    cluster_id: ClusterId,
    fmt: &Markup,
) -> ClusterBuild {
    let sorted_cite_ids = if let Some(x) = db.cluster_cites_sorted(cluster_id) {
        x
    } else {
        return ClusterBuild::plain(fmt, "");
    };
    let style = db.style();
    let is_citation_number_collapse = style.citation.collapse == Some(Collapse::CitationNumber);
    let has_citation_sort = style
        .citation
        .sort
        .as_ref()
        .map_or(false, |s| !s.keys.is_empty());
    // Per citeproc-js (`node_citation.js:45-60`, `api_cite.js:297-346`), grouped sorting by
    // disambiguated authorstring applies to non-numeric in-text styles with `collapse` (or
    // non-note styles with non-empty `cite-group-delimiter`) when `<citation><sort>` is present.
    let has_non_empty_cite_group = style
        .citation
        .cite_group_delimiter
        .as_opt_str()
        .map_or(false, |s| !s.is_empty());
    let use_grouped_sort = has_citation_sort
        && !is_citation_number_collapse
        && ((style.class == csl::StyleClass::InText && style.citation.collapse.is_some())
            || (has_non_empty_cite_group && style.class != csl::StyleClass::Note));
    let cite_ids = if use_grouped_sort {
        db.cluster_cites(cluster_id)
    } else {
        sorted_cite_ids
    };
    let sorted_refs_arc = db.sorted_refs();
    let mut irs: Vec<_> = cite_ids
        .iter()
        .map(|&id| {
            let gen4 = db.ir_fully_disambiguated(id);
            let position = db.cite_position(id).0;
            let cite = id.lookup(db);
            let (_keys, citation_numbers_by_id) = &*sorted_refs_arc;
            let cnum = citation_numbers_by_id.get(&cite.ref_id).cloned();
            CiteInCluster::new(id, cite, position, cnum.map(|x| x.get()), gen4, &fmt)
        })
        .collect();

    if use_grouped_sort && irs.len() > 1 {
        crate::sort::grouped_sort_cluster(db, &mut irs);
    }

    for cite in &mut irs {
        if let Some(loc) = cite.cite.locators.as_ref().and_then(|l| l.single()) {
            if let citeproc_io::NumberLike::Str(ref s) = loc.locator {
                if crate::number::locator_has_leading_explicit_label(s) {
                    let gen_mut = Arc::make_mut(&mut cite.gen4);
                    gen_mut.tree_mut().suppress_locator_label();
                }
            }
        }
    }

    let should_reorder = !use_grouped_sort && style.citation.sort.is_some();
    if let Some(maybe_collapse) = style.citation.group_collapsing() {
        if maybe_collapse.is_some() {
            let is_citation_number_collapse = maybe_collapse == Some(Collapse::CitationNumber);
            for cite in &mut irs {
                let tree = cite.gen4.tree_ref();
                let has_rendered_name = tree
                    .first_names_block()
                    .and_then(|node| tree.with_node(node).flatten(fmt, None))
                    .map(|flat| fmt.output(flat, false))
                    .map_or(false, |s| !s.is_empty());
                // Cites that may have their names cut under `collapse="citation-number"` need it too.
                if !has_rendered_name || (is_citation_number_collapse && !cite.renders_citation_number)
                {
                    cite.clears_have_collapsed = cite_clears_have_collapsed(db, cite);
                }
            }
        }
        group_by_name(&fmt, maybe_collapse, should_reorder, &mut irs);
    }

    // cluster mode has to be applied before group_and_collapse because it would otherwise be
    // working on names blocks that have already been suppressed.
    // intext_Composite_Multiple.yml
    let cluster_mode = db.cluster_mode(cluster_id);
    log::trace!(
        "built_cluster_before_output: cluster_id = {:?}, cluster_mode = {:?}",
        cluster_id,
        cluster_mode
    );
    // Prune leading recursively-empty wrapper subtrees (e.g. unresolved false
    // `IR::ConditionalDisamb` wrapping `IR::Rendered(None)`) before `leading_names_block_or_title`
    // so `suppress-author` / `author-only` / `composite` reach the actual leading `<names>` block.
    for cite in &mut irs {
        if (cluster_mode.is_some() || cite.cite.mode.is_some())
            && has_leading_empty_wrapper(cite.gen4.tree_ref())
        {
            let gen_mut = Arc::make_mut(&mut cite.gen4);
            prune_leading_empty_wrappers(gen_mut.tree_mut());
        }
    }
    if let Some(mode) = &cluster_mode {
        transforms::apply_cluster_mode(db, mode, &mut irs, style.class, fmt);
    } else {
        transforms::apply_cite_modes(db, &mut irs, fmt);
    }

    let has_explicit_after_collapse = style
        .citation
        .after_collapse_delimiter
        .as_opt_str()
        .is_some();
    // The splice-delimiter replay below needs the names as rendered before `collapse_cites` cuts
    // repeated ones, to know which cites had a `<names>` block at all.
    let has_year_suffix_delimiter = style
        .citation
        .year_suffix_delimiter
        .as_opt_str()
        .map_or(false, |s| !s.is_empty());
    // `getSpliceDelimiter` (citeproc_commonjs.js:7946) runs after each cite rendered and reads
    // state those renders left behind (`have_collapsed`, `last_primary_names_string`,
    // `use_cite_group_delimiter`), so the names as rendered before `collapse_cites` cuts repeated
    // ones, and whether a cite executes a `<text variable>`, are needed first.
    let js_splice_input: Option<(Vec<Option<SmartString>>, Vec<bool>)> = if style.citation.collapse
        != Some(Collapse::CitationNumber)
        && (style.citation.collapse_fallback().is_some()
            || has_non_empty_cite_group
            || has_explicit_after_collapse
            || has_year_suffix_delimiter)
    {
        let names = irs
            .iter()
            .map(|cite| {
                let tree = cite.gen4.tree_ref();
                tree.first_names_block()
                    .and_then(|node| tree.with_node(node).flatten(fmt, None))
                    .map(|flat| fmt.output(flat, false))
                    .filter(|s| !s.is_empty())
            })
            .collect();
        let clears = if style.citation.collapse_fallback().is_some() {
            irs.iter()
                .map(|cite| cite_clears_have_collapsed(db, cite))
                .collect()
        } else {
            vec![false; irs.len()]
        };
        Some((names, clears))
    } else {
        None
    };
    if let Some(Some(collapse)) = style.citation.group_collapsing() {
        collapse_cites(
            &fmt,
            collapse,
            has_explicit_after_collapse,
            style.citation.disambiguate_add_year_suffix,
            &mut irs,
        );
    } else if has_explicit_after_collapse {
        // Per citeproc-js (`api_cite.js:1024-1030`): explicit `after-collapse-delimiter`
        // applies between cites even when `collapse` is unset (`have_collapsed == false` and
        // `collapse !== "year-suffix"`).
        for cite in &mut irs {
            cite.own_delimiter = Some(DelimKind::AfterCollapse);
        }
    }
    if let Some((names, clears)) = &js_splice_input {
        js_splice_delimiters(style.as_ref(), has_non_empty_cite_group, names, clears, &mut irs);
    }

    // Cite capitalization
    // TODO: allow clients to pass a flag to prevent this (on ix==0) when a cluster is in the
    // middle of an existing footnote, and isn't preceded by a period (or however else a client
    // wants to judge that).
    // We capitalize all cites whose prefixes end with full stops.
    if style.class != csl::StyleClass::InText {
        for (ix, cite) in irs.iter_mut().enumerate() {
            // citeproc-js capitalizes the first term of a cite unless something rendered before
            // it (`state.tmp.term_predecessor`, citeproc_commonjs.js:15530), and a suppressed
            // author counts as such (:12131-12133), so `author_suppressed` is only set when the
            // author stood in front of the first term (`suppress_author_before_term`).
            if !cite.author_suppressed
                && cite
                    .prefix_parsed
                    .as_ref()
                    .map_or(ix == 0, |pre| fmt.ends_with_full_stop(pre))
            {
                // dbg!(ix, prefix_parsed);
                let gen_mut = Arc::make_mut(&mut cite.gen4);
                if has_leading_empty_wrapper(gen_mut.tree_ref()) {
                    prune_leading_empty_wrappers(gen_mut.tree_mut());
                }
                gen_mut.tree_mut().capitalize_first_term_of_cluster(&fmt);
            }
        }
    }

    let default_locale = db.default_locale();
    let mut citation_delims = layout::LayoutDelimiters::from_citation(&style.citation, style.class);
    if db.suppress_trailing_punctuation() {
        citation_delims.suppress_layout_suffix();
    }
    let layout_formatting = citation_delims
        .formatting
        .filter(|f| *f != Formatting::default());
    let intext_delimiters = layout::LayoutDelimiters::from_intext(
        style.intext.as_ref(),
        &style.citation,
        style.class,
        &default_locale,
    );

    let mut citation_stream = layout::LayoutStream::new(irs.len() * 2, citation_delims, fmt);
    let mut intext_stream = layout::LayoutStream::new(0, intext_delimiters, fmt);

    // render the intext stream
    let intext_authors = group_by(&irs, |a, b| a.by_name() == b.by_name())
        // only need the first one of each group, the rest should have identical names
        //
        //
        //
        // TODO: technically the intext name can differ from the first name element.
        // do we factor that in by replacing with intext where possible in group_and_collapse?
        //
        //
        //
        //
        .map(|run| &run[0])
        .filter_map(|cite| match cite.destination {
            WhichStream::MainToIntext { success } => {
                Some((cite, Some(cite.gen4.tree_ref().node).filter(|_| success)))
            }
            WhichStream::MainToCitationPlusIntext(opt_node) => Some((cite, opt_node)),
            _ => None,
        })
        .map(|(cite, opt_node)| {
            opt_node
                .and_then(|node| {
                    cite.gen4
                        .tree_ref()
                        .with_node(node)
                        // this is something @fbennett made up specifically for author-only / clusters.
                        .flatten(fmt, None)
                })
                .map(|built| {
                    // Per citeproc-js (`api_cite.js:1247-1249`, `queue.js:369,473,641`):
                    // `author-only` without an `<intext>` layout sets `suppress_decorations = true`,
                    // stripping CSL element formatting (including `<et-al font-style="italic"/>`).
                    if style.intext.is_none() {
                        strip_author_only_decorations(built)
                    } else {
                        built
                    }
                })
                .unwrap_or_else(|| fmt.plain(CLUSTER_NO_PRINTED_FORM))
        });

    intext_stream.write_interspersed(intext_authors, DelimKind::Layout);

    let cluster_suppress_author =
        matches!(cluster_mode, Some(ClusterMode::SuppressAuthor { .. }));
    for (pos, cite) in irs.iter().enumerate() {
        match cite.destination {
            WhichStream::Nowhere | WhichStream::MainToIntext { .. } => {
                continue;
            }
            _ => {
                let suppress_author = cluster_suppress_author
                    || cite.cite.mode == Some(citeproc_io::CiteMode::SuppressAuthor);
                let prev_suffix = pos
                    .checked_sub(1)
                    .and_then(|p| irs[p].suffix_str())
                    .map(SmartString::from);
                citation_stream.write_flat(cite, None, pos, prev_suffix, suppress_author);
            }
        }
    }

    let citation_final = citation_stream.finish();
    let intext_final = intext_stream.finish();
    if intext_final.is_none() {
        return match citation_final {
            // citeproc-js decorates the string of the whole cluster, layout prefix, suffix and
            // delimiters included (`layout_decorations`, citeproc_commonjs.js:8366-8381).
            Some(cites) => ClusterBuild {
                head: Vec::new(),
                cites,
                formatting: layout_formatting,
            },
            None => ClusterBuild::plain(fmt, CLUSTER_NO_PRINTED_FORM),
        };
    }
    let infix = render_composite_infix(
        match &cluster_mode {
            Some(ClusterMode::Composite { infix, .. }) => Some(infix.as_opt_str()),
            // humans::intext_Mixed.yml
            // This is to separate any author-only cites from any others (suppress-author, normal)
            // in there.
            None => Some(Some(" ")).filter(|_| citation_final.is_some()),
            _ => None,
        },
        fmt,
    );
    let head: Vec<CiteRoot> = intext_final
        .into_iter()
        .flatten()
        .chain(infix.into_iter().flatten().map(|root| CiteRoot {
            root,
            splice: SmartString::new(),
        }))
        .collect();
    ClusterBuild {
        head,
        cites: citation_final.unwrap_or_default(),
        formatting: layout_formatting,
    }
}

/// The cites of a cluster as queue roots with their splice delimiters, and the decorations of
/// `cs:layout` that citeproc-js applies to the rendered string of the cites. `head` is rendered
/// before them, without those decorations (the in-text author part of a composite cluster).
pub struct ClusterBuild {
    head: Vec<CiteRoot>,
    cites: Vec<CiteRoot>,
    formatting: Option<Formatting>,
}

impl ClusterBuild {
    fn plain(fmt: &Markup, text: &str) -> Self {
        let _ = fmt;
        ClusterBuild {
            head: Vec::new(),
            cites: if text.is_empty() {
                Vec::new()
            } else {
                vec![CiteRoot {
                    root: citeproc_io::output::markup::Blob::text(text),
                    splice: SmartString::new(),
                }]
            },
            formatting: None,
        }
    }

    /// `getCitationCluster` (citeproc_commonjs.js:8258-8390): fold the cites with their splice
    /// delimiters, then wrap the result in the layout decorations (`normal` ones produce
    /// nothing).
    pub fn output(self, fmt: &Markup, punctuation_in_quote: bool) -> SmartString {
        let ClusterBuild {
            head,
            cites,
            formatting,
        } = self;
        let had_roots = !head.is_empty() || !cites.is_empty();
        let context = formatting.unwrap_or_default();
        let mut main = if cites.is_empty() {
            SmartString::new()
        } else {
            fmt.output_cites(cites, context, punctuation_in_quote)
        };
        if !main.is_empty() {
            if let Some(f) = formatting {
                let stack: Vec<_> = fmt
                    .tag_stack(f, None)
                    .into_iter()
                    .filter(|cmd| {
                        use citeproc_io::output::FormatCmd::*;
                        !matches!(cmd, FontStyleNormal | FontVariantNormal | FontWeightNormal)
                    })
                    .collect();
                if !stack.is_empty() {
                    let mut wrapped = SmartString::new();
                    fmt.stack_preorder(&mut wrapped, &stack);
                    wrapped.push_str(&main);
                    fmt.stack_postorder(&mut wrapped, &stack);
                    main = wrapped;
                }
            }
        }
        let mut out = if head.is_empty() {
            SmartString::new()
        } else {
            fmt.output_cites(head, Formatting::default(), punctuation_in_quote)
        };
        out.push_str(&main);
        if out.is_empty() && had_roots {
            return CLUSTER_NO_PRINTED_FORM.into();
        }
        out
    }
}

/// A wrapper for Option where `a == b` evaluates to false if either is empty
///
/// Implements PartialEq, but does not implement Eq, of course.
#[derive(Debug, Copy, Clone)]
pub(crate) enum Partial<T> {
    Incomparable,
    Filled(T),
}

impl<T> Default for Partial<T> {
    fn default() -> Self {
        Self::Incomparable
    }
}

impl<T> From<Option<T>> for Partial<T> {
    fn from(o: Option<T>) -> Self {
        o.map_or(Partial::Incomparable, Partial::Filled)
    }
}

impl<T> Partial<T> {
    pub(crate) fn map<R>(self, mut f: impl FnMut(T) -> R) -> Partial<R> {
        match self {
            Self::Incomparable => Partial::Incomparable,
            Self::Filled(x) => Partial::Filled(f(x)),
        }
    }
    pub(crate) fn as_ref(&self) -> Partial<&T> {
        match self {
            Self::Incomparable => Partial::Incomparable,
            Self::Filled(t) => Partial::Filled(t),
        }
    }
}

impl<T> PartialEq for Partial<T>
where
    T: PartialEq,
{
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Filled(a), Self::Filled(b)) => a.eq(b),
            _ => false,
        }
    }
}

pub(crate) struct CiteInCluster<O: OutputFormat = Markup> {
    pub cite_id: CiteId,
    pub cite: Arc<Cite<O>>,
    pub position: csl::Position,
    pub cnum: Partial<u32>,
    pub gen4: Arc<IrGen>,
    /// Tagging removed cites is cheaper than memmoving the rest of the Vec
    pub destination: WhichStream,
    /// So we can look for punctuation at the end and use the format's quoting abilities
    pub prefix_parsed: Option<MarkupBuild>,
    /// A key to group_by cites in order to collapse runs of the same **name**.
    pub unique_name_number: Partial<u32>,
    /// A key to group_by cites in order to collapse runs of the same **year**.
    pub year: Partial<SmartString>,
    /// A key to group_by cites in order to collapse runs of the same **year-suffix**.
    pub year_suffix: Partial<u32>,
    pub has_locator: bool,
    pub has_input_locator: bool,
    pub has_locator_or_affixes: bool,
    pub renders_citation_number: bool,
    /// Text is rendered before the first `citation-number` of this cite (a `<label>`, a term, ...).
    pub number_has_text_before: bool,
    /// Text is rendered after the first `citation-number` of this cite.
    pub number_has_text_after: bool,
    pub is_authorless_group: bool,
    pub clears_have_collapsed: bool,
    /// The cite's author was suppressed and stood in front of the first rendered term.
    pub author_suppressed: bool,
    pub own_delimiter: Option<DelimKind>,
}

impl<O: OutputFormat> CiteInCluster<O> {
    pub(crate) fn by_year(&self) -> Partial<&SmartString> {
        self.year.as_ref()
    }
    pub(crate) fn by_name(&self) -> Partial<u32> {
        self.unique_name_number
    }
    pub(crate) fn by_year_suffix(&self) -> Partial<u32> {
        self.year_suffix
    }
}

use std::fmt::{Debug, Formatter};

impl<O: OutputFormat<Output = SmartString>> Debug for CiteInCluster<O> {
    fn fmt(&self, f: &mut Formatter) -> std::fmt::Result {
        let fmt = &Markup::default();
        f.debug_struct("CiteInCluster")
            .field("cite_id", &self.cite_id)
            .field("cite", &self.cite)
            .field("cnum", &self.cnum)
            .field(
                "gen4",
                &self
                    .gen4
                    .tree_ref()
                    .flatten(fmt, None)
                    .map(|x| fmt.output(x, false)),
            )
            .field("extra_node", &self.destination)
            .field("prefix_parsed", &self.prefix_parsed)
            .field("has_locator", &self.has_locator)
            .field("has_locator_or_affixes", &self.has_locator_or_affixes)
            .field("own_delimiter", &self.own_delimiter)
            .field("unique_name_number", &self.unique_name_number)
            .field("year_suffix", &self.year_suffix)
            .field("gen4_full", &self.gen4)
            .finish()
    }
}

impl CiteInCluster<Markup> {
    pub fn new(
        cite_id: CiteId,
        cite: Arc<Cite<Markup>>,
        position: csl::Position,
        cnum: Option<u32>,
        gen4: Arc<IrGen>,
        fmt: &Markup,
    ) -> Self {
        let prefix_parsed = cite.prefix.as_opt_str().map(|p| {
            fmt.ingest(
                p,
                &IngestOptions::default(),
            )
        });
        let has_input_locator = cite.locators.is_some();
        let has_locator = has_input_locator && gen4.tree_ref().find_locator().is_some();
        let renders_citation_number = has_rendered_citation_number(gen4.tree_ref());
        let number_neighbours = citation_number_neighbours(gen4.tree_ref());
        CiteInCluster {
            cite_id,
            has_locator,
            has_input_locator,
            has_locator_or_affixes: has_locator || cite.has_affix(),
            renders_citation_number,
            number_has_text_before: number_neighbours.0,
            number_has_text_after: number_neighbours.1,
            is_authorless_group: false,
            clears_have_collapsed: false,
            author_suppressed: false,
            own_delimiter: Some(DelimKind::Layout),
            position,
            cite,
            gen4,
            destination: WhichStream::default(),
            prefix_parsed,
            cnum: Partial::from(cnum),
            // by default, no names are in groups.
            unique_name_number: Partial::Incomparable,
            year: Partial::Incomparable,
            year_suffix: Partial::Incomparable,
        }
    }

    pub(crate) fn prefix_str(&self) -> Option<&str> {
        self.cite.prefix.as_ref().map(AsRef::as_ref)
    }
    pub(crate) fn suffix_str(&self) -> Option<&str> {
        self.cite.suffix.as_ref().map(AsRef::as_ref)
    }
}

////////////////////////////////
// Cite Grouping & Collapsing //
////////////////////////////////

fn strip_author_only_decorations_slice(blobs: &mut [citeproc_io::output::markup::Blob]) {
    use citeproc_io::output::markup::{Content, Decor};
    for blob in blobs.iter_mut() {
        blob.decorations
            .retain(|d| !matches!(d, Decor::Format(_) | Decor::Quotes { .. }));
        if let Content::Blobs(kids) = &mut blob.content {
            strip_author_only_decorations_slice(kids);
        }
    }
}

fn strip_author_only_decorations(mut blobs: MarkupBuild) -> MarkupBuild {
    strip_author_only_decorations_slice(&mut blobs);
    blobs
}

fn is_recursively_empty<O: OutputFormat>(tree: IrTreeRef<'_, O>) -> bool {
    let Some(node) = tree.get_node() else {
        return true;
    };
    let (ir, gv) = node.get();
    match ir {
        IR::Rendered(opt) => opt.is_none(),
        IR::Seq(seq) => {
            !gv.should_render_tree(seq.is_implicit_conditional())
                || tree.children().all(is_recursively_empty)
        }
        IR::ConditionalDisamb(_) | IR::Substitute | IR::YearSuffix(_) => {
            tree.children().all(is_recursively_empty)
        }
        IR::Name(_) => tree.children().next().is_none(),
        IR::NameCounter(_) => false,
    }
}

fn has_leading_empty_wrapper<O: OutputFormat>(tree: IrTreeRef<'_, O>) -> bool {
    let Some(node) = tree.get_node() else {
        return false;
    };
    match &node.get().0 {
        IR::Seq(_) | IR::ConditionalDisamb(_) | IR::Substitute => {
            let Some(first) = tree.children().next() else {
                return false;
            };
            if is_recursively_empty(first) {
                true
            } else {
                has_leading_empty_wrapper(first)
            }
        }
        _ => false,
    }
}

fn prune_leading_empty_wrappers<O: OutputFormat>(tree: &mut IrTree<O>) {
    fn prune_at<O: OutputFormat>(node_id: NodeId, arena: &mut IrArena<O>) {
        let is_container = matches!(
            arena.get(node_id).map(|n| &n.get().0),
            Some(IR::Seq(_) | IR::ConditionalDisamb(_) | IR::Substitute)
        );
        if !is_container {
            return;
        }
        while let Some(first) = node_id.children(arena).next() {
            if is_recursively_empty(IrTreeRef::new(first, arena)) {
                first.remove_subtree(arena);
            } else {
                prune_at(first, arena);
                break;
            }
        }
    }
    prune_at(tree.root, &mut tree.arena);
}

#[derive(Default, Copy, Clone)]
struct HaveCollapsedEval {
    /// True if a non-locator, non-special `<text variable="..."/>` was executed
    /// (even if the variable is missing or an enclosing `<group>` was suppressed).
    clears_have_collapsed: bool,
    /// True if any variable was attempted (for `<group>` implicit conditional suppression).
    attempted_var: bool,
    /// True if any variable produced non-empty output (for `<group>` implicit conditional).
    rendered_var: bool,
    /// True if any output was produced (for `<substitute>` short-circuiting).
    rendered_any: bool,
}

fn std_var_to_any(var: csl::StandardVariable) -> csl::AnyVariable {
    match var {
        csl::StandardVariable::Ordinary(v) => csl::AnyVariable::Ordinary(v),
        csl::StandardVariable::Number(nv) => csl::AnyVariable::Number(nv),
    }
}

/// Returns true if evaluating `<citation><layout>` for `cite` executes any non-locator,
/// non-special `<text variable="..."/>` (even when the variable is missing on the item or
/// inside an enclosing `<group>` that is later suppressed).
///
/// Mirrors `citeproc-js` (`node_text.js:229-231` vs `node_text.js:47-173`, `node_number.js`):
/// only `<text variable="..."/>` (excluding `locator`, `citation-number`, `year-suffix`,
/// `citation-label`) clears `state.tmp.have_collapsed = false`; `<number>`, `<date>`,
/// `<label>`, `<text term>`, and `<text value>` leave `have_collapsed` untouched.
fn cite_clears_have_collapsed(db: &dyn IrDatabase, cite: &CiteInCluster<Markup>) -> bool {
    let cnum = match cite.cnum {
        Partial::Filled(n) => Some(n),
        Partial::Incomparable => None,
    };
    crate::db::with_cite_context(db, cite.cite_id, cnum, None, false, None, |mut ctx| {
        if cite.gen4.used_disambiguate_true {
            ctx.disamb_pass = Some(crate::DisambPass::Conditionals);
        }
        let checker = crate::choose::CiteCondChecker(&ctx);
        let mut visited_macros: Vec<&str> = Vec::new();
        let mut suppressed_vars: Vec<csl::AnyVariable> = Vec::new();
        eval_elements_have_collapsed(
            &ctx.style.citation.layout.elements,
            &ctx,
            &checker,
            &mut visited_macros,
            &mut suppressed_vars,
            None,
        )
        .clears_have_collapsed
    })
    .unwrap_or(false)
}

fn eval_elements_have_collapsed<'a>(
    elements: &'a [csl::Element],
    ctx: &crate::cite_context::CiteContext<'a, Markup, Markup>,
    checker: &crate::choose::CiteCondChecker<'_, 'a, Markup, Markup>,
    visited_macros: &mut Vec<&'a str>,
    suppressed_vars: &mut Vec<csl::AnyVariable>,
    mut pending_suppressed: Option<&mut Vec<csl::AnyVariable>>,
) -> HaveCollapsedEval {
    let mut acc = HaveCollapsedEval::default();
    for el in elements {
        let r = eval_element_have_collapsed(
            el,
            ctx,
            checker,
            visited_macros,
            suppressed_vars,
            pending_suppressed.as_deref_mut(),
        );
        acc.clears_have_collapsed |= r.clears_have_collapsed;
        if acc.clears_have_collapsed {
            return acc;
        }
        acc.attempted_var |= r.attempted_var;
        acc.rendered_var |= r.rendered_var;
        acc.rendered_any |= r.rendered_any;
    }
    acc
}

fn eval_element_have_collapsed<'a>(
    el: &'a csl::Element,
    ctx: &crate::cite_context::CiteContext<'a, Markup, Markup>,
    checker: &crate::choose::CiteCondChecker<'_, 'a, Markup, Markup>,
    visited_macros: &mut Vec<&'a str>,
    suppressed_vars: &mut Vec<csl::AnyVariable>,
    mut pending_suppressed: Option<&mut Vec<csl::AnyVariable>>,
) -> HaveCollapsedEval {
    use crate::choose::CondChecker;
    use csl::{Element, NumberVariable, StandardVariable, TextSource, Variable};

    match el {
        Element::Text(te) => match &te.source {
            TextSource::Macro(name) => {
                if visited_macros.iter().any(|&m| m == name.as_str()) {
                    return HaveCollapsedEval::default();
                }
                let Some(elems) = ctx.style.macros.get(name) else {
                    return HaveCollapsedEval::default();
                };
                visited_macros.push(name.as_str());
                let res = eval_elements_have_collapsed(
                    elems,
                    ctx,
                    checker,
                    visited_macros,
                    suppressed_vars,
                    pending_suppressed,
                );
                visited_macros.pop();
                res
            }
            TextSource::Variable(var, form) => {
                let is_special = matches!(
                    var,
                    StandardVariable::Ordinary(Variable::YearSuffix | Variable::CitationLabel)
                        | StandardVariable::Number(
                            NumberVariable::CitationNumber | NumberVariable::Locator
                        )
                );
                let any_var = std_var_to_any(*var);
                let has_val = !suppressed_vars.contains(&any_var)
                    && match var {
                        StandardVariable::Ordinary(Variable::YearSuffix) => {
                            ctx.year_suffix.is_some()
                        }
                        StandardVariable::Ordinary(Variable::CitationLabel) => true,
                        StandardVariable::Ordinary(v) => {
                            ctx.get_ordinary(*v, *form).map_or(false, |s| !s.is_empty())
                        }
                        StandardVariable::Number(nv) => ctx.get_number(*nv).is_some(),
                    };
                if has_val {
                    if let Some(pending) = pending_suppressed.as_deref_mut() {
                        pending.push(any_var);
                    }
                }
                HaveCollapsedEval {
                    clears_have_collapsed: !is_special,
                    attempted_var: true,
                    rendered_var: has_val,
                    rendered_any: has_val,
                }
            }
            TextSource::CustomVariable(name, _) => {
                let is_special = matches!(
                    name.as_ref(),
                    "locator" | "citation-number" | "year-suffix" | "citation-label"
                );
                let has_val = checker
                    .get_custom_variable(name.as_ref())
                    .map_or(false, |s| !s.is_empty());
                HaveCollapsedEval {
                    clears_have_collapsed: !is_special,
                    attempted_var: true,
                    rendered_var: has_val,
                    rendered_any: has_val,
                }
            }
            TextSource::Term(sel, plural) => {
                let has_val = ctx
                    .locale
                    .get_text_term(*sel, *plural)
                    .map_or(false, |s| !s.is_empty());
                HaveCollapsedEval {
                    clears_have_collapsed: false,
                    attempted_var: false,
                    rendered_var: false,
                    rendered_any: has_val,
                }
            }
            TextSource::CustomTerm(name, form, plural) => {
                let has_val = ctx
                    .locale
                    .get_custom_term(name, *form, *plural)
                    .map_or(false, |s| !s.is_empty());
                HaveCollapsedEval {
                    clears_have_collapsed: false,
                    attempted_var: false,
                    rendered_var: false,
                    rendered_any: has_val,
                }
            }
            TextSource::Value(val) => HaveCollapsedEval {
                clears_have_collapsed: false,
                attempted_var: false,
                rendered_var: false,
                rendered_any: !val.is_empty(),
            },
        },
        Element::Number(ne) => {
            let any_var = csl::AnyVariable::Number(ne.variable);
            let has_val =
                !suppressed_vars.contains(&any_var) && ctx.get_number(ne.variable).is_some();
            if has_val {
                if let Some(pending) = pending_suppressed.as_deref_mut() {
                    pending.push(any_var);
                }
            }
            HaveCollapsedEval {
                clears_have_collapsed: false,
                attempted_var: true,
                rendered_var: has_val,
                rendered_any: has_val,
            }
        }
        Element::Date(date) => {
            let dvar = date.variable();
            let any_var = csl::AnyVariable::Date(dvar);
            let has_val = !suppressed_vars.contains(&any_var) && checker.get_date(dvar).is_some();
            if has_val {
                if let Some(pending) = pending_suppressed.as_deref_mut() {
                    pending.push(any_var);
                }
            }
            HaveCollapsedEval {
                clears_have_collapsed: false,
                attempted_var: true,
                rendered_var: has_val,
                rendered_any: has_val,
            }
        }
        Element::Label(le) => {
            let has_val = ctx.get_number(le.variable).is_some();
            HaveCollapsedEval {
                clears_have_collapsed: false,
                attempted_var: false,
                rendered_var: false,
                rendered_any: has_val,
            }
        }
        Element::Group(group) => {
            let inner = eval_elements_have_collapsed(
                &group.elements,
                ctx,
                checker,
                visited_macros,
                suppressed_vars,
                pending_suppressed,
            );
            if inner.attempted_var && !inner.rendered_var {
                // Implicit conditional suppressed the group's output, but any
                // `<text variable="..."/>` already executed still cleared `have_collapsed`.
                HaveCollapsedEval {
                    clears_have_collapsed: inner.clears_have_collapsed,
                    attempted_var: true,
                    rendered_var: false,
                    rendered_any: false,
                }
            } else {
                inner
            }
        }
        Element::Choose(choose) => {
            let csl::Choose(head, rest, last) = &**choose;
            let branch_elems = if crate::choose::eval_conditions(&head.0, checker, 0).0 {
                &head.1
            } else if let Some(b) = rest
                .iter()
                .find(|b| crate::choose::eval_conditions(&b.0, checker, 0).0)
            {
                &b.1
            } else {
                &last.0
            };
            eval_elements_have_collapsed(
                branch_elems,
                ctx,
                checker,
                visited_macros,
                suppressed_vars,
                pending_suppressed,
            )
        }
        Element::Names(names) => {
            let mut has_name = false;
            for nv in &names.variables {
                let any_var = csl::AnyVariable::Name(*nv);
                if !suppressed_vars.contains(&any_var)
                    && ctx.reference.name.get(nv).map_or(false, |v| !v.is_empty())
                {
                    has_name = true;
                    if let Some(pending) = pending_suppressed.as_deref_mut() {
                        pending.push(any_var);
                    }
                }
            }
            if has_name {
                return HaveCollapsedEval {
                    clears_have_collapsed: false,
                    attempted_var: true,
                    rendered_var: true,
                    rendered_any: true,
                };
            }
            if let Some(sub) = &names.substitute {
                for child in &sub.0 {
                    let mut child_suppressed = Vec::new();
                    let r = eval_element_have_collapsed(
                        child,
                        ctx,
                        checker,
                        visited_macros,
                        suppressed_vars,
                        Some(&mut child_suppressed),
                    );
                    if r.clears_have_collapsed {
                        return HaveCollapsedEval {
                            clears_have_collapsed: true,
                            ..r
                        };
                    }
                    let blocks_when_empty = matches!(
                        child,
                        Element::Text(t)
                            if matches!(
                                t.source,
                                TextSource::Term(..)
                                    | TextSource::CustomTerm(..)
                                    | TextSource::Value(_)
                            )
                    );
                    if r.rendered_any || blocks_when_empty {
                        suppressed_vars.extend(child_suppressed);
                        return HaveCollapsedEval {
                            clears_have_collapsed: false,
                            attempted_var: true,
                            rendered_var: r.rendered_var || r.rendered_any,
                            rendered_any: r.rendered_any,
                        };
                    }
                }
            }
            HaveCollapsedEval {
                clears_have_collapsed: false,
                attempted_var: true,
                rendered_var: false,
                rendered_any: false,
            }
        }
    }
}

/// The splice delimiter before each cite, as `CSL.getSpliceDelimiter` picks it
/// (citeproc_commonjs.js:7946-8004) from the state the renders of the cites leave behind:
///
/// - `tmp.have_collapsed` starts true for every cite of a style with `collapse` (:8465-8470) and
///   is cleared by a `<text variable>` other than the locator (:15566) and by a names block whose
///   primary names string differs from the previous cite's (`_collapseAuthor`, :12337);
/// - `tmp.last_primary_names_string` and `tmp.use_cite_group_delimiter` (:12307-12341) are only
///   touched by a cite that renders a `<names>` block, and only when `collapse` or
///   `cite-group-delimiter` is set;
/// - `tmp.splice_delimiter` starts as the layout delimiter (:8520) and an explicit year-suffix
///   that runs as "first output" replaces it with `year-suffix-delimiter` (:15481-15484).
///
/// `collapse_cites` has already joined cites into one numeric blob (a year-suffix run or a
/// range): the separator inside such a run is the blob's own `successor_prefix`, so the
/// delimiters it set (`YearSuffix`, `Range`) stay. Cites that render `citation-number` stay as
/// they are too (`checkNext` / `checkLast` choose their separator, :18724-18766).
fn js_splice_delimiters(
    style: &csl::Style,
    has_cite_group_delimiter: bool,
    names: &[Option<SmartString>],
    clears_have_collapsed: &[bool],
    cites: &mut [CiteInCluster<Markup>],
) {
    let collapse = style.citation.collapse_fallback();
    let collapse_set = collapse.is_some();
    let after_collapse_defined = style.citation.after_collapse_delimiter.is_some();
    let has_year_suffix_delimiter = style
        .citation
        .year_suffix_delimiter
        .as_opt_str()
        .map_or(false, |s| !s.is_empty());
    let in_text = style.class == csl::StyleClass::InText;
    let mut last_primary: Option<&SmartString> = None;
    let mut use_cite_group_delimiter = false;
    let mut last_have_collapsed = false;
    let mut kinds: Vec<Option<DelimKind>> = vec![None; cites.len()];
    for ix in 0..cites.len() {
        let last_collapsed = last_have_collapsed;
        let mut have_collapsed = collapse_set;
        if collapse_set || has_cite_group_delimiter {
            if let Some(primary) = names.get(ix).and_then(|n| n.as_ref()) {
                if last_primary == Some(primary) {
                    if has_cite_group_delimiter {
                        use_cite_group_delimiter = true;
                    }
                } else {
                    last_primary = Some(primary);
                    have_collapsed = false;
                    if has_cite_group_delimiter {
                        use_cite_group_delimiter = false;
                    }
                }
            }
        }
        if clears_have_collapsed.get(ix).copied().unwrap_or(false) {
            have_collapsed = false;
        }
        last_have_collapsed = have_collapsed;
        if ix == 0 {
            continue;
        }
        let last_locator = cites[ix - 1].has_input_locator;
        kinds[ix] = Some(if after_collapse_defined {
            if last_locator
                || (last_collapsed && !have_collapsed)
                || (!last_collapsed && !have_collapsed && collapse != Some(Collapse::YearSuffix))
            {
                DelimKind::AfterCollapse
            } else {
                DelimKind::Layout
            }
        } else if use_cite_group_delimiter {
            DelimKind::CiteGroup
        } else if have_collapsed && in_text {
            DelimKind::DefaultCiteGroup
        } else if has_year_suffix_delimiter
            && cites[ix].gen4.tree_ref().explicit_year_suffix_leaks_delimiter()
        {
            DelimKind::YearSuffixSplice
        } else {
            DelimKind::Layout
        });
    }
    let mut prev_visible: Option<usize> = None;
    for ix in 0..cites.len() {
        if cites[ix].destination == WhichStream::Nowhere {
            continue;
        }
        if let Some(prev) = prev_visible {
            let joined_as_blob = matches!(
                cites[prev].own_delimiter,
                Some(DelimKind::YearSuffix) | Some(DelimKind::Range)
            );
            if !joined_as_blob
                && !cites[prev].renders_citation_number
                && !cites[ix].renders_citation_number
            {
                cites[prev].own_delimiter = kinds[ix];
            }
        }
        prev_visible = Some(ix);
    }
}

pub(crate) fn group_by_name<O: OutputFormat<Output = SmartString>>(
    fmt: &Markup,
    collapse: Option<Collapse>,
    should_reorder: bool,
    cites: &mut Vec<CiteInCluster<O>>,
) {
    // Per citeproc-js (`api_cite.js:1541-1546`, `util_names_output.js:484`, `node_text.js:229-231`):
    // - When `collapse` is active, `have_collapsed` starts `true`. If `<names>` renders nothing
    //   (authorless cite) and no non-locator `<text variable="..."/>` was evaluated (e.g. only
    //   `<date>`, `<number>`, `<label>`, `<text term>`, or `<text variable="locator|citation-label"/>`),
    //   `have_collapsed` remains `true` and adjacent such cites group under `same_names[None]`
    //   (joined by the default cite-group delimiter `", "` in-text).
    // - If any non-locator `<text variable="..."/>` was evaluated (even when missing on the item,
    //   e.g. inside `<names><substitute>` or `<choose>`), `have_collapsed` becomes `false` and the
    //   cite stays `Partial::Incomparable` so it never groups or collapses with another cite.
    // - When `collapse` is `None` (`cite-group-delimiter` only), `have_collapsed` is `false` and
    //   empty `<names>` never sets `use_cite_group_delimiter`, so authorless cites do not group.
    let mut same_names: FnvHashMap<Option<SmartString>, (usize, bool, Partial<u32>)> =
        FnvHashMap::default();

    // First, group cites with the same name
    if matches!(
        collapse,
        None | Some(Collapse::Year) | Some(Collapse::YearSuffix) | Some(Collapse::YearSuffixRanged)
    ) {
        let mut unique_name = 1;
        for ix in 0..cites.len() {
            let gen4 = &cites[ix].gen4;
            let tree = gen4.tree_ref();
            let rendered = tree
                .first_names_block()
                .and_then(|node| tree.with_node(node).flatten(fmt, None))
                .map(|flat| fmt.output(flat, false))
                .filter(|s| !s.is_empty());
            if rendered.is_none() && collapse.is_none() {
                continue;
            }
            if rendered.is_none() {
                cites[ix].is_authorless_group = true;
                if cites[ix].clears_have_collapsed {
                    // Per citeproc-js (`api_cite.js:1199-1225`, `node_text.js:229-231`):
                    // `have_collapsed` is checked on the *incoming* cite `ix` being collapsed
                    // onto the previous cite, so clearing `have_collapsed` prevents cite `ix`
                    // from collapsing onto an earlier authorless cite, while still allowing a
                    // subsequent authorless cite with `clears_have_collapsed == false` to
                    // collapse onto cite `ix` (e.g. legislation followed by anonymous legal_case).
                    let name_number = Partial::Filled(unique_name);
                    cites[ix].unique_name_number = name_number;
                    unique_name += 1;
                    same_names.insert(None, (ix, true, name_number));
                    continue;
                }
            }
            if let Some(&(oix, _, name_number)) = same_names.get(&rendered) {
                // set the name number on all of them
                cites[ix].unique_name_number = name_number;

                // Per citeproc-js (api_cite.js:297-339), non-adjacent cites with the same
                // author are only reordered into a single group when `<citation><sort>` is
                // active. Without citation sort, preserve cite order and collapse contiguous
                // runs independently (e.g. `name_CiteGroupDelimiterWithYearSuffixCollapse2`).
                if !should_reorder {
                    same_names.get_mut(&rendered).unwrap().0 = ix;
                } else if cites
                    .get(oix.saturating_sub(1))
                    .map_or(false, |u| u.cite.has_suffix())
                    || cites.get(oix).map_or(false, |u| u.cite.has_affix())
                    || cites.get(oix + 1).map_or(false, |u| u.cite.has_prefix())
                    || cites
                        .get(ix.saturating_sub(1))
                        .map_or(false, |u| u.cite.has_suffix())
                    || cites.get(ix).map_or(false, |u| u.cite.has_affix())
                    || cites.get(ix + 1).map_or(false, |u| u.cite.has_prefix())
                {
                    // Keep cites separated by affixes together
                    // seen_local tracks whether we're the first to see this name since we reset
                    let entry = same_names.get_mut(&rendered).unwrap();
                    entry.0 = ix;
                    entry.1 = false;
                } else if oix + 1 < ix {
                    let insert_pos = oix + 1;
                    let rotation = &mut cites[insert_pos..ix + 1];
                    rotation.rotate_right(1);
                    // Every cite previously in `insert_pos..ix` shifted right by 1.
                    for (_, (other_idx, _, _)) in same_names.iter_mut() {
                        if *other_idx >= insert_pos && *other_idx < ix {
                            *other_idx += 1;
                        }
                    }
                    let entry = same_names.get_mut(&rendered).unwrap();
                    entry.0 = insert_pos;
                    entry.1 = true;
                } else if oix < ix {
                    let entry = same_names.get_mut(&rendered).unwrap();
                    entry.0 = ix;
                    entry.1 = true;
                }
            } else {
                let seen_local = true;
                let name_number = Partial::Filled(unique_name);
                cites[ix].unique_name_number = name_number;
                unique_name += 1;
                same_names.insert(rendered, (ix, seen_local, name_number));
            }
        }
    }

    // Unconditional; cover the group only, no collapse case
    let name_runs = group_by_mut(cites.as_mut(), |a, b| a.by_name() == b.by_name());
    for run in name_runs {
        log::debug!(
            "group only name_run: {:?}",
            run.iter().map(|x| x.unique_name_number).collect::<Vec<_>>()
        );
        let set_delim = |cite: &mut CiteInCluster<O>| {
            cite.own_delimiter = Some(if cite.is_authorless_group {
                // Per citeproc-js (`api_cite.js:1037`): numeric styles (`update_mode === CSL.NUMERIC`)
                // do not replace `layout/@delimiter` with default `", "`.
                if cite.renders_citation_number {
                    DelimKind::Layout
                } else {
                    DelimKind::DefaultCiteGroup
                }
            } else {
                DelimKind::CiteGroup
            });
        };
        match run {
            [] => log::warn!("run of same name should never be empty"),
            [_single] => {
                // this is the default
                // single.own_delimiter = Some(DelimKind::Layout);
            }
            [head, middle @ .., last] => {
                set_delim(head);
                for cite in middle {
                    // XXX: we kinda need to know if the following cite is going to
                    // have a prefix... unless we fix it up in LayoutStream::finish
                    set_delim(cite);
                }
                last.own_delimiter = if collapse.is_some() {
                    Some(DelimKind::AfterCollapse)
                } else {
                    Some(DelimKind::Layout)
                };
            }
        }
    }
}

fn has_rendered_citation_number<O: OutputFormat>(tree: IrTreeRef<'_, O>) -> bool {
    let me = match tree.get_node() {
        Some(node) => node.get(),
        None => return false,
    };
    match &me.0 {
        IR::Rendered(Some(CiteEdgeData::CitationNumber(_))) => true,
        IR::Seq(_) | IR::ConditionalDisamb(_) | IR::Substitute => {
            tree.children().any(|ch| has_rendered_citation_number(ch))
        }
        _ => false,
    }
}

/// Reports `(text before, text after)` around the first rendered `citation-number` of a cite, in
/// output order. citeproc-js hands a numeric blob up to the cluster together with any strings that
/// sit next to it (`CSL.Output.Queue.prototype.string`, citeproc_commonjs.js:5426-5428,
/// 5473-5488). `CSL.NumericBlob.prototype.checkNext` (:18724-18756) only links blobs that are
/// neighbours in that list, so a `<label>` or term in front of the number of one cite, or any text
/// after the number of the cite before it, keeps the two numbers apart: they never collapse.
fn citation_number_neighbours<O: OutputFormat>(tree: IrTreeRef<'_, O>) -> (bool, bool) {
    fn walk<O: OutputFormat>(
        tree: IrTreeRef<'_, O>,
        seen: &mut bool,
        before: &mut bool,
        after: &mut bool,
    ) {
        let Some(node) = tree.get_node() else {
            return;
        };
        match &node.get().0 {
            IR::Rendered(Some(CiteEdgeData::CitationNumber(_))) if !*seen => *seen = true,
            IR::NameCounter(_) => {}
            IR::Seq(_) | IR::ConditionalDisamb(_) | IR::Substitute => {
                for child in tree.children() {
                    walk(child, seen, before, after);
                }
            }
            _ => {
                if !tree.is_empty() {
                    if *seen {
                        *after = true;
                    } else {
                        *before = true;
                    }
                }
            }
        }
    }
    let (mut seen, mut before, mut after) = (false, false, false);
    walk(tree, &mut seen, &mut before, &mut after);
    (before, after)
}

/// Returns true if the trailing element of a formatted `MarkupBuild` is a multi-element
/// decorated wrapper (`Formatted` with non-default formatting, or `Quoted`), which in
/// citeproc-js (`queue.js:565`) flattens any trailing `NumericBlob` into a plain string.
fn trailing_formatted_flattens_blob(
    blobs: &[citeproc_io::output::markup::Blob],
    is_single_blob_text: &impl Fn(&str) -> bool,
) -> bool {
    use citeproc_io::output::markup::{Content, Decor};
    let Some(last) = blobs.last() else {
        return false;
    };
    let decorated = last
        .decorations
        .iter()
        .any(|d| matches!(d, Decor::Format(_) | Decor::Quotes { .. }));
    let is_quoted = last
        .decorations
        .iter()
        .any(|d| matches!(d, Decor::Quotes { .. }));
    if is_quoted {
        return true;
    }
    if decorated {
        let plain_fmt = Markup::plain();
        let inner_str = plain_fmt.output(smallvec::smallvec![last.clone()], false);
        return !is_single_blob_text(inner_str.trim());
    }
    match &last.content {
        Content::Blobs(kids) => trailing_formatted_flattens_blob(kids, is_single_blob_text),
        Content::Text(_) => false,
    }
}

/// True if the numeric blob a cite ends with is not merged into an affix or a neighbouring
/// numeric blob. citeproc-js (`CSL.Output.Queue.prototype.renderBlobs`, :5632-5640) folds the
/// `prefix`/`suffix` of a group whose only child is the number into that number's blob, and a
/// number that directly follows another `NumericBlob` (the year-suffix) in the same group is part
/// of that run; in both cases the blob is no longer a live successor and the following year-suffix
/// is joined with the splice delimiter instead of `year-suffix-delimiter`.
fn cite_ends_with_isolated_numeric<O: OutputFormat>(cite: &CiteInCluster<O>, fmt: &Markup) -> bool {
    use citeproc_io::output::markup::Content;
    let Some(flat) = cite.gen4.tree_ref().flatten(fmt, None) else {
        return false;
    };
    // Walk down the last-child chain, remembering for every level whether the child is alone.
    fn walk(blobs: &[citeproc_io::output::markup::Blob]) -> Option<bool> {
        let last = blobs.last()?;
        if last.num.is_some() {
            return Some(last.prefix.is_empty() && last.suffix.is_empty() && last.lead.is_empty());
        }
        let Content::Blobs(kids) = &last.content else {
            return Some(false);
        };
        let inner = walk(kids)?;
        if !inner {
            return Some(false);
        }
        if kids.len() == 1 {
            // Single child: the group's affixes are folded into the number.
            Some(last.prefix.is_empty() && last.suffix.is_empty() && last.lead.is_empty())
        } else {
            Some(true)
        }
    }
    // The nearest level with several children decides whether the number follows another
    // numeric blob.
    fn nearest_multi(blobs: &[citeproc_io::output::markup::Blob]) -> Option<bool> {
        let (last, before) = blobs.split_last()?;
        if last.num.is_none() {
            if let Content::Blobs(kids) = &last.content {
                if let Some(r) = nearest_multi(kids) {
                    return Some(r);
                }
            }
        }
        if blobs.len() > 1 {
            return Some(!before.last().map_or(false, |b| b.has_numeric));
        }
        None
    }
    walk(&flat).unwrap_or(false) && nearest_multi(&flat).unwrap_or(true)
}

fn cite_ends_with_bare_numeric<O: OutputFormat>(cite: &CiteInCluster<O>, fmt: &Markup) -> bool {
    if cite.cite.has_suffix() {
        return false;
    }
    if let Some(html_flat) = cite.gen4.tree_ref().flatten(fmt, None) {
        if trailing_formatted_flattens_blob(&html_flat, &|s| {
            !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
        }) {
            return false;
        }
    }
    let plain_fmt = Markup::plain();
    let Some(flat) = cite.gen4.tree_ref().flatten(&plain_fmt, None) else {
        return false;
    };
    let s = plain_fmt.output(flat, false);
    let last_tok = s
        .rsplit(|c: char| {
            c.is_whitespace() || matches!(c, '-' | '\u{2011}' | '\u{2013}' | '.' | ':')
        })
        .next()
        .unwrap_or("");
    !last_tok.is_empty() && last_tok.bytes().all(|b| b.is_ascii_digit())
}

/// Returns true if the cite's flattened plain text ends directly with an ASCII alphabetic
/// year-suffix (i.e. not followed by a closing `)` or other suffix from `<date suffix=")">`,
/// and not flattened inside a multi-element formatted group).
/// Mirrors citeproc-js `queue.js:457-458,565`.
fn cite_ends_with_bare_year_suffix<O: OutputFormat>(
    cite: &CiteInCluster<O>,
    fmt: &Markup,
) -> bool {
    if cite.cite.has_suffix() {
        return false;
    }
    if let Some(html_flat) = cite.gen4.tree_ref().flatten(fmt, None) {
        if trailing_formatted_flattens_blob(&html_flat, &|s| {
            !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphabetic())
        }) {
            return false;
        }
    }
    let plain_fmt = Markup::plain();
    let Some(flat) = cite.gen4.tree_ref().flatten(&plain_fmt, None) else {
        return false;
    };
    let s = plain_fmt.output(flat, false);
    s.chars().next_back().map_or(false, |c| c.is_ascii_alphabetic())
}

pub(crate) fn collapse_cites<O: OutputFormat<Output = SmartString>>(
    fmt: &Markup,
    collapse: Collapse,
    has_explicit_after_collapse: bool,
    add_year_suffix: bool,
    cites: &mut Vec<CiteInCluster<O>>,
) {
    log::debug!("collapse = {:?}", collapse);
    if collapse == Collapse::YearSuffixRanged || collapse == Collapse::YearSuffix {
        let name_runs = group_by_mut(cites.as_mut(), |a, b| a.by_name() == b.by_name());
        for run in name_runs {
            for cite in run.iter_mut() {
                let tree = cite.gen4.tree_ref();
                let year_and_suf = tree
                    .find_first_year_and_suffix()
                    .and_then(|(ys_node, suf)| {
                        let ys_tree = tree.with_node(ys_node);
                        let flat = ys_tree.flatten(fmt, None)?;
                        Some((fmt.output(flat, false), suf))
                    });
                if let Some((y, suf)) = year_and_suf {
                    cite.year = Partial::Filled(y);
                    cite.year_suffix = Partial::Filled(suf);
                } else if add_year_suffix {
                    // citeproc-js compares the years of collapsed cites whenever
                    // `disambiguate-add-year-suffix` is set, with or without a suffix
                    // (citeproc_commonjs.js:10129-10139).
                    let tree = cite.gen4.tree_ref();
                    let year = tree.find_first_year().and_then(|y_node| {
                        let flat = tree.with_node(y_node).flatten(fmt, None)?;
                        Some(fmt.output(flat, false))
                    });
                    if let Some(y) = year {
                        cite.year = Partial::Filled(y);
                    }
                }
            }
        }
    }

    fn suppress_names<O: OutputFormat>(cite: &mut CiteInCluster<O>, fmt: &Markup) {
        let gen4 = Arc::make_mut(&mut cite.gen4);
        gen4.tree_mut().suppress_names();
        if gen4.tree_ref().flatten(fmt, None).is_none() && !cite.cite.has_affix() {
            cite.destination = WhichStream::Nowhere;
        }
    }

    fn suppress_year<O: OutputFormat>(cite: &mut CiteInCluster<O>) {
        let gen4 = Arc::make_mut(&mut cite.gen4);
        gen4.tree_mut().suppress_year()
    }

    // Per citeproc-js (`api_cite.js:1022-1050,1208`):
    // Inside a collapsed name run:
    // - If `after-collapse-delimiter` is explicitly set: use it after an input locator (`last_locator`),
    //   else `layout_delim`.
    // - Else if authorless (`use_cite_group_delimiter` never set, `have_collapsed` stayed true):
    //   use default in-text `", "` unless numeric style (`update_mode === CSL.NUMERIC`), else `layout_delim`.
    // - Otherwise: use `cite-group-delimiter` (even after a locator or affix).
    let in_name_run_delim = |cite: &CiteInCluster<O>| {
        if has_explicit_after_collapse {
            if cite.has_input_locator {
                Some(DelimKind::AfterCollapse)
            } else {
                Some(DelimKind::Layout)
            }
        } else if cite.is_authorless_group {
            if cite.renders_citation_number {
                Some(DelimKind::Layout)
            } else {
                Some(DelimKind::DefaultCiteGroup)
            }
        } else {
            Some(DelimKind::CiteGroup)
        }
    };

    match collapse {
        Collapse::CitationNumber => {
            // Per citeproc-js (`obj_number.js`, `api_cite.js:1416-1431`, `node_text.js:152-173`):
            // - Only cites that actually render `citation-number` (not `citation-label`) form
            //   numeric ranges.
            // - A prefix on the first cite of a sequence does not block collapsing (`<i>contra</i> 1–3`),
            //   because the prefix precedes the first NumericBlob. A suffix or rendered locator on
            //   `a`, or any prefix/suffix/rendered locator on `b`, breaks the numeric blob adjacency.
            let monotonic_runs = group_by_mut(cites, |a, b| {
                a.renders_citation_number
                    && b.renders_citation_number
                    && a.cnum.map(|x| x + 1) == b.cnum
                    && !a.has_locator
                    && !a.cite.has_suffix()
                    && !a.number_has_text_after
                    && !b.has_locator
                    && !b.cite.has_prefix()
                    && !b.cite.has_suffix()
                    && !b.number_has_text_before
            });
            for run in monotonic_runs {
                match run {
                    [] => log::warn!("run of citation numbers should never be empty"),
                    [single] => {
                        single.own_delimiter = Some(DelimKind::Layout);
                    }
                    [head, middle @ .., last] => {
                        head.own_delimiter = Some(if !middle.is_empty() {
                            DelimKind::Range
                        } else {
                            DelimKind::Layout
                        });
                        for ignored in middle {
                            ignored.destination = WhichStream::Nowhere;
                        }
                        last.own_delimiter = Some(DelimKind::Layout);
                    }
                }
            }
            // Per citeproc-js (`util_names_output.js:490-525`): any truthy `collapse`
            // (including `collapse="citation-number"` on styles that render `<names>` rather than
            // `citation-number`) suppresses repeated primary names on consecutive cites.
            let mut prev_name: Option<SmartString> = None;
            let mut prev_ix: Option<usize> = None;
            for ix in 0..cites.len() {
                if cites[ix].destination == WhichStream::Nowhere || cites[ix].renders_citation_number
                {
                    prev_name = None;
                    prev_ix = None;
                    continue;
                }
                let rendered = {
                    let tree = cites[ix].gen4.tree_ref();
                    tree.first_names_block()
                        .and_then(|node| tree.with_node(node).flatten(fmt, None))
                        .map(|flat| fmt.output(flat, false))
                        .filter(|s| !s.is_empty())
                };
                let has_names = rendered.is_some();
                let names_cut = has_names && rendered == prev_name;
                if names_cut {
                    suppress_names(&mut cites[ix], fmt);
                } else {
                    prev_name = rendered;
                }
                // Per citeproc-js (`CSL.getSpliceDelimiter`, citeproc_commonjs.js:7960-7962,
                // and `NameOutput.outputNames`, :12318-12338): `have_collapsed` is set for every
                // cite of a style with `collapse` and only cleared by a names block that is not
                // cut, or by a `<text variable>`. A cite that stays `have_collapsed` joins the
                // cite before it with the cite-group delimiter (the cut names) or the default
                // in-text `", "` (no names), instead of the layout delimiter.
                if (names_cut || !has_names)
                    && !cites[ix].clears_have_collapsed
                    && !has_explicit_after_collapse
                {
                    if let Some(prev) = prev_ix {
                        cites[prev].own_delimiter = Some(if names_cut {
                            DelimKind::CiteGroup
                        } else {
                            DelimKind::DefaultCiteGroup
                        });
                    }
                }
                prev_ix = Some(ix);
            }
            // Per citeproc-js (`api_cite.js:1024-1033`, `queue.js:573-672`):
            // Under `collapse="citation-number"` with an explicit `after-collapse-delimiter`:
            // - Collapsed ranges and non-locator cites still join with `layout/@delimiter`
            //   (since `have_collapsed` remains true for numeric cites).
            // - A cite with a locator uses `after-collapse-delimiter` unless it ends
            //   with a bare numeric locator AND the following cite is a bare `citation-number`
            //   (where citeproc-js's `NumericBlob.checkLast` promotes the next blob to
            //   `CSL.SUCCESSOR`, emitting `layout/@delimiter`).
            if has_explicit_after_collapse {
                for i in 0..cites.len().saturating_sub(1) {
                    if cites[i].destination == WhichStream::Nowhere || !cites[i].has_input_locator {
                        continue;
                    }
                    let next_is_bare_cnum = cites[i + 1..]
                        .iter()
                        .find(|c| c.destination != WhichStream::Nowhere)
                        .map_or(false, |next| {
                            next.renders_citation_number && !next.has_locator_or_affixes
                        });
                    if !(next_is_bare_cnum && cite_ends_with_bare_numeric(&cites[i], fmt)) {
                        cites[i].own_delimiter = Some(DelimKind::AfterCollapse);
                    }
                }
            }
        }
        Collapse::Year => {
            let by_name = group_by_mut(cites.as_mut(), |a, b| a.by_name() == b.by_name());
            for name_run in by_name {
                log::debug!(
                    "name_run: {:?}",
                    name_run
                        .iter()
                        .map(|x| (x.unique_name_number, x.own_delimiter))
                        .collect::<Vec<_>>()
                );
                match name_run {
                    [] => log::warn!("run of same name should never be empty"),
                    [single] => {
                        // Per citeproc-js (api_cite.js:1029): under `collapse="year"`,
                        // `after-collapse-delimiter` separates even single-cite name runs
                        // (falling back to `layout/@delimiter` when unset).
                        single.own_delimiter = Some(DelimKind::AfterCollapse);
                    }
                    [head, middle @ .., last] => {
                        head.own_delimiter = in_name_run_delim(head);
                        for cite in middle {
                            suppress_names(cite, fmt);
                            cite.own_delimiter = in_name_run_delim(cite);
                        }
                        suppress_names(last, fmt);
                    }
                }
            }
        }
        Collapse::YearSuffixRanged | Collapse::YearSuffix => {
            let ranged = collapse == Collapse::YearSuffixRanged;
            let by_name = group_by_mut(cites.as_mut(), |a, b| a.by_name() == b.by_name());
            for name_run in by_name {
                // Per citeproc-js (`api_cite.js:1029`): under `collapse="year-suffix-ranged"`
                // (as well as `collapse="year"`), `after-collapse-delimiter` separates even
                // single-cite name runs (`collapse !== "year-suffix"`), whereas under
                // `collapse="year-suffix"` single-cite runs use `layout/@delimiter` unless
                // they carry a locator.
                let name_run_end_delim = if ranged {
                    Some(DelimKind::AfterCollapse)
                } else {
                    name_run.last().and_then(|l| l.own_delimiter)
                };
                // suppress names in the tail.
                for cite in &mut name_run[1..] {
                    suppress_names(cite, fmt);
                }
                let by_year = group_by_mut(name_run, |a, b| a.by_year() == b.by_year());
                for year_run in by_year {
                    // Per citeproc-js (`node_datepart.js:70-78`): within a collapsed name run,
                    // any subsequent cite with the same year suppresses the year (even after a
                    // locator, affix, or non-monotonic year-suffix).
                    for cite in &mut year_run[1..] {
                        if let Partial::Filled(_) = cite.year_suffix {
                            suppress_year(cite);
                        } else if add_year_suffix {
                            let gen4 = Arc::make_mut(&mut cite.gen4);
                            gen4.tree_mut().suppress_year_without_suffix();
                        } else {
                            suppress_year(cite);
                        }
                    }
                    // Per citeproc-js (`queue.js:457-458,565-596,653-672`):
                    // `year-suffix-delimiter` (`successor_prefix`) is emitted between adjacent
                    // cites in a `year_run` only when the preceding cite ends with a live
                    // `NumericBlob` (bare year-suffix or bare numeric locator, or a year-suppressed
                    // single-blob year-suffix) and the next cite starts with a live `NumericBlob`
                    // (no prefix, suffix, or locator flattening it). Otherwise `splice_delimiter`
                    // (`in_name_run_delim`) is used (e.g. `Ahmed (2016b), (a)` when `<date>` has
                    // `suffix=")"`).
                    for i in 0..year_run.len().saturating_sub(1) {
                        let prev_live = !year_run[i].cite.has_suffix()
                            && if year_run[i].has_locator {
                                // citeproc-js keeps `year-suffix-delimiter` after a locator
                                // only for the first cite of a year run, or when the number
                                // stands alone (see `cite_ends_with_isolated_numeric`);
                                // otherwise the splice delimiter follows: `2000a–c, d, p. 5, e,f`.
                                cite_ends_with_bare_numeric(&year_run[i], fmt)
                                    && (i == 0 || cite_ends_with_isolated_numeric(&year_run[i], fmt))
                            } else if i > 0 {
                                true
                            } else {
                                cite_ends_with_bare_year_suffix(&year_run[i], fmt)
                            };
                        let next_live = !year_run[i + 1].cite.has_prefix()
                            && !year_run[i + 1].cite.has_suffix()
                            && !year_run[i + 1].has_locator;
                        year_run[i].own_delimiter = if prev_live && next_live {
                            Some(DelimKind::YearSuffix)
                        } else {
                            in_name_run_delim(&year_run[i])
                        };
                    }
                    if ranged {
                        let first_can_range = year_run.first().map_or(false, |c| {
                            !c.has_locator
                                && !c.cite.has_suffix()
                                && cite_ends_with_bare_year_suffix(c, fmt)
                        });
                        let range_slice = if first_can_range {
                            &mut year_run[..]
                        } else if year_run.len() > 1 {
                            &mut year_run[1..]
                        } else {
                            &mut year_run[0..0]
                        };
                        let rangeable_ysufs = group_by_mut(range_slice, |a, b| {
                            a.by_year_suffix().map(|ysuf| ysuf + 1) == b.by_year_suffix()
                                && !a.has_locator
                                && !a.cite.has_suffix()
                                && !b.has_locator
                                && !b.cite.has_prefix()
                                && !b.cite.has_suffix()
                        });
                        for ysuf_run in rangeable_ysufs {
                            if let [head, middle @ .., _last] = ysuf_run {
                                if !middle.is_empty() {
                                    head.own_delimiter = Some(DelimKind::Range);
                                    for ignored in middle {
                                        ignored.destination = WhichStream::Nowhere;
                                    }
                                }
                            }
                        }
                    }
                    if let Some(last) = year_run.last_mut() {
                        last.own_delimiter = in_name_run_delim(last);
                    }
                }
                log::debug!(
                    "name_run: {:?}",
                    name_run
                        .iter()
                        .map(|x| x.unique_name_number)
                        .collect::<Vec<_>>()
                );
                if let Some(last) = name_run.last_mut() {
                    if !(has_explicit_after_collapse && last.has_input_locator) {
                        last.own_delimiter = name_run_end_delim;
                    }
                }
            }
        }
    }
}

////////////////////////////////
// Cluster Modes & Cite Modes //
////////////////////////////////

/// If infix is `None`, returns None.
/// If Infix is `Some(None)`, returns a single space.
/// If Infix is `Some(Some(x))`, adjusts puncuated ends.
fn render_composite_infix<O: OutputFormat>(
    infix: Option<Option<&str>>,
    fmt: &O,
) -> Option<O::Build> {
    let mut infix: SmartString = infix?.unwrap_or(" ").into();
    if !infix.ends_with(" ") {
        infix.push(' ');
    }
    if infix.starts_with('\'') {
        infix.replace_range(0..1, "’");
    }
    let is_punc = citeproc_unicode::is_punctuation;
    if !infix
        .chars()
        .nth(0)
        .map_or(true, |x| x == ' ' || is_punc(x))
    {
        infix.insert(0, ' ');
    }
    Some(fmt.ingest(
        &infix,
        &IngestOptions::default(),
    ))
}

#[cfg(test)]
mod phase4_cluster_sort_tests {
    use crate::prelude::*;
    use crate::test::MockProcessor;
    use citeproc_db::{ClusterId, ClusterNumber, IntraNote};
    use citeproc_io::{
        Cite, Date, DateOrRange, Locator, Locators, Name, NumberLike, PersonName, Reference,
    };
    use csl::{CslType, DateVariable, LocatorType, NameVariable, Variable};
    use std::sync::Arc;

    fn person(family: &str, given: &str) -> Name {
        Name::Person(PersonName {
            family: Some(family.into()),
            given: Some(given.into()),
            is_latin_cyrillic: true,
            ..Default::default()
        })
    }

    fn ref_item(id: &str, authors: Vec<Name>, year: i32, title: &str) -> Reference {
        let mut r = Reference::empty(id.into(), CslType::ArticleJournal);
        r.name.insert(NameVariable::Author, authors);
        r.date
            .insert(DateVariable::Issued, DateOrRange::Single(Date::new(year, 0, 0)));
        r.ordinary.insert(Variable::Title, title.into());
        r
    }

    fn cite_with_page(id: &str, page: &str) -> Cite<crate::Markup> {
        let mut c = Cite::basic(id);
        c.locators = Some(Locators::Single(Locator {
            locator: NumberLike::Str(page.into()),
            loc_type: LocatorType::Page,
        }));
        c
    }

    #[test]
    fn apa_year_suffix_preserves_input_order_and_locator_delimiter() {
        let mut db = MockProcessor::new();
        let brandt_ruiz = || vec![person("Brandt", "Lars"), person("Ruiz", "Marisol")];
        db.insert_references(vec![
            ref_item("b2", brandt_ruiz(), 2018, "Renal outcomes"),
            ref_item("b1", brandt_ruiz(), 2018, "Cardiac outcomes"),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <macro name="author-short">
                <names variable="author"><name form="short" and="symbol"/></names>
              </macro>
              <macro name="author-sort">
                <names variable="author"><name name-as-sort-order="all" initialize-with=". "/></names>
              </macro>
              <macro name="year-date">
                <date variable="issued"><date-part name="year"/></date>
              </macro>
              <citation collapse="year" disambiguate-add-year-suffix="true">
                <sort>
                  <key macro="author-sort"/>
                  <key macro="year-date"/>
                </sort>
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=", ">
                    <text macro="author-short"/>
                    <text macro="year-date"/>
                    <group delimiter=" ">
                      <label variable="locator" form="short"/>
                      <text variable="locator"/>
                    </group>
                  </group>
                </layout>
              </citation>
              <bibliography>
                <sort>
                  <key macro="author-sort"/>
                  <key macro="year-date"/>
                  <key variable="title"/>
                </sort>
                <layout><text macro="author-sort"/> <text macro="year-date"/></layout>
              </bibliography>
            </style>"#,
        );
        db.init_clusters(vec![
            (
                ClusterId::new(1),
                ClusterNumber::InText(1),
                vec![cite_with_page("b2", "45"), Cite::basic("b1")],
            ),
            (
                ClusterId::new(2),
                ClusterNumber::InText(2),
                vec![Cite::basic("b2"), Cite::basic("b1")],
            ),
        ]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1), ClusterId::new(2)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(Brandt &#38; Ruiz, 2018b, p. 45, 2018a)"
        );
        assert_eq!(
            db.built_cluster(ClusterId::new(2)).as_str(),
            "(Brandt &#38; Ruiz, 2018b, 2018a)"
        );
    }

    #[test]
    fn harvard_grouped_sort_orders_given_names_and_preserves_year_suffix_tie() {
        let mut db = MockProcessor::new();
        let brandt_ruiz = || vec![person("Brandt", "Lars"), person("Ruiz", "Marisol")];
        db.insert_references(vec![
            ref_item("sara", vec![person("Ahmed", "Sara")], 2016, "Sleep"),
            ref_item("omar", vec![person("Ahmed", "Omar")], 2016, "Screen"),
            ref_item("b2", brandt_ruiz(), 2018, "Renal outcomes"),
            ref_item("b1", brandt_ruiz(), 2018, "Cardiac outcomes"),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <macro name="author-short">
                <names variable="author"><name form="short" and="text" initialize-with=". "/></names>
              </macro>
              <macro name="author-bib">
                <names variable="author"><name name-as-sort-order="all" initialize-with=". "/></names>
              </macro>
              <macro name="year-date">
                <date variable="issued"><date-part name="year"/></date>
              </macro>
              <citation collapse="year" disambiguate-add-givenname="true" disambiguate-add-year-suffix="true">
                <sort>
                  <key macro="year-date"/>
                </sort>
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=", ">
                    <text macro="author-short"/>
                    <text macro="year-date"/>
                    <group delimiter=" ">
                      <label variable="locator" form="short"/>
                      <text variable="locator"/>
                    </group>
                  </group>
                </layout>
              </citation>
              <bibliography>
                <sort>
                  <key macro="author-bib"/>
                  <key macro="year-date"/>
                  <key variable="title"/>
                </sort>
                <layout><text macro="author-bib"/> <text macro="year-date"/></layout>
              </bibliography>
            </style>"#,
        );
        db.init_clusters(vec![
            (
                ClusterId::new(1),
                ClusterNumber::InText(1),
                vec![Cite::basic("sara"), Cite::basic("omar")],
            ),
            (
                ClusterId::new(2),
                ClusterNumber::InText(2),
                vec![cite_with_page("b2", "45"), Cite::basic("b1")],
            ),
        ]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1), ClusterId::new(2)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(O. Ahmed, 2016; S. Ahmed, 2016)"
        );
        assert_eq!(
            db.built_cluster(ClusterId::new(2)).as_str(),
            "(Brandt and Ruiz, 2018b, p. 45, 2018a)"
        );
    }

    #[test]
    fn descending_grouped_sort_aerosol() {
        let mut db = MockProcessor::new();
        let brandt_ruiz = || vec![person("Brandt", "Lars"), person("Ruiz", "Marisol")];
        db.insert_references(vec![
            ref_item("b1", brandt_ruiz(), 2018, "Renal outcomes"),
            ref_item("b2", brandt_ruiz(), 2018, "Cardiac outcomes"),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <macro name="author-short">
                <names variable="author"><name form="short" and="text"/></names>
              </macro>
              <macro name="author">
                <names variable="author"><name name-as-sort-order="all" initialize-with=". "/></names>
              </macro>
              <macro name="issued">
                <date variable="issued"><date-part name="year"/></date>
              </macro>
              <citation collapse="year" cite-group-delimiter=", " disambiguate-add-year-suffix="true">
                <sort>
                  <key macro="issued" sort="descending"/>
                  <key macro="author"/>
                </sort>
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=" ">
                    <text macro="author-short"/>
                    <text macro="issued"/>
                  </group>
                  <group delimiter=" " prefix=", ">
                    <label variable="locator" form="short"/>
                    <text variable="locator"/>
                  </group>
                </layout>
              </citation>
              <bibliography>
                <sort>
                  <key macro="author"/>
                  <key macro="issued"/>
                </sort>
                <layout><text macro="author"/> <text macro="issued"/></layout>
              </bibliography>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![cite_with_page("b1", "45"), Cite::basic("b2")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(Brandt and Ruiz 2018b, 2018a, p. 45)"
        );
    }

    #[test]
    fn no_collapse_citation_sort_preserves_input_order_on_tie() {
        // Mirrors council-of-science-editors: no `collapse`, equal sort keys preserve input order.
        let mut db = MockProcessor::new();
        db.insert_references(vec![
            ref_item("sara", vec![person("Ahmed", "Sara")], 2016, "Sleep"),
            ref_item("omar", vec![person("Ahmed", "Omar")], 2016, "Screen"),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <macro name="author-short">
                <names variable="author"><name form="short" initialize-with=". "/></names>
              </macro>
              <macro name="author-bib">
                <names variable="author"><name name-as-sort-order="all" initialize-with=". "/></names>
              </macro>
              <macro name="year-date">
                <date variable="issued"><date-part name="year"/></date>
              </macro>
              <citation disambiguate-add-givenname="true" givenname-disambiguation-rule="by-cite">
                <sort>
                  <key variable="issued"/>
                  <key macro="author-short"/>
                </sort>
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=" ">
                    <text macro="author-short"/>
                    <text macro="year-date"/>
                  </group>
                </layout>
              </citation>
              <bibliography>
                <sort>
                  <key macro="author-bib"/>
                  <key variable="issued"/>
                </sort>
                <layout><text macro="author-bib"/></layout>
              </bibliography>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("sara"), Cite::basic("omar")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(S. Ahmed 2016; O. Ahmed 2016)"
        );
    }

    #[test]
    fn explicit_after_collapse_delimiter_iso690_and_chicago() {
        // ISO 690: after-collapse-delimiter="; " and layout delimiter="; " -> "; " inside group
        let mut db = MockProcessor::new();
        let brandt_ruiz = || vec![person("Brandt", "Lars"), person("Ruiz", "Marisol")];
        db.insert_references(vec![
            ref_item("b1", brandt_ruiz(), 2018, "Cardiac"),
            ref_item("b2", brandt_ruiz(), 2018, "Renal"),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <citation collapse="year" disambiguate-add-year-suffix="true" after-collapse-delimiter="; ">
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=" ">
                    <names variable="author"><name form="short" delimiter=", "/></names>
                    <date variable="issued"><date-part name="year"/></date>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("b1"), Cite::basic("b2")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(Brandt, Ruiz 2018a; 2018b)"
        );

        // Chicago: after-collapse-delimiter="; ", layout delimiter=", "
        let mut db2 = MockProcessor::new();
        db2.insert_references(vec![
            ref_item("w1", vec![person("Wong", "Richard")], 1999, "One"),
            ref_item("w2", vec![person("Wong", "Richard")], 2000, "Two"),
            ref_item("g1", vec![person("Garcia", "Maria")], 1998, "Three"),
        ]);
        db2.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <citation collapse="year" after-collapse-delimiter="; ">
                <layout prefix="(" suffix=")" delimiter=", ">
                  <group delimiter=", ">
                    <group delimiter=" ">
                      <names variable="author"><name form="short"/></names>
                      <date variable="issued"><date-part name="year"/></date>
                    </group>
                    <text variable="locator"/>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db2.init_clusters(vec![
            (
                ClusterId::new(1),
                ClusterNumber::InText(1),
                vec![
                    cite_with_page("w1", "328"),
                    cite_with_page("w2", "475"),
                    cite_with_page("g1", "67"),
                ],
            ),
            (
                ClusterId::new(2),
                ClusterNumber::InText(2),
                vec![Cite::basic("w1"), Cite::basic("w2"), Cite::basic("g1")],
            ),
        ]);
        db2.set_clusters_ordered(Arc::new(vec![ClusterId::new(1), ClusterId::new(2)]));
        assert_eq!(
            db2.built_cluster(ClusterId::new(1)).as_str(),
            "(Wong 1999, 328; 2000, 475; Garcia 1998, 67)"
        );
        assert_eq!(
            db2.built_cluster(ClusterId::new(2)).as_str(),
            "(Wong 1999, 2000; Garcia 1998)"
        );
    }

    #[test]
    fn year_suffix_collapse_with_locator_and_prefix() {
        let mut db = MockProcessor::new();
        let brandt = || vec![person("Brandt", "Lars")];
        db.insert_references(vec![
            ref_item("a", brandt(), 2018, "A"),
            ref_item("b", brandt(), 2018, "B"),
            ref_item("c", brandt(), 2018, "C"),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <citation collapse="year-suffix" disambiguate-add-year-suffix="true">
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=", ">
                    <names variable="author"><name form="short"/></names>
                    <date variable="issued"><date-part name="year"/></date>
                    <group delimiter=" ">
                      <label variable="locator" form="short"/>
                      <text variable="locator"/>
                    </group>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![cite_with_page("a", "45"), Cite::basic("b"), Cite::basic("c")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(Brandt, 2018a, p. 45; b; c)"
        );

        // Ranged year-suffix with leading prefix collapses to 2018a–c
        let mut db2 = MockProcessor::new();
        db2.insert_references(vec![
            ref_item("a", brandt(), 2018, "A"),
            ref_item("b", brandt(), 2018, "B"),
            ref_item("c", brandt(), 2018, "C"),
        ]);
        db2.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <citation collapse="year-suffix-ranged" disambiguate-add-year-suffix="true" year-suffix-delimiter=", ">
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=", ">
                    <names variable="author"><name form="short"/></names>
                    <date variable="issued"><date-part name="year"/></date>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        let mut a_pre = Cite::basic("a");
        a_pre.prefix = Some("see ".into());
        db2.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![a_pre, Cite::basic("b"), Cite::basic("c")],
        )]);
        db2.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db2.built_cluster(ClusterId::new(1)).as_str(),
            "(see Brandt, 2018a\u{2013}c)"
        );
    }

    #[test]
    fn disambiguate_by_cite_incremental2_grouped_sort() {
        let mut db = MockProcessor::new();
        db.insert_references(vec![
            ref_item(
                "ITEM-1",
                vec![
                    person("Baines", "T. S."),
                    person("Lightfoot", "H. W."),
                    person("Benedettini", "O."),
                    person("Kay", "J. M."),
                ],
                2009,
                "Servitization",
            ),
            ref_item(
                "ITEM-2",
                vec![
                    person("Baines", "T. S."),
                    person("Lightfoot", "H. W."),
                    person("Kay", "J. M."),
                ],
                2009,
                "Servitized",
            ),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <macro name="author">
                <names variable="author">
                  <name name-as-sort-order="all" and="text" sort-separator=", " initialize-with="." delimiter=", " delimiter-precedes-last="never"/>
                </names>
              </macro>
              <macro name="author-short">
                <names variable="author">
                  <name form="short" and="text" delimiter=", " initialize-with="." delimiter-precedes-last="never"/>
                </names>
              </macro>
              <macro name="issued-year">
                <date variable="issued"><date-part name="year"/></date>
              </macro>
              <citation et-al-min="3" et-al-use-first="1" disambiguate-add-year-suffix="true" disambiguate-add-names="true" disambiguate-add-givenname="true" collapse="year">
                <sort>
                  <key macro="author"/>
                  <key macro="issued-year"/>
                </sort>
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=", ">
                    <text macro="author-short"/>
                    <text macro="issued-year"/>
                  </group>
                </layout>
              </citation>
              <bibliography et-al-min="8" et-al-use-first="7">
                <sort>
                  <key macro="author"/>
                  <key macro="issued-year"/>
                </sort>
                <layout><text macro="author"/></layout>
              </bibliography>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("ITEM-1"), Cite::basic("ITEM-2")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(Baines, Lightfoot and Kay, 2009; Baines, Lightfoot, Benedettini, et al., 2009)"
        );
    }

    /// CSL test-suite `bugreports_EnvAndUrb`. The names are only rendered under the first
    /// `disambiguate="true"` and the title under the second. Expanding the names makes the cites
    /// unique, so `citeproc-js` stops at the first level and never renders the title.
    #[test]
    fn disambiguate_true_stops_when_expanded_names_are_unique() {
        let mut db = MockProcessor::new();
        db.insert_references(vec![
            ref_item(
                "ITEM-1",
                vec![
                    person("Baines", "T. S."),
                    person("Benedettini", "O."),
                    person("Kay", "J. M."),
                ],
                2000,
                "Title One",
            ),
            ref_item(
                "ITEM-2",
                vec![
                    person("Baines", "T. S."),
                    person("Gump", "F."),
                    person("Kay", "J. M."),
                ],
                2000,
                "Title Two",
            ),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0" default-locale="en-GB">
              <citation et-al-min="7" et-al-use-first="1" disambiguate-add-names="true" disambiguate-add-givenname="true">
                <layout suffix="." delimiter="; ">
                  <choose>
                    <if position="subsequent">
                      <group delimiter=", ">
                        <text variable="first-reference-note-number" prefix="See reference "/>
                        <choose>
                          <if disambiguate="true">
                            <names variable="author">
                              <name form="short" and="text" sort-separator=", " delimiter=", " delimiter-precedes-last="never" et-al-min="3" et-al-use-first="1" initialize-with=" "/>
                            </names>
                          </if>
                        </choose>
                        <choose>
                          <if disambiguate="true">
                            <text variable="title" quotes="true" text-case="title" form="short"/>
                          </if>
                        </choose>
                      </group>
                    </if>
                    <else>
                      <group delimiter=", ">
                        <names variable="author">
                          <name and="text" sort-separator=", " delimiter=", " delimiter-precedes-last="never" initialize-with=" " name-as-sort-order="first" initialize="false"/>
                        </names>
                        <text variable="title" quotes="true"/>
                      </group>
                    </else>
                  </choose>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![
            (
                ClusterId::new(1),
                ClusterNumber::Note(IntraNote::Single(1)),
                vec![Cite::basic("ITEM-1"), Cite::basic("ITEM-2")],
            ),
            (
                ClusterId::new(2),
                ClusterNumber::Note(IntraNote::Single(2)),
                vec![Cite::basic("ITEM-1")],
            ),
            (
                ClusterId::new(3),
                ClusterNumber::Note(IntraNote::Single(3)),
                vec![Cite::basic("ITEM-2")],
            ),
        ]);
        db.set_clusters_ordered(Arc::new(vec![
            ClusterId::new(1),
            ClusterId::new(2),
            ClusterId::new(3),
        ]));
        assert_eq!(
            db.built_cluster(ClusterId::new(2)).as_str(),
            "See reference 1, Baines et al."
        );
        assert_eq!(
            db.built_cluster(ClusterId::new(3)).as_str(),
            "See reference 1, Baines et al."
        );
    }

    #[test]
    fn numeric_collapse_allows_leading_prefix_and_skips_citation_label() {
        let mut db = MockProcessor::new();
        db.insert_references(vec![
            ref_item("i1", vec![person("Lee", "J.")], 2021, "One"),
            ref_item("i2", vec![person("Adeyemi", "T.")], 2021, "Two"),
            ref_item("i3", vec![person("Gallagher", "P.")], 2023, "Three"),
            ref_item("i4", vec![person("Smith", "A.")], 2024, "Four"),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <citation collapse="citation-number">
                <sort><key variable="citation-number"/></sort>
                <layout delimiter="," vertical-align="sup">
                  <text variable="citation-number"/>
                </layout>
              </citation>
            </style>"#,
        );
        let mut c1_pre = Cite::basic("i1");
        c1_pre.prefix = Some("<i>contra</i> ".into());
        let mut c2_pre = Cite::basic("i2");
        c2_pre.prefix = Some("<i>contra</i> ".into());
        let mut c4_suf = Cite::basic("i4");
        c4_suf.suffix = Some(" end".into());
        db.init_clusters(vec![
            (
                ClusterId::new(1),
                ClusterNumber::InText(1),
                vec![c1_pre.clone(), Cite::basic("i2"), Cite::basic("i3")],
            ),
            (
                ClusterId::new(2),
                ClusterNumber::InText(2),
                vec![Cite::basic("i1"), c2_pre, Cite::basic("i3"), Cite::basic("i4")],
            ),
            (
                ClusterId::new(3),
                ClusterNumber::InText(3),
                vec![c1_pre, Cite::basic("i2"), Cite::basic("i3"), c4_suf],
            ),
        ]);
        db.set_clusters_ordered(Arc::new(vec![
            ClusterId::new(1),
            ClusterId::new(2),
            ClusterId::new(3),
        ]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "<sup><i>contra</i> 1\u{2013}3</sup>"
        );
        assert_eq!(
            db.built_cluster(ClusterId::new(2)).as_str(),
            "<sup>1,<i>contra</i> 2\u{2013}4</sup>"
        );
        assert_eq!(
            db.built_cluster(ClusterId::new(3)).as_str(),
            "<sup><i>contra</i> 1\u{2013}3,4 end</sup>"
        );

        // Label style with collapse="citation-number" must NOT collapse citation-label into a range
        let mut db_lbl = MockProcessor::new();
        db_lbl.insert_references(vec![
            ref_item("i1", vec![person("Lee", "J.")], 2021, "One"),
            ref_item("i2", vec![person("Adeyemi", "T.")], 2021, "Two"),
            ref_item("i3", vec![person("Gallagher", "P.")], 2023, "Three"),
        ]);
        db_lbl.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <citation collapse="citation-number">
                <sort><key variable="citation-number"/></sort>
                <layout prefix="[" suffix="]" delimiter=", ">
                  <text variable="citation-label"/>
                </layout>
              </citation>
            </style>"#,
        );
        db_lbl.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("i1"), Cite::basic("i2"), Cite::basic("i3")],
        )]);
        db_lbl.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db_lbl.built_cluster(ClusterId::new(1)).as_str(),
            "[Lee21, Adey21, Gall23]"
        );
    }

    #[test]
    fn numeric_collapse_skips_cites_with_a_citation_number_label() {
        // `journal-of-emerging-investigators` (citeproc-js 1.4.63): `<label variable="citation-number"/>`
        // renders the term, and its string between the numbers keeps them from collapsing:
        // `(citation1)` and `(citation23; citation24; citation25)`.
        let mut db = MockProcessor::new();
        db.insert_references(vec![
            ref_item("i1", vec![person("Lee", "J.")], 2021, "One"),
            ref_item("i2", vec![person("Adeyemi", "T.")], 2021, "Two"),
            ref_item("i3", vec![person("Gallagher", "P.")], 2023, "Three"),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <citation collapse="citation-number">
                <sort><key variable="citation-number"/></sort>
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group>
                    <label variable="citation-number"/>
                    <text variable="citation-number"/>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![
            (
                ClusterId::new(1),
                ClusterNumber::InText(1),
                vec![Cite::basic("i1")],
            ),
            (
                ClusterId::new(2),
                ClusterNumber::InText(2),
                vec![Cite::basic("i1"), Cite::basic("i2"), Cite::basic("i3")],
            ),
        ]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1), ClusterId::new(2)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(citation1)"
        );
        assert_eq!(
            db.built_cluster(ClusterId::new(2)).as_str(),
            "(citation1; citation2; citation3)"
        );
    }

    #[test]
    fn punctuated_suffix_does_not_insert_space_when_layout_delimiter_is_empty() {
        // Mirrors bugreports_MissingItemInJoin: empty layout delimiter + suffix=" This."
        let mut db = MockProcessor::new();
        db.insert_references(vec![
            ref_item("i1", vec![person("Aalto", "Alan")], 2000, "Book One"),
            ref_item("i2", vec![person("Álvarez", "Ajax")], 2000, "Book Two"),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="note">
              <citation>
                <layout>
                  <names variable="author" font-style="italic"><name form="short"/></names>
                  <text variable="title" prefix=", "/>
                </layout>
              </citation>
            </style>"#,
        );
        let mut c1 = Cite::basic("i1");
        c1.suffix = Some(" This.".into());
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::Note(IntraNote::Single(1)),
            vec![c1, Cite::basic("i2")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "<i>Aalto</i>, Book One This.<i>Álvarez</i>, Book Two"
        );
    }

    #[test]
    fn authorless_substituted_cites_do_not_group_with_cite_group_delimiter() {
        let mut db = MockProcessor::new();
        let mut leg = Reference::empty("leg".into(), CslType::Legislation);
        leg.ordinary
            .insert(Variable::Title, "Data Protection Act 2018".into());
        leg.date
            .insert(DateVariable::Issued, DateOrRange::Single(Date::new(2018, 0, 0)));

        let mut lc = Reference::empty("lc".into(), CslType::LegalCase);
        lc.ordinary.insert(Variable::Title, "Smith v Jones".into());
        lc.date
            .insert(DateVariable::Issued, DateOrRange::Single(Date::new(2001, 0, 0)));

        let mut leg_same_2020 = Reference::empty("leg2".into(), CslType::Legislation);
        leg_same_2020
            .ordinary
            .insert(Variable::Title, "Data Protection Act 2018".into());
        leg_same_2020
            .date
            .insert(DateVariable::Issued, DateOrRange::Single(Date::new(2020, 0, 0)));

        let mut ed1 = Reference::empty("ed1".into(), CslType::Book);
        ed1.name
            .insert(NameVariable::Editor, vec![person("Smith", "Alice")]);
        ed1.ordinary.insert(Variable::Title, "Edited One".into());
        ed1.date
            .insert(DateVariable::Issued, DateOrRange::Single(Date::new(2018, 0, 0)));

        let mut ed2 = Reference::empty("ed2".into(), CslType::Book);
        ed2.name
            .insert(NameVariable::Editor, vec![person("Smith", "Alice")]);
        ed2.ordinary.insert(Variable::Title, "Edited Two".into());
        ed2.date
            .insert(DateVariable::Issued, DateOrRange::Single(Date::new(2020, 0, 0)));

        db.insert_references(vec![leg, lc, leg_same_2020, ed1, ed2]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <macro name="author-short">
                <names variable="author">
                  <name form="short" and="symbol" delimiter=", "/>
                  <substitute>
                    <names variable="editor"/>
                    <choose>
                      <if type="legal_case legislation" match="any">
                        <text variable="title" form="short" font-style="italic"/>
                      </if>
                      <else>
                        <text variable="title" form="short" quotes="true"/>
                      </else>
                    </choose>
                  </substitute>
                </names>
              </macro>
              <macro name="issued-year">
                <date variable="issued"><date-part name="year"/></date>
              </macro>
              <citation collapse="year" disambiguate-add-year-suffix="true">
                <sort>
                  <key macro="author-short"/>
                  <key macro="issued-year"/>
                </sort>
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=", ">
                    <text macro="author-short"/>
                    <text macro="issued-year"/>
                  </group>
                  <text variable="locator" prefix=": "/>
                </layout>
              </citation>
            </style>"#,
        );
        let c_leg = cite_with_page("leg", "5");
        let c_lc = cite_with_page("lc", "4");
        db.init_clusters(vec![
            (
                ClusterId::new(1),
                ClusterNumber::InText(1),
                vec![c_leg, c_lc],
            ),
            (
                ClusterId::new(2),
                ClusterNumber::InText(2),
                vec![Cite::basic("leg"), Cite::basic("leg2")],
            ),
            (
                ClusterId::new(3),
                ClusterNumber::InText(3),
                vec![Cite::basic("ed1"), Cite::basic("ed2")],
            ),
        ]);
        db.set_clusters_ordered(Arc::new(vec![
            ClusterId::new(1),
            ClusterId::new(2),
            ClusterId::new(3),
        ]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(<i>Data Protection Act 2018</i>, 2018: 5; <i>Smith v Jones</i>, 2001: 4)"
        );
        assert_eq!(
            db.built_cluster(ClusterId::new(2)).as_str(),
            "(<i>Data Protection Act 2018</i>, 2018; <i>Data Protection Act 2018</i>, 2020)"
        );
        assert_eq!(
            db.built_cluster(ClusterId::new(3)).as_str(),
            "(Smith, 2018, 2020)"
        );

        // Nameless year-only style (`magic_ImplicitYearSuffixExplicitDelimiter`) still collapses.
        let mut db_year_only = MockProcessor::new();
        db_year_only.insert_references(vec![
            ref_item("y1", vec![person("Doe", "John")], 1965, "One"),
            ref_item("y2", vec![person("Doe", "John")], 1965, "Two"),
        ]);
        db_year_only.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <citation year-suffix-delimiter="," disambiguate-add-year-suffix="true" collapse="year-suffix">
                <layout prefix="(" suffix=")" delimiter="; ">
                  <date variable="issued"><date-part name="year"/></date>
                </layout>
              </citation>
            </style>"#,
        );
        db_year_only.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("y1"), Cite::basic("y2")],
        )]);
        db_year_only.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db_year_only.built_cluster(ClusterId::new(1)).as_str(),
            "(1965a,b)"
        );
    }

    /// Pinned to citeproc-js 1.4.63 (`CSL.getSpliceDelimiter`, citeproc_commonjs.js:7958-7973):
    /// a cite without a `<names>` block keeps `have_collapsed` (default `", "`) or
    /// `use_cite_group_delimiter` (explicit `cite-group-delimiter`) from the cite before it, and a
    /// year-suffix that is the first output of a nested group leaks `year-suffix-delimiter`.
    #[test]
    fn splice_delimiter_replay_matches_citeproc_js() {
        fn run(attrs: &str, layout: &str, order: &[&str]) -> String {
            let mut db = MockProcessor::new();
            db.insert_references(vec![
                ref_item("a1", vec![person("Smith", "A")], 2020, "T1"),
                ref_item("a2", vec![person("Smith", "A")], 2021, "T2"),
                ref_item("a3", vec![person("Smith", "A")], 2020, "T6"),
                ref_item("n1", vec![], 2015, "T3"),
                ref_item("b1", vec![person("Jones", "B")], 2019, "T4"),
                ref_item("c1", vec![person("Zed", "B")], 2021, "T5"),
                ref_item("z1", vec![person("Zed", "B")], 2019, "T7"),
            ]);
            db.set_style_text(&format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
                <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
                  <macro name="au"><names variable="author"><name form="short"/></names></macro>
                  <macro name="yr"><date variable="issued"><date-part name="year"/></date></macro>
                  <citation {attrs}>
                    <layout prefix="(" suffix=")" delimiter="; ">{layout}</layout>
                  </citation>
                </style>"#
            ));
            db.init_clusters(vec![(
                ClusterId::new(1),
                ClusterNumber::InText(1),
                order.iter().map(|id| Cite::basic(*id)).collect(),
            )]);
            db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
            db.built_cluster(ClusterId::new(1)).to_string()
        }
        let plain = r#"<group delimiter=", "><text macro="au"/><text macro="yr"/></group>"#;
        // authorless cite after a collapsed run: default in-text ", "
        assert_eq!(
            run(r#"collapse="year""#, plain, &["a1", "a2", "n1", "z1"]),
            "(Smith, 2020, 2021, 2015; Zed, 2019)"
        );
        // authorless cite after a cite group: the explicit cite-group-delimiter
        assert_eq!(
            run(r#"cite-group-delimiter=" | ""#, plain, &["a1", "a2", "n1", "z1"]),
            "(Smith, 2020 | Smith, 2021 | 2015; Zed, 2019)"
        );
        // year-suffix as the first output of a nested group: `year-suffix-delimiter` leaks in
        // front of the cite, whereas a flatter group does not.
        let nested = r#"<group delimiter=", "><group><group delimiter=" "><text macro="au"/><text macro="yr"/></group><text variable="year-suffix"/></group></group>"#;
        let flat = r#"<group delimiter=", "><group delimiter=" "><text macro="au"/><text macro="yr"/></group><text variable="year-suffix"/></group>"#;
        let attrs =
            r#"collapse="year-suffix" year-suffix-delimiter="|" disambiguate-add-year-suffix="true""#;
        assert_eq!(
            run(attrs, nested, &["b1", "a1", "a3", "c1"]),
            "(Jones 2019|Smith 2020a|b; Zed 2021)"
        );
        assert_eq!(
            run(attrs, flat, &["b1", "a1", "a3", "c1"]),
            "(Jones 2019; Smith 2020, a|b; Zed 2021)"
        );
    }

    #[test]
    fn citation_number_after_collapse_delimiter_with_locators() {
        let mut db = MockProcessor::new();
        db.insert_references(vec![
            ref_item("n1", vec![person("One", "A.")], 2020, "T1"),
            ref_item("n2", vec![person("Two", "B.")], 2020, "T2"),
            ref_item("n3", vec![person("Three", "C.")], 2020, "T3"),
            ref_item("n4", vec![person("Four", "D.")], 2020, "T4"),
            ref_item("n5", vec![person("Five", "E.")], 2020, "T5"),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <citation collapse="citation-number" after-collapse-delimiter="; ">
                <sort><key variable="citation-number"/></sort>
                <layout prefix="[" suffix="]" delimiter=", ">
                  <text variable="citation-number"/>
                  <group delimiter=" ">
                    <label variable="locator" form="short" prefix=" "/>
                    <text variable="locator"/>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        let cite_loc = |id: &str, loc_type: LocatorType, val: &str| {
            let mut c = Cite::basic(id);
            c.locators = Some(Locators::Single(Locator {
                locator: NumberLike::Str(val.into()),
                loc_type,
            }));
            c
        };
        let mut n2_pre = Cite::basic("n2");
        n2_pre.prefix = Some("see ".into());
        db.init_clusters(vec![
            // Register all 5 in order so citation-numbers are 1..5
            (
                ClusterId::new(1),
                ClusterNumber::InText(1),
                vec![
                    Cite::basic("n1"),
                    Cite::basic("n2"),
                    Cite::basic("n3"),
                    Cite::basic("n4"),
                    Cite::basic("n5"),
                ],
            ),
            // Two cites with locators -> after-collapse-delimiter ("; ")
            (
                ClusterId::new(2),
                ClusterNumber::InText(2),
                vec![
                    cite_loc("n1", LocatorType::Paragraph, "4"),
                    cite_loc("n2", LocatorType::Section, "5"),
                ],
            ),
            // Collapsed range followed by non-adjacent cite -> layout delimiter (", ")
            (
                ClusterId::new(3),
                ClusterNumber::InText(3),
                vec![
                    Cite::basic("n1"),
                    Cite::basic("n2"),
                    Cite::basic("n3"),
                    Cite::basic("n5"),
                ],
            ),
            // Bare numeric locator followed by bare citation-number -> layout delimiter (", ")
            (
                ClusterId::new(4),
                ClusterNumber::InText(4),
                vec![
                    cite_loc("n1", LocatorType::Page, "2"),
                    Cite::basic("n2"),
                    Cite::basic("n3"),
                ],
            ),
            // Non-numeric locator followed by bare citation-number -> after-collapse-delimiter ("; ")
            (
                ClusterId::new(5),
                ClusterNumber::InText(5),
                vec![
                    cite_loc("n1", LocatorType::Paragraph, "4a"),
                    Cite::basic("n2"),
                ],
            ),
            // Locator followed by prefixed cite -> after-collapse-delimiter ("; ")
            (
                ClusterId::new(6),
                ClusterNumber::InText(6),
                vec![
                    cite_loc("n1", LocatorType::Paragraph, "4"),
                    n2_pre,
                    Cite::basic("n3"),
                ],
            ),
        ]);
        db.set_clusters_ordered(Arc::new(vec![
            ClusterId::new(1),
            ClusterId::new(2),
            ClusterId::new(3),
            ClusterId::new(4),
            ClusterId::new(5),
            ClusterId::new(6),
        ]));
        assert_eq!(db.built_cluster(ClusterId::new(2)).as_str(), "[1 para. 4; 2 sec. 5]");
        assert_eq!(db.built_cluster(ClusterId::new(3)).as_str(), "[1\u{2013}3, 5]");
        assert_eq!(db.built_cluster(ClusterId::new(4)).as_str(), "[1 p. 2, 2, 3]");
        assert_eq!(db.built_cluster(ClusterId::new(5)).as_str(), "[1 para. 4a; 2]");
        assert_eq!(db.built_cluster(ClusterId::new(6)).as_str(), "[1 para. 4; see 2, 3]");
    }

    #[test]
    fn year_suffix_single_cite_with_locator_preserves_explicit_after_collapse_delimiter() {
        let mut db = MockProcessor::new();
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation collapse="year-suffix" after-collapse-delimiter="; " disambiguate-add-year-suffix="true">
    <layout prefix="(" suffix=")" delimiter=", ">
      <group delimiter=" ">
        <names variable="author"><name form="short"/></names>
        <date variable="issued"><date-part name="year"/></date>
      </group>
      <text variable="locator" prefix=": "/>
    </layout>
  </citation>
</style>"#,
        );
        let mk = |id: &str, family: &str, year: i32| {
            let mut r = Reference::empty(id.into(), CslType::Book);
            r.name.insert(NameVariable::Author, vec![person(family, "A")]);
            r.date
                .insert(DateVariable::Issued, DateOrRange::Single(Date::new(year, 0, 0)));
            r
        };
        db.insert_references(vec![mk("a", "Smith", 2020), mk("b", "Jones", 2021)]);
        let mut cite_a = Cite::basic("a");
        cite_a.locators = Some(Locators::Single(Locator {
            locator: NumberLike::Str("5".into()),
            loc_type: LocatorType::Page,
        }));
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![cite_a, Cite::basic("b")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));

        assert_eq!(db.built_cluster(ClusterId::new(1)).as_str(), "(Smith 2020: 5; Jones 2021)");
    }

    #[test]
    fn punc_prefix_after_suffix_keeps_inter_cite_delimiter() {
        let mut db = MockProcessor::new();
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation>
    <layout prefix="(" suffix=")" delimiter="; ">
      <text variable="title"/>
    </layout>
  </citation>
</style>"#,
        );
        let mk = |id: &str, title: &str| {
            let mut r = Reference::empty(id.into(), CslType::Book);
            r.ordinary.insert(Variable::Title, title.into());
            r
        };
        db.insert_references(vec![mk("a", "Alpha"), mk("b", "Beta")]);
        let mut c1 = Cite::basic("a");
        c1.suffix = Some("note".into());
        let mut c2 = Cite::basic("b");
        c2.prefix = Some(", see".into());
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![c1, c2],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));

        // Preceding cite had a suffix ("note"), so the "; " delimiter must NOT be popped
        // before the punctuation-leading prefix ", see".
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(Alpha note; , see Beta)"
        );
    }

    #[test]
    fn group_by_name_rotation_preserves_order_of_interleaved_groups() {
        let mut db = MockProcessor::new();
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation collapse="year">
    <layout prefix="(" suffix=")" delimiter="; ">
      <group delimiter=" ">
        <names variable="author"><name form="short"/></names>
        <date variable="issued"><date-part name="year"/></date>
      </group>
    </layout>
  </citation>
</style>"#,
        );
        let mk = |id: &str, family: &str, year: i32| {
            let mut r = Reference::empty(id.into(), CslType::Book);
            r.name.insert(NameVariable::Author, vec![person(family, "A")]);
            r.date
                .insert(DateVariable::Issued, DateOrRange::Single(Date::new(year, 0, 0)));
            r
        };
        db.insert_references(vec![
            mk("a1", "Alpha", 2001),
            mk("b1", "Beta", 2002),
            mk("c1", "Gamma", 2003),
            mk("a2", "Alpha", 2004),
            mk("b2", "Beta", 2005),
        ]);
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![
                Cite::basic("a1"),
                Cite::basic("b1"),
                Cite::basic("c1"),
                Cite::basic("a2"),
                Cite::basic("b2"),
            ],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        let fmt = Markup::default();
        let cite_ids = db.cluster_cites(ClusterId::new(1));
        let mut cites: Vec<super::CiteInCluster<Markup>> = cite_ids
            .iter()
            .copied()
            .map(|cid| {
                let cite = cid.lookup(&db);
                let gen4 = db.ir_fully_disambiguated(cid);
                super::CiteInCluster::new(cid, cite, csl::Position::First, None, gen4, &fmt)
            })
            .collect();
        super::group_by_name(&fmt, Some(csl::Collapse::Year), true, &mut cites);
        let ordered: Vec<&str> = cites.iter().map(|c| c.cite.ref_id.as_ref()).collect();
        assert_eq!(ordered, vec!["a1", "a2", "b1", "b2", "c1"]);
    }

    #[test]
    fn phase7_authorless_and_anon_cites_group_with_default_cite_group_delimiter() {
        let mut case1 = Reference::empty("case1".into(), CslType::LegalCase);
        case1.ordinary.insert(Variable::Title, "Smith v Jones".into());
        case1.date.insert(
            DateVariable::Issued,
            DateOrRange::Single(Date::new(2001, 0, 0)),
        );
        let mut stat1 = Reference::empty("stat1".into(), CslType::Legislation);
        stat1
            .ordinary
            .insert(Variable::Title, "Data Protection Act 2018".into());
        stat1.date.insert(
            DateVariable::Issued,
            DateOrRange::Single(Date::new(2018, 0, 0)),
        );
        let cite_loc = |id: &str, loc_type: LocatorType, val: &str| {
            let mut c = Cite::basic(id);
            c.locators = Some(Locators::Single(Locator {
                locator: NumberLike::Str(val.into()),
                loc_type,
            }));
            c
        };

        // 1. Bare authorless cites (`acta-chiropterologica` / `amphibia-reptilia`)
        let mut db = MockProcessor::new();
        db.insert_references(vec![case1.clone(), stat1.clone()]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation collapse="year" disambiguate-add-year-suffix="true">
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=", ">
                    <names variable="author"><name form="short"/></names>
                    <date variable="issued"><date-part name="year"/></date>
                    <text variable="locator"/>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![
                cite_loc("case1", LocatorType::Paragraph, "4"),
                cite_loc("stat1", LocatorType::Section, "5"),
            ],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(2001, 4, 2018, 5)"
        );

        // 2. `<text term="anonymous" text-case="capitalize-first"/>` (`alcohol-and-alcoholism`)
        let mut db_anon = MockProcessor::new();
        db_anon.insert_references(vec![case1.clone(), stat1.clone()]);
        db_anon.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0" default-locale="en-US">
              <macro name="anon">
                <choose>
                  <if variable="author editor translator" match="none">
                    <text term="anonymous" form="short" text-case="capitalize-first"/>
                  </if>
                </choose>
              </macro>
              <citation collapse="year" disambiguate-add-year-suffix="true">
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=", ">
                    <group>
                      <names variable="author"><name form="short"/></names>
                      <text macro="anon"/>
                    </group>
                    <date variable="issued"><date-part name="year"/></date>
                    <group delimiter=" ">
                      <label variable="locator" form="short"/>
                      <text variable="locator"/>
                    </group>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db_anon.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![
                cite_loc("case1", LocatorType::Paragraph, "4"),
                cite_loc("stat1", LocatorType::Section, "5"),
            ],
        )]);
        db_anon.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db_anon.built_cluster(ClusterId::new(1)).as_str(),
            "(Anon., 2001, para. 4, Anon., 2018, sec. 5)"
        );

        // 3. Explicit custom `cite-group-delimiter="; "` still uses default `", "` for authorless cites
        let mut db_cgd = MockProcessor::new();
        db_cgd.insert_references(vec![
            case1,
            stat1,
            ref_item("s1", vec![person("Smith", "A.")], 2001, "One"),
            ref_item("s2", vec![person("Smith", "A.")], 2018, "Two"),
        ]);
        db_cgd.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation collapse="year" cite-group-delimiter="; ">
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=", ">
                    <names variable="author"><name form="short"/></names>
                    <date variable="issued"><date-part name="year"/></date>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db_cgd.init_clusters(vec![
            (
                ClusterId::new(1),
                ClusterNumber::InText(1),
                vec![Cite::basic("s1"), Cite::basic("s2")],
            ),
            (
                ClusterId::new(2),
                ClusterNumber::InText(2),
                vec![Cite::basic("case1"), Cite::basic("stat1")],
            ),
        ]);
        db_cgd.set_clusters_ordered(Arc::new(vec![ClusterId::new(1), ClusterId::new(2)]));
        assert_eq!(
            db_cgd.built_cluster(ClusterId::new(1)).as_str(),
            "(Smith, 2001; 2018)"
        );
        assert_eq!(
            db_cgd.built_cluster(ClusterId::new(2)).as_str(),
            "(2001, 2018)"
        );
    }

    #[test]
    fn phase7_year_suffix_ranged_after_collapse_delimiter_and_arachne_delimiters() {
        // 1. `annual-reviews-author-date`: `collapse="year-suffix-ranged"` + `after-collapse-delimiter="; "`
        let mut db = MockProcessor::new();
        db.insert_references(vec![
            ref_item("d1", vec![person("d'Alembert", "Jean")], 2010, "Elements"),
            ref_item("v1", vec![person("van der Berg", "Jan")], 2014, "Stroke"),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation collapse="year-suffix-ranged" year-suffix-delimiter="," after-collapse-delimiter="; " disambiguate-add-year-suffix="true">
                <layout prefix="(" suffix=")" delimiter=", ">
                  <group delimiter=" ">
                    <names variable="author"><name form="short"/></names>
                    <date variable="issued"><date-part name="year"/></date>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        let mut v_affix = Cite::basic("v1");
        v_affix.prefix = Some("see also ".into());
        v_affix.suffix = Some(", passim".into());
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("d1"), v_affix],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(d’Alembert 2010; see also van der Berg 2014, passim)"
        );

        // 2. `arachne`: `<date prefix="(" suffix=")">` flattens first year-suffix blob -> `", "`
        // while bare numeric locator `45` (even without space after `p.`) leaves a live NumericBlob -> `"; "`
        let mut db2 = MockProcessor::new();
        db2.insert_references(vec![
            ref_item("a1", vec![person("Ahmed", "Sara")], 2016, "Sleep"),
            ref_item("a2", vec![person("Ahmed", "Omar")], 2016, "Screen"),
        ]);
        db2.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation collapse="year-suffix" disambiguate-add-year-suffix="true">
                <layout delimiter="; ">
                  <group delimiter=", ">
                    <group delimiter=" ">
                      <names variable="author"><name form="short"/></names>
                      <date variable="issued" prefix="(" suffix=")"><date-part name="year"/></date>
                    </group>
                    <group>
                      <label variable="locator" form="short"/>
                      <text variable="locator"/>
                    </group>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db2.init_clusters(vec![
            (
                ClusterId::new(1),
                ClusterNumber::InText(1),
                vec![Cite::basic("a1"), Cite::basic("a2")],
            ),
            (
                ClusterId::new(2),
                ClusterNumber::InText(2),
                vec![cite_with_page("a1", "45"), Cite::basic("a2")],
            ),
        ]);
        db2.set_clusters_ordered(Arc::new(vec![ClusterId::new(1), ClusterId::new(2)]));
        assert_eq!(
            db2.built_cluster(ClusterId::new(1)).as_str(),
            "Ahmed (2016a), (b)"
        );
        assert_eq!(
            db2.built_cluster(ClusterId::new(2)).as_str(),
            "Ahmed (2016a), p.45; (b)"
        );
    }

    #[test]
    fn phase7_author_only_strips_etal_italics_and_cite_suffix_keeps_comma_outside_quotes() {
        // 1. `cambridge-university-press-author-date`: `mode="author-only"` strips `<et-al font-style="italic"/>`
        let mut db = MockProcessor::new();
        db.insert_references(vec![ref_item(
            "y",
            vec![
                person("Yamamoto", "A."),
                person("B", "B."),
                person("C", "C."),
            ],
            2020,
            "Study",
        )]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation et-al-min="3" et-al-use-first="1">
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=" ">
                    <names variable="author">
                      <name form="short"/>
                      <et-al font-style="italic"/>
                    </names>
                    <date variable="issued"><date-part name="year"/></date>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        let mut ao = Cite::basic("y");
        ao.mode = Some(citeproc_io::CiteMode::AuthorOnly);
        db.init_clusters(vec![
            (
                ClusterId::new(1),
                ClusterNumber::InText(1),
                vec![Cite::basic("y")],
            ),
            (ClusterId::new(2), ClusterNumber::InText(2), vec![ao]),
        ]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1), ClusterId::new(2)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(Yamamoto <i>et al.</i> 2020)"
        );
        assert_eq!(
            db.built_cluster(ClusterId::new(2)).as_str(),
            "Yamamoto et al."
        );

        // 2. Cite suffix `, passim` stays outside closing quote while `. More text` pulls period inside
        let mut db2 = MockProcessor::new();
        db2.insert_references(vec![ref_item(
            "v1",
            vec![person("van der Berg", "Jan")],
            2014,
            "Stroke Pathways in Rural Districts",
        )]);
        db2.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0" default-locale="en-US">
              <locale xml:lang="en-US">
                <style-options punctuation-in-quote="true"/>
              </locale>
              <citation>
                <layout suffix="." delimiter="; ">
                  <group delimiter=", ">
                    <names variable="author"><name form="short"/></names>
                    <text variable="title" quotes="true"/>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        let mut c_comma = Cite::basic("v1");
        c_comma.prefix = Some("see also ".into());
        c_comma.suffix = Some(", passim".into());
        let mut c_period = Cite::basic("v1");
        c_period.suffix = Some(". More text".into());
        db2.init_clusters(vec![
            (
                ClusterId::new(1),
                ClusterNumber::Note(IntraNote::Single(1)),
                vec![c_comma],
            ),
            (
                ClusterId::new(2),
                ClusterNumber::Note(IntraNote::Single(2)),
                vec![c_period],
            ),
        ]);
        db2.set_clusters_ordered(Arc::new(vec![ClusterId::new(1), ClusterId::new(2)]));
        assert_eq!(
            db2.built_cluster(ClusterId::new(1)).as_str(),
            "see also van der Berg, “Stroke Pathways in Rural Districts”, passim."
        );
        assert_eq!(
            db2.built_cluster(ClusterId::new(2)).as_str(),
            "van der Berg, “Stroke Pathways in Rural Districts.” More text."
        );
    }

    #[test]
    fn phase8_numeric_entities_in_layout_affixes_and_delimiters() {
        // 1. Double-escaped numeric entity in layout delimiter (`;&amp;#xA;`)
        let mut db = MockProcessor::new();
        let brandt_ruiz = || vec![person("Brandt", "Lars"), person("Ruiz", "Marisol")];
        db.insert_references(vec![
            ref_item("b1", brandt_ruiz(), 2018, "Renal"),
            ref_item("b2", brandt_ruiz(), 2018, "Cardiac"),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
              <citation collapse="year" disambiguate-add-year-suffix="true">
                <layout delimiter=";&amp;#xA;">
                  <group delimiter=", ">
                    <names variable="author"><name form="short" and="symbol"/></names>
                    <date variable="issued"><date-part name="year"/></date>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::Note(IntraNote::Single(1)),
            vec![Cite::basic("b1"), Cite::basic("b2")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "Brandt &#38; Ruiz, 2018a;\n2018b"
        );

        // 2. Double-escaped tab entity in layout prefix (`prefix="&amp;#9;"`)
        let mut db2 = MockProcessor::new();
        db2.insert_references(vec![ref_item("b1", brandt_ruiz(), 2018, "Renal")]);
        db2.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
              <citation>
                <layout delimiter="; " prefix="&amp;#9;" suffix=".">
                  <group delimiter=" ">
                    <names variable="author"><name form="short" and="symbol"/></names>
                    <date variable="issued"><date-part name="year"/></date>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db2.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::Note(IntraNote::Single(1)),
            vec![Cite::basic("b1")],
        )]);
        db2.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db2.built_cluster(ClusterId::new(1)).as_str(),
            "\tBrandt &#38; Ruiz 2018."
        );
    }

    #[test]
    fn phase8_suppress_author_with_leading_disambiguate_choose() {
        // Mirrors ABNT styles with a leading `<choose><if disambiguate="true">` before `<group><text macro="author-short"/>...`
        let mut db = MockProcessor::new();
        db.insert_references(vec![ref_item(
            "p1",
            vec![person("Patel", "Nisha")],
            2013,
            "Interventions",
        )]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <macro name="author-short">
                <names variable="author"><name form="short"/></names>
              </macro>
              <citation collapse="year" disambiguate-add-year-suffix="true">
                <layout prefix="(" suffix=")" delimiter="; ">
                  <choose>
                    <if disambiguate="true">
                      <text variable="title" form="short"/>
                    </if>
                  </choose>
                  <group>
                    <text macro="author-short" suffix=", "/>
                    <date variable="issued"><date-part name="year"/></date>
                    <group prefix=", " delimiter=" ">
                      <label variable="locator" form="short"/>
                      <text variable="locator"/>
                    </group>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        let mut c = cite_with_page("p1", "52");
        c.mode = Some(citeproc_io::CiteMode::SuppressAuthor);
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![c],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(2013, p. 52)"
        );
    }

    #[test]
    fn phase8_empty_cites_after_pos_zero_dropped() {
        let mut db = MockProcessor::new();
        let e1 = Reference::empty("e1".into(), CslType::PaperConference);
        let e2 = Reference::empty("e2".into(), CslType::Article);
        let mut w = Reference::empty("w".into(), CslType::Webpage);
        w.ordinary.insert(Variable::Title, "Guidance".into());
        db.insert_references(vec![e1, e2, w]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
              <citation>
                <layout delimiter="; ">
                  <choose>
                    <if type="webpage">
                      <text variable="title"/>
                    </if>
                  </choose>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![
            (
                ClusterId::new(1),
                ClusterNumber::Note(IntraNote::Single(1)),
                vec![Cite::basic("e1"), Cite::basic("e2"), Cite::basic("w")],
            ),
            (
                ClusterId::new(2),
                ClusterNumber::Note(IntraNote::Single(2)),
                vec![Cite::basic("w"), Cite::basic("e1"), Cite::basic("w")],
            ),
        ]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1), ClusterId::new(2)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "[CSL STYLE ERROR: reference with no printed form.]; Guidance"
        );
        assert_eq!(
            db.built_cluster(ClusterId::new(2)).as_str(),
            "Guidance; Guidance"
        );
    }

    #[test]
    fn phase8_citation_grouping_and_delimiter_edge_cases() {
        let brandt_ruiz = || vec![person("Brandt", "Lars"), person("Ruiz", "Marisol")];

        // 1. `din-1505-2-alphanumeric`: `collapse="year"` with `citation-label` joins with `", "`
        let mut db1 = MockProcessor::new();
        db1.insert_references(vec![
            ref_item("b1", brandt_ruiz(), 2018, "Renal"),
            ref_item("b2", brandt_ruiz(), 2018, "Cardiac"),
        ]);
        db1.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation collapse="year" disambiguate-add-year-suffix="true">
                <layout prefix="[" suffix="]" delimiter="; ">
                  <group delimiter=", ">
                    <text variable="citation-label"/>
                    <group>
                      <label variable="locator" form="short"/>
                      <text variable="locator"/>
                    </group>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db1.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![cite_with_page("b1", "45"), Cite::basic("b2")],
        )]);
        db1.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db1.built_cluster(ClusterId::new(1)).as_str(),
            "[BrRu18a, p.45, BrRu18b]"
        );

        // 2. Numeric `collapse="year"` with `delimiter=","` keeps `","` (update_mode === NUMERIC)
        let mut db2 = MockProcessor::new();
        db2.insert_references(vec![
            ref_item("b1", brandt_ruiz(), 2018, "Renal"),
            ref_item("b2", brandt_ruiz(), 2018, "Cardiac"),
        ]);
        db2.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation collapse="year">
                <sort><key variable="citation-number"/></sort>
                <layout prefix="[" suffix="]" delimiter=",">
                  <text variable="citation-number"/>
                </layout>
              </citation>
            </style>"#,
        );
        db2.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("b1"), Cite::basic("b2")],
        )]);
        db2.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(db2.built_cluster(ClusterId::new(1)).as_str(), "[1,2]");

        // 3. Empty `cite-group-delimiter=""` falls back to default `", "`
        let mut db3 = MockProcessor::new();
        db3.insert_references(vec![
            ref_item("b1", brandt_ruiz(), 2018, "Renal"),
            ref_item("b2", brandt_ruiz(), 2018, "Cardiac"),
        ]);
        db3.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation collapse="year" disambiguate-add-year-suffix="true" cite-group-delimiter="">
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=", ">
                    <names variable="author"><name form="short" and="symbol"/></names>
                    <date variable="issued"><date-part name="year"/></date>
                    <text variable="locator"/>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db3.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![cite_with_page("b1", "45"), Cite::basic("b2")],
        )]);
        db3.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db3.built_cluster(ClusterId::new(1)).as_str(),
            "(Brandt &#38; Ruiz, 2018a, 45, 2018b)"
        );

        // 4. `cite-group-delimiter` takes precedence over `year-suffix-delimiter` for successor_prefix
        let mut db4 = MockProcessor::new();
        db4.insert_references(vec![
            ref_item("b1", brandt_ruiz(), 2018, "Renal"),
            ref_item("b2", brandt_ruiz(), 2018, "Cardiac"),
        ]);
        db4.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation collapse="year-suffix" disambiguate-add-year-suffix="true" cite-group-delimiter=", " year-suffix-delimiter=",">
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=", ">
                    <names variable="author"><name form="short" and="text"/></names>
                    <date variable="issued"><date-part name="year"/></date>
                    <group>
                      <label variable="locator" form="short"/>
                      <text variable="locator"/>
                    </group>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db4.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![cite_with_page("b1", "45"), Cite::basic("b2")],
        )]);
        db4.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db4.built_cluster(ClusterId::new(1)).as_str(),
            "(Brandt and Ruiz, 2018a, p.45, b)"
        );

        // 5. `collapse="citation-number"` on non-numeric note style still collapses repeated names
        let mut db5 = MockProcessor::new();
        db5.insert_references(vec![
            ref_item("b1", brandt_ruiz(), 2018, "Renal"),
            ref_item("b2", brandt_ruiz(), 2018, "Cardiac"),
        ]);
        db5.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
              <citation collapse="citation-number" disambiguate-add-year-suffix="true">
                <layout delimiter="; " suffix=".">
                  <group delimiter=" ">
                    <names variable="author"><name form="short" delimiter=", "/></names>
                    <date variable="issued"><date-part name="year"/></date>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db5.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::Note(IntraNote::Single(1)),
            vec![Cite::basic("b1"), Cite::basic("b2")],
        )]);
        db5.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db5.built_cluster(ClusterId::new(1)).as_str(),
            "Brandt, Ruiz 2018a; 2018b."
        );
    }

    /// citeproc-js drops the year of a collapsed cite whose year equals the previous cite's under
    /// `collapse="year-suffix-ranged"` + `disambiguate-add-year-suffix`, even with no suffix to
    /// show (citeproc_commonjs.js:10129-10139). Pinned to the `informal-logic` citation job:
    /// citeproc-js renders `(Ahmed 2016)` for the same item cited twice.
    #[test]
    fn year_suffix_collapse_drops_repeated_year_without_a_suffix() {
        let mut db = MockProcessor::new();
        db.insert_references(vec![ref_item(
            "a1",
            vec![person("Ahmed", "Sara")],
            2016,
            "Sleep",
        )]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <macro name="author-short">
                <names variable="author"><name form="short" and="symbol"/></names>
              </macro>
              <macro name="year-date">
                <date variable="issued"><date-part name="year"/></date>
              </macro>
              <citation collapse="year-suffix-ranged" disambiguate-add-year-suffix="true">
                <layout prefix="(" suffix=")" delimiter=", ">
                  <group delimiter=" ">
                    <text macro="author-short"/>
                    <text macro="year-date"/>
                  </group>
                </layout>
              </citation>
              <bibliography><layout><text variable="title"/></layout></bibliography>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("a1"), Cite::basic("a1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(db.built_cluster(ClusterId::new(1)).as_str(), "(Ahmed 2016)");
    }

    /// citeproc-js capitalizes the first term of a note cluster whether or not the cite's author
    /// is suppressed (`state.tmp.term_predecessor`, citeproc_commonjs.js:8153, 15530). Pinned to
    /// the `cambridge-quarterly-of-healthcare-ethics` citation job (`see Note, ...`).
    #[test]
    fn first_term_is_capitalized_when_the_author_is_suppressed() {
        let mut db = MockProcessor::new();
        db.insert_references(vec![ref_item(
            "b1",
            vec![person("Doe", "J")],
            2016,
            "T",
        )]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="note">
              <citation>
                <layout suffix=".">
                  <group delimiter=", ">
                    <text term="note" prefix="see "/>
                    <names variable="author"><name/></names>
                    <text variable="title"/>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        let mut suppressed = Cite::basic("b1");
        suppressed.mode = Some(citeproc_io::CiteMode::SuppressAuthor);
        db.init_clusters(vec![
            (
                ClusterId::new(1),
                ClusterNumber::Note(IntraNote::Single(1)),
                vec![suppressed],
            ),
            (
                ClusterId::new(2),
                ClusterNumber::Note(IntraNote::Single(2)),
                vec![Cite::basic("b1")],
            ),
        ]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1), ClusterId::new(2)]));
        assert_eq!(db.built_cluster(ClusterId::new(1)).as_str(), "see Note, T.");
        assert_eq!(
            db.built_cluster(ClusterId::new(2)).as_str(),
            "see Note, J Doe, T."
        );
    }

    /// A macro call that renders nothing and tries no variable makes citeproc-js forget the
    /// variables its enclosing group tried before it (citeproc_commonjs.js:10753-10755), so the
    /// group still renders its term. Pinned to citeproc-js output on the `clay-minerals` style's
    /// `<group><label variable="page"/><text variable="page"/><text term="in"/>...
    /// <text macro="container-contributors"/></group>` shape: `(in)`.
    #[test]
    fn group_forgets_missing_variable_before_an_empty_macro_call() {
        let mut db = MockProcessor::new();
        db.insert_references(vec![ref_item("d1", vec![person("Doe", "J")], 2016, "T")]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <macro name="empty">
                <choose><if type="chapter"><text value="x"/></if></choose>
              </macro>
              <citation>
                <layout prefix="(" suffix=")">
                  <group delimiter=" ">
                    <text variable="container-title"/>
                    <text term="in"/>
                    <text macro="empty"/>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("d1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(db.built_cluster(ClusterId::new(1)).as_str(), "(in)");
    }

    /// citeproc-js sets `have_collapsed` for every cite of a style with a non-empty `collapse`
    /// and only a names block that is not cut clears it, so a cite whose repeated names were cut
    /// is joined with `", "` (`CSL.getSpliceDelimiter`, citeproc_commonjs.js:7960-7962), not the
    /// layout delimiter. Pinned to the `alkoholizmus-a-drogove-zavislosti` citation job:
    /// citeproc-js renders `(Brandt & Ruiz, 2018, , 2018)` for two Brandt and Ruiz cites.
    #[test]
    fn citation_number_collapse_cut_names_join_with_default_cite_group_delimiter() {
        let brandt_ruiz = || vec![person("Brandt", "Lars"), person("Ruiz", "Marisol")];
        let mut db = MockProcessor::new();
        db.insert_references(vec![
            ref_item("b1", brandt_ruiz(), 2018, "Renal"),
            ref_item("b2", brandt_ruiz(), 2019, "Cardiac"),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation collapse="citation-number">
                <layout prefix="(" suffix=")" delimiter="; ">
                  <names variable="author">
                    <name form="short"/>
                  </names>
                  <date variable="issued" form="numeric" date-parts="year" prefix=", "/>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("b1"), Cite::basic("b2")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(Brandt, Ruiz, 2018, , 2019)"
        );
    }

    #[test]
    fn phase9_have_collapsed_ast_semantics() {
        let make_authorless = |id: &str, ctype: CslType, year: i32, vol: &str| {
            let mut r = Reference::empty(id.into(), ctype);
            r.ordinary.insert(Variable::Title, "Untitled".into());
            r.number
                .insert(csl::NumberVariable::Volume, NumberLike::Str(vol.into()));
            r.date
                .insert(DateVariable::Issued, DateOrRange::Single(Date::new(year, 0, 0)));
            r
        };
        let cite_with_loc = |id: &str, loc_type: LocatorType, loc: &str| {
            let mut c = Cite::basic(id);
            c.locators = Some(Locators::Single(Locator {
                locator: NumberLike::Str(loc.into()),
                loc_type,
            }));
            c
        };

        // 1. `<number variable="volume"/>` does NOT clear `have_collapsed` (`the-accounting-review`, `drug-development-research`)
        let mut db1 = MockProcessor::new();
        db1.insert_references(vec![
            make_authorless("c1", CslType::LegalCase, 2001, "1"),
            make_authorless("s1", CslType::Legislation, 2018, "2"),
        ]);
        db1.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0" default-locale="en-US">
              <macro name="anon">
                <choose>
                  <if variable="author editor translator" match="none">
                    <text term="anonymous" form="short" text-case="capitalize-first"/>
                  </if>
                </choose>
              </macro>
              <macro name="contributors-short">
                <names variable="author">
                  <name form="short"/>
                  <substitute>
                    <names variable="editor"/>
                    <names variable="translator"/>
                  </substitute>
                </names>
                <text macro="anon"/>
              </macro>
              <citation collapse="year">
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=", ">
                    <group delimiter=" ">
                      <text macro="contributors-short"/>
                      <date variable="issued"><date-part name="year"/></date>
                    </group>
                    <group>
                      <text term="volume" form="short" suffix=" "/>
                      <number variable="volume" form="numeric"/>
                      <label variable="locator" form="short" prefix=", " suffix=" "/>
                      <text variable="locator"/>
                    </group>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db1.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![
                cite_with_loc("c1", LocatorType::Paragraph, "4"),
                cite_with_loc("s1", LocatorType::Section, "5"),
            ],
        )]);
        db1.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db1.built_cluster(ClusterId::new(1)).as_str(),
            "(Anon. 2001, vol. 1, para. 4, Anon. 2018, vol. 2, sec. 5)"
        );

        // 2. Attempting a missing `<text variable="publisher"/>` inside `<names><substitute>`
        //    DOES clear `have_collapsed = false` even when `<text term="anonymous"/>` renders after it
        //    (`university-of-york-harvard`, `plant-genetic-resources`, `comparative-population-studies`).
        let mut db2 = MockProcessor::new();
        db2.insert_references(vec![
            make_authorless("c1", CslType::LegalCase, 2001, "1"),
            make_authorless("s1", CslType::Legislation, 2018, "2"),
        ]);
        db2.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0" default-locale="en-US">
              <macro name="anon">
                <text term="anonymous" form="short" text-case="capitalize-first" strip-periods="true"/>
              </macro>
              <macro name="author-short">
                <names variable="author">
                  <name form="short"/>
                  <substitute>
                    <names variable="editor"/>
                    <text variable="publisher" form="short"/>
                    <text macro="anon"/>
                  </substitute>
                </names>
              </macro>
              <citation collapse="year">
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=", ">
                    <text macro="author-short"/>
                    <date variable="issued"><date-part name="year"/></date>
                    <group>
                      <label variable="locator" form="short"/>
                      <text variable="locator"/>
                    </group>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db2.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![
                cite_with_loc("c1", LocatorType::Paragraph, "4"),
                cite_with_loc("s1", LocatorType::Section, "5"),
            ],
        )]);
        db2.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db2.built_cluster(ClusterId::new(1)).as_str(),
            "(Anon, 2001, para.4; Anon, 2018, sec.5)"
        );

        // 3. `<choose>` branch evaluating a missing `<text variable="title-short"/>` on one cite
        //    clears `have_collapsed` for that cite (`soziologiemagazin`).
        let mut db3 = MockProcessor::new();
        db3.insert_references(vec![
            make_authorless("c1", CslType::LegalCase, 2001, "1"),
            make_authorless("s1", CslType::Legislation, 2018, "2"),
        ]);
        db3.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0" default-locale="en-US">
              <citation collapse="year">
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=": ">
                    <group delimiter=" ">
                      <choose>
                        <if type="legislation">
                          <text variable="title-short"/>
                        </if>
                        <else>
                          <names variable="author">
                            <name form="short"/>
                            <substitute>
                              <group>
                                <text term="anonymous" form="short" text-case="capitalize-first"/>
                              </group>
                            </substitute>
                          </names>
                        </else>
                      </choose>
                      <date variable="issued"><date-part name="year"/></date>
                    </group>
                    <text variable="locator"/>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db3.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![
                cite_with_loc("c1", LocatorType::Paragraph, "4"),
                cite_with_loc("s1", LocatorType::Section, "5"),
            ],
        )]);
        db3.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db3.built_cluster(ClusterId::new(1)).as_str(),
            "(Anon. 2001: 4; 2018: 5)"
        );

        // 4. `<text term="anonymous"/>` BEFORE `<text variable="title"/>` inside `<substitute>`
        //    short-circuits substitution so `<text variable="title"/>` is never executed and
        //    `have_collapsed` remains `true`.
        let mut db4 = MockProcessor::new();
        db4.insert_references(vec![
            make_authorless("c1", CslType::LegalCase, 2001, "1"),
            make_authorless("s1", CslType::Legislation, 2018, "2"),
        ]);
        db4.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0" default-locale="en-US">
              <citation collapse="year">
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=" ">
                    <names variable="author">
                      <name form="short"/>
                      <substitute>
                        <text term="anonymous" form="short" text-case="capitalize-first"/>
                        <text variable="title"/>
                      </substitute>
                    </names>
                    <date variable="issued"><date-part name="year"/></date>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db4.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("c1"), Cite::basic("s1")],
        )]);
        db4.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db4.built_cluster(ClusterId::new(1)).as_str(),
            "(Anon. 2001, Anon. 2018)"
        );

        // 5. `collapse="year-suffix"` with `<number variable="volume"/>` (`drug-development-research`)
        //    also keeps `have_collapsed = true` and joins with `", "`.
        let mut db5 = MockProcessor::new();
        db5.insert_references(vec![
            make_authorless("c1", CslType::LegalCase, 2001, "1"),
            make_authorless("s1", CslType::Legislation, 2018, "2"),
        ]);
        db5.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0" default-locale="en-US">
              <macro name="anon">
                <choose>
                  <if variable="author editor translator" match="none">
                    <text term="anonymous" form="short" text-case="capitalize-first"/>
                  </if>
                </choose>
              </macro>
              <macro name="contributors-short">
                <names variable="author">
                  <name form="short"/>
                  <substitute>
                    <names variable="editor"/>
                    <names variable="translator"/>
                  </substitute>
                </names>
                <text macro="anon"/>
              </macro>
              <citation collapse="year-suffix" disambiguate-add-year-suffix="true">
                <layout prefix="[" suffix="]" delimiter="; ">
                  <group delimiter=", ">
                    <group delimiter=" ">
                      <text macro="contributors-short"/>
                      <date variable="issued"><date-part name="year"/></date>
                    </group>
                    <group>
                      <text term="volume" form="short" suffix=" "/>
                      <number variable="volume" form="numeric"/>
                      <label variable="locator" form="short" prefix=", " suffix=" "/>
                      <text variable="locator"/>
                    </group>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db5.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![
                cite_with_loc("c1", LocatorType::Paragraph, "4"),
                cite_with_loc("s1", LocatorType::Section, "5"),
            ],
        )]);
        db5.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db5.built_cluster(ClusterId::new(1)).as_str(),
            "[Anon. 2001, vol. 1, para. 4, Anon. 2018, vol. 2, sec. 5]"
        );
    }

    #[test]
    fn year_suffix_run_after_a_later_cite_with_locator_uses_the_splice_delimiter() {
        // citeproc-js: `(Doe 2000a–c, d, p. 5, e,f)`. The cite `d` carries a locator and breaks
        // the run, so `e` follows with the cite-group delimiter `, ` and not with
        // `year-suffix-delimiter`; the run `e,f` goes on with `year-suffix-delimiter`.
        let mut db = MockProcessor::new();
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation collapse="year-suffix-ranged" year-suffix-delimiter="," disambiguate-add-year-suffix="true">
    <layout prefix="(" suffix=")" delimiter=", ">
      <group delimiter=" ">
        <names variable="author"><name form="short"/></names>
        <date variable="issued"><date-part name="year"/></date>
      </group>
      <group prefix=", p. "><text variable="locator"/></group>
    </layout>
  </citation>
</style>"#,
        );
        let ids = ["a", "b", "c", "d", "e", "f"];
        let refs = ids
            .iter()
            .map(|id| {
                let mut r = Reference::empty((*id).into(), CslType::Book);
                r.name.insert(NameVariable::Author, vec![person("Doe", "J")]);
                r.ordinary.insert(Variable::Title, id.to_uppercase().into());
                r.date
                    .insert(DateVariable::Issued, DateOrRange::Single(Date::new(2000, 0, 0)));
                r
            })
            .collect();
        db.insert_references(refs);
        let cites = ids
            .iter()
            .map(|id| {
                let mut c = Cite::basic(*id);
                if *id == "d" {
                    c.locators = Some(Locators::Single(Locator {
                        locator: NumberLike::Str("5".into()),
                        loc_type: LocatorType::Page,
                    }));
                }
                c
            })
            .collect();
        db.init_clusters(vec![(ClusterId::new(1), ClusterNumber::InText(1), cites)]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(Doe 2000a\u{2013}c, d, p. 5, e,f)"
        );
    }
}
