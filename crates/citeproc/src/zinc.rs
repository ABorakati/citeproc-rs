// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2026 Zinc Contributors

//! Zinc drop-in embedding facade for `zn-cite`, `zn-cite-runtime`, `zn-core-napi`, and `zn-core-wasm`.
//!
//! Mirrors the exact JSON request/response contracts of Zinc's `zn-cite/src/driver.rs` and
//! `core/src/cite/docformat.ts` (`BibliographyStyleFormat`), with HTML, Plain, and standalone
//! RTF output, a thread-safe (`Send + Sync`) bounded LRU cache, and panic-safe JSON entry points.
//!
//! 100% pure Rust, zero filesystem access, and `wasm32-unknown-unknown`-compatible.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::convert::TryFrom;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex, OnceLock};

use citeproc_io::output::markup::Markup;
use citeproc_io::{Cite, Reference};
use citeproc_proc::db::{ImplementationDetails, IrDatabase};
use csl::{AnyVariable, Atom, CslType, Features, GetAttribute, Style, StyleClass};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{Cluster, ClusterPosition, SecondFieldAlign};
use crate::engine::{
    BibliographyParams, ChainedLocaleFetcher, CiteInput, ClusterInput, Engine, EngineError,
    OutputFormatKind,
};

/// Zinc's full standalone RTF document header (Times New Roman, 12pt = 24 half-points).
pub const ZINC_RTF_HEADER: &str =
    "{\\rtf1\\ansi\\deff0{\\fonttbl{\\f0 Times New Roman;}}\\f0\\fs24 ";

const DEFAULT_STYLE_CACHE_CAP: usize = 16;
const DEFAULT_LOCALE_CACHE_CAP: usize = 128;

// ---------------------------------------------------------------------------
// Error Type
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum ZincError {
    InvalidInput(String),
    NoBibliography(String),
    Style(csl::StyleError),
    Engine(EngineError),
    Json(serde_json::Error),
    Internal(String),
}

impl std::fmt::Display for ZincError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ZincError::InvalidInput(s) => write!(f, "invalid input: {}", s),
            ZincError::NoBibliography(s) => write!(f, "{}", s),
            ZincError::Style(e) => write!(f, "CSL style parse error: {}", e),
            ZincError::Engine(e) => write!(f, "citation engine error: {}", e),
            ZincError::Json(e) => write!(f, "JSON serialization error: {}", e),
            ZincError::Internal(s) => write!(f, "internal citation engine error: {}", s),
        }
    }
}

impl std::error::Error for ZincError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ZincError::Style(e) => Some(e),
            ZincError::Engine(e) => Some(e),
            ZincError::Json(e) => Some(e),
            ZincError::InvalidInput(_)
            | ZincError::NoBibliography(_)
            | ZincError::Internal(_) => None,
        }
    }
}

impl From<csl::StyleError> for ZincError {
    fn from(e: csl::StyleError) -> Self {
        ZincError::Style(e)
    }
}

impl From<EngineError> for ZincError {
    fn from(e: EngineError) -> Self {
        ZincError::Engine(e)
    }
}

impl From<serde_json::Error> for ZincError {
    fn from(e: serde_json::Error) -> Self {
        ZincError::Json(e)
    }
}

impl ZincError {
    /// Suggested HTTP-like status code matching Zinc's `CoreError` conventions
    /// (422 for styles without a `<bibliography>`, 400 for invalid input, 500 for internal).
    pub fn status_code(&self) -> u16 {
        match self {
            ZincError::NoBibliography(_) => 422,
            ZincError::InvalidInput(_)
            | ZincError::Style(_)
            | ZincError::Engine(_)
            | ZincError::Json(_) => 400,
            ZincError::Internal(_) => 500,
        }
    }
}

// ---------------------------------------------------------------------------
// Thread-Safe Bounded LRU Cache (`Send + Sync`, wasm32-compatible)
// ---------------------------------------------------------------------------

struct LruEntry<T> {
    hash: u64,
    key: String,
    value: Arc<T>,
}

struct BoundedLru<T> {
    cap: usize,
    entries: Vec<LruEntry<T>>,
}

