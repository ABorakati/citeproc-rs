// Kani proofs for the cite-position lattice (CSL 1.0.2 "Choose" -> position, spec ~L1500-1545)
// on the REAL production functions:
//   * `FreeCond::imply`, `is_incompatible`, `invert`, `to_loc_type`, `to_semantic_key`,
//     the `LT_MASK*` / `FC_MASK*` constants          (crates/proc/src/disamb/free.rs)
//   * `From<FreeCond> for Position`                  (crates/proc/src/disamb/ref_context.rs)
//   * `csl::Position::matches`, i.e. how `<if position="X">` is tested against a cite's Position
//
// Registered from free.rs with `#[cfg(kani)] #[path = "../kani_position.rs"] mod kani_position;`
// so private items (`imply`, the mask constants) are reachable.
//
// Every independent reference below is written from the spec (and citeproc-js attributes.js),
// not copied from production.
//
// Divergences from the CSL 1.0.2 text, encoded as citeproc-js behaviour:
//   * spec: position values are first / ibid / ibid-with-locator / subsequent. citeproc-js
//     (attributes.js, `position` test) adds near-note and far-note (far-note = subsequent &&
//     !near-note) and an ibid in the same/previous note also tests as near-note. The `IbidNear`
//     and `IbidWithLocatorNear` values count as BOTH ibid and near-note.
//   * a plain `Position::Subsequent` (neither near nor far) exists only for ghost cites; it is
//     kept as a feasible state of the lattice because `cite_position()` returns it for ghosts
//     and `From<FreeCond>` produces it for `FIRST_FALSE` alone.

use super::*;
use csl::{LocatorType, Position};

// ---------------------------------------------------------------------------------------------
// Independent bit layout (re-derived from the documented numbering, not from FreeCond constants)
// ---------------------------------------------------------------------------------------------

const fn b(i: u32) -> u64 {
    1u64 << i
}
const R_FIRST: u64 = b(2);
const R_IBID: u64 = b(4);
const R_NEAR: u64 = b(6);
const R_FAR: u64 = b(8);
const R_IWL: u64 = b(10);
const R_SUB: u64 = b(12);
const R_LOC: u64 = b(14);
/// A "true" flag is at an even bit, its negation at the next odd bit.
const fn neg(f: u64) -> u64 {
    f << 1
}
const R_POS_BITS: u64 = R_FIRST | R_IBID | R_NEAR | R_FAR | R_IWL | R_SUB;
const R_LT_FIRST_BIT: u32 = 16;
const R_LT_N: u32 = 16;
const fn r_lt(k: u32) -> u64 {
    b(R_LT_FIRST_BIT + 2 * k)
}
/// All 16 positive LT bits
const R_LT_TRUE: u64 = 0x0000_5555_5555_0000;
const R_LT_FALSE: u64 = R_LT_TRUE << 1;
/// Bits that take part in the position/locator lattice (no year-suffix, no disambiguate).
const R_LATTICE: u64 = R_POS_BITS | neg(R_POS_BITS) | R_LOC | neg(R_LOC) | R_LT_TRUE | R_LT_FALSE;

/// `LocatorType` for the k-th locator-type flag, in declaration order of the FreeCond constants.
const LT_ORDER: [LocatorType; 16] = [
    LocatorType::Book,
    LocatorType::Chapter,
    LocatorType::Column,
    LocatorType::Figure,
    LocatorType::Folio,
    LocatorType::Issue,
    LocatorType::Line,
    LocatorType::Note,
    LocatorType::Opus,
    LocatorType::Page,
    LocatorType::Paragraph,
    LocatorType::Part,
    LocatorType::Section,
    LocatorType::SubVerbo,
    LocatorType::Verse,
    LocatorType::Volume,
];

fn lt_index(t: LocatorType) -> Option<u32> {
    LT_ORDER.iter().position(|&x| x == t).map(|i| i as u32)
}

fn fc(bits: u64) -> FreeCond {
    FreeCond::from_bits_truncate(bits)
}
fn any_fc() -> FreeCond {
    fc(kani::any())
}
fn any_lattice_fc() -> FreeCond {
    let x: u64 = kani::any();
    fc(x & R_LATTICE)
}

// ---------------------------------------------------------------------------------------------
// Part 2 reference: which atoms hold for each Position (spec + citeproc-js attributes.js)
// ---------------------------------------------------------------------------------------------

