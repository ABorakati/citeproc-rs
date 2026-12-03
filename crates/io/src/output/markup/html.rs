// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2019 Corporation for Digital Scholarship

use super::{FormatOptions, InlineElement, MarkupWriter, MaybeTrimStart};
use crate::output::micro_html::MicroNode;
use crate::output::superscript::citeproc_js_superscript;
use crate::output::FormatCmd;
use crate::String;
use core::fmt::{self, Write};
use url::Url;

#[derive(Debug)]
pub struct HtmlWriter<'a> {
    dest: &'a mut String,
    options: FormatOptions,
    /// Set when a leading space was trimmed from the first text of a first-position display div.
    trimmed_leading_space: bool,
}

impl<'a> HtmlWriter<'a> {
    pub fn new(dest: &'a mut String, options: FormatOptions) -> Self {
        HtmlWriter {
            dest,
            options,
            trimmed_leading_space: false,
        }
    }
}

/// The whitespace citeproc-js's HTML format writes around each display div
/// (`CSL.Output.Formats.html["@display/*"]`), as (before the open tag, after the close tag).
fn display_whitespace(cmd: FormatCmd) -> (&'static str, &'static str) {
    match cmd {
        FormatCmd::DisplayBlock => ("\n\n    ", "\n"),
        FormatCmd::DisplayLeftMargin => ("\n    ", ""),
        FormatCmd::DisplayRightInline | FormatCmd::DisplayIndent => ("", "\n  "),
        _ => ("", ""),
    }
}

impl<'a> HtmlWriter<'a> {
    /// Trims leading whitespace from `text` if `trim` is set, remembering that it did.
    fn trim_leading<'t>(&mut self, text: &'t str, trim: bool) -> &'t str {
        let trimmed = text.trim_start_if(trim);
        if trimmed.len() < text.len() {
            self.trimmed_leading_space = true;
        }
        trimmed
    }
}

impl<'a> MarkupWriter for HtmlWriter<'a> {
    fn buf(&mut self) -> &mut String {
        self.dest
    }
    fn write_escaped(&mut self, text: &str) {
        write!(self.dest, "{}", escape_html(text)).unwrap();
    }
    fn stack_preorder(&mut self, stack: &[FormatCmd]) {
        for cmd in stack.iter() {
            self.dest.push_str(display_whitespace(*cmd).0);
            let tag = cmd.html_tag(&self.options);
            self.dest.push_str("<");
            self.dest.push_str(tag.0);
            self.dest.push_str(tag.1);
            self.dest.push_str(">");
        }
    }

    fn stack_postorder(&mut self, stack: &[FormatCmd]) {
        for cmd in stack.iter().rev() {
            let tag = cmd.html_tag(&self.options);
            self.dest.push_str("</");
            self.dest.push_str(tag.0);
            self.dest.push_str(">");
            self.dest.push_str(display_whitespace(*cmd).1);
        }
    }

    fn write_micro(&mut self, micro: &MicroNode, trim_start: bool) {
        use MicroNode::*;
        match micro {
            Text(text) => {
                let text = self.trim_leading(text, trim_start);
                self.write_escaped(text);
            }
            Quoted {
                is_inner,
                localized,
                children,
            } => {
                let opening = self.trim_leading(localized.opening(*is_inner), trim_start);
                self.write_escaped(opening);
                self.write_micros(children, false);
                self.write_escaped(localized.closing(*is_inner));
            }
            Formatted(nodes, cmd) => {
                self.stack_preorder(&[*cmd][..]);
                self.write_micros(nodes, trim_start);
                self.stack_postorder(&[*cmd][..]);
            }
            NoCase(inners) => {
                self.write_micros(inners, trim_start);
            }
            NoDecor(inners) => {
                self.write_micros(inners, trim_start);
            }
        }
    }

