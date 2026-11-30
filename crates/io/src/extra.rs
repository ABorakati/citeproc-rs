// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2018 Corporation for Digital Scholarship

//! Pure-Rust port of `citeproc-js`'s `note`/`extra` field hack parser
//! (`CSL.parseNoteFieldHacks` in `src/load.js`) and `page-first` extraction
//! (in `src/build.js`).
//!
//! Standalone with zero external crate dependencies so it compiles cleanly both
//! inside `citeproc-io` and standalone with `rustc --test` for `wasm32` or native.

/// A name parsed from a `note` / `extra` field hack line or `{:key: val}` block.
///
/// Mirrors `citeproc-js`'s `CSL.parseNoteFieldHacks` behavior:
/// - `Family || Given` splits into `Person { family, given }` (splitting on
///   `||` with surrounding whitespace trimmed).
/// - Single part without `||` becomes `Literal(val)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ParsedExtraName {
    Literal(String),
    Person {
        family: String,
        given: String,
    },
}

/// Result of parsing `note` / `extra` field hacks from a reference's `note` string.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedExtra {
    /// Ordinary / text / numeric CSL variables extracted from `note`
    /// (CSL variable name -> value, e.g., `"DOI"`, `"PMID"`, `"PMCID"`,
    /// `"citation-key"`, `"status"`, `"original-title"`,
    /// `"container-title-short"`, etc.).
    pub ordinary: Vec<(String, String)>,
    /// Date variables extracted from `note` (date variable name -> raw date string,
    /// e.g., `"original-date"`, `"event-date"`, `"available-date"`, `"issued"`, etc.).
    pub dates: Vec<(String, String)>,
    /// Name variables extracted from `note` (name variable name -> parsed names,
    /// e.g., `"illustrator"`, `"editor"`, `"translator"`, `"original-author"`,
    /// `"director"`, etc.).
    pub names: Vec<(String, Vec<ParsedExtraName>)>,
    /// CSL item type if `type: ...` or `{:type: ...}` was specified.
    pub csl_type: Option<String>,
    /// Remaining note text with extracted field-hack lines/blocks stripped,
    /// `None` if empty after trimming.
    pub remaining_note: Option<String>,
}

/// Date variable names recognized by `citeproc-js` (`CSL.DATE_VARIABLES` in `src/load.js`,
/// plus `container` from CSL-JSON schema).
const DATE_VARIABLES: &[&str] = &[
    "accessed",
    "available-date",
    "container",
    "event-date",
    "issued",
    "locator-date",
    "original-date",
    "publication-date",
    "submitted",
    // citeproc-js includes these two in CSL.DATE_VARIABLES directly
    "alt-issued",
    "alt-event",
];

/// Name variable names recognized by `citeproc-js` (`CSL.NAME_VARIABLES` in `src/load.js`,
/// plus `authority` and `editortranslator` from CSL-M/CSL-JSON).
const NAME_VARIABLES: &[&str] = &[
    "author",
    "chair",
    "collection-editor",
    "commenter",
    "compiler",
    "composer",
    "container-author",
    "contributor",
    "curator",
    "director",
    "editor",
    "editor-translator",
    "editortranslator",
    "editorial-director",
    "executive-producer",
    "guest",
    "host",
    "illustrator",
    "interviewer",
    "narrator",
    "organizer",
    "original-author",
    "performer",
    "producer",
    "recipient",
    "reviewed-author",
    "script-writer",
    "series-creator",
    "translator",
];

/// Canonical uppercase CSL variables.
const UPPERCASE_VARIABLES: &[(&str, &str)] = &[
    ("doi", "DOI"),
    ("isbn", "ISBN"),
    ("issn", "ISSN"),
    ("pmcid", "PMCID"),
    ("pmid", "PMID"),
    ("url", "URL"),
];

/// Known ordinary / numeric CSL variables (for normalizing human-readable labels
/// like `"Citation Key"` -> `"citation-key"` or `"Archive Location"` -> `"archive-location"`).
///
/// Note: `citeproc-js` accepts any matching `([\-_a-z]+|[A-Z]+)` key as a field
/// hack (including `alt-*` variants and custom/CSL-M fields like `jurisdiction`),
/// so unknown normalized keys are still preserved as ordinary variables if they
/// conform to the `citeproc-js` key syntax.
fn canonicalize_ordinary_key(canon: &str) -> String {
    for &(lower, upper) in UPPERCASE_VARIABLES {
        if canon == lower {
            return upper.to_owned();
        }
    }
    match canon {
        "short-title" | "shorttitle" => "title-short".to_owned(),
        "journal-abbreviation" => "container-title-short".to_owned(),
        "archive-location" | "archive_location" => "archive_location".to_owned(),
        "archive-collection" | "archive_collection" => "archive-collection".to_owned(),
        _ => canon.to_owned(),
    }
}

