// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2019 Corporation for Digital Scholarship

use super::links::Link;
use super::micro_html::MicroNode;
use super::queue::{purge_and_prepare, Adjust, BlobRenderer, Queue};
use super::{FormatCmd, LocalizedQuotes, OutputFormat};
use crate::IngestOptions;
use csl::{
    Affixes, DisplayMode, FontStyle, FontVariant, FontWeight, Formatting, TextCase,
    TextDecoration, VerticalAlignment,
};
use url::Url;

mod rtf;
use self::rtf::RtfWriter;

mod html;
use self::html::HtmlWriter;

mod plain;
use self::plain::PlainWriter;

mod flip_flop;
pub use self::flip_flop::ParenFlipFlopper;

pub use super::queue::{Blob, Content, Decor, DecorScope, DecorVec, NumericInfo, Status};

/// Stack-inline builder storage for [`Markup`] output (`0` or `1` blobs cover the common case).
pub type MarkupBuild = smallvec::SmallVec<[Blob; 1]>;

/// One cite of a cluster: its queue root and the splice delimiter that joins it to the cite
/// before it (see [`Markup::output_cites`]).
#[derive(Debug, Clone)]
pub struct CiteRoot {
    pub root: Blob,
    pub splice: crate::SmartString,
}

use crate::String;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Markup {
    Html(FormatOptions),
    Rtf(FormatOptions),
    Plain(FormatOptions),
}

/// Controls how the output is formatted.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct FormatOptions {
    /// See CSL 1.1, Appendix VI -- enable or disable making urls clickable. Default is enabled.
    pub link_anchors: bool,
}

impl Default for FormatOptions {
    fn default() -> Self {
        FormatOptions { link_anchors: true }
    }
}

impl FormatOptions {
    pub fn test_suite() -> Self {
        FormatOptions {
            link_anchors: false,
        }
    }
}

impl Markup {
    pub fn html() -> Self {
        Markup::Html(FormatOptions::default())
    }
    pub fn test_html() -> Self {
        Markup::Html(FormatOptions::test_suite())
    }
    pub fn rtf() -> Self {
        Markup::Rtf(FormatOptions::default())
    }
    pub fn plain() -> Self {
        Markup::Plain(FormatOptions::default())
    }
    fn options(&self) -> FormatOptions {
        match self {
            Markup::Html(o) | Markup::Rtf(o) | Markup::Plain(o) => *o,
        }
    }
}

