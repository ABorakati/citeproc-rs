// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! Locale-aware Unicode case conversion (ICU4X 2.x) and `citeproc-js` v2.4.63
//! CSL `text-case` transformations.

use std::borrow::Cow;

use icu_casemap::options::TitlecaseOptions;
use icu_casemap::{CaseMapper, CaseMapperBorrowed, TitlecaseMapper, TitlecaseMapperBorrowed};
use icu_locale::LanguageIdentifier;
use unicode_segmentation::UnicodeSegmentation;

const CASE_MAPPER: CaseMapperBorrowed<'static> = CaseMapper::new();
const TITLECASE_MAPPER: TitlecaseMapperBorrowed<'static> = TitlecaseMapper::new();

/// Default English stop-words matching `citeproc-js` v2.4.63 `CSL.SKIP_WORDS`
/// (`src/load.js`), deduplicated and sorted lexicographically for binary search.
pub const DEFAULT_STOP_WORDS: &[&str] = &[
    "a",
    "about",
    "above",
    "according to",
    "across",
    "afore",
    "after",
    "against",
    "ahead of",
    "al",
    "along",
    "alongside",
    "amid",
    "amidst",
    "among",
    "amongst",
    "an",
    "and",
    "anenst",
    "apart from",
    "apropos",
    "apud",
    "around",
    "as",
    "as for",
    "as of",
    "as per",
    "as regards",
    "aside",
    "aside from",
    "astride",
    "at",
    "athwart",
    "atop",
    "back to",
    "barring",
    "because of",
    "before",
    "behind",
    "below",
    "beneath",
    "beside",
    "besides",
    "between",
    "beyond",
    "but",
    "by",
    "c",
    "ca",
    "circa",
    "close to",
    "d'",
    "de",
    "despite",
    "down",
    "due to",
    "during",
    "et",
    "except",
    "except for",
    "far from",
    "for",
    "forenenst",
    "from",
    "given",
    "in",
    "inside",
    "inside of",
    "instead of",
    "into",
    "lest",
    "like",
    "modulo",
    "near",
    "near to",
    "next",
    "next to",
    "nor",
    "notwithstanding",
    "of",
    "off",
    "on",
    "on to",
    "onto",
    "or",
    "out",
    "out from",
    "out of",
    "outside of",
    "over",
    "per",
    "plus",
    "prior to",
    "pro",
    "pursuant to",
    "qua",
    "rather than",
    "regardless of",
    "sans",
    "since",
    "so",
    "such as",
    "than",
    "that of",
    "the",
    "through",
    "throughout",
    "thru",
    "thruout",
    "till",
    "to",
    "toward",
    "towards",
    "under",
    "underneath",
    "until",
    "unto",
    "up",
    "up to",
    "upon",
    "v",
    "v.",
    "van",
    "versus",
    "via",
    "vis-à-vis",
    "von",
    "vs",
    "vs.",
    "where as",
    "with",
    "within",
    "without",
    "yet",
];

/// CSL `text-case` transformation modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextCaseMode {
    /// Force all letters to lowercase (respecting protected spans and locale).
    Lowercase,
    /// Force all letters to uppercase (respecting protected spans and locale).
    Uppercase,
    /// Capitalize the first word if it contains no uppercase letters.
    CapitalizeFirst,
    /// Capitalize the first letter of every word that contains no uppercase
    /// letters.
    CapitalizeAll,
    /// Sentence case: capitalize the first word (preserving internal uppercase
    /// words like `iPhone`/`DNA` when the input is not all-caps) and lowercase
    /// subsequent words (preserving internal uppercase words and protected
    /// spans).
    Sentence,
    /// English title case matching `citeproc-js` v2.4.63 `formatters.js`.
    Title,
}

/// A chunk of inline text supplied to [`transform_chunks`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseChunk<'a> {
    /// Normal text subject to case transformation.
    Text(&'a str),
    /// Case-protected text (e.g. `<span class="nocase">`, `<sc>`, `<sup>`,
    /// `<sub>`). Never modified; if it contains non-whitespace characters, it
    /// advances word/sentence position state (clearing `is_first`,
    /// `after_punct`, and `last_word_pos`).
    Protected(&'a str),
}

/// Configurable stop-word set used for CSL `title` case.
///
/// [`StopWords::default()`] uses [`DEFAULT_STOP_WORDS`] with zero heap
/// allocations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopWords {
    inner: StopWordsInner,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum StopWordsInner {
    Default,
    Custom(Vec<String>),
}

impl Default for StopWords {
    fn default() -> Self {
        Self {
            inner: StopWordsInner::Default,
        }
    }
}

impl StopWords {
    /// Return an empty stop-word set (no words are skipped in title case).
    pub const fn empty() -> Self {
        Self {
            inner: StopWordsInner::Custom(Vec::new()),
        }
    }

    /// Construct a custom stop-word set from any iterable of strings.
    ///
    /// Entries are trimmed, lowercased, sorted, and deduplicated.
    pub fn from_words<I, S>(words: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut list: Vec<String> = words
            .into_iter()
            .map(|w| {
                let s = w.into();
                s.trim().to_lowercase()
            })
            .filter(|w| !w.is_empty())
            .collect();
        list.sort();
        list.dedup();
        Self {
            inner: StopWordsInner::Custom(list),
        }
    }

    /// Returns `true` if `lower_word` (already lowercased) is a stop-word.
    pub fn contains(&self, lower_word: &str) -> bool {
        match &self.inner {
            StopWordsInner::Default => DEFAULT_STOP_WORDS.binary_search(&lower_word).is_ok(),
            StopWordsInner::Custom(list) => {
                list.binary_search_by(|w| w.as_str().cmp(lower_word)).is_ok()
            }
        }
    }
}

/// Options controlling CSL text-case transformations.
#[derive(Debug, Clone)]
pub struct TextCaseOptions<'a> {
    /// BCP-47 locale tag (e.g. `Some("en-US")`, `Some("tr")`, `Some("de-DE")`).
    /// When `None`, defaults to English / root (`und`).
    pub locale: Option<&'a str>,
    /// Stop-word list for [`TextCaseMode::Title`].
    pub stop_words: Cow<'a, StopWords>,
    /// When `true` (the default), [`TextCaseMode::Title`] and
    /// [`TextCaseMode::Sentence`] are suppressed (no-op) for explicitly
    /// non-English locales (e.g. `"de"`, `"fr"`, `"es"`, `"tr"`).
    pub gate_non_english: bool,
}

impl Default for TextCaseOptions<'_> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a> TextCaseOptions<'a> {
    /// Create default options (English locale, default `citeproc-js` stop
    /// words, non-English gating enabled).
    pub fn new() -> Self {
        Self {
            locale: None,
            stop_words: Cow::Owned(StopWords::default()),
            gate_non_english: true,
        }
    }

    /// Set the BCP-47 locale tag.
    pub fn with_locale(mut self, locale: &'a str) -> Self {
        self.locale = Some(locale);
        self
    }

    /// Set an optional BCP-47 locale tag.
    pub fn with_optional_locale(mut self, locale: Option<&'a str>) -> Self {
        self.locale = locale;
        self
    }

    /// Override the stop-word set used for title case.
    pub fn with_stop_words(mut self, stop_words: Cow<'a, StopWords>) -> Self {
        self.stop_words = stop_words;
        self
    }

