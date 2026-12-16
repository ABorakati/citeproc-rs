// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2019 Corporation for Digital Scholarship

use super::cluster::*;
use super::xml::{LocaleDatabase, StyleDatabase};

use std::sync::Arc;

use citeproc_io::output::markup::Markup;
use citeproc_io::{Cite, ClusterMode, Reference};
use csl::Atom;

use fnv::FnvHashSet;

use indexmap::set::IndexSet;

pub trait CiteDatabase: LocaleDatabase + StyleDatabase + Send + Sync {
    fn reference_input(&self, key: Atom) -> Arc<Reference>;
    fn set_reference_input(&mut self, key: Atom, refr: Arc<Reference>);
    fn reference(&self, key: Atom) -> Option<Arc<Reference>>;

    fn all_keys(&self) -> Arc<IndexSet<Atom>>;
    fn set_all_keys(&mut self, keys: Arc<IndexSet<Atom>>);

    fn all_uncited(&self) -> Arc<Uncited>;
    fn set_all_uncited(&mut self, uncited: Arc<Uncited>);

    fn all_cluster_ids(&self) -> Arc<FnvHashSet<ClusterId>>;
    fn set_all_cluster_ids(&mut self, ids: Arc<FnvHashSet<ClusterId>>);

    fn clusters_ordered(&self) -> Arc<Vec<ClusterId>>;
    fn set_clusters_ordered(&mut self, ordered: Arc<Vec<ClusterId>>);

    fn cluster_note_number(&self, key: ClusterId) -> Option<ClusterNumber>;
    fn set_cluster_note_number(&mut self, key: ClusterId, num: Option<ClusterNumber>);

    fn cluster_mode(&self, key: ClusterId) -> Option<ClusterMode>;
    fn set_cluster_mode(&mut self, key: ClusterId, mode: Option<ClusterMode>);

    fn cluster_cites(&self, key: ClusterId) -> Arc<Vec<CiteId>>;
    fn set_cluster_cites(&mut self, key: ClusterId, cites: Arc<Vec<CiteId>>);

    fn cite(&self, data: CiteData) -> CiteId;
    fn lookup_cite(&self, id: CiteId) -> CiteData;

    /// Create ghost cites for disambiguation only as needed.
    /// These are subsequently interned into CiteIds.
    fn ghost_cite(&self, ref_id: Atom) -> Arc<Cite<Markup>>;

    /// Filters out keys not in the library
    fn cited_keys(&self) -> Arc<IndexSet<Atom>>;

    /// Cited reference IDs in first-appearance document order.
    fn cited_keys_ordered(&self) -> Arc<Vec<Atom>>;

    /// Equal to `all.intersection(cited U uncited)`
    /// Also represents "the refs that will be in the bibliography if we generate one"
    fn disamb_participants(&self) -> Arc<IndexSet<Atom>>;

    // All cite ids, in the order they are cited in the document
    fn all_cite_ids(&self) -> Arc<Vec<CiteId>>;

    fn clusters_sorted(&self) -> Arc<Vec<ClusterData>>;
}

#[macro_export]
macro_rules! intern_key {
    ($vis:vis $name:ident) => {
        #[derive(Debug, Clone, Copy, Eq, PartialEq, Hash, Ord, PartialOrd)]
        #[repr(transparent)]
        $vis struct $name(pub u32);
        impl $name {
            #[inline]
            pub const fn from_raw(v: u32) -> Self {
                Self(v)
            }
            #[inline]
            pub const fn as_u32(self) -> u32 {
                self.0
            }
        }
    };
}

intern_key!(pub CiteId);

