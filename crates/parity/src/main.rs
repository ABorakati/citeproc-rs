// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::io::{self, BufRead, BufWriter, Write};
use std::panic::{self, AssertUnwindSafe, RefUnwindSafe};
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::{Arc, RwLock};
use std::time::Instant;

use citeproc::engine::{
    BundledLocaleFetcher, ChainedLocaleFetcher, CiteInput, ClusterInput, Engine, EngineError,
    OutputFormatKind,
};
use citeproc::prelude::{LocaleFetchError, LocaleFetcher, Reference};
use citeproc_io::output::markup::FormatOptions;
use csl::{AnyVariable, Atom, CslType, Features, GetAttribute, Lang};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[cfg(all(feature = "rusty-alloc", not(target_arch = "wasm32")))]
#[global_allocator]
static GLOBAL: rusty_alloc_api::RustyAlloc = rusty_alloc_api::RustyAlloc;

struct DirLocaleFetcher {
    locales_dir: PathBuf,
    cache: RwLock<HashMap<String, Option<String>>>,
}

impl RefUnwindSafe for DirLocaleFetcher {}

impl DirLocaleFetcher {
    fn new(locales_dir: PathBuf) -> Self {
        Self {
            locales_dir,
            cache: RwLock::new(HashMap::new()),
        }
    }

    fn load_locale_file(&self, tag: &str) -> Option<String> {
        let filename = format!("locales-{}.xml", tag);
        let path = self.locales_dir.join(&filename);
        match fs::read_to_string(&path) {
            Ok(xml) if citeproc_db::parse_locale_cached(&xml).is_ok() => Some(xml),
            _ => None,
        }
    }
}

impl LocaleFetcher for DirLocaleFetcher {
    fn fetch_string(&self, lang: &Lang) -> Result<Option<String>, LocaleFetchError> {
        let key = lang.to_string();
        if let Ok(guard) = self.cache.read() {
            if let Some(cached) = guard.get(&key) {
                return Ok(cached.clone());
            }
        }

        let mut loaded = self.load_locale_file(&key);
        // Only fall back via `lang_base` when `key` is a bare primary tag without `-`,
        // so region-qualified exact locales (e.g. `en-GB`) are never shadowed by a base
        // dialect file (e.g. `locales-en-US.xml`) in `--locales-dir`.
        if loaded.is_none() && !key.contains('-') {
            if let Some(base) = citeproc::engine::lang_base(&key) {
                if base != key {
                    loaded = self.load_locale_file(base);
                }
            }
        }

        if let Ok(mut guard) = self.cache.write() {
            guard.insert(key, loaded.clone());
        }
        Ok(loaded)
    }
}

fn build_locale_fetcher(locales_dir: Option<PathBuf>) -> Arc<dyn LocaleFetcher> {
    match locales_dir {
        Some(dir) => {
            let dir_fetcher: Arc<dyn LocaleFetcher> = Arc::new(DirLocaleFetcher::new(dir));
            Arc::new(ChainedLocaleFetcher::with_bundled_fallback(dir_fetcher))
        }
        None => Arc::new(BundledLocaleFetcher::new()),
    }
}

#[derive(Deserialize)]
struct JobClusterInput {
    id: String,
    #[serde(rename = "noteIndex", default)]
    note_index: u32,
    #[serde(default)]
    items: Vec<Value>,
}

#[derive(Deserialize)]
struct Job {
    id: String,
    #[serde(default)]
    #[allow(dead_code)]
    corpus: Option<String>,
    style: String,
    #[serde(default)]
    locale: Option<String>,
    #[serde(default)]
    items: Vec<Value>,
    mode: String,
    #[serde(default)]
    clusters: Option<Vec<JobClusterInput>>,
    #[serde(default)]
    uncited: Option<Vec<String>>,
    #[serde(default)]
    format: Option<String>,
}

#[derive(Serialize)]
struct JobResult {
    id: String,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    output: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    ms: u64,
}

