// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2018 Corporation for Digital Scholarship

use self::initials::initialize;

use crate::disamb::names::{
    self as disamb, DisambNameData, DisambNameRatchet, NameIR, PersonDisambNameRatchet,
};
use crate::prelude::*;
use crate::NamesInheritance;
use citeproc_io::utils::Intercalate;
use citeproc_io::{Name, PersonName, Reference};
use csl::{
    Atom, DelimiterPrecedes, DemoteNonDroppingParticle, Name as NameEl, NameAnd, NameAsSortOrder,
    NameEtAl, NameForm, NamePart, NameVariable, Names, Position,
};

mod initials;
mod tree;

impl<B> DisambNameRatchet<B> {
    #[allow(clippy::too_many_arguments)]
    fn for_person(
        db: &dyn IrDatabase,
        style: &csl::Style,
        advance_to_global: bool,
        var: NameVariable,
        value: PersonName,
        ref_id: &Atom,
        name_el: &NameEl,
        primary: bool,
        all_same_family_name: bool,
    ) -> Self {
        let mut data = DisambNameData {
            var,
            value,
            ref_id: ref_id.clone(),
            el: name_el.clone(),
            primary,
            all_same_family_name: all_same_family_name && name_el.form == Some(NameForm::Short),
        };
        let id = db.disamb_name(data.clone());
        // test disambiguate_AndreaEg2 decided that we shouldn't do this in RefIR mode.
        if advance_to_global {
            if let Some(global_pass) = db.disambiguated_person_name(id) {
                data.apply_upto_pass(global_pass);
                // optimise: should apply pass to the ratchet's iterator as well
            }
        }
        let ratchet = PersonDisambNameRatchet::new(style, id, data);
        DisambNameRatchet::Person(ratchet)
    }
}

/// One NameIR per variable
pub fn to_individual_name_irs<'a, O: OutputFormat, I: OutputFormat>(
    ctx: &'a GenericContext<'a, O, I>,
    names: &'a Names,
    names_inheritance: &'a NamesInheritance,
    db: &'a dyn IrDatabase,
    state: &'a IrState,
    advance_to_global: bool,
) -> impl Iterator<Item = NameIR<O>> + 'a + Clone {
    let fmt = ctx.format();
    let style = ctx.style();
    let locale = ctx.locale();
    let refr = ctx.reference();
    let name_part_space = name_part_space(&db.default_lang());
    let get_name_ir = move |(var, label_var, value): (NameVariable, NameVariable, Vec<Name>)| {
        // fullstyles_APA.txt
        // Keep in step with `db::ref_person_names`, which only records the matching global
        // result for the `primary-name*` rules; for every other rule the flag would send the
        // lookup to a map that is never filled, so the primary name would never be expanded
        // globally (`all-names-with-initials`: [Roe, Jim Peter], [Roe, John] stayed `Roe, J. Roe`).
        let all_same_family_name = matches!(
            style.citation.givenname_disambiguation_rule,
            csl::GivenNameDisambiguationRule::PrimaryName
                | csl::GivenNameDisambiguationRule::PrimaryNameWithInitials
        ) && disamb::all_same_family_name(&value);
        let ratchets = value
            .into_iter()
            .enumerate()
            .map(|(n, value)| {
                // Each variable gets its own 'primary' name.
                let primary = n == 0;
                match value {
                    Name::Person(pn) => DisambNameRatchet::for_person(
                        db,
                        style,
                        advance_to_global,
                        var,
                        pn,
                        &refr.id,
                        &names_inheritance.name,
                        primary,
                        all_same_family_name,
                    ),
                    Name::Literal {
                        literal,
                        is_latin_cyrillic,
                    } => {
                        warn!("literal names should be normalised into family-only");
                        let literal = if state.strip_periods() {
                            citeproc_io::lazy::lazy_replace_char_owned(literal, '.', "")
                        } else {
                            literal
                        };
                        DisambNameRatchet::Literal {
                            literal: fmt.text_node(literal, None),
                            is_latin_cyrillic,
                        }
                    }
                }
            })
            .collect();
        let mut ni = names_inheritance.clone();
        ni.is_english = ctx.is_english();
        ni.locale = ctx.effective_locale();
        ni.and_symbol_term = locale
            .simple_terms
            .get(&csl::SimpleTermSelector::Misc(
                csl::MiscTerm::And,
                csl::TermFormExtended::Symbol,
            ))
            .map(|tp| tp.singular().into());
        if state.strip_periods() {
            if let Some(ref mut label) = ni.label {
                label.strip_periods = Some(true);
            }
        }
        let etal_term = locale
            .et_al_term(ni.et_al.as_ref())
            .map(|(a, b)| {
                let s = if state.strip_periods() {
                    citeproc_io::lazy::lazy_replace_char_owned(SmartString::from(a), '.', "")
                } else {
                    SmartString::from(a)
                };
                (s, b)
            });
        let mut nir = NameIR::new(
            ctx,
            ni,
            var,
            label_var,
            ratchets,
            style,
            etal_term,
            locale.and_term(None).map(|x| x.into()),
            name_part_space,
        );
        nir.strip_periods = state.strip_periods();
        nir
    };

    // If multiple variables are selected (separated by single spaces, see example below), each
    // variable is independently rendered in the order specified, with one exception: when the
    // selection consists of “editor” and “translator”, and when the contents of these two name
    // variables is identical, then the contents of only one name variable is rendered. In
    // addition, the “editortranslator” term is used if the cs:names element contains a cs:label
    // element, replacing the default “editor” and “translator” terms (e.g. resulting in “Doe
    // (editor & translator)”).

    // Doesn't handle the editortranslator variable used directly (feature-flagged at the
    // moment), but it doesn't need to: that would accept a single list of names, which makes it
    // more convenient to use for people inputting names in a reference manager.

    let mut var_override = None;
    let mut slice_override = None;

    // Note: won't make editortranslator when you're also rendering a third or even more
    // variables.
    let is_editor_translator = &names.variables
        == &[NameVariable::Editor, NameVariable::Translator]
        || &names.variables == &[NameVariable::Translator, NameVariable::Editor];

    // name_EditorTranslatorSameEmptyTerm
    // (Although technically the spec isn't worded that way, it is useful to be able to disable
    // this behaviour.)
    let sel = csl::TextTermSelector::Role(csl::RoleTermSelector(
        csl::RoleTerm::EditorTranslator,
        csl::TermFormExtended::Long,
    ));
    let editortranslator_term_empty = locale.get_text_term(sel, false) == Some("");

    if is_editor_translator && !editortranslator_term_empty {
        let ed_val = refr.name.get(&NameVariable::Editor);
        let tr_val = refr.name.get(&NameVariable::Translator);
        if let (Some(ed), Some(tr)) = (ed_val, tr_val) {
            // identical
            if ed == tr {
                let ed_sup = state.is_suppressed_name(NameVariable::Editor);
                let tran_sup = state.is_suppressed_name(NameVariable::Translator);
                if ed_sup && tran_sup {
                    slice_override = Some(&[][..]);
                } else if ed_sup {
                    var_override = Some(NameVariable::EditorTranslator);
                    slice_override = Some(&[NameVariable::Translator][..]);
                } else {
                    var_override = Some(NameVariable::EditorTranslator);
                    slice_override = Some(&[NameVariable::Editor][..]);
                }
            }
        }
    }

    slice_override
        .unwrap_or(&names.variables[..])
        .iter()
        .filter(move |var| !state.is_suppressed_name(**var))
        .filter_map(move |var| {
            let ovar = var_override.as_ref().unwrap_or(var);
            refr.name.get(var).map(|val| (*var, *ovar, val.clone()))
        })
        .map(get_name_ir)
}

use crate::NameOverrider;
use csl::SortKey;

pub(crate) fn sort_strings_for_names(
    db: &dyn IrDatabase,
    refr: &Reference,
    var: NameVariable,
    sort_key: &SortKey,
    loc: CiteOrBib,
) -> Option<Vec<SmartString>> {
    let style = db.style();
    let fmt = db.get_formatter();
    let (delim, arc_name_el) = match loc {
        CiteOrBib::Citation => style.name_info_citation(),
        CiteOrBib::Bibliography => style.name_info_bibliography(),
    };
    let name_o = NameOverrider::default();
    // Not clear from the spec whether we need to preserve the contextual name options or not.
    // This code does preserve them, and then forces NASO and form as is definitely required.
    let names_inheritance = name_o.inherited_names_options_sort_key(&arc_name_el, &delim, sort_key);
    let runner = OneNameVar {
        name_el: &names_inheritance.name.merge(&NameEl {
            name_as_sort_order: Some(NameAsSortOrder::All),
            form: Some(NameForm::Long),
            ..Default::default()
        }),
        bump_name_count: 0,
        demote_non_dropping_particle: style.demote_non_dropping_particle,
        initialize_with_hyphen: style.initialize_with_hyphen,
        style_tracks_position: style.tracks_position,
        name_part_space: name_part_space(&db.default_lang()),
        strip_periods: false,
        fmt: &fmt,
    };
    let mut out = Vec::new();
    if let Some(values) = refr.name.get(&var) {
        // Mirror citeproc-js (`node_key.js:72-99`, `util_names_constraints.js:38-97`):
        // apply et-al-min / et-al-use-first / et-al-use-last truncation to name sort keys
        // without emitting `et al.` or `…`.
        let selected_indices: Vec<usize> = if runner.name_el.enable_et_al()
            && values.len() >= runner.ea_min(Position::First)
        {
            let ea_use_first = runner.ea_use_first(Position::First);
            if ea_use_first == 0 {
                Vec::new()
            } else if runner.name_el.et_al_use_last == Some(true)
                && ea_use_first + 2 <= values.len()
            {
                let mut idx: Vec<usize> = (0..ea_use_first).collect();
                idx.push(values.len() - 1);
                idx
            } else {
                (0..ea_use_first.min(values.len())).collect()
            }
        } else {
            (0..values.len()).collect()
        };
        for idx in selected_indices {
            match &values[idx] {
                Name::Person(pn) => {
                    runner.person_name_sort_keys(pn, &mut out);
                }
                Name::Literal { literal, .. } => {
                    if !literal.is_empty() {
                        out.push(literal.clone());
                    }
                }
            }
        }
    }
    // A name that contributes only empty slots has no sort key at all.
    if out.iter().all(|s| s.is_empty()) {
        None
    } else {
        Some(out)
    }
}

fn has_names_subtree<O: OutputFormat>(node: NodeId, arena: &IrArena<O>) -> bool {
    let Some(n) = arena.get(node) else {
        return false;
    };
    match &n.get().0 {
        IR::Name(_) | IR::NameCounter(_) => true,
        IR::Seq(_) | IR::ConditionalDisamb(_) | IR::Substitute => node
            .children(arena)
            .any(|child| has_names_subtree(child, arena)),
        IR::Rendered(_) | IR::YearSuffix(_) => false,
    }
}

fn wrap_outer_names<O: OutputFormat>(
    inner: NodeId,
    arena: &mut IrArena<O>,
    names_inheritance: &NamesInheritance,
    in_bibliography: bool,
    gv: GroupVars,
) -> NodeId {
    // Match citeproc-js (`util_substitute.js:67-99, 224-253`, `node_names.js`,
    // `util_names_output.js:206-211`): outer `<names>` `formatting` and `affixes`
    // only wrap `<names>` output (and shorthand `<names/>` substitutes, which already
    // inherit them via `state.name_override`). Non-`<names>` `<substitute>` elements
    // and `<name form="count"/>` only inherit bibliography `display`.
    let display = if in_bibliography {
        names_inheritance.display
    } else {
        None
    };
    if display.is_none() {
        return inner;
    }
    let outer_seq = IrSeq {
        display,
        ..Default::default()
    };
    let outer = arena.new_node((IR::Seq(Box::new(outer_seq)), gv));
    outer.append(inner, arena);
    outer
}