    /// Control whether non-English locales suppress `Title` and `Sentence`
    /// case transformations.
    pub fn with_gate_non_english(mut self, gate: bool) -> Self {
        self.gate_non_english = gate;
        self
    }
}

/// Parse a BCP-47 language tag leniently into an ICU4X [`LanguageIdentifier`].
/// Never panics; unknown/malformed tags fall back to [`LanguageIdentifier::UNKNOWN`].
fn parse_lang_id(locale: Option<&str>) -> LanguageIdentifier {
    let Some(raw) = locale else {
        return LanguageIdentifier::UNKNOWN;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return LanguageIdentifier::UNKNOWN;
    }

    let normalized = if trimmed.contains('_') {
        Cow::Owned(trimmed.replace('_', "-"))
    } else {
        Cow::Borrowed(trimmed)
    };

    if let Ok(id) = LanguageIdentifier::try_from_str(normalized.as_ref()) {
        return id;
    }

    if let Some(primary) = normalized.split(['-', ' ', '\t']).next() {
        if !primary.is_empty() {
            if let Ok(id) = LanguageIdentifier::try_from_str(primary) {
                return id;
            }
        }
    }

    LanguageIdentifier::UNKNOWN
}

/// Returns `true` if `locale` is English (`"en"`, `"en-US"`, `"en_GB"`, etc.)
/// or unspecified (`None` / empty).
pub fn is_english_locale(locale: Option<&str>) -> bool {
    let Some(raw) = locale else {
        return true;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return true;
    }
    let primary = trimmed.split(['-', '_', ' ', '\t']).next().unwrap_or("");
    primary.eq_ignore_ascii_case("en")
}

#[inline]
fn is_turkic(lang: &LanguageIdentifier) -> bool {
    matches!(lang.language.as_str(), "tr" | "az")
}

/// Locale-aware uppercase conversion via ICU4X [`CaseMapper`].
///
/// Handles locale-specific mappings such as Turkish `i -> İ`, `ı -> I`,
/// Lithuanian soft-dotted `i`, and German `ß -> SS`.
pub fn to_uppercase<'a>(s: &'a str, locale: Option<&str>) -> Cow<'a, str> {
    let lang = parse_lang_id(locale);
    if s.is_ascii() && !is_turkic(&lang) {
        if !s.as_bytes().iter().any(u8::is_ascii_lowercase) {
            return Cow::Borrowed(s);
        }
        return Cow::Owned(s.to_ascii_uppercase());
    }
    CASE_MAPPER.uppercase_to_string(s, &lang)
}

/// Locale-aware lowercase conversion via ICU4X [`CaseMapper`].
///
/// Handles locale-specific mappings such as Turkish `I -> ı`, `İ -> i`,
/// Greek final sigma `ΟΣ -> ος`, and Lithuanian combining accents.
pub fn to_lowercase<'a>(s: &'a str, locale: Option<&str>) -> Cow<'a, str> {
    let lang = parse_lang_id(locale);
    if s.is_ascii() && !is_turkic(&lang) {
        if !s.as_bytes().iter().any(u8::is_ascii_uppercase) {
            return Cow::Borrowed(s);
        }
        return Cow::Owned(s.to_ascii_lowercase());
    }
    CASE_MAPPER.lowercase_to_string(s, &lang)
}

/// Locale-aware Unicode titlecase of a single segment via ICU4X
/// [`TitlecaseMapper`] (handles Dutch `ij -> IJ`, Turkish `i -> İ`, etc.).
pub fn to_titlecase<'a>(s: &'a str, locale: Option<&str>) -> Cow<'a, str> {
    let lang = parse_lang_id(locale);
    TITLECASE_MAPPER.titlecase_segment_to_string(s, &lang, TitlecaseOptions::default())
}

/// Transform a single plain-text string according to `mode` and `options`.
pub fn transform_str(input: &str, mode: TextCaseMode, options: &TextCaseOptions<'_>) -> String {
    let out = transform_chunks(&[CaseChunk::Text(input)], mode, options);
    out.into_iter().next().unwrap_or_default()
}