/// The atoms (first/subsequent/ibid/ibid-with-locator/near-note/far-note) true of a Position.
const fn atoms(p: Position) -> u64 {
    match p {
        Position::First => R_FIRST,
        // spec: ibid => subsequent
        Position::Ibid => R_SUB | R_IBID,
        // spec: ibid-with-locator => ibid => subsequent
        Position::IbidWithLocator => R_SUB | R_IBID | R_IWL,
        Position::Subsequent => R_SUB,
        // citeproc-js: near-note / far-note are kinds of subsequent
        Position::NearNote => R_SUB | R_NEAR,
        Position::FarNote => R_SUB | R_FAR,
        // citeproc-js: ibid in same/previous note counts as ibid AND near-note
        Position::IbidNear => R_SUB | R_IBID | R_NEAR,
        Position::IbidWithLocatorNear => R_SUB | R_IBID | R_IWL | R_NEAR,
        // CSL-M: container-subsequent is a kind of subsequent (no other atom)
        Position::ContainerSubsequent => R_SUB,
    }
}

const ALL_POSITIONS: [Position; 9] = [
    Position::First,
    Position::Ibid,
    Position::IbidWithLocator,
    Position::Subsequent,
    Position::NearNote,
    Position::FarNote,
    Position::IbidNear,
    Position::IbidWithLocatorNear,
    Position::ContainerSubsequent,
];
/// The six conditions a style can write as `<if position="...">` (plus their atom bit).
const TESTS: [(Position, u64); 6] = [
    (Position::First, R_FIRST),
    (Position::Subsequent, R_SUB),
    (Position::Ibid, R_IBID),
    (Position::IbidWithLocator, R_IWL),
    (Position::NearNote, R_NEAR),
    (Position::FarNote, R_FAR),
];

fn any_position() -> Position {
    let i: usize = kani::any();
    kani::assume(i < ALL_POSITIONS.len());
    ALL_POSITIONS[i]
}

/// Part 2: `<if position=T>` holds on P exactly when the atom table says so, for every one of
/// the 9 Position values and the 6 testable T. Also the closed-form spec implications.
#[kani::proof]
#[kani::unwind(10)]
fn position_test_truth_table() {
    let p = any_position();
    let t: usize = kani::any();
    kani::assume(t < TESTS.len());
    let (tp, tbit) = TESTS[t];
    assert_eq!(p.matches(tp), atoms(p) & tbit != 0);

    // spec implications read off the real matcher
    if p.matches(Position::IbidWithLocator) {
        assert!(p.matches(Position::Ibid));
    }
    if p.matches(Position::Ibid) || p.matches(Position::NearNote) || p.matches(Position::FarNote) {
        assert!(p.matches(Position::Subsequent));
    }
    // first and subsequent are exclusive and exhaustive over the value space
    assert!(p.matches(Position::First) != p.matches(Position::Subsequent));
    // far-note = subsequent && !near-note, except for the plain/ghost/container values
    // (citeproc-js attributes.js)
    if p.matches(Position::FarNote) {
        assert!(!p.matches(Position::NearNote));
    }
}

/// Positions the engine can *assign* to a real cite (everything but Subsequent-only and
/// ContainerSubsequent): far-note is exactly "subsequent && !near-note".
#[kani::proof]
#[kani::unwind(10)]
fn position_far_is_subsequent_and_not_near_for_real_cites() {
    let p = any_position();
    kani::assume(p != Position::Subsequent && p != Position::ContainerSubsequent);
    assert_eq!(
        p.matches(Position::FarNote),
        p.matches(Position::Subsequent)
            && !p.matches(Position::NearNote)
            && !p.matches(Position::Ibid)
    );
    // ibid-near/ibid-wl-near are the only values that are both ibid and near
    assert_eq!(
        p.matches(Position::Ibid) && p.matches(Position::NearNote),
        p == Position::IbidNear || p == Position::IbidWithLocatorNear
    );
}

// ---------------------------------------------------------------------------------------------
// Part 1: FreeCond lattice
// ---------------------------------------------------------------------------------------------

/// Reference closure rules (spec implications + the project's `first` exclusions).
fn closed(y: u64) -> bool {
    let has = |m: u64| y & m == m;
    let any_ = |m: u64| y & m != 0;
    (!any_(R_IWL) || has(R_IBID | R_LOC))        // ibid-with-locator => ibid, locator
        && (!any_(R_IBID) || has(R_SUB))         // ibid => subsequent
        && (!any_(R_NEAR) || has(R_SUB))         // near-note => subsequent
        && (!any_(R_FAR) || has(R_SUB))          // far-note => subsequent
        && (!any_(R_FIRST)
            || has(neg(R_IBID) | neg(R_IWL) | neg(R_SUB) | neg(R_NEAR) | neg(R_FAR))) // first excludes the rest
        && (!any_(R_LT_TRUE) || has(R_LOC)) // a locator type implies a locator
}

