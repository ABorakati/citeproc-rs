// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2018 Corporation for Digital Scholarship

use crate::prelude::*;

use crate::number::render_ordinal;
use citeproc_io::{lazy, Date, DateOrRange};
use csl::terms::*;
use csl::LocaleDate;
#[cfg(test)]
use csl::RangeDelimiter;
use csl::{
    BodyDate, DatePart, DatePartForm, DateParts, DateVariable, DayForm, IndependentDate, Locale,
    LocalizedDate, MonthForm, NumberVariable, SortKey, YearForm,
};
#[cfg(test)]
use pretty_assertions::assert_eq;
use std::fmt::Write;
use std::mem;

#[derive(Debug)]
enum Either<O: OutputFormat> {
    Build(Option<O::Build>),
    /// We will convert this to RefIR as necessary. It will only contain Outputs and
    /// YearSuffixHooks It will only contain Outputs and YearSuffixHooks.
    /// It will not be Rendered(None).
    Ir(NodeId),
}

impl<O: OutputFormat> Either<O> {
    fn into_cite_ir(self, var: DateVariable, arena: &mut IrArena<O>) -> NodeId {
        match self {
            Either::Build(opt) => {
                // Get CiteEdgeData::Accessed if it's DateVariable::Accessed
                // We guarantee below in dp_render_either that Accessed will not produce Either::Ir
                let mapper = CiteEdgeData::from_date_variable(var);
                let content = opt.map(mapper);
                let gv = GroupVars::rendered_if(content.is_some());
                arena.new_node((IR::Rendered(content), gv))
            }
            Either::Ir(node) => node,
        }
    }
}

fn to_ref_ir<F>(
    root: NodeId,
    arena: &IrArena<Markup>,
    stack: Formatting,
    ys_edge: EdgeData,
    to_edge: &F,
) -> (RefIR, GroupVars)
where
    F: Fn(Option<&CiteEdgeData<Markup>>, Formatting) -> Option<EdgeData>,
{
    struct Scope<'a, F>
    where
        F: Fn(Option<&CiteEdgeData<Markup>>, Formatting) -> Option<EdgeData>,
    {
        stack: Formatting,
        ys_edge: EdgeData,
        to_edge: &'a F,
        arena: &'a IrArena<Markup>,
    }
    let scope = Scope {
        stack,
        ys_edge,
        to_edge,
        arena,
    };
    fn walk<F>(node: NodeId, arena: &IrArena<Markup>, scope: &Scope<'_, F>) -> (RefIR, GroupVars)
    where
        F: Fn(Option<&CiteEdgeData<Markup>>, Formatting) -> Option<EdgeData>,
    {
        arena
            .get(node)
            .map(|n| n.get())
            .map(|n| match &n.0 {
                IR::Rendered(opt_build) => (
                    RefIR::Edge((scope.to_edge)(opt_build.as_ref(), scope.stack)),
                    GroupVars::Important,
                ),
                IR::YearSuffix(_ys) => (
                    RefIR::Edge(Some(scope.ys_edge.clone())),
                    GroupVars::Important,
                ),
                IR::Seq(ir_seq) => {
                    let contents: Vec<RefIR> = node
                        .children(scope.arena)
                        .map(|child_id| walk(child_id, arena, scope).0)
                        .collect();
                    let gv = GroupVars::rendered_if(!contents.is_empty());
                    let ref_seq = RefIrSeq {
                        contents,
                        formatting: ir_seq.formatting,
                        affixes: ir_seq.affixes.clone(),
                        delimiter: ir_seq.delimiter.clone(),
                        text_case: ir_seq.text_case,
                        ..Default::default()
                    };
                    (RefIR::Seq(ref_seq), gv)
                }
                _ => unreachable!(
                    "The date processing code only creates Rendered, YearSuffix and Seq."
                ),
            })
            .unwrap_or((RefIR::Edge(None), GroupVars::Missing))
    }
    walk(root, arena, &scope)
}

impl Either<Markup> {
    fn into_ref_ir(
        self,
        ctx: &RefContext<Markup>,
        arena: &mut IrArena<Markup>,
        stack: Formatting,
    ) -> (RefIR, GroupVars) {
        let fmt = ctx.format;
        let to_edge =
            |opt_cite_edge: Option<&CiteEdgeData<Markup>>, stack: Formatting| -> Option<EdgeData> {
                opt_cite_edge.map(|cite_edge| cite_edge.to_edge_data(fmt, stack))
            };
        let ys_edge = EdgeData::YearSuffixPlain;
        match self {
            Either::Build(opt) => {
                let content = opt.map(CiteEdgeData::Output);
                let edge = to_edge(content.as_ref(), stack);
                let gv = GroupVars::rendered_if(edge.is_some());
                (RefIR::Edge(edge), gv)
            }
            Either::Ir(id) => {
                // If it's Ir we'll assume there is a year suffix hook in there -- so not
                // Rendered(None), at least.
                to_ref_ir(id, arena, stack, ys_edge, &to_edge)
            }
        }
    }
}

impl<'c, O, I> Proc<'c, O, I> for BodyDate
where
    O: OutputFormat,
    I: OutputFormat,
{
    fn intermediate(
        &self,
        _db: &dyn IrDatabase,
        state: &mut IrState,
        ctx: &CiteContext<'c, O, I>,
        arena: &mut IrArena<O>,
    ) -> NodeId {
        let strip_periods = state.strip_periods();
        let (either, var) = match self {
            BodyDate::Indep(idate) => (
                intermediate_generic_indep(idate, GenericContext::Cit(ctx), arena, strip_periods),
                idate.variable,
            ),
            BodyDate::Local(ldate) => (
                intermediate_generic_local(ldate, GenericContext::Cit(ctx), arena, strip_periods),
                ldate.variable,
            ),
        };
        either
            .map(|e| e.into_cite_ir(var, arena))
            .unwrap_or_else(|| arena.new_node((IR::Rendered(None), GroupVars::rendered_if(false))))
    }
}

impl Disambiguation<Markup> for BodyDate {
    fn ref_ir(
        &self,
        _db: &dyn IrDatabase,
        ctx: &RefContext<Markup>,
        state: &mut IrState,
        stack: Formatting,
    ) -> (RefIR, GroupVars) {
        let _fmt = ctx.format;
        let strip_periods = state.strip_periods();
        let mut arena = IrArena::new();
        let (either, var) = match self {
            BodyDate::Indep(idate) => (
                intermediate_generic_indep::<Markup, Markup>(
                    idate,
                    GenericContext::Ref(ctx),
                    &mut arena,
                    strip_periods,
                ),
                idate.variable,
            ),
            BodyDate::Local(ldate) => (
                intermediate_generic_local::<Markup, Markup>(
                    ldate,
                    GenericContext::Ref(ctx),
                    &mut arena,
                    strip_periods,
                ),
                ldate.variable,
            ),
        };
        if var == DateVariable::Accessed {
            either.map(|_| (RefIR::Edge(Some(EdgeData::Accessed)), GroupVars::Important))
        } else {
            either.map(|e| e.into_ref_ir(ctx, &mut arena, stack))
        }
        .unwrap_or((RefIR::Edge(None), GroupVars::Missing))
    }
}

#[derive(Clone)]
struct GenericDateBits<'a> {
    overall_formatting: Option<Formatting>,
    overall_affixes: Option<Affixes>,
    overall_delimiter: SmartString,
    overall_text_case: TextCase,
    is_english: bool,
    effective_locale: Option<csl::Atom>,
    strip_periods: bool,
    display: Option<DisplayMode>,
    sorting: bool,
    locale: &'a Locale,
}