fn is_date_variable(key: &str) -> bool {
    let base = key.strip_prefix("alt-").unwrap_or(key);
    DATE_VARIABLES.iter().any(|&v| v == base)
}

fn is_name_variable(key: &str) -> bool {
    let base = key.strip_prefix("alt-").unwrap_or(key);
    NAME_VARIABLES.iter().any(|&v| v == base)
}

/// Checks whether a raw key in `{:key: val}` or `key: val` is syntactically valid.
///
/// Matches `citeproc-js` `NOTE_FIELD_REGEXP` (`/^([\-_a-z]+|[A-Z]+):\s*([^\}]+)$/`)
/// plus Zotero/CSL Extra Title-Case/space-separated keys such as `"Original Date"`,
/// `"Citation Key"`, `"Container Title Short"`, `"Archive Location"`, etc.
fn normalize_key(raw_key: &str) -> Option<String> {
    if raw_key.is_empty() {
        return None;
    }

    // Strict citeproc-js fast-path:
    // 1. All lowercase + `-` / `_` (e.g. `original-date`, `archive_location`, `collection-number`)
    // 2. All ASCII uppercase (e.g. `DOI`, `PMID`, `PMCID`, `ISBN`, `ISSN`, `URL`)
    let is_lower_slug = raw_key
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b == b'-' || b == b'_');
    let is_upper_acronym = raw_key.bytes().all(|b| b.is_ascii_uppercase());

    if is_lower_slug {
        // Keep `archive_location` as-is if already underscore, or keep hyphens/underscores
        // Wait: in `citeproc-js` `[\-_a-z]+` preserves `-` and `_` as-is, except
        // human-readable keys with spaces/capitals normalize spaces/underscores to hyphens.
        let canon = canonicalize_ordinary_key(raw_key);
        if canon == "note" {
            return None;
        }
        return Some(canon);
    }
    if is_upper_acronym {
        let lower = raw_key.to_ascii_lowercase();
        for &(l, u) in UPPERCASE_VARIABLES {
            if lower == l {
                return Some(u.to_owned());
            }
        }
        // Other all-uppercase keys (citeproc-js preserves raw key if all-caps, e.g. `PMID`, `DOI`, etc.)
        return Some(raw_key.to_owned());
    }

    // Zotero Extra / human-readable Title-Case / space-delimited keys:
    // e.g. "Original Date", "Citation Key", "Container Title Short", "Title Short".
    // Must start with ASCII alphabetic and contain only ASCII alphabetic, space, `_`, `-`
    // (no leading/trailing junk, no punctuation, no digits that indicate prose like "Figure 1: ...").
    let trimmed = raw_key.trim();
    if trimmed.is_empty() {
        return None;
    }
    let first = trimmed.as_bytes()[0];
    if !first.is_ascii_alphabetic() {
        return None;
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphabetic() || b == b' ' || b == b'_' || b == b'-')
    {
        return None;
    }

    // Normalize whitespace/underscores to single `-` and lowercase
    let mut normalized = String::with_capacity(trimmed.len());
    let mut prev_dash = false;
    for b in trimmed.bytes() {
        if b == b' ' || b == b'_' || b == b'-' {
            if !prev_dash && !normalized.is_empty() {
                normalized.push('-');
                prev_dash = true;
            }
        } else {
            normalized.push((b as char).to_ascii_lowercase());
            prev_dash = false;
        }
    }
    if normalized.ends_with('-') {
        normalized.pop();
    }
    if normalized.is_empty() {
        return None;
    }

    // For mixed-case/spaced keys, require either:
    // - It maps to a known uppercase/ordinary/date/name/type variable, OR
    // - It has at least one space/hyphen/underscore or is a known single-word variable.
    // Wait: what about prose like `"Note: something"` or `"Warning: do not cite"` or `"ArticleType: ..."`?
    // In citeproc-js: `NOTE_FIELD_REGEXP` is `/^([\-_a-z]+|[A-Z]+):\s*([^\}]+)$/`, so capitalized
    // prose like `"Note: foo"` or `"Warning: bar"` or `"ArticleType: research-article"` does NOT match
    // in citeproc-js! Only Zotero-style Title-Case CSL field names (like `Original Date`, `Citation Key`,
    // `Author`, `Translator`, `Type`, `Status`, `Publisher`, etc.) should be recognized when mixed-case.
    let canon = canonicalize_ordinary_key(&normalized);
    if canon == "type"
        || is_date_variable(&canon)
        || is_name_variable(&canon)
        || is_known_ordinary_variable(&canon)
    {
        Some(canon)
    } else {
        None
    }
}

