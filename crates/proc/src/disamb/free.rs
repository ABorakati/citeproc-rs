// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2019 Corporation for Digital Scholarship

use crate::prelude::fnv_set_with_cap;
use csl::LocatorType;
use csl::{AnyVariable, NumberVariable, Variable};
use csl::{Cond, Position};
use csl::{CondSet, Match};
use csl::FnvHashSet;

#[cfg(kani)]
#[path = "../kani_position.rs"]
mod kani_position;

/// A convenient enum of the only conds that can actually change between cites
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
#[repr(transparent)]
pub struct FreeCond(u64);

impl FreeCond {
    pub const YEAR_SUFFIX: Self = Self(1);
    pub const YEAR_SUFFIX_FALSE: Self = Self(1 << 1);

    pub const FIRST: Self = Self(1 << 2);
    pub const FIRST_FALSE: Self = Self(1 << 3);
    pub const IBID: Self = Self(1 << 4);
    pub const IBID_FALSE: Self = Self(1 << 5);
    pub const NEAR_NOTE: Self = Self(1 << 6);
    pub const NEAR_NOTE_FALSE: Self = Self(1 << 7);
    pub const FAR_NOTE: Self = Self(1 << 8);
    pub const FAR_NOTE_FALSE: Self = Self(1 << 9);
    pub const IBID_WITH_LOCATOR: Self = Self(1 << 10);
    pub const IBID_WITH_LOCATOR_FALSE: Self = Self(1 << 11);
    pub const SUBSEQUENT: Self = Self(1 << 12); // Cool: FRNN = SUBSEQUENT.
    pub const SUBSEQUENT_FALSE: Self = Self(1 << 13);

    pub const LOCATOR: Self = Self(1 << 14);
    pub const LOCATOR_FALSE: Self = Self(1 << 15);

    pub const LT_BOOK: Self = Self(1 << 16);
    pub const LT_BOOK_FALSE: Self = Self(1 << 17);
    pub const LT_CHAPTER: Self = Self(1 << 18);
    pub const LT_CHAPTER_FALSE: Self = Self(1 << 19);
    pub const LT_COLUMN: Self = Self(1 << 20);
    pub const LT_COLUMN_FALSE: Self = Self(1 << 21);
    pub const LT_FIGURE: Self = Self(1 << 22);
    pub const LT_FIGURE_FALSE: Self = Self(1 << 23);
    pub const LT_FOLIO: Self = Self(1 << 24);
    pub const LT_FOLIO_FALSE: Self = Self(1 << 25);
    pub const LT_ISSUE: Self = Self(1 << 26);
    pub const LT_ISSUE_FALSE: Self = Self(1 << 27);
    pub const LT_LINE: Self = Self(1 << 28);
    pub const LT_LINE_FALSE: Self = Self(1 << 29);
    pub const LT_NOTE: Self = Self(1 << 30);
    pub const LT_NOTE_FALSE: Self = Self(1 << 31);
    pub const LT_OPUS: Self = Self(1 << 32);
    pub const LT_OPUS_FALSE: Self = Self(1 << 33);
    pub const LT_PAGE: Self = Self(1 << 34);
    pub const LT_PAGE_FALSE: Self = Self(1 << 35);
    pub const LT_PARAGRAPH: Self = Self(1 << 36);
    pub const LT_PARAGRAPH_FALSE: Self = Self(1 << 37);
    pub const LT_PART: Self = Self(1 << 38);
    pub const LT_PART_FALSE: Self = Self(1 << 39);
    pub const LT_SECTION: Self = Self(1 << 40);
    pub const LT_SECTION_FALSE: Self = Self(1 << 41);
    pub const LT_SUBVERBO: Self = Self(1 << 42);
    pub const LT_SUBVERBO_FALSE: Self = Self(1 << 43);
    pub const LT_VERSE: Self = Self(1 << 44);
    pub const LT_VERSE_FALSE: Self = Self(1 << 45);
    pub const LT_VOLUME: Self = Self(1 << 46);
    pub const LT_VOLUME_FALSE: Self = Self(1 << 47);

    pub const DISAMBIGUATE: Self = Self(1 << 48);
    pub const DISAMBIGUATE_FALSE: Self = Self(1 << 49);

    // TODO(CSL-M): enable these

    // pub const LT_ARTICLE: Self = Self(1 << 48);
    // pub const LT_ARTICLE_FALSE: Self = Self(1 << 49);
    // pub const LT_SUBPARAGRAPH: Self = Self(1 << 50);
    // pub const LT_SUBPARAGRAPH_FALSE: Self = Self(1 << 51);
    // pub const LT_RULE: Self = Self(1 << 52);
    // pub const LT_RULE_FALSE: Self = Self(1 << 53);
    // pub const LT_SUBSECTION: Self = Self(1 << 54);
    // pub const LT_SUBSECTION_FALSE: Self = Self(1 << 55);
    // pub const LT_SCHEDULE: Self = Self(1 << 56);
    // pub const LT_SCHEDULE_FALSE: Self = Self(1 << 57);
    // pub const LT_TITLE: Self = Self(1 << 58);
    // pub const LT_TITLE_FALSE: Self = Self(1 << 59);
    // pub const LT_SUPPLEMENT: Self = Self(1 << 60);
    // pub const LT_SUPPLEMENT_FALSE: Self = Self(1 << 61);

    // No disambiguate, because you can't use this to do any more disambiguation, so unhelpful.

