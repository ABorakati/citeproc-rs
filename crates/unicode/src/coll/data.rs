// Ported from ICU4X `icu_collator::provider`, under the Unicode License v3.

//! The shapes of the collation tables in `tables.rs`.

use super::char16trie::Char16TrieCursor;
use super::elements::{
    CollationElement, CollationElement32, EMPTY_U16, FFFD_CE, FFFD_CE32, FFFD_CE32_VALUE,
    FFFD_CE_VALUE, NO_CE_PRIMARY,
};
use crate::trie;

const SINGLE_U32: &[u32] = &[FFFD_CE32_VALUE];
const SINGLE_U64: &[u64] = &[FFFD_CE_VALUE];

fn data_ce_to_primary(data_ce: u64, c: char) -> u32 {
    let p = (data_ce >> 32) as u32; // three-byte primary pppppp00
    let lower32 = data_ce as u32 as i32; // base code point b & step s: bbbbbbss (bit 7: isCompressible)
    let mut offset = ((u32::from(c) as i32) - (lower32 >> 8)) * (lower32 & 0x7F); // delta * increment
    let is_compressible = (lower32 & 0x80) != 0;
    offset += (((p >> 8) & 0xFF) as i32) - 2;
    let mut primary = (((offset % 254) + 2) as u32) << 8;
    offset /= 254;
    if is_compressible {
        offset += (((p >> 16) & 0xFF) as i32) - 4;
        primary |= (((offset % 251) + 4) as u32) << 16;
        offset /= 251;
    } else {
        offset += (((p >> 16) & 0xFF) as i32) - 2;
        primary |= (((offset % 254) + 2) as u32) << 16;
        offset /= 254;
    }
    primary | ((p & 0xFF000000) + ((offset as u32) << 24))
}

pub(crate) struct CollationData {
    /// Top level of the code point trie, see `trie.rs`.
    pub top: &'static [u16],
    pub ces: &'static [u64],
    pub ce32s: &'static [u32],
    pub contexts: &'static [u16],
}

impl CollationData {
    #[inline]
    pub(crate) fn ce32_for_char(&self, c: char) -> CollationElement32 {
        CollationElement32::new(trie::get_char(self.top, c))
    }

    pub(crate) fn get_ce32(&self, index: usize) -> CollationElement32 {
        CollationElement32::new(if let Some(&u) = self.ce32s.get(index) {
            u
        } else {
            FFFD_CE32_VALUE
        })
    }

    pub(crate) fn get_ce32s(&self, index: usize, len: usize) -> &'static [u32] {
        if len > 0 {
            if let Some(slice) = self.ce32s.get(index..index + len) {
                return slice;
            }
        }
        SINGLE_U32
    }

    pub(crate) fn get_ces(&self, index: usize, len: usize) -> &'static [u64] {
        if len > 0 {
            if let Some(slice) = self.ces.get(index..index + len) {
                return slice;
            }
        }
        SINGLE_U64
    }

    fn get_default_and_trie_impl(&self, index: usize) -> (CollationElement32, &'static [u16]) {
        if let Some(slice) = self.contexts.get(index..) {
            if slice.len() >= 2 {
                let first = u32::from(slice[0]);
                let second = u32::from(slice[1]);
                return (CollationElement32::new((first << 16) | second), &slice[2..]);
            }
        }
        (FFFD_CE32, EMPTY_U16)
    }

    pub(crate) fn get_default_and_trie(
        &self,
        index: usize,
    ) -> (CollationElement32, Char16TrieCursor) {
        let (ce32, trie) = self.get_default_and_trie_impl(index);
        (ce32, Char16TrieCursor::new(trie))
    }

    pub(crate) fn get_default(&self, index: usize) -> CollationElement32 {
        let (ce32, _) = self.get_default_and_trie_impl(index);
        ce32
    }

    pub(crate) fn ce_from_offset_ce32(
        &self,
        c: char,
        ce32: CollationElement32,
    ) -> CollationElement {
        if let Some(&data_ce) = self.ces.get(ce32.index()) {
            CollationElement::new_from_primary(data_ce_to_primary(data_ce, c))
        } else {
            FFFD_CE
        }
    }
}

pub(crate) struct CollationReordering {
    pub min_high_no_reorder: u32,
    pub reorder_table: &'static [u8], // len always 256
    pub reorder_ranges: &'static [u32],
}

impl CollationReordering {
    pub(crate) fn reorder(&self, primary: u32) -> u32 {
        if let Some(&b) = self.reorder_table.get((primary >> 24) as usize) {
            if b != 0 || primary <= NO_CE_PRIMARY {
                (u32::from(b) << 24) | (primary & 0x00FFFFFF)
            } else {
                self.reorder_ex(primary)
            }
        } else {
            primary
        }
    }

    fn reorder_ex(&self, primary: u32) -> u32 {
        if primary >= self.min_high_no_reorder {
            return primary;
        }
        let q = primary | 0xFFFF;
        for &r in self.reorder_ranges {
            if q < r {
                return primary.wrapping_add(r << 24);
            }
        }
        primary
    }
}
