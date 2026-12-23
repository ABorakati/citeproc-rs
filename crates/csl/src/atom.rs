// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! Compact 8-byte `Copy`, lock-free deref string atom replacing `string_cache::DefaultAtom`.
//!
//! Layout (`[u8; 8]`, `#[repr(align(8))]`):
//! - Inline (`len <= 7`): `bytes[0] = ((len as u8) << 1) | 1`, `bytes[1..1 + len]` hold UTF-8 bytes,
//!   remaining trailing bytes are zeroed. Zero locks, zero heap allocation.
//! - Interned (`len >= 8`): the whole 8 bytes are `((id as u64) << 1).to_le_bytes()`, i.e. tag bit 0
//!   (the low bit of `bytes[0]`) is 0 and `id` occupies bits 1..33 of the little-endian u64. `id`
//!   indexes a two-level lock-free `OnceLock` slab directory (`4096 * 4096` slots max).

use crate::fast_hash::{FastHasher, FnvHashMap};
use core::fmt;
use core::hash::{Hash, Hasher};
use core::ops::Deref;
use crate::sync::{Mutex, RwLock};
use std::borrow::Cow;
use std::sync::OnceLock;

const NUM_SHARDS: usize = 64;
const PAGE_SIZE: usize = 4096;
const PAGE_MASK: usize = PAGE_SIZE - 1;
const PAGE_SHIFT: usize = 12;
const NUM_PAGES: usize = 4096;

type Page = Box<[OnceLock<&'static str>]>;
type ShardMap = FnvHashMap<&'static str, u32>;

static PAGES_DIR: [OnceLock<Page>; NUM_PAGES] = [const { OnceLock::new() }; NUM_PAGES];
static SHARDS: OnceLock<[RwLock<ShardMap>; NUM_SHARDS]> = OnceLock::new();
static NEXT_ID: Mutex<u32> = Mutex::new(0);

#[inline]
fn shards() -> &'static [RwLock<ShardMap>; NUM_SHARDS] {
    SHARDS.get_or_init(|| core::array::from_fn(|_| RwLock::new(FnvHashMap::default())))
}

#[inline]
fn shard_index(s: &str) -> usize {
    let mut h = FastHasher::new();
    h.write(s.as_bytes());
    (h.finish() as usize) & (NUM_SHARDS - 1)
}

#[inline]
fn interned_str(id: u32) -> &'static str {
    let idx = id as usize;
    let page = &PAGES_DIR[idx >> PAGE_SHIFT];
    page.get()
        .expect("csl::Atom page must be initialized before deref")[idx & PAGE_MASK]
        .get()
        .copied()
        .expect("csl::Atom slot must be initialized before deref")
}

#[cold]
#[inline(never)]
fn intern_long(s: &str) -> u32 {
    let shard = &shards()[shard_index(s)];
    {
        let reader = shard.read();
        if let Some(&id) = reader.get(s) {
            return id;
        }
    }
    let mut writer = shard.write();
    if let Some(&id) = writer.get(s) {
        return id;
    }
    let leaked: &'static str = Box::leak(s.to_owned().into_boxed_str());
    insert_leaked_locked(&mut writer, leaked)
}

#[cold]
#[inline(never)]
fn intern_long_owned(s: String) -> u32 {
    let shard = &shards()[shard_index(&s)];
    {
        let reader = shard.read();
        if let Some(&id) = reader.get(s.as_str()) {
            return id;
        }
    }
    let mut writer = shard.write();
    if let Some(&id) = writer.get(s.as_str()) {
        return id;
    }
    let leaked: &'static str = Box::leak(s.into_boxed_str());
    insert_leaked_locked(&mut writer, leaked)
}

