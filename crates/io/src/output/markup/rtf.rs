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

#[derive(Debug)]
pub struct RtfWriter<'a> {
    dest: &'a mut String,
    #[allow(unused)]
    options: FormatOptions,
}

impl<'a> RtfWriter<'a> {
    pub fn new(dest: &'a mut String, options: FormatOptions) -> Self {
        RtfWriter { dest, options }
    }
}

impl<'a> MarkupWriter for RtfWriter<'a> {
    fn buf(&mut self) -> &mut String {
        self.dest
    }

    fn write_escaped(&mut self, text: &str) {
        escape_rtf_smart_into(text, self.dest);
    }

    fn write_url(&mut self, url: &url::Url, trailing_slash: bool, in_attr: bool) {
        super::write_url(
            self.dest,
            url,
            trailing_slash,
            in_attr,
            |b, s| write!(b, "{}", rtf_escape_url_in_attr(s)),
            |b, s| {
                escape_rtf_smart_into(s, b);
                Ok(())
            },
        )
        .unwrap();
    }

    fn stack_preorder(&mut self, stack: &[FormatCmd]) {
        for cmd in stack.iter() {
            let (pre, _) = cmd.rtf_tags();
            self.dest.push_str(pre);
        }
    }

    fn stack_postorder(&mut self, stack: &[FormatCmd]) {
        for cmd in stack.iter().rev() {
            let (_, post) = cmd.rtf_tags();
            self.dest.push_str(post);
        }
    }
}

/// The decorations of `CSL.Output.Formats.prototype.rtf` (citeproc_commonjs.js:22376-22443), each as
/// the text before and after `%%STRING%%`. A `false` entry of citeproc-js (`@font-weight/light`,
/// `@text-decoration/none`, `@vertical-align/baseline`) is an empty pair: no decoration at all.
pub(crate) fn rtf_tags(cmd: FormatCmd) -> (&'static str, &'static str) {
    use super::FormatCmd::*;
    match cmd {
        // JS:22428 `@display/block`
        DisplayBlock => ("\\line{}", "\\line\r\n"),
        // JS:22443-22445 `@display/indent`
        DisplayIndent => ("\n\\tab ", "\\line\r\n"),
        // JS:22437-22439 `@display/left-margin`
        DisplayLeftMargin => ("", "\\tab "),
        // JS:22440-22442 `@display/right-inline`
        DisplayRightInline => ("", "\r\n"),

        // JS:22398, :22400 `@font-style/italic`, `@font-style/oblique`
        FontStyleItalic => ("{\\i{}", "}"),
        FontStyleOblique => ("{\\i{}", "}"),
        // JS:22399
        FontStyleNormal => ("{\\i0{}", "}"),

        // JS:22403-22404
        FontWeightBold => ("{\\b{}", "}"),
        FontWeightNormal => ("{\\b0{}", "}"),
        // JS:22405 `"@font-weight/light": false`
        FontWeightLight => ("", ""),

        // JS:22401-22402: small-caps has a space where the other control words have `{}`
        FontVariantSmallCaps => ("{\\scaps ", "}"),
        FontVariantNormal => ("{\\scaps0{}", "}"),

        // JS:22406-22407 `"@text-decoration/none": false`
        TextDecorationUnderline => ("{\\ul{}", "}"),
        TextDecorationNone => ("", ""),

        // JS:22409-22410: a control word and `\nosupersub{}`, no group
        VerticalAlignmentSuperscript => ("\\super ", "\\nosupersub{}"),
        VerticalAlignmentSubscript => ("\\sub ", "\\nosupersub{}"),
        // JS:22408 `"@vertical-align/baseline": false`
        VerticalAlignmentBaseline => ("", ""),
    }
}

impl FormatCmd {
    fn rtf_tags(self) -> (&'static str, &'static str) {
        rtf_tags(self)
    }
}

