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
use csl::Formatting;

#[derive(Debug)]
pub struct RtfWriter<'a> {
    dest: &'a mut String,
    options: FormatOptions,
    depth: usize,
    trim_trailing_div_space: bool,
}

impl<'a> RtfWriter<'a> {
    pub fn new(dest: &'a mut String, options: FormatOptions) -> Self {
        RtfWriter {
            dest,
            options,
            depth: 0,
            trim_trailing_div_space: false,
        }
    }
}

impl<'a> MarkupWriter for RtfWriter<'a> {
    fn buf(&mut self) -> &mut String {
        self.dest
    }

    fn write_escaped(&mut self, text: &str) {
        write!(self.dest, "{}", rtf_escape(text)).unwrap()
    }

    fn write_url(&mut self, url: &url::Url, trailing_slash: bool, in_attr: bool) {
        super::write_url(
            self.dest,
            url,
            trailing_slash,
            in_attr,
            |b, s| write!(b, "{}", rtf_escape_url_in_attr(s)),
            |b, s| write!(b, "{}", rtf_escape(s)),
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
            // `upward()` moves one trailing space out of the last child of a display div; it
            // lands after the closing control words (and their `\r\n`), as in citeproc-js.
            let mut moved_space = false;
            let is_display_end = matches!(
                *cmd,
                FormatCmd::DisplayRightInline | FormatCmd::DisplayBlock | FormatCmd::DisplayIndent
            );
            if is_display_end
                && (*cmd == FormatCmd::DisplayRightInline || self.trim_trailing_div_space)
            {
                let tlen = self.dest.trim_end_matches(' ').len();
                moved_space = tlen < self.dest.len();
                self.dest.truncate(tlen);
            }
            let (_, post) = cmd.rtf_tags();
            self.dest.push_str(post);
            if moved_space {
                self.dest.push(' ');
            }
        }
    }

    fn write_micro(&mut self, micro: &MicroNode, trim_start: bool) {
        use MicroNode::*;
        match micro {
            Text(text) => {
                self.write_escaped(text.trim_start_if(trim_start));
            }
            Quoted {
                is_inner,
                localized,
                children,
            } => {
                self.write_escaped(localized.opening(*is_inner).trim_start_if(trim_start));
                self.write_micros(children, false);
                self.write_escaped(localized.closing(*is_inner));
            }
            Formatted(nodes, cmd) => {
                let (pre, post) = cmd.rtf_tags();
                self.dest.push_str(pre);
                self.write_micros(nodes, trim_start);
                self.dest.push_str(post);
            }
            NoCase(inners) => {
                self.write_micros(inners, trim_start);
            }
            NoDecor(inners) => {
                self.write_micros(inners, trim_start);
            }
        }
    }

    fn write_inlines(&mut self, inlines: &[InlineElement], trim_start: bool) {
        let is_top = self.depth == 0;
        self.depth += 1;
        let len = inlines.len();
        for (idx, inline) in inlines.iter().enumerate() {
            let prev_trim_end = self.trim_trailing_div_space;
            if is_top {
                self.trim_trailing_div_space = idx + 1 == len;
            }
            self.write_inline(inline, trim_start && idx == 0);
            self.trim_trailing_div_space = prev_trim_end;
        }
        self.depth -= 1;
    }

    fn write_inline(&mut self, inline: &InlineElement, trim_start: bool) {
        use super::InlineElement::*;
        match inline {
            Text(text) => {
                let trimmed = text.trim_start_if(trim_start);
                write!(self.dest, "{}", rtf_escape(trimmed)).unwrap()
            }
            Div(display, inlines) => {
                self.stack_formats(inlines, Formatting::default(), Some(*display))
            }
            Micro(micros) => {
                self.write_micros(micros, trim_start);
            }
            Formatted(inlines, formatting) => {
                self.stack_formats(inlines, *formatting, None);
            }
            Quoted {
                is_inner,
                localized,
                inlines,
            } => {
                self.write_escaped(localized.opening(*is_inner).trim_start_if(trim_start));
                self.write_inlines(inlines, false);
                self.write_escaped(localized.closing(*is_inner));
            }
            Linked(link) => {
                self.write_link(
                    r#"{\field{\*\fldinst{HYPERLINK ""#,
                    link,
                    r#""}}{\fldrslt "#,
                    "}}",
                    self.options,
                );
            }
        }
    }
}

impl FormatCmd {
    fn rtf_tags(self) -> (&'static str, &'static str) {
        use super::FormatCmd::*;
        match self {
            DisplayBlock => ("\\line ", "\\line\r\n"),
            DisplayIndent => ("\n\\tab ", "\\line\r\n"),
            DisplayLeftMargin => ("", "\\tab "),
            DisplayRightInline => ("", "\r\n"),

            FontStyleItalic => ("{\\i ", "}"),
            FontStyleOblique => ("{\\i ", "}"),
            FontStyleNormal => ("{\\i0 ", "}"),

            FontWeightBold => ("{\\b ", "}"),
            FontWeightNormal => ("{\\b0 ", "}"),

            // Not supported in RTF (citeproc-js: `"@font-weight/light": false`)
            FontWeightLight => ("", ""),

            FontVariantSmallCaps => ("{\\scaps ", "}"),
            FontVariantNormal => ("{\\scaps0 ", "}"),

            TextDecorationUnderline => ("{\\ul ", "}"),
            TextDecorationNone => ("{\\ul0 ", "}"),

            VerticalAlignmentSuperscript => ("{\\super ", "}"),
            VerticalAlignmentSubscript => ("{\\sub ", "}"),
            VerticalAlignmentBaseline => ("{\\nosupersub ", "}"),
        }
    }
}