/// imply() is extensive, idempotent, and its result is closed under every spec implication.
#[kani::proof]
#[kani::unwind(12)]
fn imply_extensive_idempotent_closed() {
    let x = any_fc();
    let r = x.imply();
    assert!(r.contains(x)); // x subset of imply(x)
    assert_eq!(r.imply(), r); // idempotent
    assert!(closed(r.bits()));
    // the five spec implications spelled out on the real flag constants
    if r.contains(FreeCond::IBID_WITH_LOCATOR) {
        assert!(r.contains(FreeCond::IBID));
        assert!(r.contains(FreeCond::LOCATOR));
    }
    if r.contains(FreeCond::IBID) {
        assert!(r.contains(FreeCond::SUBSEQUENT));
    }
    if r.contains(FreeCond::NEAR_NOTE) {
        assert!(r.contains(FreeCond::SUBSEQUENT));
    }
    if r.contains(FreeCond::FAR_NOTE) {
        assert!(r.contains(FreeCond::SUBSEQUENT));
    }
}

/// imply() is monotone.
#[kani::proof]
#[kani::unwind(12)]
fn imply_monotone() {
    let x = any_fc();
    let y = any_fc();
    kani::assume(y.contains(x));
    assert!(y.imply().contains(x.imply()));
}

/// imply(x) is the LEAST closed superset of x: nothing is implied that the rules don't force.
#[kani::proof]
#[kani::unwind(12)]
fn imply_is_least_closed_superset() {
    let x = any_fc();
    let y = any_fc();
    kani::assume(y.contains(x));
    kani::assume(closed(y.bits()));
    assert!(y.contains(x.imply()));
}

/// The semantic truth set of a cite state (position value, locator state), in FreeCond bits.
/// loc: 0..16 => locator of that type, 16 => locator of an unmodelled type, 17 => no locator.
fn state_truth(p: Position, loc: u32) -> u64 {
    let a = atoms(p);
    let mut t = 0u64;
    for f in [R_FIRST, R_IBID, R_NEAR, R_FAR, R_IWL, R_SUB] {
        t |= if a & f != 0 { f } else { neg(f) };
    }
    let has_loc = loc != 17;
    t |= if has_loc { R_LOC } else { neg(R_LOC) };
    let mut k = 0;
    while k < 16 {
        t |= if loc == k { r_lt(k) } else { neg(r_lt(k)) };
        k += 1;
    }
    t
}

/// A state is a real cite state when ibid-with-locator implies there IS a locator.
fn state_valid(p: Position, loc: u32) -> bool {
    !(atoms(p) & R_IWL != 0 && loc == 17)
}

/// "feasible": some real cite state satisfies every flag of x.
fn feasible(x: u64) -> bool {
    let mut i = 0;
    while i < 8 {
        let p = ALL_POSITIONS[i];
        let mut loc = 0;
        while loc < 18 {
            if state_valid(p, loc) && x & !state_truth(p, loc) == 0 {
                return true;
            }
            loc += 1;
        }
        i += 1;
    }
    false
}

/// Soundness: no spurious incompatibilities. Everything is_incompatible() rejects is infeasible
/// for every real cite state (positions first/ibid/ibid-wl/subsequent/near/far/ibid-near/
/// ibid-wl-near x locator in none/each of 16 modelled types/other).
#[kani::proof]
#[kani::unwind(20)]
fn incompat_sound_no_spurious() {
    let x = any_lattice_fc();
    if x.is_incompatible() {
        assert!(!feasible(x.bits()));
    }
}

/// Completeness: everything infeasible is rejected (INCOMPAT is exactly the infeasible set).
#[kani::proof]
#[kani::unwind(20)]
fn incompat_complete() {
    let x = any_lattice_fc();
    if !feasible(x.bits()) {
        assert!(x.is_incompatible());
    }
}

/// Witness: after `imply`, a compatible x is realised by the Position the engine will derive
/// from it (`From<FreeCond> for Position`), so every position flag in x holds on that Position
/// under the real `Position::matches`.
#[kani::proof]
#[kani::unwind(20)]
fn compatible_implies_position_witness() {
    let x = any_lattice_fc().imply();
    kani::assume(!x.is_incompatible());
    let p = Position::from(x);
    let t = atoms(p);
    for (tp, tbit) in TESTS {
        // true flags in x must hold; false flags in x must not hold
        if x.bits() & tbit != 0 {
            assert!(p.matches(tp));
            assert!(t & tbit != 0);
        }
        if x.bits() & neg(tbit) != 0 {
            assert!(!p.matches(tp));
        }
    }
}