struct PartBuilder<'a, O: OutputFormat> {
    bits: GenericDateBits<'a>,
    acc: PartAccumulator<O>,
}

enum PartAccumulator<O: OutputFormat> {
    Builds(Vec<O::Build>),
    Seq(NodeId),
}

impl<'a, O: OutputFormat> PartBuilder<'a, O> {
    fn new(bits: GenericDateBits<'a>, len_hint: usize) -> Self {
        PartBuilder {
            bits,
            acc: PartAccumulator::Builds(Vec::with_capacity(len_hint)),
        }
    }

    fn upgrade(&mut self, arena: &mut IrArena<O>) {
        let PartBuilder {
            ref mut acc,
            ref mut bits,
        } = self;
        *acc = match acc {
            PartAccumulator::Builds(ref mut vec) => {
                let vec = mem::replace(vec, Vec::new());
                let seq_node = arena.new_node((
                    IR::Seq(IrSeq {
                        formatting: bits.overall_formatting,
                        affixes: bits.overall_affixes.clone(),
                        text_case: bits.overall_text_case,
                        is_english: bits.is_english,
                        locale: bits.effective_locale.clone(),
                        display: bits.display,
                        ..Default::default()
                    }),
                    GroupVars::Important,
                ));
                for built in vec {
                    let node = arena.new_node((
                        IR::Rendered(Some(CiteEdgeData::Output(built))),
                        GroupVars::Important,
                    ));
                    seq_node.append(node, arena);
                }
                PartAccumulator::Seq(seq_node)
            }
            _ => return,
        }
    }

    fn push_either(&mut self, arena: &mut IrArena<O>, either: Either<O>) {
        match either {
            Either::Ir(ir) => {
                self.upgrade(arena);
                match &mut self.acc {
                    PartAccumulator::Seq(ref mut seq) => {
                        seq.append(ir, arena);
                    }
                    _ => unreachable!(),
                }
            }
            Either::Build(Some(built)) => match &mut self.acc {
                PartAccumulator::Builds(ref mut vec) => {
                    vec.push(built);
                }
                PartAccumulator::Seq(seq_node) => seq_node.append(
                    arena.new_node((
                        IR::Rendered(Some(CiteEdgeData::Output(built))),
                        GroupVars::Important,
                    )),
                    arena,
                ),
            },
            Either::Build(None) => {}
        }
    }

    pub fn into_either(self, fmt: &O) -> Either<O> {
        let PartBuilder { bits, acc } = self;
        match acc {
            PartAccumulator::Builds(each) => {
                if each.is_empty() {
                    return Either::Build(None);
                }
                let mut inner = fmt.group(each, "", bits.overall_formatting);
                if bits.overall_text_case != TextCase::None {
                    let options = IngestOptions {
                        text_case: bits.overall_text_case,
                        is_english: bits.is_english,
                        locale: bits.effective_locale.clone(),
                        ..Default::default()
                    };
                    fmt.apply_text_case(&mut inner, &options);
                }
                let decoded_af = crate::renderer::decode_affixes(bits.overall_affixes.as_ref());
                // As for a group (`IrSeq::flatten_seq`): `upward()` moves one trailing space of the
                // last part's suffix up to the date's suffix (citeproc_commonjs.js:6054-6064).
                let decorated = bits
                    .overall_formatting
                    .map_or(false, |f| f != csl::Formatting::default());
                let suffix_first = decoded_af
                    .as_deref()
                    .and_then(|a| a.suffix.chars().next());
                fmt.upward_last_space(&mut inner, decorated, suffix_first);
                let built = fmt.affixed_group(inner, decoded_af.as_deref(), None, decorated);
                let built = fmt.with_display(built, bits.display, true);
                Either::Build(Some(built))
            }
            PartAccumulator::Seq(seq) => Either::Ir(seq),
        }
    }
}

impl<'a> GenericDateBits<'a> {
    fn sorting(locale: &'a Locale) -> Self {
        GenericDateBits {
            overall_delimiter: "".into(),
            overall_formatting: None,
            overall_affixes: Some(crate::sort::natural_sort::date_affixes()),
            overall_text_case: TextCase::None,
            is_english: false,
            effective_locale: None,
            strip_periods: false,
            display: None,
            sorting: true,
            locale,
        }
    }
}