    fn write_inline(&mut self, inline: &InlineElement, trim_start: bool) {
        use super::InlineElement::*;
        match inline {
            Text(text) => {
                let text = self.trim_leading(text, trim_start);
                self.write_escaped(text);
            }
            Div(display, inlines) => {
                // Match citeproc-js `upward()` (`CSL.Output.Queue.adjust`,
                // citeproc_commonjs.js:6042-6052): a space at the start of the first-position
                // child of a node that has no prefix and no decoration moves into that
                // node's prefix, and so up the chain of first-position blobs. `@display` is
                // not in `blobHasDecorations`' list, so a display div does not stop it.
                // A div that is first in the entry therefore loses its leading space to the
                // entry's prefix, written before the div. A div in any later position is not
                // `blobs[0]` of its parent, so its leading space stays inside it, for
                // `csl-left-margin` as for `csl-block` and `csl-indent`.
                let first_position = self.dest.is_empty();
                let cmd = match *display {
                    csl::DisplayMode::Block => FormatCmd::DisplayBlock,
                    csl::DisplayMode::Indent => FormatCmd::DisplayIndent,
                    csl::DisplayMode::LeftMargin => FormatCmd::DisplayLeftMargin,
                    csl::DisplayMode::RightInline => FormatCmd::DisplayRightInline,
                };
                self.stack_preorder(&[cmd]);
                let outer_trimmed = std::mem::replace(&mut self.trimmed_leading_space, false);
                self.write_inlines(inlines, first_position);
                let migrated = std::mem::replace(&mut self.trimmed_leading_space, outer_trimmed);
                self.stack_postorder(&[cmd]);
                if migrated {
                    self.dest.insert(0, ' ');
                }
            }
            Micro(micros) => {
                self.write_micros(micros, trim_start);
            }
            Numeric(inlines) => {
                self.write_inlines(inlines, trim_start);
            }
            Formatted(inlines, formatting) => {
                self.stack_formats(inlines, *formatting, None);
            }
            Quoted {
                is_inner,
                localized,
                inlines,
            } => {
                // TODO: move punctuation
                let opening = self.trim_leading(localized.opening(*is_inner), trim_start);
                self.write_escaped(opening);
                self.write_inlines(inlines, false);
                self.write_escaped(localized.closing(*is_inner));
            }
            Linked(link) => {
                self.write_link(r#"<a href=""#, link, r#"">"#, "</a>", self.options)
            }
        }
    }

    fn write_url(&mut self, url: &Url, trailing_slash: bool, in_attr: bool) {
        super::write_url(
            self.dest,
            url,
            trailing_slash,
            in_attr,
            |b, s| write!(b, "{}", escape_html_attribute(s)),
            |b, s| write!(b, "{}", escape_html(s)),
        )
        .unwrap()
    }
}

impl FormatCmd {
    fn html_tag(self, _options: &FormatOptions) -> (&'static str, &'static str) {
        match self {
            FormatCmd::DisplayBlock => ("div", r#" class="csl-block""#),
            FormatCmd::DisplayIndent => ("div", r#" class="csl-indent""#),
            FormatCmd::DisplayLeftMargin => ("div", r#" class="csl-left-margin""#),
            FormatCmd::DisplayRightInline => ("div", r#" class="csl-right-inline""#),

            FormatCmd::FontStyleItalic => ("i", ""),
            FormatCmd::FontStyleOblique => ("span", r#" style="font-style:oblique;""#),
            FormatCmd::FontStyleNormal => ("span", r#" style="font-style:normal;""#),

            FormatCmd::FontWeightBold => ("b", ""),
            FormatCmd::FontWeightNormal => ("span", r#" style="font-weight:normal;""#),
            FormatCmd::FontWeightLight => ("span", r#" style="font-weight:lighter;""#),

            FormatCmd::FontVariantSmallCaps => ("span", r#" style="font-variant:small-caps;""#),
            FormatCmd::FontVariantNormal => ("span", r#" style="font-variant:normal;""#),

            FormatCmd::TextDecorationUnderline => {
                ("span", r#" style="text-decoration:underline;""#)
            }
            FormatCmd::TextDecorationNone => ("span", r#" style="text-decoration:none;""#),

            FormatCmd::VerticalAlignmentSuperscript => ("sup", ""),
            FormatCmd::VerticalAlignmentSubscript => ("sub", ""),
            FormatCmd::VerticalAlignmentBaseline => {
                ("span", r#" style="baseline""#)
            }
        }
    }
}

use nom::{bytes::complete as nbc, IResult, Parser};

enum Encodable<'a> {
    Chunk(&'a str),
    Esc(&'static str),
}

/// Try to gobble up as many non-escaping characters as possible.
fn scan_encodable_attr<'a>(remain: &'a str) -> IResult<&'a str, Encodable<'a>> {
    nbc::take_till1(|x| matches!(x, '<' | '>' | '&' | '"' | '\''))
        .map(Encodable::Chunk)
        .or(nbc::tag("<").map(|_| Encodable::Esc("&lt;")))
        .or(nbc::tag(">").map(|_| Encodable::Esc("&gt;")))
        .or(nbc::tag("&").map(|_| Encodable::Esc("&amp;")))
        .or(nbc::tag("\"").map(|_| Encodable::Esc("&quot;")))
        .or(nbc::tag("'").map(|_| Encodable::Esc("&#x27;")))
        .parse(remain)
}

struct HtmlEscaper<'a> {
    text: &'a str,
}

/// JavaScript's `\s` (ECMAScript WhiteSpace and LineTerminator).
fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}'
    )
}

/// Escapes text exactly as citeproc-js's HTML `text_escape` does: `&`, `<` and `>` become
/// the numeric entities `&#38;`, `&#60;` and `&#62;`, quote marks stay as they are, and each
/// pair of whitespace characters (`/\s\s/g`, left to right) becomes a no-break space and a space,
/// and each Unicode superscript character in citeproc-js's table becomes its own `<sup>` element.
impl fmt::Display for HtmlEscaper<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut chars = self.text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '&' => f.write_str("&#38;")?,
                '<' => f.write_str("&#60;")?,
                '>' => f.write_str("&#62;")?,
                c if is_js_space(c) && chars.peek().copied().map_or(false, is_js_space) => {
                    chars.next();
                    f.write_str("\u{A0} ")?;
                }
                c => match citeproc_js_superscript(c) {
                    Some(sup) => write!(f, "<sup>{}</sup>", sup)?,
                    None => f.write_char(c)?,
                },
            }
        }
        Ok(())
    }
}

struct HtmlAttrEscaper<'a> {
    attr_inner: &'a str,
}

impl fmt::Display for HtmlAttrEscaper<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut remain = self.attr_inner;
        while let Ok((rest, chunk)) = scan_encodable_attr(remain) {
            remain = rest;
            match chunk {
                Encodable::Chunk(s) => f.write_str(s)?,
                Encodable::Esc(s) => f.write_str(s)?,
            }
        }
        Ok(())
    }
}

fn escape_html_attribute(attr_inner: &str) -> HtmlAttrEscaper<'_> {
    HtmlAttrEscaper { attr_inner }
}

fn escape_html(text: &str) -> HtmlEscaper<'_> {
    HtmlEscaper { text }
}

#[cfg(test)]
mod tests {
    use crate::output::links::{is_safe_url_scheme, try_link_affixed_opt};
    use crate::output::markup::Markup;
    use crate::output::OutputFormat;
    use csl::{Affixes, Variable};

