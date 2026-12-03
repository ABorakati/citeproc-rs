// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2019 Corporation for Digital Scholarship

use self::InlineElement::*;
use super::links::Link;
use super::micro_html::MicroNode;
use super::{FormatCmd, LocalizedQuotes, OutputFormat};
use crate::utils::JoinMany;
use crate::IngestOptions;
use csl::{
    DisplayMode, FontStyle, FontVariant, FontWeight, Formatting, TextCase, TextDecoration,
    VerticalAlignment,
};
use url::Url;

mod rtf;
use self::rtf::RtfWriter;

mod html;
use self::html::HtmlWriter;

mod plain;
use self::plain::PlainWriter;

mod flip_flop;
pub use self::flip_flop::{flip_flop_parens_inlines, FlipFlopState, ParenFlipFlopper};
mod move_punctuation;
use self::move_punctuation::move_punctuation;

pub use self::move_punctuation::is_punc;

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

/// TODO: serialize and deserialize using an HTML parser?
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
pub enum InlineElement {
    /// This is how we can flip-flop only user-supplied styling.
    /// Inside this is parsed micro html
    Micro(Vec<MicroNode>),

    Formatted(Vec<InlineElement>, Formatting),
    /// Bool is "is_inner"
    Quoted {
        is_inner: bool,
        localized: LocalizedQuotes,
        inlines: Vec<InlineElement>,
    },
    Text(String),
    Linked(Link),
    Div(DisplayMode, Vec<InlineElement>),
    /// A number that citeproc-js keeps as a `CSL.NumericBlob` while it moves punctuation, followed
    /// by the suffixes of the nodes that end in it (the number's own first). It renders no markup.
    /// `move_punctuation::append_suffix` adds the suffixes, and the punctuation pass joins them
    /// without merging and splices the result into its parent
    /// (`move_punctuation::join_numeric_chain`).
    Numeric(Vec<InlineElement>),
}

impl InlineElement {}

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

impl OutputFormat for Markup {
    type Input = String;
    type Build = Vec<InlineElement>;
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

    #[inline]
    fn ingest(&self, input: &str, options: &IngestOptions) -> Self::Build {
        // citeproc-js applies the French-orthography spacing to the strings it appends
        // (`Queue.append`). Affixes are attributes of a node, and numbers are rendered as
        // blobs; neither goes through it.
        let input = if options.is_attribute || options.is_number {
            std::borrow::Cow::Borrowed(input)
        } else {
            super::micro_html::french_orthography(input)
        };
        let mut nodes = match self {
            Markup::Plain(_) => MicroNode::parse_plain(&input, options),
            _ => MicroNode::parse(&input, options),
        };
        options.apply_text_case_micro(&mut nodes);
        if nodes.is_empty() {
            return Vec::new();
        }
        // citeproc-js never trims the spaces a field or a literal starts or ends with: only
        // affixes and delimiters take part in its space merging (`CSL.Output.Queue.adjust`,
        // citeproc_commonjs.js:6022-6250), and each string is escaped on its own
        // (`CSL.Output.Queue.string`, :5457). Content's edge spaces are pinned.
        if options.is_attribute || options.is_number {
            vec![InlineElement::Micro(nodes)]
        } else {
            move_punctuation::pin_content_edges(nodes)
        }
    }

    #[inline]
    fn plain(&self, s: &str) -> Self::Build {
        self.text_node(s.into(), None)
    }

    #[inline]
    fn text_node(&self, text: String, f: Option<Formatting>) -> Vec<InlineElement> {
        if text.is_empty() {
            return vec![];
        }
        let v = vec![Text(text)];
        self.fmt_vec(v, f)
    }

    #[inline]
    fn seq(&self, nodes: impl IntoIterator<Item = Self::Build>) -> Self::Build {
        itertools::concat(nodes.into_iter())
    }

    #[inline]
    fn join_delim(&self, a: Self::Build, delim: &str, b: Self::Build) -> Self::Build {
        [a, b].join_many(&self.plain(delim))
    }

    #[inline]
    fn group(
        &self,
        nodes: Vec<Self::Build>,
        delimiter: &str,
        formatting: Option<Formatting>,
    ) -> Self::Build {
        if nodes.len() == 1 {
            self.fmt_vec(nodes.into_iter().nth(0).unwrap(), formatting)
        } else {
            let delim = self.plain(delimiter);
            let mut joined = Vec::new();
            for (ix, mut node) in nodes.into_iter().enumerate() {
                if ix > 0 {
                    let mut sep = delim.clone();
                    move_punctuation::keep_delimiter_apart(&mut sep, &mut node);
                    joined.extend(sep);
                }
                joined.extend(node);
            }
            self.fmt_vec(joined, formatting)
        }
    }