fn is_known_ordinary_variable(key: &str) -> bool {
    let base = key.strip_prefix("alt-").unwrap_or(key);
    matches!(
        base,
        "DOI"
            | "ISBN"
            | "ISSN"
            | "PMCID"
            | "PMID"
            | "URL"
            | "abstract"
            | "annote"
            | "archive"
            | "archive-collection"
            | "archive-place"
            | "archive_location"
            | "authority"
            | "call-number"
            | "chapter-number"
            | "citation-key"
            | "citation-label"
            | "citation-number"
            | "collection-number"
            | "collection-title"
            | "collection-title-short"
            | "committee"
            | "container-title"
            | "container-title-short"
            | "dimensions"
            | "division"
            | "document-name"
            | "edition"
            | "event"
            | "event-place"
            | "event-title"
            | "first-reference-note-number"
            | "gazette-flag"
            | "genre"
            | "hereinafter"
            | "issue"
            | "jurisdiction"
            | "keyword"
            | "language"
            | "license"
            | "locator"
            | "locator-extra"
            | "medium"
            | "number"
            | "number-of-pages"
            | "number-of-volumes"
            | "original-publisher"
            | "original-publisher-place"
            | "original-title"
            | "page"
            | "page-first"
            | "part"
            | "part-number"
            | "part-title"
            | "printing"
            | "printing-number"
            | "publication-number"
            | "publisher"
            | "publisher-place"
            | "references"
            | "reviewed-genre"
            | "reviewed-title"
            | "scale"
            | "section"
            | "source"
            | "status"
            | "supplement"
            | "supplement-number"
            | "title"
            | "title-short"
            | "version"
            | "volume"
            | "volume-title"
            | "volume-title-short"
            | "year-suffix"
    )
}

/// Checks if a single line (without `\n`) matches `CSL.NOTE_FIELD_REGEXP` (or its
/// Zotero Title-Case equivalent): `Key: Value`, where value contains no `}`.
fn parse_note_field_line(line: &str) -> Option<(String, String)> {
    // Do not match leading whitespace before key (matches `^` in NOTE_FIELD_REGEXP),
    // though `\r` at line end can be stripped safely.
    let line = line.strip_suffix('\r').unwrap_or(line);
    let colon = line.find(':')?;
    let raw_key = &line[..colon];
    let after_colon = &line[colon + 1..];

    // NOTE_FIELD_REGEXP: /^([\-_a-z]+|[A-Z]+):\s*([^\}]+)$/
    // Note `[^\}]` rejects any `}` in the value and requires non-empty value after `\s*`!
    // Wait: if after_colon is only whitespace, `\s*` consumes it and `([^\}]+)` fails
    // unless `\s*` backtracks to match whitespace! In JS `/^...:\s*([^\}]+)$/`,
    // if `after_colon` is `"   "`, `\s*` backtracks to `"  "` and `([^\}]+)` matches `" "`,
    // then `val` is trimmed to `""`. Wait: in `parseNoteFieldHacks` `val` becomes `""`.
    // In `NOTE_FIELD_REGEXP`, `([^\}]+)` rejects `}` anywhere in `after_colon`.
    if after_colon.contains('}') {
        return None;
    }
    let val = after_colon.trim();
    if val.is_empty() {
        return None;
    }

    let key = normalize_key(raw_key)?;
    Some((key, val.to_owned()))
}

