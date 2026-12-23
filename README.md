# `citeproc-rs`

A pure-Rust [CSL 1.0.2](https://docs.citationstyles.org/en/stable/specification.html) and
[CSL-M](https://citeproc-js.readthedocs.io/en/latest/csl-m/index.html) citation processor, maintained
as the default citation engine for [Zinc](https://github.com/ABorakati/zinc) - A native port of Zotero to Rust in GPUI.

Forked from [`zotero/citeproc-rs`](https://github.com/zotero/citeproc-rs) (originally by Cormac Relf
and the Corporation for Digital Scholarship). Updated and near 100% effective parity with citeproc-js outputs except where upstream bugs or failures in the CSL test suite exist in js. 

This fork focuses on byte-level compatibility with
Zotero's bundled `citeproc-js`, pure-Rust Unicode and locale handling, and zero-filesystem embedding
across desktop and WebAssembly targets.

- **Pure Rust, zero filesystem access** — compiles on stable Rust for native targets and
  single-threaded `wasm32-unknown-unknown`.
- **63 bundled CSL locales** — embedded via `citeproc-locales` (default `bundled-locales` feature)
  with primary-dialect fallback and optional caller overrides.
- **Pure-Rust Unicode** — locale-aware sorting and case mapping (ICU4X's algorithms over generated
  CLDR tables, see `scripts/unidata`), title/sentence case, and Roman numerals.
- **HTML, Plain text, and RTF output** — including Zotero-compatible `citeproc-js` output queue
  punctuation, flip-flop formatting, and RTF escaping.
- **Three API layers** — a `citeproc-js`-compatible [`Engine`](#high-level-engine-api), a panic-safe
  [`zinc`](#zinc-embedding-facade-and-incremental-sessions) facade with incremental document
  sessions, and the underlying concurrent flat-slot `Processor` (`IrStore`).

## Parity with `citeproc-js`

The goal of this fork is output that is byte-identical to `citeproc-js` as Zotero ships it (Zotero
commit `d569d42f`), except where `citeproc-js` has a clear bug or matching it would break a passing
CSL test-suite case.

| Suite | Result | Notes |
| --- | --- | --- |
| Official CSL styles repo — HTML | **5,556 / 5,728** (97.0%) byte-identical | All 2,867 official styles via `scripts/diff_fuzz.ts --mode styles-repo` |
| Official CSL styles repo — RTF | **5,551 / 5,728** (96.9%) byte-identical | Same 5,728 citation and bibliography jobs |
| Official CSL test suite (`master` `6eefc5b`) | **814 / 845** passing | npm `citeproc-js` passes **813 / 845** |
| Real Microsoft Word (in Zinc) | **84 / 84** exact match | Checked against Zotero's `citeproc-js` across APA, Vancouver, IEEE, Chicago notes, OSCOLA, and Nature |

Every remaining difference on the official CSL styles repository is intentional and documented with
job counts and `citeproc-js` line references in
[`docs/citeproc-js-differences.md`](docs/citeproc-js-differences.md).

## Performance

### Engine benchmarks (vs. `citeproc-js 2.5.0`)

Measured with default features against npm `citeproc-js 2.5.0` across author-date, humanities note, alpha-label, and numeric styles (HTML and RTF outputs):

- **In-process formatting & incremental editing (`N = 150` items/citations, 7 styles):**
  - **Cold open + batch formatting:** **`17.9x` faster GeoMean** (`367.3 ms` vs `7,060.0 ms` aggregate across all 7 styles).
  - **Warm incremental reference edit + bibliography refresh:** **`175.8x` faster GeoMean** (`19.4 ms` vs `1,825.4 ms` aggregate across all 7 styles; `3.4–4.6 ms` on author-date styles, `0.3–0.5 ms` on numeric styles).

| Style (`N = 150`) | `citeproc-js` (Cold) | `citeproc-rs` (Cold) | Cold speedup | `citeproc-rs` (Warm refresh) |
| --- | ---: | ---: | ---: | ---: |
| `apa` (`en-US`, HTML) | 1,094.2 ms | 83.5 ms | **13.1x** | 4.6 ms |
| `chicago-author-date` (`en-US`, HTML) | 1,209.8 ms | 92.8 ms | **13.0x** | 3.4 ms |
| `mhra` (`en-GB`, HTML note) | 3,512.8 ms | 124.5 ms | **28.2x** | 8.9 ms |
| `french-alpha-label` (`fr-FR`, HTML) | 310.0 ms | 15.8 ms | **19.7x** | 1.4 ms |
| `vancouver` (`en-US`, HTML) | 352.1 ms | 18.9 ms | **18.6x** | 0.4 ms |
| `ieee` (`en-US`, HTML) | 311.8 ms | 17.7 ms | **17.6x** | 0.5 ms |
| `transplantation` (`en-US`, RTF) | 269.4 ms | 14.0 ms | **19.2x** | 0.4 ms |
| **Sum / GeoMean (All 7)** | **7,060.0 ms** | **367.3 ms** | **17.9x** | **19.4 ms vs 1,825.4 ms (175.8x)** |

- **End-to-end CLI suite (72 workloads across 11 styles, `N ∈ {30, 100, 250}`):** **`8.8x` faster overall GeoMean** than `citeproc-js 2.5.0` (`10.3x` author-date, `9.9x` alpha-label, `6.9x` numeric — up to `16.1x` on `vancouver` bibliography at `N=30` and `15.8x` on `ieee` bibliography at `N=250`, and `27.8x` humanities note — up to **`49.1x`** on `mhra` citations at `N=250`, `221.4 ms` vs `10,869.1 ms`).

To reproduce on your machine, `cargo bench -p citeproc --bench some` runs the cold open and three warm edits
(change a reference, change a cite, insert and remove a cluster in the middle) on `apa`, `ieee` and `aglc`
with `N = 150`; set `CITEPROC_BENCH_N` to change `N`. Single runs vary by up to about 30%, so compare two or
more runs of each build.

### End-to-end in Microsoft Word (via Zinc)

Measured in [Zinc](https://github.com/ABorakati/zinc)'s Word add-in on a 200-citation document with
120 items (single Windows machine, hidden Word):

- **Formatter time alone** (APA open and refresh): **0.2 s** with `citeproc-rs` vs **1.6 s** with
  `citeproc-js`.
- **End-to-end in Word** (most of the wall-clock time is Word itself; in Vancouver, inserting at the
  start renumbers and rewrites every citation):

| Action | `citeproc-rs` | `citeproc-js` |
| --- | ---: | ---: |
| APA: open and refresh | 4.8 s | 8.3 s |
| APA: change style to Vancouver and back | 19.9 s | 31.5 s |
| APA: insert one citation at the start | 2.7 s | 7.4 s |
| Vancouver: open and refresh | 4.7 s | 6.2 s |
| Vancouver: change style to APA and back | 24.3 s | 31.4 s |
| Vancouver: insert one citation at the start | 9.0 s | 12.8 s |

These are single-machine measurements intended as a guide rather than a formal microbenchmark.

## Usage

Add `citeproc` from git in `Cargo.toml`:

```toml
[dependencies]
citeproc = { git = "https://github.com/ABorakati/citeproc-rs", branch = "main" }

# Optional: read the 63 embedded CSL locale XML files directly
citeproc-locales = { git = "https://github.com/ABorakati/citeproc-rs", branch = "main" }
```

Cargo features on `citeproc`:

- `bundled-locales` (enabled by default) — embeds all 63 official CSL locales via `citeproc-locales`.
- `parallel` (enabled by default on non-`wasm32` targets) — uses Rayon multi-threading in
  `citeproc` and `citeproc-proc` gated by adaptive dirty/size thresholds so small documents and
  single-cite warm edits stay sequential. Automatically excluded on `wasm32-unknown-unknown`, and
  native callers can opt out with `default-features = false, features = ["bundled-locales"]`.

### High-level `Engine` API

`citeproc::Engine` mirrors `citeproc-js`'s `CSL.Engine` (`updateItems`, `processCitationCluster`,
`makeBibliography`, `setOutputFormat`). Passing `None` for the locale fetcher uses
`BundledLocaleFetcher`; pass `ChainedLocaleFetcher` to layer custom locale XMLs over the bundled
ones.

```rust
use citeproc::prelude::Reference;
use citeproc::{CiteInput, ClusterInput, Engine, OutputFormatKind};

fn format_example(style_xml: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut engine = Engine::new(style_xml, Some("en-US"), false, None)?;
    engine.set_output_format(OutputFormatKind::Html); // Html, Plain, or Rtf

    let item: Reference = serde_json::from_str(
        r#"{
            "id": "smith2020",
            "type": "article-journal",
            "title": "Pure-Rust Citation Formatting",
            "author": [{ "family": "Smith", "given": "Jane" }],
            "issued": { "date-parts": [[2020]] }
        }"#,
    )?;
    engine.update_items(vec![item]);

    let cluster = ClusterInput::in_text("c1", vec![CiteInput::new("smith2020")]);
    let res = engine.process_citation_cluster(cluster, &[], &[])?;
    for (_index, text, id) in res.updates {
        println!("{id}: {text}");
    }

    if let Some(bib) = engine.make_bibliography(None) {
        println!("{}{}{}", bib.params.bibstart, bib.entries.concat(), bib.params.bibend);
    }
    Ok(())
}
```

### Zinc embedding facade and incremental sessions

`citeproc::zinc` provides panic-safe, cached entry points designed for embedding in apps, FFI/N-API,
WASM, and word-processor add-ins:

- One-shot formatting: `zinc_format_items`, `zinc_preview_items`, `zinc_format_doc` (and their JSON
  string counterparts `zinc_format_json`, `zinc_preview_json`, `zinc_format_doc_json`), backed by a
  thread-safe bounded LRU cache (`ZincCiteCache`).
- Incremental document editing: `ZincDocSession` keeps a single `Engine` alive across edits
  (`open`, `update_citation`, `remove_citations`, `update_items`, `set_uncited`, `bibliography`) and
  returns only the citations whose rendered text changed.

```rust
use std::collections::HashMap;
use citeproc::{
    ZincDocCitationInput, ZincDocCitationItemInput, ZincDocSession, ZincFormatDocRequest,
};
use serde_json::json;

fn session_example(style_xml: String) -> Result<(), citeproc::ZincError> {
    let mut items = HashMap::new();
    items.insert(
        "smith2020".to_owned(),
        json!({
            "id": "smith2020",
            "type": "book",
            "title": "Citation Systems",
            "author": [{ "family": "Smith", "given": "Jane" }],
            "issued": { "date-parts": [[2020]] }
        }),
    );

    let c1 = ZincDocCitationInput {
        citation_id: "c1".into(),
        note_index: 0,
        unsorted: false,
        items: vec![ZincDocCitationItemInput {
            id: "smith2020".into(),
            locator: Some("42".into()),
            label: Some("page".into()),
            prefix: None,
            suffix: None,
            suppress_author: false,
            author_only: false,
        }],
    };

    let (mut session, initial) = ZincDocSession::open(ZincFormatDocRequest {
        style_xml,
        locales: HashMap::new(),
        lang: "en-US".into(),
        citations: vec![c1],
        items,
        uncited: Vec::new(),
        want_bibliography: true,
    })?;
    println!("initial c1: {}", initial.citations["c1"]);

    // Subsequent edits reuse the live engine and return only changed citations.
    let c2 = ZincDocCitationInput {
        citation_id: "c2".into(),
        note_index: 0,
        unsorted: false,
        items: vec![ZincDocCitationItemInput {
            id: "smith2020".into(),
            locator: Some("99".into()),
            label: Some("page".into()),
            prefix: None,
            suffix: None,
            suppress_author: false,
            author_only: false,
        }],
    };
    let update = session.update_citation(
        c2,
        &[("c1".into(), 0), ("c2".into(), 0)],
        HashMap::new(),
        true,
    )?;
    println!("updated citations: {:?}", update.citations);
    Ok(())
}
```

## Workspace crates

| Crate | Path | Role |
| --- | --- | --- |
| `citeproc` | `crates/citeproc` | Public `Engine`, `zinc` facade / `ZincDocSession`, and low-level `Processor` |
| `csl` | `crates/csl` | CSL 1.0.2 and CSL-M XML parser, locale model, validation types, and precompiled 256-bit `<choose>` condition masks (`CompiledCondSet`) |
| `citeproc-locales` | `crates/locales` | 63 bundled official CSL locale XML files and primary-dialect resolution |
| `citeproc-unicode` | `crates/unicode` | Pure-Rust CLDR collation (with cached `CollationSortKey`), locale-aware case folding, title/sentence case (with non-Turkic ASCII fast paths), and Roman numerals |
| `citeproc-parse` | `crates/parse` | Pure-Rust ports of `citeproc-js` page-range, numeric/locator, raw date/EDTF, and name-particle parsers |
| `citeproc-io` | `crates/io` | CSL-JSON types (`Reference`, `Cite`, `Name`, `DateOrRange`), isolated SIMD escaping/UTF-16/orthography kernels (`crates/io/src/simd.rs`), `SmallVec` `MarkupBuild`, `O(1)` subtree `has_numeric`, and streaming output queue & zero-alloc flip-flopper (HTML, Plain, RTF) |
| `citeproc-db` | `crates/db` | `Send + Sync` incremental database traits (`StyleDatabase`, `LocaleDatabase`, `CiteDatabase`) and locale/style resolution |
| `citeproc-proc` | `crates/proc` | Core CSL evaluation, 4-stage flat-slot concurrent & incremental memoization engine (`IrStore`), O(1) `citation-number` & pre-tokenized `NaturalCmp` sorting, collapsing, move-flattened bibliography IR, and zero-alloc `tree_first_edge` + `FirstEdges`-gated bounded DFA / CSR NFA disambiguation |
| `citeproc-parity` | `crates/parity` | JSONL parity CLI runner comparing `citeproc-rs` against `citeproc-js` |

Upstream crates not part of the active workspace (`crates/wasm`, `crates/tools`) remain in the
repository for reference.

## Building, testing, and parity checks

All active workspace crates build and test on **stable Rust** (CI runs with [Forge](https://github.com/0xtlt/forge) `v0.2.2` via `forge test --fast` and `forge check`):

```sh
# Run unit and integration tests across all workspace crates (parallel enabled by default)
cargo test --workspace

# Verify single-threaded opt-out build cleanly without Rayon
cargo test -p citeproc --no-default-features --features bundled-locales --lib

# Check WebAssembly compilation (Rayon automatically excluded on wasm32)
cargo check -p citeproc --target wasm32-unknown-unknown
```

### Differential fuzzing and styles-repo parity

`citeproc-parity` reads JSONL jobs on `stdin` and writes JSONL results on `stdout` (using bundled
locales by default, or `--locales-dir <path>` with bundled fallback). `scripts/diff_fuzz.ts` drives
it against live `citeproc-js` using [Bun](https://bun.sh/):

```sh
# Build the parity runner binary
cargo build --release -p citeproc-parity

# Seeded adversarial differential fuzzing
bun scripts/diff_fuzz.ts --mode fuzz --count 150 --seed 42

# Sample styles from citation-style-language/styles
bun scripts/diff_fuzz.ts --mode styles-repo --count 100

# Run both suites
bun scripts/diff_fuzz.ts --mode all
```

Run `bun scripts/diff_fuzz.ts --help` for the full list of options (`--binary`, `--citeproc-js`,
`--locales-dir`, `--report`, `--timeout-ms`).

### Checking against the CSL specification

Each statement of the CSL 1.0.2 specification is written as a rule and checked against
`citeproc-rs` and `citeproc-js`. Results are in
[`docs/csl-spec-rules/`](docs/csl-spec-rules/README.md).

```sh
# Spec rules, Z3 proofs (cite positions, disambiguation) and schema validation of every style
python3 scripts/spec/run_all.py   # CITEPROC_JS=path/to/citeproc_commonjs.js adds the citeproc-js comparison

# Bounded model checking of one algorithm against the spec (Kani 0.68)
cargo kani -p citeproc-proc --harness sort_order_matches_spec_tables
```

## Architecture & documentation

- [`docs/design.md`](docs/design.md) — 3-pass compiler + 4-stage flat-slot `IrStore` memoization architecture, SIMD-accelerated streaming `Queue` / `flip_flop` output pipeline, and optimization passes (`CompiledCondSet`, `tree_first_edge` / `FirstEdges`, move-flattened bibliography IR).
- [`docs/disambiguation.md`](docs/disambiguation.md) — Disambiguation model and production lazy `FirstEdges` + bounded DFA / CSR `CachedNfa` implementation.
- [`docs/citeproc-js-differences.md`](docs/citeproc-js-differences.md) — Complete, audited list of intentional differences vs. `citeproc-js`.

## Upstream & license

`citeproc-rs` was originally created by [Cormac Relf](https://github.com/cormacrelf) and the
Corporation for Digital Scholarship in [`zotero/citeproc-rs`](https://github.com/zotero/citeproc-rs).
This repository is an active fork maintained for [Zinc](https://github.com/ABorakati/zinc).

Distributed under the **Mozilla Public License Version 2.0 (MPL-2.0)**. See
[`LICENSE.md`](LICENSE.md) for the full text.
