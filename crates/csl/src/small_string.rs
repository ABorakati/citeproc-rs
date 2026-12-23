// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! A string that stores up to 23 bytes inline (11 on 32-bit targets): most of the engine's strings
//! are tiny (", ").
//!
//! Like the smartstring crate's, it is as large as a `String`, and a longer string is a pointer, a
//! length and a capacity in the same bytes. The two are told apart by the last byte. That is the
//! capacity's most significant one, whose top bit is never set in a `String` (a capacity is at most
//! `isize::MAX`). So a `String` moves in and out without a copy.

use std::borrow::{Borrow, Cow};
use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::iter::FromIterator;
use std::mem::{size_of, ManuallyDrop};
use std::ops::{Add, Deref, DerefMut, RangeBounds};

const WORDS: usize = 3;
const MAX_INLINE: usize = WORDS * size_of::<usize>() - 1;
/// Set in the last byte of an inline string, whose other bits are its length.
const INLINE: u8 = 0x80;

#[derive(Clone, Copy)]
#[repr(C)]
struct Inline {
    /// `bytes[..len]` is UTF-8, and the rest is zero.
    bytes: [u8; MAX_INLINE],
    /// `INLINE | len`
    tag: u8,
}

/// The parts of a `String`.
#[derive(Clone, Copy)]
#[repr(C)]
struct Heap {
    ptr: *mut u8,
    len: usize,
    /// Little-endian on every target, so that its most significant byte is the last one.
    cap_le: usize,
}

/// Every byte of each field is initialized, and any bytes are a valid `words` or `inline`.
#[repr(C)]
union Repr {
    inline: Inline,
    heap: Heap,
    words: [usize; WORDS],
}

const _: () = assert!(size_of::<Repr>() == size_of::<String>());

pub struct SmartString(Repr);

// SAFETY: it owns its bytes, as the `String` that `Heap` came from does.
unsafe impl Send for SmartString {}
// SAFETY: as above, and `&SmartString` only reads.
unsafe impl Sync for SmartString {}

/// A heap string as a `String`, whose parts are written back at the end, also after a panic.
struct HeapGuard<'a> {
    heap: &'a mut Heap,
    string: ManuallyDrop<String>,
}

impl Deref for HeapGuard<'_> {
    type Target = String;

    #[inline]
    fn deref(&self) -> &String {
        &self.string
    }
}

impl DerefMut for HeapGuard<'_> {
    #[inline]
    fn deref_mut(&mut self) -> &mut String {
        &mut self.string
    }
}

impl Drop for HeapGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        *self.heap = Heap::parts(&mut self.string);
    }
}

impl Heap {
    /// The caller gives up `s`, or leaves these parts unused.
    #[inline]
    fn parts(s: &mut ManuallyDrop<String>) -> Heap {
        Heap {
            ptr: s.as_mut_ptr(),
            len: s.len(),
            cap_le: s.capacity().to_le(),
        }
    }

    /// # Safety
    /// The parts are those of a live `String`, and only one owner uses the result.
    #[inline]
    unsafe fn string(self) -> String {
        // SAFETY: the caller's promise.
        unsafe { String::from_raw_parts(self.ptr, self.len, usize::from_le(self.cap_le)) }
    }
}

