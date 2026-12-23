// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2018 Corporation for Digital Scholarship

//! This module describes non-CSL inputs to the processor. Specifically, it aims to implement
//! [CSL-JSON](https://citeproc-js.readthedocs.io/en/latest/csl-json/markup.html)
//! ([schema](https://github.com/citation-style-language/schema/blob/master/csl-data.json)).
//!
//! These are constructed at deserialization time, i.e. when a [Reference][]
//! is read from CSL-JSON. Any data types that contain strings from the original JSON are typically
//! done with `&'r str` borrows under the [Reference][]'s lifetime `'r`, so the original JSON string
//! cannot be thrown away, but a large number of string allocations is saved.
//!
//! [Reference]: struct.Reference.html

#[macro_use]
extern crate serde_derive;

#[macro_use]
extern crate log;

mod cite;
mod cluster;
mod csl_json;
mod date;
pub mod extra;
mod names;
pub use names::TrimInPlace;
mod numeric;
pub mod output;
mod reference;
pub mod simd;
pub mod unicode;
pub mod utils;

pub use csl_json::NumberLike;
pub use output::micro_html::{french_orthography, micro_html_to_string};

#[doc(inline)]
pub use self::cite::*;
#[doc(inline)]
pub use self::cluster::*;
#[doc(inline)]
pub use self::date::*;
#[doc(inline)]
pub use self::names::*;
#[doc(inline)]
pub use self::numeric::*;
#[doc(inline)]
pub use self::reference::*;

use self::output::LocalizedQuotes;
use csl::TextCase;

// Export these, because proc is going to need them
// type Sixteen = smallstr::SmallString<[u8; 16]>;
// type TwentyFour = smallstr::SmallString<[u8; 24]>;

pub type SmartString = smartstring::alias::String;
pub(crate) type String = smartstring::alias::String;

/// A borrowed `str` or an owned [`SmartString`]. `std::borrow::Cow` can't own a type other than
/// `str::Owned`.
pub enum SmartCow<'a> {
    Borrowed(&'a str),
    Owned(String),
}

impl SmartCow<'_> {
    pub fn is_borrowed(&self) -> bool {
        matches!(self, SmartCow::Borrowed(_))
    }

    pub fn into_owned(self) -> SmartString {
        match self {
            SmartCow::Borrowed(s) => String::from(s),
            SmartCow::Owned(s) => s,
        }
    }
}

impl std::ops::Deref for SmartCow<'_> {
    type Target = str;

    fn deref(&self) -> &str {
        match self {
            SmartCow::Borrowed(s) => s,
            SmartCow::Owned(s) => s,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct IngestOptions {
    pub replace_hyphens: bool,
    pub text_case: TextCase,
    pub quotes: LocalizedQuotes,
    pub strip_periods: bool,
    pub is_english: bool,
    /// Optional effective BCP-47 locale tag for locale-aware Unicode case conversion.
    pub locale: Option<csl::Atom>,

    /// citeproc-js's `notSerious` argument of `Queue.append`, which names and other pieces
    /// of a name use: a string that starts with `'` is not given a space before it
    /// (citeproc_commonjs.js:5300-5304).
    pub not_serious: bool,
    /// For affixes in a csl style, etc. No HTML parsing, but does parse super/subscript.
    pub is_attribute: bool,
    /// The text is a numeric variable or a `cs:number`. citeproc-js renders those through blobs
    /// that skip the string replace of `Queue.append`, the French-orthography spacing
    /// ([`crate::french_orthography`]).
    pub is_number: bool,
}

impl IngestOptions {
    pub(crate) fn for_affixes() -> Self {
        IngestOptions {
            is_attribute: true,
            ..Default::default()
        }
    }
}

pub mod lazy;
mod text_case;
