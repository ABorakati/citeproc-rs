// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2019 Corporation for Digital Scholarship

use super::{FormatOptions, MarkupWriter};
use crate::output::superscript::citeproc_js_superscript;
use crate::output::FormatCmd;
use crate::String;
use core::fmt::{self, Write};
use url::Url;

#[derive(Debug)]
pub struct HtmlWriter<'a> {
    dest: &'a mut String,
    options: FormatOptions,
}

impl<'a> HtmlWriter<'a> {
    pub fn new(dest: &'a mut String, options: FormatOptions) -> Self {
        HtmlWriter { dest, options }
    }
}

/// The whitespace citeproc-js's HTML format writes around each display div
/// (`CSL.Output.Formats.html["@display/*"]`), as (before the open tag, after the close tag).
pub(crate) fn html_display_whitespace(cmd: FormatCmd) -> (&'static str, &'static str) {
    match cmd {
        FormatCmd::DisplayBlock => ("\n\n    ", "\n"),
        FormatCmd::DisplayLeftMargin => ("\n    ", ""),
        FormatCmd::DisplayRightInline | FormatCmd::DisplayIndent => ("", "\n  "),
        _ => ("", ""),
    }
}

impl<'a> MarkupWriter for HtmlWriter<'a> {
    fn buf(&mut self) -> &mut String {
        self.dest
    }
    fn write_escaped(&mut self, text: &str) {
        escape_html_smart_into(text, self.dest);
    }
    fn stack_preorder(&mut self, stack: &[FormatCmd]) {
        for cmd in stack.iter() {
            self.dest.push_str(html_display_whitespace(*cmd).0);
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
            self.dest.push_str(html_display_whitespace(*cmd).1);
        }
    }

    fn write_url(&mut self, url: &Url, trailing_slash: bool, in_attr: bool) {
        super::write_url(
            self.dest,
            url,
            trailing_slash,
            in_attr,
            |b, s| write!(b, "{}", escape_html_attribute(s)),
            |b, s| {
                escape_html_smart_into(s, b);
                Ok(())
            },
        )
        .unwrap()
    }
}

pub(crate) fn html_tag_parts(cmd: FormatCmd) -> (&'static str, &'static str) {
    match cmd {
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

        FormatCmd::TextDecorationUnderline => ("span", r#" style="text-decoration:underline;""#),
        FormatCmd::TextDecorationNone => ("span", r#" style="text-decoration:none;""#),

        FormatCmd::VerticalAlignmentSuperscript => ("sup", ""),
        FormatCmd::VerticalAlignmentSubscript => ("sub", ""),
        FormatCmd::VerticalAlignmentBaseline => ("span", r#" style="baseline""#),
    }
}

impl FormatCmd {
    fn html_tag(self, _options: &FormatOptions) -> (&'static str, &'static str) {
        html_tag_parts(self)
    }
}

struct HtmlEscaper<'a> {
    text: &'a str,
}

#[inline]
fn is_ascii_js_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r')
}

/// JavaScript's `\s` (ECMAScript WhiteSpace and LineTerminator).
#[inline]
fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}'
    )
}

trait HtmlSink {
    fn write_chunk(&mut self, s: &str) -> fmt::Result;
}

impl HtmlSink for std::string::String {
    #[inline]
    fn write_chunk(&mut self, s: &str) -> fmt::Result {
        self.push_str(s);
        Ok(())
    }
}

impl HtmlSink for String {
    #[inline]
    fn write_chunk(&mut self, s: &str) -> fmt::Result {
        self.push_str(s);
        Ok(())
    }
}

impl HtmlSink for fmt::Formatter<'_> {
    #[inline]
    fn write_chunk(&mut self, s: &str) -> fmt::Result {
        self.write_str(s)
    }
}

fn escape_html_into(s: &str, sink: &mut impl HtmlSink) -> fmt::Result {
    if s.is_empty() {
        return Ok(());
    }
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut plain_from = 0usize;
    let mut i = 0usize;
    while i < len {
        let b = bytes[i];
        if b < 0x80 {
            if b > 0x3E || (b > b' ' && !matches!(b, b'&' | b'<' | b'>')) {
                i += 1;
                continue;
            }
            match b {
                b'&' => {
                    if plain_from < i {
                        sink.write_chunk(&s[plain_from..i])?;
                    }
                    sink.write_chunk("&#38;")?;
                    i += 1;
                    plain_from = i;
                }
                b'<' => {
                    if plain_from < i {
                        sink.write_chunk(&s[plain_from..i])?;
                    }
                    sink.write_chunk("&#60;")?;
                    i += 1;
                    plain_from = i;
                }
                b'>' => {
                    if plain_from < i {
                        sink.write_chunk(&s[plain_from..i])?;
                    }
                    sink.write_chunk("&#62;")?;
                    i += 1;
                    plain_from = i;
                }
                b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r' => {
                    let next_i = i + 1;
                    if next_i < len {
                        let nb = bytes[next_i];
                        if nb < 0x80 {
                            if is_ascii_js_space(nb) {
                                if plain_from < i {
                                    sink.write_chunk(&s[plain_from..i])?;
                                }
                                sink.write_chunk("\u{A0} ")?;
                                i = next_i + 1;
                                plain_from = i;
                                continue;
                            }
                        } else {
                            let next_c = s[next_i..].chars().next().unwrap();
                            if is_js_space(next_c) {
                                if plain_from < i {
                                    sink.write_chunk(&s[plain_from..i])?;
                                }
                                sink.write_chunk("\u{A0} ")?;
                                i = next_i + next_c.len_utf8();
                                plain_from = i;
                                continue;
                            }
                        }
                    }
                    i = next_i;
                }
                _ => {
                    i += 1;
                }
            }
        } else {
            let c = s[i..].chars().next().unwrap();
            let next_i = i + c.len_utf8();
            if is_js_space(c) {
                if let Some(next_c) = s[next_i..].chars().next() {
                    if is_js_space(next_c) {
                        if plain_from < i {
                            sink.write_chunk(&s[plain_from..i])?;
                        }
                        sink.write_chunk("\u{A0} ")?;
                        i = next_i + next_c.len_utf8();
                        plain_from = i;
                        continue;
                    }
                }
            } else if let Some(sup) = citeproc_js_superscript(c) {
                if plain_from < i {
                    sink.write_chunk(&s[plain_from..i])?;
                }
                sink.write_chunk("<sup>")?;
                sink.write_chunk(sup)?;
                sink.write_chunk("</sup>")?;
                i = next_i;
                plain_from = i;
                continue;
            }
            i = next_i;
        }
    }
    if plain_from < len {
        sink.write_chunk(&s[plain_from..])?;
    }
    Ok(())
}

