//! Lookup in the three-level tables that scripts/unidata writes: a top table
//! per property, one entry for each 4096 code points, over shared blocks.

use crate::tables::{TRIE_DATA, TRIE_MID};

/// The value of the code point `c`, which is at most `0x10FFFF`.
#[inline]
pub(crate) fn get(top: &[u16], c: u32) -> u32 {
    let mid = top[(c >> 12) as usize] as usize;
    let block = TRIE_MID[mid * 64 + (c >> 6 & 63) as usize] as usize;
    TRIE_DATA[block * 64 + (c & 63) as usize]
}

#[inline]
pub(crate) fn get_char(top: &[u16], c: char) -> u32 {
    get(top, c as u32)
}
