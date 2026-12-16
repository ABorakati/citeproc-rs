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

/// Returns `true` when `fragment` needs no HTML tag stripping, entity decoding, or HTML5 input
/// normalization and can pass directly through `options.plain`.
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
    if !crate::simd::french_orthography_needs_edit(s) {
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

/// HTML5 C1 control character replacement table (0x80..=0x9F).
const HTML5_C1_TABLE: [char; 32] = [
    '\u{20AC}', '\u{0081}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008D}', '\u{017D}', '\u{008F}',
    '\u{0090}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}', '\u{009D}', '\u{017E}', '\u{0178}',
];

#[inline]
fn html5_numeric_char(codepoint: u32) -> char {
    if codepoint == 0 {
        '\u{FFFD}'
    } else if (0x80..=0x9F).contains(&codepoint) {
        HTML5_C1_TABLE[(codepoint - 0x80) as usize]
    } else if (0xD800..=0xDFFF).contains(&codepoint) || codepoint > 0x10_FFFF {
        '\u{FFFD}'
    } else {
        char::from_u32(codepoint).unwrap_or('\u{FFFD}')
    }
}

fn decode_named_entity(name: &str) -> Option<&'static str> {
    Some(match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => "\u{00A0}",
        "iexcl" => "\u{00A1}",
        "cent" => "\u{00A2}",
        "pound" => "\u{00A3}",
        "curren" => "\u{00A4}",
        "yen" => "\u{00A5}",
        "brvbar" => "\u{00A6}",
        "sect" => "\u{00A7}",
        "uml" => "\u{00A8}",
        "copy" => "\u{00A9}",
        "ordf" => "\u{00AA}",
        "laquo" => "\u{00AB}",
        "not" => "\u{00AC}",
        "shy" => "\u{00AD}",
        "reg" => "\u{00AE}",
        "macr" => "\u{00AF}",
        "deg" => "\u{00B0}",
        "plusmn" => "\u{00B1}",
        "sup2" => "\u{00B2}",
        "sup3" => "\u{00B3}",
        "acute" => "\u{00B4}",
        "micro" => "\u{00B5}",
        "para" => "\u{00B6}",
        "middot" => "\u{00B7}",
        "cedil" => "\u{00B8}",
        "sup1" => "\u{00B9}",
        "ordm" => "\u{00BA}",
        "raquo" => "\u{00BB}",
        "frac14" => "\u{00BC}",
        "frac12" => "\u{00BD}",
        "frac34" => "\u{00BE}",
        "iquest" => "\u{00BF}",
        "Agrave" => "\u{00C0}",
        "Aacute" => "\u{00C1}",
        "Acirc" => "\u{00C2}",
        "Atilde" => "\u{00C3}",
        "Auml" => "\u{00C4}",
        "Aring" => "\u{00C5}",
        "AElig" => "\u{00C6}",
        "Ccedil" => "\u{00C7}",
        "Egrave" => "\u{00C8}",
        "Eacute" => "\u{00C9}",
        "Ecirc" => "\u{00CA}",
        "Euml" => "\u{00CB}",
        "Igrave" => "\u{00CC}",
        "Iacute" => "\u{00CD}",
        "Icirc" => "\u{00CE}",
        "Iuml" => "\u{00CF}",
        "ETH" => "\u{00D0}",
        "Ntilde" => "\u{00D1}",
        "Ograve" => "\u{00D2}",
        "Oacute" => "\u{00D3}",
        "Ocirc" => "\u{00D4}",
        "Otilde" => "\u{00D5}",
        "Ouml" => "\u{00D6}",
        "times" => "\u{00D7}",
        "Oslash" => "\u{00D8}",
        "Ugrave" => "\u{00D9}",
        "Uacute" => "\u{00DA}",
        "Ucirc" => "\u{00DB}",
        "Uuml" => "\u{00DC}",
        "Yacute" => "\u{00DD}",
        "THORN" => "\u{00DE}",
        "szlig" => "\u{00DF}",
        "agrave" => "\u{00E0}",
        "aacute" => "\u{00E1}",
        "acirc" => "\u{00E2}",
        "atilde" => "\u{00E3}",
        "auml" => "\u{00E4}",
        "aring" => "\u{00E5}",
        "aelig" => "\u{00E6}",
        "ccedil" => "\u{00E7}",
        "egrave" => "\u{00E8}",
        "eacute" => "\u{00E9}",
        "ecirc" => "\u{00EA}",
        "euml" => "\u{00EB}",
        "igrave" => "\u{00EC}",
        "iacute" => "\u{00ED}",
        "icirc" => "\u{00EE}",
        "iuml" => "\u{00EF}",
        "eth" => "\u{00F0}",
        "ntilde" => "\u{00F1}",
        "ograve" => "\u{00F2}",
        "oacute" => "\u{00F3}",
        "ocirc" => "\u{00F4}",
        "otilde" => "\u{00F5}",
        "ouml" => "\u{00F6}",
        "divide" => "\u{00F7}",
        "oslash" => "\u{00F8}",
        "ugrave" => "\u{00F9}",
        "uacute" => "\u{00FA}",
        "ucirc" => "\u{00FB}",
        "uuml" => "\u{00FC}",
        "yacute" => "\u{00FD}",
        "thorn" => "\u{00FE}",
        "yuml" => "\u{00FF}",
        "OElig" => "\u{0152}",
        "oelig" => "\u{0153}",
        "Scaron" => "\u{0160}",
        "scaron" => "\u{0161}",
        "Yuml" => "\u{0178}",
        "fnof" => "\u{0192}",
        "circ" => "\u{02C6}",
        "tilde" => "\u{02DC}",
        "Alpha" => "\u{0391}",
        "Beta" => "\u{0392}",
        "Gamma" => "\u{0393}",
        "Delta" => "\u{0394}",
        "Epsilon" => "\u{0395}",
        "Zeta" => "\u{0396}",
        "Eta" => "\u{0397}",
        "Theta" => "\u{0398}",
        "Iota" => "\u{0399}",
        "Kappa" => "\u{039A}",
        "Lambda" => "\u{039B}",
        "Mu" => "\u{039C}",
        "Nu" => "\u{039D}",
        "Xi" => "\u{039E}",
        "Omicron" => "\u{039F}",
        "Pi" => "\u{03A0}",
        "Rho" => "\u{03A1}",
        "Sigma" => "\u{03A3}",
        "Tau" => "\u{03A4}",
        "Upsilon" => "\u{03A5}",
        "Phi" => "\u{03A6}",
        "Chi" => "\u{03A7}",
        "Psi" => "\u{03A8}",
        "Omega" => "\u{03A9}",
        "alpha" => "\u{03B1}",
        "beta" => "\u{03B2}",
        "gamma" => "\u{03B3}",
        "delta" => "\u{03B4}",
        "epsilon" => "\u{03B5}",
        "zeta" => "\u{03B6}",
        "eta" => "\u{03B7}",
        "theta" => "\u{03B8}",
        "iota" => "\u{03B9}",
        "kappa" => "\u{03BA}",
        "lambda" => "\u{03BB}",
        "mu" => "\u{03BC}",
        "nu" => "\u{03BD}",
        "xi" => "\u{03BE}",
        "omicron" => "\u{03BF}",
        "pi" => "\u{03C0}",
        "rho" => "\u{03C1}",
        "sigmaf" => "\u{03C2}",
        "sigma" => "\u{03C3}",
        "tau" => "\u{03C4}",
        "upsilon" => "\u{03C5}",
        "phi" => "\u{03C6}",
        "chi" => "\u{03C7}",
        "psi" => "\u{03C8}",
        "omega" => "\u{03C9}",
        "ensp" => "\u{2002}",
        "emsp" => "\u{2003}",
        "thinsp" => "\u{2009}",
        "zwnj" => "\u{200C}",
        "zwj" => "\u{200D}",
        "lrm" => "\u{200E}",
        "rlm" => "\u{200F}",
        "ndash" => "\u{2013}",
        "mdash" => "\u{2014}",
        "lsquo" => "\u{2018}",
        "rsquo" => "\u{2019}",
        "sbquo" => "\u{201A}",
        "ldquo" => "\u{201C}",
        "rdquo" => "\u{201D}",
        "bdquo" => "\u{201E}",
        "dagger" => "\u{2020}",
        "Dagger" => "\u{2021}",
        "bull" => "\u{2022}",
        "hellip" => "\u{2026}",
        "permil" => "\u{2030}",
        "prime" => "\u{2032}",
        "Prime" => "\u{2033}",
        "lsaquo" => "\u{2039}",
        "rsaquo" => "\u{203A}",
        "oline" => "\u{203E}",
        "frasl" => "\u{2044}",
        "euro" => "\u{20AC}",
        "trade" => "\u{2122}",
        "larr" => "\u{2190}",
        "uarr" => "\u{2191}",
        "rarr" => "\u{2192}",
        "darr" => "\u{2193}",
        "harr" => "\u{2194}",
        "part" => "\u{2202}",
        "empty" => "\u{2205}",
        "nabla" => "\u{2207}",
        "isin" => "\u{2208}",
        "notin" => "\u{2209}",
        "ni" => "\u{220B}",
        "prod" => "\u{220F}",
        "sum" => "\u{2211}",
        "minus" => "\u{2212}",
        "radic" => "\u{221A}",
        "prop" => "\u{221D}",
        "infin" => "\u{221E}",
        "ang" => "\u{2220}",
        "and" => "\u{2227}",
        "or" => "\u{2228}",
        "cap" => "\u{2229}",
        "cup" => "\u{222A}",
        "int" => "\u{222B}",
        "there4" => "\u{2234}",
        "sim" => "\u{223C}",
        "cong" => "\u{2245}",
        "asymp" => "\u{2248}",
        "ne" => "\u{2260}",
        "equiv" => "\u{2261}",
        "le" => "\u{2264}",
        "ge" => "\u{2265}",
        "sub" => "\u{2282}",
        "sup" => "\u{2283}",
        "nsub" => "\u{2284}",
        "sube" => "\u{2286}",
        "supe" => "\u{2287}",
        "oplus" => "\u{2295}",
        "otimes" => "\u{2297}",
        "perp" => "\u{22A5}",
        "sdot" => "\u{22C5}",
        "lceil" => "\u{2308}",
        "rceil" => "\u{2309}",
        "lfloor" => "\u{230A}",
        "rfloor" => "\u{230B}",
        "lang" => "\u{2329}",
        "rang" => "\u{232A}",
        "loz" => "\u{25CA}",
        "spades" => "\u{2660}",
        "clubs" => "\u{2663}",
        "hearts" => "\u{2665}",
        "diams" => "\u{2666}",
        _ => return None,
    })
}