    #[inline]
    fn with_format(&self, a: Self::Build, f: Option<Formatting>) -> Self::Build {
        self.fmt_vec(a, f)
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
                return vec![InlineElement::Div(d, a)];
            }
        }
        a
    }

    #[inline]
    fn quoted(&self, b: Self::Build, quotes: LocalizedQuotes) -> Self::Build {
        // Default not is_inner; figure out which ones are inner/outer when doing flip-flop later.
        vec![InlineElement::Quoted {
            is_inner: false,
            localized: quotes,
            inlines: b,
        }]
    }

    #[inline]
    fn numeric_blob(&self, b: Self::Build) -> Self::Build {
        if b.is_empty() {
            return b;
        }
        vec![InlineElement::Numeric(b)]
    }

    #[inline]
    fn numeric_group_slot(&self, b: &mut Self::Build) {
        move_punctuation::numeric_group_slot(b);
    }

    #[inline]
    fn append_group_suffix(&self, pre_and_content: &mut Self::Build, suffix: &str, decorated: bool) {
        let suffix = MicroNode::parse(suffix, &IngestOptions::for_affixes());
        move_punctuation::append_suffix_for(pre_and_content, suffix, Some(decorated));
    }

    #[inline]
    fn upward_last_space(
        &self,
        b: &mut Self::Build,
        parent_decorated: bool,
        parent_suffix_first: Option<char>,
    ) {
        move_punctuation::upward_last_space(b, parent_decorated, parent_suffix_first);
    }

    #[inline]
    fn link(&self, link: Link) -> Self::Build {
        vec![InlineElement::Linked(link)]
    }

    #[inline]
    fn is_empty(&self, a: &Self::Build) -> bool {
        a.is_empty()
    }

    #[inline]
    fn output(&self, intermediate: Self::Build, punctuation_in_quote: bool) -> Self::Output {
        let null = FlipFlopState::default();
        self.output_with_state(intermediate, null, Some(punctuation_in_quote))
    }

    #[inline]
    fn output_in_context(
        &self,
        intermediate: Self::Build,
        format_stacked: Formatting,
        punctuation_in_quote: Option<bool>,
    ) -> Self::Output {
        let state = FlipFlopState::from_formatting(format_stacked);
        self.output_with_state(intermediate, state, punctuation_in_quote)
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
        flip_flop_parens_inlines(build);
    }

    #[inline]
    fn append_suffix(&self, pre_and_content: &mut Self::Build, suffix: &str) {
        let suffix = MicroNode::parse(suffix, &IngestOptions::for_affixes());
        use self::move_punctuation::append_suffix;
        append_suffix(pre_and_content, suffix);
    }

    #[inline]
    fn prefixed(&self, prefix: Self::Build, b: Self::Build) -> Self::Build {
        move_punctuation::prepend_prefix(prefix, b)
    }

    #[inline]
    fn ends_with_full_stop(&self, build: &Self::Build) -> bool {
        move_punctuation::ends_with_full_stop(build, true)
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

impl Markup {
    fn fmt_vec(
        &self,
        inlines: Vec<InlineElement>,
        formatting: Option<Formatting>,
    ) -> Vec<InlineElement> {
        if let Some(f) = formatting {
            vec![Formatted(inlines, f)]
        } else {
            inlines
        }
    }

    fn flip_flopped(
        &self,
        intermediate: &<Self as OutputFormat>::Build,
        initial_state: FlipFlopState,
        punctuation_in_quote: Option<bool>,
    ) -> Vec<InlineElement> {
        let mut flipped = initial_state.flip_flop_inlines(intermediate);
        move_punctuation(&mut flipped, punctuation_in_quote);
        upward_trailing_space(&mut flipped, false);
        flipped
    }

    fn write_flipped(&self, flipped: &[InlineElement]) -> <Self as OutputFormat>::Output {
        let mut dest = String::new();
        match *self {
            Markup::Html(options) => {
                HtmlWriter::new(&mut dest, options).write_inlines(flipped, false)
            }
            Markup::Rtf(options) => RtfWriter::new(&mut dest, options).write_inlines(flipped, false),
            Markup::Plain(options) => {
                PlainWriter::new(&mut dest, options).write_inlines(flipped, false)
            }
        }
        dest
    }

    fn output_with_state(
        &self,
        intermediate: <Self as OutputFormat>::Build,
        initial_state: FlipFlopState,
        punctuation_in_quote: Option<bool>,
    ) -> <Self as OutputFormat>::Output {
        let flipped = self.flip_flopped(&intermediate, initial_state, punctuation_in_quote);
        self.write_flipped(&flipped)
    }

    /// Renders a bibliography entry like [`OutputFormat::output`] and also returns its offset
    /// and its trailing spaces.
    ///
    /// The offset is the number of characters in its left margin (the `csl-left-margin`
    /// display), which citeproc-js reports as `maxoffset` once maximised over the entries. It is
    /// counted after punctuation has moved, as citeproc-js does, and is 0 for an entry without a
    /// left margin.
    ///
    /// The trailing spaces are the spaces that end the plain-text rendering of the entry (see
    /// [`TrailingSpaces`]). `upward_trailing_space` has already moved a style's final space out of
    /// the last display div, so this is the space citeproc-js's text output ends the entry with.
    pub fn output_bib_entry(
        &self,
        intermediate: <Self as OutputFormat>::Build,
        punctuation_in_quote: bool,
    ) -> (<Self as OutputFormat>::Output, usize, usize) {
        let flipped = self.flip_flopped(
            &intermediate,
            FlipFlopState::default(),
            Some(punctuation_in_quote),
        );
        let offset = find_left_margin(&flipped).map_or(0, |left| {
            let mut scratch = String::new();
            match *self {
                Markup::Html(options) => {
                    HtmlWriter::new(&mut scratch, options).escaped_text_len(left)
                }
                Markup::Rtf(options) => {
                    RtfWriter::new(&mut scratch, options).escaped_text_len(left)
                }
                Markup::Plain(options) => {
                    PlainWriter::new(&mut scratch, options).escaped_text_len(left)
                }
            }
        });
        let mut tail = TrailingSpaces::default();
        tail.inlines(&flipped, false);
        (self.write_flipped(&flipped), offset, tail.spaces)
    }
}

/// Follows what `PlainWriter` writes, without writing it, and keeps only how many spaces the
/// text ends with. Every method mirrors the `PlainWriter` method of the same name, so the
/// count is what the plain-text output ends with, read from the render tree.
#[derive(Default)]
struct TrailingSpaces {
    /// Spaces after the last character that is not a space.
    spaces: usize,
    /// Whether anything has been written yet (`PlainWriter`'s `dest` is not empty).
    written: bool,
}

impl TrailingSpaces {
    fn text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.written = true;
        let stripped = text.trim_end_matches(' ');
        if stripped.is_empty() {
            self.spaces += text.len();
        } else {
            self.spaces = text.len() - stripped.len();
        }
    }

    fn micros(&mut self, micros: &[MicroNode], trim_start: bool) {
        let mut seen = false;
        for micro in micros {
            self.micro(micro, trim_start && !seen);
            seen = true;
        }
    }

    fn micro(&mut self, micro: &MicroNode, trim_start: bool) {
        match micro {
            MicroNode::Text(text) => self.text(text.trim_start_if(trim_start)),
            MicroNode::Quoted {
                is_inner,
                localized,
                children,
            } => {
                self.text(localized.opening(*is_inner).trim_start_if(trim_start));
                self.micros(children, false);
                self.text(localized.closing(*is_inner));
            }
            MicroNode::Formatted(nodes, _)
            | MicroNode::NoCase(nodes)
            | MicroNode::NoDecor(nodes) => self.micros(nodes, trim_start),
        }
    }

    fn inlines(&mut self, inlines: &[InlineElement], trim_start: bool) {
        let mut seen = false;
        for inline in inlines {
            self.inline(inline, trim_start && !seen);
            seen = true;
        }
    }

    fn inline(&mut self, inline: &InlineElement, trim_start: bool) {
        match inline {
            Text(text) => self.text(text.trim_start_if(trim_start)),
            Micro(micros) => self.micros(micros, trim_start),
            // Renders its children with no markup (see the writers).
            Numeric(inner) => self.inlines(inner, trim_start),
            Formatted(inner, _) => self.inlines(inner, false),
            Div(display, inner) => {
                let stack = tag_stack(Formatting::default(), Some(*display));
                for cmd in &stack {
                    match cmd {
                        FormatCmd::DisplayBlock => self.text("\n"),
                        FormatCmd::DisplayIndent => self.text("\n    "),
                        _ => {}
                    }
                }
                self.inlines(inner, *display == DisplayMode::LeftMargin);
                for cmd in stack.iter().rev() {
                    // citeproc-js: `str + " "`, even when `str` already ends with a space.
                    if *cmd == FormatCmd::DisplayLeftMargin && self.written {
                        self.text(" ");
                    }
                }
            }
            Quoted {
                is_inner,
                localized,
                inlines,
            } => {
                self.text(localized.opening(*is_inner).trim_start_if(trim_start));
                self.inlines(inlines, false);
                self.text(localized.closing(*is_inner));
            }
            // A link writes its URL or id, which does not end with a space.
            Linked(_) => {
                self.written = true;
                self.spaces = 0;
            }
        }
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
    fn write_link(
        &mut self,
        a_href: &str,
        link: &Link,
        href_close: &str,
        a_close: &str,
        options: FormatOptions,
    ) {
        match link {
            Link::Url {
                url,
                trailing_slash,
            } if allow_url_scheme(url.scheme()) => {
                if options.link_anchors {
                    self.write_raw(a_href);
                    self.write_url(url, *trailing_slash, true);
                    self.write_raw(href_close);
                    self.write_url(url, *trailing_slash, false);
                    self.write_raw(a_close);
                } else {
                    self.write_url(url, *trailing_slash, false);
                }
            }
            Link::Url {
                url,
                trailing_slash,
            } => {
                // This catches, e.g. `javascript:alert("hello")`
                warn!(
                    "refusing to render url anchor for scheme {} on url {}",
                    url.scheme(),
                    url
                );
                self.write_url(&url, *trailing_slash, false);
            }
            Link::Id { id, url } if allow_url_scheme(url.scheme()) => {
                if options.link_anchors {
                    self.write_raw(a_href);
                    self.write_url(url, false, true);
                    self.write_raw(href_close);
                    self.write_url(url, false, false);
                    self.write_raw(a_close);
                } else {
                    self.write_escaped(id);
                }
            }
            Link::Id { id, url } => {
                warn!(
                    "refusing to render id anchor for scheme {} on url {}",
                    url.scheme(),
                    url
                );
                self.write_escaped(id);
            }
        }
    }
    fn stack_preorder(&mut self, stack: &[FormatCmd]);
    fn stack_postorder(&mut self, stack: &[FormatCmd]);

    /// Use this to write an InlineElement::Formatted
    fn stack_formats(
        &mut self,
        inlines: &[InlineElement],
        formatting: Formatting,
        display: Option<DisplayMode>,
    ) {
        let stack = tag_stack(formatting, display);
        self.stack_preorder(&stack);
        self.write_inlines(inlines, display == Some(DisplayMode::LeftMargin));
        self.stack_postorder(&stack);
    }

    fn write_micro(&mut self, micro: &MicroNode, trim_start: bool);
    /// Returned boolean = true if it used the peeked element to move some punctuation inside, and
    /// hence should skip it.
    fn write_micros(&mut self, micros: &[MicroNode], trim_start: bool) {
        let mut seen = false;
        for micro in micros {
            self.write_micro(micro, trim_start && !seen);
            seen = true;
        }
    }
    fn write_inline(&mut self, inline: &InlineElement, trim_start: bool);
    fn write_inlines(&mut self, inlines: &[InlineElement], trim_start: bool) {
        let mut seen = false;
        for inline in inlines {
            self.write_inline(inline, trim_start && !seen);
            seen = true;
        }
    }

    /// The length of `text` once escaped for this format, in UTF-16 code units (JavaScript's
    /// `String.length`).
    fn escaped_len(&mut self, text: &str) -> usize {
        self.buf().clear();
        self.write_escaped(text);
        self.buf().encode_utf16().count()
    }
    fn micros_text_len(&mut self, micros: &[MicroNode]) -> usize {
        micros
            .iter()
            .map(|micro| match micro {
                MicroNode::Text(text) => self.escaped_len(text),
                MicroNode::Quoted { children, .. } => self.micros_text_len(children),
                MicroNode::Formatted(nodes, _)
                | MicroNode::NoCase(nodes)
                | MicroNode::NoDecor(nodes) => self.micros_text_len(nodes),
            })
            .sum()
    }
    /// Counts the characters of text under `inlines` the way citeproc-js's
    /// `CSL.Output.Queue.string` counts `offset_characters` for the first field of a
    /// `second-field-align` entry: only the escaped text of each node, so no tags, no
    /// decorations and no quotation marks.
    fn escaped_text_len(&mut self, inlines: &[InlineElement]) -> usize {
        let mut len = 0;
        for inline in inlines {
            len += match inline {
                Text(text) => self.escaped_len(text),
                Micro(micros) => self.micros_text_len(micros),
                Formatted(inner, _)
                | Div(_, inner)
                | Quoted { inlines: inner, .. }
                | Numeric(inner) => self.escaped_text_len(inner),
                Linked(link) => {
                    self.buf().clear();
                    self.write_link("", link, "", "", FormatOptions { link_anchors: false });
                    self.buf().encode_utf16().count()
                }
            };
        }
        len
    }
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

/// The contents of the first `csl-left-margin` display in `inlines`.
fn find_left_margin(inlines: &[InlineElement]) -> Option<&[InlineElement]> {
    inlines.iter().find_map(|inline| match inline {
        Div(DisplayMode::LeftMargin, inner) => Some(inner.as_slice()),
        Div(_, inner) | Formatted(inner, _) | Quoted { inlines: inner, .. } | Numeric(inner) => {
            find_left_margin(inner)
        }
        Micro(_) | Text(_) | Linked(_) => None,
    })
}

/// The visible part of citeproc-js's `upward()` (`CSL.Output.Queue.adjust`,
/// citeproc_commonjs.js:6022-6076) for trailing spaces. In citeproc-js, when a node is the last
/// child of a parent that carries no font, vertical-align or quote decoration (`blobHasDecorations`,
/// :5882; a `@display` is no decoration), exactly one trailing space of the node's suffix moves to
/// the parent's suffix (:6054-6064). The space of a display div's suffix is rendered inside the
/// div, and the parent's suffix after it, so it leaves the div. It climbs one level per
/// call, bottom first, so a space of a div inside a div leaves both. A leaf's suffix and its parent
/// both sit at the same place in the flat output tree, so only a div's end is a visible boundary.
fn upward_trailing_space(inlines: &mut Vec<InlineElement>, parent_decorated: bool) {
    match inlines.last_mut() {
        Some(Div(_, inner)) => upward_trailing_space(inner, false),
        Some(Formatted(inner, _)) => upward_trailing_space(inner, true),
        Some(Quoted { inlines: inner, .. }) => upward_trailing_space(inner, true),
        _ => {}
    }
    if parent_decorated {
        return;
    }
    if let Some(Div(_, inner)) = inlines.last_mut() {
        if pop_trailing_space(inner) {
            inlines.push(Text(" ".into()));
        }
    }
}

/// Removes one trailing space from the last element of `inlines` if it is plain text, and
/// drops the element if that leaves it empty. Text inside a decoration is not touched.
fn pop_trailing_space(inlines: &mut Vec<InlineElement>) -> bool {
    let popped = match inlines.last_mut() {
        Some(Text(text)) => pop_space(text),
        Some(Micro(nodes)) => match nodes.last_mut() {
            Some(MicroNode::Text(text)) => {
                let popped = pop_space(text);
                if popped && text.is_empty() {
                    nodes.pop();
                }
                popped
            }
            _ => false,
        },
        // A node without formatting, as the space pins and moved spaces are
        // (`move_punctuation::pinned_space`): it is a plain suffix in citeproc-js.
        Some(Formatted(inner, f)) if *f == Formatting::default() => pop_trailing_space(inner),
        _ => false,
    };
    if popped {
        let emptied = match inlines.last() {
            Some(Text(text)) => text.is_empty(),
            Some(Micro(nodes)) => nodes.is_empty(),
            Some(Formatted(inner, _)) => inner.is_empty(),
            _ => false,
        };
        if emptied {
            inlines.pop();
        }
    }
    popped
}

fn pop_space(text: &mut String) -> bool {
    if text.ends_with(' ') {
        text.pop();
        true
    } else {
        false
    }
}

trait MaybeTrimStart {
    fn trim_start_if<'a>(&'a self, trim_if: bool) -> &'a Self;
}
impl MaybeTrimStart for str {
    fn trim_start_if<'a>(&'a self, trim_if: bool) -> &'a Self {
        if trim_if {
            self.trim_start()
        } else {
            self
        }
    }
}

use core::fmt::{self, Write};

thread_local! {
    static ESC_BUF: std::cell::RefCell<String> = std::cell::RefCell::new(String::new());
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
