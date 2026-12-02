use super::FormatCmd;
use crate::output::LocalizedQuotes;
use crate::IngestOptions;
use crate::String;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum MicroNode {
    Text(String),

    Formatted(Vec<MicroNode>, FormatCmd),

    Quoted {
        /// Holds false until flip_flop_nodes gives it a meaningful value
        is_inner: bool,
        localized: LocalizedQuotes,
        children: Vec<MicroNode>,
    },

    NoCase(Vec<MicroNode>),

    NoDecor(Vec<MicroNode>),
}

impl MicroNode {
    pub(crate) fn take_text(&mut self) -> Option<String> {
        match self {
            MicroNode::Text(ref mut text) => Some(std::mem::replace(text, String::new())),
            _ => None,
        }
    }
}

/// Returns `true` when `fragment` can bypass `html5ever` completely with 100% identical output.
///
/// HTML5 fragment parsing in `<p>` context leaves text verbatim unless the input contains `<`
/// (tag/comment), `&` (character reference), `\r` (CRLF/CR -> LF normalization), `\0`
/// (NUL replacement/stripping), or a leading UTF-8 BOM (`\u{FEFF}`).
#[inline]
fn is_plain_html5_text(fragment: &str) -> bool {
    !fragment
        .as_bytes()
        .iter()
        .any(|&b| matches!(b, b'<' | b'&' | b'\r' | b'\0'))
        && !fragment.starts_with('\u{FEFF}')
}

/// The French-orthography spacing that citeproc-js applies to every string it appends to its
/// output queue (`CSL.Output.Queue.prototype.append`, citeproc_commonjs.js:5295):
///
/// ```js
/// str = str.replace(/ ([:;?!\u00bb])/g, "\u202f$1").replace(/\u00ab /g, "\u00ab\u202f");
/// ```
///
/// An ASCII space before `:`, `;`, `?`, `!` or `»`, and after `«`, becomes a narrow no-break
/// space (U+202F). It does not depend on the locale, and affixes and delimiters never pass
/// through it (they are not appended, they sit in the token strings).
pub fn french_orthography(s: &str) -> std::borrow::Cow<'_, str> {
    const NARROW_NBSP: char = '\u{202f}';
    let mut chars = s.char_indices().peekable();
    let mut out: Option<std::string::String> = None;
    while let Some((i, c)) = chars.next() {
        let next = chars.peek().map(|&(_, n)| n);
        let replaced = match (c, next) {
            (' ', Some(n @ (':' | ';' | '?' | '!' | '\u{bb}'))) => {
                chars.next();
                Some([NARROW_NBSP, n])
            }
            ('\u{ab}', Some(' ')) => {
                chars.next();
                Some(['\u{ab}', NARROW_NBSP])
            }
            _ => None,
        };
        match (replaced, out.as_mut()) {
            (Some(pair), Some(o)) => o.extend(pair),
            (Some(pair), None) => {
                let mut o = std::string::String::with_capacity(s.len() + 4);
                o.push_str(&s[..i]);
                o.extend(pair);
                out = Some(o);
            }
            (None, Some(o)) => o.push(c),
            (None, None) => {}
        }
    }
    match out {
        Some(o) => std::borrow::Cow::Owned(o),
        None => std::borrow::Cow::Borrowed(s),
    }
}

