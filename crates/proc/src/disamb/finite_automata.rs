// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2019 Corporation for Digital Scholarship

use crate::db::IrDatabase;
use crate::prelude::SmartString;
use citeproc_io::output::{markup::Markup, OutputFormat};
use csl::{FnvHashMap, FnvHashSet, FnvHasher};
use smallvec::SmallVec;
use std::fmt::{self, Formatter, Write};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// Maximum number of DFA states allowed during NFA->DFA powerset construction.
pub const MAX_DFA_STATES: usize = 256;
/// Maximum number of NFA nodes allowed before skipping NFA->DFA construction entirely.
pub const MAX_NFA_NODES: usize = 4096;
/// Maximum cursor steps allowed in `accepts_data` to guarantee bounded runtime.
const MAX_MATCH_STEPS: usize = 8192;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct NodeIndex(pub u32);

impl NodeIndex {
    #[inline]
    pub const fn new(x: usize) -> Self {
        Self(x as u32)
    }

    #[inline]
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// Compact inline-backed sorted unique set of `NodeIndex` (zero heap allocation for <=4 states).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct SmallNodeSet(SmallVec<[NodeIndex; 4]>);

#[allow(dead_code)]
impl SmallNodeSet {
    #[inline]
    pub fn new() -> Self {
        Self(SmallVec::new())
    }

    #[inline]
    pub fn insert(&mut self, node: NodeIndex) -> bool {
        if let Some(&last) = self.0.last() {
            if node > last {
                self.0.push(node);
                return true;
            }
            if node == last {
                return false;
            }
        }
        match self.0.binary_search(&node) {
            Ok(_) => false,
            Err(pos) => {
                self.0.insert(pos, node);
                true
            }
        }
    }

    #[inline]
    pub fn contains(&self, node: &NodeIndex) -> bool {
        if self.0.len() <= 8 {
            self.0.contains(node)
        } else {
            self.0.binary_search(node).is_ok()
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[inline]
    pub fn iter(&self) -> core::slice::Iter<'_, NodeIndex> {
        self.0.iter()
    }
}

impl<'a> IntoIterator for &'a SmallNodeSet {
    type Item = &'a NodeIndex;
    type IntoIter = core::slice::Iter<'a, NodeIndex>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

// XXX(pandoc): maybe force this to be a string and coerce pandoc output into a string
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum EdgeData<O = <Markup as OutputFormat>::Output> {
    Output(O),

    // The rest are synchronised with fields on CiteContext and IR.
    Locator,
    NotUsed,
    LocatorLabel,

    /// TODO: add a parameter to Dfa::accepts_data to supply the actual year suffix for the particular reference.
    YearSuffix,

    /// Not for DFA matching, must be turned into YearSuffix via `RefIR::keep_first_ysh` before DFA construction
    YearSuffixExplicit,
    /// Not for DFA matching, must be turned into YearSuffix via `RefIR::keep_first_ysh` before DFA construction
    YearSuffixPlain,

    CitationNumber,
    CitationNumberLabel,

    // TODO: treat this specially? Does it help you disambiguate back-referencing cites?
    Frnn,
    FrnnLabel,

    /// The accessed date, which should not help disambiguate cites.
    Accessed,
}

impl EdgeData {
    #[inline]
    pub(crate) fn match_output_str<'d>(w: &str, t: &'d str) -> Option<Option<&'d str>> {
        let wb = w.as_bytes();
        let tb = t.as_bytes();
        if wb.len() == tb.len() {
            if wb == tb {
                Some(None)
            } else {
                None
            }
        } else if !wb.is_empty() && tb.len() > wb.len() && tb[..wb.len()] == *wb {
            // Since `wb` is valid UTF-8 and matches `tb[..wb.len()]`, `wb.len()` is a UTF-8 boundary in `t`.
            Some(Some(&t[wb.len()..]))
        } else {
            None
        }
    }

    #[inline]
    pub(crate) fn match_edge_token<'d>(&self, token: &'d EdgeData) -> Option<Option<&'d str>> {
        match (self, token) {
            (EdgeData::Output(w), EdgeData::Output(t)) => {
                Self::match_output_str(w.as_str(), t.as_str())
            }
            (w, t) if w == t => Some(None),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum NfaEdge {
    Epsilon,
    Token(EdgeData),
}

impl From<EdgeData> for NfaEdge {
    fn from(edge: EdgeData) -> Self {
        NfaEdge::Token(edge)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RawNfaEdge {
    source: u32,
    target: u32,
    next_out: u32,
    pub weight: NfaEdge,
}

impl RawNfaEdge {
    #[inline]
    pub fn source(&self) -> NodeIndex {
        NodeIndex(self.source)
    }

    #[inline]
    pub fn target(&self) -> NodeIndex {
        NodeIndex(self.target)
    }
}

#[derive(Copy, Clone)]
pub struct NfaEdgeRef<'a> {
    target: u32,
    weight: &'a NfaEdge,
}

impl<'a> NfaEdgeRef<'a> {
    #[inline]
    pub fn target(self) -> NodeIndex {
        NodeIndex(self.target)
    }

    #[inline]
    pub fn weight(self) -> &'a NfaEdge {
        self.weight
    }
}

pub struct NfaEdges<'a> {
    edges: &'a [RawNfaEdge],
    cur: u32,
}

impl<'a> Iterator for NfaEdges<'a> {
    type Item = NfaEdgeRef<'a>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.cur == u32::MAX {
            return None;
        }
        let edge = &self.edges[self.cur as usize];
        self.cur = edge.next_out;
        Some(NfaEdgeRef {
            target: edge.target,
            weight: &edge.weight,
        })
    }
}

#[derive(Debug, Clone)]
pub struct NfaGraph {
    node_first_edge: Vec<u32>,
    edges: Vec<RawNfaEdge>,
}

impl Default for NfaGraph {
    fn default() -> Self {
        Self::new()
    }
}

impl PartialEq for NfaGraph {
    fn eq(&self, other: &Self) -> bool {
        self.node_first_edge.len() == other.node_first_edge.len()
            && self.edges.len() == other.edges.len()
            && self.edges.iter().zip(other.edges.iter()).all(|(a, b)| {
                a.source == b.source && a.target == b.target && a.weight == b.weight
            })
    }
}

impl Eq for NfaGraph {}

#[allow(dead_code)]
impl NfaGraph {
    #[inline]
    pub fn new() -> Self {
        Self {
            node_first_edge: Vec::new(),
            edges: Vec::new(),
        }
    }

    #[inline]
    pub fn with_capacity(nodes: usize, edges: usize) -> Self {
        Self {
            node_first_edge: Vec::with_capacity(nodes),
            edges: Vec::with_capacity(edges),
        }
    }

    #[inline]
    pub fn node_count(&self) -> usize {
        self.node_first_edge.len()
    }

