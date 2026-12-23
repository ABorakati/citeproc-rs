use super::finite_automata::{Nfa, NfaEdge, NodeIndex, SharedNfa};
use super::ref_context::NameNfaCacheKey;
use crate::names::{NameTokenBuilt, OneNameVar};
use crate::prelude::*;
use citeproc_io::{Name, PersonName};
use csl::variables::*;
use csl::{
    Affixes, Atom, DemoteNonDroppingParticle, GivenNameDisambiguationRule as GNDR, Name as NameEl,
    NameForm, Names, Position, Style,
};
use csl::FnvHashMap;
use std::hash::{Hash, Hasher};
use smallvec::SmallVec;
use std::sync::Arc;

#[derive(Clone, PartialEq, Eq, Hash)]
enum NameNfaStep {
    Edge(EdgeData),
    Person(SmallVec<[EdgeData; 4]>),
}

fn push_wrap_prefix(
    fmt: &Markup,
    formatting: Option<Formatting>,
    affixes: Option<&Affixes>,
    steps: &mut Vec<NameNfaStep>,
) {
    if let Some(a) = affixes {
        if !a.prefix.is_empty() {
            steps.push(NameNfaStep::Edge(EdgeData::Output(a.prefix.as_str().into())));
        }
    }
    let stack = fmt.tag_stack(formatting.unwrap_or_default(), None);
    let mut open_tags = SmartString::new();
    fmt.stack_preorder(&mut open_tags, &stack);
    if !open_tags.is_empty() {
        steps.push(NameNfaStep::Edge(EdgeData::Output(open_tags)));
    }
}

fn push_wrap_suffix(
    fmt: &Markup,
    formatting: Option<Formatting>,
    affixes: Option<&Affixes>,
    steps: &mut Vec<NameNfaStep>,
) {
    let stack = fmt.tag_stack(formatting.unwrap_or_default(), None);
    let mut close_tags = SmartString::new();
    fmt.stack_postorder(&mut close_tags, &stack);
    if !close_tags.is_empty() {
        steps.push(NameNfaStep::Edge(EdgeData::Output(close_tags)));
    }
    if let Some(a) = affixes {
        if !a.suffix.is_empty() {
            steps.push(NameNfaStep::Edge(EdgeData::Output(a.suffix.as_str().into())));
        }
    }
}

fn compute_expanded_person_edges(
    style: &Style,
    fmt: &Markup,
    name_part_space: &'static str,
    mut dn: DisambNameData,
    stack: Formatting,
    strip_periods: bool,
) -> SmallVec<[EdgeData; 4]> {
    let mut seen: SmallVec<[EdgeData; 4]> = SmallVec::new();
    let first_edge = dn.single_name_edge_with(style, fmt, name_part_space, stack, strip_periods);
    seen.push(first_edge);
    if !style.citation.disambiguate_add_givenname {
        return seen;
    }
    let rule = style.citation.givenname_disambiguation_rule;
    for pass in dn.disamb_iter(rule) {
        dn.apply_upto_pass(pass);
        let edge = dn.single_name_edge_with(style, fmt, name_part_space, stack, strip_periods);
        if !seen.contains(&edge) {
            seen.push(edge);
        }
    }
    seen
}

fn stub_non_empty_nfa() -> SharedNfa {
    let mut nfa = Nfa::new();
    let a = nfa.graph.add_node(());
    let b = nfa.graph.add_node(());
    nfa.start.insert(a);
    nfa.accepting.insert(b);
    SharedNfa::new(nfa)
}

fn step_cannot_match_empty(step: &NameNfaStep) -> bool {
    match step {
        NameNfaStep::Edge(EdgeData::Output(s)) => !s.is_empty(),
        NameNfaStep::Edge(_) => true,
        NameNfaStep::Person(vs) => {
            !vs.is_empty()
                && vs
                    .iter()
                    .all(|v| !matches!(v, EdgeData::Output(s) if s.is_empty()))
        }
    }
}

