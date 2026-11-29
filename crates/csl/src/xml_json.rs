// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2026 Corporation for Digital Scholarship

//! Conversion and parsing for `citeproc-js` pre-parsed `XmlJSON` style and locale objects.
//!
//! `citeproc-js` represents XML nodes in JSON as:
//! ```json
//! {
//!   "name": "style",
//!   "attrs": { "version": "1.0", "class": "in-text" },
//!   "children": [
//!     "optional text",
//!     { "name": "info", "attrs": {}, "children": [] }
//!   ]
//! }
//! ```

use crate::error::{CslError, InvalidCsl, Severity, StyleError};
use crate::{Locale, ParseOptions, Style};

const MAX_DEPTH: usize = 256;

/// Converts a `citeproc-js` `XmlJSON` string representing a CSL `<style>` or `<locale>`
/// document into an equivalent XML string.
pub fn xml_json_to_xml(json: &str) -> Result<String, StyleError> {
    let mut parser = JsonParser::new(json);
    parser.skip_ws();
    let val = parser.parse_value(0)?;
    parser.skip_ws();
    if parser.pos < parser.bytes.len() {
        return Err(parser.err("trailing characters after XmlJSON root value"));
    }
    let mut out = String::with_capacity(json.len());
    write_node(&val, &mut out, 0)?;
    Ok(out)
}

/// Parses a `citeproc-js` `XmlJSON` style string directly into a [`Style`].
pub fn parse_citeproc_js_style_json(json: &str) -> Result<Style, StyleError> {
    let xml = xml_json_to_xml(json)?;
    Style::parse(&xml)
}

/// Parses a `citeproc-js` `XmlJSON` style string into a [`Style`] using [`ParseOptions`].
pub fn parse_citeproc_js_style_json_with_opts(
    json: &str,
    options: ParseOptions,
) -> Result<Style, StyleError> {
    let xml = xml_json_to_xml(json)?;
    Style::parse_with_opts(&xml, options)
}

/// Parses a `citeproc-js` `XmlJSON` locale string directly into a [`Locale`].
pub fn parse_citeproc_js_locale_json(json: &str) -> Result<Locale, StyleError> {
    let xml = xml_json_to_xml(json)?;
    Locale::parse(&xml)
}

#[derive(Debug)]
enum JsonVal {
    Null,
    Bool(bool),
    Number(String),
    Str(String),
    Array(Vec<JsonVal>),
    Object(Vec<(String, JsonVal)>),
}