    pub const ALL_BITS: u64 = Self::YEAR_SUFFIX.0
        | Self::YEAR_SUFFIX_FALSE.0
        | Self::FIRST.0
        | Self::FIRST_FALSE.0
        | Self::IBID.0
        | Self::IBID_FALSE.0
        | Self::NEAR_NOTE.0
        | Self::NEAR_NOTE_FALSE.0
        | Self::FAR_NOTE.0
        | Self::FAR_NOTE_FALSE.0
        | Self::IBID_WITH_LOCATOR.0
        | Self::IBID_WITH_LOCATOR_FALSE.0
        | Self::SUBSEQUENT.0
        | Self::SUBSEQUENT_FALSE.0
        | Self::LOCATOR.0
        | Self::LOCATOR_FALSE.0
        | Self::LT_BOOK.0
        | Self::LT_BOOK_FALSE.0
        | Self::LT_CHAPTER.0
        | Self::LT_CHAPTER_FALSE.0
        | Self::LT_COLUMN.0
        | Self::LT_COLUMN_FALSE.0
        | Self::LT_FIGURE.0
        | Self::LT_FIGURE_FALSE.0
        | Self::LT_FOLIO.0
        | Self::LT_FOLIO_FALSE.0
        | Self::LT_ISSUE.0
        | Self::LT_ISSUE_FALSE.0
        | Self::LT_LINE.0
        | Self::LT_LINE_FALSE.0
        | Self::LT_NOTE.0
        | Self::LT_NOTE_FALSE.0
        | Self::LT_OPUS.0
        | Self::LT_OPUS_FALSE.0
        | Self::LT_PAGE.0
        | Self::LT_PAGE_FALSE.0
        | Self::LT_PARAGRAPH.0
        | Self::LT_PARAGRAPH_FALSE.0
        | Self::LT_PART.0
        | Self::LT_PART_FALSE.0
        | Self::LT_SECTION.0
        | Self::LT_SECTION_FALSE.0
        | Self::LT_SUBVERBO.0
        | Self::LT_SUBVERBO_FALSE.0
        | Self::LT_VERSE.0
        | Self::LT_VERSE_FALSE.0
        | Self::LT_VOLUME.0
        | Self::LT_VOLUME_FALSE.0
        | Self::DISAMBIGUATE.0
        | Self::DISAMBIGUATE_FALSE.0;

    #[inline]
    pub const fn empty() -> Self {
        Self(0)
    }

    #[inline]
    pub const fn bits(self) -> u64 {
        self.0
    }

    #[inline]
    pub const fn from_bits_truncate(bits: u64) -> Self {
        Self(bits & Self::ALL_BITS)
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    #[inline]
    pub const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }

    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[inline]
    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    #[inline]
    pub fn remove(&mut self, other: Self) {
        self.0 &= !other.0;
    }
}

impl std::ops::BitOr for FreeCond {
    type Output = Self;
    #[inline]
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl std::ops::BitOrAssign for FreeCond {
    #[inline]
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl std::ops::BitAnd for FreeCond {
    type Output = Self;
    #[inline]
    fn bitand(self, rhs: Self) -> Self {
        Self(self.0 & rhs.0)
    }
}

impl std::ops::BitAndAssign for FreeCond {
    #[inline]
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}

impl std::ops::Sub for FreeCond {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: Self) -> Self {
        Self(self.0 & !rhs.0)
    }
}

impl std::ops::Not for FreeCond {
    type Output = Self;
    #[inline]
    fn not(self) -> Self {
        Self(!self.0 & Self::ALL_BITS)
    }
}

impl std::iter::FromIterator<FreeCond> for FreeCond {
    fn from_iter<T: IntoIterator<Item = FreeCond>>(iter: T) -> Self {
        let mut res = Self::empty();
        for item in iter {
            res |= item;
        }
        res
    }
}

impl std::iter::Extend<FreeCond> for FreeCond {
    fn extend<T: IntoIterator<Item = FreeCond>>(&mut self, iter: T) {
        for item in iter {
            *self |= item;
        }
    }
}

/// Bits 16..=47: the locator-type bits only. Excludes the DISAMBIGUATE / DISAMBIGUATE_FALSE bits
/// (48, 49) that sit above them in `ALL_BITS`.
const LT_BITS: u64 = ((1u64 << 48) - 1) & !((1u64 << 16) - 1);
#[allow(dead_code)]
const LT_MASK: FreeCond = FreeCond::from_bits_truncate(u64::MAX << 16 & LT_BITS);
const LT_MASK_TRUE: FreeCond = FreeCond::from_bits_truncate(0x5555_5555_5555_5555 << 16 & LT_BITS);
const LT_MASK_FALSE: FreeCond =
    FreeCond::from_bits_truncate(0xAAAA_AAAA_AAAA_AAAA << 16 & LT_BITS);

const FC_MASK_TRUE: FreeCond = FreeCond::from_bits_truncate(0x5555_5555_5555_5555);
const FC_MASK_FALSE: FreeCond = FreeCond::from_bits_truncate(0xAAAA_AAAA_AAAA_AAAA);

#[test]
fn test_lt_mask() {
    assert!(LT_MASK.contains(FreeCond::LT_VOLUME_FALSE));
    assert!(LT_MASK.contains(FreeCond::LT_VOLUME));
    assert!(LT_MASK.contains(FreeCond::LT_BOOK));
    assert!(!LT_MASK.contains(FreeCond::LOCATOR));
    assert!(!LT_MASK.contains(FreeCond::LOCATOR_FALSE));
    assert!(LT_MASK_TRUE.contains(FreeCond::LT_PAGE));
    assert!(LT_MASK_TRUE.contains(FreeCond::LT_VOLUME));
    assert!(!LT_MASK_TRUE.contains(FreeCond::LT_VOLUME_FALSE));
    assert!(LT_MASK_FALSE.contains(FreeCond::LT_VOLUME_FALSE));
    assert!(LT_MASK_FALSE.contains(FreeCond::LT_PAGE_FALSE));
    assert!(!LT_MASK_FALSE.contains(FreeCond::LT_PAGE));

    assert!(FC_MASK_TRUE.contains(FreeCond::LOCATOR));
    assert!(FC_MASK_FALSE.contains(FreeCond::LOCATOR_FALSE));
}

#[test]
fn test_invert() {
    assert!((FreeCond::LT_VOLUME & FreeCond::LT_VOLUME.invert()).is_empty());
    assert!(
        (FreeCond::LT_VOLUME | FreeCond::LT_PAGE).invert()
            == (FreeCond::LT_VOLUME_FALSE | FreeCond::LT_PAGE_FALSE)
    );
}

#[test]
fn test_free_cond_bitflag_ops() {
    assert_eq!(FreeCond::ALL_BITS, (1u64 << 50) - 1);
    assert_eq!(FreeCond::from_bits_truncate(u64::MAX).bits(), FreeCond::ALL_BITS);
    assert_eq!((!FreeCond::empty()).bits(), FreeCond::ALL_BITS);
    assert!(!(!FreeCond::FIRST).contains(FreeCond::FIRST));
    assert_eq!(
        (FreeCond::FIRST | FreeCond::LOCATOR) - FreeCond::FIRST,
        FreeCond::LOCATOR
    );
    let mut fc = FreeCond::empty();
    fc.insert(FreeCond::IBID);
    assert!(fc.contains(FreeCond::IBID));
    fc.insert(FreeCond::LOCATOR);
    fc.remove(FreeCond::IBID);
    assert_eq!(fc, FreeCond::LOCATOR);
    assert!(FreeCond::FIRST.union(FreeCond::LOCATOR).contains(FreeCond::FIRST));
}

macro_rules! match_fc {
    (@internal match ($pos:expr) { $($c:ident => $lt:path,)+ }) => {
        $(
            if ($pos).contains(FreeCond::$c) {
                return Some($lt);
            }
        )*
    };
    (@locator_type $pos:expr) => {
        match_fc! { @internal
            match ($pos) {
                LT_BOOK       => LocatorType::Book,
                LT_CHAPTER    => LocatorType::Chapter,
                LT_COLUMN     => LocatorType::Column,
                LT_FIGURE     => LocatorType::Figure,
                LT_FOLIO      => LocatorType::Folio,
                LT_ISSUE      => LocatorType::Issue,
                LT_LINE       => LocatorType::Line,
                LT_NOTE       => LocatorType::Note,
                LT_OPUS       => LocatorType::Opus,
                LT_PAGE       => LocatorType::Page,
                LT_PARAGRAPH  => LocatorType::Paragraph,
                LT_PART       => LocatorType::Part,
                LT_SECTION    => LocatorType::Section,
                LT_SUBVERBO   => LocatorType::SubVerbo,
                LT_VERSE      => LocatorType::Verse,
                LT_VOLUME     => LocatorType::Volume,
            }
        }
    };
}

#[test]
fn test_free_to_loc_type() {
    let x = FreeCond::LT_PART;
    assert_eq!(x.to_loc_type(), Some(LocatorType::Part));
    let x = FreeCond::LT_PART_FALSE;
    assert_eq!(x.to_loc_type(), None);
    let x = FreeCond::LT_PART_FALSE | FreeCond::LT_VERSE;
    assert_eq!(x.to_loc_type(), Some(LocatorType::Verse));
    let x = FreeCond::LOCATOR;
    assert_eq!(x.to_loc_type(), Some(LocatorType::Page));
    let x = FreeCond::IBID | FreeCond::IBID_WITH_LOCATOR_FALSE;
    assert_eq!(x.to_loc_type(), None);
}

/// Maximum number of distinct free-condition branch runs kept for a single reference or style.
pub const MAX_BRANCH_RUNS: usize = 64;

impl FreeCond {
    /// Returns the semantic tuple that `RefContext::from_free_cond` actually observes.
    pub fn to_semantic_key(self) -> (Option<LocatorType>, Position, bool) {
        let pos = if self.contains(FreeCond::IBID_WITH_LOCATOR | FreeCond::NEAR_NOTE) {
            Position::IbidWithLocatorNear
        } else if self.contains(FreeCond::IBID_WITH_LOCATOR) {
            Position::IbidWithLocator
        } else if self.contains(FreeCond::IBID | FreeCond::NEAR_NOTE) {
            Position::IbidNear
        } else if self.contains(FreeCond::IBID) {
            Position::Ibid
        } else if self.contains(FreeCond::NEAR_NOTE) {
            Position::NearNote
        } else if self.contains(FreeCond::FAR_NOTE) {
            Position::FarNote
        } else if self.contains(FreeCond::SUBSEQUENT) || self.contains(FreeCond::FIRST_FALSE) {
            Position::Subsequent
        } else {
            Position::First
        };
        (self.to_loc_type(), pos, self.contains(FreeCond::YEAR_SUFFIX))
    }