trait RtfSink {
    fn write_chunk(&mut self, s: &str) -> fmt::Result;
    fn write_char_chunk(&mut self, c: char) -> fmt::Result;
}

impl RtfSink for std::string::String {
    #[inline]
    fn write_chunk(&mut self, s: &str) -> fmt::Result {
        self.push_str(s);
        Ok(())
    }
    #[inline]
    fn write_char_chunk(&mut self, c: char) -> fmt::Result {
        self.push(c);
        Ok(())
    }
}

impl RtfSink for String {
    #[inline]
    fn write_chunk(&mut self, s: &str) -> fmt::Result {
        self.push_str(s);
        Ok(())
    }
    #[inline]
    fn write_char_chunk(&mut self, c: char) -> fmt::Result {
        self.push(c);
        Ok(())
    }
}

impl RtfSink for fmt::Formatter<'_> {
    #[inline]
    fn write_chunk(&mut self, s: &str) -> fmt::Result {
        self.write_str(s)
    }
    #[inline]
    fn write_char_chunk(&mut self, c: char) -> fmt::Result {
        self.write_char(c)
    }
}

#[inline]
fn write_u16_decimal(sink: &mut impl RtfSink, mut n: u16) -> fmt::Result {
    let mut buf = [0u8; 5];
    let mut pos = 5;
    loop {
        pos -= 1;
        buf[pos] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    let s = core::str::from_utf8(&buf[pos..]).unwrap();
    sink.write_chunk(s)
}

/// `\uc0\uN{}` for each UTF-16 code unit of `c` (JS:22393-22394, a regexp over code units).
fn write_unicode_escape(sink: &mut impl RtfSink, c: char) -> fmt::Result {
    let mut utf16_buffer = [0; 2];
    // The spec says 'most control words' accept signed 16-bit, but Word and TextEdit both produce
    // unsigned 16-bit, and even convert signed to unsigned when saving. citeproc-js does this too
    // (`charCodeAt`).
    for &unit in c.encode_utf16(&mut utf16_buffer).iter() {
        sink.write_chunk("\\uc0\\u")?;
        write_u16_decimal(sink, unit)?;
        sink.write_chunk("{}")?;
    }
    Ok(())
}

fn escape_rtf_into(s: &str, sink: &mut impl RtfSink) -> fmt::Result {
    if s.is_empty() {
        return Ok(());
    }
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut plain_from = 0usize;
    let mut i = 0usize;
    while i < len {
        let b = bytes[i];
        // `0x7f` is the first code point of `[\u007F-\uFFFF]`.
        if b < 0x7f && !matches!(b, b'\\' | b'{' | b'}' | b'\t') {
            i += 1;
            continue;
        }
        if plain_from < i {
            sink.write_chunk(&s[plain_from..i])?;
        }
        if b < 0x7f {
            match b {
                b'\\' => sink.write_chunk("\\\\")?,
                b'{' => sink.write_chunk("\\{")?,
                b'}' => sink.write_chunk("\\}")?,
                b'\t' => sink.write_chunk("\\tab{}")?,
                _ => unreachable!(),
            }
            i += 1;
            plain_from = i;
        } else {
            let c = s[i..].chars().next().unwrap();
            i += c.len_utf8();
            plain_from = i;
            match citeproc_js_superscript(c) {
                Some(sup) => {
                    sink.write_chunk("\\super ")?;
                    for sc in sup.chars() {
                        write_char_escaped(sink, sc)?;
                    }
                    sink.write_chunk("\\nosupersub{}")?;
                }
                None => write_unicode_escape(sink, c)?,
            }
        }
    }
    if plain_from < len {
        sink.write_chunk(&s[plain_from..])?;
    }
    Ok(())
}

#[inline]
pub(crate) fn escape_rtf_std_into(s: &str, out: &mut std::string::String) {
    crate::simd::escape_rtf_std_into(s, out);
}

#[inline]
pub(crate) fn escape_rtf_smart_into(s: &str, out: &mut String) {
    crate::simd::escape_rtf_into(s, out);
}

struct RtfEscaper<'a>(&'a str);

