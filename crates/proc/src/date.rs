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
use csl::{
    BodyDate, DatePart, DatePartForm, DateParts, DateVariable, DayForm, IndependentDate, Locale,
    LocalizedDate, MonthForm, NumberVariable, SortKey, YearForm,
};
#[cfg(test)]
use pretty_assertions::assert_eq;
use std::fmt::Write;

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
                    (RefIR::Seq(std::rc::Rc::new(ref_seq)), gv)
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

/// A child of a date level before it becomes a blob. The variants are the queue calls of
/// `CSL.Node.date` and `CSL.Node["date-part"]` (citeproc_commonjs.js:9890-10370), so the blobs
/// they make are the tree citeproc-js builds.
enum Piece<'a> {
    /// `append(value, <date-part token>)` (JS:10296): a leaf with the strings of the part.
    /// `clear_prefix` and `clear_suffix` are `blob.strings.prefix = ""` (JS:10230, 10279) and
    /// `blob.strings.suffix = ""` (JS:10240).
    Leaf {
        text: SmartString,
        part: &'a DatePart,
        clear_prefix: bool,
        clear_suffix: bool,
    },
    /// `append(string)` with the empty token: the era terms (JS:10301-10305) and the range
    /// delimiter (JS:10244-10246).
    Bare(SmartString),
    /// A level: `openLevel("empty")` (JS:10188), or, with `date_token`, the level of the
    /// `dateput` queue (JS:9901, 10255), which has the delimiter and the decorations of the
    /// cs:date token (`cloneToken`, JS:9898).
    Level {
        children: Vec<Piece<'a>>,
        date_token: bool,
    },
}