fn try_decode_entity(bytes: &[u8], start: usize) -> Option<(usize, char, Option<&'static str>)> {
    // `bytes[start] == b'&'`
    let rest = &bytes[start + 1..];
    if rest.starts_with(b"#") {
        let (is_hex, dig_start) = match rest.get(1) {
            Some(b'x' | b'X') => (true, 2),
            _ => (false, 1),
        };
        let mut idx = dig_start;
        let mut val: u32 = 0;
        let mut any_digit = false;
        while idx < rest.len() {
            let b = rest[idx];
            let digit = if is_hex {
                match b {
                    b'0'..=b'9' => Some((b - b'0') as u32),
                    b'a'..=b'f' => Some((b - b'a' + 10) as u32),
                    b'A'..=b'F' => Some((b - b'A' + 10) as u32),
                    _ => None,
                }
            } else {
                match b {
                    b'0'..=b'9' => Some((b - b'0') as u32),
                    _ => None,
                }
            };
            let Some(d) = digit else { break };
            any_digit = true;
            let base = if is_hex { 16 } else { 10 };
            if val <= 0x10_FFFF {
                val = val.saturating_mul(base).saturating_add(d);
            }
            idx += 1;
        }
        if !any_digit {
            return None;
        }
        if rest.get(idx) == Some(&b';') {
            idx += 1;
        }
        return Some((start + 1 + idx, html5_numeric_char(val), None));
    }

    if !rest.first().map_or(false, u8::is_ascii_alphabetic) {
        return None;
    }
    let max_len = rest.len().min(32);
    let mut name_end = 0;
    while name_end < max_len && rest[name_end].is_ascii_alphanumeric() {
        name_end += 1;
    }
    if rest.get(name_end) == Some(&b';') {
        if let Ok(name) = core::str::from_utf8(&rest[..name_end]) {
            if let Some(rep) = decode_named_entity(name) {
                return Some((start + 1 + name_end + 1, '\0', Some(rep)));
            }
        }
    } else if !rest.get(name_end).map_or(false, |&b| b == b'=') {
        if let Ok(name) = core::str::from_utf8(&rest[..name_end]) {
            if matches!(name, "amp" | "lt" | "gt" | "quot" | "copy" | "reg") {
                if let Some(rep) = decode_named_entity(name) {
                    return Some((start + 1 + name_end, '\0', Some(rep)));
                }
            }
        }
    }
    None
}

