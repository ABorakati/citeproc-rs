// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2019 Corporation for Digital Scholarship

use crate::db::IrDatabase;
use citeproc_io::output::{markup::Markup, OutputFormat};
use fnv::{FnvHashMap, FnvHashSet};
use petgraph::dot::Dot;
use petgraph::graph::{Graph, NodeIndex};
use petgraph::visit::EdgeRef;
use smallvec::SmallVec;
use std::collections::BTreeSet;
use std::sync::Arc;

/// Maximum number of DFA states allowed during NFA->DFA powerset construction.
pub const MAX_DFA_STATES: usize = 256;
/// Maximum number of NFA nodes allowed before skipping NFA->DFA construction entirely.
pub const MAX_NFA_NODES: usize = 4096;
/// Maximum cursor steps allowed in `accepts_data` to guarantee bounded runtime.
const MAX_MATCH_STEPS: usize = 8192;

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

pub type NfaGraph = Graph<(), NfaEdge>;
pub type DfaGraph = Graph<(), EdgeData>;

fn epsilon_closure(nfa: &NfaGraph, closure: &mut BTreeSet<NodeIndex>) {
    let mut work: Vec<_> = closure.iter().cloned().collect();
    while !work.is_empty() {
        let s = work.pop().unwrap();
        for edge in nfa.edges(s) {
            let is_epsilon = *edge.weight() == NfaEdge::Epsilon;
            let target = edge.target();
            if is_epsilon && !closure.contains(&target) {
                work.push(target);
                closure.insert(target);
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct Nfa {
    pub graph: NfaGraph,
    pub accepting: BTreeSet<NodeIndex>,
    pub start: BTreeSet<NodeIndex>,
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

/// https://github.com/petgraph/petgraph/issues/199#issuecomment-484077775
fn graph_eq<N, E, Ty, Ix>(
    a: &petgraph::graph::Graph<N, E, Ty, Ix>,
    b: &petgraph::graph::Graph<N, E, Ty, Ix>,
) -> bool
where
    N: PartialEq,
    E: PartialEq,
    Ty: petgraph::EdgeType,
    Ix: petgraph::graph::IndexType + PartialEq,
{
    let a_ns = a.raw_nodes().iter().map(|n| &n.weight);
    let b_ns = b.raw_nodes().iter().map(|n| &n.weight);
    let a_es = a
        .raw_edges()
        .iter()
        .map(|e| (e.source(), e.target(), &e.weight));
    let b_es = b
        .raw_edges()
        .iter()
        .map(|e| (e.source(), e.target(), &e.weight));
    a_ns.eq(b_ns) && a_es.eq(b_es)
}

#[inline]
pub(crate) fn fmix64(mut z: u64) -> u64 {
    z ^= z >> 33;
    z = z.wrapping_mul(0xff51_afd7_ed55_8ccd);
    z ^= z >> 33;
    z = z.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    z ^= z >> 33;
    z
}

impl Nfa {
    pub(crate) fn structural_hash(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = fnv::FnvHasher::default();
        self.graph.node_count().hash(&mut h);
        self.graph.edge_count().hash(&mut h);
        self.accepting.hash(&mut h);
        self.start.hash(&mut h);
        for edge in self.graph.raw_edges() {
            edge.source().hash(&mut h);
            edge.target().hash(&mut h);
            edge.weight.hash(&mut h);
        }
        fmix64(h.finish())
    }
}

/// We have to have an Eq impl for Nfa so RefIR and CachedNfa can have one
impl std::cmp::Eq for Nfa {}
impl std::cmp::PartialEq for Nfa {
    fn eq(&self, other: &Self) -> bool {
        self.accepting == other.accepting
            && self.start == other.start
            && graph_eq(&self.graph, &other.graph)
    }
}

/// `Arc`-wrapped [`Nfa`] with an O(1) pointer-equality and structural-hash fast path for `RefIR`
/// deduplication.
#[derive(Debug, Clone)]
pub struct SharedNfa(pub Arc<Nfa>, pub(crate) u64);

impl SharedNfa {
    pub fn new(nfa: Nfa) -> Self {
        let hash = nfa.structural_hash();
        Self(Arc::new(nfa), hash)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[inline]
    pub(crate) fn structural_hash(&self) -> u64 {
        self.1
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
        Arc::ptr_eq(&self.0, &other.0) || (self.1 == other.1 && *self.0 == *other.0)
    }
}

impl Eq for SharedNfa {}

/// Pre-closed NFA wrapper suitable for Salsa memoization and fast repeated `accepts_data` checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedNfa {
    pub(crate) nfa: Nfa,
    pub(crate) initial_states: Vec<NodeIndex>,
    pub(crate) initial_is_accepting: bool,
    eps_closures: Vec<NodeBitSet>,
    accepting_bits: NodeBitSet,
}

impl CachedNfa {
    pub fn from_nfa(mut nfa: Nfa) -> Self {
        let n_nodes = nfa.graph.node_count();
        let num_words = (n_nodes + 63) >> 6;
        let eps_closures = precompute_epsilon_closures(&nfa.graph, num_words);
        let mut accepting_bits = NodeBitSet::with_words(num_words);
        for &s in &nfa.accepting {
            let idx = s.index();
            if idx < n_nodes {
                accepting_bits.insert(idx);
            }
        }
        epsilon_closure(&nfa.graph, &mut nfa.start);
        let initial_states: Vec<NodeIndex> = nfa.start.iter().copied().collect();
        let initial_is_accepting = initial_states.iter().any(|s| nfa.accepting.contains(s));
        CachedNfa {
            nfa,
            initial_states,
            initial_is_accepting,
            eps_closures,
            accepting_bits,
        }
    }

    pub fn node_count(&self) -> usize {
        self.nfa.graph.node_count()
    }

    pub fn accepts_data(&self, data: &[EdgeData]) -> bool {
        accepts_data_from_initial(
            &self.nfa,
            &self.initial_states,
            self.initial_is_accepting,
            &self.eps_closures,
            &self.accepting_bits,
            data,
        )
    }
}

#[derive(Clone, Default)]
struct DfaStateMeta {
    is_accepting: bool,
    empty_output_target: Option<NodeIndex>,
    out_start: u32,
    out_end: u32,
    tok_start: u32,
    tok_end: u32,
}

#[derive(Clone, Default)]
struct DfaEdgeIndex {
    states: Vec<DfaStateMeta>,
    first_bytes: Vec<u8>,
    output_edges: Vec<(petgraph::graph::EdgeIndex, NodeIndex)>,
    token_edges: Vec<(petgraph::graph::EdgeIndex, NodeIndex)>,
}

impl DfaEdgeIndex {
    fn build(graph: &DfaGraph, accepting: &BTreeSet<NodeIndex>) -> Self {
        let n_states = graph.node_count();
        let mut states = Vec::with_capacity(n_states);
        let mut first_bytes = Vec::with_capacity(graph.edge_count());
        let mut output_edges = Vec::with_capacity(graph.edge_count());
        let mut token_edges = Vec::new();
        for s in 0..n_states {
            let node = NodeIndex::new(s);
            let out_start = output_edges.len() as u32;
            let tok_start = token_edges.len() as u32;
            let mut empty_output_target = None;
            for edge in graph.edges(node) {
                let eid = edge.id();
                let target = edge.target();
                match edge.weight() {
                    EdgeData::Output(w) => {
                        let bytes = w.as_bytes();
                        if bytes.is_empty() {
                            empty_output_target = Some(target);
                        } else {
                            first_bytes.push(bytes[0]);
                            output_edges.push((eid, target));
                        }
                    }
                    _ => {
                        token_edges.push((eid, target));
                    }
                }
            }
            states.push(DfaStateMeta {
                is_accepting: accepting.contains(&node),
                empty_output_target,
                out_start,
                out_end: output_edges.len() as u32,
                tok_start,
                tok_end: token_edges.len() as u32,
            });
        }
        Self {
            states,
            first_bytes,
            output_edges,
            token_edges,
        }
    }
}

#[derive(Clone)]
pub struct Dfa {
    pub graph: DfaGraph,
    pub accepting: BTreeSet<NodeIndex>,
    pub start: NodeIndex,
    /// When NFA->DFA subset construction exceeds `MAX_DFA_STATES`, we retain the pre-closed bounded
    /// NFA and simulate it directly on demand in `accepts_data` without exponential determinization.
    pub fallback_nfa: Option<Box<CachedNfa>>,
    /// True if branch runs or automaton construction exceeded the DFA budget, signaling callers
    /// to supplement or replace DFA matching with direct rendered-IR pairwise cite comparison.
    pub exceeded_budget: bool,
    edge_index: DfaEdgeIndex,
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

impl FirstEdges {
    /// False only when no stream starting with `first` can be accepted: exactly the first step of
    /// [`Dfa::accepts_data`].
    pub fn may_start(&self, first: Option<&EdgeData>) -> bool {
        if self.always {
            return true;
        }
        match first {
            // empty stream: only an accepting start state accepts it, which sets `always`
            None => false,
            Some(EdgeData::Output(t)) => {
                let t = t.as_str();
                self.outputs
                    .iter()
                    .any(|w| w == t || (!w.is_empty() && t.starts_with(w.as_str())))
            }
            Some(other) => self.tokens.contains(other),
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
                                if w == t_str || t_str.starts_with(w.as_str()) {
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
}

impl Dfa {
    /// See [`FirstEdges`].
    pub fn first_edges(&self) -> FirstEdges {
        let mut fe = FirstEdges::default();
        if self.exceeded_budget {
            fe.always = true;
            return fe;
        }
        if let Some(ref cnfa) = self.fallback_nfa {
            if cnfa.initial_is_accepting {
                fe.always = true;
                return fe;
            }
            for &s in &cnfa.initial_states {
                for edge in cnfa.nfa.graph.edges(s) {
                    let NfaEdge::Token(weight) = edge.weight() else {
                        continue;
                    };
                    match weight {
                        EdgeData::Output(w) => {
                            if !fe.outputs.iter().any(|o| o == w.as_str()) {
                                fe.outputs.push(w.as_str().to_owned());
                            }
                        }
                        other => {
                            if !fe.tokens.contains(other) {
                                fe.tokens.push(other.clone());
                            }
                        }
                    }
                }
            }
            return fe;
        }
        if self.accepting.contains(&self.start) {
            fe.always = true;
            return fe;
        }
        for edge in self.graph.edges(self.start) {
            match edge.weight() {
                EdgeData::Output(w) => {
                    if !fe.outputs.iter().any(|o| o == w.as_str()) {
                        fe.outputs.push(w.as_str().to_owned());
                    }
                }
                other => {
                    if !fe.tokens.contains(other) {
                        fe.tokens.push(other.clone());
                    }
                }
            }
        }
        fe
    }
}

/// We have to have an Eq impl so Dfa can be returned from a salsa query.
/// this compares each graph bit-for-bit.
impl std::cmp::Eq for Dfa {}
impl std::cmp::PartialEq for Dfa {
    fn eq(&self, other: &Self) -> bool {
        self.accepting == other.accepting
            && self.start == other.start
            && self.exceeded_budget == other.exceeded_budget
            && self.fallback_nfa == other.fallback_nfa
            && graph_eq(&self.graph, &other.graph)
    }
}

impl Dfa {
    pub fn from_fallback_nfa(nfa: Nfa, exceeded_budget: bool) -> Self {
        let mut graph = DfaGraph::new();
        let start = graph.add_node(());
        Dfa {
            graph,
            accepting: BTreeSet::new(),
            start,
            fallback_nfa: Some(Box::new(CachedNfa::from_nfa(nfa))),
            exceeded_budget,
            edge_index: DfaEdgeIndex::default(),
        }
    }

    pub fn empty_exceeded() -> Self {
        let mut graph = DfaGraph::new();
        let start = graph.add_node(());
        Dfa {
            graph,
            accepting: BTreeSet::new(),
            start,
            fallback_nfa: None,
            exceeded_budget: true,
            edge_index: DfaEdgeIndex::default(),
        }
    }
}

#[derive(Debug)]
enum DebugNode {
    Node,
    Start,
    Accepting,
    StartAndAccepting,
}

impl fmt::Display for DebugNode {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Node => f.write_str(""),
            _ => <Self as fmt::Debug>::fmt(self, f),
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
        let g = self.graph.map(
            |node, _| {
                let start = node == self.start;
                let accept = self.accepting.contains(&node);
                if start && accept {
                    DebugNode::StartAndAccepting
                } else if start {
                    DebugNode::Start
                } else if accept {
                    DebugNode::Accepting
                } else {
                    DebugNode::Node
                }
            },
            |_, edge| edge.clone(),
        );
        format!(
            "{}",
            Dot::with_attr_getters(
                &g,
                &[],
                &|g, e| {
                    match &g[e.id()] {
                        EdgeData::Output(o) => {
                            return if o.starts_with(" ") || o.ends_with(" ") {
                                format!("label=<&quot;{}&quot;>", o)
                            } else {
                                format!("label=<{}>", o)
                            }
                        }
                        _ => r##"fontname="monospace" style="dashed" fontsize="12.0""##,
                    }
                    .to_string()
                },
                &|g, (node, _)| {
                    match &g[node] {
                        DebugNode::Start => {
                            r##"shape="invhouse" style="filled" fillcolor="#b6d6e2""##
                        }
                        DebugNode::Node => {
                            r##"shape="circle" width="0.2" style=filled fillcolor="#e2ecdf""##
                        }
                        DebugNode::Accepting => r##"shape="box" style=filled fillcolor="#A2B29F""##,
                        // reddish, because it's basically an error
                        DebugNode::StartAndAccepting => r##"style=filled fillcolor="#efb8a5""##,
                    }
                    .to_string()
                }
            )
        )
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
        let dfa1 = match try_to_dfa_inner(&self, max_states, false) {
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
        let rev2 = {
            let mut g = dfa1.graph;
            g.reverse();
            let mut start_set = BTreeSet::new();
            start_set.insert(dfa1.start);
            Nfa {
                graph: g.map(|_, _| (), |_, e| NfaEdge::Token(e.clone())),
                accepting: start_set,
                start: dfa1.accepting,
            }
        };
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

    /// Simulates this NFA directly against a token stream (handling Output prefix splits just like
    /// `Dfa::accepts_data`), without running powerset construction.
    pub fn accepts_data(&self, data: &[EdgeData]) -> bool {
        let n_nodes = self.graph.node_count();
        let num_words = (n_nodes + 63) >> 6;
        let eps_closures = precompute_epsilon_closures(&self.graph, num_words);
        let mut accepting_bits = NodeBitSet::with_words(num_words);
        for &s in &self.accepting {
            let idx = s.index();
            if idx < n_nodes {
                accepting_bits.insert(idx);
            }
        }
        let mut initial_bits = NodeBitSet::with_words(num_words);
        for &s in &self.start {
            let idx = s.index();
            if idx < n_nodes {
                initial_bits.or_assign(&eps_closures[idx]);
            }
        }
        let initial_vec: Vec<NodeIndex> = initial_bits.iter_ones().map(NodeIndex::new).collect();
        let initial_is_accepting = initial_bits.intersects(&accepting_bits);
        accepts_data_from_initial(
            self,
            &initial_vec,
            initial_is_accepting,
            &eps_closures,
            &accepting_bits,
            data,
        )
    }
}

#[inline]
fn match_nfa_token(
    weight: &EdgeData,
    token: &EdgeData,
    next_idx_if_consumed: usize,
) -> Option<(Option<EdgeData>, usize)> {
    match (weight, token) {
        (w, t) if w == t => Some((None, next_idx_if_consumed)),
        (EdgeData::Output(w), EdgeData::Output(t)) => {
            if w == t {
                Some((None, next_idx_if_consumed))
            } else if !w.is_empty() && t.starts_with(w.as_str()) {
                let t_rest = &t[w.len()..];
                if t_rest.is_empty() {
                    Some((None, next_idx_if_consumed))
                } else {
                    Some((Some(EdgeData::Output(t_rest.into())), next_idx_if_consumed))
                }
            } else {
                None
            }
        }
        _ => None,
    }
}

fn accepts_data_from_initial(
    nfa: &Nfa,
    initial: &[NodeIndex],
    initial_is_accepting: bool,
    eps_closures: &[NodeBitSet],
    accepting_bits: &NodeBitSet,
    data: &[EdgeData],
) -> bool {
    use std::cmp::min;
    let Some(first_token) = data.first() else {
        return initial_is_accepting;
    };

    let num_words = accepting_bits.words.len();
    let mut eps_none = NodeBitSet::with_words(num_words);
    let mut has_none_match = false;

    // Fast path: check first-token transitions before allocating worklists/sets so non-matching
    // references reject with zero heap allocations.
    let mut cursors: Vec<(NodeIndex, Option<EdgeData>, usize)> = Vec::new();
    let mut visited: FnvHashSet<(NodeIndex, usize, usize)> = FnvHashSet::default();

    for &s in initial {
        for edge in nfa.graph.edges(s) {
            let NfaEdge::Token(weight) = edge.weight() else {
                continue;
            };
            if let Some((next_prep, next_idx)) = match_nfa_token(weight, first_token, 1) {
                let target_closure = &eps_closures[edge.target().index()];
                if next_prep.is_none() {
                    if next_idx == data.len() && target_closure.intersects(accepting_bits) {
                        return true;
                    }
                    eps_none.or_assign(target_closure);
                    has_none_match = true;
                } else {
                    let prep_len = match &next_prep {
                        Some(EdgeData::Output(rem)) => rem.len(),
                        _ => 0,
                    };
                    for next_node_idx in target_closure.iter_ones() {
                        let next_node = NodeIndex::new(next_node_idx);
                        if visited.insert((next_node, next_idx, prep_len)) {
                            cursors.push((next_node, next_prep.clone(), next_idx));
                        }
                    }
                }
            }
        }
    }

    if has_none_match {
        for next_node_idx in eps_none.iter_ones() {
            let next_node = NodeIndex::new(next_node_idx);
            if visited.insert((next_node, 1, 0)) {
                cursors.push((next_node, None, 1));
            }
        }
    }

    if cursors.is_empty() {
        return false;
    }

    let mut steps = 0usize;
    while let Some((cursor, prepended, idx)) = cursors.pop() {
        steps += 1;
        if steps > MAX_MATCH_STEPS {
            break;
        }
        let first = prepended.as_ref().or_else(|| data.get(idx));
        if first.is_none() && accepting_bits.contains(cursor.index()) {
            return true;
        }
        let Some(token) = first else {
            continue;
        };
        let next_idx_if_consumed = if prepended.is_some() {
            idx
        } else {
            min(idx + 1, data.len())
        };
        eps_none.clear();
        has_none_match = false;
        for edge in nfa.graph.edges(cursor) {
            let target = edge.target();
            let NfaEdge::Token(weight) = edge.weight() else {
                continue;
            };
            if let Some((next_prep, next_idx)) =
                match_nfa_token(weight, token, next_idx_if_consumed)
            {
                let target_closure = &eps_closures[target.index()];
                if next_prep.is_none() {
                    if next_idx == data.len() && target_closure.intersects(accepting_bits) {
                        return true;
                    }
                    eps_none.or_assign(target_closure);
                    has_none_match = true;
                } else {
                    let prep_len = match &next_prep {
                        Some(EdgeData::Output(s)) => s.len(),
                        _ => 0,
                    };
                    for next_node_idx in target_closure.iter_ones() {
                        let next_node = NodeIndex::new(next_node_idx);
                        if visited.insert((next_node, next_idx, prep_len)) {
                            cursors.push((next_node, next_prep.clone(), next_idx));
                        }
                    }
                }
            }
        }
        if has_none_match {
            for next_node_idx in eps_none.iter_ones() {
                let next_node = NodeIndex::new(next_node_idx);
                if visited.insert((next_node, next_idx_if_consumed, 0)) {
                    cursors.push((next_node, None, next_idx_if_consumed));
                }
            }
        }
    }
    false
}

use std::fmt::{self, Formatter};

impl fmt::Debug for Dfa {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        write!(
            f,
            "start:{:?}\naccepting:{:?}\n{:?}\n---\n",
            &self.start,
            &self.accepting,
            Dot::with_config(&self.graph, &[])
        )
    }
}

/// Compact inline-backed bitset of `NodeIndex` values for fast, allocation-free NFA->DFA powerset
/// construction. Up to 256 NFA nodes stay inline on the stack (`4 * 64` bits).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct NodeBitSet {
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
    fn clear(&mut self) {
        for w in &mut self.words {
            *w = 0;
        }
    }

    #[inline]
    fn contains(&self, idx: usize) -> bool {
        let w = idx >> 6;
        w < self.words.len() && ((self.words[w] >> (idx & 63)) & 1) != 0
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

pub fn to_dfa(nfa: &Nfa) -> Dfa {
    try_to_dfa(nfa, usize::MAX).expect("unbounded to_dfa should not fail")
}

pub fn try_to_dfa(nfa: &Nfa, max_states: usize) -> Option<Dfa> {
    try_to_dfa_inner(nfa, max_states, true)
}

fn try_to_dfa_inner(nfa: &Nfa, max_states: usize, build_index: bool) -> Option<Dfa> {
    let n_nodes = nfa.graph.node_count();
    let num_words = (n_nodes + 63) >> 6;
    let init_nodes = n_nodes.min(max_states);
    let init_edges = nfa.graph.edge_count().min(max_states.saturating_mul(4));
    let mut dfa = DfaGraph::with_capacity(init_nodes, init_edges);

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

    let dfa_start_node = dfa.add_node(());
    let mut dfa_accepting = BTreeSet::new();
    if start_set.intersects(&accepting_bits) {
        dfa_accepting.insert(dfa_start_node);
    }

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
                dfa.add_edge(current_node, node, k);
            } else {
                if dfa.node_count() >= max_states {
                    return None;
                }
                let node = dfa.add_node(());
                if set.intersects(&accepting_bits) {
                    dfa_accepting.insert(node);
                }
                dfa_states.insert(set.clone(), node);
                dfa.add_edge(current_node, node, k);
                work.push((set, node));
            }
        }
    }
    let edge_index = if build_index {
        DfaEdgeIndex::build(&dfa, &dfa_accepting)
    } else {
        DfaEdgeIndex::default()
    };
    Some(Dfa {
        graph: dfa,
        start: dfa_start_node,
        accepting: dfa_accepting,
        fallback_nfa: None,
        exceeded_budget: false,
        edge_index,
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
            let Some(meta) = self.edge_index.states.get(cursor.index()) else {
                continue;
            };
            if let Some(rem) = prepended {
                let first_bytes =
                    &self.edge_index.first_bytes[meta.out_start as usize..meta.out_end as usize];
                let out_edges =
                    &self.edge_index.output_edges[meta.out_start as usize..meta.out_end as usize];
                let first_byte = rem.as_bytes()[0];
                for (i, &b) in first_bytes.iter().enumerate() {
                    if b != first_byte {
                        continue;
                    }
                    let (eid, target) = out_edges[i];
                    if let EdgeData::Output(w) = &self.graph[eid] {
                        let w_str = w.as_str();
                        if w_str == rem {
                            cursors.push((target, None, chunk));
                        } else if rem.starts_with(w_str) {
                            cursors.push((target, Some(&rem[w_str.len()..]), chunk));
                        }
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
                            let first_bytes = &self.edge_index.first_bytes
                                [meta.out_start as usize..meta.out_end as usize];
                            let out_edges = &self.edge_index.output_edges
                                [meta.out_start as usize..meta.out_end as usize];
                            let first_byte = t_str.as_bytes()[0];
                            for (i, &b) in first_bytes.iter().enumerate() {
                                if b != first_byte {
                                    continue;
                                }
                                let (eid, target) = out_edges[i];
                                if let EdgeData::Output(w) = &self.graph[eid] {
                                    let w_str = w.as_str();
                                    if w_str == t_str {
                                        cursors.push((target, None, rest));
                                    } else if t_str.starts_with(w_str) {
                                        cursors.push((target, Some(&t_str[w_str.len()..]), rest));
                                    }
                                }
                            }
                        }
                    }
                    other => {
                        let tok_edges = &self.edge_index.token_edges
                            [meta.tok_start as usize..meta.tok_end as usize];
                        for &(eid, target) in tok_edges {
                            if &self.graph[eid] == other {
                                cursors.push((target, None, rest));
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
            let mut found = false;
            for neighbour in self.graph.neighbors(cursor) {
                let weight = self
                    .graph
                    .find_edge(cursor, neighbour)
                    .and_then(|e| self.graph.edge_weight(e))
                    .map(|w| w == token);
                if let Some(true) = weight {
                    cursor = neighbour;
                    found = true;
                    break;
                }
            }
            if !found {
                return false;
            }
        }
        self.accepting.contains(&cursor)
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
        let mut accepting = BTreeSet::new();
        accepting.insert(acc);
        let mut start = BTreeSet::new();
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
        let mut accepting = BTreeSet::new();
        accepting.insert(acc);
        let mut start = BTreeSet::new();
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
    println!("dfa {:?}", Dot::with_config(&dfa.graph, &[]));
    println!("dfa2 {:?}", Dot::with_config(&dfa2.graph, &[]));
    println!("dfa_brz {:?}", Dot::with_config(&dfa2_brz.graph, &[]));
    println!("dfa2_brz {:?}", Dot::with_config(&dfa2_brz.graph, &[]));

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
    println!("abcde {:?}", Dot::with_config(&dfa.graph, &[]));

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
fn test_node_bitset() {
    for &words in &[1usize, 2, 3, 4, 10] {
        let mut a = NodeBitSet::with_words(words);
        let mut b = NodeBitSet::with_words(words);
        assert!(!a.intersects(&b));
        let bit_hi = words * 64 - 3;
        a.insert(1);
        a.insert(bit_hi);
        b.insert(2);
        assert!(!a.intersects(&b));
        b.insert(bit_hi);
        assert!(a.intersects(&b));
        a.or_assign(&b);
        assert!(a.contains(1));
        assert!(a.contains(2));
        assert!(a.contains(bit_hi));
        let ones: Vec<usize> = a.iter_ones().collect();
        assert_eq!(ones, vec![1, 2, bit_hi]);
    }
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