pub fn intermediate<'c, O: OutputFormat, I: OutputFormat>(
    names: &Names,
    db: &dyn IrDatabase,
    state: &mut IrState,
    ctx: &CiteContext<'c, O, I>,
    arena: &mut IrArena<O>,
) -> NodeId {
    let mut names_inheritance = state.name_override.inherited_names_options(
        &ctx.name_citation,
        &ctx.names_delimiter,
        names,
    );

    // When `<names>` omits `<name>` and specifies `<label>` (e.g. AMA
    // `<names variable="editor"><label form="short" prefix=", "/></names>`),
    // CSL / citeproc-js (`addMissingNameNodes`) inserts an implicit `<name/>`
    // before `<label>`, so the label renders AFTER the names rather than before.
    if names.name.is_none() && names.label.is_some() {
        if let Some(ref mut label) = names_inheritance.label {
            label.after_name = true;
        }
    }
    // When `<names>` inside `<substitute>` has explicit child elements (`<name>`,
    // `<et-al>`, etc.) rather than being a shorthand `<names variable="..."/>`,
    // citeproc-js (`node_names.js`) starts a fresh label scope and does NOT
    // inherit `<label>` from the outer `<names>` (e.g. IEEE `<text macro="director"/>`).
    let has_explicit_children = names.name.is_some()
        || names.et_al.is_some()
        || names.institution.is_some()
        || names.with.is_some();
    if has_explicit_children && names.label.is_none() {
        names_inheritance.label = None;
    }

    if let Some(key) = &ctx.sort_key {
        names_inheritance = names_inheritance.override_with(
            &ctx.name_citation,
            &ctx.names_delimiter,
            NamesInheritance::from_sort_key(key),
        );
    }

    let gen = GenericContext::Cit(ctx);
    let nirs_iterator = to_individual_name_irs(&gen, names, &names_inheritance, db, state, true);

    if names_inheritance.name.form == Some(NameForm::Count) {
        let name_irs = nirs_iterator.collect();
        let mut nc = IrNameCounter {
            name_irs,
            group_vars: GroupVars::new(),
        };
        // Substitute
        if nc.count(ctx) == 0 {
            if let Some(subst) = names.substitute.as_ref() {
                for el in subst.0.iter() {
                    // Need to clone the state so that any ultimately-non-rendering names blocks do not affect
                    // substitution later on
                    let mut new_state = state.clone();
                    let old = new_state
                        .name_override
                        .replace_name_overrides_for_substitute(names_inheritance.clone());
                    let node = el.intermediate(db, &mut new_state, ctx, arena);
                    if !IrTree::is_empty(node, arena) {
                        new_state.name_override.restore_name_overrides(old);
                        let is_names_sub = has_names_subtree(node, arena);
                        let node_gv = arena
                            .get(node)
                            .map(|n| n.get().1)
                            .unwrap_or(GroupVars::Plain);
                        // Match citeproc-js (`util_names_output.js:53`, `node_text.js:186,434`,
                        // `node_group.js:309`): `<names>` attempted a variable (`Missing`), so a
                        // substitute that only renders a term/value (`Plain`) does not set
                        // `variable_success` and gets suppressed by an enclosing macro/group.
                        let sub_gv = GroupVars::Missing.neighbour(node_gv);
                        let wrapper = arena.new_node((IR::Substitute, sub_gv));
                        wrapper.append(node, arena);
                        *state = new_state;
                        return if is_names_sub {
                            wrapper
                        } else {
                            wrap_outer_names(
                                wrapper,
                                arena,
                                &names_inheritance,
                                ctx.in_bibliography,
                                sub_gv,
                            )
                        };
                    }
                    if substitute_element_blocks_when_empty(el) {
                        break;
                    }
                }
            }
            return arena.new_node((IR::Rendered(None), GroupVars::Missing));
        }
        let (new_ir, gv) = nc.render_cite(ctx);
        nc.group_vars = gv;
        let nc_node = arena.new_node((IR::NameCounter(Box::new(nc)), GroupVars::Important));
        let sub_node = arena.new_node((new_ir, gv));
        nc_node.append(sub_node, arena);
        return if ctx.sort_key.is_none() {
            wrap_outer_names(
                nc_node,
                arena,
                &names_inheritance,
                ctx.in_bibliography,
                GroupVars::Important,
            )
        } else {
            nc_node
        };
    }

    let seq_node = arena.new_node((IR::Rendered(None), GroupVars::Missing));

    for mut nir in nirs_iterator {
        let is_sort_key = ctx.sort_key.is_some();
        let label_after_name = nir
            .names_inheritance
            .label
            .as_ref()
            .map_or(false, |x| x.after_name);
        let built_label = nir.built_label.clone();
        let node = if let Some(result) = nir.intermediate_custom(
            &ctx.format,
            ctx.position.0,
            is_sort_key,
            ctx.disamb_pass,
            None,
        ) {
            let names_seq = NameIR::rendered_ntbs_to_node(
                result,
                arena,
                is_sort_key,
                label_after_name,
                built_label.as_ref(),
            );
            let nir_node = arena.new_node((IR::Name(Box::new(nir)), GroupVars::Important));
            nir_node.append(names_seq, arena);
            nir_node
        } else {
            // shouldn't happen; intermediate_custom should return Some the first time
            // round in any situation, and only retun None if it's impossible to crank any
            // further for a disamb pass
            error!("nir.intermediate_custom returned None the first time round");
            arena.new_node((IR::Rendered(None), GroupVars::Important))
        };
        seq_node.append(node, arena);
    }

    // Wait until iteration is done to collect
    state.maybe_suppress_name_vars(&names.variables);

    if seq_node.children(arena).next().is_none()
        || seq_node
            .children(arena)
            .filter_map(|id| arena.get(id))
            .map(Node::get)
            .all(|(ir, _)| match ir {
                IR::Name(nir) => nir.disamb_names.is_empty(),
                _ => true,
            })
    {
        if let Some(subst) = names.substitute.as_ref() {
            for el in subst.0.iter() {
                // Need to clone the state so that any ultimately-non-rendering names blocks do not affect
                // substitution later on
                let mut new_state = state.clone();
                let old = new_state
                    .name_override
                    .replace_name_overrides_for_substitute(names_inheritance.clone());
                let node = el.intermediate(db, &mut new_state, ctx, arena);
                if !IrTree::is_empty(node, arena) {
                    new_state.name_override.restore_name_overrides(old);
                    let is_names_sub = has_names_subtree(node, arena);
                    let node_gv = arena
                        .get(node)
                        .map(|n| n.get().1)
                        .unwrap_or(GroupVars::Plain);
                    // Match citeproc-js (`util_names_output.js:53`, `node_text.js:186,434`,
                    // `node_group.js:309`): `<names>` attempted a variable (`Missing`), so a
                    // substitute that only renders a term/value (`Plain`) does not set
                    // `variable_success` and gets suppressed by an enclosing macro/group.
                    let sub_gv = GroupVars::Missing.neighbour(node_gv);
                    let wrapper = arena.new_node((IR::Substitute, sub_gv));
                    wrapper.append(node, arena);
                    *state = new_state;
                    return if is_names_sub {
                        wrapper
                    } else {
                        wrap_outer_names(
                            wrapper,
                            arena,
                            &names_inheritance,
                            ctx.in_bibliography,
                            sub_gv,
                        )
                    };
                }
                if substitute_element_blocks_when_empty(el) {
                    break;
                }
            }
        }
        seq_node.remove_subtree(arena);
        return arena.new_node((IR::Rendered(None), GroupVars::Missing));
    }

    // TODO: &[editor, translator] => &[editor], and use editortranslator on
    // the label

    // citeproc-js appends the variables to a level with the `names-delimiter` (`openLevel("empty")`,
    // :12090-12091), and puts that level in a wrapper with the strings and decorations of
    // `cs:names` (`append(blob, namesToken)`, :12126-12130).
    let top = IrSeq {
        delimiter: names_inheritance.delimiter.clone(),
        ..Default::default()
    };
    *arena.get_mut(seq_node).unwrap().get_mut() = (IR::Seq(Box::new(top)), GroupVars::Important);
    let wrapper = IrSeq {
        formatting: names_inheritance.formatting,
        affixes: names_inheritance.affixes.clone(),
        display: if ctx.in_bibliography {
            names_inheritance.display
        } else {
            None
        },
        // `append(blob, namesToken)`: nothing is pushed into the wrapper (JS:12130)
        decor_scope: citeproc_io::output::markup::DecorScope::Wrapper,
        ..Default::default()
    };
    let wrapper_node = arena.new_node((IR::Seq(Box::new(wrapper)), GroupVars::Important));
    wrapper_node.append(seq_node, arena);
    wrapper_node
}

impl<'c, O, I> Proc<'c, O, I> for Names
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
        intermediate(self, db, state, ctx, arena)
    }
}

impl<'c, O: OutputFormat> NameIR<O> {
    pub fn count<I: OutputFormat>(&self, ctx: &CiteContext<'c, O, I>) -> u32 {
        let fmt = &ctx.format;
        let position = ctx.position.0;

        let runner = self.one_name_var(&self.names_inheritance.name, fmt);

        let name_tokens = runner.name_tokens(
            position,
            &self.disamb_names,
            ctx.sort_key.is_some(),
            self.etal_term.as_ref(),
            true,
        );

        let count: u32 = name_tokens.iter().fold(0, |acc, name| match name {
            NameToken::Name(_) => acc + 1,
            // etal, delimiter, etc
            _ => acc,
        });
        count
    }

    // For subsequent-author-substitute
    pub fn iter_bib_rendered_names<'a>(&'a self, fmt: &'a O) -> Vec<NameToken> {
        let runner = self.one_name_var(&self.names_inheritance.name, fmt);
        let name_tokens = runner.name_tokens(
            Position::First, // All bib entries are First
            &self.disamb_names,
            false, // not in sort key, we're transforming bib ir
            self.etal_term.as_ref(),
            true,
        );
        name_tokens
    }

    /// The number of names currently rendered (`et-al` truncation and `disambiguate-add-names`
    /// bumps included).
    pub(crate) fn visible_name_count(&self, fmt: &O, pos: Position) -> usize {
        self.one_name_var(&self.names_inheritance.name, fmt)
            .visible_name_count(pos, self.disamb_names.len())
    }

    pub fn one_name_var<'a>(&self, name_el: &'a NameEl, fmt: &'a O) -> OneNameVar<'a, O> {
        OneNameVar {
            fmt,
            name_el,
            bump_name_count: self.name_counter.bump,
            demote_non_dropping_particle: self.demote_non_dropping_particle,
            initialize_with_hyphen: self.initialize_with_hyphen,
            style_tracks_position: self.style_tracks_position,
            name_part_space: self.name_part_space,
            strip_periods: self.strip_periods,
        }
    }

    /// Render each of the people's names for this NameIR (i.e. for this one variable)
    pub fn intermediate_custom(
        &mut self,
        fmt: &O,
        position: Position,
        is_sort_key: bool,
        pass: Option<DisambPass>,
        substitute: Option<(u32, &str)>,
    ) -> Option<Vec<O::Build>> {
        let (mut subst_count, subst_text_raw) = substitute.unwrap_or((0, ""));
        let subst_text = crate::renderer::decode_xml_numeric_entities(subst_text_raw);
        let name_formatting = self.names_inheritance.name.formatting;
        let name_affixes = self.names_inheritance.name.affixes.as_ref();
        let mut maybe_subst = |x: O::Build| -> O::Build {
            if subst_count > 0 {
                subst_count -= 1;
                // Match citeproc-js (`util_substitute.js:298-299, 315-316`): replacing a
                // child name's blobs preserves the enclosing `<name>` formatting & affixes.
                fmt.affixed(
                    fmt.with_format(fmt.plain(subst_text.as_ref()), name_formatting),
                    name_affixes,
                )
            } else {
                x
            }
        };

        let runner = self.one_name_var(&self.names_inheritance.name, fmt);
        let count_instead = runner.ntb_count_instead(
            &self.disamb_names,
            position,
            is_sort_key,
            self.etal_term.as_ref(),
        );
        if count_instead.is_some() {
            // Don't care about disambiguation with count. It's for sorting.
            return count_instead;
        }
        let (ntbs, ntb_len) = runner.names_to_builds_with_symbol(
            &self.disamb_names,
            position,
            &self.names_inheritance.et_al,
            is_sort_key,
            self.and_term.as_ref(),
            self.names_inheritance.and_symbol_term.as_ref(),
            self.etal_term.as_ref(),
        );

        // TODO: refactor into a method on NameCounter
        self.name_counter.current = ntb_len;
        if pass == Some(DisambPass::AddNames)
            && self.name_counter.current <= self.name_counter.max_recorded
        {
            return None;
        }
        self.name_counter.max_recorded = self.name_counter.current;
        // The output tree is built from the same state as the tokens below, which only serve the
        // edge stream of disambiguation and the sort keys.
        let tree = if is_sort_key {
            None
        } else {
            self.build_tree(fmt, position, substitute)
        };
        self.tree = tree;

        let mut cloned_runner = runner.clone();
        let mut rendered = Vec::new();
        let mut iter = ntbs.into_iter().peekable();
        while let Some(ntb) = iter.next() {
            let renderable = match ntb {
                NameTokenBuilt::Built(b, _lat_cy) => Some(b),
                NameTokenBuilt::Ratchet(index) => match self.disamb_names.get(index)? {
                    DisambNameRatchet::Literal {
                        literal,
                        is_latin_cyrillic: _,
                    } => {
                        if fmt.is_empty(literal) {
                            None
                        } else {
                            Some(maybe_subst(literal.clone()))
                        }
                    }
                    DisambNameRatchet::Person(pn) => {
                        cloned_runner.name_el = &pn.data.el;
                        let ret = cloned_runner.render_person_name_with_locale(
                            &pn.data.value,
                            !pn.data.primary,
                            is_sort_key,
                            self.names_inheritance.is_english,
                            self.names_inheritance.locale.as_ref(),
                        );
                        cloned_runner.name_el = &self.names_inheritance.name;
                        Some(maybe_subst(ret)).filter(|x| !fmt.is_empty(&x))
                    }
                },
                NameTokenBuilt::Space => {
                    let next_is_latin = iter
                        .peek()
                        .map_or(None, |x| x.is_latin(&self.disamb_names))
                        .unwrap_or(false);
                    if next_is_latin {
                        Some(fmt.plain(" "))
                    } else {
                        None
                    }
                }
            };
            if let Some(r) = renderable {
                rendered.push(r);
            }
        }
        // Match citeproc-js `_joinEtAl` (citeproc_commonjs.js:12772-12789): a list cut short by
        // et-al is wrapped once more in the `cs:name` formatting and affixes. See
        // `OneNameVar::et_al_wraps_list`.
        if !is_sort_key
            && !rendered.is_empty()
            && (name_formatting.is_some() || name_affixes.is_some())
            && runner.et_al_wraps_list(position, self.disamb_names.len())
        {
            let joined = fmt.seq(rendered);
            return Some(vec![fmt.affixed(
                fmt.with_format(joined, name_formatting),
                name_affixes,
            )]);
        }
        Some(rendered)
    }

    /// This must match the behaviour of Names::ref_ir and the stuff it adds to the Nfa
    /// graph.
    pub(crate) fn rendered_ntbs_to_node(
        rendered_ntbs: Vec<O::Build>,
        arena: &mut IrArena<O>,
        is_sort_key: bool,
        label_after_name: bool,
        built_label: Option<&O::Build>,
    ) -> NodeId {
        // Edit this later if we add anything
        let seq_node = arena.new_node((IR::Rendered(None), GroupVars::Missing));

        for built in rendered_ntbs {
            let node = arena.new_node((
                IR::Rendered(Some(CiteEdgeData::Output(built))),
                GroupVars::Important,
            ));
            seq_node.append(node, arena);
        }

        if seq_node.children(arena).next().is_none() {
            // this is Missing, unchanged from node creation
            seq_node
        } else {
            *arena.get_mut(seq_node).unwrap().get_mut() =
                (IR::Seq(Box::new(IrSeq::default())), GroupVars::Important);
            if !is_sort_key {
                if let Some(label) = built_label {
                    let label_ir = IR::Rendered(Some(CiteEdgeData::Output(label.clone())));
                    let label = arena.new_node((label_ir, GroupVars::Plain));
                    if label_after_name {
                        seq_node.append(label, arena);
                    } else {
                        seq_node.prepend(label, arena);
                    }
                }
            }
            seq_node
        }
    }
}

/// For a given display order, not all the name parts will have data in them at the end. So for
/// this PersonName, reduce the DisplayOrdering to include only those parts that will end up
/// with content.
///
/// For example, for a last-name-only name like "Megalodon", `NamePartToken::Given` is removed,
/// which for `&[Family, SortSeparator, Given]` would leave `&[Family, SortSeparator]` and
/// render "Megalodon, ", so SortSeparator also has to be removed.
pub fn pn_filtered_parts(pn: &PersonName, order: DisplayOrdering) -> Vec<NamePartToken> {
    let parts: Vec<NamePartToken> = order
        .iter()
        .cloned()
        .filter(|npt| pn_filter_part(pn, *npt))
        .collect();

    // don't include leading or trailing spaces or delimiters
    let len = parts.len();
    let take = if let Some(last) = parts.iter().rposition(|t| t.not_delim()) {
        last + 1
    } else {
        len
    };
    // We may have dropped some of the namey name parts, leaving some stylistic tokens that
    // are incorrect or redundant. So we need to drop stuff like 'two spaces in a row'.
    // It *could* be done without a new Vec, but this is easier.
    parts
        .into_iter()
        .take(take)
        .fold(Vec::with_capacity(len), |mut acc, token| {
            use self::ord::NamePartToken::*;
            match (acc.last(), token) {
                (None, Space)
                | (None, SortSeparator)
                | (Some(Space), Space)
                | (Some(SortSeparator), SortSeparator)
                | (Some(SortSeparator), Space) => {
                    // do not add the token
                }
                (Some(Space), SortSeparator) => {
                    // recall that separator includes a space
                    // "Doe , John" is wrong
                    acc.pop();
                    acc.push(SortSeparator);
                }
                (_, t) => {
                    acc.push(t);
                }
            }
            acc
        })
}

fn pn_filter_part(pn: &PersonName, token: NamePartToken) -> bool {
    match token {
        NamePartToken::Given | NamePartToken::GivenAndDropping | NamePartToken::GivenAndBoth => {
            pn.given.as_ref().map_or(false, |s| !s.is_empty())
        }
        NamePartToken::Family | NamePartToken::FamilyDropped | NamePartToken::FamilyFull => {
            pn.family.as_ref().map_or(false, |s| !s.is_empty())
        }
        NamePartToken::NonDroppingParticle => pn
            .non_dropping_particle
            .as_ref()
            .map_or(false, |s| !s.is_empty()),
        NamePartToken::DroppingParticle => pn
            .dropping_particle
            .as_ref()
            .map_or(false, |s| !s.is_empty()),
        NamePartToken::Suffix => pn.suffix.as_ref().map_or(false, |s| !s.is_empty()),
        NamePartToken::Space => true,
        NamePartToken::SortSeparator => true,
    }
}

/// Match citeproc-js (`node_text.js:215, 438`): an unconditional `<text term="..."/>`
/// or `<text value="..."/>` directly inside `<substitute>` blocks subsequent substitute
/// branches even when the term or value evaluates to an empty string
/// (`substitute_SubstituteOnlyOnceTermEmpty`).
fn substitute_element_blocks_when_empty(el: &csl::Element) -> bool {
    matches!(
        el,
        csl::Element::Text(t)
            if matches!(
                t.source,
                csl::TextSource::Term(..)
                    | csl::TextSource::CustomTerm(..)
                    | csl::TextSource::Value(_)
            )
    )
}