#[inline]
fn skip_tag_end(bytes: &[u8], mut pos: usize) -> usize {
    let mut quote: u8 = 0;
    while pos < bytes.len() {
        let b = bytes[pos];
        pos += 1;
        if quote != 0 {
            if b == quote {
                quote = 0;
            }
        } else if b == b'\'' || b == b'"' {
            quote = b;
        } else if b == b'>' {
            break;
        }
    }
    pos
}

#[inline]
fn flush_text_run(buf: &mut String, out: &mut String, options: &IngestOptions) {
    if !buf.is_empty() {
        out.push_str(&options.plain(buf));
        buf.clear();
    }
}

pub fn micro_html_to_string(fragment: &str, options: &IngestOptions) -> String {
    if is_plain_html5_text(fragment) {
        if fragment.is_empty() {
            return String::new();
        }
        return options.plain(fragment).into_owned();
    }

    let s = fragment.strip_prefix('\u{FEFF}').unwrap_or(fragment);
    let bytes = s.as_bytes();
    let mut out = String::new();
    let mut buf = String::new();
    let mut i = 0;
    let mut run_start = 0;

    while i < bytes.len() {
        match bytes[i] {
            b'<' => {
                if run_start < i {
                    buf.push_str(&s[run_start..i]);
                }
                let rest = &bytes[i..];
                if rest.starts_with(b"<!--") {
                    flush_text_run(&mut buf, &mut out, options);
                    if rest.starts_with(b"<!-->") {
                        i += 5;
                    } else if rest.starts_with(b"<!--->") {
                        i += 6;
                    } else if let Some(rel_end) = rest[4..].windows(3).position(|w| w == b"-->") {
                        i += 4 + rel_end + 3;
                    } else {
                        i = bytes.len();
                    }
                    run_start = i;
                } else if rest.starts_with(b"<![CDATA[") {
                    flush_text_run(&mut buf, &mut out, options);
                    if let Some(rel_end) = rest[9..].windows(3).position(|w| w == b"]]>") {
                        i += 9 + rel_end + 3;
                    } else {
                        i = bytes.len();
                    }
                    run_start = i;
                } else if rest.starts_with(b"<!") || rest.starts_with(b"<?") {
                    flush_text_run(&mut buf, &mut out, options);
                    if let Some(rel_end) = rest[2..].iter().position(|&b| b == b'>') {
                        i += 2 + rel_end + 1;
                    } else {
                        i = bytes.len();
                    }
                    run_start = i;
                } else if rest.starts_with(b"</") {
                    flush_text_run(&mut buf, &mut out, options);
                    if let Some(&b) = rest.get(2) {
                        if b.is_ascii_alphabetic() {
                            i = skip_tag_end(bytes, i + 3);
                        } else if b == b'>' {
                            i += 3;
                        } else if let Some(rel_end) = rest[2..].iter().position(|&ch| ch == b'>') {
                            i += 2 + rel_end + 1;
                        } else {
                            i = bytes.len();
                        }
                    } else {
                        buf.push_str("</");
                        i = bytes.len();
                    }
                    run_start = i;
                } else if rest.get(1).map_or(false, u8::is_ascii_alphabetic) {
                    flush_text_run(&mut buf, &mut out, options);
                    i = skip_tag_end(bytes, i + 2);
                    run_start = i;
                } else {
                    buf.push('<');
                    i += 1;
                    run_start = i;
                }
            }
            b'&' => {
                if run_start < i {
                    buf.push_str(&s[run_start..i]);
                }
                if let Some((next_i, ch, rep)) = try_decode_entity(bytes, i) {
                    match rep {
                        Some(r) => buf.push_str(r),
                        None => buf.push(ch),
                    }
                    i = next_i;
                } else {
                    buf.push('&');
                    i += 1;
                }
                run_start = i;
            }
            b'\r' => {
                if run_start < i {
                    buf.push_str(&s[run_start..i]);
                }
                buf.push('\n');
                i += if bytes.get(i + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                };
                run_start = i;
            }
            b'\0' => {
                if run_start < i {
                    buf.push_str(&s[run_start..i]);
                }
                buf.push('\u{FFFD}');
                i += 1;
                run_start = i;
            }
            _ => {
                i += 1;
            }
        }
    }

    if run_start < bytes.len() {
        buf.push_str(&s[run_start..]);
    }
    flush_text_run(&mut buf, &mut out, options);
    out
}

