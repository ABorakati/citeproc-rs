// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! The string side of `CSL.Output.Queue.prototype.append` and `CSL.Util.FlipFlopper.processTags`
//! (citeproc_commonjs.js 1.4.63, `JS:` lines below): finding the markup tags and quote marks of
//! a field string, pairing them (`_doppelString`, `_pushNestingState`), and turning what is left
//! into nested nodes (`_undoppelToQueue`). Which value each tag gets (`italic` or `normal`,
//! outer or inner quotes) depends on the decorations around the text, which the finished tree
//! knows: `flip_flop::resolve` decides that.
//!
//! citeproc-js does not parse HTML. It only knows the tags of `_nestingData` and the straight and
//! locale quote marks; every other `<` or `&` is text.

use crate::output::micro_html::MicroNode;
use crate::output::{FormatCmd, LocalizedQuotes};
use smallvec::{smallvec, SmallVec};
use std::borrow::Cow;

/// How deep the tags and quotes of one field string may nest; a pair further in stays literal
/// text. citeproc-js has no limit, but the passes over the finished tree (and its clone and drop)
/// recurse once per level, and a stack overflow cannot be caught. 64 is far above real titles
/// (under 10) and fits the 2 MiB default thread stack at least four times over, debug build
/// included (see `nesting_tests`).
const MAX_NESTING: usize = 64;

/// `CSL.ROMANESQUE_REGEXP` (JS:705), one character.
pub(crate) fn is_romanesque(c: char) -> bool {
    matches!(c,
        '-' | '0'..='9' | 'a'..='z' | 'A'..='Z'
        | '\u{0e01}'..='\u{0e5b}' | '\u{00c0}'..='\u{017f}' | '\u{0370}'..='\u{03ff}'
        | '\u{0400}'..='\u{052f}' | '\u{0590}'..='\u{05d4}' | '\u{05d6}'..='\u{05ff}'
        | '\u{1f00}'..='\u{1fff}' | '\u{0600}'..='\u{06ff}' | '\u{200c}' | '\u{200d}'
        | '\u{200e}' | '\u{0218}' | '\u{0219}' | '\u{021a}' | '\u{021b}'
        | '\u{202a}'..='\u{202e}')
}

/// `\s` of a JavaScript regular expression.
fn is_js_space(c: char) -> bool {
    matches!(c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}'
        | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}'
        | '\u{3000}' | '\u{feff}')
}

/// `str.replace(/\s+'/g, " '")`, and, unless `not_serious`, `str.replace(/^'/g, " '")`.
/// JS:5300-5304.
pub(crate) fn space_before_apostrophes(s: &str, not_serious: bool) -> Cow<'_, str> {
    if !s.contains('\'') {
        return Cow::Borrowed(s);
    }
    let mut out = std::string::String::with_capacity(s.len() + 1);
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if is_js_space(c) {
            let mut end = i + c.len_utf8();
            while let Some(&(j, d)) = chars.peek() {
                if !is_js_space(d) {
                    break;
                }
                end = j + d.len_utf8();
                chars.next();
            }
            if s[end..].starts_with('\'') {
                chars.next();
                out.push_str(" '");
            } else {
                out.push_str(&s[i..end]);
            }
        } else {
            out.push(c);
        }
    }
    if !not_serious && out.starts_with('\'') {
        out.replace_range(..1, " '");
    }
    Cow::Owned(out)
}

/// The run of `CSL.TERMINAL_PUNCTUATION` at the start of the string that `Queue.append` moves
/// into the prefix, and the rest. Nothing moves when the string starts with a space or when
/// nothing would be left. JS:5336-5347.
pub(crate) fn split_leading_punctuation(s: &str) -> (&str, &str) {
    if s.starts_with(' ') {
        return ("", s);
    }
    let rest = s.trim_start_matches(|c| matches!(c, ':' | '.' | ';' | '!' | '?' | ' '));
    let lead = &s[..s.len() - rest.len()];
    if rest.is_empty() || lead.is_empty() {
        ("", s)
    } else {
        (lead, rest)
    }
}