fn intermediate_generic_local<'c, O, I>(
    local: &LocalizedDate,
    ctx: GenericContext<'c, O, I>,
    arena: &mut IrArena<O>,
    strip_periods: bool,
) -> Option<Either<O>>
where
    O: OutputFormat,
    I: OutputFormat,
{
    let locale = ctx.locale();
    let locale_date: &LocaleDate = locale.dates.get(&local.form)?;
    // Mirror citeproc-js (`util_datenode.js:28-67`, `CSL.Util.fixDateNode`,
    // `node_date.js`, `queue.js`): when substituting a localized `<date form="text|numeric">`
    // with the locale's `<date>` template, only `prefix`, `suffix`, `display`, `date-parts`,
    // and child `<date-part>` overrides are copied from the calling `<date>`. Formatting
    // attributes (e.g., `font-weight="normal"`) on the calling `<date form="...">` are
    // dropped (preserving any `locale_date.formatting`), and container `<date text-case="...">`
    // is not applied to child `<date-part>`s or `year-suffix`.
    let gen_date = if ctx.sort_key().is_some() {
        GenericDateBits::sorting(locale)
    } else {
        GenericDateBits {
            overall_delimiter: locale_date
                .delimiter
                .clone()
                .unwrap_or_else(Default::default),
            overall_formatting: locale_date.formatting,
            overall_affixes: local.affixes.clone(),
            overall_text_case: TextCase::None,
            is_english: ctx.is_english(),
            effective_locale: ctx.effective_locale(),
            strip_periods,
            display: if ctx.in_bibliography() {
                local.display
            } else {
                None
            },
            sorting: false,
            locale,
        }
    };
    let mut parts = Vec::with_capacity(locale_date.date_parts.len());
    for part in &locale_date.date_parts {
        let form = WhichDelim::from_form(&part.form);
        if let Some(localized) = local.date_parts.iter().find(|p| form.matches_form(&p.form)) {
            let merged_form = match (part.form, localized.form) {
                (DatePartForm::Year(base_y), DatePartForm::Year(loc_y)) => {
                    DatePartForm::Year(if localized.has_explicit_form {
                        loc_y
                    } else {
                        base_y
                    })
                }
                (DatePartForm::Month(base_m, base_sp), DatePartForm::Month(loc_m, loc_sp)) => {
                    DatePartForm::Month(
                        if localized.has_explicit_form {
                            loc_m
                        } else {
                            base_m
                        },
                        if localized.has_explicit_strip_periods {
                            loc_sp
                        } else {
                            base_sp
                        },
                    )
                }
                (DatePartForm::Day(base_d), DatePartForm::Day(loc_d)) => {
                    DatePartForm::Day(if localized.has_explicit_form {
                        loc_d
                    } else {
                        base_d
                    })
                }
                _ => part.form,
            };
            let merged_formatting = match (part.formatting, localized.formatting) {
                (Some(base), Some(loc)) => Some(csl::Formatting {
                    font_style: loc.font_style.or(base.font_style),
                    font_variant: loc.font_variant.or(base.font_variant),
                    font_weight: loc.font_weight.or(base.font_weight),
                    text_decoration: loc.text_decoration.or(base.text_decoration),
                    vertical_alignment: loc.vertical_alignment.or(base.vertical_alignment),
                }),
                (base, loc) => loc.or(base),
            };
            let merged = DatePart {
                form: merged_form,
                has_explicit_form: localized.has_explicit_form || part.has_explicit_form,
                has_explicit_strip_periods: localized.has_explicit_strip_periods
                    || part.has_explicit_strip_periods,
                // Attributes for affixes are allowed, unless cs:date calls a localized date format.
                // So localized.affixes should be ignored.
                affixes: part.affixes.clone(),
                formatting: merged_formatting,
                text_case: localized.text_case.or(part.text_case),
                range_delimiter: localized
                    .range_delimiter
                    .clone()
                    .or_else(|| part.range_delimiter.clone()),
            };
            parts.push(merged);
        } else {
            parts.push(part.clone());
        }
    }
    if gen_date.sorting {
        parts.sort_by_key(|part| part.form)
    }
    build_parts(
        &ctx,
        arena,
        local.variable,
        gen_date,
        &parts,
        Some(local.parts_selector),
    )
}

fn intermediate_generic_indep<'c, O, I>(
    indep: &IndependentDate,
    ctx: GenericContext<'c, O, I>,
    arena: &mut IrArena<O>,
    strip_periods: bool,
) -> Option<Either<O>>
where
    O: OutputFormat,
    I: OutputFormat,
{
    let locale = ctx.locale();
    let gen_date = if ctx.sort_key().is_some() {
        GenericDateBits::sorting(locale)
    } else {
        GenericDateBits {
            overall_delimiter: indep.delimiter.clone().unwrap_or_else(Default::default),
            overall_formatting: indep.formatting,
            overall_affixes: indep.affixes.clone(),
            // Match citeproc-js (`node_date.js` + `queue.js`): `<date>` is a container
            // blob so outer `<date text-case="...">` is not applied to child `<date-part>`s
            // or `year-suffix` (e.g. `2016a`, never `2016A`).
            overall_text_case: TextCase::None,
            is_english: ctx.is_english(),
            effective_locale: ctx.effective_locale(),
            strip_periods,
            display: if ctx.in_bibliography() {
                indep.display
            } else {
                None
            },
            sorting: false,
            locale,
        }
    };
    let mut parts_slice = indep.date_parts.as_slice();
    let mut parts;
    if gen_date.sorting {
        parts = indep.date_parts.clone();
        // The parts are filtered, but we're not going to be able to parse out the year if they are
        // not in order YYYY-MM-DD.
        parts.sort_by_key(|part| part.form);
        parts_slice = parts.as_slice();
    }
    build_parts(&ctx, arena, indep.variable, gen_date, parts_slice, None)
}

