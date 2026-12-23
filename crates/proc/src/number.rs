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
        NumericValue::Tokens(ref verbatim, ref ts, _) => {
            tokens_to_string_with_slugs(verbatim, ts, locale, variable, prf, true)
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

/// Whether the text of `seg` ends in one of the joiners that `processNumber` splits a field at
/// (`joinerMatchRex`, citeproc_commonjs.js:20187-20194).
fn ends_with_joiner(seg: &citeproc_parse::number::LocatorSegment, locale: &Locale) -> bool {
    let separator = seg.separator.trim_end();
    let tail = if separator.is_empty() {
        seg.value.trim_end()
    } else {
        separator
    };
    tail.ends_with([',', ';', '&', '-', '\u{2013}'])
        || tail
            .split_whitespace()
            .last()
            .map_or(false, |word| word == "and" || Some(word) == locale.and_term(None))
}

/// Format a locator string containing embedded locator labels (e.g. `"vol. 1, fol. 186, 8 April 1544"`,
/// `"art. 105-110"`, `"10 para. 1-6"`, `"ch. 10 para. 1-6"`).
///
/// Returns `None` if `raw` contains no explicit embedded locator labels.
///
/// For the `locator` variable `prf` is the style's `page-range-format`, not gated on the cite's
/// label: citeproc-js decides range by range, from the label the range stands under.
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

    // citeproc-js collapses a locator range only under `p.`, spelled so (`checkPage`,
    // citeproc_commonjs.js:20620-20623): `pp.` or `ch.` leaves it in full. A locator that
    // starts without a label gets `p.` when the cite's label is `page` (:20234-20252).
    let mut under_p = default_loc_type == LocatorType::Page;
    // `origLabel` (:20391-20404): the label that opens a joiner-delimited chunk. A range keeps
    // collapsing under a second label of a chunk that `p.` opened (`p. 5 vol. 10-12`).
    let mut chunk_under_p = under_p;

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

        if seg_is_effective {
            under_p = seg.raw_label.as_deref().map(str::trim) == Some("p.");
            if idx == 0 || ends_with_joiner(&segs[idx - 1], locale) {
                chunk_under_p = under_p;
            }
        }
        let collapses = if variable == NumberVariable::Locator {
            under_p || chunk_under_p
        } else {
            (idx == 0 && !seg_is_effective)
                || (seg_is_effective && seg.label.as_deref() == Some("page"))
        };
        let seg_prf = if collapses { prf } else { None };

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
                if long {
                    if let Some(word) = locale.get_long_ordinal_term(n, gender) {
                        s.push_str(word);
                        continue;
                    }
                    // No long-ordinal-NN defined (or n is out of range): the plain ordinal form
                }
                write!(s, "{}", n).unwrap();
                if let Some(suffix) = locale.get_ordinal_suffix(n, gender) {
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

/// citeproc-js renders `chapter-number`, `collection-number`, `edition`, `issue`, `number`,
/// `number-of-pages`, `number-of-volumes` and `volume` through `processNumber`
/// (`citeproc_commonjs.js:20106`), for `<text variable>` (15641-15647) and `<number>`
/// (15197-15204) alike. The value is split on joiners (`joinerMatchRex`, 20121), and
/// `fixRanges` (20624-20670) with `manglePageNumbers` (20578-20622) turns a hyphen into a
/// range delimiter only between the last two values of a hyphen chain, and only when the
/// first value is numeric: `"2022-4-7890"` becomes `"2022-4–7890"`, `"3-4"` becomes `"3–4"`,
/// and `"TR-15"` keeps its hyphen.
///
/// Returns `None` when the value has no hyphen joiner, or needs a part of `processNumber`
/// not ported here (embedded labels, spaces inside a value, `&`, escapes, quotes, alphabetic
/// particles such as `S12`, subsection ranges such as `12a-c`). Callers then keep their own
/// rendering.
pub fn js_fix_ranges<'a>(
    raw: &'a str,
    locale: &'a Locale,
    variable: NumberVariable,
    has_page_range_format: bool,
) -> Option<SmartString> {
    if !matches!(
        variable,
        NumberVariable::ChapterNumber
            | NumberVariable::CollectionNumber
            | NumberVariable::Edition
            | NumberVariable::Issue
            | NumberVariable::Number
            | NumberVariable::NumberOfPages
            | NumberVariable::NumberOfVolumes
            | NumberVariable::Volume
    ) {
        return None;
    }
    // `normalizeFieldValue` (20163) trims the value.
    let s = raw.trim();
    if s.contains(|c: char| matches!(c, '\\' | '"' | '&' | '\u{feff}')) {
        return None;
    }
    // `parseString` (20262-20296): split into values and the joiners between them.
    let mut values: Vec<&'a str> = Vec::new();
    let mut raw_joiners: Vec<&'a str> = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < s.len() {
        let joiner_len = js_joiner_len(&s[i..]);
        if joiner_len > 0 {
            values.push(&s[start..i]);
            raw_joiners.push(&s[i..i + joiner_len]);
            i += joiner_len;
            start = i;
            continue;
        }
        let c = s[i..].chars().next()?;
        if c.is_whitespace() {
            return None;
        }
        i += c.len_utf8();
    }
    values.push(&s[start..]);
    raw_joiners.push("");
    if !raw_joiners.iter().any(|j| j.contains('-')) {
        return None;
    }
    let and_term = locale.and_term(None).unwrap_or("and");
    for (k, value) in values.iter().enumerate() {
        let value: &str = value;
        if value == "and"
            || value == and_term
            || js_has_label_prefix(value)
            || js_has_particle(value)
        {
            return None;
        }
        // `fixupSubsections` (20219-20231) would merge `12a-c` into one value.
        if k > 0 && raw_joiners[k - 1] == "-" && js_is_subsection_pair(values[k - 1], value) {
            return None;
        }
    }
    // `composeNumberInfo` (20215) drops the spaces around the first hyphen of a joiner.
    let mut joiners: Vec<&'a str> = Vec::with_capacity(raw_joiners.len());
    for joiner in raw_joiners {
        joiners.push(js_normalize_joiner(joiner)?);
    }
    let first = values[0];
    // `fixNumericAndCount` (20375-20414): the first value decides for every value.
    let numeric = js_numeric_head(first);
    let collapsible = js_parse_int(first).is_some() || js_is_roman(first);
    let mut ranges = JsRanges {
        values,
        joiners,
        numeric,
        locale,
        variable,
        has_page_range_format,
    };
    if collapsible {
        ranges.fix_ranges();
    } else if numeric {
        // `fixRanges` (20641-20645): `fixupRangeDelimiter` on every joiner.
        let hyphen = js_fixup_hyphen(locale, variable);
        for joiner in ranges.joiners.iter_mut() {
            if *joiner == "-" {
                *joiner = hyphen;
            }
        }
    }
    let mut out = SmartString::new();
    for (value, joiner) in ranges.values.iter().zip(ranges.joiners.iter()) {
        out.push_str(value);
        out.push_str(joiner);
    }
    Some(out)
}