#[cfg(test)]
mod plain_text_tests {
    use super::*;

    #[test]
    fn micro_html_to_string_drops_tags() {
        let options = IngestOptions::default();
        assert_eq!(
            micro_html_to_string(
                r#"<i>Italic</i> and <span class="nocase">DNA</span> <sc>Sc</sc>"#,
                &options
            ),
            "Italic and DNA Sc"
        );
        assert_eq!(micro_html_to_string("Plain 'text'", &options), "Plain 'text'");
        assert_eq!(
            micro_html_to_string("Smith &amp; Jones", &options),
            "Smith & Jones"
        );
    }

    #[test]
    fn micro_html_to_string_handles_entities_comments_attrs_and_stray_lt() {
        let options = IngestOptions::default();
        assert_eq!(
            micro_html_to_string(r#"<a href="a>b">x &ndash; y</a> <!-- hidden -->"#, &options),
            "x \u{2013} y "
        );
        assert_eq!(
            micro_html_to_string("a < b &amp;&lt;&gt;&quot;&#60;&#x3E;&#x2019;", &options),
            "a < b &<>\"<>’"
        );
        assert_eq!(
            micro_html_to_string("\u{FEFF}a\r\nb\rc\0d", &options),
            "a\nb\nc\u{FFFD}d"
        );
        let strip = IngestOptions {
            strip_periods: true,
            ..Default::default()
        };
        assert_eq!(micro_html_to_string("<i>Dr.</i> Smith", &strip), "Dr Smith");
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