/// Escape unmatched closing CSL rich-text tags (such as a stray `</i>` with no matching
/// opening `<i>`) so `html5ever` preserves them as literal text (`&lt;/i&gt;`) instead of
/// silently discarding them, matching `citeproc-js` (`util_flipflop.js` / `flipflop_ItalicsSimple`).
fn escape_orphan_csl_closing_tags(fragment: &str) -> std::borrow::Cow<'_, str> {
    if !fragment.contains("</") {
        return std::borrow::Cow::Borrowed(fragment);
    }
    let bytes = fragment.as_bytes();
    let len = bytes.len();
    let mut stack: Vec<&'static str> = Vec::new();
    let mut orphan_positions: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;

    fn canonical_csl_tag(raw: &str) -> Option<&'static str> {
        if raw.eq_ignore_ascii_case("i") {
            Some("i")
        } else if raw.eq_ignore_ascii_case("b") {
            Some("b")
        } else if raw.eq_ignore_ascii_case("sc") {
            Some("sc")
        } else if raw.eq_ignore_ascii_case("sup") {
            Some("sup")
        } else if raw.eq_ignore_ascii_case("sub") {
            Some("sub")
        } else if raw.eq_ignore_ascii_case("span") {
            Some("span")
        } else {
            None
        }
    }

    while i < len {
        if bytes[i] == b'<' {
            if let Some(rel_end) = fragment[i + 1..].find('>') {
                let end = i + 1 + rel_end;
                let inner = fragment[i + 1..end].trim();
                if let Some(rest) = inner.strip_prefix('/') {
                    let name = rest.trim();
                    if let Some(tag) = canonical_csl_tag(name) {
                        if let Some(pos) = stack.iter().rposition(|&t| t == tag) {
                            stack.truncate(pos);
                        } else {
                            orphan_positions.push((i, end));
                        }
                    }
                } else if !inner.ends_with('/') {
                    let name = inner
                        .split(|c: char| c.is_ascii_whitespace() || c == '/')
                        .next()
                        .unwrap_or("");
                    if let Some(tag) = canonical_csl_tag(name) {
                        stack.push(tag);
                    }
                }
                i = end + 1;
                continue;
            }
        }
        i += 1;
    }

    if orphan_positions.is_empty() {
        return std::borrow::Cow::Borrowed(fragment);
    }

    let mut out = std::string::String::with_capacity(fragment.len() + orphan_positions.len() * 6);
    let mut cursor = 0;
    for (start, end) in orphan_positions {
        out.push_str(&fragment[cursor..start]);
        out.push_str("&lt;");
        out.push_str(&fragment[start + 1..end]);
        out.push_str("&gt;");
        cursor = end + 1;
    }
    out.push_str(&fragment[cursor..]);
    std::borrow::Cow::Owned(out)
}

impl MicroNode {
    /// Unicode superscript characters stay as they are: like citeproc-js, the output writers
    /// convert them (see `superscript::citeproc_js_superscript`).
    pub fn parse(fragment: &str, options: &IngestOptions) -> Vec<MicroNode> {
        let to_nodes = |plain: &str| {
            if plain.is_empty() {
                Vec::new()
            } else {
                vec![MicroNode::Text(plain.into())]
            }
        };
        if options.is_attribute {
            let plain = options.plain(fragment);
            to_nodes(&plain)
        } else {
            let result: Vec<MicroNode> = if is_plain_html5_text(fragment) {
                if fragment.is_empty() {
                    Vec::new()
                } else {
                    let plain = options.plain(fragment);
                    to_nodes(&plain)
                }
            } else {
                let sanitized = escape_orphan_csl_closing_tags(fragment);
                let mut tag_parser = TagParser::new(sanitized.as_ref());
                tag_parser.walk(&MicroHtmlReader { options })
            };
            if options.no_parse_quotes {
                result
            } else {
                super::parse_quotes::parse_quotes(result, options)
            }
        }
    }

    /// The same as [`MicroNode::parse`]; kept for the plain-text format's callers.
    pub fn parse_plain(fragment: &str, options: &IngestOptions) -> Vec<MicroNode> {
        Self::parse(fragment, options)
    }
}

pub trait HtmlReader<T> {
    fn constructor(&self, tag: &Tag, children: Vec<T>) -> Vec<T>;
    fn plain(&self, s: &str) -> Option<Vec<T>>;
    fn filter(&self, tag: &mut Tag) {
        if tag.name == "html" || tag.name == "body" {
            // ignore <html> and <body> tags, but still parse their children
            tag.ignore_self();
        } else if tag.name == "i"
            || tag.name == "b"
            || tag.name == "sc"
            || tag.name == "sup"
            || tag.name == "sub"
        {
            // ok
        } else if tag.name == "span" {
            tag.allow_attribute("style");
            tag.allow_attribute("class");
        } else {
            tag.ignore_self();
        }
    }
}

fn is_small_caps_style(style: &str) -> bool {
    let trimmed = style.trim().trim_end_matches(';').trim();
    if let Some((prop, val)) = trimmed.split_once(':') {
        prop.trim().eq_ignore_ascii_case("font-variant")
            && val.trim().eq_ignore_ascii_case("small-caps")
    } else {
        false
    }
}

