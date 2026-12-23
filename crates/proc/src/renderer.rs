use crate::cite_context::RenderContext;
use crate::number::{arabic_number, render_ordinal, roman_lower, roman_representable};
use crate::prelude::*;
use citeproc_io::output::queue::NumericInfo;
use citeproc_io::output::LocalizedQuotes;
use citeproc_io::{Name, NumericToken, NumericValue, Reference};
use csl::{
    Features, GenderedTermSelector, LabelElement, Lang, Locale, LocatorType, NameLabel,
    NameVariable, NumberElement, NumberVariable, NumericForm, PageRangeFormat, Plural,
    RoleTermSelector, SortKey, StandardVariable, Style, TextElement, TextTermSelector, Variable,
    VariableForm,
};

use crate::choose::CondChecker;
use citeproc_io::DateOrRange;
use csl::{AnyVariable, DateVariable};
use csl::{CslType, DisplayMode, Position};
use std::borrow::Cow;

#[derive(Clone)]
pub enum GenericContext<'a, O: OutputFormat, I: OutputFormat = O> {
    Ref(&'a RefContext<'a, O>),
    Cit(&'a CiteContext<'a, O, I>),
}

macro_rules! forward_inner {
    {$($vis:vis fn $name:ident(&self $(, $arg:ident : $ty:ty)* $(,)?) -> $ret:ty; )+ } => {
        $(
            fn $name(&self$(, $arg : $ty)*) -> $ret {
                match self {
                    GenericContext::Ref(r) => r.$name($($arg),*),
                    GenericContext::Cit(c) => c.$name($($arg),*),
                }
            }
        )+
    };
}

impl<'a, O: OutputFormat, I: OutputFormat> RenderContext for GenericContext<'a, O, I> {
    forward_inner! {
        fn style(&self) -> &Style;
        fn reference(&self) -> &Reference;
        fn locale(&self) -> &Locale;
        fn cite_lang(&self) -> Option<&Lang>;
        fn get_number(&self, var: NumberVariable) -> Option<NumericValue<'_>>;
        fn get_ordinary(&self, var: Variable, form: VariableForm) -> Option<Cow<'_, str>>;
        fn get_name(&self, var: NameVariable) -> Option<&[Name]>;
    }
}

impl<'a, O: OutputFormat, I: OutputFormat> CondChecker for GenericContext<'a, O, I> {
    forward_inner! {
        fn has_variable(&self, var: AnyVariable) -> bool;
        fn is_numeric(&self, var: AnyVariable) -> bool;
        fn is_multiple(&self, var: AnyVariable) -> bool;
        fn is_plural(&self, var: NameVariable) -> bool;
        fn context_matches(&self, ctx: csl::Context) -> bool;
        fn matches_jurisdiction(&self, j: &str) -> bool;
        fn matches_country(&self, c: &str) -> bool;
        fn matches_court_class(&self, cc: &str) -> bool;
        fn matches_locale(&self, loc: &str) -> bool;
        fn matches_number_cond(&self, n: &str) -> bool;
        fn matches_page_cond(&self, p: &str) -> bool;
        fn is_disambiguate(&self, current_count: u32) -> bool;
        fn csl_type(&self) -> CslType;
        fn locator_type(&self) -> Option<LocatorType>;
        fn get_date(&self, dvar: DateVariable) -> Option<&DateOrRange>;
        fn position(&self) -> Option<Position>;
        fn features(&self) -> &Features;
        fn has_year_only(&self, dvar: DateVariable) -> bool;
        fn has_month_or_season(&self, dvar: DateVariable) -> bool;
        fn has_day(&self, dvar: DateVariable) -> bool;
        fn custom_type(&self) -> Option<&str>;
        fn get_custom_variable(&self, name: &str) -> Option<&str>;
        fn fast_cond_state(&self) -> Option<([u64; 4], u64)>;
    }
}

impl<'a, O: OutputFormat, I: OutputFormat> GenericContext<'a, O, I> {
    pub fn sort_key(&self) -> Option<&SortKey> {
        match self {
            GenericContext::Cit(ctx) => ctx.sort_key.as_ref(),
            GenericContext::Ref(_ctx) => None,
        }
    }

    /// https://docs.citationstyles.org/en/stable/specification.html#non-english-items
    #[inline]
    pub fn is_english(&self) -> bool {
        match self {
            GenericContext::Cit(c) => c.is_english,
            GenericContext::Ref(r) => r.is_english,
        }
    }

    /// Effective BCP-47 locale tag for locale-aware Unicode case conversion:
    /// item `language` if present, else style `default-locale`, else active locale tag.
    #[inline]
    pub fn effective_locale(&self) -> Option<csl::Atom> {
        match self {
            GenericContext::Cit(c) => c.effective_locale.clone(),
            GenericContext::Ref(r) => r.effective_locale.clone(),
        }
    }

    /// For setting display="X" on elements, where this should only take effect in the
    /// bibliography.
    pub fn in_bibliography(&self) -> bool {
        match self {
            GenericContext::Cit(ctx) => ctx.in_bibliography,
            // Do not say "we're in a bibliography" if you're generating RefIR for cites to match
            // against.
            GenericContext::Ref(_ctx) => false,
        }
    }

    pub fn format(&self) -> &O {
        match self {
            GenericContext::Cit(ctx) => &ctx.format,
            GenericContext::Ref(ctx) => ctx.format,
        }
    }

    pub fn should_add_year_suffix_hook(&self) -> bool {
        let (enabled, precomputed) = match self {
            GenericContext::Cit(ctx) => (
                ctx.style.citation.disambiguate_add_year_suffix,
                ctx.uses_explicit_year_suffix,
            ),
            GenericContext::Ref(ctx) => {
                if ctx.style.citation.disambiguate_add_year_suffix {
                    ctx.observe_dyn(crate::disamb::OBS_YEAR_SUFFIX);
                }
                (ctx.year_suffix, ctx.uses_explicit_year_suffix)
            }
        };
        if !enabled {
            return false;
        }
        !precomputed.unwrap_or_else(|| crate::helpers::style_uses_explicit_year_suffix(self.style()))
    }
}

pub struct Renderer<'a, O: OutputFormat, Custom: OutputFormat = O> {
    ctx: GenericContext<'a, O, Custom>,
    strip_periods: bool,
}

impl<'c, O: OutputFormat> Renderer<'c, O, O> {
    pub fn refr(c: &'c RefContext<'c, O>) -> Self {
        Renderer {
            ctx: GenericContext::Ref(c),
            strip_periods: false,
        }
    }
}