fn build_parts<'c, O: OutputFormat, I: OutputFormat>(
    ctx: &GenericContext<'c, O, I>,
    arena: &mut IrArena<O>,
    var: DateVariable,
    gen_date: GenericDateBits,
    parts: &[DatePart],
    selector: Option<DateParts>,
) -> Option<Either<O>> {
    let fmt = ctx.format();
    let len_hint = parts.len();
    let mut val = ctx.reference().date.get(&var)?.clone();
    let sorting = gen_date.sorting;
    let strip_periods = gen_date.strip_periods;
    if gen_date.sorting {
        // force range with zeroes on the end date if single
        val = match val {
            DateOrRange::Single(single) => DateOrRange::Range(single, Date::new(0, 0, 0)),
            _ => val,
        };
    }
    let do_single =
        |builder: &mut PartBuilder<O>, single: &Date, delim: &str, arena: &mut IrArena<O>| {
            let mut seen_one = false;
            for dp in parts.iter() {
                if let Some((_form, either)) = {
                    let matches = selector.map_or(true, |sel| dp_matches(dp, sel));
                    if sorting || matches {
                        let is_filtered =
                            !matches && ctx.sort_key().map_or(false, |k| k.is_macro());
                        dp_render_either(
                            var,
                            dp,
                            ctx.clone(),
                            arena,
                            single,
                            AffixStrip::None,
                            is_filtered,
                            strip_periods,
                        )
                    } else {
                        None
                    }
                } {
                    if seen_one && !delim.is_empty() {
                        builder.push_either(arena, Either::Build(Some(fmt.plain(delim))))
                    }
                    seen_one = true;
                    builder.push_either(arena, either);
                }
            }
            if sorting {
                // citeproc-js writes month and day of a sort key whether or not the `<date>` has a
                // part for them, as zeros (`CSL.dateAsSortKey`, citeproc_commonjs.js:18948-18973).
                let has_month = parts
                    .iter()
                    .any(|p| matches!(p.form, DatePartForm::Month(..)));
                let has_day = parts.iter().any(|p| matches!(p.form, DatePartForm::Day(_)));
                let zero = || Either::Build(Some(fmt.text_node("00".into(), None)));
                if !has_month && !has_day {
                    builder.push_either(arena, zero());
                }
                if !has_day {
                    builder.push_either(arena, zero());
                }
            }
        };
    match &val {
        DateOrRange::Single(single) => {
            let delim = gen_date.overall_delimiter.clone();
            let mut builder = PartBuilder::new(gen_date, len_hint);
            do_single(&mut builder, single, &delim, arena);
            Some(builder.into_either(fmt))
        }
        DateOrRange::Range(first, second) => {
            let sorting = gen_date.sorting;
            let delim = gen_date.overall_delimiter.clone();
            if sorting {
                let mut builder = PartBuilder::new(gen_date, len_hint);
                do_single(&mut builder, first, &delim, arena);
                builder.push_either(arena, Either::Build(Some(fmt.plain("/"))));
                do_single(&mut builder, second, &delim, arena);
                return Some(builder.into_either(fmt));
            }
            let default_range_delim = gen_date
                .locale
                .get_simple_term(SimpleTermSelector::Misc(
                    MiscTerm::YearRangeDelimiter,
                    TermFormExtended::Long,
                ))
                .map(|tp| tp.singular())
                .filter(|s| !s.is_empty())
                .unwrap_or("\u{2013}");
            let tokens = DateRangePartsIter::new(
                gen_date.sorting,
                parts,
                selector,
                first,
                second,
                default_range_delim,
            );
            let mut builder = PartBuilder::new(gen_date, len_hint);
            let mut seen_one = false;
            let mut last_rdel = false;
            for token in tokens {
                match token {
                    DateToken::RangeDelim(mut range_delim) => {
                        if sorting {
                            range_delim = "/";
                        }
                        builder.push_either(arena, Either::Build(Some(fmt.plain(range_delim))));
                        last_rdel = true;
                    }
                    DateToken::Part(date, part, strip) => {
                        if let Some((_form, either)) = dp_render_either(
                            var,
                            part,
                            ctx.clone(),
                            arena,
                            date,
                            strip,
                            false,
                            strip_periods,
                        ) {
                            if !last_rdel && seen_one && !delim.is_empty() {
                                builder.push_either(arena, Either::Build(Some(fmt.plain(&delim))))
                            }
                            last_rdel = false;
                            seen_one = true;
                            builder.push_either(arena, either);
                        }
                    }
                }
            }
            Some(builder.into_either(fmt))
        }
        DateOrRange::Literal { literal, circa: _ } => {
            let options = IngestOptions {
                text_case: gen_date.overall_text_case,
                strip_periods: gen_date.strip_periods,
                is_english: gen_date.is_english,
                locale: gen_date.effective_locale.clone(),
                ..Default::default()
            };
            let b = fmt.ingest(&literal, &options);
            let b = fmt.with_format(b, gen_date.overall_formatting);
            let decoded_af = crate::renderer::decode_affixes(gen_date.overall_affixes.as_ref());
            let b = fmt.affixed(b, decoded_af.as_deref());
            let b = fmt.with_display(b, gen_date.display, true);
            Some(Either::Build(Some(b)))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AffixStrip {
    None,
    Prefix,
    Suffix,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum DateToken<'a> {
    Part(&'a Date, &'a DatePart, AffixStrip),
    RangeDelim(&'a str),
}

struct DateRangePartsIter<'a> {
    tokens: std::vec::IntoIter<DateToken<'a>>,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
#[repr(u8)]
enum WhichDelim {
    None = 0,
    Day = 1,
    Month = 2,
    Year = 3,
}
impl WhichDelim {
    fn matches_form(&self, form: &DatePartForm) -> bool {
        *self == WhichDelim::from_form(form)
    }
    fn from_form(form: &DatePartForm) -> Self {
        match form {
            DatePartForm::Day(_) => WhichDelim::Day,
            DatePartForm::Month(..) => WhichDelim::Month,
            DatePartForm::Year(_) => WhichDelim::Year,
        }
    }
    fn diff(
        parts: &[DatePart],
        selector: Option<DateParts>,
        sorting: bool,
        first: &Date,
        second: &Date,
    ) -> Self {
        // Find the biggest differing visible date part.
        let mut max_diff = WhichDelim::None;
        for part in parts {
            let visible = selector.map_or(true, |sel| sorting || dp_matches(part, sel));
            if !visible {
                continue;
            }
            use std::cmp::max;
            match part.form {
                DatePartForm::Day(_) if first.day != second.day => {
                    max_diff = max(max_diff, WhichDelim::Day)
                }
                DatePartForm::Month(form, _) => {
                    let norm = |m: u32| match form {
                        MonthForm::Numeric | MonthForm::NumericLeadingZeros if m > 12 => 0,
                        _ => m,
                    };
                    if norm(first.month) != norm(second.month) {
                        max_diff = max(max_diff, WhichDelim::Month)
                    }
                }
                DatePartForm::Year(_) if first.year != second.year => {
                    max_diff = max(max_diff, WhichDelim::Year)
                }
                _ => {}
            }
        }
        max_diff
    }
}

fn part_has_value(part: &DatePart, date: &Date) -> bool {
    match part.form {
        DatePartForm::Day(_) => date.day != 0,
        DatePartForm::Month(form, _) => match form {
            MonthForm::Numeric | MonthForm::NumericLeadingZeros => {
                date.month > 0 && date.month <= 12
            }
            _ => date.month > 0 && date.month <= 16,
        },
        DatePartForm::Year(_) => date.year != 0,
    }
}

impl<'a> DateRangePartsIter<'a> {
    fn new(
        sorting: bool,
        parts: &'a [DatePart],
        selector: Option<DateParts>,
        first: &'a Date,
        second: &'a Date,
        default_range_delim: &'a str,
    ) -> Self {
        let mut vec = Vec::with_capacity(parts.len() * 2 + 1);

        let max_diff = WhichDelim::diff(parts, selector, sorting, first, second);
        let visible: Vec<&'a DatePart> = parts
            .iter()
            .filter(|part| {
                if let Some(selector) = selector {
                    // Don't filter out if we're sorting -- just render zeroes later
                    sorting || dp_matches(part, selector)
                } else {
                    true
                }
            })
            .collect();

        // Mirror citeproc-js (`node_datepart.js:127-231`): locate the display-order
        // span `[first_diff_idx..=last_diff_idx]` of parts `<= max_diff` that actually
        // have a non-zero value on either side.
        let diff_span = if max_diff != WhichDelim::None {
            let mut first_idx = None;
            let mut last_idx = None;
            for (i, part) in visible.iter().enumerate() {
                if WhichDelim::from_form(&part.form) <= max_diff
                    && (part_has_value(part, first) || part_has_value(part, second))
                {
                    if first_idx.is_none() {
                        first_idx = Some(i);
                    }
                    last_idx = Some(i);
                }
            }
            first_idx.zip(last_idx)
        } else {
            None
        };

        if let Some((first_diff_idx, last_diff_idx)) = diff_span {
            let first_strip_idx = (0..=last_diff_idx)
                .rev()
                .find(|&i| part_has_value(visible[i], first))
                .unwrap_or(last_diff_idx);
            let second_strip_idx = (first_diff_idx..=last_diff_idx)
                .find(|&i| part_has_value(visible[i], second))
                .unwrap_or(first_diff_idx);

            for (i, &part) in visible[..=last_diff_idx].iter().enumerate() {
                let strip = if i == first_strip_idx {
                    AffixStrip::Suffix
                } else {
                    AffixStrip::None
                };
                vec.push(DateToken::Part(first, part, strip));
            }

            let range_delim = visible[last_diff_idx]
                .range_delimiter
                .as_ref()
                .filter(|rd| !rd.0.is_empty())
                .or_else(|| {
                    visible[first_diff_idx..=last_diff_idx]
                        .iter()
                        .find(|p| max_diff.matches_form(&p.form))
                        .and_then(|p| p.range_delimiter.as_ref())
                        .filter(|rd| !rd.0.is_empty())
                })
                .map(|rd| rd.0.as_ref())
                .unwrap_or(default_range_delim);
            vec.push(DateToken::RangeDelim(range_delim));

            for (offset, &part) in visible[first_diff_idx..=last_diff_idx].iter().enumerate() {
                let i = first_diff_idx + offset;
                let strip = if i == second_strip_idx {
                    AffixStrip::Prefix
                } else {
                    AffixStrip::None
                };
                vec.push(DateToken::Part(second, part, strip));
            }

            for &part in &visible[last_diff_idx + 1..] {
                vec.push(DateToken::Part(first, part, AffixStrip::None));
            }
        } else {
            for &part in &visible {
                vec.push(DateToken::Part(first, part, AffixStrip::None));
            }
        }

        DateRangePartsIter {
            tokens: vec.into_iter(),
        }
    }
}

impl<'a> Iterator for DateRangePartsIter<'a> {
    type Item = DateToken<'a>;
    fn next(&mut self) -> Option<Self::Item> {
        self.tokens.next()
    }
}

#[test]
fn test_range_dp_sequence() {
    let parts = vec![
        DatePart {
            form: DatePartForm::Day(DayForm::Numeric),
            range_delimiter: Some(RangeDelimiter("..".into())),
            ..Default::default()
        },
        DatePart {
            form: DatePartForm::Month(MonthForm::Numeric, false),
            range_delimiter: Some(RangeDelimiter("-".into())),
            ..Default::default()
        },
        DatePart {
            form: DatePartForm::Year(YearForm::Long),
            range_delimiter: Some(RangeDelimiter(" to ".into())),
            ..Default::default()
        },
    ];

    let day = &parts[0];
    let month = &parts[1];
    let year = &parts[2];

    let first = Date::new(1998, 3, 27);
    let second = Date::new(1998, 3, 29);
    let iter = DateRangePartsIter::new(false, &parts, None, &first, &second, "\u{2013}");
    assert_eq!(
        iter.collect::<Vec<_>>(),
        vec![
            DateToken::Part(&first, day, AffixStrip::Suffix),
            DateToken::RangeDelim(".."),
            DateToken::Part(&second, day, AffixStrip::Prefix),
            DateToken::Part(&first, month, AffixStrip::None),
            DateToken::Part(&first, year, AffixStrip::None),
        ]
    );

    let first = Date::new(1998, 3, 27);
    let second = Date::new(1998, 4, 29);
    let iter = DateRangePartsIter::new(false, &parts, None, &first, &second, "\u{2013}");
    assert_eq!(
        iter.collect::<Vec<_>>(),
        vec![
            DateToken::Part(&first, day, AffixStrip::None),
            DateToken::Part(&first, month, AffixStrip::Suffix),
            DateToken::RangeDelim("-"),
            DateToken::Part(&second, day, AffixStrip::Prefix),
            DateToken::Part(&second, month, AffixStrip::None),
            DateToken::Part(&first, &parts[2], AffixStrip::None),
        ]
    );

    // Same-year range with date-parts="year" must collapse to a single year without range delimiter.
    let first = Date::new(2020, 3, 10);
    let second = Date::new(2020, 3, 14);
    let iter = DateRangePartsIter::new(
        false,
        &parts,
        Some(DateParts::Year),
        &first,
        &second,
        "\u{2013}",
    );
    assert_eq!(
        iter.collect::<Vec<_>>(),
        vec![DateToken::Part(&first, year, AffixStrip::None)]
    );

    // Same-year, same-month range with date-parts="year-month" also collapses cleanly.
    let iter = DateRangePartsIter::new(
        false,
        &parts,
        Some(DateParts::YearMonth),
        &first,
        &second,
        "\u{2013}",
    );
    assert_eq!(
        iter.collect::<Vec<_>>(),
        vec![
            DateToken::Part(&first, month, AffixStrip::None),
            DateToken::Part(&first, year, AffixStrip::None),
        ]
    );

    // Same-year, different-month range with date-parts="year-month" keeps the month range delimiter.
    let second_apr = Date::new(2020, 4, 14);
    let iter = DateRangePartsIter::new(
        false,
        &parts,
        Some(DateParts::YearMonth),
        &first,
        &second_apr,
        "\u{2013}",
    );
    assert_eq!(
        iter.collect::<Vec<_>>(),
        vec![
            DateToken::Part(&first, month, AffixStrip::Suffix),
            DateToken::RangeDelim("-"),
            DateToken::Part(&second_apr, month, AffixStrip::Prefix),
            DateToken::Part(&first, year, AffixStrip::None),
        ]
    );
}

#[test]
fn test_same_year_localized_range_collapses() {
    use crate::test::MockProcessor;
    use citeproc_db::{ClusterId, ClusterNumber};
    use citeproc_io::{Cite, Reference};
    use csl::CslType;
    use std::sync::Arc;

    let mut db = MockProcessor::new();
    let mut refr = Reference::empty("zinc-range-1".into(), CslType::PaperConference);
    refr.date.insert(
        DateVariable::Issued,
        DateOrRange::Range(Date::new(2020, 3, 10), Date::new(2020, 3, 14)),
    );
    db.insert_references(vec![refr]);
    db.set_style_text(
        r#"<?xml version="1.0" encoding="utf-8"?>
        <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
          <citation>
            <layout>
              <date variable="issued" form="text" date-parts="year"/>
            </layout>
          </citation>
        </style>"#,
    );
    db.init_clusters(vec![(
        ClusterId::new(1),
        ClusterNumber::InText(1),
        vec![Cite::basic("zinc-range-1")],
    )]);
    db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
    let out = db.built_cluster(ClusterId::new(1));
    assert_eq!(out.as_str(), "2020");
}

#[cfg(test)]
mod phase6_date_tests {
    use crate::prelude::*;
    use crate::test::MockProcessor;
    use citeproc_db::{ClusterId, ClusterNumber};
    use citeproc_io::{Cite, Date, DateOrRange, Reference};
    use csl::{CslType, DateVariable};
    use std::sync::Arc;

    fn render_single_cite(style: &str, refr: Reference) -> String {
        let id = refr.id.clone();
        let mut db = MockProcessor::new();
        db.insert_references(vec![refr]);
        db.set_style_text(style);
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic(id.as_ref())],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        db.built_cluster(ClusterId::new(1)).to_string()
    }

    #[test]
    fn mdy_dmy_ymd_and_missing_day_date_ranges() {
        let mdy_style = r#"<?xml version="1.0" encoding="utf-8"?>
        <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
          <citation>
            <layout>
              <date variable="issued" form="text"/>
            </layout>
          </citation>
        </style>"#;

        // MDY same-month
        let mut r = Reference::empty("r1".into(), CslType::Book);
        r.date.insert(
            DateVariable::Issued,
            DateOrRange::Range(Date::new(2003, 8, 3), Date::new(2003, 8, 23)),
        );
        assert_eq!(render_single_cite(mdy_style, r), "August 3\u{2013}23, 2003");

        // MDY same-year, different-month
        let mut r = Reference::empty("r2".into(), CslType::Book);
        r.date.insert(
            DateVariable::Issued,
            DateOrRange::Range(Date::new(2003, 8, 3), Date::new(2003, 10, 23)),
        );
        assert_eq!(
            render_single_cite(mdy_style, r),
            "August 3\u{2013}October 23, 2003"
        );

        // MDY cross-year
        let mut r = Reference::empty("r3".into(), CslType::Book);
        r.date.insert(
            DateVariable::Issued,
            DateOrRange::Range(Date::new(2003, 8, 3), Date::new(2004, 10, 23)),
        );
        assert_eq!(
            render_single_cite(mdy_style, r),
            "August 3, 2003\u{2013}October 23, 2004"
        );

        // MDY missing-day range
        let mut r = Reference::empty("r4".into(), CslType::Book);
        r.date.insert(
            DateVariable::Issued,
            DateOrRange::Range(Date::new(2003, 8, 0), Date::new(2003, 10, 0)),
        );
        assert_eq!(
            render_single_cite(mdy_style, r),
            "August\u{2013}October 2003"
        );

        // MDY asymmetric missing-day range
        let mut r = Reference::empty("r5".into(), CslType::Book);
        r.date.insert(
            DateVariable::Issued,
            DateOrRange::Range(Date::new(2003, 8, 0), Date::new(2003, 10, 23)),
        );
        assert_eq!(
            render_single_cite(mdy_style, r),
            "August\u{2013}October 23, 2003"
        );

        // DMY with delimiter=" " and missing day (must not emit spurious leading space)
        let dmy_style = r#"<?xml version="1.0" encoding="utf-8"?>
        <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
          <citation>
            <layout>
              <date variable="issued" delimiter=" ">
                <date-part name="day"/>
                <date-part name="month"/>
                <date-part name="year"/>
              </date>
            </layout>
          </citation>
        </style>"#;

        let mut r = Reference::empty("r6".into(), CslType::Book);
        r.date.insert(
            DateVariable::Issued,
            DateOrRange::Range(Date::new(2003, 8, 3), Date::new(2003, 10, 23)),
        );
        assert_eq!(
            render_single_cite(dmy_style, r),
            "3 August\u{2013}23 October 2003"
        );

        let mut r = Reference::empty("r7".into(), CslType::Book);
        r.date.insert(
            DateVariable::Issued,
            DateOrRange::Range(Date::new(2003, 8, 0), Date::new(2003, 10, 0)),
        );
        assert_eq!(
            render_single_cite(dmy_style, r),
            "August\u{2013}October 2003"
        );

        // ISO YMD with delimiter="-"
        let ymd_style = r#"<?xml version="1.0" encoding="utf-8"?>
        <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
          <citation>
            <layout>
              <date variable="issued" delimiter="-">
                <date-part name="year"/>
                <date-part name="month" form="numeric-leading-zeros"/>
                <date-part name="day" form="numeric-leading-zeros"/>
              </date>
            </layout>
          </citation>
        </style>"#;

        let mut r = Reference::empty("r8".into(), CslType::Book);
        r.date.insert(
            DateVariable::Issued,
            DateOrRange::Range(Date::new(2003, 8, 3), Date::new(2004, 10, 23)),
        );
        assert_eq!(
            render_single_cite(ymd_style, r),
            "2003-08-03\u{2013}2004-10-23"
        );

        let mut r = Reference::empty("r9".into(), CslType::Book);
        r.date.insert(
            DateVariable::Issued,
            DateOrRange::Range(Date::new(2003, 8, 3), Date::new(2003, 10, 23)),
        );
        assert_eq!(
            render_single_cite(ymd_style, r),
            "2003-08-03\u{2013}10-23"
        );

        // Prefix-delimited CJK/Nordic YMD (second's first diff part strips prefix="-")
        let ymd_prefix_style = r#"<?xml version="1.0" encoding="utf-8"?>
        <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
          <citation>
            <layout>
              <date variable="issued">
                <date-part name="year"/>
                <date-part name="month" form="numeric-leading-zeros" prefix="-"/>
                <date-part name="day" form="numeric-leading-zeros" prefix="-"/>
              </date>
            </layout>
          </citation>
        </style>"#;

        let mut r = Reference::empty("r10".into(), CslType::Book);
        r.date.insert(
            DateVariable::Issued,
            DateOrRange::Range(Date::new(2003, 8, 3), Date::new(2003, 10, 23)),
        );
        assert_eq!(
            render_single_cite(ymd_prefix_style, r),
            "2003-08-03\u{2013}10-23"
        );

        // Open year range
        let mut r = Reference::empty("r11".into(), CslType::Book);
        r.date.insert(
            DateVariable::Issued,
            DateOrRange::Range(Date::new(1987, 0, 0), Date::new(0, 0, 0)),
        );
        assert_eq!(render_single_cite(mdy_style, r), "1987\u{2013}");
    }

    #[test]
    fn date_ad_threshold_short_year_locale_delim_display_and_text_case_scope() {
        let style = r#"<?xml version="1.0" encoding="utf-8"?>
        <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
          <locale>
            <terms>
              <term name="ad">AD</term>
              <term name="year-range-delimiter">/</term>
            </terms>
          </locale>
          <citation>
            <layout delimiter=" | ">
              <date variable="issued">
                <date-part name="year"/>
              </date>
              <date variable="original-date">
                <date-part name="year" form="short"/>
              </date>
              <date variable="accessed" prefix="seen " text-case="uppercase">
                <date-part name="month"/>
                <date-part name="year" prefix=" "/>
              </date>
            </layout>
          </citation>
          <bibliography>
            <layout>
              <date variable="accessed" display="block">
                <date-part name="year"/>
              </date>
              <date variable="event-date" display="block">
                <date-part name="year"/>
              </date>
            </layout>
          </bibliography>
        </style>"#;

        let mut r1 = Reference::empty("r1".into(), CslType::Book);
        r1.date
            .insert(DateVariable::Issued, DateOrRange::Single(Date::new(499, 0, 0)));
        r1.date.insert(
            DateVariable::OriginalDate,
            DateOrRange::Single(Date::new(1000, 0, 0)),
        );
        r1.date.insert(
            DateVariable::Accessed,
            DateOrRange::Single(Date::new(2020, 5, 0)),
        );
        r1.date.insert(
            DateVariable::EventDate,
            DateOrRange::Literal {
                literal: "Spring 2021".into(),
                circa: false,
            },
        );

        let mut r2 = Reference::empty("r2".into(), CslType::Book);
        r2.date.insert(
            DateVariable::Issued,
            DateOrRange::Range(Date::new(500, 0, 0), Date::new(999, 0, 0)),
        );

        let mut db = MockProcessor::new();
        db.insert_references(vec![r1, r2]);
        db.set_style_text(style);
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("r1"), Cite::basic("r2")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));

        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "499AD00seen May 2020 | 500/999"
        );
        let bib = db.get_bibliography_map();
        assert_eq!(
            bib.get(&csl::Atom::from("r1")).unwrap().as_str(),
            "<div class=\"csl-block\">2020</div><div class=\"csl-block\">Spring 2021</div>"
        );
    }

    #[test]
    fn localized_date_drops_calling_formatting_and_indep_date_does_not_uppercase_year_suffix() {
        let style = r#"<?xml version="1.0" encoding="utf-8"?>
        <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
          <citation disambiguate-add-year-suffix="true">
            <layout delimiter=" | ">
              <group font-weight="bold">
                <date variable="issued" form="text" date-parts="year" font-weight="normal"/>
              </group>
              <date variable="issued" text-case="uppercase" prefix=" / ">
                <date-part name="year"/>
              </date>
            </layout>
          </citation>
        </style>"#;

        let mut r1 = Reference::empty("r1".into(), CslType::Book);
        r1.date
            .insert(DateVariable::Issued, DateOrRange::Single(Date::new(2016, 0, 0)));
        let mut r2 = Reference::empty("r2".into(), CslType::Book);
        r2.date
            .insert(DateVariable::Issued, DateOrRange::Single(Date::new(2016, 0, 0)));

        let mut db = MockProcessor::new();
        db.insert_references(vec![r1, r2]);
        db.set_style_text(style);
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("r1"), Cite::basic("r2")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));

        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "<b>2016a</b> / 2016 | <b>2016b</b> / 2016"
        );
    }
}

