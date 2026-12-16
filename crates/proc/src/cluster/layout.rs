// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2021 Corporation for Digital Scholarship

use super::CiteInCluster;
use crate::prelude::*;
pub(crate) use citeproc_io::output::markup::CiteRoot;
use citeproc_io::output::markup::{Blob, Content};
use std::borrow::Cow;

/// `CSL.checkNestedBrace` (citeproc_commonjs.js:272-302): in `class="note"` styles it flips the
/// parentheses of the strings it is given, between `(` `)` and `[` `]`, by the nesting depth it has
/// seen so far. `depth` is a plain counter that goes below zero on an unbalanced `)`.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct NestedBrace {
    enabled: bool,
    depth: i64,
}

impl NestedBrace {
    pub(crate) fn new(enabled: bool) -> Self {
        NestedBrace { enabled, depth: 0 }
    }

    /// JS:275-296. `str.split(/([\(\)])/)`, then each `(` or `)` is flipped by `depth % 2`.
    pub(crate) fn update(&mut self, s: &str) -> SmartString {
        if !self.enabled || !s.contains(|c| c == '(' || c == ')') {
            return s.into();
        }
        let mut out = SmartString::new();
        for c in s.chars() {
            match c {
                '(' => {
                    // `1 === (depth % 2)`: JS `%` keeps the sign of the dividend
                    out.push(if self.depth % 2 == 1 { '[' } else { '(' });
                    self.depth += 1;
                }
                ')' => {
                    out.push(if self.depth % 2 == 0 { ']' } else { ')' });
                    self.depth -= 1;
                }
                c => out.push(c),
            }
        }
        out
    }

    /// `openLevel` (JS:5211-5213) updates the prefix of a level when it opens, `closeLevel`
    /// (JS:5232-5234) its suffix when it closes. Leaves made by `Queue.append` are not touched.
    pub(crate) fn levels(&mut self, blobs: &mut [Blob]) {
        if !self.enabled {
            return;
        }
        for blob in blobs {
            let is_level = matches!(blob.content, Content::Blobs(_)) && !blob.rich_leaf;
            if is_level && !blob.prefix.is_empty() {
                blob.prefix = self.update(&blob.prefix);
            }
            if let Content::Blobs(kids) = &mut blob.content {
                self.levels(kids);
            }
            if is_level && !blob.suffix.is_empty() {
                blob.suffix = self.update(&blob.suffix);
            }
        }
    }
}

fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\u{9}'..='\u{d}'
            | ' '
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

/// The letters of `CSL.ROMANESQUE_REGEXP` (JS:705-709), without `-0-9`, `&`, `.;:`.
fn is_romanesque_letter(c: char) -> bool {
    matches!(c,
        'a'..='z' | 'A'..='Z'
        | '\u{0e01}'..='\u{0e5b}'
        | '\u{00c0}'..='\u{017f}'
        | '\u{0370}'..='\u{03ff}'
        | '\u{0400}'..='\u{052f}'
        | '\u{0590}'..='\u{05d4}'
        | '\u{05d6}'..='\u{05ff}'
        | '\u{1f00}'..='\u{1fff}'
        | '\u{0600}'..='\u{06ff}'
        | '\u{200c}' | '\u{200d}' | '\u{200e}'
        | '\u{0218}' | '\u{0219}' | '\u{021a}' | '\u{021b}'
        | '\u{202a}'..='\u{202e}')
}

/// The prefix without its markup and without the quotes and spaces at its end
/// (JS:550, 567: `replace(/<[^>]+>/g, "").replace(/["'\u201d\u2019\u00bb\u202f\u00a0 ]+$/g, "")`).
fn stripped_prefix(prefix: &str) -> String {
    let mut out = String::with_capacity(prefix.len());
    let mut in_tag = false;
    for (i, c) in prefix.char_indices() {
        if in_tag {
            if c == '>' {
                in_tag = false;
            }
        } else if c == '<' && prefix[i + 1..].contains('>') {
            in_tag = true;
        } else {
            out.push(c);
        }
    }
    out.truncate(
        out.trim_end_matches(|c| {
            matches!(c, '"' | '\'' | '\u{201d}' | '\u{2019}' | '\u{bb}' | '\u{202f}' | '\u{a0}' | ' ')
        })
        .len(),
    );
    out
}