/// Matches `oneLine` in Zinc's `tools/csl-parity/engines/citeproc-js.ts`:
/// `String(s ?? "").trim().replace(/\s*\r?\n\s*/g, " ")`.
fn one_line(s: &str) -> String {
    let trimmed = s.trim();
    let mut out = String::with_capacity(trimmed.len());
    let mut chars = trimmed.char_indices().peekable();

    while let Some((start, ch)) = chars.next() {
        if ch.is_whitespace() {
            let mut has_newline = ch == '\n';
            let mut end = start + ch.len_utf8();
            while let Some(&(idx, next_ch)) = chars.peek() {
                if next_ch.is_whitespace() {
                    if next_ch == '\n' {
                        has_newline = true;
                    }
                    end = idx + next_ch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            if has_newline {
                out.push(' ');
            } else {
                out.push_str(&trimmed[start..end]);
            }
        } else {
            out.push(ch);
        }
    }

    out
}

fn json_value_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn json_value_to_bool(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_i64().map(|i| i != 0).unwrap_or(false),
        Value::String(s) => matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "true" | "1" | "yes"
        ),
        _ => false,
    }
}

fn parse_cite_input(val: &Value) -> Result<CiteInput, String> {
    let obj = val
        .as_object()
        .ok_or_else(|| "cluster item must be a JSON object".to_owned())?;
    let id = obj
        .get("id")
        .and_then(json_value_to_string)
        .ok_or_else(|| "cluster item missing `id`".to_owned())?;
    Ok(CiteInput {
        id,
        locator: obj.get("locator").and_then(json_value_to_string),
        label: obj.get("label").and_then(json_value_to_string),
        prefix: obj.get("prefix").and_then(json_value_to_string),
        suffix: obj.get("suffix").and_then(json_value_to_string),
        suppress_author: obj
            .get("suppress-author")
            .map(json_value_to_bool)
            .unwrap_or(false),
        author_only: obj
            .get("author-only")
            .map(json_value_to_bool)
            .unwrap_or(false),
    })
}

