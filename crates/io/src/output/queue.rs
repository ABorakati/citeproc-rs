// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! A port of citeproc-js's output queue: the blob tree (`CSL.Blob`, `CSL.NumericBlob`), the
//! punctuation pass `CSL.Output.Queue.adjust` and the renderer `CSL.Output.Queue.string` /
//! `renderBlobs`.
//!
//! Every function names the citeproc-js function it copies and the lines of
//! `citeproc_commonjs.js` (1.4.63) it follows, as `JS:<lines>`.
//!
//! # Blob dump schema (`CITEPROC_BLOB_DUMP=<path>`)
//!
//! When the environment variable is set, `Markup` appends one JSON line per render:
//!
//! ```text
//! {"pre": TREE, "post": TREE, "out": "<rendered string>"}
//! TREE = {"blobs": "<text>" | [TREE, ...], "prefix": "", "suffix": "", "delimiter": "",
//!         "decorations": [["@font-style","italic"], ...], "num": 12}   // "num" only on numeric blobs
//! ```
//!
//! `pre` is the tree after the flip-flop pass and `purgeEmptyBlobs`, before `upward`; `post` is
//! the tree after `fix`. `out` is the rendered string. The JS dump prints the same shape.

use crate::output::links::Link;
use crate::output::{FormatCmd, LocalizedQuotes};
use crate::String;
use csl::DisplayMode;

// ---------------------------------------------------------------------------------------------
// Data
// ---------------------------------------------------------------------------------------------

/// `blob.blobs`: a string or an array of blobs. JS:18608-18650.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Text(String),
    Blobs(Vec<Blob>),
}

/// One entry of a `decorations` list: `[name, value]` in citeproc-js. JS:4695-4720, 22140-22800.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decor {
    /// `@font-style`, `@font-variant`, `@font-weight`, `@text-decoration`, `@vertical-align`.
    Format(FormatCmd),
    /// `@quotes`: value `"true"` (outer, `inner == false`) or `"inner"`.
    Quotes {
        inner: bool,
        localized: Box<LocalizedQuotes>,
    },
    /// `@display`.
    Display(DisplayMode),
    /// `@URL` / `@DOI`: the blob's text is the link text.
    Link(Box<Link>),
    /// An HTML tag of field text (`<i>`, `<sup>` ...), not yet resolved against the enclosing
    /// decorations (`CSL.Util.FlipFlopper`, JS:21165-21732). Resolved to `Format` by the
    /// flip-flop pass.
    Tag(FormatCmd),
    /// A quote pair of field text, resolved to `Quotes` by the flip-flop pass. `inner` is the
    /// form the pair takes when no other quote surrounds it (`_nestingData[tag].outer`).
    TextQuote {
        inner: bool,
        localized: Box<LocalizedQuotes>,
    },
    /// `<span class="nodecor">`, resolved to `normal` decorations by the flip-flop pass.
    NoDecor,
    /// `<span class="nocase">`: protects its text from text-case, and leaves no blob behind
    /// once the flip-flop pass has run (JS:21700-21703).
    NoCase,
}

/// The fields of `CSL.NumericBlob` (JS:18669-18768) that are not shared with `CSL.Blob`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NumericInfo {
    /// `blob.num`.
    pub num: u64,
    /// `blob.type`: the formatter's output for 1, compared between neighbours (`checkNext`).
    pub kind: String,
    /// `blob.successor_prefix` / `range_prefix` / `splice_prefix`.
    pub successor_prefix: String,
    pub range_prefix: String,
    pub splice_prefix: String,
    /// `blob.suppress_splice_prefix`.
    pub suppress_splice_prefix: bool,
    /// `blob.status`.
    pub status: Status,
    /// `blob.UGLY_DELIMITER_SUPPRESS_HACK`.
    pub ugly_delimiter_suppress: bool,
    /// What the blob renders as: citeproc-js renders `formatter.format(num)` and never reads
    /// `blob.blobs` again, so the content as it was before `adjust` moved punctuation into it
    /// (filled in by [`snapshot_numeric`]).
    pub rendered: Option<Content>,
}

impl Default for NumericInfo {
    fn default() -> Self {
        NumericInfo {
            num: 0,
            kind: String::new(),
            successor_prefix: String::new(),
            range_prefix: String::new(),
            splice_prefix: String::new(),
            suppress_splice_prefix: false,
            status: Status::Start,
            ugly_delimiter_suppress: false,
            rendered: None,
        }
    }
}

/// `CSL.START`, `CSL.END`, `CSL.SEEN`, `CSL.SUCCESSOR`, `CSL.SUCCESSOR_OF_SUCCESSOR`,
/// `CSL.SUPPRESS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Start,
    End,
    Seen,
    Successor,
    SuccessorOfSuccessor,
    Suppress,
}

/// Which of the descendants of a blob see its decorations in their `alldecor`, the list
/// `state.normalDecorIsOrphan` reads (JS:4769-4796). `CSL.Blob.prototype.push` copies the
/// parent's `alldecor` onto the child when the child is pushed (JS:18646-18653), so a blob that
/// is made before the level it ends up in only knows the levels that existed then.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DecorScope {
    /// A level opened by `openLevel` before its content is made: every descendant sees it.
    #[default]
    Descendants,
    /// A level the already built children are pushed into (`ETAL-L`, JS:12777-12786): only
    /// its direct children see it.
    Children,
    /// The wrapper `append(blob, token)` makes around a finished blob (`new CSL.Blob(blob,
    /// token)`, JS:5314, 5380, 18635-18641): nothing is pushed into it, so no descendant sees it.
    /// Used for the cs:names and cs:name wrappers (JS:12130, 13665-13666).
    Wrapper,
}

/// A `CSL.Blob` or `CSL.NumericBlob`. JS:18608-18768.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blob {
    pub content: Content,
    /// `strings.prefix`
    pub prefix: String,
    /// `strings.suffix`
    pub suffix: String,
    /// `strings.delimiter`
    pub delimiter: String,
    /// `decorations`, in the order of the JS token (innermost first when rendering).
    pub decorations: Vec<Decor>,
    /// Set on a `CSL.NumericBlob` whose `num` is a number (`"number" === typeof blob.num`).
    pub num: Option<Box<NumericInfo>>,
    /// `strings.first_blob`: the blob whose rendered length is the `offset` of a bibliography
    /// entry (JS:5420, 5490).
    pub first_blob: bool,
    /// The leading terminal punctuation `Queue.append` moved from the text (JS:5336-5347). It
    /// joins `prefix` after the token's own prefix (see [`Blob::settle_lead`]).
    pub lead: String,
    /// A leaf made by `Queue.append` whose `blobs` array holds the `processTags` children of a
    /// string with tags or quotes (set by `ingest`), as opposed to a level opened with
    /// `openLevel`. `checkNestedBrace` only touches the affixes of levels.
    pub rich_leaf: bool,
    /// Which descendants see `decorations` (see [`DecorScope`]).
    pub scope: DecorScope,
}

impl Blob {
    /// A leaf holding `text` and nothing else.
    pub fn text<S: Into<String>>(text: S) -> Blob {
        Blob {
            content: Content::Text(text.into()),
            prefix: String::new(),
            suffix: String::new(),
            delimiter: String::new(),
            decorations: Vec::new(),
            num: None,
            first_blob: false,
            lead: String::new(),
            rich_leaf: false,
            scope: DecorScope::Descendants,
        }
    }

    /// A level holding `children`.
    pub fn level(children: Vec<Blob>) -> Blob {
        Blob {
            content: Content::Blobs(children),
            prefix: String::new(),
            suffix: String::new(),
            delimiter: String::new(),
            decorations: Vec::new(),
            num: None,
            first_blob: false,
            lead: String::new(),
            rich_leaf: false,
            scope: DecorScope::Descendants,
        }
    }

    pub fn is_leaf(&self) -> bool {
        matches!(self.content, Content::Text(_))
    }

    /// `!blob.blobs.length`: what `purgeEmptyBlobs` removes. JS:5753-5772.
    pub fn is_empty(&self) -> bool {
        match &self.content {
            Content::Text(t) => t.is_empty(),
            Content::Blobs(v) => v.is_empty(),
        }
    }

    pub fn children(&self) -> &[Blob] {
        match &self.content {
            Content::Blobs(v) => v,
            Content::Text(_) => &[],
        }
    }

    /// Joins `lead` to `prefix` (the token's prefix, then the moved punctuation).
    pub fn settle_lead(&mut self) {
        if !self.lead.is_empty() {
            let lead = std::mem::take(&mut self.lead);
            self.prefix.push_str(&lead);
        }
        if let Content::Blobs(v) = &mut self.content {
            for b in v {
                b.settle_lead();
            }
        }
    }

    /// The text of the whole subtree, as plain text, with prefixes and suffixes.
    pub fn flat_text(&self, out: &mut std::string::String) {
        out.push_str(&self.prefix);
        out.push_str(&self.lead);
        match &self.content {
            Content::Text(t) => out.push_str(t),
            Content::Blobs(v) => {
                for b in v {
                    b.flat_text(out);
                }
            }
        }
        out.push_str(&self.suffix);
    }
}

impl Decor {
    /// `[name, value]` of the JS decoration.
    pub fn name_value(&self) -> (&'static str, std::string::String) {
        match self {
            Decor::Format(cmd) | Decor::Tag(cmd) => match format_name_value(*cmd) {
                Some((n, v)) => (n, v.to_string()),
                None => ("@display", "".to_string()),
            },
            Decor::Quotes { inner, .. } => {
                ("@quotes", if *inner { "inner" } else { "true" }.to_string())
            }
            Decor::TextQuote { inner, .. } => {
                ("@quotes", if *inner { "inner" } else { "true" }.to_string())
            }
            Decor::Display(d) => (
                "@display",
                match d {
                    DisplayMode::Block => "block",
                    DisplayMode::LeftMargin => "left-margin",
                    DisplayMode::RightInline => "right-inline",
                    DisplayMode::Indent => "indent",
                }
                .to_string(),
            ),
            Decor::Link(link) => match link.as_ref() {
                Link::Url { .. } => ("@URL", "true".to_string()),
                Link::Id { .. } | Link::Doi { .. } => ("@DOI", "true".to_string()),
            },
            Decor::NoDecor => ("@class", "nodecor".to_string()),
            Decor::NoCase => ("@class", "nocase".to_string()),
        }
    }