pub fn micro_html_to_string(fragment: &str, options: &IngestOptions) -> String {
    if is_plain_html5_text(fragment) {
        if fragment.is_empty() {
            return String::new();
        }
        return options.plain(fragment).into_owned();
    }
    let mut parser = TagParser::new(&fragment);
    let reader = PlainHtmlReader {
        options: options.clone(),
    };
    let result: Vec<String> = parser.walk(&reader);
    let mut res: Option<String> = None;
    for r in result {
        res = match res {
            Some(ref mut acc) => {
                acc.push_str(&r);
                continue;
            }
            None => Some(r),
        }
    }
    res.unwrap_or_default()
}

struct PlainHtmlReader {
    options: IngestOptions,
}

impl HtmlReader<String> for PlainHtmlReader {
    fn constructor(&self, tag: &Tag, children: Vec<String>) -> Vec<String> {
        match tag.name {
            "i" | "b" | "sc" | "sup" | "sub" => children,
            "span" => match tag.attrs {
                [("style", style)] if is_small_caps_style(style) => children,
                [("class", "nocase")] | [("class", "nodecor")] => children,
                _ => children,
            },
            _ => return vec![],
        }
    }

    fn plain(&self, s: &str) -> Option<Vec<String>> {
        let plain = self.options.plain(s);
        Some(vec![plain.as_ref().into()])
    }
}

struct MicroHtmlReader<'a> {
    options: &'a IngestOptions,
}

impl HtmlReader<MicroNode> for MicroHtmlReader<'_> {
    fn constructor(&self, tag: &Tag, children: Vec<MicroNode>) -> Vec<MicroNode> {
        let single = match tag.name {
            "i" => MicroNode::Formatted(children, FormatCmd::FontStyleItalic),
            "b" => MicroNode::Formatted(children, FormatCmd::FontWeightBold),
            "sc" => MicroNode::Formatted(children, FormatCmd::FontVariantSmallCaps),
            "sup" => MicroNode::Formatted(children, FormatCmd::VerticalAlignmentSuperscript),
            "sub" => MicroNode::Formatted(children, FormatCmd::VerticalAlignmentSubscript),
            "span" => match tag.attrs {
                [("style", style)] if is_small_caps_style(style) => {
                    MicroNode::Formatted(children, FormatCmd::FontVariantSmallCaps)
                }
                [("class", "nocase")] => MicroNode::NoCase(children),
                [("class", "nodecor")] => MicroNode::NoDecor(children),
                _ => return children,
            },
            _ => return vec![],
        };
        vec![single]
    }

    fn plain<'input>(&self, s: &'input str) -> Option<Vec<MicroNode>> {
        let plain = self.options.plain(s);
        if plain.is_empty() {
            Some(Vec::new())
        } else {
            Some(vec![MicroNode::Text(plain.into_owned())])
        }
    }
}

#[test]
fn test_sanitize() {
    let fragment =
        r#"<span class="nocase"><i class="whatever">Italic</i></span> <img src="5" /> <b>Bold</b>"#;
    let result = MicroNode::parse(fragment, &Default::default());
    use FormatCmd::*;
    use MicroNode::*;
    assert_eq!(
        result,
        &[
            NoCase(vec![Formatted(
                vec![Text("Italic".into())],
                FontStyleItalic
            ),]),
            Text(" ".into()),
            Text(" ".into()),
            Formatted(vec![Text("Bold".into())], FontWeightBold)
        ]
    );
}

#[test]
fn test_decorated_affix_tags() {
    let external = IngestOptions {
        is_external: true,
        ..Default::default()
    };
    let parsed = MicroNode::parse("<sc>See</sc> <i>also</i> <b>note</b> <sup>1</sup><sub>a</sub>", &external);
    use FormatCmd::*;
    use MicroNode::*;
    assert_eq!(
        parsed,
        &[
            Formatted(vec![Text("See".into())], FontVariantSmallCaps),
            Text(" ".into()),
            Formatted(vec![Text("also".into())], FontStyleItalic),
            Text(" ".into()),
            Formatted(vec![Text("note".into())], FontWeightBold),
            Text(" ".into()),
            Formatted(vec![Text("1".into())], VerticalAlignmentSuperscript),
            Formatted(vec![Text("a".into())], VerticalAlignmentSubscript),
        ]
    );
}