/// `CSL.checkPrefixSpaceAppend` (JS:536-563).
pub(crate) fn check_prefix_space_append(prefix: &str) -> SmartString {
    let test_prefix = stripped_prefix(prefix);
    let test_char = test_prefix.chars().next_back();
    let sp = match test_char {
        Some(c)
            if is_romanesque_letter(c) || matches!(c, '.' | ';' | ':' | '&') =>
        {
            " "
        }
        Some(c) if matches!(c, ':' | '.' | ';' | '!' | '?') => " ",
        Some(c) if matches!(c, ')' | ']' | ',' | '0'..='9') => " ",
        _ => "",
    };
    let mut out = SmartString::new();
    let mut in_space = false;
    for c in prefix.chars().chain(sp.chars()) {
        if is_js_space(c) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

/// `CSL.checkSuffixSpacePrepend` (JS:576-584).
pub(crate) fn check_suffix_space_prepend(suffix: &str) -> SmartString {
    let first = suffix.chars().next();
    let romanesque = first.map_or(false, |c| c == '&' || is_romanesque_letter(c));
    if romanesque || matches!(first, Some('[') | Some('(')) {
        let mut out = SmartString::from(" ");
        out.push_str(suffix);
        out
    } else {
        SmartString::from(suffix)
    }
}

/// One rendered cite: `getCite` leaves one top-level blob per cite (JS:8405).
#[derive(Debug)]
struct CiteChunk {
    /// The cite's top-level blob (`openLevel(new CSL.Token())` of `cs:layout`, JS:11478-11482).
    root: Blob,
    /// The cite's position in the cluster's input list.
    pos: usize,
    prefix: Option<SmartString>,
    /// The item before it in the input list, as `getCitationCluster` reads it (JS:8176-8189).
    prev_suffix: Option<SmartString>,
    /// Which splice delimiter follows this cite.
    delim_after: Option<DelimKind>,
}

#[derive(Debug)]
pub(crate) struct LayoutStream<'a> {
    chunks: Vec<CiteChunk>,
    delimiters: LayoutDelimiters<'a>,
    fmt: &'a Markup,
    brace: NestedBrace,
    /// `use_layout_prefix` (JS:8042), computed before any cite renders.
    use_layout_prefix: SmartString,
    /// Whether the first / last cite of the input list rendered nothing and has no affixes.
    first_empty: bool,
    last_empty: bool,
    /// `item["suppress-author"]` of the last cite (a stale variable in JS:8288).
    suppress_author: bool,
}

impl<'a> LayoutStream<'a> {
    pub(crate) fn new(cap: usize, delimiters: LayoutDelimiters<'a>, fmt: &'a Markup) -> Self {
        let mut brace = NestedBrace::new(delimiters.flip_flop_parens);
        let layout_prefix = delimiters
            .affixes
            .as_ref()
            .map_or("", |a| a.prefix.as_str());
        let use_layout_prefix = brace.update(layout_prefix);
        Self {
            chunks: Vec::with_capacity(cap),
            delimiters,
            fmt,
            brace,
            use_layout_prefix,
            first_empty: false,
            last_empty: false,
            suppress_author: false,
        }
    }

    pub(crate) fn write_interspersed(
        &mut self,
        iter: impl IntoIterator<Item = MarkupBuild>,
        delim_kind: DelimKind,
    ) {
        for (pos, built) in iter.into_iter().enumerate() {
            if let Some(last) = self.chunks.last_mut() {
                last.delim_after = Some(delim_kind);
            }
            self.chunks.push(CiteChunk {
                root: Blob::level(built.into_vec()),
                pos,
                prefix: None,
                prev_suffix: None,
                delim_after: None,
            });
        }
    }

    /// `getCite` for one cite (JS:8405) with the prefix and suffix tokens of `cs:layout`
    /// (JS:11485-11499, 11599-11613).
    pub(crate) fn write_flat(
        &mut self,
        single: &CiteInCluster<Markup>,
        override_delim_kind: Option<DelimKind>,
        cite_pos: usize,
        prev_suffix: Option<SmartString>,
        suppress_author: bool,
    ) {
        self.suppress_author = suppress_author;
        let root = self.cite_root(single);
        let empty = root.is_none();
        if cite_pos == 0 {
            self.first_empty = empty;
        }
        self.last_empty = empty;
        let Some(root) = root else {
            return;
        };
        self.chunks.push(CiteChunk {
            root,
            pos: cite_pos,
            prefix: single.prefix_str().map(SmartString::from),
            prev_suffix,
            delim_after: override_delim_kind.or(single.own_delimiter),
        });
    }

    /// The top-level blob of a cite, `None` when the cite renders nothing at all.
    fn cite_root(&mut self, single: &CiteInCluster<Markup>) -> Option<Blob> {
        let built = single.gen4.tree_ref().flatten(self.fmt, None);
        let prefix = single.prefix_str().filter(|p| !p.is_empty());
        let suffix = single.suffix_str().filter(|s| !s.is_empty());
        if built.is_none() && prefix.is_none() && suffix.is_none() {
            return None;
        }
        let mut root = match built {
            Some(mut b) => {
                if b.len() == 1
                    && matches!(b[0].content, Content::Blobs(_))
                    && !b[0].rich_leaf
                    && b[0].prefix.is_empty()
                    && b[0].suffix.is_empty()
                    && b[0].decorations.is_empty()
                {
                    b.pop().unwrap()
                } else {
                    Blob::level(b.into_vec())
                }
            }
            None => Blob::level(Vec::new()),
        };
        let external = IngestOptions::default();
        // JS:11488-11494: the prefix goes through the nested-brace flip, then `append`.
        let prefix_blobs = prefix.map(|p| {
            let p = check_prefix_space_append(p);
            let p = self.brace.update(&p);
            self.fmt.ingest(&p, &external)
        });
        if let Content::Blobs(kids) = &mut root.content {
            self.brace.levels(kids);
            if let Some(pre) = prefix_blobs {
                kids.splice(0..0, pre);
            }
        }
        // JS:11603-11608
        if let Some(s) = suffix {
            let s = check_suffix_space_prepend(s);
            let s = self.brace.update(&s);
            let blobs = self.fmt.ingest(&s, &external);
            if let Content::Blobs(kids) = &mut root.content {
                kids.extend(blobs);
            }
        }
        Some(root)
    }

    /// `getSpliceDelimiter` has chosen `kind`; `getCitationCluster` then cuts it back when the
    /// affixes of the neighbouring cites end or start in `; . ,` (JS:8175-8190).
    fn splice_delimiter(&self, kind: Option<DelimKind>, chunk: &CiteChunk) -> SmartString {
        let mut d = SmartString::from(kind.and_then(|k| self.delimiters.delim(k)).unwrap_or(""));
        if chunk.pos == 0 {
            return d;
        }
        let ends_in = |s: &str| s.chars().next_back().map_or(false, is_delim_suppress_punc);
        let prev_suffix = chunk.prev_suffix.as_deref().unwrap_or("");
        let preceding_ends_in_period_or_comma = !prev_suffix.is_empty() && ends_in(prev_suffix);
        let prefix = chunk.prefix.as_deref().unwrap_or("");
        let current_starts_with_period_or_comma = prev_suffix.is_empty()
            && prefix.chars().next().map_or(false, is_delim_suppress_punc);
        if preceding_ends_in_period_or_comma || current_starts_with_period_or_comma {
            match d.find(' ') {
                Some(i) if !current_starts_with_period_or_comma => {
                    d = SmartString::from(&d[i..]);
                }
                _ => d = SmartString::new(),
            }
        }
        d
    }

    /// The queue of the render: each cite's blob, the splice delimiters between them as text blobs
    /// (JS:8329, 8346 prepend `txt_esc(splice_delimiter)` to the rendered cite), and the layout
    /// prefix and suffix on the first and the last blob (JS:8232-8243).
    pub(crate) fn finish(mut self) -> Option<Vec<CiteRoot>> {
        // `And` replaces the last delimiter between two cites (the intext layout).
        if self.delimiters.and_last_delimiter.is_some() && self.chunks.len() > 1 {
            let n = self.chunks.len() - 1;
            if let Some(c) = self.chunks[..n]
                .iter_mut()
                .rev()
                .find(|c| c.delim_after.is_some())
            {
                c.delim_after = Some(DelimKind::And);
            }
        }
        // JS:8215-8226
        let mut suffix = self
            .delimiters
            .affixes
            .as_ref()
            .map_or(SmartString::new(), |a| a.suffix.as_str().into());
        let raw_layout_suffix = suffix.clone();
        let raw_layout_prefix: SmartString = self
            .delimiters
            .affixes
            .as_ref()
            .map_or(SmartString::new(), |a| a.prefix.as_str().into());
        if suffix
            .chars()
            .next()
            .map_or(false, |c| matches!(c, ':' | '.' | ';' | '!' | '?'))
        {
            suffix = suffix.chars().take(1).collect();
        }
        let suffix = self.brace.update(&suffix);
        let use_layout_prefix = std::mem::take(&mut self.use_layout_prefix);

        let n = self.chunks.len();
        let mut roots: Vec<CiteRoot> = Vec::with_capacity(n + 2);
        let text_root = |s: &str| CiteRoot {
            root: Blob::text(s),
            splice: SmartString::new(),
        };
        // JS:8288-8297: a first cite with no printed form gets the error message in place of
        // everything, the layout prefix (and suffix when it is the only cite) around it.
        let lone_empty = self.first_empty && !self.suppress_author;
        if lone_empty {
            let mut s = String::new();
            s.push_str(&raw_layout_prefix);
            s.push_str(CSL_STYLE_ERROR);
            if n == 0 {
                s.push_str(&raw_layout_suffix);
            }
            roots.push(text_root(&s));
        }
        let suppress_suffix = self.delimiters.suppress_suffix;
        let delim_kinds_vec: Vec<Option<DelimKind>> = self.chunks.iter().map(|c| c.delim_after).collect();
        let splices: Vec<SmartString> = (0..n)
            .map(|k| {
                // JS:8344-8347: every cite after the first one is preceded by its splice
                // delimiter (so is the first one when an empty cite came before it)
                if k == 0 && !self.first_empty {
                    return SmartString::new();
                }
                let kind = if k == 0 {
                    Some(DelimKind::Layout)
                } else {
                    self.chunks[k - 1].delim_after
                };
                self.splice_delimiter(kind, &self.chunks[k])
            })
            .collect();
        for (k, mut chunk) in std::mem::take(&mut self.chunks).into_iter().enumerate() {
            if k == 0 && !self.first_empty {
                chunk.root.prefix = use_layout_prefix.clone();
            }
            if k == n - 1 && !self.last_empty && !suppress_suffix {
                chunk.root.suffix = suffix.clone();
            }
            // The year-suffix and range delimiters sit between cites that citeproc-js joins
            // into one run of numeric blobs: `successor_prefix` / `range_prefix` supply them
            // (JS:18724-18766), not the splice delimiter, so they stay text between the blobs.
            let joined = k > 0
                && matches!(
                    delim_kinds_vec[k - 1],
                    Some(DelimKind::YearSuffix) | Some(DelimKind::Range)
                );
            let splice = if joined {
                if !splices[k].is_empty() {
                    roots.push(text_root(&splices[k]));
                }
                SmartString::new()
            } else {
                splices[k].clone()
            };
            roots.push(CiteRoot {
                root: chunk.root,
                splice,
            });
        }
        // JS:8294-8301: the last cite rendered nothing, so the suffix it would have carried is
        // added to the cite before it as plain, unadjusted text.
        if self.last_empty && !self.first_empty && !raw_layout_suffix.is_empty() {
            roots.push(text_root(&raw_layout_suffix));
        }
        if roots.is_empty() {
            None
        } else {
            Some(roots)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WhichStream {
    /// Do not render this cite anywhere, it is in the middle of a collapsed range.
    Nowhere,
    /// Take gen4's tree and put it in the `<citation><layout>` stream
    MainToCitation,
    /// Take gen4's tree and put it in the `<intext><layout>` stream
    MainToIntext { success: bool },
    /// Take gen4's tree and put it in the `<citation><layout>` stream, and then put this detached node
    /// into the `<intext><layout>` stream
    ///
    /// None gives [NO_PRINTED_FORM] instead of a rendered intext.
    MainToCitationPlusIntext(Option<NodeId>),
}

impl Default for WhichStream {
    fn default() -> Self {
        WhichStream::MainToCitation
    }
}

#[derive(Debug, Clone)]
pub(crate) struct LayoutDelimiters<'a> {
    pub cite_group: Cow<'a, str>,
    pub default_cite_group: Cow<'a, str>,
    pub year_suffix: Cow<'a, str>,
    /// Only the explicit, non-empty `year-suffix-delimiter` (see `DelimKind::YearSuffixSplice`).
    pub year_suffix_splice: Cow<'a, str>,
    pub after_collapse: Cow<'a, str>,
    pub layout_delim: Cow<'a, str>,
    pub affixes: Option<Cow<'a, Affixes>>,
    pub formatting: Option<Formatting>,
    pub and_last_delimiter: Option<SmartString>,
    pub flip_flop_parens: bool,
    /// `suppressTrailingPunctuation`: the layout suffix is not put on the last cite (JS:8238).
    pub suppress_suffix: bool,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) enum DelimKind {
    Layout,
    CiteGroup,
    DefaultCiteGroup,
    AfterCollapse,
    YearSuffix,
    /// `year-suffix-delimiter` as left in citeproc-js's `tmp.splice_delimiter` by a cite whose
    /// year-suffix rendered as "first output" (citeproc_commonjs.js:15481-15484).
    YearSuffixSplice,
    Range,
    And,
}

fn decode_opt_str<'a>(s: Option<&'a str>) -> Option<Cow<'a, str>> {
    s.map(crate::renderer::decode_xml_numeric_entities)
}

fn decode_non_empty<'a>(s: Option<&'a str>) -> Option<Cow<'a, str>> {
    s.filter(|x| !x.is_empty())
        .map(crate::renderer::decode_xml_numeric_entities)
}

