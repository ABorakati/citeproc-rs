// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2019 Corporation for Digital Scholarship

use super::{FormatOptions, MarkupWriter};
use crate::output::FormatCmd;
use crate::String;

#[derive(Debug)]
pub struct PlainWriter<'a> {
    dest: &'a mut String,
    #[allow(unused)]
    options: FormatOptions,
}

impl<'a> PlainWriter<'a> {
    pub fn new(dest: &'a mut String, options: FormatOptions) -> Self {
        PlainWriter { dest, options }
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
            // citeproc-js: `str + " "`, even when `str` already ends with a space.
            if *cmd == FormatCmd::DisplayLeftMargin && !self.dest.is_empty() {
                self.dest.push(' ');
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::output::markup::Markup;
    use crate::output::OutputFormat;

    #[test]
    fn test_plain_unicode_sup_sub() {
        let fmt = Markup::plain();

        // Unicode superscripts & subscripts are preserved verbatim in Plain output
        let sup_sub = fmt.ingest("1ʳᵉ édition H₂O x²", &Default::default());
        assert_eq!(fmt.output(sup_sub, false), "1ʳᵉ édition H₂O x²");

        // Explicit HTML <sup>/<sub> tags strip to plain text (matching citeproc-js text format)
        let html_sup = fmt.ingest("H<sub>2</sub>O and 2<sup>nd</sup>", &Default::default());
        assert_eq!(fmt.output(html_sup, false), "H2O and 2nd");
    }
}