    /// The position of the decoration's name in `CSL.FORMAT_KEY_SEQUENCE` (JS:1078-1086), which
    /// is the order of a token's decorations.
    pub fn sequence(&self) -> u8 {
        match self.name_value().0 {
            "@strip-periods" => 0,
            "@font-style" => 1,
            "@font-variant" => 2,
            "@font-weight" => 3,
            "@text-decoration" => 4,
            "@vertical-align" => 5,
            "@quotes" => 6,
            _ => 7,
        }
    }
}

pub fn format_name_value(cmd: FormatCmd) -> Option<(&'static str, &'static str)> {
    use FormatCmd::*;
    Some(match cmd {
        FontStyleItalic => ("@font-style", "italic"),
        FontStyleOblique => ("@font-style", "oblique"),
        FontStyleNormal => ("@font-style", "normal"),
        FontWeightBold => ("@font-weight", "bold"),
        FontWeightNormal => ("@font-weight", "normal"),
        FontWeightLight => ("@font-weight", "light"),
        FontVariantSmallCaps => ("@font-variant", "small-caps"),
        FontVariantNormal => ("@font-variant", "normal"),
        TextDecorationUnderline => ("@text-decoration", "underline"),
        TextDecorationNone => ("@text-decoration", "none"),
        VerticalAlignmentSuperscript => ("@vertical-align", "sup"),
        VerticalAlignmentSubscript => ("@vertical-align", "sub"),
        VerticalAlignmentBaseline => ("@vertical-align", "baseline"),
        DisplayBlock | DisplayIndent | DisplayLeftMargin | DisplayRightInline => return None,
    })
}

// ---------------------------------------------------------------------------------------------
// JSON dump
// ---------------------------------------------------------------------------------------------

pub(crate) fn json_str(out: &mut std::string::String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

impl Blob {
    /// The dump tree of this blob (see the module docs).
    pub fn write_json(&self, out: &mut std::string::String) {
        out.push_str("{\"blobs\":");
        match &self.content {
            Content::Text(t) => json_str(out, t),
            Content::Blobs(v) => {
                out.push('[');
                for (i, b) in v.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    b.write_json(out);
                }
                out.push(']');
            }
        }
        out.push_str(",\"prefix\":");
        json_str(out, &format!("{}{}", self.prefix, self.lead));
        out.push_str(",\"suffix\":");
        json_str(out, &self.suffix);
        out.push_str(",\"delimiter\":");
        json_str(out, &self.delimiter);
        out.push_str(",\"decorations\":[");
        for (i, d) in self.decorations.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let (n, v) = d.name_value();
            out.push('[');
            json_str(out, n);
            out.push(',');
            json_str(out, &v);
            out.push(']');
        }
        out.push(']');
        if let Some(n) = &self.num {
            out.push_str(&format!(",\"num\":{}", n.num));
        }
        out.push('}');
    }
}

// ---------------------------------------------------------------------------------------------
// Character tables. JS:5783-5864
// ---------------------------------------------------------------------------------------------

#[inline]
fn first(s: &str) -> Option<char> {
    let &b = s.as_bytes().first()?;
    if b < 0x80 {
        Some(b as char)
    } else {
        s.chars().next()
    }
}
#[inline]
fn last(s: &str) -> Option<char> {
    let &b = s.as_bytes().last()?;
    if b < 0x80 {
        Some(b as char)
    } else {
        s.chars().next_back()
    }
}
fn drop_first(s: &mut String) {
    if !s.is_empty() {
        s.remove(0);
    }
}
fn prepend(s: &mut String, c: &str) {
    s.insert_str(0, c);
}

const PUNCT_MASK: u64 = (1u64 << b'!')
    | (1u64 << b'?')
    | (1u64 << b'.')
    | (1u64 << b':')
    | (1u64 << b',')
    | (1u64 << b';');
const PUNCT_OR_ASCII_SPACE_MASK: u64 = PUNCT_MASK | (1u64 << b' ');
const SWAP_IN_MASK: u64 = (1u64 << b'!') | (1u64 << b'?') | (1u64 << b'.') | (1u64 << b',');
const SWAP_OUT_MASK: u64 = (1u64 << b':') | (1u64 << b',') | (1u64 << b';');

/// Maps ASCII `b'!'..=b'?'` (33..=63) to `0..=5` (`!`, `?`, `.`, `:`, `,`, `;`) or `6` (non-punct).
const PUNCT_IDX: [u8; 31] = [
    0, // 33 '!'
    6, 6, 6, 6, 6, 6, 6, 6, 6, 6, // 34..=43
    4, // 44 ','
    6, // 45 '-'
    2, // 46 '.'
    6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, // 47..=57
    3, // 58 ':'
    5, // 59 ';'
    6, 6, 6, // 60..=62
    1, // 63 '?'
];

#[inline]
fn punct_idx(c: char) -> usize {
    let u = (c as u32).wrapping_sub(b'!' as u32);
    if u < 31 {
        PUNCT_IDX[u as usize] as usize
    } else {
        6
    }
}

/// 6x6 lookup table for `LtoR_MAP[first][second]` indexed by `punct_idx` (`!`, `?`, `.`, `:`, `,`, `;`).
const LTOR_TABLE: [[Option<&'static str>; 6]; 6] = [
    // '!'
    [None, Some("!?"), Some("!"), Some("!"), Some("!,"), Some("!;")],
    // '?'
    [Some("?!"), None, Some("?"), Some("?"), Some("?,"), Some("?;")],
    // '.'
    [Some(".!"), Some(".?"), None, Some(".:"), Some(".,"), Some(".;")],
    // ':'
    [Some("!"), Some("?"), Some(":"), None, Some(":,"), Some(":;")],
    // ','
    [Some(",!"), Some(",?"), Some(",."), Some(",:"), None, Some(",;")],
    // ';'
    [Some("!"), Some("?"), Some(";"), Some(";"), Some(";,"), None],
];

/// `LtoR_MAP[first][second]` (JS:5800-5850), which `RtoL_MAP[second][first]` (JS:5865-5872)
/// mirrors.
#[inline]
fn ltor(first: char, second: char) -> Option<&'static str> {
    let r = punct_idx(first);
    let c = punct_idx(second);
    if r < 6 && c < 6 {
        LTOR_TABLE[r][c]
    } else {
        None
    }
}

/// `PUNCT[c]`: the keys of `LtoR_MAP`.
#[inline]
fn is_punct(c: Option<char>) -> bool {
    let Some(ch) = c else { return false };
    let code = ch as u32;
    code < 64 && ((PUNCT_MASK >> code) & 1) != 0
}
/// `PUNCT_OR_SPACE[c]`: also space and no-break space (JS:5854-5855).
#[inline]
fn is_punct_or_space(c: Option<char>) -> bool {
    let Some(ch) = c else { return false };
    let code = ch as u32;
    (code < 64 && ((PUNCT_OR_ASCII_SPACE_MASK >> code) & 1) != 0) || ch == '\u{a0}'
}
/// `SWAP_IN[c]`: the keys of `LtoR_MAP` not in `NO_SWAP_IN` (`;` and `:`).
#[inline]
fn is_swap_in(c: Option<char>) -> bool {
    let Some(ch) = c else { return false };
    let code = ch as u32;
    code < 64 && ((SWAP_IN_MASK >> code) & 1) != 0
}
/// `SWAP_OUT[c]`: the keys of `LtoR_MAP` not in `NO_SWAP_OUT` (`.`, `!` and `?`).
#[inline]
fn is_swap_out(c: Option<char>) -> bool {
    let Some(ch) = c else { return false };
    let code = ch as u32;
    code < 64 && ((SWAP_OUT_MASK >> code) & 1) != 0
}

// ---------------------------------------------------------------------------------------------
// Blob predicates. JS:5866-5985
// ---------------------------------------------------------------------------------------------

/// `blobIsNumber`. JS:5866-5868.
fn blob_is_number(blob: &Blob) -> bool {
    if blob.num.is_some() {
        return true;
    }
    match &blob.content {
        Content::Blobs(v) => v.len() == 1 && v[0].num.is_some(),
        Content::Text(_) => false,
    }
}

/// `blobEndsInNumber`. JS:5870-5882.
fn blob_ends_in_number(blob: &Blob) -> bool {
    if blob.num.is_some() {
        return true;
    }
    match &blob.content {
        Content::Blobs(v) => v.last().map_or(false, blob_ends_in_number),
        Content::Text(_) => false,
    }
}

/// `blobHasDecorations`. JS:5884-5901.
fn blob_has_decorations(blob: &Blob, include_quotes: bool) -> bool {
    blob.decorations.iter().any(|d| match d {
        Decor::Format(_) | Decor::Tag(_) | Decor::NoDecor | Decor::NoCase => true,
        Decor::Quotes { .. } | Decor::TextQuote { .. } => include_quotes,
        Decor::Display(_) | Decor::Link(_) => false,
    })
}

/// `blobHasDescendantQuotes`. JS:5903-5917.
fn blob_has_descendant_quotes(blob: &Blob) -> bool {
    if blob
        .decorations
        .iter()
        .any(|d| matches!(d, Decor::Quotes { .. } | Decor::TextQuote { .. }))
    {
        return true;
    }
    match &blob.content {
        Content::Blobs(v) => v.last().map_or(false, blob_has_descendant_quotes),
        Content::Text(_) => false,
    }
}