enum Edit<'a> {
    Inline(&'a mut Inline),
    Heap(HeapGuard<'a>),
}

impl Inline {
    #[inline]
    fn len(&self) -> usize {
        usize::from(self.tag & !INLINE)
    }

    #[inline]
    fn as_str(&self) -> &str {
        // SAFETY: `len() <= MAX_INLINE` and `bytes[..len()]` is UTF-8: it is only written with
        // whole `str`s, and cut or moved at character boundaries.
        unsafe { std::str::from_utf8_unchecked(self.bytes.get_unchecked(..self.len())) }
    }

    /// Writes `s` at `at`, a character boundary, moving what follows. False if it doesn't fit.
    #[inline]
    fn try_insert(&mut self, at: usize, s: &str) -> bool {
        let len = self.len();
        if s.len() > MAX_INLINE - len {
            return false;
        }
        if at != len {
            assert!(self.as_str().is_char_boundary(at));
            self.bytes.copy_within(at..len, at + s.len());
        }
        self.bytes[at..at + s.len()].copy_from_slice(s.as_bytes());
        self.tag += s.len() as u8;
        true
    }

    /// Removes the bytes from `start` to `end`, both character boundaries.
    #[inline]
    fn remove(&mut self, start: usize, end: usize) {
        let len = self.len();
        assert!(start <= end);
        assert!(self.as_str().is_char_boundary(start) && self.as_str().is_char_boundary(end));
        self.bytes.copy_within(end..len, start);
        let new_len = len - (end - start);
        self.bytes[new_len..len].fill(0);
        self.tag = INLINE | new_len as u8;
    }
}

impl SmartString {
    #[inline]
    pub const fn new() -> Self {
        SmartString(Repr {
            inline: Inline {
                bytes: [0; MAX_INLINE],
                tag: INLINE,
            },
        })
    }

    #[inline]
    fn is_inline(&self) -> bool {
        // SAFETY: any bytes are a valid `inline`.
        unsafe { self.0.inline.tag & INLINE != 0 }
    }

    #[inline]
    fn from_heap(s: String) -> Self {
        SmartString(Repr {
            heap: Heap::parts(&mut ManuallyDrop::new(s)),
        })
    }

    #[inline]
    pub fn as_str(&self) -> &str {
        if self.is_inline() {
            // SAFETY: the tag says that this is the field in use.
            unsafe { self.0.inline.as_str() }
        } else {
            // SAFETY: as above, and the parts are those of a live `String`, borrowed with `self`.
            unsafe {
                let heap = self.0.heap;
                std::str::from_utf8_unchecked(std::slice::from_raw_parts(heap.ptr, heap.len))
            }
        }
    }

    #[inline]
    fn edit(&mut self) -> Edit<'_> {
        if self.is_inline() {
            // SAFETY: the tag says that this is the field in use.
            Edit::Inline(unsafe { &mut self.0.inline })
        } else {
            // SAFETY: as above. The guard has the only borrow, and writes back what it changes.
            let heap = unsafe { &mut self.0.heap };
            let string = ManuallyDrop::new(unsafe { heap.string() });
            Edit::Heap(HeapGuard { heap, string })
        }
    }

    /// Moves an inline string to the heap with `s` inserted at `at`.
    #[cold]
    fn spill(&mut self, at: usize, s: &str) {
        let inline = self.as_str();
        let mut heap = String::with_capacity((inline.len() + s.len()).max(2 * MAX_INLINE));
        heap.push_str(&inline[..at]);
        heap.push_str(s);
        heap.push_str(&inline[at..]);
        *self = SmartString::from_heap(heap);
    }

    #[inline]
    pub fn push_str(&mut self, s: &str) {
        match self.edit() {
            Edit::Heap(mut heap) => return heap.push_str(s),
            Edit::Inline(inline) => {
                let len = inline.len();
                if inline.try_insert(len, s) {
                    return;
                }
            }
        }
        self.spill(self.len(), s);
    }

    #[inline]
    pub fn push(&mut self, c: char) {
        self.push_str(c.encode_utf8(&mut [0; 4]));
    }

    pub fn insert_str(&mut self, at: usize, s: &str) {
        match self.edit() {
            Edit::Heap(mut heap) => return heap.insert_str(at, s),
            Edit::Inline(inline) => {
                if inline.try_insert(at, s) {
                    return;
                }
            }
        }
        self.spill(at, s);
    }

    pub fn insert(&mut self, at: usize, c: char) {
        self.insert_str(at, c.encode_utf8(&mut [0; 4]));
    }

    pub fn truncate(&mut self, new_len: usize) {
        match self.edit() {
            Edit::Heap(mut heap) => heap.truncate(new_len),
            Edit::Inline(inline) => {
                let len = inline.len();
                if new_len < len {
                    inline.remove(new_len, len);
                }
            }
        }
    }

    /// Removes the first `count` bytes, which end at a character boundary.
    pub fn remove_front(&mut self, count: usize) {
        match self.edit() {
            Edit::Heap(mut heap) => drop(heap.drain(..count)),
            Edit::Inline(inline) => inline.remove(0, count),
        }
    }

    pub fn clear(&mut self) {
        self.truncate(0);
    }

    pub fn pop(&mut self) -> Option<char> {
        let c = self.chars().next_back()?;
        self.truncate(self.len() - c.len_utf8());
        Some(c)
    }

    pub fn remove(&mut self, at: usize) -> char {
        let c = self[at..]
            .chars()
            .next()
            .expect("cannot remove a char from the end of a string");
        match self.edit() {
            Edit::Heap(mut heap) => drop(heap.drain(at..at + c.len_utf8())),
            Edit::Inline(inline) => inline.remove(at, at + c.len_utf8()),
        }
        c
    }

    pub fn split_off(&mut self, at: usize) -> Self {
        let tail = SmartString::from(&self[at..]);
        self.truncate(at);
        tail
    }

    pub fn replace_range(&mut self, range: impl RangeBounds<usize>, with: &str) {
        let mut s = String::from(self.as_str());
        s.replace_range(range, with);
        *self = SmartString::from(s);
    }
}