#[inline]
pub(crate) fn escape_html_std_into(s: &str, out: &mut std::string::String) {
    crate::simd::escape_html_std_into(s, out);
}

#[inline]
pub(crate) fn escape_html_smart_into(s: &str, out: &mut String) {
    crate::simd::escape_html_into(s, out);
}

/// Escapes text exactly as citeproc-js's HTML `text_escape` does: `&`, `<` and `>` become
/// the numeric entities `&#38;`, `&#60;` and `&#62;`, quote marks stay as they are, and each
/// pair of whitespace characters (`/\s\s/g`, left to right) becomes a no-break space and a space,
/// and each Unicode superscript character in citeproc-js's table becomes its own `<sup>` element.
impl fmt::Display for HtmlEscaper<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        escape_html_into(self.text, f)
    }
}

struct HtmlAttrEscaper<'a> {
    attr_inner: &'a str,
}

fn escape_html_attribute_into(s: &str, sink: &mut impl HtmlSink) -> fmt::Result {
    let bytes = s.as_bytes();
    let mut plain_from = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        let esc = match b {
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'&' => "&amp;",
            b'"' => "&quot;",
            b'\'' => "&#x27;",
            _ => continue,
        };
        if plain_from < i {
            sink.write_chunk(&s[plain_from..i])?;
        }
        sink.write_chunk(esc)?;
        plain_from = i + 1;
    }
    if plain_from < bytes.len() {
        sink.write_chunk(&s[plain_from..])?;
    }
    Ok(())
}

pub(crate) fn write_escaped_html_attribute(
    out: &mut std::string::String,
    attr_inner: &str,
) -> fmt::Result {
    escape_html_attribute_into(attr_inner, out)
}

impl fmt::Display for HtmlAttrEscaper<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        escape_html_attribute_into(self.attr_inner, f)
    }
}

fn escape_html_attribute(attr_inner: &str) -> HtmlAttrEscaper<'_> {
    HtmlAttrEscaper { attr_inner }
}

#[allow(dead_code)]
fn escape_html(text: &str) -> HtmlEscaper<'_> {
    HtmlEscaper { text }
}

#[cfg(test)]
mod tests {
    use crate::output::links::{is_safe_url_scheme, try_link_affixed_opt, try_link_doi_wrapped};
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

        // citeproc-js does not decode entities in field text: `text_escape` writes every `&`
        // as `&#38;`.
        let ingested = fmt.ingest("&lt;tag&gt; &amp; &#60;ok&#62;", &Default::default());
        assert_eq!(
            fmt.output(ingested, false),
            "&#38;lt;tag&#38;gt; &#38;amp; &#38;#60;ok&#38;#62;"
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

        // A DOI with a javascript: scheme is only ever the tail of an https://doi.org/ URL
        match try_link_doi_wrapped("javascript:alert(1)", None).unwrap().0 {
            crate::output::links::Link::Doi { url, .. } => {
                assert_eq!(url.as_str(), "https://doi.org/javascript:alert(1)")
            }
            _ => unreachable!(),
        }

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

        // DOI with `&` must escape `&` in both href and visible link text (in_attr: false)
        let (doi_link, _) = try_link_doi_wrapped("10.1000/a&b", None).unwrap();
        assert_eq!(
            fmt.output(fmt.link(doi_link), false),
            r#"<a href="https://doi.org/10.1000/a&amp;b">10.1000/a&#38;b</a>"#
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
    fn test_escape_html_std_into_matches_display() {
        for sample in [
            "",
            "Plain ASCII text 123, (2024).",
            "Smith & Jones <tag> > \"q\"",
            "a  b \t c\u{A0} d",
            "1ʳᵉ édition H₂O x²³ ™",
        ] {
            let mut std_out = std::string::String::new();
            super::escape_html_std_into(sample, &mut std_out);
            let display_out = format!("{}", super::escape_html(sample));
            assert_eq!(std_out, display_out, "sample {:?}", sample);
        }
    }
}