fn dp_matches(part: &DatePart, selector: DateParts) -> bool {
    match part.form {
        DatePartForm::Day(_) => selector == DateParts::YearMonthDay,
        DatePartForm::Month(..) => selector != DateParts::Year,
        DatePartForm::Year(_) => true,
    }
}

fn dp_render_either<'c, O: OutputFormat, I: OutputFormat>(
    var: DateVariable,
    part: &DatePart,
    ctx: GenericContext<'c, O, I>,
    arena: &mut IrArena<O>,
    date: &Date,
    strip: AffixStrip,
    is_filtered: bool,
    macro_strip_periods: bool,
) -> Option<(DatePartForm, Either<O>)> {
    let fmt = ctx.format();
    if let Some(key) = ctx.sort_key() {
        let string = dp_render_sort_string(part, date, key, is_filtered);
        return string.map(|s| (part.form, Either::Build(Some(fmt.text_node(s, None)))));
    }
    let string = dp_render_string(part, &ctx, date, macro_strip_periods);
    string
        .map(|s| {
            let mut affixes = part.affixes.clone();
            if let Some(ref mut aff) = affixes {
                match strip {
                    AffixStrip::None => {}
                    AffixStrip::Prefix => aff.prefix = "".into(),
                    AffixStrip::Suffix => aff.suffix = "".into(),
                }
            }
            let part_text_case = part.text_case.unwrap_or_default();
            let options = IngestOptions {
                text_case: part_text_case,
                is_english: ctx.is_english(),
                locale: ctx.effective_locale(),
                ..Default::default()
            };
            let eff_part_formatting =
                crate::renderer::strip_non_romanesque_font_style(&s, part.formatting);
            if let DatePartForm::Year(_) = part.form {
                if var == DateVariable::Accessed {
                    let b = if part_text_case != TextCase::None {
                        let b = fmt.ingest(&s, &options);
                        let b = fmt.with_format(b, eff_part_formatting);
                        fmt.affixed(b, affixes.as_ref())
                    } else {
                        fmt.affixed_text(s, eff_part_formatting, affixes.as_ref())
                    };
                    Either::Build(Some(b))
                } else {
                    let b = if part_text_case != TextCase::None {
                        fmt.ingest(&s, &options)
                    } else {
                        fmt.plain(&s)
                    };
                    let seq = arena.new_node((
                        IR::Seq(IrSeq {
                            affixes,
                            formatting: eff_part_formatting,
                            ..Default::default()
                        }),
                        GroupVars::Important,
                    ));
                    let year_part = IR::Rendered(Some(CiteEdgeData::Year(b)));
                    // Important because we got it from a date variable.
                    let year_node = arena.new_node((year_part, GroupVars::Important));
                    seq.append(year_node, arena);
                    // Why not move this if branch up and emit Either::Build?
                    //
                    // We don't emit Either::Build for normal date vars with
                    // ctx.should_add_year_suffix_hook, because otherwise there is a mismatch
                    // between the edges produced by {cite with year-suffix not filled} and RefIR,
                    // specifically when affixes are nonzero. Like: ["(", "1986", ")"] vs
                    // ["(1986)"]
                    if ctx.should_add_year_suffix_hook() {
                        let suffix = arena.new_node(IR::year_suffix(YearSuffixHook::Plain));
                        seq.append(suffix, arena);
                    }
                    Either::Ir(seq)
                }
            } else {
                let b = fmt.ingest(&s, &options);
                let b = fmt.with_format(b, eff_part_formatting);
                let b = fmt.affixed(b, affixes.as_ref());
                Either::Build(Some(b))
            }
        })
        .map(|x| (part.form, x))
}