    pub fn to_loc_type(self) -> Option<LocatorType> {
        // the run doesn't use or check variable="locator", doesn't check locator="XXX", or
        // relies on FORALL XXX match="none" locator="XXX" (i.e. 'no locator type so no
        // locator')
        if (!self.contains(FreeCond::LOCATOR) && !self.intersects(LT_MASK_TRUE))
            || self.contains(LT_MASK_FALSE)
        {
            return None;
        }
        match_fc!(@locator_type self);
        // Here `self` contains LOCATOR and no positive locator type: the run only cares that the
        // locator type is not one of the excluded (`LT_*_FALSE`) ones. Pick an allowed type,
        // preferring `Page` (the default locator type) when it is allowed.
        let excluded = (self & LT_MASK_FALSE).invert();
        if !excluded.contains(FreeCond::LT_PAGE) {
            return Some(LocatorType::Page);
        }
        let allowed = LT_MASK_TRUE - excluded;
        match_fc!(@locator_type allowed);
        None
    }

    pub fn invert(self) -> Self {
        FreeCond::from_bits_truncate(
            (self & FC_MASK_TRUE).bits() << 1 | ((self & FC_MASK_FALSE).bits() >> 1),
        )
    }
    pub fn is_incompatible(self) -> bool {
        const INCOMPAT: &[FreeCond] = &[
            FreeCond::IBID.union(FreeCond::FAR_NOTE),
            FreeCond::IBID_WITH_LOCATOR.union(FreeCond::FAR_NOTE),
            FreeCond::IBID_FALSE.union(FreeCond::IBID_WITH_LOCATOR),
            FreeCond::SUBSEQUENT_FALSE.union(FreeCond::IBID),
            FreeCond::SUBSEQUENT_FALSE.union(FreeCond::FAR_NOTE),
            FreeCond::SUBSEQUENT_FALSE.union(FreeCond::NEAR_NOTE),
            FreeCond::SUBSEQUENT_FALSE.union(FreeCond::IBID_WITH_LOCATOR),
            FreeCond::SUBSEQUENT_FALSE.union(FreeCond::FIRST_FALSE),
            FreeCond::FIRST.union(FreeCond::IBID),
            FreeCond::FIRST.union(FreeCond::FAR_NOTE),
            FreeCond::FIRST.union(FreeCond::NEAR_NOTE),
            FreeCond::FIRST.union(FreeCond::IBID_WITH_LOCATOR),
            FreeCond::FIRST.union(FreeCond::SUBSEQUENT),
            FreeCond::IBID_WITH_LOCATOR.union(FreeCond::LOCATOR_FALSE),
            // near-note and far-note are complements for any subsequent cite (citeproc-js
            // attributes.js: far-note = subsequent && !near-note).
            FreeCond::NEAR_NOTE.union(FreeCond::FAR_NOTE),
            FreeCond::FIRST_FALSE
                .union(FreeCond::IBID_FALSE)
                .union(FreeCond::SUBSEQUENT_FALSE)
                .union(FreeCond::FAR_NOTE_FALSE)
                .union(FreeCond::NEAR_NOTE_FALSE)
                .union(FreeCond::IBID_WITH_LOCATOR_FALSE),
        ];
        if self.intersects(self.invert()) {
            return true;
        }
        if self.intersects(LT_MASK_TRUE) && self.contains(FreeCond::LOCATOR_FALSE) {
            return true;
        }
        if (self & LT_MASK_TRUE).bits().count_ones() > 1 {
            return true;
        }
        for &x in INCOMPAT.iter() {
            if self.contains(x) {
                return true;
            }
        }
        false
    }