fn should_delimit_after<O: OutputFormat, B>(
    prec: DelimiterPrecedes,
    name: &OneNameVar<'_, O>,
    names_slice: &[DisambNameRatchet<B>],
    count_before_spot: usize,
) -> bool {
    match prec {
        DelimiterPrecedes::Contextual => count_before_spot >= 2,
        // Only insert delimiter after a name that was actually rendered in inverted
        // (sort) order — literal / institutional / family-only names are not inverted.
        DelimiterPrecedes::AfterInvertedName => {
            count_before_spot > 0 && name.is_name_inverted(names_slice, count_before_spot - 1)
        }
        DelimiterPrecedes::Always => true,
        DelimiterPrecedes::Never => false,
    }
}

#[derive(Debug, Eq, PartialEq, Clone)]
pub enum NameToken {
    /// Index of a DisambNameRatchet in the disamb_names array
    Name(usize),
    // Name(&'a DisambNameRatchet<B>),
    EtAl(SmartString, Option<Formatting>),
    Ellipsis,
    Delimiter,
    And,
    Space,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct OneNameVar<'a, O: OutputFormat> {
    pub name_el: &'a NameEl,
    pub bump_name_count: u16,
    // From Style
    pub demote_non_dropping_particle: DemoteNonDroppingParticle,
    pub initialize_with_hyphen: bool,
    /// `Style::tracks_position`: whether citeproc-js gives cites an `item.position`.
    pub style_tracks_position: bool,
    /// The space between name particles and the family name: see [`name_part_space`].
    pub name_part_space: &'static str,
    /// Rendering under `<text macro="..." strip-periods="true">`: citeproc-js drops every period
    /// of a name part (`_stripPeriods`, JS:14023-14033).
    pub strip_periods: bool,
    pub fmt: &'a O,
}

impl<'a, O: OutputFormat> OneNameVar<'a, O> {
    #[inline]
    fn naso(&self, seen_one: bool) -> bool {
        match self.name_el.name_as_sort_order {
            None => false,
            Some(NameAsSortOrder::First) => !seen_one,
            Some(NameAsSortOrder::All) => true,
        }
    }

    /// How many of `name_count` names this variable renders in position `pos` (before any
    /// `et-al-use-last` ellipsis tail), i.e. `name_count` unless `et-al` truncates the list.
    pub(crate) fn visible_name_count(&self, pos: Position, name_count: usize) -> usize {
        if self.et_al_enabled(pos) && name_count >= self.ea_min(pos) {
            self.ea_use_first(pos).min(name_count)
        } else {
            name_count
        }
    }

    #[inline]
    pub(crate) fn et_al_enabled(&self, pos: Position) -> bool {
        if pos == Position::First {
            self.name_el.enable_et_al()
        } else {
            let min = self.name_el.et_al_subsequent_min.or(self.name_el.et_al_min);
            let use_first = self
                .name_el
                .et_al_subsequent_use_first
                .or(self.name_el.et_al_use_first);
            min.is_some() && use_first.is_some()
        }
    }

    /// Whether citeproc-js joins this list with `_joinEtAl` (citeproc_commonjs.js:12772-12789).
    ///
    /// `_setEtAlParameter` (:13298-13328) marks a list that et-al cuts short (and that
    /// `et-al-use-last` does not turn into an ellipsis) with `etal_spec = 1`, and `joinPersons`
    /// (:12678-12706) joins such a list with `_joinEtAl`. That opens one more output level with the
    /// `cs:name` token (`this._getToken("name")`, :12777; `CSL.Blob` copies its decorations and
    /// affixes, :18608-18643), so the `cs:name` formatting and affixes wrap the joined names and
    /// the et-al term a second time, on top of the copy each name gets in `_renderNames`
    /// (:13665-13666). A list that is not cut short is joined by `_joinAnd`, without the wrapper.
    pub(crate) fn et_al_wraps_list(&self, position: Position, name_count: usize) -> bool {
        self.et_al_enabled(position)
            && name_count >= self.ea_min(position)
            && !self.et_al_use_last(position)
    }

    /// `CSL.NameOutput.prototype.getEtAlConfig` (citeproc_commonjs.js:13229-13243) only reads
    /// `et-al-subsequent-min` / `et-al-subsequent-use-first` when `item.position` is truthy
    /// (every position except first) and never sets `etal_use_last` there (:13257-13264 sit in
    /// the `else` branch), so `et-al-use-last` has no effect in subsequent, ibid and
    /// ibid-with-locator cites. `item.position` is only assigned in `CSL.POSITION` update mode
    /// (:7178-7196), which `Style::tracks_position` records.
    #[inline]
    fn et_al_use_last(&self, pos: Position) -> bool {
        self.name_el.et_al_use_last == Some(true)
            && !(self.style_tracks_position && pos != Position::First)
    }

    #[inline]
    pub(crate) fn ea_min(&self, pos: Position) -> usize {
        let first = self.name_el.et_al_min.unwrap_or(0);
        let min = if pos == Position::First {
            first as usize
        } else {
            self.name_el.et_al_subsequent_min.unwrap_or(first) as usize
        };
        let use_first = self.ea_use_first(pos);
        std::cmp::max(min, use_first + 1)
    }

    #[inline]
    fn ea_use_first(&self, pos: Position) -> usize {
        let first = self.name_el.et_al_use_first.unwrap_or(1);
        let use_first = if pos == Position::First {
            first as usize
        } else {
            self.name_el.et_al_subsequent_use_first.unwrap_or(first) as usize
        };
        use_first + self.bump_name_count as usize
    }

    fn is_name_inverted<B>(&self, names_slice: &[DisambNameRatchet<B>], idx: usize) -> bool {
        if !self.naso(idx > 0) {
            return false;
        }
        match names_slice.get(idx) {
            Some(DisambNameRatchet::Literal { .. }) => false,
            Some(DisambNameRatchet::Person(pn)) => {
                let val = &pn.data.value;
                if !val.is_latin_cyrillic || val.family.as_ref().map_or(true, |s| s.is_empty()) {
                    return false;
                }
                let has_demoted_ndp = self.demote_non_dropping_particle
                    == DemoteNonDroppingParticle::DisplayAndSort
                    && val
                        .non_dropping_particle
                        .as_ref()
                        .map_or(false, |s| !s.is_empty());
                if pn.data.el.form == Some(NameForm::Short) {
                    // LATIN_SHORT_NASO_DEMOTED: `[Family, SortSeparator, NonDroppingParticle]`
                    return has_demoted_ndp;
                }
                val.given.as_ref().map_or(false, |s| !s.is_empty())
                    || val.suffix.as_ref().map_or(false, |s| !s.is_empty())
                    || has_demoted_ndp
            }
            None => false,
        }
    }

    /// Any returned NameToken::Name(ix) will index into the names_slice.
    fn name_tokens<B>(
        &self,
        position: Position,
        names_slice: &[DisambNameRatchet<B>],
        is_sort_key: bool,
        etal_term: Option<&(SmartString, Option<Formatting>)>,
        and_starts_romanesque: bool,
    ) -> Vec<NameToken> {
        let name_count = names_slice.len();
        let ea_min = self.ea_min(position);
        let mut ea_use_first = self.ea_use_first(position);
        // Mirror citeproc-js `CSL.NameOutput.prototype._imposeNameConstraints`
        // (citeproc_commonjs.js:13051-13053): with `et-al-use-last` the names kept before the
        // ellipsis never exceed `et-al-min - 2`, whatever `et-al-use-first` (or a disambiguation
        // bump) asks for. The clamp is skipped for sort keys (`suppress_decorations`
        // branch, :13022-13030) and when `et-al-min - 2` would be zero.
        if !is_sort_key && self.et_al_use_last(position) {
            let cap = (self.name_el.et_al_min.unwrap_or(0) as usize).saturating_sub(2);
            if cap > 0 && ea_use_first > cap {
                ea_use_first = cap;
            }
        }
        if self.et_al_enabled(position) && name_count >= ea_min {
            // etal_UseZeroFirst
            if ea_use_first == 0 {
                return Vec::new();
            }
            if self.et_al_use_last(position) && ea_use_first + 2 <= name_count {
                let last = name_count - 1;
                let mut nms = (0..name_count)
                    .map(NameToken::Name)
                    .take(ea_use_first)
                    .intercalate(&NameToken::Delimiter);
                if is_sort_key {
                    nms.push(NameToken::Delimiter);
                    nms.push(NameToken::Name(last));
                } else {
                    let dpl = self
                        .name_el
                        .delimiter_precedes_last
                        .unwrap_or(DelimiterPrecedes::Contextual);
                    // With `et-al-min="2"` citeproc-js clamps the names before the ellipsis to
                    // `et-al-min - 2 = 0` (:13051-13053) and so renders only the last name,
                    // dropping the first one (a citeproc-js bug, see
                    // docs/citeproc-js-differences.md). We keep that first name and follow the
                    // spec: name delimiter, ellipsis, last name (`J. Smith, … B. Gates`). For
                    // `et-al-min` >= 3 citeproc-js's output is kept byte for byte.
                    let js_drops_first = self.name_el.et_al_min.unwrap_or(0) <= 2;
                    let delim_before_ellipsis = ea_use_first >= 2
                        || js_drops_first
                        || match dpl {
                            DelimiterPrecedes::Always => true,
                            DelimiterPrecedes::AfterInvertedName => {
                                self.is_name_inverted(names_slice, 0)
                            }
                            DelimiterPrecedes::Contextual | DelimiterPrecedes::Never => false,
                        };
                    if delim_before_ellipsis {
                        nms.push(NameToken::Delimiter);
                    } else {
                        nms.push(NameToken::Space);
                    }
                    nms.push(NameToken::Ellipsis);
                    nms.push(NameToken::Space);
                    nms.push(NameToken::Name(last));
                }
                nms
            } else {
                let mut nms = (0..name_count)
                    .map(NameToken::Name)
                    .take(ea_use_first)
                    .intercalate(&NameToken::Delimiter);
                if !is_sort_key {
                    if let Some((term_text, formatting)) = etal_term {
                        let dpea = self
                            .name_el
                            .delimiter_precedes_et_al
                            .unwrap_or(DelimiterPrecedes::Contextual);
                        if should_delimit_after(dpea, self, names_slice, ea_use_first) {
                            nms.push(NameToken::Delimiter);
                        } else {
                            nms.push(NameToken::Space);
                        }
                        nms.push(NameToken::EtAl(term_text.clone(), *formatting));
                    }
                }
                nms
            }
        } else {
            let mut nms = (0..name_count)
                .map(NameToken::Name)
                .intercalate(&NameToken::Delimiter);
            // "delimiter-precedes-last" would be better named as "delimiter-precedes-and",
            // because it only has any effect when "and" is set.
            if self.name_el.and.is_some() && !is_sort_key {
                if let Some(last_delim) = nms.iter().rposition(|t| *t == NameToken::Delimiter) {
                    let dpl = self
                        .name_el
                        .delimiter_precedes_last
                        .unwrap_or(DelimiterPrecedes::Contextual);
                    // Match citeproc-js (`node_name.js:55-88`): when `and` does not start with
                    // a Romanesque character (e.g. Arabic `" و"`, Hungarian `"–"`, ABNT `"; "` or
                    // CJK), `and_prefix_multiple` is `""` for `contextual` (no delimiter before `and`).
                    let use_delim = if !and_starts_romanesque && dpl == DelimiterPrecedes::Contextual {
                        false
                    } else {
                        should_delimit_after(dpl, self, names_slice, name_count - 1)
                    };
                    if use_delim {
                        nms.insert(last_delim + 1, NameToken::And);
                    } else {
                        nms[last_delim] = NameToken::Space;
                        nms.insert(last_delim + 1, NameToken::And);
                    }
                }
            }
            nms
        }
    }

    // TODO: strip html/markup for sort keys.
    pub(crate) fn person_name_sort_keys(
        &self,
        pn: &PersonName,
        out: &mut Vec<SmartString>,
    ) {
        let order = get_sort_order(
            pn.is_latin_cyrillic,
            self.name_el.form == Some(NameForm::Long),
            self.demote_non_dropping_particle,
        );
        for sort_token in order {
            let mut s = SmartString::new();
            for token in sort_token
                .iter()
                .cloned()
                .filter(|npt| pn_filter_part(pn, *npt))
            {
                match token {
                    NamePartToken::Given
                    | NamePartToken::GivenAndDropping
                    | NamePartToken::GivenAndBoth => {
                        if let Some(ref given) = pn.given {
                            // TODO: parametrize for disambiguation
                            let string = initialize(
                                &given,
                                self.name_el.initialize.unwrap_or(true),
                                // name_OnlyGivenname.txt
                                if pn.family.is_some() {
                                    self.name_el.initialize_with.as_ref().map(|s| s.as_ref())
                                } else {
                                    None
                                },
                                self.initialize_with_hyphen,
                            );
                            s.push_str(&string);
                            if token != NamePartToken::Given {
                                if let Some(dp) = pn.dropping_particle.as_ref() {
                                    s.push_str(" ");
                                    s.push_str(dp);
                                }
                            }
                            if token == NamePartToken::GivenAndBoth {
                                if let Some(ndp) = pn.non_dropping_particle.as_ref() {
                                    s.push_str(" ");
                                    s.push_str(ndp);
                                }
                            }
                        }
                    }
                    NamePartToken::Family
                    | NamePartToken::FamilyDropped
                    | NamePartToken::FamilyFull => {
                        if let Some(fam) = pn.family.as_ref() {
                            let dp = pn
                                .dropping_particle
                                .as_ref()
                                .filter(|_| token == NamePartToken::FamilyFull);
                            let ndp = pn
                                .non_dropping_particle
                                .as_ref()
                                .filter(|_| token != NamePartToken::Family);
                            if let Some(dp) = dp {
                                s.push_str(dp);
                                if dp_should_append_space(dp) {
                                    s.push_str(" ");
                                }
                            }
                            if let Some(ndp) = ndp {
                                s.push_str(ndp);
                                if dp_should_append_space(ndp) {
                                    s.push_str(" ");
                                }
                            }
                            s.push_str(fam);
                        }
                    }
                    NamePartToken::NonDroppingParticle => {
                        s.push_str(&pn.non_dropping_particle.as_ref().unwrap());
                    }
                    NamePartToken::DroppingParticle => {
                        s.push_str(&pn.dropping_particle.as_ref().unwrap());
                    }
                    NamePartToken::Suffix => {
                        s.push_str(&pn.suffix.as_ref().unwrap());
                    }
                    NamePartToken::Space => {}
                    NamePartToken::SortSeparator => {}
                }
            }
            if !s.is_empty() {
                // UCD category is to catch \u{2019} etc.
                // Preserve internal apostrophes (e.g. `d'Wander` vs `de' Frinkle` in
                // `sort_LeadingApostropheOnNameParticle`), stripping only markup and
                // leading punctuation (e.g. `'t Horvath` -> `t Horvath`).
                let is_punc = citeproc_unicode::is_punctuation;
                let options = IngestOptions {
                    not_serious: true,
                    ..Default::default()
                };
                let mut stripped = citeproc_io::micro_html_to_string(&s, &options);
                if stripped.starts_with(is_punc) {
                    stripped = SmartString::from(stripped.trim_start_matches(is_punc));
                }
                out.push(stripped);
            } else {
                // citeproc-js keeps the empty slot (`node_key.js`, the four name-part keys are
                // always present), so a name without particle sorts before one with it.
                out.push(SmartString::new());
            }
        }
    }