fn dp_render_sort_string(
    part: &DatePart,
    date: &Date,
    _key: &SortKey,
    is_filtered: bool,
) -> Option<SmartString> {
    match part.form {
        DatePartForm::Year(_) => Some(smart_format!(
            "{}_",
            citeproc_unicode::encode_sort_year(date.year)
        )),
        DatePartForm::Month(..) => {
            // citeproc-js `CSL.dateAsSortKey` (citeproc_commonjs.js:18955-18973): a date part that is
            // not in the `<date>`'s date-parts is still emitted as the zero value, so
            // `date-parts="year"` keys have the same width as full-date keys.
            if is_filtered {
                return Some("00".into());
            }
            // Sort strings do not compare seasons
            if date.month > 0 && date.month <= 12 {
                Some(smart_format!("{:02}", date.month))
            } else {
                Some("00".into())
            }
        }
        DatePartForm::Day(_) => {
            if is_filtered {
                return Some("00".into());
            }
            if date.day > 0 {
                Some(smart_format!("{:02}", date.day))
            } else {
                Some("00".into())
            }
        }
    }
}

fn render_imperial_year(date: &Date) -> Option<SmartString> {
    if date.year <= 0 {
        return None;
    }
    let m = if date.month >= 1 && date.month <= 12 {
        date.month
    } else {
        1
    };
    let d = if date.day >= 1 && date.day <= 31 {
        date.day
    } else {
        1
    };
    let ymd = (date.year as i64) * 10_000 + (m as i64) * 100 + (d as i64);
    let (era, offset) = if ymd >= 2019_05_01 {
        ("令和", 2018)
    } else if ymd >= 1989_01_08 {
        ("平成", 1988)
    } else if ymd >= 1926_12_25 {
        ("昭和", 1925)
    } else if ymd >= 1912_07_30 {
        ("大正", 1911)
    } else if ymd >= 1868_09_08 {
        ("明治", 1867)
    } else {
        return None;
    };
    Some(smart_format!("{}{}", era, date.year - offset))
}

