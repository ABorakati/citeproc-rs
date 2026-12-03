// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2021 Corporation for Digital Scholarship

use super::CiteInCluster;
use crate::prelude::*;
use citeproc_io::TrimInPlace;
use std::borrow::Cow;

#[derive(Debug)]
pub(crate) struct LayoutStream<'a> {
    chunks: Vec<Chunk>,
    delimiters: LayoutDelimiters<'a>,
    fmt: &'a Markup,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Chunk {
    Cite { built: MarkupBuild },
    Prefix(SmartString),
    Suffix(SmartString),
    Delim(DelimKind),
}

impl Chunk {
    fn as_delim_mut(&mut self) -> Option<&mut DelimKind> {
        match self {
            Chunk::Delim(d) => Some(d),
            _ => None,
        }
    }
    fn as_prefix_mut(&mut self) -> Option<&mut SmartString> {
        match self {
            Chunk::Prefix(d) => Some(d),
            _ => None,
        }
    }
}

impl<'a> LayoutStream<'a> {
    pub(crate) fn new(cap: usize, delimiters: LayoutDelimiters<'a>, fmt: &'a Markup) -> Self {
        Self {
            chunks: Vec::with_capacity(cap),
            delimiters,
            fmt,
        }
    }
    pub(crate) fn write_interspersed(
        &mut self,
        iter: impl IntoIterator<Item = MarkupBuild>,
        delim_kind: DelimKind,
    ) {
        use itertools::Itertools;
        self.chunks.extend(Itertools::intersperse(
            iter.into_iter().map(|built| Chunk::Cite { built }),
            Chunk::Delim(delim_kind),
        ))
    }

    pub(crate) fn overwrite_and_position(&mut self) {
        if let Some(_) = self.delimiters.and_last_delimiter {
            if let Some(last_delim) = self.chunks.iter_mut().rev().find_map(Chunk::as_delim_mut) {
                *last_delim = DelimKind::And;
            }
        }
    }

    pub(crate) fn trim_first_last_affixes(&mut self) {
        if let Some(prefix_initial) = self.chunks.iter_mut().nth(0).and_then(Chunk::as_prefix_mut) {
            prefix_initial.trim_start_in_place();
        }
    }

    pub(crate) fn write_flat(
        &mut self,
        single: &CiteInCluster<Markup>,
        override_delim_kind: Option<DelimKind>,
        cite_pos: usize,
        suppress_author: bool,
    ) {
        let Some((pre, built, suf)) =
            flatten_with_affixes(single, self.fmt, cite_pos, suppress_author)
        else {
            return;
        };
        self.write_cite(pre, built, suf);
        self.write_delim(override_delim_kind.or(single.own_delimiter));
    }

    /// Replaces an existing delimiter, which means you can write delimiters unconditionally and
    /// replace them with more appropriate ones later
    pub(crate) fn write_cite(
        &mut self,
        prefix: Option<SmartString>,
        built: MarkupBuild,
        suffix: Option<SmartString>,
    ) {
        if let Some(pre) = prefix {
            // Per citeproc-js (api_cite.js:1257-1264): when the preceding cite has no suffix and
            // this prefix starts with ';', '.', or ',', suppress the inter-cite delimiter.
            if starts_punc(pre.as_ref()) {
                let prev_before_delim = match self.chunks.as_slice() {
                    [.., prev, Chunk::Delim(_)] => Some(prev),
                    [.., prev] => Some(prev),
                    [] => None,
                };
                if !matches!(prev_before_delim, Some(Chunk::Suffix(_))) {
                    self.pop_delim();
                }
            }
            self.chunks.push(Chunk::Prefix(pre))
        }
        self.chunks.push(Chunk::Cite { built });
        if let Some(text) = suffix {
            self.chunks.push(Chunk::Suffix(text))
        }
    }