impl<'c, O: OutputFormat, I: OutputFormat> Renderer<'c, O, I> {
    pub fn gen(ctx: GenericContext<'c, O, I>) -> Renderer<'c, O, I> {
        Renderer {
            ctx,
            strip_periods: false,
        }
    }
    pub fn cite(c: &'c CiteContext<'c, O, I>) -> Self {
        Renderer {
            ctx: GenericContext::Cit(c),
            strip_periods: false,
        }
    }

    pub fn with_strip_periods(mut self, strip_periods: bool) -> Self {
        self.strip_periods = strip_periods;
        self
    }

    pub fn is_english(&self) -> bool {
        self.ctx.is_english()
    }

    pub fn effective_locale(&self) -> Option<csl::Atom> {
        self.ctx.effective_locale()
    }

    #[inline]
    fn fmt(&self) -> &O {
        self.ctx.format()
    }

    fn page_range_format(&self, var: NumberVariable) -> Option<PageRangeFormat> {
        let style = self.ctx.style();
        style.page_range_format.filter(|_| {
            var == NumberVariable::Page
                || (var == NumberVariable::Locator
                    && self
                        .ctx
                        .locator_type()
                        .map_or(false, |l| l == LocatorType::Page))
        })
    }

    /// citeproc-js range handling for the number variables without page-range handling of
    /// their own; see [`crate::number::js_fix_ranges`].
    fn js_number_ranges(
        &self,
        variable: NumberVariable,
        val: &NumericValue<'_>,
    ) -> Option<SmartString> {
        // `processNumber` (`citeproc_commonjs.js:20726-20728`) escapes every hyphen of a
        // legal_case `number`, so none of them starts a range.
        if variable == NumberVariable::Number && self.ctx.csl_type() == CslType::LegalCase {
            return None;
        }
        crate::number::js_fix_ranges(
            val.verbatim(),
            self.ctx.locale(),
            variable,
            self.ctx.style().page_range_format.is_some(),
        )
    }

    /// The spec is slightly impractical to implement:
    ///
    /// > Number variables rendered within the macro with cs:number and date variables are treated
    /// > the same as when they are called via variable.
    ///
    /// ... bu when it's a macro, you have to produce a string. So we just do an arbitrary amount
    /// of left-padding.
    pub fn number_sort_string(
        &self,
        var: NumberVariable,
        form: NumericForm,
        val: &NumericValue,
    ) -> O::Build {
        let locale = self.ctx.locale();
        let fmt = self.fmt();
        let prf = self.page_range_format(var);
        use crate::sort::natural_sort;
        let affixes = Some(if var == NumberVariable::CitationNumber {
            natural_sort::citation_number_affixes()
        } else {
            natural_sort::num_affixes()
        });
        match (val, form) {
            (NumericValue::Tokens(_, ts, is_numeric), _) if *is_numeric => {
                let mut s = SmartString::new();
                for t in ts {
                    if !s.is_empty() {
                        s.push(',');
                    }
                    if let NumericToken::Num(n) = t {
                        s.push_str(&format!("{:08}", n));
                    }
                }
                fmt.affixed_text(s, None, affixes.as_ref())
            }
            _ => fmt.affixed_text(arabic_number(val, locale, var, prf), None, affixes.as_ref()),
        }
    }

    /// With variable="locator", this assumes ctx has a locator_type and will panic otherwise.
    pub fn number(&self, number: &NumberElement, val: &NumericValue<'_>) -> O::Build {
        self.number_inner(number, val, false, false)
    }

    fn number_inner(
        &self,
        number: &NumberElement,
        val: &NumericValue<'_>,
        quotes: bool,
        strip_periods: bool,
    ) -> O::Build {
        // `processNumber` treats `page-first` as `page` (citeproc_commonjs.js:20113).
        let as_page;
        let number = if number.variable == NumberVariable::PageFirst {
            as_page = NumberElement {
                variable: NumberVariable::Page,
                ..number.clone()
            };
            &as_page
        } else {
            number
        };
        let locale = self.ctx.locale();
        debug!("number {:?}", val);
        let prf = self.page_range_format(number.variable);
        let loc_type = if number.variable == NumberVariable::Locator {
            self.ctx.locator_type().unwrap_or_default()
        } else {
            LocatorType::default()
        };
        let embedded = if !matches!(
            number.variable,
            NumberVariable::CitationNumber | NumberVariable::PageFirst
        ) {
            crate::number::format_embedded_locator(
                val.verbatim(),
                locale,
                number.variable,
                // A range under an embedded `p.` collapses whatever the cite's label is.
                if number.variable == NumberVariable::Locator {
                    self.ctx.style().page_range_format
                } else {
                    prf
                },
                number.form,
                loc_type,
                csl::TermForm::Short,
                true,
            )
        } else {
            None
        };
        let js_ranges = || match number.form {
            NumericForm::Numeric => self.js_number_ranges(number.variable, val),
            _ => None,
        };
        let string = if let Some(emb) = embedded {
            emb
        } else if let Some(js) = js_ranges() {
            js
        } else if let NumericValue::Tokens(_s, ts, true) = val {
            match number.form {
                NumericForm::Roman if roman_representable(&val) => {
                    roman_lower(&ts, locale, number.variable, prf)
                }
                NumericForm::Ordinal | NumericForm::LongOrdinal => {
                    let gender = locale.get_num_gender(number.variable, loc_type);
                    let long = number.form == NumericForm::LongOrdinal;
                    render_ordinal(&ts, locale, number.variable, prf, gender, long)
                }
                _ => arabic_number(val, locale, number.variable, prf),
            }
        } else {
            arabic_number(val, locale, number.variable, prf)
        };
        let (is_english, locale) = self.non_variable_case_locale(number.text_case);
        let options = IngestOptions {
            text_case: number.text_case,
            quotes: self.quotes(),
            strip_periods: strip_periods || self.strip_periods,
            is_english,
            locale,
            is_number: true,
            ..Default::default()
        };
        let decoded_af = decode_affixes(number.affixes.as_ref());
        self.numeric_level(
            &string,
            &options,
            number.variable,
            val,
            number.form,
            false,
            number.formatting,
            decoded_af.as_deref(),
            quotes,
            number.display,
        )
    }

    /// `CSL.Util.outputNumericField` (citeproc_commonjs.js:20836-20950): a level that carries the
    /// node's prefix, suffix and decorations (`masterStyling`, :20488-20506, so neither the
    /// quotes nor a romanesque check touch the leaves) around one leaf per value of the field.
    /// A value that `processNumber` marks collapsible and that is an integer is a
    /// `CSL.NumericBlob` (:20921-20926), any other value an ordinary leaf (:20933) whose suffix
    /// is the joiner to the next value (`setStyling`, :20520).
    #[allow(clippy::too_many_arguments)]
    fn numeric_level(
        &self,
        string: &str,
        options: &IngestOptions,
        variable: NumberVariable,
        val: &NumericValue<'_>,
        form: NumericForm,
        is_text: bool,
        formatting: Option<Formatting>,
        affixes: Option<&Affixes>,
        quotes: bool,
        display: Option<DisplayMode>,
    ) -> O::Build {
        let fmt = self.fmt();
        let in_bib = self.ctx.in_bibliography();
        let marks = numeric_field_marks(variable, is_text, in_bib);
        // `formatter.format(1)` (:18698): only compared between neighbours.
        let kind = match form {
            NumericForm::Numeric => "1",
            NumericForm::Ordinal => "1st",
            NumericForm::LongOrdinal => "first",
            NumericForm::Roman => "i",
        };
        let info = |num: u64| NumericInfo {
            num,
            kind: kind.into(),
            ..Default::default()
        };
        let legal_number = variable == NumberVariable::Number
            && self.ctx.csl_type() == CslType::LegalCase;
        let locale = self.ctx.locale();
        let and_term = if self.ctx.is_english() {
            None
        } else {
            locale.and_term(None)
        };
        let parts = if form == NumericForm::Numeric {
            crate::number::split_number_parts(
                string,
                !legal_number,
                and_term,
                crate::number::get_hyphen(locale, variable),
                matches!(variable, NumberVariable::Page | NumberVariable::PageFirst)
                    || (variable == NumberVariable::Locator
                        && self.ctx.locator_type() == Some(LocatorType::Page)),
            )
        } else {
            None
        };
        let mut kids: Vec<O::Build> = Vec::new();
        match parts {
            Some(parts) => {
                for part in parts {
                    let mut leaf = fmt.ingest(&part.text, options);
                    if fmt.is_empty(&leaf) {
                        continue;
                    }
                    if let Some(n) = part.num.filter(|_| marks) {
                        leaf = fmt.numeric_blob_info(leaf, info(n));
                    }
                    if !part.joiner.is_empty() {
                        let joiner = Affixes {
                            prefix: SmartString::new(),
                            suffix: part.joiner.as_str().into(),
                        };
                        leaf = fmt.affixed(leaf, Some(&joiner));
                    }
                    kids.push(leaf);
                }
            }
            None => {
                // An embedded label, or a form that formats the values (ordinals, roman
                // numerals): one leaf, a numeric blob if the field ends in an integer.
                let mut leaf = fmt.ingest(string, options);
                if marks {
                    if let Some(n) = last_integer(val) {
                        leaf = fmt.numeric_blob_info(leaf, info(n));
                    }
                }
                kids.push(leaf);
            }
        }
        let level = fmt.group(kids, "", None);
        let level = fmt.with_format(level, formatting);
        let level = fmt.affixed_quoted(level, affixes, self.quotes_if(quotes));
        fmt.with_display(level, display, in_bib)
    }

    /// `text-case="title"` and `"sentence"` are only gated on English for item variables
    /// (matching `citeproc-js` `util_transform.js:602`). Terms, labels, literal values,
    /// and numbers always apply `title`/`sentence` casing regardless of locale.
    fn non_variable_case_locale(&self, text_case: TextCase) -> (bool, Option<csl::Atom>) {
        if matches!(text_case, TextCase::Title | TextCase::Sentence) {
            (true, None)
        } else {
            (self.ctx.is_english(), self.ctx.effective_locale())
        }
    }
    #[inline]
    pub fn quotes(&self) -> LocalizedQuotes {
        match &self.ctx {
            GenericContext::Cit(c) => c.quotes.clone(),
            GenericContext::Ref(r) => r.quotes.clone(),
        }
    }
    pub fn quotes_if(&self, quo: bool) -> Option<LocalizedQuotes> {
        if quo {
            Some(self.quotes())
        } else {
            None
        }
    }

    pub fn text_number_variable(
        &self,
        text: &TextElement,
        variable: NumberVariable,
        val: &NumericValue<'_>,
    ) -> O::Build {
        let style = self.ctx.style();
        let _mod_page = style.page_range_format.is_some();
        if matches!(
            variable,
            NumberVariable::Locator | NumberVariable::Page | NumberVariable::PageFirst
        ) {
            let number = csl::NumberElement {
                variable,
                form: csl::NumericForm::default(),
                formatting: text.formatting,
                affixes: text.affixes.clone(),
                text_case: text.text_case,
                display: text.display,
            };
            self.number_inner(&number, val, text.quotes, text.strip_periods)
        } else if text_uses_numeric_field(variable) {
            // `CSL.Node.text` sends these variables to `processNumber` and `outputNumericField`
            // like `cs:number` does (citeproc_commonjs.js:15641-15647).
            let js = self.js_number_ranges(variable, val);
            let string: &str = js.as_deref().unwrap_or_else(|| val.verbatim());
            let options = IngestOptions {
                replace_hyphens: variable.should_replace_hyphens(self.ctx.style()),
                text_case: text.text_case,
                quotes: self.quotes(),
                strip_periods: text.strip_periods || self.strip_periods,
                is_english: self.ctx.is_english(),
                locale: self.ctx.effective_locale(),
                is_number: true,
                ..Default::default()
            };
            let decoded_af = decode_affixes(text.affixes.as_ref());
            self.numeric_level(
                string,
                &options,
                variable,
                val,
                NumericForm::Numeric,
                true,
                text.formatting,
                decoded_af.as_deref(),
                text.quotes,
                text.display,
            )
        } else {
            let numeric = numeric_field_marks(variable, true, self.ctx.in_bibliography())
                .then(|| last_integer(val))
                .flatten()
                .map(|num| NumericInfo {
                    num,
                    kind: "1".into(),
                    ..Default::default()
                });
            self.text_variable_inner(
                text,
                StandardVariable::Number(variable),
                val.verbatim(),
                numeric,
            )
        }
    }

    pub fn text_variable(
        &self,
        text: &TextElement,
        var: StandardVariable,
        value: &str,
    ) -> O::Build {
        self.text_variable_inner(text, var, value, None)
    }

    fn text_variable_inner(
        &self,
        text: &TextElement,
        var: StandardVariable,
        value: &str,
        numeric: Option<NumericInfo>,
    ) -> O::Build {
        let options = IngestOptions {
            replace_hyphens: match var {
                StandardVariable::Ordinary(v) => v.should_replace_hyphens(),
                StandardVariable::Number(v) => v.should_replace_hyphens(self.ctx.style()),
            },
            text_case: text.text_case,
            quotes: self.quotes(),
            strip_periods: text.strip_periods || self.strip_periods,
            is_english: self.ctx.is_english(),
            locale: self.ctx.effective_locale(),
            is_number: matches!(var, StandardVariable::Number(_)),
            ..Default::default()
        };
        let hyper = match var {
            StandardVariable::Ordinary(v) => Some(v),
            StandardVariable::Number(_) => None,
        };
        self.render_text_el(value, text, &options, hyper, numeric)
    }

    pub fn text_custom_variable(&self, text: &TextElement, value: &str) -> O::Build {
        let options = IngestOptions {
            text_case: text.text_case,
            quotes: self.quotes(),
            strip_periods: text.strip_periods || self.strip_periods,
            is_english: self.ctx.is_english(),
            locale: self.ctx.effective_locale(),
            ..Default::default()
        };
        self.render_text_el(value, text, &options, None, None)
    }

    pub fn text_value(&self, text: &TextElement, value: &str) -> Option<O::Build> {
        self.text_value_numeric(text, value, None)
    }

    /// `text_value` for a value that citeproc-js makes a `CSL.NumericBlob` (a year-suffix,
    /// citeproc_commonjs.js:15444-15490).
    pub fn text_value_numeric(
        &self,
        text: &TextElement,
        value: &str,
        numeric: Option<NumericInfo>,
    ) -> Option<O::Build> {
        if value.is_empty() {
            return None;
        }
        let decoded = decode_xml_numeric_entities(value);
        let (is_english, locale) = self.non_variable_case_locale(text.text_case);
        let options = IngestOptions {
            text_case: text.text_case,
            quotes: self.quotes(),
            strip_periods: text.strip_periods || self.strip_periods,
            is_english,
            locale,
            ..Default::default()
        };
        Some(self.render_text_el(decoded.as_ref(), text, &options, None, numeric))
    }

    pub fn text_term(
        &self,
        text: &TextElement,
        term_selector: TextTermSelector,
        plural: bool,
    ) -> Option<O::Build> {
        let locale = self.ctx.locale();
        locale
            .get_text_term(term_selector, plural)
            .filter(|x| !x.is_empty())
            .map(|val| {
                let decoded = decode_xml_numeric_entities(val);
                let (is_english, eff_locale) = self.non_variable_case_locale(text.text_case);
                let options = IngestOptions {
                    text_case: text.text_case,
                    quotes: self.quotes(),
                    strip_periods: text.strip_periods || self.strip_periods,
                    is_english,
                    locale: eff_locale,
                    ..Default::default()
                };
                self.render_text_el(decoded.as_ref(), text, &options, None, None)
            })
    }

    pub fn text_custom_term(
        &self,
        text: &TextElement,
        name: &csl::Atom,
        form: csl::TermFormExtended,
        plural: bool,
    ) -> Option<O::Build> {
        let locale = self.ctx.locale();
        locale
            .get_custom_term(name, form, plural)
            .filter(|x| !x.is_empty())
            .map(|val| {
                let decoded = decode_xml_numeric_entities(val);
                let (is_english, eff_locale) = self.non_variable_case_locale(text.text_case);
                let options = IngestOptions {
                    text_case: text.text_case,
                    quotes: self.quotes(),
                    strip_periods: text.strip_periods || self.strip_periods,
                    is_english,
                    locale: eff_locale,
                    ..Default::default()
                };
                self.render_text_el(decoded.as_ref(), text, &options, None, None)
            })
    }

    /// Renders a localized term without outer affixes/formatting/quotes/display so an
    /// enclosing `IrSeq` can apply them after start-of-citation/entry `capitalize-first`
    /// runs on the term itself (matching citeproc-js `node_text.js:194-214`).
    pub fn text_term_bare(
        &self,
        text: &TextElement,
        term_selector: TextTermSelector,
        plural: bool,
    ) -> Option<O::Build> {
        let bare = TextElement {
            affixes: None,
            formatting: None,
            quotes: false,
            display: None,
            ..text.clone()
        };
        self.text_term(&bare, term_selector, plural)
    }

    pub fn text_custom_term_bare(
        &self,
        text: &TextElement,
        name: &csl::Atom,
        form: csl::TermFormExtended,
        plural: bool,
    ) -> Option<O::Build> {
        let bare = TextElement {
            affixes: None,
            formatting: None,
            quotes: false,
            display: None,
            ..text.clone()
        };
        self.text_custom_term(&bare, name, form, plural)
    }

    fn render_text_el(
        &self,
        string: &str,
        text: &TextElement,
        options: &IngestOptions,
        hyper: Option<Variable>,
        numeric: Option<NumericInfo>,
    ) -> O::Build {
        let fmt = self.fmt();
        let decoded_af = decode_affixes(text.affixes.as_ref());
        let mut affixes = decoded_af.as_deref();
        let eff_formatting = strip_non_romanesque_font_style(string, text.formatting);
        let has_inner_decor =
            eff_formatting.map_or(false, |f| f != Formatting::default()) || text.quotes;
        let (mut b, fixed_af) = self.try_link(string, options, hyper, affixes, has_inner_decor);
        affixes = fixed_af.as_ref().or(affixes);
        b = fmt.with_format(b, eff_formatting);
        if let Some(info) = numeric {
            b = fmt.numeric_blob_info(b, info);
        }
        b = fmt.affixed_quoted(b, affixes, self.quotes_if(text.quotes));
        fmt.with_display(b, text.display, self.ctx.in_bibliography())
    }

    fn try_link(
        &self,
        string: &str,
        options: &IngestOptions,
        hyper: Option<Variable>,
        affixes: Option<&Affixes>,
        _has_inner_decor: bool,
    ) -> (O::Build, Option<Affixes>) {
        let fmt = self.fmt();
        // citeproc-js wraps a URL or DOI only when `wrap_url_and_doi` is on (it is off by default
        // and in Zotero, citeproc_commonjs.js:15715, :15767-15777): otherwise the value is an
        // ordinary string, kept as given, so a DOI field "https://doi.org/10.1/x" under the
        // prefix "https://doi.org/" prints the prefix twice. A bare DOI under that prefix is
        // percent-encoded (:15709-15713).
        //
        // The `true` argument of `Queue.append` for a URL or DOI is "non-suppression of periods"
        // (:15714, :15776): `strip-periods` does not apply to them.
        let is_url_or_doi = matches!(hyper, Some(Variable::URL | Variable::DOI));
        let keep_periods;
        let options = if is_url_or_doi && options.strip_periods {
            keep_periods = IngestOptions {
                strip_periods: false,
                ..options.clone()
            };
            &keep_periods
        } else {
            options
        };
        if !fmt.wraps_links() {
            if hyper == Some(Variable::DOI) {
                let value = citeproc_io::output::links::doi_plain_value(string, affixes);
                return (fmt.ingest(&value, options), None);
            }
            return (fmt.ingest(string, options), None);
        }
        // citeproc-js applies `text-case` to a URL or DOI like any other string
        // (`CSL.Output.Queue.prototype.append`, citeproc_commonjs.js:5349-5358), so
        // `<text variable="URL" text-case="capitalize-first"/>` gives "Https://…". A link
        // carries no text case, so such a variable is rendered as text.
        if let Some(var) = hyper.filter(|_| options.text_case == TextCase::None) {
            let linked = if var == Variable::DOI {
                citeproc_io::output::links::try_link_doi_wrapped(string, affixes)
            } else {
                citeproc_io::output::links::try_link_affixed_opt(var, string, affixes)
            };
            if let Some((link, fixed_af)) = linked {
                return (fmt.link(link), fixed_af);
            }
        }
        (fmt.ingest(string, options), None)
    }

    pub fn name_label(
        &self,
        label: &NameLabel,
        var: NameVariable,
        label_var: NameVariable,
    ) -> Option<O::Build> {
        let NameLabel {
            form,
            formatting,
            ref plural,
            ref affixes,
            strip_periods,
            text_case,
            after_name: _,
        } = *label;
        let fmt = self.fmt();
        let selector = RoleTermSelector::from_name_variable(label_var, form);
        let val = self.ctx.get_name(var);
        let len = val.map(|v| v.len()).unwrap_or(0);
        let plural = match (len, plural) {
            (0, Plural::Contextual) => return None,
            (1, Plural::Contextual) => false,
            (_, Plural::Contextual) => true,
            (_, Plural::Always) => true,
            (_, Plural::Never) => false,
        };
        selector.and_then(|sel| {
            self.ctx
                .locale()
                .get_text_term(TextTermSelector::Role(sel), plural)
                .filter(|x| !x.is_empty())
                .map(|term_text| {
                    let (is_english, locale) = self.non_variable_case_locale(text_case);
                    let options = IngestOptions {
                        text_case,
                        strip_periods: strip_periods || self.strip_periods,
                        quotes: self.quotes(),
                        is_english,
                        locale,
                        ..Default::default()
                    };
                    let decoded = decode_xml_numeric_entities(term_text);
                    let b = fmt.ingest(decoded.as_ref(), &options);
                    let b = fmt.with_format(b, formatting);
                    let decoded_af = decode_affixes(affixes.as_ref());
                    fmt.affixed(b, decoded_af.as_deref())
                })
        })
    }

    pub fn numeric_label(
        &self,
        label: &LabelElement,
        num_val: &NumericValue<'_>,
    ) -> Option<O::Build> {
        self.numeric_label_opt(label, Some(num_val))
    }

    pub fn numeric_label_opt(
        &self,
        label: &LabelElement,
        num_val: Option<&NumericValue<'_>>,
    ) -> Option<O::Build> {
        let fmt = self.fmt();
        let (loc_type, embedded_plural) = if label.variable == NumberVariable::Locator {
            match num_val.and_then(|v| crate::number::embedded_locator_label_override(v.verbatim()))
            {
                Some((ov_loc, ov_plural)) => (
                    ov_loc
                        .or_else(|| self.ctx.locator_type())
                        .or(Some(LocatorType::Page)),
                    Some(ov_plural),
                ),
                None => (self.ctx.locator_type().or(Some(LocatorType::Page)), None),
            }
        } else {
            (self.ctx.locator_type(), None)
        };
        let selector = GenderedTermSelector::from_number_variable(
            loc_type,
            label.variable,
            label.form,
        );
        let plural = match label.plural {
            Plural::Contextual => embedded_plural
                .unwrap_or_else(|| num_val.map_or(false, |v| v.is_multiple(label.variable))),
            Plural::Always => true,
            Plural::Never => false,
        };
        selector.and_then(|sel| {
            let (is_english, locale) = self.non_variable_case_locale(label.text_case);
            let options = IngestOptions {
                text_case: label.text_case,
                strip_periods: label.strip_periods || self.strip_periods,
                quotes: self.quotes(),
                is_english,
                locale,
                ..Default::default()
            };
            self.ctx
                .locale()
                .get_text_term(TextTermSelector::Gendered(sel), plural)
                .filter(|x| !x.is_empty())
                .map(|val| {
                    let decoded = decode_xml_numeric_entities(val);
                    let b = fmt.ingest(decoded.as_ref(), &options);
                    let b = fmt.with_format(
                        b,
                        strip_non_romanesque_font_style(decoded.as_ref(), label.formatting),
                    );
                    let decoded_af = decode_affixes(label.affixes.as_ref());
                    fmt.affixed(b, decoded_af.as_deref())
                })
        })
    }
}

pub(crate) use citeproc_unicode::has_romanesque_char;

/// Match citeproc-js (`queue.js:297-301`): strip `@font-style` (e.g. `italic`/`oblique`)
/// on leaf text blobs containing no Romanesque characters (e.g. pure CJK titles/journals
/// or non-Romanesque symbols). Container elements (`<group>`, `<text macro>`) are unaffected.
pub(crate) fn strip_non_romanesque_font_style(
    s: &str,
    formatting: Option<Formatting>,
) -> Option<Formatting> {
    let mut f = formatting?;
    if f.font_style.is_some() && !has_romanesque_char(s) {
        f.font_style = None;
        if f == Formatting::default() {
            return None;
        }
    }
    Some(f)
}

/// Whether citeproc-js makes a `CSL.NumericBlob` for an integer value of `var`: a `cs:text` sends
/// only the variables of [`text_uses_numeric_field`] to `CSL.Util.outputNumericField`
/// (citeproc_commonjs.js:15618-15647); a `cs:number` sends all of them (:15204).
/// `citation-number` is always a `CSL.NumericBlob` (`CSL.Node.text`, :15434); it is marked only in
/// the bibliography, because the citation collapses it with its own code.
fn numeric_field_marks(var: NumberVariable, is_text: bool, in_bib: bool) -> bool {
    match var {
        NumberVariable::CitationNumber => in_bib,
        _ => !is_text || text_uses_numeric_field(var),
    }
}

/// The variables a `cs:text` renders through `processNumber` and `outputNumericField`
/// (citeproc_commonjs.js:15618-15647: `CITE_FIELDS` and the numeric list).
fn text_uses_numeric_field(var: NumberVariable) -> bool {
    matches!(
        var,
        NumberVariable::Page
            | NumberVariable::PageFirst
            | NumberVariable::ChapterNumber
            | NumberVariable::CollectionNumber
            | NumberVariable::Edition
            | NumberVariable::Issue
            | NumberVariable::Number
            | NumberVariable::NumberOfPages
            | NumberVariable::NumberOfVolumes
            | NumberVariable::Volume
            | NumberVariable::Locator
            | NumberVariable::LocatorExtra
            | NumberVariable::FirstReferenceNoteNumber
            | NumberVariable::FirstContainerReferenceNoteNumber
    )
}

/// The integer a one-leaf numeric field ends in (the `num` of its `CSL.NumericBlob`,
/// citeproc_commonjs.js:20921-20924): the last token is a number and its digits do not start
/// with a zero.
fn last_integer(val: &NumericValue<'_>) -> Option<u64> {
    match val {
        NumericValue::Tokens(verbatim, tokens, true)
            if matches!(tokens.last(), Some(NumericToken::Num(_))) =>
        {
            let digits = verbatim.trim_end().rsplit(|c: char| !c.is_ascii_digit()).next()?;
            if digits.is_empty() || digits.starts_with('0') {
                None
            } else {
                digits.parse().ok()
            }
        }
        _ => None,
    }
}

/// Decode double-escaped numeric XML character references (`&#160;`, `&#x00A0;`,
/// `&#8211;`, `&#8212;`, etc.) in CSL style-sourced strings (delimiters, affixes,
/// literal values, terms), matching `citeproc-js` (`xmljson.js:563-576`), which
/// unescapes `&amp;` before numeric `&#...;` entities.
pub(crate) fn decode_xml_numeric_entities(s: &str) -> Cow<'_, str> {
    if !s.contains("&#") {
        return Cow::Borrowed(s);
    }
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;
    let mut changed = false;
    while i < len {
        if bytes[i] == b'&' && i + 2 < len && bytes[i + 1] == b'#' {
            let is_hex = bytes[i + 2] == b'x' || bytes[i + 2] == b'X';
            let digits_start = if is_hex { i + 3 } else { i + 2 };
            let mut j = digits_start;
            while j < len && j - digits_start < 6 {
                let b = bytes[j];
                let ok = if is_hex {
                    b.is_ascii_hexdigit()
                } else {
                    b.is_ascii_digit()
                };
                if !ok {
                    break;
                }
                j += 1;
            }
            if j > digits_start && j < len && bytes[j] == b';' {
                let radix = if is_hex { 16 } else { 10 };
                if let Ok(code) = u32::from_str_radix(&s[digits_start..j], radix) {
                    if let Some(ch) = char::from_u32(code) {
                        out.push(ch);
                        i = j + 1;
                        changed = true;
                        continue;
                    }
                }
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(s)
    }
}

pub(crate) fn decode_affixes(affixes: Option<&Affixes>) -> Option<Cow<'_, Affixes>> {
    let af = affixes?;
    if !af.prefix.contains("&#") && !af.suffix.contains("&#") {
        return Some(Cow::Borrowed(af));
    }
    Some(Cow::Owned(Affixes {
        prefix: SmartString::from(decode_xml_numeric_entities(&af.prefix).as_ref()),
        suffix: SmartString::from(decode_xml_numeric_entities(&af.suffix).as_ref()),
    }))
}

#[cfg(test)]
mod phase4_renderer_tests {
    use crate::prelude::*;
    use crate::test::MockProcessor;
    use citeproc_db::{ClusterId, ClusterNumber, IntraNote};
    use citeproc_io::{Cite, Locator, Locators, Name, NumberLike, PersonName, Reference};
    use csl::{CslType, LocatorType, NameVariable, NumberVariable, Variable};
    use std::sync::Arc;