    #[inline]
    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }

    #[inline]
    pub fn add_node(&mut self, _: ()) -> NodeIndex {
        let idx = self.node_first_edge.len() as u32;
        self.node_first_edge.push(u32::MAX);
        NodeIndex(idx)
    }

    #[inline]
    pub fn add_edge(&mut self, src: NodeIndex, dst: NodeIndex, weight: NfaEdge) {
        let ei = self.edges.len() as u32;
        let head = self.node_first_edge[src.index()];
        self.node_first_edge[src.index()] = ei;
        self.edges.push(RawNfaEdge {
            source: src.0,
            target: dst.0,
            next_out: head,
            weight,
        });
    }

    #[inline]
    pub fn raw_edges(&self) -> &[RawNfaEdge] {
        &self.edges
    }

    #[inline]
    pub fn edges(&self, src: NodeIndex) -> NfaEdges<'_> {
        let head = self.node_first_edge.get(src.index()).copied().unwrap_or(u32::MAX);
        NfaEdges {
            edges: &self.edges,
            cur: head,
        }
    }

    pub fn reverse(&mut self) {
        self.node_first_edge.fill(u32::MAX);
        for (ei, edge) in self.edges.iter_mut().enumerate() {
            core::mem::swap(&mut edge.source, &mut edge.target);
            let s = edge.source as usize;
            edge.next_out = self.node_first_edge[s];
            self.node_first_edge[s] = ei as u32;
        }
    }
}

#[derive(Debug, Clone)]
pub struct Nfa {
    pub graph: NfaGraph,
    pub accepting: SmallNodeSet,
    pub start: SmallNodeSet,
}

const NFA_INITIAL_CAPACITY: usize = 40;

impl Default for Nfa {
    fn default() -> Self {
        Nfa {
            graph: NfaGraph::with_capacity(NFA_INITIAL_CAPACITY, NFA_INITIAL_CAPACITY),
            accepting: Default::default(),
            start: Default::default(),
        }
    }
}

/// We have to have an Eq impl for Nfa so RefIR and CachedNfa can have one
impl std::cmp::Eq for Nfa {}
impl std::cmp::PartialEq for Nfa {
    fn eq(&self, other: &Self) -> bool {
        self.accepting == other.accepting
            && self.start == other.start
            && self.graph == other.graph
    }
}

/// `Arc`-wrapped [`Nfa`] with an O(1) pointer-equality fast path for `RefIR` deduplication.
#[derive(Debug, Clone)]
pub struct SharedNfa(pub Arc<Nfa>);