struct JsonParser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(src: &'a str) -> Self {
        JsonParser {
            src,
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn err(&self, msg: impl Into<String>) -> StyleError {
        let start = self.pos.min(self.bytes.len());
        let end = (start + 1).min(self.bytes.len());
        StyleError::Invalid(CslError(vec![InvalidCsl {
            severity: Severity::Error,
            range: start..end,
            message: format!("invalid XmlJSON: {}", msg.into()),
            hint: String::new(),
        }]))
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b' ' | b'\t' | b'\n' | b'\r' => self.pos += 1,
                _ => break,
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self, depth: usize) -> Result<JsonVal, StyleError> {
        if depth > MAX_DEPTH {
            return Err(self.err("maximum JSON nesting depth exceeded"));
        }
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(depth + 1),
            Some(b'[') => self.parse_array(depth + 1),
            Some(b'"') => self.parse_string().map(JsonVal::Str),
            Some(b't') => self.expect_lit(b"true", JsonVal::Bool(true)),
            Some(b'f') => self.expect_lit(b"false", JsonVal::Bool(false)),
            Some(b'n') => self.expect_lit(b"null", JsonVal::Null),
            Some(b'-') | Some(b'0'..=b'9') => self.parse_number(),
            Some(c) => Err(self.err(format!("unexpected byte '{}'", c as char))),
            None => Err(self.err("unexpected end of input")),
        }
    }

    fn expect_lit(&mut self, lit: &[u8], val: JsonVal) -> Result<JsonVal, StyleError> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(val)
        } else {
            Err(self.err(format!(
                "expected '{}'",
                std::str::from_utf8(lit).unwrap_or("")
            )))
        }
    }

    fn parse_number(&mut self) -> Result<JsonVal, StyleError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(self.err("invalid number")),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.err("invalid number fraction"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.err("invalid number exponent"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        Ok(JsonVal::Number(self.src[start..self.pos].to_owned()))
    }

    fn parse_hex4(&mut self) -> Result<u16, StyleError> {
        if self.pos + 4 > self.bytes.len() {
            return Err(self.err("truncated \\u escape"));
        }
        let hex = &self.src[self.pos..self.pos + 4];
        let val = u16::from_str_radix(hex, 16)
            .map_err(|_| self.err(format!("invalid \\u escape '{}'", hex)))?;
        self.pos += 4;
        Ok(val)
    }

    fn parse_string(&mut self) -> Result<String, StyleError> {
        if self.peek() != Some(b'"') {
            return Err(self.err("expected '\"'"));
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            match b {
                b'"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    self.pos += 1;
                    let esc = self
                        .peek()
                        .ok_or_else(|| self.err("truncated escape sequence"))?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000C}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let code = self.parse_hex4()?;
                            if (0xD800..=0xDBFF).contains(&code) {
                                if self.bytes[self.pos..].starts_with(b"\\u") {
                                    self.pos += 2;
                                    let low = self.parse_hex4()?;
                                    if (0xDC00..=0xDFFF).contains(&low) {
                                        let cp = 0x10000
                                            + ((((code as u32) - 0xD800) << 10)
                                                | ((low as u32) - 0xDC00));
                                        let ch = std::char::from_u32(cp)
                                            .ok_or_else(|| self.err("invalid surrogate pair"))?;
                                        out.push(ch);
                                    } else {
                                        out.push('\u{FFFD}');
                                    }
                                } else {
                                    out.push('\u{FFFD}');
                                }
                            } else if let Some(ch) = std::char::from_u32(code as u32) {
                                out.push(ch);
                            } else {
                                out.push('\u{FFFD}');
                            }
                        }
                        other => {
                            return Err(self.err(format!("invalid escape '\\{}'", other as char)))
                        }
                    }
                }
                0x00..=0x1F => {
                    return Err(self.err("unescaped control character in string"));
                }
                _ => {
                    let ch = self.src[self.pos..]
                        .chars()
                        .next()
                        .ok_or_else(|| self.err("unexpected end of string"))?;
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
        }
        Err(self.err("unterminated string"))
    }

    fn parse_array(&mut self, depth: usize) -> Result<JsonVal, StyleError> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonVal::Array(items));
        }
        loop {
            let val = self.parse_value(depth)?;
            items.push(val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonVal::Array(items));
                }
                _ => return Err(self.err("expected ',' or ']' in array")),
            }
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<JsonVal, StyleError> {
        self.pos += 1; // '{'
        let mut pairs = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonVal::Object(pairs));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(self.err("expected ':' after object key"));
            }
            self.pos += 1;
            let val = self.parse_value(depth)?;
            pairs.push((key, val));
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonVal::Object(pairs));
                }
                _ => return Err(self.err("expected ',' or '}' in object")),
            }
        }
    }
}

fn xml_escape_text(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
}

fn xml_escape_attr(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
}

fn xml_err(msg: impl Into<String>) -> StyleError {
    StyleError::Invalid(CslError(vec![InvalidCsl {
        severity: Severity::Error,
        range: 0..0,
        message: format!("invalid XmlJSON node: {}", msg.into()),
        hint: String::new(),
    }]))
}

fn is_valid_xml_name(name: &str) -> bool {
    !name.is_empty()
        && !name
            .bytes()
            .any(|b| b.is_ascii_whitespace() || matches!(b, b'<' | b'>' | b'/' | b'=' | b'"' | b'\''))
}