/// `From<FreeCond> for Position` and `to_semantic_key().1` are the same decision.
#[kani::proof]
fn semantic_key_position_equals_from() {
    let x = any_fc();
    assert_eq!(x.to_semantic_key().1, Position::from(x));
    assert_eq!(x.to_semantic_key().0, x.to_loc_type());
    assert_eq!(x.to_semantic_key().2, x.contains(FreeCond::YEAR_SUFFIX));
    // never produces a position that cond_to_frees cannot express
    assert!(Position::from(x) != Position::ContainerSubsequent);
}

/// to_loc_type never returns an excluded locator type for any compatible (`!is_incompatible`)
/// x, and only ever returns one of the 16 modelled types. (Without the compatibility assumption
/// it does: x = LT_PAGE | LT_PAGE_FALSE yields Page; Kani found that, and `is_incompatible`
/// rejects such x via `self.intersects(self.invert())`, so the engine never calls it there.)
#[kani::proof]
#[kani::unwind(20)]
fn to_loc_type_never_excluded() {
    let x = any_fc();
    kani::assume(!x.is_incompatible());
    if let Some(t) = x.to_loc_type() {
        let k = lt_index(t);
        assert!(k.is_some());
        let k = k.unwrap();
        assert!(x.bits() & neg(r_lt(k)) == 0); // LT_t_FALSE not in x
    }
}

/// For compatible x the locator type is a full witness: Some(t) satisfies every locator flag of
/// x, None satisfies them with "no locator" -- except the one unmodelled corner where every
/// modelled type is excluded yet a locator is required (feasible only via an unmodelled
/// CSL 1.0.2 locator type such as `act`), where None is returned.
#[kani::proof]
#[kani::unwind(20)]
fn to_loc_type_is_witness_for_compatible() {
    let x = any_lattice_fc().imply();
    kani::assume(!x.is_incompatible());
    let bits = x.bits();
    let lt_true = bits & R_LT_TRUE;
    match x.to_loc_type() {
        Some(t) => {
            let k = lt_index(t).unwrap();
            assert!(bits & neg(R_LOC) == 0); // LOCATOR_FALSE absent
            assert!(bits & neg(r_lt(k)) == 0); // not excluded
            assert!(lt_true & !r_lt(k) == 0); // any positive LT must be exactly t
        }
        None => {
            if bits & R_LOC != 0 {
                // required a locator but none returned: only when all 16 types are excluded
                assert_eq!(bits & R_LT_FALSE, R_LT_FALSE);
            } else {
                assert_eq!(lt_true, 0);
            }
        }
    }
    // a positive locator type is always honoured
    if lt_true != 0 {
        let k = (lt_true.trailing_zeros() - R_LT_FIRST_BIT) / 2;
        assert_eq!(x.to_loc_type(), Some(LT_ORDER[k as usize]));
    }
}

/// Mask constants: LT masks cover exactly bits 16..=47, split by parity, and do not overlap the
/// position, locator, year-suffix or disambiguate flags. invert() is an involution that swaps
/// X and X_FALSE on every flag.
#[kani::proof]
fn lt_masks_disjoint_and_invert_involution() {
    assert_eq!(LT_MASK.bits(), 0x0000_FFFF_FFFF_0000);
    assert_eq!(LT_MASK_TRUE.bits(), R_LT_TRUE);
    assert_eq!(LT_MASK_FALSE.bits(), R_LT_FALSE);
    assert_eq!(LT_MASK_TRUE.bits() & LT_MASK_FALSE.bits(), 0);
    assert_eq!(LT_MASK_TRUE.bits() | LT_MASK_FALSE.bits(), LT_MASK.bits());
    let others = FreeCond::ALL_BITS & !LT_MASK.bits();
    assert_eq!(others & LT_MASK.bits(), 0);
    assert_eq!(
        others,
        R_POS_BITS | neg(R_POS_BITS) | R_LOC | neg(R_LOC) | b(0) | b(1) | b(48) | b(49)
    );
    // each LT flag really sits in the mask of its polarity and its type's slot
    let mut k = 0;
    while k < 16 {
        assert!(LT_MASK_TRUE.bits() & r_lt(k) != 0);
        assert!(LT_MASK_FALSE.bits() & neg(r_lt(k)) != 0);
        k += 1;
    }
    let x = any_fc();
    assert_eq!(x.invert().invert(), x);
    assert_eq!(
        x.invert().bits() & R_LATTICE & R_LT_TRUE,
        (x.bits() & R_LT_FALSE) >> 1
    );
    assert_eq!(
        x.invert().bits() & R_LATTICE & R_LT_FALSE,
        (x.bits() & R_LT_TRUE) << 1
    );
    assert_eq!(x.invert().bits() & !FreeCond::ALL_BITS, 0);
}