impl SharedNfa {
    pub fn new(nfa: Nfa) -> Self {
        Self(Arc::new(nfa))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::ops::Deref for SharedNfa {
    type Target = Nfa;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl PartialEq for SharedNfa {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || *self.0 == *other.0
    }
}

impl Eq for SharedNfa {}

/// Pre-closed flat CSR NFA wrapper suitable for Salsa memoization and fast repeated `accepts_data` checks.
#[derive(Debug, Clone)]
pub struct CachedNfa {
    pub(crate) eps_closures: Box<[NodeBitSet]>,
    pub(crate) state_offsets: Box<[u32]>,
    pub(crate) edges: Box<[(EdgeData, u32)]>,
    pub(crate) initial_bits: NodeBitSet,
    pub(crate) accepting_bits: NodeBitSet,
    pub(crate) initial_is_accepting: bool,
    pub(crate) structural_hash: u64,
}

impl PartialEq for CachedNfa {
    fn eq(&self, other: &Self) -> bool {
        self.structural_hash == other.structural_hash
            && self.state_offsets == other.state_offsets
            && self.initial_is_accepting == other.initial_is_accepting
            && self.initial_bits == other.initial_bits
            && self.accepting_bits == other.accepting_bits
            && self.edges == other.edges
            && self.eps_closures == other.eps_closures
    }
}

impl Eq for CachedNfa {}

impl CachedNfa {
    pub fn from_nfa(nfa: Nfa) -> Self {
        let n_nodes = nfa.graph.node_count();
        let num_words = (n_nodes + 63) >> 6;
        let eps_closures = precompute_epsilon_closures(&nfa.graph, num_words).into_boxed_slice();

        let mut accepting_bits = NodeBitSet::with_words(num_words);
        for &s in &nfa.accepting {
            let idx = s.index();
            if idx < n_nodes {
                accepting_bits.insert(idx);
            }
        }

        let mut initial_bits = NodeBitSet::with_words(num_words);
        for &s in &nfa.start {
            let idx = s.index();
            if idx < n_nodes {
                initial_bits.or_assign(&eps_closures[idx]);
            }
        }

        let initial_is_accepting = initial_bits.intersects(&accepting_bits);

        let mut offsets = vec![0u32; n_nodes + 1];
        for edge in nfa.graph.raw_edges() {
            if matches!(edge.weight, NfaEdge::Token(_)) {
                offsets[edge.source().index() + 1] += 1;
            }
        }
        for i in 1..=n_nodes {
            offsets[i] += offsets[i - 1];
        }
        let total_edges = offsets[n_nodes] as usize;
        let mut edges_vec = vec![(EdgeData::NotUsed, 0u32); total_edges];
        let mut write_pos = offsets[..n_nodes].to_vec();
        for edge in nfa.graph.raw_edges() {
            if let NfaEdge::Token(ref tok) = edge.weight {
                let src = edge.source().index();
                let pos = write_pos[src] as usize;
                write_pos[src] += 1;
                edges_vec[pos] = (tok.clone(), edge.target().index() as u32);
            }
        }

        let state_offsets = offsets.into_boxed_slice();
        let edges = edges_vec.into_boxed_slice();

        let mut hasher = FnvHasher::default();
        state_offsets.hash(&mut hasher);
        initial_is_accepting.hash(&mut hasher);
        initial_bits.hash(&mut hasher);
        accepting_bits.hash(&mut hasher);
        edges.hash(&mut hasher);
        eps_closures.hash(&mut hasher);
        let structural_hash = hasher.finish();

        CachedNfa {
            eps_closures,
            state_offsets,
            edges,
            initial_bits,
            accepting_bits,
            initial_is_accepting,
            structural_hash,
        }
    }

    pub fn node_count(&self) -> usize {
        self.eps_closures.len()
    }

    pub fn accepts_data(&self, data: &[EdgeData]) -> bool {
        let Some(first_token) = data.first() else {
            return self.initial_is_accepting;
        };

        // Fast path: check first-token transitions before allocating `visited` so non-matching
        // references reject with zero heap allocations.
        let mut cursors: SmallVec<[(u32, Option<&str>, usize); 16]> = SmallVec::new();
        let mut visited: Option<FnvHashSet<(u32, usize, usize)>> = None;

        for s in self.initial_bits.iter_ones() {
            let start = self.state_offsets[s] as usize;
            let end = self.state_offsets[s + 1] as usize;
            for (weight, target) in &self.edges[start..end] {
                if let Some(next_rem) = weight.match_edge_token(first_token) {
                    let target_idx = *target as usize;
                    let closure = &self.eps_closures[target_idx];
                    if next_rem.is_none()
                        && data.len() == 1
                        && closure.intersects(&self.accepting_bits)
                    {
                        return true;
                    }
                    let rem_len = next_rem.map_or(0, str::len);
                    let vis = visited.get_or_insert_with(FnvHashSet::default);
                    for next_node in closure.iter_ones() {
                        if vis.insert((next_node as u32, 1, rem_len)) {
                            cursors.push((next_node as u32, next_rem, 1));
                        }
                    }
                }
            }
        }

        let Some(mut visited) = visited else {
            return false;
        };

        let mut steps = 0usize;
        while let Some((cursor, rem, idx)) = cursors.pop() {
            steps += 1;
            if steps > MAX_MATCH_STEPS {
                break;
            }
            if let Some(rem_str) = rem {
                let s = cursor as usize;
                let start = self.state_offsets[s] as usize;
                let end = self.state_offsets[s + 1] as usize;
                for (weight, target) in &self.edges[start..end] {
                    if let EdgeData::Output(w) = weight {
                        if let Some(next_rem) = EdgeData::match_output_str(w.as_str(), rem_str) {
                            let target_idx = *target as usize;
                            let closure = &self.eps_closures[target_idx];
                            if next_rem.is_none()
                                && idx == data.len()
                                && closure.intersects(&self.accepting_bits)
                            {
                                return true;
                            }
                            let rem_len = next_rem.map_or(0, str::len);
                            for next_node in closure.iter_ones() {
                                if visited.insert((next_node as u32, idx, rem_len)) {
                                    cursors.push((next_node as u32, next_rem, idx));
                                }
                            }
                        }
                    }
                }
            } else if let Some(token) = data.get(idx) {
                let next_idx = idx + 1;
                let s = cursor as usize;
                let start = self.state_offsets[s] as usize;
                let end = self.state_offsets[s + 1] as usize;
                for (weight, target) in &self.edges[start..end] {
                    if let Some(next_rem) = weight.match_edge_token(token) {
                        let target_idx = *target as usize;
                        let closure = &self.eps_closures[target_idx];
                        if next_rem.is_none()
                            && next_idx == data.len()
                            && closure.intersects(&self.accepting_bits)
                        {
                            return true;
                        }
                        let rem_len = next_rem.map_or(0, str::len);
                        for next_node in closure.iter_ones() {
                            if visited.insert((next_node as u32, next_idx, rem_len)) {
                                cursors.push((next_node as u32, next_rem, next_idx));
                            }
                        }
                    }
                }
            } else if self.accepting_bits.contains(cursor as usize) {
                return true;
            }
        }
        false
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct DfaStateMeta {
    is_accepting: bool,
    empty_output_target: Option<NodeIndex>,
    out_start: u32,
    out_end: u32,
    tok_start: u32,
    tok_end: u32,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Dfa {
    states: Box<[DfaStateMeta]>,
    first_bytes: Box<[u8]>,
    output_edges: Box<[(SmartString, NodeIndex)]>,
    token_edges: Box<[(EdgeData, NodeIndex)]>,
    pub start: NodeIndex,
    /// When NFA->DFA subset construction exceeds `MAX_DFA_STATES`, we retain the pre-closed bounded
    /// NFA and simulate it directly on demand in `accepts_data` without exponential determinization.
    pub fallback_nfa: Option<Box<CachedNfa>>,
    /// True if branch runs or automaton construction exceeded the DFA budget, signaling callers
    /// to supplement or replace DFA matching with direct rendered-IR pairwise cite comparison.
    pub exceeded_budget: bool,
}

impl Dfa {
    #[inline]
    pub fn node_count(&self) -> usize {
        self.states.len()
    }
}

/// What a cite's first edge must look like for [`Dfa::accepts_data`] to accept it: a cheap test
/// that rules out most references before the full match.
///
/// `accepts_data` reads the first edge of the stream against the edges leaving the start state.
/// An `Output(t)` edge is consumed by an `Output(w)` edge with `w == t`, or by a non-empty `w`
/// that `t` starts with; any other edge only by an equal edge. An empty stream is accepted only
/// when the start state accepts. So a reference whose start edges cannot consume the first edge
/// can never accept the stream (in an author-date style: a reference whose names cannot begin the
/// cite's text, such as "Jones" for a cite reading "Smith").
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FirstEdges {
    /// The text of the `Output` edges leaving the start state.
    outputs: Vec<String>,
    /// The other (non-`Output`) edges leaving the start state.
    tokens: Vec<EdgeData>,
    /// Matching does not go through the DFA's start edges (fallback NFA, over budget, accepting
    /// start state): every stream must get the full test.
    always: bool,
}

#[inline]
fn edge_data_rank(e: &EdgeData) -> (u8, &str) {
    match e {
        EdgeData::Output(s) => (0, s.as_str()),
        EdgeData::Locator => (1, ""),
        EdgeData::NotUsed => (2, ""),
        EdgeData::LocatorLabel => (3, ""),
        EdgeData::YearSuffix => (4, ""),
        EdgeData::YearSuffixExplicit => (5, ""),
        EdgeData::YearSuffixPlain => (6, ""),
        EdgeData::CitationNumber => (7, ""),
        EdgeData::CitationNumberLabel => (8, ""),
        EdgeData::Frnn => (9, ""),
        EdgeData::FrnnLabel => (10, ""),
        EdgeData::Accessed => (11, ""),
    }
}

impl FirstEdges {
    pub(crate) fn push_edge(&mut self, edge: &EdgeData) {
        match edge {
            EdgeData::Output(w) => {
                if !self.outputs.iter().any(|o| o == w.as_str()) {
                    self.outputs.push(w.as_str().to_owned());
                }
            }
            other => {
                if !self.tokens.contains(other) {
                    self.tokens.push(other.clone());
                }
            }
        }
    }

    pub(crate) fn set_always(&mut self) {
        self.always = true;
        self.outputs.clear();
        self.tokens.clear();
    }

    pub(crate) fn canonicalize(&mut self) {
        if self.always {
            self.outputs.clear();
            self.tokens.clear();
            return;
        }
        self.outputs.sort();
        self.outputs.dedup();
        self.tokens.sort_by(|a, b| edge_data_rank(a).cmp(&edge_data_rank(b)));
        self.tokens.dedup();
    }

    /// True if every cite starting with `first_edge` (or empty, if `None`) is rejected outright.
    /// Returns `true` when the reference may accept; `false` only when guaranteed to reject.
    pub fn may_start(&self, first_edge: Option<&EdgeData>) -> bool {
        if self.always {
            return true;
        }
        let Some(first) = first_edge else {
            return false;
        };
        match first {
            EdgeData::Output(t) => {
                let t = t.as_str();
                self.outputs
                    .iter()
                    .any(|w| EdgeData::match_output_str(w.as_str(), t).is_some())
            }
            other => self.tokens.iter().any(|w| w == other),
        }
    }
}

/// Inverted index over every disambiguation participant's [`FirstEdges`], turning O(N) per-cite
/// candidate scans into O(k) bucket lookups while returning candidates in exact participant order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FirstEdgeIndex {
    participants: Vec<csl::Atom>,
    always: Vec<u32>,
    empty_output: Vec<u32>,
    by_token: FnvHashMap<EdgeData, Vec<u32>>,
    len1_by_byte: FnvHashMap<u8, Vec<u32>>,
    by_prefix2: FnvHashMap<[u8; 2], Vec<(String, u32)>>,
}

impl FirstEdgeIndex {
    pub fn build(entries: impl IntoIterator<Item = (csl::Atom, FirstEdges)>) -> Self {
        let mut idx = FirstEdgeIndex::default();
        for (atom, fe) in entries {
            let id = idx.participants.len() as u32;
            idx.participants.push(atom);
            if fe.always {
                idx.always.push(id);
                continue;
            }
            for tok in fe.tokens {
                idx.by_token.entry(tok).or_default().push(id);
            }
            for w in fe.outputs {
                let bytes = w.as_bytes();
                match bytes.len() {
                    0 => idx.empty_output.push(id),
                    1 => idx.len1_by_byte.entry(bytes[0]).or_default().push(id),
                    _ => idx
                        .by_prefix2
                        .entry([bytes[0], bytes[1]])
                        .or_default()
                        .push((w, id)),
                }
            }
        }
        idx
    }

    /// Returns all participant `Atom`s whose `FirstEdges::may_start(first)` is true, deduplicated
    /// and in exact `participants` order.
    pub fn candidates(&self, first: Option<&EdgeData>) -> SmallVec<[&csl::Atom; 16]> {
        let mut ids: SmallVec<[u32; 16]> = SmallVec::new();
        ids.extend_from_slice(&self.always);
        match first {
            None => {}
            Some(EdgeData::Output(t)) => {
                let t_str = t.as_str();
                let bytes = t_str.as_bytes();
                if bytes.is_empty() {
                    ids.extend_from_slice(&self.empty_output);
                } else {
                    if let Some(v) = self.len1_by_byte.get(&bytes[0]) {
                        ids.extend_from_slice(v);
                    }
                    if bytes.len() >= 2 {
                        if let Some(v) = self.by_prefix2.get(&[bytes[0], bytes[1]]) {
                            for (w, id) in v {
                                if EdgeData::match_output_str(w.as_str(), t_str).is_some() {
                                    ids.push(*id);
                                }
                            }
                        }
                    }
                }
            }
            Some(other) => {
                if let Some(v) = self.by_token.get(other) {
                    ids.extend_from_slice(v);
                }
            }
        }
        ids.sort_unstable();
        ids.dedup();
        ids.into_iter()
            .map(|id| &self.participants[id as usize])
            .collect()
    }

    /// Returns all participant `Atom`s matching `first` plus a deterministic 64-bit hash over
    /// the candidate sequence for incremental cache invalidation.
    pub fn candidates_vec_and_hash(&self, first: Option<&EdgeData>) -> (Arc<Vec<csl::Atom>>, u64) {
        let slice = self.candidates(first);
        let mut h = csl::FastHasher::new();
        h.write_usize(slice.len());
        let mut vec = Vec::with_capacity(slice.len());
        for &atom in &slice {
            h.write_u64(atom.raw_u64());
            vec.push(*atom);
        }
        (Arc::new(vec), h.finish())
    }
}

impl Dfa {
    /// See [`FirstEdges`].
    pub fn first_edges(&self) -> FirstEdges {
        let mut fe = FirstEdges::default();
        if self.exceeded_budget {
            fe.set_always();
            return fe;
        }
        if let Some(ref cnfa) = self.fallback_nfa {
            if cnfa.initial_is_accepting {
                fe.set_always();
                return fe;
            }
            for s in cnfa.initial_bits.iter_ones() {
                let start = cnfa.state_offsets[s] as usize;
                let end = cnfa.state_offsets[s + 1] as usize;
                for (weight, _target) in &cnfa.edges[start..end] {
                    fe.push_edge(weight);
                }
            }
            fe.canonicalize();
            return fe;
        }
        let Some(meta) = self.states.get(self.start.index()) else {
            fe.set_always();
            return fe;
        };
        if meta.is_accepting {
            fe.set_always();
            return fe;
        }
        if meta.empty_output_target.is_some() {
            fe.push_edge(&EdgeData::Output(SmartString::new()));
        }
        for (w, _) in &self.output_edges[meta.out_start as usize..meta.out_end as usize] {
            fe.push_edge(&EdgeData::Output(w.clone()));
        }
        for (tok, _) in &self.token_edges[meta.tok_start as usize..meta.tok_end as usize] {
            fe.push_edge(tok);
        }
        fe.canonicalize();
        fe
    }

    pub fn from_fallback_nfa(nfa: Nfa, exceeded_budget: bool) -> Self {
        Dfa {
            states: Box::new([DfaStateMeta::default()]),
            first_bytes: Box::new([]),
            output_edges: Box::new([]),
            token_edges: Box::new([]),
            start: NodeIndex(0),
            fallback_nfa: Some(Box::new(CachedNfa::from_nfa(nfa))),
            exceeded_budget,
        }
    }

    pub fn empty_exceeded() -> Self {
        Dfa {
            states: Box::new([DfaStateMeta::default()]),
            first_bytes: Box::new([]),
            output_edges: Box::new([]),
            token_edges: Box::new([]),
            start: NodeIndex(0),
            fallback_nfa: None,
            exceeded_budget: true,
        }
    }
}

impl fmt::Display for EdgeData {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Output(o) => <str as fmt::Debug>::fmt(&o, f),
            _ => <Self as fmt::Debug>::fmt(self, f),
        }
    }
}

impl Dfa {
    pub fn debug_graph(&self, _db: &dyn IrDatabase) -> String {
        let mut s = String::from("digraph {\n");
        for (i, meta) in self.states.iter().enumerate() {
            let is_start = i == self.start.index();
            let role = match (is_start, meta.is_accepting) {
                (true, true) => "StartAndAccepting",
                (true, false) => "Start",
                (false, true) => "Accepting",
                (false, false) => "",
            };
            let _ = writeln!(s, "  {} [label=\"{}\"];", i, role);
            if let Some(target) = meta.empty_output_target {
                let _ = writeln!(s, "  {} -> {} [label=\"\"];", i, target.index());
            }
            for (w, target) in &self.output_edges[meta.out_start as usize..meta.out_end as usize] {
                let _ = writeln!(s, "  {} -> {} [label={:?}];", i, target.index(), w.as_str());
            }
            for (tok, target) in &self.token_edges[meta.tok_start as usize..meta.tok_end as usize] {
                let _ = writeln!(s, "  {} -> {} [label={:?}];", i, target.index(), tok);
            }
        }
        s.push('}');
        s
    }
}

impl Nfa {
    pub fn new() -> Self {
        Nfa::default()
    }

    pub fn is_empty(&self) -> bool {
        self.start == self.accepting
    }

    pub fn add_complete_sequence(&mut self, tokens: Vec<EdgeData>) {
        let mut cursor = self.graph.add_node(());
        self.start.insert(cursor);
        for token in tokens {
            let next = self.graph.add_node(());
            self.graph.add_edge(cursor, next, NfaEdge::Token(token));
            cursor = next;
        }
        self.accepting.insert(cursor);
    }

    /// A Names block, for instance, is given start & end nodes, and simply fills in a segment a
    /// few times with increasing given-name counts etc.
    pub fn add_sequence_between(&mut self, a: NodeIndex, b: NodeIndex, tokens: Vec<EdgeData>) {
        let mut cursor = self.graph.add_node(());
        self.graph.add_edge(a, cursor, NfaEdge::Epsilon);
        for token in tokens {
            let next = self.graph.add_node(());
            self.graph.add_edge(cursor, next, NfaEdge::Token(token));
            cursor = next;
        }
        self.graph.add_edge(cursor, b, NfaEdge::Epsilon);
    }

    pub fn brzozowski_minimise(self: Nfa) -> Dfa {
        self.brzozowski_minimise_capped(MAX_DFA_STATES, false)
    }

    /// Single-pass forward powerset construction (language-equivalent to `brzozowski_minimise_capped`,
    /// preserving `first_edges()` and `accepts_data()` identically without double reversal).
    pub fn to_dfa_capped(self: Nfa, max_states: usize, runs_exceeded: bool) -> Dfa {
        if self.graph.node_count() > MAX_NFA_NODES {
            return Dfa::empty_exceeded();
        }
        match try_to_dfa(&self, max_states) {
            Some(mut dfa) => {
                dfa.exceeded_budget = runs_exceeded;
                dfa
            }
            None => Dfa::from_fallback_nfa(self, runs_exceeded),
        }
    }

    pub fn brzozowski_minimise_capped(
        mut self: Nfa,
        max_states: usize,
        runs_exceeded: bool,
    ) -> Dfa {
        use std::mem;
        if self.graph.node_count() > MAX_NFA_NODES {
            return Dfa::empty_exceeded();
        }
        // Reverse 1 in place
        self.graph.reverse();
        mem::swap(&mut self.start, &mut self.accepting);
        let dfa1 = match try_to_dfa_raw(&self, max_states) {
            Some(d) => d,
            None => {
                // Reversed subset construction exploded (e.g. note styles with shared trailing
                // locators). Restore the forward NFA and try forward determinization first
                // (still a 100% exact DFA, just non-minimal) before falling back to NFA simulation.
                self.graph.reverse();
                mem::swap(&mut self.start, &mut self.accepting);
                if let Some(mut fwd_dfa) = try_to_dfa(&self, max_states) {
                    fwd_dfa.exceeded_budget = runs_exceeded;
                    return fwd_dfa;
                }
                return Dfa::from_fallback_nfa(self, runs_exceeded);
            }
        };
        let rev2 = dfa1.into_reversed_nfa();
        match try_to_dfa(&rev2, max_states) {
            Some(mut dfa) => {
                dfa.exceeded_budget = runs_exceeded;
                dfa
            }
            None => {
                // Restore original NFA direction and simulate directly (100% exact unless runs were truncated)
                self.graph.reverse();
                mem::swap(&mut self.start, &mut self.accepting);
                Dfa::from_fallback_nfa(self, runs_exceeded)
            }
        }
    }

    pub(crate) fn structural_hash<H: Hasher>(&self, state: &mut H) {
        self.graph.node_count().hash(state);
        self.start.hash(state);
        self.accepting.hash(state);
        self.graph.edge_count().hash(state);
        for e in self.graph.raw_edges() {
            e.source().index().hash(state);
            e.target().index().hash(state);
            e.weight.hash(state);
        }
    }

    /// Simulates this NFA directly against a token stream (handling Output prefix splits just like
    /// `Dfa::accepts_data`), without running powerset construction.
    pub fn accepts_data(&self, data: &[EdgeData]) -> bool {
        CachedNfa::from_nfa(self.clone()).accepts_data(data)
    }
}

impl fmt::Debug for Dfa {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        writeln!(f, "start:{:?}\nstates:{}\n---", self.start, self.states.len())
    }
}

/// Compact inline-backed bitset of `NodeIndex` values for fast, allocation-free NFA->DFA powerset
/// construction. Up to 256 NFA nodes stay inline on the stack (`4 * 64` bits).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct NodeBitSet {
    words: SmallVec<[u64; 4]>,
}

