// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

use csl::{Atom, FnvHashMap};
use std::iter::FromIterator;

/// A set of reference ids that keeps the order they were inserted in.
#[derive(Clone, Default)]
pub struct KeySet {
    order: Vec<Atom>,
    /// Where each id is in `order`.
    index: FnvHashMap<Atom, u32>,
}

impl KeySet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    pub fn contains(&self, key: &Atom) -> bool {
        self.index.contains_key(key)
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Atom> {
        self.order.iter()
    }

    /// Appends `key`, unless it is already there.
    pub fn insert(&mut self, key: Atom) {
        if !self.index.contains_key(&key) {
            self.index.insert(key.clone(), self.order.len() as u32);
            self.order.push(key);
        }
    }

    /// Removes `key`, moving the last id into its place.
    pub fn swap_remove(&mut self, key: &Atom) {
        if let Some(at) = self.index.remove(key) {
            self.order.swap_remove(at as usize);
            if let Some(moved) = self.order.get(at as usize) {
                self.index.insert(moved.clone(), at);
            }
        }
    }
}

/// Equal as sets, whatever the order.
impl PartialEq for KeySet {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().all(|key| other.contains(key))
    }
}

impl Eq for KeySet {}

impl std::fmt::Debug for KeySet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(&self.order).finish()
    }
}

impl Extend<Atom> for KeySet {
    fn extend<I: IntoIterator<Item = Atom>>(&mut self, keys: I) {
        for key in keys {
            self.insert(key);
        }
    }
}

impl FromIterator<Atom> for KeySet {
    fn from_iter<I: IntoIterator<Item = Atom>>(keys: I) -> Self {
        let mut set = KeySet::new();
        set.extend(keys);
        set
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_insertion_order_through_removals() {
        let atoms = |ids: &[&str]| -> KeySet { ids.iter().map(|&id| Atom::from(id)).collect() };
        let mut set = atoms(&["a", "b", "c", "a", "d"]);
        let ids = |set: &KeySet| set.iter().map(|k| k.to_string()).collect::<Vec<_>>();
        assert_eq!(ids(&set), ["a", "b", "c", "d"]);
        set.swap_remove(&"b".into());
        assert_eq!(ids(&set), ["a", "d", "c"]);
        set.swap_remove(&"c".into());
        set.swap_remove(&"missing".into());
        set.swap_remove(&"d".into());
        assert_eq!(ids(&set), ["a"]);
        set.insert("b".into());
        assert_eq!(set, atoms(&["b", "a"]));
    }
}