struct JsRanges<'a> {
    values: Vec<&'a str>,
    joiners: Vec<&'a str>,
    numeric: bool,
    locale: &'a Locale,
    variable: NumberVariable,
    has_page_range_format: bool,
}

impl<'a> JsRanges<'a> {
    /// `fixRanges` (`citeproc_commonjs.js:20639-20669`) for values that share one label.
    fn fix_ranges(&mut self) {
        let mut count = 0u32;
        let mut seen_label = false;
        for i in 0..self.values.len() {
            if seen_label && self.joiners[i] == "-" {
                count = 1;
            } else if seen_label {
                count += 1;
                if count == 2 {
                    self.mangle(i, &mut count);
                }
            } else {
                seen_label = true;
                count = 1;
            }
        }
        if count == 2 {
            let last = self.values.len() - 1;
            self.mangle(last, &mut count);
        }
    }

    /// `manglePageNumbers` (`citeproc_commonjs.js:20578-20622`) outside `page` and `locator`.
    fn mangle(&mut self, i: usize, count: &mut u32) {
        if i < 1 || *count != 2 {
            return;
        }
        if self.joiners[i - 1] != "-" {
            *count = 1;
            return;
        }
        let (prev, cur) = (self.values[i - 1], self.values[i]);
        if !self.has_page_range_format {
            if let (Some(a), Some(b)) = (js_parse_int(prev), js_parse_int(cur)) {
                if a > b {
                    self.joiners[i - 1] = js_fixup_hyphen(self.locale, self.variable);
                    return;
                }
            }
        }
        let all_digits = |v: &str| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit());
        let plain = |v: &str| all_digits(v) || js_is_roman(v);
        if plain(prev) && plain(cur) {
            let delimiter = js_range_delimiter_term(self.locale, MiscTerm::PageRangeDelimiter);
            // The range regex (20610) then re-reads `prev + delimiter + cur`: it matches digit
            // pairs only, and `fixupRangeDelimiter` replaces only a bare hyphen.
            self.joiners[i - 1] =
                if delimiter == "-" && self.numeric && all_digits(prev) && all_digits(cur) {
                    js_fixup_hyphen(self.locale, self.variable)
                } else {
                    delimiter
                };
        } else if self.numeric && js_range_head(prev) && js_range_tail(cur) {
            // The range regex (20610) splits `prev-cur` with exactly `-` as its delimiter.
            self.joiners[i - 1] = js_fixup_hyphen(self.locale, self.variable);
        }
        *count = 0;
    }
}

/// `getTerm(...)` for a range delimiter; the locale loader fills a missing
/// `page-range-delimiter` with an en dash (`citeproc_commonjs.js:9357-9369`).
fn js_range_delimiter_term(locale: &Locale, term: MiscTerm) -> &str {
    locale
        .get_simple_term(SimpleTermSelector::Misc(term, TermFormExtended::Long))
        .map(|t| t.singular())
        .unwrap_or("\u{2013}")
}

/// `fixupRangeDelimiter` (`citeproc_commonjs.js:20553-20576`) for a numeric `-` outside
/// `page` and `locator`.
fn js_fixup_hyphen(locale: &Locale, variable: NumberVariable) -> &str {
    let term = match variable {
        NumberVariable::Issue
        | NumberVariable::Volume
        | NumberVariable::Edition
        | NumberVariable::Number => MiscTerm::PageRangeDelimiter,
        NumberVariable::CollectionNumber => MiscTerm::YearRangeDelimiter,
        _ => return "-",
    };
    match js_range_delimiter_term(locale, term) {
        "" => "\u{2013}",
        delimiter => delimiter,
    }
}