impl NodeBitSet {
    #[inline]
    fn with_words(num_words: usize) -> Self {
        let mut words = SmallVec::with_capacity(num_words);
        words.resize(num_words, 0);
        Self { words }
    }

    #[inline]
    fn contains(&self, idx: usize) -> bool {
        let w = idx >> 6;
        w < self.words.len() && (self.words[w] & (1u64 << (idx & 63))) != 0
    }

    #[inline]
    fn insert(&mut self, idx: usize) -> bool {
        let w = idx >> 6;
        let mask = 1u64 << (idx & 63);
        let prev = self.words[w];
        self.words[w] = prev | mask;
        (prev & mask) == 0
    }

    #[inline]
    fn or_assign(&mut self, other: &Self) {
        for (a, &b) in self.words.iter_mut().zip(other.words.iter()) {
            *a |= b;
        }
    }

    #[inline]
    fn intersects(&self, other: &Self) -> bool {
        self.words
            .iter()
            .zip(other.words.iter())
            .any(|(&a, &b)| (a & b) != 0)
    }

    #[inline]
    fn iter_ones(&self) -> impl Iterator<Item = usize> + '_ {
        self.words.iter().enumerate().flat_map(|(wi, &word)| {
            let base = wi << 6;
            BitIter { word, base }
        })
    }
}