fn render_year(date: &Date, form: YearForm, locale: &Locale) -> SmartString {
    let year = date.year;
    let mut s = SmartString::new();
    if year == 0 {
        // Open year range
        return s;
    }
    if form == YearForm::Imperial {
        if let Some(imp) = render_imperial_year(date) {
            return imp;
        }
    }
    // Only do short form ('07) for four-digit years (>= 1000)
    match (form, year >= 1000) {
        (YearForm::Short, true) => write!(s, "{:02}", year.unsigned_abs() % 100).unwrap(),
        (YearForm::Long, _) | (YearForm::Short, false) | (YearForm::Imperial, _) => {
            write!(s, "{}", year.unsigned_abs()).unwrap()
        }
    }
    if year < 0 {
        let sel = SimpleTermSelector::Misc(MiscTerm::Bc, TermFormExtended::Long);
        let sel = TextTermSelector::Simple(sel);
        if let Some(bc) = locale.get_text_term(sel, false) {
            s.push_str(bc);
        } else {
            s.push_str("BC");
        }
    } else if year < 500 {
        let sel = SimpleTermSelector::Misc(MiscTerm::Ad, TermFormExtended::Long);
        let sel = TextTermSelector::Simple(sel);
        if let Some(ad) = locale.get_text_term(sel, false) {
            s.push_str(ad);
        } else {
            s.push_str("AD");
        }
    }
    s
}