    #[test]
    fn test_no_double_encoded_angle_braces() {
        let fmt = Markup::test_html();
        let built = fmt.affixed(
            fmt.plain("http://zotero.org/support/quick_start_guide"),
            Some(&Affixes {
                prefix: "[En ligne]. <".into(),
                suffix: ">. ".into(),
            }),
        );
        assert_eq!(
            fmt.output(built, false),
            "[En ligne]. &#60;http://zotero.org/support/quick_start_guide&#62;. "
        );

        // Pre-encoded entities in micro-HTML text are decoded by html5ever and
        // encoded once on HTML output (never `&#38;#60;`), as citeproc-js's numeric entities.
        let ingested = fmt.ingest("&lt;tag&gt; &amp; &#60;ok&#62;", &Default::default());
        assert_eq!(
            fmt.output(ingested, false),
            "&#60;tag&#62; &#38; &#60;ok&#62;"
        );
    }

    #[test]
    fn test_text_escape_matches_citeproc_js() {
        let fmt = Markup::test_html();
        // citeproc-js text_escape: numeric entities for & < >, quotes untouched,
        // each pair of whitespace characters becomes a no-break space and a space.
        assert_eq!(
            fmt.output(fmt.plain("Smith & Jones <x> \"q\" O'Brien"), false),
            "Smith &#38; Jones &#60;x&#62; \"q\" O'Brien"
        );
        assert_eq!(fmt.output(fmt.plain("a  b   c"), false), "a\u{A0} b\u{A0}  c");
        // Superscript characters become one <sup> each (fields and terms alike); subscripts stay.
        let ingested = fmt.ingest("1ʳᵉ édition H₂O x²³ ᶜ", &Default::default());
        assert_eq!(
            fmt.output(ingested, false),
            "1<sup>r</sup><sup>e</sup> édition H₂O x<sup>2</sup><sup>3</sup> ᶜ"
        );
        assert_eq!(fmt.output(fmt.plain("1ᵉʳ"), false), "1<sup>e</sup><sup>r</sup>");
    }