/// `romanesque ’ romanesque` becomes `romanesque ' romanesque`, matches not overlapping. JS:21634.
fn straighten_apostrophes(s: &str) -> Cow<'_, str> {
    if !s.contains('\u{2019}') {
        return Cow::Borrowed(s);
    }
    let chars: Vec<char> = s.chars().collect();
    let mut out = std::string::String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if i + 2 < chars.len()
            && is_romanesque(chars[i])
            && chars[i + 1] == '\u{2019}'
            && is_romanesque(chars[i + 2])
        {
            out.push(chars[i]);
            out.push('\'');
            out.push(chars[i + 2]);
            i += 3;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    Cow::Owned(out)
}

/// The two `_doppelString` normalizations of `<span>` (JS:21433-21434): the small-caps span and
/// the `nocase` and `nodecor` spans lose their stray whitespace and attributes.
fn normalize_spans(s: &str) -> Cow<'_, str> {
    if !s.contains("<span") {
        return Cow::Borrowed(s);
    }
    let mut out = std::string::String::with_capacity(s.len());
    let mut rest = s;
    while let Some(p) = rest.find("<span") {
        out.push_str(&rest[..p]);
        let after = &rest[p + 5..];
        let a2 = after.trim_start_matches(is_js_space);
        let mut replaced = None;
        if a2.len() < after.len() {
            if let Some(r) = a2.strip_prefix("style=\"font-variant:") {
                let r = r.trim_start_matches(is_js_space);
                if let Some(r) = r.strip_prefix("small-caps") {
                    let r = r.strip_prefix(';').unwrap_or(r);
                    if let Some(r) = r.strip_prefix('"') {
                        if let Some(gt) = r.find('>') {
                            replaced = Some((&r[gt + 1..], "<span style=\"font-variant:small-caps;\">"));
                        }
                    }
                }
            } else {
                for (attr, tag) in [
                    ("class=\"nocase\"", "<span class=\"nocase\">"),
                    ("class=\"nodecor\"", "<span class=\"nodecor\">"),
                ] {
                    if let Some(r) = a2.strip_prefix(attr) {
                        if let Some(gt) = r.find('>') {
                            replaced = Some((&r[gt + 1..], tag));
                            break;
                        }
                    }
                }
            }
        }
        match replaced {
            Some((tail, tag)) => {
                out.push_str(tag);
                rest = tail;
            }
            None => {
                out.push_str("<span");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    NoCase,
    NoDecor,
    Format(FormatCmd),
    /// ` "` and `("`
    DoubleQuote,
    /// ` '` and `('`
    SingleQuote,
    /// The opening quote of the locale (`open-quote`).
    LocaleOuter,
    /// The opening inner quote of the locale (`open-inner-quote`).
    LocaleInner,
}

/// An entry of `_nestingData`.
#[derive(Clone, Copy)]
struct Opener<'a> {
    key: &'a str,
    kind: Kind,
    closer: &'a str,
}

const BASE_OPENERS: [Opener<'static>; 12] = [
    Opener { key: "<span class=\"nocase\">", kind: Kind::NoCase, closer: "</span>" },
    Opener { key: "<span class=\"nodecor\">", kind: Kind::NoDecor, closer: "</span>" },
    Opener {
        key: "<span style=\"font-variant:small-caps;\">",
        kind: Kind::Format(FormatCmd::FontVariantSmallCaps),
        closer: "</span>",
    },
    Opener { key: "<sc>", kind: Kind::Format(FormatCmd::FontVariantSmallCaps), closer: "</sc>" },
    Opener { key: "<i>", kind: Kind::Format(FormatCmd::FontStyleItalic), closer: "</i>" },
    Opener { key: "<b>", kind: Kind::Format(FormatCmd::FontWeightBold), closer: "</b>" },
    Opener { key: "<sup>", kind: Kind::Format(FormatCmd::VerticalAlignmentSuperscript), closer: "</sup>" },
    Opener { key: "<sub>", kind: Kind::Format(FormatCmd::VerticalAlignmentSubscript), closer: "</sub>" },
    Opener { key: " \"", kind: Kind::DoubleQuote, closer: "\"" },
    Opener { key: " '", kind: Kind::SingleQuote, closer: "'" },
    Opener { key: "(\"", kind: Kind::DoubleQuote, closer: "\"" },
    Opener { key: "('", kind: Kind::SingleQuote, closer: "'" },
];

const BASE_CLOSERS: [&'static str; 8] = [
    "</span>", "</sc>", "</i>", "</b>", "</sup>", "</sub>", "\"", "'",
];

const BASE_FIRST_BYTE_MASK: [u64; 4] = [
    (1u64 << (b'<' as u32))
        | (1u64 << (b' ' as u32))
        | (1u64 << (b'(' as u32))
        | (1u64 << (b'"' as u32))
        | (1u64 << (b'\'' as u32)),
    0,
    0,
    0,
];

/// `_nestingData`, `_tagRex` and the quote form (`_setOuterQuoteForm`) of one `processTags` run.
struct Registry<'a> {
    extra_openers: [Option<Opener<'a>>; 2],
    extra_openers_len: usize,
    extra_closers: [&'a str; 2],
    extra_closers_len: usize,
    /// 256-bit bitmap of the first byte of every non-empty `alt`.
    first_byte_mask: [u64; 4],
}

impl<'a> Registry<'a> {
    /// JS:21173-21369.
    fn new(quotes: &'a LocalizedQuotes) -> Registry<'a> {
        let mut extra_openers: [Option<Opener<'a>>; 2] = [None, None];
        let mut extra_openers_len = 0usize;
        let mut extra_closers: [&'a str; 2] = ["", ""];
        let mut extra_closers_len = 0usize;
        let mut first_byte_mask = BASE_FIRST_BYTE_MASK;

        let straight = |s: &str| matches!(s, " \"" | " '" | "\"" | "'");
        let mut add = |key: &'a str, kind: Kind, closer: &'a str| {
            let opener = Opener { key, kind, closer };
            if extra_openers_len > 0 && extra_openers[0].unwrap().key == key {
                extra_openers[0] = Some(opener);
            } else {
                extra_openers[extra_openers_len] = Some(opener);
                extra_openers_len += 1;
            }
            if let Some(&b) = key.as_bytes().first() {
                first_byte_mask[(b >> 6) as usize] |= 1u64 << (b & 63);
            }
        };
        let (open, close) = (quotes.outer.0.as_ref(), quotes.outer.1.as_ref());
        if !open.is_empty() && !close.is_empty() && !straight(open) {
            add(open, Kind::LocaleOuter, close);
        }
        let (open, close) = (quotes.inner.0.as_ref(), quotes.inner.1.as_ref());
        if !open.is_empty() && !close.is_empty() && !straight(open) {
            add(open, Kind::LocaleInner, close);
        }
        for i in 0..extra_openers_len {
            let closer = extra_openers[i].unwrap().closer;
            if !BASE_CLOSERS.contains(&closer)
                && !extra_closers[..extra_closers_len].contains(&closer)
            {
                extra_closers[extra_closers_len] = closer;
                extra_closers_len += 1;
                if let Some(&b) = closer.as_bytes().first() {
                    first_byte_mask[(b >> 6) as usize] |= 1u64 << (b & 63);
                }
            }
        }
        Registry {
            extra_openers,
            extra_openers_len,
            extra_closers,
            extra_closers_len,
            first_byte_mask,
        }
    }

    #[inline]
    fn opener(&self, tag: &str) -> Option<Opener<'a>> {
        // Check extra_openers first so a locale key replacing a base key wins.
        for i in 0..self.extra_openers_len {
            let o = self.extra_openers[i].unwrap();
            if o.key == tag {
                return Some(o);
            }
        }
        for &o in &BASE_OPENERS {
            if o.key == tag {
                return Some(o);
            }
        }
        None
    }

    #[inline]
    fn match_alt(&self, tail: &str) -> Option<&'a str> {
        let b = tail.as_bytes()[0];
        if b == b'<' {
            for &o in &BASE_OPENERS[..8] {
                if tail.starts_with(o.key) {
                    return Some(o.key);
                }
            }
        } else if b == b' ' {
            if tail.starts_with(" \"") {
                return Some(" \"");
            }
            if tail.starts_with(" '") {
                return Some(" '");
            }
        } else if b == b'(' {
            if tail.starts_with("(\"") {
                return Some("(\"");
            }
            if tail.starts_with("('") {
                return Some("('");
            }
        }
        for i in 0..self.extra_openers_len {
            let key = self.extra_openers[i].unwrap().key;
            if !key.is_empty() && tail.starts_with(key) {
                return Some(key);
            }
        }
        if b == b'<' {
            for &c in &BASE_CLOSERS[..6] {
                if tail.starts_with(c) {
                    return Some(c);
                }
            }
        } else if b == b'"' {
            return Some("\"");
        } else if b == b'\'' {
            return Some("'");
        }
        for i in 0..self.extra_closers_len {
            let c = self.extra_closers[i];
            if !c.is_empty() && tail.starts_with(c) {
                return Some(c);
            }
        }
        None
    }
}

#[inline]
fn prepend_cow(s: &mut Cow<'_, str>, prefix: &str) {
    if prefix.is_empty() {
        return;
    }
    match s {
        Cow::Borrowed("") => *s = Cow::Owned(std::string::String::from(prefix)),
        Cow::Borrowed(b) => {
            let mut owned = std::string::String::with_capacity(prefix.len() + b.len());
            owned.push_str(prefix);
            owned.push_str(b);
            *s = Cow::Owned(owned);
        }
        Cow::Owned(owned) => owned.insert_str(0, prefix),
    }
}

/// `_tagRex.matchAll` and `_tagRex.splitAll`: the strings between the tags, and the tags.
/// Note: when `tags` is empty, `strings` is left empty since `process_tags` returns `None` immediately.
fn tokenize<'s, 'q>(
    s: &'s str,
    reg: &Registry<'q>,
) -> (SmallVec<[Cow<'s, str>; 8]>, SmallVec<[&'q str; 8]>) {
    let mut strings: SmallVec<[Cow<'s, str>; 8]> = SmallVec::new();
    let mut tags: SmallVec<[&'q str; 8]> = SmallVec::new();
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut start = 0;
    let mut i = 0;
    while i < len {
        let b = bytes[i];
        if (reg.first_byte_mask[(b >> 6) as usize] & (1u64 << (b & 63))) != 0 {
            if let Some(alt) = reg.match_alt(&s[i..]) {
                strings.push(Cow::Borrowed(&s[start..i]));
                tags.push(alt);
                i += alt.len();
                start = i;
                continue;
            }
        }
        if b < 0x80 {
            i += 1;
        } else {
            i += s[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    if !tags.is_empty() {
        strings.push(Cow::Borrowed(&s[start..]));
    }
    (strings, tags)
}

/// What `_tryOpen` and `_tryClose` return when something is wrong (JS:21371-21420).
enum Info {
    /// `{fixtag: pos}`: the tag at `pos` has no partner.
    Fix(usize),
    /// `{nocase: {open, close}}`
    NoCase(usize, usize),
}

/// An entry of `_nestingState`.
struct State<'a> {
    kind: Kind,
    closer: &'a str,
    pos: usize,
}

/// `_apostropheForce` (JS:21507-21516).
fn apostrophe_force(tag: &str, s: &str) -> Option<&'static str> {
    if tag == "'" {
        if s.chars().next().map_or(false, |c| !matches!(c, ',' | '.' | '?' | ':' | ';' | ' ')) {
            return Some("\u{2019}");
        }
    } else if tag == " '" && s.starts_with(' ') {
        return Some(" \u{2019}");
    }
    None
}

/// `CSL.Util.FlipFlopper.processTags` (JS:21628-21732) on the string of a leaf: the children it
/// builds, or `None` when the string holds no tag and the leaf stays as it is (JS:21637).
///
/// A tag becomes a node of its own kind whose decoration is not resolved yet: `Formatted` holds
/// the tag's own command, `Quoted::is_inner` the value `outer` of `_nestingData` (after
/// `_setOuterQuoteForm`) that the tag takes outside of any other quote.
fn may_contain_tag_or_quote(blob: &str, quotes: &LocalizedQuotes) -> bool {
    // Fast SIMD byte scan for `<`, `"`, `'`, or any non-ASCII byte (covers `\u{2019}` and
    // non-ASCII localized quotes like “ ” ‘ ’ « » „). Only falls through to full `Registry::new`
    // + tokenization when at least one trigger character or localized delimiter is actually present.
    let (has_trigger, has_non_ascii) = crate::simd::scan_tag_or_quote_flags(blob.as_bytes());
    if has_trigger {
        return true;
    }
    if has_non_ascii {
        if blob.contains('\u{2019}') {
            return true;
        }
        for q in [
            quotes.outer.0.as_ref(),
            quotes.outer.1.as_ref(),
            quotes.inner.0.as_ref(),
            quotes.inner.1.as_ref(),
        ] {
            if !q.is_empty() && blob.contains(q) {
                return true;
            }
        }
    } else {
        // Pure ASCII without `<`, `"`, `'`: only check ASCII localized quote delimiters if any.
        for q in [
            quotes.outer.0.as_ref(),
            quotes.outer.1.as_ref(),
            quotes.inner.0.as_ref(),
            quotes.inner.1.as_ref(),
        ] {
            if !q.is_empty() && q.is_ascii() && blob.contains(q) {
                return true;
            }
        }
    }
    false
}

pub(crate) fn process_tags(blob: &str, quotes: &LocalizedQuotes) -> Option<Vec<MicroNode>> {
    if !may_contain_tag_or_quote(blob, quotes) {
        return None;
    }
    let reg = Registry::new(quotes);
    // JS:21630-21633
    let leading_space = blob.starts_with(' ') && {
        let rest = blob.trim_start_matches(is_js_space);
        !(rest.len() < blob.len() && rest.starts_with(|c| c == '\'' || c == '"'))
    };
    // JS:21634-21635
    let straightened = straighten_apostrophes(blob);
    let mut src = std::string::String::with_capacity(1 + straightened.len());
    src.push(' ');
    src.push_str(&straightened);
    let src = normalize_spans(&src);
    let (mut strings, mut tags) = tokenize(&src, &reg);
    if tags.is_empty() {
        return None;
    }
    // _doppelString: a quote that follows an opener directly gets a forced space (JS:21446-21455)
    let mut forced: SmallVec<[bool; 8]> = SmallVec::new();
    // The positions of those tags, ascending
    let mut forced_tags: SmallVec<[usize; 4]> = SmallVec::new();
    for i in 0..tags.len() - 1 {
        if reg.opener(tags[i]).is_some() {
            if strings[i + 1].is_empty() && (tags[i + 1] == "\"" || tags[i + 1] == "'") {
                tags[i + 1] = if tags[i + 1] == "\"" { " \"" } else { " '" };
                forced.push(true);
                forced_tags.push(i + 1);
            } else {
                forced.push(false);
            }
        }
    }
    // `doppel.forcedSpaces[i]` with JS indexing: negative or past the end is `undefined`
    let forced_at = |i: isize| i >= 0 && forced.get(i as usize) == Some(&true);

    // The tags of a `nocase` pair that closed: citeproc-js blanks them (JS:21677-21680); here they
    // stay, as the `NoCase` nodes the text-case code needs, and no longer count as tags.
    let mut nocase: SmallVec<[bool; 8]> = smallvec![false; tags.len()];
    let mut nesting: SmallVec<[State<'_>; 8]> = SmallVec::new();
    for i in 0..tags.len() {
        let tag = tags[i];
        if let Some(apostrophe) = apostrophe_force(tag, &strings[i + 1]) {
            prepend_cow(&mut strings[i + 1], apostrophe);
            tags[i] = "";
            continue;
        }
        let mut info;
        loop {
            // _pushNestingState (JS:21422-21428)
            info = if let Some(op) = reg.opener(tag) {
                // _tryOpen (JS:21371-21393). The opener expression of a quote matches every
                // tag; the one of any other tag matches every opener.
                nesting.push(State {
                    kind: op.kind,
                    closer: op.closer,
                    pos: i,
                });
                None
            } else {
                // _tryClose (JS:21395-21420)
                match nesting.last() {
                    Some(top) if tag == top.closer => {
                        let top = nesting.pop().unwrap();
                        if top.kind == Kind::NoCase {
                            Some(Info::NoCase(top.pos, i))
                        } else {
                            None
                        }
                    }
                    Some(top) => Some(Info::Fix(top.pos)),
                    None => Some(Info::Fix(i)),
                }
            };
            match info {
                Some(Info::Fix(fixtag)) => {
                    if reg.opener(tag).is_none() && tag == "'" {
                        prepend_cow(&mut strings[i + 1], "\u{2019}");
                        tags[i] = "";
                    } else {
                        let mut failed = tags[fixtag];
                        if forced_at(fixtag as isize - 1) {
                            if let Some(ch) = failed.chars().next() {
                                failed = &failed[ch.len_utf8()..];
                            }
                        }
                        prepend_cow(&mut strings[fixtag + 1], failed);
                        tags[fixtag] = "";
                    }
                    if !nesting.is_empty() {
                        if tag != "'" {
                            nesting.pop();
                        } else {
                            break;
                        }
                    } else {
                        break;
                    }
                }
                Some(Info::NoCase(open, close)) => {
                    nocase[open] = true;
                    nocase[close] = true;
                    break;
                }
                None => break,
            }
        }
        if let Some(Info::Fix(_)) = info {
            prepend_cow(&mut strings[i + 1], tags[i]);
            tags[i] = "";
        }
    }
    // Stray tags are neutralized here (JS:21694-21706)
    while let Some(state) = nesting.pop() {
        let pos = state.pos;
        if tags[pos] == " '" || tags[pos] == "'" {
            prepend_cow(&mut strings[pos + 1], " \u{2019}");
        } else {
            prepend_cow(&mut strings[pos + 1], tags[pos]);
        }
        tags[pos] = "";
    }
    // The tags left are balanced pairs. Those beyond `MAX_NESTING` become text too, which
    // bounds the depth of the tree built below and so of everything done with it.
    if tags.len() > 2 * MAX_NESTING {
        let mut depth = 0usize;
        for i in 0..tags.len() {
            let tag = tags[i];
            if tag.is_empty() {
                continue;
            }
            let level = if reg.opener(tag).is_some() {
                depth += 1;
                depth
            } else {
                depth -= 1;
                depth + 1
            };
            if level > MAX_NESTING {
                // without the space `_doppelString` forced in front of a quote
                let added = usize::from(forced_tags.binary_search(&i).is_ok());
                prepend_cow(&mut strings[i + 1], &tag[added..]);
                tags[i] = "";
            }
        }
    }
    // Neutralized tags merge the strings around them (JS:21707-21713), in one pass: removing
    // them one by one is quadratic in the number of tags.
    let mut kept = 0;
    for i in 0..tags.len() {
        let next = std::mem::take(&mut strings[i + 1]);
        if tags[i].is_empty() {
            if !next.is_empty() {
                strings[kept].to_mut().push_str(&next);
            }
        } else {
            tags[kept] = tags[i];
            nocase[kept] = nocase[i];
            kept += 1;
            strings[kept] = next;
        }
    }
    tags.truncate(kept);
    nocase.truncate(kept);
    strings.truncate(kept + 1);
    // Sniff the outer quote form and add the leading spaces (JS:21714-21728)
    let mut quote_form_seen = false;
    let mut double_outer = true; // ` "`: outer "true"
    let mut single_outer = false; // ` '`: outer "inner"
    let mut js_index: isize = 0;
    for i in 0..tags.len() {
        if nocase[i] {
            continue;
        }
        let this_index = js_index;
        js_index += 1;
        let tag = tags[i];
        if matches!(tag, " \"" | " '" | "(\"" | "('") {
            if !quote_form_seen {
                // _setOuterQuoteForm (JS:21306-21315)
                let double = tag.ends_with('"');
                double_outer = double;
                single_outer = !double;
                quote_form_seen = true;
            }
            if !forced_at(this_index - 1) {
                if let Some(ch) = tag.chars().next() {
                    strings[i].to_mut().push(ch);
                }
            }
        }
    }
    // _undoppelToQueue (JS:21518-21622)
    struct Frame {
        open: Option<Kind>,
        children: Vec<MicroNode>,
    }
    let mut stack: SmallVec<[Frame; 8]> = smallvec![Frame {
        open: None,
        children: Vec::new(),
    }];
    // The first string loses up to two leading spaces: the one `processTags` added, and the
    // one `leadingSpace` gave back. The first string runs up to the first tag citeproc-js sees,
    // so it goes on across the `nocase` tags that are kept here.
    let strip_budget = std::cell::Cell::new(2u8);
    let add_styling = |stack: &mut SmallVec<[Frame; 8]>, text: &str, decor: Option<Kind>| {
        let mut text = text;
        while strip_budget.get() > 0 {
            match text.strip_prefix(' ') {
                Some(t) => {
                    text = t;
                    strip_budget.set(strip_budget.get() - 1);
                }
                None => break,
            }
        }
        if !text.is_empty() {
            strip_budget.set(0);
        }
        if let Some(kind) = decor {
            stack.push(Frame {
                open: Some(kind),
                children: Vec::new(),
            });
        }
        if !text.is_empty() {
            stack.last_mut().unwrap().children.push(MicroNode::Text(text.into()));
        }
    };
    if leading_space {
        let mut head = std::string::String::with_capacity(1 + strings[0].len());
        head.push(' ');
        head.push_str(&strings[0]);
        add_styling(&mut stack, &head, None);
    } else {
        add_styling(&mut stack, &strings[0], None);
    }
    for i in 0..tags.len() {
        let text = strings[i + 1].as_ref();
        if !nocase[i] {
            strip_budget.set(0);
        }
        if let Some(op) = reg.opener(tags[i]) {
            add_styling(&mut stack, text, Some(op.kind));
        } else {
            // popStyling
            let frame = stack.pop().unwrap();
            let node = match frame.open.unwrap() {
                Kind::NoCase => MicroNode::NoCase(frame.children),
                Kind::NoDecor => MicroNode::NoDecor(frame.children),
                Kind::Format(cmd) => MicroNode::Formatted(frame.children, cmd),
                kind => MicroNode::Quoted {
                    is_inner: match kind {
                        Kind::DoubleQuote => !double_outer,
                        Kind::SingleQuote => !single_outer,
                        Kind::LocaleOuter => false,
                        _ => true,
                    },
                    localized: quotes.clone(),
                    children: frame.children,
                },
            };
            stack.last_mut().unwrap().children.push(node);
            add_styling(&mut stack, text, None);
        }
    }
    debug_assert_eq!(stack.len(), 1);
    Some(stack.pop().unwrap().children)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::markup::Markup;
    use crate::output::OutputFormat;
    use crate::IngestOptions;

    fn render(s: &str) -> std::string::String {
        let fmt = Markup::test_html();
        fmt.output(fmt.ingest(s, &IngestOptions::default()), false).to_string()
    }

    #[test]
    fn leading_apostrophes() {
        assert_eq!(space_before_apostrophes("'a'", false), " 'a'");
        assert_eq!(space_before_apostrophes("'a'", true), "'a'");
        assert_eq!(space_before_apostrophes("a \u{a0}'b", false), "a 'b");
        assert_eq!(space_before_apostrophes("a 'b ' c", false), "a 'b ' c");
    }

    #[test]
    fn leading_punctuation() {
        assert_eq!(split_leading_punctuation(".x"), (".", "x"));
        assert_eq!(split_leading_punctuation(". x"), (". ", "x"));
        assert_eq!(split_leading_punctuation(" .x"), ("", " .x"));
        assert_eq!(split_leading_punctuation(".."), ("", ".."));
    }

    #[test]
    fn straight_apostrophes_do_not_overlap() {
        assert_eq!(straighten_apostrophes("a\u{2019}b\u{2019}c"), "a'b\u{2019}c");
    }

    // The expected strings are citeproc-js 1.4.63 output (scratch/queuecore/gen_ingest_fuzz.js).
    #[test]
    fn quotes_like_citeproc_js() {
        assert_eq!(render("<i>'it'</i>"), "<i>\u{201c}it\u{201d}</i>");
        assert_eq!(render("rock 'n' roll"), "rock \u{201c}n\u{201d} roll");
        assert_eq!(render("O'Brien"), "O\u{2019}Brien");
        assert_eq!(render("d\u{2019}\"q\""), "d\u{2019}\"q\"");
    }

    /// Nested tags and quotes come out as text past `MAX_NESTING`, on the stack of a spawned
    /// thread and with no text lost.
    #[test]
    fn nesting_tests() {
        fn run(depth: usize) {
            let fmt = Markup::test_html();
            let cases = [("<b><i>", "</i></b>"), ("\u{201c}", "\u{201d}"), ("\"", "\"")];
            for (open, close) in cases {
                let pairs = if open == "<b><i>" { (depth + 1) / 2 } else { depth };
                let input = format!("{}x{}", open.repeat(pairs), close.repeat(pairs));
                let build = fmt.ingest(&input, &IngestOptions::default());
                let out = fmt.output(build.clone(), false);
                assert_eq!(out.matches('x').count(), 1);
                // every opening and closing mark is there, as markup or as text
                if open == "<b><i>" {
                    // an element (bold, or the span that flips it off) or the escaped tag
                    let elements = (2 * pairs).min(MAX_NESTING);
                    assert_eq!(out.matches('<').count(), 2 * elements, "at {}", depth);
                    let literal = out.matches("&#60;").count();
                    assert_eq!(literal, 2 * (2 * pairs - elements), "at {}", depth);
                } else {
                    let marks = out.matches(|c| matches!(c, '"' | '\u{2018}'..='\u{201d}'));
                    let entities = out.matches("&#34;").count();
                    assert_eq!(marks.count() + entities, 2 * pairs, "{:?} at {}", open, depth);
                }
            }
        }
        // a quarter of the 2 MiB default stack holds the cap, debug build included
        let at_cap = std::thread::Builder::new().stack_size(512 * 1024);
        at_cap.spawn(|| run(MAX_NESTING)).unwrap().join().unwrap();
        let thread = std::thread::Builder::new().stack_size(2 * 1024 * 1024);
        let deep = || [10, MAX_NESTING, MAX_NESTING + 1, 100_000].iter().for_each(|&d| run(d));
        thread.spawn(deep).unwrap().join().unwrap();
    }

    #[test]
    fn tokenize_first_byte_mask_handles_multibyte_and_unmatched() {
        let quotes = LocalizedQuotes::simple();
        assert!(process_tags("a < b", &quotes).is_none());
        // Euro sign (0xE2 0x82 0xAC) shares first UTF-8 byte with curly quotes (0xE2 0x80 0x9C).
        assert_eq!(render("\u{20ac} \u{201c}hello\u{201d}"), "\u{20ac} \u{201c}hello\u{201d}");

        let fr_quotes = LocalizedQuotes {
            outer: ("\u{ab}".into(), "\u{bb}".into()),
            inner: ("\u{201c}".into(), "\u{201d}".into()),
            ..LocalizedQuotes::simple()
        };
        let nodes = process_tags("\u{ab}bonjour \u{201c}monde\u{201d}\u{bb}", &fr_quotes).unwrap();
        assert_eq!(
            nodes,
            vec![MicroNode::Quoted {
                is_inner: false,
                localized: fr_quotes,
                children: vec![
                    MicroNode::Text("bonjour ".into()),
                    MicroNode::Quoted {
                        is_inner: true,
                        localized: LocalizedQuotes {
                            outer: ("\u{ab}".into(), "\u{bb}".into()),
                            inner: ("\u{201c}".into(), "\u{201d}".into()),
                            ..LocalizedQuotes::simple()
                        },
                        children: vec![MicroNode::Text("monde".into())],
                    },
                ],
            }]
        );
    }
}
