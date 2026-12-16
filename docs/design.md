## Design

### 3-pass compiler (maybe even 4!)

In order to support parallel processing of a large document with many cites, 
the processing is split into many passes.

#### Pass 1: Cite to IR ('Intermediate Representation').

This computes every piece of output, but represents it as a tree where branches 
can be either unambiguous rendered text, or a possible point of ambiguity to be 
resolved in pass 2. These ambiguous nodes include the rendered version of 
themselves so that two IRs can be compared for 'output equality', and a 
reference to the rendering element that produced them and any other state 
required to recompute. Because Pass 1 requires no coordination between 
different cites, it is embarrassingly parallel.

#### Pass 2: Resolve ambiguities in 4 stages (according to the spec).

Compare IRs, and produce new ones based on the old ones (cheaply; most of the 
IR tree is unambiguous and reusable, and any potentially ambiguous parts not 
involved in a disambiguation transform can be returned verbatim) with 
increasing levels of disambiguation.

#### Pass 3 Flatten each IR.

This is cheap, really only a few hundred instructions per cite to pull the 
already-rendered content out into its final output form. ("Flatten" may not 
produce a single string, it just removes the IR's tree structure. Output 
formats may themselves be tree-structured.)

#### Potential optimisations

There is potential for a "Pass 0", before the rest, which would optimise a 
Style tree before it meets any particular cite. It helps to think of CSL as a 
low-powered, non-Turing-complete programming language which cannot set 
variables or recurse, and `citeproc` as an optimising compiler. Most compiler 
authors would be thrilled to find out those were the restrictions!

You could optimise by by macro-inlining, constant-propagating a common variable 
and running conditional branch elimination (CBE). While in regular compilers, 
such an optimisation flow is expensive due to the contextual interaction 
between inlined code and a call site, and its superlinear impact on analysing 
the resulting larger function, there is no such interaction in CSL and little 
rewriting is necessary; the contents of an unconditional `if` branch can simply 
be taken by reference without affecting correctness, and it would only incur a 
duplication (space) cost if any child elements are changed. (You would probably 
need everything in an `Rc` or `Arc` to make it work.) I would expect the cost 
of optimising a style for a concrete type not to greatly exceed the cost of 
running a single un-optimised IR generation, and for the cost to be recouped 
reasonably quickly, within normal document sizes. Optimised ASTs would be 
cached for long-lived Drivers, and optimisation could be avoided on a heuristic 
(like `cites_of_type(type).count() < 5`). If it turns out to be slow, the 
optimization could be pruned to serve only the most common cases, like macros 
with only a single `<choose>` that reduces to a single branch.

The most cost-effective variable to run this on would be `type`:

* A document typically contains a small number of distinct types (like 
  `legal_case` + `legislation` + `article-journal`), and the total time 
  optimising is bounded to the number of types that exist.
* Types are mutually exclusive, so propagating one as `true` allows propagating 
  all of the other types as `false` at the same time, so you actually get ~20 
  constants, not just one.
* The `type` variable is frequently matched against in the archetypal CSL 
  authoring mode, in which macros pretty much all try to be generic and start 
  with long set of `<if/else-if type="...">`s, and are then called from 
  multiple branches of other `choose` blocks which are already performing this 
  check.

```xml
<!-- Note that this would be a confusing, difficult to maintain and yet
     fairly typical CSL style. It isn't easy to write it better. If you can do 
     better, you should! Here, merging the two conditional blocks together 
     would make much more sense when you read it back later. -->
<macro name="GenericMacro">
  <!-- Often, these use a different set of type matches than the call sites -->
  <choose>
    <if type="bbb">
      <text variable="variable-for-bbb" />
    </if>
    <else-if type="aaa ccc ddd" match="any">
      <text value="for any matched type" />
      <choose>
        <!-- This condition matcher can be simplified under the "all" 
             scheme -->
        <if type="aaa" variable="some-other-variable" match="all">
          <text variable="variable-for-normal-case" />
        </if>
      </choose>
    </else-if>
  </choose>
</macro>
...
<choose>
  <if type="aaa bbb ccc" match="any">
    <text macro="GenericMacro" />
  </if>
  <else-if type="ddd">
    <text macro="GenericMacro" prefix="(specialisation for ddd " suffix=")" />
  </else-if>
</choose>
```

Let's say your document has references to type `aaa`. An optimal style 
structure specialised for `aaa` would look something like this:

```xml
<text value="for any matched type" />
<choose>
  <if variable="some-other-variable">
    <text variable="variable-for-normal-case" />
  </if>
</choose>
```

Such a style would save:

* Macro lookup, macro recursion avoidance
* Multiple sequence folds (macros and branches can contain multiple child 
  elements that need to be merged)
* The overhead of two choose blocks, either of which in general might be long 
  chains of `else-if` with many conditions to match against