#[cfg(test)]
mod fast_path_equivalence_tests {
    use super::*;

    fn parse_via_tag_parser(fragment: &str, options: &IngestOptions) -> Vec<MicroNode> {
        let mut tag_parser = TagParser::new(fragment);
        let result: Vec<MicroNode> = tag_parser.walk(&MicroHtmlReader { options });
        if options.no_parse_quotes {
            result
        } else {
            super::super::parse_quotes::parse_quotes(result, options)
        }
    }

    fn to_string_via_tag_parser(fragment: &str, options: &IngestOptions) -> String {
        let mut parser = TagParser::new(fragment);
        let reader = PlainHtmlReader {
            options: options.clone(),
        };
        let result: Vec<String> = parser.walk(&reader);
        let mut res: Option<String> = None;
        for r in result {
            res = match res {
                Some(ref mut acc) => {
                    acc.push_str(&r);
                    continue;
                }
                None => Some(r),
            }
        }
        res.unwrap_or_default()
    }

    #[test]
    fn fast_path_matches_tag_parser_bit_for_bit() {
        let samples = [
            "",
            " ",
            "   ",
            "\n",
            "\t",
            "Plain ASCII title",
            "St. Louis, Mo.",
            "...",
            "1999-2000",
            "O'Connor's \"Quote\" and 'single' quotes",
            "Don't stop rock 'n' roll",
            "“Outer ‘inner’ quotes”",
            "1ʳᵉ édition H₂O normalʳᵉ₉",
            "Greater > sign without less-than",
            "Café naïve résumé 日本語",
            "Line1\r\nLine2\rLine3",
            "Null\0byte",
            "\u{FEFF}Leading BOM",
            "Smith &amp; Jones",
            "A &lt; B &gt; C &#x2014; D",
            "<i>Italic</i> and <sc>Small Caps</sc>",
            r#"<span class="nocase">DNA</span> and <span style="font-variant:small-caps;">Sc</span>"#,
            r#"<i>"Quoted"</i> 'apostrophe' &amp; <sup>1</sup><sub>a</sub>"#,
        ];

        let option_sets = [
            IngestOptions::default(),
            IngestOptions {
                strip_periods: true,
                ..Default::default()
            },
            IngestOptions {
                replace_hyphens: true,
                ..Default::default()
            },
            IngestOptions {
                strip_periods: true,
                replace_hyphens: true,
                ..Default::default()
            },
            IngestOptions {
                no_parse_quotes: true,
                ..Default::default()
            },
            IngestOptions {
                is_external: true,
                ..Default::default()
            },
            IngestOptions {
                text_case: csl::TextCase::Title,
                is_english: true,
                ..Default::default()
            },
        ];

        for opts in &option_sets {
            for sample in &samples {
                assert_eq!(
                    MicroNode::parse(sample, opts),
                    parse_via_tag_parser(sample, opts),
                    "MicroNode::parse mismatch for sample={:?}, opts={:?}",
                    sample,
                    opts
                );
                assert_eq!(
                    micro_html_to_string(sample, opts),
                    to_string_via_tag_parser(sample, opts),
                    "micro_html_to_string mismatch for sample={:?}, opts={:?}",
                    sample,
                    opts
                );
            }
        }

        // Verify the predicate routes plain strings to the fast path and HTML/entities to TagParser.
        assert!(is_plain_html5_text("Plain title with 'quotes' and \"double\""));
        assert!(!is_plain_html5_text("Smith &amp; Jones"));
        assert!(!is_plain_html5_text("<i>Italic</i>"));
        assert!(!is_plain_html5_text("<sc>Small</sc>"));
        assert!(!is_plain_html5_text(r#"<span class="nocase">DNA</span>"#));
        assert!(!is_plain_html5_text("a\r\nb"));
        assert!(!is_plain_html5_text("a\0b"));
        assert!(!is_plain_html5_text("\u{FEFF}bom"));
    }
}

// The following is based on the MIT-licensed html_sanitizer crate,
// and adjusted to work on *inline* HTML, not entire documents.
//
// https://github.com/Trangar/html_sanitizer/blob/master/src/lib.rs

use html5ever::driver::ParseOpts;
use html5ever::interface::QualName;
use html5ever::tendril::TendrilSink;
use html5ever::tree_builder::TreeBuilderOpts;
use html5ever::{local_name, parse_fragment, Namespace};
use markup5ever_rcdom::{Handle, NodeData, RcDom};

struct TagParser {
    dom: RcDom,
}

use stringreader::StringReader;

impl<'input> TagParser {
    fn new(input: &'input str) -> Self {
        let opts = ParseOpts {
            tree_builder: TreeBuilderOpts {
                drop_doctype: true,
                scripting_enabled: false,
                ..Default::default()
            },
            ..Default::default()
        };
        let html_p = QualName::new(
            None,
            Namespace::from("http://www.w3.org/1999/xhtml"),
            local_name!("p"),
        );
        let mut reader = StringReader::new(input);
        let dom = parse_fragment(RcDom::default(), opts, html_p, vec![])
            .from_utf8()
            .read_from(&mut reader)
            .unwrap();
        // println!("Errors: {:?}", dom.errors);

        TagParser { dom }
    }

    fn internal_walk_micro<T, R>(handle: &Handle, callbacks: &R) -> Vec<T>
    where
        R: HtmlReader<T>,
    {
        let mut output = Vec::new();

        if let NodeData::Element { name, attrs, .. } = &handle.data {
            let name = &name.local;
            let attrs = attrs.borrow();
            let mut attributes = Vec::<(&str, &str)>::new();
            for attr in attrs.iter() {
                attributes.push((&attr.name.local, &attr.value));
            }
            let mut tag = Tag::from_name_and_attrs(name, &attributes);
            callbacks.filter(&mut tag);

            if tag.ignore_self && tag.ignore_contents {
                return output;
            }
            // if let Some(rewrite) = tag.rewrite {
            //     return rewrite;
            // }

            let attrs: Vec<(&str, &str)> = tag
                .attrs
                .iter()
                .filter(|a| tag.allowed_attributes.iter().any(|b| b == &a.0))
                .cloned()
                .collect();

            if !tag.ignore_self && !tag.ignore_contents {
                let proposed = Tag::from_name_and_attrs(tag.name, &attrs);
                let mut children = Vec::new();
                for child in handle.children.borrow().iter() {
                    children.extend(TagParser::internal_walk_micro(child, callbacks));
                }
                output.extend(callbacks.constructor(&proposed, children));
            } else if tag.ignore_self {
                for child in handle.children.borrow().iter() {
                    output.extend(TagParser::internal_walk_micro(child, callbacks));
                }
            } else if tag.ignore_contents {
                let proposed = Tag::from_name_and_attrs(tag.name, &attrs);
                output.extend(callbacks.constructor(&proposed, vec![]));
            }
        } else {
            match &handle.data {
                NodeData::Document => {}
                NodeData::Doctype { .. } => {}
                NodeData::Text { contents } => {
                    let cont = &contents.borrow();
                    if let Some(s) = callbacks.plain(cont) {
                        output.extend(s.into_iter())
                    }
                }
                NodeData::Comment { .. } => {}
                NodeData::Element { .. } => unreachable!(),
                NodeData::ProcessingInstruction { .. } => debug!(
                    // "Unknown enum tag: NodeData::ProcessingInstruction {{ {:?} {:?} }}",
                    // target, contents
                    "Unknown enum tag: NodeData::ProcessingInstruction",
                ),
            }
            for child in handle.children.borrow().iter() {
                output.extend(TagParser::internal_walk_micro(child, callbacks));
            }
        }
        output
    }

    /// Recursively walk through all the HTML nodes, calling `callback` for each tag.
    fn walk<T, R>(&mut self, callbacks: &R) -> Vec<T>
    where
        R: HtmlReader<T>,
    {
        TagParser::internal_walk_micro(&self.dom.document, callbacks)
    }
}

/// Represents a single HTML node. You can read the `name` and `attrs` properties to figure out what tag you're sanitizing.
///
/// By default all html nodes will be printed, but attributes will be stripped from a tag unless they are added with `allow_attribute` and `allow_attributes`.
pub struct Tag<'a> {
    /// The name of the HTML tag, e.g. 'div', 'img', etc.
    pub name: &'a str,