    fn format_with_part(
        &self,
        o_part: &Option<NamePart>,
        s: impl AsRef<str>,
        is_english: bool,
        locale: Option<&csl::Atom>,
    ) -> O::Build {
        let fmt = self.fmt;
        // We don't want quotes to be parsed in names, so don't leave MicroNodes; we just
        // want InlineElement::Text but with text-casing applied.
        let mut options = IngestOptions {
            not_serious: true,
            is_english,
            locale: locale.cloned(),
            ..Default::default()
        };
        match o_part {
            None => fmt.ingest(s.as_ref(), &options),
            Some(ref part) => {
                let NamePart {
                    text_case,
                    formatting,
                    // Don't apply affixes here; that has to be done separately for the weirdo
                    // name-part-formatting part of the spec.
                    ..
                } = *part;
                options.text_case = text_case;
                let b = fmt.ingest(s.as_ref(), &options);
                fmt.with_format(
                    b,
                    crate::renderer::strip_non_romanesque_font_style(s.as_ref(), formatting),
                )
            }
        }
    }

    pub(crate) fn render_person_name(&self, pn: &PersonName, seen_one: bool) -> O::Build {
        self.render_person_name_with_locale(pn, seen_one, false, true, None)
    }

    /// A literal (institutional) name, as citeproc-js renders it.
    ///
    /// A `cs:names` without `cs:institution` gets a default one with a `long` `institution-part`
    /// that takes `font-style`, `font-variant`, `font-weight`, `text-decoration` and `text-case`
    /// from `cs:name` and then from `cs:name-part name="family"`, which wins
    /// (`CSL.XmlJSON.prototype.addInstitutionNodes`, citeproc_commonjs.js:1967-2023, with
    /// `CSL.INSTITUTION_KEYS`, :1088). `_renderInstitutionName` (:13416-13507) never applies the
    /// affixes of `cs:name` or `cs:name-part`, and does not apply vertical-align.
    fn literal_leaf(
        &self,
        pn: &PersonName,
        is_english: bool,
        locale: Option<&csl::Atom>,
    ) -> O::Build {
        let fmt = self.fmt;
        let family_part = self.name_el.institution_family.as_ref();
        let name_fmt = self.name_el.formatting.unwrap_or_default();
        let family_fmt = family_part.and_then(|p| p.formatting).unwrap_or_default();
        let formatting = Formatting {
            font_style: family_fmt.font_style.or(name_fmt.font_style),
            font_variant: family_fmt.font_variant.or(name_fmt.font_variant),
            font_weight: family_fmt.font_weight.or(name_fmt.font_weight),
            text_decoration: family_fmt.text_decoration.or(name_fmt.text_decoration),
            vertical_alignment: None,
        };
        let stripped = self.stripped(pn.family.as_deref().unwrap_or(""));
        let literal = stripped.as_ref();
        let options = IngestOptions {
            not_serious: true,
            is_english,
            locale: locale.cloned(),
            text_case: family_part.map_or_else(Default::default, |p| p.text_case),
            ..Default::default()
        };
        let formatting = if formatting == Formatting::default() {
            None
        } else {
            Some(formatting)
        };
        fmt.with_format(
            fmt.ingest(literal, &options),
            crate::renderer::strip_non_romanesque_font_style(literal, formatting),
        )
    }

    fn render_person_name_with_locale(
        &self,
        pn: &PersonName,
        seen_one: bool,
        is_sort_key: bool,
        is_english: bool,
        locale: Option<&csl::Atom>,
    ) -> O::Build {
        if pn.is_literal {
            let leaf = self.literal_leaf(pn, is_english, locale);
            if is_sort_key {
                return leaf;
            }
            return self
                .institution_piece(leaf)
                .map_or_else(Default::default, |piece| piece.finish(self.fmt));
        }
        if !is_sort_key {
            return self
                .person_piece(pn, seen_one, is_english, locale)
                .map_or_else(Default::default, |(piece, _)| piece.finish(self.fmt));
        }
        // The sort key of a name keeps the flat display orders: it is only compared as a string.
        let fmt = self.fmt;
        let demote = if is_sort_key
            && self.demote_non_dropping_particle == DemoteNonDroppingParticle::SortOnly
        {
            DemoteNonDroppingParticle::DisplayAndSort
        } else {
            self.demote_non_dropping_particle
        };

        let order = get_display_order(
            pn.is_latin_cyrillic,
            self.name_el.form == Some(NameForm::Long),
            self.naso(seen_one),
            demote,
            is_sort_key,
        );

        let given_family_space = " ";

        let filtered_tokens = pn_filtered_parts(pn, order);
        let mut build = Vec::with_capacity(2 * filtered_tokens.len());
        for token in filtered_tokens {
            // We already tested is_some() for all these Some::unwrap() calls
            match token {
                NamePartToken::Given
                | NamePartToken::GivenAndDropping
                | NamePartToken::GivenAndBoth => {
                    if let Some(ref given) = pn.given {
                        let given_part = &self.name_el.name_part_given;
                        let family_part = &self.name_el.name_part_family;
                        let mut parts = Vec::new();
                        // TODO: parametrize for disambiguation
                        let initialized = initialize(
                            &given,
                            self.name_el.initialize.unwrap_or(true),
                            // name_OnlyGivenname.txt
                            if pn.family.is_some() {
                                self.name_el.initialize_with.as_ref().map(|s| s.as_ref())
                            } else {
                                None
                            },
                            self.initialize_with_hyphen,
                        );
                        parts.push(self.format_with_part(
                            given_part,
                            initialized.as_ref(),
                            is_english,
                            locale,
                        ));
                        if token != NamePartToken::Given {
                            if let Some(dp) = pn.dropping_particle.as_ref() {
                                parts.push(fmt.plain(" "));
                                parts.push(self.format_with_part(
                                    given_part,
                                    dp.clone(),
                                    is_english,
                                    locale,
                                ));
                            }
                        }
                        if token == NamePartToken::GivenAndBoth {
                            if let Some(ndp) = pn.non_dropping_particle.as_ref() {
                                parts.push(fmt.plain(" "));
                                parts.push(self.format_with_part(
                                    family_part,
                                    ndp.clone(),
                                    is_english,
                                    locale,
                                ));
                            }
                        }
                        let b = fmt.group(parts, "", None);
                        build.push(
                            fmt.affixed(
                                b,
                                given_part.as_ref().map_or(None, |p| p.affixes.as_ref()),
                            ),
                        );
                    }
                }
                NamePartToken::Family
                | NamePartToken::FamilyDropped
                | NamePartToken::FamilyFull => {
                    let family_part = &self.name_el.name_part_family;
                    let given_part = &self.name_el.name_part_given;
                    let fam = pn.family.as_ref().unwrap();
                    let dp = pn
                        .dropping_particle
                        .as_ref()
                        .filter(|_| token == NamePartToken::FamilyFull);
                    let ndp = pn
                        .non_dropping_particle
                        .as_ref()
                        .filter(|_| token != NamePartToken::Family);
                    let suffix = pn
                        .suffix
                        .as_ref()
                        .filter(|_| token == NamePartToken::FamilyFull);
                    let mut parts = Vec::new();
                    if let Some(dp) = dp {
                        let string = dp.clone();
                        parts.push(self.format_with_part(given_part, string, is_english, locale));
                        if dp_should_append_space(dp) {
                            parts.push(fmt.plain(self.name_part_space));
                        }
                    }
                    // Match citeproc-js (`util_names_render.js:661-706`): apply `family`
                    // `text-case` before `formatting` (e.g. `font-variant="small-caps"`)
                    // independently on non-dropping-particle and family so small-caps
                    // protection does not suppress `text-case` on particles.
                    if let Some(ndp) = ndp {
                        parts.push(self.format_with_part(
                            family_part,
                            ndp.clone(),
                            is_english,
                            locale,
                        ));
                        if dp_should_append_space(ndp) {
                            parts.push(fmt.plain(self.name_part_space));
                        }
                    }
                    parts.push(self.format_with_part(
                        family_part,
                        fam.clone(),
                        is_english,
                        locale,
                    ));
                    if let Some(suffix) = suffix {
                        let mut string = SmartString::new();
                        if pn.comma_suffix {
                            string.push_str(", ");
                        } else {
                            string.push_str(" ");
                        }
                        string.push_str(suffix);
                        parts.push(fmt.text_node(appended(string), None));
                    }
                    let b = fmt.group(parts, "", None);
                    build.push(
                        fmt.affixed(b, family_part.as_ref().map_or(None, |p| p.affixes.as_ref())),
                    );
                }
                NamePartToken::NonDroppingParticle => {
                    let family_part = &self.name_el.name_part_family;
                    build.push(self.format_with_part(
                        family_part,
                        pn.non_dropping_particle.as_ref().unwrap().clone(),
                        is_english,
                        locale,
                    ));
                }
                NamePartToken::DroppingParticle => {
                    let given_part = &self.name_el.name_part_given;
                    build.push(self.format_with_part(
                        given_part,
                        pn.dropping_particle.as_ref().unwrap().clone(),
                        is_english,
                        locale,
                    ));
                }
                NamePartToken::Suffix => {
                    build.push(fmt.plain(&citeproc_io::french_orthography(
                        pn.suffix.as_ref().unwrap(),
                    )));
                }
                NamePartToken::Space => {
                    build.push(fmt.plain(given_family_space));
                }
                NamePartToken::SortSeparator => {
                    build.push(fmt.plain(self.name_el.sort_separator.as_deref().unwrap_or(", ")));
                }
            }
        }

        fmt.affixed(
            fmt.with_format(fmt.seq(build.into_iter()), self.name_el.formatting),
            self.name_el.affixes.as_ref(),
        )
    }

    fn ntb_count_instead(
        &self,
        names_slice: &[DisambNameRatchet<O::Build>],
        position: Position,
        is_sort_key: bool,
        etal_term: Option<&(SmartString, Option<Formatting>)>,
    ) -> Option<Vec<O::Build>> {
        if self.name_el.form == Some(NameForm::Count) {
            let name_tokens = self.name_tokens(position, names_slice, is_sort_key, etal_term, true);
            let count: u32 = name_tokens.iter().fold(0, |acc, name| match name {
                NameToken::Name(_) => acc + 1,
                _ => acc,
            });
            if is_sort_key {
                let b = self.fmt.affixed_text(
                    smart_format!("{:08}", count),
                    None,
                    Some(&crate::sort::natural_sort::num_affixes()),
                );
                return Some(vec![b]);
            } else {
                // This isn't sort-mode, you can render NameForm::Count as text.
                return Some(vec![self.fmt.text_node(smart_format!("{}", count), None)]);
            }
        }
        None
    }

    /// without the <name /> formatting and affixes applied
    pub(crate) fn names_to_builds(
        &'a self,
        names_slice: &[DisambNameRatchet<O::Build>],
        position: Position,
        et_al: &Option<NameEtAl>,
        is_sort_key: bool,
        and_term: Option<&SmartString>,
        etal_term: Option<&(SmartString, Option<Formatting>)>,
    ) -> (impl Iterator<Item = NameTokenBuilt<O::Build>> + 'a, u16) {
        self.names_to_builds_with_symbol(
            names_slice,
            position,
            et_al,
            is_sort_key,
            and_term,
            None,
            etal_term,
        )
    }

    fn names_to_builds_with_symbol(
        &'a self,
        names_slice: &[DisambNameRatchet<O::Build>],
        position: Position,
        _et_al: &Option<NameEtAl>,
        is_sort_key: bool,
        and_term: Option<&SmartString>,
        and_symbol_term: Option<&SmartString>,
        etal_term: Option<&(SmartString, Option<Formatting>)>,
    ) -> (impl Iterator<Item = NameTokenBuilt<O::Build>> + 'a, u16) {
        let fmt = self.fmt.clone();
        let and_form_str = match self.name_el.and {
            Some(NameAnd::Symbol) => and_symbol_term.map(|x| x.as_str()).unwrap_or("&"),
            _ => and_term.map(|x| x.as_str()).unwrap_or("and"),
        };
        let and_romanesque = starts_with_romanesque(and_form_str);
        let name_tokens = self.name_tokens(
            position,
            names_slice,
            is_sort_key,
            etal_term,
            and_romanesque,
        );

        let ntb_len = name_tokens.iter().fold(0, |acc, n| match n {
            NameToken::Name(_ratchet) => acc + 1,
            _ => acc,
        });

        let and_term = and_term.cloned();
        let and_symbol_term = and_symbol_term.cloned();

        let iterator = name_tokens.into_iter().filter_map(move |n| {
            Some(match n {
                NameToken::Name(ratchet) => NameTokenBuilt::Ratchet(ratchet),
                NameToken::Delimiter => {
                    let s = self.name_el.delimiter.as_opt_str().unwrap_or(", ");
                    NameTokenBuilt::Built(fmt.plain(s), citeproc_io::unicode::is_latin_cyrillic(s))
                }
                NameToken::EtAl(text, formatting) => {
                    if is_sort_key {
                        return None;
                    }
                    let romanesque = starts_with_romanesque(&text);
                    let eff_fmt =
                        crate::renderer::strip_non_romanesque_font_style(&text, formatting);
                    NameTokenBuilt::Built(fmt.text_node(appended(text), eff_fmt), romanesque)
                }
                NameToken::Ellipsis => NameTokenBuilt::Built(fmt.plain("…"), true),
                NameToken::Space => NameTokenBuilt::Space,
                NameToken::And => {
                    // If an And token shows up, we already know self.name_el.and is Some.
                    let form = match self.name_el.and {
                        Some(NameAnd::Symbol) => {
                            and_symbol_term.as_ref().map(|x| x.as_ref()).unwrap_or("&")
                        }
                        _ => and_term.as_ref().map(|x| x.as_ref()).unwrap_or("and"),
                    };
                    let mut string: SmartString = form.into();
                    // Match citeproc-js (`node_name.js:55-72`, `load.js:685`): only insert
                    // surrounding spaces around `and` when the term starts with a Romanesque
                    // character (not leading whitespace, punctuation, Hebrew vav, or CJK).
                    let romanesque = starts_with_romanesque(form);
                    if romanesque {
                        string.push(' ');
                    }
                    NameTokenBuilt::Built(fmt.text_node(appended(string), None), romanesque)
                }
            })
        });
        (iterator, ntb_len)
    }
}

use citeproc_unicode::starts_with_romanesque;

/// citeproc-js appends name suffixes, `et-al` and `and` terms through `Queue.append`, which
/// applies the French-orthography spacing (citeproc_commonjs.js:5295).
fn appended(s: SmartString) -> SmartString {
    let replaced = match citeproc_io::french_orthography(&s) {
        std::borrow::Cow::Owned(o) => Some(o),
        std::borrow::Cow::Borrowed(_) => None,
    };
    replaced.map_or(s, |o| SmartString::from(o))
}

#[derive(Debug)]
pub enum NameTokenBuilt<B> {
    Ratchet(usize),
    Built(B, bool /* is_latin_cyrillic */),
    // So we can refuse to insert it after a non-latin-cyrillic name
    Space,
}

impl<B> NameTokenBuilt<B> {
    pub(crate) fn is_latin(&self, ratchets: &[DisambNameRatchet<B>]) -> Option<bool> {
        match self {
            NameTokenBuilt::Built(_, lat_cy) => Some(*lat_cy),
            NameTokenBuilt::Space => None,
            NameTokenBuilt::Ratchet(index) => match &ratchets[*index] {
                DisambNameRatchet::Literal {
                    is_latin_cyrillic, ..
                } => Some(*is_latin_cyrillic),
                DisambNameRatchet::Person(ratchet) => Some(ratchet.data.value.is_latin_cyrillic),
            },
        }
    }
}

use self::ord::{get_display_order, get_sort_order, DisplayOrdering, NamePartToken};

#[cfg(any(kani, test))]
#[path = "kani_name_order.rs"]
mod kani_name_order;

#[allow(dead_code)]
mod ord {
    //! Latin here means latin or cyrillic.
    //! TODO: use the regex crate with \\p{Cyrillic} and \\p{Latin}

    use csl::DemoteNonDroppingParticle as DNDP;

    pub type DisplayOrdering = &'static [NamePartToken];

