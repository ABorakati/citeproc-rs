// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! A string that stores up to 22 bytes inline: most of the engine's strings are tiny (", ").
//! The inline layout, a byte array and a length, is the one proved memory safe in Rattle.
//!
//! It is 24 bytes, as a `String` is: a longer string is a boxed `String`. With 23 inline bytes and
//! an unboxed `String` it was 32 bytes, and the engine 10% slower.

use std::borrow::{Borrow, Cow};
use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::iter::FromIterator;
use std::ops::{Add, Deref, RangeBounds};

const MAX_INLINE: usize = 22;

#[derive(Clone, Copy)]
struct InlineBuf {
    /// `bytes[..len]` is UTF-8.
    bytes: [u8; MAX_INLINE],
    len: u8,
}

impl InlineBuf {
    const EMPTY: InlineBuf = InlineBuf {
        bytes: [0; MAX_INLINE],
        len: 0,
    };

    #[inline]
    fn as_str(&self) -> &str {
        // SAFETY: `len <= MAX_INLINE` and `bytes[..len]` is UTF-8: it is only ever written with
        // whole `str`s, and cut or moved at character boundaries.
        unsafe { std::str::from_utf8_unchecked(&self.bytes[..usize::from(self.len)]) }
    }

    /// Writes `s` at `at`, a character boundary, moving what follows. False if it doesn't fit.
    #[inline]
    fn try_insert(&mut self, at: usize, s: &str) -> bool {
        let len = usize::from(self.len);
        let new_len = len + s.len();
        if new_len > MAX_INLINE {
            return false;
        }
        if at != len {
            assert!(self.as_str().is_char_boundary(at));
            self.bytes.copy_within(at..len, at + s.len());
        }
        self.bytes[at..at + s.len()].copy_from_slice(s.as_bytes());
        self.len = new_len as u8;
        true
    }
}

#[derive(Clone)]
enum Repr {
    Inline(InlineBuf),
    Heap(Box<String>),
}

#[derive(Clone)]
pub struct SmartString(Repr);

impl SmartString {
    #[inline]
    pub const fn new() -> Self {
        SmartString(Repr::Inline(InlineBuf::EMPTY))
    }

    #[inline]
    pub fn as_str(&self) -> &str {
        match &self.0 {
            Repr::Inline(buf) => buf.as_str(),
            Repr::Heap(s) => s,
        }
    }

    /// Moves to the heap, with room for `additional` more bytes.
    #[cold]
    fn spill(&mut self, additional: usize) -> &mut String {
        if let Repr::Inline(buf) = &self.0 {
            let inline = buf.as_str();
            let mut s = String::with_capacity((inline.len() + additional).max(2 * MAX_INLINE));
            s.push_str(inline);
            self.0 = Repr::Heap(Box::new(s));
        }
        match &mut self.0 {
            Repr::Heap(s) => s,
            Repr::Inline(_) => unreachable!(),
        }
    }

    #[inline]
    pub fn push_str(&mut self, s: &str) {
        match &mut self.0 {
            Repr::Heap(heap) => heap.push_str(s),
            Repr::Inline(buf) => {
                if !buf.try_insert(usize::from(buf.len), s) {
                    self.spill(s.len()).push_str(s);
                }
            }
        }
    }

    #[inline]
    pub fn push(&mut self, c: char) {
        match &mut self.0 {
            Repr::Heap(heap) => heap.push(c),
            Repr::Inline(_) => self.push_str(c.encode_utf8(&mut [0; 4])),
        }
    }

    pub fn insert_str(&mut self, at: usize, s: &str) {
        match &mut self.0 {
            Repr::Heap(heap) => heap.insert_str(at, s),
            Repr::Inline(buf) => {
                if !buf.try_insert(at, s) {
                    self.spill(s.len()).insert_str(at, s);
                }
            }
        }
    }

    pub fn insert(&mut self, at: usize, c: char) {
        self.insert_str(at, c.encode_utf8(&mut [0; 4]));
    }

    pub fn truncate(&mut self, new_len: usize) {
        match &mut self.0 {
            Repr::Heap(heap) => heap.truncate(new_len),
            Repr::Inline(buf) => {
                if new_len < usize::from(buf.len) {
                    assert!(buf.as_str().is_char_boundary(new_len));
                    buf.len = new_len as u8;
                }
            }
        }
    }

    /// Removes the first `count` bytes, which end at a character boundary.
    pub fn remove_front(&mut self, count: usize) {
        match &mut self.0 {
            Repr::Heap(heap) => drop(heap.drain(..count)),
            Repr::Inline(buf) => {
                assert!(buf.as_str().is_char_boundary(count));
                buf.bytes.copy_within(count..usize::from(buf.len), 0);
                buf.len -= count as u8;
            }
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
        self.replace_range(at..at + c.len_utf8(), "");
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
            let mut buf = InlineBuf::EMPTY;
            buf.bytes[..s.len()].copy_from_slice(s.as_bytes());
            buf.len = s.len() as u8;
            SmartString(Repr::Inline(buf))
        } else {
            SmartString(Repr::Heap(Box::new(s.to_owned())))
        }
    }
}

impl From<String> for SmartString {
    #[inline]
    fn from(s: String) -> Self {
        if s.len() <= MAX_INLINE {
            SmartString::from(s.as_str())
        } else {
            SmartString(Repr::Heap(Box::new(s)))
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
        match s.0 {
            Repr::Inline(buf) => buf.as_str().to_owned(),
            Repr::Heap(s) => *s,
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
        self.as_str() == other.as_str()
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
    use super::SmartString;

    /// Every edit, across the inline limit, matches the same edit of a `String`.
    #[test]
    fn edits_match_string() {
        for base in ["", "a", "é, ", "twenty-two bytes long!", "twenty-three bytes long", "ééééééééééé and more"] {
            for add in ["", "x", "’", "a longer tail that does not fit inline"] {
                let boundaries = base.char_indices().map(|(i, _)| i).chain([base.len()]);
                for at in boundaries {
                    let mut ours = SmartString::from(base);
                    let mut theirs = String::from(base);
                    ours.insert_str(at, add);
                    theirs.insert_str(at, add);
                    assert_eq!(ours.as_str(), theirs);
                    assert_eq!(ours.split_off(at).as_str(), theirs.split_off(at));
                    assert_eq!(ours.as_str(), theirs);
                    ours.push_str(add);
                    theirs.push_str(add);
                    assert_eq!(ours.pop(), theirs.pop());
                    ours.push('é');
                    theirs.push('é');
                    assert_eq!(ours.remove(0), theirs.remove(0));
                    assert_eq!(ours.as_str(), theirs);
                    let front = theirs.chars().next().map_or(0, char::len_utf8);
                    ours.remove_front(front);
                    theirs.drain(..front);
                    assert_eq!(ours.as_str(), theirs);
                }
            }
        }
    }
}