/// A child of the `date` level.
enum Top<'a> {
    Plain(Piece<'a>),
    /// The level of the year part: the node that year-suffix collapsing looks for.
    Year(Piece<'a>),
    /// The year-suffix `NumericBlob`, which takes the strings of the year part (JS:10341).
    YearSuffix(&'a DatePart),
}

/// What a date part renders for one date: the text and the `ad`/`bc` term that follows it
/// (JS:10146-10163).
struct DpText {
    text: SmartString,
    era: Option<SmartString>,
}

struct PieceEnv<'e, O: OutputFormat> {
    fmt: &'e O,
    is_english: bool,
    locale: Option<csl::Atom>,
    macro_strip_periods: bool,
    /// The delimiter of the cs:date token.
    delimiter: SmartString,
    /// The delimiter and the decorations of `state.tmp.date_token`, the token of the cs:date
    /// that citeproc-js built last (JS:9898); the `dateput` levels of a range have them.
    token_delimiter: SmartString,
    token_formatting: Option<Formatting>,
}

impl<'e, O: OutputFormat> PieceEnv<'e, O> {
    /// `Queue.append(string, token)` for a date-part token: the strings of the token (prefix,
    /// suffix, decorations, text-case) sit on one blob (JS:5242-5386).
    fn leaf(
        &self,
        text: &str,
        part: &DatePart,
        clear_prefix: bool,
        clear_suffix: bool,
    ) -> O::Build {
        let options = IngestOptions {
            text_case: part.text_case.unwrap_or_default(),
            is_english: self.is_english,
            locale: self.locale.clone(),
            ..Default::default()
        };
        let built = self.fmt.ingest(text, &options);
        let formatting = crate::renderer::strip_non_romanesque_font_style(text, part.formatting);
        let built = self.fmt.with_format(built, formatting);
        let mut affixes = part.affixes.clone();
        if let Some(aff) = affixes.as_mut() {
            if clear_prefix {
                aff.prefix = "".into();
            }
            if clear_suffix {
                aff.suffix = "".into();
            }
        }
        let decoded = crate::renderer::decode_affixes(affixes.as_ref());
        self.fmt.affixed(built, decoded.as_deref())
    }

    /// `Queue.append(string)` without a token.
    fn bare(&self, text: &str) -> O::Build {
        let text: SmartString = if self.macro_strip_periods {
            strip_periods_not_before_lower(text.into())
        } else {
            text.into()
        };
        let options = IngestOptions {
            is_english: self.is_english,
            locale: self.locale.clone(),
            ..Default::default()
        };
        self.fmt.ingest(&text, &options)
    }

    fn build(&self, piece: &Piece<'_>) -> O::Build {
        match piece {
            Piece::Leaf {
                text,
                part,
                clear_prefix,
                clear_suffix,
            } => self.leaf(text, part, *clear_prefix, *clear_suffix),
            Piece::Bare(text) => self.bare(text),
            Piece::Level {
                children,
                date_token,
            } => {
                let kids: Vec<O::Build> = children.iter().map(|c| self.build(c)).collect();
                if *date_token {
                    self.fmt
                        .group(kids, &self.token_delimiter, self.token_formatting)
                } else {
                    self.fmt.group(kids, "", None)
                }
            }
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

/// The cs:date that citeproc-js builds last: `state.tmp.date_token` (JS:9898) and the `dateput`
/// queue (JS:9901) are set whenever a cs:date is built, and the range code reads them at render
/// time (JS:10255). The areas are built in the order citation, bibliography (JS:3901-3907), the
/// sort of an area before its layout. A macro is expanded in place the first time a layout
/// uses it (`getMacroTarget`, JS:3009-3017), and again for every use as a sort key
/// (`build.extension`, JS:3011).
fn last_built_date(style: &csl::Style) -> Option<&BodyDate> {
    use csl::{Element, TextSource};
    struct Walk<'s> {
        style: &'s csl::Style,
        built: csl::FnvHashSet<&'s str>,
        stack: Vec<&'s str>,
        last: Option<&'s BodyDate>,
    }
    impl<'s> Walk<'s> {
        fn elements(&mut self, elements: &'s [Element], extension: bool) {
            for el in elements {
                match el {
                    Element::Date(date) => self.last = Some(&**date),
                    Element::Group(group) => self.elements(&group.elements, extension),
                    Element::Choose(choose) => {
                        let csl::Choose(first, rest, last) = &**choose;
                        for branch in std::iter::once(first).chain(rest.iter()) {
                            self.elements(&branch.1, extension);
                        }
                        self.elements(&last.0, extension);
                    }
                    Element::Names(names) => {
                        if let Some(substitute) = &names.substitute {
                            self.elements(&substitute.0, extension);
                        }
                    }
                    Element::Text(text) => {
                        if let TextSource::Macro(name) = &text.source {
                            self.macro_body(name, extension);
                        }
                    }
                    Element::Label(_) | Element::Number(_) => {}
                }
            }
        }
        fn macro_body(&mut self, name: &'s str, extension: bool) {
            if self.stack.contains(&name) || (!extension && !self.built.insert(name)) {
                return;
            }
            if let Some(body) = self.style.macros.get(name) {
                self.stack.push(name);
                self.elements(body, extension);
                self.stack.pop();
            }
        }
        fn area(&mut self, sort: Option<&'s csl::Sort>, layout: &'s csl::Layout) {
            if let Some(sort) = sort {
                for key in &sort.keys {
                    if let csl::SortSource::Macro(name) = &key.sort_source {
                        self.macro_body(name, true);
                    }
                }
            }
            self.elements(&layout.elements, false);
        }
    }
    let mut walk = Walk {
        style,
        built: Default::default(),
        stack: Vec::new(),
        last: None,
    };
    walk.area(style.citation.sort.as_ref(), &style.citation.layout);
    if let Some(bib) = &style.bibliography {
        walk.area(bib.sort.as_ref(), &bib.layout);
    }
    walk.last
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

/// `CSL.Node.date` / `CSL.Node["date-part"]` (citeproc_commonjs.js:9890-10370): the `date` level
/// holds one level per part (JS:10188), the year-suffix `NumericBlob` follows the year level
/// (JS:10357), and a range puts the end of the date into the level of the collapsing part
/// (JS:10189-10293).
fn build_parts<'c, O: OutputFormat, I: OutputFormat>(
    ctx: &GenericContext<'c, O, I>,
    arena: &mut IrArena<O>,
    var: DateVariable,
    gen_date: GenericDateBits,
    parts: &[DatePart],
    selector: Option<DateParts>,
) -> Option<Either<O>> {
    let fmt = ctx.format();
    let val = ctx.reference().date.get(&var)?.clone();
    if gen_date.sorting {
        return build_sort_parts(ctx, gen_date, parts, selector, val);
    }
    let visible: Vec<&DatePart> = parts
        .iter()
        .filter(|part| selector.map_or(true, |sel| dp_matches(part, sel)))
        .collect();
    let default_range_delim = gen_date
        .locale
        .get_simple_term(SimpleTermSelector::Misc(
            MiscTerm::YearRangeDelimiter,
            TermFormExtended::Long,
        ))
        .map(|tp| tp.singular())
        .filter(|s| !s.is_empty())
        .unwrap_or("\u{2013}");
    // A date with a year is an `IR::Seq` with a node for the year whether or not a suffix is
    // added, so that the edges of a cite, with and without the suffix, and of its reference are
    // the same (`EdgeData::Output` of each part).
    let year_node = var != DateVariable::Accessed;
    let want_year_suffix = year_node && ctx.should_add_year_suffix_hook();
    let top = plan_parts(
        ctx,
        &visible,
        &val,
        gen_date.strip_periods,
        default_range_delim,
        year_node,
        want_year_suffix,
    );
    // JS:9898, 10255: the end of a range sits in a level made from the token of the cs:date
    // that was built last, which is not the date being rendered.
    let (token_delimiter, token_formatting) = if matches!(val, DateOrRange::Range(..)) {
        match last_built_date(ctx.style()) {
            Some(BodyDate::Indep(last)) => (
                last.delimiter.clone().unwrap_or_default(),
                last.formatting,
            ),
            Some(BodyDate::Local(last)) => gen_date
                .locale
                .dates
                .get(&last.form)
                .map(|d| (d.delimiter.clone().unwrap_or_default(), d.formatting))
                .unwrap_or_default(),
            None => (
                gen_date.overall_delimiter.clone(),
                gen_date.overall_formatting,
            ),
        }
    } else {
        Default::default()
    };
    let env = PieceEnv {
        fmt,
        is_english: gen_date.is_english,
        locale: gen_date.effective_locale.clone(),
        macro_strip_periods: gen_date.strip_periods,
        delimiter: crate::renderer::decode_xml_numeric_entities(&gen_date.overall_delimiter)
            .as_ref()
            .into(),
        token_delimiter: crate::renderer::decode_xml_numeric_entities(&token_delimiter)
            .as_ref()
            .into(),
        token_formatting,
    };
    if top
        .iter()
        .any(|t| matches!(t, Top::Year(_) | Top::YearSuffix(_)))
    {
        // The year part and its suffix are siblings in the `date` level; the suffix is only
        // known once disambiguation has run, so the level is a `Seq` with a hook.
        let seq = arena.new_node((
            IR::Seq(Box::new(IrSeq {
                formatting: gen_date.overall_formatting,
                affixes: gen_date.overall_affixes.clone(),
                delimiter: if gen_date.overall_delimiter.is_empty() {
                    None
                } else {
                    Some(gen_date.overall_delimiter.clone())
                },
                display: gen_date.display,
                is_english: gen_date.is_english,
                locale: gen_date.effective_locale.clone(),
                ..Default::default()
            })),
            GroupVars::Important,
        ));
        for t in &top {
            let node = match t {
                Top::Plain(piece) | Top::Year(piece) => {
                    let built = env.build(piece);
                    if fmt.is_empty(&built) {
                        continue;
                    }
                    let edge = if matches!(t, Top::Year(_)) {
                        CiteEdgeData::Year(built)
                    } else {
                        CiteEdgeData::Output(built)
                    };
                    arena.new_node((IR::Rendered(Some(edge)), GroupVars::Important))
                }
                Top::YearSuffix(part) => {
                    let mut text = crate::helpers::plain_text_element(csl::Variable::YearSuffix);
                    text.formatting = part.formatting;
                    text.affixes = part.affixes.clone();
                    text.text_case = part.text_case.unwrap_or_default();
                    arena.new_node(IR::year_suffix(YearSuffixHook::Plain(Some(text))))
                }
            };
            seq.append(node, arena);
        }
        return Some(Either::Ir(seq));
    }
    let kids: Vec<O::Build> = top
        .iter()
        .filter_map(|t| match t {
            Top::Plain(piece) | Top::Year(piece) => Some(env.build(piece)),
            Top::YearSuffix(_) => None,
        })
        .collect();
    let level = fmt.group(kids, &env.delimiter, gen_date.overall_formatting);
    if fmt.is_empty(&level) {
        return Some(Either::Build(None));
    }
    let decoded_af = crate::renderer::decode_affixes(gen_date.overall_affixes.as_ref());
    let built = fmt.affixed(level, decoded_af.as_deref());
    let built = fmt.with_display(built, gen_date.display, true);
    Some(Either::Build(Some(built)))
}

/// The sort key of a date (`CSL.dateAsSortKey`, citeproc_commonjs.js:18925-18977).
fn build_sort_parts<'c, O: OutputFormat, I: OutputFormat>(
    ctx: &GenericContext<'c, O, I>,
    gen_date: GenericDateBits,
    parts: &[DatePart],
    selector: Option<DateParts>,
    val: DateOrRange,
) -> Option<Either<O>> {
    let fmt = ctx.format();
    let key = ctx.sort_key()?;
    let decoded_af = crate::renderer::decode_affixes(gen_date.overall_affixes.as_ref());
    // force range with zeroes on the end date if single
    let (first, second) = match val {
        DateOrRange::Single(single) => (single, Date::new(0, 0, 0)),
        DateOrRange::Range(first, second) => (first, second),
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
            let b = fmt.affixed(b, decoded_af.as_deref());
            let b = fmt.with_display(b, gen_date.display, true);
            return Some(Either::Build(Some(b)));
        }
    };
    let push_date = |builds: &mut Vec<O::Build>, date: &Date| {
        for dp in parts.iter() {
            let matches = selector.map_or(true, |sel| dp_matches(dp, sel));
            let is_filtered = !matches && key.is_macro();
            if let Some(s) = dp_render_sort_string(dp, date, key, is_filtered) {
                builds.push(fmt.text_node(s, None));
            }
        }
        // citeproc-js writes month and day of a sort key whether or not the `<date>` has a
        // part for them, as zeros (`CSL.dateAsSortKey`, citeproc_commonjs.js:18948-18973).
        let has_month = parts
            .iter()
            .any(|p| matches!(p.form, DatePartForm::Month(..)));
        let has_day = parts.iter().any(|p| matches!(p.form, DatePartForm::Day(_)));
        if !has_month && !has_day {
            builds.push(fmt.text_node("00".into(), None));
        }
        if !has_day {
            builds.push(fmt.text_node("00".into(), None));
        }
    };
    let mut builds = Vec::with_capacity(parts.len() * 2 + 1);
    push_date(&mut builds, &first);
    builds.push(fmt.plain("/"));
    push_date(&mut builds, &second);
    let level = fmt.group(builds, "", gen_date.overall_formatting);
    if fmt.is_empty(&level) {
        return Some(Either::Build(None));
    }
    let built = fmt.affixed(level, decoded_af.as_deref());
    let built = fmt.with_display(built, gen_date.display, true);
    Some(Either::Build(Some(built)))
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum WhichDelim {
    Day,
    Month,
    Year,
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
}

/// `date_object[part]`: 0 stands for a value that is not there.
fn part_value(date: &Date, which: WhichDelim) -> i64 {
    match which {
        WhichDelim::Year => date.year as i64,
        WhichDelim::Month => date.month as i64,
        WhichDelim::Day => date.day as i64,
    }
}

/// A range whose collapsing part has no start value (an input citeproc-js cannot render: it
/// either rejects it or prints a `0`) still puts the range delimiter and the end of the date
/// after the last piece of the start.
fn attach_range_to_previous<'a>(top: &mut [Top<'a>], delimiter: SmartString, dateput: Piece<'a>) {
    for t in top.iter_mut().rev() {
        if let Top::Plain(Piece::Level { children, .. }) | Top::Year(Piece::Level { children, .. }) =
            t
        {
            if let Some(i) = children
                .iter()
                .rposition(|c| matches!(c, Piece::Leaf { .. }))
            {
                if let Piece::Leaf { clear_suffix, .. } = &mut children[i] {
                    *clear_suffix = true;
                }
                children.push(Piece::Bare(delimiter));
                children.push(dateput);
                return;
            }
        }
    }
}