struct BitIter {
    word: u64,
    base: usize,
}

impl Iterator for BitIter {
    type Item = usize;
    #[inline]
    fn next(&mut self) -> Option<usize> {
        if self.word == 0 {
            return None;
        }
        let tz = self.word.trailing_zeros() as usize;
        self.word &= self.word - 1;
        Some(self.base + tz)
    }
}

/// Precomputes the epsilon closure of every node in `nfa` as a `NodeBitSet`.
fn precompute_epsilon_closures(nfa: &NfaGraph, num_words: usize) -> Vec<NodeBitSet> {
    let n = nfa.node_count();
    let mut eps_adj: Vec<SmallVec<[usize; 2]>> = vec![SmallVec::new(); n];
    for edge in nfa.raw_edges() {
        if edge.weight == NfaEdge::Epsilon {
            eps_adj[edge.source().index()].push(edge.target().index());
        }
    }
    let mut closures = Vec::with_capacity(n);
    let mut stack: Vec<usize> = Vec::with_capacity(16);
    for start in 0..n {
        let mut set = NodeBitSet::with_words(num_words);
        set.insert(start);
        if !eps_adj[start].is_empty() {
            stack.clear();
            stack.push(start);
            while let Some(u) = stack.pop() {
                for &v in &eps_adj[u] {
                    if set.insert(v) {
                        stack.push(v);
                    }
                }
            }
        }
        closures.push(set);
    }
    closures
}

