use crate::helpers::plain_text_element;
use crate::prelude::*;
use citeproc_io::output::queue::NumericInfo;
use csl::{style::*, variables::*};

/// Match citeproc-js (`node_text.js:299-302`, `node_number.js:110-114`):
/// once `locator` or `locator-extra` has rendered in a cite, suppress any
/// subsequent `<text>` or `<number>` rendering of the same variable in that cite.
fn mark_locator_done(state: &mut IrState, var: NumberVariable) {
    if matches!(var, NumberVariable::Locator | NumberVariable::LocatorExtra) {
        let was_sub = state.name_override.in_substitute;
        state.name_override.in_substitute = true;
        let _: Option<()> = state.maybe_suppress_num(var, |_| None);
        state.name_override.in_substitute = was_sub;
    }
}

impl<'c, O, I> Proc<'c, O, I> for Citation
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
        let layout = &self.layout;
        sequence(
            db,
            state,
            ctx,
            arena,
            &layout.elements,
            false,
            Some(&|| IrSeq {
                // enable layout fixups on citation output, for when it is being combined with
                // intext.
                is_layout: true,
                ..Default::default()
            }),
        )
    }
}

impl<'c, O, I> Proc<'c, O, I> for InText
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
        let layout = &self.layout;
        sequence(db, state, ctx, arena, &layout.elements, false, None)
    }
}

impl<'c, O, I> Proc<'c, O, I> for Bibliography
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
        // Unlike cite, we will apply affixes and formatting in the seq, so that they go inside
        // any second-field-align content.
        let layout = &self.layout;
        let root = if self.second_field_align.is_some() && !layout.elements.is_empty() {
            // Match citeproc-js (`util_substitute.js:77-87, 232-252`):
            // `second-field-align` always designates `layout.elements[0]` as the
            // left-margin field and `layout.elements[1..]` as the right-inline field,
            // even when `layout.elements[0]` renders empty (e.g. an authorless entry).
            let mut overall_gv = GroupVars::Plain;
            let self_node = arena.new_node((IR::Rendered(None), GroupVars::Plain));
            let first = layout.elements[0].intermediate(db, state, ctx, arena);
            let (first_empty, first_gv) = {
                let (ref ch_ir, ch_gv) = *arena.get(first).unwrap().get();
                let empty = matches!(ch_ir, IR::Rendered(None) if !ch_gv.is_unresolved());
                (empty, ch_gv)
            };
            if !first_empty {
                self_node.append(first, arena);
            }
            overall_gv = overall_gv.neighbour(first_gv);
            let mut last_dropped = first_empty;
            for el in &layout.elements[1..] {
                let child = el.intermediate(db, state, ctx, arena);
                let (ref ch_ir, ch_gv) = *arena.get(child).unwrap().get();
                last_dropped = matches!(ch_ir, IR::Rendered(None) if !ch_gv.is_unresolved());
                if !last_dropped {
                    self_node.append(child, arena);
                }
                overall_gv = overall_gv.neighbour(ch_gv);
            }
            let last_el = layout.elements.last().unwrap();
            let ir = if self_node.children(arena).next().is_none() {
                IR::Rendered(None)
            } else {
                IR::Seq(Box::new(IrSeq {
                    formatting: layout.formatting,
                    affixes: layout.affixes.clone(),
                    is_layout: true,
                    first_field_empty: first_empty,
                    layout_head_blob: first_empty
                        && crate::helpers::leaves_empty_blob(&layout.elements[0], true),
                    layout_tail_blob: last_dropped && crate::helpers::leaves_empty_blob(last_el, true),
                    ..Default::default()
                }))
            };
            *arena.get_mut(self_node).unwrap().get_mut() = (ir, overall_gv);
            self_node
        } else {
            sequence(
                db,
                state,
                ctx,
                arena,
                &layout.elements,
                false,
                // no such thing as layout delimiters in a bibliography
                Some(&|| IrSeq {
                    formatting: layout.formatting,
                    affixes: layout.affixes.clone(),
                    is_layout: true,
                    ..Default::default()
                }),
            )
        };
        // Match citeproc-js (`node_text.js:194-196`): a leading `<text term="..."/>`
        // at the start of a bibliography entry is always `capitalize-first`'d
        // regardless of style class (`in-text` vs `note`).
        capitalize_first_term_in_subtree(root, arena, &ctx.format);
        root
    }
}