    // If you pass None, this calls pop_delim.
    pub(crate) fn write_delim(&mut self, delim_kind: Option<DelimKind>) {
        let delim_kind = if let Some(dnew) = delim_kind {
            dnew
        } else {
            self.pop_delim();
            return;
        };
        let push_chunk = match self.chunks.last_mut() {
            Some(Chunk::Suffix(_)) => true,
            Some(Chunk::Prefix(_)) => true,
            Some(Chunk::Cite { .. }) => true,
            Some(Chunk::Delim(d)) => {
                *d = delim_kind;
                return;
            }
            None => false,
        };
        if push_chunk {
            self.chunks.push(Chunk::Delim(delim_kind))
        }
    }

    pub(crate) fn pop_delim(&mut self) -> Option<DelimKind> {
        match self.chunks.last() {
            Some(Chunk::Delim(d)) => {
                // we know it's a delim now, so don't bother matching again
                let d = *d;
                self.chunks.pop().map(|_| d)
            }
            _ => None,
        }
    }

    pub(crate) fn finish(mut self) -> Option<MarkupBuild> {
        self.pop_delim();
        self.overwrite_and_position();
        self.trim_first_last_affixes();
        if self.chunks.is_empty() {
            return None;
        }
        let fmt = self.fmt;
        let delimiters = self.delimiters;
        let external = IngestOptions {
            is_external: true,
            ..Default::default()
        };
        let has_cite_affix_parens = self.chunks.iter().any(|c| match c {
            Chunk::Prefix(s) | Chunk::Suffix(s) => s.contains('(') || s.contains(')'),
            _ => false,
        });
        let mut prev_suffix_ends_delim_punc = false;
        let seq = self.chunks.into_iter().filter_map(|x| match x {
            Chunk::Cite { built, .. } => {
                prev_suffix_ends_delim_punc = false;
                Some(built)
            }
            Chunk::Prefix(s) => {
                prev_suffix_ends_delim_punc = false;
                if !s.is_empty() {
                    Some(fmt.ingest(&s, &external))
                } else {
                    None
                }
            }
            Chunk::Suffix(s) => {
                prev_suffix_ends_delim_punc = ends_delim_punc(&s);
                if !s.is_empty() {
                    let ingested = fmt.ingest(&s, &external);
                    if suffix_allows_leftward_punc_migration(&s) {
                        Some(ingested)
                    } else {
                        // Per citeproc-js (`queue.js:266-277`, `load.js:615`, `queue.js:1033`):
                        // cite-level suffixes starting with `,` (e.g. `, passim`) or consisting
                        // solely of terminal punctuation (e.g. `.`) are not lifted into
                        // `blob.strings.prefix`, so they do not pull inside a preceding closing
                        // quote. Wrapping in an empty `Formatted` blocks `move_punctuation`'s
                        // leftward quote pull while emitting no markup tags and preserving
                        // trailing punctuation merging with the following delimiter.
                        Some(vec![citeproc_io::output::markup::InlineElement::Formatted(
                            ingested,
                            Formatting::default(),
                        )])
                    }
                } else {
                    None
                }
            }
            Chunk::Delim(d) => {
                let trim_to_space = prev_suffix_ends_delim_punc;
                prev_suffix_ends_delim_punc = false;
                delimiters.delim(d).and_then(|delim_str| {
                    if trim_to_space {
                        // Per citeproc-js (api_cite.js:1256-1265): when the preceding suffix ends
                        // with ';', '.', or ',', keep only from the first space in the delimiter
                        // (e.g. "; " -> " ", "," -> "", "" -> "").
                        delim_str.find(' ').map(|idx| fmt.plain(&delim_str[idx..]))
                    } else {
                        Some(fmt.plain(delim_str))
                    }
                })
            }
        });
        let mut built = fmt.with_format(
            fmt.affixed(fmt.seq(seq), delimiters.affixes.as_deref()),
            delimiters.formatting,
        );
        if delimiters.flip_flop_parens && has_cite_affix_parens {
            fmt.flip_flop_parens(&mut built);
        }
        Some(built).filter(|x| !x.is_empty())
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
    /// Drops the layout suffix, as `citeproc-js` does when `suppressTrailingPunctuation` is set:
    /// it skips assigning the suffix to the last cite (`CSL.getCitationCluster`,
    /// citeproc_commonjs.js:8238) and leaves the layout prefix, delimiters and cite affixes alone.
    pub(crate) fn suppress_layout_suffix(&mut self) {
        if let Some(affixes) = self.affixes.as_mut() {
            if !affixes.suffix.is_empty() {
                affixes.to_mut().suffix = Default::default();
            }
        }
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
            }
        }
        citation
    }
}