impl<'a> LayoutDelimiters<'a> {
    /// `suppressTrailingPunctuation`: citeproc-js skips assigning the layout suffix to the last
    /// cite (`CSL.getCitationCluster`, citeproc_commonjs.js:8238) and leaves the layout prefix,
    /// delimiters and cite affixes alone.
    pub(crate) fn suppress_layout_suffix(&mut self) {
        self.suppress_suffix = true;
    }
    pub(crate) fn delim(&self, post: DelimKind) -> Option<&str> {
        Some(match post {
            DelimKind::CiteGroup => self.cite_group.as_ref(),
            DelimKind::DefaultCiteGroup => self.default_cite_group.as_ref(),
            DelimKind::AfterCollapse => self.after_collapse.as_ref(),
            DelimKind::YearSuffix => self.year_suffix.as_ref(),
            DelimKind::YearSuffixSplice => self.year_suffix_splice.as_ref(),
            DelimKind::Layout => self.layout_delim.as_ref(),
            DelimKind::Range => "\u{2013}",
            // should not have to observe None here, simply don't write any Ands until you are sure
            // you have and_last_delimiter
            DelimKind::And => return self.and_last_delimiter.as_opt_str(),
        })
        .filter(|x| !x.is_empty())
    }
    pub(crate) fn from_citation(
        citation: &'a csl::Citation,
        style_class: csl::StyleClass,
    ) -> Self {
        let layout_opt = decode_opt_str(citation.layout.delimiter.as_opt_str());
        // Per citeproc-js (api_cite.js:1034-1039): explicit non-empty `cite-group-delimiter`
        // takes precedence when names actually matched; otherwise in-text styles default to `", "`
        // while note styles fall back to the layout delimiter.
        let default_cite_group = if style_class == csl::StyleClass::InText {
            Cow::Borrowed(", ")
        } else {
            layout_opt.clone().unwrap_or(Cow::Borrowed(""))
        };
        let explicit_cite_group = decode_non_empty(citation.cite_group_delimiter.as_opt_str());
        let cite_group = explicit_cite_group
            .clone()
            .unwrap_or_else(|| default_cite_group.clone());
        // Per citeproc-js (`node_datepart.js:287-293`, `node_text.js:115-131`):
        // year-suffix `successor_prefix` uses explicit non-empty `cite-group-delimiter` first,
        // then explicit non-empty `year-suffix-delimiter`, then `layout/@delimiter`.
        let year_suffix_splice = decode_non_empty(citation.year_suffix_delimiter.as_opt_str())
            .unwrap_or(Cow::Borrowed(""));
        let year_suffix = explicit_cite_group
            .or_else(|| decode_non_empty(citation.year_suffix_delimiter.as_opt_str()))
            .or_else(|| layout_opt.clone())
            .unwrap_or(Cow::Borrowed(""));
        let after_collapse = decode_opt_str(citation.after_collapse_delimiter.as_opt_str())
            .or_else(|| layout_opt.clone())
            .unwrap_or(Cow::Borrowed(""));
        let layout_delim = layout_opt.unwrap_or(Cow::Borrowed(""));
        let affixes = crate::renderer::decode_affixes(citation.layout.affixes.as_ref());
        let formatting = citation.layout.formatting.clone();
        Self {
            cite_group,
            default_cite_group,
            year_suffix,
            year_suffix_splice,
            after_collapse,
            layout_delim,
            affixes,
            formatting,
            and_last_delimiter: None,
            // Per citeproc-js (load.js:251): parenthesis flip-flopping applies to note styles.
            flip_flop_parens: style_class == csl::StyleClass::Note,
            suppress_suffix: false,
        }
    }
    pub(crate) fn from_intext(
        intext_el: Option<&'a csl::InText>,
        citation: &'a csl::Citation,
        style_class: csl::StyleClass,
        merged_locale: &'a csl::Locale,
    ) -> Self {
        let mut citation = LayoutDelimiters::from_citation(citation, style_class);
        citation.formatting = None;
        citation.affixes = None;
        citation.flip_flop_parens = false;
        if let Some(intext_el) = intext_el {
            let layout_opt = decode_opt_str(intext_el.layout.delimiter.as_opt_str());
            let cite_group = decode_non_empty(intext_el.cite_group_delimiter.as_opt_str())
                .unwrap_or(citation.cite_group);
            let after_collapse = decode_opt_str(intext_el.after_collapse_delimiter.as_opt_str())
                .unwrap_or(citation.after_collapse);
            let layout_delim = layout_opt.unwrap_or(citation.layout_delim);
            let affixes = crate::renderer::decode_affixes(intext_el.layout.affixes.as_ref());
            let and_last_delimiter = intext_el.and.map(|x| match x {
                csl::NameAnd::Symbol => SmartString::from(" & "),
                csl::NameAnd::Text => {
                    let mut string = SmartString::new();
                    string.push(' ');
                    string.push_str(merged_locale.and_term(None).unwrap_or("and").trim());
                    string.push(' ');
                    string
                }
            });
            let formatting = intext_el.layout.formatting.clone();
            citation = Self {
                cite_group,
                default_cite_group: citation.default_cite_group,
                year_suffix: citation.year_suffix,
                year_suffix_splice: citation.year_suffix_splice,
                after_collapse,
                layout_delim,
                affixes,
                formatting,
                and_last_delimiter,
                flip_flop_parens: false,
                suppress_suffix: false,
            }
        }
        citation
    }
}