/// `blobHasDescendantMergingPunctuation`. JS:5919-5936.
fn blob_has_descendant_merging_punctuation(parent_char: char, blob: &Blob) -> bool {
    let mut child_char = last(&blob.suffix);
    if child_char.is_none() {
        if let Content::Text(t) = &blob.content {
            child_char = last(t);
        }
    }
    if let Some(c) = child_char {
        if let Some(merged) = ltor(c, parent_char) {
            // `RtoL_MAP[parentChar][childChar]` is `LtoR_MAP[childChar][parentChar]`.
            if merged.chars().count() == 1 {
                return true;
            }
        }
    }
    match &blob.content {
        Content::Blobs(v) => v
            .last()
            .map_or(false, |b| blob_has_descendant_merging_punctuation(parent_char, b)),
        Content::Text(_) => false,
    }
}

/// `matchLastChar`. JS:5938-5963.
fn match_last_char(blob: &Blob, chr: Option<char>) -> bool {
    if !is_punct(chr) {
        return false;
    }
    match &blob.content {
        Content::Text(t) => last(t) == chr,
        Content::Blobs(v) => match v.last() {
            Some(child) => match last(&child.suffix) {
                None => match_last_char(child, chr),
                Some(_) => last(&child.suffix) == chr,
            },
            None => false,
        },
    }
}