impl<T> BoundedLru<T> {
    fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            entries: Vec::with_capacity(cap.max(1)),
        }
    }

    fn get(&mut self, hash: u64, key: &str) -> Option<Arc<T>> {
        let pos = self
            .entries
            .iter()
            .position(|e| e.hash == hash && e.key == key)?;
        let entry = self.entries.remove(pos);
        let arc = Arc::clone(&entry.value);
        self.entries.push(entry);
        Some(arc)
    }

    fn insert(&mut self, hash: u64, key: String, value: Arc<T>) {
        if let Some(pos) = self
            .entries
            .iter()
            .position(|e| e.hash == hash && e.key == key)
        {
            self.entries.remove(pos);
        } else if self.entries.len() >= self.cap {
            self.entries.remove(0);
        }
        self.entries.push(LruEntry { hash, key, value });
    }

    fn clear(&mut self) {
        self.entries.clear();
    }

    fn len(&self) -> usize {
        self.entries.len()
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

struct CacheInner {
    styles: BoundedLru<Style>,
    locales: BoundedLru<String>,
}

/// Thread-safe (`Send + Sync`) bounded LRU cache for parsed CSL styles and validated locale XMLs.
///
/// Works identically on native multi-threaded targets and single-threaded `wasm32-unknown-unknown`.
pub struct ZincCiteCache {
    inner: Mutex<CacheInner>,
}

impl Default for ZincCiteCache {
    fn default() -> Self {
        Self::new()
    }
}

impl ZincCiteCache {
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_STYLE_CACHE_CAP, DEFAULT_LOCALE_CACHE_CAP)
    }

    pub fn with_capacity(style_cap: usize, locale_cap: usize) -> Self {
        Self {
            inner: Mutex::new(CacheInner {
                styles: BoundedLru::new(style_cap),
                locales: BoundedLru::new(locale_cap),
            }),
        }
    }

    /// Clears all cached parsed styles and locales.
    pub fn clear(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.styles.clear();
        guard.locales.clear();
    }

    /// Returns `(cached_styles_count, cached_locales_count)`.
    pub fn stats(&self) -> (usize, usize) {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        (guard.styles.len(), guard.locales.len())
    }

    /// Retrieves a cached parsed `Arc<Style>` or parses and caches `xml`.
    pub fn get_or_parse_style(&self, xml: &str) -> Result<Arc<Style>, ZincError> {
        run_panic_safe(|| self.get_or_parse_style_inner(xml))
    }

    fn get_or_parse_style_inner(&self, xml: &str) -> Result<Arc<Style>, ZincError> {
        let hash = fnv1a_64(xml.as_bytes());
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(hit) = guard.styles.get(hash, xml) {
                return Ok(hit);
            }
        }

        let parsed = Style::parse_with_opts(
            xml,
            csl::ParseOptions {
                allow_no_info: true,
                ..Default::default()
            },
        )
        .map_err(|e| ZincError::InvalidInput(format!("failed to parse CSL style XML: {}", e)))?;
        let arc = Arc::new(parsed);

        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.styles.insert(hash, xml.to_owned(), Arc::clone(&arc));
        }
        Ok(arc)
    }

    /// Validates and caches a custom locale XML string. Returns `None` if the XML
    /// is empty or cannot yet be parsed (allowing fallback to bundled locales).
    pub fn validate_locale_xml(&self, xml: &str) -> Option<Arc<String>> {
        if xml.trim().is_empty() {
            return None;
        }
        let hash = fnv1a_64(xml.as_bytes());
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(hit) = guard.locales.get(hash, xml) {
                return Some(hit);
            }
        }
        if citeproc_db::parse_locale_cached(xml).is_err() {
            return None;
        }
        let arc = Arc::new(xml.to_owned());
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.locales.insert(hash, xml.to_owned(), Arc::clone(&arc));
        }
        Some(arc)
    }

    fn build_fetcher(
        &self,
        locales: &HashMap<String, String>,
    ) -> Arc<dyn citeproc_db::LocaleFetcher> {
        let mut valid_map: HashMap<String, Arc<String>> = HashMap::with_capacity(locales.len());
        // Sort keys for deterministic cache insertion order.
        let mut keys: Vec<&String> = locales.keys().collect();
        keys.sort();
        for k in keys {
            let xml = &locales[k];
            if let Some(validated) = self.validate_locale_xml(xml) {
                valid_map.insert(k.clone(), validated);
            }
        }
        Arc::new(ChainedLocaleFetcher::with_custom_arc_map(valid_map))
    }

    /// Formats a list of items as a bibliography or citation in the requested formats
    /// (`"html"`, `"text"`/`"plain"`, `"rtf"`).
    ///
    /// Panic-safe: an unexpected panic inside the engine is returned as [`ZincError::Internal`]
    /// (on targets with unwinding; wasm32 aborts instead).
    pub fn format_items(&self, req: ZincFormatRequest) -> Result<ZincFormatResponse, ZincError> {
        run_panic_safe(|| self.format_items_inner(req))
    }

    fn format_items_inner(&self, req: ZincFormatRequest) -> Result<ZincFormatResponse, ZincError> {
        let style = self.get_or_parse_style(&req.style_xml)?;
        let fetcher = self.build_fetcher(&req.locales);
        let lang = non_empty_lang(&req.lang);

        // Validate requested format strings up front.
        let mut requested_formats = Vec::with_capacity(req.formats.len());
        for fmt in &req.formats {
            requested_formats.push(parse_zinc_format(fmt)?);
        }

        // Duplicate ids collapse to the first occurrence (as in `preview_items`): the engine
        // keys references by id, so later duplicates would otherwise silently replace it.
        let mut seen_ids: HashSet<String> = HashSet::with_capacity(req.items.len());
        let refs: Vec<Reference> = req
            .items
            .iter()
            .zip(resolve_item_ids(&req.items))
            .filter(|(_, id)| seen_ids.insert(id.clone()))
            .map(|(v, id)| csl_json_value_to_reference_with_id(v, &id))
            .collect();

        let mut resp = ZincFormatResponse::default();

        match req.mode.as_str() {
            "bibliography" => {
                if style.bibliography.is_none() {
                    return Err(ZincError::NoBibliography(
                        "this style does not define a bibliography".into(),
                    ));
                }

                if refs.is_empty() {
                    for fmt in requested_formats {
                        match fmt {
                            ZincOutputFmt::Html => {
                                resp.html = Some("<div class=\"csl-bib-body\">\n</div>".into())
                            }
                            ZincOutputFmt::Text => resp.text = Some(String::new()),
                            ZincOutputFmt::Rtf => resp.rtf = Some(format!("{}}}", ZINC_RTF_HEADER)),
                        }
                    }
                    return Ok(resp);
                }

                let mut engine = Engine::from_parsed_style(style, lang, false, Some(fetcher))?;
                engine.update_items(refs);

                for fmt in requested_formats {
                    match fmt {
                        ZincOutputFmt::Html => {
                            engine.set_output_format(OutputFormatKind::Html);
                            let raw_entries = engine.processor().get_bibliography();
                            resp.html = Some(render_bib_body_html(&raw_entries));
                        }
                        ZincOutputFmt::Text => {
                            engine.set_output_format(OutputFormatKind::Plain);
                            let raw_entries = engine.processor().get_bibliography();
                            resp.text = Some(render_bib_body_plain(&raw_entries));
                        }
                        ZincOutputFmt::Rtf => {
                            engine.set_output_format(OutputFormatKind::Rtf);
                            let raw_entries = engine.processor().get_bibliography();
                            resp.rtf = Some(render_bib_body_rtf(&raw_entries));
                        }
                    }
                }
            }
            "citation" => {
                if refs.is_empty() {
                    for fmt in requested_formats {
                        match fmt {
                            ZincOutputFmt::Html => resp.html = Some(String::new()),
                            ZincOutputFmt::Text => resp.text = Some(String::new()),
                            ZincOutputFmt::Rtf => resp.rtf = Some(String::new()),
                        }
                    }
                    return Ok(resp);
                }

                let cite_items: Vec<CiteInput> = refs
                    .iter()
                    .map(|r| CiteInput::new(r.id.as_ref()))
                    .collect();
                let mut engine = Engine::from_parsed_style(style, lang, false, Some(fetcher))?;
                engine.update_items(refs);

                for fmt in requested_formats {
                    match fmt {
                        ZincOutputFmt::Html => {
                            engine.set_output_format(OutputFormatKind::Html);
                            resp.html = Some(engine.make_citation_cluster(cite_items.clone())?);
                        }
                        ZincOutputFmt::Text => {
                            engine.set_output_format(OutputFormatKind::Plain);
                            resp.text = Some(engine.make_citation_cluster(cite_items.clone())?);
                        }
                        ZincOutputFmt::Rtf => {
                            engine.set_output_format(OutputFormatKind::Rtf);
                            resp.rtf = Some(engine.make_citation_cluster(cite_items.clone())?);
                        }
                    }
                }
            }
            other => {
                return Err(ZincError::InvalidInput(format!(
                    "unsupported mode: {}",
                    other
                )));
            }
        }

        Ok(resp)
    }

    /// Generates an HTML style preview (sequential citations + bibliography) for `req.items`.
    ///
    /// Panic-safe like [`ZincCiteCache::format_items`].
    pub fn preview_items(&self, req: ZincPreviewRequest) -> Result<ZincPreviewResponse, ZincError> {
        run_panic_safe(|| self.preview_items_inner(req))
    }

    fn preview_items_inner(
        &self,
        req: ZincPreviewRequest,
    ) -> Result<ZincPreviewResponse, ZincError> {
        let style = self.get_or_parse_style(&req.style_xml)?;
        let is_note = style.class == StyleClass::Note;

        if req.items.is_empty() {
            return Ok(ZincPreviewResponse {
                note: is_note,
                citations: Vec::new(),
                bibliography: String::new(),
            });
        }

        let fetcher = self.build_fetcher(&req.locales);
        let lang = non_empty_lang(&req.lang);

        let mut seen_ids: HashSet<String> = HashSet::with_capacity(req.items.len());
        let mut unique_refs: Vec<Reference> = Vec::with_capacity(req.items.len());
        let mut seq_ids: Vec<String> = Vec::with_capacity(req.items.len());
        for (v, key) in req.items.iter().zip(resolve_item_ids(&req.items)) {
            seq_ids.push(key.clone());
            if seen_ids.insert(key.clone()) {
                unique_refs.push(csl_json_value_to_reference_with_id(v, &key));
            }
        }

        let mut engine = Engine::from_parsed_style(style, lang, false, Some(fetcher))?;
        engine.set_output_format(OutputFormatKind::Html);
        engine.update_items(unique_refs);

        let clusters: Vec<ClusterInput> = seq_ids
            .iter()
            .enumerate()
            .map(|(i, id)| {
                let note_index = if is_note { (i + 1) as u32 } else { 0 };
                ClusterInput::new(
                    Some(format!("preview_{}", i)),
                    vec![CiteInput::new(id.as_str())],
                    note_index,
                )
            })
            .collect();

        let rendered = engine.rebuild_processor_state(clusters, None)?;
        let citations: Vec<String> = rendered.into_iter().map(|(_, _, html)| html).collect();

        let bibliography = if engine.processor().get_style().bibliography.is_some() {
            let raw_entries = engine.processor().get_bibliography();
            if raw_entries.is_empty() {
                String::new()
            } else {
                render_bib_body_html(&raw_entries)
            }
        } else {
            String::new()
        };

        Ok(ZincPreviewResponse {
            note: is_note,
            citations,
            bibliography,
        })
    }

    /// Formats an entire Word/LibreOffice document's citations in document order and its
    /// bibliography (including `ZincBibMeta` with Word/LibreOffice twip formatting parameters).
    ///
    /// Panic-safe like [`ZincCiteCache::format_items`].
    pub fn format_doc(&self, req: ZincFormatDocRequest) -> Result<ZincFormatDocResponse, ZincError> {
        run_panic_safe(|| self.format_doc_inner(req))
    }

    fn format_doc_inner(
        &self,
        req: ZincFormatDocRequest,
    ) -> Result<ZincFormatDocResponse, ZincError> {
        let opened = self.open_doc_engines(&req)?;
        Ok(opened.response)
    }

    fn open_doc_engines(&self, req: &ZincFormatDocRequest) -> Result<OpenedDoc, ZincError> {
        let style = self.get_or_parse_style(&req.style_xml)?;
        let is_note = style.class == StyleClass::Note;

        // Reject duplicate citationIDs (matching `zn-cite/src/driver.rs`).
        validate_unique_citation_ids(req.citations.iter().map(|c| c.citation_id.as_str()))?;

        let fetcher = self.build_fetcher(&req.locales);
        let lang = non_empty_lang(&req.lang);

        // Convert all supplied items once, keyed by their exact CSL id from the map.
        let (refs_vec, known_ids) = convert_doc_items(&req.items);
        let prepared = prepare_doc_clusters(&req.citations, &known_ids, is_note);

        // Deduplicated uncited items present in req.items and not already cited.
        let uncited_filtered = filter_doc_uncited(
            &req.uncited,
            &prepared.cited_ids,
            &known_ids,
            req.want_bibliography && style.bibliography.is_some(),
        );

        let need_unsorted =
            style.citation.sort.is_some() && !prepared.unsorted_cluster_ids.is_empty();
        let unsorted_clusters = if need_unsorted {
            Some(prepared.clusters.clone())
        } else {
            None
        };
        let unsorted_refs = if need_unsorted {
            Some(refs_vec.clone())
        } else {
            None
        };

        let mut engine = Engine::from_parsed_style(
            Arc::clone(&style),
            lang,
            false,
            Some(Arc::clone(&fetcher)),
        )?;
        engine.set_output_format(OutputFormatKind::Html);
        engine.update_items(refs_vec);

        let rebuilt = engine.rebuild_processor_state_with_bib(
            prepared.clusters,
            Some(&uncited_filtered),
            req.want_bibliography,
        )?;
        let mut citations_out: BTreeMap<String, String> = BTreeMap::new();
        for (cid, _, html) in rebuilt {
            citations_out.insert(cid, html);
        }

        // Handle per-citation `unsorted: true` when the style defines `<citation><sort>`.
        let unsorted_engine =
            if let (Some(u_clusters), Some(u_refs)) = (unsorted_clusters, unsorted_refs) {
                let mut u_engine = Engine::from_parsed_style(
                    make_unsorted_style(&style),
                    lang,
                    false,
                    Some(Arc::clone(&fetcher)),
                )?;
                u_engine.set_output_format(OutputFormatKind::Html);
                u_engine.update_items(u_refs);
                let u_rebuilt = u_engine.rebuild_processor_state_with_bib(
                    u_clusters,
                    Some(&uncited_filtered),
                    false,
                )?;
                for (cid, _, html) in u_rebuilt {
                    if prepared.unsorted_cluster_ids.contains(&cid) {
                        citations_out.insert(cid, html);
                    }
                }
                Some(u_engine)
            } else {
                None
            };

        let bibliography = if req.want_bibliography {
            build_doc_bibliography(&mut engine)
        } else {
            None
        };

        Ok(OpenedDoc {
            style,
            is_note,
            lang: lang.map(str::to_owned),
            fetcher,
            engine,
            unsorted_engine,
            known_ids,
            active_clusters: prepared.active_clusters,
            unsorted_cluster_ids: prepared.unsorted_cluster_ids,
            applied_uncited: uncited_filtered,
            response: ZincFormatDocResponse {
                citations: citations_out,
                bibliography,
            },
        })
    }

    /// Generates a self-contained [`ZincEnginePreviewSnapshot`] (both HTML and plain text
    /// citations & bibliography, plus bibliography layout metadata and timing) for side-by-side
    /// multi-engine comparison in Zinc's Settings → Cite UI.
    ///
    /// Never panics: errors and unexpected panics are captured in `snapshot.error`.
    pub fn preview_sample(
        &self,
        style_xml: &str,
        locale: Option<&str>,
        items: &[Value],
        clusters: &[ZincDocCitationInput],
    ) -> ZincEnginePreviewSnapshot {
        #[cfg(not(target_arch = "wasm32"))]
        let t0 = std::time::Instant::now();

        let outcome = catch_unwind(AssertUnwindSafe(|| {
            self.preview_sample_inner(style_xml, locale, items, clusters)
        }))
        .map_err(|payload| panic_message(&*payload));

        #[cfg(not(target_arch = "wasm32"))]
        let elapsed_ms = (t0.elapsed().as_secs_f64() * 100_000.0).round() / 100.0;
        #[cfg(target_arch = "wasm32")]
        let elapsed_ms = 0.0;

        match outcome {
            Ok(Ok(mut snap)) => {
                snap.ms = elapsed_ms;
                snap
            }
            Ok(Err(err)) => ZincEnginePreviewSnapshot {
                engine: "citeproc-rs".to_owned(),
                ms: elapsed_ms,
                error: Some(err.to_string()),
                ..Default::default()
            },
            Err(msg) => ZincEnginePreviewSnapshot {
                engine: "citeproc-rs".to_owned(),
                ms: elapsed_ms,
                error: Some(format!("panic: {}", msg)),
                ..Default::default()
            },
        }
    }

    fn preview_sample_inner(
        &self,
        style_xml: &str,
        locale: Option<&str>,
        items: &[Value],
        clusters: &[ZincDocCitationInput],
    ) -> Result<ZincEnginePreviewSnapshot, ZincError> {
        let style = self.get_or_parse_style(style_xml)?;
        let is_note = style.class == StyleClass::Note;
        let lang = locale.and_then(non_empty_lang);
        let fetcher: Arc<dyn citeproc_db::LocaleFetcher> =
            Arc::new(ChainedLocaleFetcher::with_custom_map(HashMap::new()));

        if items.is_empty() {
            return Ok(ZincEnginePreviewSnapshot {
                engine: "citeproc-rs".to_owned(),
                note: is_note,
                ..Default::default()
            });
        }

        let mut seen_ids: HashSet<String> = HashSet::with_capacity(items.len());
        let mut unique_refs: Vec<Reference> = Vec::with_capacity(items.len());
        let mut seq_ids: Vec<String> = Vec::with_capacity(items.len());
        for (v, key) in items.iter().zip(resolve_item_ids(items)) {
            seq_ids.push(key.clone());
            if seen_ids.insert(key.clone()) {
                unique_refs.push(csl_json_value_to_reference_with_id(v, &key));
            }
        }

        let cluster_inputs: Vec<ClusterInput> = if clusters.is_empty() {
            seq_ids
                .iter()
                .enumerate()
                .map(|(i, id)| {
                    let note_index = if is_note { (i + 1) as u32 } else { 0 };
                    ClusterInput::new(
                        Some(format!("sample_{}", i)),
                        vec![CiteInput::new(id.as_str())],
                        note_index,
                    )
                })
                .collect()
        } else {
            let mut out = Vec::with_capacity(clusters.len());
            let mut seen_cids: HashSet<String> = HashSet::with_capacity(clusters.len());
            let mut last_note: u32 = 0;
            for (idx, c) in clusters.iter().enumerate() {
                let mut c_items = Vec::with_capacity(c.items.len());
                for ci in &c.items {
                    if !seen_ids.contains(&ci.id) {
                        continue;
                    }
                    c_items.push(CiteInput {
                        id: ci.id.clone(),
                        locator: ci.locator.clone(),
                        label: ci.label.clone(),
                        prefix: ci.prefix.clone(),
                        suffix: ci.suffix.clone(),
                        suppress_author: ci.suppress_author && !ci.author_only,
                        author_only: ci.author_only,
                    });
                }
                if c_items.is_empty() {
                    continue;
                }
                let note_index = if is_note {
                    let n = if c.note_index > 0 {
                        c.note_index
                    } else {
                        last_note + 1
                    };
                    last_note = last_note.max(n);
                    n
                } else {
                    0
                };
                let base_cid = if c.citation_id.trim().is_empty() {
                    format!("sample_{}", idx)
                } else {
                    c.citation_id.trim().to_owned()
                };
                let cid = if seen_cids.insert(base_cid.clone()) {
                    base_cid
                } else {
                    let mut suffix = 1usize;
                    loop {
                        let candidate = format!("{}_{}", base_cid, suffix);
                        if seen_cids.insert(candidate.clone()) {
                            break candidate;
                        }
                        suffix += 1;
                    }
                };
                let mut cluster = ClusterInput::new(Some(cid), c_items, note_index);
                cluster.properties.unsorted = c.unsorted;
                out.push(cluster);
            }
            out
        };

        let mut engine = match Engine::from_parsed_style(
            Arc::clone(&style),
            lang,
            false,
            Some(Arc::clone(&fetcher)),
        ) {
            Ok(e) => e,
            Err(EngineError::InvalidLocale(_)) => {
                Engine::from_parsed_style(Arc::clone(&style), None, false, Some(fetcher))?
            }
            Err(e) => return Err(ZincError::Engine(e)),
        };
        engine.update_items(unique_refs);

        // 1. HTML pass
        engine.set_output_format(OutputFormatKind::Html);
        let rendered_html = engine.rebuild_processor_state(cluster_inputs.clone(), None)?;
        let citations_html: Vec<String> = rendered_html.into_iter().map(|(_, _, html)| html).collect();

        let (bibliography_html, bibliography_entries_html, bibliography_meta) =
            if style.bibliography.is_some() {
                let raw_entries = engine.processor().get_bibliography();
                let bib_body = if raw_entries.is_empty() {
                    String::new()
                } else {
                    render_bib_body_html(&raw_entries)
                };
                match engine.make_bibliography(None) {
                    Some(bib) if !bib.entries.is_empty() => {
                        let entries = bib.entries.iter().map(|e| e.trim().to_owned()).collect();
                        let meta = Some(ZincBibMeta::from_params(&bib.params));
                        (bib_body, entries, meta)
                    }
                    _ => (bib_body, Vec::new(), None),
                }
            } else {
                (String::new(), Vec::new(), None)
            };

        // 2. Plain text pass
        engine.set_output_format(OutputFormatKind::Plain);
        let rendered_plain = engine.rebuild_processor_state(cluster_inputs, None)?;
        let citations_plain: Vec<String> = rendered_plain
            .into_iter()
            .map(|(_, _, plain)| plain)
            .collect();

        let (bibliography_plain, bibliography_entries_plain) = if style.bibliography.is_some() {
            let raw_entries = engine.processor().get_bibliography();
            if raw_entries.is_empty() {
                (String::new(), Vec::new())
            } else {
                let entries: Vec<String> = raw_entries
                    .iter()
                    .map(|e| e.value.trim().to_owned())
                    .collect();
                let joined = entries.join("\n");
                (joined, entries)
            }
        } else {
            (String::new(), Vec::new())
        };

        Ok(ZincEnginePreviewSnapshot {
            engine: "citeproc-rs".to_owned(),
            note: is_note,
            citations_html,
            citations_plain,
            bibliography_html,
            bibliography_entries_html,
            bibliography_plain,
            bibliography_entries_plain,
            bibliography_meta,
            ms: 0.0,
            error: None,
        })
    }
}

fn global_cache() -> &'static ZincCiteCache {
    static GLOBAL_CACHE: OnceLock<ZincCiteCache> = OnceLock::new();
    GLOBAL_CACHE.get_or_init(ZincCiteCache::new)
}

/// Clears the global [`ZincCiteCache`].
pub fn zinc_clear_cache() {
    global_cache().clear();
}