struct RawDfa {
    start: NodeIndex,
    accepting: Vec<bool>,
    edges_by_state: Vec<Vec<(EdgeData, NodeIndex)>>,
}

impl RawDfa {
    fn into_dfa(self) -> Dfa {
        let n_states = self.edges_by_state.len();
        let total_edges: usize = self.edges_by_state.iter().map(Vec::len).sum();
        let mut states = Vec::with_capacity(n_states);
        let mut first_bytes = Vec::with_capacity(total_edges);
        let mut output_edges = Vec::with_capacity(total_edges);
        let mut token_edges = Vec::new();

        for (s, edges) in self.edges_by_state.into_iter().enumerate() {
            let out_start = output_edges.len() as u32;
            let tok_start = token_edges.len() as u32;
            let mut empty_output_target = None;
            for (weight, target) in edges {
                match weight {
                    EdgeData::Output(w) => {
                        let bytes = w.as_bytes();
                        if bytes.is_empty() {
                            empty_output_target = Some(target);
                        } else {
                            first_bytes.push(bytes[0]);
                            output_edges.push((w, target));
                        }
                    }
                    other => {
                        token_edges.push((other, target));
                    }
                }
            }
            states.push(DfaStateMeta {
                is_accepting: self.accepting[s],
                empty_output_target,
                out_start,
                out_end: output_edges.len() as u32,
                tok_start,
                tok_end: token_edges.len() as u32,
            });
        }

        Dfa {
            states: states.into_boxed_slice(),
            first_bytes: first_bytes.into_boxed_slice(),
            output_edges: output_edges.into_boxed_slice(),
            token_edges: token_edges.into_boxed_slice(),
            start: self.start,
            fallback_nfa: None,
            exceeded_budget: false,
        }
    }

    fn into_reversed_nfa(self) -> Nfa {
        let n_states = self.edges_by_state.len();
        let total_edges: usize = self.edges_by_state.iter().map(Vec::len).sum();
        let mut graph = NfaGraph::with_capacity(n_states, total_edges);
        for _ in 0..n_states {
            graph.add_node(());
        }
        let mut start = SmallNodeSet::new();
        for (i, &acc) in self.accepting.iter().enumerate() {
            if acc {
                start.insert(NodeIndex::new(i));
            }
        }
        for (src, edges) in self.edges_by_state.into_iter().enumerate() {
            let src_idx = NodeIndex::new(src);
            for (weight, dst_idx) in edges {
                graph.add_edge(dst_idx, src_idx, NfaEdge::Token(weight));
            }
        }
        let mut accepting = SmallNodeSet::new();
        accepting.insert(self.start);
        Nfa {
            graph,
            start,
            accepting,
        }
    }
}

#[allow(dead_code)]
pub fn to_dfa(nfa: &Nfa) -> Dfa {
    try_to_dfa(nfa, usize::MAX).expect("unbounded to_dfa should not fail")
}

pub fn try_to_dfa(nfa: &Nfa, max_states: usize) -> Option<Dfa> {
    try_to_dfa_raw(nfa, max_states).map(RawDfa::into_dfa)
}

fn try_to_dfa_raw(nfa: &Nfa, max_states: usize) -> Option<RawDfa> {
    let n_nodes = nfa.graph.node_count();
    let num_words = (n_nodes + 63) >> 6;
    let init_nodes = n_nodes.min(max_states);

    let eps_closures = precompute_epsilon_closures(&nfa.graph, num_words);

    let mut accepting_bits = NodeBitSet::with_words(num_words);
    for &s in &nfa.accepting {
        let idx = s.index();
        if idx < n_nodes {
            accepting_bits.insert(idx);
        }
    }

    let mut start_set = NodeBitSet::with_words(num_words);
    for &s in &nfa.start {
        let idx = s.index();
        if idx < n_nodes {
            start_set.or_assign(&eps_closures[idx]);
        }
    }

    let mut accepting = Vec::with_capacity(init_nodes);
    let mut edges_by_state: Vec<Vec<(EdgeData, NodeIndex)>> = Vec::with_capacity(init_nodes);

    let dfa_start_node = NodeIndex::new(0);
    accepting.push(start_set.intersects(&accepting_bits));
    edges_by_state.push(Vec::new());

    let mut work: Vec<(NodeBitSet, NodeIndex)> = Vec::with_capacity(init_nodes.min(64));
    work.push((start_set.clone(), dfa_start_node));

    let mut dfa_states: FnvHashMap<NodeBitSet, NodeIndex> =
        FnvHashMap::with_capacity_and_hasher(init_nodes.min(64), Default::default());
    dfa_states.insert(start_set, dfa_start_node);

    let mut by_edge_weight: FnvHashMap<EdgeData, NodeBitSet> = FnvHashMap::default();

    while let Some((dfa_state, current_node)) = work.pop() {
        by_edge_weight.clear();
        for nfa_idx in dfa_state.iter_ones() {
            let nfa_node = NodeIndex::new(nfa_idx);
            for edge in nfa.graph.edges(nfa_node) {
                if let NfaEdge::Token(t) = edge.weight() {
                    let target_idx = edge.target().index();
                    match by_edge_weight.get_mut(t) {
                        None => {
                            by_edge_weight.insert(t.clone(), eps_closures[target_idx].clone());
                        }
                        Some(set) => {
                            set.or_assign(&eps_closures[target_idx]);
                        }
                    }
                }
            }
        }
        for (k, set) in by_edge_weight.drain() {
            if let Some(&node) = dfa_states.get(&set) {
                edges_by_state[current_node.index()].push((k, node));
            } else {
                if edges_by_state.len() >= max_states {
                    return None;
                }
                let node = NodeIndex::new(edges_by_state.len());
                accepting.push(set.intersects(&accepting_bits));
                edges_by_state.push(Vec::new());
                dfa_states.insert(set.clone(), node);
                edges_by_state[current_node.index()].push((k, node));
                work.push((set, node));
            }
        }
    }

    Some(RawDfa {
        start: dfa_start_node,
        accepting,
        edges_by_state,
    })
}