fn normalize_csl_json_value(val: &Value, forced_id: &str) -> Value {
    let features = Features::default();
    let mut obj = match val.as_object() {
        Some(m) => m.clone(),
        None => serde_json::Map::new(),
    };

    obj.insert("id".to_owned(), Value::String(forced_id.to_owned()));

    // Preserve unknown/custom `type` strings so `citeproc-io` populates `Reference.custom_type`
    // instead of clobbering them to `"article"`. Only remove explicit `null`.
    if matches!(obj.get("type"), Some(Value::Null)) {
        obj.remove("type");
    }

    let keys: Vec<String> = obj.keys().cloned().collect();
    for k in keys {
        if k == "id" || k == "type" {
            continue;
        }
        if matches!(obj.get(&k), Some(Value::Null)) {
            obj.remove(&k);
            continue;
        }
        if let Ok(var) = AnyVariable::get_attr(&k, &features) {
            match var {
                AnyVariable::Ordinary(_) => {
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
                AnyVariable::Number(_) => {
                    if let Some(Value::Bool(b)) = obj.get(&k) {
                        obj.insert(k, Value::String(b.to_string()));
                    }
                }
                _ => {}
            }
        }
    }

    Value::Object(obj)
}

/// Resiliently deserializes a CSL-JSON item into a `Reference`, tolerating empty/unknown
/// `type` values, `null` fields, numeric ordinary fields, and individual malformed fields
/// without aborting the entire job.
fn parse_csl_json_item(val: &Value, idx: usize) -> Reference {
    if let Ok(refr) = serde_json::from_value::<Reference>(val.clone()) {
        return refr;
    }

    let id = val
        .get("id")
        .and_then(|v| match v {
            Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .unwrap_or_else(|| format!("item-{}", idx));

    // Try direct deserialization after ensuring `id` is present so valid items without
    // a string `id` still preserve `custom_type` and custom fields directly.
    if let Some(obj) = val.as_object() {
        let mut with_id = obj.clone();
        with_id.insert("id".to_owned(), Value::String(id.clone()));
        if let Ok(refr) = serde_json::from_value::<Reference>(Value::Object(with_id)) {
            return refr;
        }
    }

    let normalized = normalize_csl_json_value(val, &id);
    if let Ok(refr) = serde_json::from_value::<Reference>(normalized.clone()) {
        return refr;
    }

    // Field-by-field fallback so one malformed field never discards the rest of the item.
    if let Value::Object(map) = normalized {
        let mut safe_map = serde_json::Map::new();
        safe_map.insert("id".to_owned(), Value::String(id.clone()));
        if let Some(ty) = map.get("type") {
            safe_map.insert("type".to_owned(), ty.clone());
        }
        for (k, v) in map {
            if k == "id" || k == "type" {
                continue;
            }
            let mut probe = serde_json::Map::new();
            probe.insert("id".to_owned(), Value::String(id.clone()));
            probe.insert(k.clone(), v.clone());
            if serde_json::from_value::<Reference>(Value::Object(probe)).is_ok() {
                safe_map.insert(k, v);
            }
        }
        if let Ok(refr) = serde_json::from_value::<Reference>(Value::Object(safe_map)) {
            return refr;
        }
    }

    Reference::empty(Atom::from(id.as_str()), CslType::Article)
}

fn all_cluster_ids_unique_and_nonempty(clusters: &[JobClusterInput]) -> bool {
    let mut seen: HashSet<&str> = HashSet::with_capacity(clusters.len());
    for c in clusters {
        let trimmed = c.id.trim();
        if trimmed.is_empty() || trimmed != c.id || !seen.insert(trimmed) {
            return false;
        }
    }
    true
}

fn parse_job_clusters(clusters: &[JobClusterInput]) -> Result<Vec<ClusterInput>, String> {
    let mut out = Vec::with_capacity(clusters.len());
    for (c_idx, c) in clusters.iter().enumerate() {
        let mut cite_inputs = Vec::with_capacity(c.items.len());
        for (i_idx, item_val) in c.items.iter().enumerate() {
            let cite = parse_cite_input(item_val)
                .map_err(|e| format!("cluster[{}].items[{}] parse error: {}", c_idx, i_idx, e))?;
            cite_inputs.push(cite);
        }
        out.push(ClusterInput::new(
            Some(c.id.clone()),
            cite_inputs,
            c.note_index,
        ));
    }
    Ok(out)
}

/// Processes clusters sequentially in document order via `Engine::process_citation_cluster`,
/// used as a fallback when a job contains duplicate or empty cluster IDs.
fn process_clusters_sequential(
    engine: &mut Engine,
    clusters: &[JobClusterInput],
) -> Result<Vec<String>, String> {
    let mut pre: Vec<(String, u32)> = Vec::with_capacity(clusters.len());
    let mut latest: HashMap<String, String> = HashMap::with_capacity(clusters.len());

    for (c_idx, c) in clusters.iter().enumerate() {
        let mut cite_inputs = Vec::with_capacity(c.items.len());
        for (i_idx, item_val) in c.items.iter().enumerate() {
            let cite = parse_cite_input(item_val)
                .map_err(|e| format!("cluster[{}].items[{}] parse error: {}", c_idx, i_idx, e))?;
            cite_inputs.push(cite);
        }

        let cluster = ClusterInput::new(Some(c.id.clone()), cite_inputs, c.note_index);
        let res = engine
            .process_citation_cluster(cluster, &pre, &[])
            .map_err(|e| format!("cluster[{}] error: {}", c_idx, e))?;

        for (_idx, text, id) in res.updates {
            latest.insert(id, text);
        }
        pre.push((c.id.clone(), c.note_index));
    }

    Ok(clusters
        .iter()
        .map(|c| one_line(latest.get(&c.id).map(String::as_str).unwrap_or("")))
        .collect())
}

/// Processes clusters in document order. When all cluster IDs are unique and non-empty
/// (whole-document final state), uses single-shot `Engine::rebuild_processor_state` to avoid
/// O(N) redundant Salsa recomputations; falls back to sequential `process_citation_cluster`
/// if duplicate or empty cluster IDs are present.
fn process_clusters(
    engine: &mut Engine,
    clusters: &[JobClusterInput],
) -> Result<Vec<String>, String> {
    if clusters.is_empty() {
        return Ok(Vec::new());
    }
    if all_cluster_ids_unique_and_nonempty(clusters) {
        let cluster_inputs = parse_job_clusters(clusters)?;
        let rebuilt = engine
            .rebuild_processor_state(cluster_inputs, None)
            .map_err(|e| format!("cluster rebuild error: {}", e))?;
        return Ok(rebuilt
            .into_iter()
            .map(|(_id, _note, text)| one_line(&text))
            .collect());
    }
    process_clusters_sequential(engine, clusters)
}

fn run_job(job: &Job, fetcher: &Arc<dyn LocaleFetcher>) -> Result<String, String> {
    let format = OutputFormatKind::from_str(job.format.as_deref().unwrap_or("html"))
        .map_err(|e| e.to_string())?;

    // Match citeproc-js `new CSL.Engine(sys, style, job.locale ?? "en-US", false)`:
    // use `job.locale` as default only when the style does not set `default-locale`,
    // and fall back to en-US if `job.locale` is not a recognized BCP-47 tag.
    let mut engine = match Engine::new(
        &job.style,
        job.locale.as_deref(),
        false,
        Some(Arc::clone(fetcher)),
    ) {
        Ok(e) => e,
        Err(EngineError::InvalidLocale(_)) => {
            Engine::new(&job.style, None, false, Some(Arc::clone(fetcher)))
                .map_err(|e| format!("style parse error: {}", e))?
        }
        Err(e) => return Err(format!("style parse error: {}", e)),
    };

    engine.set_output_format(format);
    engine.set_format_options(FormatOptions::test_suite());

    let refs: Vec<Reference> = job
        .items
        .iter()
        .enumerate()
        .map(|(idx, val)| parse_csl_json_item(val, idx))
        .collect();
    engine.update_items(refs);

    let clusters = job.clusters.as_deref().unwrap_or(&[]);

    match job.mode.as_str() {
        "citation" => {
            let lines = process_clusters(&mut engine, clusters)?;
            Ok(lines.join("\n"))
        }
        "bibliography" => {
            if !clusters.is_empty() {
                if all_cluster_ids_unique_and_nonempty(clusters) {
                    let cluster_inputs = parse_job_clusters(clusters)?;
                    engine
                        .set_clusters(cluster_inputs, job.uncited.as_deref())
                        .map_err(|e| format!("cluster rebuild error: {}", e))?;
                } else {
                    process_clusters_sequential(&mut engine, clusters)?;
                    if let Some(ref uncited) = job.uncited {
                        engine.update_uncited_items(uncited);
                    }
                }
            } else if let Some(ref uncited) = job.uncited {
                engine.update_uncited_items(uncited);
            }
            match engine.make_bibliography(None) {
                None => Ok(String::new()),
                Some(bib) => {
                    let lines: Vec<String> =
                        bib.entries.iter().map(|entry| one_line(entry)).collect();
                    Ok(lines.join("\n"))
                }
            }
        }
        other => Err(format!("unknown mode: {}", other)),
    }
}

fn parse_locales_dir() -> Option<PathBuf> {
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--locales-dir" {
            if let Some(dir) = args.next() {
                if !dir.is_empty() {
                    return Some(PathBuf::from(dir));
                }
            }
        } else if let Some(dir) = arg.strip_prefix("--locales-dir=") {
            if !dir.is_empty() {
                return Some(PathBuf::from(dir));
            }
        }
    }

    if let Ok(dir) = env::var("CSL_LOCALES_DIR") {
        if !dir.is_empty() {
            return Some(PathBuf::from(dir));
        }
    }

    None
}

fn panic_payload_to_string(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".to_owned()
    }
}