impl Clone for SmartString {
    #[inline]
    fn clone(&self) -> Self {
        if self.is_inline() {
            // SAFETY: the tag says that this is the field in use, and it owns nothing.
            SmartString(Repr {
                inline: unsafe { self.0.inline },
            })
        } else {
            SmartString::from_heap(self.as_str().to_owned())
        }
    }
}

impl Drop for SmartString {
    #[inline]
    fn drop(&mut self) {
        if !self.is_inline() {
            // SAFETY: the parts are those of a live `String`, and nothing uses `self` after this.
            drop(unsafe { self.0.heap.string() });
        }
    }
}

impl Default for SmartString {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl Deref for SmartString {
    type Target = str;

    #[inline]
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for SmartString {
    #[inline]
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl Borrow<str> for SmartString {
    #[inline]
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl From<&str> for SmartString {
    #[inline]
    fn from(s: &str) -> Self {
        if s.len() <= MAX_INLINE {
            let mut bytes = [0; MAX_INLINE];
            bytes[..s.len()].copy_from_slice(s.as_bytes());
            let tag = INLINE | s.len() as u8;
            SmartString(Repr {
                inline: Inline { bytes, tag },
            })
        } else {
            SmartString::from_heap(s.to_owned())
        }
    }
}

impl From<String> for SmartString {
    #[inline]
    fn from(s: String) -> Self {
        if s.len() <= MAX_INLINE {
            SmartString::from(s.as_str())
        } else {
            SmartString::from_heap(s)
        }
    }
}

impl From<&String> for SmartString {
    fn from(s: &String) -> Self {
        SmartString::from(s.as_str())
    }
}

impl From<Cow<'_, str>> for SmartString {
    fn from(s: Cow<'_, str>) -> Self {
        match s {
            Cow::Borrowed(s) => SmartString::from(s),
            Cow::Owned(s) => SmartString::from(s),
        }
    }
}

impl From<SmartString> for String {
    fn from(s: SmartString) -> Self {
        if s.is_inline() {
            s.as_str().to_owned()
        } else {
            // SAFETY: the parts are those of a live `String`, which `s` doesn't drop.
            unsafe { ManuallyDrop::new(s).0.heap.string() }
        }
    }
}

impl std::str::FromStr for SmartString {
    type Err = std::convert::Infallible;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(SmartString::from(s))
    }
}

impl<'a> Extend<&'a str> for SmartString {
    fn extend<I: IntoIterator<Item = &'a str>>(&mut self, iter: I) {
        for s in iter {
            self.push_str(s);
        }
    }
}

impl Extend<char> for SmartString {
    fn extend<I: IntoIterator<Item = char>>(&mut self, iter: I) {
        for c in iter {
            self.push(c);
        }
    }
}

impl Extend<SmartString> for SmartString {
    fn extend<I: IntoIterator<Item = SmartString>>(&mut self, iter: I) {
        for s in iter {
            self.push_str(&s);
        }
    }
}

impl<'a> FromIterator<&'a str> for SmartString {
    fn from_iter<I: IntoIterator<Item = &'a str>>(iter: I) -> Self {
        let mut out = SmartString::new();
        out.extend(iter);
        out
    }
}

impl FromIterator<char> for SmartString {
    fn from_iter<I: IntoIterator<Item = char>>(iter: I) -> Self {
        let mut out = SmartString::new();
        out.extend(iter);
        out
    }
}

impl FromIterator<SmartString> for SmartString {
    fn from_iter<I: IntoIterator<Item = SmartString>>(iter: I) -> Self {
        let mut out = SmartString::new();
        out.extend(iter);
        out
    }
}

impl Add<&str> for SmartString {
    type Output = Self;

    fn add(mut self, rhs: &str) -> Self {
        self.push_str(rhs);
        self
    }
}

impl PartialEq for SmartString {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        if self.is_inline() && other.is_inline() {
            // SAFETY: any bytes are valid `words`. Those after an inline string are zero.
            unsafe { self.0.words == other.0.words }
        } else {
            self.as_str() == other.as_str()
        }
    }
}