use nom::{bytes::complete as nbc, character::complete::anychar, IResult, Parser};

enum Encodable<'a> {
    Chunk(&'a str),
    Esc(&'static str),
    Unicode(char),
}

/// Try to gobble up as many non-escaping characters as possible.
fn scan_encodable<'a>(remain: &'a str) -> IResult<&'a str, Encodable<'a>> {
    nbc::take_till1(|x| match x {
        '\\' | '{' | '}' | '\n' | '\t' => true,
        '\x20'..='\x7e' => false,
        _ => true,
    })
    .map(Encodable::Chunk)
    .or(nbc::tag("\\").map(|_| Encodable::Esc("\\\\")))
    .or(nbc::tag("{").map(|_| Encodable::Esc("\\{")))
    .or(nbc::tag("}").map(|_| Encodable::Esc("\\}")))
    .or(nbc::tag("\t").map(|_| Encodable::Esc("\\tab ")))
    .or(nbc::tag("\n").map(|_| Encodable::Esc("\\line ")))
    .or(anychar.map(Encodable::Unicode))
    .parse(remain)
}

struct RtfEscaper<'a>(&'a str);

impl fmt::Display for RtfEscaper<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let mut utf16_buffer = [0; 2];
        let mut remain = self.0;
        while let Ok((rest, chunk)) = scan_encodable(remain) {
            remain = rest;
            match chunk {
                Encodable::Chunk(s) => f.write_str(s)?,
                Encodable::Esc(s) => f.write_str(s)?,
                // Unicode superscripts (citeproc-js's table) are written as a superscript group.
                Encodable::Unicode(c) if citeproc_js_superscript(c).is_some() => {
                    let sup = citeproc_js_superscript(c).unwrap_or_default();
                    write!(f, "{{\\super {}}}", rtf_escape(sup))?;
                }
                Encodable::Unicode(c) => {
                    let slice = c.encode_utf16(&mut utf16_buffer);
                    for &u16c in slice.iter() {
                        // The spec says 'most control words' accept signed 16-bit, but Word and
                        // TextEdit both produce unsigned 16-bit, and even convert signed to unsigned
                        // when saving. So we'll do that here. (citeproc-js does this too.)
                        //
                        // Terminates the \uN keyword with a space, where citeproc-js uses \uN{}
                        write!(f, "\\uc0\\u{} ", u16c)?;
                    }
                }
            }
        }
        Ok(())
    }
}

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
        let tab = "Hello \t";
        assert_eq!(&rtf_escape(tab), r"Hello \tab ");

        let heart = "Hello \u{2764}";
        assert_eq!(&rtf_escape(heart), r"Hello \uc0\u10084 ");

        let poop = "Hello 💩";
        assert_eq!(&rtf_escape(poop), r"Hello \uc0\u55357 \uc0\u56489 ");
    }

    #[test]
    fn test_rtf_escape_url() {
        let crunchy_url_text = r"https://google.com/?”×{}\{\hello}";
        assert_eq!(
            &rtf_escape(crunchy_url_text),
            r"https://google.com/?\uc0\u8221 \uc0\u215 \{\}\\\{\\hello\}"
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
        assert_eq!(&out, "{\\b {\\i Hello}}");
    }

    #[test]
    fn test_rtf_display_modes_font_weight_light_and_link_id() {
        use crate::output::links::try_link_affixed_opt;
        use crate::output::markup::Markup;
        use crate::output::OutputFormat;
        use csl::{DisplayMode, FontWeight, Formatting, Variable};

        let fmt = Markup::rtf();

        let left = fmt.with_display(fmt.plain("[1]"), Some(DisplayMode::LeftMargin), true);
        assert_eq!(&fmt.output(left, false), "[1]\\tab ");

        let block = fmt.with_display(fmt.plain("Heading "), Some(DisplayMode::Block), true);
        assert_eq!(&fmt.output(block, false), "\\line Heading\\line\r\n ");

        let indent = fmt.with_display(fmt.plain("Note "), Some(DisplayMode::Indent), true);
        assert_eq!(&fmt.output(indent, false), "\n\\tab Note\\line\r\n ");

        let right = fmt.with_display(fmt.plain("Right "), Some(DisplayMode::RightInline), true);
        assert_eq!(&fmt.output(right, false), "Right\r\n ");

        // FontWeight::Light is a no-op (no `\b0` and no stray braces)
        let light = fmt.with_format(
            fmt.plain("light"),
            Some(Formatting {
                font_weight: Some(FontWeight::Light),
                ..Default::default()
            }),
        );
        assert_eq!(&fmt.output(light, false), "light");

        // Link::Id visible display text uses RTF text escaping (not URL percent-encoding)
        let (doi_link, _) =
            try_link_affixed_opt(Variable::DOI, "10.1000/test[1]", None).unwrap();
        let out = fmt.output(fmt.link(doi_link), false);
        assert_eq!(
            &out,
            r#"{\field{\*\fldinst{HYPERLINK "https://doi.org/10.1000/test%5B1%5D"}}{\fldrslt https://doi.org/10.1000/test[1]}}"#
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
}