    fn render_volume(volume: &str, volume_suffix: &str) -> String {
        let mut db = MockProcessor::new();
        let mut art = Reference::empty("a1".into(), CslType::ArticleJournal);
        art.number
            .insert(NumberVariable::Volume, NumberLike::Str(volume.into()));
        db.insert_references(vec![art]);
        db.set_style_text(&format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout>
                  <group suffix=".">
                    <group delimiter=" ">
                      <group>
                        <text variable="volume" font-weight="bold" suffix="{}"/>
                      </group>
                      <text variable="page"/>
                    </group>
                  </group>
                </layout>
              </citation>
            </style>"#,
            volume_suffix
        ));
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("a1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        db.built_cluster(ClusterId::new(1)).as_str().to_owned()
    }

    /// citeproc-js never merges a parent's suffix into a child that ends in a number
    /// (`downward()`, `blobEndsInNumber`, citeproc_commonjs.js:6193). The style is the
    /// `locators` macro of acta-ophthalmologica; citeproc-js 1.4.63 renders its styles-repo job
    /// (volume 8, no page) as `Monthly Review of Examples <b>8</b>:.`.
    #[test]
    fn suffix_does_not_merge_into_a_number() {
        assert_eq!(render_volume("8", ":"), "<b>8</b>:.");
        // A repeated mark is still dropped (`matchLastChar`, :6222-6224).
        assert_eq!(render_volume("8", "."), "<b>8</b>.");
        // `8a` is no `CSL.NumericBlob` (:20921-20926), so the marks merge as elsewhere.
        assert_eq!(render_volume("8a", ":"), "<b>8a</b>:");
    }