fn capitalize_first_term_in_subtree<O: OutputFormat>(
    root: NodeId,
    arena: &mut IrArena<O>,
    fmt: &O,
) {
    enum Step {
        Empty,
        Term(NodeId),
        Other,
    }
    fn walk<O: OutputFormat>(node: NodeId, arena: &IrArena<O>) -> Step {
        let Some(n) = arena.get(node) else {
            return Step::Empty;
        };
        let (ref ir, gv) = *n.get();
        match ir {
            IR::Rendered(None) | IR::YearSuffix(_) => Step::Empty,
            IR::Rendered(Some(CiteEdgeData::Term(_))) => Step::Term(node),
            IR::Name(_) if IrTree::is_empty(node, arena) => Step::Empty,
            IR::Rendered(Some(_)) | IR::Name(_) | IR::NameCounter(_) => Step::Other,
            IR::Seq(seq) if !gv.should_render_tree(seq.is_implicit_conditional()) => Step::Empty,
            IR::ConditionalDisamb(_) | IR::Seq(_) | IR::Substitute => {
                for child in node.children(arena) {
                    match walk(child, arena) {
                        Step::Empty => continue,
                        found => return found,
                    }
                }
                Step::Empty
            }
        }
    }
    if let Step::Term(term_node) = walk(root, arena) {
        if let Some(n) = arena.get_mut(term_node) {
            if let IR::Rendered(Some(CiteEdgeData::Term(ref mut b))) = n.get_mut().0 {
                fmt.apply_text_case(
                    b,
                    &IngestOptions {
                        text_case: TextCase::CapitalizeFirst,
                        ..Default::default()
                    },
                );
            }
        }
    }
}