fn insert_leaked_locked(writer: &mut ShardMap, leaked: &'static str) -> u32 {
    let id = {
        let mut guard = NEXT_ID.lock();
        let id = *guard;
        *guard = id
            .checked_add(1)
            .expect("csl::Atom interned string table exceeded 16M capacity");
        let page_idx = (id as usize) >> PAGE_SHIFT;
        assert!(
            page_idx < NUM_PAGES,
            "csl::Atom interned string table exceeded page directory capacity"
        );
        let page = PAGES_DIR[page_idx].get_or_init(|| {
            std::iter::repeat_with(OnceLock::new)
                .take(PAGE_SIZE)
                .collect::<Vec<_>>()
                .into_boxed_slice()
        });
        let _ = page[(id as usize) & PAGE_MASK].set(leaked);
        id
    };
    writer.insert(leaked, id);
    id
}

/// An interned/inline immutable string atom with O(1) equality and O(1) hashing.
#[derive(Copy, Clone, PartialEq, Eq)]
#[repr(align(8))]
pub struct Atom([u8; 8]);

impl Atom {
    #[inline]
    pub const fn empty() -> Self {
        Self([1, 0, 0, 0, 0, 0, 0, 0])
    }

    #[inline]
    fn from_inline(s: &str) -> Self {
        debug_assert!(s.len() <= 7);
        let mut buf = [0u8; 8];
        buf[0] = ((s.len() as u8) << 1) | 1;
        buf[1..1 + s.len()].copy_from_slice(s.as_bytes());
        Self(buf)
    }

    #[inline]
    fn from_id(id: u32) -> Self {
        Self(((id as u64) << 1).to_le_bytes())
    }

    #[inline]
    pub fn raw_u64(&self) -> u64 {
        u64::from_le_bytes(self.0)
    }

    #[inline]
    pub fn as_str(&self) -> &str {
        let tag = self.0[0];
        if (tag & 1) != 0 {
            let len = (tag >> 1) as usize;
            core::str::from_utf8(&self.0[1..1 + len]).expect("inline Atom is always valid UTF-8")
        } else {
            let id = (u64::from_le_bytes(self.0) >> 1) as u32;
            interned_str(id)
        }
    }
}

impl Default for Atom {
    #[inline]
    fn default() -> Self {
        Self::empty()
    }
}

impl Hash for Atom {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.raw_u64());
    }
}

impl Deref for Atom {
    type Target = str;

    #[inline]
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for Atom {
    #[inline]
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Debug for Atom {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl fmt::Display for Atom {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.as_str(), f)
    }
}

impl PartialOrd for Atom {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Atom {
    #[inline]
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        if self.0 == other.0 {
            core::cmp::Ordering::Equal
        } else {
            self.as_str().cmp(other.as_str())
        }
    }
}

impl PartialEq<str> for Atom {
    #[inline]
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for Atom {
    #[inline]
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<Atom> for str {
    #[inline]
    fn eq(&self, other: &Atom) -> bool {
        self == other.as_str()
    }
}

impl PartialEq<Atom> for &str {
    #[inline]
    fn eq(&self, other: &Atom) -> bool {
        *self == other.as_str()
    }
}

impl PartialEq<String> for Atom {
    #[inline]
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}

impl PartialEq<Atom> for String {
    #[inline]
    fn eq(&self, other: &Atom) -> bool {
        self.as_str() == other.as_str()
    }
}

impl PartialEq<Cow<'_, str>> for Atom {
    #[inline]
    fn eq(&self, other: &Cow<'_, str>) -> bool {
        self.as_str() == other.as_ref()
    }
}

impl PartialEq<crate::SmartString> for Atom {
    #[inline]
    fn eq(&self, other: &crate::SmartString) -> bool {
        self.as_str() == other.as_str()
    }
}

impl From<&Atom> for Atom {
    #[inline]
    fn from(a: &Atom) -> Self {
        *a
    }
}

impl From<&str> for Atom {
    #[inline]
    fn from(s: &str) -> Self {
        if s.len() <= 7 {
            Self::from_inline(s)
        } else {
            Self::from_id(intern_long(s))
        }
    }
}

impl From<String> for Atom {
    #[inline]
    fn from(s: String) -> Self {
        if s.len() <= 7 {
            Self::from_inline(&s)
        } else {
            Self::from_id(intern_long_owned(s))
        }
    }
}

impl From<&String> for Atom {
    #[inline]
    fn from(s: &String) -> Self {
        Self::from(s.as_str())
    }
}

impl From<Box<str>> for Atom {
    #[inline]
    fn from(s: Box<str>) -> Self {
        Self::from(String::from(s))
    }
}

impl From<Cow<'_, str>> for Atom {
    #[inline]
    fn from(s: Cow<'_, str>) -> Self {
        match s {
            Cow::Borrowed(b) => Self::from(b),
            Cow::Owned(o) => Self::from(o),
        }
    }
}

impl From<crate::SmartString> for Atom {
    #[inline]
    fn from(s: crate::SmartString) -> Self {
        Self::from(s.as_str())
    }
}

impl From<&crate::SmartString> for Atom {
    #[inline]
    fn from(s: &crate::SmartString) -> Self {
        Self::from(s.as_str())
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for Atom {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for Atom {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct AtomVisitor;

        impl serde::de::Visitor<'_> for AtomVisitor {
            type Value = Atom;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a string")
            }

            #[inline]
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(Atom::from(v))
            }

            #[inline]
            fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(Atom::from(v))
            }
        }