impl Default for Markup {
    fn default() -> Self {
        Markup::Html(FormatOptions::default())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MarkupBibMeta {
    #[serde(rename = "markupPre")]
    markup_pre: String,
    #[serde(rename = "markupPost")]
    markup_post: String,
}


/// Appends the decorations of a CSL `Formatting` in `CSL.FORMAT_KEY_SEQUENCE` order.
#[inline]
fn push_formatting_decors_vec(decs: &mut DecorVec, f: Formatting) {
    if f == Formatting::default() {
        return;
    }
    match f.font_style {
        Some(FontStyle::Italic) => decs.push(Decor::Format(FormatCmd::FontStyleItalic)),
        Some(FontStyle::Oblique) => decs.push(Decor::Format(FormatCmd::FontStyleOblique)),
        Some(FontStyle::Normal) => decs.push(Decor::Format(FormatCmd::FontStyleNormal)),
        None => {}
    }
    match f.font_variant {
        Some(FontVariant::SmallCaps) => {
            decs.push(Decor::Format(FormatCmd::FontVariantSmallCaps))
        }
        Some(FontVariant::Normal) => decs.push(Decor::Format(FormatCmd::FontVariantNormal)),
        None => {}
    }
    match f.font_weight {
        Some(FontWeight::Bold) => decs.push(Decor::Format(FormatCmd::FontWeightBold)),
        Some(FontWeight::Light) => decs.push(Decor::Format(FormatCmd::FontWeightLight)),
        Some(FontWeight::Normal) => decs.push(Decor::Format(FormatCmd::FontWeightNormal)),
        None => {}
    }
    match f.text_decoration {
        Some(TextDecoration::Underline) => {
            decs.push(Decor::Format(FormatCmd::TextDecorationUnderline))
        }
        Some(TextDecoration::None) => decs.push(Decor::Format(FormatCmd::TextDecorationNone)),
        None => {}
    }
    match f.vertical_alignment {
        Some(VerticalAlignment::Superscript) => {
            decs.push(Decor::Format(FormatCmd::VerticalAlignmentSuperscript))
        }
        Some(VerticalAlignment::Subscript) => {
            decs.push(Decor::Format(FormatCmd::VerticalAlignmentSubscript))
        }
        Some(VerticalAlignment::Baseline) => {
            decs.push(Decor::Format(FormatCmd::VerticalAlignmentBaseline))
        }
        None => {}
    }
}

/// The decorations of a CSL `Formatting`, in the order of a citeproc-js token
/// (`CSL.FORMAT_KEY_SEQUENCE`, citeproc_commonjs.js:1078-1086): font-style first.
fn decorations_from_formatting(f: Formatting) -> smallvec::SmallVec<[Decor; 2]> {
    let mut decs = smallvec::SmallVec::new();
    if f == Formatting::default() {
        return decs;
    }
    match f.font_style {
        Some(FontStyle::Italic) => decs.push(Decor::Format(FormatCmd::FontStyleItalic)),
        Some(FontStyle::Oblique) => decs.push(Decor::Format(FormatCmd::FontStyleOblique)),
        Some(FontStyle::Normal) => decs.push(Decor::Format(FormatCmd::FontStyleNormal)),
        None => {}
    }
    match f.font_variant {
        Some(FontVariant::SmallCaps) => {
            decs.push(Decor::Format(FormatCmd::FontVariantSmallCaps))
        }
        Some(FontVariant::Normal) => decs.push(Decor::Format(FormatCmd::FontVariantNormal)),
        None => {}
    }
    match f.font_weight {
        Some(FontWeight::Bold) => decs.push(Decor::Format(FormatCmd::FontWeightBold)),
        Some(FontWeight::Light) => decs.push(Decor::Format(FormatCmd::FontWeightLight)),
        Some(FontWeight::Normal) => decs.push(Decor::Format(FormatCmd::FontWeightNormal)),
        None => {}
    }
    match f.text_decoration {
        Some(TextDecoration::Underline) => {
            decs.push(Decor::Format(FormatCmd::TextDecorationUnderline))
        }
        Some(TextDecoration::None) => decs.push(Decor::Format(FormatCmd::TextDecorationNone)),
        None => {}
    }
    match f.vertical_alignment {
        Some(VerticalAlignment::Superscript) => {
            decs.push(Decor::Format(FormatCmd::VerticalAlignmentSuperscript))
        }
        Some(VerticalAlignment::Subscript) => {
            decs.push(Decor::Format(FormatCmd::VerticalAlignmentSubscript))
        }
        Some(VerticalAlignment::Baseline) => {
            decs.push(Decor::Format(FormatCmd::VerticalAlignmentBaseline))
        }
        None => {}
    }
    decs
}

#[inline]
fn add_decors(blob: &mut Blob, decs: impl IntoIterator<Item = Decor>) {
    blob.decorations.extend(decs);
    if blob.decorations.len() > 1 {
        blob.decorations.sort_by_key(Decor::sequence);
    }
}

/// Puts `decs` on the blob in place when `build` is a single mergeable blob, or wraps in a new
/// level otherwise.
#[inline]
fn decorate_build_in_place(
    build: &mut MarkupBuild,
    decs: smallvec::SmallVec<[Decor; 2]>,
    first_blob: bool,
) {
    if build.is_empty() || (decs.is_empty() && !first_blob) {
        return;
    }
    // A link blob is the inner `groupblob` of citeproc-js (citeproc_commonjs.js:15669-15700): the
    // other decorations are on the level around it, not on it.
    let mergeable = build.len() == 1
        && (build[0].decorations.is_empty()
            || (!build[0].decorations.iter().any(|d| matches!(d, Decor::Link(_)))
                && !decs.iter().any(|d| {
                    let name = d.name_value().0;
                    build[0].decorations.iter().any(|o| o.name_value().0 == name)
                })))
        && !(first_blob && build[0].first_blob);
    if !mergeable {
        let taken = std::mem::take(build);
        build.push(Blob::level(taken.into_vec()));
    }
    add_decors(&mut build[0], decs);
    if first_blob {
        build[0].first_blob = true;
    }
}

/// Puts a single decoration on `build` in place without constructing an intermediate `SmallVec`.
#[inline]
fn decorate_one_in_place(build: &mut MarkupBuild, decor: Decor) {
    if build.is_empty() {
        return;
    }
    let name = decor.name_value().0;
    let mergeable = build.len() == 1
        && (build[0].decorations.is_empty()
            || !build[0]
                .decorations
                .iter()
                .any(|o| matches!(o, Decor::Link(_)) || o.name_value().0 == name));
    if !mergeable {
        let taken = std::mem::take(build);
        build.push(Blob::level(taken.into_vec()));
    }
    build[0].decorations.push(decor);
    if build[0].decorations.len() > 1 {
        build[0].decorations.sort_by_key(Decor::sequence);
    }
}

/// Sets the affixes on the blob in place when `build` is a single blob without them, and on a new
/// level otherwise.
#[inline]
fn set_affixes_in_place(build: &mut MarkupBuild, prefix: &str, suffix: &str) {
    if build.is_empty() || (prefix.is_empty() && suffix.is_empty()) {
        return;
    }
    let mergeable = build.len() == 1
        && (prefix.is_empty() || build[0].prefix.is_empty())
        && (suffix.is_empty() || build[0].suffix.is_empty());
    if !mergeable {
        let taken = std::mem::take(build);
        build.push(Blob::level(taken.into_vec()));
    }
    if !prefix.is_empty() {
        build[0].prefix = prefix.into();
    }
    if !suffix.is_empty() {
        build[0].suffix = suffix.into();
    }
}

/// The blobs a `MicroNode` list becomes: the child blobs `FlipFlopper.processTags` builds
/// (`_undoppelToQueue`, citeproc_commonjs.js:21528-21625). A run of text is one blob, a tag or a
/// quote pair is a blob of its own (still unresolved, see `flip_flop`), and `nocase` spans are
/// levels that disappear in the flip-flop pass.
fn micro_blobs(nodes: Vec<MicroNode>, out: &mut Vec<Blob>) {
    fn flush(text: &mut String, out: &mut Vec<Blob>) {
        if !text.is_empty() {
            out.push(Blob::text(std::mem::take(text)));
        }
    }
    fn tagged(decor: Decor, children: Vec<MicroNode>) -> Blob {
        let mut kids = Vec::new();
        micro_blobs(children, &mut kids);
        let mut blob = Blob::level(kids);
        blob.decorations.push(decor);
        blob
    }
    let mut text = String::new();
    for node in nodes {
        match node {
            MicroNode::Text(t) => text.push_str(&t),
            MicroNode::Formatted(children, cmd) => {
                flush(&mut text, out);
                out.push(tagged(Decor::Tag(cmd), children));
            }
            MicroNode::Quoted {
                is_inner,
                localized,
                children,
            } => {
                flush(&mut text, out);
                out.push(tagged(
                    Decor::TextQuote {
                        inner: is_inner,
                        localized: Box::new(localized),
                    },
                    children,
                ));
            }
            MicroNode::NoCase(children) => {
                flush(&mut text, out);
                out.push(tagged(Decor::NoCase, children));
            }
            MicroNode::NoDecor(children) => {
                flush(&mut text, out);
                out.push(tagged(Decor::NoDecor, children));
            }
        }
    }
    flush(&mut text, out);
}

#[inline]
fn bytes_ascii_no_tag_or_quote(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .all(|&b| b < 0x80 && !matches!(b, b'<' | b'\'' | b'"'))
}

#[inline]
fn is_clean_ascii_for_ingest(input: &str, options: &IngestOptions) -> bool {
    let bytes = input.as_bytes();
    if bytes.is_empty() || matches!(bytes[0], b':' | b'.' | b';' | b'!' | b'?') {
        return false;
    }
    if !crate::simd::is_clean_ascii_ingest_bytes(bytes, !options.is_number) {
        return false;
    }
    let straight = |s: &str| matches!(s, " \"" | " '" | "\"" | "'");
    for (open, close) in [
        (options.quotes.outer.0.as_ref(), options.quotes.outer.1.as_ref()),
        (options.quotes.inner.0.as_ref(), options.quotes.inner.1.as_ref()),
    ] {
        if !open.is_empty() && !close.is_empty() && !straight(open) {
            if (bytes_ascii_no_tag_or_quote(open.as_bytes())
                && (input.contains(open)
                    || open
                        .strip_prefix(' ')
                        .map_or(false, |tail| input.starts_with(tail))))
                || (bytes_ascii_no_tag_or_quote(close.as_bytes()) && input.contains(close))
            {
                return false;
            }
        }
    }
    true
}

fn ingest_slow(input: &str, options: &IngestOptions) -> MarkupBuild {
    // citeproc-js applies the French-orthography spacing to the strings it appends
    // (`Queue.append`). Affixes are attributes of a node, and numbers are rendered as
    // blobs; neither goes through it.
    if options.is_attribute {
        let mut nodes = MicroNode::parse(input, options);
        if nodes.is_empty() {
            return MarkupBuild::new();
        }
        if nodes.len() == 1 {
            if let MicroNode::Text(t) = &nodes[0] {
                if t.is_empty() {
                    return MarkupBuild::new();
                }
                if let MicroNode::Text(t) = nodes.pop().unwrap() {
                    return smallvec::smallvec![Blob::text(t)];
                }
            }
        }
        let mut kids = Vec::new();
        micro_blobs(nodes, &mut kids);
        return match kids.len() {
            0 => MarkupBuild::new(),
            _ if kids.len() == 1 && kids[0].is_leaf() && kids[0].decorations.is_empty() => {
                smallvec::smallvec![kids.pop().unwrap()]
            }
            _ => {
                let mut level = Blob::level(kids);
                level.rich_leaf = true;
                smallvec::smallvec![level]
            }
        };
    }
    let input = if options.is_number {
        std::borrow::Cow::Borrowed(input)
    } else {
        super::micro_html::french_orthography(input)
    };
    let spaced = super::flip_flopper::space_before_apostrophes(&input, options.not_serious);
    let (lead, rest) = super::flip_flopper::split_leading_punctuation(&spaced);
    let (mut nodes, tagged) = MicroNode::tagged(rest, options);
    options.apply_text_case_micro(&mut nodes);
    if nodes.is_empty() {
        return MarkupBuild::new();
    }
    if !tagged && nodes.len() == 1 {
        if let MicroNode::Text(t) = &nodes[0] {
            if t.is_empty() {
                return MarkupBuild::new();
            }
            if let MicroNode::Text(t) = nodes.pop().unwrap() {
                let mut blob = Blob::text(t);
                if !lead.is_empty() {
                    blob.lead = lead.into();
                }
                return smallvec::smallvec![blob];
            }
        }
    }
    let lead = String::from(lead);
    let mut kids = Vec::new();
    micro_blobs(nodes, &mut kids);
    // `processTags` turns the leaf into a list of children whenever the string holds a tag
    // or a quote mark, even if every one of them is neutralized and a single text child is
    // left (`d’`): JS:21635-21640, `doppel.tags.length === 0` is the only way out.
    let mut blob = if kids.len() == 1 && kids[0].is_leaf() && kids[0].decorations.is_empty() && !tagged
    {
        kids.pop().unwrap()
    } else if kids.is_empty() {
        return MarkupBuild::new();
    } else {
        let mut level = Blob::level(kids);
        level.rich_leaf = true;
        level
    };
    blob.lead = lead.into();
    smallvec::smallvec![blob]
}

impl OutputFormat for Markup {
    type Input = String;
    type Build = MarkupBuild;
    type Output = String;
    type BibMeta = MarkupBibMeta;

    fn meta(&self) -> Self::BibMeta {
        let (pre, post) = match self {
            Markup::Html(_) => ("<div class=\"csl-bib-body\">", "</div>"),
            Markup::Rtf(_) => ("", ""),
            Markup::Plain(_) => ("", ""),
        };
        MarkupBibMeta {
            markup_pre: pre.into(),
            markup_post: post.into(),
        }
    }

    /// The part of `CSL.Output.Queue.append` that touches blob data (citeproc_commonjs.js:
    /// 5242-5386): French spacing, the space before apostrophes, the move of leading punctuation
    /// to the prefix, text-case, and `FlipFlopper.processTags` for the tags and quotes of the
    /// string.
    #[inline]
    fn ingest(&self, input: &str, options: &IngestOptions) -> Self::Build {
        if !options.is_attribute
            && options.text_case == csl::TextCase::None
            && !options.strip_periods
            && !options.replace_hyphens
        {
            if input.is_empty() {
                return MarkupBuild::new();
            }
            if is_clean_ascii_for_ingest(input, options) {
                let out = smallvec::smallvec![Blob::text(input)];
                #[cfg(debug_assertions)]
                debug_assert_eq!(out, ingest_slow(input, options));
                return out;
            }
        }
        ingest_slow(input, options)
    }

    #[inline]
    fn plain(&self, s: &str) -> Self::Build {
        self.text_node(s.into(), None)
    }

    #[inline]
    fn text_node(&self, text: String, f: Option<Formatting>) -> Self::Build {
        if text.is_empty() {
            return MarkupBuild::new();
        }
        let mut blob = Blob::text(text);
        if let Some(f) = f {
            push_formatting_decors_vec(&mut blob.decorations, f);
        }
        smallvec::smallvec![blob]
    }

    #[inline]
    fn seq(&self, nodes: impl IntoIterator<Item = Self::Build>) -> Self::Build {
        let mut iter = nodes.into_iter();
        let Some(mut out) = iter.next() else {
            return MarkupBuild::new();
        };
        for mut n in iter {
            if out.is_empty() {
                out = n;
            } else if n.len() == 1 {
                out.push(n.pop().unwrap());
            } else if !n.is_empty() {
                out.extend(n);
            }
        }
        out
    }

    #[inline]
    fn join_delim(&self, mut a: Self::Build, delim: &str, mut b: Self::Build) -> Self::Build {
        if !delim.is_empty() {
            a.push(Blob::text(delim));
        }
        if b.len() == 1 {
            a.push(b.pop().unwrap());
        } else if !b.is_empty() {
            a.extend(b);
        }
        a
    }

    /// One level: `startTag` / `endTag` around the children (citeproc_commonjs.js:5195-5215).
    #[inline]
    fn group(
        &self,
        mut nodes: Vec<Self::Build>,
        delimiter: &str,
        formatting: Option<Formatting>,
    ) -> Self::Build {
        let cap: usize = nodes.iter().map(|n| n.len()).sum();
        if cap == 0 {
            return MarkupBuild::new();
        }
        let mut children = Vec::with_capacity(cap);
        let mut has_numeric = false;
        for n in nodes.iter_mut() {
            if n.len() == 1 {
                let c = n.pop().unwrap();
                if c.has_numeric || c.num.is_some() {
                    has_numeric = true;
                }
                children.push(c);
            } else if !n.is_empty() {
                for c in n.drain(..) {
                    if c.has_numeric || c.num.is_some() {
                        has_numeric = true;
                    }
                    children.push(c);
                }
            }
        }
        let mut blob = Blob::level_with_numeric(children, has_numeric);
        if !delimiter.is_empty() {
            blob.delimiter.set_str(delimiter);
        }
        if let Some(f) = formatting {
            push_formatting_decors_vec(&mut blob.decorations, f);
        }
        smallvec::smallvec![blob]
    }

    #[inline]
    fn with_format(&self, mut a: Self::Build, f: Option<Formatting>) -> Self::Build {
        if let Some(f) = f {
            if f != Formatting::default() {
                decorate_build_in_place(&mut a, decorations_from_formatting(f), false);
            }
        }
        a
    }

    #[inline]
    fn with_display(
        &self,
        a: Self::Build,
        display: Option<DisplayMode>,
        in_bib: bool,
    ) -> Self::Build {
        if in_bib {
            if let Some(d) = display {
                // `@display` sits on a level of its own: citeproc-js opens `bib_first` /
                // `bib_other` levels around the fields (citeproc_commonjs.js:19651-19665,
                // 19815), so the affixes of a field inside stay inside the div.
                if a.is_empty() {
                    return a;
                }
                let mut level = Blob::level(a.into_vec());
                level.decorations.push(Decor::Display(d));
                level.first_blob = d == DisplayMode::LeftMargin;
                return smallvec::smallvec![level];
            }
        }
        a
    }

    #[inline]
    fn quoted(&self, mut b: Self::Build, quotes: LocalizedQuotes) -> Self::Build {
        decorate_one_in_place(
            &mut b,
            Decor::Quotes {
                inner: false,
                localized: Box::new(quotes),
            },
        );
        b
    }

    /// Marks the last blob of `b` as a `CSL.NumericBlob` (citeproc_commonjs.js:18669-18711).
    #[inline]
    fn numeric_blob_info(&self, mut b: Self::Build, info: NumericInfo) -> Self::Build {
        if let Some(last) = b.last_mut() {
            last.num = Some(Box::new(info));
            last.has_numeric = true;
        }
        b
    }

    #[inline]
    fn decor_scope(&self, mut b: Self::Build, scope: DecorScope) -> Self::Build {
        for blob in b.iter_mut() {
            blob.scope = scope;
        }
        b
    }

    #[inline]
    fn affixed_quoted(
        &self,
        mut b: Self::Build,
        affixes: Option<&Affixes>,
        quotes: Option<LocalizedQuotes>,
    ) -> Self::Build {
        if b.is_empty() {
            return b;
        }
        if let Some(lq) = quotes {
            decorate_one_in_place(
                &mut b,
                Decor::Quotes {
                    inner: false,
                    localized: Box::new(lq),
                },
            );
        }
        if let Some(a) = affixes {
            set_affixes_in_place(&mut b, &a.prefix, &a.suffix);
        }
        b
    }

    #[inline]
    fn wraps_links(&self) -> bool {
        self.options().link_anchors
    }

    #[inline]
    fn link(&self, link: Link) -> Self::Build {
        let text = self.link_text(&link);
        if text.is_empty() {
            return MarkupBuild::new();
        }
        let mut blob = Blob::text(text);
        // citeproc-js builds no link at all unless it wraps URLs in anchors (`@URL`/`@DOI`
        // decorations, citeproc_commonjs.js:15660-15700): the text is an ordinary leaf.
        let url = match &link {
            Link::Url { url, .. } | Link::Id { url, .. } | Link::Doi { url, .. } => url,
        };
        if !matches!(self, Markup::Plain(_))
            && self.options().link_anchors
            && allow_url_scheme(url.scheme())
        {
            blob.decorations.push(Decor::Link(Box::new(link)));
        }
        smallvec::smallvec![blob]
    }

    #[inline]
    fn is_empty(&self, a: &Self::Build) -> bool {
        a.is_empty()
    }

    #[inline]
    fn output(&self, intermediate: Self::Build, punctuation_in_quote: bool) -> Self::Output {
        self.render_build(
            intermediate,
            Formatting::default(),
            Some(punctuation_in_quote),
            true,
        )
        .0
    }

    #[inline]
    fn output_in_context(
        &self,
        intermediate: Self::Build,
        format_stacked: Formatting,
        punctuation_in_quote: Option<bool>,
    ) -> Self::Output {
        self.render_build(intermediate, format_stacked, punctuation_in_quote, true)
            .0
    }

    #[inline]
    fn stack_preorder(&self, dest: &mut String, stack: &[FormatCmd]) {
        match *self {
            Markup::Html(options) => HtmlWriter::new(dest, options).stack_preorder(stack),
            Markup::Rtf(options) => RtfWriter::new(dest, options).stack_preorder(stack),
            Markup::Plain(options) => PlainWriter::new(dest, options).stack_preorder(stack),
        }
    }

    #[inline]
    fn stack_postorder(&self, dest: &mut String, stack: &[FormatCmd]) {
        match *self {
            Markup::Html(options) => HtmlWriter::new(dest, options).stack_postorder(stack),
            Markup::Rtf(options) => RtfWriter::new(dest, options).stack_postorder(stack),
            Markup::Plain(options) => PlainWriter::new(dest, options).stack_postorder(stack),
        }
    }

    #[inline]
    fn tag_stack(&self, formatting: Formatting, display: Option<DisplayMode>) -> Vec<FormatCmd> {
        tag_stack(formatting, display)
    }

    #[inline]
    fn flip_flop_parens(&self, build: &mut Self::Build) {
        flip_flop::flip_flop_parens_blobs(build);
    }

    #[inline]
    fn append_suffix(&self, pre_and_content: &mut Self::Build, suffix: &str) {
        set_affixes_in_place(pre_and_content, "", suffix);
    }

    #[inline]
    fn ends_with_full_stop(&self, build: &Self::Build) -> bool {
        blobs_end_with_full_stop(build, true)
    }

    #[inline]
    fn apply_text_case(&self, build: &mut Self::Build, options: &IngestOptions) {
        if options.text_case == TextCase::None {
            return;
        }
        let is_uppercase = options.is_uppercase(build);
        options.apply_text_case_inner(build, false, is_uppercase);
    }
}

/// Conservative O(depth) check for whether rendering `roots` under `Markup::Plain` could end
/// with an ASCII space (`' '`), allowing `render_tree(want_tail = true)` to skip the second plain
/// render for the >99% of bibliography entries that end in punctuation, letters, or digits.
fn roots_may_end_with_plain_space(blobs: &[Blob]) -> bool {
    let Some(last) = blobs.iter().rev().find(|b| !b.is_empty()) else {
        return false;
    };
    if last.num.is_some() {
        return true;
    }
    if !last.suffix.is_empty() {
        return last.suffix.ends_with(' ');
    }
    for d in &last.decorations {
        match d {
            // PlainWriter::stack_postorder appends `' '` after DisplayLeftMargin.
            Decor::Display(DisplayMode::LeftMargin) => return true,
            Decor::Quotes { inner, localized } => {
                if localized.closing(!*inner).ends_with(' ') {
                    return true;
                }
            }
            _ => {}
        }
    }
    match &last.content {
        Content::Text(t) => t.ends_with(' '),
        Content::Blobs(kids) => roots_may_end_with_plain_space(kids),
    }
}

/// Whether the text a `Build` ends with ends in a full stop, looking through levels.
fn blobs_end_with_full_stop(blobs: &[Blob], top: bool) -> bool {
    let blank = |b: &Blob| match &b.content {
        Content::Text(t) => t.trim().is_empty() && b.suffix.trim().is_empty(),
        Content::Blobs(_) => false,
    };
    let Some(last) = blobs.iter().rev().find(|b| !blank(b)) else {
        return false;
    };
    let is_only = top && blobs.len() == 1;
    if last
        .decorations
        .iter()
        .any(|d| matches!(d, Decor::Link(_) | Decor::Display(_)))
    {
        return true;
    }
    if !last.suffix.trim().is_empty() {
        return last.suffix.trim_end().ends_with('.');
    }
    match &last.content {
        Content::Text(txt) if is_only => {
            // bugreports_CapsAfterOneWordPrefix
            let is_single_word = citeproc_unicode::has_at_most_one_word(txt);
            (txt.is_empty() || txt.trim_end().ends_with('.')) && !is_single_word
        }
        Content::Text(txt) => txt.trim_end().ends_with('.'),
        Content::Blobs(kids) => blobs_end_with_full_stop(kids, is_only && false),
    }
}

#[inline]
fn display_format_cmd(mode: DisplayMode) -> FormatCmd {
    match mode {
        DisplayMode::Block => FormatCmd::DisplayBlock,
        DisplayMode::Indent => FormatCmd::DisplayIndent,
        DisplayMode::LeftMargin => FormatCmd::DisplayLeftMargin,
        DisplayMode::RightInline => FormatCmd::DisplayRightInline,
    }
}

impl BlobRenderer for Markup {
    fn escape(&self, s: &str) -> std::string::String {
        let mut dest = std::string::String::new();
        self.escape_into(s, &mut dest);
        dest
    }

    #[inline]
    fn escape_into(&self, s: &str, out: &mut std::string::String) {
        if s.is_empty() {
            return;
        }
        match *self {
            Markup::Plain(_) => out.push_str(s),
            Markup::Html(_) => self::html::escape_html_std_into(s, out),
            Markup::Rtf(_) => self::rtf::escape_rtf_std_into(s, out),
        }
    }

    fn decorate(&self, d: &Decor, s: std::string::String) -> std::string::String {
        match d {
            Decor::Format(cmd) | Decor::Tag(cmd) => self.wrap_cmd(*cmd, &s),
            Decor::Display(mode) => self.wrap_cmd(display_format_cmd(*mode), &s),
            Decor::Quotes { inner, localized } => {
                // `LocalizedQuotes::opening(true)` is the outer pair (citeproc-js `@quotes/true`).
                let (open, close) = (localized.opening(!*inner), localized.closing(!*inner));
                let mut out = std::string::String::with_capacity(open.len() + s.len() + close.len() + 4);
                self.escape_into(open, &mut out);
                out.push_str(&s);
                self.escape_into(close, &mut out);
                out
            }
            Decor::Link(link) => self.link_wrap(link, s),
            Decor::TextQuote { .. } | Decor::NoDecor | Decor::NoCase => s,
        }
    }

    #[inline]
    fn write_decor_open(&self, d: &Decor, out: &mut std::string::String) -> bool {
        match d {
            Decor::Format(cmd) | Decor::Tag(cmd) => self.write_cmd_open(*cmd, out),
            Decor::Display(mode) => self.write_cmd_open(display_format_cmd(*mode), out),
            Decor::Quotes { inner, localized } => {
                let open = localized.opening(!*inner);
                let close = localized.closing(!*inner);
                if open.is_empty() && close.is_empty() {
                    return false;
                }
                self.escape_into(open, out);
                true
            }
            Decor::Link(link) => {
                let (a_href, href_close, is_html) = match self {
                    Markup::Html(_) => (r#"<a href=""#, r#"">"#, true),
                    Markup::Rtf(_) => (
                        r#"{\field{\*\fldinst{HYPERLINK ""#,
                        r#""}}{\fldrslt "#,
                        false,
                    ),
                    Markup::Plain(_) => return false,
                };
                if !self.options().link_anchors {
                    return false;
                }
                let url = match link.as_ref() {
                    Link::Url { url, .. } | Link::Id { url, .. } | Link::Doi { url, .. } => url,
                };
                if !allow_url_scheme(url.scheme()) {
                    warn!(
                        "refusing to render url anchor for scheme {} on url {}",
                        url.scheme(),
                        url
                    );
                    return false;
                }
                out.push_str(a_href);
                write_url_in_attr_std(out, url, is_html);
                out.push_str(href_close);
                true
            }
            Decor::TextQuote { .. } | Decor::NoDecor | Decor::NoCase => false,
        }
    }

    #[inline]
    fn write_decor_close(&self, d: &Decor, opened: bool, out: &mut std::string::String) {
        if !opened {
            return;
        }
        match d {
            Decor::Format(cmd) | Decor::Tag(cmd) => self.write_cmd_close(*cmd, out),
            Decor::Display(mode) => self.write_cmd_close(display_format_cmd(*mode), out),
            Decor::Quotes { inner, localized } => {
                self.escape_into(localized.closing(!*inner), out);
            }
            Decor::Link(_) => match self {
                Markup::Html(_) => out.push_str("</a>"),
                Markup::Rtf(_) => out.push_str("}}"),
                Markup::Plain(_) => {}
            },
            Decor::TextQuote { .. } | Decor::NoDecor | Decor::NoCase => {}
        }
    }
}

impl Markup {
    #[inline]
    fn write_cmd_open(&self, cmd: FormatCmd, out: &mut std::string::String) -> bool {
        match self {
            Markup::Html(_) => {
                let ws = self::html::html_display_whitespace(cmd);
                let tag = self::html::html_tag_parts(cmd);
                out.push_str(ws.0);
                out.push('<');
                out.push_str(tag.0);
                out.push_str(tag.1);
                out.push('>');
                true
            }
            Markup::Rtf(_) => {
                let (pre, post) = self::rtf::rtf_tags(cmd);
                if pre.is_empty() && post.is_empty() {
                    return false;
                }
                out.push_str(pre);
                true
            }
            Markup::Plain(_) => match cmd {
                FormatCmd::DisplayBlock => {
                    out.push('\n');
                    true
                }
                FormatCmd::DisplayIndent => {
                    out.push_str("\n    ");
                    true
                }
                FormatCmd::DisplayLeftMargin => true,
                _ => false,
            },
        }
    }

    #[inline]
    fn write_cmd_close(&self, cmd: FormatCmd, out: &mut std::string::String) {
        match self {
            Markup::Html(_) => {
                let ws = self::html::html_display_whitespace(cmd);
                let tag = self::html::html_tag_parts(cmd);
                out.push_str("</");
                out.push_str(tag.0);
                out.push('>');
                out.push_str(ws.1);
            }
            Markup::Rtf(_) => {
                let (_, post) = self::rtf::rtf_tags(cmd);
                out.push_str(post);
            }
            Markup::Plain(_) => {
                if cmd == FormatCmd::DisplayLeftMargin {
                    out.push(' ');
                }
            }
        }
    }

    fn wrap_cmd(&self, cmd: FormatCmd, s: &str) -> std::string::String {
        let mut dest = String::new();
        let stack = [cmd];
        self.stack_preorder(&mut dest, &stack);
        dest.push_str(s);
        self.stack_postorder(&mut dest, &stack);
        dest.to_string()
    }

    /// The text of a link: its URL, or the id of a link that is not rendered as an anchor.
    fn link_text(&self, link: &Link) -> std::string::String {
        let mut dest = String::new();
        match link {
            Link::Url {
                url,
                trailing_slash,
            } => PlainWriter::new(&mut dest, self.options()).write_url(url, *trailing_slash, false),
            Link::Doi { text, .. } => dest.push_str(text),
            Link::Id { id, url } => {
                if !matches!(self, Markup::Plain(_))
                    && self.options().link_anchors
                    && allow_url_scheme(url.scheme())
                {
                    PlainWriter::new(&mut dest, self.options()).write_url(url, false, false);
                } else {
                    dest.push_str(id);
                }
            }
        }
        dest.to_string()
    }

    /// The anchor around a link's text, where the format has one and the scheme is safe.
    fn link_wrap(&self, link: &Link, s: std::string::String) -> std::string::String {
        let (a_href, href_close, a_close) = match self {
            Markup::Html(_) => (r#"<a href=""#, r#"">"#, "</a>"),
            Markup::Rtf(_) => (
                r#"{\field{\*\fldinst{HYPERLINK ""#,
                r#""}}{\fldrslt "#,
                "}}",
            ),
            Markup::Plain(_) => return s,
        };
        if !self.options().link_anchors {
            return s;
        }
        let url = match link {
            Link::Url { url, .. } | Link::Id { url, .. } | Link::Doi { url, .. } => url,
        };
        if !allow_url_scheme(url.scheme()) {
            warn!(
                "refusing to render url anchor for scheme {} on url {}",
                url.scheme(),
                url
            );
            return s;
        }
        let mut dest = String::new();
        dest.push_str(a_href);
        match self {
            Markup::Html(options) => HtmlWriter::new(&mut dest, *options).write_url(url, false, true),
            Markup::Rtf(options) => RtfWriter::new(&mut dest, *options).write_url(url, false, true),
            Markup::Plain(_) => {}
        }
        dest.push_str(href_close);
        dest.push_str(&s);
        dest.push_str(a_close);
        dest.to_string()
    }

    fn escape_smart(&self, s: &str) -> String {
        if s.is_empty() {
            return String::new();
        }
        match *self {
            Markup::Plain(_) => String::from(s),
            Markup::Html(_) => {
                let mut dest = String::new();
                self::html::escape_html_smart_into(s, &mut dest);
                dest
            }
            Markup::Rtf(_) => {
                let mut dest = String::new();
                self::rtf::escape_rtf_smart_into(s, &mut dest);
                dest
            }
        }
    }

    fn blob_dump_path() -> Option<&'static std::ffi::OsStr> {
        static PATH: std::sync::OnceLock<Option<std::ffi::OsString>> = std::sync::OnceLock::new();
        PATH.get_or_init(|| std::env::var_os("CITEPROC_BLOB_DUMP"))
            .as_deref()
    }

    /// Writes one JSON line when `CITEPROC_BLOB_DUMP` names a file (see `queue.rs`).
    fn dump(pre: &[Blob], post: &[Blob], out: &str) {
        use std::io::Write;
        let Some(path) = Self::blob_dump_path() else {
            return;
        };
        fn tree(roots: &[Blob], s: &mut std::string::String) {
            if roots.len() == 1 {
                roots[0].write_json(s);
            } else {
                Blob::level(roots.to_vec()).write_json(s);
            }
        }
        let mut line = std::string::String::from("{\"pre\":");
        tree(pre, &mut line);
        line.push_str(",\"post\":");
        tree(post, &mut line);
        line.push_str(",\"out\":");
        super::queue::json_str(&mut line, out);
        line.push_str("}\n");
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = f.write_all(line.as_bytes());
        }
    }

    /// The pipeline of a render: finish the tree, the flip-flop pass, `purgeEmptyBlobs`
    /// (citeproc_commonjs.js:7913-7914, 8244, 8957-8962), `upward`, `leftward`, `downward`, `fix`
    /// for each root (:7915-7922, 8245-8256, 8963-8966), then `Queue.string`.
    ///
    /// Returns the output, the `offset` of the first-field blob, and the number of spaces the
    /// plain-text rendering of the tree ends with.
    fn render_tree(
        &self,
        mut roots: Vec<Blob>,
        context: Formatting,
        punctuation_in_quote: Option<bool>,
        in_citation: bool,
        want_tail: bool,
    ) -> (String, usize, usize) {
        let dumping = Self::blob_dump_path().is_some();
        // Fast path: a single plain leaf blob with no affixes, decorations, numeric state, or
        // enclosing formatting passes through `settle_lead`, `flip_flop`, `purge_empty_blobs`,
        // `snapshot_numeric`, `Adjust`, and `Queue::render` unchanged except for escaping.
        if !dumping
            && !want_tail
            && roots.len() == 1
            && context == Formatting::default()
        {
            let b = &roots[0];
            if b.prefix.is_empty()
                && b.suffix.is_empty()
                && b.lead.is_empty()
                && b.decorations.is_empty()
                && b.num.is_none()
                && !b.first_blob
            {
                if let Content::Text(ref text) = b.content {
                    return (self.escape_smart(text), 0, 0);
                }
            }
        }

        let mut has_pending = false;
        for root in roots.iter_mut() {
            if root.settle_lead_and_check_pending() {
                has_pending = true;
            }
        }
        let base = decorations_from_formatting(context);
        if has_pending {
            flip_flop::resolve_known_pending(&mut roots, &base);
        }
        let adjust = Adjust::new(punctuation_in_quote.unwrap_or(false));
        let pre = if dumping {
            let mut hqs = Vec::with_capacity(roots.len());
            for root in roots.iter_mut() {
                hqs.push(purge_and_prepare(root));
            }
            let snapshot = roots.clone();
            for (root, hq) in roots.iter_mut().zip(hqs) {
                adjust.run_with_quotes(root, hq);
            }
            snapshot
        } else {
            for root in roots.iter_mut() {
                let hq = purge_and_prepare(root);
                adjust.run_with_quotes(root, hq);
            }
            Vec::new()
        };
        let mut queue = Queue::new(self, &base, in_citation);
        let out = queue.render(&roots);
        if dumping {
            Self::dump(&pre, &roots, &out);
        }
        let spaces = if want_tail {
            if matches!(self, Markup::Plain(_)) {
                out.len() - out.trim_end_matches(' ').len()
            } else if roots_may_end_with_plain_space(&roots) {
                let plain = Markup::Plain(self.options());
                let mut q = Queue::new(&plain, &base, in_citation);
                let text = q.render(&roots);
                text.len() - text.trim_end_matches(' ').len()
            } else {
                0
            }
        } else {
            0
        };
        (out.into(), queue.offset.unwrap_or(0), spaces)
    }

    fn render_build(
        &self,
        intermediate: MarkupBuild,
        context: Formatting,
        punctuation_in_quote: Option<bool>,
        in_citation: bool,
    ) -> (String, usize, usize) {
        self.render_tree(
            intermediate.into_vec(),
            context,
            punctuation_in_quote,
            in_citation,
            false,
        )
    }

    /// Renders the cites of a citation cluster as `getCitationCluster` does
    /// (citeproc_commonjs.js:8258-8366): each cite root goes through the usual pipeline and
    /// `Queue.string` on its own, and the pieces are joined with the splice delimiters, which
    /// reach numeric blobs as `splice_prefix` (see `Queue::render_cites`).
    pub fn output_cites(
        &self,
        mut cites: Vec<CiteRoot>,
        context: Formatting,
        punctuation_in_quote: bool,
    ) -> String {
        let layout = decorations_from_formatting(context);
        let adjust = Adjust::new(punctuation_in_quote);
        let dumping = Self::blob_dump_path().is_some();
        if !dumping
            && !cites
                .iter()
                .any(|c| matches!(c.root.decorations.first(), Some(Decor::NoCase)))
        {
            for cite in cites.iter_mut() {
                if cite.root.settle_lead_and_check_pending() {
                    flip_flop::resolve_single_known_pending(&mut cite.root, &layout);
                }
                let hq = purge_and_prepare(&mut cite.root);
                adjust.run_with_quotes(&mut cite.root, hq);
            }
            let mut queue = Queue::new(self, &layout, true);
            return queue.render_cite_roots(&cites).into();
        }
        let mut prepared: Vec<(Vec<Blob>, std::string::String)> = Vec::with_capacity(cites.len());
        let mut dumps = Vec::new();
        for cite in cites {
            let mut roots = vec![cite.root];
            let mut has_pending = false;
            for root in roots.iter_mut() {
                if root.settle_lead_and_check_pending() {
                    has_pending = true;
                }
            }
            if has_pending {
                flip_flop::resolve_known_pending(&mut roots, &layout);
            }
            let mut hqs = Vec::with_capacity(roots.len());
            for root in roots.iter_mut() {
                hqs.push(purge_and_prepare(root));
            }
            let pre = if dumping { roots.clone() } else { Vec::new() };
            for (root, hq) in roots.iter_mut().zip(hqs) {
                adjust.run_with_quotes(root, hq);
            }
            if dumping {
                dumps.push((pre, roots.clone()));
            }
            prepared.push((roots, cite.splice.to_string()));
        }
        let mut queue = Queue::new(self, &layout, true);
        let out = queue.render_cites(&prepared);
        for (pre, post) in dumps {
            Self::dump(&pre, &post, &out);
        }
        out.into()
    }

    /// Renders a bibliography entry like [`OutputFormat::output`] and also returns its offset
    /// and its trailing spaces.
    ///
    /// The offset is the number of characters in its left margin (the `csl-left-margin`
    /// display), which citeproc-js reports as `maxoffset` once maximised over the entries
    /// (`Queue.string` counts it while rendering the `first_blob`), and is 0 for an entry
    /// without a left margin.
    ///
    /// The trailing spaces are the spaces that end the plain-text rendering of the entry.
    pub fn output_bib_entry(
        &self,
        intermediate: <Self as OutputFormat>::Build,
        punctuation_in_quote: bool,
    ) -> (<Self as OutputFormat>::Output, usize, usize) {
        self.render_tree(
            intermediate.into_vec(),
            Formatting::default(),
            Some(punctuation_in_quote),
            false,
            true,
        )
    }
}

pub trait MarkupWriter {
    fn write_escaped(&mut self, text: &str);
    /// Write a url; if outside an `href` attribute, modify the output slightly (remove trailing slash
    /// if not desired).
    fn write_url(&mut self, url: &Url, trailing_slash: bool, in_attr: bool);
    fn buf(&mut self) -> &mut String;
    fn write_raw(&mut self, s: &str) {
        self.buf().push_str(s)
    }
    fn stack_preorder(&mut self, stack: &[FormatCmd]);
    fn stack_postorder(&mut self, stack: &[FormatCmd]);
}

fn tag_stack(formatting: Formatting, display: Option<DisplayMode>) -> Vec<FormatCmd> {
    use super::FormatCmd::*;
    let mut stack = Vec::new();
    match display {
        Some(DisplayMode::Block) => stack.push(DisplayBlock),
        Some(DisplayMode::Indent) => stack.push(DisplayIndent),
        Some(DisplayMode::LeftMargin) => stack.push(DisplayLeftMargin),
        Some(DisplayMode::RightInline) => stack.push(DisplayRightInline),
        _ => {}
    }
    // Match citeproc-js `CSL.FORMAT_KEY_SEQUENCE` (`src/load.js:1056-1064`), which wraps
    // decorations inside-out in order: font-style, font-variant, font-weight,
    // text-decoration, vertical-align. Since `stack_preorder` emits index 0 outermost,
    // push in outermost-to-innermost order here.
    match formatting.vertical_alignment {
        Some(VerticalAlignment::Superscript) => stack.push(VerticalAlignmentSuperscript),
        Some(VerticalAlignment::Subscript) => stack.push(VerticalAlignmentSubscript),
        Some(VerticalAlignment::Baseline) => stack.push(VerticalAlignmentBaseline),
        _ => {}
    }
    match formatting.text_decoration {
        Some(TextDecoration::Underline) => stack.push(TextDecorationUnderline),
        Some(TextDecoration::None) => stack.push(TextDecorationNone),
        _ => {}
    }
    match formatting.font_weight {
        Some(FontWeight::Bold) => stack.push(FontWeightBold),
        Some(FontWeight::Light) => stack.push(FontWeightLight),
        Some(FontWeight::Normal) => stack.push(FontWeightNormal),
        _ => {}
    }
    match formatting.font_variant {
        Some(FontVariant::SmallCaps) => stack.push(FontVariantSmallCaps),
        Some(FontVariant::Normal) => stack.push(FontVariantNormal),
        _ => {}
    }
    match formatting.font_style {
        Some(FontStyle::Italic) => stack.push(FontStyleItalic),
        Some(FontStyle::Oblique) => stack.push(FontStyleOblique),
        Some(FontStyle::Normal) => stack.push(FontStyleNormal),
        _ => {}
    }
    stack
}

use core::fmt::{self, Write};

thread_local! {
    static ESC_BUF: std::cell::RefCell<String> = std::cell::RefCell::new(String::new());
    static STD_ESC_BUF: std::cell::RefCell<std::string::String> =
        std::cell::RefCell::new(std::string::String::new());
}

fn write_url_in_attr_std(out: &mut std::string::String, url: &Url, is_html: bool) {
    STD_ESC_BUF.with(|tls_buf| {
        let mut tls_buf = tls_buf.borrow_mut();
        tls_buf.clear();
        let _ = write!(tls_buf, "{}", url);
        if is_html {
            let _ = self::html::write_escaped_html_attribute(out, &tls_buf);
        } else {
            let _ = self::rtf::write_escaped_rtf_url_in_attr(out, &tls_buf);
        }
    });
}

/// Write a url; if outside an `href` attribute, modify the output slightly (remove trailing slash
/// if not desired).
fn write_url(
    f: &mut String,
    url: &Url,
    trailing_slash: bool,
    in_attr: bool,
    escape_in_attribute: for<'tls> fn(&mut String, &'tls str) -> fmt::Result,
    escape: for<'tls> fn(&mut String, &'tls str) -> fmt::Result,
) -> fmt::Result {
    ESC_BUF.with(|tls_buf| {
        let mut tls_buf = tls_buf.borrow_mut();
        tls_buf.clear();
        write!(tls_buf, "{}", url)?;
        if in_attr {
            escape_in_attribute(f, &tls_buf)?;
        } else {
            // outside the href, be faithful to the user's intention re any
            // trailing slash or absence thereof.
            // normally, Url will write a trailing slash for "special" https://
            // etc schemes, in line with WHATWG URL.
            if url.has_host() && matches!(url.scheme(), "https" | "http") {
                if !trailing_slash && tls_buf.ends_with('/') {
                    tls_buf.pop();
                }
            }
            escape(f, &tls_buf)?;
        }
        Ok(())
    })
}