    fn imply(mut self) -> Self {
        loop {
            let prev = self;
            if self & FreeCond::IBID_WITH_LOCATOR != FreeCond::empty() {
                // CSL 1.0.2: ibid-with-locator implies ibid, and it requires a locator.
                self |= FreeCond::IBID | FreeCond::LOCATOR;
            }
            if self & FreeCond::NEAR_NOTE != FreeCond::empty() {
                self |= FreeCond::SUBSEQUENT;
            }
            if self & FreeCond::FAR_NOTE != FreeCond::empty() {
                self |= FreeCond::SUBSEQUENT;
            }
            if self & FreeCond::IBID != FreeCond::empty() {
                self |= FreeCond::SUBSEQUENT;
            }
            if self & FreeCond::FIRST != FreeCond::empty() {
                self = self
                    | FreeCond::IBID_FALSE
                    | FreeCond::IBID_WITH_LOCATOR_FALSE
                    | FreeCond::SUBSEQUENT_FALSE
                    | FreeCond::NEAR_NOTE_FALSE
                    | FreeCond::FAR_NOTE_FALSE;
            }
            if self & FreeCond::FIRST != FreeCond::empty() {
                self |= FreeCond::SUBSEQUENT_FALSE;
            }
            if self.intersects(LT_MASK_TRUE) {
                self |= FreeCond::LOCATOR;
            }
            // ugh what a pain
            if self == prev {
                break;
            }
        }
        self
    }
}

fn cond_to_frees(c: &Cond) -> Option<(FreeCond, FreeCond)> {
    let x = match c {
        Cond::Disambiguate(_b) => (FreeCond::DISAMBIGUATE, FreeCond::DISAMBIGUATE_FALSE),
        Cond::Position(p) => match p {
            Position::Ibid => (FreeCond::IBID, FreeCond::IBID_FALSE),
            Position::IbidNear => (
                FreeCond::IBID | FreeCond::NEAR_NOTE,
                FreeCond::IBID_FALSE | FreeCond::NEAR_NOTE_FALSE,
            ),
            Position::IbidWithLocatorNear => (
                FreeCond::IBID_WITH_LOCATOR | FreeCond::NEAR_NOTE,
                FreeCond::IBID_WITH_LOCATOR_FALSE | FreeCond::NEAR_NOTE_FALSE,
            ),
            Position::IbidWithLocator => (
                FreeCond::IBID_WITH_LOCATOR,
                FreeCond::IBID_WITH_LOCATOR_FALSE,
            ),
            Position::First => (FreeCond::FIRST, FreeCond::FIRST_FALSE),
            Position::Subsequent => (FreeCond::SUBSEQUENT, FreeCond::SUBSEQUENT_FALSE),
            Position::NearNote => (FreeCond::NEAR_NOTE, FreeCond::NEAR_NOTE_FALSE),
            Position::FarNote => (FreeCond::FAR_NOTE, FreeCond::FAR_NOTE_FALSE),
            Position::ContainerSubsequent => return None,
        },
        Cond::IsNumeric(AnyVariable::Number(nv)) | Cond::Variable(AnyVariable::Number(nv)) => {
            match nv {
                NumberVariable::Locator => (FreeCond::LOCATOR, FreeCond::LOCATOR_FALSE),
                _ => return None,
            }
        }
        Cond::IsNumeric(AnyVariable::Ordinary(ov)) | Cond::Variable(AnyVariable::Ordinary(ov)) => {
            match ov {
                // Variable::LocatorExtra =>
                // Variable::Hereinafter =>
                // Variable::CitationLabel => // CitationLabel
                Variable::YearSuffix => (FreeCond::YEAR_SUFFIX, FreeCond::YEAR_SUFFIX_FALSE),
                _ => return None,
            }
        }
        Cond::Locator(lt) => match lt {
            LocatorType::Book => (FreeCond::LT_BOOK, FreeCond::LT_BOOK_FALSE),
            LocatorType::Chapter => (FreeCond::LT_CHAPTER, FreeCond::LT_CHAPTER_FALSE),
            LocatorType::Column => (FreeCond::LT_COLUMN, FreeCond::LT_COLUMN_FALSE),
            LocatorType::Figure => (FreeCond::LT_FIGURE, FreeCond::LT_FIGURE_FALSE),
            LocatorType::Folio => (FreeCond::LT_FOLIO, FreeCond::LT_FOLIO_FALSE),
            LocatorType::Issue => (FreeCond::LT_ISSUE, FreeCond::LT_ISSUE_FALSE),
            LocatorType::Line => (FreeCond::LT_LINE, FreeCond::LT_LINE_FALSE),
            LocatorType::Note => (FreeCond::LT_NOTE, FreeCond::LT_NOTE_FALSE),
            LocatorType::Opus => (FreeCond::LT_OPUS, FreeCond::LT_OPUS_FALSE),
            LocatorType::Page => (FreeCond::LT_PAGE, FreeCond::LT_PAGE_FALSE),
            LocatorType::Paragraph => (FreeCond::LT_PARAGRAPH, FreeCond::LT_PARAGRAPH_FALSE),
            LocatorType::Part => (FreeCond::LT_PART, FreeCond::LT_PART_FALSE),
            LocatorType::Section => (FreeCond::LT_SECTION, FreeCond::LT_SECTION_FALSE),
            LocatorType::SubVerbo => (FreeCond::LT_SUBVERBO, FreeCond::LT_SUBVERBO_FALSE),
            LocatorType::Verse => (FreeCond::LT_VERSE, FreeCond::LT_VERSE_FALSE),
            LocatorType::Volume => (FreeCond::LT_VOLUME, FreeCond::LT_VOLUME_FALSE),
            // CSL-M / extended locator types: treat conservatively as unmodeled free conditions.
            _ => return None,
        },
        _ => return None,
    };
    Some(x)
}

/// This is how we assemble the set of sets of conditions with which to do a linear style run on a
/// Reference.
///
///
/// Being made of bitfields, it is probably faster than constructing a whole knowledge database
/// again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreeCondSets(pub FnvHashSet<FreeCond>);

impl Default for FreeCondSets {
    fn default() -> Self {
        FreeCondSets::mult_identity()
    }
}

impl FreeCondSets {
    /// Like the number 1, but for multiplying FreeCondSets using cross_products.
    ///
    /// The cross product of any set X and mult_identity() is X.
    pub fn mult_identity() -> FreeCondSets {
        let mut f = FreeCondSets(FnvHashSet::default());
        // the multiplicative identity
        f.0.insert(FreeCond::empty());
        f
    }
}

impl FreeCondSets {
    fn at_least_1_ref(&mut self) {
        if self.0.is_empty() {
            self.0.insert(FreeCond::empty());
        }
    }
    fn at_least_1(mut self) -> Self {
        self.at_least_1_ref();
        self
    }
    pub fn empty() -> Self {
        FreeCondSets(FnvHashSet::default())
    }
    pub fn keep_compatible(&mut self) {
        self.0.retain(|&x| !x.is_incompatible());
    }
    /// Deterministically compacts `self` when its size exceeds `max_runs`:
    /// first deduplicates bitmasks that map to the exact same `RefContext` semantics,
    /// then truncates deterministically by bit order to `max_runs`.
    pub fn cap_runs(&mut self, max_runs: usize) {
        if self.0.len() <= max_runs {
            return;
        }
        let mut sorted: Vec<FreeCond> = self.0.iter().copied().collect();
        sorted.sort_unstable_by_key(|fc| fc.bits());
        let mut seen_keys = fnv_set_with_cap(max_runs);
        let mut compacted = fnv_set_with_cap(max_runs);
        for fc in sorted {
            if seen_keys.insert(fc.to_semantic_key()) {
                compacted.insert(fc);
                if compacted.len() >= max_runs {
                    break;
                }
            }
        }
        self.0 = compacted;
        self.at_least_1_ref();
    }