fn main() {
    let locales_dir = parse_locales_dir();
    let fetcher = build_locale_fetcher(locales_dir);

    // Suppress default panic output to stderr since panics are caught per-job and reported in JSONL.
    panic::set_hook(Box::new(|_| {}));

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut writer = BufWriter::new(stdout.lock());

    for line_res in stdin.lock().lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(e) => {
                let _ = writeln!(io::stderr(), "stdin read error: {}", e);
                break;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let t0 = Instant::now();
        let job: Job = match serde_json::from_str(trimmed) {
            Ok(j) => j,
            Err(e) => {
                let fallback_id = serde_json::from_str::<Value>(trimmed)
                    .ok()
                    .and_then(|v| v.get("id").and_then(|id| id.as_str()).map(String::from))
                    .unwrap_or_default();
                let res = JobResult {
                    id: fallback_id,
                    ok: false,
                    output: None,
                    error: Some(format!("job JSON parse error: {}", e)),
                    ms: t0.elapsed().as_millis() as u64,
                };
                if let Ok(json) = serde_json::to_string(&res) {
                    let _ = writeln!(writer, "{}", json);
                    let _ = writer.flush();
                }
                continue;
            }
        };

        let outcome = panic::catch_unwind(AssertUnwindSafe(|| run_job(&job, &fetcher)));
        let ms = t0.elapsed().as_millis() as u64;

        let res = match outcome {
            Ok(Ok(output)) => JobResult {
                id: job.id,
                ok: true,
                output: Some(output),
                error: None,
                ms,
            },
            Ok(Err(error)) => JobResult {
                id: job.id,
                ok: false,
                output: None,
                error: Some(error),
                ms,
            },
            Err(payload) => JobResult {
                id: job.id,
                ok: false,
                output: None,
                error: Some(format!("panic: {}", panic_payload_to_string(payload))),
                ms,
            },
        };

        if let Ok(json) = serde_json::to_string(&res) {
            let _ = writeln!(writer, "{}", json);
            let _ = writer.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SIMPLE_STYLE: &str = r#"<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation>
    <layout prefix="(" suffix=")" delimiter="; ">
      <group delimiter=", ">
        <names variable="author">
          <name form="short" and="text"/>
        </names>
        <date variable="issued">
          <date-part name="year"/>
        </date>
        <group delimiter=" ">
          <label variable="locator" form="short"/>
          <text variable="locator"/>
        </group>
      </group>
    </layout>
  </citation>
  <bibliography>
    <layout suffix=".">
      <group delimiter=". ">
        <names variable="author">
          <name and="text"/>
        </names>
        <text variable="title"/>
      </group>
    </layout>
  </bibliography>
</style>"#;

    const NOTE_STYLE_NO_BIB: &str = r#"<style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
  <citation>
    <layout suffix=".">
      <text variable="title"/>
    </layout>
  </citation>
</style>"#;

    #[test]
    fn test_one_line() {
        assert_eq!(one_line("  hello\n  world  "), "hello world");
        assert_eq!(one_line("a\r\n\r\nb"), "a b");
        assert_eq!(one_line("a  b\n  c"), "a  b c");
        assert_eq!(one_line(""), "");
    }

    #[test]
    fn test_bundled_non_english_locales() {
        let fetcher = build_locale_fetcher(None);
        let item = json!({
            "id": "ITEM-1",
            "type": "book",
            "title": "Test",
            "author": [
                { "family": "Dupont", "given": "Jean" },
                { "family": "Martin", "given": "Luc" }
            ],
            "issued": { "date-parts": [[2020]] }
        });

        let fr_job = Job {
            id: "fr-test".into(),
            corpus: None,
            style: SIMPLE_STYLE.into(),
            locale: Some("fr-FR".into()),
            items: vec![item.clone()],
            mode: "citation".into(),
            clusters: Some(vec![JobClusterInput {
                id: "c1".into(),
                note_index: 0,
                items: vec![json!({ "id": "ITEM-1" })],
            }]),
            uncited: None,
            format: Some("html".into()),
        };
        let fr_out = run_job(&fr_job, &fetcher).unwrap();
        assert!(
            fr_out.contains("et"),
            "expected French 'et' term, got: {}",
            fr_out
        );

        let de_job = Job {
            locale: Some("de-DE".into()),
            ..fr_job
        };
        let de_out = run_job(&de_job, &fetcher).unwrap();
        assert!(
            de_out.contains("und"),
            "expected German 'und' term, got: {}",
            de_out
        );
    }

    #[test]
    fn test_bibliography_html_wrapping_and_no_bib_style() {
        let fetcher = build_locale_fetcher(None);
        let item = json!({
            "id": "ITEM-1",
            "type": "book",
            "title": "Alpha",
            "author": [{ "family": "Smith", "given": "Jane" }]
        });

        let html_job = Job {
            id: "bib-html".into(),
            corpus: None,
            style: SIMPLE_STYLE.into(),
            locale: Some("en-US".into()),
            items: vec![item.clone()],
            mode: "bibliography".into(),
            clusters: None,
            uncited: None,
            format: Some("html".into()),
        };
        let html_out = run_job(&html_job, &fetcher).unwrap();
        assert!(
            html_out.starts_with("<div class=\"csl-entry\">") && html_out.ends_with("</div>"),
            "expected csl-entry wrapper in HTML bibliography, got: {}",
            html_out
        );

        let text_job = Job {
            format: Some("text".into()),
            ..html_job
        };
        let text_out = run_job(&text_job, &fetcher).unwrap();
        assert!(!text_out.contains("<div"));

        let no_bib_job = Job {
            id: "no-bib".into(),
            corpus: None,
            style: NOTE_STYLE_NO_BIB.into(),
            locale: Some("en-US".into()),
            items: vec![item],
            mode: "bibliography".into(),
            clusters: None,
            uncited: None,
            format: Some("html".into()),
        };
        assert_eq!(run_job(&no_bib_job, &fetcher).unwrap(), "");
    }

    #[test]
    fn test_out_of_order_note_indices_forgiving() {
        let fetcher = build_locale_fetcher(None);
        let job = Job {
            id: "note-order".into(),
            corpus: None,
            style: NOTE_STYLE_NO_BIB.into(),
            locale: Some("en-US".into()),
            items: vec![
                json!({ "id": "A", "type": "book", "title": "First" }),
                json!({ "id": "B", "type": "book", "title": "Second" }),
                json!({ "id": "C", "type": "book", "title": "Third" }),
            ],
            mode: "citation".into(),
            clusters: Some(vec![
                JobClusterInput {
                    id: "c1".into(),
                    note_index: 1,
                    items: vec![json!({ "id": "A" })],
                },
                JobClusterInput {
                    id: "c2".into(),
                    note_index: 3,
                    items: vec![json!({ "id": "B" })],
                },
                JobClusterInput {
                    id: "c3".into(),
                    note_index: 2,
                    items: vec![json!({ "id": "C" })],
                },
            ]),
            uncited: None,
            format: Some("html".into()),
        };
        let out = run_job(&job, &fetcher).unwrap();
        assert_eq!(out, "First.\nSecond.\nThird.");
    }

    #[test]
    fn test_resilient_csl_json_and_cluster_item_fields() {
        let fetcher = build_locale_fetcher(None);
        // Empty type, null field, numeric ordinary field, and malformed date field should not abort.
        let weird_item = json!({
            "id": "ITEM-W",
            "type": "",
            "title": 42,
            "publisher": null,
            "author": [{ "family": "Doe", "given": "Alex" }],
            "issued": { "date-parts": [[2021]] },
            "accessed": { "date-parts": [["not-a-year"]] }
        });
        let refr = parse_csl_json_item(&weird_item, 0);
        assert_eq!(refr.id.as_ref(), "ITEM-W");

        let job = Job {
            id: "cluster-fields".into(),
            corpus: None,
            style: SIMPLE_STYLE.into(),
            locale: Some("en-US".into()),
            items: vec![weird_item],
            mode: "citation".into(),
            clusters: Some(vec![JobClusterInput {
                id: "c1".into(),
                note_index: 0,
                items: vec![json!({
                    "id": "ITEM-W",
                    "locator": 15,
                    "label": "page",
                    "prefix": "see ",
                    "suffix": " passim",
                    "suppress-author": true
                })],
            }]),
            uncited: None,
            format: Some("html".into()),
        };
        let out = run_job(&job, &fetcher).unwrap();
        assert_eq!(out, "(see 2021, p. 15 passim)");
    }

    #[test]
    fn test_chained_locale_fetcher_override_and_fallback() {
        let dir = env::temp_dir().join(format!(
            "citeproc_parity_locale_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let custom_en = r#"<?xml version="1.0" encoding="utf-8"?>
<locale xmlns="http://purl.org/net/xbiblio/csl" version="1.0" xml:lang="en-US">
  <terms><term name="and">OVERRIDE_AND</term></terms>
</locale>"#;
        let custom_fr = r#"<?xml version="1.0" encoding="utf-8"?>
<locale xmlns="http://purl.org/net/xbiblio/csl" version="1.0" xml:lang="fr-FR">
  <terms><term name="and">OVERRIDE_FR_ET</term></terms>
</locale>"#;
        fs::write(dir.join("locales-en-US.xml"), custom_en).unwrap();
        fs::write(dir.join("locales-fr-FR.xml"), custom_fr).unwrap();

        let fetcher = build_locale_fetcher(Some(dir.clone()));

        // Override directory takes precedence for en-US.
        let en = fetcher.fetch_string(&Lang::en_us()).unwrap().unwrap();
        assert!(en.contains("OVERRIDE_AND"));

        // Bare primary tag "fr" falls back to locales-fr-FR.xml in --locales-dir.
        let fr_bare = fetcher
            .fetch_string(&Lang::from_str("fr").unwrap())
            .unwrap()
            .unwrap();
        assert!(fr_bare.contains("OVERRIDE_FR_ET"));

        // Region-qualified en-GB must NOT be shadowed by locales-en-US.xml in --locales-dir.
        let en_gb = fetcher
            .fetch_string(&Lang::from_str("en-GB").unwrap())
            .unwrap()
            .unwrap();
        assert!(!en_gb.contains("OVERRIDE_AND"));
        assert!(en_gb.contains("xml:lang=\"en-GB\""));

        // Missing locale in override dir falls back cleanly to bundled 63 CSL 1.0.2 locales.
        let de = fetcher
            .fetch_string(&Lang::from_str("de-DE").unwrap())
            .unwrap()
            .unwrap();
        let de_locale = csl::Locale::parse(&de).expect("bundled de-DE locale must parse");
        assert_eq!(de_locale.lang, Some(Lang::from_str("de-DE").unwrap()));
        assert_eq!(
            de_locale
                .simple_terms
                .get(&csl::SimpleTermSelector::Misc(
                    csl::MiscTerm::And,
                    csl::TermFormExtended::Long
                ))
                .map(|t| t.singular()),
            Some("und")
        );
        assert_eq!(
            de_locale
                .simple_terms
                .get(&csl::SimpleTermSelector::Misc(
                    csl::MiscTerm::Ibid,
                    csl::TermFormExtended::Long
                ))
                .map(|t| t.singular()),
            Some("ebd.")
        );
        assert!(
            de_locale
                .dates
                .get(&csl::DateForm::Text)
                .map_or(false, |d| !d.date_parts.is_empty()),
            "bundled de-DE locale must define text date format"
        );
        assert!(
            de_locale
                .dates
                .get(&csl::DateForm::Numeric)
                .map_or(false, |d| !d.date_parts.is_empty()),
            "bundled de-DE locale must define numeric date format"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_parse_csl_json_item_preserves_custom_type() {
        let item = json!({
            "id": "CUSTOM-1",
            "type": "clinical-guideline",
            "title": 123,
            "publisher": null
        });
        let refr = parse_csl_json_item(&item, 0);
        assert_eq!(refr.id.as_ref(), "CUSTOM-1");
        assert_eq!(refr.custom_type.as_deref(), Some("clinical-guideline"));
    }

    #[test]
    fn test_batch_matches_sequential_for_citations_and_bibliography() {
        let disamb_style = r#"<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation disambiguate-add-year-suffix="true">
    <layout prefix="(" suffix=")" delimiter="; ">
      <group delimiter=", ">
        <names variable="author"><name form="short"/></names>
        <group>
          <date variable="issued"><date-part name="year"/></date>
          <text variable="year-suffix"/>
        </group>
      </group>
    </layout>
  </citation>
  <bibliography>
    <sort>
      <key variable="author"/>
      <key variable="issued"/>
      <key variable="title"/>
    </sort>
    <layout suffix=".">
      <group delimiter=". ">
        <names variable="author"><name/></names>
        <group>
          <date variable="issued"><date-part name="year"/></date>
          <text variable="year-suffix"/>
        </group>
        <text variable="title"/>
      </group>
    </layout>
  </bibliography>
</style>"#;

        let fetcher = build_locale_fetcher(None);
        let items = vec![
            json!({
                "id": "A",
                "type": "book",
                "title": "Alpha",
                "author": [{ "family": "Smith", "given": "Jane" }],
                "issued": { "date-parts": [[2020]] }
            }),
            json!({
                "id": "B",
                "type": "book",
                "title": "Beta",
                "author": [{ "family": "Smith", "given": "Jane" }],
                "issued": { "date-parts": [[2020]] }
            }),
            json!({
                "id": "C",
                "type": "book",
                "title": "Gamma",
                "author": [{ "family": "Jones", "given": "Alan" }],
                "issued": { "date-parts": [[2021]] }
            }),
        ];

        let clusters = vec![
            JobClusterInput {
                id: "c1".into(),
                note_index: 0,
                items: vec![json!({ "id": "B" })],
            },
            JobClusterInput {
                id: "c2".into(),
                note_index: 0,
                items: vec![json!({ "id": "A" }), json!({ "id": "B" })],
            },
        ];

        let refs: Vec<Reference> = items
            .iter()
            .enumerate()
            .map(|(i, v)| parse_csl_json_item(v, i))
            .collect();

        let mut eng_batch =
            Engine::new(disamb_style, Some("en-US"), false, Some(Arc::clone(&fetcher))).unwrap();
        eng_batch.set_format_options(FormatOptions::test_suite());
        eng_batch.update_items(refs.clone());
        let batch_cites = process_clusters(&mut eng_batch, &clusters).unwrap();

        let mut eng_seq =
            Engine::new(disamb_style, Some("en-US"), false, Some(Arc::clone(&fetcher))).unwrap();
        eng_seq.set_format_options(FormatOptions::test_suite());
        eng_seq.update_items(refs.clone());
        let seq_cites = process_clusters_sequential(&mut eng_seq, &clusters).unwrap();

        assert_eq!(batch_cites, seq_cites);
        assert_eq!(batch_cites, vec!["(Smith, 2020b)", "(Smith, 2020a; Smith, 2020b)"]);

        // Bibliography mode with uncited item C: batch set_clusters vs sequential
        let mut eng_bib_batch =
            Engine::new(disamb_style, Some("en-US"), false, Some(Arc::clone(&fetcher))).unwrap();
        eng_bib_batch.set_format_options(FormatOptions::test_suite());
        eng_bib_batch.update_items(refs.clone());
        eng_bib_batch
            .set_clusters(parse_job_clusters(&clusters).unwrap(), Some(&["C".into()]))
            .unwrap();
        let bib_batch = eng_bib_batch.make_bibliography(None).unwrap();

        let mut eng_bib_seq =
            Engine::new(disamb_style, Some("en-US"), false, Some(Arc::clone(&fetcher))).unwrap();
        eng_bib_seq.set_format_options(FormatOptions::test_suite());
        eng_bib_seq.update_items(refs);
        process_clusters_sequential(&mut eng_bib_seq, &clusters).unwrap();
        eng_bib_seq.update_uncited_items(&["C".into()]);
        let bib_seq = eng_bib_seq.make_bibliography(None).unwrap();

        assert_eq!(bib_batch.entries, bib_seq.entries);
        assert_eq!(bib_batch.params.entry_ids, bib_seq.params.entry_ids);

        // Duplicate cluster IDs fall back to sequential path cleanly
        let dup_clusters = vec![
            JobClusterInput {
                id: "dup".into(),
                note_index: 0,
                items: vec![json!({ "id": "A" })],
            },
            JobClusterInput {
                id: "dup".into(),
                note_index: 0,
                items: vec![json!({ "id": "C" })],
            },
        ];
        assert!(!all_cluster_ids_unique_and_nonempty(&dup_clusters));
        let job = Job {
            id: "dup-test".into(),
            corpus: None,
            style: SIMPLE_STYLE.into(),
            locale: Some("en-US".into()),
            items,
            mode: "citation".into(),
            clusters: Some(dup_clusters),
            uncited: None,
            format: Some("html".into()),
        };
        let dup_out = run_job(&job, &fetcher).unwrap();
        assert!(!dup_out.is_empty());
    }
}