        deserializer.deserialize_string(AtomVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::hash::BuildHasher;

    #[test]
    fn inline_and_interned_atoms_roundtrip_and_dedup() {
        assert!(!core::mem::needs_drop::<Atom>());
        assert_eq!(core::mem::size_of::<Atom>(), 8);

        let empty = Atom::default();
        assert_eq!(empty.as_str(), "");
        assert_eq!(empty, Atom::from(""));

        for s in ["", "a", "r1", "smith", "1234567"] {
            let a = Atom::from(s);
            let b = Atom::from(s.to_owned());
            assert_eq!(a, b);
            assert_eq!(a.as_str(), s);
            assert_eq!(a.raw_u64(), b.raw_u64());
        }

        let long = "some-long-reference-identifier-123456";
        let a1 = Atom::from(long);
        let a2 = Atom::from(long.to_owned());
        assert_eq!(a1, a2);
        assert_eq!(a1.as_str(), long);
        assert_eq!(a1.raw_u64(), a2.raw_u64());
        assert!(core::ptr::eq(a1.as_str(), a2.as_str()));

        let bh = crate::fast_hash::FastBuildHasher::default();
        assert_eq!(bh.hash_one(a1), bh.hash_one(a2));
    }

    #[test]
    fn inline_and_interned_atom_hash_dispersion() {
        let bh = crate::fast_hash::FastBuildHasher::default();
        let mut h1_inline = std::collections::HashSet::new();
        let mut h2_inline = std::collections::HashSet::new();
        let mut h1_interned = std::collections::HashSet::new();
        let mut h2_interned = std::collections::HashSet::new();

        for i in 1..=150u32 {
            let inline = Atom::from(format!("ref-{i:03}"));
            let h_in = bh.hash_one(inline);
            h1_inline.insert(h_in & 0xff);
            h2_inline.insert((h_in >> 57) & 0x7f);

            let interned = Atom::from(format!("long-reference-id-{i:03}"));
            let h_long = bh.hash_one(interned);
            h1_interned.insert(h_long & 0xff);
            h2_interned.insert((h_long >> 57) & 0x7f);
        }

        assert!(
            h1_inline.len() >= 100 && h2_inline.len() >= 75,
            "inline Atom dispersion too low: H1={}, H2={}",
            h1_inline.len(),
            h2_inline.len()
        );
        assert!(
            h1_interned.len() >= 100 && h2_interned.len() >= 75,
            "interned Atom dispersion too low: H1={}, H2={}",
            h1_interned.len(),
            h2_interned.len()
        );
    }
}