/// Mirrors citeproc-js `queue.js:290-292` (`blob.blobs.replace(/\.([^a-z]|$)/g, "$1")`)
/// when `strip-periods="true"` is active from an enclosing `<text macro="..." strip-periods="true"/>`.
fn strip_periods_not_before_lower(s: SmartString) -> SmartString {
    if !s.contains('.') {
        return s;
    }
    let mut out = SmartString::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '.' && !matches!(chars.peek(), Some('a'..='z')) {
            continue;
        }
        out.push(c);
    }
    out
}

fn dp_render_string<'c, O: OutputFormat, I: OutputFormat>(
    part: &DatePart,
    ctx: &GenericContext<'c, O, I>,
    date: &Date,
    macro_strip_periods: bool,
) -> Option<SmartString> {
    let locale = ctx.locale();
    match part.form {
        DatePartForm::Year(form) => {
            if date.year == 0 {
                None
            } else {
                let s = render_year(date, form, ctx.locale());
                Some(if macro_strip_periods {
                    strip_periods_not_before_lower(s)
                } else {
                    s
                })
            }
        }
        DatePartForm::Month(form, strip_periods) => match form {
            MonthForm::Numeric if date.month >= 1 && date.month <= 12 => {
                Some(smart_format!("{}", date.month))
            }
            MonthForm::NumericLeadingZeros if date.month >= 1 && date.month <= 12 => {
                Some(smart_format!("{:02}", date.month))
            }
            _ => {
                if date.month == 0 {
                    return None;
                }
                // Match citeproc-js (`node_datepart.js`): seasons (`13..=16`) always render
                // as localized season terms even when `<date-part name="month"/>` requests
                // `numeric` or `numeric-leading-zeros`, and `short` falls back to `long`
                // in the active locale via `get_gendered_term`.
                let term_form = match form {
                    MonthForm::Short => MonthForm::Short,
                    _ => MonthForm::Long,
                };
                let sel = GenderedTermSelector::from_month_u32(date.month, term_form)?;
                let string: SmartString = locale
                    .get_gendered_term(sel)
                    .map(|gt| gt.0.singular().into())
                    .unwrap_or_else(|| {
                        let fallback = if term_form == MonthForm::Short {
                            MONTHS_SHORT
                        } else {
                            MONTHS_LONG
                        };
                        fallback
                            .get(date.month as usize)
                            .copied()
                            .unwrap_or("undefined")
                            .into()
                    });
                Some(if strip_periods || macro_strip_periods {
                    lazy::lazy_replace_char_owned(string, '.', "")
                } else {
                    string
                })
            }
        },
        DatePartForm::Day(form) => match form {
            _ if date.day == 0 => None,
            DayForm::NumericLeadingZeros => Some(smart_format!("{:02}", date.day)),
            DayForm::Ordinal
                if !locale
                    .options_node
                    .limit_day_ordinals_to_day_1
                    .unwrap_or(false)
                    || date.day == 1 =>
            {
                use citeproc_io::NumericToken;
                // The 'target noun' is the month term.
                MonthTerm::from_u32(date.month)
                    .map(|month| locale.get_month_gender(month))
                    .map(|gender| {
                        // the specific number variable does not matter as the tokens do not
                        // contain any hyphens to pick \u{2013} for
                        let s = render_ordinal(
                            &[NumericToken::Num(date.day)],
                            locale,
                            NumberVariable::Number,
                            None,
                            gender,
                            false,
                        );
                        if macro_strip_periods {
                            strip_periods_not_before_lower(s)
                        } else {
                            s
                        }
                    })
            }
            // Numeric or ordinal with limit-day-ordinals-to-day-1
            _ => Some(smart_format!("{}", date.day)),
        },
    }
}

// Some fallbacks so we don't have to panic so much if en-US is absent.

const MONTHS_SHORT: &[&str] = &[
    "undefined",
    "Jan",
    "Feb",
    "Mar",
    "Apr",
    "May",
    "Jun",
    "Jul",
    "Aug",
    "Sep",
    "Oct",
    "Nov",
    "Dec",
    "Spring",
    "Summer",
    "Autumn",
    "Winter",
];

const MONTHS_LONG: &[&str] = &[
    "undefined",
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
    "Spring",
    "Summer",
    "Autumn",
    "Winter",
];

#[cfg(test)]
mod phase8_date_tests {
    use super::*;

    #[test]
    fn empty_range_delimiter_falls_back_to_default() {
        let parts = vec![
            DatePart {
                form: DatePartForm::Day(DayForm::Numeric),
                range_delimiter: Some(RangeDelimiter("".into())),
                ..Default::default()
            },
            DatePart {
                form: DatePartForm::Month(MonthForm::Long, false),
                range_delimiter: Some(RangeDelimiter("".into())),
                ..Default::default()
            },
            DatePart {
                form: DatePartForm::Year(YearForm::Long),
                range_delimiter: Some(RangeDelimiter("".into())),
                ..Default::default()
            },
        ];
        let first = Date::new(2021, 9, 14);
        let second = Date::new(2021, 9, 17);
        let tokens: Vec<_> =
            DateRangePartsIter::new(false, &parts, None, &first, &second, "-").collect();
        assert!(tokens.contains(&DateToken::RangeDelim("-")));
    }

    #[test]
    fn strip_periods_not_before_lower_matches_citeproc_js() {
        std::assert_eq!(strip_periods_not_before_lower("5.".into()), "5");
        std::assert_eq!(strip_periods_not_before_lower("100 B.C.".into()), "100 BC");
        std::assert_eq!(strip_periods_not_before_lower("e.g.".into()), "e.g");
    }
}