    /// The attributes of the HTML tag, e.g. ('style', 'width: 100%').
    pub attrs: &'a [(&'a str, &'a str)],

    allowed_attributes: Vec<&'static str>,
    ignore_self: bool,
    ignore_contents: bool,
}

impl<'a> Tag<'a> {
    fn from_name_and_attrs(name: &'a str, attrs: &'a [(&'a str, &'a str)]) -> Tag<'a> {
        Tag {
            name,
            attrs,
            // rewrite: None,
            allowed_attributes: Vec::new(),
            ignore_self: false,
            ignore_contents: false,
        }
    }

    /// Allow the given attribute. This attribute does not have to exist in the `attrs` tag.
    ///
    /// When this HTML node gets printed, this attribute will also get printed.
    pub fn allow_attribute(&mut self, attr: &'static str) {
        self.allowed_attributes.push(attr);
    }

    /// Allow the given attributes. These attributes do not have to exist in the `attrs` tag.
    ///
    /// When this HTML node gets printed, these attributes will also get printed.
    pub fn allow_attributes(&mut self, attrs: &[&'static str]) {
        self.allowed_attributes.reserve(attrs.len());
        for attr in attrs {
            self.allowed_attributes.push(attr);
        }
    }

    /// Ignore this tag. This means that the HTML Node will not be printed in the output. In addition, all the child nodes and text content will also not be printed.
    pub fn ignore_self_and_contents(&mut self) {
        self.ignore_self = true;
        self.ignore_contents = true;
    }

    /// Ignore this tag. This means that the HTML Node will not be printed in the output. All child nodes and text content will be printed.
    pub fn ignore_self(&mut self) {
        self.ignore_self = true;
    }
}