impl Disambiguation<Markup> for Names {
    fn ref_ir(
        &self,
        db: &dyn IrDatabase,
        ctx: &RefContext<Markup>,
        state: &mut IrState,
        stack: Formatting,
    ) -> (RefIR, GroupVars) {
        let fmt = ctx.format;
        let style = ctx.style;
        let locale = ctx.locale;
        let names_inheritance =
            state
                .name_override
                .inherited_names_options(&ctx.name_el, &ctx.names_delimiter, &self);

        let child_stack = names_inheritance
            .formatting
            .map_or(stack, |mine| stack.override_with(mine));

        let mut seq = RefIrSeq {
            contents: Vec::with_capacity(self.variables.len()),
            formatting: names_inheritance.formatting,
            affixes: names_inheritance.affixes.clone(),
            delimiter: names_inheritance.delimiter.clone(),
            ..Default::default()
        };

        let cache_key = if !ctx.skip_name_nfa && ctx.name_nfa_cache.is_some() {
            let mut suppressed_vars: SmallVec<[NameVariable; 4]> = SmallVec::new();
            for &v in &self.variables {
                if state.is_suppressed_name(v) {
                    suppressed_vars.push(v);
                }
            }
            Some(NameNfaCacheKey {
                names_ptr: self as *const Names as usize,
                position: ctx.position,
                stack,
                strip_periods: state.strip_periods(),
                suppressed_vars,
                names_inheritance: names_inheritance.clone(),
            })
        } else {
            None
        };

        if let (Some(cache), Some(key)) = (ctx.name_nfa_cache, cache_key.as_ref()) {
            // `<substitute>` below may add to the cache, so the borrow must end here
            let hit = match cache.borrow().get(key) {
                Some(cached) => {
                    for (rnir, nfa) in cached {
                        seq.contents.push(RefIR::Name(rnir.clone(), nfa.clone()));
                    }
                    true
                }
                None => false,
            };
            if hit {
                state.maybe_suppress_name_vars(&self.variables);
                if seq.contents.is_empty() {
                    if let Some(subst) = self.substitute.as_ref() {
                        for el in subst.0.iter() {
                            let mut new_state = state.clone();
                            let old = new_state
                                .name_override
                                .replace_name_overrides_for_substitute(names_inheritance.clone());
                            let (ir, gv) = el.ref_ir(db, ctx, &mut new_state, stack);
                            if !ir.is_empty() {
                                new_state.name_override.restore_name_overrides(old);
                                *state = new_state;
                                return (ir, gv);
                            }
                        }
                    }
                    return (RefIR::Edge(None), GroupVars::Missing);
                }
                return (RefIR::seq(seq), GroupVars::Important);
            }
        }

        let name_part_space = crate::names::name_part_space(&db.default_lang());
        let and_term = locale.and_term(None).map(SmartString::from);
        let etal_term = locale.et_al_term(names_inheritance.et_al.as_ref());
        let etal_term_ref = etal_term.as_ref().map(|(a, b)| {
            let term = SmartString::from(a.as_str());
            let term = if state.strip_periods() {
                citeproc_io::lazy::lazy_replace_char_owned(term, '.', "")
            } else {
                term
            };
            (term, b.clone())
        });
        let mut runner = OneNameVar {
            name_el: &names_inheritance.name,
            bump_name_count: 0,
            fmt,
            demote_non_dropping_particle: style.demote_non_dropping_particle,
            initialize_with_hyphen: style.initialize_with_hyphen,
            style_tracks_position: style.tracks_position,
            name_part_space,
            strip_periods: state.strip_periods(),
        };

        let gen = GenericContext::<Markup, Markup>::Ref(ctx);
        let name_irs =
            crate::names::to_individual_name_irs(&gen, self, &names_inheritance, db, state, false);
        let mut built_for_cache: Vec<(RefNameIR, SharedNfa)> = Vec::new();
        for nir in name_irs {
            if ctx.skip_name_nfa {
                let rnir = RefNameIR::from_name_ir(&nir);
                seq.contents.push(RefIR::Name(rnir, stub_non_empty_nfa()));
                continue;
            }
            runner.bump_name_count = 0;
            let name_count = nir.disamb_names.len();
            let et_al_may_apply = (runner.et_al_enabled(Position::First)
                && name_count >= runner.ea_min(Position::First))
                || (runner.et_al_enabled(Position::Subsequent)
                    && name_count >= runner.ea_min(Position::Subsequent));
            if et_al_may_apply
                && (names_inheritance.name.et_al_subsequent_min.is_some()
                    || names_inheritance.name.et_al_subsequent_use_first.is_some()
                    || (style.tracks_position
                        && names_inheritance.name.et_al_use_last == Some(true)))
            {
                ctx.observe_dyn(super::OBS_POSITION);
            }
            let mut nfa = Nfa::new();
            let start = nfa.graph.add_node(());
            nfa.start.insert(start);
            let mut trie: FnvHashMap<(NodeIndex, NameNfaStep), NodeIndex> = FnvHashMap::default();
            let mut steps: Vec<NameNfaStep> = Vec::new();
            // Pre-computed expanded edges per person index, split by `et_al_wrap` (at most 2 stacks).
            let mut person_edges_cache: [Vec<Option<SmallVec<[EdgeData; 4]>>>; 2] = [
                vec![None; nir.disamb_names.len()],
                vec![None; nir.disamb_names.len()],
            ];
            let label_after_name = nir
                .names_inheritance
                .label
                .as_ref()
                .map_or(false, |x| x.after_name);
            let formatted_label = nir
                .built_label
                .as_ref()
                .map(|b| EdgeData::Output(fmt.output_in_context(b.clone(), child_stack, None)));
            let mut max_counted_tokens = 0u16;
            let mut once = false;
            loop {
                if once {
                    if !style.citation.disambiguate_add_names {
                        break;
                    }
                    runner.bump_name_count += 1;
                }
                once = true;
                let (ntbs, ntb_len) = runner.names_to_builds(
                    &nir.disamb_names,
                    ctx.position,
                    &self.et_al,
                    false,
                    and_term.as_ref(),
                    etal_term_ref.as_ref(),
                );
                if ntb_len <= max_counted_tokens {
                    break;
                }

                let et_al_wrap = runner.et_al_wraps_list(ctx.position, nir.disamb_names.len());
                let wrap_formatting = names_inheritance.name.formatting.filter(|_| et_al_wrap);
                let wrap_affixes = names_inheritance.name.affixes.as_ref().filter(|_| et_al_wrap);
                let wrap_tags = wrap_formatting.map(|mine| without_orphan_normals(mine, child_stack));
                let name_stack =
                    wrap_formatting.map_or(child_stack, |mine| child_stack.override_with(mine));
                let stack_slot = usize::from(et_al_wrap);

                steps.clear();
                if !label_after_name {
                    if let Some(ref lbl) = formatted_label {
                        steps.push(NameNfaStep::Edge(lbl.clone()));
                    }
                }
                push_wrap_prefix(fmt, wrap_tags, wrap_affixes, &mut steps);
                let mut saw_empty_before_nonempty = false;
                let mut iter = ntbs.into_iter().peekable();
                while let Some(ntb) = iter.next() {
                    if ctx.first_edge_only && steps.iter().any(step_cannot_match_empty) {
                        break;
                    }
                    let prev_len = steps.len();
                    match ntb {
                        NameTokenBuilt::Built(b, _lat_cy) => {
                            if !fmt.is_empty(&b) {
                                let out = fmt.output_in_context(b, name_stack, None);
                                steps.push(NameNfaStep::Edge(EdgeData::Output(out)));
                            }
                        }
                        NameTokenBuilt::Space => {
                            let next_is_latin = iter
                                .peek()
                                .map_or(None, |x| x.is_latin(&nir.disamb_names))
                                .unwrap_or(false);
                            if next_is_latin {
                                steps.push(NameNfaStep::Edge(EdgeData::Output(" ".into())));
                            }
                        }
                        NameTokenBuilt::Ratchet(index) => match &nir.disamb_names[index] {
                            DisambNameRatchet::Literal {
                                literal,
                                is_latin_cyrillic: _,
                            } => {
                                if !fmt.is_empty(literal) {
                                    let out =
                                        fmt.output_in_context(literal.clone(), name_stack, None);
                                    steps.push(NameNfaStep::Edge(EdgeData::Output(out)));
                                }
                            }
                            DisambNameRatchet::Person(ratchet) => {
                                let slot = &mut person_edges_cache[stack_slot][index];
                                let variants = slot.get_or_insert_with(|| {
                                    compute_expanded_person_edges(
                                        style,
                                        fmt,
                                        name_part_space,
                                        ratchet.data.clone(),
                                        name_stack,
                                        runner.strip_periods,
                                    )
                                });
                                if variants.len() == 1 {
                                    steps.push(NameNfaStep::Edge(variants[0].clone()));
                                } else {
                                    steps.push(NameNfaStep::Person(variants.clone()));
                                }
                            }
                        },
                    }
                    if ctx.first_edge_only {
                        if steps[prev_len..].iter().any(step_cannot_match_empty) {
                            break;
                        }
                        if prev_len == 0 {
                            saw_empty_before_nonempty = true;
                        }
                    }
                }
                push_wrap_suffix(fmt, wrap_tags, wrap_affixes, &mut steps);
                if label_after_name {
                    if let Some(ref lbl) = formatted_label {
                        steps.push(NameNfaStep::Edge(lbl.clone()));
                    }
                }

                if steps.is_empty() {
                    continue;
                }
                let mut spot = start;
                for step in steps.drain(..) {
                    if let Some(&next) = trie.get(&(spot, step.clone())) {
                        spot = next;
                    } else {
                        let next = nfa.graph.add_node(());
                        match &step {
                            NameNfaStep::Edge(e) => {
                                nfa.graph.add_edge(spot, next, NfaEdge::Token(e.clone()));
                            }
                            NameNfaStep::Person(variants) => {
                                for e in variants {
                                    nfa.graph.add_edge(spot, next, NfaEdge::Token(e.clone()));
                                }
                            }
                        }
                        trie.insert((spot, step), next);
                        spot = next;
                    }
                }
                if spot != start {
                    nfa.accepting.insert(spot);
                }
                max_counted_tokens = ntb_len;
                if ctx.first_edge_only
                    && !saw_empty_before_nonempty
                    && ntb_len >= 1
                    && names_inheritance.name.formatting.is_none()
                    && names_inheritance.name.affixes.is_none()
                {
                    break;
                }
            }
            if !nfa.accepting.is_empty() {
                let stop_nir = ctx.first_edge_only && !super::nfa_can_match_empty(&nfa);
                let rnir = RefNameIR::from_name_ir(&nir);
                let shared_nfa = SharedNfa::new(nfa);
                if cache_key.is_some() {
                    built_for_cache.push((rnir.clone(), shared_nfa.clone()));
                }
                seq.contents.push(RefIR::Name(rnir, shared_nfa));
                if stop_nir {
                    break;
                }
            }
        }

        if let (Some(cache), Some(key)) = (ctx.name_nfa_cache, cache_key) {
            cache.borrow_mut().insert(key, built_for_cache);
        }

        state.maybe_suppress_name_vars(&self.variables);

        if seq.contents.is_empty() {
            if let Some(subst) = self.substitute.as_ref() {
                for el in subst.0.iter() {
                    // Need to clone the state so that any ultimately-non-rendering names blocks do not affect
                    // substitution later on
                    let mut new_state = state.clone();
                    let old = new_state
                        .name_override
                        .replace_name_overrides_for_substitute(names_inheritance.clone());
                    let (ir, gv) = el.ref_ir(db, ctx, &mut new_state, stack);
                    if !ir.is_empty() {
                        new_state.name_override.restore_name_overrides(old);
                        *state = new_state;
                        return (ir, gv);
                    }
                }
            }
            return (RefIR::Edge(None), GroupVars::Missing);
        }

        (RefIR::seq(seq), GroupVars::Important)
    }
}