/// Length of the `joinerMatchRex` match (`citeproc_commonjs.js:20121`) at the start of `rest`,
/// for the `;\s+`, `,\s+` and `\s*[\-\u2013]+\s*` alternatives (`&`, `\` and the `and` forms
/// are rejected by the caller).
fn js_joiner_len(rest: &str) -> usize {
    fn space_len(t: &str) -> usize {
        t.len() - t.trim_start_matches(char::is_whitespace).len()
    }
    if rest.starts_with(',') || rest.starts_with(';') {
        let spaces = space_len(&rest[1..]);
        return if spaces > 0 { 1 + spaces } else { 0 };
    }
    let lead = space_len(rest);
    let after_lead = &rest[lead..];
    let dashes = after_lead.len()
        - after_lead
            .trim_start_matches(|c: char| c == '-' || c == '\u{2013}')
            .len();
    if dashes == 0 {
        return 0;
    }
    lead + dashes + space_len(&after_lead[dashes..])
}

/// `joiningSuffix.replace(/\s*-\s*/, "-")` (`citeproc_commonjs.js:20215`); `None` when the
/// joiner holds more than one dash.
fn js_normalize_joiner(joiner: &str) -> Option<&str> {
    match joiner.find('-') {
        None => Some(joiner),
        Some(k) => {
            let before = joiner[..k].trim_matches(char::is_whitespace);
            let after = joiner[k + 1..].trim_matches(char::is_whitespace);
            if before.is_empty() && after.is_empty() {
                Some("-")
            } else {
                None
            }
        }
    }
}

/// The label regex of `parseString` (`citeproc_commonjs.js:20307`) on a value without spaces.
fn js_has_label_prefix(value: &str) -> bool {
    const LONG_LABELS: [&str; 11] = [
        "subpara", "subch", "amend", "bibliog", "annot", "illus", "princ", "intro", "sched",
        "subdiv", "subsec",
    ];
    let lower = value.bytes().take_while(|b| b.is_ascii_lowercase()).count();
    ((1..=4).contains(&lower) && value.as_bytes().get(lower) == Some(&b'.'))
        || LONG_LABELS
            .iter()
            .any(|label| value.strip_prefix(*label).map_or(false, |r| r.starts_with('.')))
}

/// A non-empty particle from `composeNumberInfo` (`citeproc_commonjs.js:20206`):
/// `^([0-9]*[a-zA-Z]+0*)?([0-9]+(?:[a-zA-Z]*|[-,a-zA-Z]+))$`.
fn js_has_particle(value: &str) -> bool {
    let b = value.as_bytes();
    let tail_ok = |t: &[u8]| {
        let d = t.iter().take_while(|c| c.is_ascii_digit()).count();
        d > 0
            && t[d..]
                .iter()
                .all(|&c| c.is_ascii_alphabetic() || c == b'-' || c == b',')
    };
    let digits = b.iter().take_while(|c| c.is_ascii_digit()).count();
    let letters = b[digits..]
        .iter()
        .take_while(|c| c.is_ascii_alphabetic())
        .count();
    if letters == 0 {
        return false;
    }
    let letters_end = digits + letters;
    let zeros = b[letters_end..].iter().take_while(|&&c| c == b'0').count();
    (letters_end..=letters_end + zeros).any(|end| tail_ok(&b[end..]))
}

/// `fixupSubsections` (`citeproc_commonjs.js:20224-20225`) for values without spaces.
fn js_is_subsection_pair(prev: &str, next: &str) -> bool {
    let letters = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphabetic() || b == b',');
    let d = prev.bytes().take_while(|b| b.is_ascii_digit()).count();
    d > 0 && letters(&prev[d..]) && letters(next)
}

/// `mCurrentLabel` of `fixNumericAndCount` (`citeproc_commonjs.js:20383`) for a value without
/// hyphens: `^(?:[0-9]+|[ixv]+)[,:a-zA-Z]*$`.
fn js_numeric_head(value: &str) -> bool {
    let b = value.as_bytes();
    let digits = b.iter().take_while(|c| c.is_ascii_digit()).count();
    let rest = if digits > 0 {
        &b[digits..]
    } else if matches!(b.first(), Some(&(b'i' | b'x' | b'v'))) {
        &b[1..]
    } else {
        return false;
    };
    rest.iter()
        .all(|&c| c.is_ascii_alphabetic() || c == b',' || c == b':')
}

/// JavaScript `parseInt(value)` for a value without spaces or minus signs.
fn js_parse_int(value: &str) -> Option<f64> {
    let t = value.strip_prefix('+').unwrap_or(value);
    let digits = t.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        None
    } else {
        t[..digits].parse().ok()
    }
}

/// `/^[ivxlcmIVXLCM]+$/` (`citeproc_commonjs.js:20398`).
fn js_is_roman(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b"ivxlcmIVXLCM".contains(&b))
}