/// Transform a sequence of [`CaseChunk`]s according to `mode` and `options`,
/// returning one output [`String`] per input chunk (preserving 1-to-1 chunk
/// correspondence for AST-based callers).
pub fn transform_chunks(
    chunks: &[CaseChunk<'_>],
    mode: TextCaseMode,
    options: &TextCaseOptions<'_>,
) -> Vec<String> {
    if chunks.is_empty() {
        return Vec::new();
    }

    // Non-English locale gating applies ONLY to Title case (per CSL 1.0.2 & citeproc-js).
    if options.gate_non_english
        && matches!(mode, TextCaseMode::Title)
        && !is_english_locale(options.locale)
    {
        return chunks
            .iter()
            .map(|c| match c {
                CaseChunk::Text(s) | CaseChunk::Protected(s) => (*s).to_owned(),
            })
            .collect();
    }

    let lang = parse_lang_id(options.locale);

    // Fast paths for pure lowercase / uppercase (no quote/word state needed).
    match mode {
        TextCaseMode::Lowercase => {
            return chunks
                .iter()
                .map(|c| match c {
                    CaseChunk::Text(s) => {
                        if s.is_ascii() && !is_turkic(&lang) {
                            s.to_ascii_lowercase()
                        } else {
                            CASE_MAPPER.lowercase_to_string(s, &lang).into_owned()
                        }
                    }
                    CaseChunk::Protected(s) => (*s).to_owned(),
                })
                .collect();
        }
        TextCaseMode::Uppercase => {
            return chunks
                .iter()
                .map(|c| match c {
                    CaseChunk::Text(s) => {
                        if s.is_ascii() && !is_turkic(&lang) {
                            s.to_ascii_uppercase()
                        } else {
                            CASE_MAPPER.uppercase_to_string(s, &lang).into_owned()
                        }
                    }
                    CaseChunk::Protected(s) => (*s).to_owned(),
                })
                .collect();
        }
        _ => {}
    }

    let entire_is_uppercase = if mode == TextCaseMode::Sentence {
        let mut saw_upper = false;
        let mut saw_lower = false;
        for chunk in chunks {
            if let CaseChunk::Text(s) = chunk {
                for ch in s.chars() {
                    if ch.is_lowercase() {
                        saw_lower = true;
                        break;
                    }
                    if ch.is_uppercase() {
                        saw_upper = true;
                    }
                }
                if saw_lower {
                    break;
                }
            }
        }
        saw_upper && !saw_lower
    } else {
        false
    };

    // Tokenize each Text chunk via citeproc-js's tagDoppel rules.
    let mut tokenized: Vec<ChunkTokens> = chunks
        .iter()
        .map(|chunk| match chunk {
            CaseChunk::Text(s) => ChunkTokens::Text(split_tags(s)),
            CaseChunk::Protected(s) => ChunkTokens::Protected((*s).to_owned()),
        })
        .collect();

    let mut state = EngineState {
        mode,
        lang: &lang,
        stop_words: options.stop_words.as_ref(),
        entire_is_uppercase,
        is_first: true,
        after_punct: false,
        quote_state: Vec::new(),
        last_word_pos: None,
    };

    // Track the delimiter tag immediately preceding the current segment across
    // chunks so hyphenated compounds work even across chunk boundaries.
    let mut prev_tag: Option<String> = None;

    for chunk_idx in 0..tokenized.len() {
        let is_protected = matches!(tokenized[chunk_idx], ChunkTokens::Protected(_));
        if is_protected {
            let has_non_ws = match &tokenized[chunk_idx] {
                ChunkTokens::Protected(s) => !s.trim().is_empty(),
                ChunkTokens::Text(_) => false,
            };
            if has_non_ws {
                state.is_first = false;
                state.after_punct = false;
                state.last_word_pos = None;
                prev_tag = None;
            }
            continue;
        }

        // Pre-compute the first tag of the next non-empty chunk, if any, so a
        // word immediately before a hyphen in the next chunk sees following_tag == "-".
        let next_chunk_leading_tag = find_next_leading_tag(&tokenized, chunk_idx + 1);

        let seg_count = match &tokenized[chunk_idx] {
            ChunkTokens::Text(d) => d.strings.len(),
            ChunkTokens::Protected(_) => 0,
        };

        for seg_idx in 0..seg_count {
            // Process the tag immediately before this segment (for seg_idx > 0).
            if seg_idx > 0 {
                let tag = match &tokenized[chunk_idx] {
                    ChunkTokens::Text(d) => d.tags[seg_idx - 1].clone(),
                    ChunkTokens::Protected(_) => unreachable!(),
                };

                if matches!(tag.as_str(), "!" | "?" | ":") {
                    state.after_punct = true;
                }

                // Process segment first, then run quoteFix (matches citeproc-js
                // formatters.js lines 127-142).
                let following_tag = get_following_tag(
                    &tokenized[chunk_idx],
                    seg_idx,
                    next_chunk_leading_tag.as_deref(),
                );
                let preceded_by_hyphen = tag == "-";

                let seg_text = match &tokenized[chunk_idx] {
                    ChunkTokens::Text(d) => d.strings[seg_idx].clone(),
                    ChunkTokens::Protected(_) => unreachable!(),
                };

                let transformed = process_segment(
                    &mut state,
                    &seg_text,
                    chunk_idx,
                    seg_idx,
                    preceded_by_hyphen,
                    following_tag.as_deref(),
                );

                if let ChunkTokens::Text(d) = &mut tokenized[chunk_idx] {
                    d.strings[seg_idx] = transformed;
                }

                // Quote state evaluation and orphan/apostrophe restoration.
                if let Some(restore_pos) =
                    quote_fix(&mut state.quote_state, &tag, SegmentPos { chunk_idx, seg_idx })
                {
                    restore_first_char(&mut tokenized, restore_pos);
                    state.last_word_pos = None;
                }

                if !seg_text.trim().is_empty() {
                    state.is_first = false;
                    state.after_punct = false;
                }

                if !tag.is_empty() {
                    prev_tag = Some(tag);
                }
            } else {
                // seg_idx == 0: leading string before the first tag in this chunk.
                let following_tag = get_following_tag(
                    &tokenized[chunk_idx],
                    0,
                    next_chunk_leading_tag.as_deref(),
                );
                let preceded_by_hyphen = prev_tag.as_deref() == Some("-");

                let seg_text = match &tokenized[chunk_idx] {
                    ChunkTokens::Text(d) => d.strings[0].clone(),
                    ChunkTokens::Protected(_) => unreachable!(),
                };

                if !seg_text.trim().is_empty() {
                    let transformed = process_segment(
                        &mut state,
                        &seg_text,
                        chunk_idx,
                        0,
                        preceded_by_hyphen,
                        following_tag.as_deref(),
                    );
                    if let ChunkTokens::Text(d) = &mut tokenized[chunk_idx] {
                        d.strings[0] = transformed;
                    }
                    state.is_first = false;
                    state.after_punct = false;
                    prev_tag = None;
                }
            }
        }
    }

    // Restore original first character after any unclosed (orphan) opening quotes.
    for entry in &state.quote_state {
        restore_first_char(&mut tokenized, entry.pos);
    }

    // In Title mode, always capitalize the last word if it is a stop-word of
    // more than 1 grapheme cluster and contains no existing uppercase letters.
    if mode == TextCaseMode::Title {
        if let Some(last_pos) = state.last_word_pos {
            if let ChunkTokens::Text(d) = &mut tokenized[last_pos.chunk_idx] {
                let mut words = split_words(&d.strings[last_pos.seg_idx]);
                if let Some(last_word) = words.strings.get_mut(last_pos.word_idx) {
                    if last_word.is_ascii() && !is_turkic(&lang) {
                        if grapheme_count(last_word) > 1
                            && !last_word.as_bytes().iter().any(u8::is_ascii_uppercase)
                            && options.stop_words.contains(last_word)
                        {
                            capitalise_word_in_place(last_word, &lang);
                        }
                    } else {
                        let lower = CASE_MAPPER.lowercase_to_string(last_word, &lang);
                        if grapheme_count(last_word) > 1
                            && last_word.as_str() == lower.as_ref()
                            && options.stop_words.contains(lower.as_ref())
                        {
                            *last_word = capitalise_word(last_word, &lang);
                        }
                    }
                }
                d.strings[last_pos.seg_idx] = words.join();
            }
        }
    }

    tokenized
        .into_iter()
        .map(|ct| match ct {
            ChunkTokens::Protected(s) => s,
            ChunkTokens::Text(d) => d.join(),
        })
        .collect()
}

// ============================================================================
// Internal engine structures & helpers
// ============================================================================

enum ChunkTokens {
    Text(Doppel),
    Protected(String),
}

struct Doppel {
    strings: Vec<String>,
    orig_strings: Vec<String>,
    tags: Vec<String>,
}

impl Doppel {
    fn join(&self) -> String {
        let mut out = String::new();
        for (i, s) in self.strings.iter().enumerate() {
            out.push_str(s);
            if let Some(tag) = self.tags.get(i) {
                out.push_str(tag);
            }
        }
        out
    }
}

struct WordDoppel {
    strings: Vec<String>,
    spaces: Vec<String>,
}

impl WordDoppel {
    fn join(&self) -> String {
        let mut out = String::new();
        for (i, s) in self.strings.iter().enumerate() {
            out.push_str(s);
            if let Some(sp) = self.spaces.get(i) {
                out.push_str(sp);
            }
        }
        out
    }
}

#[derive(Debug, Clone, Copy)]
struct SegmentPos {
    chunk_idx: usize,
    seg_idx: usize,
}

#[derive(Debug, Clone, Copy)]
struct WordPos {
    chunk_idx: usize,
    seg_idx: usize,
    word_idx: usize,
}

#[derive(Debug, Clone)]
struct QuoteFrame {
    opener: &'static str,
    closer: &'static str,
    pos: SegmentPos,
}

struct EngineState<'a> {
    mode: TextCaseMode,
    lang: &'a LanguageIdentifier,
    stop_words: &'a StopWords,
    entire_is_uppercase: bool,
    is_first: bool,
    after_punct: bool,
    quote_state: Vec<QuoteFrame>,
    last_word_pos: Option<WordPos>,
}