impl<'c, O, I> Proc<'c, O, I> for Element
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
        let renderer = Renderer::cite(ctx).with_strip_periods(state.strip_periods());
        match *self {
            Element::Choose(ref ch) => ch.intermediate(db, state, ctx, arena),

            Element::Text(ref text) => {
                match text.source {
                    TextSource::Macro(ref name) => {
                        let macro_elements = match ctx.style.macros.get(name) {
                            Some(els) => els,
                            None => {
                                log::warn!("undefined macro referenced: {}", name);
                                return arena.new_node((IR::Rendered(None), GroupVars::Plain));
                            }
                        };
                        if !state.push_macro(name) {
                            return arena.new_node((IR::Rendered(None), GroupVars::Plain));
                        }
                        if text.strip_periods {
                            state.push_strip_periods();
                        }
                        let ir_sum = sequence(
                            db,
                            state,
                            ctx,
                            arena,
                            &macro_elements,
                            // Not sure about this, but it acted like a group before...
                            true,
                            Some(&|| IrSeq {
                                formatting: text.formatting,
                                affixes: text.affixes.clone(),
                                display: text.display,
                                quotes: renderer.quotes_if(text.quotes),
                                // Match citeproc-js (`node_text.js:6-21`, `queue.js`):
                                // `<text macro="..."/>` expands into a container `group` blob,
                                // so `text-case` on `<text macro="..."/>` is not applied.
                                text_case: TextCase::None,
                                is_english: renderer.is_english(),
                                locale: renderer.effective_locale(),
                                strip_periods: text.strip_periods,
                                should_inherit_delim: false,
                                is_macro: true,
                                ..Default::default()
                            }),
                        );
                        if text.strip_periods {
                            state.pop_strip_periods();
                        }
                        state.pop_macro(name);
                        ir_sum
                    }
                    TextSource::Value(ref value) => {
                        let content = renderer.text_value(text, value).map(CiteEdgeData::Output);
                        arena.new_node((IR::Rendered(content), GroupVars::Plain))
                    }
                    TextSource::Variable(var, form) => {
                        if var == StandardVariable::Ordinary(Variable::YearSuffix) {
                            let hook = YearSuffixHook::Explicit(text.clone());
                            // Only available when sorting, and ir_gen3 and later
                            if let Some(i) = ctx.year_suffix {
                                return arena.new_node(hook.render(ctx, i));
                            }
                            // Match citeproc-js (citeproc_commonjs.js:16098-16104):
                            // `year-suffix` "always signals that it produces output, even when
                            // it doesn't", so a group around it (e.g. the "in press" term with
                            // `<text variable="year-suffix" prefix="-"/>`) is never suppressed
                            // on its account. `IR::year_suffix` returns `GroupVars::Important`.
                            return arena.new_node(IR::year_suffix(hook));
                        }
                        if var == StandardVariable::Ordinary(Variable::CitationLabel) {
                            let hook = IR::year_suffix(YearSuffixHook::Plain(None));
                            let v = Variable::CitationLabel;
                            let vario = state.maybe_suppress(v, |_| {
                                ctx.get_ordinary(v, form).map(|val| {
                                    renderer.text_variable(&plain_text_element(v), var, &val)
                                })
                            });
                            return vario
                                .map(|label| {
                                    let label_node = arena.new_node((
                                        IR::Rendered(Some(CiteEdgeData::Output(label))),
                                        GroupVars::Important,
                                    ));
                                    let hook_node = arena.new_node(hook);
                                    let seq = IrSeq {
                                        formatting: text.formatting,
                                        affixes: text.affixes.clone(),
                                        text_case: text.text_case,
                                        is_english: renderer.is_english(),
                                        locale: renderer.effective_locale(),
                                        display: text.display,
                                        quotes: renderer.quotes_if(text.quotes),
                                        ..Default::default()
                                    };
                                    // the citation-label is important, so so is the seq
                                    let seq_node =
                                        arena.new_node((IR::Seq(Box::new(seq)), GroupVars::Important));
                                    seq_node.append(label_node, arena);
                                    seq_node.append(hook_node, arena);
                                    seq_node
                                })
                                .unwrap_or_else(|| {
                                    arena.new_node((IR::Rendered(None), GroupVars::Missing))
                                });
                        }
                        let content = match var {
                            StandardVariable::Ordinary(v) => state.maybe_suppress(v, |_| {
                                ctx.get_ordinary(v, form)
                                    .map(|val| renderer.text_variable(text, var, &val))
                            }),
                            StandardVariable::Number(v) => {
                                let res = state.maybe_suppress_num(v, |_| {
                                    ctx.get_number(v)
                                        .map(|val| renderer.text_number_variable(text, v, &val))
                                });
                                if res.is_some() {
                                    mark_locator_done(state, v);
                                }
                                res
                            }
                        };
                        let content = content.map(CiteEdgeData::from_standard_variable(var, false));
                        let gv = GroupVars::rendered_if(content.is_some());
                        arena.new_node((IR::Rendered(content), gv))
                    }
                    TextSource::Term(term_selector, plural) => {
                        let has_outer_wrapper = text.text_case == TextCase::None
                            && (text.affixes.is_some()
                                || text.formatting.is_some()
                                || text.quotes
                                || text.display.is_some());
                        if has_outer_wrapper {
                            if let Some(inner) = renderer.text_term_bare(text, term_selector, plural)
                            {
                                // Match citeproc-js (`CSL.Node.text` term branch,
                                // citeproc_commonjs.js:15521-15523): a term only sets
                                // `term_intended`, so `no date` is a plain term like any other.
                                let gv = GroupVars::Plain;
                                let leaf = arena.new_node((
                                    IR::Rendered(Some(if state.names_seen {
                                        CiteEdgeData::Output(inner)
                                    } else {
                                        CiteEdgeData::Term(inner)
                                    })),
                                    gv,
                                ));
                                let seq = IrSeq {
                                    formatting: text.formatting,
                                    affixes: text.affixes.clone(),
                                    quotes: renderer.quotes_if(text.quotes),
                                    display: if ctx.in_bibliography {
                                        text.display
                                    } else {
                                        None
                                    },
                                    is_wrapper: true,
                                    ..Default::default()
                                };
                                let seq_node = arena.new_node((IR::Seq(Box::new(seq)), gv));
                                seq_node.append(leaf, arena);
                                return seq_node;
                            }
                            return arena.new_node((IR::Rendered(None), GroupVars::Plain));
                        }
                        let edge = if text.text_case != TextCase::None || state.names_seen {
                            CiteEdgeData::Output
                        } else {
                            CiteEdgeData::Term
                        };
                        let content = renderer
                            .text_term(text, term_selector, plural)
                            .map(edge);
                        // Match citeproc-js (`CSL.Node.text` term branch,
                        // citeproc_commonjs.js:15521-15523): `no date` only sets `term_intended`.
                        // A group holding just that term and an unassigned `year-suffix` still
                        // renders because `year-suffix` counts as a successful variable
                        // (citeproc_commonjs.js:16098-16104, see `IR::year_suffix`), not because
                        // of any special treatment of the term.
                        let gv = GroupVars::Plain;
                        arena.new_node((IR::Rendered(content), gv))
                    }
                    TextSource::CustomTerm(ref name, form, plural) => {
                        let has_outer_wrapper = text.text_case == TextCase::None
                            && (text.affixes.is_some()
                                || text.formatting.is_some()
                                || text.quotes
                                || text.display.is_some());
                        if has_outer_wrapper {
                            if let Some(inner) =
                                renderer.text_custom_term_bare(text, name, form, plural)
                            {
                                let leaf = arena.new_node((
                                    IR::Rendered(Some(if state.names_seen {
                                        CiteEdgeData::Output(inner)
                                    } else {
                                        CiteEdgeData::Term(inner)
                                    })),
                                    GroupVars::Plain,
                                ));
                                let seq = IrSeq {
                                    formatting: text.formatting,
                                    affixes: text.affixes.clone(),
                                    quotes: renderer.quotes_if(text.quotes),
                                    display: if ctx.in_bibliography {
                                        text.display
                                    } else {
                                        None
                                    },
                                    is_wrapper: true,
                                    ..Default::default()
                                };
                                let seq_node = arena.new_node((IR::Seq(Box::new(seq)), GroupVars::Plain));
                                seq_node.append(leaf, arena);
                                return seq_node;
                            }
                            return arena.new_node((IR::Rendered(None), GroupVars::Plain));
                        }
                        let edge = if text.text_case != TextCase::None || state.names_seen {
                            CiteEdgeData::Output
                        } else {
                            CiteEdgeData::Term
                        };
                        let content = renderer
                            .text_custom_term(text, name, form, plural)
                            .map(edge);
                        arena.new_node((IR::Rendered(content), GroupVars::Plain))
                    }
                    TextSource::CustomVariable(ref name, _form) => {
                        let content = ctx
                            .reference
                            .custom(name.as_ref())
                            .filter(|v| !v.is_empty())
                            .map(|val| renderer.text_custom_variable(text, val))
                            .map(CiteEdgeData::Output);
                        let gv = GroupVars::rendered_if(content.is_some());
                        arena.new_node((IR::Rendered(content), gv))
                    }
                }
            }

            Element::Label(ref label) => {
                let var = label.variable;
                // Match citeproc-js (`attributes.js:211-240`): `<label>` does not
                // check `done_vars` for `locator`/`locator-extra`, so `<text
                // variable="locator"/><label variable="locator"/>` still renders
                // its label, while a separate duplicate `<group><label
                // variable="locator"/><text variable="locator"/></group>` is still
                // suppressed because `<text variable="locator"/>` is Missing.
                let content = if !matches!(
                    var,
                    NumberVariable::Locator | NumberVariable::LocatorExtra
                ) && state.is_suppressed_num(var)
                {
                    None
                } else {
                    let num_val = ctx.get_number(var);
                    renderer
                        .numeric_label_opt(label, num_val.as_ref())
                        .map(CiteEdgeData::from_number_variable(var, true))
                };
                arena.new_node((IR::Rendered(content), GroupVars::new()))
            }

            Element::Number(ref number) => {
                let var = number.variable;
                let content = state.maybe_suppress_num(var, |_| {
                    ctx.get_number(var)
                        .map(|val| renderer.number(number, &val))
                        .map(CiteEdgeData::Output)
                });
                if content.is_some() {
                    mark_locator_done(state, var);
                }
                let gv = GroupVars::rendered_if(content.is_some());
                arena.new_node((IR::Rendered(content), gv))
            }

            Element::Names(ref ns) => {
                let node = ns.intermediate(db, state, ctx, arena);
                state.names_seen = true;
                node
            }

            Element::Group(ref g) => sequence(
                db,
                state,
                ctx,
                arena,
                g.elements.as_ref(),
                true,
                Some(&|| IrSeq {
                    delimiter: g.delimiter.clone(),
                    formatting: g.formatting,
                    affixes: g.affixes.clone(),
                    display: g.display,
                    ..Default::default()
                }),
            ),

            Element::Date(ref dt) => {
                let var = dt.variable();
                let o: Option<NodeId> = state
                    .maybe_suppress_date(var, |state| Some(dt.intermediate(db, state, ctx, arena)));
                o.unwrap_or_else(|| arena.new_node((IR::Rendered(None), GroupVars::Missing)))
            }
        }
    }
}

