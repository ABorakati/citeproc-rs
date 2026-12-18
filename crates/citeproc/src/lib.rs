// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2018 Corporation for Digital Scholarship

// #[macro_use]
// extern crate log;

pub(crate) mod api;
pub mod engine;
pub(crate) mod processor;
pub mod zinc;

#[cfg(test)]
mod test;
#[cfg(test)]
mod punctuation_tests;

#[cfg(test)]
mod french_orthography_tests;

#[cfg(test)]
mod max_offset_tests;

#[cfg(test)]
mod et_al_wrap_tests;

#[cfg(test)]
mod style_archetypes_tests;

#[cfg(test)]
mod disamb_spec_tests;

pub use self::api::*;
pub use self::engine::{
    BibFilterCondition, BibFilterValue, BibSectionFilter, BibliographyParams, BibliographyResult,
    BundledLocaleFetcher, ChainedLocaleFetcher, CiteInput, ClusterInput, ClusterModeInput,
    ClusterProperties, ClusterResult, Engine, EngineError, MapLocaleFetcher, OutputFormatKind,
};
pub use self::processor::{InitOptions, Processor};
pub use self::zinc::{
    wrap_rtf_document, zinc_clear_cache, zinc_format_doc, zinc_format_doc_json, zinc_format_items,
    zinc_format_json, zinc_preview_items, zinc_preview_json, ZincBibMeta, ZincBibStyleFormat,
    ZincCiteCache, ZincDocBibEntryOut, ZincDocBibliographyOut, ZincDocCitationInput,
    ZincDocCitationItemInput, ZincDocSession, ZincDocUpdate, ZincError, ZincFormatDocRequest,
    ZincFormatDocResponse, ZincFormatRequest, ZincFormatResponse, ZincPreviewRequest,
    ZincPreviewResponse, ZINC_RTF_HEADER,
};

pub mod prelude {
    pub use crate::api::*;
    pub use crate::engine::{
        BibSectionFilter, BibliographyParams, BibliographyResult, BundledLocaleFetcher,
        ChainedLocaleFetcher, CiteInput, ClusterInput, ClusterResult, Engine, EngineError,
        MapLocaleFetcher, OutputFormatKind,
    };
    pub use crate::processor::{InitOptions, Processor};
    pub use citeproc_db::PredefinedLocales;
    pub use citeproc_db::{
        CiteDatabase, CiteId, ClusterNumber, IntraNote, LocaleDatabase, LocaleFetchError,
        LocaleFetcher, StyleDatabase,
    };
    pub use citeproc_io::output::{markup::Markup, OutputFormat};
    pub use citeproc_io::{Cite, Reference, SmartString};
    pub use citeproc_proc::db::{ImplementationDetails, IrDatabase};
    pub use csl::Atom;

    pub use citeproc_db::ClusterId;
    pub use citeproc_io::{CiteMode, ClusterMode, Locator, Locators, NumberLike};
}

#[doc(no_inline)]
pub use citeproc_io as io;
#[doc(no_inline)]
pub use csl;

pub fn random_cluster_id() -> citeproc_io::SmartString {
    use std::sync::atomic::{AtomicU64, Ordering};

    const ALPHANUMERIC: &[u8; 62] =
        b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    static COUNTER: AtomicU64 = AtomicU64::new(0x9e37_79b9_7f4a_7c15);

    let prefix = "cluster-";
    let mut string = citeproc_io::SmartString::from(prefix);
    let mut state = COUNTER.fetch_add(1, Ordering::Relaxed);
    for _ in 0..(23 - prefix.len()) {
        // splitmix64 step
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        let idx = (z as usize) % ALPHANUMERIC.len();
        string.push(ALPHANUMERIC[idx] as char);
    }
    string
}