/// `*_end` is defined where the end has a value. An open range keeps the parts of its start,
/// as the end `[0]` of `[[1987], [0]]`.
fn end_defined_for(first: &Date, second: &Date, which: WhichDelim) -> bool {
    let open_end = second.year == 0 && second.month == 0 && second.day == 0;
    part_value(second, which) != 0 || (open_end && part_value(first, which) != 0)
}

/// `state.tmp.date_collapse_at` (JS:9945-9985): the parts, in year, month, day order, from the
/// first one whose start and end differ (`mypos` is 2 when none differs). Only the parts that are
/// in the `date` (`has_part`, indexed year, month, day) and have an end value take part.
fn collapse_parts(first: &Date, second: &Date, has_part: [bool; 3]) -> Vec<WhichDelim> {
    let dp: Vec<WhichDelim> = [WhichDelim::Year, WhichDelim::Month, WhichDelim::Day]
        .iter()
        .copied()
        .enumerate()
        .filter(|&(i, which)| end_defined_for(first, second, which) && has_part[i])
        .map(|(_, which)| which)
        .collect();
    let mypos = dp
        .iter()
        .position(|&which| part_value(first, which) != part_value(second, which))
        .unwrap_or(2);
    dp.get(mypos..).map(<[_]>::to_vec).unwrap_or_default()
}