    pub fn cross_product(&mut self, other: Self) {
        self.cap_runs(MAX_BRANCH_RUNS);
        let mut other = other;
        other.cap_runs(MAX_BRANCH_RUNS);
        let cap = (self.0.len().saturating_mul(other.0.len())).min(MAX_BRANCH_RUNS * 2);
        let mut neu = fnv_set_with_cap(cap);
        'outer: for &oth in other.0.iter() {
            for &set in self.0.iter() {
                let x = (set | oth).imply();
                if !x.is_incompatible() {
                    neu.insert(x);
                    if neu.len() >= MAX_BRANCH_RUNS * 4 {
                        break 'outer;
                    }
                }
            }
        }
        self.0 = neu;
        self.cap_runs(MAX_BRANCH_RUNS);
        self.at_least_1_ref();
    }
    fn add_k_alone(neu: &mut FnvHashSet<FreeCond>, k: Cond, assumed_k_to_be: bool) {
        if let Some((a, neg_a)) = cond_to_frees(&k) {
            if assumed_k_to_be {
                neu.insert(neg_a);
            } else {
                neu.insert(a);
            }
        }
    }
    pub fn scalar_multiply(&self, a: FreeCond) -> Self {
        let mut neu = fnv_set_with_cap(self.0.len());
        for set in self.0.iter() {
            let x = (*set | a).imply();
            if !x.is_incompatible() {
                neu.insert(x);
            }
        }
        let mut res = FreeCondSets(neu).at_least_1();
        res.cap_runs(MAX_BRANCH_RUNS);
        res
    }
    pub fn scalar_multiply_cond(&mut self, k: Cond, assumed_k_to_be: bool) {
        if let Some((a, neg_a)) = cond_to_frees(&k) {
            let mut neu = fnv_set_with_cap(self.0.len());
            FreeCondSets::add_k_alone(&mut neu, k, assumed_k_to_be);
            for set in self.0.iter() {
                if assumed_k_to_be {
                    let x = (*set | a).imply();
                    if !x.is_incompatible() {
                        neu.insert(x);
                    }
                }
                if !assumed_k_to_be {
                    let y = (*set | neg_a).imply();
                    if !y.is_incompatible() {
                        neu.insert(y);
                    }
                }
            }
            self.0 = neu;
            self.cap_runs(MAX_BRANCH_RUNS);
            self.at_least_1_ref();
        }
    }
    pub fn all_that_assuming(&mut self, k: (Cond, bool)) {
        self.scalar_multiply_cond(k.0, k.1);
    }
    pub fn all_branches<'a>(
        cond_results: impl Iterator<Item = (&'a CondSet, Self)>,
        else_result: Option<Self>,
    ) -> Self {
        Self::all_branches_raw(
            cond_results.map(|(cs, inner)| (&cs.match_type, &cs.conds, inner)),
            else_result,
        )
    }

    pub(crate) fn all_branches_raw<'a>(
        cond_results: impl Iterator<Item = (&'a Match, &'a FnvHashSet<Cond>, Self)>,
        else_result: Option<Self>,
    ) -> Self {
        let mut all = FreeCondSets::empty();
        let mut accumulator = FreeCondSets::default();
        for (match_type, conds, inner) in cond_results {
            let (mut outer, negation) = condset_to_frees(match_type, conds, inner);
            // outer.0.extend(accumulator.0.clone().drain());
            for x in &accumulator.0 {
                outer = outer.scalar_multiply(*x);
            }
            all.0.extend(outer.0.drain());
            all.cap_runs(MAX_BRANCH_RUNS);
            for x in negation.0 {
                accumulator = accumulator.scalar_multiply(x);
            }
            accumulator.cap_runs(MAX_BRANCH_RUNS);
        }
        if let Some(mut outer) = else_result {
            for x in &accumulator.0 {
                outer = outer.scalar_multiply(*x);
            }
            all.0.extend(outer.0.drain());
        }
        all.0.extend(accumulator.0.drain());
        all.cap_runs(MAX_BRANCH_RUNS);
        all.at_least_1()
    }
    pub fn insert_validated(&mut self, a: FreeCond) {
        if !a.is_incompatible() {
            self.0.insert(a);
        }
    }
}

