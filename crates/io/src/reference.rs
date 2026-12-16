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
use csl::{AnyVariable, Atom, CslType, DateVariable, Lang, NameVariable, NumberVariable, Variable};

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

    /// Computes compact variable-presence bitmasks across all built-in variable maps on `Reference`
    /// using the canonical [`csl::AnyVariable::bit_index`] slot layout.
    ///
    /// Also returns `non_empty_ord_mask` with `AnyVariable::Ordinary(v).bit_index().1` set iff
    /// `self.ordinary.get(&v).is_some_and(|s| !s.is_empty())` (covering `Variable` indices `< 64`).
    pub fn present_var_masks(&self) -> ([u64; 4], u64) {
        let mut masks = [0u64; 4];
        let mut non_empty_ord_mask = 0u64;

        for (&v, s) in &self.ordinary {
            let (w, bit) = AnyVariable::Ordinary(v).bit_index();
            masks[w] |= bit;
            if w == 0 && !s.is_empty() {
                non_empty_ord_mask |= bit;
            }
        }
        if self.language.is_some() {
            let (w, bit) = AnyVariable::Ordinary(Variable::Language).bit_index();
            masks[w] |= bit;
        }

        for &v in self.number.keys() {
            let (w, bit) = AnyVariable::Number(v).bit_index();
            masks[w] |= bit;
        }

        for &v in self.name.keys() {
            if v != NameVariable::Dummy {
                let (w, bit) = AnyVariable::Name(v).bit_index();
                masks[w] |= bit;
            }
        }

        for &v in self.date.keys() {
            let (w, bit) = AnyVariable::Date(v).bit_index();
            masks[w] |= bit;
        }

        (masks, non_empty_ord_mask)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::date::{Date, DateOrRange};
    use crate::names::Name;

    #[test]
    fn test_present_var_masks() {
        let mut r = Reference::empty(Atom::from("id1"), CslType::Book);
        assert_eq!(r.present_var_masks(), ([0, 0, 0, 0], 0));

        r.ordinary.insert(Variable::Title, "Book Title".into());
        r.ordinary.insert(Variable::CitationLabel, "".into());
        r.language = Some(Lang::en_us());
        r.number.insert(NumberVariable::Page, NumberLike::Num(42));
        r.name.insert(NameVariable::Author, vec![Name::from_literal("Org")]);
        r.name.insert(NameVariable::Dummy, vec![]);
        r.date
            .insert(DateVariable::Issued, DateOrRange::Single(Date::new(2024, 0, 0)));

        let (masks, non_empty_ord) = r.present_var_masks();
        assert_ne!(masks[0] & (1u64 << (Variable::Title as u32)), 0);
        assert_ne!(masks[0] & (1u64 << (Variable::CitationLabel as u32)), 0);
        assert_ne!(masks[0] & (1u64 << (Variable::Language as u32)), 0);
        assert_eq!(masks[0] & (1u64 << (Variable::DOI as u32)), 0);

        assert_ne!(non_empty_ord & (1u64 << (Variable::Title as u32)), 0);
        assert_eq!(non_empty_ord & (1u64 << (Variable::CitationLabel as u32)), 0);
        assert_eq!(non_empty_ord & (1u64 << (Variable::Language as u32)), 0);

        assert_ne!(masks[1] & (1u64 << (NumberVariable::Page as u32)), 0);
        assert_eq!(masks[1] & (1u64 << (NumberVariable::Volume as u32)), 0);
        assert_ne!(masks[1] & (1u64 << (32 + (NameVariable::Author as u32))), 0);
        assert_eq!(masks[1] & (1u64 << (32 + (NameVariable::Dummy as u32))), 0);

        assert_ne!(masks[2] & (1u64 << (DateVariable::Issued as u32)), 0);
        assert_eq!(masks[2] & (1u64 << (DateVariable::Accessed as u32)), 0);
        assert_eq!(masks[3], 0);
    }
}