/// JS:10190-10197: the collapse happens at the first part by which every part of `collapse_at`
/// has been executed (`donesies`); that part supplies the range delimiter.
fn collapse_ready(collapse_at: &[WhichDelim], donesies: &[WhichDelim]) -> bool {
    collapse_at.iter().all(|c| donesies.contains(c))
}

/// Runs the exec of every `cs:date-part` of the date in order (citeproc_commonjs.js:10100-10366)
/// and returns the children of the `date` level.
///
/// `date_collapse_at` (JS:9945-9985) names the parts from the first one whose start and end
/// differ. While a part is not the last of them (`donesies`, JS:10195) its end goes into the
/// `dateput` queue (JS:10261-10291); the last one puts its start, the range delimiter and the
/// whole `dateput` level into its own level (JS:10200-10256).
fn plan_parts<'a, O: OutputFormat, I: OutputFormat>(
    ctx: &GenericContext<'_, O, I>,
    visible: &[&'a DatePart],
    val: &DateOrRange,
    macro_strip_periods: bool,
    default_range_delim: &str,
    year_node: bool,
    year_suffix: bool,
) -> Vec<Top<'a>> {
    let (first, second) = match val {
        DateOrRange::Single(date) => (date, None),
        DateOrRange::Range(first, second) => (first, Some(second)),
        DateOrRange::Literal { literal, .. } => {
            // JS:10116-10119: only the year part renders the literal, straight into the `date`
            // level.
            let text: SmartString = if macro_strip_periods {
                strip_periods_not_before_lower(literal.as_str().into())
            } else {
                literal.as_str().into()
            };
            return visible
                .iter()
                .copied()
                .find(|p| matches!(p.form, DatePartForm::Year(_)))
                .map(|part| {
                    vec![Top::Plain(Piece::Leaf {
                        text,
                        part,
                        clear_prefix: false,
                        clear_suffix: false,
                    })]
                })
                .unwrap_or_default();
        }
    };

    let mut collapse_at: Vec<WhichDelim> = Vec::new();
    if let Some(second) = second {
        let has_part = |which: WhichDelim| visible.iter().any(|p| which.matches_form(&p.form));
        collapse_at = collapse_parts(first, second, [
            has_part(WhichDelim::Year),
            has_part(WhichDelim::Month),
            has_part(WhichDelim::Day),
        ]);
    }
    let end_defined = |which: WhichDelim| {
        second.map_or(false, |s| end_defined_for(first, s, which))
    };

    let range_delimiter = |part: &DatePart| -> SmartString {
        part.range_delimiter
            .as_ref()
            .filter(|rd| !rd.0.is_empty())
            .map(|rd| rd.0.clone())
            .unwrap_or_else(|| default_range_delim.into())
    };

    let mut top: Vec<Top<'a>> = Vec::new();
    let mut donesies: Vec<WhichDelim> = Vec::new();
    let mut dateput: Vec<Piece<'a>> = Vec::new();
    let mut done_year_suffix = false;
    for &part in visible {
        let which = WhichDelim::from_form(&part.form);
        donesies.push(which);
        let start = dp_render(part, ctx, first, macro_strip_periods);
        let end = second
            .filter(|_| end_defined(which))
            .and_then(|s| dp_render(part, ctx, s, macro_strip_periods));
        let leaf = |text: &SmartString, clear_prefix: bool, clear_suffix: bool| Piece::Leaf {
            text: text.clone(),
            part,
            clear_prefix,
            clear_suffix,
        };
        // A season with no month (JS:10309-10331) is a leaf of the `date` level, with the strings
        // of the month part.
        if let (Some(start), DatePartForm::Month(..)) = (&start, part.form) {
            if (13..=16).contains(&first.month) && second.map_or(true, |s| s.month == 0) {
                top.push(Top::Plain(leaf(&start.text, false, false)));
                continue;
            }
        }
        if start.is_none() && end.is_none() {
            continue;
        }
        let mut level: Vec<Piece<'a>> = Vec::new();
        if !collapse_at.is_empty() {
            let ready = collapse_ready(&collapse_at, &donesies);
            if ready {
                if let Some(end) = &end {
                    // `dateput.current.value().blobs[0].strings.prefix = ""` (JS:10227-10233) reaches the
                    // end only when it is the first child of the `dateput` level.
                    let first_child = dateput.is_empty();
                    dateput.push(leaf(&end.text, first_child, false));
                }
                let delimiter = range_delimiter(part);
                let dateput_level = Piece::Level {
                    children: std::mem::take(&mut dateput),
                    date_token: true,
                };
                collapse_at.clear();
                match &start {
                    Some(start) => {
                        level.push(leaf(&start.text, false, true));
                        level.push(Piece::Bare(delimiter));
                        level.push(dateput_level);
                    }
                    None => attach_range_to_previous(&mut top, delimiter, dateput_level),
                }
            } else {
                if let Some(start) = &start {
                    level.push(leaf(&start.text, false, false));
                }
                if collapse_at.contains(&which) {
                    if let Some(end) = &end {
                        let mut kids = vec![leaf(&end.text, true, false)];
                        if let Some(era) = &end.era {
                            kids.push(Piece::Bare(era.clone()));
                        }
                        dateput.push(Piece::Level {
                            children: kids,
                            date_token: false,
                        });
                    }
                }
            }
        } else if let Some(start) = &start {
            level.push(leaf(&start.text, false, false));
        }
        if let Some(start) = &start {
            if let Some(era) = &start.era {
                level.push(Piece::Bare(era.clone()));
            }
            let level = Piece::Level {
                children: level,
                date_token: false,
            };
            if which == WhichDelim::Year && year_node {
                top.push(Top::Year(level));
                if year_suffix && !done_year_suffix {
                    done_year_suffix = true;
                    top.push(Top::YearSuffix(part));
                }
            } else {
                top.push(Top::Plain(level));
            }
        }
    }
    top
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

