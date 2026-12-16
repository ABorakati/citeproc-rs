// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! Fast word-at-a-time 64-bit non-cryptographic hasher replacing `fnv`.

use core::hash::{BuildHasherDefault, Hasher};
use std::collections::{HashMap, HashSet};

const P0: u64 = 0xa076_1d64_78bd_642f;
const P1: u64 = 0xe703_7ed1_a0b4_28db;
const P2: u64 = 0x8ebc_6af0_9c88_c6e3;
const P3: u64 = 0x5899_65cc_7537_4cc3;

#[inline]
const fn mum(a: u64, b: u64) -> u64 {
    let r = (a as u128).wrapping_mul(b as u128);
    (r as u64) ^ ((r >> 64) as u64)
}

#[inline]
fn read_u32_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

#[inline]
fn read_u64_le(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
        bytes[offset + 4],
        bytes[offset + 5],
        bytes[offset + 6],
        bytes[offset + 7],
    ])
}

#[derive(Clone, Copy, Debug)]
pub struct FastHasher(u64);

impl Default for FastHasher {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl FastHasher {
    #[inline]
    pub const fn new() -> Self {
        Self(P0)
    }

    #[inline]
    fn mix_u64(&mut self, word: u64) {
        self.0 = mum(word ^ P1, self.0 ^ P2);
    }
}

impl Hasher for FastHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let len = bytes.len();
        if len <= 3 {
            let packed = if len == 0 {
                0
            } else {
                ((bytes[0] as u64) << 16)
                    | ((bytes[len >> 1] as u64) << 8)
                    | (bytes[len - 1] as u64)
                    | ((len as u64) << 32)
            };
            self.mix_u64(packed);
        } else if len <= 8 {
            let lo = read_u32_le(bytes, 0) as u64;
            let hi = read_u32_le(bytes, len - 4) as u64;
            self.0 = mum((lo | ((len as u64) << 32)) ^ P1, hi ^ self.0 ^ P2);
        } else if len <= 16 {
            let w0 = read_u64_le(bytes, 0);
            let w1 = read_u64_le(bytes, len - 8);
            self.0 = mum(w0 ^ P1, w1 ^ self.0 ^ P2) ^ (len as u64);
        } else {
            self.mix_u64(len as u64);
            let mut i = 0;
            while i + 8 < len {
                self.mix_u64(read_u64_le(bytes, i));
                i += 8;
            }
            self.mix_u64(read_u64_le(bytes, len - 8));
        }
    }

    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.mix_u64(i as u64);
    }

    #[inline]
    fn write_u16(&mut self, i: u16) {
        self.mix_u64(i as u64);
    }

    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.mix_u64(i as u64);
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.mix_u64(i);
    }

    #[inline]
    fn write_u128(&mut self, i: u128) {
        self.mix_u64(i as u64);
        self.mix_u64((i >> 64) as u64);
    }

    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.mix_u64(i as u64);
    }

    #[inline]
    fn write_i8(&mut self, i: i8) {
        self.mix_u64(i as u8 as u64);
    }

    #[inline]
    fn write_i16(&mut self, i: i16) {
        self.mix_u64(i as u16 as u64);
    }

    #[inline]
    fn write_i32(&mut self, i: i32) {
        self.mix_u64(i as u32 as u64);
    }

    #[inline]
    fn write_i64(&mut self, i: i64) {
        self.mix_u64(i as u64);
    }

    #[inline]
    fn write_i128(&mut self, i: i128) {
        self.write_u128(i as u128);
    }

    #[inline]
    fn write_isize(&mut self, i: isize) {
        self.mix_u64(i as usize as u64);
    }

    #[inline]
    fn finish(&self) -> u64 {
        mum(self.0, P3)
    }
}

pub type FastBuildHasher = BuildHasherDefault<FastHasher>;
pub type FastHashMap<K, V> = HashMap<K, V, FastBuildHasher>;
pub type FastHashSet<T> = HashSet<T, FastBuildHasher>;

pub type FnvHasher = FastHasher;
pub type FnvBuildHasher = FastBuildHasher;
pub type FnvHashMap<K, V> = FastHashMap<K, V>;
pub type FnvHashSet<T> = FastHashSet<T>;

#[cfg(test)]
mod tests {
    use super::*;
    use core::hash::BuildHasher;
    use std::collections::HashSet;

    #[test]
    fn zero_bytes_and_high_byte_avalanche() {
        let bh = FastBuildHasher::default();

        let mut seen_zero_hashes = HashSet::new();
        for len in 0..=32 {
            let s = vec![0u8; len];
            assert!(
                seen_zero_hashes.insert(bh.hash_one(s.as_slice())),
                "collision on zero byte slice of len {}",
                len
            );
        }

        let mut h1 = HashSet::new();
        let mut h2 = HashSet::new();
        for i in 0u64..150 {
            let h = bh.hash_one(i << 40);
            h1.insert(h & 0xff);
            h2.insert((h >> 57) & 0x7f);
        }
        assert!(h1.len() >= 100, "poor H1 dispersion: {}", h1.len());
        assert!(h2.len() >= 75, "poor H2 dispersion: {}", h2.len());
    }
}