/// Finds all `{:key: val}` matches in a single line, matching `CSL.NOTE_FIELDS_REGEXP`:
/// `/\{:(?:[\-_a-z]+|[A-Z]+):[^\}]+\}/g` (extended to normalized keys like `{:Original Date: 1964}`).
///
/// Returns alternating segments like `citeproc-js`'s `elems` array:
/// `[plain_0, match_1, plain_2, match_3, ...]`
/// where odd indices are `(inner_without_braces_trimmed, raw_match)`?
/// Even simpler: we return `(leading_parts_and_matches)` replicating lines 428-445 of `load.js`.
fn expand_bracketed_line(line: &str, line_idx: usize) -> Vec<String> {
    // Scan for `{:...}` patterns on this line.
    // A valid `{:...}` match has:
    // - literal `{:`
    // - a valid key (no `:`, no `}`)
    // - literal `:`
    // - one or more non-`}` chars
    // - literal `}`
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut matches: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;

    while i + 3 < len {
        if bytes[i] == b'{' && bytes[i + 1] == b':' {
            // Find the colon ending the key (must be before any `}` or `\n`)
            let key_start = i + 2;
            let mut k = key_start;
            while k < len && bytes[k] != b':' && bytes[k] != b'}' {
                k += 1;
            }
            if k < len && bytes[k] == b':' {
                let raw_key = &line[key_start..k];
                if normalize_key(raw_key).is_some() {
                    // Find closing `}`
                    let val_start = k + 1;
                    let mut v = val_start;
                    while v < len && bytes[v] != b'}' {
                        v += 1;
                    }
                    if v < len && bytes[v] == b'}' && v > val_start {
                        // Valid `{:key:val}`!
                        matches.push((i, v + 1));
                        i = v + 1;
                        continue;
                    }
                }
            }
        }
        // Advance by one UTF-8 character safely
        if let Some(ch) = line[i..].chars().next() {
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    if matches.is_empty() {
        return vec![line.to_owned()];
    }

    // Build `elems`: [splt[0], m[0], splt[1], m[1], ..., splt[last]]
    let mut elems: Vec<String> = Vec::with_capacity(matches.len() * 2 + 1);
    let mut cursor = 0;
    for &(start, end) in &matches {
        elems.push(line[cursor..start].to_owned());
        elems.push(line[start..end].to_owned());
        cursor = end;
    }
    elems.push(line[cursor..].to_owned());

    // Mirror citeproc-js lines 436-443:
    // for (var j=1,jlen=elems.length;j<jlen;j += 2) {
    //     // Abort conversions if preceded by unparseable text
    //     if (elems[j-1].trim() && (i>0 || j>1) && !elems[j-1].match(CSL.NOTE_FIELD_REGEXP)) {
    //         break;
    //     } else {
    //         elems[j] = '\n' + elems[j].slice(2,-1).trim() + '\n';
    //     }
    // }
    let mut j = 1;
    while j < elems.len() {
        let prev_trimmed = elems[j - 1].trim();
        let preceded_by_unparseable = !prev_trimmed.is_empty()
            && (line_idx > 0 || j > 1)
            && parse_note_field_line(&elems[j - 1]).is_none();
        if preceded_by_unparseable {
            break;
        } else {
            let m = &elems[j];
            // Strip `{:` prefix and `}` suffix
            let inner = m[2..m.len() - 1].trim();
            elems[j] = format!("\n{}\n", inner);
        }
        j += 2;
    }

    let joined = elems.join("");
    joined.split('\n').map(|s| s.to_owned()).collect()
}

/// Parses `citeproc-js` `note` / `extra` field hacks from `note`.
///
/// Supports BOTH:
/// 1. Bracketed cheater syntax: `{:key: value}` (e.g. `{:original-date: 1964}`,
///    `{:translator:Quiggly || Bustamonte}`, `{:jurisdiction:us:ca}`, `{:type: dataset}`)
/// 2. Newline-delimited `Key: Value` lines (e.g. `Original Date: 1999`, `PMID: 12345`,
///    `DOI: 10.1000/xyz`, `Citation Key: foo`, `Illustrator: Smith || John C.`)
///
/// Follows `citeproc-js`'s `CSL.parseNoteFieldHacks` in `src/load.js`:
/// - Leading non-field text on the first line (index 0) is skipped rather than
///   halting field parsing, while any subsequent non-empty, non-field line halts
///   further field-hack extraction and preserves the rest of the note verbatim.
/// - Consumed field-hack lines/blocks are stripped from `remaining_note`.
/// - Names with `Family || Given` become `ParsedExtraName::Person { family, given }`,
///   and single-part names become `ParsedExtraName::Literal(...)`.
pub fn parse_note_field_hacks(note: &str) -> ParsedExtra {
    if note.is_empty() {
        return ParsedExtra::default();
    }

    // Phase 1: Expand `{:key: val}` bracketed cheater blocks line-by-line, then re-split on `\n`.
    let mut lines: Vec<String> = Vec::new();
    for (line_idx, raw_line) in note.split('\n').enumerate() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        lines.extend(expand_bracketed_line(line, line_idx));
    }

    // Phase 2: Iterate lines, extracting recognized field hacks until a non-field line
    // is encountered after line 0 (exact match to citeproc-js `load.js:451-496`).
    let mut parsed = ParsedExtra::default();

    for i in 0..lines.len() {
        let line = &lines[i];
        if line.trim().is_empty() {
            continue;
        }
        let Some((key, val)) = parse_note_field_line(line) else {
            if i == 0 {
                continue;
            } else {
                break;
            }
        };

        if key == "type" {
            parsed.csl_type = Some(val);
            lines[i].clear();
        } else if is_date_variable(&key) {
            // First wins for duplicate date lines (matching `citeproc-js/src/load.js:470`).
            if !parsed.dates.iter().any(|(k, _)| k == &key) {
                parsed.dates.push((key, val));
            }
            lines[i].clear();
        } else if is_name_variable(&key) {
            if let Some(parsed_name) = parse_extra_name(&val) {
                if let Some((_, list)) = parsed.names.iter_mut().find(|(k, _)| k == &key) {
                    list.push(parsed_name);
                } else {
                    parsed.names.push((key, vec![parsed_name]));
                }
            }
            lines[i].clear();
        } else {
            // Ordinary / numeric variable.
            // Note: citeproc-js sets `if (!Item[key]) { Item[key] = val; }` so first wins
            // on duplicate ordinary variables within the note (cf. `variables_CollectionTitleShort2.txt`
            // where `collection-title: Series: a title` wins over `collection-title: Container: a title`).
            if !parsed.ordinary.iter().any(|(k, _)| k == &key) {
                parsed.ordinary.push((key, val));
            }
            lines[i].clear();
        }
    }

    let remaining = lines.join("\n");
    let trimmed_remaining = remaining.trim();
    parsed.remaining_note = if trimmed_remaining.is_empty() {
        None
    } else {
        Some(trimmed_remaining.to_owned())
    };

    parsed
}

/// Parses a single name string from a note field hack (`Family || Given` or `Literal`).
fn parse_extra_name(val: &str) -> Option<ParsedExtraName> {
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((family_raw, given_raw)) = trimmed.split_once("||") {
        let family = family_raw.trim().to_owned();
        let given = given_raw.trim().to_owned();
        Some(ParsedExtraName::Person { family, given })
    } else {
        Some(ParsedExtraName::Literal(trimmed.to_owned()))
    }
}

/// Exact port of `citeproc-js`'s `page-first` derivation from `page` in `src/build.js` (lines 619-626):
///
/// ```js
/// if (Item.page) {
///     Item["page-first"] = Item.page;
///     var num = "" + Item.page;
///     var m = num.split(/\s*(?:&|, |-|\u2013)\s*/);
///     if (m[0].slice(-1) !== "\\") {
///         Item["page-first"] = m[0];
///     }
/// }
/// ```
///
/// Behavior:
/// - Returns `None` if `page` is empty (truthiness check `if (Item.page)` in JS).
/// - Splits at the first separator matching `\s*(?:&|, |-|\u2013)\s*`
///   (optional whitespace around `&`, `, `, `-`, or `\u{2013}` en-dash).
///   Note carefully: `,` only matches `", "` (comma followed by a literal space), NOT bare `,`!
/// - If the first segment ends with `\` (e.g. escaped hyphen `"54\\-57"`), `citeproc-js`
///   does NOT replace `Item["page-first"]` with `m[0]`, returning the full `page` string instead.
/// - Preserves leading prefixes like `"S12-S15"` -> `"S12"`, `"S213-S235"` -> `"S213"`,
///   `"142-145 & 235"` -> `"142"`.
pub fn extract_page_first(page: &str) -> Option<String> {
    if page.is_empty() {
        return None;
    }

    // Find the earliest match of `\s*(?:&|, |-|\u2013)\s*` in `page`.
    // Wait: in JS `num.split(/\s*(?:&|, |-|\u2013)\s*/)`, `m[0]` is simply the prefix
    // of `page` before the earliest separator match!
    // Because `\s*` is greedy at the start of the separator, any whitespace immediately
    // preceding the separator is consumed by `\s*` and excluded from `m[0]`.
    if let Some(split_pos) = find_first_page_separator_start(page) {
        let first = &page[..split_pos];
        if first.ends_with('\\') {
            Some(page.to_owned())
        } else {
            Some(first.to_owned())
        }
    } else {
        Some(page.to_owned())
    }
}

/// Returns the byte offset where the first match of `\s*(?:&|, |-|\u2013)\s*` begins.
fn find_first_page_separator_start(s: &str) -> Option<usize> {
    let mut iter = s.char_indices().peekable();
    while let Some(&(ws_start, ch)) = iter.peek() {
        if ch.is_whitespace() {
            // Skip contiguous whitespace to see if a separator token follows immediately.
            let mut lookahead = iter.clone();
            while let Some(&(_, wch)) = lookahead.peek() {
                if wch.is_whitespace() {
                    lookahead.next();
                } else {
                    break;
                }
            }
            if let Some(&(tok_idx, tok_ch)) = lookahead.peek() {
                if is_separator_at(s, tok_idx, tok_ch) {
                    return Some(ws_start);
                }
            }
            // Otherwise advance past this whitespace block
            while let Some(&(_, wch)) = iter.peek() {
                if wch.is_whitespace() {
                    iter.next();
                } else {
                    break;
                }
            }
        } else if is_separator_at(s, ws_start, ch) {
            return Some(ws_start);
        } else {
            iter.next();
        }
    }
    None
}

fn is_separator_at(s: &str, idx: usize, ch: char) -> bool {
    match ch {
        '&' | '-' | '\u{2013}' => true,
        ',' => s[idx + 1..].starts_with(' '),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bracketed_cheater_syntax() {
        let parsed = parse_note_field_hacks("{:original-date: 1964}");
        assert_eq!(
            parsed.dates,
            vec![("original-date".to_owned(), "1964".to_owned())]
        );
        assert_eq!(parsed.remaining_note, None);

        let parsed2 = parse_note_field_hacks("{:abstract:Rocky Mountain Time Zone}");
        assert_eq!(
            parsed2.ordinary,
            vec![(
                "abstract".to_owned(),
                "Rocky Mountain Time Zone".to_owned()
            )]
        );
        assert_eq!(parsed2.remaining_note, None);

        let parsed3 = parse_note_field_hacks("{:jurisdiction:us:ca}");
        assert_eq!(
            parsed3.ordinary,
            vec![("jurisdiction".to_owned(), "us:ca".to_owned())]
        );
        assert_eq!(parsed3.remaining_note, None);
    }

    #[test]
    fn test_bracketed_multiple_on_same_line_with_trailing_note() {
        let note = "{:collection-number:1921}{:jurisdiction:gb}\n[1921] All ER Rep 40";
        let parsed = parse_note_field_hacks(note);
        assert_eq!(
            parsed.ordinary,
            vec![
                ("collection-number".to_owned(), "1921".to_owned()),
                ("jurisdiction".to_owned(), "gb".to_owned()),
            ]
        );
        assert_eq!(
            parsed.remaining_note,
            Some("[1921] All ER Rep 40".to_owned())
        );
    }

    #[test]
    fn test_name_cheater_mixed_bracketed_and_line() {
        // Directly from citeproc-js fixture `name_CheaterNames.txt`
        let note = "{:translator:Quiggly || Bustamonte}\ntranslator:Smith||Jake{:translator: Brown || Biff }And then there were none.";
        let parsed = parse_note_field_hacks(note);
        assert_eq!(
            parsed.names,
            vec![(
                "translator".to_owned(),
                vec![
                    ParsedExtraName::Person {
                        family: "Quiggly".to_owned(),
                        given: "Bustamonte".to_owned(),
                    },
                    ParsedExtraName::Person {
                        family: "Smith".to_owned(),
                        given: "Jake".to_owned(),
                    },
                    ParsedExtraName::Person {
                        family: "Brown".to_owned(),
                        given: "Biff".to_owned(),
                    },
                ]
            )]
        );
        assert_eq!(
            parsed.remaining_note,
            Some("And then there were none.".to_owned())
        );
    }

    #[test]
    fn test_zotero_extra_lines_normalization() {
        let note = "\
Original Date: 1999
PMID: 12345
PMCID: PMC987654
DOI: 10.1000/xyz123
ISSN: 1234-5678
ISBN: 978-0-19-800000-0
URL: https://example.org/paper
Citation Key: smith1999
Status: forthcoming
Original Title: Война и мир
Container Title Short: J. Test.
Illustrator: Doe || Jane
Editor: World Health Organization
My plain note";

        let parsed = parse_note_field_hacks(note);
        assert_eq!(
            parsed.dates,
            vec![("original-date".to_owned(), "1999".to_owned())]
        );
        assert_eq!(
            parsed.ordinary,
            vec![
                ("PMID".to_owned(), "12345".to_owned()),
                ("PMCID".to_owned(), "PMC987654".to_owned()),
                ("DOI".to_owned(), "10.1000/xyz123".to_owned()),
                ("ISSN".to_owned(), "1234-5678".to_owned()),
                ("ISBN".to_owned(), "978-0-19-800000-0".to_owned()),
                ("URL".to_owned(), "https://example.org/paper".to_owned()),
                ("citation-key".to_owned(), "smith1999".to_owned()),
                ("status".to_owned(), "forthcoming".to_owned()),
                ("original-title".to_owned(), "Война и мир".to_owned()),
                ("container-title-short".to_owned(), "J. Test.".to_owned()),
            ]
        );
        assert_eq!(
            parsed.names,
            vec![
                (
                    "illustrator".to_owned(),
                    vec![ParsedExtraName::Person {
                        family: "Doe".to_owned(),
                        given: "Jane".to_owned(),
                    }]
                ),
                (
                    "editor".to_owned(),
                    vec![ParsedExtraName::Literal(
                        "World Health Organization".to_owned()
                    )]
                ),
            ]
        );
        assert_eq!(parsed.remaining_note, Some("My plain note".to_owned()));
    }

    #[test]
    fn test_case_insensitive_acronyms_and_type() {
        let note = "type: dataset\ndoi: 10.5555/1234\npmid: 999\npmcid: PMC111\nurl: https://a.b\nisbn: 123\nissn: 456";
        let parsed = parse_note_field_hacks(note);
        assert_eq!(parsed.csl_type, Some("dataset".to_owned()));
        assert_eq!(
            parsed.ordinary,
            vec![
                ("DOI".to_owned(), "10.5555/1234".to_owned()),
                ("PMID".to_owned(), "999".to_owned()),
                ("PMCID".to_owned(), "PMC111".to_owned()),
                ("URL".to_owned(), "https://a.b".to_owned()),
                ("ISBN".to_owned(), "123".to_owned()),
                ("ISSN".to_owned(), "456".to_owned()),
            ]
        );
        assert_eq!(parsed.remaining_note, None);

        let bracketed_type = parse_note_field_hacks("{:type: report}");
        assert_eq!(bracketed_type.csl_type, Some("report".to_owned()));
        assert_eq!(bracketed_type.remaining_note, None);
    }

    #[test]
    fn test_mixed_real_notes_and_stop_on_prose() {
        // Once a non-field line (after line 0) is hit, subsequent field-like lines are NOT consumed.
        let note = "DOI: 10.1/a\nThis is a real note\nPMID: 12345";
        let parsed = parse_note_field_hacks(note);
        assert_eq!(
            parsed.ordinary,
            vec![("DOI".to_owned(), "10.1/a".to_owned())]
        );
        assert_eq!(
            parsed.remaining_note,
            Some("This is a real note\nPMID: 12345".to_owned())
        );

        // Prose on line 0 does not abort field parsing on subsequent lines (citeproc-js load.js:457)
        let note2 = "Introductory remark\nDOI: 10.1/b\nOriginal Date: 1850";
        let parsed2 = parse_note_field_hacks(note2);
        assert_eq!(
            parsed2.ordinary,
            vec![("DOI".to_owned(), "10.1/b".to_owned())]
        );
        assert_eq!(
            parsed2.dates,
            vec![("original-date".to_owned(), "1850".to_owned())]
        );
        assert_eq!(
            parsed2.remaining_note,
            Some("Introductory remark".to_owned())
        );
    }

    #[test]
    fn test_duplicate_ordinary_and_multi_names() {
        // First ordinary value wins (matches citeproc-js `if (!Item[key])`)
        // Multiple name lines for the same role accumulate in order
        let note = "collection-title: Series: a title\ncollection-title: Container: a title\nillustrator: Smith || John C.\nillustrator: Brown || Karl T.";
        let parsed = parse_note_field_hacks(note);
        assert_eq!(
            parsed.ordinary,
            vec![("collection-title".to_owned(), "Series: a title".to_owned())]
        );
        assert_eq!(
            parsed.names,
            vec![(
                "illustrator".to_owned(),
                vec![
                    ParsedExtraName::Person {
                        family: "Smith".to_owned(),
                        given: "John C.".to_owned(),
                    },
                    ParsedExtraName::Person {
                        family: "Brown".to_owned(),
                        given: "Karl T.".to_owned(),
                    },
                ]
            )]
        );
    }

    #[test]
    fn test_alt_prefix_fields_and_crlf() {
        let note = "alt-translator: Clough||Lauretta\r\nalt-issued: 1996\r\nalt-publisher: Polity Press\r\n";
        let parsed = parse_note_field_hacks(note);
        assert_eq!(
            parsed.names,
            vec![(
                "alt-translator".to_owned(),
                vec![ParsedExtraName::Person {
                    family: "Clough".to_owned(),
                    given: "Lauretta".to_owned(),
                }]
            )]
        );
        assert_eq!(
            parsed.dates,
            vec![("alt-issued".to_owned(), "1996".to_owned())]
        );
        assert_eq!(
            parsed.ordinary,
            vec![("alt-publisher".to_owned(), "Polity Press".to_owned())]
        );
        assert_eq!(parsed.remaining_note, None);
    }

    #[test]
    fn test_malformed_inputs_never_panic() {
        let inputs = [
            "",
            "   \n\t\n  ",
            ": no key",
            "   : leading space",
            "DOI:",
            "DOI:   ",
            "{:}",
            "{::}",
            "{:unclosed",
            "{:doi:}",
            "{:doi:   }",
            "{:DOI: 10.1/a} trailing } brace",
            "doi: value with } brace",
            "Note: regular prose with colon",
            "ArticleType: research-article / Full publication date: Mar., 2000",
            "unicode: 日本語テスト — café",
            "Title Short: Shorty",
        ];
        for input in &inputs {
            let _ = parse_note_field_hacks(input);
        }
        let parsed = parse_note_field_hacks(": no key\nDOI:\nNote: regular prose");
        assert!(parsed.ordinary.is_empty());
        assert_eq!(
            parsed.remaining_note,
            Some(": no key\nDOI:\nNote: regular prose".to_owned())
        );

        let short_t = parse_note_field_hacks("Title Short: Shorty");
        assert_eq!(
            short_t.ordinary,
            vec![("title-short".to_owned(), "Shorty".to_owned())]
        );
    }

    #[test]
    fn test_extract_page_first() {
        assert_eq!(extract_page_first(""), None);
        assert_eq!(extract_page_first("42"), Some("42".to_owned()));
        assert_eq!(extract_page_first("12-20"), Some("12".to_owned()));
        assert_eq!(extract_page_first("10\u{2013}20"), Some("10".to_owned()));
        assert_eq!(extract_page_first("S12-S15"), Some("S12".to_owned()));
        assert_eq!(extract_page_first("S213-S235"), Some("S213".to_owned()));
        assert_eq!(extract_page_first("142-145 & 235"), Some("142".to_owned()));
        assert_eq!(extract_page_first("2703 \u{2013}2710"), Some("2703".to_owned()));
        assert_eq!(extract_page_first("10, 15, 20"), Some("10".to_owned()));
        assert_eq!(extract_page_first("10 & 15"), Some("10".to_owned()));
        // Bare comma without space is NOT a separator in citeproc-js `/\s*(?:&|, |-|\u2013)\s*/`
        assert_eq!(extract_page_first("1,234"), Some("1,234".to_owned()));
        assert_eq!(extract_page_first("1,234-1,240"), Some("1,234".to_owned()));
        // Escaped hyphen `\-`: m[0] ends with `\`, so citeproc-js keeps full page string
        assert_eq!(extract_page_first("54\\-57"), Some("54\\-57".to_owned()));
        assert_eq!(
            extract_page_first("70\\-72-83\\-84"),
            Some("70\\-72-83\\-84".to_owned())
        );
    }

    #[test]
    fn test_note_lines_preserved_authority_ordinary_and_first_date_wins() {
        // "Note: ..." must be preserved in remaining_note, never deleted as a field override
        let p1 = parse_note_field_hacks("Note: see appendix");
        assert!(p1.ordinary.is_empty());
        assert_eq!(p1.remaining_note.as_deref(), Some("Note: see appendix"));

        // Lowercase "note: ..." must also be preserved in remaining_note
        let p1_lower = parse_note_field_hacks("note: see appendix");
        assert!(p1_lower.ordinary.is_empty());
        assert_eq!(p1_lower.remaining_note.as_deref(), Some("note: see appendix"));

        // Extracted field followed by "Note: ..." preserves the Note line
        let p2 = parse_note_field_hacks("DOI: 10.1/2\nNote: see appendix");
        assert_eq!(
            p2.ordinary,
            vec![("DOI".to_owned(), "10.1/2".to_owned())]
        );
        assert_eq!(p2.remaining_note.as_deref(), Some("Note: see appendix"));

        // "authority: ..." is an ordinary CSL variable, NOT a name variable
        let p3 = parse_note_field_hacks("authority: Supreme Court");
        assert!(p3.names.is_empty());
        assert_eq!(
            p3.ordinary,
            vec![("authority".to_owned(), "Supreme Court".to_owned())]
        );
        assert_eq!(p3.remaining_note, None);

        // Duplicate date lines: first wins (citeproc-js/src/load.js:470)
        let p4 = parse_note_field_hacks("original-date: 1964\noriginal-date: 1999");
        assert_eq!(
            p4.dates,
            vec![("original-date".to_owned(), "1964".to_owned())]
        );
        assert_eq!(p4.remaining_note, None);
    }
}