/// The second one is the negation
fn condset_to_frees(
    match_type: &Match,
    conds: &FnvHashSet<Cond>,
    inner: FreeCondSets,
) -> (FreeCondSets, FreeCondSets) {
    match match_type {
        Match::None => {
            // Any of these being true would kill the None matcher and cause no output from
            // this branch. Each must be false.
            // That means we multiply the inner result by ALL of them at once
            let all_false: FreeCond = conds
                .iter()
                .filter_map(cond_to_frees)
                .map(|(_a, neg_a)| neg_a)
                .collect();
            let none = inner.scalar_multiply(all_false);
            let mut any = FreeCondSets::empty();
            get_any_outside(conds, &mut any.0);
            (none, any)
        }
        Match::All => {
            // Similarly, collect all these frees in one and multiply by the lot
            let all: FreeCond = conds
                .iter()
                .filter_map(cond_to_frees)
                .map(|(a, _neg_a)| a)
                .collect();
            let _all_false: FreeCond = conds
                .iter()
                .filter_map(cond_to_frees)
                .map(|(_a, neg_a)| neg_a)
                .collect();
            let all = inner.scalar_multiply(all);
            let mut nand = FreeCondSets::empty();
            get_nand_outside(conds, &mut nand.0);
            (all, nand)
        }
        // Any is the default
        // XXX: Not sure of the correct impl here
        Match::Any => {
            let any = get_any_multiplied(conds, &inner);
            // for when none of these frees were true, but some other cond was true
            let all_false: FreeCond = conds
                .iter()
                .filter_map(cond_to_frees)
                .map(|(_a, neg_a)| neg_a)
                .collect();
            let any = FreeCondSets(any);
            let mut none = FreeCondSets::empty();
            none.insert_validated(all_false);
            (any, none.at_least_1())
        }
        Match::Nand => {
            let mut nand_outside = FreeCondSets::empty();
            get_nand_outside(conds, &mut nand_outside.0);
            let nand = if nand_outside.0.is_empty() {
                inner
            } else {
                let mut res = inner;
                res.cross_product(nand_outside);
                res
            };
            let all: FreeCond = conds
                .iter()
                .filter_map(cond_to_frees)
                .map(|(a, _neg_a)| a)
                .collect();
            let mut all_set = FreeCondSets::empty();
            all_set.insert_validated(all);
            (nand.at_least_1(), all_set.at_least_1())
        }
    }
}

/// Enumerates compatible truth assignments to `pairs` where at least one entry takes its first
/// bitmask (`primary`), pruning incompatible partial assignments immediately and stopping at `limit`.
fn collect_at_least_one_compatible(
    pairs: &[(FreeCond, FreeCond)],
    limit: usize,
    out: &mut FnvHashSet<FreeCond>,
) {
    fn dfs(
        pairs: &[(FreeCond, FreeCond)],
        idx: usize,
        picked_any: bool,
        acc: FreeCond,
        limit: usize,
        out: &mut FnvHashSet<FreeCond>,
    ) {
        if out.len() >= limit {
            return;
        }
        if idx == pairs.len() {
            if picked_any && !acc.is_incompatible() {
                out.insert(acc);
            }
            return;
        }
        let (primary, fallback) = pairs[idx];
        // Branch 1: pick primary
        let with_primary = (acc | primary).imply();
        if !with_primary.is_incompatible() {
            dfs(pairs, idx + 1, true, with_primary, limit, out);
        }
        // Branch 2: pick fallback (only if we still have a chance to pick at least one primary)
        if picked_any || idx + 1 < pairs.len() {
            let with_fallback = (acc | fallback).imply();
            if !with_fallback.is_incompatible() {
                dfs(pairs, idx + 1, picked_any, with_fallback, limit, out);
            }
        }
    }
    dfs(pairs, 0, false, FreeCond::empty(), limit, out);
}

fn get_any_outside(conds: &FnvHashSet<Cond>, outside: &mut FnvHashSet<FreeCond>) {
    let mut pairs: Vec<(FreeCond, FreeCond)> = conds.iter().filter_map(cond_to_frees).collect();
    pairs.sort_unstable_by_key(|(a, b)| (a.bits(), b.bits()));
    collect_at_least_one_compatible(&pairs, MAX_BRANCH_RUNS, outside);
}

fn get_any_multiplied(conds: &FnvHashSet<Cond>, inner: &FreeCondSets) -> FnvHashSet<FreeCond> {
    let mut pairs: Vec<(FreeCond, FreeCond)> = conds.iter().filter_map(cond_to_frees).collect();
    if pairs.is_empty() {
        return inner.0.clone();
    }
    pairs.sort_unstable_by_key(|(a, b)| (a.bits(), b.bits()));
    let mut cond_fcs = fnv_set_with_cap(pairs.len());
    collect_at_least_one_compatible(&pairs, MAX_BRANCH_RUNS, &mut cond_fcs);
    let mut any = fnv_set_with_cap(inner.0.len());
    for fc in cond_fcs {
        let mut mult = inner.scalar_multiply(fc);
        any.extend(mult.0.drain());
        if any.len() >= MAX_BRANCH_RUNS * 2 {
            break;
        }
    }
    let mut wrapped = FreeCondSets(any);
    wrapped.cap_runs(MAX_BRANCH_RUNS);
    wrapped.0
}

fn get_nand_outside(conds: &FnvHashSet<Cond>, outside: &mut FnvHashSet<FreeCond>) {
    let mut pairs: Vec<(FreeCond, FreeCond)> = conds
        .iter()
        .filter_map(cond_to_frees)
        .map(|(a, neg_a)| (neg_a, a))
        .collect();
    pairs.sort_unstable_by_key(|(a, b)| (a.bits(), b.bits()));
    collect_at_least_one_compatible(&pairs, MAX_BRANCH_RUNS, outside);
}

#[test]
fn free_scalar_multiply() {
    let mut sets = FreeCondSets::empty();
    sets.0.insert(FreeCond::IBID);
    sets.0.insert(FreeCond::LOCATOR);
    sets.0.insert(FreeCond::SUBSEQUENT);
    sets.all_that_assuming((Cond::Position(Position::First), true));
    dbg!(&sets);
    let mut check = FreeCondSets::empty();
    // 'branch not taken'
    check.0.insert(FreeCond::FIRST_FALSE);
    // branch taken, most combos with First are incompatible
    check.0.insert(FreeCond::LOCATOR | FreeCond::FIRST);
    // results are closed under `imply()`, so compare against the closure of the expected sets
    let check = FreeCondSets(check.0.into_iter().map(FreeCond::imply).collect());
    assert_eq!(sets, check);
}