/// The range regex of `manglePageNumbers` (`citeproc_commonjs.js:20610`), left side up to a
/// bare `-`: `^(?:[0-9]*[a-zA-Z]+0*)?[0-9]+[a-z]*$`.
fn js_range_head(value: &str) -> bool {
    let b = value.as_bytes();
    let mut end = b.len();
    while end > 0 && b[end - 1].is_ascii_lowercase() {
        end -= 1;
    }
    let digits_end = end;
    while end > 0 && b[end - 1].is_ascii_digit() {
        end -= 1;
    }
    if end == digits_end {
        return false;
    }
    let head = &b[..end];
    let d = head.iter().take_while(|c| c.is_ascii_digit()).count();
    head.is_empty() || (head.len() > d && head[d..].iter().all(|c| c.is_ascii_alphabetic()))
}

/// The range regex of `manglePageNumbers` (`citeproc_commonjs.js:20610`), right side after a
/// bare `-`: `^[0-9]+[a-z]*$`.
fn js_range_tail(value: &str) -> bool {
    let digits = value.bytes().take_while(|b| b.is_ascii_digit()).count();
    digits > 0 && value.bytes().skip(digits).all(|b| b.is_ascii_lowercase())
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
        NumericValue::Tokens(verbatim, ts, _) => {
            tokens_to_string_with_slugs(verbatim, ts, locale, variable, prf, is_locator)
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
    Hyphenating {
        prefix: &'a str,
        has_suffix: bool,
        last: NumBefore,
    },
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
        let valid_sfx =
            sfx.bytes().all(|b| b.is_ascii_lowercase()) && (!is_roman || sfx.is_empty());
        match *self {
            State::Normal if valid_sfx => (
                pfx,
                num_str(),
                HyphenInsert::None,
                State::Hyphenating {
                    prefix: pfx,
                    has_suffix: !sfx.is_empty(),
                    last: NumBefore::see_num(num, is_roman),
                },
            ),
            State::Normal => (pfx, num_str(), HyphenInsert::None, State::Normal),
            State::Hyphenating {
                prefix,
                has_suffix,
                last,
            } if pfx == prefix && valid_sfx => {
                // Prefixes match, we're going to crop it
                if let Some(last_num) = last.matching_for_crop(is_roman) {
                    if !has_suffix && sfx.is_empty() {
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
                        (pfx, num_str(), HyphenInsert::Locale, State::Normal)
                    }
                } else {
                    (pfx, num_str(), HyphenInsert::Simple, State::Normal)
                }
            }
            State::Hyphenating {
                prefix: _,
                has_suffix: _,
                last: _,
            } => (pfx, num_str(), HyphenInsert::Simple, State::Normal),
        }
    }
    fn see_hyphen(&self) -> Self {
        match *self {
            State::Normal => State::Normal,
            State::Hyphenating {
                last,
                prefix,
                has_suffix,
            } => {
                let neu = match last {
                    NumBefore::SeenNum(n) => NumBefore::SeenNumHyphen(n),
                    NumBefore::SeenRoman(n) => NumBefore::SeenRomanHyphen(n),
                    a => a,
                };
                State::Hyphenating {
                    last: neu,
                    prefix,
                    has_suffix,
                }
            }
        }
    }
    fn non_num_should_push_hyphen(&self) -> HyphenInsert {
        match self {
            State::Hyphenating {
                last,
                prefix: _,
                has_suffix: _,
            } => match last {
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

/// `fixRanges` (citeproc_commonjs.js:20639-20669) hands `manglePageNumbers` (:20578-20622) only
/// the last two values of a hyphen chain, and only when the second one is a whole number: in
/// `1-3-5` it is `3-5` that gets the range delimiter (`1-3–5`), and in `2-4 edition` the
/// second value is `4 edition`, which the range regex rejects, so the hyphen stays. When the
/// number just read is followed by another hyphen or by a non-numeric remainder, keep a plain
/// hyphen before it and let it start the next pair.
#[allow(clippy::too_many_arguments)]
fn js_range_only_for_last_pair<'a>(
    cropped: SmartString,
    hyphen: HyphenInsert,
    newstate: State<'a>,
    num: u32,
    is_roman: bool,
    pfx: &'a str,
    sfx: &'a str,
    next: Option<&NumericToken>,
    chain_ok: bool,
) -> (SmartString, HyphenInsert, State<'a>) {
    if !chain_ok || !matches!(hyphen, HyphenInsert::Locale) {
        return (cropped, hyphen, newstate);
    }
    match next {
        Some(Hyphen) => (
            smart_format!("{}", num),
            HyphenInsert::Simple,
            State::Hyphenating {
                prefix: pfx,
                has_suffix: !sfx.is_empty(),
                last: NumBefore::see_num(num, is_roman),
            },
        ),
        Some(Str(_)) => (smart_format!("{}", num), HyphenInsert::Simple, State::Normal),
        _ => (cropped, hyphen, newstate),
    }
}

/// Whether the hyphens of `verbatim` are the single `-` joiners that `fixRanges` counts
/// (citeproc_commonjs.js:20218, :20639-20669). `parseString` turns an en dash into a hyphen
/// only for `page` (:20255-20258), and a run of dashes is one joiner that is not `-`.
fn js_hyphen_chain(verbatim: &str, variable: NumberVariable) -> bool {
    let is_dash = |c: char| c == '-' || c == '\u{2013}';
    let is_page = matches!(variable, NumberVariable::Page | NumberVariable::PageFirst);
    let mut last_dash = false;
    for c in verbatim.chars() {
        if c == '\\' || (c == '\u{2013}' && !is_page) {
            return false;
        }
        if is_dash(c) && last_dash {
            return false;
        }
        last_dash = is_dash(c);
    }
    true
}

fn tokens_to_string_with_slugs(
    verbatim: &str,
    ts: &[NumericToken],
    locale: &Locale,
    variable: NumberVariable,
    prf: Option<PageRangeFormat>,
    format_slug_ranges: bool,
) -> SmartString {
    let mut s = SmartString::new();
    let chain_ok = js_hyphen_chain(verbatim, variable);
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
                let (cropped, hyphen, newstate) = js_range_only_for_last_pair(
                    cropped,
                    hyphen,
                    newstate,
                    i,
                    false,
                    "",
                    "",
                    iter.peek().copied(),
                    chain_ok,
                );
                hyphen.write(&mut s, locale, variable);
                write!(s, "{}", cropped).unwrap();
                newstate
            }
            Affixed(ref pre, num, ref suf) => {
                let (prefix, cropped, hyphen, newstate) = state.crop(prf, num, false, pre, suf);
                let (cropped, hyphen, newstate) = js_range_only_for_last_pair(
                    cropped,
                    hyphen,
                    newstate,
                    num,
                    false,
                    pre,
                    suf,
                    iter.peek().copied(),
                    chain_ok,
                );
                let prefix = if matches!(hyphen, HyphenInsert::Simple) { pre.as_str() } else { prefix };
                hyphen.write(&mut s, locale, variable);
                write!(s, "{}{}{}", prefix, cropped, suf).unwrap();
                newstate
            }
            Roman(i, upper) => {
                let (_, cropped, hyphen, newstate) = state.crop(prf, i, true, "", "");
                let (_, hyphen, newstate) = js_range_only_for_last_pair(
                    cropped,
                    hyphen,
                    newstate,
                    i,
                    true,
                    "",
                    "",
                    iter.peek().copied(),
                    chain_ok,
                );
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

/// One entry of `shadow_numbers[var].values` (`processNumber`, citeproc_commonjs.js:20233-20364)
/// as far as the output tree needs it: the text of the value (particle included), the string
/// that joins it to the next value (`joiningSuffix`, which `setStyling` puts on the value's
/// suffix, :20520), and the integer of a `CSL.NumericBlob` (:20921-20926) if the value is one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NumberPart {
    pub text: String,
    pub joiner: String,
    pub num: Option<u64>,
}

/// The length of the joiner at the start of `s`, if one starts there: the alternatives of
/// `joinerMatchRex` in their order (citeproc_commonjs.js:20121).
fn joiner_len(s: &str, split_hyphens: bool, and_term: Option<&str>, range: &str) -> usize {
    let ws = |t: &str| t.len() - t.trim_start().len();
    let strip = s.trim_start();
    let lead = s.len() - strip.len();
    // `\s*&\s*`
    if let Some(rest) = strip.strip_prefix('&') {
        return lead + 1 + ws(rest);
    }
    // `,\s+and\s+` and `\s+and\s+` (and the localized "and" outside English)
    let mut ands: Vec<&str> = vec!["and"];
    if let Some(t) = and_term.filter(|t| !t.is_empty() && *t != "and") {
        ands.push(t);
    }
    for and in &ands {
        if let Some(rest) = strip.strip_prefix(',') {
            let sp = ws(rest);
            if lead == 0 && sp > 0 {
                if let Some(after) = rest[sp..].strip_prefix(and) {
                    let sp2 = ws(after);
                    if sp2 > 0 {
                        return 1 + sp + and.len() + sp2;
                    }
                }
            }
        }
        if lead > 0 {
            if let Some(after) = strip.strip_prefix(and) {
                let sp2 = ws(after);
                if sp2 > 0 {
                    return lead + and.len() + sp2;
                }
            }
        }
    }
    // `;\s+`
    if let Some(rest) = strip.strip_prefix(';') {
        let sp = ws(rest);
        if lead == 0 && sp > 0 {
            return 1 + sp;
        }
    }
    // `,\s+`
    if let Some(rest) = strip.strip_prefix(',') {
        let sp = ws(rest);
        if lead == 0 && sp > 0 {
            return 1 + sp;
        }
    }
    // `\s*\\*[-\u2013]+\s*`
    if split_hyphens {
        let mut end = 0;
        let mut chars = strip.char_indices().peekable();
        while let Some(&(i, c)) = chars.peek() {
            if c == '\\' {
                end = i + 1;
                chars.next();
            } else {
                break;
            }
        }
        let mut dashes = 0;
        while let Some(&(i, c)) = chars.peek() {
            if c == '-' || c == '\u{2013}' {
                end = i + c.len_utf8();
                dashes += 1;
                chars.next();
            } else {
                break;
            }
        }
        if dashes > 0 {
            return lead + end + ws(&strip[end..]);
        }
        // The range delimiter term the value was already rendered with.
        if !range.is_empty() && strip.starts_with(range) {
            return lead + range.len() + ws(&strip[range.len()..]);
        }
    }
    0
}

/// `fixupSubsections` test of the value before a hyphen: `p. 12a` (citeproc_commonjs.js:20224).
fn is_subsection_head(s: &str) -> bool {
    let mut rest = s;
    // `(?:(?:[a-z]|[a-z][a-z]|[a-z][a-z][a-z]|[a-z][a-z][a-z][a-z])\.  *)*`
    loop {
        let letters = rest.bytes().take_while(|b| b.is_ascii_lowercase()).count();
        if (1..=4).contains(&letters) && rest[letters..].starts_with('.') {
            let after = &rest[letters + 1..];
            let sp = after.len() - after.trim_start_matches(' ').len();
            if sp > 0 {
                rest = &after[sp..];
                continue;
            }
        }
        break;
    }
    let digits = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    let tail = &rest[digits..];
    digits > 0 && !tail.is_empty() && tail.chars().all(|c| c == ',' || c.is_ascii_alphabetic())
}

/// Whether `text` holds an embedded label (the label regex of `parseString`,
/// citeproc_commonjs.js:20307): the caller keeps such strings as one leaf.
fn has_embedded_label(text: &str) -> bool {
    let bytes = text.as_bytes();
    for start in 0..bytes.len() {
        if start > 0 && bytes[start - 1] != b' ' {
            continue;
        }
        if !text.is_char_boundary(start) {
            continue;
        }
        let rest = &text[start..];
        let letters = rest.bytes().take_while(|b| b.is_ascii_lowercase()).count();
        if (1..=4).contains(&letters) {
            if let Some(c) = rest[letters..].chars().next() {
                if c == '.' || c == ' ' {
                    return true;
                }
            }
        }
        for word in [
            "subpara", "subch", "amend", "bibliog", "annot", "illus", "princ", "intro", "sched",
            "subdiv", "subsec",
        ] {
            if let Some(after) = rest.strip_prefix(word) {
                if after.starts_with('.') || after.starts_with(' ') {
                    return true;
                }
            }
        }
    }
    false
}

/// The `value` of `composeNumberInfo` (citeproc_commonjs.js:20206): what is left of `val` after
/// its particle, `^([0-9]*[a-zA-Z]+0*)?([0-9]+(?:[a-zA-Z]*|[-,a-zA-Z]+))$`.
fn value_after_particle(val: &str) -> &str {
    let value_ok = |r: &str| {
        let d = r.bytes().take_while(|b| b.is_ascii_digit()).count();
        d > 0 && r[d..].chars().all(|c| c == '-' || c == ',' || c.is_ascii_alphabetic())
    };
    let particle_ok = |p: &str| {
        let d = p.bytes().take_while(|b| b.is_ascii_digit()).count();
        let l = p[d..].bytes().take_while(|b| b.is_ascii_alphabetic()).count();
        l > 0 && p[d + l..].bytes().all(|b| b == b'0')
    };
    let mut cuts: Vec<usize> = val.char_indices().map(|(i, _)| i).collect();
    cuts.push(val.len());
    for &cut in cuts.iter().rev() {
        if cut == 0 {
            break;
        }
        if particle_ok(&val[..cut]) && value_ok(&val[cut..]) {
            return &val[cut..];
        }
    }
    val
}

/// The regex of `manglePageNumbers` (citeproc_commonjs.js:20610) on `particle value joiner
/// particle value`: `^((?:[0-9]*[a-zA-Z]+0*))?([0-9]+[a-z]*)(\s*[^0-9]+\s*)([-,a-zA-Z]?0*)([0-9]+[a-z]*)$`,
/// in the priority order of its backtracking. Returns the first value (groups 1 and 2), the joiner
/// (group 3) and the second value (groups 4 and 5).
fn mangle_match(s: &str) -> Option<(String, String, String)> {
    let c: Vec<char> = s.chars().collect();
    let n = c.len();
    let run = |from: usize, pred: &dyn Fn(char) -> bool| {
        let mut k = from;
        while k < n && pred(c[k]) {
            k += 1;
        }
        k - from
    };
    let digit = |x: char| x.is_ascii_digit();
    let alpha = |x: char| x.is_ascii_alphabetic();
    let lower = |x: char| x.is_ascii_lowercase();
    let zero = |x: char| x == '0';
    // Group 1 options in priority order: (end of particle) then the no-particle alternative.
    let mut starts: Vec<usize> = Vec::new();
    let dmax = run(0, &digit);
    for d in (0..=dmax).rev() {
        let lmax = run(d, &alpha);
        for l in (1..=lmax).rev() {
            let zmax = run(d + l, &zero);
            for z in (0..=zmax).rev() {
                starts.push(d + l + z);
            }
        }
    }
    starts.push(0);
    for p in starts {
        // Group 2: `[0-9]+[a-z]*`
        let d2max = run(p, &digit);
        for d2 in (1..=d2max).rev() {
            let l2max = run(p + d2, &lower);
            for l2 in (0..=l2max).rev() {
                let e2 = p + d2 + l2;
                // Group 3: `\s*[^0-9]+\s*` = one or more non-digits.
                let m3max = run(e2, &|x| !x.is_ascii_digit());
                for m3 in (1..=m3max).rev() {
                    let e3 = e2 + m3;
                    // Group 4: `[-,a-zA-Z]?0*`, group 5: `[0-9]+[a-z]*$`.
                    let mut opts: Vec<usize> = Vec::new();
                    if e3 < n && (c[e3] == '-' || c[e3] == ',' || alpha(c[e3])) {
                        let zmax = run(e3 + 1, &zero);
                        for z in (0..=zmax).rev() {
                            opts.push(e3 + 1 + z);
                        }
                    }
                    let zmax = run(e3, &zero);
                    for z in (0..=zmax).rev() {
                        opts.push(e3 + z);
                    }
                    for e4 in opts {
                        let d5 = run(e4, &digit);
                        if d5 == 0 {
                            continue;
                        }
                        let l5 = run(e4 + d5, &lower);
                        if e4 + d5 + l5 == n {
                            let g = |a: usize, b: usize| c[a..b].iter().collect::<String>();
                            let first = g(0, e2);
                            return Some((first, g(e2, e3), g(e3, n)));
                        }
                    }
                }
            }
        }
    }
    None
}

/// `manglePageNumbers` for the pairs of `fixRanges` (citeproc_commonjs.js:20578-20670) on the
/// values of a page or locator: a pair joined by a range delimiter, both numeric with the same
/// particle, is split again by the regex of :20610, which moves the particle of the second value
/// into the joiner (`S12–S15` is `S12` + `–S` + `15`).
fn mangle_page_pairs(parts: &mut [NumberPart], range: &str) {
    let is_range = |j: &str| j == "-" || j == "\u{2013}" || (!range.is_empty() && j == range);
    let n = parts.len();
    for i in 1..n {
        if !is_range(&parts[i - 1].joiner) || (i + 1 < n && is_range(&parts[i].joiner)) {
            continue;
        }
        let (pa, va) = split_particle(&parts[i - 1].text);
        let (pb, vb) = split_particle(&parts[i].text);
        if pa != pb
            || !va.bytes().next().map_or(false, |b| b.is_ascii_digit())
            || !vb.bytes().next().map_or(false, |b| b.is_ascii_digit())
        {
            continue;
        }
        let joined = format!("{}{}{}", parts[i - 1].text, parts[i - 1].joiner, parts[i].text);
        if let Some((a, j, b)) = mangle_match(&joined) {
            parts[i - 1].text = a;
            parts[i - 1].joiner = j;
            parts[i].text = b;
        }
    }
}

/// `composeNumberInfo`'s `(particle, value)` split (citeproc_commonjs.js:20206).
fn split_particle(val: &str) -> (&str, &str) {
    let v = value_after_particle(val);
    (&val[..val.len() - v.len()], v)
}

/// `processNumber`'s `parseString` (citeproc_commonjs.js:20233-20364) and the collapsibility of
/// `setPluralsAndNumerics` (:20396-20413) applied to the string a number variable renders as,
/// for the values of one label group: splits it at the joiners, and marks the values that
/// `CSL.Util.outputNumericField` makes `CSL.NumericBlob`s with an integer `num` (:20921-20924).
/// Returns `None` for a string with an embedded label, which the caller keeps as one leaf.
pub(crate) fn split_number_parts(
    s: &str,
    split_hyphens: bool,
    and_term: Option<&str>,
    range: &str,
    is_page: bool,
) -> Option<Vec<NumberPart>> {
    // `lst` (values) and `m` (joiners), :20263-20293.
    let mut lst: Vec<String> = Vec::new();
    let mut joiners: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut i = 0;
    while i < s.len() {
        let n = joiner_len(&s[i..], split_hyphens, and_term, range);
        if n > 0 {
            lst.push(std::mem::take(&mut cur));
            joiners.push(s[i..i + n].to_string());
            i += n;
        } else {
            let c = s[i..].chars().next().unwrap();
            cur.push(c);
            i += c.len_utf8();
        }
    }
    lst.push(cur);
    // `fixupSubsections`, :20219-20231.
    let mut k = joiners.len();
    while k > 0 {
        k -= 1;
        if joiners[k] == "-"
            && is_subsection_head(&lst[k])
            && !lst[k + 1].is_empty()
            && lst[k + 1].chars().all(|c| c == ',' || c.is_ascii_alphabetic())
        {
            let merged = format!("{}-{}", lst[k], lst[k + 1]);
            lst[k] = merged;
            lst.remove(k + 1);
            joiners.remove(k);
        }
    }
    if lst.iter().any(|v| has_embedded_label(v)) {
        return None;
    }
    let count = lst.len();
    let mut parts: Vec<NumberPart> = lst
        .into_iter()
        .enumerate()
        .map(|(idx, text)| NumberPart {
            text,
            joiner: if idx + 1 < count { joiners[idx].clone() } else { String::new() },
            num: None,
        })
        .collect();
    if is_page {
        mangle_page_pairs(&mut parts, range);
    }
    // Collapsibility of the (single) label group follows its first value (:20396-20412).
    let first = value_after_particle(&parts[0].text);
    let collapsible = first.bytes().next().map_or(false, |b| b.is_ascii_digit())
        || (!first.is_empty() && first.chars().all(|c| "ivxlcmIVXLCM".contains(c)));
    if collapsible {
        for part in parts.iter_mut() {
            let value = value_after_particle(&part.text);
            if !value.is_empty() && !value.starts_with('0') && value.bytes().all(|b| b.is_ascii_digit())
            {
                part.num = value.parse::<u64>().ok().filter(|n| *n <= 9_007_199_254_740_991);
            }
        }
    }
    Some(parts)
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

#[cfg(test)]
mod js_fix_ranges_tests {
    use super::*;

    fn locale_with_page_range_delimiter(delimiter: &str) -> Locale {
        let mut loc = Locale::default();
        loc.simple_terms.insert(
            SimpleTermSelector::Misc(MiscTerm::PageRangeDelimiter, TermFormExtended::Long),
            csl::TermPlurality::Invariant(delimiter.into()),
        );
        loc
    }

    /// citeproc-js 1.4.63 parity corpus, report number `2022-4-7890`: en-US styles print
    /// `2022-4–7890` (e.g. academy-of-management-perspectives); fr-FR, whose
    /// `page-range-delimiter` is U+2011, prints `2022-4‑7890` (e.g. archeologie-medievale).
    #[test]
    fn only_the_last_pair_of_a_hyphen_chain_is_a_range() {
        let en = locale_with_page_range_delimiter("\u{2013}");
        assert_eq!(
            js_fix_ranges("2022-4-7890", &en, NumberVariable::Number, false).as_deref(),
            Some("2022-4\u{2013}7890")
        );
        assert_eq!(
            js_fix_ranges("2022-4-7890", &en, NumberVariable::Number, true).as_deref(),
            Some("2022-4\u{2013}7890")
        );
        let fr = locale_with_page_range_delimiter("\u{2011}");
        assert_eq!(
            js_fix_ranges("2022-4-7890", &fr, NumberVariable::Number, false).as_deref(),
            Some("2022-4\u{2011}7890")
        );
    }

    /// CSL test suite: `bugreports_NumberInMacroWithVerticalAlign` (edition `3-5` -> `3–5`)
    /// and `fullstyles_ABdNT` (`<text variable="issue"/>`, `3-4` -> `3–4`).
    #[test]
    fn single_numeric_pair_is_a_range() {
        let en = locale_with_page_range_delimiter("\u{2013}");
        assert_eq!(
            js_fix_ranges("3-5", &en, NumberVariable::Edition, false).as_deref(),
            Some("3\u{2013}5")
        );
        assert_eq!(
            js_fix_ranges("3-4", &en, NumberVariable::Issue, false).as_deref(),
            Some("3\u{2013}4")
        );
    }

    /// A non-numeric first value keeps every hyphen (`TR-15`, zinc-whitespace items); pages
    /// and locators keep their own range handling.
    #[test]
    fn non_numeric_values_and_page_variables_are_left_alone() {
        let en = locale_with_page_range_delimiter("\u{2013}");
        assert_eq!(
            js_fix_ranges("TR-15", &en, NumberVariable::Number, false).as_deref(),
            Some("TR-15")
        );
        assert_eq!(js_fix_ranges("3-5", &en, NumberVariable::Page, false), None);
        assert_eq!(js_fix_ranges("12", &en, NumberVariable::Volume, false), None);
    }
}

#[cfg(test)]
mod alphanumeric_suffix_range_tests {
    use super::*;

    fn locale_with_page_range_delimiter(delimiter: &str) -> Locale {
        let mut loc = Locale::default();
        loc.simple_terms.insert(
            SimpleTermSelector::Misc(MiscTerm::PageRangeDelimiter, TermFormExtended::Long),
            csl::TermPlurality::Invariant(delimiter.into()),
        );
        loc
    }

    #[test]
    fn lowercase_alphanumeric_suffix_ranges_use_locale_delimiter_without_cropping() {
        let en = Locale::default();
        let raw = NumberLike::Str("1a-1d".into());
        let val = NumericValue::from_localized("and")(&raw);
        assert_eq!(
            arabic_number(&val, &en, NumberVariable::Locator, None),
            "1a\u{2013}1d"
        );

        let fr = locale_with_page_range_delimiter("\u{2011}");
        assert_eq!(
            arabic_number(&val, &fr, NumberVariable::Locator, None),
            "1a\u{2011}1d"
        );

        let raw_mixed = NumberLike::Str("1a-2".into());
        let mixed = NumericValue::from_localized("and")(&raw_mixed);
        assert_eq!(
            arabic_number(
                &mixed,
                &en,
                NumberVariable::Locator,
                Some(PageRangeFormat::Minimal)
            ),
            "1a\u{2013}2"
        );

        let raw_long = NumberLike::Str("101a-105d".into());
        let long_range = NumericValue::from_localized("and")(&raw_long);
        assert_eq!(
            arabic_number(
                &long_range,
                &en,
                NumberVariable::Locator,
                Some(PageRangeFormat::Minimal)
            ),
            "101a\u{2013}105d"
        );

        if let NumericValue::Tokens(_, ref ts, _) = val {
            assert_eq!(
                tokens_to_string_wrapped(
                    ts,
                    &en,
                    NumberVariable::Locator,
                    Some(PageRangeFormat::Minimal),
                    ("[", "]"),
                ),
                "[1a]\u{2013}[1d]"
            );
        } else {
            panic!("expected tokenized 1a-1d");
        }
    }

    #[test]
    fn uppercase_alphanumeric_suffix_ranges_keep_hyphen() {
        let en = Locale::default();
        let raw = NumberLike::Str("1A-1D".into());
        let val = NumericValue::from_localized("and")(&raw);
        assert_eq!(
            arabic_number(&val, &en, NumberVariable::Locator, None),
            "1A-1D"
        );
        assert_eq!(
            arabic_number(
                &val,
                &en,
                NumberVariable::Locator,
                Some(PageRangeFormat::Minimal)
            ),
            "1A-1D"
        );
    }
}