fn find_next_leading_tag(tokenized: &[ChunkTokens], start_idx: usize) -> Option<String> {
    for ct in tokenized.iter().skip(start_idx) {
        match ct {
            ChunkTokens::Protected(s) => {
                if !s.is_empty() {
                    return None;
                }
            }
            ChunkTokens::Text(d) => {
                if d.strings.first().is_some_and(|s| !s.is_empty()) {
                    return None;
                }
                if let Some(tag) = d.tags.first() {
                    if !tag.is_empty() {
                        return Some(tag.clone());
                    }
                }
            }
        }
    }
    None
}

fn get_following_tag(
    chunk: &ChunkTokens,
    seg_idx: usize,
    next_chunk_leading_tag: Option<&str>,
) -> Option<String> {
    let ChunkTokens::Text(d) = chunk else {
        return None;
    };
    if let Some(tag) = d.tags.get(seg_idx) {
        if !tag.is_empty() {
            return Some(tag.clone());
        }
    }
    if seg_idx + 1 == d.strings.len() {
        return next_chunk_leading_tag.map(str::to_owned);
    }
    None
}

/// Split a string by `citeproc-js` `tagDoppel` delimiter rules:
/// `(?:\u2018|\u2019|\u201C|\u201D| "| '|"|'|[-\u2013\u2014/.,;?!:]|\[|\]|\(|\))`
/// plus the apostrophe-glue rule from `util_processor.js` (`Doppeler`).
fn split_tags(s: &str) -> Doppel {
    let mut strings = Vec::new();
    let mut tags = Vec::new();

    let mut seg_start = 0;
    let mut i = 0;
    let bytes = s.as_bytes();

    while i < bytes.len() {
        // Check 2-byte space + straight quote openers first (matching regex order).
        if bytes[i] == b' ' && i + 1 < bytes.len() && (bytes[i + 1] == b'"' || bytes[i + 1] == b'\'')
        {
            strings.push(s[seg_start..i].to_owned());
            tags.push(s[i..i + 2].to_owned());
            i += 2;
            seg_start = i;
            continue;
        }

        let ch = s[i..].chars().next().expect("valid UTF-8 boundary");
        let ch_len = ch.len_utf8();
        if is_delimiter_tag_char(ch) {
            strings.push(s[seg_start..i].to_owned());
            tags.push(s[i..i + ch_len].to_owned());
            i += ch_len;
            seg_start = i;
        } else {
            i += ch_len;
        }
    }
    strings.push(s[seg_start..].to_owned());

    // Apostrophe glue fix from citeproc-js util_processor.js lines 133-143:
    // If a straight apostrophe "'" is immediately followed by a non-space char
    // (e.g. Shafi'i, don't, d'Doe), glue it onto the following string.
    for idx in (0..tags.len()).rev() {
        if tags[idx] == "'"
            && !strings[idx + 1].is_empty()
            && !strings[idx + 1].starts_with(' ')
        {
            let mut glued = String::with_capacity(1 + strings[idx + 1].len());
            glued.push('\'');
            glued.push_str(&strings[idx + 1]);
            strings[idx + 1] = glued;
            tags[idx].clear();
        }
    }

    let orig_strings = strings.clone();
    Doppel {
        strings,
        orig_strings,
        tags,
    }
}

#[inline]
fn is_delimiter_tag_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{2018}'
            | '\u{2019}'
            | '\u{201C}'
            | '\u{201D}'
            | '"'
            | '\''
            | '-'
            | '\u{2013}'
            | '\u{2014}'
            | '/'
            | '.'
            | ','
            | ';'
            | '?'
            | '!'
            | ':'
            | '['
            | ']'
            | '('
            | ')'
    )
}

/// Split a segment on runs of Unicode whitespace (including U+00A0 NBSP and
/// U+200B ZWSP, matching `citeproc-js` `wordDoppel`), preserving exact
/// whitespace runs.
fn split_words(s: &str) -> WordDoppel {
    let mut strings = Vec::new();
    let mut spaces = Vec::new();

    let mut seg_start = 0;
    let mut i = 0;

    while i < s.len() {
        let ch = s[i..].chars().next().expect("valid UTF-8 boundary");
        if is_word_space(ch) {
            strings.push(s[seg_start..i].to_owned());
            let ws_start = i;
            i += ch.len_utf8();
            while i < s.len() {
                let next_ch = s[i..].chars().next().expect("valid UTF-8 boundary");
                if is_word_space(next_ch) {
                    i += next_ch.len_utf8();
                } else {
                    break;
                }
            }
            spaces.push(s[ws_start..i].to_owned());
            seg_start = i;
        } else {
            i += ch.len_utf8();
        }
    }
    strings.push(s[seg_start..].to_owned());

    WordDoppel { strings, spaces }
}

#[inline]
fn is_word_space(ch: char) -> bool {
    ch.is_whitespace() || ch == '\u{200B}'
}

#[inline]
fn grapheme_count(word: &str) -> usize {
    if word.is_ascii() && !word.as_bytes().contains(&b'\r') {
        return word.len();
    }
    word.graphemes(true).count()
}

/// Returns `true` if the word is a single Greek letter (`U+0370..=U+03FF`),
/// which `citeproc-js` leaves untouched in science titles (e.g. `β-Carotine`).
fn is_lone_greek_letter(word: &str) -> bool {
    if word.len() != 2 || word.is_ascii() {
        return false;
    }
    let mut graphemes = word.graphemes(true);
    let Some(first) = graphemes.next() else {
        return false;
    };
    if graphemes.next().is_some() {
        return false;
    }
    let mut chars = first.chars();
    matches!(chars.next(), Some('\u{0370}'..='\u{03FF}')) && chars.next().is_none()
}

/// Returns `true` if `word` contains any uppercase letter after its first
/// Unicode scalar (e.g. `iPhone`, `LaTeX`, `DNA`, `pH`), so it should be
/// preserved in sentence case when the overall string is not all-caps.
fn has_internal_uppercase(word: &str, lang: &LanguageIdentifier) -> bool {
    if word.is_ascii() && !is_turkic(lang) {
        return word.len() > 1 && word.as_bytes()[1..].iter().any(u8::is_ascii_uppercase);
    }
    let mut chars = word.chars();
    let Some(_) = chars.next() else {
        return false;
    };
    let rest = chars.as_str();
    if rest.is_empty() {
        return false;
    }
    rest != CASE_MAPPER.lowercase_to_string(rest, lang).as_ref()
}

/// Exact port of `citeproc-js` `_capitalise(word)`:
/// Uppercases the first Unicode scalar of `word` (after any leading whitespace)
/// using ICU4X locale-aware uppercase, EXCEPT for lone Greek letters.
fn capitalise_word(word: &str, lang: &LanguageIdentifier) -> String {
    if word.is_ascii() && !is_turkic(lang) {
        let trimmed_start = word.trim_start();
        if trimmed_start.is_empty() {
            return word.to_owned();
        }
        let idx = word.len() - trimmed_start.len();
        let mut out = word.to_owned();
        out[idx..idx + 1].make_ascii_uppercase();
        return out;
    }
    let trimmed_start = word.trim_start();
    let leading_ws = &word[..word.len() - trimmed_start.len()];
    if trimmed_start.is_empty() || is_lone_greek_letter(trimmed_start) {
        return word.to_owned();
    }
    let mut chars = trimmed_start.chars();
    let Some(first) = chars.next() else {
        return word.to_owned();
    };
    let first_str = &trimmed_start[..first.len_utf8()];
    let rest = chars.as_str();
    let upper = CASE_MAPPER.uppercase_to_string(first_str, lang);
    let mut out = String::with_capacity(leading_ws.len() + upper.len() + rest.len());
    out.push_str(leading_ws);
    out.push_str(&upper);
    out.push_str(rest);
    out
}