#[test]
fn free_scalar_multiply_false() {
    let mut sets = FreeCondSets::empty();
    sets.0.insert(FreeCond::IBID);
    sets.0.insert(FreeCond::LOCATOR);
    sets.0.insert(FreeCond::SUBSEQUENT);
    sets.all_that_assuming((Cond::Position(Position::First), false));
    dbg!(&sets);
    let mut check = FreeCondSets::empty();
    // 'branch not taken'
    check.0.insert(FreeCond::FIRST);
    // branch taken, many combos with FIRST_FALSE are compatible. These are produced via
    // `imply()`, so compare against their closure ('branch not taken' above is not closed).
    for fc in [
        FreeCond::IBID | FreeCond::FIRST_FALSE,
        FreeCond::LOCATOR | FreeCond::FIRST_FALSE,
        FreeCond::SUBSEQUENT | FreeCond::FIRST_FALSE,
    ] {
        check.0.insert(fc.imply());
    }
    assert_eq!(sets, check);
}

#[test]
fn free_cross_product() {
    let mut sets = FreeCondSets::empty();
    sets.0.insert(FreeCond::IBID);
    sets.0.insert(FreeCond::FIRST);
    let mut othe = FreeCondSets::empty();
    othe.0.insert(FreeCond::LOCATOR);
    othe.0.insert(FreeCond::SUBSEQUENT);
    sets.cross_product(othe);
    dbg!(&sets);
    assert_eq!(sets.0.len(), 3);
}

#[test]
fn free_all_branches_match_all() {
    use csl::Position;
    let ibid = Cond::Position(Position::Ibid);
    let mut if_inner = FreeCondSets::empty();
    if_inner.scalar_multiply_cond(ibid, true);
    let mut if_branch_conds = FnvHashSet::default();
    if_branch_conds.insert(Cond::Position(Position::First));
    let cs = vec![(&Match::All, &if_branch_conds, if_inner)];
    let all = FreeCondSets::all_branches_raw(cs.into_iter(), None);
    let mut result = FnvHashSet::default();
    // the one where the branch is taken excludes IBID (true) because it is incompatible with FIRST
    result.insert(FreeCond::IBID_FALSE | FreeCond::FIRST);
    // and the one where the branch is not taken has a FIRST_FALSE
    result.insert(FreeCond::FIRST_FALSE);
    // results are closed under `imply()`, so compare against the closure of the expected sets
    let result: FnvHashSet<FreeCond> = result.into_iter().map(FreeCond::imply).collect();
    assert_eq!(all.0, result);
}

#[test]
fn free_all_branches_match_none() {
    use csl::Position;
    let ibid = Cond::Position(Position::Ibid);
    let mut if_inner = FreeCondSets::empty();
    if_inner.scalar_multiply_cond(ibid, true);
    let mut if_branch_conds = FnvHashSet::default();
    if_branch_conds.insert(Cond::Variable(AnyVariable::Number(NumberVariable::Locator)));
    let cs = vec![(&Match::None, &if_branch_conds, if_inner)];
    let all = FreeCondSets::all_branches_raw(cs.into_iter(), None);
    let mut result = FnvHashSet::default();
    // the one where the branch is taken excludes IBID (true) because it is incompatible with FIRST
    result.insert(FreeCond::LOCATOR_FALSE | FreeCond::IBID_FALSE);
    // and the one where the branch is not taken has a FIRST_FALSE
    result.insert(FreeCond::LOCATOR);
    assert_eq!(all.0, result);
}

#[test]
fn free_all_branches_match_any() {
    // inner = {IBID, IBID_FALSE};
    // conds = any (LOCATOR)
    use csl::Position;
    let ibid = Cond::Position(Position::Ibid);
    let mut if_inner = FreeCondSets::empty();
    if_inner.scalar_multiply_cond(ibid, true);

    let mut if_branch_conds = FnvHashSet::default();
    if_branch_conds.insert(Cond::Variable(AnyVariable::Number(NumberVariable::Locator)));
    if_branch_conds.insert(Cond::Locator(LocatorType::Page));

    let cs = vec![(&Match::Any, &if_branch_conds, if_inner)];
    let all = FreeCondSets::all_branches_raw(cs.into_iter(), None);
    let mut result = FnvHashSet::default();
    // the one where the branch is taken excludes IBID (true) because it is incompatible with FIRST
    result.insert(FreeCond::LOCATOR | FreeCond::LT_PAGE | FreeCond::IBID_FALSE);
    result.insert(FreeCond::LOCATOR | FreeCond::LT_PAGE_FALSE | FreeCond::IBID_FALSE);
    // LOCATOR_FALSE | LT_PAGE_TRUE is not possible, so also excluded
    // and the one where the branch is not taken:
    result.insert(FreeCond::LOCATOR_FALSE | FreeCond::LT_PAGE_FALSE);
    assert_eq!(all.0, result);
}

#[cfg(test)]
mod lt_mask_regression_tests {
    use super::*;

    #[test]
    fn disambiguate_is_not_a_locator_type_bit() {
        for m in [LT_MASK, LT_MASK_TRUE, LT_MASK_FALSE] {
            assert!(!m.intersects(FreeCond::DISAMBIGUATE | FreeCond::DISAMBIGUATE_FALSE));
            assert!(!m.intersects(FreeCond::LOCATOR | FreeCond::LOCATOR_FALSE));
        }
        assert_eq!(LT_MASK_TRUE | LT_MASK_FALSE, LT_MASK);
        assert_eq!(LT_MASK.bits().count_ones(), 32);
    }

    #[test]
    fn disambiguate_not_incompatible_with_locator_bits() {
        assert!(!(FreeCond::DISAMBIGUATE | FreeCond::LOCATOR_FALSE).is_incompatible());
        assert!(!(FreeCond::DISAMBIGUATE | FreeCond::LT_PAGE).is_incompatible());
        assert!(!FreeCond::DISAMBIGUATE.is_incompatible());
        assert!(!FreeCond::DISAMBIGUATE_FALSE.is_incompatible());
        // genuine incompatibilities remain
        assert!((FreeCond::LT_PAGE | FreeCond::LOCATOR_FALSE).is_incompatible());
        assert!((FreeCond::LT_PAGE | FreeCond::LT_BOOK).is_incompatible());
    }

    #[test]
    fn to_loc_type_all_types_excluded_is_none() {
        assert_eq!(LT_MASK_FALSE.to_loc_type(), None);
        assert_eq!((LT_MASK_FALSE | FreeCond::LOCATOR).to_loc_type(), None);
    }