    #[test]
    fn test_safe_url_schemes_only() {
        assert!(is_safe_url_scheme("http"));
        assert!(is_safe_url_scheme("https"));
        assert!(is_safe_url_scheme("ftp"));
        assert!(is_safe_url_scheme("mailto"));
        assert!(!is_safe_url_scheme("javascript"));
        assert!(!is_safe_url_scheme("data"));
        assert!(!is_safe_url_scheme("vbscript"));
        assert!(!is_safe_url_scheme("gopher"));
        assert!(!is_safe_url_scheme("tel"));

        // Malicious DOI with javascript: scheme must be rejected
        assert!(try_link_affixed_opt(Variable::DOI, "javascript:alert(1)", None).is_none());

        // Safe URL gets wrapped in <a>, unsafe scheme renders as plain text
        let fmt = Markup::html();
        let (safe_link, _) =
            try_link_affixed_opt(Variable::URL, "https://example.com", None).unwrap();
        assert_eq!(
            fmt.output(fmt.link(safe_link), false),
            r#"<a href="https://example.com/">https://example.com</a>"#
        );

        let (unsafe_link, _) =
            try_link_affixed_opt(Variable::URL, "gopher://example.com", None).unwrap();
        assert_eq!(
            fmt.output(fmt.link(unsafe_link), false),
            "gopher://example.com"
        );
    }

    #[test]
    fn test_display_div_moves_trailing_space_out_of_the_div() {
        use csl::DisplayMode;
        let fmt = Markup::test_html();

        let block = fmt.with_display(fmt.plain("DOI 10.1000/zinc.0025. "), Some(DisplayMode::Block), true);
        assert_eq!(
            fmt.output(block, false),
            "\n\n    <div class=\"csl-block\">DOI 10.1000/zinc.0025.</div>\n "
        );

        let indent = fmt.with_display(fmt.plain("Note text. "), Some(DisplayMode::Indent), true);
        assert_eq!(
            fmt.output(indent, false),
            "<div class=\"csl-indent\">Note text.</div>\n   "
        );

        let right = fmt.with_display(fmt.plain("Right text. "), Some(DisplayMode::RightInline), true);
        assert_eq!(
            fmt.output(right, false),
            "<div class=\"csl-right-inline\">Right text.</div>\n   "
        );

        // so does the last `csl-left-margin`: `upward()` does not look at the display mode
        // (citeproc-js: `<div class="csl-left-margin">T</div> </div>` for a lone left-margin div)
        let left = fmt.with_display(fmt.plain("1. "), Some(DisplayMode::LeftMargin), true);
        assert_eq!(
            fmt.output(left, false),
            "\n    <div class=\"csl-left-margin\">1.</div> "
        );

        // a left-margin div that is not the last child keeps its trailing space (`1. `)
        let left = fmt.with_display(fmt.plain("1. "), Some(DisplayMode::LeftMargin), true);
        let right = fmt.with_display(fmt.plain("Title."), Some(DisplayMode::RightInline), true);
        assert_eq!(
            fmt.output(fmt.seq([left, right]), false),
            "\n    <div class=\"csl-left-margin\">1. </div><div class=\"csl-right-inline\">Title.</div>\n  "
        );
    }