#[inline]
fn capitalise_word_in_place(word: &mut String, lang: &LanguageIdentifier) {
    if word.is_ascii() && !is_turkic(lang) {
        let trimmed_start = word.trim_start();
        if !trimmed_start.is_empty() {
            let idx = word.len() - trimmed_start.len();
            word[idx..idx + 1].make_ascii_uppercase();
        }
        return;
    }
    *word = capitalise_word(word, lang);
}

fn process_segment(
    state: &mut EngineState<'_>,
    seg: &str,
    chunk_idx: usize,
    seg_idx: usize,
    preceded_by_hyphen: bool,
    following_tag: Option<&str>,
) -> String {
    if seg.trim().is_empty() {
        return seg.to_owned();
    }

    let mut wordle = split_words(seg);
    let words_len = wordle.strings.len();

    match state.mode {
        TextCaseMode::Title => {
            for (j, word) in wordle.strings.iter_mut().enumerate() {
                if word.is_empty() {
                    continue;
                }
                if word.is_ascii() && !is_turkic(state.lang) {
                    // Preserve any word that already contains uppercase (e.g. iPhone,
                    // LaTeX, DNA, pH, UK, IS).
                    if !word.as_bytes().iter().any(u8::is_ascii_uppercase) {
                        let before_hyphen = j + 1 == words_len
                            && following_tag == Some("-")
                            && !(j == 0 && preceded_by_hyphen);
                        let capitalize = state.is_first
                            || state.after_punct
                            || before_hyphen
                            || (grapheme_count(word) > 1
                                && !state.stop_words.contains(word.as_str()));
                        if capitalize {
                            capitalise_word_in_place(word, state.lang);
                        }
                    }
                } else {
                    let lower = CASE_MAPPER.lowercase_to_string(word, state.lang);
                    let is_stopword = state.stop_words.contains(lower.as_ref());
                    let is_multi_char = grapheme_count(word) > 1;
                    let before_hyphen = j + 1 == words_len
                        && following_tag == Some("-")
                        && !(j == 0 && preceded_by_hyphen);

                    let capitalize = (is_multi_char && !is_stopword)
                        || before_hyphen
                        || state.is_first
                        || state.after_punct;

                    // Preserve any word that already contains uppercase (e.g. iPhone,
                    // LaTeX, DNA, pH, UK, IS).
                    if capitalize && word.as_str() == lower.as_ref() {
                        *word = capitalise_word(word, state.lang);
                    }
                }

                state.after_punct = false;
                state.is_first = false;
                state.last_word_pos = Some(WordPos {
                    chunk_idx,
                    seg_idx,
                    word_idx: j,
                });
            }
        }
        TextCaseMode::Sentence => {
            for word in &mut wordle.strings {
                if word.is_empty() {
                    continue;
                }
                let preserve_internal =
                    !state.entire_is_uppercase && has_internal_uppercase(word, state.lang);

                if state.is_first {
                    if !preserve_internal {
                        if word.is_ascii() && !is_turkic(state.lang) {
                            if state.entire_is_uppercase {
                                word.make_ascii_lowercase();
                            }
                            capitalise_word_in_place(word, state.lang);
                        } else if state.entire_is_uppercase {
                            let lower = CASE_MAPPER.lowercase_to_string(word, state.lang);
                            *word = capitalise_word(&lower, state.lang);
                        } else {
                            *word = capitalise_word(word, state.lang);
                        }
                    }
                    state.is_first = false;
                } else if !preserve_internal {
                    if word.is_ascii() && !is_turkic(state.lang) {
                        word.make_ascii_lowercase();
                    } else {
                        *word = CASE_MAPPER
                            .lowercase_to_string(word, state.lang)
                            .into_owned();
                    }
                }
            }
        }
        TextCaseMode::CapitalizeFirst => {
            for word in &mut wordle.strings {
                if word.is_empty() {
                    continue;
                }
                if state.is_first {
                    if word.is_ascii() && !is_turkic(state.lang) {
                        if !word.as_bytes().iter().any(u8::is_ascii_uppercase) {
                            capitalise_word_in_place(word, state.lang);
                        }
                    } else {
                        let lower = CASE_MAPPER.lowercase_to_string(word, state.lang);
                        if word.as_str() == lower.as_ref() {
                            *word = capitalise_word(word, state.lang);
                        }
                    }
                    state.is_first = false;
                    break;
                }
            }
        }
        TextCaseMode::CapitalizeAll => {
            for word in &mut wordle.strings {
                if word.is_empty() {
                    continue;
                }
                if word.is_ascii() && !is_turkic(state.lang) {
                    if !word.as_bytes().iter().any(u8::is_ascii_uppercase) {
                        capitalise_word_in_place(word, state.lang);
                    }
                } else {
                    let lower = CASE_MAPPER.lowercase_to_string(word, state.lang);
                    if word.as_str() == lower.as_ref() {
                        *word = capitalise_word(word, state.lang);
                    }
                }
            }
        }
        TextCaseMode::Lowercase | TextCaseMode::Uppercase => unreachable!(),
    }

    wordle.join()
}

/// Port of `citeproc-js` `quoteFix` / `pushQuoteState` / `tryOpen` / `tryClose`.
///
/// Returns `Some(pos)` when a quote is unmatched (e.g. an apostrophe `’` or
/// mismatched quote) and the first character of the segment following that
/// quote should be restored to its original case.
fn quote_fix(quote_state: &mut Vec<QuoteFrame>, tag: &str, pos: SegmentPos) -> Option<SegmentPos> {
    let opener_params: Option<(&'static str, &'static str)> = match tag {
        " \"" => Some((" '", "\"")),
        " '" => Some((" \"", "'")),
        "\u{2018}" => Some(("\u{2018}", "\u{2019}")),
        "\u{201C}" => Some(("\u{201C}", "\u{201D}")),
        _ => None,
    };

    if let Some((opener, closer)) = opener_params {
        if quote_state.is_empty()
            || quote_state
                .last()
                .is_some_and(|top| top.opener == tag)
        {
            quote_state.push(QuoteFrame {
                opener,
                closer,
                pos,
            });
            return None;
        } else {
            let prev_pos = quote_state.pop().map(|f| f.pos);
            quote_state.push(QuoteFrame {
                opener,
                closer,
                pos,
            });
            return prev_pos;
        }
    }

    if matches!(tag, "\"" | "'" | "\u{2019}" | "\u{201D}") {
        if quote_state
            .last()
            .is_some_and(|top| top.closer == tag)
        {
            quote_state.pop();
            None
        } else {
            Some(pos)
        }
    } else {
        None
    }
}