impl Dfa {
    pub fn accepts_data(&self, data: &[EdgeData]) -> bool {
        if let Some(ref nfa) = self.fallback_nfa {
            return nfa.accepts_data(data);
        }
        // `(state, remaining_prefix_of_output_token, remaining_slice)` — borrows `&str` slices
        // directly from `data` with zero heap allocation on the common path.
        let mut cursors: SmallVec<[(NodeIndex, Option<&str>, &[EdgeData]); 8]> = SmallVec::new();
        cursors.push((self.start, None, data));
        let mut steps = 0usize;
        while let Some((cursor, prepended, chunk)) = cursors.pop() {
            steps += 1;
            if steps > MAX_MATCH_STEPS {
                break;
            }
            let Some(meta) = self.states.get(cursor.index()) else {
                continue;
            };
            if let Some(rem) = prepended {
                let first_bytes =
                    &self.first_bytes[meta.out_start as usize..meta.out_end as usize];
                let out_edges =
                    &self.output_edges[meta.out_start as usize..meta.out_end as usize];
                let first_byte = rem.as_bytes()[0];
                for (i, &b) in first_bytes.iter().enumerate() {
                    if b != first_byte {
                        continue;
                    }
                    let (ref w, target) = out_edges[i];
                    let w_str = w.as_str();
                    if w_str == rem {
                        cursors.push((target, None, chunk));
                    } else if rem.starts_with(w_str) {
                        cursors.push((target, Some(&rem[w_str.len()..]), chunk));
                    }
                }
            } else if let Some((token, rest)) = chunk.split_first() {
                match token {
                    EdgeData::Output(t) => {
                        let t_str = t.as_str();
                        if t_str.is_empty() {
                            if let Some(target) = meta.empty_output_target {
                                cursors.push((target, None, rest));
                            }
                        } else {
                            let first_bytes =
                                &self.first_bytes[meta.out_start as usize..meta.out_end as usize];
                            let out_edges =
                                &self.output_edges[meta.out_start as usize..meta.out_end as usize];
                            let first_byte = t_str.as_bytes()[0];
                            for (i, &b) in first_bytes.iter().enumerate() {
                                if b != first_byte {
                                    continue;
                                }
                                let (ref w, target) = out_edges[i];
                                let w_str = w.as_str();
                                if w_str == t_str {
                                    cursors.push((target, None, rest));
                                } else if t_str.starts_with(w_str) {
                                    cursors.push((target, Some(&t_str[w_str.len()..]), rest));
                                }
                            }
                        }
                    }
                    other => {
                        let tok_edges =
                            &self.token_edges[meta.tok_start as usize..meta.tok_end as usize];
                        for (tok, target) in tok_edges {
                            if tok == other {
                                cursors.push((*target, None, rest));
                            }
                        }
                    }
                }
            } else if meta.is_accepting {
                return true;
            }
        }
        false
    }

    pub fn accepts(&self, tokens: &[EdgeData]) -> bool {
        let mut cursor = self.start;
        for token in tokens {
            let Some(meta) = self.states.get(cursor.index()) else {
                return false;
            };
            let mut next = None;
            match token {
                EdgeData::Output(t) => {
                    if t.is_empty() {
                        next = meta.empty_output_target;
                    } else {
                        for (w, target) in
                            &self.output_edges[meta.out_start as usize..meta.out_end as usize]
                        {
                            if w == t {
                                next = Some(*target);
                                break;
                            }
                        }
                    }
                }
                other => {
                    for (tok, target) in
                        &self.token_edges[meta.tok_start as usize..meta.tok_end as usize]
                    {
                        if tok == other {
                            next = Some(*target);
                            break;
                        }
                    }
                }
            }
            let Some(target) = next else {
                return false;
            };
            cursor = target;
        }
        self.states
            .get(cursor.index())
            .map_or(false, |m| m.is_accepting)
    }
}

#[test]
fn nfa() {
    let andy = || EdgeData::Output("andy".into());
    let reuben = || EdgeData::Output("reuben".into());
    let peters = || EdgeData::Output("peters".into());
    let comma = || EdgeData::Output(", ".into());
    let twenty = || EdgeData::Output("20".into());

    let nfa = {
        let mut nfa = NfaGraph::new();
        let initial = nfa.add_node(());
        let forwards1 = nfa.add_node(());
        let backwards1 = nfa.add_node(());
        let backwards2 = nfa.add_node(());
        let target = nfa.add_node(());
        let abc = nfa.add_node(());
        let acc = nfa.add_node(());
        nfa.add_edge(initial, forwards1, reuben().into());
        nfa.add_edge(forwards1, target, peters().into());
        nfa.add_edge(initial, backwards1, peters().into());
        nfa.add_edge(backwards1, backwards2, comma().into());
        nfa.add_edge(backwards2, target, reuben().into());
        nfa.add_edge(initial, target, peters().into());
        nfa.add_edge(target, abc, comma().into());
        nfa.add_edge(abc, acc, twenty().into());
        let mut accepting = SmallNodeSet::new();
        accepting.insert(acc);
        let mut start = SmallNodeSet::new();
        start.insert(initial);
        Nfa {
            graph: nfa,
            accepting,
            start,
        }
    };

    let nfa2 = {
        let mut nfa = NfaGraph::new();
        let initial = nfa.add_node(());
        let forwards1 = nfa.add_node(());
        let backwards1 = nfa.add_node(());
        let backwards2 = nfa.add_node(());
        let target = nfa.add_node(());
        let abc = nfa.add_node(());
        let acc = nfa.add_node(());
        nfa.add_edge(initial, forwards1, andy().into());
        nfa.add_edge(forwards1, target, peters().into());
        nfa.add_edge(initial, backwards1, peters().into());
        nfa.add_edge(backwards1, backwards2, comma().into());
        nfa.add_edge(backwards2, target, andy().into());
        nfa.add_edge(initial, target, peters().into());
        nfa.add_edge(target, abc, comma().into());
        nfa.add_edge(abc, acc, twenty().into());
        let mut accepting = SmallNodeSet::new();
        accepting.insert(acc);
        let mut start = SmallNodeSet::new();
        start.insert(initial);
        Nfa {
            graph: nfa,
            accepting,
            start,
        }
    };

    let dfa = to_dfa(&nfa);
    let dfa2 = to_dfa(&nfa2);

    let dfa_brz = nfa.brzozowski_minimise();
    let dfa2_brz = nfa2.brzozowski_minimise();

    println!("{:?}", dfa.start);
    println!("{:?}", dfa);
    println!("{:?}", dfa2);
    println!("{:?}", dfa_brz);
    println!("{:?}", dfa2_brz);

    let test_dfa = |dfa: &Dfa| {
        assert!(dfa.accepts(&[peters(), comma(), twenty()]));
        assert!(dfa.accepts(&[reuben(), peters(), comma(), twenty()]));
        assert!(dfa.accepts(&[peters(), comma(), reuben(), comma(), twenty()]));
        assert!(!dfa.accepts(&[peters(), comma(), andy(), comma(), twenty()]));
        assert!(!dfa.accepts(&[andy(), comma(), peters(), comma(), twenty()]));
    };

    let test_dfa2 = |dfa2: &Dfa| {
        assert!(dfa2.accepts(&[peters(), comma(), twenty()]));
        assert!(dfa2.accepts(&[andy(), peters(), comma(), twenty()]));
        assert!(!dfa2.accepts(&[peters(), comma(), reuben(), comma(), twenty()]));
        assert!(!dfa2.accepts(&[reuben(), peters(), comma(), twenty()]));
    };

    test_dfa(&dfa);
    test_dfa(&dfa_brz);
    test_dfa2(&dfa2);
    test_dfa2(&dfa2_brz);
}