    #[test]
    fn test_display_div_moves_exactly_one_trailing_space() {
        use csl::{DisplayMode, FontStyle, Formatting};
        let fmt = Markup::test_html();

        // citeproc-js moves one space per level: the others stay inside the div
        // (`<div class="csl-block">T </div>\n </div>` for a block div ending in two spaces)
        let two = fmt.with_display(fmt.plain("T  "), Some(DisplayMode::Block), true);
        assert_eq!(fmt.output(two, false), "\n\n    <div class=\"csl-block\">T </div>\n ");

        // a space of an inner div leaves the inner div, and then the outer one
        let inner = fmt.with_display(fmt.plain("T "), Some(DisplayMode::Indent), true);
        let outer = fmt.with_display(inner, Some(DisplayMode::Block), true);
        assert_eq!(
            fmt.output(outer, false),
            "\n\n    <div class=\"csl-block\"><div class=\"csl-indent\">T</div>\n  </div>\n "
        );

        // a space inside a font decoration cannot leave it, so the div keeps it
        let italic = fmt.with_format(
            fmt.plain("T "),
            Some(Formatting {
                font_style: Some(FontStyle::Italic),
                ..Default::default()
            }),
        );
        let block = fmt.with_display(fmt.seq([italic, fmt.plain(".")]), Some(DisplayMode::Block), true);
        assert_eq!(
            fmt.output(block, false),
            "\n\n    <div class=\"csl-block\"><i>T </i>.</div>\n"
        );
    }

    #[test]
    fn test_html_href_attribute_and_link_id_escaping_and_font_weight_lighter() {
        use csl::{FontWeight, Formatting};

        let fmt = Markup::html();

        // URL with query `&` must escape `&` in both href attribute and visible text
        // (visible text as citeproc-js's text_escape does)
        let (url_link, _) =
            try_link_affixed_opt(Variable::URL, "https://example.com/?a=1&b=2", None).unwrap();
        assert_eq!(
            fmt.output(fmt.link(url_link), false),
            r#"<a href="https://example.com/?a=1&amp;b=2">https://example.com/?a=1&#38;b=2</a>"#
        );

        // DOI Link::Id with `&` must escape `&` in both href and visible link text (in_attr: false)
        let (doi_link, _) =
            try_link_affixed_opt(Variable::DOI, "10.1000/a&b", None).unwrap();
        assert_eq!(
            fmt.output(fmt.link(doi_link), false),
            r#"<a href="https://doi.org/10.1000/a&amp;b">https://doi.org/10.1000/a&#38;b</a>"#
        );

        // FontWeight::Light emits valid CSS `font-weight:lighter;`
        let light = fmt.with_format(
            fmt.plain("light"),
            Some(Formatting {
                font_weight: Some(FontWeight::Light),
                ..Default::default()
            }),
        );
        assert_eq!(
            fmt.output(light, false),
            r#"<span style="font-weight:lighter;">light</span>"#
        );
    }

    #[test]
    fn test_tag_nesting_order_matches_citeproc_js() {
        use csl::{
            FontStyle, FontVariant, FontWeight, Formatting, TextDecoration, VerticalAlignment,
        };

        let fmt = Markup::test_html();

        // enfances-familles-generations / societe-francaise-degyptologie:
        // text-decoration:none wraps outside <i>
        let td_italic = fmt.with_format(
            fmt.plain("Proceedings"),
            Some(Formatting {
                font_style: Some(FontStyle::Italic),
                text_decoration: Some(TextDecoration::None),
                ..Default::default()
            }),
        );
        assert_eq!(
            fmt.output(td_italic, false),
            r#"<span style="text-decoration:none;"><i>Proceedings</i></span>"#
        );

        // Full FORMAT_KEY_SEQUENCE outermost-to-innermost:
        // vertical-align -> text-decoration -> font-weight -> font-variant -> font-style
        let all = fmt.with_format(
            fmt.plain("x"),
            Some(Formatting {
                font_style: Some(FontStyle::Italic),
                font_variant: Some(FontVariant::SmallCaps),
                font_weight: Some(FontWeight::Bold),
                text_decoration: Some(TextDecoration::Underline),
                vertical_alignment: Some(VerticalAlignment::Superscript),
                ..Default::default()
            }),
        );
        assert_eq!(
            fmt.output(all, false),
            r#"<sup><span style="text-decoration:underline;"><b><span style="font-variant:small-caps;"><i>x</i></span></b></span></sup>"#
        );
    }

