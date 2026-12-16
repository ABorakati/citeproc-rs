// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! 4-stage flat-slot concurrent & incremental memoization engine replacing Salsa.
//!
//! Stages:
//! 1. **Style / Locale Epoch (`StyleEpoch`)**: immutable style + formatter + locale configuration
//!    with lock-free `OnceLock` memos and 16-shard concurrent name-variant tables.
//! 2. **Per-Reference Slots (`RefEntry` / `RefEpochMemo`)**: monotonic `ref_nonce` on content change,
//!    with epoch-scoped intrinsic DFAs / FirstEdges / PersonNames and fingerprint-validated
//!    contextual bibliography/sort/ambiguity slots.
//! 3. **Dense Cluster Slots (`ClusterSlot`) & Interners (`CiteInterner`, `DisambNameInterner`)**:
//!    flat `Vec<ClusterSlot>` indexed by `ClusterId.0`, holding `sorted_cites_cache` and
//!    ABA-safe `built_cache` (via `Arc::ptr_eq` on kept-alive `Arc<IrGen>`s).
//! 4. **Document Reductions (`DocMemo`) & 16-Shard Cross-Revision `CiteId` Caches**:
//!    `OnceLock` document-wide tables plus `RECORDER_STACK`-tracked sound cross-revision reuse
//!    for `ir_gen0`, `intext`, `ir_gen2_add_given_name`, `ir_gen2_matching_refs`, and
//!    `ir_fully_disambiguated`.
//!
//! **Lock discipline:** No `parking_lot::RwLock` guard is ever held while invoking `db.*` or any
//! compute function. Every cache probe clones/copies the value and releases its lock before any
//! downstream call.

use crate::db::{self, IrDatabase, IrGen, RenderedBibliography};
use crate::disamb::names::{
    disambiguated_person_names, global_name_disamb_passes, rendered_name_variants,
};
use crate::prelude::*;
use crate::sort;
use citeproc_db::{
    self as cdb, CiteData, CiteDatabase, CiteId, ClusterData, ClusterId, ClusterNumber,
    LocaleDatabase, StyleDatabase, Uncited,
};
use citeproc_io::output::{markup::Markup, LocalizedQuotes};
use citeproc_io::{Cite, ClusterMode, PersonName, Reference, SmartString};
use csl::locale::{Lang, Locale, LocaleSource};
use csl::style::{Name, Style};
use csl::{Atom, Collapse, GivenNameDisambiguationRule as GNDR, NameVariable, Position};
use fnv::{FnvHashMap, FnvHashSet, FnvHasher};
use indexmap::set::IndexSet;
use parking_lot::RwLock;
use std::cell::RefCell;
use std::convert::TryFrom;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, OnceLock};

#[doc(hidden)]
pub use crate::disamb::names::{GlobalNameDisamb, NameDisambPass, NameVariantMatcher, RefNameIR};
#[doc(hidden)]
pub use crate::disamb::{
    CachedNfa, Dfa, DirectNfaKey, DisambName, DisambNameData, EdgeData, FirstEdgeIndex, FirstEdges,
    FreeCondSets, StyleDirectDeps,
};
#[doc(hidden)]
pub use crate::sort::{BibNumber, Demoting};
#[doc(hidden)]
pub use smallvec::SmallVec;

const SHARD_COUNT: usize = 16;
const SHARD_MASK: usize = SHARD_COUNT - 1;
const DENSE_CLUSTER_LIMIT: usize = 1_000_000;
const DIRTY_PARALLEL_CUTOFF: usize = 24;

#[derive(Clone, Copy)]
struct Fnv64(u64);

impl Fnv64 {
    #[inline]
    const fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    #[inline]
    fn write_u8(&mut self, v: u8) {
        self.0 ^= v as u64;
        self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
    }

    #[inline]
    fn write_u32(&mut self, v: u32) {
        for b in v.to_le_bytes() {
            self.write_u8(b);
        }
    }

    #[inline]
    fn write_u64(&mut self, v: u64) {
        for b in v.to_le_bytes() {
            self.write_u8(b);
        }
    }

    #[inline]
    fn write_bytes(&mut self, bytes: &[u8]) {
        self.write_u64(bytes.len() as u64);
        for &b in bytes {
            self.write_u8(b);
        }
    }

    #[inline]
    fn write_std_hash<T: Hash>(&mut self, v: &T) {
        let mut h = FnvHasher::default();
        v.hash(&mut h);
        self.write_u64(h.finish());
    }

    #[inline]
    fn finish(self) -> u64 {
        self.0
    }
}

#[inline]
fn hash_atom_slice_item(h: &mut Fnv64, a: &Atom) {
    h.write_bytes(a.as_bytes());
}

#[inline]
fn name_disamb_pass_tag(p: NameDisambPass) -> u8 {
    match p {
        NameDisambPass::Initial => 1,
        NameDisambPass::WithFormLongWithInitials => 2,
        NameDisambPass::WithFormLong => 3,
        NameDisambPass::WithInitializeFalse => 4,
    }
}

fn compute_ref_global_disamb_fp(
    person_names: &[DisambNameData],
    global: &GlobalNameDisamb,
) -> u64 {
    let mut h = Fnv64::new();
    h.write_u64(person_names.len() as u64);
    for dn in person_names {
        let pass = global.get(dn);
        h.write_u8(pass.map_or(0, name_disamb_pass_tag));
    }
    h.finish()
}

fn hash_givenname_levels(levels: &[(NameVariable, Vec<u8>)]) -> u64 {
    let mut h = Fnv64::new();
    h.write_u64(levels.len() as u64);
    for (var, ls) in levels {
        h.write_std_hash(var);
        h.write_bytes(ls);
    }
    h.finish()
}

fn hash_add_names_counts(counts: &[(NameVariable, Option<usize>)]) -> u64 {
    let mut h = Fnv64::new();
    h.write_u64(counts.len() as u64);
    for (var, cnt) in counts {
        h.write_std_hash(var);
        match cnt {
            None => h.write_u8(0),
            Some(c) => {
                h.write_u8(1);
                h.write_u64(*c as u64);
            }
        }
    }
    h.finish()
}

fn hash_frnn_map(map: &FnvHashMap<Atom, SmallVec<[u32; 2]>>) -> u64 {
    if map.is_empty() {
        return 0;
    }
    let mut entries: Vec<(&Atom, &[u32])> = map.iter().map(|(k, v)| (k, v.as_slice())).collect();
    entries.sort_unstable_by(|a, b| a.0.cmp(b.0));
    let mut h = Fnv64::new();
    h.write_u64(entries.len() as u64);
    for (k, vs) in entries {
        hash_atom_slice_item(&mut h, k);
        h.write_u64(vs.len() as u64);
        for &n in vs {
            h.write_u32(n);
        }
    }
    h.finish()
}

// ---------------------------------------------------------------------------
// Thread-local sound dependency recorder for cross-revision per-CiteId caches
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
struct RecordFrame {
    unbounded: bool,
    buckets: SmallVec<[(Option<EdgeData>, u64); 4]>,
    matched_refs: SmallVec<[(Atom, u64, u64); 8]>,
    read_frnn: bool,
    frnn_hash: u64,
}

enum RecordState {
    Paused,
    Active(RecordFrame),
}

thread_local! {
    static RECORDER_STACK: RefCell<Vec<RecordState>> = const { RefCell::new(Vec::new()) };
}

struct PauseRecorderGuard;

impl PauseRecorderGuard {
    #[inline]
    fn enter() -> Self {
        RECORDER_STACK.with(|s| s.borrow_mut().push(RecordState::Paused));
        Self
    }
}

impl Drop for PauseRecorderGuard {
    #[inline]
    fn drop(&mut self) {
        RECORDER_STACK.with(|s| {
            let _ = s.borrow_mut().pop();
        });
    }
}

struct ActiveRecorderGuard;

impl ActiveRecorderGuard {
    #[inline]
    fn enter() -> Self {
        RECORDER_STACK.with(|s| {
            s.borrow_mut()
                .push(RecordState::Active(RecordFrame::default()));
        });
        Self
    }

    #[inline]
    fn finish(self) -> RecordFrame {
        let popped = RECORDER_STACK.with(|s| s.borrow_mut().pop());
        std::mem::forget(self);
        match popped {
            Some(RecordState::Active(frame)) => frame,
            _ => RecordFrame {
                unbounded: true,
                ..Default::default()
            },
        }
    }
}

impl Drop for ActiveRecorderGuard {
    #[inline]
    fn drop(&mut self) {
        RECORDER_STACK.with(|s| {
            let _ = s.borrow_mut().pop();
        });
    }
}

#[inline]
fn record_bucket(first: Option<EdgeData>, bucket_hash: u64) {
    RECORDER_STACK.with(|s| {
        let mut stack = s.borrow_mut();
        if let Some(RecordState::Active(frame)) = stack.last_mut() {
            if frame.unbounded {
                return;
            }
            if !frame.buckets.iter().any(|(e, _)| *e == first) {
                if frame.buckets.len() >= 64 {
                    frame.unbounded = true;
                } else {
                    frame.buckets.push((first, bucket_hash));
                }
            }
        }
    });
}

#[inline]
fn record_matched_ref(ref_id: &Atom, ref_nonce: u64, global_disamb_fp: u64) {
    RECORDER_STACK.with(|s| {
        let mut stack = s.borrow_mut();
        if let Some(RecordState::Active(frame)) = stack.last_mut() {
            if frame.unbounded {
                return;
            }
            if let Some((_, existing_nonce, existing_gfp)) =
                frame.matched_refs.iter_mut().find(|(k, _, _)| k == ref_id)
            {
                if *existing_nonce != ref_nonce || *existing_gfp != global_disamb_fp {
                    frame.unbounded = true;
                }
            } else if frame.matched_refs.len() >= 512 {
                frame.unbounded = true;
            } else {
                frame
                    .matched_refs
                    .push((ref_id.clone(), ref_nonce, global_disamb_fp));
            }
        }
    });
}

#[inline]
fn record_frnn(frnn_hash: u64) {
    RECORDER_STACK.with(|s| {
        let mut stack = s.borrow_mut();
        if let Some(RecordState::Active(frame)) = stack.last_mut() {
            frame.read_frnn = true;
            frame.frnn_hash = frnn_hash;
        }
    });
}

#[inline]
fn record_unbounded() {
    RECORDER_STACK.with(|s| {
        let mut stack = s.borrow_mut();
        if let Some(RecordState::Active(frame)) = stack.last_mut() {
            frame.unbounded = true;
        }
    });
}

// ---------------------------------------------------------------------------
// Stage 1: Style / Locale Epoch
// ---------------------------------------------------------------------------

type VariantKey = (Name, PersonName, bool);

struct StyleEpoch {
    #[allow(dead_code)]
    epoch_id: u64,
    name_info_citation: OnceLock<(Option<SmartString>, Arc<Name>)>,
    name_info_bibliography: OnceLock<(Option<SmartString>, Arc<Name>)>,
    name_configurations: OnceLock<Arc<Vec<(NameVariable, Name)>>>,
    unique_name_configurations: OnceLock<Arc<Vec<(NameVariable, Name)>>>,
    default_lang: OnceLock<Lang>,
    default_locale: OnceLock<Arc<Locale>>,
    default_localized_quotes: OnceLock<LocalizedQuotes>,
    default_effective_locale: OnceLock<Option<Atom>>,
    style_direct_deps: OnceLock<(StyleDirectDeps, bool)>,
    style_uses_explicit_year_suffix: OnceLock<bool>,
    style_bib_uses_citation_number: OnceLock<bool>,
    style_cite_uses_citation_number: OnceLock<bool>,
    style_bib_sort_uses_citation_number: OnceLock<bool>,
    style_cite_sort_uses_citation_number: OnceLock<bool>,
    branch_runs: OnceLock<Arc<FreeCondSets>>,
    parsed_locales: RwLock<FnvHashMap<LocaleSource, Option<Arc<Locale>>>>,
    merged_locales: RwLock<FnvHashMap<Lang, Arc<Locale>>>,
    rendered_name_variants: [RwLock<FnvHashMap<VariantKey, Arc<SmallVec<[EdgeData; 3]>>>>; SHARD_COUNT],
    name_variant_matchers: [RwLock<FnvHashMap<DisambName, Arc<NameVariantMatcher>>>; SHARD_COUNT],
}

impl StyleEpoch {
    fn new(epoch_id: u64) -> Self {
        Self {
            epoch_id,
            name_info_citation: OnceLock::new(),
            name_info_bibliography: OnceLock::new(),
            name_configurations: OnceLock::new(),
            unique_name_configurations: OnceLock::new(),
            default_lang: OnceLock::new(),
            default_locale: OnceLock::new(),
            default_localized_quotes: OnceLock::new(),
            default_effective_locale: OnceLock::new(),
            style_direct_deps: OnceLock::new(),
            style_uses_explicit_year_suffix: OnceLock::new(),
            style_bib_uses_citation_number: OnceLock::new(),
            style_cite_uses_citation_number: OnceLock::new(),
            style_bib_sort_uses_citation_number: OnceLock::new(),
            style_cite_sort_uses_citation_number: OnceLock::new(),
            branch_runs: OnceLock::new(),
            parsed_locales: RwLock::new(FnvHashMap::default()),
            merged_locales: RwLock::new(FnvHashMap::default()),
            rendered_name_variants: Default::default(),
            name_variant_matchers: Default::default(),
        }
    }
}

#[inline]
fn hash_variant_key(el: &Name, person: &PersonName, primary: bool) -> usize {
    let mut h = FnvHasher::default();
    el.hash(&mut h);
    person.hash(&mut h);
    primary.hash(&mut h);
    (h.finish() as usize) & SHARD_MASK
}

