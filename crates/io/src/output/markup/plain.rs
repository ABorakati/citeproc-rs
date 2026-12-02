// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2019 Corporation for Digital Scholarship

use super::{FormatOptions, InlineElement, MarkupWriter, MaybeTrimStart};
use crate::output::markup::Link;
use crate::output::micro_html::MicroNode;
use crate::output::FormatCmd;
use crate::String;
use csl::Formatting;

#[derive(Debug)]
pub struct PlainWriter<'a> {
    dest: &'a mut String,
    #[allow(unused)]
    options: FormatOptions,
    depth: usize,
    trim_trailing_div_space: bool,
}

impl<'a> PlainWriter<'a> {
    pub fn new(dest: &'a mut String, options: FormatOptions) -> Self {
        PlainWriter {
            dest,
            options,
            depth: 0,
            trim_trailing_div_space: false,
        }
    }
}

impl<'a> MarkupWriter for PlainWriter<'a> {
    fn buf(&mut self) -> &mut String {
        self.dest
    }

    fn write_escaped(&mut self, text: &str) {
        self.dest.push_str(text);
    }

    fn write_url(&mut self, url: &url::Url, trailing_slash: bool, in_attr: bool) {
        super::write_url(
            self.dest,
            url,
            trailing_slash,
            in_attr,
            |b, s| Ok(b.push_str(s)),
            |b, s| Ok(b.push_str(s)),
        )
        .unwrap()
    }

    fn stack_preorder(&mut self, stack: &[FormatCmd]) {
        for cmd in stack.iter() {
            match cmd {
                FormatCmd::DisplayBlock => self.dest.push('\n'),
                FormatCmd::DisplayIndent => self.dest.push_str("\n    "),
                _ => {}
            }
        }
    }

    fn stack_postorder(&mut self, stack: &[FormatCmd]) {
        for cmd in stack.iter().rev() {
            match cmd {
                // citeproc-js: `str + " "`, even when `str` already ends with a space.
                FormatCmd::DisplayLeftMargin => {
                    if !self.dest.is_empty() {
                        self.dest.push(' ');
                    }
                }
                FormatCmd::DisplayRightInline
                | FormatCmd::DisplayBlock
                | FormatCmd::DisplayIndent => {
                    // `upward()` moves one trailing space out of the last child of a display
                    // div; in plain text that leaves a single space where the div ends.
                    if *cmd == FormatCmd::DisplayRightInline || self.trim_trailing_div_space {
                        let tlen = self.dest.trim_end_matches(' ').len();
                        let moved_space = tlen < self.dest.len();
                        self.dest.truncate(tlen);
                        if moved_space {
                            self.dest.push(' ');
                        }
                    }
                }
                _ => {}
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
                self.dest
                    .push_str(localized.opening(*is_inner).trim_start_if(trim_start));
                self.write_micros(children, false);
                self.dest.push_str(localized.closing(*is_inner));
            }
            Formatted(nodes, _cmd) => {
                self.write_micros(nodes, trim_start);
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
                self.write_escaped(text.trim_start_if(trim_start));
            }
            Div(display, inlines) => {
                self.stack_formats(inlines, Formatting::default(), Some(*display));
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
                // TODO: move punctuation
                self.write_escaped(localized.opening(*is_inner).trim_start_if(trim_start));
                self.write_inlines(inlines, false);
                self.write_escaped(localized.closing(*is_inner));
            }
            Linked(link) => {
                self.write_link("", link, "", "", self.options);
            }
        }
    }
    fn write_link(&mut self, _: &str, link: &Link, _: &str, _: &str, _: FormatOptions) {
        match link {
            Link::Url {
                url,
                trailing_slash,
            } => {
                self.write_url(url, *trailing_slash, false);
            }
            Link::Id { id, url: _ } => self.write_escaped(id),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::output::markup::Markup;
    use crate::output::OutputFormat;
    use csl::DisplayMode;

    #[test]
    fn test_plain_display_modes_and_unicode_sup_sub() {
        let fmt = Markup::plain();

        let left = fmt.with_display(fmt.plain("[1]"), Some(DisplayMode::LeftMargin), true);
        assert_eq!(fmt.output(left, false), "[1] ");

        let left_spaced = fmt.with_display(fmt.plain("1. "), Some(DisplayMode::LeftMargin), true);
        // citeproc-js writes `str + " "` even when `str` already ends with a space
        assert_eq!(fmt.output(left_spaced, false), "1.  ");

        let block = fmt.with_display(fmt.plain("Heading "), Some(DisplayMode::Block), true);
        assert_eq!(fmt.output(block, false), "\nHeading ");

        let indent = fmt.with_display(fmt.plain("Note text. "), Some(DisplayMode::Indent), true);
        assert_eq!(fmt.output(indent, false), "\n    Note text. ");

        // Unicode superscripts & subscripts are preserved verbatim in Plain output
        let sup_sub = fmt.ingest("1ʳᵉ édition H₂O x²", &Default::default());
        assert_eq!(fmt.output(sup_sub, false), "1ʳᵉ édition H₂O x²");

        // Explicit HTML <sup>/<sub> tags strip to plain text (matching citeproc-js text format)
        let html_sup = fmt.ingest("H<sub>2</sub>O and 2<sup>nd</sup>", &Default::default());
        assert_eq!(fmt.output(html_sup, false), "H2O and 2nd");
    }
}