You could construct a specialised style in this case by:

```xml
<!-- Inlining (using <seq> to represent <group> without its delimiter or 
     variable-collapsing semantics just for demonstration, because this 
     wouldn't be transformed at the XML level, it would happen internally): -->
<choose>
  <if type="aaa bbb ccc" match="any"> <!-- constant = true -->
    <seq>
      <choose>
        <if type="bbb"> <!-- constant = false; sever branch -->
            <text variable="variable-for-bbb" />
        </if>
        <else-if type="aaa ccc ddd" match="any"> <!-- constant = true -->
          <text value="for any matched type" />
          <choose>
            <!-- This condition matcher can be simplified under the "all" 
                 scheme -->
            <if type="aaa" variable="some-other-variable" match="all">
              <text variable="variable-for-normal-case" />
            </if>
          </choose>
        </else-if>
      </choose>
    <seq>
  </if>
  <else-if type="ddd"> <!-- ignored because first branch was constant true -->
    <seq prefix="(specialisation for ddd " suffix=")" >
      <choose>
        <if type="bbb">
          <text variable="variable-for-bbb" />
        </if>
        <else-if type="aaa ccc ddd" match="any">
          <text variable="variable-for-normal-case" />
        </else-if>
      </choose>
    <seq>
  </else-if>
</choose>

<!-- And constant-propagating:
         * type="aaa" => true
         * type="anything else" => false

     And then performing CBE (taking unconditional branches and severing 
     constant false ones); also collapsing any single-length seq blocks, 
     resulting in: -->
<seq>
  <text value="for any matched type" />
  <choose>
    <if variable="some-other-variable">
      <text variable="variable-for-normal-case" />
    </if>
  </choose>
</seq>

```

Which is what was desired. The `<seq>` surrounding the items protects them from 
having a `group delimiter="..."` from interfering with what was originally a 
unitary `<choose>` block.


### Modular output formats, SIMD kernels, and streaming queue (`crates/io`)

* Output generation is abstracted behind `OutputFormat` (`Markup` for HTML, Plain text, and RTF) in [`crates/io/src/output`](../crates/io/src/output).
* `Blob` nodes store formatting attributes inline via `SmallVec<[Decor; 2]>` and leaf/builder fragments use `MarkupBuild = SmallVec<[Blob; 1]>` to eliminate single-element heap allocations; `Blob::has_numeric` (`tree_has_numeric` / `blob_has_numeric`) maintains numeric flags bottom-up in `O(1)` per subtree.
* Runtime-dispatched SIMD kernels (AVX2/SSE2 on `x86_64`, NEON on `aarch64`, SWAR/scalar fallbacks on `wasm32`) are isolated strictly inside [`crates/io/src/simd.rs`](../crates/io/src/simd.rs) for UTF-16 length measurement, HTML/RTF escaping, French orthography pre-scanning, clean-ASCII ingest checks (`Markup::ingest`), and tag/quote flag scanning.
* Flip-flop resolution (`flip_flop::resolve`) uses pass-by-value `Copy` environments (`DecorEnv` / `LayoutEnv` with 3-byte MRU `NoDecor` tracking) and borrowed `first_byte_mask` state in `flip_flopper`, avoiding intermediate `String` allocations.
* `Queue::render` and `render_cites` stream directly into a single `SmartString` output buffer; `Queue::string` also streams non-numeric subtrees directly without cloning queue items whenever numeric blob disambiguation is unnecessary.

### Implemented pipeline & flat-slot `IrStore` optimisations (`crates/csl`, `crates/proc`, `crates/io`, `crates/unicode`)

Several architectural optimizations build on the 3-pass compiler pipeline with zero runtime Salsa overhead and all SIMD `unsafe` strictly isolated to `crates/io/src/simd.rs`:

