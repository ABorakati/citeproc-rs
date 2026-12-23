// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2019 Corporation for Digital Scholarship

use super::Disambiguation;
use super::EdgeData;
use crate::prelude::*;
use citeproc_io::output::markup::Markup;
use csl::*;

/// Match `element::mark_locator_done`: once `locator` or `locator-extra` renders,
/// suppress subsequent `<text>` or `<number>` renderings of the same variable in this cite.
fn mark_locator_done(state: &mut IrState, var: NumberVariable) {
    if matches!(var, NumberVariable::Locator | NumberVariable::LocatorExtra) {
        let was_sub = state.name_override.in_substitute;
        state.name_override.in_substitute = true;
        let _: Option<()> = state.maybe_suppress_num(var, |_| None);
        state.name_override.in_substitute = was_sub;
    }
}

fn ref_sequence_with_stack<'c>(
    db: &dyn IrDatabase,
    state: &mut IrState,
    ctx: &RefContext<'c, Markup>,
    els: &[Element],
    implicit_conditional: bool,
    child_stack: Formatting,
    own_formatting: Option<Formatting>,
    seq_template: Option<&dyn Fn() -> RefIrSeq>,
) -> (RefIR, GroupVars) {
    let mut contents = Vec::with_capacity(els.len());
    let mut overall_gv = GroupVars::new();
    let explicit_ys = ctx.uses_explicit_year_suffix.unwrap_or(true);

    let saved_names_seen = state.names_seen;
    let (saved_guard, stop_after_first) = state.name_override.enter_sequence(implicit_conditional);
    for el in els {
        let (ch_ir, ch_gv) = el.ref_ir(db, ctx, state, child_stack);
        // keep this in sync with helpers::ref_sequence and helpers::sequence
        overall_gv = overall_gv.neighbour(ch_gv);
        let mut break_first_edge = false;
        let rendered = match &ch_ir {
            RefIR::Edge(None) if !ch_gv.is_unresolved() => false,
            _ => {
                if ctx.first_edge_only
                    && (!implicit_conditional || overall_gv == GroupVars::Important)
                    && !super::ref_ir_can_be_empty(ctx.format, &ch_ir, None, explicit_ys)
                {
                    break_first_edge = true;
                }
                contents.push(ch_ir);
                true
            }
        };
        if break_first_edge || (rendered && stop_after_first) {
            break;
        }
    }
    state.name_override.leave_sequence(saved_guard);

    let (res_ir, res_gv) = if !contents.iter().any(|x| !matches!(x, RefIR::Edge(None))) {
        (RefIR::Edge(None), overall_gv)
    } else {
        let mut seq = if let Some(tmpl) = seq_template {
            tmpl()
        } else {
            Default::default()
        };
        seq.contents = contents;
        seq.formatting = own_formatting;
        if implicit_conditional {
            let is_empty = seq.contents.is_empty();
            overall_gv.implicit_conditional(RefIR::Seq(std::rc::Rc::new(seq)), is_empty)
        } else {
            (RefIR::Seq(std::rc::Rc::new(seq)), overall_gv)
        }
    };
    if implicit_conditional
        && (matches!(res_ir, RefIR::Edge(None)) || !res_gv.should_render_tree(true))
    {
        state.names_seen = saved_names_seen;
    }
    (res_ir, res_gv)
}

impl Disambiguation<Markup> for Style {
    fn ref_ir(
        &self,
        db: &dyn IrDatabase,
        ctx: &RefContext<Markup>,
        state: &mut IrState,
        stack: Formatting,
    ) -> (RefIR, GroupVars) {
        let els = &self.citation.layout.elements;
        ref_sequence_with_stack(db, state, ctx, els, false, stack, None, None)
    }
}