impl YearSuffixHook {
    pub(crate) fn render<'c, O: OutputFormat, I: OutputFormat>(
        &self,
        ctx: &CiteContext<'c, O, I>,
        suffix_num: u32,
    ) -> IrSum<O> {
        let implicit = plain_text_element(Variable::YearSuffix);
        let (text, ugly) = match self {
            YearSuffixHook::Explicit(text) => (text, false),
            YearSuffixHook::Plain(Some(text)) => (text, true),
            YearSuffixHook::Plain(None) => (&implicit, false),
        };
        let renderer = Renderer::cite(ctx);
        let base26 = citeproc_io::utils::to_bijective_base_26(suffix_num);
        // `CSL.NumericBlob` of the year-suffix (citeproc_commonjs.js:15444-15490, :10335-10358):
        // `num` is the 0-based index `Suffixator.format` takes, `type` is `format(1)`, and the
        // blob of a date-part suppresses the delimiter before it (`UGLY_DELIMITER_SUPPRESS_HACK`).
        let info = NumericInfo {
            num: u64::from(suffix_num.saturating_sub(1)),
            kind: "b".into(),
            ugly_delimiter_suppress: ugly,
            ..Default::default()
        };
        let output = renderer
            .text_value_numeric(text, &base26, Some(info))
            .expect("base26 is not empty");
        (
            IR::Rendered(Some(CiteEdgeData::YearSuffix(output))),
            GroupVars::Important,
        )
    }
}