/// The part of a wrapper's `formatting` whose tags the HTML writer opens inside `context`. Like
/// citeproc-js's `normalDecorIsOrphan` (citeproc_commonjs.js:4769-4796), the writer's flip-flop
/// pass (`flip_flop.rs`) drops a `normal` font style, variant or weight that no enclosing
/// decoration turns on, so the reference graph must not expect those tags either.
fn without_orphan_normals(mut formatting: Formatting, context: Formatting) -> Formatting {
    use csl::{FontStyle, FontVariant, FontWeight};
    if formatting.font_style == Some(FontStyle::Normal)
        && context.font_style.unwrap_or_default() == FontStyle::Normal
    {
        formatting.font_style = None;
    }
    if formatting.font_variant == Some(FontVariant::Normal)
        && context.font_variant.unwrap_or_default() == FontVariant::Normal
    {
        formatting.font_variant = None;
    }
    if formatting.font_weight == Some(FontWeight::Normal)
        && context.font_weight.unwrap_or_default() == FontWeight::Normal
    {
        formatting.font_weight = None;
    }
    formatting
}

citeproc_db::intern_key!(pub DisambName);
impl DisambName {
    pub fn lookup(self, db: &dyn IrDatabase) -> DisambNameData {
        db.lookup_disamb_name(self)
    }
}

/// A name, with enough context to perform global name disambiguation.
/// Created mainly with `crate::db::all_person_names`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisambNameData {
    /// The reference the name appears in
    pub(crate) ref_id: Atom,
    /// The variable in the reference that the name appears in
    pub(crate) var: NameVariable,
    /// The element that it is to be rendered with. This has to contain the inherited name options,
    /// so it encapsulates a single "rendering context".
    pub(crate) el: NameEl,
    /// The actual name itself
    pub(crate) value: PersonName,
    /// Whether the name is the primary name for this name variable
    pub(crate) primary: bool,

    /// Hack for fullstyles_APA.txt
    /// This is something of an APA-specific hack, but it's OK to apply everywhere
    /// as the APA rule is sane enough. We want to avoid adding initials to a the
    /// first of a bunch of the same last names.
    /// Just stores the result of calling `crate::disamb::all_same_family_name`.
    pub(crate) all_same_family_name: bool,
}

// `el`, a whole `cs:name` element, costs more to hash than the rest together and there are few
// per name, so the hashes here leave it to `==`.
impl Hash for DisambNameData {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.ref_id.hash(state);
        self.var.hash(state);
        self.value.hash(state);
        self.primary.hash(state);
    }
}

/// One name as one `cs:name` element renders it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameKey {
    pub(crate) el: NameEl,
    pub(crate) person: PersonName,
    pub(crate) primary: bool,
}

impl Hash for NameKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.person.hash(state);
        self.primary.hash(state);
    }
}