fn write_node(val: &JsonVal, out: &mut String, depth: usize) -> Result<(), StyleError> {
    if depth > MAX_DEPTH {
        return Err(xml_err("maximum XmlJSON nesting depth exceeded"));
    }
    let pairs = match val {
        JsonVal::Object(p) => p,
        _ => return Err(xml_err("expected object for XML element node")),
    };

    let mut name: Option<&str> = None;
    let mut attrs: Option<&Vec<(String, JsonVal)>> = None;
    let mut children: Option<&Vec<JsonVal>> = None;

    for (k, v) in pairs {
        match k.as_str() {
            "name" => match v {
                JsonVal::Str(s) => name = Some(s.as_str()),
                _ => return Err(xml_err("\"name\" field must be a string")),
            },
            "attrs" => match v {
                JsonVal::Object(a) => attrs = Some(a),
                JsonVal::Null => {}
                _ => return Err(xml_err("\"attrs\" field must be an object")),
            },
            "children" => match v {
                JsonVal::Array(c) => children = Some(c),
                JsonVal::Null => {}
                _ => return Err(xml_err("\"children\" field must be an array")),
            },
            _ => {}
        }
    }

    let tag = name.ok_or_else(|| xml_err("missing \"name\" field"))?;
    if !is_valid_xml_name(tag) {
        return Err(xml_err(format!("invalid XML tag name \"{}\"", tag)));
    }

    out.push('<');
    out.push_str(tag);

    if let Some(attr_list) = attrs {
        for (k, v) in attr_list {
            if !is_valid_xml_name(k) {
                continue;
            }
            match v {
                JsonVal::Null => continue,
                JsonVal::Str(s) => {
                    out.push(' ');
                    out.push_str(k);
                    out.push_str("=\"");
                    xml_escape_attr(s, out);
                    out.push('"');
                }
                JsonVal::Bool(b) => {
                    out.push(' ');
                    out.push_str(k);
                    out.push_str("=\"");
                    out.push_str(if *b { "true" } else { "false" });
                    out.push('"');
                }
                JsonVal::Number(n) => {
                    out.push(' ');
                    out.push_str(k);
                    out.push_str("=\"");
                    xml_escape_attr(n, out);
                    out.push('"');
                }
                _ => {}
            }
        }
    }

    match children {
        None => {
            out.push_str("/>");
        }
        Some(ch) if ch.is_empty() => {
            out.push_str("/>");
        }
        Some(ch) => {
            out.push('>');
            for child in ch {
                match child {
                    JsonVal::Str(s) => xml_escape_text(s, out),
                    JsonVal::Number(n) => xml_escape_text(n, out),
                    JsonVal::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
                    JsonVal::Object(_) => write_node(child, out, depth + 1)?,
                    JsonVal::Null | JsonVal::Array(_) => {}
                }
            }
            out.push_str("</");
            out.push_str(tag);
            out.push('>');
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_xml_json_style_roundtrip() {
        let json = r#"{
            "name": "style",
            "attrs": {
                "xmlns": "http://purl.org/net/xbiblio/csl",
                "version": "1.0",
                "class": "in-text"
            },
            "children": [
                {
                    "name": "info",
                    "attrs": {},
                    "children": [
                        { "name": "title", "attrs": {}, "children": ["Sample & \"Quoted\" Style"] },
                        { "name": "id", "attrs": {}, "children": ["http://example.org/sample"] },
                        { "name": "updated", "attrs": {}, "children": ["2024-01-01T00:00:00Z"] }
                    ]
                },
                {
                    "name": "citation",
                    "attrs": {},
                    "children": [
                        {
                            "name": "layout",
                            "attrs": { "delimiter": "; " },
                            "children": [
                                { "name": "text", "attrs": { "variable": "title" }, "children": [] }
                            ]
                        }
                    ]
                }
            ]
        }"#;

        let style = parse_citeproc_js_style_json(json).expect("XmlJSON style should parse");
        assert_eq!(style.info.title.value, "Sample & \"Quoted\" Style");
        assert_eq!(style.citation.layout.elements.len(), 1);

        // Also works transparently via Style::parse!
        let style2 = Style::parse(json).expect("Style::parse should auto-detect XmlJSON");
        assert_eq!(style, style2);
    }

    #[test]
    fn test_xml_json_locale_roundtrip() {
        let json = r#"{
            "name": "locale",
            "attrs": { "xml:lang": "en-US", "version": "1.0" },
            "children": [
                {
                    "name": "terms",
                    "attrs": {},
                    "children": [
                        { "name": "term", "attrs": { "name": "and" }, "children": ["and"] },
                        { "name": "term", "attrs": { "name": "custom-future-term" }, "children": ["future"] }
                    ]
                }
            ]
        }"#;

        let locale = parse_citeproc_js_locale_json(json).expect("XmlJSON locale should parse");
        assert_eq!(locale.lang, Some(crate::Lang::en_us()));
        assert_eq!(
            locale.get_custom_term(&crate::Atom::from("custom-future-term"), crate::TermFormExtended::Long, false),
            Some("future")
        );

        let locale2 = Locale::parse(json).expect("Locale::parse should auto-detect XmlJSON");
        assert_eq!(locale, locale2);
    }

    #[test]
    fn test_xml_json_malformed_does_not_panic() {
        assert!(xml_json_to_xml("{bad json").is_err());
        assert!(xml_json_to_xml("[]").is_err());
        assert!(xml_json_to_xml(r#"{"name": 123}"#).is_err());
        assert!(xml_json_to_xml(r#"{"attrs": {}}"#).is_err());
    }
}
