// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2026 Zinc Contributors

//! Pure-Rust ports of `citeproc-js` v2.4.63 core parsing and formatting algorithms.
//!
//! This crate has zero external dependencies, performs no filesystem or network I/O,
//! never panics on malformed input, and compiles cleanly for both native targets and
//! `wasm32-unknown-unknown`.
//!
//! # Modules
//!
//! - [`page`]: Page-range and year-range formatting (`expanded`, `minimal`, `minimal-two`,
//!   `chicago`, `chicago-15`, `chicago-16`), ported from `citeproc-js/src/util_page.js`.
//! - [`number`]: Numeric detection (`is-numeric`, `is-multiple`, pluralization), locator label
//!   extraction (`LOCATOR_LABELS_REGEXP` + 45+ abbreviations), and numeric tokenization, ported
//!   from `citeproc-js/src/util_number.js`, `util_static_locator.js`, `load.js`, and `attributes.js`.
//! - [`date`]: Raw date, ISO 8601, EDTF, natural-language, and Japanese imperial era date
//!   parsing, ported from `citeproc-js/src/util_dateparser.js`.
//! - [`particles`]: Name particle and suffix parsing plus the full `CSL.ParticleList` table,
//!   ported from `citeproc-js/src/util_name_particles.js` and `util_names_render.js`.

pub mod date;
pub mod number;
pub mod page;
pub mod particles;

pub use date::{parse_raw_date, ParsedDate, ParsedDatePart};
pub use number::{
    escape_docket_hyphens, is_multiple, is_numeric, is_plural_number, lookup_locator_label,
    page_first, parse_locator_labels, split_number_parts, split_number_parts_for_variable,
    LocatorSegment, NumberPart,
};
pub use page::{format_page_range, format_year_range, PageRangeFormat};
pub use particles::{
    lookup_particle, parse_name_particles, ParsedParticles, ParticleClassification, PARTICLE_LIST,
};