/// Restore the first character of `tokenized[pos.chunk_idx].strings[pos.seg_idx]`
/// back to its original character from `orig_strings`.
fn restore_first_char(tokenized: &mut [ChunkTokens], pos: SegmentPos) {
    let Some(ChunkTokens::Text(d)) = tokenized.get_mut(pos.chunk_idx) else {
        return;
    };
    let (Some(orig), Some(curr)) = (
        d.orig_strings.get(pos.seg_idx),
        d.strings.get_mut(pos.seg_idx),
    ) else {
        return;
    };
    let Some(orig_ch) = orig.chars().next() else {
        return;
    };
    let Some(curr_ch) = curr.chars().next() else {
        return;
    };
    if orig_ch != curr_ch {
        let mut restored = String::with_capacity(orig_ch.len_utf8() + curr.len() - curr_ch.len_utf8());
        restored.push(orig_ch);
        restored.push_str(&curr[curr_ch.len_utf8()..]);
        *curr = restored;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title(s: &str) -> String {
        transform_str(s, TextCaseMode::Title, &TextCaseOptions::new())
    }

    fn sentence(s: &str) -> String {
        transform_str(s, TextCaseMode::Sentence, &TextCaseOptions::new())
    }

    fn cap_first(s: &str) -> String {
        transform_str(s, TextCaseMode::CapitalizeFirst, &TextCaseOptions::new())
    }

    fn cap_all(s: &str) -> String {
        transform_str(s, TextCaseMode::CapitalizeAll, &TextCaseOptions::new())
    }

    #[test]
    fn default_stop_words_are_sorted() {
        for pair in DEFAULT_STOP_WORDS.windows(2) {
            assert!(
                pair[0] < pair[1],
                "DEFAULT_STOP_WORDS out of order: {:?} >= {:?}",
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn locale_aware_case_mapping_turkish_greek_lithuanian_dutch() {
        // Turkish dotted / dotless I
        assert_eq!(to_uppercase("i", Some("tr")), "İ");
        assert_eq!(to_uppercase("ı", Some("tr")), "I");
        assert_eq!(to_lowercase("I", Some("tr")), "ı");
        assert_eq!(to_lowercase("İ", Some("tr")), "i");

        // Exact CSL test textcase_LocaleUnicode.txt
        assert_eq!(
            transform_str(
                "ic and ıd TR",
                TextCaseMode::Uppercase,
                &TextCaseOptions::new().with_locale("tr")
            ),
            "İC AND ID TR"
        );
        assert_eq!(
            transform_str(
                "ia and ıb EN",
                TextCaseMode::Uppercase,
                &TextCaseOptions::new().with_locale("en")
            ),
            "IA AND IB EN"
        );
        // Invalid locale tag must fall back cleanly without panicking
        assert_eq!(
            transform_str(
                "bad language code",
                TextCaseMode::Uppercase,
                &TextCaseOptions::new().with_locale("original-one hello")
            ),
            "BAD LANGUAGE CODE"
        );

        // Greek final sigma
        assert_eq!(to_lowercase("ΟΣ", Some("el")), "ος");
        assert_eq!(to_lowercase("Σ", Some("el")), "σ");

        // Dutch ij titlecasing
        assert_eq!(to_titlecase("ijs", Some("nl")), "IJs");

        // German sharp s
        assert_eq!(to_uppercase("straße", Some("de")), "STRASSE");
    }

    #[test]
    fn title_case_basic_colons_punct_and_last_word() {
        // First & last word always capitalized even when stopwords
        assert_eq!(title("the end of the world"), "The End of the World");
        assert_eq!(title("a song to die for"), "A Song to Die For");
        assert_eq!(title("a song to die for."), "A Song to Die For.");

        // Post-colon, question, exclamation subtitle capitalization
        assert_eq!(title("foo: a bar"), "Foo: A Bar");
        assert_eq!(title("foo! a bar"), "Foo! A Bar");
        assert_eq!(title("foo? a bar"), "Foo? A Bar");
        assert_eq!(
            title("John von Doe: an about up life"),
            "John von Doe: An about up Life"
        );
        assert_eq!(title("John van Doe? a life"), "John van Doe? A Life");
        assert_eq!(title("John d'Doe! a life"), "John d'Doe! A Life");
        assert_eq!(title("John d’Doe! a life"), "John d’Doe! A Life");
        assert_eq!(title("John de Doe a life"), "John de Doe a Life");
    }

    #[test]
    fn title_case_hyphens_dashes_slashes_and_single_chars() {
        // textcase_TitleCaseWithHyphens.txt
        assert_eq!(
            title("Out-of-fashion initiatives: a second story"),
            "Out-of-Fashion Initiatives: A Second Story"
        );
        // textcase_StopWordBeforeHyphen.txt
        assert_eq!(
            title("Employee pro-environmental behavior"),
            "Employee Pro-Environmental Behavior"
        );
        // textcase_LastChar.txt
        assert_eq!(title("07-x"), "07-x");
        assert_eq!(title("07-x test"), "07-x Test");
        // textcase_TitleWithEnDash.txt
        assert_eq!(
            title("Closing the scientist–practitioner gap: studies from 2016 with significant practical utility"),
            "Closing the Scientist–Practitioner Gap: Studies from 2016 with Significant Practical Utility"
        );
        // textcase_TitleWithEmDash.txt
        assert_eq!(
            title("Relationship of core self-evaluation traits—self-esteem, generalized self-efficacy, locus of control, and emotional stability—with job satisfaction and job performance: a meta-analysis"),
            "Relationship of Core Self-Evaluation Traits—Self-Esteem, Generalized Self-Efficacy, Locus of Control, and Emotional Stability—with Job Satisfaction and Job Performance: A Meta-Analysis"
        );
        // Slashes (textcase_TitleCapitalization2.txt)
        assert_eq!(title("a cat/mouse game"), "A Cat/Mouse Game");
        // Non-breaking space (textcase_TitleCaseWithNonBreakSpace.txt)
        assert_eq!(
            title("The physical\u{00A0}volcanology of the 1600 eruption of Huaynaputina"),
            "The Physical\u{00A0}Volcanology of the 1600 Eruption of Huaynaputina"
        );
    }

    #[test]
    fn title_case_quotes_and_apostrophes() {
        // textcase_InQuotes.txt
        assert_eq!(
            title("from \"distance\" to \"friction\": substituting metaphors and redirecting intercultural research for"),
            "From \"Distance\" to \"Friction\": Substituting Metaphors and Redirecting Intercultural Research For"
        );
        // textcase_AfterQuote.txt
        assert_eq!(
            title("The “new Career” and Organizational Commitment"),
            "The “New Career” and Organizational Commitment"
        );
        // textcase_NoSpaceBeforeApostrophe.txt
        assert_eq!(
            title("Response to Shafi'i comment"),
            "Response to Shafi'i Comment"
        );
        assert_eq!(
            title("Response to Shafi’i comment"),
            "Response to Shafi’i Comment"
        );
        assert_eq!(
            title("Response to Shafi`i comment"),
            "Response to Shafi`i Comment"
        );
        // Contractions
        assert_eq!(title("don't stop believing"), "Don't Stop Believing");
        assert_eq!(title("we’re going home"), "We’re Going Home");
    }

    #[test]
    fn title_case_internal_uppercase_acronyms_and_lone_greek() {
        // Internal uppercase preserved
        assert_eq!(title("iPad is a thing"), "iPad Is a Thing");
        assert_eq!(
            title("using iPhone and LaTeX for DNA pH analysis"),
            "Using iPhone and LaTeX for DNA pH Analysis"
        );
        assert_eq!(title("UK"), "UK");
        assert_eq!(
            title("Review of Book by A.N. Author"),
            "Review of Book by A.N. Author"
        );
        assert_eq!(
            title("Writings on UK people and places"),
            "Writings on UK People and Places"
        );

        // Lone Greek letters preserved (textcase_NonEnglishChars.txt)
        assert_eq!(
            title("Saline solution of β-carotine"),
            "Saline Solution of β-Carotine"
        );
        assert_eq!(
            title("Saline solution of beta-carotine"),
            "Saline Solution of Beta-Carotine"
        );
        assert_eq!(title("α-helix structure"), "α-Helix Structure");
    }

    #[test]
    fn title_case_protected_chunks_and_final_nocase() {
        // textcase_TitleCapitalization.txt
        let chunks = [
            CaseChunk::Text("This IS a pen that is a "),
            CaseChunk::Protected("smith"),
            CaseChunk::Text(" pencil"),
        ];
        let out = transform_chunks(&chunks, TextCaseMode::Title, &TextCaseOptions::new());
        assert_eq!(out, vec!["This IS a Pen That Is a ", "smith", " Pencil"]);

        // textcase_TitleCaseWithFinalNocase.txt: "the" before Protected("Universe") must NOT be capitalized!
        let chunks = [
            CaseChunk::Text("The "),
            CaseChunk::Protected("Mirror"),
            CaseChunk::Text(", the "),
            CaseChunk::Protected("Window"),
            CaseChunk::Text(", and the "),
            CaseChunk::Protected("Telescope"),
            CaseChunk::Text(": "),
            CaseChunk::Protected("How Renaissance Linear Perspective Changed Our Vision"),
            CaseChunk::Text(" of the "),
            CaseChunk::Protected("Universe"),
        ];
        let out = transform_chunks(&chunks, TextCaseMode::Title, &TextCaseOptions::new());
        assert_eq!(
            out.concat(),
            "The Mirror, the Window, and the Telescope: How Renaissance Linear Perspective Changed Our Vision of the Universe"
        );
    }

    #[test]
    fn sentence_case_preserves_protected_and_internal_uppercase() {
        // textcase_SentenceCapitalization.txt
        let chunks = [
            CaseChunk::Text("This is a Pen that is a "),
            CaseChunk::Protected("Smith"),
            CaseChunk::Text(" Pencil"),
        ];
        let out = transform_chunks(&chunks, TextCaseMode::Sentence, &TextCaseOptions::new());
        assert_eq!(out, vec!["This is a pen that is a ", "Smith", " pencil"]);

        // Internal uppercase words preserved
        assert_eq!(
            sentence("Using iPhone and LaTeX for DNA pH Measurement"),
            "Using iPhone and LaTeX for DNA pH measurement"
        );
        assert_eq!(sentence("iPhone is Great"), "iPhone is great");

        // All-uppercase string lowers subsequent words
        assert_eq!(sentence("THIS IS ALL UPPERCASE"), "This is all uppercase");
    }

    #[test]
    fn capitalize_first_and_capitalize_all() {
        // textcase_CapitalizeFirst.txt
        let chunks = [
            CaseChunk::Text("this is a Pen that is a "),
            CaseChunk::Protected("Smith"),
            CaseChunk::Text(" Pencil"),
        ];
        let out = transform_chunks(
            &chunks,
            TextCaseMode::CapitalizeFirst,
            &TextCaseOptions::new(),
        );
        assert_eq!(out, vec!["This is a Pen that is a ", "Smith", " Pencil"]);
        assert_eq!(cap_first("iPhone is great"), "iPhone is great");

        // textcase_CapitalizeAll.txt
        let chunks = [
            CaseChunk::Text("This IS a Pen that is a "),
            CaseChunk::Protected("SMITH"),
            CaseChunk::Text(" Pencil"),
        ];
        let out = transform_chunks(
            &chunks,
            TextCaseMode::CapitalizeAll,
            &TextCaseOptions::new(),
        );
        assert_eq!(out, vec!["This IS A Pen That Is A ", "SMITH", " Pencil"]);
        assert_eq!(cap_all("using iPhone and pH"), "Using iPhone And pH");
    }

    #[test]
    fn non_english_locale_gating_for_title_and_sentence() {
        let de = TextCaseOptions::new().with_locale("de-DE");
        assert_eq!(
            transform_str("Review of book by A.N. author", TextCaseMode::Title, &de),
            "Review of book by A.N. author"
        );
        // Sentence case runs in non-English locales (only Title case is English-gated)
        assert_eq!(
            transform_str("Der Mann und die Frau", TextCaseMode::Sentence, &de),
            "Der mann und die frau"
        );
        // Uppercase / Lowercase still apply for non-English locales
        assert_eq!(
            transform_str("straße", TextCaseMode::Uppercase, &de),
            "STRASSE"
        );

        let en = TextCaseOptions::new().with_locale("en-GB");
        assert_eq!(
            transform_str("Review of book by A.N. author", TextCaseMode::Title, &en),
            "Review of Book by A.N. Author"
        );
    }

    #[test]
    fn custom_stop_words_override() {
        let custom = StopWords::from_words(["foo", "bar"]);
        let opts = TextCaseOptions::new().with_stop_words(Cow::Borrowed(&custom));
        assert_eq!(
            transform_str("the foo of bar baz", TextCaseMode::Title, &opts),
            "The foo Of bar Baz"
        );
    }

    #[test]
    fn edge_cases_empty_orphan_quotes_and_cross_chunk_boundaries() {
        let opts = TextCaseOptions::new();
        assert_eq!(transform_str("", TextCaseMode::Title, &opts), "");
        assert_eq!(transform_str("", TextCaseMode::Sentence, &opts), "");
        assert_eq!(transform_chunks(&[], TextCaseMode::Title, &opts), Vec::<String>::new());

        // Cross-chunk colon preserves subtitle capitalization
        let chunks = [CaseChunk::Text("title: "), CaseChunk::Text("a subtitle")];
        assert_eq!(
            transform_chunks(&chunks, TextCaseMode::Title, &opts),
            vec!["Title: ", "A Subtitle"]
        );

        // Cross-chunk hyphen before stop-word
        let chunks = [CaseChunk::Text("Employee pro"), CaseChunk::Text("-environmental")];
        assert_eq!(
            transform_chunks(&chunks, TextCaseMode::Title, &opts),
            vec!["Employee Pro", "-Environmental"]
        );

        // Unmatched orphan opening quote never panics and restores first char
        assert_eq!(title("hello “world"), "Hello “world");

        // Lithuanian combining dot above preserved on lowercase I with accent
        assert_eq!(to_lowercase("Ì", Some("lt")), "i\u{0307}\u{0300}");
    }

    #[test]
    fn ascii_fast_path_matches_icu4x_and_turkic_exclusions() {
        // grapheme_count parity (including CRLF fallback)
        for sample in [
            "",
            "a",
            "of",
            "hello",
            "a\r\nb",
            "a\rb",
            "\u{03b2}",
            "\u{03b2}\u{0301}",
            "supercalifragilisticexpialidocious",
        ] {
            assert_eq!(
                grapheme_count(sample),
                sample.graphemes(true).count(),
                "grapheme_count mismatch for {:?}",
                sample
            );
        }

        // is_lone_greek_letter parity
        for sample in [
            "",
            "a",
            "ab",
            "\u{03b2}",
            "\u{03b1}",
            "\u{03a9}",
            "\u{03b2}\u{0301}",
            "\u{03b1}\u{03b2}",
            "\u{00e9}",
        ] {
            let mut graphemes = sample.graphemes(true);
            let ref_lone_greek = match (graphemes.next(), graphemes.next()) {
                (Some(first), None) => {
                    let mut chars = first.chars();
                    matches!(chars.next(), Some('\u{0370}'..='\u{03FF}')) && chars.next().is_none()
                }
                _ => false,
            };
            assert_eq!(
                is_lone_greek_letter(sample),
                ref_lone_greek,
                "is_lone_greek_letter mismatch for {:?}",
                sample
            );
        }

        // Direct parity of ASCII fast paths vs ICU4X CaseMapper across locales and words
        let locales = [
            None,
            Some("en-US"),
            Some("de-DE"),
            Some("lt"),
            Some("nl"),
            Some("el"),
            Some("tr"),
            Some("tr-TR"),
            Some("az"),
            Some("az_AZ"),
        ];
        let words = [
            "",
            "plain",
            "PLAIN",
            "iPhone",
            "LaTeX",
            "pH",
            "istanbul",
            "ISTANBUL",
            "the",
            "a",
            "07-x",
            "  indented",
        ];
        for loc in locales {
            let lang = parse_lang_id(loc);
            for w in words {
                assert_eq!(
                    to_uppercase(w, loc).as_ref(),
                    CASE_MAPPER.uppercase_to_string(w, &lang).as_ref(),
                    "to_uppercase mismatch for {:?} loc={:?}",
                    w,
                    loc
                );
                assert_eq!(
                    to_lowercase(w, loc).as_ref(),
                    CASE_MAPPER.lowercase_to_string(w, &lang).as_ref(),
                    "to_lowercase mismatch for {:?} loc={:?}",
                    w,
                    loc
                );

                let ref_internal = {
                    let mut chars = w.chars();
                    match chars.next() {
                        None => false,
                        Some(_) => {
                            let rest = chars.as_str();
                            !rest.is_empty()
                                && rest != CASE_MAPPER.lowercase_to_string(rest, &lang).as_ref()
                        }
                    }
                };
                assert_eq!(
                    has_internal_uppercase(w, &lang),
                    ref_internal,
                    "has_internal_uppercase mismatch for {:?} loc={:?}",
                    w,
                    loc
                );

                let ref_cap = {
                    let trimmed_start = w.trim_start();
                    let leading_ws = &w[..w.len() - trimmed_start.len()];
                    if trimmed_start.is_empty() || is_lone_greek_letter(trimmed_start) {
                        w.to_owned()
                    } else {
                        let mut chars = trimmed_start.chars();
                        let first = chars.next().unwrap();
                        let upper = CASE_MAPPER
                            .uppercase_to_string(&trimmed_start[..first.len_utf8()], &lang);
                        format!("{}{}{}", leading_ws, upper, chars.as_str())
                    }
                };
                assert_eq!(
                    capitalise_word(w, &lang),
                    ref_cap,
                    "capitalise_word mismatch for {:?} loc={:?}",
                    w,
                    loc
                );
                let mut in_place = w.to_owned();
                capitalise_word_in_place(&mut in_place, &lang);
                assert_eq!(in_place, ref_cap);
            }
        }

        // Turkic ("tr" / "az") exclusion preserves dotted/dotless I behavior
        for turkic in ["tr", "tr-TR", "az", "az_AZ"] {
            let title_opts = TextCaseOptions::new()
                .with_locale(turkic)
                .with_gate_non_english(false);
            assert_eq!(
                transform_str("in istanbul", TextCaseMode::Title, &title_opts),
                "\u{0130}n \u{0130}stanbul"
            );
            assert_eq!(
                transform_str("in the middle", TextCaseMode::Title, &title_opts),
                "\u{0130}n the Middle"
            );
            assert_eq!(
                transform_str("the end in", TextCaseMode::Title, &title_opts),
                "The End \u{0130}n"
            );

            let opts = TextCaseOptions::new().with_locale(turkic);
            assert_eq!(
                transform_str("istanbul is nice", TextCaseMode::CapitalizeFirst, &opts),
                "\u{0130}stanbul is nice"
            );
            assert_eq!(
                transform_str("in istanbul", TextCaseMode::CapitalizeAll, &opts),
                "\u{0130}n \u{0130}stanbul"
            );
            assert_eq!(
                transform_str("istanbul is nice", TextCaseMode::Sentence, &opts),
                "\u{0130}stanbul is nice"
            );
            assert_eq!(
                transform_str("ISTANBUL IS NICE", TextCaseMode::Sentence, &opts),
                "Istanbul \u{0131}s n\u{0131}ce"
            );
            assert_eq!(
                transform_str(
                    "Using iPhone and LaTeX for pH",
                    TextCaseMode::Sentence,
                    &opts
                ),
                "Using iPhone and LaTeX for pH"
            );
        }

        // Non-Turkic English/German/Lithuanian/Dutch ASCII fast paths
        for loc in ["en-US", "de-DE", "lt", "nl"] {
            let title_opts = TextCaseOptions::new()
                .with_locale(loc)
                .with_gate_non_english(false);
            assert_eq!(
                transform_str(
                    "using iPhone and LaTeX for DNA pH analysis",
                    TextCaseMode::Title,
                    &title_opts
                ),
                "Using iPhone and LaTeX for DNA pH Analysis"
            );
            assert_eq!(
                transform_str("a song to die for", TextCaseMode::Title, &title_opts),
                "A Song to Die For"
            );
            assert_eq!(
                transform_str("foo and a", TextCaseMode::Title, &title_opts),
                "Foo and a"
            );
            assert_eq!(
                transform_str("the", TextCaseMode::Title, &title_opts),
                "The"
            );

            let sent_opts = TextCaseOptions::new().with_locale(loc);
            assert_eq!(
                transform_str("THIS IS ALL UPPERCASE", TextCaseMode::Sentence, &sent_opts),
                "This is all uppercase"
            );
            assert_eq!(
                transform_str(
                    "Using iPhone and LaTeX for pH",
                    TextCaseMode::Sentence,
                    &sent_opts
                ),
                "Using iPhone and LaTeX for pH"
            );
            assert_eq!(
                transform_str("iPhone", TextCaseMode::Lowercase, &sent_opts),
                "iphone"
            );
            assert_eq!(
                transform_str("iPhone", TextCaseMode::Uppercase, &sent_opts),
                "IPHONE"
            );
        }

        // Long (>32 byte) stop-word handling in mid and final positions
        let long_sw = StopWords::from_words(["supercalifragilisticexpialidociousword"]);
        let long_opts = TextCaseOptions::new().with_stop_words(Cow::Borrowed(&long_sw));
        assert_eq!(
            transform_str(
                "the supercalifragilisticexpialidociousword end",
                TextCaseMode::Title,
                &long_opts
            ),
            "The supercalifragilisticexpialidociousword End"
        );
        assert_eq!(
            transform_str(
                "the end supercalifragilisticexpialidociousword",
                TextCaseMode::Title,
                &long_opts
            ),
            "The End Supercalifragilisticexpialidociousword"
        );
    }
}