impl Disambiguation<Markup> for Group {
    fn ref_ir(
        &self,
        db: &dyn IrDatabase,
        ctx: &RefContext<Markup>,
        state: &mut IrState,
        stack: Formatting,
    ) -> (RefIR, GroupVars) {
        // TODO: handle GroupVars
        let child_stack = self
            .formatting
            .map_or(stack, |mine| stack.override_with(mine));
        let els = &self.elements;
        ref_sequence_with_stack(
            db,
            state,
            ctx,
            els,
            // implicit_conditional
            true,
            child_stack,
            self.formatting,
            Some(&|| RefIrSeq {
                delimiter: self.delimiter.clone(),
                affixes: self.affixes.clone(),
                ..Default::default()
            }),
        )
    }
}

impl Disambiguation<Markup> for Element {
    fn ref_ir(
        &self,
        db: &dyn IrDatabase,
        ctx: &RefContext<Markup>,
        state: &mut IrState,
        stack: Formatting,
    ) -> (RefIR, GroupVars) {
        let renderer = Renderer::refr(ctx).with_strip_periods(state.strip_periods());
        let fmt = ctx.format;
        match self {
            // TODO: keep track of which empty variables caused GroupVars to not render, if
            // they are indeed free variables.
            Element::Group(g) => g.ref_ir(db, ctx, state, stack),
            Element::Names(n) => n.ref_ir(db, ctx, state, stack),
            Element::Choose(c) => {
                let (mut ir, gv) = c.ref_ir(db, ctx, state, stack);
                // `Choose::ref_ir` passes `Some(stack)` through `helpers::ref_sequence` to
                // propagate the outer formatting context to children, which also stamps
                // `seq.formatting = Some(stack)` onto the `<choose>` RefIrSeq. `<choose>`
                // has no XML formatting of its own (matching `IrSeq` in `choose.rs`), so
                // clear `seq.formatting` to avoid emitting duplicate open/close tags.
                if let RefIR::Seq(ref mut seq) = ir {
                    if seq.formatting.is_some() {
                        std::rc::Rc::make_mut(seq).formatting = None;
                    }
                }
                (ir, gv)
            }
            Element::Date(dt) => {
                let var = dt.variable();
                state.maybe_suppress_date(var, |state| dt.ref_ir(db, ctx, state, stack))
            }
            Element::Number(number) => {
                let var = number.variable;
                if var == NumberVariable::Locator {
                    ctx.observe_dyn(super::OBS_LOCATOR);
                    let edge = state
                        .maybe_suppress_num(var, |_| ctx.locator_type.map(|_| EdgeData::Locator));
                    if edge.is_some() {
                        mark_locator_done(state, var);
                    }
                    let gv = GroupVars::rendered_if(edge.is_some());
                    return (RefIR::Edge(edge), gv);
                }
                let content = state.maybe_suppress_num(var, |_| {
                    ctx.get_number(var).map(|val| renderer.number(number, &val))
                });
                let content = content
                    .map(|x| fmt.output_in_context(x, stack, None))
                    .map(EdgeData::Output);
                let gv = GroupVars::rendered_if(content.is_some());
                (RefIR::Edge(content), gv)
            }
            Element::Text(text) => match text.source {
                TextSource::Variable(var, form) => {
                    match var {
                        StandardVariable::Number(v @ NumberVariable::Locator) => {
                            ctx.observe_dyn(super::OBS_LOCATOR);
                            if let Some(_loctype) = ctx.locator_type {
                                let edge = state.maybe_suppress_num(v, |_| Some(EdgeData::Locator));
                                if edge.is_some() {
                                    mark_locator_done(state, v);
                                }
                                let gv = GroupVars::rendered_if(edge.is_some());
                                return (RefIR::Edge(edge), gv);
                            }
                        }
                        StandardVariable::Number(v @ NumberVariable::FirstReferenceNoteNumber) => {
                            ctx.observe_dyn(super::OBS_FRNN);
                            if ctx.has_frnn {
                                let edge = state.maybe_suppress_num(v, |_| Some(EdgeData::Frnn));
                                let gv = GroupVars::rendered_if(edge.is_some());
                                return (RefIR::Edge(edge), gv);
                            }
                        }
                        StandardVariable::Number(v @ NumberVariable::CitationNumber) => {
                            let edge =
                                state.maybe_suppress_num(v, |_| Some(EdgeData::CitationNumber));
                            let gv = GroupVars::rendered_if(edge.is_some());
                            return (RefIR::Edge(edge), gv);
                        }
                        StandardVariable::Ordinary(v @ Variable::YearSuffix) => {
                            if ctx.style.citation.disambiguate_add_year_suffix {
                                ctx.observe_dyn(super::OBS_YEAR_SUFFIX);
                            }
                            if ctx.year_suffix {
                                let edge = state
                                    .maybe_suppress(v, |_state| Some(EdgeData::YearSuffixExplicit));
                                let gv = GroupVars::rendered_if(edge.is_some());
                                return (RefIR::Edge(edge), gv);
                            } else {
                                // Match citeproc-js (citeproc_commonjs.js:16098-16104) and the
                                // cite side (`element.rs`): an empty `year-suffix` still counts
                                // as a rendered variable for its group.
                                return (RefIR::Edge(None), GroupVars::Important);
                            }
                        }
                        StandardVariable::Ordinary(v @ Variable::CitationLabel) => {
                            let vario = state.maybe_suppress(v, |_state| {
                                ctx.get_ordinary(v, form).map(|val| {
                                    renderer.text_variable(
                                        &crate::helpers::plain_text_element(v),
                                        var,
                                        &val,
                                    )
                                })
                            });
                            let child_stack = text
                                .formatting
                                .map_or(stack, |mine| stack.override_with(mine));
                            return vario
                                .map(|x| fmt.output_in_context(x, child_stack, None))
                                .map(EdgeData::Output)
                                .map(|edge| {
                                    if ctx.style.citation.disambiguate_add_year_suffix {
                                        ctx.observe_dyn(super::OBS_YEAR_SUFFIX);
                                    }
                                    let label = RefIR::Edge(Some(edge));
                                    let suffix_edge = RefIR::Edge(Some(EdgeData::YearSuffixPlain));
                                    let mut contents = Vec::new();
                                    contents.push(label);
                                    if ctx.year_suffix {
                                        contents.push(suffix_edge);
                                    }
                                    let seq = RefIrSeq {
                                        contents,
                                        affixes: text.affixes.clone(),
                                        formatting: text.formatting,
                                        text_case: text.text_case,
                                        quotes: renderer.quotes_if(text.quotes),
                                        ..Default::default()
                                    };
                                    (RefIR::Seq(std::rc::Rc::new(seq)), GroupVars::Important)
                                })
                                .unwrap_or((RefIR::Edge(None), GroupVars::Missing));
                        }
                        _ => {}
                    }
                    let content = match var {
                        StandardVariable::Ordinary(v) => state.maybe_suppress(v, |_| {
                            ctx.get_ordinary(v, form)
                                .map(|val| renderer.text_variable(text, var, &val))
                        }),
                        StandardVariable::Number(v) => state.maybe_suppress_num(v, |_| {
                            ctx.get_number(v)
                                .map(|val| renderer.text_number_variable(text, v, &val))
                        }),
                    };
                    let content = content
                        .map(|x| fmt.output_in_context(x, stack, None))
                        .map(EdgeData::Output);
                    let gv = GroupVars::rendered_if(content.is_some());
                    (RefIR::Edge(content), gv)
                }
                TextSource::Value(ref val) => {
                    let content = renderer
                        .text_value(text, &val)
                        .map(|x| fmt.output_in_context(x, stack, None))
                        .map(EdgeData::Output);
                    (RefIR::Edge(content), GroupVars::new())
                }
                TextSource::Term(term_selector, plural) => {
                    // Match citeproc-js (`CSL.Node.text` term branch,
                    // citeproc_commonjs.js:15521-15523): terms only set `term_intended`.
                    let gv = GroupVars::Plain;
                    let has_outer_wrapper = text.text_case == TextCase::None
                        && (text.affixes.is_some()
                            || text.formatting.is_some()
                            || text.quotes
                            || text.display.is_some());
                    if has_outer_wrapper {
                        let child_stack = text
                            .formatting
                            .map_or(stack, |mine| stack.override_with(mine));
                        if let Some(inner) = renderer.text_term_bare(text, term_selector, plural) {
                            let edge =
                                EdgeData::Output(fmt.output_in_context(inner, child_stack, None));
                            let seq = RefIrSeq {
                                contents: vec![RefIR::Edge(Some(edge))],
                                affixes: text.affixes.clone(),
                                formatting: text.formatting,
                                quotes: renderer.quotes_if(text.quotes),
                                ..Default::default()
                            };
                            return (RefIR::Seq(std::rc::Rc::new(seq)), gv);
                        }
                        return (RefIR::Edge(None), GroupVars::Plain);
                    }
                    let content = renderer
                        .text_term(text, term_selector, plural)
                        .map(|x| fmt.output_in_context(x, stack, None))
                        .map(EdgeData::Output);
                    (RefIR::Edge(content), gv)
                }
                TextSource::CustomTerm(ref name, form, plural) => {
                    let has_outer_wrapper = text.text_case == TextCase::None
                        && (text.affixes.is_some()
                            || text.formatting.is_some()
                            || text.quotes
                            || text.display.is_some());
                    if has_outer_wrapper {
                        let child_stack = text
                            .formatting
                            .map_or(stack, |mine| stack.override_with(mine));
                        if let Some(inner) =
                            renderer.text_custom_term_bare(text, name, form, plural)
                        {
                            let edge =
                                EdgeData::Output(fmt.output_in_context(inner, child_stack, None));
                            let seq = RefIrSeq {
                                contents: vec![RefIR::Edge(Some(edge))],
                                affixes: text.affixes.clone(),
                                formatting: text.formatting,
                                quotes: renderer.quotes_if(text.quotes),
                                ..Default::default()
                            };
                            return (RefIR::Seq(std::rc::Rc::new(seq)), GroupVars::Plain);
                        }
                        return (RefIR::Edge(None), GroupVars::Plain);
                    }
                    let content = renderer
                        .text_custom_term(text, name, form, plural)
                        .map(|x| fmt.output_in_context(x, stack, None))
                        .map(EdgeData::Output);
                    (RefIR::Edge(content), GroupVars::Plain)
                }
                TextSource::CustomVariable(ref name, _form) => {
                    let content = ctx
                        .reference
                        .custom(name.as_ref())
                        .filter(|v| !v.is_empty())
                        .map(|val| renderer.text_custom_variable(text, val))
                        .map(|x| fmt.output_in_context(x, stack, None))
                        .map(EdgeData::Output);
                    let gv = GroupVars::rendered_if(content.is_some());
                    (RefIR::Edge(content), gv)
                }
                TextSource::Macro(ref name) => {
                    let macro_elements = match ctx.style.macros.get(name) {
                        Some(els) => els,
                        None => {
                            log::warn!("undefined macro referenced in disamb: {}", name);
                            return (RefIR::Edge(None), GroupVars::Plain);
                        }
                    };
                    let child_stack = text
                        .formatting
                        .map_or(stack, |mine| stack.override_with(mine));

                    let cache_key = ctx.macro_cache.and_then(|mc| {
                        if !state.name_override.is_plain() || state.is_strip_periods() {
                            return None;
                        }
                        let fv = mc.macro_free_vars(ctx.position, name)?;
                        if fv.uses_disambiguate || fv.has_cycle {
                            return None;
                        }
                        let loc_key = if fv.uses_locator || fv.tested_locators != 0 {
                            Some((
                                ctx.locator_type,
                                fv.uses_locator_is_numeric && ctx.locator_is_numeric,
                                fv.uses_locator_is_multiple && ctx.locator_is_multiple,
                            ))
                        } else {
                            None
                        };
                        Some((
                            mc,
                            super::ref_context::MacroCacheKey {
                                text_ptr: text as *const TextElement as usize,
                                position: ctx.position,
                                child_stack,
                                names_seen: state.names_seen,
                                loc_key,
                                frnn_key: fv.uses_frnn && ctx.has_frnn,
                                ys_key: fv.uses_year_suffix && ctx.year_suffix,
                            },
                        ))
                    });

                    if let Some((mc, key)) = cache_key {
                        let entries = mc.entries.borrow();
                        if let Some(bucket) = entries.get(&key) {
                            if let Some(hit) = bucket
                                .iter()
                                .find(|e| e.suppressed_before == *state.suppressed_set())
                            {
                                if !hit.added_suppressed.is_empty() {
                                    state.extend_suppressed(&hit.added_suppressed);
                                }
                                state.names_seen = hit.names_seen_after;
                                return (hit.ir.clone(), hit.gv);
                            }
                        }
                    }

                    let suppressed_before = if cache_key.is_some() {
                        Some(state.suppressed_set().clone())
                    } else {
                        None
                    };

                    if !state.push_macro(name) {
                        return (RefIR::Edge(None), GroupVars::Plain);
                    }
                    // What the cite prints is stripped, so what it is matched against must be.
                    if text.strip_periods {
                        state.push_strip_periods();
                    }
                    let (seq, group_vars) = ref_sequence_with_stack(
                        db,
                        state,
                        ctx,
                        &macro_elements,
                        true,
                        child_stack,
                        text.formatting,
                        Some(&|| RefIrSeq {
                            affixes: text.affixes.clone(),
                            quotes: renderer.quotes_if(text.quotes),
                            text_case: text.text_case,
                            ..Default::default()
                        }),
                    );
                    if text.strip_periods {
                        state.pop_strip_periods();
                    }
                    state.pop_macro(name);

                    if let (Some((mc, key)), Some(sup_before)) = (cache_key, suppressed_before) {
                        let added_suppressed = if state.suppressed_set().len() == sup_before.len() {
                            smallvec::SmallVec::new()
                        } else {
                            state
                                .suppressed_set()
                                .difference(&sup_before)
                                .copied()
                                .collect()
                        };
                        mc.entries.borrow_mut().entry(key).or_default().push(
                            super::ref_context::MacroCacheEntry {
                                suppressed_before: sup_before,
                                added_suppressed,
                                names_seen_after: state.names_seen,
                                ir: seq.clone(),
                                gv: group_vars,
                            },
                        );
                    }

                    (seq, group_vars)
                }
            },
            Element::Label(label) => {
                let var = label.variable;
                let custom = match var {
                    // Match `element.rs`: `<label variable="locator"/>` renders a fallback
                    // `"page"` label even when `locator` is absent (implicit `<group>`
                    // conditionals still suppress it when paired with a missing `<text variable="locator"/>`).
                    NumberVariable::Locator => Some(EdgeData::LocatorLabel),
                    NumberVariable::FirstReferenceNoteNumber if !state.is_suppressed_num(var) => {
                        ctx.observe_dyn(super::OBS_FRNN);
                        if ctx.has_frnn {
                            Some(EdgeData::FrnnLabel)
                        } else {
                            return (RefIR::Edge(None), GroupVars::new());
                        }
                    }
                    NumberVariable::CitationNumber if !state.is_suppressed_num(var) => {
                        Some(EdgeData::CitationNumberLabel)
                    }
                    NumberVariable::FirstReferenceNoteNumber | NumberVariable::CitationNumber => {
                        return (RefIR::Edge(None), GroupVars::new());
                    }
                    _ if state.is_suppressed_num(var) => {
                        return (RefIR::Edge(None), GroupVars::new());
                    }
                    _ => None,
                };
                if let Some(edge_data) = custom {
                    return (RefIR::Edge(Some(edge_data)), GroupVars::new());
                }
                let content = ctx
                    .get_number(var)
                    .and_then(|val| renderer.numeric_label(label, &val))
                    .map(|x| fmt.output_in_context(x, stack, None))
                    .map(EdgeData::Output);
                (RefIR::Edge(content), GroupVars::new())
            }
        }
    }
}