impl CiteId {
    pub fn lookup<DB: CiteDatabase + ?Sized>(self, db: &DB) -> Arc<Cite<Markup>> {
        match db.lookup_cite(self) {
            CiteData::RealCite { cite, .. } => cite,
            CiteData::BibliographyGhost { cite, .. } => cite,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Hash)]
pub enum CiteData {
    /// This represents an actual cite in an actual cluster in the document.
    RealCite {
        cluster: ClusterId,
        index: u32,
        cite: Arc<Cite<Markup>>,
    },
    /// These are created as necessary when uncited items need to be rendered for disambiguation.
    /// The Arc<Cite> is the null object pattern, used merely to hold a reference id but keep the
    /// cite IR rendering identical for ghost and real cites.
    BibliographyGhost { cite: Arc<Cite<Markup>> },
}

pub fn compute_ghost_cite(_db: &dyn CiteDatabase, ref_id: Atom) -> Arc<Cite<Markup>> {
    Arc::new(Cite::basic(ref_id))
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ClusterData {
    pub id: ClusterId,
    pub number: ClusterNumber,
    pub cites: Arc<Vec<CiteId>>,
}

pub fn compute_reference(db: &dyn CiteDatabase, key: Atom) -> Option<Arc<Reference>> {
    if db.all_keys().contains(&key) {
        Some(db.reference_input(key))
    } else {
        None
    }
}

/// Type to represent which references should appear in a bibiliography even if they are not cited
/// in the document. The default is that references only appear if they are cited.
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum Uncited {
    /// Every single reference known to citeproc-rs will appear in the bibliography.
    All,
    /// A set of reference IDs, merged with the known references, to appear in the bibliography no
    /// matter what.
    Enumerated(IndexSet<Atom>),
}

/// Default is to have no uncited references present in bibliography.
impl Default for Uncited {
    fn default() -> Self {
        Uncited::Enumerated(IndexSet::new())
    }
}

pub fn compute_cited_keys(db: &dyn CiteDatabase) -> Arc<IndexSet<Atom>> {
    let ordered = db.cited_keys_ordered();
    Arc::new(ordered.iter().cloned().collect())
}

pub fn compute_cited_keys_ordered(db: &dyn CiteDatabase) -> Arc<Vec<Atom>> {
    let all = db.all_keys();
    let all_cite_ids = db.all_cite_ids();
    let mut seen = fnv::FnvHashSet::default();
    let mut keys = Vec::new();
    for &id in all_cite_ids.iter() {
        let ref_id = &id.lookup(db).ref_id;
        // make sure there are no keys we wouldn't recognise
        if all.contains(ref_id) && seen.insert(ref_id.clone()) {
            keys.push(ref_id.clone());
        }
    }
    Arc::new(keys)
}

pub fn compute_disamb_participants(db: &dyn CiteDatabase) -> Arc<IndexSet<Atom>> {
    let cited = db.cited_keys();
    let all = db.all_keys();
    let uncited = db.all_uncited();
    match &*uncited {
        Uncited::All => Arc::new(cited.union(&all).cloned().collect()),
        Uncited::Enumerated(specific) => {
            let mut merged = IndexSet::with_capacity(cited.len() + specific.len());
            merged.extend(cited.iter().cloned());
            // make sure there are no keys we wouldn't recognise
            merged.extend(specific.intersection(&all).cloned());
            Arc::new(merged)
        }
    }
}

pub fn compute_all_cite_ids(db: &dyn CiteDatabase) -> Arc<Vec<CiteId>> {
    let clusters = db.clusters_sorted();
    let mut ids = Vec::with_capacity(clusters.iter().map(|c| c.cites.len()).sum());
    for cluster in clusters.iter() {
        ids.extend(cluster.cites.iter().cloned());
    }
    Arc::new(ids)
}

pub fn compute_clusters_sorted(db: &dyn CiteDatabase) -> Arc<Vec<ClusterData>> {
    let cluster_ids = db.clusters_ordered();
    let clusters: Vec<_> = cluster_ids
        .iter()
        // No number? Not considered to be in document, position participant.
        // Although may be disamb participant.
        .filter_map(|&id| get_cluster_data(db, id))
        .collect();
    Arc::new(clusters)
}

pub fn get_cluster_data(db: &dyn CiteDatabase, id: ClusterId) -> Option<ClusterData> {
    db.cluster_note_number(id).map(|mut number| {
        if let Some(ClusterMode::AuthorOnly) = db.cluster_mode(id) {
            number = ClusterNumber::OutsideFlow;
        }
        ClusterData {
            id,
            number,
            cites: db.cluster_cites(id),
        }
    })
}