struct ProcWalker<'a, O, I>
where
    O: OutputFormat,
    I: OutputFormat,
{
    db: &'a dyn IrDatabase,
    state: IrState,
    ctx: &'a CiteContext<'a, O, I>,
    arena: &'a mut IrArena<O>,
}

impl<'a, O: OutputFormat, I: OutputFormat> StyleWalker for ProcWalker<'a, O, I> {
    type Output = NodeId;
    type Checker = CiteContext<'a, O, I>;
    fn get_checker(&self) -> Option<&Self::Checker> {
        Some(&self.ctx)
    }

    // Compare with Output = Option<NodeId>, where you wouldn't know the GroupVars of the child.
    fn default(&mut self) -> Self::Output {
        self.arena.new_node((IR::Rendered(None), GroupVars::Plain))
    }
    fn fold(&mut self, elements: &[Element], fold_type: WalkerFoldType) -> Self::Output {
        let renderer = Renderer::cite(&self.ctx).with_strip_periods(self.state.strip_periods());
        match fold_type {
            WalkerFoldType::Macro(text) => {
                if text.strip_periods {
                    self.state.push_strip_periods();
                }
                let node = sequence(
                    self.db,
                    &mut self.state,
                    self.ctx,
                    self.arena,
                    &elements,
                    true,
                    Some(&|| IrSeq {
                        formatting: text.formatting,
                        affixes: text.affixes.clone(),
                        display: text.display,
                        quotes: renderer.quotes_if(text.quotes),
                        // Match citeproc-js (`node_text.js:6-21`, `queue.js`):
                        // `<text macro="..."/>` expands into a container `group` blob,
                        // so `text-case` on `<text macro="..."/>` is not applied.
                        text_case: TextCase::None,
                        is_english: renderer.is_english(),
                        locale: renderer.effective_locale(),
                        strip_periods: text.strip_periods,
                        is_macro: true,
                        ..Default::default()
                    }),
                );
                if text.strip_periods {
                    self.state.pop_strip_periods();
                }
                node
            }
            WalkerFoldType::Group(group) => sequence(
                self.db,
                &mut self.state,
                self.ctx,
                self.arena,
                group.elements.as_ref(),
                true,
                Some(&|| IrSeq {
                    delimiter: group.delimiter.clone(),
                    formatting: group.formatting,
                    affixes: group.affixes.clone(),
                    display: group.display,
                    ..Default::default()
                }),
            ),
            WalkerFoldType::Layout(layout) => sequence(
                self.db,
                &mut self.state,
                self.ctx,
                self.arena,
                &layout.elements,
                false,
                None,
            ),
            WalkerFoldType::IfThen | WalkerFoldType::Else => sequence(
                self.db,
                &mut self.state,
                self.ctx,
                self.arena,
                elements,
                false,
                Some(&|| IrSeq {
                    should_inherit_delim: true,
                    ..Default::default()
                }),
            ),
            WalkerFoldType::Substitute => sequence(
                self.db,
                &mut self.state,
                self.ctx,
                self.arena,
                elements,
                false,
                None,
            ),
        }
    }

