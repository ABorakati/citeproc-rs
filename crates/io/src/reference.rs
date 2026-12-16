// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2018 Corporation for Digital Scholarship

// it's a tiny crate + type alias to use a faster algorithm (FNV, obviously) on short keys than
// std::collections::HashMap does
extern crate fnv;

use fnv::FnvHashMap;

use super::date::DateOrRange;
use super::names::Name;
use crate::NumberLike;
use csl::{Atom, CslType, DateVariable, Lang, NameVariable, NumberVariable, Variable};

// We're saving copies and allocations by not using String here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    pub id: Atom,
    pub csl_type: CslType,
    pub language: Option<Lang>,

    // each field type gets its own hashmap, as its data type is different
    // and writing a Fn(Variable::Xxx) -> CslJson.xxx; would be O(n)
    // whereas these hashes are essentially O(1) for our purposes
    pub ordinary: FnvHashMap<Variable, String>,
    // we do the conversion on the input side, so is-numeric is just Result::ok
    pub number: FnvHashMap<NumberVariable, NumberLike>,
    pub name: FnvHashMap<NameVariable, Vec<Name>>,
    pub date: FnvHashMap<DateVariable, DateOrRange>,
    /// Unrecognized / custom CSL-JSON or `extra` string/number fields preserved for forward compatibility.
    pub custom: FnvHashMap<Atom, String>,
    /// Raw unknown or empty `type` string when `type` did not match a built-in `CslType`.
    pub custom_type: Option<Atom>,
}

impl Reference {
    pub fn empty(id: Atom, csl_type: CslType) -> Reference {
        Reference {
            id,
            csl_type,
            language: None,
            ordinary: FnvHashMap::default(),
            number: FnvHashMap::default(),
            name: FnvHashMap::default(),
            date: FnvHashMap::default(),
            custom: FnvHashMap::default(),
            custom_type: None,
        }
    }

    pub fn custom(&self, key: &str) -> Option<&str> {
        self.custom.get(&Atom::from(key)).map(String::as_str)
    }

    /// Computes `[u64; 4]` bitmasks of present variables using `csl::AnyVariable::bit_index`,
    /// along with `non_empty_ord_mask` tracking non-empty `self.ordinary` entries in word 0.
    pub fn present_var_masks(&self) -> ([u64; 4], u64) {
        let mut masks = [0u64; 4];
        let mut non_empty_ord_mask = 0u64;

        for (&var, val) in &self.ordinary {
            let (word, bit) = csl::AnyVariable::Ordinary(var).bit_index();
            masks[word] |= bit;
            if !val.is_empty() {
                non_empty_ord_mask |= bit;
            }
        }
        if self.language.is_some() {
            let (word, bit) = csl::AnyVariable::Ordinary(Variable::Language).bit_index();
            masks[word] |= bit;
        }
        for &var in self.number.keys() {
            let (word, bit) = csl::AnyVariable::Number(var).bit_index();
            masks[word] |= bit;
        }
        for &var in self.name.keys() {
            if var == NameVariable::Dummy {
                continue;
            }
            let (word, bit) = csl::AnyVariable::Name(var).bit_index();
            masks[word] |= bit;
        }
        for &var in self.date.keys() {
            let (word, bit) = csl::AnyVariable::Date(var).bit_index();
            masks[word] |= bit;
        }

        (masks, non_empty_ord_mask)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DateOrRange;

    #[test]
    fn present_var_masks_tracks_maps_and_non_empty_ordinary() {
        let mut r = Reference::empty(Atom::from("id1"), CslType::Book);
        r.ordinary.insert(Variable::Title, "Title".into());
        r.ordinary.insert(Variable::Note, "".into());
        r.language = Some(Lang::en_us());
        r.number.insert(NumberVariable::Volume, NumberLike::Num(2));
        r.name.insert(NameVariable::Author, Vec::new());
        r.name.insert(NameVariable::Dummy, Vec::new());
        r.date.insert(DateVariable::Issued, DateOrRange::new(2024, 0, 0));

        let (masks, non_empty_ord) = r.present_var_masks();

        let (tw, tb) = csl::AnyVariable::Ordinary(Variable::Title).bit_index();
        let (nw, nb) = csl::AnyVariable::Ordinary(Variable::Note).bit_index();
        let (lw, lb) = csl::AnyVariable::Ordinary(Variable::Language).bit_index();
        assert_ne!(masks[tw] & tb, 0);
        assert_ne!(masks[nw] & nb, 0);
        assert_ne!(masks[lw] & lb, 0);
        assert_ne!(non_empty_ord & tb, 0);
        assert_eq!(non_empty_ord & nb, 0);

        let (vw, vb) = csl::AnyVariable::Number(NumberVariable::Volume).bit_index();
        assert_ne!(masks[vw] & vb, 0);

        let (aw, ab) = csl::AnyVariable::Name(NameVariable::Author).bit_index();
        let (dw, db) = csl::AnyVariable::Name(NameVariable::Dummy).bit_index();
        assert_ne!(masks[aw] & ab, 0);
        assert_eq!(masks[dw] & db, 0);

        let (iw, ib) = csl::AnyVariable::Date(DateVariable::Issued).bit_index();
        assert_ne!(masks[iw] & ib, 0);
    }
}

