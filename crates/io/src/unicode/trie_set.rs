//! The lookup half of the `ucd-trie` 0.1.8 crate's `TrieSet`, copied for the generated tables in
//! `latin_cyrillic.rs`. Copyright (c) 2019 Andrew Gallant, licensed MIT OR Apache-2.0
//! (<https://github.com/BurntSushi/ucd-generate>).

const CHUNK_SIZE: usize = 64;

/// A set of codepoints as three tries, one per UTF-8 length class. `ucd-generate --trie-set` emits
/// values of this shape.
pub struct TrieSet {
    pub tree1_level1: &'static [u64],
    pub tree2_level1: &'static [u8],
    pub tree2_level2: &'static [u64],
    pub tree3_level1: &'static [u8],
    pub tree3_level2: &'static [u8],
    pub tree3_level3: &'static [u64],
}

impl TrieSet {
    /// Returns true if and only if the given Unicode scalar value is in this set.
    #[inline]
    pub fn contains_char(&self, c: char) -> bool {
        let cp = c as usize;
        let chunk = if cp < 0x800 {
            self.tree1_level1[cp >> 6]
        } else if cp < 0x10000 {
            match self.tree2_level1.get((cp >> 6) - 0x20) {
                None => return false,
                Some(&leaf) => self.tree2_level2[leaf as usize],
            }
        } else {
            let child = match self.tree3_level1.get((cp >> 12) - 0x10) {
                None => return false,
                Some(&child) => child,
            };
            let i = (child as usize) * CHUNK_SIZE + ((cp >> 6) & 0b111111);
            self.tree3_level3[self.tree3_level2[i] as usize]
        };
        (chunk >> (cp & 0b111111)) & 1 == 1
    }
}