    fn date(&mut self, body_date: &BodyDate) -> Self::Output {
        let var = body_date.variable();
        let ProcWalker {
            db,
            ctx,
            ref mut state,
            ref mut arena,
            ..
        } = *self;
        let o: Option<NodeId> = state.maybe_suppress_date(var, |state| {
            Some(body_date.intermediate(db, state, ctx, arena))
        });
        o.unwrap_or_else(|| {
            self.arena
                .new_node((IR::Rendered(None), GroupVars::Missing))
        })
    }

    fn names(&mut self, names: &Names) -> Self::Output {
        let node = names.intermediate(self.db, &mut self.state, self.ctx, self.arena);
        self.state.names_seen = true;
        node
    }

    fn number(&mut self, number: &NumberElement) -> Self::Output {
        let var = number.variable;
        let Self {
            ctx, state, arena, ..
        } = self;
        let renderer = Renderer::cite(&ctx).with_strip_periods(state.strip_periods());
        let content = state.maybe_suppress_num(var, |_| {
            ctx.get_number(var)
                .map(|val| renderer.number(number, &val))
                .map(CiteEdgeData::Output)
        });
        if content.is_some() {
            mark_locator_done(state, var);
        }
        let gv = GroupVars::rendered_if(content.is_some());
        arena.new_node((IR::Rendered(content), gv))
    }

    fn text_value(&mut self, text: &TextElement, value: &SmartString) -> Self::Output {
        let renderer = Renderer::cite(&self.ctx).with_strip_periods(self.state.strip_periods());
        let content = renderer.text_value(text, value).map(CiteEdgeData::Output);
        self.arena
            .new_node((IR::Rendered(content), GroupVars::Plain))
    }
}

#[cfg(test)]
mod year_suffix_group_tests {
    use crate::db::IrDatabase;
    use crate::test::MockProcessor;
    use citeproc_db::{CiteDatabase, ClusterId, ClusterNumber};
    use citeproc_io::{Cite, Name, PersonName, Reference};
    use csl::{CslType, NameVariable};
    use std::sync::Arc;