fn suffix_allows_leftward_punc_migration(s: &str) -> bool {
    // Leading space has no punctuation to pull into a quote and allows
    // `punctuation-in-quote="false"` to pull inner punctuation out before the space.
    if s.starts_with(' ') {
        return true;
    }
    // Per citeproc-js (`queue.js:266-277`, `load.js:615`):
    // `CSL.TERMINAL_PUNCTUATION = [":", ".", ";", "!", "?", " "]` (comma `,` excluded).
    // Leading terminal punctuation is only promoted to `blob.strings.prefix` when
    // non-empty text follows it (`if (blobBlobs && blobPrefix)`).
    let rest = s.trim_start_matches(|c: char| matches!(c, ':' | '.' | ';' | '!' | '?' | ' '));
    rest.len() < s.len() && !rest.is_empty()
}

fn is_delim_suppress_punc(c: char) -> bool {
    c == ';' || c == '.' || c == ','
}
fn ends_delim_punc(string: &str) -> bool {
    // Match citeproc-js (api_cite.js:1256): check the actual final character (without trimming
    // trailing spaces, so an explicit trailing space like " This. " keeps the delimiter).
    string.chars().next_back().map_or(false, is_delim_suppress_punc)
}
fn starts_punc(string: &str) -> bool {
    string
        .trim_start()
        .chars()
        .next()
        .map_or(false, is_delim_suppress_punc)
}

pub(crate) fn flatten_with_affixes(
    cite_in_cluster: &CiteInCluster<Markup>,
    fmt: &Markup,
    cite_pos: usize,
    suppress_author: bool,
) -> Option<(Option<SmartString>, MarkupBuild, Option<SmartString>)> {
    let CiteInCluster { gen4, .. } = cite_in_cluster;
    // Per citeproc-js (`api_cite.js:1364-1378`): when a cite renders no printed form
    // and has no cite affixes, only the first cite (`pos == 0`, when not `suppress-author`)
    // emits `[CSL STYLE ERROR: reference with no printed form.]`; subsequent empty cites
    // (`pos > 0`) are dropped.
    let flattened = match gen4.tree_ref().flatten(fmt, None) {
        Some(built) => built,
        None if cite_in_cluster.cite.has_affix() => Vec::new(),
        None if cite_pos == 0 && !suppress_author => fmt.plain(CSL_STYLE_ERROR),
        None => return None,
    };

    // we treat the None cases as empty strings because we would otherwise need a case
    // explosion for fmt.seq below. When they're empty they stay empty and don't allocate.
    //
    let mut pre = cite_in_cluster.prefix_str().map(SmartString::from);
    let mut suf = cite_in_cluster.suffix_str().map(SmartString::from);
    if let Some(pre) = pre.as_mut() {
        if !pre.is_empty() && !pre.ends_with(' ') {
            pre.push(' ');
        }
    }
    if let Some(suf) = suf.as_mut() {
        let suf_first = suf.chars().next();
        if suf_first.map_or(false, |x| {
            x != ' ' && !citeproc_io::output::markup::is_punc(x)
        }) {
            suf.insert_str(0, " ");
        }
    }
    Some((pre, flattened, suf))
}