impl Eq for SmartString {}

impl PartialEq<str> for SmartString {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for SmartString {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for SmartString {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<SmartString> for str {
    fn eq(&self, other: &SmartString) -> bool {
        self == other.as_str()
    }
}

impl PartialEq<SmartString> for &str {
    fn eq(&self, other: &SmartString) -> bool {
        *self == other.as_str()
    }
}

impl PartialEq<SmartString> for String {
    fn eq(&self, other: &SmartString) -> bool {
        self == other.as_str()
    }
}

impl PartialOrd for SmartString {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for SmartString {
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_str().cmp(other.as_str())
    }
}

/// As `str` hashes, which `Borrow<str>` promises.
impl Hash for SmartString {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl fmt::Debug for SmartString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl fmt::Display for SmartString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.as_str(), f)
    }
}

impl fmt::Write for SmartString {
    #[inline]
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.push_str(s);
        Ok(())
    }

    #[inline]
    fn write_char(&mut self, c: char) -> fmt::Result {
        self.push(c);
        Ok(())
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for SmartString {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self)
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for SmartString {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl serde::de::Visitor<'_> for Visitor {
            type Value = SmartString;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a string")
            }

            fn visit_str<E>(self, v: &str) -> Result<SmartString, E> {
                Ok(SmartString::from(v))
            }

            fn visit_string<E>(self, v: String) -> Result<SmartString, E> {
                Ok(SmartString::from(v))
            }
        }
        deserializer.deserialize_string(Visitor)
    }
}

#[cfg(test)]
mod tests {
    use super::{SmartString, MAX_INLINE};

    /// Random edits, across the inline limit, match the same edits of a `String`.
    #[test]
    fn edits_match_string() {
        let pieces = [
            "",
            "x",
            ", ",
            "é",
            "’s",
            "日本",
            "twenty-three bytes long",
            "a tail that never fits inline",
        ];
        let mut seed = 0x9e37_79b9_u32;
        let mut random = |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as usize % below
        };
        let mut ours = SmartString::new();
        let mut theirs = String::new();
        for _ in 0..50_000 {
            let boundaries: Vec<usize> = theirs
                .char_indices()
                .map(|(i, _)| i)
                .chain([theirs.len()])
                .collect();
            let at = boundaries[random(boundaries.len())];
            let piece = pieces[random(pieces.len())];
            match random(12) {
                0 | 1 => {
                    ours.push_str(piece);
                    theirs.push_str(piece);
                }
                2 => {
                    ours.insert_str(at, piece);
                    theirs.insert_str(at, piece);
                }
                3 => {
                    ours.truncate(at);
                    theirs.truncate(at);
                }
                4 => {
                    ours.remove_front(at);
                    theirs.drain(..at);
                }
                5 => assert_eq!(ours.pop(), theirs.pop()),
                6 if at < theirs.len() => assert_eq!(ours.remove(at), theirs.remove(at)),
                7 => assert_eq!(ours.split_off(at).as_str(), theirs.split_off(at)),
                8 => {
                    ours.replace_range(at.., piece);
                    theirs.replace_range(at.., piece);
                }
                9 => ours = SmartString::from(String::from(ours)),
                10 => ours = ours.clone(),
                _ => {
                    ours.push('é');
                    theirs.push('é');
                }
            }
            assert_eq!(ours.as_str(), theirs);
            // Equal text is equal whatever was there before, and wherever it is stored.
            assert!(ours == SmartString::from(theirs.as_str()));
            assert!(ours != SmartString::from(format!("{theirs}\0")));
        }
    }

    #[test]
    fn inline_limit() {
        for len in [0, 1, MAX_INLINE - 1, MAX_INLINE, MAX_INLINE + 1, 100] {
            let text = "a".repeat(len);
            let s = SmartString::from(text.as_str());
            assert_eq!(s.is_inline(), len <= MAX_INLINE);
            assert_eq!(s.as_str(), text);
        }
    }

    /// A panic in an edit leaves the string as it was.
    #[test]
    fn panic_in_an_edit() {
        for text in ["é", "é, with a tail that never fits inline"] {
            let mut s = SmartString::from(text);
            let edit = std::panic::AssertUnwindSafe(|| s.insert_str(1, "x"));
            assert!(std::panic::catch_unwind(edit).is_err());
            assert_eq!(s.as_str(), text);
        }
    }
}