/// fullstyles_APA.txt
/// An optimisation of "do all these names render the same under NameForm::Short"
pub(crate) fn all_same_family_name(names: &[Name]) -> bool {
    if names.len() <= 1 {
        return false;
    }
    let mut family_names = names.iter().map(|name| match name {
        Name::Person(PersonName {
            family: Some(f), ..
        }) => Some(f),
        _ => None,
    });
    if let Some(Some(first)) = family_names.next() {
        !family_names.any(|x| x.map(|x| x != first).unwrap_or(true))
    } else {
        false
    }
}

#[test]
fn test_all_same_family_name() {
    let n1 = Name::Person(PersonName {
        family: Some("Oblinger".into()),
        ..Default::default()
    });
    let n2 = Name::Person(PersonName {
        family: Some("Oblinger".into()),
        ..Default::default()
    });
    let n3 = Name::Person(PersonName {
        family: Some("Other".into()),
        ..Default::default()
    });
    assert!(all_same_family_name(&[n1.clone(), n2.clone()]));
    assert!(!all_same_family_name(&[n1.clone()]));
    // fullstyles_APA.txt
    assert!(!all_same_family_name(&[n1, n2, n3]));
}

impl DisambNameData {
    /// Sets options on the NameEl such that rendering the name again will
    /// produce an expanded form.
    pub fn apply_upto_pass(&mut self, pass: NameDisambPass) {
        if pass == NameDisambPass::Initial {
            // noop, but also won't reverse higher settings.
        }
        if pass >= NameDisambPass::WithFormLongWithInitials {
            self.el.form = Some(NameForm::Long);
        }
        if pass == NameDisambPass::WithFormLongWithInitials && self.el.initialize_with.is_none() {
            // Match citeproc-js (`util_names_render.js:741-747`): `*-with-initials` rules
            // initialize given names with `""` even when `<name>` omits `initialize-with`.
            self.el.initialize_with = Some("".into());
            if self.el.initialize.is_none() {
                self.el.initialize = Some(true);
            }
        }
        if pass >= NameDisambPass::WithInitializeFalse {
            self.el.initialize = Some(false);
        }
    }

    /// Returns the `citeproc-js` default givenname level (`util_names_render.js:718-732`):
    /// `0` = `form="short"` (family only), `1` = `form="long"` with `initialize-with` set
    /// (even when `initialize="false"`), `2` = `form="long"` without `initialize-with`.
    pub(crate) fn default_givenname_level(&self) -> u8 {
        if self.el.form == Some(NameForm::Short) {
            0
        } else if self.el.initialize_with.is_some() {
            1
        } else {
            2
        }
    }

    /// Raises `self.el` to at least `target_level` (`0 | 1 | 2`) without ever shrinking it,
    /// matching `citeproc-js` (`util_names_render.js:733-757`, `api_cite.js:1568-1579`).
    /// Returns `true` if `self.el` was modified.
    pub(crate) fn apply_givenname_level(&mut self, target_level: u8) -> bool {
        let cur = self.default_givenname_level();
        if target_level <= cur {
            return false;
        }
        match target_level {
            1 => {
                // Match `util_names_render.js:744-750`: in `by-cite` mode, level 1 only
                // initializes when the target `<name>` has (or inherits) `initialize-with`;
                // otherwise it renders the uninitialized full given name.
                self.el.form = Some(NameForm::Long);
            }
            2 => {
                if self.el.form != Some(NameForm::Short) && self.el.initialize == Some(false) {
                    return false;
                }
                self.el.form = Some(NameForm::Long);
                self.el.initialize = Some(false);
            }
            _ => return false,
        }
        true
    }

    /// Render the name to an EdgeData, using the db's default formatter,
    /// in a formatting context `stack`.
    /// This is used directly for *global name disambiguation*, and for ratcheting one name
    /// forward in NameIR expansion.
    pub(crate) fn single_name_edge_with(
        &self,
        style: &Style,
        fmt: &Markup,
        name_part_space: &'static str,
        stack: Formatting,
        strip_periods: bool,
    ) -> EdgeData {
        let builder = OneNameVar {
            fmt,
            name_el: &self.el,
            bump_name_count: 0,
            demote_non_dropping_particle: style.demote_non_dropping_particle,
            initialize_with_hyphen: style.initialize_with_hyphen,
            style_tracks_position: style.tracks_position,
            name_part_space,
            strip_periods,
        };
        let built = builder.render_person_name(&self.value, !self.primary);
        let o = fmt.output_in_context(built, stack, None);
        EdgeData::Output(o)
    }

    #[allow(dead_code)]
    pub(crate) fn single_name_edge(&self, db: &dyn IrDatabase, stack: Formatting) -> EdgeData {
        let fmt = db.get_formatter();
        let style = db.style();
        let nps = crate::names::name_part_space(&db.default_lang());
        self.single_name_edge_with(&style, &fmt, nps, stack, false)
    }

    fn disamb_iter(&self, rule: GNDR) -> SingleNameDisambIter {
        let method = SingleNameDisambMethod::from_rule(rule, self.primary);
        SingleNameDisambIter::new(method, &self.el)
    }
}

/// The GNDR variants are poorly worded. "-with-initials" doesn't *add*
/// steps, it removes steps / limits the expansion. This is a bit clearer to work with, and mixes
/// in the information about whether a name is primary or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SingleNameDisambMethod {
    None,
    AddInitials,
    AddInitialsThenGivenName,
}

