use super::FormatCmd;
use crate::output::LocalizedQuotes;
use crate::IngestOptions;
use crate::String;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum MicroNode {
    Text(String),

    Formatted(Vec<MicroNode>, FormatCmd),

    Quoted {
        /// The form the quotes take when no other quote surrounds them: `outer` of
        /// `_nestingData` after `_setOuterQuoteForm` (JS:21306-21315, 21714-21728). The
        /// flip-flop pass turns it into the form the quotes really get.
        is_inner: bool,
        localized: LocalizedQuotes,
        children: Vec<MicroNode>,
    },

    NoCase(Vec<MicroNode>),

    NoDecor(Vec<MicroNode>),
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
#[inline]
fn needs_french_orthography(bytes: &[u8]) -> bool {
    let len = bytes.len();
    if len < 2 {
        return false;
    }
    let mut i = 0;
    while i + 1 < len {
        let b = bytes[i];
        if b == b' ' {
            let next = bytes[i + 1];
            if matches!(next, b':' | b';' | b'?' | b'!')
                || (next == 0xC2 && i + 2 < len && bytes[i + 2] == 0xBB)
            {
                return true;
            }
        } else if b == 0xC2 && i + 2 < len && bytes[i + 1] == 0xAB && bytes[i + 2] == b' ' {
            return true;
        }
        i += 1;
    }
    false
}

pub fn french_orthography(s: &str) -> std::borrow::Cow<'_, str> {
    if !needs_french_orthography(s.as_bytes()) {
        return std::borrow::Cow::Borrowed(s);
    }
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

impl MicroNode {
    /// A field string as citeproc-js's `Queue.append` hands it to `FlipFlopper.processTags`
    /// (JS:5300-5304, 21628-21732): the markup tags and quote marks it knows are paired, every
    /// other character is text. Unicode superscript characters stay as they are: like
    /// citeproc-js, the output writers convert them (see `superscript::citeproc_js_superscript`).
    ///
    /// The text-case, strip-periods and hyphen options apply to the text.
    pub fn parse(fragment: &str, options: &IngestOptions) -> Vec<MicroNode> {
        if options.is_attribute {
            return Self::text(fragment, options);
        }
        let spaced = super::flip_flopper::space_before_apostrophes(fragment, options.not_serious);
        Self::tagged(&spaced, options).0
    }

    fn text(s: &str, options: &IngestOptions) -> Vec<MicroNode> {
        let plain = options.plain(s);
        if plain.is_empty() {
            Vec::new()
        } else {
            vec![MicroNode::Text(plain.into_owned().into())]
        }
    }

    /// The nodes of a string after the string steps of `Queue.append`, and whether it held a tag
    /// or quote mark (`processTags` then replaces the string of the leaf by children).
    pub(crate) fn tagged(s: &str, options: &IngestOptions) -> (Vec<MicroNode>, bool) {
        match super::flip_flopper::process_tags(s, &options.quotes) {
            None => (Self::text(s, options), false),
            Some(mut nodes) => {
                if options.replace_hyphens || options.strip_periods {
                    fn plain_text(nodes: &mut Vec<MicroNode>, options: &IngestOptions) {
                        for node in nodes.iter_mut() {
                            match node {
                                MicroNode::Text(t) => {
                                    let plain = options.plain(t).into_owned();
                                    *t = plain.into();
                                }
                                MicroNode::Formatted(children, _)
                                | MicroNode::Quoted { children, .. }
                                | MicroNode::NoCase(children)
                                | MicroNode::NoDecor(children) => plain_text(children, options),
                            }
                        }
                    }
                    plain_text(&mut nodes, options);
                }
                (nodes, true)
            }
        }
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

#[cfg(test)]
mod plain_text_tests {
    use super::*;

    #[test]
    fn micro_html_to_string_drops_tags() {
        let options = IngestOptions::default();
        assert_eq!(
            micro_html_to_string(r#"<i>Italic</i> and <span class="nocase">DNA</span> <sc>Sc</sc>"#, &options),
            "Italic and DNA Sc"
        );
        assert_eq!(micro_html_to_string("Plain 'text'", &options), "Plain 'text'");
        assert_eq!(micro_html_to_string("Smith &amp; Jones", &options), "Smith & Jones");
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
        ("", ""),
        (" ", " "),
        ("\u{ab}", "\u{ab}"),
        ("\u{bb}", "\u{bb}"),
        ("\u{a0}:", "\u{a0}:"),
        ("a: b", "a: b"),
    ] {
        assert_eq!(french_orthography(input), expected, "input {:?}", input);
    }
}