    #[test]
    fn test_display_block_newline_separation() {
        use csl::{DisplayMode, FontVariant, Formatting};

        let fmt = Markup::test_html();

        // archeologie-medievale / latin-american-research-review:
        // citeproc-js writes "\n\n    " before a csl-block and "\n" after it
        let block = fmt.with_display(
            fmt.with_format(
                fmt.plain("Adeyemi T."),
                Some(Formatting {
                    font_variant: Some(FontVariant::SmallCaps),
                    ..Default::default()
                }),
            ),
            Some(DisplayMode::Block),
            true,
        );
        let seq = fmt.seq([block, fmt.plain("2021, ...")]);
        assert_eq!(
            fmt.output(seq, false),
            "\n\n    <div class=\"csl-block\"><span style=\"font-variant:small-caps;\">Adeyemi T.</span></div>\n2021, ..."
        );

        // Adjacent display divs get citeproc-js's fixed whitespace. A leading space in a
        // left-margin div that is not first stays (bugreports_NoCaseEscape).
        let block2 = fmt.with_display(fmt.plain("Aalto, Alan"), Some(DisplayMode::Block), true);
        let left = fmt.with_display(fmt.plain(" N.d."), Some(DisplayMode::LeftMargin), true);
        let right = fmt.with_display(fmt.plain("Title."), Some(DisplayMode::RightInline), true);
        assert_eq!(
            fmt.output(fmt.seq([block2, left, right]), false),
            "\n\n    <div class=\"csl-block\">Aalto, Alan</div>\n\n    <div class=\"csl-left-margin\"> N.d.</div><div class=\"csl-right-inline\">Title.</div>\n  "
        );

        // Plain text followed by csl-block
        let trailing_block = fmt.with_display(fmt.plain("http://doi:10.1/x"), Some(DisplayMode::Block), true);
        assert_eq!(
            fmt.output(fmt.seq([fmt.plain("(2020)."), trailing_block]), false),
            "(2020).\n\n    <div class=\"csl-block\">http://doi:10.1/x</div>\n"
        );
    }

    #[test]
    fn test_display_div_position_dependent_spaces() {
        use csl::DisplayMode;

        let fmt = Markup::test_html();

        // A first-position display div moves its leading space out in front of the div
        // (citeproc-js `upward()` into the entry's prefix)
        let first_block = fmt.with_display(fmt.plain(" 2001"), Some(DisplayMode::Block), true);
        assert_eq!(
            fmt.output(fmt.seq([first_block, fmt.plain("Title.")]), false),
            " \n\n    <div class=\"csl-block\">2001</div>\nTitle."
        );
        let first_indent = fmt.with_display(fmt.plain(" 2018(b)."), Some(DisplayMode::Indent), true);
        assert_eq!(
            fmt.output(first_indent, false),
            " <div class=\"csl-indent\">2018(b).</div>\n  "
        );
        let first_left = fmt.with_display(fmt.plain(" N.d."), Some(DisplayMode::LeftMargin), true);
        assert_eq!(
            fmt.output(first_left, false),
            " \n    <div class=\"csl-left-margin\">N.d.</div>"
        );
        let first_right = fmt.with_display(fmt.plain(" Title."), Some(DisplayMode::RightInline), true);
        assert_eq!(
            fmt.output(first_right, false),
            " <div class=\"csl-right-inline\">Title.</div>\n  "
        );

        // Non-first csl-indent preserves leading space (e.g. journal-of-juridical-sciences)
        let author_block = fmt.with_display(fmt.plain("ADEYEMI T"), Some(DisplayMode::Block), true);
        let second_indent = fmt.with_display(fmt.plain(" 2021."), Some(DisplayMode::Indent), true);
        assert_eq!(
            fmt.output(fmt.seq([author_block, second_indent]), false),
            "\n\n    <div class=\"csl-block\">ADEYEMI T</div>\n<div class=\"csl-indent\"> 2021.</div>\n  "
        );

        // Non-last csl-block preserves trailing space (e.g. l-homme, indiana)
        let block_sp = fmt.with_display(fmt.plain("Adeyemi, Tunde "), Some(DisplayMode::Block), true);
        let left_m = fmt.with_display(fmt.plain("2021 Title."), Some(DisplayMode::LeftMargin), true);
        assert_eq!(
            fmt.output(fmt.seq([block_sp, left_m]), false),
            "\n\n    <div class=\"csl-block\">Adeyemi, Tunde </div>\n\n    <div class=\"csl-left-margin\">2021 Title.</div>"
        );
    }
}