#[cfg(any(kani, test))]
#[path = "kani_date_range.rs"]
mod kani_date_range;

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
    fn date_part_forms_accepted_only_by_citeproc_js_render_like_it() {
        // citeproc-js `year.numeric` zero-pads to four digits (`0033 AD`); `day.long` is an alias
        // of `day.numeric`.
        let style = |parts: &str| {
            format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
        <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
          <citation><layout><date variable="issued" delimiter=" ">{}</date></layout></citation>
        </style>"#,
                parts
            )
        };
        let reference = |y: i32| {
            let mut r = Reference::empty("r1".into(), CslType::Book);
            r.date
                .insert(DateVariable::Issued, DateOrRange::Single(Date::new(y, 3, 4)));
            r
        };
        let year_numeric = style(r#"<date-part name="year" form="numeric"/>"#);
        assert_eq!(render_single_cite(&year_numeric, reference(33)), "0033 AD");
        assert_eq!(render_single_cite(&year_numeric, reference(-50)), "0050 BC");
        assert_eq!(render_single_cite(&year_numeric, reference(1999)), "1999");
        assert_eq!(render_single_cite(&year_numeric, reference(12345)), "12345");
        let day_long = style(r#"<date-part name="day" form="long"/>"#);
        assert_eq!(render_single_cite(&day_long, reference(2004)), "4");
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
            // citeproc-js 1.4.63 (display levels write their own line breaks)
            "\n\n    <div class=\"csl-block\">2020</div>\n\n\n    <div class=\"csl-block\">Spring 2021</div>\n"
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

/// The digits of the year (`CSL.Util.Dates.year`, citeproc_commonjs.js:19283-19393).
fn render_year(date: &Date, form: YearForm) -> SmartString {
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
        // citeproc-js `year.numeric` (:19378): digits left-padded with zeros to four places.
        (YearForm::Numeric, _) => write!(s, "{:04}", year.unsigned_abs()).unwrap(),
        (YearForm::Long, _) | (YearForm::Short, false) | (YearForm::Imperial, _) => {
            write!(s, "{}", year.unsigned_abs()).unwrap()
        }
    }
    s
}

/// The `bc` or `ad` term that follows the digits of a year (citeproc_commonjs.js:10146-10163).
/// citeproc-js appends it as a leaf of its own.
fn year_era(date: &Date, form: YearForm, locale: &Locale) -> Option<SmartString> {
    let year = date.year;
    if year == 0 || (form == YearForm::Imperial && render_imperial_year(date).is_some()) {
        return None;
    }
    let (term, fallback) = if year < 0 {
        (MiscTerm::Bc, "BC")
    } else if year < 500 {
        (MiscTerm::Ad, "AD")
    } else {
        return None;
    };
    let sel = SimpleTermSelector::Misc(term, TermFormExtended::Long);
    let sel = TextTermSelector::Simple(sel);
    Some(locale.get_text_term(sel, false).unwrap_or(fallback).into())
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

/// The text of a date part for one date, and the term that follows it.
fn dp_render<'c, O: OutputFormat, I: OutputFormat>(
    part: &DatePart,
    ctx: &GenericContext<'c, O, I>,
    date: &Date,
    macro_strip_periods: bool,
) -> Option<DpText> {
    let text = dp_render_string(part, ctx, date, macro_strip_periods)?;
    let era = match part.form {
        DatePartForm::Year(form) => {
            year_era(date, form, ctx.locale()).map(|era| {
                if macro_strip_periods {
                    strip_periods_not_before_lower(era)
                } else {
                    era
                }
            })
        }
        _ => None,
    };
    Some(DpText { text, era })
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
                let s = render_year(date, form);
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
    fn strip_periods_not_before_lower_matches_citeproc_js() {
        std::assert_eq!(strip_periods_not_before_lower("5.".into()), "5");
        std::assert_eq!(strip_periods_not_before_lower("100 B.C.".into()), "100 BC");
        std::assert_eq!(strip_periods_not_before_lower("e.g.".into()), "e.g");
    }
}

/// Strings of citeproc-js 1.4.63 for the trees of `cs:date` (citeproc_commonjs.js:9890-10370).
#[cfg(test)]
mod tree_shape_tests {
    use crate::prelude::*;
    use crate::test::MockProcessor;
    use citeproc_db::{ClusterId, ClusterNumber};
    use citeproc_io::{Cite, Date, DateOrRange, Reference};
    use csl::{CslType, DateVariable};
    use std::sync::Arc;

    fn dated(id: &str, date: DateOrRange) -> Reference {
        let mut r = Reference::empty(id.into(), CslType::Book);
        r.date.insert(DateVariable::Issued, date);
        r
    }

    fn year(y: i32) -> DateOrRange {
        DateOrRange::Single(Date::new(y, 0, 0))
    }

    /// One cluster holding a cite of every reference.
    fn render(layout: &str, citation_attrs: &str, refs: Vec<Reference>) -> String {
        let ids: Vec<_> = refs.iter().map(|r| r.id.clone()).collect();
        let style = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
        <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
          <citation {}><layout delimiter="; ">{}</layout></citation>
        </style>"#,
            citation_attrs, layout
        );
        let mut db = MockProcessor::new();
        db.insert_references(refs);
        db.set_style_text(&style);
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            ids.iter().map(|id| Cite::basic(id.as_ref())).collect(),
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        db.built_cluster(ClusterId::new(1)).to_string()
    }

    fn two_of_2001() -> Vec<Reference> {
        vec![dated("a", year(2001)), dated("b", year(2001))]
    }

    const SUFFIX: &str = r#"disambiguate-add-year-suffix="true""#;

    #[test]
    fn localized_text_date_has_single_spaces() {
        let refs = vec![dated("a", DateOrRange::Single(Date::new(2024, 3, 5)))];
        assert_eq!(
            render(r#"<date variable="issued" form="text"/>"#, "", refs),
            "March 5, 2024"
        );
    }

    #[test]
    fn year_suffix_is_a_sibling_of_the_year_level_with_its_strings() {
        // `NumericBlob` strings come from the year part (JS:10341), so the affixes and the
        // decorations of the year are on the suffix too.
        assert_eq!(
            render(
                r#"<date variable="issued"><date-part name="year" prefix="[" suffix="]"/></date>"#,
                SUFFIX,
                two_of_2001()
            ),
            "[2001][a]; [2001][b]"
        );
        assert_eq!(
            render(
                r#"<date variable="issued"><date-part name="year" font-style="italic" prefix="(" suffix=")"/></date>"#,
                SUFFIX,
                two_of_2001()
            ),
            "(<i>2001</i>)(<i>a</i>); (<i>2001</i>)(<i>b</i>)"
        );
    }

    #[test]
    fn year_suffix_stays_inside_the_affixes_of_the_date() {
        assert_eq!(
            render(
                r#"<date variable="issued" prefix="[" suffix="]"><date-part name="year"/></date>"#,
                SUFFIX,
                two_of_2001()
            ),
            "[2001a]; [2001b]"
        );
        assert_eq!(
            render(
                r#"<date variable="issued" form="text" prefix="(" suffix=")"/>"#,
                SUFFIX,
                two_of_2001()
            ),
            "(2001a); (2001b)"
        );
    }

    #[test]
    fn year_suffix_gets_no_date_delimiter() {
        let refs = vec![
            dated("a", DateOrRange::Single(Date::new(2001, 5, 0))),
            dated("b", DateOrRange::Single(Date::new(2001, 5, 0))),
        ];
        assert_eq!(
            render(
                r#"<date variable="issued" delimiter="-"><date-part name="month"/><date-part name="year"/></date>"#,
                SUFFIX,
                refs
            ),
            "May-2001a; May-2001b"
        );
    }

    #[test]
    fn range_end_level_has_the_decorations_of_the_date() {
        // The end of the range sits in a level made from the cs:date token (JS:9898, 10255).
        let refs = vec![dated(
            "a",
            DateOrRange::Range(Date::new(2003, 8, 3), Date::new(2003, 8, 23)),
        )];
        assert_eq!(
            render(
                r#"<date variable="issued" font-weight="bold" delimiter=" "><date-part name="month" suffix=" "/><date-part name="day" suffix=", "/><date-part name="year"/></date>"#,
                "",
                refs
            ),
            "<b>August 3\u{2013}<b>23, </b> 2003</b>"
        );
    }

    #[test]
    fn range_of_years_takes_the_year_affixes_around_the_whole_range() {
        let refs = vec![dated(
            "a",
            DateOrRange::Range(Date::new(2001, 0, 0), Date::new(2003, 0, 0)),
        )];
        assert_eq!(
            render(
                r#"<date variable="issued"><date-part name="year" prefix="(" suffix=")"/></date>"#,
                "",
                refs
            ),
            "(2001\u{2013}2003)"
        );
    }

    #[test]
    fn range_keeps_the_era_of_the_start_after_the_range_and_drops_the_one_of_the_end() {
        // JS:10299-10306: the era of the start is appended after the whole range level, and the
        // `ready` branch never appends the era of the end.
        let refs = vec![dated(
            "a",
            DateOrRange::Range(Date::new(-150, 0, 0), Date::new(-100, 0, 0)),
        )];
        assert_eq!(
            render(
                r#"<date variable="issued"><date-part name="year" prefix="(" suffix=")"/></date>"#,
                "",
                refs
            ),
            "(150\u{2013}100) BC"
        );
    }

    #[test]
    fn season_is_a_leaf_of_the_date_level_with_the_strings_of_the_month_part() {
        let refs = vec![dated("a", DateOrRange::Single(Date::new(2021, 14, 0)))];
        assert_eq!(
            render(r#"<date variable="issued" form="text"/>"#, "", refs),
            "Summer 2021"
        );
    }
}
