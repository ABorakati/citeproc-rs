// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2020 Corporation for Digital Scholarship

use csl::FnvHashMap;
use serde_derive::Deserialize;
use std::sync::Arc;

/// A symbol that identifies a cluster; a newtyped u32. This corresponds to an interned string
/// identifier, managed by [`ClusterInterner`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct ClusterId(pub u32);

impl ClusterId {
    pub fn new(inner: u32) -> Self {
        Self(inner)
    }
    pub fn raw(&self) -> Self {
        self.clone()
    }
}

#[derive(Debug, Clone, Default)]
pub struct ClusterInterner {
    strings: Vec<Arc<str>>,
    ids: FnvHashMap<Arc<str>, ClusterId>,
}

impl ClusterInterner {
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn with_capacity(cap: usize) -> Self {
        Self {
            strings: Vec::with_capacity(cap),
            ids: FnvHashMap::with_capacity_and_hasher(cap, Default::default()),
        }
    }

    #[inline]
    pub fn get_or_intern(&mut self, s: impl AsRef<str>) -> ClusterId {
        let s = s.as_ref();
        if let Some(&id) = self.ids.get(s) {
            return id;
        }
        let id = ClusterId(self.strings.len() as u32);
        let interned: Arc<str> = Arc::from(s);
        self.strings.push(Arc::clone(&interned));
        self.ids.insert(interned, id);
        id
    }

    #[inline]
    pub fn get(&self, s: impl AsRef<str>) -> Option<ClusterId> {
        self.ids.get(s.as_ref()).copied()
    }

    #[inline]
    pub fn resolve(&self, id: ClusterId) -> Option<&str> {
        self.strings.get(id.0 as usize).map(|s| &**s)
    }
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(untagged)]
pub enum IntraNote {
    Single(u32),
    Multi(u32, u32),
}

impl IntraNote {
    pub fn note_number(&self) -> u32 {
        match self {
            IntraNote::Single(x) | IntraNote::Multi(x, _) => *x,
        }
    }

    pub fn intra_index(&self) -> u32 {
        match self {
            IntraNote::Single(_) => 0,
            IntraNote::Multi(_, idx) => *idx,
        }
    }

    fn sort_key(&self) -> (u32, u32, bool) {
        match self {
            IntraNote::Single(n) => (*n, 0, false),
            IntraNote::Multi(n, i) => (*n, *i, true),
        }
    }
}

impl Ord for IntraNote {
    fn cmp(&self, other: &Self) -> Ordering {
        self.sort_key().cmp(&other.sort_key())
    }
}

impl PartialOrd for IntraNote {
    fn partial_cmp(&self, other: &IntraNote) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
#[derive(Clone, Copy, Debug)]
pub enum ClusterNumber {
    OutsideFlow,
    InText(u32),
    Note(IntraNote),
}

impl ClusterNumber {
    pub fn sub_note(self, note: IntraNote) -> Option<u32> {
        use ClusterNumber::*;
        match self {
            Note(self_note) => self_note.note_number().checked_sub(note.note_number()),
            _ => None,
        }
    }
}

use std::cmp::Ordering;

impl Ord for ClusterNumber {
    fn cmp(&self, other: &Self) -> Ordering {
        use ClusterNumber::*;
        match (self, other) {
            (OutsideFlow, OutsideFlow) => Ordering::Equal,
            (OutsideFlow, _) => Ordering::Less,
            (_, OutsideFlow) => Ordering::Greater,
            (InText(a), InText(b)) => a.cmp(b),
            (InText(_), Note(_)) => Ordering::Less,
            (Note(_), InText(_)) => Ordering::Greater,
            (Note(a), Note(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for ClusterNumber {
    fn partial_cmp(&self, other: &ClusterNumber) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intra_note_ord_and_partial_ord_are_consistent() {
        let samples = [
            IntraNote::Single(1),
            IntraNote::Multi(1, 0),
            IntraNote::Multi(1, 1),
            IntraNote::Single(2),
            IntraNote::Multi(2, 0),
            IntraNote::Single(10),
        ];

        // Single(10) must never sort before Multi(1, 0).
        assert!(IntraNote::Single(10) > IntraNote::Multi(1, 0));
        assert!(IntraNote::Multi(1, 0) < IntraNote::Single(2));
        assert!(IntraNote::Single(1) < IntraNote::Multi(1, 1));

        for &a in &samples {
            for &b in &samples {
                assert_eq!(a.partial_cmp(&b), Some(a.cmp(&b)));
                assert_eq!(a == b, a.cmp(&b) == Ordering::Equal);
                assert_eq!(a.cmp(&b), b.cmp(&a).reverse());
            }
        }
        for i in 0..samples.len() {
            for j in (i + 1)..samples.len() {
                assert!(samples[i] < samples[j]);
            }
        }
    }

    #[test]
    fn cluster_number_ord_partial_ord_and_sub_note_never_panic() {
        let samples = [
            ClusterNumber::OutsideFlow,
            ClusterNumber::InText(1),
            ClusterNumber::InText(2),
            ClusterNumber::Note(IntraNote::Single(1)),
            ClusterNumber::Note(IntraNote::Multi(1, 0)),
            ClusterNumber::Note(IntraNote::Multi(1, 1)),
            ClusterNumber::Note(IntraNote::Single(2)),
        ];

        for &a in &samples {
            for &b in &samples {
                assert_eq!(a.partial_cmp(&b), Some(a.cmp(&b)));
                assert_eq!(a == b, a.cmp(&b) == Ordering::Equal);
                assert_eq!(a.cmp(&b), b.cmp(&a).reverse());
            }
        }
        for i in 0..samples.len() {
            for j in (i + 1)..samples.len() {
                assert!(samples[i] < samples[j]);
            }
        }

        // sub_note uses checked_sub and returns None on underflow instead of panicking.
        assert_eq!(
            ClusterNumber::Note(IntraNote::Single(1)).sub_note(IntraNote::Single(3)),
            None
        );
        assert_eq!(
            ClusterNumber::Note(IntraNote::Multi(2, 1)).sub_note(IntraNote::Multi(5, 0)),
            None
        );
        assert_eq!(
            ClusterNumber::Note(IntraNote::Single(5)).sub_note(IntraNote::Multi(2, 1)),
            Some(3)
        );
        assert_eq!(
            ClusterNumber::Note(IntraNote::Multi(5, 1)).sub_note(IntraNote::Single(5)),
            Some(0)
        );
        assert_eq!(
            ClusterNumber::InText(5).sub_note(IntraNote::Single(1)),
            None
        );
        assert_eq!(
            ClusterNumber::OutsideFlow.sub_note(IntraNote::Single(1)),
            None
        );
    }
}