    #[derive(Clone, Copy, PartialEq, Debug)]
    pub enum NamePartToken {
        Given,
        GivenAndDropping,
        GivenAndBoth,
        Family,
        FamilyFull,
        FamilyDropped,
        NonDroppingParticle,
        DroppingParticle,
        Suffix,
        SortSeparator,
        Space,
    }

    impl NamePartToken {
        pub fn not_delim(self) -> bool {
            match self {
                SortSeparator => false,
                Space => false,
                _ => true,
            }
        }
    }

    pub type SortOrdering = &'static [SortToken];
    pub type SortToken = &'static [NamePartToken];

    use self::NamePartToken::*;

    pub fn get_display_order(
        latin: bool,
        long: bool,
        naso: bool,
        demote: DNDP,
        is_sort_key: bool,
    ) -> DisplayOrdering {
        if is_sort_key {
            // citeproc-js `_renderOnePersonalName` (citeproc_commonjs.js:13807-13828): the
            // non-latin branches, then `sort_key_flag`, all come before (and so ignore)
            // `name-as-sort-order`. `demote` is the effective option (sort-only already mapped
            // to display-and-sort by the caller).
            return match (latin, long, demote) {
                (false, true, _) => SORT_KEY_NON_LATIN_LONG,
                (false, false, _) => SORT_KEY_NON_LATIN_SHORT,
                (true, true, DNDP::Never) => SORT_KEY_LONG_NEVER,
                (true, true, _) => SORT_KEY_LONG_DEMOTED,
                (true, false, DNDP::Never) => LATIN_SHORT,
                (true, false, _) => LATIN_SHORT_NASO_DEMOTED,
            };
        }
        match (latin, long, naso, demote) {
            (false, long, ..) => {
                if long {
                    NON_LATIN_LONG
                } else {
                    NON_LATIN_SHORT
                }
            }
            (true, false, naso, demote) => {
                if naso && demote == DNDP::DisplayAndSort {
                    LATIN_SHORT_NASO_DEMOTED
                } else {
                    LATIN_SHORT
                }
            }
            (true, true, false, _) => LATIN_LONG,
            (true, true, true, demote) => {
                if demote == DNDP::DisplayAndSort {
                    LATIN_LONG_NASO_DEMOTED
                } else {
                    LATIN_LONG_NASO
                }
            }
        }
    }

    pub fn get_sort_order(latin: bool, long: bool, demote: DNDP) -> SortOrdering {
        match (latin, long, demote) {
            (false, long, _) => {
                if long {
                    NON_LATIN_SORT_LONG
                } else {
                    NON_LATIN_SORT_SHORT
                }
            }
            (true, _, demote) => {
                if demote == DNDP::Never {
                    LATIN_SORT_NEVER
                } else {
                    LATIN_SORT
                }
            }
        }
    }

    /// [Jean] [de] [La] [Fontaine] [III]
    static LATIN_LONG: DisplayOrdering = &[Given, Space, FamilyFull];
    /// [La] [Fontaine], [Jean] [de], [III]
    static LATIN_LONG_NASO: DisplayOrdering = &[
        FamilyDropped,
        SortSeparator,
        GivenAndDropping,
        SortSeparator,
        Suffix,
    ];
    /// [Fontaine], [Jean] [de] [La], [III]
    static LATIN_LONG_NASO_DEMOTED: DisplayOrdering =
        &[Family, SortSeparator, GivenAndBoth, SortSeparator, Suffix];
    /// [La] [Fontaine]
    static LATIN_SHORT: DisplayOrdering = &[FamilyDropped];
    /// [Fontaine], [La] (short-form with name-as-sort-order and demote-non-dropping-particle="display-and-sort")
    static LATIN_SHORT_NASO_DEMOTED: DisplayOrdering =
        &[Family, SortSeparator, NonDroppingParticle];
    /// Sort-key orders, from the `sort_key_flag` branch (citeproc_commonjs.js:13817-13828).
    /// demote="never": `join([join([join([ndp, family], nbsp), dp], " "), given], sep)`, then suffix.
    /// [La] [Fontaine] [de], [Jean], [III]
    static SORT_KEY_LONG_NEVER: DisplayOrdering = &[
        FamilyDropped,
        Space,
        DroppingParticle,
        SortSeparator,
        Given,
        SortSeparator,
        Suffix,
    ];
    /// otherwise: family, then `join([given, dp, ndp], " ")`, then suffix.
    /// [Fontaine], [Jean] [de] [La], [III]
    static SORT_KEY_LONG_DEMOTED: DisplayOrdering = &[
        Family,
        SortSeparator,
        Given,
        Space,
        DroppingParticle,
        Space,
        NonDroppingParticle,
        SortSeparator,
        Suffix,
    ];
    /// non-latin (citeproc_commonjs.js:13811): `join([ndp, family, given], "")`
    static SORT_KEY_NON_LATIN_LONG: DisplayOrdering = &[NonDroppingParticle, Family, Given];
    static SORT_KEY_NON_LATIN_SHORT: DisplayOrdering = &[NonDroppingParticle, Family];

    /// [La Fontaine] [de] [Jean] [III]
    static LATIN_SORT_NEVER: SortOrdering = &[
        &[NonDroppingParticle, Family],
        &[DroppingParticle],
        &[Given],
        &[Suffix],
    ];
    /// [Fontaine] [de La] [Jean] [III]
    static LATIN_SORT: SortOrdering = &[
        &[Family],
        &[DroppingParticle, NonDroppingParticle],
        &[Given],
        &[Suffix],
    ];

    /// 毛泽东 [Mao Zedong]
    static NON_LATIN_LONG: DisplayOrdering = &[
        Family, // TODO: how do we determine if spaces are required?
        Given,
    ];
    /// 毛 [Mao]
    static NON_LATIN_SHORT: DisplayOrdering = &[Family];
    /// 毛泽东 [Mao Zedong]
    static NON_LATIN_SORT_LONG: SortOrdering = &[&[Family], &[Given]];
    /// 毛 [Mao]
    static NON_LATIN_SORT_SHORT: SortOrdering = &[&[Family]];
}

/// we usually want to append a space to a non-dropping particle
///
/// "von" + "Crumb" = "von Crumb"
///
/// but not always; not when we have an apostrophe:
///
/// "d'" + "Angelo" = "d'Angelo"
///
/// see io/src/names.rs split_nondrop_family for the protocol for forcing the ndp to have a space
/// (input { family: "d' Lastname" } and the space will be preserved).
///
fn dp_should_append_space(s: &str) -> bool {
    !s.chars().rev().nth(0).map_or(true, |last| {
        matches!(last, '\u{2019}' | '\u{2018}' | '-' | '\'')
    })
}

/// The space citeproc-js puts between a dropping particle, a non-dropping particle and the
/// family name (and, see `render_person_name_with_locale`, between initials and the family
/// name): U+00A0 when the engine's default locale is French, Russian or Czech, else U+0020
/// (`CSL.NameOutput.prototype._renderOnePersonalName`, citeproc_commonjs.js:13802-13807).
/// citeproc-js reads `state.opt["default-locale"][0].slice(0, 2)`: the forced locale, else the
/// style's `default-locale`, else the requested locale (`CSL.Engine`, :3844-3869), which is
/// `LocaleDatabase::default_lang`. The item's `language` does not count.
pub(crate) fn name_part_space(default_lang: &csl::Lang) -> &'static str {
    let tag = default_lang.to_string();
    if matches!(tag.get(..2), Some("fr") | Some("ru") | Some("cs")) {
        "\u{a0}"
    } else {
        " "
    }
}

#[cfg(test)]
mod phase3_names_tests {
    use crate::prelude::*;
    use crate::test::MockProcessor;
    use citeproc_db::{ClusterId, ClusterNumber};
    use citeproc_io::{Cite, Name, PersonName, Reference};
    use csl::{CslType, NameVariable};
    use std::sync::Arc;

    fn person(family: &str, given: &str) -> Name {
        Name::Person(PersonName {
            family: Some(family.into()),
            given: Some(given.into()),
            is_latin_cyrillic: true,
            ..Default::default()
        })
    }

    fn literal_name(lit: &str) -> Name {
        Name::Person(PersonName {
            family: Some(lit.into()),
            is_latin_cyrillic: true,
            is_literal: true,
            ..Default::default()
        })
    }

    #[test]
    fn ama_label_without_name_child_renders_after_names() {
        let mut db = MockProcessor::new();
        let mut book = Reference::empty("book1".into(), CslType::Book);
        book.name.insert(
            NameVariable::Editor,
            vec![person("Feldman", "Ruth"), person("Osei", "Daniel")],
        );
        let mut chap = Reference::empty("chap1".into(), CslType::Chapter);
        chap.name
            .insert(NameVariable::Author, vec![person("Patel", "Nisha")]);
        chap.name
            .insert(NameVariable::Editor, vec![person("Carrow", "Tom")]);
        db.insert_references(vec![book, chap]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0"
                   name-as-sort-order="all" sort-separator=" " initialize-with="">
              <citation>
                <layout delimiter="; ">
                  <names variable="author">
                    <label form="short" prefix=", "/>
                    <substitute>
                      <names variable="editor"/>
                    </substitute>
                  </names>
                  <names variable="editor" prefix=" | In: ">
                    <label form="short" prefix=", "/>
                  </names>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("book1"), Cite::basic("chap1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        let out = db.built_cluster(ClusterId::new(1));
        assert_eq!(
            out.as_str(),
            "Feldman R, Osei D, eds.; Patel N | In: Carrow T, ed."
        );
    }

    #[test]
    fn ieee_substitute_explicit_names_does_not_inherit_outer_label() {
        let mut db = MockProcessor::new();
        let mut film = Reference::empty("film1".into(), CslType::MotionPicture);
        film.name
            .insert(NameVariable::Director, vec![person("Kovac", "Ana")]);
        db.insert_references(vec![film]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <macro name="director">
                <names variable="director">
                  <name and="text" initialize-with=". "/>
                  <et-al font-style="italic"/>
                </names>
              </macro>
              <citation>
                <layout>
                  <names variable="author">
                    <name and="text" initialize-with=". "/>
                    <label form="short" prefix=", " text-case="capitalize-first"/>
                    <substitute>
                      <names variable="editor"/>
                      <text macro="director"/>
                    </substitute>
                  </names>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("film1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        let out = db.built_cluster(ClusterId::new(1));
        assert_eq!(out.as_str(), "A. Kovac");
    }

    fn substitute_scope_fixture(style_body: &str, refs: Vec<Reference>, ids: &[&str]) -> String {
        let mut db = MockProcessor::new();
        db.insert_references(refs);
        db.set_style_text(&format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              {}
            </style>"#,
            style_body
        ));
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            ids.iter().map(|id| Cite::basic(*id)).collect(),
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        db.built_cluster(ClusterId::new(1)).as_str().to_owned()
    }

    /// citeproc-js `CSL.Node["name-part"]` stores `state.build.family`, which a `<names>`
    /// nested in the `<substitute>` (here through a macro) picks up when it has no `<name-part>`
    /// of its own, while its `font-weight` and affixes stay its own: the outer `<names>` is
    /// not the `this.names` token any more (`CSL.NameOutput.prototype.init`).
    /// Pinned to the `ankara-universitesi-sosyal-bilimler-enstitusu-hukuk-fakultesi` and
    /// `zeitschrift-fur-die-geschichte-des-oberrheins` jobs: citeproc-js renders
    /// `FELDMAN Ruth, OSEİ Daniel, (ed.)` unbold and `<span smallcaps>Feldman</span>, Ruth`.
    #[test]
    fn substituted_macro_names_inherit_name_parts_but_not_outer_formatting() {
        let mut book = Reference::empty("book1".into(), CslType::Book);
        book.name.insert(
            NameVariable::Editor,
            vec![person("Feldman", "Ruth"), person("Osei", "Daniel")],
        );
        let out = substitute_scope_fixture(
            r#"<macro name="editor">
                 <names variable="editor">
                   <name name-as-sort-order="all" sort-separator=" "/>
                   <label form="short" prefix=", (" suffix=")"/>
                 </names>
               </macro>
               <citation>
                 <layout>
                   <names variable="author" font-weight="bold">
                     <name name-as-sort-order="all" sort-separator=", ">
                       <name-part name="family" text-case="uppercase"/>
                     </name>
                     <substitute>
                       <text macro="editor"/>
                     </substitute>
                   </names>
                 </layout>
               </citation>"#,
            vec![book],
            &["book1"],
        );
        assert_eq!(out, "FELDMAN Ruth, OSEI Daniel, (eds.)");
    }

    /// citeproc-js `CSL.NameOutput.prototype.reinit` only swaps the variables for a childless
    /// `<names variable="..."/>` written directly in `<substitute>`: the attributes written on
    /// it (`suffix`, `font-style`, `prefix`) are never read, and the outer `<label>` is used.
    /// Pinned to the `raffles-bulletin-of-zoology`, `spiritual-care`, `r-and-d-management` and
    /// `griffith-college-harvard` jobs: citeproc-js renders `Feldman R & Osei D (eds)` where
    /// the substitute asks for `suffix="(ed)"`.
    #[test]
    fn childless_substitute_names_ignore_their_own_formatting_and_affixes() {
        let mut book = Reference::empty("book1".into(), CslType::Book);
        book.name.insert(
            NameVariable::Editor,
            vec![person("Feldman", "Ruth"), person("Osei", "Daniel")],
        );
        let out = substitute_scope_fixture(
            r#"<citation>
                 <layout>
                   <names variable="author">
                     <name name-as-sort-order="all" sort-separator=" " initialize-with=""/>
                     <label form="short" prefix=" (" suffix=")"/>
                     <substitute>
                       <names variable="editor" prefix="[" suffix="(ed)" font-style="italic"/>
                     </substitute>
                   </names>
                 </layout>
               </citation>"#,
            vec![book],
            &["book1"],
        );
        assert_eq!(out, "Feldman R, Osei D (eds.)");
    }

    /// citeproc-js guards every leaf of a `<choose>` branch inside `<substitute>` with
    /// `can_substitute` (`CSL.Util.substituteStart`, `substitute_level` 1), so the
    /// `<text macro="anon"/>` after a director that rendered is skipped. Pinned to the
    /// `arts-university-bournemouth`, `the-open-university-harvard` and `alkoholizmus` jobs:
    /// citeproc-js renders `(Kovac, 2009)` where citeproc-rs rendered `(KovacAnon, 2009)`.
    #[test]
    fn choose_leaves_in_substitute_stop_after_the_first_that_renders() {
        let mut film = Reference::empty("film1".into(), CslType::MotionPicture);
        film.name
            .insert(NameVariable::Director, vec![person("Kovac", "Ana")]);
        let untitled = Reference::empty("untitled1".into(), CslType::Book);
        let out = substitute_scope_fixture(
            r#"<macro name="anon">
                 <text term="anonymous" form="short" text-case="capitalize-first" strip-periods="true"/>
               </macro>
               <citation>
                 <layout delimiter="; ">
                   <names variable="author">
                     <name form="short"/>
                     <substitute>
                       <choose>
                         <if type="webpage">
                           <text variable="title"/>
                         </if>
                         <else>
                           <names variable="editor"/>
                           <names variable="director"/>
                           <text macro="anon"/>
                         </else>
                       </choose>
                     </substitute>
                   </names>
                 </layout>
               </citation>"#,
            vec![film, untitled],
            &["film1", "untitled1"],
        );
        assert_eq!(out, "Kovac; Anon");
    }

    /// citeproc-js joins the non-dropping particle and the family name with U+00A0 when the
    /// first `default-locale` is French, Russian or Czech (`nbspace`,
    /// citeproc_commonjs.js:13802-13822). Pinned to the `universite-de-sherbrooke-histoire`,
    /// `l-homme`, `zilsel` and `presses-universitaires-de-rennes` jobs: citeproc-js renders
    /// `van der\u{a0}Berg` and `de la\u{a0}Cruz`.
    #[test]
    fn particle_and_family_are_joined_with_nbsp_for_fr_ru_cs_default_locale() {
        use super::{name_part_space, OneNameVar};
        use csl::{DemoteNonDroppingParticle, Lang};

        for (lang, nbsp) in [
            ("fr-FR", true),
            ("ru-RU", true),
            ("cs-CZ", true),
            ("en-US", false),
            ("de-DE", false),
        ] {
            let expected = if nbsp { "\u{a0}" } else { " " };
            assert_eq!(name_part_space(&lang.parse::<Lang>().unwrap()), expected);
        }

        let pn = PersonName {
            family: Some("Berg".into()),
            given: Some("Jan".into()),
            non_dropping_particle: Some("van der".into()),
            is_latin_cyrillic: true,
            ..Default::default()
        };
        let fmt = Markup::html();
        let name_el = csl::Name::root_default();
        for (name_part_space, expected) in [("\u{a0}", "Jan van der\u{a0}Berg"), (" ", "Jan van der Berg")]
        {
            let runner = OneNameVar {
                name_el: &name_el,
                bump_name_count: 0,
                demote_non_dropping_particle: DemoteNonDroppingParticle::DisplayAndSort,
                initialize_with_hyphen: true,
                style_tracks_position: false,
                name_part_space,
                strip_periods: false,
                fmt: &fmt,
            };
            let built = runner.render_person_name(&pn, false);
            assert_eq!(fmt.output(built, false), expected);
        }
    }

    #[test]
    fn delimiter_precedes_last_after_inverted_name_skips_literal_names() {
        let mut db = MockProcessor::new();
        let mut r1 = Reference::empty("r1".into(), CslType::Report);
        r1.name.insert(
            NameVariable::Author,
            vec![
                literal_name("Australian Government Productivity Commission"),
                literal_name("New Zealand Productivity Commission"),
            ],
        );
        let mut r2 = Reference::empty("r2".into(), CslType::Chapter);
        r2.name.insert(
            NameVariable::Author,
            vec![
                person("Weinstock", "R."),
                person("Leong", "G. B."),
                person("Silva", "J. A."),
            ],
        );
        db.insert_references(vec![r1, r2]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout delimiter=" ; ">
                  <names variable="author">
                    <name name-as-sort-order="all" and="symbol" sort-separator=", "
                          initialize-with=". " delimiter=", "
                          delimiter-precedes-last="after-inverted-name"/>
                  </names>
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
            "Australian Government Productivity Commission &#38; New Zealand Productivity Commission ; Weinstock, R., Leong, G. B., &#38; Silva, J. A."
        );
    }

    #[test]
    fn substitute_only_once_when_term_is_empty() {
        let mut db = MockProcessor::new();
        let r1 = Reference::empty("ITEM-1".into(), CslType::Book);
        db.insert_references(vec![r1]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
              <locale>
                <terms>
                  <term name="author">Author Term Value</term>
                  <term name="editor"></term>
                </terms>
              </locale>
              <citation>
                <layout>
                  <group delimiter=" ">
                    <group><text value="Content:"/></group>
                    <names variable="translator">
                      <substitute>
                        <text term="editor"/>
                        <text term="author"/>
                      </substitute>
                    </names>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::Note(citeproc_db::IntraNote::Single(1)),
            vec![Cite::basic("ITEM-1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        let out = db.built_cluster(ClusterId::new(1));
        assert_eq!(out.as_str(), "Content:");
    }

    #[test]
    fn short_form_demote_non_dropping_particle_only_when_inverted() {
        let make_refs = || {
            let mut r1 = Reference::empty("r1".into(), CslType::ArticleJournal);
            r1.name.insert(
                NameVariable::Author,
                vec![Name::Person(PersonName {
                    family: Some("Berg".into()),
                    given: Some("Jan".into()),
                    non_dropping_particle: Some("van der".into()),
                    is_latin_cyrillic: true,
                    ..Default::default()
                })],
            );
            let mut r2 = Reference::empty("r2".into(), CslType::Book);
            r2.name.insert(
                NameVariable::Author,
                vec![Name::Person(PersonName {
                    family: Some("Alembert".into()),
                    given: Some("Jean".into()),
                    non_dropping_particle: Some("d’".into()),
                    is_latin_cyrillic: true,
                    ..Default::default()
                })],
            );
            vec![r1, r2]
        };

        // form="short" + name-as-sort-order="all" + demote="display-and-sort" => demoted
        let mut db = MockProcessor::new();
        db.insert_references(make_refs());
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0"
                   demote-non-dropping-particle="display-and-sort">
              <citation>
                <layout delimiter="; ">
                  <names variable="author">
                    <name form="short" name-as-sort-order="all"/>
                  </names>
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
            "Berg, van der; Alembert, d’"
        );

        // form="short" WITHOUT name-as-sort-order + demote="display-and-sort" => NOT demoted
        let mut db2 = MockProcessor::new();
        db2.insert_references(make_refs());
        db2.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0"
                   demote-non-dropping-particle="display-and-sort">
              <citation>
                <layout delimiter="; ">
                  <names variable="author">
                    <name form="short"/>
                  </names>
                </layout>
              </citation>
            </style>"#,
        );
        db2.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("r1"), Cite::basic("r2")],
        )]);
        db2.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db2.built_cluster(ClusterId::new(1)).as_str(),
            "van der Berg; d’Alembert"
        );