#[test]
fn test_brzozowski_minimise() {
    let a = || EdgeData::Output("a".into());
    let b = || EdgeData::Output("b".into());
    let c = || EdgeData::Output("c".into());
    let d = || EdgeData::Output("d".into());
    let e = || EdgeData::Output("e".into());
    let nfa = {
        let mut nfa = Nfa::new();
        nfa.add_complete_sequence(vec![a(), b(), c(), e()]);
        nfa.add_complete_sequence(vec![a(), b(), e()]);
        nfa.add_complete_sequence(vec![b(), c(), d(), e()]);
        nfa.add_complete_sequence(vec![b(), d(), e()]);
        nfa
    };

    let dfa = nfa.brzozowski_minimise();
    println!("abcde {:?}", dfa);

    assert!(dfa.accepts(&[a(), b(), e()]));
    assert!(!dfa.accepts(&[a(), b(), c(), d(), e()]));
}

#[test]
fn test_cached_nfa_accepts_data() {
    let a = || EdgeData::Output("Smith".into());
    let b = || EdgeData::Output(", ".into());
    let c = || EdgeData::Output("2020".into());
    let mut nfa = Nfa::new();
    nfa.add_complete_sequence(vec![a(), b(), c()]);
    let cached = CachedNfa::from_nfa(nfa.clone());
    assert!(cached.accepts_data(&[a(), b(), c()]));
    assert!(cached.accepts_data(&[EdgeData::Output("Smith, 2020".into())]));
    assert!(!cached.accepts_data(&[EdgeData::Output("Doe".into()), b(), c()]));
    assert!(!cached.accepts_data(&[]));
    assert_eq!(cached, CachedNfa::from_nfa(nfa));
}

#[test]
fn test_cached_nfa_epsilon_and_utf8_split() {
    let mut nfa = Nfa::new();
    let s0 = nfa.graph.add_node(());
    let s1 = nfa.graph.add_node(());
    let s2 = nfa.graph.add_node(());
    let s3 = nfa.graph.add_node(());
    nfa.start.insert(s0);
    nfa.graph.add_edge(s0, s1, NfaEdge::Epsilon);
    nfa.graph
        .add_edge(s1, s2, NfaEdge::Token(EdgeData::Output("Müller".into())));
    nfa.graph.add_edge(s2, s3, NfaEdge::Epsilon);
    nfa.graph
        .add_edge(s3, s3, NfaEdge::Token(EdgeData::Locator));
    nfa.accepting.insert(s2);
    nfa.accepting.insert(s3);

    let dfa = Dfa::from_fallback_nfa(nfa, false);
    assert!(dfa.accepts_data(&[EdgeData::Output("Müller".into())]));
    assert!(dfa.accepts_data(&[EdgeData::Output("Müller".into()), EdgeData::Locator]));
    assert!(!dfa.accepts_data(&[EdgeData::Output("Müller".into()), EdgeData::YearSuffix]));
    assert!(!dfa.accepts_data(&[]));

    // Multi-byte UTF-8 boundary split in Output prefix matching:
    let mut split_nfa = Nfa::new();
    split_nfa.add_complete_sequence(vec![
        EdgeData::Output("Müller".into()),
        EdgeData::Output(" 2020".into()),
    ]);
    let split_dfa = Dfa::from_fallback_nfa(split_nfa, false);
    assert!(split_dfa.accepts_data(&[EdgeData::Output("Müller 2020".into())]));
    assert!(!split_dfa.accepts_data(&[EdgeData::Output("Muller 2020".into())]));
    let fe = split_dfa.first_edges();
    assert!(fe.may_start(Some(&EdgeData::Output("Müller 2020".into()))));
    assert!(!fe.may_start(Some(&EdgeData::Output("Muller 2020".into()))));
}

#[test]
fn test_dfa_wide_out_edges() {
    let mut nfa = Nfa::new();
    for i in 0..45u8 {
        let ch = (b'A' + (i % 26)) as char;
        let label = format!("{}{:02}", ch, i);
        nfa.add_complete_sequence(vec![
            EdgeData::Output(label.into()),
            EdgeData::Locator,
            EdgeData::Output("2020".into()),
        ]);
    }
    nfa.add_complete_sequence(vec![EdgeData::Output("".into()), EdgeData::YearSuffix]);
    nfa.add_complete_sequence(vec![
        EdgeData::Output("B".into()),
        EdgeData::Output("99".into()),
        EdgeData::Locator,
        EdgeData::Output("20".into()),
        EdgeData::Output("20".into()),
    ]);
    let dfa = nfa.to_dfa_capped(MAX_DFA_STATES, false);
    assert!(dfa.accepts_data(&[
        EdgeData::Output("A00".into()),
        EdgeData::Locator,
        EdgeData::Output("2020".into()),
    ]));
    assert!(dfa.accepts_data(&[
        EdgeData::Output("S44".into()),
        EdgeData::Locator,
        EdgeData::Output("2020".into()),
    ]));
    // Multi-edge DFA ("B" + "99", "20" + "20") accepts merged data ("B99", "2020"):
    assert!(dfa.accepts_data(&[
        EdgeData::Output("B99".into()),
        EdgeData::Locator,
        EdgeData::Output("2020".into()),
    ]));
    assert!(dfa.accepts_data(&[EdgeData::Output("".into()), EdgeData::YearSuffix]));
    assert!(!dfa.accepts_data(&[
        EdgeData::Output("Z99".into()),
        EdgeData::Locator,
        EdgeData::Output("2020".into()),
    ]));
}