/// `CSL.Output.Formats.rtf.text_escape` (JS:22383-22396), one character at a time. The four
/// replacements of citeproc-js touch disjoint characters, so their order does not matter:
///
/// 1. `\`, `{` and `}` get a backslash;
/// 2. a character of `CSL.SUPERSCRIPTS_REGEXP` becomes `\super X\nosupersub{}`, X being escaped by
///    step 3 like any other text;
/// 3. `[\u007F-\uFFFF]` becomes `\uc0\uN{}` per UTF-16 code unit;
/// 4. a tab becomes `\tab{}`.
///
/// Newlines and the other ASCII control characters are left alone.
impl fmt::Display for RtfEscaper<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        escape_rtf_into(self.0, f)
    }
}

/// Step 3 of `text_escape` for a character that is not backslash, brace or tab (the text inside a
/// superscript).
fn write_char_escaped(sink: &mut impl RtfSink, c: char) -> fmt::Result {
    if (c as u32) >= 0x7f {
        write_unicode_escape(sink, c)
    } else {
        sink.write_char_chunk(c)
    }
}

#[allow(dead_code)]
fn rtf_escape(s: &str) -> RtfEscaper<'_> {
    RtfEscaper(s)
}

use percent_encoding::{utf8_percent_encode, AsciiSet, CONTROLS};

/// The standard URL set is here: https://url.spec.whatwg.org/#fragment-percent-encode-set
/// But for RTF, you apparently have to be much more aggressive.
const PERCENT_ENCODABLE: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'\'')
    .add(b'%')
    .add(b'\\')
    .add(b'<')
    .add(b'>')
    .add(b'[')
    .add(b']')
    .add(b'\\')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');
const RE_ENCODE_URL: &AsciiSet = &PERCENT_ENCODABLE.remove(b'%');

struct RtfUrlEscaper<'a>(&'a str);

impl fmt::Display for RtfUrlEscaper<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        utf8_percent_encode(self.0, RE_ENCODE_URL).fmt(f)
    }
}

fn rtf_escape_url_in_attr(s: &str) -> RtfUrlEscaper<'_> {
    RtfUrlEscaper(s)
}

pub(crate) fn write_escaped_rtf_url_in_attr(
    out: &mut std::string::String,
    s: &str,
) -> fmt::Result {
    write!(out, "{}", rtf_escape_url_in_attr(s))
}

#[cfg(test)]
mod test {
    use super::*;

    fn rtf_escape(s: &str) -> String {
        let mut buf = String::new();
        write!(&mut buf, "{}", super::rtf_escape(s)).unwrap();
        buf
    }

    macro_rules! assert_eq {
        ($a:expr, $b:expr) => {
            ::pretty_assertions::assert_eq!(PrettyString($a), PrettyString($b))
        };
    }

    #[test]
    fn test_rtf_escape_unicode() {
        // Pinned to `CSL.Output.Formats.rtf.text_escape` of citeproc-js 1.4.63.
        let tab = "Hello \t";
        assert_eq!(&rtf_escape(tab), r"Hello \tab{}");

        let heart = "Hello \u{2764}";
        assert_eq!(&rtf_escape(heart), r"Hello \uc0\u10084{}");

        let poop = "Hello 💩";
        assert_eq!(&rtf_escape(poop), r"Hello \uc0\u55357{}\uc0\u56489{}");

        // Superscript characters (the text inside is escaped like any other), DEL, and the control
        // characters citeproc-js leaves alone.
        assert_eq!(
            &rtf_escape("x\u{aa}y\u{2122}z\u{2e0}"),
            r"x\super a\nosupersub{}y\super TM\nosupersub{}z\super \uc0\u611{}\nosupersub{}"
        );
        assert_eq!(&rtf_escape("e\u{1}f\ng\u{7f}h"), "e\u{1}f\ng\\uc0\\u127{}h");
    }