// ---------------------------------------------------------------------------
// Stage 2: Per-Reference Entries
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
struct BibSortFp {
    style_epoch_id: u64,
    present: bool,
    global_disamb_fp: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct AmbiguityFp {
    style_epoch_id: u64,
    present: bool,
    global_disamb_fp: u64,
    bib_number_if_cite_uses_cnum: Option<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct BibEntryFp {
    style_epoch_id: u64,
    present: bool,
    bib_number_if_bib_uses_cnum: Option<u32>,
    global_disamb_fp: u64,
    year_suffix: Option<u32>,
    used_disambiguate_true: bool,
    add_names_counts_hash: u64,
    givenname_levels_hash: u64,
}

#[derive(Clone, PartialEq, Eq)]
struct BibSasFp {
    self_fp: BibEntryFp,
    prev_ref: Option<(Atom, u64, BibEntryFp)>,
}

struct RefEpochMemo {
    style_epoch_id: u64,
    dfa: OnceLock<Option<Arc<Dfa>>>,
    first_edges: OnceLock<FirstEdges>,
    person_names: OnceLock<Arc<Vec<DisambNameData>>>,
    ghost_cite: OnceLock<Arc<Cite<Markup>>>,
    ghost_cite_id: OnceLock<CiteId>,
    global_disamb_fp: RwLock<Option<(Arc<GlobalNameDisamb>, u64)>>,
    givenname_levels: RwLock<Option<(Arc<IrGen>, Arc<Vec<(NameVariable, Vec<u8>)>>, u64)>>,
    add_names_counts: RwLock<Option<(Arc<IrGen>, Arc<Vec<(NameVariable, Option<usize>)>>, u64)>>,
    last_bib_fp: RwLock<Option<(u64, BibEntryFp)>>,
    direct_nfas: RwLock<FnvHashMap<DirectNfaKey, Option<Arc<CachedNfa>>>>,
    identical_name_formatters: RwLock<FnvHashMap<(DirectNfaKey, u32), Option<Arc<RefNameIR>>>>,
    bib_sort_key: RwLock<Option<(BibSortFp, Option<Arc<Demoting>>)>>,
    ambiguity_key: RwLock<Option<(AmbiguityFp, Option<Arc<(SmartString, String)>>)>>,
    bib_item_gen0: RwLock<Option<(BibEntryFp, Option<Arc<IrGen>>)>>,
    bib_item_rendered: RwLock<Option<(BibEntryFp, Option<(Arc<MarkupOutput>, usize, usize)>)>>,
    bib_item_rendered_sas: RwLock<Option<(BibSasFp, Option<(Arc<MarkupOutput>, usize, usize)>)>>,
}

impl RefEpochMemo {
    fn new(style_epoch_id: u64) -> Self {
        Self {
            style_epoch_id,
            dfa: OnceLock::new(),
            first_edges: OnceLock::new(),
            person_names: OnceLock::new(),
            ghost_cite: OnceLock::new(),
            ghost_cite_id: OnceLock::new(),
            global_disamb_fp: RwLock::new(None),
            givenname_levels: RwLock::new(None),
            add_names_counts: RwLock::new(None),
            last_bib_fp: RwLock::new(None),
            direct_nfas: RwLock::new(FnvHashMap::default()),
            identical_name_formatters: RwLock::new(FnvHashMap::default()),
            bib_sort_key: RwLock::new(None),
            ambiguity_key: RwLock::new(None),
            bib_item_gen0: RwLock::new(None),
            bib_item_rendered: RwLock::new(None),
            bib_item_rendered_sas: RwLock::new(None),
        }
    }
}

struct RefEntry {
    refr: Arc<Reference>,
    ref_nonce: u64,
    epoch_memo: RwLock<Option<Arc<RefEpochMemo>>>,
}

impl RefEntry {
    fn new(refr: Arc<Reference>, ref_nonce: u64, style_epoch_id: u64) -> Self {
        Self {
            refr,
            ref_nonce,
            epoch_memo: RwLock::new(Some(Arc::new(RefEpochMemo::new(style_epoch_id)))),
        }
    }

    fn memo(&self, style_epoch_id: u64) -> Arc<RefEpochMemo> {
        {
            let guard = self.epoch_memo.read();
            if let Some(ref m) = *guard {
                if m.style_epoch_id == style_epoch_id {
                    return Arc::clone(m);
                }
            }
        }
        let mut guard = self.epoch_memo.write();
        if let Some(ref m) = *guard {
            if m.style_epoch_id == style_epoch_id {
                return Arc::clone(m);
            }
        }
        let fresh = Arc::new(RefEpochMemo::new(style_epoch_id));
        *guard = Some(Arc::clone(&fresh));
        fresh
    }
}

// ---------------------------------------------------------------------------
// Stage 3: Interners and Dense Cluster Slots
// ---------------------------------------------------------------------------

struct InternTable<T, K> {
    vec: Vec<T>,
    map: FnvHashMap<T, K>,
}

impl<T, K> Default for InternTable<T, K> {
    fn default() -> Self {
        Self {
            vec: Vec::new(),
            map: FnvHashMap::default(),
        }
    }
}

struct ConcInterner<T, K> {
    inner: RwLock<InternTable<T, K>>,
}

impl<T, K> Default for ConcInterner<T, K> {
    fn default() -> Self {
        Self {
            inner: RwLock::new(InternTable::default()),
        }
    }
}

trait RawKey: Copy {
    fn from_u32(v: u32) -> Self;
    fn into_u32(self) -> u32;
}

impl RawKey for CiteId {
    #[inline]
    fn from_u32(v: u32) -> Self {
        CiteId(v)
    }
    #[inline]
    fn into_u32(self) -> u32 {
        self.0
    }
}

impl RawKey for DisambName {
    #[inline]
    fn from_u32(v: u32) -> Self {
        DisambName(v)
    }
    #[inline]
    fn into_u32(self) -> u32 {
        self.0
    }
}

impl<T: Clone + Eq + Hash, K: RawKey> ConcInterner<T, K> {
    fn intern(&self, item: T) -> K {
        {
            let r = self.inner.read();
            if let Some(&id) = r.map.get(&item) {
                return id;
            }
        }
        let mut w = self.inner.write();
        if let Some(&id) = w.map.get(&item) {
            return id;
        }
        let raw = u32::try_from(w.vec.len()).expect("interner overflowed u32");
        let id = K::from_u32(raw);
        w.vec.push(item.clone());
        w.map.insert(item, id);
        id
    }

    #[inline]
    fn lookup(&self, id: K) -> T {
        let idx = id.into_u32();
        let r = self.inner.read();
        r.vec[idx as usize].clone()
    }
}

#[derive(Clone, PartialEq, Eq)]
struct CiteSortEntryFp {
    cite_id: CiteId,
    ref_nonce: u64,
    present: bool,
    global_disamb_fp: u64,
    bib_number: Option<BibNumber>,
}

#[derive(Clone, PartialEq, Eq)]
struct ClusterSortFp {
    style_epoch_id: u64,
    note_number: Option<ClusterNumber>,
    mode: Option<ClusterMode>,
    max_cnum: u32,
    cites: SmallVec<[CiteSortEntryFp; 4]>,
}

#[derive(Clone, PartialEq, Eq)]
struct BuiltCiteFp {
    cite_id: CiteId,
    gen4_ptr: usize,
    ref_nonce: u64,
    position: (Position, Option<u32>),
    bib_number: Option<BibNumber>,
    intext_ptr: Option<usize>,
    cnum_ref_present: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct BuiltClusterFp {
    style_epoch_id: u64,
    suppress_trailing_punctuation: bool,
    mode: Option<ClusterMode>,
    max_cnum: u32,
    cites: SmallVec<[BuiltCiteFp; 4]>,
}

struct BuiltClusterCache {
    fp: BuiltClusterFp,
    // Keep referenced IrGen Arcs alive so their addresses cannot be ABA-reused.
    _held_irs: SmallVec<[Arc<IrGen>; 4]>,
    _held_intexts: SmallVec<[Option<Arc<IrGen>>; 2]>,
    output: Arc<MarkupOutput>,
}

struct ClusterSlot {
    cites: Arc<Vec<CiteId>>,
    note_number: Option<ClusterNumber>,
    mode: Option<ClusterMode>,
    sorted_cites_cache: RwLock<Option<(ClusterSortFp, Option<ClusterData>)>>,
    built_cache: RwLock<Option<BuiltClusterCache>>,
}

impl ClusterSlot {
    fn new() -> Self {
        Self {
            cites: Arc::new(Vec::new()),
            note_number: None,
            mode: None,
            sorted_cites_cache: RwLock::new(None),
            built_cache: RwLock::new(None),
        }
    }
}

// ---------------------------------------------------------------------------
// Stage 4: TopologyMemo + DocMemo + Persistent Cross-Revision Caches + CiteShards
// ---------------------------------------------------------------------------

struct TopologyMemo {
    cited_keys_ordered: OnceLock<Arc<Vec<Atom>>>,
    cited_keys: OnceLock<Arc<IndexSet<Atom>>>,
    disamb_participants: OnceLock<Arc<IndexSet<Atom>>>,
    has_multiple_disamb_participants: OnceLock<bool>,
    clusters_sorted: OnceLock<Arc<Vec<ClusterData>>>,
    all_cite_ids: OnceLock<Arc<Vec<CiteId>>>,
    first_cite_by_ref: OnceLock<Arc<FnvHashMap<Atom, CiteId>>>,
}

impl TopologyMemo {
    fn new() -> Self {
        Self {
            cited_keys_ordered: OnceLock::new(),
            cited_keys: OnceLock::new(),
            disamb_participants: OnceLock::new(),
            has_multiple_disamb_participants: OnceLock::new(),
            clusters_sorted: OnceLock::new(),
            all_cite_ids: OnceLock::new(),
            first_cite_by_ref: OnceLock::new(),
        }
    }
}

type FirstEdgeBucketMap = RwLock<FnvHashMap<Option<EdgeData>, (Arc<Vec<Atom>>, u64)>>;

struct SavedGlobalNames {
    style_epoch_id: u64,
    entries: Vec<(Atom, u64, Arc<Vec<DisambNameData>>)>,
    value: Arc<GlobalNameDisamb>,
}

struct SavedFirstEdges {
    style_epoch_id: u64,
    has_ibid: bool,
    entries: Vec<(Atom, u64, FirstEdges)>,
    index: Arc<FirstEdgeIndex>,
    buckets: Arc<FirstEdgeBucketMap>,
}

struct SavedCitePositions {
    style_epoch_id: u64,
    clusters: Arc<Vec<ClusterData>>,
    positions: Arc<FnvHashMap<CiteId, (Position, Option<u32>)>>,
}

struct SavedFrnn {
    style_epoch_id: u64,
    positions: Arc<FnvHashMap<CiteId, (Position, Option<u32>)>>,
    pair: (Arc<FnvHashMap<Atom, SmallVec<[u32; 2]>>>, u64),
}

#[inline]
fn clusters_slice_eq(a: &[ClusterData], b: &[ClusterData]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b.iter()).all(|(x, y)| {
            x.id == y.id
                && x.number == y.number
                && (Arc::ptr_eq(&x.cites, &y.cites) || *x.cites == *y.cites)
        })
}

struct DocMemo {
    doc_revision: u64,
    clusters_cites_sorted: OnceLock<Arc<Vec<ClusterData>>>,
    cite_positions: OnceLock<Arc<FnvHashMap<CiteId, (Position, Option<u32>)>>>,
    ref_first_note_numbers: OnceLock<(Arc<FnvHashMap<Atom, SmallVec<[u32; 2]>>>, u64)>,
    first_edge_state: OnceLock<(Arc<FirstEdgeIndex>, Arc<FirstEdgeBucketMap>)>,
    any_ref_dfa_exceeded: OnceLock<bool>,
    global_name_disamb_passes: OnceLock<Arc<GlobalNameDisamb>>,
    disambiguated_person_names: OnceLock<Arc<FnvHashMap<DisambName, NameDisambPass>>>,
    sorted_refs: OnceLock<Arc<(Vec<Atom>, FnvHashMap<Atom, BibNumber>)>>,
    year_suffixes: OnceLock<Arc<FnvHashMap<Atom, u32>>>,
    disamb_group_flagged: OnceLock<Arc<FnvHashSet<Atom>>>,
    used_disambiguate_true: RwLock<FnvHashMap<Atom, bool>>,
    bibliography_rendered: OnceLock<RenderedBibliography>,
}

impl DocMemo {
    fn new(doc_revision: u64) -> Self {
        Self {
            doc_revision,
            clusters_cites_sorted: OnceLock::new(),
            cite_positions: OnceLock::new(),
            ref_first_note_numbers: OnceLock::new(),
            first_edge_state: OnceLock::new(),
            any_ref_dfa_exceeded: OnceLock::new(),
            global_name_disamb_passes: OnceLock::new(),
            disambiguated_person_names: OnceLock::new(),
            sorted_refs: OnceLock::new(),
            year_suffixes: OnceLock::new(),
            disamb_group_flagged: OnceLock::new(),
            used_disambiguate_true: RwLock::new(FnvHashMap::default()),
            bibliography_rendered: OnceLock::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CiteGen0Fp {
    style_epoch_id: u64,
    ref_nonce: u64,
    present: bool,
    position: (Position, Option<u32>),
    bib_number_if_cite_uses_cnum: Option<u32>,
    global_disamb_fp: u64,
}

#[derive(Clone)]
struct CachedGen0Entry {
    verified_rev: u64,
    fp: CiteGen0Fp,
    val: Arc<IrGen>,
}

#[derive(Clone)]
struct CachedIntextEntry {
    verified_rev: u64,
    fp: CiteGen0Fp,
    val: Option<Arc<IrGen>>,
}

#[derive(Clone)]
struct CachedGen2Entry {
    verified_rev: u64,
    style_epoch_id: u64,
    has_multi: bool,
    position: (Position, Option<u32>),
    bib_number_if_cite_uses_cnum: Option<u32>,
    gen0: Arc<IrGen>,
    frame: RecordFrame,
    by_cite_first_levels: Option<Arc<Vec<(NameVariable, Vec<u8>)>>>,
    val: Arc<IrGen>,
}

#[derive(Clone)]
struct CachedMatchingRefsEntry {
    verified_rev: u64,
    style_epoch_id: u64,
    has_multi: bool,
    position: (Position, Option<u32>),
    bib_number_if_cite_uses_cnum: Option<u32>,
    gen2: Arc<IrGen>,
    frame: RecordFrame,
    val: Arc<Vec<Atom>>,
}

#[derive(Clone)]
struct CachedFullDisambEntry {
    verified_rev: u64,
    style_epoch_id: u64,
    has_multi: bool,
    position: (Position, Option<u32>),
    bib_number_if_cite_uses_cnum: Option<u32>,
    year_suffix: Option<u32>,
    group_flagged: bool,
    gen2: Arc<IrGen>,
    ran_cond_disamb: bool,
    frame: RecordFrame,
    val: Arc<IrGen>,
}

#[derive(Default)]
struct CiteShard {
    gen0: FnvHashMap<CiteId, CachedGen0Entry>,
    intext: FnvHashMap<CiteId, CachedIntextEntry>,
    gen2: FnvHashMap<CiteId, CachedGen2Entry>,
    matching_refs: FnvHashMap<CiteId, CachedMatchingRefsEntry>,
    full_disamb: FnvHashMap<CiteId, CachedFullDisambEntry>,
}

// ---------------------------------------------------------------------------
// IrStore: 4-Stage Incremental & Concurrent Engine
// ---------------------------------------------------------------------------

pub struct IrStore {
    // Stage 1 inputs & epoch
    style: Arc<Style>,
    formatter: Markup,
    locale_inputs: FnvHashMap<Lang, Arc<String>>,
    locale_input_langs: Arc<FnvHashSet<Lang>>,
    default_lang_override: Option<Lang>,
    style_epoch_counter: u64,
    style_epoch: OnceLock<Arc<StyleEpoch>>,

    // Stage 2 inputs & ref entries
    ref_entries: FnvHashMap<Atom, Arc<RefEntry>>,
    next_ref_nonce: u64,
    all_keys: Arc<IndexSet<Atom>>,
    all_uncited: Arc<Uncited>,
    bibliography_no_sort: bool,
    suppress_trailing_punctuation: bool,

    // Stage 3 interners & dense cluster slots
    cite_interner: ConcInterner<CiteData, CiteId>,
    disamb_name_interner: ConcInterner<DisambNameData, DisambName>,
    all_cluster_ids: Arc<FnvHashSet<ClusterId>>,
    clusters_ordered: Arc<Vec<ClusterId>>,
    clusters: Vec<ClusterSlot>,
    preview_cluster: ClusterSlot,
    overflow_clusters: FnvHashMap<ClusterId, ClusterSlot>,

    // Stage 4 topology, document-level & per-CiteId caches
    topology_memo: OnceLock<Arc<TopologyMemo>>,
    doc_revision_counter: u64,
    doc_memo: OnceLock<Arc<DocMemo>>,
    saved_global_names: RwLock<Option<Arc<SavedGlobalNames>>>,
    saved_first_edges: RwLock<Option<Arc<SavedFirstEdges>>>,
    saved_cite_positions: RwLock<Option<Arc<SavedCitePositions>>>,
    saved_frnn: RwLock<Option<Arc<SavedFrnn>>>,
    cite_shards: [RwLock<CiteShard>; SHARD_COUNT],
}

impl Default for IrStore {
    fn default() -> Self {
        Self::new()
    }
}

impl IrStore {
    pub fn new() -> Self {
        Self {
            style: Default::default(),
            formatter: Markup::html(),
            locale_inputs: FnvHashMap::default(),
            locale_input_langs: Default::default(),
            default_lang_override: None,
            style_epoch_counter: 1,
            style_epoch: OnceLock::new(),

            ref_entries: FnvHashMap::default(),
            next_ref_nonce: 1,
            all_keys: Default::default(),
            all_uncited: Default::default(),
            bibliography_no_sort: false,
            suppress_trailing_punctuation: false,

            cite_interner: ConcInterner::default(),
            disamb_name_interner: ConcInterner::default(),
            all_cluster_ids: Arc::new(FnvHashSet::default()),
            clusters_ordered: Arc::new(Vec::new()),
            clusters: Vec::new(),
            preview_cluster: ClusterSlot::new(),
            overflow_clusters: FnvHashMap::default(),

            topology_memo: OnceLock::new(),
            doc_revision_counter: 1,
            doc_memo: OnceLock::new(),
            saved_global_names: RwLock::new(None),
            saved_first_edges: RwLock::new(None),
            saved_cite_positions: RwLock::new(None),
            saved_frnn: RwLock::new(None),
            cite_shards: Default::default(),
        }
    }

    #[inline]
    fn style_epoch_ref(&self) -> &Arc<StyleEpoch> {
        let counter = self.style_epoch_counter;
        self.style_epoch
            .get_or_init(|| Arc::new(StyleEpoch::new(counter)))
    }

    #[inline]
    fn topology_memo_ref(&self) -> &Arc<TopologyMemo> {
        self.topology_memo
            .get_or_init(|| Arc::new(TopologyMemo::new()))
    }

    #[inline]
    fn doc_memo_ref(&self) -> &Arc<DocMemo> {
        let rev = self.doc_revision_counter;
        self.doc_memo.get_or_init(|| Arc::new(DocMemo::new(rev)))
    }

    #[inline]
    fn bump_topology(&mut self) {
        self.topology_memo = OnceLock::new();
        self.bump_doc_revision();
    }

    #[inline]
    fn bump_doc_revision(&mut self) {
        self.doc_revision_counter += 1;
        self.doc_memo = OnceLock::new();
    }

    #[inline]
    fn clear_cite_shards(&mut self) {
        for shard in &self.cite_shards {
            let mut w = shard.write();
            w.gen0.clear();
            w.intext.clear();
            w.gen2.clear();
            w.matching_refs.clear();
            w.full_disamb.clear();
        }
    }

    #[inline]
    fn bump_style_epoch(&mut self) {
        self.style_epoch_counter += 1;
        self.style_epoch = OnceLock::new();
        *self.saved_global_names.write() = None;
        *self.saved_first_edges.write() = None;
        *self.saved_cite_positions.write() = None;
        *self.saved_frnn.write() = None;
        self.clear_cite_shards();
        self.bump_topology();
    }

    #[inline]
    fn cluster_slot(&self, id: ClusterId) -> Option<&ClusterSlot> {
        if id.0 == u32::MAX {
            Some(&self.preview_cluster)
        } else if (id.0 as usize) < DENSE_CLUSTER_LIMIT {
            self.clusters.get(id.0 as usize)
        } else {
            self.overflow_clusters.get(&id)
        }
    }

    #[inline]
    fn cluster_slot_mut(&mut self, id: ClusterId) -> &mut ClusterSlot {
        if id.0 == u32::MAX {
            &mut self.preview_cluster
        } else {
            let idx = id.0 as usize;
            if idx < DENSE_CLUSTER_LIMIT {
                if self.clusters.len() <= idx {
                    self.clusters.resize_with(idx + 1, ClusterSlot::new);
                }
                &mut self.clusters[idx]
            } else {
                self.overflow_clusters
                    .entry(id)
                    .or_insert_with(ClusterSlot::new)
            }
        }
    }

    #[inline]
    fn ref_entry_and_nonce(&self, key: &Atom) -> Option<(&Arc<RefEntry>, u64)> {
        self.ref_entries.get(key).map(|e| (e, e.ref_nonce))
    }

    #[inline]
    fn ref_nonce_if_present(&self, key: &Atom) -> (u64, bool) {
        if !self.all_keys.contains(key) {
            return (0, false);
        }
        let nonce = self.ref_entries.get(key).map_or(0, |e| e.ref_nonce);
        (nonce, true)
    }

    fn ref_global_disamb_fp_paused(&self, db: &dyn IrDatabase, ref_id: &Atom) -> u64 {
        let style = &self.style;
        if !style.citation.disambiguate_add_givenname
            || style.citation.givenname_disambiguation_rule == GNDR::ByCite
            || !self.all_keys.contains(ref_id)
        {
            return 0;
        }
        let Some((entry, _)) = self.ref_entry_and_nonce(ref_id) else {
            return 0;
        };
        let _pause = PauseRecorderGuard::enter();
        let global = self.global_name_disamb_passes_paused(db);
        let memo = entry.memo(self.style_epoch_counter);
        {
            let r = memo.global_disamb_fp.read();
            if let Some((ref cached_global, fp)) = *r {
                if Arc::ptr_eq(cached_global, global) {
                    return fp;
                }
            }
        }
        let pnames = self.ref_person_names(db, ref_id.clone());
        let fp = if pnames.is_empty() {
            0
        } else {
            compute_ref_global_disamb_fp(&pnames, global)
        };
        let mut w = memo.global_disamb_fp.write();
        if let Some((ref existing_global, existing_fp)) = *w {
            if Arc::ptr_eq(existing_global, global) {
                return existing_fp;
            }
        }
        *w = Some((Arc::clone(global), fp));
        fp
    }

    fn cite_position_and_present(&self, db: &dyn IrDatabase, id: CiteId) -> ((Position, Option<u32>), Atom, bool) {
        match self.lookup_cite(id) {
            CiteData::RealCite { cite, .. } => {
                let pos = self.cite_position(db, id);
                (pos, cite.ref_id.clone(), true)
            }
            CiteData::BibliographyGhost { cite } => {
                ((Position::Subsequent, Some(1)), cite.ref_id.clone(), false)
            }
        }
    }

    fn cite_gen0_fp(&self, db: &dyn IrDatabase, id: CiteId) -> CiteGen0Fp {
        let style_epoch_id = self.style_epoch_counter;
        let (position, ref_id, _is_real) = self.cite_position_and_present(db, id);
        let (ref_nonce, present) = self.ref_nonce_if_present(&ref_id);
        let bib_number_if_cite_uses_cnum = if present && self.style_cite_uses_citation_number(db) {
            self.bib_number(db, id).map(|b| b.get())
        } else {
            None
        };
        let global_disamb_fp = if present {
            self.ref_global_disamb_fp_paused(db, &ref_id)
        } else {
            0
        };
        CiteGen0Fp {
            style_epoch_id,
            ref_nonce,
            present,
            position,
            bib_number_if_cite_uses_cnum,
            global_disamb_fp,
        }
    }

    fn validate_record_frame(&self, db: &dyn IrDatabase, frame: &RecordFrame) -> bool {
        if frame.unbounded {
            return false;
        }
        if frame.read_frnn {
            let cur_hash = self.ref_first_note_numbers_hash(db);
            if cur_hash != frame.frnn_hash {
                return false;
            }
        }
        for (first_edge, expected_hash) in &frame.buckets {
            if self.first_edge_bucket_hash(db, first_edge.as_ref()) != *expected_hash {
                return false;
            }
        }
        for (ref_id, expected_nonce, expected_gfp) in &frame.matched_refs {
            let (cur_nonce, present) = self.ref_nonce_if_present(ref_id);
            if !present || cur_nonce != *expected_nonce {
                return false;
            }
            let cur_gfp = self.ref_global_disamb_fp_paused(db, ref_id);
            if cur_gfp != *expected_gfp {
                return false;
            }
        }
        true
    }

    fn ref_first_note_numbers_pair(
        &self,
        db: &dyn IrDatabase,
    ) -> &(Arc<FnvHashMap<Atom, SmallVec<[u32; 2]>>>, u64) {
        let doc = self.doc_memo_ref();
        doc.ref_first_note_numbers.get_or_init(|| {
            let _pause = PauseRecorderGuard::enter();
            let epoch_id = self.style_epoch_counter;
            let positions = self.cite_positions(db);
            let prev_opt = {
                let r = self.saved_frnn.read();
                r.clone()
            };
            if let Some(prev) = prev_opt {
                if prev.style_epoch_id == epoch_id && Arc::ptr_eq(&prev.positions, &positions) {
                    return prev.pair.clone();
                }
            }
            let map = db::ref_first_note_numbers(db);
            let h = hash_frnn_map(&map);
            let pair = (map, h);
            *self.saved_frnn.write() = Some(Arc::new(SavedFrnn {
                style_epoch_id: epoch_id,
                positions,
                pair: pair.clone(),
            }));
            pair
        })
    }

    #[inline]
    fn ref_first_note_numbers_hash(&self, db: &dyn IrDatabase) -> u64 {
        self.ref_first_note_numbers_pair(db).1
    }

    fn compute_or_reuse_first_edge_state(
        &self,
        db: &dyn IrDatabase,
    ) -> (Arc<FirstEdgeIndex>, Arc<FirstEdgeBucketMap>) {
        let epoch_id = self.style_epoch_counter;
        let has_ibid = self.style_direct_deps(db).0.has_ibid;
        let participants = self.disamb_participants(db);
        let prev_opt = {
            let r = self.saved_first_edges.read();
            r.clone()
        };
        if let Some(prev) = prev_opt {
            if prev.style_epoch_id == epoch_id
                && prev.has_ibid == has_ibid
                && prev.entries.len() == participants.len()
                && prev
                    .entries
                    .iter()
                    .map(|(k, _, _)| k)
                    .eq(participants.iter())
            {
                let mut edges_equal = true;
                let mut patched: SmallVec<[(usize, u64, FirstEdges); 4]> = SmallVec::new();
                for (idx, (k, old_nonce, old_fe)) in prev.entries.iter().enumerate() {
                    let (cur_nonce, present) = self.ref_nonce_if_present(k);
                    if !present {
                        edges_equal = false;
                        break;
                    }
                    if cur_nonce != *old_nonce {
                        let cur_fe = self.ref_first_edges_of(db, k.clone());
                        if cur_fe != *old_fe {
                            edges_equal = false;
                        }
                        patched.push((idx, cur_nonce, cur_fe));
                    }
                }
                if patched.is_empty() {
                    return (Arc::clone(&prev.index), Arc::clone(&prev.buckets));
                }
                let mut updated_entries = prev.entries.clone();
                for (idx, cur_nonce, cur_fe) in patched {
                    updated_entries[idx].1 = cur_nonce;
                    updated_entries[idx].2 = cur_fe;
                }
                let (index, buckets) = if edges_equal {
                    (Arc::clone(&prev.index), Arc::clone(&prev.buckets))
                } else {
                    let index = Arc::new(FirstEdgeIndex::build(
                        updated_entries
                            .iter()
                            .map(|(k, _, fe)| (k.clone(), fe.clone())),
                    ));
                    let buckets = Arc::new(RwLock::new(FnvHashMap::default()));
                    (index, buckets)
                };
                let saved = Arc::new(SavedFirstEdges {
                    style_epoch_id: epoch_id,
                    has_ibid,
                    entries: updated_entries,
                    index: Arc::clone(&index),
                    buckets: Arc::clone(&buckets),
                });
                *self.saved_first_edges.write() = Some(saved);
                return (index, buckets);
            }
        }

        let mut entries = Vec::with_capacity(participants.len());
        for k in participants.iter() {
            let (nonce, _) = self.ref_nonce_if_present(k);
            let fe = self.ref_first_edges_of(db, k.clone());
            entries.push((k.clone(), nonce, fe));
        }
        let index = Arc::new(FirstEdgeIndex::build(
            entries.iter().map(|(k, _, fe)| (k.clone(), fe.clone())),
        ));
        let buckets = Arc::new(RwLock::new(FnvHashMap::default()));
        let saved = Arc::new(SavedFirstEdges {
            style_epoch_id: epoch_id,
            has_ibid,
            entries,
            index: Arc::clone(&index),
            buckets: Arc::clone(&buckets),
        });
        *self.saved_first_edges.write() = Some(saved);
        (index, buckets)
    }

    #[inline]
    fn first_edge_state(
        &self,
        db: &dyn IrDatabase,
    ) -> &(Arc<FirstEdgeIndex>, Arc<FirstEdgeBucketMap>) {
        let doc = self.doc_memo_ref();
        doc.first_edge_state.get_or_init(|| {
            let _pause = PauseRecorderGuard::enter();
            self.compute_or_reuse_first_edge_state(db)
        })
    }

    fn first_edge_bucket_pair(
        &self,
        db: &dyn IrDatabase,
        first: Option<&EdgeData>,
    ) -> (Arc<Vec<Atom>>, u64) {
        let (idx, buckets) = self.first_edge_state(db);
        {
            let r = buckets.read();
            if let Some(pair) = r.get(&first.cloned()) {
                return (Arc::clone(&pair.0), pair.1);
            }
        }
        let computed = {
            let _pause = PauseRecorderGuard::enter();
            idx.candidates_vec_and_hash(first)
        };
        let key = first.cloned();
        let mut w = buckets.write();
        if let Some(existing) = w.get(&key) {
            return (Arc::clone(&existing.0), existing.1);
        }
        let out = (Arc::clone(&computed.0), computed.1);
        w.insert(key, computed);
        out
    }

    #[inline]
    fn first_edge_bucket_hash(&self, db: &dyn IrDatabase, first: Option<&EdgeData>) -> u64 {
        self.first_edge_bucket_pair(db, first).1
    }

    /// Adaptive parallel heuristic helper: counts how many clusters in `clusters` do not already
    /// hold a fresh `built_cache` hit for the current state, stopping at `DIRTY_PARALLEL_CUTOFF`.
    pub fn count_dirty_clusters(&self, db: &dyn IrDatabase, clusters: &[ClusterData]) -> usize {
        let epoch_id = self.style_epoch_counter;
        let suppress_tp = self.suppress_trailing_punctuation;
        let style = &self.style;
        let is_citation_number_collapse = style.citation.collapse == Some(Collapse::CitationNumber);
        let has_citation_sort = style
            .citation
            .sort
            .as_ref()
            .map_or(false, |s| !s.keys.is_empty());
        let has_non_empty_cite_group = style
            .citation
            .cite_group_delimiter
            .as_opt_str()
            .map_or(false, |s| !s.is_empty());
        let use_grouped_sort = has_citation_sort
            && !is_citation_number_collapse
            && ((style.class == csl::StyleClass::InText && style.citation.collapse.is_some())
                || (has_non_empty_cite_group && style.class != csl::StyleClass::Note));
        let need_cnum = is_citation_number_collapse
            || self.style_cite_uses_citation_number(db)
            || (use_grouped_sort && self.style_cite_sort_uses_citation_number(db));
        let sorted_refs_opt = if need_cnum {
            Some(self.sorted_refs(db))
        } else {
            None
        };
        let expected_max_cnum = sorted_refs_opt.as_ref().map_or(0, |sr| sr.1.len() as u32);
        let mut dirty = 0usize;
        for cluster in clusters {
            let Some(slot) = self.cluster_slot(cluster.id) else {
                dirty += 1;
                if dirty >= DIRTY_PARALLEL_CUTOFF {
                    return dirty;
                }
                continue;
            };
            let cached_fp_opt = {
                let guard = slot.built_cache.read();
                guard.as_ref().map(|c| c.fp.clone())
            };
            let expected_cites: &[CiteId] = if use_grouped_sort {
                &slot.cites
            } else {
                &cluster.cites
            };
            let is_clean = match cached_fp_opt {
                None => false,
                Some(fp) => {
                    if fp.style_epoch_id != epoch_id
                        || fp.suppress_trailing_punctuation != suppress_tp
                        || fp.mode != slot.mode
                        || fp.max_cnum != expected_max_cnum
                        || fp.cites.len() != expected_cites.len()
                    {
                        false
                    } else {
                        let mut all_match = true;
                        for (cfp, &cid) in fp.cites.iter().zip(expected_cites.iter()) {
                            if cfp.cite_id != cid || self.cite_position(db, cid) != cfp.position {
                                all_match = false;
                                break;
                            }
                            let cite = self.lookup_cite(cid);
                            let ref_id = match &cite {
                                CiteData::RealCite { cite, .. }
                                | CiteData::BibliographyGhost { cite } => &cite.ref_id,
                            };
                            if self.ref_nonce_if_present(ref_id).0 != cfp.ref_nonce {
                                all_match = false;
                                break;
                            }
                            if let Some(ref sr) = sorted_refs_opt {
                                if sr.1.get(ref_id).copied() != cfp.bib_number {
                                    all_match = false;
                                    break;
                                }
                            }
                        }
                        all_match
                    }
                }
            };
            if !is_clean {
                dirty += 1;
                if dirty >= DIRTY_PARALLEL_CUTOFF {
                    return dirty;
                }
            }
        }
        dirty
    }

    /// Adaptive parallel heuristic helper: counts how many bibliography references do not already
    /// have a valid `bib_item_rendered` cache entry, stopping once `DIRTY_PARALLEL_CUTOFF` is
    /// reached.
    pub fn count_dirty_bib_entries(&self, db: &dyn IrDatabase, keys: &[Atom]) -> usize {
        let epoch_id = self.style_epoch_counter;
        let bib_uses_cnum = self.style_bib_uses_citation_number(db);
        let mut dirty = 0usize;
        for key in keys {
            if !self.all_keys.contains(key) {
                dirty += 1;
                if dirty >= DIRTY_PARALLEL_CUTOFF {
                    return dirty;
                }
                continue;
            }
            let Some(entry) = self.ref_entries.get(key) else {
                dirty += 1;
                if dirty >= DIRTY_PARALLEL_CUTOFF {
                    return dirty;
                }
                continue;
            };
            let cur_memo = {
                let guard = entry.epoch_memo.read();
                match &*guard {
                    Some(m) if m.style_epoch_id == epoch_id => Arc::clone(m),
                    _ => {
                        dirty += 1;
                        if dirty >= DIRTY_PARALLEL_CUTOFF {
                            return dirty;
                        }
                        continue;
                    }
                }
            };
            let is_clean = {
                let rg = cur_memo.bib_item_rendered.read();
                match &*rg {
                    None => false,
                    Some((fp, _)) => {
                        fp.style_epoch_id == epoch_id
                            && fp.present
                            && (!bib_uses_cnum
                                || fp.bib_number_if_bib_uses_cnum
                                    == self.ref_bib_number_for(db, key.clone()))
                    }
                }
            };
            if !is_clean {
                dirty += 1;
                if dirty >= DIRTY_PARALLEL_CUTOFF {
                    return dirty;
                }
            }
        }
        dirty
    }

    // -----------------------------------------------------------------------
    // StyleDatabase forwarding methods
    // -----------------------------------------------------------------------

    #[inline]
    pub fn style(&self) -> Arc<Style> {
        Arc::clone(&self.style)
    }

    pub fn set_style(&mut self, style: Arc<Style>) {
        if Arc::ptr_eq(&self.style, &style) || *self.style == *style {
            return;
        }
        self.style = style;
        self.bump_style_epoch();
    }

    #[inline]
    pub fn formatter(&self) -> Markup {
        self.formatter.clone()
    }

    pub fn set_formatter(&mut self, formatter: Markup) {
        if self.formatter == formatter {
            return;
        }
        self.formatter = formatter;
        self.bump_style_epoch();
    }

    pub fn name_info_citation(&self, db: &dyn StyleDatabase) -> (Option<SmartString>, Arc<Name>) {
        self.style_epoch_ref()
            .name_info_citation
            .get_or_init(|| {
                let _pause = PauseRecorderGuard::enter();
                cdb::compute_name_info_citation(db)
            })
            .clone()
    }

    pub fn name_info_bibliography(&self, db: &dyn StyleDatabase) -> (Option<SmartString>, Arc<Name>) {
        self.style_epoch_ref()
            .name_info_bibliography
            .get_or_init(|| {
                let _pause = PauseRecorderGuard::enter();
                cdb::compute_name_info_bibliography(db)
            })
            .clone()
    }

    pub fn name_configurations(&self, db: &dyn StyleDatabase) -> Arc<Vec<(NameVariable, Name)>> {
        Arc::clone(self.style_epoch_ref().name_configurations.get_or_init(|| {
            let _pause = PauseRecorderGuard::enter();
            cdb::compute_name_configurations(db)
        }))
    }

    // -----------------------------------------------------------------------
    // LocaleDatabase forwarding methods
    // -----------------------------------------------------------------------

    #[inline]
    pub fn locale_input_xml(&self, key: Lang) -> Arc<String> {
        self.locale_inputs
            .get(&key)
            .cloned()
            .unwrap_or_else(|| Arc::new(std::string::String::new()))
    }

    pub fn set_locale_input_xml(&mut self, key: Lang, xml: Arc<String>) {
        if let Some(existing) = self.locale_inputs.get(&key) {
            if Arc::ptr_eq(existing, &xml) || **existing == *xml {
                return;
            }
        }
        self.locale_inputs.insert(key, xml);
        self.bump_style_epoch();
    }

    #[inline]
    pub fn locale_input_langs(&self) -> Arc<FnvHashSet<Lang>> {
        Arc::clone(&self.locale_input_langs)
    }

    pub fn set_locale_input_langs(&mut self, langs: Arc<FnvHashSet<Lang>>) {
        if Arc::ptr_eq(&self.locale_input_langs, &langs) || *self.locale_input_langs == *langs {
            return;
        }
        self.locale_input_langs = langs;
        self.bump_style_epoch();
    }

    #[inline]
    pub fn default_lang_override(&self) -> Option<Lang> {
        self.default_lang_override.clone()
    }

    pub fn set_default_lang_override(&mut self, lang: Option<Lang>) {
        if self.default_lang_override == lang {
            return;
        }
        self.default_lang_override = lang;
        self.bump_style_epoch();
    }

    #[inline]
    pub fn locale_xml(&self, db: &dyn LocaleDatabase, key: Lang) -> Option<Arc<String>> {
        cdb::compute_locale_xml(db, key)
    }

    #[inline]
    pub fn inline_locale(&self, db: &dyn LocaleDatabase, key: Option<Lang>) -> Option<Arc<Locale>> {
        cdb::compute_inline_locale(db, key)
    }

    pub fn parsed_locale(&self, db: &dyn LocaleDatabase, key: LocaleSource) -> Option<Arc<Locale>> {
        let epoch = self.style_epoch_ref();
        {
            let r = epoch.parsed_locales.read();
            if let Some(cached) = r.get(&key) {
                return cached.clone();
            }
        }
        let val = {
            let _pause = PauseRecorderGuard::enter();
            cdb::compute_parsed_locale(db, key.clone())
        };
        let mut w = epoch.parsed_locales.write();
        w.entry(key).or_insert_with(|| val.clone()).clone()
    }

    pub fn merged_locale(&self, db: &dyn LocaleDatabase, key: Lang) -> Arc<Locale> {
        let epoch = self.style_epoch_ref();
        {
            let r = epoch.merged_locales.read();
            if let Some(cached) = r.get(&key) {
                return Arc::clone(cached);
            }
        }
        let val = {
            let _pause = PauseRecorderGuard::enter();
            cdb::compute_merged_locale(db, key.clone())
        };
        let mut w = epoch.merged_locales.write();
        Arc::clone(w.entry(key).or_insert(val))
    }

    pub fn default_locale(&self, db: &dyn LocaleDatabase) -> Arc<Locale> {
        Arc::clone(self.style_epoch_ref().default_locale.get_or_init(|| {
            let _pause = PauseRecorderGuard::enter();
            cdb::compute_default_locale(db)
        }))
    }

    pub fn default_lang(&self, db: &dyn LocaleDatabase) -> Lang {
        self.style_epoch_ref()
            .default_lang
            .get_or_init(|| {
                let _pause = PauseRecorderGuard::enter();
                cdb::compute_default_lang(db)
            })
            .clone()
    }

    // -----------------------------------------------------------------------
    // CiteDatabase forwarding methods
    // -----------------------------------------------------------------------

    pub fn reference_input(&self, key: Atom) -> Arc<Reference> {
        self.ref_entries
            .get(&key)
            .map(|e| Arc::clone(&e.refr))
            .unwrap_or_else(|| Arc::new(Reference::empty(key, csl::CslType::Document)))
    }

    pub fn set_reference_input(&mut self, key: Atom, refr: Arc<Reference>) {
        if let Some(existing) = self.ref_entries.get(&key) {
            if Arc::ptr_eq(&existing.refr, &refr) || *existing.refr == *refr {
                return;
            }
        }
        let nonce = self.next_ref_nonce;
        self.next_ref_nonce += 1;
        let epoch_id = self.style_epoch_counter;
        let entry = Arc::new(RefEntry::new(refr, nonce, epoch_id));
        self.ref_entries.insert(key.clone(), entry);
        // Only invalidate document caches if `key` is actually part of `all_keys`
        // (so `preview_reference`'s temporary `REFERENCE-2b4e3fe4429cb` never invalidates DocMemo).
        if self.all_keys.contains(&key) {
            self.bump_doc_revision();
        }
    }

    pub fn reference(&self, key: Atom) -> Option<Arc<Reference>> {
        if self.all_keys.contains(&key) {
            Some(self.reference_input(key))
        } else {
            None
        }
    }

    #[inline]
    pub fn all_keys(&self) -> Arc<IndexSet<Atom>> {
        Arc::clone(&self.all_keys)
    }

    pub fn set_all_keys(&mut self, keys: Arc<IndexSet<Atom>>) {
        // IndexSet PartialEq is order-insensitive for set membership, whereas IndexSet iteration order
        // is deterministic when Uncited::All is used; compare both len & element order when small/same.
        if Arc::ptr_eq(&self.all_keys, &keys)
            || (self.all_keys.len() == keys.len()
                && self.all_keys.iter().eq(keys.iter()))
        {
            return;
        }
        self.all_keys = keys;
        self.bump_topology();
    }

    #[inline]
    pub fn all_uncited(&self) -> Arc<Uncited> {
        Arc::clone(&self.all_uncited)
    }

    pub fn set_all_uncited(&mut self, uncited: Arc<Uncited>) {
        if Arc::ptr_eq(&self.all_uncited, &uncited) || *self.all_uncited == *uncited {
            return;
        }
        self.all_uncited = uncited;
        self.bump_topology();
    }

    #[inline]
    pub fn all_cluster_ids(&self) -> Arc<FnvHashSet<ClusterId>> {
        Arc::clone(&self.all_cluster_ids)
    }

    pub fn set_all_cluster_ids(&mut self, ids: Arc<FnvHashSet<ClusterId>>) {
        if Arc::ptr_eq(&self.all_cluster_ids, &ids) || *self.all_cluster_ids == *ids {
            return;
        }
        self.all_cluster_ids = ids;
        self.bump_topology();
    }

    #[inline]
    pub fn clusters_ordered(&self) -> Arc<Vec<ClusterId>> {
        Arc::clone(&self.clusters_ordered)
    }

    pub fn set_clusters_ordered(&mut self, ordered: Arc<Vec<ClusterId>>) {
        if Arc::ptr_eq(&self.clusters_ordered, &ordered) || *self.clusters_ordered == *ordered {
            return;
        }
        self.clusters_ordered = ordered;
        self.bump_topology();
    }

    #[inline]
    pub fn cluster_note_number(&self, key: ClusterId) -> Option<ClusterNumber> {
        self.cluster_slot(key).and_then(|s| s.note_number)
    }

    pub fn set_cluster_note_number(&mut self, key: ClusterId, num: Option<ClusterNumber>) {
        let slot = self.cluster_slot_mut(key);
        if slot.note_number == num {
            return;
        }
        slot.note_number = num;
        self.bump_topology();
    }

    #[inline]
    pub fn cluster_mode(&self, key: ClusterId) -> Option<ClusterMode> {
        self.cluster_slot(key).and_then(|s| s.mode.clone())
    }

    pub fn set_cluster_mode(&mut self, key: ClusterId, mode: Option<ClusterMode>) {
        let slot = self.cluster_slot_mut(key);
        if slot.mode == mode {
            return;
        }
        slot.mode = mode;
        self.bump_topology();
    }

    #[inline]
    pub fn cluster_cites(&self, key: ClusterId) -> Arc<Vec<CiteId>> {
        self.cluster_slot(key)
            .map(|s| Arc::clone(&s.cites))
            .unwrap_or_else(|| Arc::new(Vec::new()))
    }

    pub fn set_cluster_cites(&mut self, key: ClusterId, cites: Arc<Vec<CiteId>>) {
        let slot = self.cluster_slot_mut(key);
        if Arc::ptr_eq(&slot.cites, &cites) || *slot.cites == *cites {
            return;
        }
        slot.cites = cites;
        self.bump_topology();
    }

    #[inline]
    pub fn cite(&self, data: CiteData) -> CiteId {
        self.cite_interner.intern(data)
    }

    #[inline]
    pub fn lookup_cite(&self, id: CiteId) -> CiteData {
        self.cite_interner.lookup(id)
    }

    pub fn ghost_cite(&self, db: &dyn CiteDatabase, ref_id: Atom) -> Arc<Cite<Markup>> {
        if let Some(entry) = self.ref_entries.get(&ref_id) {
            let epoch_id = self.style_epoch_counter;
            let memo = entry.memo(epoch_id);
            return Arc::clone(memo.ghost_cite.get_or_init(|| {
                let _pause = PauseRecorderGuard::enter();
                cdb::compute_ghost_cite(db, ref_id)
            }));
        }
        cdb::compute_ghost_cite(db, ref_id)
    }

    fn ghost_cite_id(&self, db: &dyn CiteDatabase, ref_id: &Atom) -> CiteId {
        if let Some(entry) = self.ref_entries.get(ref_id) {
            let epoch_id = self.style_epoch_counter;
            let memo = entry.memo(epoch_id);
            return *memo.ghost_cite_id.get_or_init(|| {
                let _pause = PauseRecorderGuard::enter();
                let cite = Arc::clone(memo.ghost_cite.get_or_init(|| {
                    cdb::compute_ghost_cite(db, ref_id.clone())
                }));
                self.cite(CiteData::BibliographyGhost { cite })
            });
        }
        let _pause = PauseRecorderGuard::enter();
        let cite = cdb::compute_ghost_cite(db, ref_id.clone());
        self.cite(CiteData::BibliographyGhost { cite })
    }

    pub fn cited_keys(&self, db: &dyn CiteDatabase) -> Arc<IndexSet<Atom>> {
        Arc::clone(self.topology_memo_ref().cited_keys.get_or_init(|| {
            let _pause = PauseRecorderGuard::enter();
            cdb::compute_cited_keys(db)
        }))
    }

    pub fn cited_keys_ordered(&self, db: &dyn CiteDatabase) -> Arc<Vec<Atom>> {
        Arc::clone(
            self.topology_memo_ref()
                .cited_keys_ordered
                .get_or_init(|| {
                    let _pause = PauseRecorderGuard::enter();
                    cdb::compute_cited_keys_ordered(db)
                }),
        )
    }

    pub fn disamb_participants(&self, db: &dyn CiteDatabase) -> Arc<IndexSet<Atom>> {
        Arc::clone(
            self.topology_memo_ref()
                .disamb_participants
                .get_or_init(|| {
                    let _pause = PauseRecorderGuard::enter();
                    cdb::compute_disamb_participants(db)
                }),
        )
    }

    pub fn all_cite_ids(&self, db: &dyn CiteDatabase) -> Arc<Vec<CiteId>> {
        Arc::clone(self.topology_memo_ref().all_cite_ids.get_or_init(|| {
            let _pause = PauseRecorderGuard::enter();
            cdb::compute_all_cite_ids(db)
        }))
    }

    pub fn clusters_sorted(&self, db: &dyn CiteDatabase) -> Arc<Vec<ClusterData>> {
        Arc::clone(self.topology_memo_ref().clusters_sorted.get_or_init(|| {
            let _pause = PauseRecorderGuard::enter();
            cdb::compute_clusters_sorted(db)
        }))
    }

    // -----------------------------------------------------------------------
    // IrDatabase forwarding methods
    // -----------------------------------------------------------------------

    pub fn ref_dfa(&self, db: &dyn IrDatabase, key: Atom) -> Option<Arc<Dfa>> {
        let gfp = self.ref_global_disamb_fp_paused(db, &key);
        let Some((entry, nonce)) = self.ref_entry_and_nonce(&key) else {
            record_unbounded();
            return None;
        };
        if !self.all_keys.contains(&key) {
            record_unbounded();
            return None;
        }
        record_matched_ref(&key, nonce, gfp);
        let memo = entry.memo(self.style_epoch_counter);
        memo.dfa
            .get_or_init(|| {
                let _pause = PauseRecorderGuard::enter();
                db::ref_dfa(db, key)
            })
            .clone()
    }

    pub fn all_ref_dfas(&self, db: &dyn IrDatabase) -> Arc<FnvHashMap<Atom, Arc<Dfa>>> {
        record_unbounded();
        db::all_ref_dfas(db)
    }

    pub fn ref_first_edges_of(&self, db: &dyn IrDatabase, key: Atom) -> FirstEdges {
        let Some((entry, _)) = self.ref_entry_and_nonce(&key) else {
            return FirstEdges::default();
        };
        if !self.all_keys.contains(&key) {
            return FirstEdges::default();
        }
        let memo = entry.memo(self.style_epoch_counter);
        memo.first_edges
            .get_or_init(|| {
                let _pause = PauseRecorderGuard::enter();
                db::ref_first_edges_of(db, key)
            })
            .clone()
    }

    pub fn ref_first_edges(&self, db: &dyn IrDatabase) -> Arc<FirstEdgeIndex> {
        record_unbounded();
        Arc::clone(&self.first_edge_state(db).0)
    }

    pub fn ref_candidates_for_first_edge(
        &self,
        db: &dyn IrDatabase,
        first: Option<EdgeData>,
    ) -> Arc<Vec<Atom>> {
        let (vec, bucket_hash) = self.first_edge_bucket_pair(db, first.as_ref());
        record_bucket(first, bucket_hash);
        vec
    }

    pub fn any_ref_dfa_exceeded(&self, db: &dyn IrDatabase) -> bool {
        record_unbounded();
        *self.doc_memo_ref().any_ref_dfa_exceeded.get_or_init(|| {
            let _pause = PauseRecorderGuard::enter();
            db::any_ref_dfa_exceeded(db)
        })
    }

    pub fn default_localized_quotes(&self, db: &dyn IrDatabase) -> LocalizedQuotes {
        self.style_epoch_ref()
            .default_localized_quotes
            .get_or_init(|| {
                let _pause = PauseRecorderGuard::enter();
                db::default_localized_quotes(db)
            })
            .clone()
    }

    pub fn default_effective_locale(&self, db: &dyn IrDatabase) -> Option<Atom> {
        self.style_epoch_ref()
            .default_effective_locale
            .get_or_init(|| {
                let _pause = PauseRecorderGuard::enter();
                db::default_effective_locale(db)
            })
            .clone()
    }

    pub fn style_direct_deps(&self, db: &dyn IrDatabase) -> (StyleDirectDeps, bool) {
        self.style_epoch_ref()
            .style_direct_deps
            .get_or_init(|| {
                let _pause = PauseRecorderGuard::enter();
                db::style_direct_deps(db)
            })
            .clone()
    }

    pub fn style_has_disambiguate_cond(&self, db: &dyn IrDatabase) -> bool {
        self.style_direct_deps(db).1
    }

    pub fn style_uses_explicit_year_suffix(&self, db: &dyn IrDatabase) -> bool {
        *self
            .style_epoch_ref()
            .style_uses_explicit_year_suffix
            .get_or_init(|| {
                let _pause = PauseRecorderGuard::enter();
                db::style_uses_explicit_year_suffix(db)
            })
    }

    pub fn direct_ref_nfa(&self, db: &dyn IrDatabase, key: DirectNfaKey) -> Option<Arc<CachedNfa>> {
        let gfp = self.ref_global_disamb_fp_paused(db, &key.ref_id);
        let Some((entry, nonce)) = self.ref_entry_and_nonce(&key.ref_id) else {
            record_unbounded();
            return None;
        };
        if !self.all_keys.contains(&key.ref_id) {
            record_unbounded();
            return None;
        }
        record_matched_ref(&key.ref_id, nonce, gfp);
        let memo = entry.memo(self.style_epoch_counter);
        {
            let r = memo.direct_nfas.read();
            if let Some(cached) = r.get(&key) {
                return cached.clone();
            }
        }
        let val = {
            let _pause = PauseRecorderGuard::enter();
            db::direct_ref_nfa(db, key.clone())
        };
        let mut w = memo.direct_nfas.write();
        w.entry(key).or_insert_with(|| val.clone()).clone()
    }

    pub fn identical_name_formatter(
        &self,
        db: &dyn IrDatabase,
        key: DirectNfaKey,
        index: u32,
    ) -> Option<Arc<RefNameIR>> {
        let gfp = self.ref_global_disamb_fp_paused(db, &key.ref_id);
        let Some((entry, nonce)) = self.ref_entry_and_nonce(&key.ref_id) else {
            record_unbounded();
            return None;
        };
        if !self.all_keys.contains(&key.ref_id) {
            record_unbounded();
            return None;
        }
        record_matched_ref(&key.ref_id, nonce, gfp);
        let memo = entry.memo(self.style_epoch_counter);
        let map_key = (key, index);
        {
            let r = memo.identical_name_formatters.read();
            if let Some(cached) = r.get(&map_key) {
                return cached.clone();
            }
        }
        let val = {
            let _pause = PauseRecorderGuard::enter();
            db::identical_name_formatter(db, map_key.0.clone(), map_key.1)
        };
        let mut w = memo.identical_name_formatters.write();
        w.entry(map_key).or_insert_with(|| val.clone()).clone()
    }

    pub fn name_variant_matcher(&self, db: &dyn IrDatabase, id: DisambName) -> Arc<NameVariantMatcher> {
        let epoch = self.style_epoch_ref();
        let shard = &epoch.name_variant_matchers[(id.0 as usize) & SHARD_MASK];
        {
            let r = shard.read();
            if let Some(cached) = r.get(&id) {
                return Arc::clone(cached);
            }
        }
        let val = {
            let _pause = PauseRecorderGuard::enter();
            db::name_variant_matcher(db, id)
        };
        let mut w = shard.write();
        Arc::clone(w.entry(id).or_insert(val))
    }

    pub fn edge_stream_matches_ref(&self, db: &dyn IrDatabase, edges: Vec<EdgeData>, ref_id: Atom) -> bool {
        db::edge_stream_matches_ref(db, edges, ref_id)
    }

    pub fn ir_gen0(&self, db: &dyn IrDatabase, id: CiteId) -> Arc<IrGen> {
        let doc = self.doc_memo_ref();
        let rev = doc.doc_revision;
        let shard = &self.cite_shards[(id.0 as usize) & SHARD_MASK];
        {
            let r = shard.read();
            if let Some(cached) = r.gen0.get(&id) {
                if cached.verified_rev == rev {
                    return Arc::clone(&cached.val);
                }
            }
        }
        let cur_fp = self.cite_gen0_fp(db, id);
        {
            let mut w = shard.write();
            if let Some(cached) = w.gen0.get_mut(&id) {
                if cached.fp == cur_fp {
                    cached.verified_rev = rev;
                    return Arc::clone(&cached.val);
                }
            }
        }
        let val = {
            let _pause = PauseRecorderGuard::enter();
            db::ir_gen0(db, id)
        };
        let mut w = shard.write();
        let slot = w.gen0.entry(id).or_insert_with(|| CachedGen0Entry {
            verified_rev: rev,
            fp: cur_fp,
            val: Arc::clone(&val),
        });
        if slot.fp == cur_fp && slot.verified_rev == rev {
            return Arc::clone(&slot.val);
        }
        slot.verified_rev = rev;
        slot.fp = cur_fp;
        slot.val = Arc::clone(&val);
        val
    }

    pub fn intext(&self, db: &dyn IrDatabase, id: CiteId) -> Option<Arc<IrGen>> {
        if self.style.intext.is_none() {
            return None;
        }
        let doc = self.doc_memo_ref();
        let rev = doc.doc_revision;
        let shard = &self.cite_shards[(id.0 as usize) & SHARD_MASK];
        {
            let r = shard.read();
            if let Some(cached) = r.intext.get(&id) {
                if cached.verified_rev == rev {
                    return cached.val.clone();
                }
            }
        }
        let cur_fp = self.cite_gen0_fp(db, id);
        {
            let mut w = shard.write();
            if let Some(cached) = w.intext.get_mut(&id) {
                if cached.fp == cur_fp {
                    cached.verified_rev = rev;
                    return cached.val.clone();
                }
            }
        }
        let val = {
            let _pause = PauseRecorderGuard::enter();
            db::intext(db, id)
        };
        let mut w = shard.write();
        w.intext.insert(
            id,
            CachedIntextEntry {
                verified_rev: rev,
                fp: cur_fp,
                val: val.clone(),
            },
        );
        val
    }

    pub fn ir_gen2_add_given_name(&self, db: &dyn IrDatabase, id: CiteId) -> Arc<IrGen> {
        let style = &self.style;
        let has_disamb_cond = self.style_has_disambiguate_cond(db);
        if !style.citation.disambiguate_add_names
            && !style.citation.disambiguate_add_givenname
            && !has_disamb_cond
        {
            return self.ir_gen0(db, id);
        }

        let doc = self.doc_memo_ref();
        let rev = doc.doc_revision;
        let shard = &self.cite_shards[(id.0 as usize) & SHARD_MASK];
        {
            let r = shard.read();
            if let Some(cached) = r.gen2.get(&id) {
                if cached.verified_rev == rev {
                    return Arc::clone(&cached.val);
                }
            }
        }

        let gen0 = self.ir_gen0(db, id);
        let style_epoch_id = self.style_epoch_counter;
        let has_multi = self.has_multiple_disamb_participants(db);
        let (position, ref_id, is_real) = self.cite_position_and_present(db, id);
        let present = self.all_keys.contains(&ref_id);
        let bib_number_if_cite_uses_cnum = if present && self.style_cite_uses_citation_number(db) {
            self.bib_number(db, id).map(|b| b.get())
        } else {
            None
        };

        let is_by_cite_first = is_real
            && position.0 == Position::First
            && style.citation.disambiguate_add_givenname
            && style.citation.givenname_disambiguation_rule == GNDR::ByCite;

        let candidate = {
            let r = shard.read();
            r.gen2.get(&id).cloned()
        };
        if let Some(cached) = candidate {
            let same_base = cached.style_epoch_id == style_epoch_id
                && cached.has_multi == has_multi
                && cached.position == position
                && cached.bib_number_if_cite_uses_cnum == bib_number_if_cite_uses_cnum
                && Arc::ptr_eq(&cached.gen0, &gen0)
                && self.validate_record_frame(db, &cached.frame);
            if same_base {
                let levels_ok = if is_by_cite_first && present {
                    let cur_levels = self.citation_givenname_levels(db, ref_id.clone());
                    cached
                        .by_cite_first_levels
                        .as_ref()
                        .map_or(false, |l| *l == cur_levels)
                } else {
                    cached.by_cite_first_levels.is_none()
                };
                if levels_ok {
                    let mut w = shard.write();
                    if let Some(entry) = w.gen2.get_mut(&id) {
                        if Arc::ptr_eq(&entry.gen0, &gen0) && entry.verified_rev <= rev {
                            entry.verified_rev = rev;
                        }
                    }
                    return cached.val;
                }
            }
        }

        let guard = ActiveRecorderGuard::enter();
        let val = db::ir_gen2_add_given_name(db, id);
        let frame = guard.finish();

        let by_cite_first_levels = if is_by_cite_first && present {
            Some(self.citation_givenname_levels(db, ref_id))
        } else {
            None
        };

        let mut w = shard.write();
        w.gen2.insert(
            id,
            CachedGen2Entry {
                verified_rev: rev,
                style_epoch_id,
                has_multi,
                position,
                bib_number_if_cite_uses_cnum,
                gen0,
                frame,
                by_cite_first_levels,
                val: Arc::clone(&val),
            },
        );
        val
    }

    pub fn ir_gen2_matching_refs(&self, db: &dyn IrDatabase, id: CiteId) -> Arc<Vec<Atom>> {
        let doc = self.doc_memo_ref();
        let rev = doc.doc_revision;
        let shard = &self.cite_shards[(id.0 as usize) & SHARD_MASK];
        {
            let r = shard.read();
            if let Some(cached) = r.matching_refs.get(&id) {
                if cached.verified_rev == rev {
                    return Arc::clone(&cached.val);
                }
            }
        }

        let gen2 = self.ir_gen2_add_given_name(db, id);
        let style_epoch_id = self.style_epoch_counter;
        let has_multi = self.has_multiple_disamb_participants(db);
        let (position, ref_id, _is_real) = self.cite_position_and_present(db, id);
        let present = self.all_keys.contains(&ref_id);
        let bib_number_if_cite_uses_cnum = if present && self.style_cite_uses_citation_number(db) {
            self.bib_number(db, id).map(|b| b.get())
        } else {
            None
        };

        let candidate = {
            let r = shard.read();
            r.matching_refs.get(&id).cloned()
        };
        if let Some(cached) = candidate {
            if cached.style_epoch_id == style_epoch_id
                && cached.has_multi == has_multi
                && cached.position == position
                && cached.bib_number_if_cite_uses_cnum == bib_number_if_cite_uses_cnum
                && Arc::ptr_eq(&cached.gen2, &gen2)
                && self.validate_record_frame(db, &cached.frame)
            {
                let mut w = shard.write();
                if let Some(entry) = w.matching_refs.get_mut(&id) {
                    if Arc::ptr_eq(&entry.gen2, &gen2) {
                        entry.verified_rev = rev;
                    }
                }
                return cached.val;
            }
        }

        let guard = ActiveRecorderGuard::enter();
        let val = db::ir_gen2_matching_refs(db, id);
        let frame = guard.finish();

        let mut w = shard.write();
        w.matching_refs.insert(
            id,
            CachedMatchingRefsEntry {
                verified_rev: rev,
                style_epoch_id,
                has_multi,
                position,
                bib_number_if_cite_uses_cnum,
                gen2,
                frame,
                val: Arc::clone(&val),
            },
        );
        val
    }

    pub fn ir_fully_disambiguated(&self, db: &dyn IrDatabase, id: CiteId) -> Arc<IrGen> {
        let has_disamb_cond = self.style_has_disambiguate_cond(db);
        if !self.style.citation.disambiguate_add_year_suffix && !has_disamb_cond {
            return self.ir_gen2_add_given_name(db, id);
        }

        let doc = self.doc_memo_ref();
        let rev = doc.doc_revision;
        let shard = &self.cite_shards[(id.0 as usize) & SHARD_MASK];
        {
            let r = shard.read();
            if let Some(cached) = r.full_disamb.get(&id) {
                if cached.verified_rev == rev {
                    return Arc::clone(&cached.val);
                }
            }
        }

        let gen2 = self.ir_gen2_add_given_name(db, id);
        let style_epoch_id = self.style_epoch_counter;
        let has_multi = self.has_multiple_disamb_participants(db);
        let (position, ref_id, _is_real) = self.cite_position_and_present(db, id);
        let present = self.all_keys.contains(&ref_id);
        let bib_number_if_cite_uses_cnum = if present && self.style_cite_uses_citation_number(db) {
            self.bib_number(db, id).map(|b| b.get())
        } else {
            None
        };
        let year_suffix = if self.style.citation.disambiguate_add_year_suffix && present {
            self.year_suffix_for(db, ref_id.clone())
        } else {
            None
        };
        let group_flagged = if has_disamb_cond && present {
            self.ref_is_disamb_group_flagged(db, ref_id)
        } else {
            false
        };

        let candidate = {
            let r = shard.read();
            r.full_disamb.get(&id).cloned()
        };
        if let Some(cached) = candidate {
            let cond_ok = !cached.ran_cond_disamb || self.validate_record_frame(db, &cached.frame);
            if cached.style_epoch_id == style_epoch_id
                && cached.has_multi == has_multi
                && cached.position == position
                && cached.bib_number_if_cite_uses_cnum == bib_number_if_cite_uses_cnum
                && cached.year_suffix == year_suffix
                && cached.group_flagged == group_flagged
                && Arc::ptr_eq(&cached.gen2, &gen2)
                && cond_ok
            {
                let mut w = shard.write();
                if let Some(entry) = w.full_disamb.get_mut(&id) {
                    if Arc::ptr_eq(&entry.gen2, &gen2) {
                        entry.verified_rev = rev;
                    }
                }
                return cached.val;
            }
        }

        let (val, ran_cond_disamb, frame) = if has_disamb_cond {
            let guard = ActiveRecorderGuard::enter();
            let v = db::ir_fully_disambiguated(db, id);
            let f = guard.finish();
            (v, true, f)
        } else {
            let _pause = PauseRecorderGuard::enter();
            let v = db::ir_fully_disambiguated(db, id);
            (v, false, RecordFrame::default())
        };

        let mut w = shard.write();
        w.full_disamb.insert(
            id,
            CachedFullDisambEntry {
                verified_rev: rev,
                style_epoch_id,
                has_multi,
                position,
                bib_number_if_cite_uses_cnum,
                year_suffix,
                group_flagged,
                gen2,
                ran_cond_disamb,
                frame,
                val: Arc::clone(&val),
            },
        );
        val
    }

    pub fn year_suffixes(&self, db: &dyn IrDatabase) -> Arc<FnvHashMap<Atom, u32>> {
        record_unbounded();
        Arc::clone(self.doc_memo_ref().year_suffixes.get_or_init(|| {
            let _pause = PauseRecorderGuard::enter();
            db::year_suffixes(db)
        }))
    }

    pub fn year_suffix_for(&self, db: &dyn IrDatabase, ref_id: Atom) -> Option<u32> {
        let ys = self.doc_memo_ref().year_suffixes.get_or_init(|| {
            let _pause = PauseRecorderGuard::enter();
            db::year_suffixes(db)
        });
        ys.get(&ref_id).copied()
    }

    pub fn ambiguity_key_for(
        &self,
        db: &dyn IrDatabase,
        ref_id: Atom,
    ) -> Option<Arc<(SmartString, String)>> {
        if !self.all_keys.contains(&ref_id) {
            return None;
        }
        let Some((entry, _)) = self.ref_entry_and_nonce(&ref_id) else {
            return None;
        };
        let style_epoch_id = self.style_epoch_counter;
        let global_disamb_fp = self.ref_global_disamb_fp_paused(db, &ref_id);
        let bib_number_if_cite_uses_cnum = if self.style_cite_uses_citation_number(db) {
            let ghost_id = self.ghost_cite_id(db, &ref_id);
            self.bib_number(db, ghost_id).map(|b| b.get())
        } else {
            None
        };
        let cur_fp = AmbiguityFp {
            style_epoch_id,
            present: true,
            global_disamb_fp,
            bib_number_if_cite_uses_cnum,
        };
        let memo = entry.memo(style_epoch_id);
        {
            let r = memo.ambiguity_key.read();
            if let Some((fp, ref cached)) = *r {
                if fp == cur_fp {
                    return cached.clone();
                }
            }
        }
        let val = {
            let _pause = PauseRecorderGuard::enter();
            db::ambiguity_key_for(db, ref_id)
        };
        let mut w = memo.ambiguity_key.write();
        *w = Some((cur_fp, val.clone()));
        val
    }

    pub fn has_multiple_disamb_participants(&self, db: &dyn IrDatabase) -> bool {
        *self
            .topology_memo_ref()
            .has_multiple_disamb_participants
            .get_or_init(|| {
                let _pause = PauseRecorderGuard::enter();
                db::has_multiple_disamb_participants(db)
            })
    }

    pub fn disamb_group_flagged(&self, db: &dyn IrDatabase) -> Arc<FnvHashSet<Atom>> {
        record_unbounded();
        Arc::clone(self.doc_memo_ref().disamb_group_flagged.get_or_init(|| {
            let _pause = PauseRecorderGuard::enter();
            db::disamb_group_flagged(db)
        }))
    }

    pub fn ref_is_disamb_group_flagged(&self, db: &dyn IrDatabase, ref_id: Atom) -> bool {
        let flagged = self.doc_memo_ref().disamb_group_flagged.get_or_init(|| {
            let _pause = PauseRecorderGuard::enter();
            db::disamb_group_flagged(db)
        });
        flagged.contains(&ref_id)
    }

    pub fn first_cite_by_ref(&self, db: &dyn IrDatabase) -> Arc<FnvHashMap<Atom, CiteId>> {
        Arc::clone(self.topology_memo_ref().first_cite_by_ref.get_or_init(|| {
            let _pause = PauseRecorderGuard::enter();
            db::first_cite_by_ref(db)
        }))
    }

    #[inline]
    pub fn first_cite_for_ref(&self, db: &dyn IrDatabase, ref_id: Atom) -> Option<CiteId> {
        self.first_cite_by_ref(db).get(&ref_id).copied()
    }

    pub fn ref_used_disambiguate_true(&self, db: &dyn IrDatabase, ref_id: Atom) -> bool {
        let doc = self.doc_memo_ref();
        {
            let r = doc.used_disambiguate_true.read();
            if let Some(&cached) = r.get(&ref_id) {
                return cached;
            }
        }
        let val = {
            let _pause = PauseRecorderGuard::enter();
            db::ref_used_disambiguate_true(db, ref_id.clone())
        };
        let mut w = doc.used_disambiguate_true.write();
        *w.entry(ref_id).or_insert(val)
    }

    pub fn built_cluster(&self, db: &dyn IrDatabase, cluster_id: ClusterId) -> Arc<MarkupOutput> {
        let style = &self.style;
        let is_citation_number_collapse = style.citation.collapse == Some(Collapse::CitationNumber);
        let has_citation_sort = style
            .citation
            .sort
            .as_ref()
            .map_or(false, |s| !s.keys.is_empty());
        let has_non_empty_cite_group = style
            .citation
            .cite_group_delimiter
            .as_opt_str()
            .map_or(false, |s| !s.is_empty());
        let use_grouped_sort = has_citation_sort
            && !is_citation_number_collapse
            && ((style.class == csl::StyleClass::InText && style.citation.collapse.is_some())
                || (has_non_empty_cite_group && style.class != csl::StyleClass::Note));
        let need_cnum = is_citation_number_collapse
            || self.style_cite_uses_citation_number(db)
            || (use_grouped_sort && self.style_cite_sort_uses_citation_number(db));
        let has_intext = style.intext.is_some();

        let slot_opt = self.cluster_slot(cluster_id);
        let Some(sorted_cite_ids) = self.cluster_cites_sorted(db, cluster_id) else {
            return match slot_opt {
                Some(slot) => {
                    let style_epoch_id = self.style_epoch_counter;
                    let fp = BuiltClusterFp {
                        style_epoch_id,
                        suppress_trailing_punctuation: self.suppress_trailing_punctuation,
                        mode: slot.mode.clone(),
                        max_cnum: 0,
                        cites: SmallVec::new(),
                    };
                    {
                        let r = slot.built_cache.read();
                        if let Some(ref c) = *r {
                            if c.fp == fp {
                                return Arc::clone(&c.output);
                            }
                        }
                    }
                    let out = {
                        let _pause = PauseRecorderGuard::enter();
                        db::built_cluster(db, cluster_id)
                    };
                    let mut w = slot.built_cache.write();
                    *w = Some(BuiltClusterCache {
                        fp,
                        _held_irs: SmallVec::new(),
                        _held_intexts: SmallVec::new(),
                        output: Arc::clone(&out),
                    });
                    out
                }
                None => db::built_cluster(db, cluster_id),
            };
        };

        let cite_ids = if use_grouped_sort {
            self.cluster_cites(cluster_id)
        } else {
            sorted_cite_ids
        };

        let Some(slot) = slot_opt else {
            return db::built_cluster(db, cluster_id);
        };
        let cluster_mode = slot.mode.clone();
        let check_intext = has_intext;
        let sorted_refs_opt = if need_cnum {
            Some(self.sorted_refs(db))
        } else {
            None
        };
        let max_cnum = sorted_refs_opt.as_ref().map_or(0, |sr| sr.1.len() as u32);

        let mut held_irs: SmallVec<[Arc<IrGen>; 4]> = SmallVec::with_capacity(cite_ids.len());
        let mut held_intexts: SmallVec<[Option<Arc<IrGen>>; 2]> = SmallVec::new();
        let mut cites_fp: SmallVec<[BuiltCiteFp; 4]> = SmallVec::with_capacity(cite_ids.len());

        for &cid in cite_ids.iter() {
            let ir = self.ir_fully_disambiguated(db, cid);
            let gen4_ptr = Arc::as_ptr(&ir) as usize;
            let cite = self.lookup_cite(cid);
            let cite_ref_id = match &cite {
                CiteData::RealCite { cite, .. } | CiteData::BibliographyGhost { cite } => {
                    &cite.ref_id
                }
            };
            let position = match &cite {
                CiteData::RealCite { .. } => self.cite_position(db, cid),
                CiteData::BibliographyGhost { .. } => (Position::Subsequent, None),
            };
            let bib_number = sorted_refs_opt
                .as_ref()
                .and_then(|sr| sr.1.get(cite_ref_id).copied());
            let (ref_nonce, present) = self.ref_nonce_if_present(cite_ref_id);
            let cnum_ref_present = !use_grouped_sort || present;
            let cite_mode = match &cite {
                CiteData::RealCite { cite, .. } => cite.mode.clone(),
                CiteData::BibliographyGhost { .. } => None,
            };
            let intext_ptr = if check_intext && (cluster_mode.is_some() || cite_mode.is_some()) {
                let it = self.intext(db, cid);
                let ptr = it.as_ref().map(|a| Arc::as_ptr(a) as usize);
                held_intexts.push(it);
                ptr
            } else {
                None
            };
            held_irs.push(ir);
            cites_fp.push(BuiltCiteFp {
                cite_id: cid,
                gen4_ptr,
                ref_nonce,
                position,
                bib_number,
                intext_ptr,
                cnum_ref_present,
            });
        }

        let cur_fp = BuiltClusterFp {
            style_epoch_id: self.style_epoch_counter,
            suppress_trailing_punctuation: self.suppress_trailing_punctuation,
            mode: cluster_mode,
            max_cnum,
            cites: cites_fp,
        };

        {
            let r = slot.built_cache.read();
            if let Some(ref c) = *r {
                if c.fp == cur_fp {
                    return Arc::clone(&c.output);
                }
            }
        }

        let out = {
            let _pause = PauseRecorderGuard::enter();
            db::built_cluster(db, cluster_id)
        };
        let mut w = slot.built_cache.write();
        *w = Some(BuiltClusterCache {
            fp: cur_fp,
            _held_irs: held_irs,
            _held_intexts: held_intexts,
            output: Arc::clone(&out),
        });
        out
    }

    fn bib_entry_fp(&self, db: &dyn IrDatabase, ref_id: &Atom) -> Option<BibEntryFp> {
        if !self.all_keys.contains(ref_id) {
            return None;
        }
        let style_epoch_id = self.style_epoch_counter;
        let doc_rev = self.doc_memo_ref().doc_revision;
        let entry_memo = self
            .ref_entry_and_nonce(ref_id)
            .map(|(entry, _)| entry.memo(style_epoch_id));
        if let Some(ref memo) = entry_memo {
            let r = memo.last_bib_fp.read();
            if let Some((cached_rev, fp)) = *r {
                if cached_rev == doc_rev && fp.style_epoch_id == style_epoch_id {
                    return Some(fp);
                }
            }
        }
        let bib_number_if_bib_uses_cnum = if self.style_bib_uses_citation_number(db) {
            self.ref_bib_number_for(db, ref_id.clone())
        } else {
            Some(1)
        };
        let global_disamb_fp = self.ref_global_disamb_fp_paused(db, ref_id);
        let year_suffix = if self.style.citation.disambiguate_add_year_suffix {
            self.year_suffix_for(db, ref_id.clone())
        } else {
            None
        };
        let used_disambiguate_true = if self.style_has_disambiguate_cond(db) {
            self.ref_used_disambiguate_true(db, ref_id.clone())
        } else {
            false
        };
        let add_names_counts_hash = if self.style.citation.disambiguate_add_names {
            self.citation_add_names_counts_with_hash(db, ref_id).1
        } else {
            0
        };
        let givenname_levels_hash = if self.style.citation.disambiguate_add_givenname
            && self.style.citation.givenname_disambiguation_rule == GNDR::ByCite
        {
            self.citation_givenname_levels_with_hash(db, ref_id).1
        } else {
            0
        };
        let fp = BibEntryFp {
            style_epoch_id,
            present: true,
            bib_number_if_bib_uses_cnum,
            global_disamb_fp,
            year_suffix,
            used_disambiguate_true,
            add_names_counts_hash,
            givenname_levels_hash,
        };
        if let Some(ref memo) = entry_memo {
            *memo.last_bib_fp.write() = Some((doc_rev, fp));
        }
        Some(fp)
    }

    pub fn bib_item_gen0(&self, db: &dyn IrDatabase, ref_id: Atom) -> Option<Arc<IrGen>> {
        let Some((entry, _)) = self.ref_entry_and_nonce(&ref_id) else {
            let _pause = PauseRecorderGuard::enter();
            return db::bib_item_gen0(db, ref_id);
        };
        let Some(cur_fp) = self.bib_entry_fp(db, &ref_id) else {
            let _pause = PauseRecorderGuard::enter();
            return db::bib_item_gen0(db, ref_id);
        };
        let memo = entry.memo(cur_fp.style_epoch_id);
        {
            let r = memo.bib_item_gen0.read();
            if let Some((fp, ref val)) = *r {
                if fp == cur_fp {
                    return val.clone();
                }
            }
        }
        let val = {
            let _pause = PauseRecorderGuard::enter();
            db::bib_item_gen0(db, ref_id)
        };
        let mut w = memo.bib_item_gen0.write();
        *w = Some((cur_fp, val.clone()));
        val
    }

    pub fn bib_item_rendered(
        &self,
        db: &dyn IrDatabase,
        ref_id: Atom,
    ) -> Option<(Arc<MarkupOutput>, usize, usize)> {
        let Some((entry, _)) = self.ref_entry_and_nonce(&ref_id) else {
            let _pause = PauseRecorderGuard::enter();
            return db::bib_item_rendered(db, ref_id);
        };
        let Some(cur_fp) = self.bib_entry_fp(db, &ref_id) else {
            let _pause = PauseRecorderGuard::enter();
            return db::bib_item_rendered(db, ref_id);
        };
        let memo = entry.memo(cur_fp.style_epoch_id);
        {
            let r = memo.bib_item_rendered.read();
            if let Some((fp, ref val)) = *r {
                if fp == cur_fp {
                    return val.clone();
                }
            }
        }
        let val = {
            let _pause = PauseRecorderGuard::enter();
            db::bib_item_rendered(db, ref_id)
        };
        let mut w = memo.bib_item_rendered.write();
        *w = Some((cur_fp, val.clone()));
        val
    }

    pub fn bib_item_rendered_sas(
        &self,
        db: &dyn IrDatabase,
        ref_id: Atom,
        prev_ref_id: Option<Atom>,
    ) -> Option<(Arc<MarkupOutput>, usize, usize)> {
        let has_sas = self
            .style
            .bibliography
            .as_ref()
            .and_then(|b| b.subsequent_author_substitute.as_ref())
            .is_some();
        if !has_sas || prev_ref_id.is_none() {
            return self.bib_item_rendered(db, ref_id);
        }
        let Some((entry, _)) = self.ref_entry_and_nonce(&ref_id) else {
            return db::bib_item_rendered_sas(db, ref_id, prev_ref_id);
        };
        let Some(self_fp) = self.bib_entry_fp(db, &ref_id) else {
            return db::bib_item_rendered_sas(db, ref_id, prev_ref_id);
        };
        let prev_ref = match prev_ref_id.as_ref() {
            Some(pid) => match (self.ref_entry_and_nonce(pid), self.bib_entry_fp(db, pid)) {
                (Some((_, pnonce)), Some(pfp)) => Some((pid.clone(), pnonce, pfp)),
                _ => {
                    let _pause = PauseRecorderGuard::enter();
                    return db::bib_item_rendered_sas(db, ref_id, prev_ref_id);
                }
            },
            None => None,
        };
        let cur_fp = BibSasFp { self_fp, prev_ref };
        let memo = entry.memo(self_fp.style_epoch_id);
        {
            let r = memo.bib_item_rendered_sas.read();
            if let Some((ref fp, ref val)) = *r {
                if *fp == cur_fp {
                    return val.clone();
                }
            }
        }
        let val = {
            let _pause = PauseRecorderGuard::enter();
            db::bib_item_rendered_sas(db, ref_id, prev_ref_id)
        };
        let mut w = memo.bib_item_rendered_sas.write();
        *w = Some((cur_fp, val.clone()));
        val
    }

    #[inline]
    pub fn ref_bib_number_for(&self, db: &dyn IrDatabase, ref_id: Atom) -> Option<u32> {
        let sr = self.sorted_refs(db);
        sr.1.get(&ref_id).map(|bn| bn.get())
    }

    pub fn style_bib_uses_citation_number(&self, db: &dyn IrDatabase) -> bool {
        *self
            .style_epoch_ref()
            .style_bib_uses_citation_number
            .get_or_init(|| {
                let _pause = PauseRecorderGuard::enter();
                db::style_bib_uses_citation_number(db)
            })
    }

    pub fn style_cite_uses_citation_number(&self, db: &dyn IrDatabase) -> bool {
        *self
            .style_epoch_ref()
            .style_cite_uses_citation_number
            .get_or_init(|| {
                let _pause = PauseRecorderGuard::enter();
                db::style_cite_uses_citation_number(db)
            })
    }

    #[inline]
    pub fn bib_item(&self, db: &dyn IrDatabase, ref_id: Atom) -> Arc<MarkupOutput> {
        let _pause = PauseRecorderGuard::enter();
        db::bib_item(db, ref_id)
    }

    #[inline]
    pub fn get_bibliography_map(
        &self,
        db: &dyn IrDatabase,
    ) -> Arc<FnvHashMap<Atom, Arc<MarkupOutput>>> {
        Arc::clone(&self.bibliography_rendered(db).entries)
    }

    #[inline]
    pub fn get_bibliography_offsets(&self, db: &dyn IrDatabase) -> Arc<FnvHashMap<Atom, usize>> {
        Arc::clone(&self.bibliography_rendered(db).offsets)
    }

    #[inline]
    pub fn get_bibliography_trailing(&self, db: &dyn IrDatabase) -> Arc<FnvHashMap<Atom, usize>> {
        Arc::clone(&self.bibliography_rendered(db).trailing)
    }

    pub fn bibliography_rendered(&self, db: &dyn IrDatabase) -> RenderedBibliography {
        self.doc_memo_ref()
            .bibliography_rendered
            .get_or_init(|| {
                let _pause = PauseRecorderGuard::enter();
                db::bibliography_rendered(db)
            })
            .clone()
    }

    pub fn branch_runs(&self, db: &dyn IrDatabase) -> Arc<FreeCondSets> {
        Arc::clone(self.style_epoch_ref().branch_runs.get_or_init(|| {
            let _pause = PauseRecorderGuard::enter();
            db::branch_runs(db)
        }))
    }

    pub fn unique_name_configurations(
        &self,
        db: &dyn IrDatabase,
    ) -> Arc<Vec<(NameVariable, Name)>> {
        Arc::clone(
            self.style_epoch_ref()
                .unique_name_configurations
                .get_or_init(|| {
                    let _pause = PauseRecorderGuard::enter();
                    db::unique_name_configurations(db)
                }),
        )
    }

    pub fn ref_person_names(
        &self,
        db: &dyn IrDatabase,
        ref_id: Atom,
    ) -> Arc<Vec<DisambNameData>> {
        if let Some((entry, _)) = self.ref_entry_and_nonce(&ref_id) {
            if self.all_keys.contains(&ref_id) {
                let memo = entry.memo(self.style_epoch_counter);
                return Arc::clone(memo.person_names.get_or_init(|| {
                    let _pause = PauseRecorderGuard::enter();
                    db::ref_person_names(db, ref_id)
                }));
            }
        }
        Arc::new(Vec::new())
    }

    pub fn all_person_names(&self, db: &dyn IrDatabase) -> Arc<Vec<DisambNameData>> {
        let _pause = PauseRecorderGuard::enter();
        db::all_person_names(db)
    }

    pub fn rendered_name_variants(
        &self,
        db: &dyn IrDatabase,
        el: Name,
        person: PersonName,
        primary: bool,
    ) -> Arc<SmallVec<[EdgeData; 3]>> {
        let epoch = self.style_epoch_ref();
        let shard_idx = hash_variant_key(&el, &person, primary);
        let shard = &epoch.rendered_name_variants[shard_idx];
        let key = (el, person, primary);
        {
            let r = shard.read();
            if let Some(cached) = r.get(&key) {
                return Arc::clone(cached);
            }
        }
        let val = {
            let _pause = PauseRecorderGuard::enter();
            rendered_name_variants(db, key.0.clone(), key.1.clone(), key.2)
        };
        let mut w = shard.write();
        Arc::clone(w.entry(key).or_insert(val))
    }

    fn compute_or_reuse_global_name_disamb(&self, db: &dyn IrDatabase) -> Arc<GlobalNameDisamb> {
        let style = &self.style;
        if !style.citation.disambiguate_add_givenname
            || style.citation.givenname_disambiguation_rule == GNDR::ByCite
        {
            return Arc::new(GlobalNameDisamb::default());
        }
        let epoch_id = self.style_epoch_counter;
        let participants = self.disamb_participants(db);
        let prev_opt = {
            let r = self.saved_global_names.read();
            r.clone()
        };
        if let Some(prev) = prev_opt {
            if prev.style_epoch_id == epoch_id
                && prev.entries.len() == participants.len()
                && prev
                    .entries
                    .iter()
                    .map(|(k, _, _)| k)
                    .eq(participants.iter())
            {
                let mut all_equal = true;
                let mut patched: SmallVec<[(usize, u64, Arc<Vec<DisambNameData>>); 4]> =
                    SmallVec::new();
                for (idx, (k, old_nonce, old_names)) in prev.entries.iter().enumerate() {
                    let (cur_nonce, present) = self.ref_nonce_if_present(k);
                    if !present {
                        all_equal = false;
                        break;
                    }
                    if cur_nonce != *old_nonce {
                        let cur_names = self.ref_person_names(db, k.clone());
                        if *cur_names != **old_names {
                            all_equal = false;
                            break;
                        }
                        patched.push((idx, cur_nonce, cur_names));
                    }
                }
                if all_equal {
                    if !patched.is_empty() {
                        let mut updated_entries = prev.entries.clone();
                        for (idx, cur_nonce, cur_names) in patched {
                            updated_entries[idx].1 = cur_nonce;
                            updated_entries[idx].2 = cur_names;
                        }
                        let saved = Arc::new(SavedGlobalNames {
                            style_epoch_id: epoch_id,
                            entries: updated_entries,
                            value: Arc::clone(&prev.value),
                        });
                        *self.saved_global_names.write() = Some(saved);
                    }
                    return Arc::clone(&prev.value);
                }
            }
        }

        let val = global_name_disamb_passes(db);
        let mut entries = Vec::with_capacity(participants.len());
        for k in participants.iter() {
            let (nonce, _) = self.ref_nonce_if_present(k);
            let names = self.ref_person_names(db, k.clone());
            entries.push((k.clone(), nonce, names));
        }
        let saved = Arc::new(SavedGlobalNames {
            style_epoch_id: epoch_id,
            entries,
            value: Arc::clone(&val),
        });
        *self.saved_global_names.write() = Some(saved);
        val
    }

    #[inline]
    fn global_name_disamb_passes_paused(&self, db: &dyn IrDatabase) -> &Arc<GlobalNameDisamb> {
        self.doc_memo_ref()
            .global_name_disamb_passes
            .get_or_init(|| {
                let _pause = PauseRecorderGuard::enter();
                self.compute_or_reuse_global_name_disamb(db)
            })
    }

    pub fn global_name_disamb_passes(&self, db: &dyn IrDatabase) -> Arc<GlobalNameDisamb> {
        record_unbounded();
        Arc::clone(self.global_name_disamb_passes_paused(db))
    }

    pub fn disambiguated_person_names(
        &self,
        db: &dyn IrDatabase,
    ) -> Arc<FnvHashMap<DisambName, NameDisambPass>> {
        record_unbounded();
        Arc::clone(
            self.doc_memo_ref()
                .disambiguated_person_names
                .get_or_init(|| {
                    let _pause = PauseRecorderGuard::enter();
                    disambiguated_person_names(db)
                }),
        )
    }

    pub fn disambiguated_person_name(
        &self,
        db: &dyn IrDatabase,
        id: DisambName,
    ) -> Option<NameDisambPass> {
        let data = self.lookup_disamb_name(id);
        let (nonce, present) = self.ref_nonce_if_present(&data.ref_id);
        let global = self.global_name_disamb_passes_paused(db);
        let gfp = if present {
            self.ref_global_disamb_fp_paused(db, &data.ref_id)
        } else {
            0
        };
        record_matched_ref(&data.ref_id, nonce, gfp);
        global.get(&data)
    }

    #[inline]
    pub fn disamb_name(&self, e: DisambNameData) -> DisambName {
        self.disamb_name_interner.intern(e)
    }

    #[inline]
    pub fn lookup_disamb_name(&self, id: DisambName) -> DisambNameData {
        self.disamb_name_interner.lookup(id)
    }

    pub fn clusters_cites_sorted(&self, db: &dyn IrDatabase) -> Arc<Vec<ClusterData>> {
        if self.style.citation.sort.is_none() {
            return self.clusters_sorted(db);
        }
        Arc::clone(self.doc_memo_ref().clusters_cites_sorted.get_or_init(|| {
            let _pause = PauseRecorderGuard::enter();
            sort::clusters_cites_sorted(db)
        }))
    }

    pub fn cluster_data_sorted(&self, db: &dyn IrDatabase, id: ClusterId) -> Option<ClusterData> {
        let Some(slot) = self.cluster_slot(id) else {
            let _pause = PauseRecorderGuard::enter();
            return sort::cluster_data_sorted(db, id);
        };
        let Some(mut note_number) = slot.note_number else {
            return None;
        };
        let mode = slot.mode.clone();
        if let Some(ClusterMode::AuthorOnly) = mode {
            note_number = ClusterNumber::OutsideFlow;
        }
        let cites = &slot.cites;
        let has_sort = cites.len() > 1 && self.style.citation.sort.is_some();
        if !has_sort {
            return Some(ClusterData {
                id,
                number: note_number,
                cites: Arc::clone(cites),
            });
        }

        let style_epoch_id = self.style_epoch_counter;
        let need_cnum = self.style_cite_sort_uses_citation_number(db);
        let sorted_refs_opt = if need_cnum {
            Some(self.sorted_refs(db))
        } else {
            None
        };
        let max_cnum = sorted_refs_opt.as_ref().map_or(0, |sr| sr.1.len() as u32);
        let mut cites_fp: SmallVec<[CiteSortEntryFp; 4]> = SmallVec::with_capacity(cites.len());
        for &cid in cites.iter() {
            let data = self.lookup_cite(cid);
            let ref_id = match &data {
                CiteData::RealCite { cite, .. } | CiteData::BibliographyGhost { cite } => {
                    &cite.ref_id
                }
            };
            let (ref_nonce, present) = self.ref_nonce_if_present(ref_id);
            let global_disamb_fp = if present {
                self.ref_global_disamb_fp_paused(db, ref_id)
            } else {
                0
            };
            let bib_number = sorted_refs_opt
                .as_ref()
                .and_then(|sr| sr.1.get(ref_id).copied());
            cites_fp.push(CiteSortEntryFp {
                cite_id: cid,
                ref_nonce,
                present,
                global_disamb_fp,
                bib_number,
            });
        }
        let cur_fp = ClusterSortFp {
            style_epoch_id,
            note_number: Some(note_number),
            mode,
            max_cnum,
            cites: cites_fp,
        };
        {
            let r = slot.sorted_cites_cache.read();
            if let Some((ref fp, ref val)) = *r {
                if *fp == cur_fp {
                    return val.clone();
                }
            }
        }
        let val = {
            let _pause = PauseRecorderGuard::enter();
            sort::cluster_data_sorted(db, id)
        };
        let mut w = slot.sorted_cites_cache.write();
        *w = Some((cur_fp, val.clone()));
        val
    }

    pub fn cluster_cites_sorted(
        &self,
        db: &dyn IrDatabase,
        id: ClusterId,
    ) -> Option<Arc<Vec<CiteId>>> {
        self.cluster_data_sorted(db, id).map(|d| d.cites)
    }

    pub fn cite_positions(
        &self,
        db: &dyn IrDatabase,
    ) -> Arc<FnvHashMap<CiteId, (Position, Option<u32>)>> {
        Arc::clone(self.doc_memo_ref().cite_positions.get_or_init(|| {
            let _pause = PauseRecorderGuard::enter();
            let epoch_id = self.style_epoch_counter;
            let clusters = self.clusters_cites_sorted(db);
            let prev_opt = {
                let r = self.saved_cite_positions.read();
                r.clone()
            };
            if let Some(prev) = prev_opt {
                if prev.style_epoch_id == epoch_id
                    && (Arc::ptr_eq(&prev.clusters, &clusters)
                        || clusters_slice_eq(&prev.clusters, &clusters))
                {
                    return Arc::clone(&prev.positions);
                }
            }
            let positions = db::cite_positions(db);
            *self.saved_cite_positions.write() = Some(Arc::new(SavedCitePositions {
                style_epoch_id: epoch_id,
                clusters,
                positions: Arc::clone(&positions),
            }));
            positions
        }))
    }

    #[inline]
    pub fn cite_position(&self, db: &dyn IrDatabase, key: CiteId) -> (Position, Option<u32>) {
        self.cite_positions(db)
            .get(&key)
            .copied()
            .unwrap_or((Position::Subsequent, None))
    }

    pub fn ref_first_note_numbers(
        &self,
        db: &dyn IrDatabase,
    ) -> Arc<FnvHashMap<Atom, SmallVec<[u32; 2]>>> {
        let (map, hash) = self.ref_first_note_numbers_pair(db);
        record_frnn(*hash);
        Arc::clone(map)
    }

    fn citation_givenname_levels_with_hash(
        &self,
        db: &dyn IrDatabase,
        ref_id: &Atom,
    ) -> (Arc<Vec<(NameVariable, Vec<u8>)>>, u64) {
        let style = &self.style;
        if !style.citation.disambiguate_add_givenname
            || style.citation.givenname_disambiguation_rule != GNDR::ByCite
            || !self.all_keys.contains(ref_id)
        {
            return (Arc::new(Vec::new()), 0);
        }
        let Some((entry, _)) = self.ref_entry_and_nonce(ref_id) else {
            return (Arc::new(Vec::new()), 0);
        };
        let _pause = PauseRecorderGuard::enter();
        let ghost_id = self.ghost_cite_id(db, ref_id);
        let gen2 = self.ir_gen2_add_given_name(db, ghost_id);
        let memo = entry.memo(self.style_epoch_counter);
        {
            let r = memo.givenname_levels.read();
            if let Some((ref cached_gen2, ref cached_levels, h)) = *r {
                if Arc::ptr_eq(cached_gen2, &gen2) {
                    return (Arc::clone(cached_levels), h);
                }
            }
        }
        let vec = db::extract_givenname_levels_from_gen2(&gen2);
        let h = hash_givenname_levels(&vec);
        let arc = Arc::new(vec);
        let mut w = memo.givenname_levels.write();
        if let Some((ref existing_gen2, ref existing_levels, existing_h)) = *w {
            if Arc::ptr_eq(existing_gen2, &gen2) {
                return (Arc::clone(existing_levels), existing_h);
            }
        }
        *w = Some((gen2, Arc::clone(&arc), h));
        (arc, h)
    }

    pub fn citation_givenname_levels(
        &self,
        db: &dyn IrDatabase,
        ref_id: Atom,
    ) -> Arc<Vec<(NameVariable, Vec<u8>)>> {
        self.citation_givenname_levels_with_hash(db, &ref_id).0
    }

    fn citation_add_names_counts_with_hash(
        &self,
        db: &dyn IrDatabase,
        ref_id: &Atom,
    ) -> (Arc<Vec<(NameVariable, Option<usize>)>>, u64) {
        if !self.style.citation.disambiguate_add_names || !self.all_keys.contains(ref_id) {
            return (Arc::new(Vec::new()), 0);
        }
        let Some((entry, _)) = self.ref_entry_and_nonce(ref_id) else {
            return (Arc::new(Vec::new()), 0);
        };
        let _pause = PauseRecorderGuard::enter();
        let ghost_id = self.ghost_cite_id(db, ref_id);
        let gen2 = self.ir_gen2_add_given_name(db, ghost_id);
        let memo = entry.memo(self.style_epoch_counter);
        {
            let r = memo.add_names_counts.read();
            if let Some((ref cached_gen2, ref cached_counts, h)) = *r {
                if Arc::ptr_eq(cached_gen2, &gen2) {
                    return (Arc::clone(cached_counts), h);
                }
            }
        }
        let vec = db::extract_add_names_counts_from_gen2(&gen2);
        let h = hash_add_names_counts(&vec);
        let arc = Arc::new(vec);
        let mut w = memo.add_names_counts.write();
        if let Some((ref existing_gen2, ref existing_counts, existing_h)) = *w {
            if Arc::ptr_eq(existing_gen2, &gen2) {
                return (Arc::clone(existing_counts), existing_h);
            }
        }
        *w = Some((gen2, Arc::clone(&arc), h));
        (arc, h)
    }

    pub fn citation_add_names_counts(
        &self,
        db: &dyn IrDatabase,
        ref_id: Atom,
    ) -> Arc<Vec<(NameVariable, Option<usize>)>> {
        self.citation_add_names_counts_with_hash(db, &ref_id).0
    }

    pub fn bib_sort_key(&self, db: &dyn IrDatabase, ref_id: Atom) -> Option<Arc<Demoting>> {
        let style = &self.style;
        let sort = style.bibliography.as_ref()?.sort.as_ref()?;
        if sort.keys.is_empty() || self.style_bib_sort_uses_citation_number(db) {
            return None;
        }
        if !self.all_keys.contains(&ref_id) {
            return None;
        }
        let Some((entry, _)) = self.ref_entry_and_nonce(&ref_id) else {
            return None;
        };
        let style_epoch_id = self.style_epoch_counter;
        let global_disamb_fp = self.ref_global_disamb_fp_paused(db, &ref_id);
        let cur_fp = BibSortFp {
            style_epoch_id,
            present: true,
            global_disamb_fp,
        };
        let memo = entry.memo(style_epoch_id);
        {
            let r = memo.bib_sort_key.read();
            if let Some((fp, ref val)) = *r {
                if fp == cur_fp {
                    return val.clone();
                }
            }
        }
        let val = {
            let _pause = PauseRecorderGuard::enter();
            sort::bib_sort_key(db, ref_id)
        };
        let mut w = memo.bib_sort_key.write();
        *w = Some((cur_fp, val.clone()));
        val
    }

    pub fn style_bib_sort_uses_citation_number(&self, db: &dyn IrDatabase) -> bool {
        *self
            .style_epoch_ref()
            .style_bib_sort_uses_citation_number
            .get_or_init(|| {
                let _pause = PauseRecorderGuard::enter();
                sort::style_bib_sort_uses_citation_number(db)
            })
    }

    pub fn style_cite_sort_uses_citation_number(&self, db: &dyn IrDatabase) -> bool {
        *self
            .style_epoch_ref()
            .style_cite_sort_uses_citation_number
            .get_or_init(|| {
                let _pause = PauseRecorderGuard::enter();
                sort::style_cite_sort_uses_citation_number(db)
            })
    }

    pub fn sorted_refs(&self, db: &dyn IrDatabase) -> Arc<(Vec<Atom>, FnvHashMap<Atom, BibNumber>)> {
        Arc::clone(self.doc_memo_ref().sorted_refs.get_or_init(|| {
            let _pause = PauseRecorderGuard::enter();
            sort::sorted_refs(db)
        }))
    }

    #[inline]
    pub fn bibliography_no_sort(&self) -> bool {
        self.bibliography_no_sort
    }

    pub fn set_bibliography_no_sort(&mut self, val: bool) {
        if self.bibliography_no_sort == val {
            return;
        }
        self.bibliography_no_sort = val;
        self.bump_doc_revision();
    }

    #[inline]
    pub fn suppress_trailing_punctuation(&self) -> bool {
        self.suppress_trailing_punctuation
    }

    pub fn set_suppress_trailing_punctuation(&mut self, val: bool) {
        if self.suppress_trailing_punctuation == val {
            return;
        }
        self.suppress_trailing_punctuation = val;
        // `built_cluster` checks `self.suppress_trailing_punctuation` directly in BuiltClusterFp;
        // bump doc revision so any `doc_revision` checks refresh cleanly without touching Cite shards.
        self.bump_doc_revision();
    }

    #[inline]
    pub fn bib_number(&self, db: &dyn IrDatabase, id: CiteId) -> Option<BibNumber> {
        let cite = self.lookup_cite(id);
        let ref_id = match cite {
            CiteData::RealCite { ref cite, .. } | CiteData::BibliographyGhost { ref cite } => {
                &cite.ref_id
            }
        };
        let sr = self.sorted_refs(db);
        sr.1.get(ref_id).copied()
    }
}

/// Implements [`StyleDatabase`], [`LocaleDatabase`], [`CiteDatabase`], and [`IrDatabase`] for a
/// container struct that stores an [`IrStore`] in `$field` (while also implementing [`HasFetcher`]
/// and [`ImplementationDetails`]).
#[macro_export]
macro_rules! delegate_ir_database {
    ($ty:ty, $field:ident) => {
        impl citeproc_db::StyleDatabase for $ty {
            fn style(&self) -> std::sync::Arc<csl::Style> {
                self.$field.style()
            }
            fn set_style(&mut self, style: std::sync::Arc<csl::Style>) {
                self.$field.set_style(style);
            }
            fn formatter(&self) -> citeproc_io::output::markup::Markup {
                self.$field.formatter()
            }
            fn set_formatter(&mut self, formatter: citeproc_io::output::markup::Markup) {
                self.$field.set_formatter(formatter);
            }
            fn name_info_citation(&self) -> (Option<citeproc_io::SmartString>, std::sync::Arc<csl::Name>) {
                self.$field.name_info_citation(self)
            }
            fn name_info_bibliography(
                &self,
            ) -> (Option<citeproc_io::SmartString>, std::sync::Arc<csl::Name>) {
                self.$field.name_info_bibliography(self)
            }
            fn name_configurations(
                &self,
            ) -> std::sync::Arc<Vec<(csl::NameVariable, csl::Name)>> {
                self.$field.name_configurations(self)
            }
        }

        impl citeproc_db::LocaleDatabase for $ty {
            fn locale_input_xml(&self, key: csl::locale::Lang) -> std::sync::Arc<String> {
                self.$field.locale_input_xml(key)
            }
            fn set_locale_input_xml(&mut self, key: csl::locale::Lang, xml: std::sync::Arc<String>) {
                self.$field.set_locale_input_xml(key, xml);
            }
            fn locale_input_langs(&self) -> std::sync::Arc<fnv::FnvHashSet<csl::locale::Lang>> {
                self.$field.locale_input_langs()
            }
            fn set_locale_input_langs(
                &mut self,
                langs: std::sync::Arc<fnv::FnvHashSet<csl::locale::Lang>>,
            ) {
                self.$field.set_locale_input_langs(langs);
            }
            fn default_lang_override(&self) -> Option<csl::locale::Lang> {
                self.$field.default_lang_override()
            }
            fn set_default_lang_override(&mut self, lang: Option<csl::locale::Lang>) {
                self.$field.set_default_lang_override(lang);
            }
            fn locale_xml(&self, key: csl::locale::Lang) -> Option<std::sync::Arc<String>> {
                self.$field.locale_xml(self, key)
            }
            fn inline_locale(
                &self,
                key: Option<csl::locale::Lang>,
            ) -> Option<std::sync::Arc<csl::Locale>> {
                self.$field.inline_locale(self, key)
            }
            fn parsed_locale(
                &self,
                key: csl::locale::LocaleSource,
            ) -> Option<std::sync::Arc<csl::Locale>> {
                self.$field.parsed_locale(self, key)
            }
            fn merged_locale(&self, key: csl::locale::Lang) -> std::sync::Arc<csl::Locale> {
                self.$field.merged_locale(self, key)
            }
            fn default_locale(&self) -> std::sync::Arc<csl::Locale> {
                self.$field.default_locale(self)
            }
            fn default_lang(&self) -> csl::locale::Lang {
                self.$field.default_lang(self)
            }
        }

        impl citeproc_db::CiteDatabase for $ty {
            fn reference_input(&self, key: csl::Atom) -> std::sync::Arc<citeproc_io::Reference> {
                self.$field.reference_input(key)
            }
            fn set_reference_input(
                &mut self,
                key: csl::Atom,
                refr: std::sync::Arc<citeproc_io::Reference>,
            ) {
                self.$field.set_reference_input(key, refr);
            }
            fn reference(&self, key: csl::Atom) -> Option<std::sync::Arc<citeproc_io::Reference>> {
                self.$field.reference(key)
            }
            fn all_keys(&self) -> std::sync::Arc<indexmap::set::IndexSet<csl::Atom>> {
                self.$field.all_keys()
            }
            fn set_all_keys(&mut self, keys: std::sync::Arc<indexmap::set::IndexSet<csl::Atom>>) {
                self.$field.set_all_keys(keys);
            }
            fn all_uncited(&self) -> std::sync::Arc<citeproc_db::Uncited> {
                self.$field.all_uncited()
            }
            fn set_all_uncited(&mut self, uncited: std::sync::Arc<citeproc_db::Uncited>) {
                self.$field.set_all_uncited(uncited);
            }
            fn all_cluster_ids(&self) -> std::sync::Arc<fnv::FnvHashSet<citeproc_db::ClusterId>> {
                self.$field.all_cluster_ids()
            }
            fn set_all_cluster_ids(
                &mut self,
                ids: std::sync::Arc<fnv::FnvHashSet<citeproc_db::ClusterId>>,
            ) {
                self.$field.set_all_cluster_ids(ids);
            }
            fn clusters_ordered(&self) -> std::sync::Arc<Vec<citeproc_db::ClusterId>> {
                self.$field.clusters_ordered()
            }
            fn set_clusters_ordered(&mut self, ordered: std::sync::Arc<Vec<citeproc_db::ClusterId>>) {
                self.$field.set_clusters_ordered(ordered);
            }
            fn cluster_note_number(
                &self,
                key: citeproc_db::ClusterId,
            ) -> Option<citeproc_db::ClusterNumber> {
                self.$field.cluster_note_number(key)
            }
            fn set_cluster_note_number(
                &mut self,
                key: citeproc_db::ClusterId,
                num: Option<citeproc_db::ClusterNumber>,
            ) {
                self.$field.set_cluster_note_number(key, num);
            }
            fn cluster_mode(&self, key: citeproc_db::ClusterId) -> Option<citeproc_io::ClusterMode> {
                self.$field.cluster_mode(key)
            }
            fn set_cluster_mode(
                &mut self,
                key: citeproc_db::ClusterId,
                mode: Option<citeproc_io::ClusterMode>,
            ) {
                self.$field.set_cluster_mode(key, mode);
            }
            fn cluster_cites(
                &self,
                key: citeproc_db::ClusterId,
            ) -> std::sync::Arc<Vec<citeproc_db::CiteId>> {
                self.$field.cluster_cites(key)
            }
            fn set_cluster_cites(
                &mut self,
                key: citeproc_db::ClusterId,
                cites: std::sync::Arc<Vec<citeproc_db::CiteId>>,
            ) {
                self.$field.set_cluster_cites(key, cites);
            }
            fn cite(&self, data: citeproc_db::CiteData) -> citeproc_db::CiteId {
                self.$field.cite(data)
            }
            fn lookup_cite(&self, id: citeproc_db::CiteId) -> citeproc_db::CiteData {
                self.$field.lookup_cite(id)
            }
            fn ghost_cite(
                &self,
                ref_id: csl::Atom,
            ) -> std::sync::Arc<citeproc_io::Cite<citeproc_io::output::markup::Markup>> {
                self.$field.ghost_cite(self, ref_id)
            }
            fn cited_keys(&self) -> std::sync::Arc<indexmap::set::IndexSet<csl::Atom>> {
                self.$field.cited_keys(self)
            }
            fn cited_keys_ordered(&self) -> std::sync::Arc<Vec<csl::Atom>> {
                self.$field.cited_keys_ordered(self)
            }
            fn disamb_participants(&self) -> std::sync::Arc<indexmap::set::IndexSet<csl::Atom>> {
                self.$field.disamb_participants(self)
            }
            fn all_cite_ids(&self) -> std::sync::Arc<Vec<citeproc_db::CiteId>> {
                self.$field.all_cite_ids(self)
            }
            fn clusters_sorted(&self) -> std::sync::Arc<Vec<citeproc_db::ClusterData>> {
                self.$field.clusters_sorted(self)
            }
        }

        impl $crate::db::IrDatabase for $ty {
            fn ref_dfa(
                &self,
                key: csl::Atom,
            ) -> Option<std::sync::Arc<$crate::disamb::Dfa>> {
                self.$field.ref_dfa(self, key)
            }
            fn all_ref_dfas(
                &self,
            ) -> std::sync::Arc<fnv::FnvHashMap<csl::Atom, std::sync::Arc<$crate::disamb::Dfa>>>
            {
                self.$field.all_ref_dfas(self)
            }
            fn ref_first_edges_of(&self, key: csl::Atom) -> $crate::disamb::FirstEdges {
                self.$field.ref_first_edges_of(self, key)
            }
            fn ref_first_edges(&self) -> std::sync::Arc<$crate::disamb::FirstEdgeIndex> {
                self.$field.ref_first_edges(self)
            }
            fn ref_candidates_for_first_edge(
                &self,
                first: Option<$crate::disamb::EdgeData>,
            ) -> std::sync::Arc<Vec<csl::Atom>> {
                self.$field.ref_candidates_for_first_edge(self, first)
            }
            fn any_ref_dfa_exceeded(&self) -> bool {
                self.$field.any_ref_dfa_exceeded(self)
            }
            fn default_localized_quotes(&self) -> citeproc_io::output::LocalizedQuotes {
                self.$field.default_localized_quotes(self)
            }
            fn default_effective_locale(&self) -> Option<csl::Atom> {
                self.$field.default_effective_locale(self)
            }
            fn style_direct_deps(&self) -> ($crate::disamb::StyleDirectDeps, bool) {
                self.$field.style_direct_deps(self)
            }
            fn style_has_disambiguate_cond(&self) -> bool {
                self.$field.style_has_disambiguate_cond(self)
            }
            fn style_uses_explicit_year_suffix(&self) -> bool {
                self.$field.style_uses_explicit_year_suffix(self)
            }
            fn direct_ref_nfa(
                &self,
                key: $crate::disamb::DirectNfaKey,
            ) -> Option<std::sync::Arc<$crate::disamb::CachedNfa>> {
                self.$field.direct_ref_nfa(self, key)
            }
            fn identical_name_formatter(
                &self,
                key: $crate::disamb::DirectNfaKey,
                index: u32,
            ) -> Option<std::sync::Arc<$crate::store::RefNameIR>> {
                self.$field.identical_name_formatter(self, key, index)
            }
            fn name_variant_matcher(
                &self,
                id: $crate::disamb::DisambName,
            ) -> std::sync::Arc<$crate::store::NameVariantMatcher> {
                self.$field.name_variant_matcher(self, id)
            }
            fn edge_stream_matches_ref(
                &self,
                edges: Vec<$crate::disamb::EdgeData>,
                ref_id: csl::Atom,
            ) -> bool {
                self.$field.edge_stream_matches_ref(self, edges, ref_id)
            }
            fn ir_gen0(&self, key: citeproc_db::CiteId) -> std::sync::Arc<$crate::db::IrGen> {
                self.$field.ir_gen0(self, key)
            }
            fn ir_gen2_add_given_name(
                &self,
                key: citeproc_db::CiteId,
            ) -> std::sync::Arc<$crate::db::IrGen> {
                self.$field.ir_gen2_add_given_name(self, key)
            }
            fn ir_gen2_matching_refs(
                &self,
                id: citeproc_db::CiteId,
            ) -> std::sync::Arc<Vec<csl::Atom>> {
                self.$field.ir_gen2_matching_refs(self, id)
            }
            fn year_suffixes(&self) -> std::sync::Arc<fnv::FnvHashMap<csl::Atom, u32>> {
                self.$field.year_suffixes(self)
            }
            fn ambiguity_key_for(
                &self,
                ref_id: csl::Atom,
            ) -> Option<std::sync::Arc<(citeproc_io::SmartString, String)>> {
                self.$field.ambiguity_key_for(self, ref_id)
            }
            fn has_multiple_disamb_participants(&self) -> bool {
                self.$field.has_multiple_disamb_participants(self)
            }
            fn disamb_group_flagged(&self) -> std::sync::Arc<fnv::FnvHashSet<csl::Atom>> {
                self.$field.disamb_group_flagged(self)
            }
            fn ref_is_disamb_group_flagged(&self, ref_id: csl::Atom) -> bool {
                self.$field.ref_is_disamb_group_flagged(self, ref_id)
            }
            fn first_cite_by_ref(
                &self,
            ) -> std::sync::Arc<fnv::FnvHashMap<csl::Atom, citeproc_db::CiteId>> {
                self.$field.first_cite_by_ref(self)
            }
            fn first_cite_for_ref(&self, ref_id: csl::Atom) -> Option<citeproc_db::CiteId> {
                self.$field.first_cite_for_ref(self, ref_id)
            }
            fn ref_used_disambiguate_true(&self, ref_id: csl::Atom) -> bool {
                self.$field.ref_used_disambiguate_true(self, ref_id)
            }
            fn year_suffix_for(&self, ref_id: csl::Atom) -> Option<u32> {
                self.$field.year_suffix_for(self, ref_id)
            }
            fn ir_fully_disambiguated(
                &self,
                key: citeproc_db::CiteId,
            ) -> std::sync::Arc<$crate::db::IrGen> {
                self.$field.ir_fully_disambiguated(self, key)
            }
            fn built_cluster(
                &self,
                key: citeproc_db::ClusterId,
            ) -> std::sync::Arc<
                <citeproc_io::output::markup::Markup as citeproc_io::output::OutputFormat>::Output,
            > {
                self.$field.built_cluster(self, key)
            }
            fn intext(
                &self,
                key: citeproc_db::CiteId,
            ) -> Option<std::sync::Arc<$crate::db::IrGen>> {
                self.$field.intext(self, key)
            }
            fn bib_item_gen0(
                &self,
                ref_id: csl::Atom,
            ) -> Option<std::sync::Arc<$crate::db::IrGen>> {
                self.$field.bib_item_gen0(self, ref_id)
            }
            fn bib_item_rendered(
                &self,
                ref_id: csl::Atom,
            ) -> Option<(
                std::sync::Arc<
                    <citeproc_io::output::markup::Markup as citeproc_io::output::OutputFormat>::Output,
                >,
                usize,
                usize,
            )> {
                self.$field.bib_item_rendered(self, ref_id)
            }
            fn bib_item_rendered_sas(
                &self,
                ref_id: csl::Atom,
                prev_ref_id: Option<csl::Atom>,
            ) -> Option<(
                std::sync::Arc<
                    <citeproc_io::output::markup::Markup as citeproc_io::output::OutputFormat>::Output,
                >,
                usize,
                usize,
            )> {
                self.$field.bib_item_rendered_sas(self, ref_id, prev_ref_id)
            }
            fn ref_bib_number_for(&self, ref_id: csl::Atom) -> Option<u32> {
                self.$field.ref_bib_number_for(self, ref_id)
            }
            fn style_bib_uses_citation_number(&self) -> bool {
                self.$field.style_bib_uses_citation_number(self)
            }
            fn style_cite_uses_citation_number(&self) -> bool {
                self.$field.style_cite_uses_citation_number(self)
            }
            fn bib_item(
                &self,
                ref_id: csl::Atom,
            ) -> std::sync::Arc<
                <citeproc_io::output::markup::Markup as citeproc_io::output::OutputFormat>::Output,
            > {
                self.$field.bib_item(self, ref_id)
            }
            fn get_bibliography_map(
                &self,
            ) -> std::sync::Arc<
                fnv::FnvHashMap<
                    csl::Atom,
                    std::sync::Arc<
                        <citeproc_io::output::markup::Markup as citeproc_io::output::OutputFormat>::Output,
                    >,
                >,
            > {
                self.$field.get_bibliography_map(self)
            }
            fn get_bibliography_offsets(
                &self,
            ) -> std::sync::Arc<fnv::FnvHashMap<csl::Atom, usize>> {
                self.$field.get_bibliography_offsets(self)
            }
            fn get_bibliography_trailing(
                &self,
            ) -> std::sync::Arc<fnv::FnvHashMap<csl::Atom, usize>> {
                self.$field.get_bibliography_trailing(self)
            }
            fn bibliography_rendered(&self) -> $crate::db::RenderedBibliography {
                self.$field.bibliography_rendered(self)
            }
            fn branch_runs(&self) -> std::sync::Arc<$crate::disamb::FreeCondSets> {
                self.$field.branch_runs(self)
            }
            fn unique_name_configurations(
                &self,
            ) -> std::sync::Arc<Vec<(csl::NameVariable, csl::Name)>> {
                self.$field.unique_name_configurations(self)
            }
            fn ref_person_names(
                &self,
                ref_id: csl::Atom,
            ) -> std::sync::Arc<Vec<$crate::disamb::DisambNameData>> {
                self.$field.ref_person_names(self, ref_id)
            }
            fn all_person_names(&self) -> std::sync::Arc<Vec<$crate::disamb::DisambNameData>> {
                self.$field.all_person_names(self)
            }
            fn rendered_name_variants(
                &self,
                el: csl::Name,
                person: citeproc_io::PersonName,
                primary: bool,
            ) -> std::sync::Arc<$crate::store::SmallVec<[$crate::disamb::EdgeData; 3]>> {
                self.$field.rendered_name_variants(self, el, person, primary)
            }
            fn global_name_disamb_passes(
                &self,
            ) -> std::sync::Arc<$crate::store::GlobalNameDisamb> {
                self.$field.global_name_disamb_passes(self)
            }
            fn disambiguated_person_names(
                &self,
            ) -> std::sync::Arc<
                fnv::FnvHashMap<
                    $crate::disamb::DisambName,
                    $crate::store::NameDisambPass,
                >,
            > {
                self.$field.disambiguated_person_names(self)
            }
            fn disambiguated_person_name(
                &self,
                id: $crate::disamb::DisambName,
            ) -> Option<$crate::store::NameDisambPass> {
                self.$field.disambiguated_person_name(self, id)
            }
            fn disamb_name(&self, e: $crate::disamb::DisambNameData) -> $crate::disamb::DisambName {
                self.$field.disamb_name(e)
            }
            fn lookup_disamb_name(
                &self,
                id: $crate::disamb::DisambName,
            ) -> $crate::disamb::DisambNameData {
                self.$field.lookup_disamb_name(id)
            }
            fn clusters_cites_sorted(
                &self,
            ) -> std::sync::Arc<Vec<citeproc_db::ClusterData>> {
                self.$field.clusters_cites_sorted(self)
            }
            fn cluster_data_sorted(
                &self,
                id: citeproc_db::ClusterId,
            ) -> Option<citeproc_db::ClusterData> {
                self.$field.cluster_data_sorted(self, id)
            }
            fn cluster_cites_sorted(
                &self,
                id: citeproc_db::ClusterId,
            ) -> Option<std::sync::Arc<Vec<citeproc_db::CiteId>>> {
                self.$field.cluster_cites_sorted(self, id)
            }
            fn cite_positions(
                &self,
            ) -> std::sync::Arc<
                fnv::FnvHashMap<citeproc_db::CiteId, (csl::Position, Option<u32>)>,
            > {
                self.$field.cite_positions(self)
            }
            fn cite_position(&self, key: citeproc_db::CiteId) -> (csl::Position, Option<u32>) {
                self.$field.cite_position(self, key)
            }
            fn ref_first_note_numbers(
                &self,
            ) -> std::sync::Arc<fnv::FnvHashMap<csl::Atom, $crate::store::SmallVec<[u32; 2]>>> {
                self.$field.ref_first_note_numbers(self)
            }
            fn citation_givenname_levels(
                &self,
                ref_id: csl::Atom,
            ) -> std::sync::Arc<Vec<(csl::NameVariable, Vec<u8>)>> {
                self.$field.citation_givenname_levels(self, ref_id)
            }
            fn citation_add_names_counts(
                &self,
                ref_id: csl::Atom,
            ) -> std::sync::Arc<Vec<(csl::NameVariable, Option<usize>)>> {
                self.$field.citation_add_names_counts(self, ref_id)
            }
            fn bib_sort_key(&self, ref_id: csl::Atom) -> Option<std::sync::Arc<$crate::store::Demoting>> {
                self.$field.bib_sort_key(self, ref_id)
            }
            fn style_bib_sort_uses_citation_number(&self) -> bool {
                self.$field.style_bib_sort_uses_citation_number(self)
            }
            fn style_cite_sort_uses_citation_number(&self) -> bool {
                self.$field.style_cite_sort_uses_citation_number(self)
            }
            fn sorted_refs(
                &self,
            ) -> std::sync::Arc<(Vec<csl::Atom>, fnv::FnvHashMap<csl::Atom, $crate::store::BibNumber>)>
            {
                self.$field.sorted_refs(self)
            }
            fn bibliography_no_sort(&self) -> bool {
                self.$field.bibliography_no_sort()
            }
            fn set_bibliography_no_sort(&mut self, val: bool) {
                self.$field.set_bibliography_no_sort(val);
            }
            fn suppress_trailing_punctuation(&self) -> bool {
                self.$field.suppress_trailing_punctuation()
            }
            fn set_suppress_trailing_punctuation(&mut self, val: bool) {
                self.$field.set_suppress_trailing_punctuation(val);
            }
            fn bib_number(&self, id: citeproc_db::CiteId) -> Option<$crate::store::BibNumber> {
                self.$field.bib_number(self, id)
            }
        }
    };
}