/// `mergeChars(First, first, Second, second, merge_right)`. JS:5965-6020.
fn merge_chars(first_s: &mut String, second_s: &mut String, merge_right: bool) {
    let first_char = last(first_s);
    let second_char = first(second_s);
    if first_char == second_char {
        // isDuplicate: cull() (cullLeft when merging right, otherwise cullRight)
        if merge_right {
            first_s.pop();
        } else {
            drop_first(second_s);
        }
        return;
    }
    if merge_right {
        // matchOnLeft: LtoR_MAP[firstChar]
        if let Some(fc) = first_char.filter(|c| is_punct(Some(*c))) {
            // mergeToRight
            match second_char.and_then(|sc| ltor(fc, sc)) {
                Some(chr) => {
                    first_s.pop();
                    drop_first(second_s);
                    prepend(second_s, chr);
                }
                None => {
                    let mut buf = [0u8; 4];
                    prepend(second_s, fc.encode_utf8(&mut buf));
                    first_s.pop();
                }
            }
        }
    } else if let Some(sc) = second_char.filter(|c| is_punct(Some(*c))) {
        // matchOnRight: RtoL_MAP[secondChar]; mergeToLeft
        match first_char.and_then(|fc| ltor(fc, sc)) {
            Some(chr) => {
                first_s.pop();
                drop_first(second_s);
                first_s.push_str(chr);
            }
            None => {
                first_s.push(sc);
                drop_first(second_s);
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Adjust. JS:5753-6342
// ---------------------------------------------------------------------------------------------

/// `new CSL.Output.Queue.adjust(punctInQuote)` (JS:5781): the closure that holds `upward`,
/// `leftward`, `downward` and `fix`.
#[derive(Debug, Clone, Copy)]
pub struct Adjust {
    pub punct_in_quote: bool,
}

/// Keeps the content a numeric blob renders as, before `adjust` changes it (see
/// [`NumericInfo::rendered`]).
pub fn snapshot_numeric(blob: &mut Blob) {
    if let Some(info) = &mut blob.num {
        if info.rendered.is_none() {
            info.rendered = Some(blob.content.clone());
        }
        return;
    }
    if let Content::Blobs(v) = &mut blob.content {
        for b in v {
            snapshot_numeric(b);
        }
    }
}

/// `CSL.Output.Queue.purgeEmptyBlobs`. JS:5753-5772.
pub fn purge_empty_blobs(parent: &mut Blob) {
    if let Content::Blobs(v) = &mut parent.content {
        if v.is_empty() {
            return;
        }
        v.retain_mut(|b| {
            purge_empty_blobs(b);
            !b.is_empty()
        });
    }
}

impl Adjust {
    pub fn new(punct_in_quote: bool) -> Self {
        Adjust { punct_in_quote }
    }

    /// The calls of JS:7913-7922, 8244-8256 and 8959-8966 for one queue root:
    /// `upward`, `leftward`, `downward`, `fix` (`purgeEmptyBlobs` runs before them).
    pub fn run(&self, root: &mut Blob) {
        self.upward(root);
        self.leftward(root);
        self.downward(root);
        self.fix(root);
    }

    /// `upward`. JS:6022-6076.
    pub fn upward(&self, parent: &mut Blob) {
        match &parent.content {
            Content::Text(t) => {
                // Terminus if no blobs
                if !t.is_empty() {
                    let c = first(&parent.suffix);
                    if is_punct(c) && c == last(t) {
                        drop_first(&mut parent.suffix);
                    }
                }
                return;
            }
            Content::Blobs(v) if v.is_empty() => return,
            _ => {}
        }
        // back-to-front, bottom-first
        let parent_decorations = blob_has_decorations(parent, true);
        let Blob {
            content,
            prefix: p_prefix,
            suffix: p_suffix,
            delimiter: p_delim,
            ..
        } = parent;
        let kids = match content {
            Content::Blobs(v) => v,
            Content::Text(_) => return,
        };
        let n = kids.len();
        for i in (0..n).rev() {
            self.upward(&mut kids[i]);
            let child = &mut kids[i];
            if i == 0 {
                // Remove leading space on first-position child node prefix if there is a
                // trailing space on the node prefix above
                if last(p_prefix) == Some(' ') && first(&child.prefix) == Some(' ') {
                    drop_first(&mut child.prefix);
                }
                // Migrate leading punctuation or space on a first-position prefix upward
                let child_char = first(&child.prefix);
                if !parent_decorations && is_punct_or_space(child_char) && p_prefix.is_empty() {
                    p_prefix.push(child_char.unwrap());
                    drop_first(&mut child.prefix);
                }
            }
            if i == n - 1 {
                // Migrate trailing space ONLY on a last-position suffix upward, controlling
                // for duplicates
                let child_char = last(&child.suffix);
                if !parent_decorations && child_char == Some(' ') {
                    if first(p_suffix) != child_char {
                        p_suffix.insert(0, ' ');
                    }
                    child.suffix.pop();
                }
            }
            if !p_delim.is_empty() && i > 0 {
                // Remove leading space on mid-position child node prefix if there is a trailing
                // space on delimiter above
                if is_punct_or_space(last(p_delim)) && last(p_delim) == first(&child.prefix) {
                    drop_first(&mut child.prefix);
                }
            }
        }
    }

    /// `leftward`. JS:6078-6119.
    pub fn leftward(&self, parent: &mut Blob) {
        let delim_empty = parent.delimiter.is_empty();
        let kids = match &mut parent.content {
            Content::Blobs(v) if !v.is_empty() => v,
            _ => return,
        };
        let n = kids.len();
        for i in (0..n).rev() {
            self.leftward(&mut kids[i]);
            if i < n - 1 && delim_empty {
                let (left, right) = kids.split_at_mut(i + 1);
                let child = &mut left[i];
                let sibling = &mut right[0];
                let sibling_char = first(&sibling.prefix);
                let has_decorations =
                    blob_has_decorations(child, false) || blob_has_decorations(sibling, false);
                if !has_decorations && is_punct(sibling_char) {
                    let suffix_and_prefix_match = sibling_char == last(&child.suffix);
                    let suffix_and_field_match = child.suffix.is_empty()
                        && matches!(&child.content, Content::Text(t) if last(t) == sibling_char);
                    if !suffix_and_prefix_match && !suffix_and_field_match {
                        merge_chars(&mut child.suffix, &mut sibling.prefix, false);
                    } else {
                        drop_first(&mut sibling.prefix);
                    }
                }
            }
        }
    }

    /// `downward`. JS:6121-6264.
    pub fn downward(&self, parent: &mut Blob) {
        match &parent.content {
            Content::Text(t) => {
                // Terminus if no blobs
                if !t.is_empty() {
                    let c = first(&parent.suffix);
                    if is_punct(c) && c == last(t) {
                        drop_first(&mut parent.suffix);
                    }
                }
                return;
            }
            Content::Blobs(v) if v.is_empty() => return,
            _ => {}
        }
        let Blob {
            content,
            suffix: p_suffix,
            delimiter: p_delim,
            ..
        } = &mut *parent;
        let kids = match content {
            Content::Blobs(v) => v,
            Content::Text(_) => return,
        };
        let n = kids.len();
        // If there is a leading swappable character on delimiter, copy it to suffixes
        if let Some(delim_char) = first(p_delim).filter(|c| is_punct(Some(*c))) {
            for i in (0..n - 1).rev() {
                let child = &mut kids[i];
                if last(&child.suffix) != Some(delim_char) {
                    child.suffix.push(delim_char);
                }
            }
            drop_first(p_delim);
        }
        // back-to-front, top-first
        for i in (0..n).rev() {
            let child_decorations = blob_has_decorations(&kids[i], true);
            let child_is_number = blob_is_number(&kids[i]);

            if i == n - 1 {
                let child = &mut kids[i];
                let parent_char = first(p_suffix);
                let mut allow_migration = false;
                if is_punct(parent_char) {
                    allow_migration =
                        blob_has_descendant_merging_punctuation(parent_char.unwrap(), child);
                    if !allow_migration && self.punct_in_quote {
                        allow_migration = blob_has_descendant_quotes(child);
                    }
                }
                if allow_migration && is_punct(parent_char) && !blob_ends_in_number(child) {
                    match &mut child.content {
                        Content::Text(t) => merge_chars(t, p_suffix, false),
                        Content::Blobs(_) => merge_chars(&mut child.suffix, p_suffix, false),
                    }
                    if first(p_suffix) == Some('.') {
                        child.suffix.push('.');
                        drop_first(p_suffix);
                    }
                }
                if last(&child.suffix) == Some('\u{a0}') && first(p_suffix) == Some(' ') {
                    drop_first(p_suffix);
                }
                // More duplicates control
                if is_punct_or_space(first(&child.suffix)) {
                    if matches!(&child.content, Content::Text(t) if last(t) == first(&child.suffix))
                    {
                        // Remove parent punctuation of it duplicates the last character of a
                        // field
                        drop_first(&mut child.suffix);
                    }
                    if last(&child.suffix) == first(p_suffix) {
                        // Remove duplicate punctuation on child suffix
                        p_suffix.pop();
                    }
                }
                // Squash dupes: matchLastChar(parent, parent.strings.suffix.slice(0,1))
                let squash = {
                    let c = first(p_suffix);
                    if !is_punct(c) {
                        false
                    } else {
                        match kids.last() {
                            Some(child) => match last(&child.suffix) {
                                None => match_last_char(child, c),
                                Some(_) => last(&child.suffix) == c,
                            },
                            None => false,
                        }
                    }
                };
                if squash {
                    drop_first(p_suffix);
                }
            } else if !p_delim.is_empty() {
                // Remove trailing space on mid-position child node suffix if there is a leading
                // space on delimiter above
                let child = &mut kids[i];
                if is_punct_or_space(first(p_delim)) && first(p_delim) == last(&child.suffix) {
                    child.suffix.pop();
                }
            } else {
                // Otherwise it's a sibling. We don't care about moving spaces here, just
                // suppress a duplicate
                let (left, right) = kids.split_at_mut(i + 1);
                let child = &mut left[i];
                let sibling = &mut right[0];
                if !blob_is_number(child)
                    && !child_decorations
                    && is_punct_or_space(last(&child.suffix))
                    && last(&child.suffix) == first(&sibling.prefix)
                {
                    drop_first(&mut sibling.prefix);
                }
            }
            // If field content ends with swappable punctuation, suppress swappable punctuation
            // in style suffix.
            let child = &mut kids[i];
            if !child_is_number && !child_decorations && is_punct(first(&child.suffix)) {
                if let Content::Text(t) = &mut child.content {
                    merge_chars(t, &mut child.suffix, false);
                }
            }
            self.downward(&mut kids[i]);
        }
    }

    /// `swapToTheLeft`. JS:6266-6283.
    fn swap_to_the_left(child: &mut Blob) {
        let Blob {
            content, suffix, ..
        } = child;
        match content {
            Content::Text(t) => {
                while is_swap_in(first(suffix)) {
                    merge_chars(t, suffix, false);
                }
            }
            Content::Blobs(v) => {
                if let Some(lastchild) = v.last_mut() {
                    while is_swap_in(first(suffix)) {
                        merge_chars(&mut lastchild.suffix, suffix, false);
                    }
                }
            }
        }
    }

    /// `swapToTheRight`. JS:6284-6302.
    fn swap_to_the_right(child: &mut Blob) {
        let Blob {
            content, suffix, ..
        } = child;
        match content {
            Content::Text(t) => {
                while is_swap_out(last(t)) {
                    merge_chars(t, suffix, true);
                }
            }
            Content::Blobs(v) => {
                if let Some(lastchild) = v.last_mut() {
                    while is_swap_out(last(&lastchild.suffix)) {
                        merge_chars(&mut lastchild.suffix, suffix, true);
                    }
                }
            }
        }
    }

    /// `fix`. JS:6304-6337.
    pub fn fix(&self, parent: &mut Blob) -> Option<char> {
        let kids = match &mut parent.content {
            Content::Blobs(v) if !v.is_empty() => v,
            _ => return None,
        };
        let mut last_char = None;
        for child in kids.iter_mut() {
            let quote_swap = child
                .decorations
                .iter()
                .any(|d| matches!(d, Decor::Quotes { .. } | Decor::TextQuote { .. }));
            if quote_swap {
                if self.punct_in_quote {
                    Self::swap_to_the_left(child);
                } else {
                    Self::swap_to_the_right(child);
                }
            }
            last_char = self.fix(child);
            if let Content::Text(t) = &child.content {
                if !t.is_empty() {
                    last_char = last(t);
                }
            }
        }
        last_char
    }
}

// ---------------------------------------------------------------------------------------------
// Rendering. JS:5388-5751, 18724-18768
// ---------------------------------------------------------------------------------------------

/// The per-format part of rendering: `CSL.Output.Formats[mode].text_escape` and the
/// `@decoration/value` functions.
pub trait BlobRenderer {
    /// `text_escape` (JS:22160, 22298, 22383).
    fn escape(&self, s: &str) -> std::string::String;
    /// `state.fun.decorate[name][value]`: wraps the rendered string `s`.
    fn decorate(&self, d: &Decor, s: std::string::String) -> std::string::String;

    /// Appends escaped `s` directly into `out`.
    fn escape_into(&self, s: &str, out: &mut std::string::String) {
        if !s.is_empty() {
            out.push_str(&self.escape(s));
        }
    }

    /// Writes the opening markup for `d` into `out`, returning whether `d` produced an active
    /// wrapper that needs a matching `write_decor_close`.
    fn write_decor_open(&self, d: &Decor, out: &mut std::string::String) -> bool;

    /// Writes the closing markup for `d` into `out` when `opened` is `true`.
    fn write_decor_close(&self, d: &Decor, opened: bool, out: &mut std::string::String);
}

/// A `CSL.NumericBlob` waiting in the render list, with the decorations of its ancestors.
#[derive(Debug, Clone)]
pub struct NumItem {
    blob: Blob,
    ancestors: Vec<Decor>,
}

/// An entry of the array `Queue.string` returns: a rendered string or a numeric blob.
#[derive(Debug, Clone)]
pub enum Item {
    Str(std::string::String),
    Num(Box<NumItem>),
}

impl Item {
    fn is_truthy(&self) -> bool {
        match self {
            Item::Str(s) => !s.is_empty(),
            Item::Num(_) => true,
        }
    }
}

#[inline]
fn u16len(s: &str) -> usize {
    crate::simd::utf16_len(s)
}

/// `blob.status` bookkeeping of `CSL.NumericBlob.prototype.checkNext`. JS:18724-18755.
fn check_next(this: &mut NumItem, next: Option<&mut Item>, start: bool) {
    let info = this.blob.num.as_mut().unwrap();
    // The next blob, if it is a numeric blob (`"object" === typeof next`).
    let next_num: Option<&mut NumItem> = match next {
        Some(Item::Num(n)) => Some(&mut **n),
        _ => None,
    };
    if start {
        info.status = Status::Start;
        if let Some(next) = next_num {
            let ninfo = next.blob.num.as_mut().unwrap();
            if ninfo.num == info.num + 1 {
                ninfo.status = Status::Successor;
            } else {
                ninfo.status = Status::Seen;
            }
        }
        return;
    }
    let in_sequence = match &next_num {
        Some(n) => {
            let ni = n.blob.num.as_ref().unwrap();
            ni.num != 0 && info.kind == ni.kind && ni.num == info.num + 1
        }
        None => false,
    };
    if !in_sequence {
        if info.status == Status::SuccessorOfSuccessor {
            info.status = Status::End;
        }
        if let Some(next) = next_num {
            next.blob.num.as_mut().unwrap().status = Status::Seen;
        }
    } else {
        // next number is in the sequence
        let next = next_num.unwrap();
        let ninfo = next.blob.num.as_mut().unwrap();
        if info.status == Status::Start || info.status == Status::Seen {
            ninfo.status = Status::Successor;
        } else if info.status == Status::Successor || info.status == Status::SuccessorOfSuccessor {
            if !info.range_prefix.is_empty() {
                ninfo.status = Status::SuccessorOfSuccessor;
                info.status = Status::Suppress;
            } else {
                ninfo.status = Status::Successor;
            }
        }
    }
}

/// `CSL.NumericBlob.prototype.checkLast`. JS:18757-18766.
fn check_last(this: &mut NumItem, last: &Item) -> bool {
    let info = this.blob.num.as_mut().unwrap();
    let last_num = match last {
        Item::Num(n) => n.blob.num.as_ref().map(|i| i.num),
        Item::Str(_) => None,
    };
    let last_is_prev = last_num.map_or(false, |n| info.num >= 1 && n == info.num - 1);
    if info.status == Status::Seen || (!last_is_prev && info.status == Status::Successor) {
        info.status = Status::Successor;
        true
    } else {
        false
    }
}

/// An ancestor of the blob being rendered: its decorations and who sees them.
type Ancestor<'t> = (&'t [Decor], DecorScope);

/// The decoration lists in the `alldecor` of a blob whose ancestors are `anc` (nearest last):
/// what `CSL.Blob.prototype.push` copied from the levels the blob was pushed into
/// (JS:18646-18653).
fn visible_decorations<'a, 't: 'a>(
    anc: &'a [Ancestor<'t>],
) -> impl Iterator<Item = &'t [Decor]> + 'a {
    let n = anc.len();
    anc.iter().enumerate().filter_map(move |(i, (decor, scope))| match scope {
        DecorScope::Descendants => Some(*decor),
        DecorScope::Children if i + 1 == n => Some(*decor),
        DecorScope::Children | DecorScope::Wrapper => None,
    })
}

/// `CSL.Output.Queue.prototype.string` and `renderBlobs`: the render state of one render.
pub struct Queue<'r, R: BlobRenderer> {
    renderer: &'r R,
    /// `[state[state.tmp.area].opt.layout_decorations]`: decorations around the whole render.
    base: Vec<Decor>,
    /// `state.tmp.area === "citation"` (and not `just_looking`), the condition of JS:5632.
    in_citation: bool,
    /// `state.tmp.count_offset_characters`
    count_offset: bool,
    /// `state.tmp.offset_characters`
    offset_characters: usize,
    /// `registry.registry[id].offset`, set when a `first_blob` ends.
    pub offset: Option<usize>,
}