    #[test]
    fn empty_year_suffix_keeps_its_group() {
        // Reproduces styles-repo `journal-of-management`: citeproc-js renders the "in press"
        // group of an undated item although its `<text variable="year-suffix"/>` is empty.
        let mut db = MockProcessor::new();
        let undated = |id: &str, title: &str| {
            let mut r = Reference::empty(id.into(), CslType::Book);
            r.ordinary.insert(csl::Variable::Title, title.into());
            r.name.insert(
                NameVariable::Author,
                vec![Name::Person(PersonName {
                    family: Some("Mirza".into()),
                    given: Some("Tariq".into()),
                    is_latin_cyrillic: true,
                    ..Default::default()
                })],
            );
            r
        };
        let mut other = undated("other", "Other notes");
        other.name.insert(
            NameVariable::Author,
            vec![Name::Person(PersonName {
                family: Some("Grant".into()),
                given: Some("Olivia".into()),
                is_latin_cyrillic: true,
                ..Default::default()
            })],
        );
        db.insert_references(vec![
            undated("notes", "Unpublished notes"),
            undated("drafts", "Unpublished drafts"),
            other,
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <macro name="issued-year">
                <group>
                  <text term="in press" form="long"/>
                  <text variable="year-suffix" prefix="-"/>
                </group>
              </macro>
              <citation disambiguate-add-year-suffix="true">
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=", ">
                    <names variable="author"><name form="short"/></names>
                    <text macro="issued-year"/>
                  </group>
                </layout>
              </citation>
              <bibliography>
                <layout>
                  <names variable="author"><name form="short"/></names>
                  <text macro="issued-year" prefix=" " suffix="."/>
                </layout>
              </bibliography>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![
                Cite::basic("notes"),
                Cite::basic("drafts"),
                Cite::basic("other"),
            ],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(Mirza, in press-a; Mirza, in press-b; Grant, in press)"
        );
        let bib = db.get_bibliography_map();
        assert_eq!(
            bib.get(&csl::Atom::from("other")).unwrap().as_str(),
            "Grant in press."
        );
    }

    #[test]
    fn test_empty_macro_with_names_restores_names_seen_for_following_term() {
        let mut db = MockProcessor::new();
        let mut anonymous = Reference::empty("anon".into(), CslType::ArticleJournal);
        anonymous
            .ordinary
            .insert(csl::Variable::Title, "Undated nameless note".into());
        let mut authored = Reference::empty("authored".into(), CslType::ArticleJournal);
        authored
            .ordinary
            .insert(csl::Variable::Title, "Undated authored note".into());
        authored.name.insert(
            NameVariable::Author,
            vec![Name::Person(PersonName {
                family: Some("Kato".into()),
                given: Some("Haruto".into()),
                is_latin_cyrillic: true,
                ..Default::default()
            })],
        );
        db.insert_references(vec![authored, anonymous]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0" default-locale="en-US">
              <macro name="m-contributors">
                <names variable="author">
                  <name form="short"/>
                  <substitute>
                    <text macro="m-editor-sub"/>
                  </substitute>
                </names>
              </macro>
              <macro name="m-editor-sub">
                <names variable="editor translator"/>
              </macro>
              <macro name="m-date">
                <choose>
                  <if variable="issued">
                    <date variable="issued"><date-part name="year"/></date>
                  </if>
                  <else>
                    <text term="no date" form="short" prefix="(" suffix=")"/>
                  </else>
                </choose>
              </macro>
              <citation>
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=". ">
                    <text macro="m-contributors"/>
                    <text macro="m-date"/>
                  </group>
                </layout>
              </citation>
              <bibliography>
                <layout suffix=".">
                  <group delimiter=". ">
                    <text macro="m-contributors"/>
                    <text macro="m-date"/>
                    <text variable="title"/>
                  </group>
                </layout>
              </bibliography>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("authored"), Cite::basic("anon")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        let bib = db.get_bibliography_map();
        assert_eq!(
            bib.get(&csl::Atom::from("authored")).unwrap().as_str(),
            "Kato. (n.d.). Undated authored note."
        );
        assert_eq!(
            bib.get(&csl::Atom::from("anon")).unwrap().as_str(),
            "(N.d.). Undated nameless note."
        );
    }
}