        // form="short" + name-as-sort-order="all" + demote="never" => NOT demoted
        let mut db3 = MockProcessor::new();
        db3.insert_references(make_refs());
        db3.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0"
                   demote-non-dropping-particle="never">
              <citation>
                <layout delimiter="; ">
                  <names variable="author">
                    <name form="short" name-as-sort-order="all"/>
                  </names>
                </layout>
              </citation>
            </style>"#,
        );
        db3.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("r1"), Cite::basic("r2")],
        )]);
        db3.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db3.built_cluster(ClusterId::new(1)).as_str(),
            "van der Berg; d’Alembert"
        );
    }

    /// citeproc-js joins particles and the family name with U+00A0 when the default locale is
    /// French, Russian or Czech, and joins initials to the family name with it when
    /// `initialize-with` holds U+00A0 (`_renderOnePersonalName`, citeproc_commonjs.js:13802-13927).
    /// Expected strings are citeproc-js 1.4.63 output for these items in fr-FR styles:
    /// bibliotheque-d-archeologie-mediterraneenne-et-africaine-biama (`initialize-with=".&#160;"`:
    /// "J.\u{a0}van der\u{a0}Berg", "H.\u{a0}de la\u{a0}Rochefoucauld", "W.\u{a0}L.\u{a0}Tan",
    /// "J.\u{a0}d’Alembert"), archeosciences (`name-as-sort-order="all"`:
    /// "van der\u{a0}Berg, J."), iso690-author-date-fr (`form="short"`: "van der\u{a0}Berg").
    #[test]
    fn french_default_locale_joins_name_parts_with_nbsp() {
        let ndp_person = |family: &str, given: &str, ndp: &str| {
            Name::Person(PersonName {
                family: Some(family.into()),
                given: Some(given.into()),
                non_dropping_particle: Some(ndp.into()),
                is_latin_cyrillic: true,
                ..Default::default()
            })
        };
        let make_refs = || {
            let mut r1 = Reference::empty("r1".into(), CslType::ArticleJournal);
            r1.name.insert(
                NameVariable::Author,
                vec![ndp_person("Berg", "Jan", "van der")],
            );
            let mut r2 = Reference::empty("r2".into(), CslType::ArticleJournal);
            r2.name.insert(
                NameVariable::Author,
                vec![Name::Person(PersonName {
                    family: Some("Rochefoucauld".into()),
                    given: Some("Henri".into()),
                    dropping_particle: Some("de la".into()),
                    is_latin_cyrillic: true,
                    ..Default::default()
                })],
            );
            let mut r3 = Reference::empty("r3".into(), CslType::ArticleJournal);
            r3.name
                .insert(NameVariable::Author, vec![person("Tan", "Wei Ling")]);
            let mut r4 = Reference::empty("r4".into(), CslType::Book);
            r4.name.insert(
                NameVariable::Author,
                vec![ndp_person("Alembert", "Jean", "d’")],
            );
            vec![r1, r2, r3, r4]
        };
        let render = |default_locale: &str, name_el: &str| {
            let mut db = MockProcessor::new();
            db.insert_references(make_refs());
            db.set_style_text(&format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
                <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0"{}>
                  <citation>
                    <layout delimiter="; ">
                      <names variable="author">{}</names>
                    </layout>
                  </citation>
                </style>"#,
                default_locale, name_el
            ));
            db.init_clusters(vec![(
                ClusterId::new(1),
                ClusterNumber::InText(1),
                vec![
                    Cite::basic("r1"),
                    Cite::basic("r2"),
                    Cite::basic("r3"),
                    Cite::basic("r4"),
                ],
            )]);
            db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
            db.built_cluster(ClusterId::new(1)).as_str().to_owned()
        };
        let fr = r#" default-locale="fr-FR""#;
        assert_eq!(
            render(fr, r#"<name initialize-with=".&#160;"/>"#),
            "J.\u{a0}van der\u{a0}Berg; H.\u{a0}de la\u{a0}Rochefoucauld; W.\u{a0}L.\u{a0}Tan; J.\u{a0}d’Alembert"
        );
        // archeosciences sets `demote-non-dropping-particle="never"`.
        assert_eq!(
            render(
                r#" default-locale="fr-FR" demote-non-dropping-particle="never""#,
                r#"<name initialize-with=". " name-as-sort-order="all"/>"#
            ),
            "van der\u{a0}Berg, J.; Rochefoucauld, H. de la; Tan, W. L.; d’Alembert, J."
        );
        assert_eq!(
            render(fr, r#"<name form="short"/>"#),
            "van der\u{a0}Berg; Rochefoucauld; Tan; d’Alembert"
        );
        // Any other default locale keeps U+0020 in both places.
        assert_eq!(
            render("", r#"<name initialize-with=".&#160;"/>"#),
            "J. van der Berg; H. de la Rochefoucauld; W.\u{a0}L. Tan; J. d’Alembert"
        );
    }

    /// A `sort-separator` ending in two spaces prints with one (the `Queue.adjust` pass). Expected
    /// strings are citeproc-js 1.4.63 output: acta-orthopaedica-belgica (`initialize-with=""
    /// sort-separator="  "`): "Abbott A, Bello T"; alkoholizmus-a-drogove-zavislosti
    /// (`delimiter=" &#8211; " initialize-with=". " sort-separator=",  "`): "Abbott, A. – Bello, T.".
    #[test]
    fn sort_separator_ending_in_two_spaces_prints_one() {
        let render = |name_el: &str| {
            let mut db = MockProcessor::new();
            let mut r1 = Reference::empty("r1".into(), CslType::ArticleJournal);
            r1.name.insert(
                NameVariable::Author,
                vec![person("Abbott", "Amara"), person("Bello", "Tunde")],
            );
            db.insert_references(vec![r1]);
            db.set_style_text(&format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
                <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
                  <citation>
                    <layout>
                      <names variable="author">{}</names>
                    </layout>
                  </citation>
                </style>"#,
                name_el
            ));
            db.init_clusters(vec![(
                ClusterId::new(1),
                ClusterNumber::InText(1),
                vec![Cite::basic("r1")],
            )]);
            db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
            db.built_cluster(ClusterId::new(1)).as_str().to_owned()
        };
        assert_eq!(
            render(
                r#"<name delimiter-precedes-last="always" initialize-with="" name-as-sort-order="all" sort-separator="  "/>"#
            ),
            "Abbott A, Bello T"
        );
        assert_eq!(
            render(
                r#"<name delimiter=" &#8211; " initialize-with=". " name-as-sort-order="all" sort-separator=",  "/>"#
            ),
            "Abbott, A. – Bello, T."
        );
    }

    #[test]
    fn in_text_markup_initialize_and_normalize_end_to_end() {
        let mut db = MockProcessor::new();
        let mut r1 = Reference::empty("ITEM-1".into(), CslType::Book);
        r1.name.insert(
            NameVariable::Author,
            vec![person("<b>Doe</b>", "<b>John</b> Quiggly")],
        );
        let mut r2 = Reference::empty("ITEM-2".into(), CslType::Book);
        r2.name.insert(
            NameVariable::Author,
            vec![person("<b>Doe</b>", "<b>John</b>-Quiggly")],
        );
        let mut r3 = Reference::empty("ITEM-3".into(), CslType::Book);
        r3.name.insert(
            NameVariable::Author,
            vec![person("<b>Doe</b>", "<b>J</b> Q")],
        );
        let mut r4 = Reference::empty("ITEM-4".into(), CslType::Book);
        r4.name.insert(
            NameVariable::Author,
            vec![person("<b>Doe</b>", "<b>J</b>-Q")],
        );
        db.insert_references(vec![r1, r2, r3, r4]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout delimiter=" | ">
                  <names variable="author">
                    <name name-as-sort-order="all" and="symbol" sort-separator=", "
                          initialize-with=". " delimiter=", " delimiter-precedes-last="always"/>
                  </names>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![
                Cite::basic("ITEM-1"),
                Cite::basic("ITEM-2"),
                Cite::basic("ITEM-3"),
                Cite::basic("ITEM-4"),
            ],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "<b>Doe</b>, <b>J.</b> Q. | <b>Doe</b>, <b>J.</b>-Q. | <b>Doe</b>, <b>J.</b> Q. | <b>Doe</b>, <b>J.</b>-Q."
        );
    }

    #[test]
    fn outer_names_formatting_affixes_display_on_substitute_and_count() {
        let mut db = MockProcessor::new();
        let mut r_title = Reference::empty("r_title".into(), CslType::Book);
        r_title
            .ordinary
            .insert(csl::Variable::Title, "Shared Title".into());
        let mut r_title2 = Reference::empty("r_title2".into(), CslType::Book);
        r_title2
            .ordinary
            .insert(csl::Variable::Title, "Shared Title".into());
        let mut r_editor = Reference::empty("r_editor".into(), CslType::Book);
        r_editor
            .name
            .insert(NameVariable::Editor, vec![person("Smith", "Jane")]);
        let mut r_authors = Reference::empty("r_authors".into(), CslType::Book);
        r_authors.name.insert(
            NameVariable::Author,
            vec![person("Alpha", "A."), person("Beta", "B.")],
        );

        db.insert_references(vec![r_title, r_title2, r_editor, r_authors]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout delimiter=" | ">
                  <names variable="author" prefix="(" suffix=")" font-weight="bold">
                    <name form="short"/>
                    <substitute>
                      <names variable="editor"/>
                      <text variable="title"/>
                    </substitute>
                  </names>
                  <names variable="author" prefix=" [" suffix="]" font-style="italic">
                    <name form="count"/>
                  </names>
                </layout>
              </citation>
              <bibliography subsequent-author-substitute="---">
                <layout>
                  <names variable="author" prefix="(" suffix=")" display="block">
                    <name form="short"/>
                    <substitute>
                      <names variable="editor"/>
                      <text variable="title"/>
                    </substitute>
                  </names>
                </layout>
              </bibliography>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![
                Cite::basic("r_title"),
                Cite::basic("r_title2"),
                Cite::basic("r_editor"),
                Cite::basic("r_authors"),
            ],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));

        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "Shared Title | Shared Title | (<b>Smith</b>) | (<b>Alpha, Beta</b>)2"
        );

        let bib = db.get_bibliography_map();
        let vals: Vec<&str> = ["r_title", "r_title2", "r_editor", "r_authors"]
            .iter()
            .map(|id| bib.get(&csl::Atom::from(*id)).unwrap().as_str())
            .collect();
        assert_eq!(
            vals,
            vec![
                "\n\n    <div class=\"csl-block\">Shared Title</div>\n",
                "\n\n    <div class=\"csl-block\">---</div>\n",
                "\n\n    <div class=\"csl-block\">(Smith)</div>\n",
                "\n\n    <div class=\"csl-block\">(Alpha, Beta)</div>\n",
            ]
        );
    }

    #[test]
    fn sort_key_variable_names_truncation_and_inherited_options() {
        let mut db = MockProcessor::new();
        // Three authors: Doe, Zebra, Alpha (year 2001)
        let mut r1 = Reference::empty("r1".into(), CslType::Book);
        r1.name.insert(
            NameVariable::Author,
            vec![
                person("Doe", "John"),
                person("Zebra", "Zoe"),
                person("Alpha", "Amy"),
            ],
        );
        r1.date.insert(
            csl::DateVariable::Issued,
            citeproc_io::DateOrRange::Single(citeproc_io::Date::new(2001, 0, 0)),
        );
        // Three authors: Doe, Adams, Omega (year 2002)
        let mut r2 = Reference::empty("r2".into(), CslType::Book);
        r2.name.insert(
            NameVariable::Author,
            vec![
                person("Doe", "John"),
                person("Adams", "Al"),
                person("Omega", "Ollie"),
            ],
        );
        r2.date.insert(
            csl::DateVariable::Issued,
            citeproc_io::DateOrRange::Single(citeproc_io::Date::new(2002, 0, 0)),
        );

        db.insert_references(vec![r1.clone(), r2.clone()]);
        // names-min="3" names-use-first="1" truncates both to "Doe John", so tie breaks by year (2001 before 2002)!
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation><layout><text variable="title"/></layout></citation>
              <bibliography>
                <sort>
                  <key variable="author" names-min="3" names-use-first="1"/>
                  <key variable="issued"/>
                </sort>
                <layout>
                  <date variable="issued"><date-part name="year"/></date>
                </layout>
              </bibliography>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("r2"), Cite::basic("r1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        let bib = db.get_bibliography_map();
        let sorted = db.sorted_refs();
        let years: Vec<&str> = sorted
            .0
            .iter()
            .map(|id| bib.get(id).unwrap().as_str())
            .collect();
        assert_eq!(years, vec!["2001", "2002"]);

        // Now test names-use-last="true": r1 has (Doe, Alpha), r2 has (Doe, Omega) -> r1 sorts before r2 even with descending year!
        let mut db2 = MockProcessor::new();
        db2.insert_references(vec![r1, r2]);
        db2.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation><layout><text variable="title"/></layout></citation>
              <bibliography et-al-min="3" et-al-use-first="1" et-al-use-last="true">
                <sort>
                  <key variable="author"/>
                  <key variable="issued" sort="descending"/>
                </sort>
                <layout>
                  <date variable="issued"><date-part name="year"/></date>
                </layout>
              </bibliography>
            </style>"#,
        );
        db2.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("r2"), Cite::basic("r1")],
        )]);
        db2.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        let bib2 = db2.get_bibliography_map();
        let sorted2 = db2.sorted_refs();
        let years2: Vec<&str> = sorted2
            .0
            .iter()
            .map(|id| bib2.get(id).unwrap().as_str())
            .collect();
        assert_eq!(years2, vec!["2001", "2002"]);
    }

    #[test]
    fn name_part_text_case_locale_dedup_and_symbol_and_use_last_delimiter() {
        let mut db = MockProcessor::new();
        let mut r1 = Reference::empty("r1".into(), CslType::Book);
        r1.name.insert(
            NameVariable::Author,
            vec![
                Name::Person(PersonName {
                    family: Some("berg".into()),
                    non_dropping_particle: Some("van der".into()),
                    given: Some("jan".into()),
                    is_latin_cyrillic: true,
                    ..Default::default()
                }),
                person("Smith", "Alice"),
            ],
        );
        let mut r2 = Reference::empty("r2".into(), CslType::Book);
        r2.name.insert(
            NameVariable::Author,
            vec![
                person("One", "A."),
                person("Two", "B."),
                person("Three", "C."),
            ],
        );

        db.insert_references(vec![r1, r2]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0"
                   demote-non-dropping-particle="display-and-sort">
              <citation>
                <layout delimiter=" | ">
                  <names variable="author">
                    <name form="short" name-as-sort-order="all" and="symbol"
                          delimiter-precedes-last="after-inverted-name"
                          et-al-min="3" et-al-use-first="1" et-al-use-last="true">
                      <name-part name="family" text-case="capitalize-first"/>
                    </name>
                  </names>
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
        // r1: `Berg, van der` is inverted, so `, ` precedes `&` (`_getAfterInvertedName`).
        // r2: every name of `name-as-sort-order="all"` is inverted for citeproc-js
        // (`blob.isInverted`, citeproc_commonjs.js:13888), `One` too although it is short:
        // `One, … Three` (citeproc-js 1.4.63 output).
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "Berg, Van der, &#38; Smith | One, … Three"
        );
    }

    #[test]
    fn et_al_use_last_keeps_at_most_et_al_min_minus_two_names() {
        // citeproc-js `_imposeNameConstraints` (citeproc_commonjs.js:13051-13053): with
        // `et-al-use-last`, `et-al-min="6" et-al-use-first="5"` keeps 4 names (not 5) before the
        // ellipsis. Expected string follows the citeproc-js 1.4.63 output of the
        // avocetta-journal-of-ornithology bibliography (`Abbott A., Bello T., Castro E.,
        // Dimitrov I., … Young H.`).
        let mut db = MockProcessor::new();
        let mut r1 = Reference::empty("r1".into(), CslType::Book);
        r1.name.insert(
            NameVariable::Author,
            vec![
                person("One", "A."),
                person("Two", "B."),
                person("Three", "C."),
                person("Four", "D."),
                person("Five", "E."),
                person("Six", "F."),
                person("Seven", "G."),
            ],
        );
        let mut r2 = Reference::empty("r2".into(), CslType::Book);
        r2.name.insert(
            NameVariable::Author,
            vec![
                person("One", "A."),
                person("Two", "B."),
                person("Three", "C."),
                person("Four", "D."),
                person("Five", "E."),
            ],
        );
        db.insert_references(vec![r1, r2]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout delimiter=" | ">
                  <names variable="author">
                    <name form="short" et-al-min="6" et-al-use-first="5" et-al-use-last="true"/>
                  </names>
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
        // r1 has 7 names (>= 6): 4 names, ellipsis, last. r2 has 5 names (< 6): all names.
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "One, Two, Three, Four, … Seven | One, Two, Three, Four, Five"
        );
    }

    /// citeproc-js `getEtAlConfig` (citeproc_commonjs.js:13229-13266): once `item.position` is
    /// set (`CSL.POSITION` update mode: a style with `@position`), `et-al-use-last` is not read
    /// for non-first cites, so they print `et al.` after the first `et-al-use-first` names.
    /// A style without `@position` never gets `item.position`, so `et-al-use-last` applies to
    /// every cite. Expected strings are citeproc-js 1.4.63 output.
    #[test]
    fn et_al_use_last_is_ignored_for_subsequent_cites_only_in_position_tracking_styles() {
        use citeproc_db::IntraNote;
        fn render(layout: &str) -> (String, String) {
            let mut db = MockProcessor::new();
            let mut r1 = Reference::empty("r1".into(), CslType::Book);
            r1.name.insert(
                NameVariable::Author,
                ["One", "Two", "Three", "Four", "Five", "Six", "Seven"]
                    .iter()
                    .map(|f| person(f, "A."))
                    .collect(),
            );
            db.insert_references(vec![r1]);
            db.set_style_text(&format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
                <style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
                  <citation et-al-min="6" et-al-use-first="5" et-al-use-last="true">
                    <layout>{layout}</layout>
                  </citation>
                </style>"#
            ));
            db.init_clusters(vec![
                (
                    ClusterId::new(1),
                    ClusterNumber::Note(IntraNote::Single(1)),
                    vec![Cite::basic("r1")],
                ),
                (
                    ClusterId::new(2),
                    ClusterNumber::Note(IntraNote::Single(2)),
                    vec![Cite::basic("r1")],
                ),
            ]);
            db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1), ClusterId::new(2)]));
            (
                db.built_cluster(ClusterId::new(1)).to_string(),
                db.built_cluster(ClusterId::new(2)).to_string(),
            )
        }
        let names = r#"<names variable="author"><name form="short"/></names>"#;
        assert_eq!(
            render(&format!(
                r#"<choose><if position="first">{names}</if><else>{names}<text value="(sub)" prefix=" "/></else></choose>"#
            )),
            (
                "One, Two, Three, Four, … Seven".to_string(),
                "One, Two, Three, Four, Five, et al. (sub)".to_string()
            )
        );
        assert_eq!(
            render(names),
            (
                "One, Two, Three, Four, … Seven".to_string(),
                "One, Two, Three, Four, … Seven".to_string()
            )
        );
    }

    #[test]
    fn phase8_anonymous_substitute_macro_and_non_romanesque_and_and_small_caps_particles() {
        use csl::Variable;
        let mut db = MockProcessor::new();
        let mut r_anon = Reference::empty("r_anon".into(), CslType::LegalCase);
        r_anon.ordinary.insert(Variable::Title, "Smith v Jones".into());
        r_anon.date.insert(
            csl::DateVariable::Issued,
            citeproc_io::DateOrRange::Single(citeproc_io::Date::new(2001, 0, 0)),
        );

        let mut r_part = Reference::empty("r_part".into(), CslType::Book);
        r_part.name.insert(
            NameVariable::Author,
            vec![
                Name::Person(PersonName {
                    family: Some("Alembert".into()),
                    non_dropping_particle: Some("d'".into()),
                    given: Some("Jean".into()),
                    is_latin_cyrillic: true,
                    ..Default::default()
                }),
                Name::Person(PersonName {
                    family: Some("Berg".into()),
                    non_dropping_particle: Some("van der".into()),
                    given: Some("Jan".into()),
                    is_latin_cyrillic: true,
                    ..Default::default()
                }),
            ],
        );
        r_part.ordinary.insert(Variable::Title, "Work".into());

        db.insert_references(vec![r_anon, r_part]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0"
                   demote-non-dropping-particle="never">
              <locale>
                <terms>
                  <term name="and"> و</term>
                </terms>
              </locale>
              <macro name="author-direct-anon">
                <names variable="author">
                  <name form="short" and="text">
                    <name-part name="family" font-variant="small-caps" text-case="capitalize-first"/>
                  </name>
                  <substitute>
                    <names variable="editor"/>
                    <text term="anonymous"/>
                  </substitute>
                </names>
              </macro>
              <macro name="anon">
                <text term="anonymous" text-case="capitalize-first"/>
              </macro>
              <macro name="author-macro-anon">
                <names variable="author">
                  <name form="short"/>
                  <substitute>
                    <text macro="anon"/>
                  </substitute>
                </names>
              </macro>
              <citation>
                <layout delimiter=" | ">
                  <group delimiter=", ">
                    <text macro="author-direct-anon"/>
                    <date variable="issued"><date-part name="year"/></date>
                  </group>
                  <text macro="author-macro-anon" prefix=" / "/>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("r_anon"), Cite::basic("r_part")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        // r_anon: direct `<text term="anonymous"/>` inside `<substitute>` inside macro is suppressed -> `2001`,
        // while `<text macro="anon"/>` promotes Plain -> Important -> `Anonymous`.
        // r_part: small-caps + capitalize-first capitalizes `d'` -> `D’` (citeproc-js turns the
        // apostrophe curly in `Queue.append`, JS:21507-21516) and `van der` -> `Van der`,
        // and Arabic `" و"` attaches directly to the following name without a trailing space.
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "2001 / Anonymous | <span style=\"font-variant:small-caps;\">D’</span><span style=\"font-variant:small-caps;\">Alembert</span> و<span style=\"font-variant:small-caps;\">Van der</span> <span style=\"font-variant:small-caps;\">Berg</span> / d’Alembert, van der Berg"
        );
    }

    #[test]
    fn phase8_sas_formatting_entities_second_field_align_and_note_term_caps() {
        use citeproc_db::IntraNote;
        use csl::{Atom, Variable};
        let mut db = MockProcessor::new();
        let mut r1 = Reference::empty("r1".into(), CslType::Book);
        r1.name.insert(
            NameVariable::Author,
            vec![person("Brandt", "Lars"), person("Ruiz", "Marisol")],
        );
        r1.ordinary.insert(Variable::Title, "First".into());

        let mut r2 = Reference::empty("r2".into(), CslType::Book);
        r2.name.insert(
            NameVariable::Author,
            vec![person("Brandt", "Lars"), person("Smith", "Bob")],
        );
        r2.ordinary.insert(Variable::Title, "Second".into());

        let mut r3 = Reference::empty("r3".into(), CslType::LegalCase);
        r3.ordinary.insert(Variable::Title, "Smith v Jones".into());

        db.insert_references(vec![r1.clone(), r2.clone(), r3.clone()]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
              <macro name="author">
                <names variable="author">
                  <name font-variant="small-caps" initialize-with=". "/>
                </names>
              </macro>
              <citation>
                <layout delimiter="; ">
                  <choose>
                    <if position="subsequent">
                      <text term="note" prefix="see "/>
                    </if>
                    <else>
                      <text macro="author"/>
                      <group prefix=", ">
                        <text term="in" suffix=": "/>
                        <text variable="title"/>
                      </group>
                    </else>
                  </choose>
                </layout>
              </citation>
              <bibliography subsequent-author-substitute="&amp;#8212;&amp;#8212;"
                            subsequent-author-substitute-rule="partial-first">
                <layout suffix=".">
                  <text macro="author" suffix=", "/>
                  <text variable="title"/>
                </layout>
              </bibliography>
            </style>"#,
        );

        let mut c1_item = Cite::basic("r1");
        c1_item.mode = Some(citeproc_io::CiteMode::SuppressAuthor);
        db.init_clusters(vec![
            (
                ClusterId::new(1),
                ClusterNumber::Note(IntraNote::Single(1)),
                vec![c1_item],
            ),
            (
                ClusterId::new(2),
                ClusterNumber::Note(IntraNote::Single(2)),
                vec![Cite::basic("r1"), Cite::basic("r2")],
            ),
            (
                ClusterId::new(3),
                ClusterNumber::Note(IntraNote::Single(3)),
                vec![Cite::basic("r3")],
            ),
        ]);
        db.set_clusters_ordered(Arc::new(vec![
            ClusterId::new(1),
            ClusterId::new(2),
            ClusterId::new(3),
        ]));

        // Cluster 1: suppressed author keeps exposed `<text term="in"/>` lowercase (matching citeproc-js).
        assert_eq!(db.built_cluster(ClusterId::new(1)).as_str(), ", in: First");
        // Cluster 2: `<text term="note" prefix="see "/>` capitalizes `Note` (not `see`) -> `see Note`.
        assert!(
            db.built_cluster(ClusterId::new(2))
                .as_str()
                .starts_with("see Note;"),
            "got: {}",
            db.built_cluster(ClusterId::new(2))
        );
        // Cluster 3: `<text macro="author"/>` compiles as a `CSL.Node.group` (`:2983, :3038`),
        // which saves `old_term_predecessor` (`:10538`) and restores it when the macro renders
        // empty (`:10804`), so `In:` capitalizes in citeproc-js as well.
        assert_eq!(
            db.built_cluster(ClusterId::new(3)).as_str(),
            ", In: Smith v Jones"
        );

        // Direct `<names>` under `<layout>` (without an enclosing `<text macro>` or `<group>`)
        // does not wrap in a group, so `names_seen` persists across an empty `<names>` too
        // (`term_predecessor_name`, citeproc_commonjs.js:12181-12183) and `in:` stays lowercase.
        let mut db_direct = MockProcessor::new();
        db_direct.insert_references(vec![r1.clone(), r3.clone()]);
        db_direct.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
              <citation>
                <layout delimiter="; ">
                  <names variable="author">
                    <name font-variant="small-caps" initialize-with=". "/>
                  </names>
                  <group prefix=", ">
                    <text term="in" suffix=": "/>
                    <text variable="title"/>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db_direct.init_clusters(vec![
            (
                ClusterId::new(1),
                ClusterNumber::Note(IntraNote::Single(1)),
                vec![Cite::basic("r1")],
            ),
            (
                ClusterId::new(2),
                ClusterNumber::Note(IntraNote::Single(2)),
                vec![Cite::basic("r3")],
            ),
        ]);
        db_direct.set_clusters_ordered(Arc::new(vec![ClusterId::new(1), ClusterId::new(2)]));
        assert_eq!(
            db_direct.built_cluster(ClusterId::new(2)).as_str(),
            ", in: Smith v Jones"
        );

        let bib = db.get_bibliography_map();
        // r2: partial-first SAS decodes `&#8212;&#8212;` -> `——` and preserves small-caps formatting.
        assert_eq!(
            bib[&Atom::from("r2")].as_str(),
            "<span style=\"font-variant:small-caps;\">——</span>, <span style=\"font-variant:small-caps;\">B. Smith</span>, Second."
        );

        // Verify `second-field-align="flush"` wraps authorless entry in `csl-right-inline`.
        let mut db2 = MockProcessor::new();
        db2.insert_references(vec![r1, r3]);
        db2.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
              <macro name="author"><names variable="author"><name/></names></macro>
              <citation><layout><text variable="title"/></layout></citation>
              <bibliography second-field-align="flush">
                <layout suffix=".">
                  <text macro="author" suffix=", "/>
                  <text variable="title"/>
                </layout>
              </bibliography>
            </style>"#,
        );
        db2.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::Note(IntraNote::Single(1)),
            vec![Cite::basic("r1"), Cite::basic("r3")],
        )]);
        db2.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        let bib2 = db2.get_bibliography_map();
        assert_eq!(
            bib2[&Atom::from("r3")].as_str(),
            "<div class=\"csl-right-inline\">Smith v Jones.</div>\n  "
        );
    }

    #[test]
    fn phase9_sas_display_and_et_al_subsequent_without_et_al_min() {
        use citeproc_db::IntraNote;
        use csl::{Atom, Variable};

        let make_refs = || {
            let mut r1 = Reference::empty("r1".into(), CslType::ArticleJournal);
            r1.name.insert(
                NameVariable::Author,
                vec![person("Brandt", "Lars"), person("Ruiz", "Marisol")],
            );
            r1.ordinary.insert(Variable::Title, "Cardiac outcomes".into());

            let mut r2 = Reference::empty("r2".into(), CslType::ArticleJournal);
            r2.name.insert(
                NameVariable::Author,
                vec![person("Brandt", "Lars"), person("Ruiz", "Marisol")],
            );
            r2.ordinary.insert(Variable::Title, "Renal outcomes".into());
            (r1, r2)
        };

        // 1. Empty SAS with `display="left-margin"` author + `display="indent"` body + `<layout suffix=".">`
        let (r1, r2) = make_refs();
        let mut db = MockProcessor::new();
        db.insert_references(vec![r1, r2]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <macro name="contributors">
                <names variable="author">
                  <name and="text" name-as-sort-order="first" delimiter=", " delimiter-precedes-last="always"/>
                </names>
              </macro>
              <citation><layout><text variable="title"/></layout></citation>
              <bibliography subsequent-author-substitute="">
                <layout suffix=".">
                  <group display="left-margin">
                    <text macro="contributors" suffix=". "/>
                  </group>
                  <group display="indent">
                    <text variable="title"/>
                  </group>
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
        let bib = db.get_bibliography_map();
        assert_eq!(
            bib[&Atom::from("r1")].as_str(),
            "\n    <div class=\"csl-left-margin\">Brandt, Lars, and Marisol Ruiz. </div><div class=\"csl-indent\">Cardiac outcomes.</div>\n  "
        );
        assert_eq!(
            bib[&Atom::from("r2")].as_str(),
            "<div class=\"csl-indent\">Renal outcomes.</div>\n  "
        );

        // 2. CompleteAll SAS does not carry `<name>` formatting (`small-caps`), while preserving `<names>` formatting (`bold`).
        let (r1, r2) = make_refs();
        let mut db2 = MockProcessor::new();
        db2.insert_references(vec![r1, r2]);
        db2.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation><layout><text variable="title"/></layout></citation>
              <bibliography subsequent-author-substitute="---">
                <layout suffix=".">
                  <names variable="author" font-weight="bold">
                    <name font-variant="small-caps" and="text"/>
                  </names>
                  <text variable="title" prefix=" "/>
                </layout>
              </bibliography>
            </style>"#,
        );
        db2.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("r1"), Cite::basic("r2")],
        )]);
        db2.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        let bib2 = db2.get_bibliography_map();
        assert_eq!(
            bib2[&Atom::from("r2")].as_str(),
            "<b>---</b> Renal outcomes."
        );

        // 3. `et-al-subsequent-min` + `et-al-subsequent-use-first` without `et-al-min` / `et-al-use-first`
        let (r1, r2) = make_refs();
        let mut db3 = MockProcessor::new();
        db3.insert_references(vec![r1, r2]);
        db3.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
              <citation et-al-subsequent-min="2" et-al-subsequent-use-first="1">
                <layout delimiter="; " suffix=".">
                  <choose>
                    <if position="subsequent">
                      <group delimiter=": ">
                        <names variable="author"><name form="short"/></names>
                        <text variable="title"/>
                      </group>
                    </if>
                    <else>
                      <group delimiter=": ">
                        <names variable="author"><name/></names>
                        <text variable="title"/>
                      </group>
                    </else>
                  </choose>
                </layout>
              </citation>
            </style>"#,
        );
        db3.init_clusters(vec![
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
        db3.set_clusters_ordered(Arc::new(vec![ClusterId::new(1), ClusterId::new(2)]));
        assert_eq!(
            db3.built_cluster(ClusterId::new(1)).as_str(),
            "Lars Brandt, Marisol Ruiz: Cardiac outcomes; Lars Brandt, Marisol Ruiz: Renal outcomes."
        );
        assert_eq!(
            db3.built_cluster(ClusterId::new(2)).as_str(),
            "Brandt et al.: Cardiac outcomes."
        );
    }

    #[test]
    fn multilingual_romanesque_name_formatting_and_initialization() {
        let make_refs = || {
            let mut ar = Reference::empty("ar".into(), CslType::ArticleJournal);
            ar.name.insert(
                NameVariable::Author,
                vec![
                    Name::Person(PersonName::from_family_given("الحسن", "محمد")),
                    Name::Person(PersonName::from_family_given("المنصور", "فاطمة")),
                    Name::Person(PersonName::from_family_given("الرازي", "أبو بكر")),
                ],
            );
            let mut he = Reference::empty("he".into(), CslType::ArticleJournal);
            he.name.insert(
                NameVariable::Author,
                vec![
                    Name::Person(PersonName::from_family_given("כהן", "דוד")),
                    Name::Person(PersonName::from_family_given("לוי", "שרה")),
                    Name::Person(PersonName::from_family_given("וייס", "ויקטור")),
                ],
            );
            let mut th = Reference::empty("th".into(), CslType::ArticleJournal);
            th.name.insert(
                NameVariable::Author,
                vec![Name::Person(PersonName::from_family_given(
                    "สุขสม",
                    "สมชาย",
                ))],
            );
            let mut hi = Reference::empty("hi".into(), CslType::ArticleJournal);
            hi.name.insert(
                NameVariable::Author,
                vec![
                    Name::Person(PersonName::from_family_given("शर्मा", "अमित")),
                    Name::Person(PersonName::from_family_given("वर्मा", "प्रिया")),
                ],
            );
            let mut cjk = Reference::empty("cjk".into(), CslType::ArticleJournal);
            cjk.name.insert(
                NameVariable::Author,
                vec![
                    Name::Person(PersonName::from_family_given("山田", "太郎")),
                    Name::Person(PersonName::from_family_given("김", "철수")),
                    Name::Person(PersonName::from_family_given("张", "伟")),
                ],
            );
            vec![ar, he, th, hi, cjk]
        };

        // 1. IEEE-style (given-first, initialize-with=". ")
        let mut db_ieee = MockProcessor::new();
        db_ieee.insert_references(make_refs());
        db_ieee.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout delimiter=" | ">
                  <names variable="author">
                    <name initialize-with=". " delimiter=", "/>
                  </names>
                </layout>
              </citation>
            </style>"#,
        );
        db_ieee.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![
                Cite::basic("ar"),
                Cite::basic("he"),
                Cite::basic("th"),
                Cite::basic("hi"),
                Cite::basic("cjk"),
            ],
        )]);
        db_ieee.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db_ieee.built_cluster(ClusterId::new(1)).as_str(),
            "م. الحسن, ف. المنصور, أ. ب. الرازي | ד. כהן, ש. לוי, ויקטור וייס | ส. สุขสม | शर्माअमित, वर्माप्रिया | 山田太郎, 김철수, 张伟"
        );

        // 2. BMJ/Vancouver-style (name-as-sort-order="all", sort-separator=" ", initialize-with="")
        let mut db_bmj = MockProcessor::new();
        db_bmj.insert_references(make_refs());
        db_bmj.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout delimiter=" | ">
                  <names variable="author">
                    <name name-as-sort-order="all" sort-separator=" " initialize-with="" delimiter=", "/>
                  </names>
                </layout>
              </citation>
            </style>"#,
        );
        db_bmj.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![
                Cite::basic("ar"),
                Cite::basic("he"),
                Cite::basic("th"),
                Cite::basic("hi"),
                Cite::basic("cjk"),
            ],
        )]);
        db_bmj.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db_bmj.built_cluster(ClusterId::new(1)).as_str(),
            "الحسن م, المنصور ف, الرازي أب | כהן ד, לוי ש, וייס ויקטור | สุขสม ส | शर्माअमित, वर्माप्रिया | 山田太郎, 김철수, 张伟"
        );

        // 3. Uninitialized full display (spacing & order without initialize-with)
        let mut db_full = MockProcessor::new();
        db_full.insert_references(make_refs());
        db_full.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout delimiter=" | ">
                  <names variable="author">
                    <name delimiter=", "/>
                  </names>
                </layout>
              </citation>
            </style>"#,
        );
        db_full.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![
                Cite::basic("ar"),
                Cite::basic("he"),
                Cite::basic("th"),
                Cite::basic("hi"),
                Cite::basic("cjk"),
            ],
        )]);
        db_full.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db_full.built_cluster(ClusterId::new(1)).as_str(),
            "محمد الحسن, فاطمة المنصور, أبو بكر الرازي | דוד כהן, שרה לוי, ויקטור וייס | สมชาย สุขสม | शर्माअमित, वर्माप्रिया | 山田太郎, 김철수, 张伟"
        );
    }

    #[test]
    fn names_built_inside_substitute_keep_the_enclosing_name_part() {
        // Reproduces styles-repo `biblio-3w` (editors substituted through a macro render
        // "FELDMAN, Ruth y OSEI, Daniel") and `university-of-aberdeen-school-of-education-harvard`
        // (the translator in a macro first built inside the author's substitute stays upper
        // case wherever the macro is called: "(trans. by) ELLEN HALE").
        let mut db = MockProcessor::new();
        let mut edited = Reference::empty("edited".into(), CslType::Book);
        edited
            .ordinary
            .insert(csl::Variable::Title, "Principles".into());
        edited.name.insert(
            NameVariable::Editor,
            vec![person("Feldman", "Ruth"), person("Osei", "Daniel")],
        );
        let mut translated = Reference::empty("translated".into(), CslType::Book);
        translated
            .ordinary
            .insert(csl::Variable::Title, "The method".into());
        translated
            .name
            .insert(NameVariable::Author, vec![person("Roussel", "Claire")]);
        translated
            .name
            .insert(NameVariable::Translator, vec![person("Hale", "Ellen")]);
        db.insert_references(vec![edited, translated]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <macro name="author">
                <names variable="author">
                  <name name-as-sort-order="all">
                    <name-part name="family" text-case="uppercase"/>
                  </name>
                  <substitute>
                    <text macro="editor"/>
                    <text macro="title"/>
                  </substitute>
                </names>
              </macro>
              <macro name="editor">
                <names variable="editor">
                  <name and="text" name-as-sort-order="all" delimiter-precedes-last="never"/>
                  <label form="short" prefix=" (" suffix=")"/>
                </names>
              </macro>
              <macro name="title">
                <group delimiter=". ">
                  <text variable="title"/>
                  <names variable="translator">
                    <name/>
                  </names>
                </group>
              </macro>
              <citation><layout><text variable="title"/></layout></citation>
              <bibliography>
                <layout>
                  <group delimiter=". ">
                    <text macro="author"/>
                    <text macro="title"/>
                  </group>
                </layout>
              </bibliography>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("edited"), Cite::basic("translated")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        let bib = db.get_bibliography_map();
        assert_eq!(
            bib.get(&csl::Atom::from("edited")).unwrap().as_str(),
            "FELDMAN, Ruth and OSEI, Daniel (eds.). Principles"
        );
        assert_eq!(
            bib.get(&csl::Atom::from("translated")).unwrap().as_str(),
            "ROUSSEL, Claire. The method. Ellen HALE"
        );
    }

    #[test]
    fn initialize_true_does_not_override_inherited_false() {
        // Reproduces styles-repo `effective-altruism-wiki`: `<bibliography initialize="false">`
        // wins over `<name initialize="true" initialize-with=". ">`, because citeproc-js only
        // stores `initialize="false"`. The citation, without the inherited "false", initializes.
        let mut db = MockProcessor::new();
        let mut r = Reference::empty("abbott".into(), CslType::Book);
        r.name
            .insert(NameVariable::Author, vec![person("Abbott", "Amara")]);
        db.insert_references(vec![r]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <macro name="author">
                <names variable="author">
                  <name initialize="true" initialize-with=". " name-as-sort-order="first"/>
                </names>
              </macro>
              <citation><layout><text macro="author"/></layout></citation>
              <bibliography initialize="false">
                <layout><text macro="author"/></layout>
              </bibliography>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("abbott")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(db.built_cluster(ClusterId::new(1)).as_str(), "Abbott, A.");
        let bib = db.get_bibliography_map();
        assert_eq!(
            bib.get(&csl::Atom::from("abbott")).unwrap().as_str(),
            "Abbott, Amara"
        );
    }

    #[test]
    fn et_al_use_last_with_one_name_and_min_two_keeps_first_name_and_delimiter() {
        // `et-al-min="2" et-al-use-first="1" et-al-use-last="true"` with three names. The
        // specification gives `J. Smith, … B. Gates`; citeproc-js drops the first name
        // (docs/citeproc-js-differences.md). With `et-al-min="3"` citeproc-js's
        // `J. Smith … B. Gates` is kept.
        let render = |min: u32| {
            let mut db = MockProcessor::new();
            let mut r = Reference::empty("r1".into(), CslType::Book);
            r.name.insert(
                NameVariable::Author,
                vec![person("Smith", "J."), person("Jones", "T."), person("Gates", "B.")],
            );
            db.insert_references(vec![r]);
            db.set_style_text(&format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout>
                  <names variable="author">
                    <name initialize-with=". " et-al-min="{}" et-al-use-first="1" et-al-use-last="true"/>
                  </names>
                </layout>
              </citation>
            </style>"#,
                min
            ));
            db.init_clusters(vec![(
                ClusterId::new(1),
                ClusterNumber::InText(1),
                vec![Cite::basic("r1")],
            )]);
            db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
            db.built_cluster(ClusterId::new(1)).to_string()
        };
        assert_eq!(render(2), "J. Smith, \u{2026} B. Gates");
        assert_eq!(render(3), "J. Smith \u{2026} B. Gates");
    }
}