impl SingleNameDisambMethod {
    /// `is_primary` refers to whether this is the first name to be rendered in a Names element.
    fn from_rule(rule: GNDR, is_primary: bool) -> Self {
        match (rule, is_primary) {
            (GNDR::ByCite, _) | (GNDR::AllNames, _) => {
                SingleNameDisambMethod::AddInitialsThenGivenName
            }
            (GNDR::AllNamesWithInitials, _) => SingleNameDisambMethod::AddInitials,
            (GNDR::PrimaryName, true) => SingleNameDisambMethod::AddInitialsThenGivenName,
            (GNDR::PrimaryNameWithInitials, true) => SingleNameDisambMethod::AddInitials,
            _ => SingleNameDisambMethod::None,
        }
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct SingleNameDisambIter {
    /// If this is None, the iterator won't produce anything. Essentially the null object
    /// pattern.
    method: SingleNameDisambMethod,
    /// Whether `initialize-with` is present (even if `initialize="false"`, as in
    /// `apa-no-initials`, where `*-with-initials` still expands from `form="short"` to
    /// `form="long"` while respecting `initialize="false"`).
    has_initialize_with: bool,
    /// Whether full given names are actively initialized (`initialize-with` set AND
    /// `initialize="true"`), meaning there are two distinct expansion steps.
    initialize_with: bool,
    name_form: NameForm,
    state: NameDisambState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NameDisambState {
    Original,
    AddedInitials,
    AddedGivenName,
}

impl SingleNameDisambIter {
    fn new(method: SingleNameDisambMethod, name_el: &NameEl) -> Self {
        let has_initialize_with = name_el.initialize_with.is_some();
        SingleNameDisambIter {
            method,
            has_initialize_with,
            initialize_with: has_initialize_with && name_el.initialize == Some(true),
            name_form: name_el.form.unwrap_or(NameForm::Long),
            state: NameDisambState::Original,
        }
    }
}

impl Iterator for SingleNameDisambIter {
    type Item = NameDisambPass;
    fn next(&mut self) -> Option<Self::Item> {
        match self.method {
            SingleNameDisambMethod::None => None,
            SingleNameDisambMethod::AddInitials => match self.state {
                NameDisambState::Original => {
                    if self.name_form == NameForm::Short {
                        self.state = NameDisambState::AddedInitials;
                        if self.has_initialize_with {
                            Some(NameDisambPass::WithFormLong)
                        } else {
                            Some(NameDisambPass::WithFormLongWithInitials)
                        }
                    } else {
                        None
                    }
                }
                NameDisambState::AddedInitials => None,
                NameDisambState::AddedGivenName => unreachable!(),
            },
            SingleNameDisambMethod::AddInitialsThenGivenName => {
                if self.initialize_with {
                    match (self.state, self.name_form) {
                        (NameDisambState::Original, NameForm::Short) => {
                            self.state = NameDisambState::AddedInitials;
                            Some(NameDisambPass::WithFormLong)
                        }
                        (NameDisambState::Original, _) | (NameDisambState::AddedInitials, _) => {
                            self.state = NameDisambState::AddedGivenName;
                            Some(NameDisambPass::WithInitializeFalse)
                        }
                        (NameDisambState::AddedGivenName, _) => None,
                    }
                } else {
                    match self.state {
                        NameDisambState::Original => {
                            self.state = NameDisambState::AddedGivenName;
                            if self.name_form == NameForm::Short {
                                Some(NameDisambPass::WithFormLong)
                            } else {
                                None
                            }
                        }
                        NameDisambState::AddedInitials => unreachable!(),
                        NameDisambState::AddedGivenName => None,
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum NameDisambPass {
    Initial,
    WithFormLongWithInitials,
    WithFormLong,
    WithInitializeFalse,
}

#[cfg(test)]
fn test(name: &NameEl, rule: GNDR, primary: bool) -> Vec<NameDisambPass> {
    let method = SingleNameDisambMethod::from_rule(rule, primary);
    let iter = SingleNameDisambIter::new(method, name);
    let passes: Vec<_> = iter.collect();
    passes
}

#[test]
fn test_name_disamb_iter() {
    let mut name = NameEl::root_default();
    name.form = Some(NameForm::Long); // default
    name.initialize = Some(true); // default
    assert_eq!(test(&name, GNDR::AllNames, true), vec![]);

    name.form = Some(NameForm::Short);
    assert_eq!(
        test(&name, GNDR::AllNames, true),
        vec![NameDisambPass::WithFormLong]
    );

    name.form = Some(NameForm::Short);
    assert_eq!(
        test(&name, GNDR::PrimaryName, true),
        vec![NameDisambPass::WithFormLong]
    );
    assert_eq!(test(&name, GNDR::PrimaryName, false), vec![]);
    name.initialize_with = Some(".".into());
    assert_eq!(
        test(&name, GNDR::AllNames, true),
        vec![
            NameDisambPass::WithFormLong,
            NameDisambPass::WithInitializeFalse
        ]
    );
    assert_eq!(
        test(&name, GNDR::AllNamesWithInitials, true),
        vec![NameDisambPass::WithFormLong]
    );
}

/// The bool means 'is_primary'
pub(crate) type MatchKey = (Atom, NameVariable, bool);

impl DisambNameData {
    /// Key for [`rendered_name_variants`].
    pub fn variant_key(&self) -> (NameEl, PersonName, bool) {
        (self.el.clone(), self.value.clone(), self.primary)
    }

    /// fullstyles_APA.txt
    /// The bool means 'is_primary'
    pub(crate) fn family_match_key(&self) -> Option<MatchKey> {
        if self.primary && self.all_same_family_name {
            Some((self.ref_id.clone(), self.var, true))
        } else {
            None
        }
    }
}

/// Matches a name against its possible disambiguated forms, each encoded as a single EdgeData.
/// Used for testing the ambiguity of names, both while doing global name disambiguation and when
/// disambiguating in other phases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameVariantMatcher {
    edges: SmallVec<[EdgeData; 3]>,
    /// The bool means 'is_primary'
    family_match_key: Option<MatchKey>,
}

impl NameVariantMatcher {
    pub fn accepts(&self, edge: &EdgeData, match_key: Option<&MatchKey>) -> bool {
        let result = self.edges.contains(edge);
        if result
            && match_key
                .and_then(|m| self.family_match_key.as_ref().map(|me| (m, me)))
                .map_or(false, |(key, self_key)| {
                    key.0 == self_key.0
                    && key.1 == self_key.1
                    // Can't have the primary name falsely not matching itself.
                    // That would ruin primary name disambiguation in general, by under-reporting the
                    // number of matches (should be >=1!)
                    && key.2 == true
                    && self_key.2 == false
                })
        {
            log::debug!(
                "Ignored primary name clash between primary and secondary name ({:?})",
                edge
            );
            return false;
        }
        result
    }

    /// Construct from a DisambNameData using pre-fetched style/formatter/name_part_space.
    pub fn from_disamb_name_with(
        style: &Style,
        fmt: &Markup,
        name_part_space: &'static str,
        mut data: DisambNameData,
    ) -> Self {
        let rule = style.citation.givenname_disambiguation_rule;

        let mut edges = SmallVec::new();
        let edge = data.single_name_edge_with(style, fmt, name_part_space, Formatting::default(), false);
        edges.push(edge);
        for pass in data.disamb_iter(rule) {
            data.apply_upto_pass(pass);
            let edge =
                data.single_name_edge_with(style, fmt, name_part_space, Formatting::default(), false);
            edges.push(edge);
        }
        NameVariantMatcher {
            edges,
            family_match_key: Some((data.ref_id.clone(), data.var, data.primary)),
        }
    }

    /// Construct from a DisambNameData, which
    #[allow(dead_code)]
    pub fn from_disamb_name(db: &dyn IrDatabase, data: DisambNameData) -> Self {
        let style = db.style();
        let fmt = db.get_formatter();
        let nps = crate::names::name_part_space(&db.default_lang());
        Self::from_disamb_name_with(&style, &fmt, nps, data)
    }
}

/// Compact global name disambiguation result indexed by `(NameEl, PersonName, primary)` (with
/// an optional override map only when `all_same_family_name` applies). Avoids interning every
/// `(ref_id, var, NameEl, PersonName)` occurrence through Salsa's global `disamb_name` lock.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct GlobalNameDisamb {
    /// By name; then the element and primacy, so that a look-up copies neither.
    pub by_name: FnvHashMap<PersonName, Vec<(NameEl, bool, NameDisambPass)>>,
    pub same_family_overrides: FnvHashMap<(Atom, NameVariable, NameEl, PersonName), NameDisambPass>,
}

impl GlobalNameDisamb {
    pub fn get(&self, data: &DisambNameData) -> Option<NameDisambPass> {
        if data.primary && data.all_same_family_name {
            self.same_family_overrides
                .get(&(
                    data.ref_id.clone(),
                    data.var,
                    data.el.clone(),
                    data.value.clone(),
                ))
                .copied()
        } else {
            self.by_name
                .get(&data.value)?
                .iter()
                .find(|(el, primary, _)| *primary == data.primary && *el == data.el)
                .map(|&(_, _, pass)| pass)
        }
    }
}

/// Memoized variant edges for one unique `(NameEl, PersonName, primary)` configuration under
/// the current style's `givenname-disambiguation-rule`.
pub fn rendered_name_variants(
    db: &dyn IrDatabase,
    el: NameEl,
    person: PersonName,
    primary: bool,
) -> Arc<SmallVec<[EdgeData; 3]>> {
    let style = db.style();
    let rule = style.citation.givenname_disambiguation_rule;
    let fmt = db.get_formatter();
    let name_part_space = crate::names::name_part_space(&db.default_lang());
    let mut tmp = DisambNameData {
        ref_id: Atom::from(""),
        var: NameVariable::Author,
        el,
        value: person,
        primary,
        all_same_family_name: false,
    };
    let mut es = SmallVec::new();
    es.push(tmp.single_name_edge_with(
        &style,
        &fmt,
        name_part_space,
        Formatting::default(),
        false,
    ));
    for pass in tmp.disamb_iter(rule) {
        tmp.apply_upto_pass(pass);
        es.push(tmp.single_name_edge_with(
            &style,
            &fmt,
            name_part_space,
            Formatting::default(),
            false,
        ));
    }
    Arc::new(es)
}

/// Performs global name disambiguation without cloning all `DisambNameData` into one flat `Vec`
/// and without interning every occurrence into Salsa's `disamb_name` table.
pub fn global_name_disamb_passes(db: &dyn IrDatabase) -> Arc<GlobalNameDisamb> {
    let style = db.style();
    let rule = style.citation.givenname_disambiguation_rule;
    let dagn = style.citation.disambiguate_add_givenname;

    if !dagn || rule == GNDR::ByCite {
        return Arc::new(GlobalNameDisamb::default());
    }

    let participants = db.disamb_participants();
    let per_ref_lists: Vec<Arc<Vec<DisambNameData>>> = participants
        .iter()
        .map(|ref_id| db.ref_person_names(ref_id.clone()))
        .collect();

    let mut groups: FnvHashMap<&NameEl, Vec<&DisambNameData>> = FnvHashMap::default();
    for list in &per_ref_lists {
        for dn in list.iter() {
            groups.entry(&dn.el).or_default().push(dn);
        }
    }

    let group_list: Vec<Vec<&DisambNameData>> = groups.into_values().collect();

    let mut unique_work: Vec<&DisambNameData> = Vec::new();
    let mut group_key_maps: Vec<FnvHashMap<(&PersonName, bool), usize>> =
        Vec::with_capacity(group_list.len());
    for group_dns in &group_list {
        let mut map = FnvHashMap::with_capacity_and_hasher(group_dns.len(), Default::default());
        for &dn in group_dns {
            map.entry((&dn.value, dn.primary)).or_insert_with(|| {
                let id = unique_work.len();
                unique_work.push(dn);
                id
            });
        }
        group_key_maps.push(map);
    }

    // `*-with-initials` decides whether to expand a name from the *initials* of the family name's
    // other bearers (`CSL.Registry.NameReg` `evalname`, citeproc_commonjs.js:23704-23722:
    // `namereg[pkey].count` counts distinct initials keys, whatever `initialize` says), and then
    // renders level 1 (`_givenName`, :14078-14092), which with `initialize="false"` is the full
    // given name. Compare initials in the clash counts so that `Doe, John` / `Doe, Jane` (same
    // initials) stay `Doe`, instead of being told apart by the full names the expansion renders.
    let initials_decide = matches!(
        rule,
        GNDR::AllNamesWithInitials | GNDR::PrimaryNameWithInitials
    );
    let all_rendered: Vec<Arc<SmallVec<[EdgeData; 3]>>> = unique_work
        .iter()
        .map(|dn| {
            let mut el = dn.el.clone();
            if initials_decide && el.initialize == Some(false) {
                el.initialize = Some(true);
            }
            db.rendered_name_variants(el, dn.value.clone(), dn.primary)
        })
        .collect();

    let mut out = GlobalNameDisamb::default();

    for (group_dns, key_map) in group_list.into_iter().zip(group_key_maps.into_iter()) {
        let mut work_counts: FnvHashMap<usize, (usize, &PersonName)> =
            FnvHashMap::with_capacity_and_hasher(key_map.len(), Default::default());
        for &dn in &group_dns {
            let work_id = key_map[&(&dn.value, dn.primary)];
            work_counts
                .entry(work_id)
                .and_modify(|(c, _)| *c += 1)
                .or_insert((1, &dn.value));
        }

        let mut edge_total: FnvHashMap<&EdgeData, usize> =
            FnvHashMap::with_capacity_and_hasher(key_map.len() * 2, Default::default());
        let mut edge_by_person: FnvHashMap<(&EdgeData, &PersonName), usize> =
            FnvHashMap::with_capacity_and_hasher(key_map.len() * 2, Default::default());
        for (&work_id, &(count, person)) in &work_counts {
            let edges = &all_rendered[work_id];
            for (i, edge) in edges.iter().enumerate() {
                if !edges[..i].contains(edge) {
                    *edge_total.entry(edge).or_insert(0) += count;
                    *edge_by_person.entry((edge, person)).or_insert(0) += count;
                }
            }
        }

        let has_same_family_primary = group_dns
            .iter()
            .any(|dn| dn.primary && dn.all_same_family_name);
        let mut secondary_by_ref_var: FnvHashMap<(&Atom, NameVariable), SmallVec<[usize; 2]>> =
            FnvHashMap::default();
        if has_same_family_primary {
            for &dn in &group_dns {
                if !dn.primary {
                    let work_id = key_map[&(&dn.value, dn.primary)];
                    secondary_by_ref_var
                        .entry((&dn.ref_id, dn.var))
                        .or_default()
                        .push(work_id);
                }
            }
        }

        for (&work_id, &(_, person)) in &work_counts {
            let orig = unique_work[work_id];
            let edges = &all_rendered[work_id];
            let clash_count_plain = |edge: &EdgeData| -> usize {
                let total = edge_total.get(edge).copied().unwrap_or(0);
                let own = edge_by_person.get(&(edge, person)).copied().unwrap_or(0);
                total.saturating_sub(own)
            };
            let mut min_clashes = clash_count_plain(&edges[0]);
            let mut best_pass = NameDisambPass::Initial;
            if min_clashes > 0 {
                for (step, pass) in orig.disamb_iter(rule).enumerate() {
                    let new_clashes = clash_count_plain(&edges[1 + step]);
                    if new_clashes < min_clashes {
                        min_clashes = new_clashes;
                        best_pass = pass;
                        if min_clashes == 0 {
                            break;
                        }
                    }
                }
            }
            if best_pass > NameDisambPass::Initial {
                let entries = out.by_name.entry(orig.value.clone()).or_default();
                match entries
                    .iter_mut()
                    .find(|(el, primary, _)| *primary == orig.primary && *el == orig.el)
                {
                    Some(entry) => entry.2 = best_pass,
                    None => entries.push((orig.el.clone(), orig.primary, best_pass)),
                }
            }
        }

        if has_same_family_primary {
            for &orig in &group_dns {
                if !(orig.primary && orig.all_same_family_name) {
                    continue;
                }
                let work_id = key_map[&(&orig.value, orig.primary)];
                let edges = &all_rendered[work_id];
                let secondaries = secondary_by_ref_var.get(&(&orig.ref_id, orig.var));
                let clash_count = |edge: &EdgeData| -> usize {
                    let total = edge_total.get(edge).copied().unwrap_or(0);
                    let own = edge_by_person
                        .get(&(edge, &orig.value))
                        .copied()
                        .unwrap_or(0);
                    let mut ignored = 0usize;
                    if let Some(sec_ids) = secondaries {
                        for &sec_wid in sec_ids {
                            let sec_person = &unique_work[sec_wid].value;
                            if sec_person != &orig.value && all_rendered[sec_wid].contains(edge) {
                                ignored += 1;
                            }
                        }
                    }
                    total.saturating_sub(own + ignored)
                };
                let mut min_clashes = clash_count(&edges[0]);
                let mut best = NameDisambPass::Initial;
                if min_clashes > 0 {
                    for (step, pass) in orig.disamb_iter(rule).enumerate() {
                        let new_clashes = clash_count(&edges[1 + step]);
                        if new_clashes < min_clashes {
                            min_clashes = new_clashes;
                            best = pass;
                            if min_clashes == 0 {
                                break;
                            }
                        }
                    }
                }
                if best > NameDisambPass::Initial {
                    out.same_family_overrides.insert(
                        (
                            orig.ref_id.clone(),
                            orig.var,
                            orig.el.clone(),
                            orig.value.clone(),
                        ),
                        best,
                    );
                }
            }
        }
    }

    Arc::new(out)
}

/// Performs 'global name disambiguation'
pub fn disambiguated_person_names(
    db: &dyn IrDatabase,
) -> Arc<FnvHashMap<DisambName, NameDisambPass>> {
    let global = db.global_name_disamb_passes();
    if global.by_name.is_empty() && global.same_family_overrides.is_empty() {
        return Arc::new(Default::default());
    }
    let participants = db.disamb_participants();
    let mut results = FnvHashMap::default();
    for ref_id in participants.iter() {
        let per_ref = db.ref_person_names(ref_id.clone());
        for orig in per_ref.iter() {
            if let Some(best_pass) = global.get(orig) {
                  let dn_id = db.disamb_name(orig);
                results.insert(dn_id, best_pass);
            }
        }
    }
    Arc::new(results)
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RefNameIR {
    pub variable: NameVariable,
    pub disamb_name_ids: Vec<DisambName>,
}

impl RefNameIR {
    fn from_name_ir<O: OutputFormat>(name_ir: &NameIR<O>) -> Self {
        let mut vec = Vec::with_capacity(name_ir.disamb_names.len());
        for dnr in &name_ir.disamb_names {
            if let DisambNameRatchet::Person(PersonDisambNameRatchet { id, .. }) = dnr {
                vec.push(*id);
            }
            // TODO: do it for literals as well
        }
        RefNameIR {
            variable: name_ir.variable,
            disamb_name_ids: vec,
        }
    }
    pub fn count(&self) -> u32 {
        500
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisambNameRatchet<B> {
    Literal { literal: B, is_latin_cyrillic: bool },
    Person(PersonDisambNameRatchet),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonDisambNameRatchet {
    pub id: DisambName,
    pub data: DisambNameData,
    pub iter: SingleNameDisambIter,
    /// `citeproc-js` `disambig_settings.givens[pos][i]` level (`0 | 1 | 2`).
    pub(crate) givenname_level: u8,
}

impl PersonDisambNameRatchet {
    pub fn new(style: &Style, id: DisambName, data: DisambNameData) -> Self {
        let rule = style.citation.givenname_disambiguation_rule;
        let iter = data.disamb_iter(rule);
        let givenname_level = data.default_givenname_level();
        // debug!("{} ratchet started with state {:?}", &data.ref_id, iter);
        PersonDisambNameRatchet {
            id,
            iter,
            data,
            givenname_level,
        }
    }
}

#[derive(Debug, Default, Copy, Clone, PartialEq, Eq)]
pub struct NameCounter {
    /// How much to increase ea_use_first by
    pub bump: u16,
    /// Max recorded number of names rendered
    pub max_recorded: u16,
    ///
    pub current: u16,
}

use crate::NamesInheritance;

/// The full Names block has-many NameIRs when it is rendered. Each NameIR represents one variable
/// to be rendered in a Names block. So each NameIR can have multiple actual people's names in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameIR<O: OutputFormat> {
    // has IR children

    // TODO: make most fields private
    pub names_inheritance: NamesInheritance,

    variable: NameVariable,
    label_variable: NameVariable,

    pub name_counter: NameCounter,
    achieved_at: (u16, NameCounter),

    pub disamb_names: Vec<DisambNameRatchet<O::Build>>,
    pub built_label: Option<O::Build>,

    // These three avoid having to pass in style & locale every time you want to recompute the IR
    // or make name tokens.
    pub demote_non_dropping_particle: DemoteNonDroppingParticle,
    pub initialize_with_hyphen: bool,
    pub style_tracks_position: bool,
    /// The space between name particles and the family name (`crate::names::name_part_space`).
    pub name_part_space: &'static str,
    /// See [`crate::names::OneNameVar::strip_periods`].
    pub strip_periods: bool,
    pub etal_term: Option<(SmartString, Option<Formatting>)>,
    pub and_term: Option<SmartString>,
    /// The output tree of this variable as of the last [`NameIR::intermediate_custom`] (see
    /// [`NameIR::build_tree`]), which `IR::Name` flattens instead of its token nodes. `None` for
    /// sort keys, and until the first render.
    pub(crate) tree: Option<O::Build>,
}

impl<O> NameIR<O>
where
    O: OutputFormat,
{
    pub fn new<I: OutputFormat>(
        gen_ctx: &GenericContext<'_, O, I>,
        names_inheritance: NamesInheritance,
        variable: NameVariable,
        label_variable: NameVariable,
        ratchets: Vec<DisambNameRatchet<O::Build>>,
        style: &Style,
        etal_term: Option<(SmartString, Option<Formatting>)>,
        and_term: Option<SmartString>,
        name_part_space: &'static str,
    ) -> Self {
        let built_label = names_inheritance.label.as_ref().and_then(|label| {
            let renderer = Renderer::gen(gen_ctx.clone());
            renderer.name_label(&label.concrete(), variable, label_variable)
        });
        NameIR {
            names_inheritance,
            variable,
            label_variable,
            disamb_names: ratchets,
            name_counter: NameCounter::default(),
            achieved_at: (u16::MAX, NameCounter::default()),
            demote_non_dropping_particle: style.demote_non_dropping_particle,
            initialize_with_hyphen: style.initialize_with_hyphen,
            style_tracks_position: style.tracks_position,
            name_part_space,
            strip_periods: false,
            etal_term,
            and_term,
            built_label,
            tree: None,
        }
    }

    pub(crate) fn variable(&self) -> NameVariable {
        self.variable
    }

    #[inline]
    pub fn can_add_names(&self) -> bool {
        self.names_inheritance.name.enable_et_al()
            && (self.name_counter.max_recorded as usize) < self.disamb_names.len()
    }

    #[inline]
    pub fn can_expand_givennames(&self) -> bool {
        self.disamb_names.iter().any(|dnr| match dnr {
            DisambNameRatchet::Person(r) => {
                let mut it = r.iter;
                it.next().is_some()
            }
            DisambNameRatchet::Literal { .. } => false,
        })
    }

    pub fn achieved_count(&mut self, count: u16) {
        let (prev_best, _at) = self.achieved_at;
        if count < prev_best {
            self.achieved_at = (count, self.name_counter);
        }
    }
    pub fn rollback(
        &mut self,
        _db: &dyn IrDatabase,
        ctx: &CiteContext<'_, O>,
    ) -> Option<Vec<O::Build>> {
        let (_prev_best, at) = self.achieved_at;
        if self.name_counter.bump > at.bump {
            info!("{:?} rolling back to {:?} names", ctx.cite_id, at);
        }
        self.name_counter = at;
        self.intermediate_custom(
            &ctx.format,
            ctx.position.0,
            ctx.sort_key.is_some(),
            None,
            None,
        )
    }

    // returns false if couldn't add any more names
    pub fn add_name(
        &mut self,
        _db: &dyn IrDatabase,
        ctx: &CiteContext<'_, O>,
    ) -> Option<Vec<O::Build>> {
        self.name_counter.bump += 1;
        self.intermediate_custom(
            &ctx.format,
            ctx.position.0,
            ctx.sort_key.is_some(),
            Some(DisambPass::AddNames),
            None,
        )
    }

    pub fn subsequent_author_substitute(
        &mut self,
        fmt: &O,
        subst_count: u32,
        replace_with: &str,
    ) -> Option<Vec<O::Build>> {
        // We will only need to replace the first element, since names only ever get one child.
        // But keep the arena separate from this.
        self.intermediate_custom(
            fmt,
            Position::First,
            false,
            None,
            Some((subst_count, replace_with)),
        )
    }
}

/// Useful since names blocks only ever have an IrSeq under them.
/// (Except when doing subsequent-author-substitute, but that's after suppression.)
pub fn replace_single_child<O: OutputFormat>(
    of_node: NodeId,
    with: NodeId,
    arena: &mut IrArena<O>,
) {
    if let Some(existing) = of_node.children(arena).next() {
        existing.remove_subtree(arena);
    }
    of_node.append(with, arena);
}

impl<O: OutputFormat> IrTree<O> {
    /// Useful since names blocks only ever have an IrSeq under them.
    /// (Except when doing subsequent-author-substitute, but that's after suppression.)
    pub fn replace_single_child(&mut self, of_node: NodeId, with: NodeId) {
        if let Some(existing) = of_node.children(&self.arena).next() {
            existing.remove_subtree(&mut self.arena);
        }
        of_node.append(with, &mut self.arena);
    }
}

#[cfg(test)]
#[path = "spec_tests.rs"]
mod spec_tests;