fn roots_have_numeric(blobs: &[Blob]) -> bool {
    for b in blobs {
        if b.num.is_some() {
            return true;
        }
        if let Content::Blobs(children) = &b.content {
            if roots_have_numeric(children) {
                return true;
            }
        }
    }
    false
}

enum OpenedDecors {
    Small(u64),
    Large(Vec<bool>),
}

impl OpenedDecors {
    #[inline]
    fn set(&mut self, idx: usize) {
        match self {
            Self::Small(mask) => *mask |= 1u64 << idx,
            Self::Large(vec) => vec[idx] = true,
        }
    }

    #[inline]
    fn get(&self, idx: usize) -> bool {
        match self {
            Self::Small(mask) => ((*mask >> idx) & 1) != 0,
            Self::Large(vec) => vec[idx],
        }
    }
}

impl<'r, R: BlobRenderer> Queue<'r, R> {
    pub fn new(renderer: &'r R, base: Vec<Decor>, in_citation: bool) -> Self {
        Queue {
            renderer,
            base,
            in_citation,
            count_offset: false,
            offset_characters: 0,
            offset: None,
        }
    }

    /// Renders a whole queue: `output.string(state, queue)` followed by the final
    /// `renderBlobs` that the callers run on the items it leaves (JS:8366, 8985).
    pub fn render(&mut self, roots: &[Blob]) -> std::string::String {
        if !roots_have_numeric(roots) {
            #[cfg(debug_assertions)]
            let saved_offset = self.offset;
            self.count_offset = false;
            self.offset_characters = 0;
            let out = if roots.is_empty() {
                std::string::String::new()
            } else {
                let mut out = std::string::String::with_capacity(256);
                let mut anc: Vec<Ancestor> = Vec::with_capacity(16);
                self.stream_blobs(roots, "", &mut anc, &mut out);
                out
            };
            #[cfg(debug_assertions)]
            {
                let fast_offset = self.offset;
                self.offset = saved_offset;
                self.count_offset = false;
                self.offset_characters = 0;
                let mut anc: Vec<Ancestor> = Vec::new();
                let mut items = self.string(roots, None, &mut anc);
                let legacy_out = self.render_items(&mut items, "");
                assert_eq!(
                    (&out, fast_offset),
                    (&legacy_out, self.offset),
                    "streaming Queue::render parity mismatch"
                );
                self.offset = fast_offset;
            }
            return out;
        }
        let mut anc: Vec<Ancestor> = Vec::new();
        let mut items = self.string(roots, None, &mut anc);
        self.render_items(&mut items, "")
    }

    fn open_decors(
        &self,
        decs: &[Decor],
        own: &[Decor],
        anc: &[Ancestor],
        display_filter: Option<bool>,
        out: &mut std::string::String,
    ) -> OpenedDecors {
        let mut opened = if decs.len() <= 64 {
            OpenedDecors::Small(0)
        } else {
            OpenedDecors::Large(vec![false; decs.len()])
        };
        for (idx, d) in decs.iter().enumerate().rev() {
            let is_disp = matches!(d, Decor::Display(_));
            if let Some(want_disp) = display_filter {
                if is_disp != want_disp {
                    continue;
                }
            }
            if display_filter != Some(true) && self.is_orphan(own, anc, &[], d) {
                continue;
            }
            if self.renderer.write_decor_open(d, out) {
                opened.set(idx);
            }
        }
        opened
    }

    fn close_decors(
        &self,
        decs: &[Decor],
        opened: &OpenedDecors,
        display_filter: Option<bool>,
        out: &mut std::string::String,
    ) {
        for (idx, d) in decs.iter().enumerate() {
            if let Some(want_disp) = display_filter {
                if matches!(d, Decor::Display(_)) != want_disp {
                    continue;
                }
            }
            if opened.get(idx) {
                self.renderer.write_decor_close(d, true, out);
            }
        }
    }

