//! Unicode properties of a character, packed in `tables::PROPS_TOP`.

use crate::tables::PROPS_TOP;
use crate::trie;

const PUNCTUATION: u32 = 1 << 5;
const TITLE_HEAD: u32 = 1 << 6;
const ALPHANUMERIC: u32 = 1 << 7;
const EXTENDED_PICTOGRAPHIC: u32 = 1 << 8;

#[derive(Clone, Copy)]
pub(crate) struct Properties(u32);

impl Properties {
    #[inline]
    pub fn of(c: char) -> Properties {
        Properties(trie::get_char(&PROPS_TOP, c))
    }

    /// The UAX #29 word break class: the index of a `words::Category`.
    pub fn word_category(self) -> u32 {
        self.0 & 31
    }

    /// `General_Category=P`.
    pub fn is_punctuation(self) -> bool {
        self.0 & PUNCTUATION != 0
    }

    /// `General_Category` L, N, S or Co: where titlecasing starts.
    pub fn is_title_head(self) -> bool {
        self.0 & TITLE_HEAD != 0
    }

    /// unicode-segmentation's test for a word, which has its own Unicode version.
    pub fn is_alphanumeric(self) -> bool {
        self.0 & ALPHANUMERIC != 0
    }

    pub fn is_extended_pictographic(self) -> bool {
        self.0 & EXTENDED_PICTOGRAPHIC != 0
    }
}
