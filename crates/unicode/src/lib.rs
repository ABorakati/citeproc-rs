// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! Pure-Rust Unicode utilities for `citeproc-rs`:
//! - [`collation`]: Locale-aware UCA collation (ICU4X 2.x) and BCE/CE year sort-key encoding
//! - [`casemap`]: Locale-aware case mapping and `citeproc-js` v2.4.63 CSL text-case transformations
//! - [`roman`]: Strict Roman numeral formatting and parsing
//! - [`romanesque`]: Zero-regex Romanesque script predicates matching `citeproc-js`

pub mod casemap;
pub mod collation;
pub mod roman;
pub mod romanesque;

pub use casemap::{
    is_english_locale, to_lowercase, to_titlecase, to_uppercase, transform_chunks, transform_str,
    CaseChunk, StopWords, TextCaseMode, TextCaseOptions, DEFAULT_STOP_WORDS,
};
pub use collation::{
    encode_sort_year, CollationOptions, CollationSortKey, CollationStrength, LocaleCollator,
};
pub use roman::{parse_roman, to_roman_lower, to_roman_upper};
pub use romanesque::{
    ends_with_romanesque, has_romanesque_char, is_caseless_romanesque_initial,
    is_name_initial_start, is_romanesque_char, is_romanesque_core, starts_with_romanesque,
};
