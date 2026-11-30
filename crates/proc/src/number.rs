use crate::prelude::*;
use citeproc_io::NumericToken::{self, *};
use citeproc_io::{roman, NumberLike, NumericValue};
use citeproc_parse::LocatorSegment;
use csl::{
    Atom, Gender, GenderedTermSelector, Locale, LocatorType, MiscTerm, NumberVariable, NumericForm,
    OrdinalTerm, OrdinalTermSelector, PageRangeFormat, SimpleTermSelector, TermForm,
    TermFormExtended, TextTermSelector,
};
use std::fmt::Write;
use std::str::FromStr;

/// Look up a localized locator term by its canonical CSL term name (e.g. `"volume"`,
/// `"folio"`, `"paragraph"`, `"article-locator"`, `"rule"`), handling CSL 1.0.2 / CSL-M
/// aliases (`"article-locator"` -> `"article"`, `"title-locator"` -> `"title"`) and
/// custom terms.
pub fn lookup_locator_term<'a>(
    locale: &'a Locale,
    canonical_name: &str,
    form: TermForm,
    plural: bool,
) -> Option<&'a str> {
    let form_ext = match form {
        TermForm::Long => TermFormExtended::Long,
        TermForm::Short => TermFormExtended::Short,
        TermForm::Symbol => TermFormExtended::Symbol,
        TermForm::Verb => TermFormExtended::Verb,
        TermForm::VerbShort => TermFormExtended::VerbShort,
        TermForm::Static => TermFormExtended::Short,
    };

    let lookup_lt = |lt: LocatorType| {
        locale
            .get_text_term(
                TextTermSelector::Gendered(GenderedTermSelector::Locator(lt, form)),
                plural,
            )
            .filter(|s| !s.is_empty())
    };
    let lookup_misc = |mt: MiscTerm| {
        locale
            .get_text_term(
                TextTermSelector::Simple(SimpleTermSelector::Misc(mt, form_ext)),
                plural,
            )
            .filter(|s| !s.is_empty())
    };

    if let Ok(lt) = LocatorType::from_str(canonical_name) {
        if let Some(term) = lookup_lt(lt) {
            return Some(term);
        }
        // CSL 1.0.2 vs CSL-M / citeproc-js term name fallbacks
        match lt {
            LocatorType::ArticleLocator => {
                if let Some(term) = lookup_lt(LocatorType::Article)
                    .or_else(|| lookup_misc(MiscTerm::Article))
                {
                    return Some(term);
                }
            }
            LocatorType::TitleLocator => {
                if let Some(term) = lookup_lt(LocatorType::Title) {
                    return Some(term);
                }
            }
            _ => {}
        }
    }

    if let Ok(nv) = NumberVariable::from_str(canonical_name) {
        if let Some(term) = locale
            .get_text_term(
                TextTermSelector::Gendered(GenderedTermSelector::Number(nv, form)),
                plural,
            )
            .filter(|s| !s.is_empty())
        {
            return Some(term);
        }
    }

    if let Ok(mt) = MiscTerm::from_str(canonical_name) {
        if let Some(term) = lookup_misc(mt) {
            return Some(term);
        }
    }

    locale
        .get_custom_term(&Atom::from(canonical_name), form_ext, plural)
        .filter(|s| !s.is_empty())
}

fn is_locator_symbol(raw_label: &str) -> bool {
    matches!(raw_label, "§" | "§§" | "¶" | "¶¶")
}

/// Returns `true` when `seg` carries a textual (non-symbol) embedded locator label.
///
/// Upstream `citeproc-js` (`load.js:75-78`) only recognizes textual embedded labels
/// (`vol.`, `ch.`, `sec.`, `p.`, `para.`, `fol.`, `art.`, etc.) and preserves literal
/// `§`/`¶` symbols inside the locator value (e.g. `label="section", locator="§4(a)(2)"`
/// renders `sec. §4(a)(2)`).
fn is_effective_embedded_label(seg: &citeproc_parse::number::LocatorSegment) -> bool {
    seg.explicit_label && !seg.raw_label.as_deref().map_or(false, is_locator_symbol)
}

/// Returns `true` when `raw` starts with an explicit embedded locator label
/// (e.g. `"vol. 1, fol. 186"`, `"art. 105-110"`, `"ch. 10"`, `"p. 5"`).
pub fn locator_has_leading_explicit_label(raw: &str) -> bool {
    citeproc_parse::number::parse_locator_labels(raw, None)
        .first()
        .map_or(false, is_effective_embedded_label)
}