    /// A run that excludes some locator types must get an allowed type, never an excluded one.
    #[test]
    fn to_loc_type_never_returns_an_excluded_type() {
        assert_eq!(
            (FreeCond::LOCATOR | FreeCond::LT_BOOK_FALSE).to_loc_type(),
            Some(LocatorType::Page)
        );
        assert_eq!(
            (FreeCond::LOCATOR | FreeCond::LT_PAGE_FALSE).to_loc_type(),
            Some(LocatorType::Book)
        );
        assert_eq!(
            (FreeCond::LOCATOR | FreeCond::LT_PAGE_FALSE | FreeCond::LT_BOOK_FALSE).to_loc_type(),
            Some(LocatorType::Chapter)
        );
        let all_but_verse = LT_MASK_FALSE - FreeCond::LT_VERSE_FALSE;
        assert_eq!((FreeCond::LOCATOR | all_but_verse).to_loc_type(), Some(LocatorType::Verse));
        assert_eq!((FreeCond::LOCATOR | LT_MASK_FALSE).to_loc_type(), None);
    }

    #[test]
    fn to_loc_type_of_disambiguate_alone_is_none() {
        assert_eq!(FreeCond::DISAMBIGUATE.to_loc_type(), None);
        assert_eq!(FreeCond::DISAMBIGUATE_FALSE.to_loc_type(), None);
        assert_eq!(
            (FreeCond::DISAMBIGUATE | FreeCond::LT_PAGE).to_loc_type(),
            Some(LocatorType::Page)
        );
    }
}

#[cfg(test)]
mod imply_tests {
    use super::*;

    #[test]
    fn imply_ibid_with_locator_closes_to_ibid_and_subsequent() {
        let x = FreeCond::IBID_WITH_LOCATOR.imply();
        assert!(x.contains(FreeCond::IBID | FreeCond::SUBSEQUENT));
    }

    #[test]
    fn imply_note_positions_imply_subsequent() {
        assert!(FreeCond::NEAR_NOTE.imply().contains(FreeCond::SUBSEQUENT));
        assert!(FreeCond::FAR_NOTE.imply().contains(FreeCond::SUBSEQUENT));
        assert!(FreeCond::IBID.imply().contains(FreeCond::SUBSEQUENT));
    }

    #[test]
    fn imply_first_implies_negations() {
        let x = FreeCond::FIRST.imply();
        let falses = FreeCond::IBID_FALSE
            | FreeCond::IBID_WITH_LOCATOR_FALSE
            | FreeCond::SUBSEQUENT_FALSE
            | FreeCond::NEAR_NOTE_FALSE
            | FreeCond::FAR_NOTE_FALSE;
        assert!(x.contains(FreeCond::FIRST | falses));
        assert!(!x.is_incompatible());
    }

    #[test]
    fn imply_locator_type_implies_locator() {
        assert!(FreeCond::LT_PAGE.imply().contains(FreeCond::LOCATOR | FreeCond::LT_PAGE));
        assert!(!FreeCond::LT_PAGE.imply().is_incompatible());
        // not for negated types or DISAMBIGUATE
        assert!(!FreeCond::LT_PAGE_FALSE.imply().contains(FreeCond::LOCATOR));
        assert!(!FreeCond::DISAMBIGUATE.imply().contains(FreeCond::LOCATOR));
    }

    #[test]
    fn imply_chains_to_fixpoint_and_is_idempotent() {
        // IBID_WITH_LOCATOR -> IBID -> SUBSEQUENT requires more than one pass
        // (depending on rule order); all bits must be present afterwards.
        let x = (FreeCond::IBID_WITH_LOCATOR | FreeCond::LT_BOOK).imply();
        assert!(x.contains(
            FreeCond::IBID_WITH_LOCATOR | FreeCond::IBID | FreeCond::SUBSEQUENT | FreeCond::LOCATOR
        ));
        for bits in [
            FreeCond::empty(),
            FreeCond::FIRST,
            FreeCond::IBID_WITH_LOCATOR,
            FreeCond::FAR_NOTE | FreeCond::LT_VOLUME,
            FreeCond::NEAR_NOTE | FreeCond::LT_PAGE_FALSE | FreeCond::DISAMBIGUATE,
            FreeCond::from_bits_truncate(FreeCond::ALL_BITS),
        ] {
            let once = bits.imply();
            assert_eq!(once.imply(), once);
            assert!(once.contains(bits));
        }
    }
}

/// Regression tests for position combinations checked against the CSL 1.0.2 `position` rules and
/// citeproc-js (see scripts/formal_csl_positions.py).
#[cfg(test)]
mod position_spec_tests {
    use super::*;
    use csl::Position;

    #[test]
    fn ibid_can_also_be_near_note() {
        assert!(!(FreeCond::IBID | FreeCond::NEAR_NOTE).is_incompatible());
        assert!(!(FreeCond::IBID_WITH_LOCATOR | FreeCond::NEAR_NOTE).imply().is_incompatible());
        assert_eq!(
            Position::from(FreeCond::IBID | FreeCond::NEAR_NOTE),
            Position::IbidNear
        );
        assert_eq!(
            Position::from(FreeCond::IBID_WITH_LOCATOR | FreeCond::NEAR_NOTE),
            Position::IbidWithLocatorNear
        );
        assert_eq!(
            (FreeCond::IBID | FreeCond::NEAR_NOTE).to_semantic_key().1,
            Position::IbidNear
        );
    }

    #[test]
    fn ibid_with_same_locator_is_feasible() {
        // "Ibid., p. 5" after "p. 5": ibid, has a locator, not ibid-with-locator.
        let fc = FreeCond::IBID | FreeCond::IBID_WITH_LOCATOR_FALSE | FreeCond::LOCATOR;
        assert!(!fc.is_incompatible());
        assert!(!(FreeCond::IBID | FreeCond::IBID_WITH_LOCATOR_FALSE | FreeCond::LT_PAGE)
            .imply()
            .is_incompatible());
    }

    #[test]
    fn near_and_far_note_are_exclusive() {
        assert!((FreeCond::NEAR_NOTE | FreeCond::FAR_NOTE).is_incompatible());
    }

    #[test]
    fn ibid_with_locator_implies_locator() {
        let x = FreeCond::IBID_WITH_LOCATOR.imply();
        assert!(x.contains(FreeCond::LOCATOR | FreeCond::IBID | FreeCond::SUBSEQUENT));
    }
}