* **4-stage concurrent & incremental `IrStore` (`crates/proc/src/store.rs`):** Replaces Salsa with explicit flat-slot storage implementing `citeproc_db` and `IrDatabase` traits without holding any `parking_lot::RwLock` guard across downstream `db.*` or compute calls:
  1. **Stage 1 (`StyleEpoch`):** Immutable per style/formatter/locale revision with lock-free `OnceLock` metadata (`StyleDirectDeps::has_ibid`, `style_cite_sort_uses_citation_number`, `style_bib_sort_uses_citation_number`) and 16-shard concurrent `rendered_name_variants` tables.
  2. **Stage 2 (`RefEntry` / `RefEpochMemo`):** Monotonic `ref_nonce` per reference mutation, caching intrinsic per-epoch DFAs/`FirstEdges`/`PersonNames`/`ghost_cite_id`, `Arc::ptr_eq`-keyed `global_disamb_fp`, `givenname_levels`, `add_names_counts`, and per-revision `BibEntryFp` alongside fingerprint-validated contextual sort/ambiguity/bibliography caches (`BibSortFp`, `AmbiguityFp`, `BibEntryFp`, `BibSasFp`).
  3. **Stage 3 (`ClusterSlot` & `ConcInterner`):** Dense `Vec<ClusterSlot>` indexed by `ClusterId.0` storing ABA-safe `BuiltClusterCache` entries (pinning `_held_irs`/`_held_intexts` `Arc<IrGen>` handles alongside `Arc::as_ptr` equality checks), reading `sorted_refs` only when citation numbering or `CitationNumber` collapse/sorting requires it.
  4. **Stage 4 (`TopologyMemo`, `DocMemo` & 16-shard `CiteShard`):** Pure topology tables (`cited_keys`, `disamb_participants`, `clusters_sorted`, `all_cite_ids`, `first_cite_by_ref`) survive reference content edits in `TopologyMemo`; `DocMemo` pairs with cross-revision early-cutoff reuse (`SavedGlobalNames`, `SavedFirstEdges`, `SavedCitePositions`, `SavedFrnn`) and 16-shard `CiteId` caches validated via thread-local `RECORDER_STACK` dependency frames (`buckets <= 64`, `matched_refs <= 512`).
  5. **Exhausted Name Pass Short-Circuiting:** `NameIR::can_add_names` and `NameIR::can_expand_givennames` skip redundant `IrGenCow` clones and matcher builds once a cite has already reached its name-count or given-name expansion ceiling.
* **Default threshold-gated parallelism on native targets (`not(target_arch = "wasm32")`):** Because `Processor` is directly `Send + Sync` without `salsa::Snapshot`, `parallel` is enabled by default on native targets (`rayon` is compiled out on `wasm32`) and gated by `count_dirty_clusters` / `count_dirty_bib_entries` (`>= 24` dirty cutoff), participant (`>= 32`), and sort-key (`>= 128`) thresholds so small documents and single-cite warm edits stay sequential.
* **Precompiled `<choose>` condition masks:** `csl` precompiles `<if>` / `<else-if>` variable and type checks into 256-bit `CompiledCondSet` bitmasks paired with `VarBitSet`, gating expensive contextual checks (such as `NumberVariable::PageFirst`) behind slow-path flags.
* **Zero-alloc edge extraction, lazy ambiguity gating, & indexed DFAs:** `tree_first_edge` extracts the first edge without materializing the full edge stream (`is_unambiguous` / `refs_accepting_cite` exit early before calling `tree_to_edge_stream`), `tree_to_edge_stream` avoids `Vec::insert` shifts via prefix pushing, and `bib_number` queries are gated on `style_cite_uses_citation_number()`. On non-ibid styles, `compute_ref_first_edges` walks each reference's `RefIR` once with dynamic-read tracking (`observed_dyn`), and `to_dfa_capped(MAX_DFA_STATES)` falls back to compressed-sparse-row `CachedNfa` when capped.
* **Fast sorting, collation & move-flattened bibliography IR:** Numeric styles hit an O(1) `citation-number` sort fast path; string sorts cache ICU4X collation keys (`CollationSortKey`) and pre-tokenized `NaturalCmp` keys; Unicode casemapping avoids grapheme/ICU overhead on non-Turkic ASCII words; and bibliography entries without `subsequent-author-substitute` flatten via `bib_entry_roots_owned` / `IrTree::flatten_owned` by move instead of deep cloning.
* **Domain-specialized zero-`unsafe` data structures (`perf/fast-dep-swaps`):** Replaced heavy general-purpose crates with compact domain-specific modules: `8`-byte `Copy` inline/slab-interned [`csl::Atom`](../crates/csl/src/atom.rs) (inline `<= 7 B`, 64-shard `FnvHashMap` + lock-free paged `OnceLock` storage) paired with a 128-bit folded-multiply [`csl::FastHasher`](../crates/csl/src/fast_hash.rs); dense `NonZeroU32` [`IrArena`](../crates/proc/src/tree.rs) removing `indextree` and bringing `citeproc-proc` to **0 `unsafe`**; direct flat CSR [`Dfa` / `NfaGraph`](../crates/proc/src/disamb/finite_automata.rs) replacing `petgraph`; single-pass zero-DOM [`micro_html_to_string`](../crates/io/src/output/micro_html.rs) replacing `html5ever`/`markup5ever_rcdom`; [`ClusterInterner`](../crates/db/src/cluster.rs) with unified `parking_lot 0.12`; `icu_properties` replacing `unic-segment`/`unic-ucd-category`; and zero-dependency safe Rust replacements removing `semver`/`pest`/`psm`, `chrono`, `strum`/`strum_macros`, `nom` (eliminating `unsafe` in [`crates/io/src/date.rs`](../crates/io/src/date.rs)), `thiserror`, `bitflags` (`FreeCond`), `lazy_static` (`OnceLock`/`LazyLock`), and `cfg-if`.