// ---------------------------------------------------------------------------
// Zinc Request / Response JSON Contracts
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZincFormatRequest {
    pub style_xml: String,
    #[serde(default)]
    pub locales: HashMap<String, String>,
    #[serde(default)]
    pub lang: String,
    #[serde(default)]
    pub items: Vec<Value>,
    pub mode: String,
    #[serde(default)]
    pub formats: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZincFormatResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rtf: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZincPreviewRequest {
    pub style_xml: String,
    #[serde(default)]
    pub locales: HashMap<String, String>,
    #[serde(default)]
    pub lang: String,
    #[serde(default)]
    pub items: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZincPreviewResponse {
    pub note: bool,
    pub citations: Vec<String>,
    pub bibliography: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ZincDocCitationItemInput {
    pub id: String,
    #[serde(default)]
    pub locator: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub prefix: Option<String>,
    #[serde(default)]
    pub suffix: Option<String>,
    #[serde(default, rename = "suppress-author")]
    pub suppress_author: bool,
    #[serde(default, rename = "author-only")]
    pub author_only: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZincDocCitationInput {
    #[serde(rename = "citationID")]
    pub citation_id: String,
    #[serde(default)]
    pub note_index: u32,
    #[serde(default)]
    pub unsorted: bool,
    #[serde(default)]
    pub items: Vec<ZincDocCitationItemInput>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZincFormatDocRequest {
    pub style_xml: String,
    #[serde(default)]
    pub locales: HashMap<String, String>,
    #[serde(default)]
    pub lang: String,
    #[serde(default)]
    pub citations: Vec<ZincDocCitationInput>,
    #[serde(default)]
    pub items: HashMap<String, Value>,
    #[serde(default)]
    pub uncited: Vec<String>,
    #[serde(default = "default_true")]
    pub want_bibliography: bool,
}

fn default_true() -> bool {
    true
}

/// Word / LibreOffice paragraph format for the `"Bibliography"` style, in twips (1/20 pt).
///
/// Exact port of `bibliographyStyleFormat` in Zinc's `core/src/cite/docformat.ts`
/// (originating from Zotero's `getBibliographyFormatParameters`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZincBibStyleFormat {
    pub first_line_indent: i32,
    pub indent: i32,
    pub line_spacing: i32,
    pub entry_spacing: i32,
    pub tab_stops: Vec<i32>,
}

impl ZincBibStyleFormat {
    /// Computes Word/LibreOffice paragraph formatting in twips from [`BibliographyParams`].
    pub fn from_params(params: &BibliographyParams) -> Self {
        let line_spacing_i32 = i32::try_from(params.line_spacing).unwrap_or(i32::MAX);
        let entry_spacing_i32 = i32::try_from(params.entry_spacing).unwrap_or(i32::MAX);
        let mut f = Self {
            first_line_indent: 0,
            indent: 0,
            line_spacing: 240i32.saturating_mul(line_spacing_i32),
            entry_spacing: 240i32.saturating_mul(entry_spacing_i32),
            tab_stops: Vec::new(),
        };
        if params.hanging_indent {
            f.indent = 720; // 720 twips = 0.5 in
            f.first_line_indent = -720;
        } else if let Some(sfa) = params.second_field_align {
            let max_offset_i32 = i32::try_from(params.max_offset).unwrap_or(i32::MAX);
            let align_at = 24i32.saturating_add(max_offset_i32.saturating_mul(120));
            f.first_line_indent = align_at.saturating_neg();
            match sfa {
                SecondFieldAlign::Margin => {
                    f.tab_stops = vec![0];
                }
                SecondFieldAlign::Flush => {
                    f.indent = align_at;
                    f.tab_stops = vec![align_at];
                }
            }
        }
        f
    }
}

/// Bibliography formatting metadata emitted in [`ZincDocBibliographyOut`].
///
/// Includes all `citeproc-js` / `zn-cite` `DocBibParamsOut` fields (`hangingindent`,
/// `second-field-align`, `linespacing`, `entryspacing`, `maxoffset`) plus precomputed
/// Word/LibreOffice `styleFormat` fields (`firstLineIndent`, `indent`, `lineSpacing`,
/// `entrySpacing`, `tabStops`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZincBibMeta {
    pub hangingindent: bool,
    #[serde(rename = "second-field-align")]
    pub second_field_align: Value,
    pub linespacing: u32,
    pub entryspacing: u32,
    pub maxoffset: usize,
    #[serde(rename = "styleFormat")]
    pub style_format: ZincBibStyleFormat,
}

impl ZincBibMeta {
    pub fn from_params(params: &BibliographyParams) -> Self {
        let sfa_val = match params.second_field_align {
            Some(SecondFieldAlign::Flush) => Value::String("flush".to_owned()),
            Some(SecondFieldAlign::Margin) => Value::String("margin".to_owned()),
            None => Value::Bool(false),
        };
        Self {
            hangingindent: params.hanging_indent,
            second_field_align: sfa_val,
            linespacing: params.line_spacing,
            entryspacing: params.entry_spacing,
            maxoffset: params.max_offset,
            style_format: ZincBibStyleFormat::from_params(params),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZincDocBibEntryOut {
    pub ids: Vec<String>,
    /// The entry's HTML without its outer whitespace.
    pub html: String,
    /// The spaces the entry ends with, as `citeproc-js`'s text output ends it. A style's final
    /// space (the "transplantation" style ends an entry with `"1321. "`) is dropped by `html`'s
    /// trim, so it is kept here.
    pub trailing: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZincDocBibliographyOut {
    pub entries: Vec<ZincDocBibEntryOut>,
    pub params: ZincBibMeta,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZincFormatDocResponse {
    pub citations: BTreeMap<String, String>,
    pub bibliography: Option<ZincDocBibliographyOut>,
}

/// Snapshot of a single citation engine's formatted preview output for one style and dataset.
///
/// Designed for side-by-side multi-engine comparison in Zinc's Settings → Cite UI
/// (`citeproc-js` vs `hayagriva` vs `citeproc-rs`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZincEnginePreviewSnapshot {
    /// Engine identifier (e.g., `"citeproc-rs"`, `"citeproc-js"`, `"hayagriva"`).
    pub engine: String,
    /// Whether the style is a note style (`class="note"`).
    pub note: bool,
    /// Sequential citation cluster outputs in HTML format.
    pub citations_html: Vec<String>,
    /// Sequential citation cluster outputs in plain text format.
    pub citations_plain: Vec<String>,
    /// Full HTML bibliography wrapped in `<div class="csl-bib-body">` (empty if style has no bibliography).
    pub bibliography_html: String,
    /// Individual bibliography entries in HTML (`<div class="csl-entry">...</div>`).
    pub bibliography_entries_html: Vec<String>,
    /// Plain-text bibliography (newline-separated entries).
    pub bibliography_plain: String,
    /// Individual bibliography entries in plain text.
    pub bibliography_entries_plain: Vec<String>,
    /// Bibliography layout metadata (`hangingindent`, `second-field-align`, Word/LO twip `styleFormat`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bibliography_meta: Option<ZincBibMeta>,
    /// Wall-clock elapsed time in milliseconds (`0.0` on `wasm32-unknown-unknown`).
    pub ms: f64,
    /// Captured error or panic message if formatting failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Side-by-side multi-engine preview sample for a single CSL style.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZincStylePreviewSample {
    /// Style slug/id (e.g., `"apa"`, `"ieee"`, `"oscola"`).
    pub style_id: String,
    /// Human-readable style title.
    pub style_title: String,
    /// Effective locale tag used for rendering (e.g., `"en-US"`).
    pub locale: String,
    /// Whether the style is a note style (`class="note"`).
    pub note: bool,
    /// Per-engine rendered snapshots keyed by engine name (`"citeproc-js"`, `"hayagriva"`, `"citeproc-rs"`).
    pub engines: BTreeMap<String, ZincEnginePreviewSnapshot>,
}

impl ZincStylePreviewSample {
    /// Creates an empty multi-engine sample container for a style.
    pub fn new(
        style_id: impl Into<String>,
        style_title: impl Into<String>,
        locale: impl Into<String>,
        note: bool,
    ) -> Self {
        Self {
            style_id: style_id.into(),
            style_title: style_title.into(),
            locale: locale.into(),
            note,
            engines: BTreeMap::new(),
        }
    }

    /// Inserts an engine snapshot keyed by its `engine` identifier.
    pub fn insert_snapshot(&mut self, snapshot: ZincEnginePreviewSnapshot) {
        self.engines.insert(snapshot.engine.clone(), snapshot);
    }
}

// ---------------------------------------------------------------------------
// Persistent Document Session (Incremental Word-Processor Formatting)
// ---------------------------------------------------------------------------

/// What an edit changed.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ZincDocUpdate {
    /// citationID -> formatted HTML, in exactly the form `ZincFormatDocResponse.citations` uses,
    /// for the citations whose text changed (the inserted/replaced one always included).
    pub citations: HashMap<String, String>,
    /// The whole bibliography when `want_bibliography` was true (same form as
    /// `ZincFormatDocResponse.bibliography`), else None.
    pub bibliography: Option<ZincDocBibliographyOut>,
}

/// A document kept open between edits: one engine, fed one change at a time.
pub struct ZincDocSession {
    /// `None` after a panic poisoned the session; all subsequent calls fail cleanly so
    /// the caller can discard and rebuild the session from scratch.
    inner: Option<SessionInner>,
}

#[allow(dead_code)]
fn _assert_send() {
    fn f<T: Send>() {}
    f::<ZincDocSession>();
}

impl ZincDocSession {
    /// Open a document: same input and same output as `zinc_format_doc(req)`, plus the session.
    pub fn open(
        req: ZincFormatDocRequest,
    ) -> Result<(ZincDocSession, ZincFormatDocResponse), ZincError> {
        run_panic_safe(|| Self::open_inner(req))
    }

    /// Insert a new citation or replace an existing one (matched by citationID), then put the
    /// document's citations in `order`: every citationID in document order with its note index
    /// (0 for in-text styles), the changed one included. `items`: item data (CSL-JSON, keyed by
    /// id as in ZincFormatDocRequest.items) that is new or changed; insert/replace those references.
    pub fn update_citation(
        &mut self,
        citation: ZincDocCitationInput,
        order: &[(String, u32)],
        items: HashMap<String, Value>,
        want_bibliography: bool,
    ) -> Result<ZincDocUpdate, ZincError> {
        self.with_inner(|inner| inner.update_citation(citation, order, items, want_bibliography))
    }

    /// Remove citations by citationID; `order` is the remaining citations as above.
    pub fn remove_citations(
        &mut self,
        ids: &[String],
        order: &[(String, u32)],
        want_bibliography: bool,
    ) -> Result<ZincDocUpdate, ZincError> {
        self.with_inner(|inner| inner.remove_citations(ids, order, want_bibliography))
    }

    /// Item data changed (or new items): replace those references; every citation whose text
    /// changed is reported.
    pub fn update_items(
        &mut self,
        items: HashMap<String, Value>,
        want_bibliography: bool,
    ) -> Result<ZincDocUpdate, ZincError> {
        self.with_inner(|inner| inner.update_items(items, want_bibliography))
    }

    /// Replace the list of item ids shown in the bibliography without being cited.
    pub fn set_uncited(
        &mut self,
        uncited: Vec<String>,
        want_bibliography: bool,
    ) -> Result<ZincDocUpdate, ZincError> {
        self.with_inner(|inner| inner.set_uncited(uncited, want_bibliography))
    }

    /// The current bibliography (same form as in ZincFormatDocResponse).
    pub fn bibliography(&mut self) -> Option<ZincDocBibliographyOut> {
        let mut inner = self.inner.take()?;
        match catch_unwind(AssertUnwindSafe(|| inner.bibliography())) {
            Ok(bib) => {
                self.inner = Some(inner);
                bib
            }
            Err(_) => {
                // Leave poisoned (`self.inner = None`) so later calls fail cleanly.
                None
            }
        }
    }

    fn open_inner(
        req: ZincFormatDocRequest,
    ) -> Result<(ZincDocSession, ZincFormatDocResponse), ZincError> {
        let opened = global_cache().open_doc_engines(&req)?;
        let order: Vec<(String, u32)> = req
            .citations
            .iter()
            .map(|c| (c.citation_id.clone(), c.note_index))
            .collect();
        let citations: HashMap<String, ZincDocCitationInput> = req
            .citations
            .into_iter()
            .map(|c| (c.citation_id.clone(), c))
            .collect();
        let last_rendered: HashMap<String, String> = opened
            .response
            .citations
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let inner = SessionInner {
            style: opened.style,
            is_note: opened.is_note,
            lang: opened.lang,
            fetcher: opened.fetcher,
            engine: opened.engine,
            unsorted_engine: opened.unsorted_engine,
            known_ids: opened.known_ids,
            citations,
            active_clusters: opened.active_clusters,
            unsorted_cluster_ids: opened.unsorted_cluster_ids,
            order,
            raw_uncited: req.uncited,
            bibliography_active: req.want_bibliography,
            applied_uncited: opened.applied_uncited,
            last_rendered,
        };
        Ok((
            ZincDocSession { inner: Some(inner) },
            opened.response,
        ))
    }

    /// Runs `f` on the live session state. A normal `Err` leaves the session usable; a panic
    /// drops the potentially half-mutated engine and poisons the session for subsequent calls.
    fn with_inner<T, F>(&mut self, f: F) -> Result<T, ZincError>
    where
        F: FnOnce(&mut SessionInner) -> Result<T, ZincError>,
    {
        let mut inner = self.inner.take().ok_or_else(|| {
            ZincError::Internal("document session is poisoned after a previous panic".into())
        })?;
        match catch_unwind(AssertUnwindSafe(|| f(&mut inner))) {
            Ok(result) => {
                self.inner = Some(inner);
                result
            }
            Err(payload) => Err(ZincError::Internal(panic_message(&*payload))),
        }
    }
}

struct OpenedDoc {
    style: Arc<Style>,
    is_note: bool,
    lang: Option<String>,
    fetcher: Arc<dyn citeproc_db::LocaleFetcher>,
    engine: Engine,
    unsorted_engine: Option<Engine>,
    known_ids: BTreeSet<String>,
    active_clusters: HashSet<String>,
    unsorted_cluster_ids: HashSet<String>,
    applied_uncited: Vec<String>,
    response: ZincFormatDocResponse,
}

struct PreparedDocClusters {
    clusters: Vec<ClusterInput>,
    active_clusters: HashSet<String>,
    unsorted_cluster_ids: HashSet<String>,
    cited_ids: HashSet<String>,
}

struct SessionInner {
    style: Arc<Style>,
    is_note: bool,
    lang: Option<String>,
    fetcher: Arc<dyn citeproc_db::LocaleFetcher>,
    engine: Engine,
    /// Secondary engine with `style.citation.sort = None`, lazily created and kept in sync
    /// incrementally only while `style.citation.sort.is_some()` and at least one active
    /// citation has `unsorted: true`.
    unsorted_engine: Option<Engine>,
    /// Sorted set of all item IDs currently loaded into the engine(s).
    known_ids: BTreeSet<String>,
    /// Raw citation inputs keyed by `citationID`, retained so newly arriving items can
    /// activate previously filtered citations and so `unsorted_engine` can be initialized lazily.
    citations: HashMap<String, ZincDocCitationInput>,
    /// Subset of `citations` that currently have at least one item in `known_ids` and are
    /// inserted in the engine(s).
    active_clusters: HashSet<String>,
    /// Subset of `active_clusters` with `unsorted: true`.
    unsorted_cluster_ids: HashSet<String>,
    /// Current document order as `(citationID, raw_note_index)`.
    order: Vec<(String, u32)>,
    /// Raw uncited item IDs supplied by `open` or `set_uncited`.
    raw_uncited: Vec<String>,
    /// Whether uncited items are active in the engine(s). Starts equal to `req.want_bibliography`
    /// on `open` (matching `format_doc_inner`) and stays `true` once `set_uncited`,
    /// `bibliography()`, or any edit with `want_bibliography = true` runs.
    bibliography_active: bool,
    /// Filtered uncited list currently applied to the engine(s), used to avoid redundant
    /// `update_uncited_items` calls.
    applied_uncited: Vec<String>,
    /// Last rendered HTML emitted for each active `citationID`.
    last_rendered: HashMap<String, String>,
}

impl SessionInner {
    fn need_unsorted_engine(&self) -> bool {
        self.style.citation.sort.is_some() && !self.unsorted_cluster_ids.is_empty()
    }

    fn uses_unsorted_engine(&self, citation_id: &str) -> bool {
        self.style.citation.sort.is_some() && self.unsorted_cluster_ids.contains(citation_id)
    }

    fn update_citation(
        &mut self,
        citation: ZincDocCitationInput,
        order: &[(String, u32)],
        items: HashMap<String, Value>,
        want_bibliography: bool,
    ) -> Result<ZincDocUpdate, ZincError> {
        let target_id = citation.citation_id.clone();

        // Validate `order` up front so invalid input leaves engine state untouched.
        validate_unique_citation_ids(order.iter().map(|(id, _)| id.as_str()))?;
        let mut order_has_target = false;
        for (cid_str, _) in order {
            if cid_str == &target_id {
                order_has_target = true;
            } else if !self.citations.contains_key(cid_str) {
                return Err(ZincError::InvalidInput(format!(
                    "unknown citationID in order: {}",
                    cid_str
                )));
            }
        }
        if !order_has_target {
            return Err(ZincError::InvalidInput(format!(
                "order must include updated citationID: {}",
                target_id
            )));
        }

        // 1. Insert/replace any new or updated references before resolving the citation.
        let (mut force_ids, _) = self.upsert_items(items, Some(target_id.as_str()));

        // 2. Insert or replace the target citation cluster.
        let c_items = build_doc_cite_inputs(&citation.items, &self.known_ids);
        let is_unsorted = citation.unsorted;
        self.citations.insert(target_id.clone(), citation);

        if c_items.is_empty() {
            self.unsorted_cluster_ids.remove(&target_id);
            self.last_rendered.remove(&target_id);
            if self.active_clusters.remove(&target_id) {
                self.engine.processor_mut().remove_cluster_str(&target_id);
                if let Some(ref mut u_engine) = self.unsorted_engine {
                    u_engine.processor_mut().remove_cluster_str(&target_id);
                }
            }
        } else {
            let cites: Vec<Cite<Markup>> = c_items.iter().map(CiteInput::to_cite).collect();
            if let Some(ref mut u_engine) = self.unsorted_engine {
                insert_cluster_into_engine(u_engine, &target_id, cites.clone());
            }
            insert_cluster_into_engine(&mut self.engine, &target_id, cites);
            self.active_clusters.insert(target_id.clone());
            if is_unsorted {
                self.unsorted_cluster_ids.insert(target_id.clone());
            } else {
                self.unsorted_cluster_ids.remove(&target_id);
            }
            force_ids.push(target_id);
        }

        // 3. Remove any citations omitted from `order`, and drop `unsorted_engine` if no longer needed.
        self.prune_omitted_from_order(order);
        let need_unsorted = self.need_unsorted_engine();
        if !need_unsorted {
            self.unsorted_engine = None;
        }

        // 4. Put active clusters in document order with resolved note numbers.
        self.order = order.to_vec();
        apply_order_to_engine(
            &mut self.engine,
            &self.order,
            &self.active_clusters,
            self.is_note,
        )?;
        if let Some(ref mut u_engine) = self.unsorted_engine {
            apply_order_to_engine(u_engine, &self.order, &self.active_clusters, self.is_note)?;
        }

        // 5. Sync uncited list.
        if want_bibliography {
            self.bibliography_active = true;
        }
        self.sync_uncited();

        // 6. Lazily spin up `unsorted_engine` if this edit introduced the first unsorted citation.
        let freshly_built_unsorted = if need_unsorted && self.unsorted_engine.is_none() {
            Some(self.init_unsorted_engine()?)
        } else {
            None
        };

        // 7. Compute incremental citation diffs and optionally build the bibliography.
        let citations = self.collect_citation_diffs(freshly_built_unsorted, &force_ids);
        let bibliography = if want_bibliography {
            build_doc_bibliography(&mut self.engine)
        } else {
            None
        };

        Ok(ZincDocUpdate {
            citations,
            bibliography,
        })
    }

    fn remove_citations(
        &mut self,
        ids: &[String],
        order: &[(String, u32)],
        want_bibliography: bool,
    ) -> Result<ZincDocUpdate, ZincError> {
        validate_unique_citation_ids(order.iter().map(|(id, _)| id.as_str()))?;
        let removed_set: HashSet<&str> = ids.iter().map(String::as_str).collect();
        for (cid_str, _) in order {
            if removed_set.contains(cid_str.as_str()) {
                return Err(ZincError::InvalidInput(format!(
                    "removed citationID still present in order: {}",
                    cid_str
                )));
            }
            if !self.citations.contains_key(cid_str) {
                return Err(ZincError::InvalidInput(format!(
                    "unknown citationID in order: {}",
                    cid_str
                )));
            }
        }

        for id in ids {
            self.remove_single_citation(id);
        }
        self.prune_omitted_from_order(order);

        if !self.need_unsorted_engine() {
            self.unsorted_engine = None;
        }

        self.order = order.to_vec();
        apply_order_to_engine(
            &mut self.engine,
            &self.order,
            &self.active_clusters,
            self.is_note,
        )?;
        if let Some(ref mut u_engine) = self.unsorted_engine {
            apply_order_to_engine(u_engine, &self.order, &self.active_clusters, self.is_note)?;
        }

        if want_bibliography {
            self.bibliography_active = true;
        }
        self.sync_uncited();

        let citations = self.collect_citation_diffs(None, &[]);
        let bibliography = if want_bibliography {
            build_doc_bibliography(&mut self.engine)
        } else {
            None
        };

        Ok(ZincDocUpdate {
            citations,
            bibliography,
        })
    }

    fn update_items(
        &mut self,
        items: HashMap<String, Value>,
        want_bibliography: bool,
    ) -> Result<ZincDocUpdate, ZincError> {
        let (newly_activated, need_reorder) = self.upsert_items(items, None);

        if need_reorder {
            apply_order_to_engine(
                &mut self.engine,
                &self.order,
                &self.active_clusters,
                self.is_note,
            )?;
            if let Some(ref mut u_engine) = self.unsorted_engine {
                apply_order_to_engine(u_engine, &self.order, &self.active_clusters, self.is_note)?;
            }
        }

        if want_bibliography {
            self.bibliography_active = true;
        }
        self.sync_uncited();

        let freshly_built_unsorted =
            if self.need_unsorted_engine() && self.unsorted_engine.is_none() {
                Some(self.init_unsorted_engine()?)
            } else {
                None
            };

        let citations = self.collect_citation_diffs(freshly_built_unsorted, &newly_activated);
        let bibliography = if want_bibliography {
            build_doc_bibliography(&mut self.engine)
        } else {
            None
        };

        Ok(ZincDocUpdate {
            citations,
            bibliography,
        })
    }

    fn set_uncited(
        &mut self,
        uncited: Vec<String>,
        want_bibliography: bool,
    ) -> Result<ZincDocUpdate, ZincError> {
        self.raw_uncited = uncited;
        self.bibliography_active = true;
        self.sync_uncited();

        let citations = self.collect_citation_diffs(None, &[]);
        let bibliography = if want_bibliography {
            build_doc_bibliography(&mut self.engine)
        } else {
            None
        };

        Ok(ZincDocUpdate {
            citations,
            bibliography,
        })
    }

    fn bibliography(&mut self) -> Option<ZincDocBibliographyOut> {
        if !self.bibliography_active
            && !self.raw_uncited.is_empty()
            && self.style.bibliography.is_some()
        {
            self.bibliography_active = true;
            self.sync_uncited();
        }
        build_doc_bibliography(&mut self.engine)
    }

    /// Inserts or replaces references in the engine(s) and refreshes any existing citations
    /// that referenced an item ID that was previously missing from `known_ids`.
    ///
    /// Returns `(newly_activated_citation_ids, need_reorder)`.
    fn upsert_items(
        &mut self,
        items: HashMap<String, Value>,
        skip_citation_id: Option<&str>,
    ) -> (Vec<String>, bool) {
        if items.is_empty() {
            return (Vec::new(), false);
        }

        let mut item_keys: Vec<&String> = items.keys().collect();
        item_keys.sort();

        let mut new_refs: Vec<Reference> = Vec::with_capacity(item_keys.len());
        let mut newly_added_ids: HashSet<String> = HashSet::new();
        for id in item_keys {
            let v = &items[id];
            new_refs.push(csl_json_value_to_reference_with_id(v, id));
            if self.known_ids.insert(id.clone()) {
                newly_added_ids.insert(id.clone());
            }
        }

        if let Some(ref mut u_engine) = self.unsorted_engine {
            u_engine.processor_mut().extend_references(new_refs.clone());
        }
        self.engine.processor_mut().extend_references(new_refs);

        if newly_added_ids.is_empty() {
            return (Vec::new(), false);
        }

        let mut newly_activated: Vec<String> = Vec::new();
        let mut need_reorder = false;

        let affected_cids: Vec<String> = self
            .citations
            .iter()
            .filter(|(cid_str, stored)| {
                skip_citation_id != Some(cid_str.as_str())
                    && stored
                        .items
                        .iter()
                        .any(|ci| newly_added_ids.contains(&ci.id))
            })
            .map(|(cid_str, _)| cid_str.clone())
            .collect();

        for cid_str in affected_cids {
            if let Some(stored) = self.citations.get(&cid_str) {
                let c_items = build_doc_cite_inputs(&stored.items, &self.known_ids);
                if c_items.is_empty() {
                    continue;
                }
                let cites: Vec<Cite<Markup>> = c_items.iter().map(CiteInput::to_cite).collect();
                if let Some(ref mut u_engine) = self.unsorted_engine {
                    insert_cluster_into_engine(u_engine, &cid_str, cites.clone());
                }
                insert_cluster_into_engine(&mut self.engine, &cid_str, cites);
                if self.active_clusters.insert(cid_str.clone()) {
                    need_reorder = true;
                    newly_activated.push(cid_str.clone());
                }
                if stored.unsorted {
                    self.unsorted_cluster_ids.insert(cid_str);
                }
            }
        }

        (newly_activated, need_reorder)
    }

    fn prune_omitted_from_order(&mut self, order: &[(String, u32)]) {
        let keep: HashSet<&str> = order.iter().map(|(id, _)| id.as_str()).collect();
        let to_remove: Vec<String> = self
            .citations
            .keys()
            .filter(|id| !keep.contains(id.as_str()))
            .cloned()
            .collect();
        for id in to_remove {
            self.remove_single_citation(&id);
        }
    }

    fn remove_single_citation(&mut self, id: &str) {
        self.citations.remove(id);
        self.unsorted_cluster_ids.remove(id);
        self.last_rendered.remove(id);
        if self.active_clusters.remove(id) {
            self.engine.processor_mut().remove_cluster_str(id);
            if let Some(ref mut u_engine) = self.unsorted_engine {
                u_engine.processor_mut().remove_cluster_str(id);
            }
        }
    }

    fn current_cited_ids(&self) -> HashSet<String> {
        let mut cited = HashSet::new();
        for (cid_str, _) in &self.order {
            if !self.active_clusters.contains(cid_str) {
                continue;
            }
            if let Some(stored) = self.citations.get(cid_str) {
                for ci in &stored.items {
                    if self.known_ids.contains(ci.id.as_str()) {
                        cited.insert(ci.id.clone());
                    }
                }
            }
        }
        cited
    }

    fn sync_uncited(&mut self) {
        let enabled = self.bibliography_active && self.style.bibliography.is_some();
        let cited_ids = if enabled && !self.raw_uncited.is_empty() {
            self.current_cited_ids()
        } else {
            HashSet::new()
        };
        let filtered =
            filter_doc_uncited(&self.raw_uncited, &cited_ids, &self.known_ids, enabled);
        if filtered != self.applied_uncited {
            self.engine.update_uncited_items(&filtered);
            if let Some(ref mut u_engine) = self.unsorted_engine {
                u_engine.update_uncited_items(&filtered);
            }
            self.applied_uncited = filtered;
        }
    }

    /// Lazily builds the secondary unsorted engine from references already loaded in the
    /// primary engine and primes its diff baseline so subsequent edits stay incremental.
    fn init_unsorted_engine(&mut self) -> Result<Vec<(String, u32, String)>, ZincError> {
        let mut u_engine = Engine::from_parsed_style(
            make_unsorted_style(&self.style),
            self.lang.as_deref(),
            false,
            Some(Arc::clone(&self.fetcher)),
        )?;
        u_engine.set_output_format(OutputFormatKind::Html);

        let mut u_refs = Vec::with_capacity(self.known_ids.len());
        for id in &self.known_ids {
            if let Some(refr) = self.engine.processor().get_reference(Atom::from(id.as_str())) {
                u_refs.push((*refr).clone());
            }
        }
        u_engine.update_items(u_refs);

        let mut u_clusters = Vec::with_capacity(self.active_clusters.len());
        let mut last_note: u32 = 0;
        for (cid_str, raw_note) in &self.order {
            if !self.active_clusters.contains(cid_str) {
                continue;
            }
            if let Some(stored) = self.citations.get(cid_str) {
                let c_items = build_doc_cite_inputs(&stored.items, &self.known_ids);
                if c_items.is_empty() {
                    continue;
                }
                let note_index = resolve_doc_note_index(self.is_note, *raw_note, &mut last_note);
                let mut cluster = ClusterInput::new(Some(cid_str.clone()), c_items, note_index);
                cluster.properties.unsorted = stored.unsorted;
                u_clusters.push(cluster);
            }
        }

        let u_rebuilt =
            u_engine.rebuild_processor_state(u_clusters, Some(&self.applied_uncited))?;
        self.unsorted_engine = Some(u_engine);
        Ok(u_rebuilt)
    }

    fn collect_citation_diffs(
        &mut self,
        freshly_built_unsorted: Option<Vec<(String, u32, String)>>,
        force_include_ids: &[String],
    ) -> HashMap<String, String> {
        let mut changed: HashMap<String, String> = HashMap::new();
        let force_set: HashSet<&str> = force_include_ids.iter().map(String::as_str).collect();

        // 1. Primary engine incremental diff (all citations rendered by the sorted style).
        let primary_delta = compute_engine_deltas(&self.engine);
        for (key, rendered) in primary_delta {
            if !self.uses_unsorted_engine(&key) {
                let is_forced = force_set.contains(key.as_str());
                if is_forced || self.last_rendered.get(&key) != Some(&rendered) {
                    self.last_rendered.insert(key.clone(), rendered.clone());
                    changed.insert(key, rendered);
                }
            }
        }

        // 2. Unsorted engine diff (citations with `unsorted: true` when style sorts cites).
        if let Some(rebuilt) = freshly_built_unsorted {
            for (key, _, rendered) in rebuilt {
                if self.uses_unsorted_engine(&key) {
                    let is_forced = force_set.contains(key.as_str());
                    if is_forced || self.last_rendered.get(&key) != Some(&rendered) {
                        self.last_rendered.insert(key.clone(), rendered.clone());
                        changed.insert(key, rendered);
                    }
                }
            }
        } else if let Some(u_delta) = self.unsorted_engine.as_ref().map(compute_engine_deltas) {
            for (key, rendered) in u_delta {
                if self.uses_unsorted_engine(&key) {
                    let is_forced = force_set.contains(key.as_str());
                    if is_forced || self.last_rendered.get(&key) != Some(&rendered) {
                        self.last_rendered.insert(key.clone(), rendered.clone());
                        changed.insert(key, rendered);
                    }
                }
            }
        }

        // 3. Always include forced citation IDs (the inserted/replaced citation or newly
        //    activated citations) if active, even when their HTML did not change or they
        //    switched between the sorted and unsorted engines.
        for target in force_include_ids {
            if self.active_clusters.contains(target) && !changed.contains_key(target) {
                let html = if self.uses_unsorted_engine(target) {
                    self.unsorted_engine
                        .as_ref()
                        .and_then(|eng| eng.processor().get_cluster_str(target))
                } else {
                    self.engine.processor().get_cluster_str(target)
                };
                if let Some(html) = html {
                    let rendered = html.as_str().to_owned();
                    self.last_rendered.insert(target.clone(), rendered.clone());
                    changed.insert(target.clone(), rendered);
                }
            }
        }

        changed
    }
}

fn validate_unique_citation_ids<'a>(ids: impl Iterator<Item = &'a str>) -> Result<(), ZincError> {
    let mut seen: HashSet<&'a str> = HashSet::new();
    for id in ids {
        if !seen.insert(id) {
            return Err(ZincError::InvalidInput(format!(
                "duplicate citationID: {}",
                id
            )));
        }
    }
    Ok(())
}

fn convert_doc_items(items: &HashMap<String, Value>) -> (Vec<Reference>, BTreeSet<String>) {
    let mut refs_vec: Vec<Reference> = Vec::with_capacity(items.len());
    let mut known_ids: BTreeSet<String> = BTreeSet::new();
    let mut item_keys: Vec<&String> = items.keys().collect();
    item_keys.sort();
    for id in item_keys {
        let v = &items[id];
        refs_vec.push(csl_json_value_to_reference_with_id(v, id));
        known_ids.insert(id.clone());
    }
    (refs_vec, known_ids)
}

fn build_doc_cite_inputs(
    items: &[ZincDocCitationItemInput],
    known_ids: &BTreeSet<String>,
) -> Vec<CiteInput> {
    let mut c_items: Vec<CiteInput> = Vec::with_capacity(items.len());
    for ci in items {
        if !known_ids.contains(ci.id.as_str()) {
            continue;
        }
        c_items.push(CiteInput {
            id: ci.id.clone(),
            locator: ci.locator.clone(),
            label: ci.label.clone(),
            prefix: ci.prefix.clone(),
            suffix: ci.suffix.clone(),
            suppress_author: ci.suppress_author && !ci.author_only,
            author_only: ci.author_only,
        });
    }
    c_items
}

fn resolve_doc_note_index(is_note: bool, raw_note: u32, last_note: &mut u32) -> u32 {
    if is_note {
        let n = if raw_note > 0 {
            raw_note
        } else {
            *last_note + 1
        };
        *last_note = (*last_note).max(n);
        n
    } else {
        0
    }
}

fn prepare_doc_clusters(
    citations: &[ZincDocCitationInput],
    known_ids: &BTreeSet<String>,
    is_note: bool,
) -> PreparedDocClusters {
    let mut clusters: Vec<ClusterInput> = Vec::with_capacity(citations.len());
    let mut active_clusters: HashSet<String> = HashSet::with_capacity(citations.len());
    let mut unsorted_cluster_ids: HashSet<String> = HashSet::new();
    let mut cited_ids: HashSet<String> = HashSet::new();
    let mut last_note: u32 = 0;

    for c in citations {
        let c_items = build_doc_cite_inputs(&c.items, known_ids);
        if c_items.is_empty() {
            continue;
        }
        for ci in &c_items {
            cited_ids.insert(ci.id.clone());
        }
        let note_index = resolve_doc_note_index(is_note, c.note_index, &mut last_note);
        active_clusters.insert(c.citation_id.clone());
        if c.unsorted {
            unsorted_cluster_ids.insert(c.citation_id.clone());
        }
        let mut cluster = ClusterInput::new(Some(c.citation_id.clone()), c_items, note_index);
        cluster.properties.unsorted = c.unsorted;
        clusters.push(cluster);
    }

    PreparedDocClusters {
        clusters,
        active_clusters,
        unsorted_cluster_ids,
        cited_ids,
    }
}

fn filter_doc_uncited(
    uncited: &[String],
    cited_ids: &HashSet<String>,
    known_ids: &BTreeSet<String>,
    enabled: bool,
) -> Vec<String> {
    let mut out = Vec::new();
    if !enabled {
        return out;
    }
    let mut seen: HashSet<&str> = HashSet::new();
    for id in uncited {
        if !cited_ids.contains(id)
            && known_ids.contains(id.as_str())
            && seen.insert(id.as_str())
        {
            out.push(id.clone());
        }
    }
    out
}

fn make_unsorted_style(style: &Style) -> Arc<Style> {
    let mut unsorted_style = style.clone();
    unsorted_style.citation.sort = None;
    Arc::new(unsorted_style)
}

fn build_doc_bibliography(engine: &mut Engine) -> Option<ZincDocBibliographyOut> {
    match engine.make_bibliography(None) {
        Some(bib) if !bib.entries.is_empty() => {
            let trailing_map = engine.processor().get_bibliography_trailing();
            let bib_entries: Vec<ZincDocBibEntryOut> = bib
                .params
                .entry_ids
                .iter()
                .zip(bib.entries.iter())
                .map(|(ids, html)| ZincDocBibEntryOut {
                    ids: ids.clone(),
                    html: html.trim().to_owned(),
                    // One entry per id here; the entry's own id is `ids[0]`.
                    trailing: " ".repeat(ids.first().map_or(0, |id| {
                        trailing_map
                            .get(&Atom::from(id.as_str()))
                            .copied()
                            .unwrap_or(0)
                    })),
                })
                .collect();

            let params = ZincBibMeta::from_params(&bib.params);
            Some(ZincDocBibliographyOut {
                entries: bib_entries,
                params,
            })
        }
        _ => None,
    }
}

fn doc_cluster_position(cid: citeproc_db::ClusterId, note_index: u32) -> ClusterPosition {
    if note_index == 0 {
        ClusterPosition::in_text(cid)
    } else {
        ClusterPosition::note(cid, note_index)
    }
}

fn insert_cluster_into_engine(
    engine: &mut Engine,
    citation_id: &str,
    cites: Vec<Cite<Markup>>,
) {
    let cid = engine.processor().cluster_id(citation_id);
    engine
        .processor_mut()
        .insert_cluster(Cluster::new(cid, cites, None));
}

fn apply_order_to_engine(
    engine: &mut Engine,
    order: &[(String, u32)],
    active_clusters: &HashSet<String>,
    is_note: bool,
) -> Result<(), ZincError> {
    let mut positions = Vec::with_capacity(active_clusters.len());
    let mut last_note: u32 = 0;
    for (cid_str, raw_note) in order {
        if !active_clusters.contains(cid_str) {
            continue;
        }
        let note_index = resolve_doc_note_index(is_note, *raw_note, &mut last_note);
        let cid = engine.processor().cluster_id(cid_str);
        positions.push(doc_cluster_position(cid, note_index));
    }
    engine
        .processor_mut()
        .set_cluster_order_forgiving(&positions)
        .map_err(EngineError::from)?;
    Ok(())
}

/// Runs `Processor::compute()` (avoiding bibliography rendering when `want_bibliography` is false)
/// and resolves each changed `ClusterId` back to its `citationID` string.
fn compute_engine_deltas(engine: &Engine) -> Vec<(String, String)> {
    let proc = engine.processor();
    proc.compute()
        .into_iter()
        .filter_map(|(cid, html)| {
            let cid_str = ImplementationDetails::lookup_cluster_id(proc, cid)?;
            Some((cid_str.as_str().to_owned(), html.as_str().to_owned()))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Top-Level Typed & Panic-Safe JSON Entry Points
// ---------------------------------------------------------------------------

pub fn zinc_format_items(req: ZincFormatRequest) -> Result<ZincFormatResponse, ZincError> {
    global_cache().format_items(req)
}

pub fn zinc_preview_items(req: ZincPreviewRequest) -> Result<ZincPreviewResponse, ZincError> {
    global_cache().preview_items(req)
}

pub fn zinc_format_doc(req: ZincFormatDocRequest) -> Result<ZincFormatDocResponse, ZincError> {
    global_cache().format_doc(req)
}

/// Panic-safe multi-engine comparison preview helper backed by the global [`ZincCiteCache`].
///
/// Renders both HTML and plain-text citations and bibliography (plus [`ZincBibMeta`] layout
/// parameters and elapsed `ms`) using `citeproc-rs`. If `clusters` is empty, each item in
/// `items` is cited once in order.
pub fn zinc_preview_sample(
    style_xml: &str,
    locale: Option<&str>,
    items: &[Value],
    clusters: &[ZincDocCitationInput],
) -> ZincEnginePreviewSnapshot {
    global_cache().preview_sample(style_xml, locale, items, clusters)
}

/// Panic-safe JSON entry point for formatting a citation or bibliography
/// (drop-in replacement for `zn_cite::hayagriva_format_json`).
pub fn zinc_format_json(req_json: &str) -> Result<String, ZincError> {
    run_panic_safe(|| {
        let req: ZincFormatRequest = serde_json::from_str(req_json).map_err(|e| {
            ZincError::InvalidInput(format!("invalid format request JSON: {}", e))
        })?;
        let resp = zinc_format_items(req)?;
        Ok(serde_json::to_string(&resp)?)
    })
}

/// Panic-safe JSON entry point for generating a style preview
/// (drop-in replacement for `zn_cite::hayagriva_preview_json`).
pub fn zinc_preview_json(req_json: &str) -> Result<String, ZincError> {
    run_panic_safe(|| {
        let req: ZincPreviewRequest = serde_json::from_str(req_json).map_err(|e| {
            ZincError::InvalidInput(format!("invalid preview request JSON: {}", e))
        })?;
        let resp = zinc_preview_items(req)?;
        Ok(serde_json::to_string(&resp)?)
    })
}

/// Panic-safe JSON entry point for whole-document Word/LibreOffice citation formatting
/// (drop-in replacement for `zn_cite::hayagriva_format_doc_json`).
pub fn zinc_format_doc_json(req_json: &str) -> Result<String, ZincError> {
    run_panic_safe(|| {
        let req: ZincFormatDocRequest = serde_json::from_str(req_json).map_err(|e| {
            ZincError::InvalidInput(format!("invalid format_doc request JSON: {}", e))
        })?;
        let resp = zinc_format_doc(req)?;
        Ok(serde_json::to_string(&resp)?)
    })
}

/// Wraps an RTF body snippet in Zinc's standalone RTF document header (`ZINC_RTF_HEADER ... }`).
pub fn wrap_rtf_document(body: &str) -> String {
    let mut out = String::with_capacity(ZINC_RTF_HEADER.len() + body.len() + 1);
    out.push_str(ZINC_RTF_HEADER);
    out.push_str(body);
    out.push('}');
    out
}

/// Runs `f`, converting a panic into [`ZincError::Internal`].
///
/// Note: `catch_unwind` cannot catch anything on `wasm32-unknown-unknown` (panics abort), so
/// the engine itself must avoid panicking on user input; this is a native-only safety net.
fn run_panic_safe<T, F>(f: F) -> Result<T, ZincError>
where
    F: FnOnce() -> Result<T, ZincError>,
{
    catch_unwind(AssertUnwindSafe(f))
        .unwrap_or_else(|payload| Err(ZincError::Internal(panic_message(&*payload))))
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unexpected panic in citation processor".to_owned()
    }
}

// ---------------------------------------------------------------------------
// Internal Rendering & CSL-JSON Normalization Helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ZincOutputFmt {
    Html,
    Text,
    Rtf,
}

fn parse_zinc_format(fmt: &str) -> Result<ZincOutputFmt, ZincError> {
    match fmt {
        "html" => Ok(ZincOutputFmt::Html),
        "text" | "plain" => Ok(ZincOutputFmt::Text),
        "rtf" => Ok(ZincOutputFmt::Rtf),
        other => Err(ZincError::InvalidInput(format!(
            "unsupported format: {}",
            other
        ))),
    }
}

fn non_empty_lang(lang: &str) -> Option<&str> {
    let trimmed = lang.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn render_bib_body_html(entries: &[crate::api::BibEntry]) -> String {
    let mut out = String::from("<div class=\"csl-bib-body\">");
    for entry in entries {
        out.push_str("\n  <div class=\"csl-entry\">");
        out.push_str(&entry.value);
        out.push_str("</div>");
    }
    out.push_str("\n</div>");
    out
}

fn render_bib_body_plain(entries: &[crate::api::BibEntry]) -> String {
    let mut out = String::new();
    for (i, entry) in entries.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(&entry.value);
    }
    out
}

fn render_bib_body_rtf(entries: &[crate::api::BibEntry]) -> String {
    let mut out = String::from(ZINC_RTF_HEADER);
    for (i, entry) in entries.iter().enumerate() {
        if i > 0 {
            out.push_str("\\par\n");
        }
        out.push_str(&entry.value);
    }
    out.push('}');
    out
}

/// The item's own CSL-JSON `"id"` (non-blank string or number), if any.
fn explicit_item_id(val: &Value) -> Option<String> {
    match val.get("id")? {
        Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Resolves one id per item: the item's own id, or a synthesized `item_{index}` for items
/// without one. Synthesized ids never collide with any explicit id or with each other (a
/// `_N` suffix is appended until unique). Explicit duplicates are kept as-is; callers
/// de-duplicate.
fn resolve_item_ids(items: &[Value]) -> Vec<String> {
    let explicit: Vec<Option<String>> = items.iter().map(explicit_item_id).collect();
    let mut taken: HashSet<String> = explicit.iter().flatten().cloned().collect();
    explicit
        .into_iter()
        .enumerate()
        .map(|(i, id)| {
            id.unwrap_or_else(|| {
                let base = format!("item_{}", i);
                let mut candidate = base.clone();
                let mut n = 1usize;
                while !taken.insert(candidate.clone()) {
                    candidate = format!("{}_{}", base, n);
                    n += 1;
                }
                candidate
            })
        })
        .collect()
}

fn csl_json_value_to_reference_with_id(val: &Value, id: &str) -> Reference {
    // Fast path: try direct `Reference` deserialization first (preserving `custom_type`
    // and custom fields natively handled by `citeproc-io`).
    if let Some(obj) = val.as_object() {
        let id_matches = obj.get("id").and_then(Value::as_str) == Some(id);
        let direct = if id_matches {
            Reference::deserialize(val)
        } else {
            let mut with_id = obj.clone();
            with_id.insert("id".to_owned(), Value::String(id.to_owned()));
            serde_json::from_value::<Reference>(Value::Object(with_id))
        };
        if let Ok(refr) = direct {
            return refr;
        }
    }

    let normalized = normalize_csl_json_value(val, id);
    if let Ok(refr) = Reference::deserialize(&normalized) {
        return refr;
    }

    // Fallback: strip any individual field whose type fails deserialization so one
    // malformed field never discards the rest of the reference.
    if let Value::Object(map) = normalized {
        let mut safe_map = serde_json::Map::new();
        safe_map.insert("id".to_owned(), Value::String(id.to_owned()));
        if let Some(ty) = map.get("type") {
            safe_map.insert("type".to_owned(), ty.clone());
        }
        for (k, v) in map {
            if k == "id" || k == "type" {
                continue;
            }
            let mut probe = serde_json::Map::new();
            probe.insert("id".to_owned(), Value::String(id.to_owned()));
            probe.insert(k.clone(), v.clone());
            if serde_json::from_value::<Reference>(Value::Object(probe)).is_ok() {
                safe_map.insert(k, v);
            }
        }
        if let Ok(refr) = serde_json::from_value::<Reference>(Value::Object(safe_map)) {
            return refr;
        }
    }

    Reference::empty(Atom::from(id), CslType::Article)
}

fn normalize_csl_json_value(val: &Value, forced_id: &str) -> Value {
    let features = Features::default();
    let mut obj = match val.as_object() {
        Some(m) => m.clone(),
        None => serde_json::Map::new(),
    };

    obj.insert("id".to_owned(), Value::String(forced_id.to_owned()));

    // Do NOT overwrite unknown/custom `type` strings with `"article"` so `citeproc-io`
    // preserves `Reference.custom_type`. Only remove explicit `null` if present.
    if matches!(obj.get("type"), Some(Value::Null)) {
        obj.remove("type");
    }

    // Drop nulls and coerce numbers/booleans in ordinary string variables to strings.
    let keys: Vec<String> = obj.keys().cloned().collect();
    for k in keys {
        if k == "id" || k == "type" {
            continue;
        }
        let remove = matches!(obj.get(&k), Some(Value::Null));
        if remove {
            obj.remove(&k);
            continue;
        }
        if let Ok(AnyVariable::Ordinary(_)) = AnyVariable::get_attr(&k, &features) {
            if let Some(v) = obj.get(&k) {
                match v {
                    Value::Number(n) => {
                        obj.insert(k, Value::String(n.to_string()));
                    }
                    Value::Bool(b) => {
                        obj.insert(k, Value::String(b.to_string()));
                    }
                    _ => {}
                }
            }
        }
    }

    Value::Object(obj)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SAMPLE_APA_STYLE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info>
    <title>Mini APA</title>
    <id>http://example.com/mini-apa</id>
    <updated>2026-01-01T00:00:00Z</updated>
  </info>
  <citation>
    <layout prefix="(" suffix=")" delimiter="; ">
      <group delimiter=", ">
        <names variable="author">
          <name form="short" and="symbol"/>
        </names>
        <date variable="issued">
          <date-part name="year"/>
        </date>
      </group>
    </layout>
  </citation>
  <bibliography hanging-indent="true" entry-spacing="0" line-spacing="2">
    <sort>
      <key variable="author"/>
    </sort>
    <layout suffix=".">
      <group delimiter=". ">
        <names variable="author">
          <name name-as-sort-order="all"/>
        </names>
        <date variable="issued" prefix="(" suffix=")">
          <date-part name="year"/>
        </date>
        <text variable="title"/>
        <text variable="container-title" font-style="italic"/>
      </group>
    </layout>
  </bibliography>
</style>"#;

    const SAMPLE_NUMERIC_STYLE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info>
    <title>Mini Vancouver</title>
    <id>http://example.com/mini-vancouver</id>
    <updated>2026-01-01T00:00:00Z</updated>
  </info>
  <citation>
    <layout prefix="(" suffix=")" delimiter=",">
      <text variable="citation-number"/>
    </layout>
  </citation>
  <bibliography second-field-align="flush" entry-spacing="1" line-spacing="1">
    <layout>
      <text variable="citation-number" suffix=". "/>
      <text variable="title"/>
    </layout>
  </bibliography>
</style>"#;

    fn sample_article() -> Value {
        json!({
            "id": "ART01",
            "type": "article-journal",
            "title": "Enhanced recovery after surgery",
            "author": [
                { "family": "Smith", "given": "Jane" },
                { "family": "Jones", "given": "Alan" }
            ],
            "container-title": "New England Journal of Medicine",
            "issued": { "date-parts": [[2020, 3, 15]] }
        })
    }

    fn sample_book() -> Value {
        json!({
            "id": "BOOK01",
            "type": "book",
            "title": "Principles of Surgery",
            "author": [{ "family": "Schwartz", "given": "Seymour" }],
            "issued": { "date-parts": [[2019]] }
        })
    }

    #[test]
    fn zinc_cite_cache_is_send_and_sync_and_bounded() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ZincCiteCache>();
        assert_send_sync::<Arc<ZincCiteCache>>();

        let cache = ZincCiteCache::with_capacity(2, 2);
        let _ = cache.get_or_parse_style(SAMPLE_APA_STYLE).unwrap();
        let _ = cache.get_or_parse_style(SAMPLE_NUMERIC_STYLE).unwrap();
        assert_eq!(cache.stats(), (2, 0));

        // Cache hit keeps size at 2
        let _ = cache.get_or_parse_style(SAMPLE_APA_STYLE).unwrap();
        assert_eq!(cache.stats(), (2, 0));

        // Third distinct style evicts LRU
        let third = SAMPLE_APA_STYLE.replace("Mini APA", "Mini APA 2");
        let _ = cache.get_or_parse_style(&third).unwrap();
        assert_eq!(cache.stats(), (2, 0));

        cache.clear();
        assert_eq!(cache.stats(), (0, 0));
    }

    #[test]
    fn zinc_format_json_emits_html_plain_and_standalone_rtf() {
        zinc_clear_cache();
        let req = json!({
            "styleXml": SAMPLE_APA_STYLE,
            "lang": "en-US",
            "items": [sample_article(), sample_book()],
            "mode": "bibliography",
            "formats": ["html", "text", "rtf"]
        });
        let raw = zinc_format_json(&req.to_string()).unwrap();
        let resp: ZincFormatResponse = serde_json::from_str(&raw).unwrap();

        let html = resp.html.unwrap();
        assert!(html.starts_with("<div class=\"csl-bib-body\">"));
        assert!(html.contains("<i>New England Journal of Medicine</i>"));
        assert!(html.contains("Principles of Surgery"));

        let text = resp.text.unwrap();
        assert!(text.contains("New England Journal of Medicine"));
        assert!(!text.contains("<i>"));

        let rtf = resp.rtf.unwrap();
        assert!(rtf.starts_with(ZINC_RTF_HEADER));
        assert!(rtf.contains("\\par\n"));
        assert!(rtf.contains("{\\i{}New England Journal of Medicine}"));
        assert!(rtf.ends_with('}'));

        // Citation mode
        let cite_req = json!({
            "styleXml": SAMPLE_APA_STYLE,
            "lang": "en-US",
            "items": [sample_article()],
            "mode": "citation",
            "formats": ["html", "text", "rtf"]
        });
        let cite_raw = zinc_format_json(&cite_req.to_string()).unwrap();
        let cite_resp: ZincFormatResponse = serde_json::from_str(&cite_raw).unwrap();
        assert_eq!(cite_resp.text.as_deref(), Some("(Smith & Jones, 2020)"));
        assert_eq!(cite_resp.html.as_deref(), Some("(Smith &#38; Jones, 2020)"));
        assert!(cite_resp.rtf.is_some());
    }

    #[test]
    fn zinc_preview_json_formats_sequential_citations_and_bib() {
        let req = json!({
            "styleXml": SAMPLE_NUMERIC_STYLE,
            "lang": "en-US",
            "items": [sample_article(), sample_book()]
        });
        let raw = zinc_preview_json(&req.to_string()).unwrap();
        let resp: ZincPreviewResponse = serde_json::from_str(&raw).unwrap();

        assert!(!resp.note);
        assert_eq!(resp.citations, vec!["(1)", "(2)"]);
        assert!(resp.bibliography.contains("<div class=\"csl-bib-body\">"));
        assert!(resp.bibliography.contains("csl-left-margin"));
    }

    #[test]
    fn zinc_format_doc_json_computes_bib_meta_and_style_format() {
        let req = json!({
            "styleXml": SAMPLE_NUMERIC_STYLE,
            "lang": "en-US",
            "citations": [
                { "citationID": "c1", "noteIndex": 0, "items": [{ "id": "ART01" }] },
                { "citationID": "c2", "noteIndex": 0, "items": [{ "id": "BOOK01" }] }
            ],
            "items": {
                "ART01": sample_article(),
                "BOOK01": sample_book()
            },
            "uncited": [],
            "wantBibliography": true
        });
        let raw = zinc_format_doc_json(&req.to_string()).unwrap();
        let resp: ZincFormatDocResponse = serde_json::from_str(&raw).unwrap();

        assert_eq!(resp.citations.get("c1").map(String::as_str), Some("(1)"));
        assert_eq!(resp.citations.get("c2").map(String::as_str), Some("(2)"));

        let bib = resp.bibliography.unwrap();
        assert_eq!(bib.entries.len(), 2);
        assert_eq!(bib.entries[0].ids, vec!["ART01"]);
        assert_eq!(bib.entries[1].ids, vec!["BOOK01"]);
        assert_eq!(bib.params.second_field_align, json!("flush"));
        assert_eq!(bib.params.maxoffset, 3); // "1. " / "2. " => 3 chars
        assert_eq!(bib.params.linespacing, 1);
        assert_eq!(bib.params.entryspacing, 1);
        // alignAt = 24 + 3 * 120 = 384 twips
        assert_eq!(bib.params.style_format.indent, 384);
        assert_eq!(bib.params.style_format.first_line_indent, -384);
        assert_eq!(bib.params.style_format.tab_stops, vec![384]);
        assert_eq!(bib.params.style_format.line_spacing, 240);
        assert_eq!(bib.params.style_format.entry_spacing, 240);
    }

    #[test]
    fn zinc_format_doc_rejects_duplicate_citation_ids_and_handles_hanging_indent() {
        let dup_req = json!({
            "styleXml": SAMPLE_APA_STYLE,
            "citations": [
                { "citationID": "dup", "items": [{ "id": "ART01" }] },
                { "citationID": "dup", "items": [{ "id": "BOOK01" }] }
            ],
            "items": { "ART01": sample_article(), "BOOK01": sample_book() }
        });
        let err = zinc_format_doc_json(&dup_req.to_string()).unwrap_err();
        assert_eq!(err.status_code(), 400);

        let apa_req = json!({
            "styleXml": SAMPLE_APA_STYLE,
            "citations": [
                { "citationID": "c1", "items": [{ "id": "ART01" }] }
            ],
            "items": { "ART01": sample_article() }
        });
        let raw = zinc_format_doc_json(&apa_req.to_string()).unwrap();
        let resp: ZincFormatDocResponse = serde_json::from_str(&raw).unwrap();
        let params = resp.bibliography.unwrap().params;
        assert!(params.hangingindent);
        assert_eq!(params.second_field_align, json!(false));
        assert_eq!(params.style_format.indent, 720);
        assert_eq!(params.style_format.first_line_indent, -720);
        assert_eq!(params.style_format.line_spacing, 480);
        assert_eq!(params.style_format.entry_spacing, 0);
    }

    #[test]
    fn zinc_handles_malformed_json_and_missing_bib_gracefully() {
        let err = zinc_format_json("{not valid json").unwrap_err();
        assert_eq!(err.status_code(), 400);

        let no_bib_style = r#"<style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0"><citation><layout><text variable="title"/></layout></citation></style>"#;
        let req = json!({
            "styleXml": no_bib_style,
            "items": [sample_article()],
            "mode": "bibliography",
            "formats": ["html"]
        });
        let err = zinc_format_json(&req.to_string()).unwrap_err();
        assert_eq!(err.status_code(), 422);
    }

    #[test]
    fn zinc_preview_sample_renders_html_plain_meta_and_captures_errors() {
        let items = vec![sample_article(), sample_book()];
        let clusters = vec![
            ZincDocCitationInput {
                citation_id: "c1".into(),
                note_index: 0,
                unsorted: false,
                items: vec![ZincDocCitationItemInput {
                    id: "ART01".into(),
                    locator: None,
                    label: None,
                    prefix: Some("see ".into()),
                    suffix: Some(" for details".into()),
                    suppress_author: false,
                    author_only: false,
                }],
            },
            ZincDocCitationInput {
                citation_id: "c2".into(),
                note_index: 0,
                unsorted: false,
                items: vec![ZincDocCitationItemInput {
                    id: "BOOK01".into(),
                    locator: None,
                    label: None,
                    prefix: None,
                    suffix: None,
                    suppress_author: true,
                    author_only: false,
                }],
            },
        ];

        let snap = zinc_preview_sample(SAMPLE_APA_STYLE, Some("en-US"), &items, &clusters);
        assert_eq!(snap.engine, "citeproc-rs");
        assert!(!snap.note);
        assert!(snap.error.is_none());
        assert_eq!(snap.citations_html.len(), 2);
        assert_eq!(snap.citations_plain.len(), 2);
        assert_eq!(snap.citations_html[0], "(see Smith &#38; Jones, 2020 for details)");
        assert_eq!(snap.citations_plain[0], "(see Smith & Jones, 2020 for details)");
        assert_eq!(snap.citations_plain[1], "(2019)");
        assert!(snap.bibliography_html.contains("<i>New England Journal of Medicine</i>"));
        assert!(!snap.bibliography_plain.contains("<i>"));
        assert_eq!(snap.bibliography_entries_html.len(), 2);
        assert_eq!(snap.bibliography_entries_plain.len(), 2);
        let meta = snap.bibliography_meta.as_ref().expect("bib meta");
        assert!(meta.hangingindent);
        assert_eq!(meta.style_format.indent, 720);

        let mut sample = ZincStylePreviewSample::new("apa", "Mini APA", "en-US", snap.note);
        sample.insert_snapshot(snap);
        assert!(sample.engines.contains_key("citeproc-rs"));
        let serialized = serde_json::to_string(&sample).unwrap();
        let roundtrip: ZincStylePreviewSample = serde_json::from_str(&serialized).unwrap();
        assert_eq!(roundtrip, sample);

        // Invalid style XML is captured gracefully in `error` without panicking.
        let err_snap = zinc_preview_sample("<not-valid-csl", Some("en-US"), &items, &[]);
        assert_eq!(err_snap.engine, "citeproc-rs");
        assert!(err_snap.error.is_some());
        assert!(err_snap.citations_html.is_empty());
    }

    #[test]
    fn zinc_preserves_custom_type_saturates_twips_and_handles_preview_duplicate_ids() {
        // 1. Custom `type` must be preserved in `Reference.custom_type` (not clobbered to "article").
        let custom_item = json!({
            "id": "CUSTOM01",
            "type": "clinical-guideline",
            "title": "Guideline"
        });
        let refr = csl_json_value_to_reference_with_id(&custom_item, "CUSTOM01");
        assert_eq!(refr.custom_type.as_deref(), Some("clinical-guideline"));

        // 2. ZincBibStyleFormat::from_params uses saturating arithmetic on extreme values.
        let extreme = BibliographyParams {
            bibstart: String::new(),
            bibend: String::new(),
            entry_ids: Vec::new(),
            hanging_indent: false,
            second_field_align: Some(SecondFieldAlign::Flush),
            line_spacing: u32::MAX,
            entry_spacing: u32::MAX,
            max_offset: usize::MAX,
        };
        let fmt = ZincBibStyleFormat::from_params(&extreme);
        assert_eq!(fmt.line_spacing, i32::MAX);
        assert_eq!(fmt.entry_spacing, i32::MAX);
        assert_eq!(fmt.indent, i32::MAX);
        assert_eq!(fmt.first_line_indent, -i32::MAX);

        // 3. Default locale cache holds >63 locales without thrashing.
        assert!(DEFAULT_LOCALE_CACHE_CAP >= 128);
        let cache = ZincCiteCache::new();
        for i in 0..70 {
            let xml = format!(
                r#"<?xml version="1.0" encoding="utf-8"?><locale xmlns="http://purl.org/net/xbiblio/csl" version="1.0" xml:lang="en-US"><terms><term name="and">and{i}</term></terms></locale>"#
            );
            assert!(cache.validate_locale_xml(&xml).is_some());
        }
        assert_eq!(cache.stats().1, 70);

        // 4. preview_sample disambiguates duplicate citationIDs so all clusters render.
        let items = vec![sample_article(), sample_book()];
        let dup_clusters = vec![
            ZincDocCitationInput {
                citation_id: "dup".into(),
                note_index: 0,
                unsorted: false,
                items: vec![ZincDocCitationItemInput {
                    id: "ART01".into(),
                    locator: None,
                    label: None,
                    prefix: None,
                    suffix: None,
                    suppress_author: false,
                    author_only: false,
                }],
            },
            ZincDocCitationInput {
                citation_id: "dup".into(),
                note_index: 0,
                unsorted: false,
                items: vec![ZincDocCitationItemInput {
                    id: "BOOK01".into(),
                    locator: None,
                    label: None,
                    prefix: None,
                    suffix: None,
                    suppress_author: false,
                    author_only: false,
                }],
            },
        ];
        let snap = zinc_preview_sample(SAMPLE_APA_STYLE, Some("en-US"), &items, &dup_clusters);
        assert!(snap.error.is_none());
        assert_eq!(snap.citations_plain.len(), 2);
        assert_eq!(snap.citations_plain[0], "(Smith & Jones, 2020)");
        assert_eq!(snap.citations_plain[1], "(Schwartz, 2019)");
    }

    fn style_with_macros(macros: &str, layout: &str) -> String {
        format!(
            r#"<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">{}<citation><layout>{}</layout></citation><bibliography><layout>{}</layout></bibliography></style>"#,
            macros, layout, layout
        )
    }

    #[test]
    fn zinc_recursive_macro_styles_return_errors_not_panics() {
        let self_rec = style_with_macros(
            r#"<macro name="a"><text macro="a"/></macro>"#,
            r#"<text macro="a"/>"#,
        );
        let cycle = style_with_macros(
            r#"<macro name="a"><group><text macro="b"/></group></macro><macro name="b"><choose><if type="book"><text variable="title"/></if><else><text macro="a"/></else></choose></macro>"#,
            r#"<text macro="a"/>"#,
        );
        for style_xml in [self_rec, cycle] {
            for mode in ["citation", "bibliography"] {
                let req = ZincFormatRequest {
                    style_xml: style_xml.clone(),
                    locales: HashMap::new(),
                    lang: String::new(),
                    items: vec![sample_article()],
                    mode: mode.into(),
                    formats: vec!["html".into()],
                };
                let err = zinc_format_items(req).unwrap_err();
                assert!(matches!(err, ZincError::InvalidInput(_)), "{:?}", err);
                assert!(err.to_string().contains("macro recursion"), "{}", err);
            }
            let preview = zinc_preview_items(ZincPreviewRequest {
                style_xml: style_xml.clone(),
                locales: HashMap::new(),
                lang: String::new(),
                items: vec![sample_article()],
            });
            assert!(preview.is_err());
            let snap = zinc_preview_sample(&style_xml, None, &[sample_article()], &[]);
            assert!(snap.error.unwrap().contains("macro recursion"));
        }
    }

    #[test]
    fn zinc_run_panic_safe_converts_panics_to_internal_errors() {
        let res: Result<u32, ZincError> = run_panic_safe(|| panic!("boom {}", 42));
        match res {
            Err(ZincError::Internal(msg)) => assert_eq!(msg, "boom 42"),
            other => panic!("expected Internal error, got {:?}", other),
        }
        let res: Result<u32, ZincError> = run_panic_safe(|| panic!("static boom"));
        assert!(matches!(res, Err(ZincError::Internal(ref m)) if m == "static boom"));
        assert_eq!(run_panic_safe(|| Ok::<_, ZincError>(7)).unwrap(), 7);
    }

    #[test]
    fn zinc_resolve_item_ids_never_collides() {
        let items = vec![
            json!({ "title": "no id 0" }),
            json!({ "id": "item_0", "title": "explicit item_0" }),
            json!({ "id": "  ", "title": "blank id 2" }),
            json!({ "id": "item_2", "title": "explicit item_2" }),
            json!({ "id": "item_2_1" }),
            json!({ "id": 5 }),
            json!({ "id": "dup" }),
            json!({ "id": "dup" }),
        ];
        let ids = resolve_item_ids(&items);
        assert_eq!(
            ids,
            vec!["item_0_1", "item_0", "item_2_2", "item_2", "item_2_1", "5", "dup", "dup"]
        );
    }

    #[test]
    fn zinc_format_items_dedupes_ids_and_keeps_id_less_items() {
        let mut other = sample_book();
        other["id"] = json!("item_1");
        let mut no_id = sample_article();
        no_id.as_object_mut().unwrap().remove("id");
        let mut dup = sample_article();
        dup["title"] = json!("Duplicate that must be ignored");
        // `no_id` sits at index 1 and would get fallback `item_1`, colliding with `other`.
        let req = ZincFormatRequest {
            style_xml: SAMPLE_APA_STYLE.into(),
            locales: HashMap::new(),
            lang: String::new(),
            items: vec![sample_article(), no_id, other, dup],
            mode: "bibliography".into(),
            formats: vec!["text".into()],
        };
        let text = zinc_format_items(req.clone()).unwrap().text.unwrap();
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        assert_eq!(lines.len(), 3, "{}", text);
        assert_eq!(
            text.matches("Enhanced recovery after surgery").count(),
            2,
            "{}",
            text
        );
        assert!(!text.contains("Duplicate that must be ignored"), "{}", text);
        assert!(text.contains("Schwartz"), "{}", text);

        let cite = zinc_format_items(ZincFormatRequest {
            mode: "citation".into(),
            ..req
        })
        .unwrap()
        .text
        .unwrap();
        assert_eq!(cite.matches("Smith").count(), 2, "{}", cite);
    }

    const SAMPLE_DISAMB_STYLE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info>
    <title>Mini Disamb</title>
    <id>http://example.com/mini-disamb</id>
    <updated>2026-01-01T00:00:00Z</updated>
  </info>
  <citation disambiguate-add-year-suffix="true">
    <sort>
      <key variable="author"/>
    </sort>
    <layout prefix="(" suffix=")" delimiter="; ">
      <group delimiter=", ">
        <names variable="author">
          <name form="short" and="symbol"/>
        </names>
        <date variable="issued">
          <date-part name="year"/>
        </date>
      </group>
    </layout>
  </citation>
  <bibliography hanging-indent="true" entry-spacing="0" line-spacing="2">
    <sort>
      <key variable="author"/>
      <key variable="issued"/>
      <key variable="title"/>
    </sort>
    <layout suffix=".">
      <group delimiter=". ">
        <names variable="author">
          <name name-as-sort-order="all"/>
        </names>
        <date variable="issued" prefix="(" suffix=")">
          <date-part name="year"/>
        </date>
        <text variable="title"/>
      </group>
    </layout>
  </bibliography>
</style>"#;

    const SAMPLE_NOTE_IBID_STYLE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
  <info>
    <title>Mini Note Ibid</title>
    <id>http://example.com/mini-note-ibid</id>
    <updated>2026-01-01T00:00:00Z</updated>
  </info>
  <citation>
    <layout delimiter="; " suffix=".">
      <choose>
        <if position="ibid">
          <text value="Ibid"/>
        </if>
        <else-if position="subsequent">
          <group delimiter=", ">
            <names variable="author"><name form="short"/></names>
            <text variable="title"/>
            <text variable="first-reference-note-number" prefix="n "/>
          </group>
        </else-if>
        <else>
          <group delimiter=", ">
            <names variable="author"><name/></names>
            <text variable="title"/>
          </group>
        </else>
      </choose>
    </layout>
  </citation>
  <bibliography>
    <layout suffix=".">
      <text variable="title"/>
    </layout>
  </bibliography>
</style>"#;

    fn make_doc_cite(
        citation_id: &str,
        item_ids: &[&str],
        note_index: u32,
        unsorted: bool,
    ) -> ZincDocCitationInput {
        ZincDocCitationInput {
            citation_id: citation_id.to_owned(),
            note_index,
            unsorted,
            items: item_ids
                .iter()
                .map(|id| ZincDocCitationItemInput {
                    id: (*id).to_owned(),
                    locator: None,
                    label: None,
                    prefix: None,
                    suffix: None,
                    suppress_author: false,
                    author_only: false,
                })
                .collect(),
        }
    }

    fn apply_doc_update(
        rendered: &mut BTreeMap<String, String>,
        removed: &[String],
        update: &ZincDocUpdate,
    ) {
        for id in removed {
            rendered.remove(id);
        }
        for (k, v) in &update.citations {
            rendered.insert(k.clone(), v.clone());
        }
    }

    #[test]
    fn zinc_doc_session_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<ZincDocSession>();
    }

    #[test]
    fn zinc_doc_session_incremental_edits_match_format_doc() {
        let mut all_items: HashMap<String, Value> = HashMap::new();
        all_items.insert("ART01".into(), sample_article());
        all_items.insert("BOOK01".into(), sample_book());

        let c1 = make_doc_cite("c1", &["ART01"], 0, false);
        let open_req = ZincFormatDocRequest {
            style_xml: SAMPLE_DISAMB_STYLE.into(),
            locales: HashMap::new(),
            lang: "en-US".into(),
            citations: vec![c1.clone()],
            items: all_items.clone(),
            uncited: Vec::new(),
            want_bibliography: true,
        };
        let expected_open = zinc_format_doc(open_req.clone()).unwrap();
        let (mut session, open_resp) = ZincDocSession::open(open_req).unwrap();
        assert_eq!(open_resp, expected_open);

        let mut rendered = open_resp.citations;

        // 1. Insert c2 citing a second Smith & Jones 2020 paper -> triggers year suffixes on both c1 and c2.
        let mut art02 = sample_article();
        art02["id"] = json!("ART02");
        art02["title"] = json!("Second paper on surgery");
        all_items.insert("ART02".into(), art02.clone());

        let c2 = make_doc_cite("c2", &["ART02"], 0, false);
        let mut delta_items = HashMap::new();
        delta_items.insert("ART02".into(), art02.clone());
        let order_12 = vec![("c1".to_owned(), 0), ("c2".to_owned(), 0)];
        let upd1 = session
            .update_citation(c2.clone(), &order_12, delta_items, true)
            .unwrap();
        assert!(upd1.citations.contains_key("c1"));
        assert!(upd1.citations.contains_key("c2"));
        apply_doc_update(&mut rendered, &[], &upd1);

        let fresh1 = zinc_format_doc(ZincFormatDocRequest {
            style_xml: SAMPLE_DISAMB_STYLE.into(),
            locales: HashMap::new(),
            lang: "en-US".into(),
            citations: vec![c1.clone(), c2.clone()],
            items: all_items.clone(),
            uncited: Vec::new(),
            want_bibliography: true,
        })
        .unwrap();
        assert_eq!(rendered, fresh1.citations);
        assert_eq!(upd1.bibliography, fresh1.bibliography);

        // 2. Replacing c2 with unchanged content still reports c2, and skips bibliography when false.
        let upd_noop = session
            .update_citation(c2.clone(), &order_12, HashMap::new(), false)
            .unwrap();
        assert_eq!(upd_noop.citations.len(), 1);
        assert_eq!(upd_noop.citations.get("c2"), rendered.get("c2"));
        assert!(upd_noop.bibliography.is_none());

        // 3. Updating ART02's year removes year-suffix disambiguation on both citations.
        let mut art02_2021 = art02;
        art02_2021["issued"] = json!({ "date-parts": [[2021]] });
        all_items.insert("ART02".into(), art02_2021.clone());
        let mut changed_items = HashMap::new();
        changed_items.insert("ART02".into(), art02_2021);
        let upd2 = session.update_items(changed_items, true).unwrap();
        assert!(upd2.citations.contains_key("c1"));
        assert!(upd2.citations.contains_key("c2"));
        apply_doc_update(&mut rendered, &[], &upd2);

        let fresh2 = zinc_format_doc(ZincFormatDocRequest {
            style_xml: SAMPLE_DISAMB_STYLE.into(),
            locales: HashMap::new(),
            lang: "en-US".into(),
            citations: vec![c1.clone(), c2.clone()],
            items: all_items.clone(),
            uncited: Vec::new(),
            want_bibliography: true,
        })
        .unwrap();
        assert_eq!(rendered, fresh2.citations);
        assert_eq!(upd2.bibliography, fresh2.bibliography);

        // 4. Add uncited BOOK01 and verify both update.bibliography and session.bibliography().
        let upd3 = session
            .set_uncited(vec!["BOOK01".to_owned()], true)
            .unwrap();
        apply_doc_update(&mut rendered, &[], &upd3);
        let fresh3 = zinc_format_doc(ZincFormatDocRequest {
            style_xml: SAMPLE_DISAMB_STYLE.into(),
            locales: HashMap::new(),
            lang: "en-US".into(),
            citations: vec![c1.clone(), c2],
            items: all_items.clone(),
            uncited: vec!["BOOK01".to_owned()],
            want_bibliography: true,
        })
        .unwrap();
        assert_eq!(rendered, fresh3.citations);
        assert_eq!(upd3.bibliography, fresh3.bibliography);
        assert_eq!(session.bibliography(), fresh3.bibliography);

        // 5. Remove c2 -> bibliography keeps ART01 (cited) + BOOK01 (uncited) and drops ART02.
        let removed = vec!["c2".to_owned()];
        let upd4 = session
            .remove_citations(&removed, &[("c1".to_owned(), 0)], true)
            .unwrap();
        apply_doc_update(&mut rendered, &removed, &upd4);
        let fresh4 = zinc_format_doc(ZincFormatDocRequest {
            style_xml: SAMPLE_DISAMB_STYLE.into(),
            locales: HashMap::new(),
            lang: "en-US".into(),
            citations: vec![c1],
            items: all_items,
            uncited: vec!["BOOK01".to_owned()],
            want_bibliography: true,
        })
        .unwrap();
        assert_eq!(rendered, fresh4.citations);
        assert_eq!(upd4.bibliography, fresh4.bibliography);
    }

    #[test]
    fn zinc_doc_session_numeric_renumbering_and_note_ibid() {
        let mut items: HashMap<String, Value> = HashMap::new();
        items.insert("ART01".into(), sample_article());
        items.insert("BOOK01".into(), sample_book());

        // Numeric style: inserting at front renumbers existing citations.
        let c1 = make_doc_cite("c1", &["ART01"], 0, false);
        let c2 = make_doc_cite("c2", &["BOOK01"], 0, false);
        let (mut num_session, open_num) = ZincDocSession::open(ZincFormatDocRequest {
            style_xml: SAMPLE_NUMERIC_STYLE.into(),
            locales: HashMap::new(),
            lang: "en-US".into(),
            citations: vec![c1.clone(), c2.clone()],
            items: items.clone(),
            uncited: Vec::new(),
            want_bibliography: true,
        })
        .unwrap();
        let mut num_rendered = open_num.citations;
        let c0 = make_doc_cite("c0", &["BOOK01"], 0, false);
        let num_upd = num_session
            .update_citation(
                c0.clone(),
                &[
                    ("c0".to_owned(), 0),
                    ("c1".to_owned(), 0),
                    ("c2".to_owned(), 0),
                ],
                HashMap::new(),
                true,
            )
            .unwrap();
        apply_doc_update(&mut num_rendered, &[], &num_upd);
        let fresh_num = zinc_format_doc(ZincFormatDocRequest {
            style_xml: SAMPLE_NUMERIC_STYLE.into(),
            locales: HashMap::new(),
            lang: "en-US".into(),
            citations: vec![c0, c1, c2],
            items: items.clone(),
            uncited: Vec::new(),
            want_bibliography: true,
        })
        .unwrap();
        assert_eq!(num_rendered, fresh_num.citations);
        assert_eq!(num_upd.bibliography, fresh_num.bibliography);

        // Note style: inserting between n1 and n2 breaks ibid on n2; removing restores ibid.
        let n1 = make_doc_cite("n1", &["ART01"], 1, false);
        let n2 = make_doc_cite("n2", &["ART01"], 2, false);
        let (mut note_session, open_note) = ZincDocSession::open(ZincFormatDocRequest {
            style_xml: SAMPLE_NOTE_IBID_STYLE.into(),
            locales: HashMap::new(),
            lang: "en-US".into(),
            citations: vec![n1.clone(), n2.clone()],
            items: items.clone(),
            uncited: Vec::new(),
            want_bibliography: false,
        })
        .unwrap();
        assert_eq!(open_note.citations.get("n2").map(String::as_str), Some("Ibid."));
        let mut note_rendered = open_note.citations;

        let n_mid = make_doc_cite("n_mid", &["BOOK01"], 2, false);
        let upd_mid = note_session
            .update_citation(
                n_mid.clone(),
                &[
                    ("n1".to_owned(), 1),
                    ("n_mid".to_owned(), 2),
                    ("n2".to_owned(), 3),
                ],
                HashMap::new(),
                false,
            )
            .unwrap();
        assert!(!upd_mid.citations.contains_key("n1"));
        assert!(upd_mid.citations.contains_key("n_mid"));
        assert!(upd_mid.citations.contains_key("n2"));
        apply_doc_update(&mut note_rendered, &[], &upd_mid);

        let n2_shifted = make_doc_cite("n2", &["ART01"], 3, false);
        let fresh_note_mid = zinc_format_doc(ZincFormatDocRequest {
            style_xml: SAMPLE_NOTE_IBID_STYLE.into(),
            locales: HashMap::new(),
            lang: "en-US".into(),
            citations: vec![n1.clone(), n_mid, n2_shifted],
            items: items.clone(),
            uncited: Vec::new(),
            want_bibliography: false,
        })
        .unwrap();
        assert_eq!(note_rendered, fresh_note_mid.citations);

        let removed_mid = vec!["n_mid".to_owned()];
        let upd_back = note_session
            .remove_citations(
                &removed_mid,
                &[("n1".to_owned(), 1), ("n2".to_owned(), 2)],
                false,
            )
            .unwrap();
        assert!(!upd_back.citations.contains_key("n1"));
        assert_eq!(upd_back.citations.get("n2").map(String::as_str), Some("Ibid."));
        apply_doc_update(&mut note_rendered, &removed_mid, &upd_back);
        let fresh_note_back = zinc_format_doc(ZincFormatDocRequest {
            style_xml: SAMPLE_NOTE_IBID_STYLE.into(),
            locales: HashMap::new(),
            lang: "en-US".into(),
            citations: vec![n1, n2],
            items,
            uncited: Vec::new(),
            want_bibliography: false,
        })
        .unwrap();
        assert_eq!(note_rendered, fresh_note_back.citations);
    }

    #[test]
    fn zinc_doc_session_unsorted_toggle_and_validation_errors() {
        let mut items: HashMap<String, Value> = HashMap::new();
        items.insert("ART01".into(), sample_article());
        items.insert("BOOK01".into(), sample_book());

        // Sorted style: Schwartz comes before Smith when sorted, Smith first when unsorted.
        let c1_sorted = make_doc_cite("c1", &["ART01", "BOOK01"], 0, false);
        let (mut session, open_resp) = ZincDocSession::open(ZincFormatDocRequest {
            style_xml: SAMPLE_DISAMB_STYLE.into(),
            locales: HashMap::new(),
            lang: "en-US".into(),
            citations: vec![c1_sorted.clone()],
            items: items.clone(),
            uncited: Vec::new(),
            want_bibliography: true,
        })
        .unwrap();
        let sorted_html = open_resp.citations["c1"].clone();
        assert!(sorted_html.find("Schwartz").unwrap() < sorted_html.find("Smith").unwrap());

        let c1_unsorted = make_doc_cite("c1", &["ART01", "BOOK01"], 0, true);
        let upd_unsorted = session
            .update_citation(
                c1_unsorted.clone(),
                &[("c1".to_owned(), 0)],
                HashMap::new(),
                true,
            )
            .unwrap();
        let fresh_unsorted = zinc_format_doc(ZincFormatDocRequest {
            style_xml: SAMPLE_DISAMB_STYLE.into(),
            locales: HashMap::new(),
            lang: "en-US".into(),
            citations: vec![c1_unsorted],
            items: items.clone(),
            uncited: Vec::new(),
            want_bibliography: true,
        })
        .unwrap();
        assert_eq!(
            upd_unsorted.citations.get("c1"),
            fresh_unsorted.citations.get("c1")
        );
        let unsorted_html = upd_unsorted.citations["c1"].clone();
        assert!(unsorted_html.find("Smith").unwrap() < unsorted_html.find("Schwartz").unwrap());

        // Toggle back to sorted.
        let upd_resorted = session
            .update_citation(
                c1_sorted.clone(),
                &[("c1".to_owned(), 0)],
                HashMap::new(),
                false,
            )
            .unwrap();
        assert_eq!(upd_resorted.citations.get("c1"), Some(&sorted_html));

        // Validation errors do not poison the session.
        let dup_err = session
            .update_citation(
                c1_sorted.clone(),
                &[("c1".to_owned(), 0), ("c1".to_owned(), 0)],
                HashMap::new(),
                false,
            )
            .unwrap_err();
        assert!(matches!(dup_err, ZincError::InvalidInput(_)));

        let unknown_err = session
            .update_citation(
                c1_sorted,
                &[("c1".to_owned(), 0), ("missing".to_owned(), 0)],
                HashMap::new(),
                false,
            )
            .unwrap_err();
        assert!(matches!(unknown_err, ZincError::InvalidInput(_)));

        // Session remains usable after validation errors.
        assert!(session.bibliography().is_some());
    }
}

#[cfg(test)]
#[path = "zinc_whitespace_tests.rs"]
mod whitespace_tests;

#[cfg(test)]
#[path = "display_leading_space_tests.rs"]
mod display_leading_space_tests;

#[cfg(test)]
#[path = "display_trailing_space_tests.rs"]
mod display_trailing_space_tests;