    /// citeproc-js never merges a prefix with the prefix of the first child under it
    /// (`upward()`, citeproc_commonjs.js:6047-6052). The group is from acta-physiologica, which
    /// citeproc-js 1.4.63 renders for its styles-repo newspaper item (page `A4`, no volume) as
    /// `The Daily Example. 2023;:A4.`.
    #[test]
    fn prefix_does_not_merge_with_first_child_prefix() {
        let mut db = MockProcessor::new();
        let mut art = Reference::empty("a1".into(), CslType::ArticleNewspaper);
        art.number
            .insert(NumberVariable::Page, NumberLike::Str("A4".into()));
        db.insert_references(vec![art]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout>
                  <group suffix=".">
                    <group prefix=";">
                      <text variable="volume" font-weight="normal"/>
                      <text variable="issue" prefix="(" suffix=")"/>
                      <text variable="page" prefix=":"/>
                    </group>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("a1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(db.built_cluster(ClusterId::new(1)).as_str(), ";:A4.");
    }

    /// Renders one cite of a journal article with `number` fields in a single-element layout.
    fn render_number_fields(layout: &str, fields: &[(NumberVariable, &str)]) -> String {
        let mut db = MockProcessor::new();
        let mut art = Reference::empty("a1".into(), CslType::ArticleJournal);
        for (var, val) in fields {
            art.number.insert(*var, NumberLike::Str((*val).into()));
        }
        art.ordinary.insert(Variable::Title, "T".into());
        db.insert_references(vec![art]);
        db.set_style_text(&format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation><layout>{}</layout></citation>
            </style>"#,
            layout
        ));
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("a1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        db.built_cluster(ClusterId::new(1)).to_string()
    }

    #[test]
    fn page_first_input_field_renders_without_page() {
        // citeproc-js keeps an input `page-first` when there is no `page` (build.js:4309-4315).
        let f = [(NumberVariable::PageFirst, "5")];
        assert_eq!(render_number_fields(r#"<number variable="page-first"/>"#, &f), "5");
        assert_eq!(render_number_fields(r#"<text variable="page-first"/>"#, &f), "5");
        assert_eq!(render_number_fields(r#"<label variable="page-first"/>"#, &f), "page");
    }

    #[test]
    fn page_first_from_page_wins_over_input_page_first() {
        let f = [(NumberVariable::PageFirst, "9"), (NumberVariable::Page, "5-7")];
        assert_eq!(render_number_fields(r#"<number variable="page-first"/>"#, &f), "5");
    }

    #[test]
    fn label_page_first_plural_follows_input_range() {
        let f = [(NumberVariable::PageFirst, "1-3")];
        assert_eq!(render_number_fields(r#"<label variable="page-first"/>"#, &f), "pages");
        let f = [(NumberVariable::Page, "1-3")];
        assert_eq!(render_number_fields(r#"<label variable="page-first"/>"#, &f), "page");
    }

    #[test]
    fn label_quantity_zero_and_leading_zero_plurality() {
        // citeproc-js: plural only when `parseInt(value, 10) > 1` (citeproc_commonjs.js:20773).
        for (val, label) in [("0", "page"), ("00", "page"), ("1", "page"), ("2", "pages"), ("02", "pages"), ("2a", "pages")] {
            let f = [(NumberVariable::NumberOfPages, val)];
            assert_eq!(
                render_number_fields(r#"<label variable="number-of-pages"/>"#, &f),
                label,
                "number-of-pages {val:?}"
            );
        }
        let f = [(NumberVariable::NumberOfVolumes, "0")];
        assert_eq!(render_number_fields(r#"<label variable="number-of-volumes"/>"#, &f), "volume");
    }

    #[test]
    fn range_delimiter_only_on_last_pair_of_hyphen_chain() {
        // `fixRanges` hands `manglePageNumbers` the last two values of a chain
        // (citeproc_commonjs.js:20639-20669): `1-3-5` is `1-3–5`.
        let page = |v: &'static str| [(NumberVariable::Page, v)];
        for layout in [r#"<text variable="page"/>"#, r#"<number variable="page"/>"#] {
            assert_eq!(render_number_fields(layout, &page("1-3-5")), "1-3\u{2013}5");
            assert_eq!(render_number_fields(layout, &page("1-2-3-4")), "1-2-3\u{2013}4");
            assert_eq!(render_number_fields(layout, &page("1-3")), "1\u{2013}3");
            assert_eq!(render_number_fields(layout, &page("1-2, 5-7")), "1\u{2013}2, 5\u{2013}7");
        }
    }

    #[test]
    fn locator_with_several_hyphens() {
        let mut db = MockProcessor::new();
        db.insert_references(vec![Reference::empty("a1".into(), CslType::Book)]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation><layout><text variable="locator"/></layout></citation>
            </style>"#,
        );
        let mut cite = Cite::basic("a1");
        cite.locators = Some(Locators::Single(Locator {
            locator: NumberLike::Str("1-3-5".into()),
            loc_type: LocatorType::Page,
        }));
        db.init_clusters(vec![(ClusterId::new(1), ClusterNumber::InText(1), vec![cite])]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(db.built_cluster(ClusterId::new(1)).as_str(), "1-3\u{2013}5");
    }

    #[test]
    fn number_with_trailing_text_keeps_hyphen() {
        // The second value is `4 edition`, which the range regex rejects
        // (citeproc_commonjs.js:20610), so the hyphen stays.
        let f = [(NumberVariable::Number, "2 - 4 edition")];
        assert_eq!(render_number_fields(r#"<number variable="number"/>"#, &f), "2-4 edition");
        let f = [(NumberVariable::Number, "2-4 edition")];
        assert_eq!(render_number_fields(r#"<number variable="number"/>"#, &f), "2-4 edition");
        let f = [(NumberVariable::Number, "2-4")];
        assert_eq!(render_number_fields(r#"<number variable="number"/>"#, &f), "2\u{2013}4");
    }

    #[test]
    fn label_locator_in_page_group_renders_default_page_term() {
        let mut db = MockProcessor::new();
        let mut art = Reference::empty("a1".into(), CslType::ArticleJournal);
        art.number
            .insert(NumberVariable::Page, NumberLike::Str("86-93".into()));
        db.insert_references(vec![art]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout>
                  <group delimiter=" ">
                    <label variable="locator" form="short"/>
                    <text variable="page"/>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("a1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(db.built_cluster(ClusterId::new(1)).as_str(), "p. 86–93");
    }

    #[test]
    fn label_locator_in_empty_locator_group_still_suppresses() {
        let mut db = MockProcessor::new();
        let mut book = Reference::empty("b1".into(), CslType::Book);
        book.ordinary.insert(Variable::Title, "My Book".into());
        db.insert_references(vec![book]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout delimiter=", ">
                  <text variable="title"/>
                  <group delimiter=" ">
                    <label variable="locator" form="short"/>
                    <text variable="locator"/>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("b1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(db.built_cluster(ClusterId::new(1)).as_str(), "My Book");
    }

    #[test]
    fn name_label_title_case_applies_in_non_english_locale() {
        let mut db = MockProcessor::new();
        let mut chap = Reference::empty("c1".into(), CslType::Chapter);
        chap.name.insert(
            NameVariable::Editor,
            vec![Name::Person(PersonName {
                family: Some("Carrow".into()),
                given: Some("Tom".into()),
                is_latin_cyrillic: true,
                ..Default::default()
            })],
        );
        db.insert_references(vec![chap]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0"
                   default-locale="fr-CA">
              <locale xml:lang="fr">
                <terms>
                  <term name="editor" form="short">éd.</term>
                </terms>
              </locale>
              <citation>
                <layout>
                  <names variable="editor">
                    <name initialize-with=". "/>
                    <label form="short" prefix=" (" text-case="title" suffix=")"/>
                  </names>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("c1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "T. Carrow (Éd.)"
        );
    }

    #[test]
    fn oscola_ibid_lowercase_not_overridden_at_note_start() {
        let mut db = MockProcessor::new();
        let mut book = Reference::empty("b1".into(), CslType::Book);
        book.ordinary.insert(Variable::Title, "Book A".into());
        db.insert_references(vec![book]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
              <citation>
                <layout suffix=".">
                  <choose>
                    <if position="ibid">
                      <text strip-periods="true" term="ibid" text-case="lowercase"/>
                    </if>
                    <else>
                      <text variable="title"/>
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
                vec![Cite::basic("b1")],
            ),
            (
                ClusterId::new(2),
                ClusterNumber::Note(IntraNote::Single(2)),
                vec![Cite::basic("b1")],
            ),
        ]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1), ClusterId::new(2)]));
        assert_eq!(db.built_cluster(ClusterId::new(2)).as_str(), "ibid.");
    }

    #[test]
    fn french_orthography_preserves_guillemets_with_narrow_nbsp() {
        let mut db = MockProcessor::new();
        let mut book = Reference::empty("b1".into(), CslType::Book);
        book.ordinary
            .insert(Variable::Title, "His « Anonymous » Life".into());
        db.insert_references(vec![book]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
              <citation>
                <layout>
                  <text variable="title"/>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::Note(IntraNote::Single(1)),
            vec![Cite::basic("b1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "His «\u{202f}Anonymous\u{202f}» Life"
        );
    }

    #[test]
    fn doi_prefix_stays_outside_underline_when_link_anchors_disabled() {
        // Reproduces BUG #5b from acta-hydrotechnica.csl:
        // `<text variable="DOI" prefix="https://doi.org/" text-decoration="underline"/>`
        let style_xml = r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout>
                  <text variable="DOI" prefix="https://doi.org/" text-decoration="underline"/>
                </layout>
              </citation>
            </style>"#;

        // 1. With link_anchors=true (MockProcessor default), no duplicate `https://doi.org/`.
        let mut db = MockProcessor::new();
        let mut art = Reference::empty("a1".into(), CslType::ArticleJournal);
        art.ordinary
            .insert(Variable::DOI, "10.1101/zinc.2021.01.01.000001".into());
        db.insert_references(vec![art.clone()]);
        db.set_style_text(style_xml);
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("a1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            r#"<span style="text-decoration:underline;"><a href="https://doi.org/10.1101/zinc.2021.01.01.000001">https://doi.org/10.1101/zinc.2021.01.01.000001</a></span>"#
        );

        // 2. With link_anchors=false (test suite / citeproc-js parity mode),
        // `https://doi.org/` stays outside `<span style="text-decoration:underline;">`.
        let fmt = Markup::Html(citeproc_io::output::markup::FormatOptions::test_suite());
        let style = csl::Style::parse_for_test(style_xml, None).unwrap();
        let locale = db.default_locale();
        let ref_ctx = RefContext::from_parts(
            &fmt,
            &style,
            &locale,
            &art,
            csl::Position::First,
            None,
            false,
            false,
            false,
            None,
            Arc::new(csl::Name::default()),
            csl::CiteOrBib::Citation,
        );
        let renderer = Renderer::refr(&ref_ctx);
        let text_el = match &style.citation.layout.elements[0] {
            csl::Element::Text(t) => t,
            _ => unreachable!(),
        };
        let built = renderer.text_variable(
            text_el,
            csl::StandardVariable::Ordinary(Variable::DOI),
            "10.1101/zinc.2021.01.01.000001",
        );
        assert_eq!(
            fmt.output(built, false).as_str(),
            r#"https://doi.org/<span style="text-decoration:underline;">10.1101/zinc.2021.01.01.000001</span>"#
        );
    }

    #[test]
    fn duplicate_locator_suppressed_per_cite_while_chapter_and_trailing_label_render() {
        // Reproduces BUG #5b from biens-symboliques-symbolic-goods.csl:
        // `<else-if locator="page"><text variable="locator" prefix=": "/></else-if>`
        // followed by `<text variable="locator" form="short" prefix=" "/>`.
        let mut db = MockProcessor::new();
        let mut book = Reference::empty("b1".into(), CslType::Book);
        book.ordinary.insert(Variable::Title, "My Book".into());
        db.insert_references(vec![book]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout delimiter="; ">
                  <text variable="title"/>
                  <group>
                    <choose>
                      <if locator="chapter">
                        <label variable="locator" form="long" prefix=", "/>
                      </if>
                      <else-if locator="page">
                        <text variable="locator" prefix=": "/>
                      </else-if>
                      <else>
                        <label variable="locator" form="short" prefix=" "/>
                      </else>
                    </choose>
                    <text variable="locator" form="short" prefix=" "/>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        let mut c_page = Cite::basic("b1");
        c_page.locators = Some(citeproc_io::Locators::Single(citeproc_io::Locator {
            locator: NumberLike::Str("45".into()),
            loc_type: csl::LocatorType::Page,
        }));
        let mut c_chap = Cite::basic("b1");
        c_chap.locators = Some(citeproc_io::Locators::Single(citeproc_io::Locator {
            locator: NumberLike::Str("3".into()),
            loc_type: csl::LocatorType::Chapter,
        }));
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![c_page, c_chap],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "My Book: 45; My Book, chapter 3"
        );
    }

    #[test]
    fn label_after_locator_still_renders() {
        let mut db = MockProcessor::new();
        let mut book = Reference::empty("b1".into(), CslType::Book);
        book.ordinary.insert(Variable::Title, "My Book".into());
        db.insert_references(vec![book]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout>
                  <group delimiter=" ">
                    <text variable="locator"/>
                    <label variable="locator" form="short"/>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        let mut c_page = Cite::basic("b1");
        c_page.locators = Some(citeproc_io::Locators::Single(citeproc_io::Locator {
            locator: NumberLike::Str("45".into()),
            loc_type: csl::LocatorType::Page,
        }));
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![c_page],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(db.built_cluster(ClusterId::new(1)).as_str(), "45 p.");
    }

    #[test]
    fn double_escaped_xml_entities_url_short_and_bib_leading_term_capitalization() {
        assert_eq!(
            super::decode_xml_numeric_entities("&#160;: ").as_ref(),
            "\u{00a0}: "
        );
        assert_eq!(
            super::decode_xml_numeric_entities(". &#8211; &#x2014;").as_ref(),
            ". \u{2013} \u{2014}"
        );

        let mut db = MockProcessor::new();
        let mut r1 = Reference::empty("r1".into(), CslType::Report);
        r1.ordinary
            .insert(Variable::Title, "Guidance on data sharing".into());
        r1.ordinary.insert(
            Variable::URL,
            "https://example.org/guidance/data-sharing".into(),
        );
        r1.number.insert(
            NumberVariable::Number,
            NumberLike::Str("WHO/EMP/2020.1".into()),
        );
        r1.date.insert(
            csl::DateVariable::Issued,
            citeproc_io::DateOrRange::Single(citeproc_io::Date::new(2021, 0, 0)),
        );
        db.insert_references(vec![r1]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <macro name="ct">
                <text variable="title"/>
              </macro>
              <citation>
                <layout>
                  <text term="anonymous" form="short"/>
                  <text variable="URL" form="short" prefix=" | "/>
                  <choose>
                    <if is-numeric="number">
                      <text variable="number" prefix=" | No. "/>
                    </if>
                    <else>
                      <text variable="number" prefix=" | "/>
                    </else>
                  </choose>
                  <text macro="ct" text-case="title" prefix=" | "/>
                </layout>
              </citation>
              <bibliography>
                <layout>
                  <group delimiter=". ">
                    <text term="anonymous" form="short"/>
                    <group delimiter="&amp;#160;: ">
                      <date variable="issued" form="text" date-parts="year" prefix="(" suffix=")"/>
                      <text variable="title"/>
                    </group>
                  </group>
                </layout>
              </bibliography>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("r1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));

        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "anon. | <a href=\"https://example.org/\">https://example.org</a> | WHO/EMP/2020.1 | Guidance on data sharing"
        );
        let bib = db.get_bibliography_map();
        assert_eq!(
            bib.get(&csl::Atom::from("r1")).unwrap().as_str(),
            "Anon. (2021)\u{00a0}: Guidance on data sharing"
        );
    }

    #[test]
    fn locator_condition_is_false_without_a_locator_like_citeproc_js() {
        // journal-of-emerging-investigators/citation: a cite without a locator takes the `else`
        // branch of `<if locator="page line" match="any">` (`(citation1)`), a cite with a page
        // locator takes the `if` branch (`(2 p. 45)`).
        let mut db = MockProcessor::new();
        db.insert_references(vec![
            Reference::empty("r1".into(), CslType::Book),
            Reference::empty("r2".into(), CslType::Book),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout delimiter="; ">
                  <choose>
                    <if locator="page line" match="any">
                      <text value="WITH-LOCATOR"/>
                    </if>
                    <else>
                      <text value="NO-LOCATOR"/>
                    </else>
                  </choose>
                </layout>
              </citation>
            </style>"#,
        );
        let mut c_page = Cite::basic("r2");
        c_page.locators = Some(citeproc_io::Locators::Single(citeproc_io::Locator {
            locator: NumberLike::Str("45".into()),
            loc_type: csl::LocatorType::Page,
        }));
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("r1"), c_page],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "NO-LOCATOR; WITH-LOCATOR"
        );
    }

    #[test]
    fn non_romanesque_cjk_leaf_italic_suppression() {
        let mut db = MockProcessor::new();
        let mut ja = Reference::empty("ja1".into(), CslType::ArticleJournal);
        ja.ordinary
            .insert(Variable::ContainerTitle, "日本公衆衛生雑誌".into());
        ja.ordinary
            .insert(Variable::Title, "COVID-19 日本語研究".into());
        db.insert_references(vec![ja]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout>
                  <group delimiter=" | ">
                    <text variable="container-title" font-style="italic"/>
                    <text variable="title" font-style="italic"/>
                    <group font-style="italic">
                      <text variable="container-title"/>
                    </group>
                    <text value="§" font-style="italic"/>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("ja1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));

        // Pure CJK leaf & non-Romanesque symbol strip `font-style="italic"` (`queue.js:297`);
        // mixed Latin+CJK leaf and `<group font-style="italic">` container preserve `<i>`.
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "日本公衆衛生雑誌 | <i>COVID-19 日本語研究</i> | <i>日本公衆衛生雑誌</i> | §"
        );
    }

    #[test]
    fn text_case_applies_to_url() {
        // Reproduces styles-repo `biological-reviews` and `oryx`:
        // `<text variable="URL" text-case="capitalize-first"/>` renders "Https://…" in
        // citeproc-js; without a text case the URL stays a link.
        let mut db = MockProcessor::new();
        let mut r1 = Reference::empty("r1".into(), CslType::Report);
        r1.ordinary.insert(
            Variable::URL,
            "https://example.org/guidance/data-sharing".into(),
        );
        db.insert_references(vec![r1]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout delimiter=" | ">
                  <group delimiter=" | ">
                    <text variable="URL" text-case="capitalize-first"/>
                    <text variable="URL"/>
                  </group>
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
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "Https://example.org/guidance/data-sharing | <a href=\"https://example.org/guidance/data-sharing\">https://example.org/guidance/data-sharing</a>"
        );
    }

    #[test]
    fn multilingual_scripts_leaf_italic_behavior() {
        let mut db = MockProcessor::new();
        let make = |id: &str, journal: &str| {
            let mut r = Reference::empty(id.into(), CslType::ArticleJournal);
            r.ordinary.insert(Variable::ContainerTitle, journal.into());
            r
        };
        db.insert_references(vec![
            make("ar", "المجلة الطبية العربية"),
            make("he", "כתב העת הישראלי לרפואה"),
            make("th", "วารสารสาธารณสุขไทย"),
            make("hi", "भारतीय चिकित्सा पत्रिका"),
            make("zh", "中华流行病学杂志"),
            make("ko", "대한예방의학회지"),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout delimiter=" | ">
                  <text variable="container-title" font-style="italic"/>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![
                Cite::basic("ar"),
                Cite::basic("he"),
                Cite::basic("th"),
                Cite::basic("hi"),
                Cite::basic("zh"),
                Cite::basic("ko"),
            ],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));

        // Arabic, Hebrew, and Thai are Romanesque -> preserve leaf `<i>`.
        // Devanagari, Chinese, and Korean are non-Romanesque -> suppress leaf `<i>`.
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "<i>المجلة الطبية العربية</i> | <i>כתב העת הישראלי לרפואה</i> | <i>วารสารสาธารณสุขไทย</i> | भारतीय चिकित्सा पत्रिका | 中华流行病学杂志 | 대한예방의학회지"
        );
    }

    #[test]
    fn seasons_multi_hyphen_number_and_language_variable() {
        let mut db = MockProcessor::new();
        let mut item = Reference::empty("s1".into(), CslType::Report);
        item.ordinary
            .insert(Variable::Title, "Seasonal report".into());
        item.number
            .insert(NumberVariable::Number, NumberLike::Str("2022-4-7890".into()));
        item.language = Some(csl::Lang::parse("sv-SE").unwrap());
        item.date.insert(
            csl::DateVariable::Issued,
            citeproc_io::DateOrRange::Single(citeproc_io::Date::new(2021, 14, 0)),
        );
        db.insert_references(vec![item]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0" default-locale="pt-BR">
              <locale xml:lang="pt-BR">
                <terms>
                  <term name="season-02">Verão</term>
                </terms>
              </locale>
              <citation>
                <layout>
                  <group delimiter=" | ">
                    <date variable="issued">
                      <date-part name="month" form="short" suffix=" "/>
                      <date-part name="year"/>
                    </date>
                    <date variable="issued">
                      <date-part name="month" form="numeric-leading-zeros" suffix="."/>
                      <date-part name="year"/>
                    </date>
                    <number variable="number"/>
                    <text variable="language"/>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("s1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));

        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            // citeproc-js makes a range of the last hyphen pair only (fixRanges).
            "Verão 2021 | Verão.2021 | 2022-4–7890 | sv-SE"
        );
    }
}