fn is_delim_suppress_punc(c: char) -> bool {
    c == ';' || c == '.' || c == ','
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Values from citeproc-js 1.4.63 (`CSL.checkPrefixSpaceAppend`, `CSL.checkSuffixSpacePrepend`,
    /// `CSL.checkNestedBrace`).
    #[test]
    fn affix_helpers_match_citeproc_js() {
        for (given, want) in [
            ("see", "see "),
            ("see.", "see. "),
            (", x", ", x "),
            ("(a)", "(a) "),
            ("a \u{a0} b", "a b "),
            ("<i>x</i>", "<i>x</i> "),
            ("\u{201d}", "\u{201d}"),
            ("a b \u{2019}", "a b \u{2019} "),
            ("1", "1 "),
            ("\u{2014}", "\u{2014}"),
            ("-", "-"),
        ] {
            assert_eq!(check_prefix_space_append(given), want, "prefix {given:?}");
        }
        for (given, want) in [
            ("end", " end"),
            ("(x)", " (x)"),
            ("[a", " [a"),
            ("&b", " &b"),
            (", x", ", x"),
            ("1", "1"),
            ("-", "-"),
        ] {
            assert_eq!(check_suffix_space_prepend(given), want, "suffix {given:?}");
        }
    }

    #[test]
    fn nested_brace_matches_citeproc_js() {
        let mut nb = NestedBrace::new(true);
        let got: Vec<_> = ["(a", "(b)", ")", ")", "(c"]
            .iter()
            .map(|s| nb.update(s).to_string())
            .collect();
        assert_eq!(got, ["(a", "[b]", ")", "]", "(c"]);
        // an unbalanced `)` takes the depth below zero, where neither flip applies
        let mut nb = NestedBrace::new(true);
        let got: Vec<_> = [")", "(x", "(y)", ")"]
            .iter()
            .map(|s| nb.update(s).to_string())
            .collect();
        assert_eq!(got, ["]", "(x", "(y)", "]"]);
    }
}