    #[test]
    fn test_rtf_escape_url() {
        let crunchy_url_text = r"https://google.com/?”×{}\{\hello}";
        assert_eq!(
            &rtf_escape(crunchy_url_text),
            r"https://google.com/?\uc0\u8221{}\uc0\u215{}\{\}\\\{\\hello\}"
        );

        let fmt_url = |url_str: &str, in_attr: bool| {
            let mut dest = String::new();
            let url = url::Url::parse(url_str).unwrap();
            RtfWriter::new(&mut dest, Default::default()).write_url(
                &url,
                url_str.ends_with('/'),
                in_attr,
            );
            dest
        };

        let crunchy_valid_url = r#"https://google.com/"hi{\}"_?attr\=[]"#;
        // apparently backslashes are normalised to a forward slash in the url lirary if it's not in
        // the query string, so the first %5C can be replaced with a /
        // assert_eq!(&fmt_url(crunchy_valid_url, true), "https://google.com/%22hi%7B%5C%7D%22_?attr%5C=%5B%5D")
        assert_eq!(
            &fmt_url(crunchy_valid_url, true),
            "https://google.com/%22hi%7B/%7D%22_?attr%5C=%5B%5D"
        )
    }

    #[test]
    fn test_markup_rtf_stack_preorder_postorder() {
        use crate::output::markup::Markup;
        use crate::output::OutputFormat;
        let fmt = Markup::rtf();
        let stack = vec![FormatCmd::FontWeightBold, FormatCmd::FontStyleItalic];
        let mut out = String::new();
        fmt.stack_preorder(&mut out, &stack);
        out.push_str("Hello");
        fmt.stack_postorder(&mut out, &stack);
        assert_eq!(&out, "{\\b{}{\\i{}Hello}}");
    }

    #[test]
    fn test_rtf_display_modes_font_weight_light_and_link_id() {
        use crate::output::links::try_link_doi_wrapped;
        use crate::output::markup::Markup;
        use crate::output::OutputFormat;
        use csl::{FontWeight, Formatting};

        let fmt = Markup::rtf();

        // FontWeight::Light is a no-op (no `\b0` and no stray braces)
        let light = fmt.with_format(
            fmt.plain("light"),
            Some(Formatting {
                font_weight: Some(FontWeight::Light),
                ..Default::default()
            }),
        );
        assert_eq!(&fmt.output(light, false), "light");

        // A wrapped DOI shows the percent-encoded value (citeproc-js `encodeDoiForUrl`)
        let (doi_link, _) = try_link_doi_wrapped("10.1000/test[1]", None).unwrap();
        let out = fmt.output(fmt.link(doi_link), false);
        assert_eq!(
            &out,
            r#"{\field{\*\fldinst{HYPERLINK "https://doi.org/10.1000/test%5B1%5D"}}{\fldrslt 10.1000/test%5B1%5D}}"#
        );
    }

    /// See the main citeproc/tests/suite.rs
    #[derive(PartialEq, Eq)]
    #[doc(hidden)]
    pub struct PrettyString<'a>(pub &'a str);

    /// Make diff to display string as multi-line string
    impl<'a> fmt::Debug for PrettyString<'a> {
        fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str(self.0)
        }
    }

    #[test]
    fn test_escape_rtf_std_into_matches_display() {
        for sample in [
            "",
            "Plain ASCII text 123, (2024).",
            "Hello \t \\{world\\}",
            "Hello \u{2764} 💩 x\u{aa}y\u{2122}z\u{2e0} \u{7f}",
        ] {
            let mut std_out = std::string::String::new();
            super::escape_rtf_std_into(sample, &mut std_out);
            let display_out = rtf_escape(sample);
            assert_eq!(std_out.as_str(), display_out.as_str());
        }
    }
}