/// Expected values come from running the `Queue.append` replace of citeproc-js 1.4.63
/// (citeproc_commonjs.js:5295) on each input.
#[test]
fn test_french_orthography_matches_citeproc_js() {
    for (input, expected) in [
        ("a : b", "a\u{202f}: b"),
        ("a; b", "a; b"),
        ("a ; b ? c ! d", "a\u{202f}; b\u{202f}? c\u{202f}! d"),
        ("\u{ab} x \u{bb}", "\u{ab}\u{202f}x\u{202f}\u{bb}"),
        ("\u{ab}  x  \u{bb}", "\u{ab}\u{202f} x \u{202f}\u{bb}"),
        ("\u{ab} :", "\u{ab}\u{202f}:"),
        ("\u{ab}  :", "\u{ab}\u{202f}\u{202f}:"),
        ("  \u{bb}", " \u{202f}\u{bb}"),
        ("x \u{bb}y", "x\u{202f}\u{bb}y"),
        // Only the ASCII space is replaced.
        ("\u{ab}\u{a0}x\u{a0}\u{bb}", "\u{ab}\u{a0}x\u{a0}\u{bb}"),
        ("a\u{202f}: b", "a\u{202f}: b"),
        (" :", "\u{202f}:"),
        (": ", ": "),
        ("\u{ab} ", "\u{ab}\u{202f}"),
        (" \u{bb}", "\u{202f}\u{bb}"),
        ("\u{ab} \u{bb}", "\u{ab}\u{202f}\u{bb}"),
        ("a  ; b", "a \u{202f}; b"),
        ("plain text", "plain text"),
        ("a :: b", "a\u{202f}:: b"),
        (
            "\u{ab} \u{ab} x \u{bb} \u{bb}",
            "\u{ab}\u{202f}\u{ab}\u{202f}x\u{202f}\u{bb}\u{202f}\u{bb}",
        ),
        ("\u{c9}ditions : Gallimard", "\u{c9}ditions\u{202f}: Gallimard"),
        (" ! ", "\u{202f}! "),
        ("a ;", "a\u{202f};"),
    ] {
        assert_eq!(french_orthography(input), expected, "input {:?}", input);
    }
}