/// Inspect a raw locator string for embedded locator labels, returning
/// `Some((overridden_first_locator_type, first_segment_is_plural))` when at least one
/// embedded label is present.
pub fn embedded_locator_label_override(raw: &str) -> Option<(Option<LocatorType>, bool)> {
    let segs = citeproc_parse::number::parse_locator_labels(raw, None);
    if !segs.iter().any(is_effective_embedded_label) {
        return None;
    }
    let first = segs.first()?;
    let loc_type = if is_effective_embedded_label(first) {
        first
            .label
            .as_deref()
            .and_then(|name| LocatorType::from_str(name).ok())
    } else {
        None
    };
    Some((loc_type, first.is_plural))
}

/// Check whether `raw_label` in `raw` was followed directly by a non-whitespace character
/// (e.g. `"§10"` vs `"§ 10"`).
fn symbol_label_had_space(raw: &str, raw_label: &str) -> bool {
    if !is_locator_symbol(raw_label) {
        return true;
    }
    if let Some(pos) = raw.find(raw_label) {
        let after = &raw[pos + raw_label.len()..];
        after.chars().next().map_or(true, |c| c.is_whitespace())
    } else {
        true
    }
}

/// Replace bare numeric ranges (e.g. `1-6`) inside an unparsed trailing locator string
/// (such as `" pos. 1-6"` after an unrecognized slug) with the locale range delimiter,
/// while preserving escaped hyphens (`\-`) and non-numeric hyphenated words.
fn format_embedded_slug_ranges(s: &str, hyphen: &str) -> SmartString {
    if !s.contains('-') {
        return s.into();
    }
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut out = SmartString::new();
    let mut i = 0;
    while i < len {
        if bytes[i] == b'\\' && i + 1 < len && bytes[i + 1] == b'-' {
            out.push('-');
            i += 2;
            continue;
        }
        if bytes[i] == b'-' && i > 0 && i + 1 < len {
            let prev_is_digit = bytes[i - 1].is_ascii_digit();
            let next_is_digit = bytes[i + 1].is_ascii_digit();
            // Ensure the token before `-` is pure digits (preceded by start/whitespace/punctuation)
            // and the token after `-` is pure digits (followed by end/whitespace/punctuation).
            if prev_is_digit && next_is_digit {
                let mut left = i - 1;
                while left > 0 && bytes[left - 1].is_ascii_digit() {
                    left -= 1;
                }
                let left_ok = left == 0 || !bytes[left - 1].is_ascii_alphabetic();
                let mut right = i + 1;
                while right < len && bytes[right].is_ascii_digit() {
                    right += 1;
                }
                let right_ok = right == len || !bytes[right].is_ascii_alphabetic();
                if left_ok && right_ok {
                    out.push_str(hyphen);
                    i += 1;
                    continue;
                }
            }
        }
        if let Some(ch) = s[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn tokens_to_string_wrapped(
    ts: &[NumericToken],
    locale: &Locale,
    variable: NumberVariable,
    prf: Option<PageRangeFormat>,
    wrap: (&str, &str),
) -> SmartString {
    let mut s = SmartString::new();
    let mut state = State::Normal;
    for t in ts {
        state = match *t {
            Hyphen => {
                if matches!(state, State::Normal) {
                    s.push('-');
                }
                state.see_hyphen()
            }
            Num(i) => {
                let (_, cropped, hyphen, newstate) = state.crop(prf, i, false, "", "");
                hyphen.write(&mut s, locale, variable);
                write!(s, "{}{}{}", wrap.0, cropped, wrap.1).unwrap();
                newstate
            }
            Affixed(ref pre, num, ref suf) => {
                let (prefix, cropped, hyphen, newstate) = state.crop(prf, num, false, pre, suf);
                hyphen.write(&mut s, locale, variable);
                write!(s, "{}{}{}{}{}", wrap.0, prefix, cropped, suf, wrap.1).unwrap();
                newstate
            }
            Roman(i, upper) => {
                let (_, _, hyphen, newstate) = state.crop(prf, i, true, "", "");
                hyphen.write(&mut s, locale, variable);
                if let Some(x) = roman::to(i) {
                    s.push_str(wrap.0);
                    if upper {
                        s.push_str(&x.to_ascii_uppercase());
                    } else {
                        s.push_str(&x);
                    }
                    s.push_str(wrap.1);
                }
                newstate
            }
            Str(ref str) => {
                state
                    .non_num_should_push_hyphen()
                    .write(&mut s, locale, variable);
                s.push_str(&format_embedded_slug_ranges(
                    str,
                    get_hyphen(locale, variable),
                ));
                State::Normal
            }
            Comma => {
                state
                    .non_num_should_push_hyphen()
                    .write(&mut s, locale, variable);
                s.push_str(", ");
                State::Normal
            }
            Ampersand => {
                state
                    .non_num_should_push_hyphen()
                    .write(&mut s, locale, variable);
                s.push(' ');
                s.push_str(get_ampersand(locale));
                s.push(' ');
                State::Normal
            }
            And | CommaAnd => {
                state
                    .non_num_should_push_hyphen()
                    .write(&mut s, locale, variable);
                if *t == CommaAnd {
                    s.push(',');
                }
                s.push(' ');
                s.push_str(locale.and_term(None).unwrap_or("and"));
                s.push(' ');
                State::Normal
            }
        };
    }
    s
}

fn format_locator_segment_value(
    seg: &LocatorSegment,
    locale: &Locale,
    variable: NumberVariable,
    prf: Option<PageRangeFormat>,
    form: NumericForm,
    loc_type: LocatorType,
    wrap: Option<(&str, &str)>,
) -> SmartString {
    let and_term = locale.and_term(None).unwrap_or("and");
    let like = NumberLike::Str(seg.value.as_str().into());
    let parsed = NumericValue::from_localized(and_term)(&like);

    if let Some(wrap_pair) = wrap {
        return match parsed {
            NumericValue::Tokens(_, ref ts, _) => {
                tokens_to_string_wrapped(ts, locale, variable, prf, wrap_pair)
            }
            NumericValue::Str(ref s) => {
                let mut out = SmartString::new();
                out.push_str(wrap_pair.0);
                out.push_str(&format_embedded_slug_ranges(
                    s,
                    get_hyphen(locale, variable),
                ));
                out.push_str(wrap_pair.1);
                out
            }
        };
    }

    if let NumericValue::Tokens(_, ref ts, true) = parsed {
        match form {
            NumericForm::Roman if roman_representable(&parsed) => {
                return roman_lower(ts, locale, variable, prf);
            }
            NumericForm::Ordinal | NumericForm::LongOrdinal => {
                let gender = locale.get_num_gender(variable, loc_type);
                let long = form == NumericForm::LongOrdinal;
                return render_ordinal(ts, locale, variable, prf, gender, long);
            }
            _ => {}
        }
    }

    match parsed {
        NumericValue::Tokens(_, ref ts, _) => {
            tokens_to_string_with_slugs(ts, locale, variable, prf, true)
        }
        NumericValue::Str(ref s) => {
            if prf.is_some() {
                crate::page_range::format_page_range(s, prf, get_hyphen(locale, variable)).into()
            } else {
                format_embedded_slug_ranges(s, get_hyphen(locale, variable))
            }
        }
    }
}

/// Format a locator string containing embedded locator labels (e.g. `"vol. 1, fol. 186, 8 April 1544"`,
/// `"art. 105-110"`, `"10 para. 1-6"`, `"ch. 10 para. 1-6"`).
///
/// Returns `None` if `raw` contains no explicit embedded locator labels.
pub fn format_embedded_locator(
    raw: &str,
    locale: &Locale,
    variable: NumberVariable,
    prf: Option<PageRangeFormat>,
    form: NumericForm,
    default_loc_type: LocatorType,
    label_form: TermForm,
    include_first_label: bool,
) -> Option<SmartString> {
    let segs = citeproc_parse::number::parse_locator_labels(raw, None);
    if !segs.iter().any(is_effective_embedded_label) {
        return None;
    }

    let mut out = SmartString::new();
    let master_label = segs
        .first()
        .filter(|s| is_effective_embedded_label(s))
        .and_then(|s| s.label.as_deref());

    for (idx, seg) in segs.iter().enumerate() {
        let seg_is_effective = is_effective_embedded_label(seg);
        let seg_is_symbol = seg.explicit_label && !seg_is_effective;

        let seg_loc_type = if seg_is_effective {
            seg.label
                .as_deref()
                .and_then(|name| LocatorType::from_str(name).ok())
                .unwrap_or(default_loc_type)
        } else {
            default_loc_type
        };

        // Apply page-range-format ONLY to page segments (not article/chapter/paragraph/etc.).
        let seg_prf = if (idx == 0 && !seg_is_effective)
            || (seg_is_effective && seg.label.as_deref() == Some("page"))
        {
            prf
        } else {
            None
        };

        // Per citeproc-js (util_number.js:580), numeric form (ordinal/roman) applies only
        // to the master label group, not secondary embedded segments.
        let seg_form = if idx == 0 || (seg_is_effective && seg.label.as_deref() == master_label && master_label.is_some()) {
            form
        } else {
            NumericForm::Numeric
        };

        let mut wrap: Option<(&str, &str)> = None;
        let mut suffix_after_value: Option<&str> = None;

        if seg_is_symbol {
            if let Some(raw_lbl) = seg.raw_label.as_deref() {
                out.push_str(raw_lbl);
                if !raw_lbl.ends_with(char::is_whitespace) && symbol_label_had_space(raw, raw_lbl) {
                    out.push(' ');
                }
            }
        } else if seg_is_effective {
            let seg_label_form = if idx == 0 { label_form } else { TermForm::Short };
            let localized = seg
                .label
                .as_deref()
                .and_then(|name| lookup_locator_term(locale, name, seg_label_form, seg.is_plural));

            if let Some(term) = localized {
                if let Some(placeholder_pos) = term.find("%s") {
                    let pre = &term[..placeholder_pos];
                    let suf = &term[placeholder_pos + 2..];
                    if !pre.is_empty() && !suf.is_empty() {
                        // Braced template like `[%s]` wraps each numeric atom.
                        wrap = Some((pre, suf));
                    } else if !pre.is_empty() {
                        if idx > 0 || include_first_label {
                            out.push_str(pre);
                        }
                    } else if !suf.is_empty() {
                        suffix_after_value = Some(suf);
                    }
                } else if idx > 0 || include_first_label {
                    out.push_str(term);
                    let raw_lbl = seg.raw_label.as_deref().unwrap_or("");
                    if !term.ends_with(char::is_whitespace) && symbol_label_had_space(raw, raw_lbl)
                    {
                        out.push(' ');
                    }
                }
            } else if idx > 0 || include_first_label {
                if let Some(raw_lbl) = seg.raw_label.as_deref() {
                    out.push_str(raw_lbl);
                    if !raw_lbl.ends_with(char::is_whitespace)
                        && symbol_label_had_space(raw, raw_lbl)
                    {
                        out.push(' ');
                    }
                }
            }
        }

        let formatted_val = format_locator_segment_value(
            seg,
            locale,
            variable,
            seg_prf,
            seg_form,
            seg_loc_type,
            wrap,
        );
        out.push_str(&formatted_val);
        if let Some(suf) = suffix_after_value {
            out.push_str(suf);
        }
        out.push_str(&seg.separator);
    }

    Some(out)
}

pub fn render_ordinal(
    ts: &[NumericToken],
    locale: &Locale,
    variable: NumberVariable,
    _prf: Option<PageRangeFormat>,
    gender: Gender,
    long: bool,
) -> SmartString {
    let mut s = SmartString::new();
    for token in ts {
        match *token {
            Num(n) | Roman(n, _) => {
                if !long || n == 0 || n > 10 {
                    write!(s, "{}", n).unwrap();
                }
                let term = OrdinalTerm::from_number_for_selector(n, long);
                if let Some(suffix) = locale.get_ordinal_term(OrdinalTermSelector(term, gender)) {
                    s.push_str(suffix);
                }
            }
            Affixed(ref pre, num, ref suf) => {
                write!(s, "{}{}{}", pre, num, suf).unwrap();
            }
            Str(ref str) => {
                s.push_str(&str);
            }
            Comma => s.push_str(", "),
            // en-dash
            Hyphen => s.push_str(get_hyphen(locale, variable)),
            Ampersand => {
                s.push(' ');
                s.push_str(get_ampersand(locale));
                s.push(' ');
            }
            And | CommaAnd => {
                if *token == CommaAnd {
                    s.push(',');
                }
                s.push(' ');
                s.push_str(locale.and_term(None).unwrap_or("and"));
                s.push(' ');
            }
        }
    }
    s
}

fn get_ampersand(locale: &Locale) -> &str {
    let sel = SimpleTermSelector::Misc(MiscTerm::And, TermFormExtended::Symbol);
    // NO fallback; only want the symbol
    if let Some(amp) = locale.simple_terms.get(&sel) {
        amp.singular().trim()
    } else {
        "&"
    }
}

pub fn get_hyphen(locale: &Locale, variable: NumberVariable) -> &str {
    // A few more than the spec's list of en-dashable variables
    // https://github.com/Juris-M/citeproc-js/blob/1aa49dd2ab9a1c85d3060073780d65c86754a438/src/util_number.js#L584
    let get = |term: MiscTerm| {
        let sel = SimpleTermSelector::Misc(term, TermFormExtended::Symbol);
        locale
            .get_simple_term(sel)
            .map(|amp| amp.singular())
            .unwrap_or("\u{2013}")
    };
    match variable {
        NumberVariable::Page
        | NumberVariable::Locator
        | NumberVariable::LocatorExtra
        | NumberVariable::Issue
        | NumberVariable::Volume
        | NumberVariable::Edition
        | NumberVariable::Number => get(MiscTerm::PageRangeDelimiter),
        NumberVariable::CollectionNumber => get(MiscTerm::YearRangeDelimiter),
        _ => "-",
    }
}

#[test]
fn test_get_hyphen() {
    let mut loc = Locale::default();
    assert_eq!(get_hyphen(&loc, NumberVariable::Locator), "\u{2013}");
    loc.simple_terms.insert(
        SimpleTermSelector::Misc(MiscTerm::PageRangeDelimiter, TermFormExtended::Long),
        csl::TermPlurality::Invariant("\u{00a0}\u{2013}\u{00a0}".into()),
    );
    assert_eq!(
        get_hyphen(&loc, NumberVariable::Page),
        "\u{00a0}\u{2013}\u{00a0}"
    );
}

pub fn arabic_number(
    num: &NumericValue,
    locale: &Locale,
    variable: NumberVariable,
    prf: Option<PageRangeFormat>,
) -> SmartString {
    debug!("arabic_number {:?}", num);
    let is_locator = matches!(
        variable,
        NumberVariable::Locator | NumberVariable::LocatorExtra
    );
    if is_locator {
        if let Some(embedded) = format_embedded_locator(
            num.verbatim(),
            locale,
            variable,
            prf,
            NumericForm::Numeric,
            LocatorType::Page,
            TermForm::Short,
            true,
        ) {
            return embedded;
        }
    }
    match num {
        NumericValue::Tokens(_, ts, _) => {
            tokens_to_string_with_slugs(ts, locale, variable, prf, is_locator)
        }
        NumericValue::Str(s) => {
            if prf.is_some() {
                crate::page_range::format_page_range(s, prf, get_hyphen(locale, variable)).into()
            } else if is_locator {
                format_embedded_slug_ranges(s, get_hyphen(locale, variable))
            } else {
                s.as_ref().into()
            }
        }
    }
}

#[derive(Debug, Copy, Clone)]
enum NumBefore {
    SeenNum(u32),
    SeenNumHyphen(u32),
    SeenRoman(u32),
    SeenRomanHyphen(u32),
}
impl NumBefore {
    fn matching_for_crop(&self, _is_roman: bool) -> Option<u32> {
        match *self {
            NumBefore::SeenNumHyphen(n) => Some(n),
            NumBefore::SeenRomanHyphen(n) => Some(n),
            _ => None,
        }
    }
    fn see_num(num: u32, is_roman: bool) -> Self {
        if is_roman {
            NumBefore::SeenRoman(num)
        } else {
            NumBefore::SeenNum(num)
        }
    }
}
#[derive(Debug, Copy, Clone)]
enum State<'a> {
    Normal,
    Hyphenating { prefix: &'a str, last: NumBefore },
}
#[derive(Debug, Copy, Clone)]
enum HyphenInsert {
    None,
    Simple,
    Locale,
}
impl<'a> State<'a> {
    fn crop(
        &self,
        prf: Option<PageRangeFormat>,
        num: u32,
        is_roman: bool,
        pfx: &'a str,
        sfx: &'a str,
    ) -> (&'a str, SmartString, HyphenInsert, Self) {
        use crate::page_range::format_range_second;
        let num_str = || smart_format!("{}", num);
        match *self {
            State::Normal if sfx.is_empty() => (
                pfx,
                num_str(),
                HyphenInsert::None,
                State::Hyphenating {
                    prefix: pfx,
                    last: NumBefore::see_num(num, is_roman),
                },
            ),
            State::Normal => (pfx, num_str(), HyphenInsert::None, State::Normal),
            State::Hyphenating { prefix, last } if pfx == prefix => {
                // Prefixes match, we're going to crop it
                if let Some(last_num) = last.matching_for_crop(is_roman) {
                    if let Some(prf) = prf {
                        let cropped = format_range_second(prf, last_num, num);
                        let crop_prefix = match prf {
                            PageRangeFormat::Expanded => pfx,
                            _ => "",
                        };
                        (crop_prefix, cropped, HyphenInsert::Locale, State::Normal)
                    } else {
                        // The spec says this should be HyphenInsert::Simple, but it breaks
                        // ~ a hundred CSL tests, so the spec is to be ignored...
                        (pfx, num_str(), HyphenInsert::Locale, State::Normal)
                    }
                } else {
                    (pfx, num_str(), HyphenInsert::Simple, State::Normal)
                }
            }
            State::Hyphenating { prefix: _, last: _ } => {
                (pfx, num_str(), HyphenInsert::Simple, State::Normal)
            }
        }
    }
    fn see_hyphen(&self) -> Self {
        match self {
            State::Normal => State::Normal,
            State::Hyphenating { last, prefix } => {
                let neu = match *last {
                    NumBefore::SeenNum(n) => NumBefore::SeenNumHyphen(n),
                    NumBefore::SeenRoman(n) => NumBefore::SeenRomanHyphen(n),
                    a => a,
                };
                State::Hyphenating { last: neu, prefix }
            }
        }
    }
    fn non_num_should_push_hyphen(&self) -> HyphenInsert {
        match self {
            State::Hyphenating { last, .. } => match last {
                NumBefore::SeenNumHyphen(_) | NumBefore::SeenRomanHyphen(_) => HyphenInsert::Simple,
                _ => HyphenInsert::None,
            },
            _ => HyphenInsert::None,
        }
    }
}

impl HyphenInsert {
    fn write(&self, s: &mut SmartString, locale: &Locale, variable: NumberVariable) {
        // eprintln!(" => {:?}", self);
        match self {
            HyphenInsert::Locale => {
                let hyphen = get_hyphen(locale, variable);
                s.push_str(hyphen);
            }
            HyphenInsert::Simple => {
                s.push('-');
            }
            HyphenInsert::None => {}
        }
    }
}

fn tokens_to_string_with_slugs(
    ts: &[NumericToken],
    locale: &Locale,
    variable: NumberVariable,
    prf: Option<PageRangeFormat>,
    format_slug_ranges: bool,
) -> SmartString {
    let mut s = SmartString::new();
    let mut state = State::Normal;
    let mut iter = ts.iter().peekable();
    while let Some(t) = iter.next() {
        // eprintln!("{:?}\n -  {:?}", state, t);
        state = match *t {
            Hyphen => {
                if matches!(state, State::Normal) {
                    s.push('-');
                }
                state.see_hyphen()
            }
            Num(i) => {
                let (_, cropped, hyphen, newstate) = state.crop(prf, i, false, "", "");
                hyphen.write(&mut s, locale, variable);
                write!(s, "{}", cropped).unwrap();
                newstate
            }
            Affixed(ref pre, num, ref suf) => {
                let (prefix, cropped, hyphen, newstate) = state.crop(prf, num, false, pre, suf);
                hyphen.write(&mut s, locale, variable);
                write!(s, "{}{}{}", prefix, cropped, suf).unwrap();
                newstate
            }
            Roman(i, upper) => {
                let (_, _, hyphen, newstate) = state.crop(prf, i, true, "", "");
                hyphen.write(&mut s, locale, variable);
                // Prefer to print roman as roman, because usually roman means a preamble page.
                if let Some(x) = roman::to(i) {
                    if upper {
                        s.push_str(&x.to_ascii_uppercase());
                    } else {
                        s.push_str(&x);
                    }
                }
                newstate
            }
            Str(ref str) => {
                state
                    .non_num_should_push_hyphen()
                    .write(&mut s, locale, variable);
                if format_slug_ranges {
                    s.push_str(&format_embedded_slug_ranges(
                        str,
                        get_hyphen(locale, variable),
                    ));
                } else {
                    s.push_str(&str);
                }
                State::Normal
            }
            Comma => {
                state
                    .non_num_should_push_hyphen()
                    .write(&mut s, locale, variable);
                s.push_str(", ");
                State::Normal
            }
            Ampersand => {
                state
                    .non_num_should_push_hyphen()
                    .write(&mut s, locale, variable);
                s.push(' ');
                s.push_str(get_ampersand(locale));
                s.push(' ');
                State::Normal
            }
            And | CommaAnd => {
                state
                    .non_num_should_push_hyphen()
                    .write(&mut s, locale, variable);
                if *t == CommaAnd {
                    s.push(',');
                }
                s.push(' ');
                s.push_str(locale.and_term(None).unwrap_or("and"));
                s.push(' ');
                State::Normal
            }
        }
    }
    // eprintln!("... Final state: {:?}   =>   {:?}", state, s);
    s
}

/// Numbers bigger than 3999 are too cumbersome anyway
pub fn roman_representable(val: &NumericValue) -> bool {
    match val {
        NumericValue::Tokens(_, ts, _) => ts
            .iter()
            .filter_map(NumericToken::get_num)
            .all(|t| t <= roman::MAX),
        _ => false,
    }
}

pub fn roman_lower(
    ts: &[NumericToken],
    locale: &Locale,
    variable: NumberVariable,
    _prf: Option<PageRangeFormat>,
) -> SmartString {
    let mut s = SmartString::new();
    for t in ts {
        match t {
            Roman(i, _) | Num(i) => {
                if let Some(x) = roman::to(*i) {
                    s.push_str(&x);
                }
            }
            Affixed(ref pre, num, ref suf) => {
                write!(s, "{}{}{}", pre, num, suf).unwrap();
            }
            Str(ref str) => s.push_str(&str),
            Comma => s.push_str(", "),
            // en-dash
            Hyphen => s.push_str(get_hyphen(locale, variable)),
            Ampersand => {
                s.push(' ');
                s.push_str(get_ampersand(locale));
                s.push(' ');
            }
            And | CommaAnd => {
                if *t == CommaAnd {
                    s.push(',');
                }
                s.push(' ');
                s.push_str(locale.and_term(None).unwrap_or("and"));
                s.push(' ');
            }
        }
    }
    s
}

#[test]
fn test_roman_lower() {
    let ts = &[
        NumericToken::Num(3),
        NumericToken::Hyphen,
        NumericToken::Num(11),
        NumericToken::Comma,
        NumericToken::Affixed("".into(), 2, "E".into()),
        NumericToken::Comma,
        NumericToken::Roman(3, false),
        NumericToken::Comma,
        NumericToken::Roman(3, true),
    ];
    assert_eq!(
        &roman_lower(&ts[..], &Locale::default(), NumberVariable::Locator, None),
        "iii\u{2013}xi, 2E, iii, iii"
    );
}

#[cfg(test)]
mod embedded_locator_tests {
    use super::*;

    fn test_locale(extra_terms_xml: &str) -> Locale {
        let xml = format!(
            r#"<locale xmlns="http://purl.org/net/xbiblio/csl" version="1.0" xml:lang="en-US">
                <terms>
                    <term name="page" form="short"><single>p.</single><multiple>pp.</multiple></term>
                    <term name="volume" form="short"><single>vol.</single><multiple>vols.</multiple></term>
                    <term name="folio" form="short"><single>fol.</single><multiple>fols.</multiple></term>
                    <term name="chapter"><single>chapter</single><multiple>chapters</multiple></term>
                    <term name="chapter" form="short"><single>ch.</single><multiple>chs.</multiple></term>
                    <term name="paragraph" form="short"><single>para.</single><multiple>paras.</multiple></term>
                    <term name="figure" form="short"><single>fig.</single><multiple>figs.</multiple></term>
                    <term name="rule" form="short"><single>r.</single><multiple>rr.</multiple></term>
                    <term name="ordinal">th</term>
                    <term name="ordinal-01">st</term>
                    <term name="ordinal-02">nd</term>
                    <term name="ordinal-03">rd</term>
                    <term name="long-ordinal-10">tenth</term>
                    {}
                </terms>
            </locale>"#,
            extra_terms_xml
        );
        Locale::parse(&xml).unwrap()
    }

    #[test]
    fn test_embedded_locator_tricky_plurals() {
        let loc = test_locale("");
        let val = NumericValue::Str("vol. 1, fol. 186, 8 April 1544".into());
        assert!(locator_has_leading_explicit_label(val.verbatim()));
        assert_eq!(
            arabic_number(&val, &loc, NumberVariable::Locator, None),
            "vol. 1, fol. 186, 8 April 1544"
        );
    }

    #[test]
    fn test_embedded_locator_article_no_chicago_truncation() {
        let loc = test_locale(
            r#"<term name="article" form="short"><single>art.</single><multiple>arts.</multiple></term>"#,
        );
        let val = NumericValue::Str("art. 105-110".into());
        assert!(locator_has_leading_explicit_label(val.verbatim()));
        assert_eq!(
            arabic_number(
                &val,
                &loc,
                NumberVariable::Locator,
                Some(PageRangeFormat::Chicago)
            ),
            "arts. 105\u{2013}110"
        );
    }

    #[test]
    fn test_embedded_locator_plural_and_braces_and_slug() {
        let loc = test_locale("");
        let raw_para = NumberLike::Str("10 para. 1-6".into());
        let val = NumericValue::from_localized("and")(&raw_para);
        assert!(!locator_has_leading_explicit_label(val.verbatim()));
        assert_eq!(
            arabic_number(&val, &loc, NumberVariable::Locator, None),
            "10 paras. 1\u{2013}6"
        );

        let raw_r = NumberLike::Str("10 r. 1-6".into());
        let val_r = NumericValue::from_localized("and")(&raw_r);
        assert_eq!(
            arabic_number(&val_r, &loc, NumberVariable::Locator, None),
            "10 rr. 1\u{2013}6"
        );

        let raw_slug = NumberLike::Str("10 pos. 1-6".into());
        let val_slug = NumericValue::from_localized("and")(&raw_slug);
        assert_eq!(
            arabic_number(&val_slug, &loc, NumberVariable::Locator, None),
            "10 pos. 1\u{2013}6"
        );

        let loc_braces = test_locale(r#"<term name="paragraph" form="short">[%s]</term>"#);
        assert_eq!(
            arabic_number(&val, &loc_braces, NumberVariable::Locator, None),
            "10 [1]\u{2013}[6]"
        );

        // Full formatter with form=Ordinal/Roman/LongOrdinal + label_form=Long
        assert_eq!(
            format_embedded_locator(
                "ch. 10 para. 1-6",
                &loc,
                NumberVariable::Locator,
                None,
                NumericForm::Ordinal,
                LocatorType::Page,
                TermForm::Long,
                true,
            )
            .unwrap(),
            "chapter 10th paras. 1\u{2013}6"
        );
        assert_eq!(
            format_embedded_locator(
                "ch. 10 para. 1-6",
                &loc_braces,
                NumberVariable::Locator,
                None,
                NumericForm::Roman,
                LocatorType::Page,
                TermForm::Long,
                true,
            )
            .unwrap(),
            "chapter x [1]\u{2013}[6]"
        );
    }

    #[test]
    fn test_embedded_locator_singular_after_plural() {
        let loc = test_locale("");
        let raw_fig = NumberLike::Str("367-368, fig. 333".into());
        let val = NumericValue::from_localized("and")(&raw_fig);
        assert!(!locator_has_leading_explicit_label(val.verbatim()));
        assert_eq!(
            arabic_number(&val, &loc, NumberVariable::Locator, None),
            "367\u{2013}368, fig. 333"
        );
    }

    #[test]
    fn test_symbol_locator_not_stripped_as_embedded_label() {
        let loc = test_locale("");
        assert!(!locator_has_leading_explicit_label("§4(a)(2)"));
        assert!(embedded_locator_label_override("§4(a)(2)").is_none());
        assert!(format_embedded_locator(
            "§4(a)(2)",
            &loc,
            NumberVariable::Locator,
            None,
            NumericForm::Numeric,
            LocatorType::Section,
            TermForm::Short,
            false,
        )
        .is_none());

        // When combined with a genuine textual embedded label, the literal § symbol is preserved
        assert_eq!(
            format_embedded_locator(
                "vol. 1, §4(a)(2)",
                &loc,
                NumberVariable::Locator,
                None,
                NumericForm::Numeric,
                LocatorType::Page,
                TermForm::Short,
                true,
            )
            .unwrap(),
            "vol. 1, §4(a)(2)"
        );
    }
}