fn allow_url_scheme(scheme: &str) -> bool {
    super::links::is_safe_url_scheme(scheme)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::links::{try_link_affixed_opt, try_link_doi_wrapped};
    use csl::Variable;

    #[test]
    fn ingest_ascii_fast_path_matches_slow_path() {
        let fmt = Markup::test_html();
        let bracket_quotes = LocalizedQuotes {
            outer: ("[".into(), "]".into()),
            inner: ("{".into(), "}".into()),
            ..LocalizedQuotes::simple()
        };
        let asymmetric_empty = LocalizedQuotes {
            outer: ("(".into(), "".into()),
            inner: ("".into(), ")".into()),
            ..LocalizedQuotes::simple()
        };
        let dot_and_space_quotes = LocalizedQuotes {
            outer: (".".into(), ".".into()),
            inner: (" END".into(), "Z".into()),
            ..LocalizedQuotes::simple()
        };
        let number_opts = IngestOptions {
            is_number: true,
            ..Default::default()
        };
        let option_sets = [
            IngestOptions::default(),
            IngestOptions {
                not_serious: true,
                ..Default::default()
            },
            number_opts.clone(),
            IngestOptions {
                is_english: true,
                ..Default::default()
            },
            IngestOptions {
                quotes: bracket_quotes,
                ..Default::default()
            },
            IngestOptions {
                quotes: asymmetric_empty,
                ..Default::default()
            },
            IngestOptions {
                quotes: dot_and_space_quotes,
                ..Default::default()
            },
            IngestOptions {
                is_attribute: true,
                ..Default::default()
            },
            IngestOptions {
                strip_periods: true,
                ..Default::default()
            },
            IngestOptions {
                replace_hyphens: true,
                ..Default::default()
            },
            IngestOptions {
                text_case: TextCase::Title,
                is_english: true,
                ..Default::default()
            },
        ];
        let samples = [
            "",
            "Plain ASCII Title",
            "Smith & Jones (2024), Vol 1",
            "foo-bar / baz",
            "   leading space and trailing space  ",
            "[bracketed] {curly} (parens)",
            "'leading apostrophe",
            ": leading colon",
            ".leading period",
            ";leading semicolon",
            "!leading bang",
            "?leading question",
            " .leading dot after space",
            " : leading colon after space",
            "..",
            ". .",
            "p. 12",
            "Title: Subtitle.",
            "Vol. 1: pp. 10-20; What? Really!",
            "https://example.com/a.html?x=1;y=2!",
            "END of sentence",
            "a : b",
            "a ; b",
            "a ! b",
            "a ? b",
            "<i>italic</i>",
            "1\u{02b3}\u{1d49} \u{e9}dition",
        ];
        assert!(is_clean_ascii_for_ingest("p. 12", &IngestOptions::default()));
        assert!(is_clean_ascii_for_ingest(
            "Title: Subtitle.",
            &IngestOptions::default()
        ));
        assert!(is_clean_ascii_for_ingest(
            "https://example.com/a.html?x=1;y=2!",
            &IngestOptions::default()
        ));
        assert!(is_clean_ascii_for_ingest(
            " .leading dot after space",
            &IngestOptions::default()
        ));
        assert!(!is_clean_ascii_for_ingest("a : b", &IngestOptions::default()));
        assert!(is_clean_ascii_for_ingest("a : b", &number_opts));
        for opts in &option_sets {
            for &s in &samples {
                assert_eq!(
                    fmt.ingest(s, opts),
                    ingest_slow(s, opts),
                    "mismatch for {:?} with {:?}",
                    s,
                    opts
                );
            }
        }
    }

    #[test]
    fn blob_renderer_streaming_matches_decorate() {
        let formats = [
            Markup::html(),
            Markup::test_html(),
            Markup::rtf(),
            Markup::plain(),
        ];
        let cmds = [
            FormatCmd::DisplayBlock,
            FormatCmd::DisplayIndent,
            FormatCmd::DisplayLeftMargin,
            FormatCmd::DisplayRightInline,
            FormatCmd::FontStyleItalic,
            FormatCmd::FontStyleOblique,
            FormatCmd::FontStyleNormal,
            FormatCmd::FontWeightBold,
            FormatCmd::FontWeightNormal,
            FormatCmd::FontWeightLight,
            FormatCmd::FontVariantSmallCaps,
            FormatCmd::FontVariantNormal,
            FormatCmd::TextDecorationUnderline,
            FormatCmd::TextDecorationNone,
            FormatCmd::VerticalAlignmentSuperscript,
            FormatCmd::VerticalAlignmentSubscript,
            FormatCmd::VerticalAlignmentBaseline,
        ];
        let mut decors: Vec<Decor> = cmds.iter().copied().map(Decor::Format).collect();
        decors.extend(cmds.iter().copied().map(Decor::Tag));
        for mode in [
            DisplayMode::Block,
            DisplayMode::Indent,
            DisplayMode::LeftMargin,
            DisplayMode::RightInline,
        ] {
            decors.push(Decor::Display(mode));
        }
        decors.push(Decor::Quotes {
            inner: false,
            localized: Box::new(LocalizedQuotes::simple()),
        });
        decors.push(Decor::Quotes {
            inner: true,
            localized: Box::new(LocalizedQuotes::simple()),
        });
        decors.push(Decor::Quotes {
            inner: false,
            localized: Box::new(LocalizedQuotes {
                outer: ("".into(), "\"".into()),
                inner: ("'".into(), "".into()),
                ..LocalizedQuotes::simple()
            }),
        });
        decors.push(Decor::Quotes {
            inner: false,
            localized: Box::new(LocalizedQuotes {
                outer: ("".into(), "".into()),
                inner: ("".into(), "".into()),
                ..LocalizedQuotes::simple()
            }),
        });
        let (url_link, _) =
            try_link_affixed_opt(Variable::URL, "https://example.com/?a=1&b=2", None).unwrap();
        decors.push(Decor::Link(Box::new(url_link)));
        let (doi_link, _) = try_link_doi_wrapped("10.1000/a&b[1]", None).unwrap();
        decors.push(Decor::Link(Box::new(doi_link)));
        decors.push(Decor::Link(Box::new(Link::Url {
            url: Url::parse("javascript:alert(1)").unwrap(),
            trailing_slash: false,
        })));
        decors.push(Decor::NoDecor);
        decors.push(Decor::NoCase);
        decors.push(Decor::TextQuote {
            inner: false,
            localized: Box::new(LocalizedQuotes::simple()),
        });

        let body = "Hello & {world} 2\u{00b2}";
        for fmt in &formats {
            for d in &decors {
                let mut streamed = std::string::String::new();
                let opened = fmt.write_decor_open(d, &mut streamed);
                fmt.escape_into(body, &mut streamed);
                fmt.write_decor_close(d, opened, &mut streamed);

                let expected = fmt.decorate(d, fmt.escape(body));
                assert_eq!(streamed, expected, "fmt={:?} decor={:?}", fmt, d);
            }
        }
    }
}