    fn stream_blobs<'t>(
        &mut self,
        blobs: &'t [Blob],
        delim: &str,
        anc: &mut Vec<Ancestor<'t>>,
        out: &mut std::string::String,
    ) {
        let mut wrote_any = false;
        for blobjr_i in blobs.iter() {
            if blobjr_i.first_blob {
                self.count_offset = true;
            }
            let mut child_rendered = false;
            match &blobjr_i.content {
                Content::Text(text) => {
                    if !text.is_empty() {
                        let checkpoint = out.len();
                        if wrote_any && !delim.is_empty() {
                            self.renderer.escape_into(delim, out);
                        }
                        if !blobjr_i.prefix.is_empty() {
                            self.renderer.escape_into(&blobjr_i.prefix, out);
                        }
                        let decor_start = out.len();
                        let opened = if blobjr_i.decorations.is_empty() {
                            OpenedDecors::Small(0)
                        } else {
                            self.open_decors(
                                &blobjr_i.decorations,
                                &blobjr_i.decorations,
                                anc,
                                None,
                                out,
                            )
                        };
                        let escaped_start = out.len();
                        self.renderer.escape_into(text, out);
                        let escaped_end = out.len();
                        if !blobjr_i.decorations.is_empty() {
                            self.close_decors(&blobjr_i.decorations, &opened, None, out);
                        }
                        if out.len() == decor_start {
                            out.truncate(checkpoint);
                        } else {
                            if !blobjr_i.suffix.is_empty() {
                                self.renderer.escape_into(&blobjr_i.suffix, out);
                            }
                            if self.count_offset {
                                self.offset_characters += u16len(&out[escaped_start..escaped_end])
                                    + u16len(&blobjr_i.suffix)
                                    + u16len(&blobjr_i.prefix);
                            }
                            child_rendered = true;
                        }
                    }
                }
                Content::Blobs(children) if !children.is_empty() => {
                    let checkpoint = out.len();
                    if wrote_any && !delim.is_empty() {
                        self.renderer.escape_into(delim, out);
                    }
                    anc.push((&blobjr_i.decorations, blobjr_i.scope));
                    let has_decors = !blobjr_i.decorations.is_empty();
                    let has_display = has_decors
                        && blobjr_i
                            .decorations
                            .iter()
                            .any(|d| matches!(d, Decor::Display(_)));
                    let last_own = &children.last().unwrap().decorations;
                    let disp_opened = if has_display {
                        self.open_decors(&blobjr_i.decorations, last_own, anc, Some(true), out)
                    } else {
                        OpenedDecors::Small(0)
                    };
                    if !blobjr_i.prefix.is_empty() {
                        self.renderer.escape_into(&blobjr_i.prefix, out);
                    }
                    let inner_opened = if has_decors {
                        self.open_decors(&blobjr_i.decorations, last_own, anc, Some(false), out)
                    } else {
                        OpenedDecors::Small(0)
                    };
                    let inner_start = out.len();
                    self.stream_blobs(children, &blobjr_i.delimiter, anc, out);
                    anc.pop();
                    if out.len() == inner_start {
                        out.truncate(checkpoint);
                    } else {
                        if has_decors {
                            self.close_decors(&blobjr_i.decorations, &inner_opened, Some(false), out);
                        }
                        if !blobjr_i.suffix.is_empty() {
                            self.renderer.escape_into(&blobjr_i.suffix, out);
                        }
                        if has_display {
                            self.close_decors(&blobjr_i.decorations, &disp_opened, Some(true), out);
                        }
                        if self.count_offset
                            && (!blobjr_i.prefix.is_empty() || !blobjr_i.suffix.is_empty())
                        {
                            self.offset_characters +=
                                u16len(&blobjr_i.prefix) + u16len(&blobjr_i.suffix);
                        }
                        child_rendered = true;
                    }
                }
                Content::Blobs(_) => {}
            }
            if blobjr_i.first_blob {
                self.offset = Some(self.offset_characters);
                self.count_offset = false;
            }
            if child_rendered {
                if wrote_any && self.count_offset && !delim.is_empty() {
                    self.offset_characters += u16len(delim);
                }
                wrote_any = true;
            }
        }
    }

    /// The cluster fold of `getCitationCluster`: renders each cite root with `Queue.string`,
    /// joins the pieces with the cite's splice delimiter, and renders the result with
    /// `renderBlobs`. JS:8258-8366. `cites` holds, per cite in order, its roots (what
    /// `this.output.queue = [myblobs[pos]]` is) and its splice delimiter
    /// (`this.tmp.splice_delimiter`). The JS code that turns an empty composite into an error
    /// string, and the `suppress_decorations` handling, are not part of this port.
    pub fn render_cites(&mut self, cites: &[(Vec<Blob>, std::string::String)]) -> std::string::String {
        let mut objects: Vec<Item> = Vec::new();
        for (pos, (roots, splice)) in cites.iter().enumerate() {
            let mut anc: Vec<Ancestor> = Vec::new();
            let mut composite = self.string(roots, None, &mut anc);
            let mut buffer: Vec<Item> = Vec::new();
            // `buffer.length` is 0 here, so only the `else` branch of JS:8301-8318 can run.
            composite.reverse();
            if let Some(compie) = composite.pop() {
                buffer.push(compie);
            }
            // `llen` is fixed before the loop while `composite` shrinks inside it (JS:8321-8331).
            let llen = composite.len();
            for ppos in 0..llen {
                if let Some(Item::Str(s)) = composite.get(ppos) {
                    buffer.push(Item::Str(format!("{}{}", self.renderer.escape(splice), s)));
                    continue;
                }
                if let Some(compie) = composite.pop() {
                    buffer.push(compie);
                }
            }
            if buffer.len() > 1 && matches!(buffer[0], Item::Num(_)) {
                let s = self.render_items(&mut buffer, "");
                buffer = vec![Item::Str(s)];
            }
            if let Some(first) = buffer.first_mut() {
                match first {
                    Item::Str(s) => {
                        if pos > 0 {
                            s.insert_str(0, &self.renderer.escape(splice));
                        }
                    }
                    Item::Num(n) => {
                        n.blob.num.as_mut().unwrap().splice_prefix =
                            if pos > 0 { splice.as_str().into() } else { String::new() };
                    }
                }
            }
            objects.extend(buffer);
        }
        self.render_items(&mut objects, "")
    }

    /// `state.normalDecorIsOrphan`. JS:4769-4796. `own` is the blob's decorations as they sit in
    /// its `alldecor` (empty for a numeric blob), `anc` its ancestors, nearest last. The blob's
    /// `alldecor` holds the decorations of the ancestors that were there when it was pushed:
    /// see [`DecorScope`].
    fn is_orphan(&self, own: &[Decor], anc: &[Ancestor], extra: &[Decor], d: &Decor) -> bool {
        let (name, value) = d.name_value();
        if value != "normal" {
            return false;
        }
        let hit = |set: &[Decor]| {
            set.iter().any(|o| {
                let (n, v) = o.name_value();
                n == name && v != "normal"
            })
        };
        let used = hit(own)
            || visible_decorations(anc).any(|s| hit(s))
            || hit(extra)
            || hit(&self.base);
        !used
    }

    /// `CSL.Output.Queue.prototype.string`. JS:5388-5613.
    fn string<'t>(
        &mut self,
        blobs: &'t [Blob],
        blob: Option<&'t Blob>,
        anc: &mut Vec<Ancestor<'t>>,
    ) -> Vec<Item> {
        let mut ret: Vec<Item> = Vec::new();
        if blobs.is_empty() {
            return ret;
        }
        let blob_delimiter: &str = blob.map_or("", |b| b.delimiter.as_str());
        if blob.is_none() {
            self.count_offset = false;
            self.offset_characters = 0;
        }
        // `var blobjr` is function-scoped: after the loop it holds the last child.
        let blobjr = blobs.last().unwrap();
        for blobjr_i in blobs.iter() {
            if blobjr_i.first_blob {
                self.count_offset = true;
            }
            if blobjr_i.num.is_some() {
                // `"number" === typeof blobjr.num`: kept as an object until `renderBlobs`
                ret.push(Item::Num(Box::new(NumItem {
                    blob: blobjr_i.clone(),
                    ancestors: visible_decorations(anc).flat_map(|s| s.iter().cloned()).collect(),
                })));
            } else {
            match &blobjr_i.content {
                Content::Text(text) => {
                    if !text.is_empty() {
                        let mut b = self.renderer.escape(text);
                        let blen = if self.count_offset { u16len(&b) } else { 0 };
                        for d in &blobjr_i.decorations {
                            if self.is_orphan(&blobjr_i.decorations, anc, &[], d) {
                                continue;
                            }
                            b = self.renderer.decorate(d, b);
                        }
                        // because we will rip out portions of the output queue before
                        // rendering, group wrappers need to produce no output if they are found
                        // to be empty.
                        if !b.is_empty() {
                            if !blobjr_i.prefix.is_empty() || !blobjr_i.suffix.is_empty() {
                                let pre = self.renderer.escape(&blobjr_i.prefix);
                                let suf = self.renderer.escape(&blobjr_i.suffix);
                                let mut joined =
                                    std::string::String::with_capacity(pre.len() + b.len() + suf.len());
                                joined.push_str(&pre);
                                joined.push_str(&b);
                                joined.push_str(&suf);
                                b = joined;
                            }
                            ret.push(Item::Str(b));
                            if self.count_offset {
                                self.offset_characters +=
                                    blen + u16len(&blobjr_i.suffix) + u16len(&blobjr_i.prefix);
                            }
                        }
                    }
                }
                Content::Blobs(children) if !children.is_empty() => {
                    anc.push((&blobjr_i.decorations, blobjr_i.scope));
                    let mut addtoret = self.string(children, Some(blobjr_i), anc);
                    anc.pop();
                    if blob.is_some() {
                        // Patch up world-class weird bug in the ill-constructed code of mine.
                        if addtoret.len() > 1 && !blobjr_i.delimiter.is_empty() {
                            let mut number_seen = false;
                            for item in addtoret.iter_mut() {
                                match item {
                                    Item::Num(_) => number_seen = true,
                                    Item::Str(s) => {
                                        if number_seen {
                                            s.insert_str(0, &blobjr_i.delimiter);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    ret.append(&mut addtoret);
                }
                Content::Blobs(_) => {}
            }
            }
            if blobjr_i.first_blob {
                self.offset = Some(self.offset_characters);
                self.count_offset = false;
            }
        }

        // Provide delimiters on adjacent numeric blobs
        if ret.len() > 1 {
            for i in 0..ret.len() - 1 {
                let (a, b) = ret.split_at_mut(i + 1);
                if let (Item::Num(x), Item::Num(y)) = (&mut a[i], &mut b[0]) {
                    let yinfo = y.blob.num.as_mut().unwrap();
                    if !yinfo.ugly_delimiter_suppress {
                        x.blob.suffix.push_str(blob_delimiter);
                        yinfo.successor_prefix = String::new();
                        yinfo.ugly_delimiter_suppress = true;
                    }
                }
            }
        }

        let mut span_split = 0;
        for i in 0..ret.len() {
            if matches!(ret[i], Item::Str(_)) {
                span_split = i + 1;
                if i + 1 < ret.len() {
                    let (a, b) = ret.split_at_mut(i + 1);
                    if let (Item::Str(s), Item::Num(next)) = (&mut a[i], &mut b[0]) {
                        let ninfo = next.blob.num.as_mut().unwrap();
                        if !blob_delimiter.is_empty() && !ninfo.ugly_delimiter_suppress {
                            s.push_str(&self.renderer.escape(blob_delimiter));
                        }
                        // One bite of the apple
                        ninfo.ugly_delimiter_suppress = true;
                    }
                }
            }
        }
        if let Some(b) = blob {
            if !b.decorations.is_empty() || !b.suffix.is_empty() {
                span_split = ret.len();
            } else if !b.prefix.is_empty() {
                for i in 0..ret.len() {
                    if let Item::Num(n) = &mut ret[i] {
                        span_split = i;
                        if i == 0 {
                            let mut p = b.prefix.clone();
                            p.push_str(&n.blob.prefix);
                            n.blob.prefix = p;
                        }
                        break;
                    }
                }
            }
        }

        let rest = ret.split_off(span_split);
        let mut start_items = ret;
        let saved_statuses: Option<Vec<Status>> = if rest.is_empty()
            && start_items.iter().any(|item| matches!(item, Item::Num(_)))
        {
            Some(
                start_items
                    .iter()
                    .filter_map(|item| match item {
                        Item::Num(n) => Some(n.blob.num.as_ref().unwrap().status),
                        Item::Str(_) => None,
                    })
                    .collect(),
            )
        } else {
            None
        };
        let mut blobs_start = self.render_blobs(&mut start_items, blob_delimiter, blob);
        if blobs_start.is_truthy()
            && blob.map_or(false, |b| {
                !b.decorations.is_empty() || !b.suffix.is_empty() || !b.prefix.is_empty()
            })
        {
            let b = blob.unwrap();
            if let Item::Str(s) = &mut blobs_start {
                for d in &b.decorations {
                    if matches!(d, Decor::Display(_)) {
                        continue;
                    }
                    // JS:5549 checks the orphan with `blobjr`, the last child. (a numeric blob's
                    // `alldecor` does not hold its own decorations)
                    let own: &[Decor] = if blobjr.num.is_none() { &blobjr.decorations } else { &[] };
                    if self.is_orphan(own, anc, &[], d) {
                        continue;
                    }
                    let taken = std::mem::take(s);
                    *s = self.renderer.decorate(d, taken);
                }
                if !s.is_empty() {
                    *s = format!(
                        "{}{}{}",
                        self.renderer.escape(&b.prefix),
                        s,
                        self.renderer.escape(&b.suffix)
                    );
                    if self.count_offset {
                        self.offset_characters += u16len(&b.prefix) + u16len(&b.suffix);
                    }
                }
                for d in &b.decorations {
                    if matches!(d, Decor::Display(_)) {
                        let taken = std::mem::take(s);
                        *s = self.renderer.decorate(d, taken);
                    }
                }
            }
        }

        let blobs_end = rest;
        let mut out: Vec<Item>;
        if blobs_end.is_empty() && blobs_start.is_truthy() {
            out = vec![blobs_start];
        } else if !blobs_end.is_empty() && !blobs_start.is_truthy() {
            out = blobs_end;
        } else if blobs_start.is_truthy() && !blobs_end.is_empty() {
            out = vec![blobs_start];
            out.extend(blobs_end);
        } else {
            // both empty: `ret` keeps the items it had
            if let Some(statuses) = saved_statuses {
                let mut idx = 0;
                for item in start_items.iter_mut() {
                    if let Item::Num(n) = item {
                        n.blob.num.as_mut().unwrap().status = statuses[idx];
                        idx += 1;
                    }
                }
            }
            out = start_items;
        }
        out
    }

    /// `CSL.Output.Queue.prototype.renderBlobs`. JS:5624-5751. Returns the rendered string, or
    /// (JS:5632-5640) the lone numeric blob with its parent's strings and decorations.
    fn render_blobs(&mut self, blobs: &mut Vec<Item>, delim: &str, parent: Option<&Blob>) -> Item {
        if self.in_citation && blobs.len() == 1 && matches!(blobs[0], Item::Num(_)) {
            if let Some(parent) = parent {
                if let Some(Item::Num(n)) = blobs.pop() {
                    let mut n = *n;
                    let mut p = parent.prefix.clone();
                    p.push_str(&n.blob.prefix);
                    n.blob.prefix = p;
                    n.blob.suffix.push_str(&parent.suffix);
                    n.blob.decorations.extend(parent.decorations.iter().cloned());
                    return Item::Num(Box::new(n));
                }
            }
        }
        Item::Str(self.render_items(blobs, delim))
    }

    fn render_items(&mut self, blobs: &mut Vec<Item>, delim: &str) -> std::string::String {
        let len = blobs.len();
        let mut start = true;
        for pos in 0..len {
            if matches!(blobs[pos], Item::Num(_)) {
                let (a, b) = blobs.split_at_mut(pos + 1);
                if let Item::Num(this) = &mut a[pos] {
                    check_next(this, b.first_mut(), start);
                }
                start = false;
            } else if matches!(blobs.get(pos + 1), Some(Item::Num(n)) if !n.blob.num.as_ref().unwrap().splice_prefix.is_empty())
            {
                start = false;
            } else {
                start = true;
            }
        }
        // Fix last non-range join
        let mut doit = true;
        for pos in (1..len).rev() {
            if matches!(blobs[pos], Item::Num(_)) {
                let (a, b) = blobs.split_at_mut(pos);
                if let Item::Num(this) = &mut b[0] {
                    if doit && check_last(this, &a[pos - 1]) {
                        doit = false;
                    }
                }
            } else {
                doit = true;
            }
        }

        let mut ret = std::string::String::new();
        let mut use_delim = "";
        for pos in 0..len {
            if !ret.is_empty() {
                use_delim = delim;
            }
            match &blobs[pos] {
                Item::Str(s) => {
                    ret.push_str(&self.renderer.escape(use_delim));
                    ret.push_str(s);
                    if self.count_offset {
                        self.offset_characters += u16len(use_delim);
                    }
                }
                Item::Num(n) => {
                    let info = n.blob.num.as_ref().unwrap();
                    if info.status == Status::Suppress {
                        continue;
                    }
                    let (mut s, strlen) = self.render_numeric_text(n);
                    // decorations of the numeric blob; the orphan check sees only its ancestors
                    let anc_slice: &[Decor] = &n.ancestors;
                    for d in &n.blob.decorations {
                        if self.is_orphan(&[], &[], anc_slice, d) {
                            continue;
                        }
                        s = self.renderer.decorate(d, s);
                    }
                    s = format!(
                        "{}{}{}",
                        self.renderer.escape(&n.blob.prefix),
                        s,
                        self.renderer.escape(&n.blob.suffix)
                    );
                    let addme = match info.status {
                        Status::End => self.renderer.escape(&info.range_prefix),
                        Status::Successor => self.renderer.escape(&info.successor_prefix),
                        Status::Start => {
                            if pos > 0 && !info.suppress_splice_prefix {
                                self.renderer.escape(&info.splice_prefix)
                            } else {
                                std::string::String::new()
                            }
                        }
                        Status::Seen => self.renderer.escape(&info.splice_prefix),
                        _ => std::string::String::new(),
                    };
                    ret.push_str(&addme);
                    ret.push_str(&s);
                    if self.count_offset {
                        self.offset_characters += u16len(&addme)
                            + u16len(&n.blob.prefix)
                            + strlen
                            + u16len(&n.blob.suffix);
                    }
                }
            }
        }
        ret
    }

    /// The `this.append(str, "empty", true); this.pop(); this.string(state, [str_blob], false)`
    /// of JS:5663-5669: the numeric blob's own content as an undecorated leaf.
    fn render_numeric_text(&mut self, n: &NumItem) -> (std::string::String, usize) {
        let saved = self.count_offset;
        // `string(..., false)` resets the counters (JS:5405-5409); the flag is restored after.
        self.count_offset = false;
        self.offset_characters = 0;
        let strlen;
        let content = n
            .blob
            .num
            .as_ref()
            .and_then(|i| i.rendered.as_ref())
            .unwrap_or(&n.blob.content);
        let s = match content {
            Content::Text(t) => {
                strlen = if saved { u16len(t) } else { 0 };
                self.renderer.escape(t)
            }
            Content::Blobs(children) => {
                strlen = if saved {
                    let mut flat = std::string::String::new();
                    for c in children {
                        c.flat_text(&mut flat);
                    }
                    u16len(&flat)
                } else {
                    0
                };
                let mut anc: Vec<Ancestor> = Vec::new();
                let mut items = self.string(children, None, &mut anc);
                self.render_items(&mut items, "")
            }
        };
        self.count_offset = saved;
        (s, strlen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::markup::Markup;
    use crate::output::OutputFormat;
    use serde_json::Value;

    /// Reads a tree of the dump schema (see the module docs).
    fn blob_from_json(v: &Value) -> Blob {
        let mut blob = match &v["blobs"] {
            Value::String(s) => Blob::text(s.as_str()),
            Value::Array(kids) => Blob::level(kids.iter().map(blob_from_json).collect()),
            other => panic!("bad blobs {:?}", other),
        };
        blob.prefix = v["prefix"].as_str().unwrap().into();
        blob.suffix = v["suffix"].as_str().unwrap().into();
        blob.delimiter = v["delimiter"].as_str().unwrap().into();
        for d in v["decorations"].as_array().unwrap() {
            let name = d[0].as_str().unwrap();
            let value = d[1].as_str().unwrap();
            blob.decorations.push(match (name, value) {
                ("@font-style", "italic") => Decor::Format(FormatCmd::FontStyleItalic),
                ("@font-style", "normal") => Decor::Format(FormatCmd::FontStyleNormal),
                ("@font-weight", "bold") => Decor::Format(FormatCmd::FontWeightBold),
                ("@vertical-align", "sup") => Decor::Format(FormatCmd::VerticalAlignmentSuperscript),
                ("@quotes", "true") => Decor::Quotes {
                    inner: false,
                    localized: Box::new(LocalizedQuotes::simple()),
                },
                other => panic!("bad decoration {:?}", other),
            });
        }
        if let Some(n) = v.get("num").and_then(|n| n.as_u64()) {
            blob.num = Some(Box::new(NumericInfo {
                num: n,
                kind: "1".into(),
                ..Default::default()
            }));
        }
        blob
    }

    fn cases() -> Vec<Value> {
        serde_json::from_str::<Vec<Value>>(include_str!("queue_cases.json")).unwrap()
    }

    /// `purgeEmptyBlobs` + `upward` + `leftward` + `downward` + `fix` build the same tree as
    /// citeproc-js 1.4.63 on 400 random trees (`scratch/queuecore/gen_cases.js`).
    #[test]
    fn adjust_matches_citeproc_js() {
        let mut bad = Vec::new();
        for (i, case) in cases().iter().enumerate() {
            let mut root = blob_from_json(&case["tree"]);
            purge_empty_blobs(&mut root);
            Adjust::new(case["piq"].as_bool().unwrap()).run(&mut root);
            let mut json = std::string::String::new();
            root.write_json(&mut json);
            let got: Value = serde_json::from_str(&json).unwrap();
            if got != case["post"] {
                bad.push(i);
                if bad.len() <= 3 {
                    eprintln!(
                        "case {}: piq={}\n tree {}\n want {}\n got  {}",
                        i, case["piq"], case["tree"], case["post"], json
                    );
                }
            }
        }
        assert!(bad.is_empty(), "{} cases differ: {:?}", bad.len(), bad);
    }

    /// Rendering matches `Queue.string` + `renderBlobs` for html and plain text, in the citation
    /// and the bibliography area.
    #[test]
    fn render_matches_citeproc_js() {
        let mut bad = Vec::new();
        for (i, case) in cases().iter().enumerate() {
            let piq = case["piq"].as_bool().unwrap();
            let citation = case["area"] == "citation";
            for (fmt, key) in [(Markup::test_html(), "html"), (Markup::plain(), "text")] {
                let root = blob_from_json(&case["tree"]);
                let got = if citation {
                    fmt.output(vec![root], piq)
                } else {
                    fmt.output_bib_entry(vec![root], piq).0
                };
                if got.as_str() != case[key].as_str().unwrap() {
                    bad.push((i, key));
                    if bad.len() <= 3 {
                        eprintln!(
                            "case {} {}: piq={} area={}\n tree {}\n want {:?}\n got  {:?}",
                            i, key, piq, case["area"], case["tree"], case[key], got
                        );
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{} cases differ: {:?}", bad.len(), bad);
    }

    /// A field string with tags and quotes, in a level with the given decorations, renders like
    /// `Queue.append` + `FlipFlopper.processTags` (scratch/queuecore/gen_ingest.js).
    #[test]
    fn ingest_flip_flop_matches_citeproc_js() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("queue_ingest_cases.json")).unwrap();
        assert_ingest_cases(&cases);
    }

    /// Random field strings (tags, quotes, apostrophes, spaces) in the same setting.
    #[test]
    fn ingest_fuzz_matches_citeproc_js() {
        let Some(path) = std::env::var_os("FUZZ_INGEST") else {
            return;
        };
        let cases: Vec<Value> =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_ingest_cases(&cases);
    }

    fn assert_ingest_cases(cases: &[Value]) {
        use csl::{FontStyle, FontVariant, FontWeight, Formatting, VerticalAlignment};
        let fmt = Markup::test_html();
        let mut bad = Vec::new();
        for (i, case) in cases.iter().enumerate() {
            let mut f = Formatting::default();
            let mut quotes = false;
            for d in case["ctx"].as_array().unwrap() {
                match (d[0].as_str().unwrap(), d[1].as_str().unwrap()) {
                    ("@font-style", "italic") => f.font_style = Some(FontStyle::Italic),
                    ("@font-style", "normal") => f.font_style = Some(FontStyle::Normal),
                    ("@font-weight", "bold") => f.font_weight = Some(FontWeight::Bold),
                    ("@font-variant", "small-caps") => f.font_variant = Some(FontVariant::SmallCaps),
                    ("@vertical-align", "sup") => {
                        f.vertical_alignment = Some(VerticalAlignment::Superscript)
                    }
                    ("@quotes", "true") => quotes = true,
                    other => panic!("{:?}", other),
                }
            }
            let text = case["text"].as_str().unwrap();
            let leaf = fmt.ingest(text, &Default::default());
            let mut root = fmt.group(vec![leaf], "", Some(f));
            if quotes {
                root = fmt.quoted(root, LocalizedQuotes::simple());
            }
            let got = fmt.output_bib_entry(root, false).0;
            if got.as_str() != case["html"].as_str().unwrap() {
                bad.push(i);
                eprintln!(
                    "case {} {} text {:?}\n want {:?}\n got  {:?}",
                    i, case["ctx"], text, case["html"], got
                );
            }
        }
        assert!(bad.is_empty(), "{} cases differ: {:?}", bad.len(), bad);
    }

    /// The situations of the design notes (`.;` against `;.`, `ed..`, `in.:`, quotes with the
    /// punctuation in and out, content and affix spaces, numeric blobs, decorated siblings,
    /// delimiter punctuation moved to suffixes), pinned to citeproc-js 1.4.63 output
    /// (scratch/queuecore/gen_named.js).
    #[test]
    fn named_situations_match_citeproc_js() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("queue_named_cases.json")).unwrap();
        for case in &cases {
            let piq = case["piq"].as_bool().unwrap();
            for (fmt, mode) in [(Markup::test_html(), "html"), (Markup::plain(), "text")] {
                let citation = fmt.output(vec![blob_from_json(&case["tree"])], piq);
                let bibliography = fmt
                    .output_bib_entry(vec![blob_from_json(&case["tree"])], piq)
                    .0;
                assert_eq!(
                    citation.as_str(),
                    case["out"][format!("citation/{}", mode)].as_str().unwrap(),
                    "{} (citation, {})",
                    case["name"],
                    mode
                );
                assert_eq!(
                    bibliography.as_str(),
                    case["out"][format!("bibliography/{}", mode)].as_str().unwrap(),
                    "{} (bibliography, {})",
                    case["name"],
                    mode
                );
            }
        }
    }

    /// The cluster fold of `getCitationCluster` (JS:8258-8366): cites are the roots of the
    /// citeproc-js queue before `adjust`, joined with the splice delimiter, numeric blobs
    /// getting it as `splice_prefix`. Expected strings are citeproc-js 1.4.63 output
    /// (scratch/queuecore/cluster_case.js; styles with `first-reference-note-number` as a
    /// numeric blob, and an empty cite in the middle).
    #[test]
    fn cluster_fold_matches_citeproc_js() {
        use crate::output::markup::CiteRoot;
        use csl::Formatting;
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("queue_cluster_cases.json")).unwrap();
        let fmt = Markup::test_html();
        for case in &cases {
            let cites = case["roots"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| CiteRoot {
                    root: blob_from_json(r),
                    splice: case["splice"].as_str().unwrap().into(),
                })
                .collect();
            let got = fmt.output_cites(cites, Formatting::default(), case["piq"].as_bool().unwrap());
            assert_eq!(got.as_str(), case["out"].as_str().unwrap(), "{}", case["name"]);
        }
    }

    /// `Queue.append` makes a level of a leaf whose string holds a tag or quote mark, even when a
    /// single text child is left (citeproc-js 1.4.63: `d’` and `a‘b` give `[["d’"]]`, `plain`
    /// gives `["plain"]`; scratch/queuecore/append_shape.js).
    #[test]
    fn ingest_keeps_a_level_when_a_tag_was_seen() {
        let fmt = Markup::test_html();
        let shape = |s: &str| {
            let b = fmt.ingest(s, &Default::default());
            assert_eq!(b.len(), 1, "{}", s);
            match &b[0].content {
                Content::Text(_) => (false, 0),
                Content::Blobs(k) => (b[0].rich_leaf, k.len()),
            }
        };
        assert_eq!(shape("plain"), (false, 0));
        assert_eq!(shape("a&amp;b"), (false, 0));
        assert_eq!(shape("d\u{2019}"), (true, 1));
        assert_eq!(shape("nell\u{2019}Italia"), (true, 1));
        assert_eq!(shape("it's"), (true, 1));
        assert_eq!(shape("a\u{2018}b"), (true, 1));
        assert_eq!(shape("</i>x"), (true, 1));
    }

    #[test]
    fn punct_tables_and_purge_parity() {
        fn ref_ltor(first: char, second: char) -> Option<&'static str> {
            Some(match (first, second) {
                ('!', '.') => "!",
                ('!', '?') => "!?",
                ('!', ':') => "!",
                ('!', ',') => "!,",
                ('!', ';') => "!;",
                ('?', '!') => "?!",
                ('?', '.') => "?",
                ('?', ':') => "?",
                ('?', ',') => "?,",
                ('?', ';') => "?;",
                ('.', '!') => ".!",
                ('.', '?') => ".?",
                ('.', ':') => ".:",
                ('.', ',') => ".,",
                ('.', ';') => ".;",
                (':', '!') => "!",
                (':', '?') => "?",
                (':', '.') => ":",
                (':', ',') => ":,",
                (':', ';') => ":;",
                (',', '!') => ",!",
                (',', '?') => ",?",
                (',', ':') => ",:",
                (',', '.') => ",.",
                (',', ';') => ",;",
                (';', '!') => "!",
                (';', '?') => "?",
                (';', ':') => ";",
                (';', ',') => ";,",
                (';', '.') => ";",
                _ => return None,
            })
        }

        let mut chars: Vec<char> = (0u8..=127u8).map(char::from).collect();
        chars.push('\u{a0}');
        chars.push('\u{202f}');
        chars.push('é');

        for &a in &chars {
            assert_eq!(is_punct(Some(a)), matches!(a, '!' | '?' | '.' | ':' | ',' | ';'));
            assert_eq!(
                is_punct_or_space(Some(a)),
                matches!(a, '!' | '?' | '.' | ':' | ',' | ';' | ' ' | '\u{a0}')
            );
            assert_eq!(is_swap_in(Some(a)), matches!(a, '!' | '?' | '.' | ','));
            assert_eq!(is_swap_out(Some(a)), matches!(a, ':' | ',' | ';'));
            for &b in &chars {
                assert_eq!(ltor(a, b), ref_ltor(a, b), "({:?}, {:?})", a, b);
            }
        }
        assert!(!is_punct(None));
        assert!(!is_punct_or_space(None));
        assert!(!is_swap_in(None));
        assert!(!is_swap_out(None));

        assert_eq!(first(""), None);
        assert_eq!(last(""), None);
        assert_eq!(first("abc"), Some('a'));
        assert_eq!(last("abc"), Some('c'));
        assert_eq!(first("éx"), Some('é'));
        assert_eq!(last("xé"), Some('é'));

        let mut root = Blob::level(vec![
            Blob::text(""),
            Blob::level(vec![Blob::text("")]),
            Blob::text("keep1"),
            Blob::text(""),
            Blob::level(vec![Blob::text(""), Blob::text("keep2")]),
        ]);
        purge_empty_blobs(&mut root);
        assert_eq!(root.children().len(), 2);
        assert_eq!(root.children()[0], Blob::text("keep1"));
        assert_eq!(root.children()[1].children(), &[Blob::text("keep2")]);
    }

    #[test]
    fn streaming_render_invariants_and_formats() {
        use csl::DisplayMode;

        // 1. first_blob on container with escaped text, delimiter, affixes, Display outside affixes,
        //    non-Display reverse/forward nesting inside affixes, and empty sibling rollback.
        let mut leaf_a = Blob::text("A&B");
        leaf_a.decorations = vec![
            Decor::Format(FormatCmd::FontStyleItalic),
            Decor::Format(FormatCmd::FontWeightBold),
        ];
        let mut leaf_b = Blob::text("²💩");
        leaf_b.prefix = "(".into();
        leaf_b.suffix = ")".into();

        let empty_nested = Blob::level(vec![Blob::text("")]);

        let mut margin = Blob::level(vec![leaf_a, empty_nested, leaf_b]);
        margin.delimiter = ", ".into();
        margin.prefix = "[".into();
        margin.suffix = "]".into();
        margin.first_blob = true;
        margin.decorations = vec![
            Decor::Format(FormatCmd::FontStyleNormal), // orphan unless ancestor/last_child has italic
            Decor::Display(DisplayMode::LeftMargin),
        ];

        let mut link_leaf = Blob::text("https://example.com/?a=1&b=2");
        link_leaf.decorations = vec![Decor::Link(Box::new(Link::Url {
            url: url::Url::parse("https://example.com/?a=1&b=2").unwrap(),
            trailing_slash: false,
        }))];

        let mut quoted = Blob::level(vec![link_leaf]);
        quoted.decorations = vec![Decor::Quotes {
            inner: false,
            localized: Box::new(LocalizedQuotes {
                outer: (csl::Atom::from("<"), csl::Atom::from(">")),
                inner: (csl::Atom::from("'"), csl::Atom::from("'")),
                punctuation_in_quote: false,
            }),
        }];

        let mut outer = Blob::level(vec![margin, quoted]);
        outer.delimiter = "; ".into();
        let roots = [outer];

        for fmt in [Markup::html(), Markup::rtf(), Markup::plain()] {
            let mut q = Queue::new(&fmt, vec![], false);
            let out = q.render(&roots);
            assert!(q.offset.is_some());
            assert!(!out.is_empty());
        }

        // 2. Child first_blob inside non-first_blob container with delimiter
        let mut c0 = Blob::text("x");
        c0.decorations = vec![Decor::Format(FormatCmd::FontStyleNormal)];
        let mut c1 = Blob::text("y&z");
        c1.first_blob = true;
        let mut parent = Blob::level(vec![c0, c1]);
        parent.delimiter = "; ".into();
        parent.decorations = vec![Decor::Format(FormatCmd::FontStyleItalic)];
        parent.scope = DecorScope::Children;

        let html = Markup::html();
        let mut q = Queue::new(&html, vec![], true);
        let rendered = q.render(&[parent]);
        assert_eq!(rendered, "<i><span style=\"font-style:normal;\">x</span>; y&#38;z</i>");
        assert_eq!(q.offset, Some(7)); // utf16_len("y&#38;z") == 7, parent "; " not included
    }
}
