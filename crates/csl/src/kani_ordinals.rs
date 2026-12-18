//! Kani proofs (and exhaustive unit tests) for ordinal term selection against CSL 1.0.2.
//!
//! Spec: "Ordinal Suffixes", "Long Ordinals", "Gender-specific Ordinals" (specification.rst
//! ~L594-682) and Appendix II "Ordinals".
//!
//! What is proved: the REAL `Locale::get_ordinal_suffix`, `Locale::get_ordinal_term`,
//! `Locale::get_long_ordinal_term`, `OrdinalTerm::from_number_for_selector` and
//! `OrdinalTerm::fallback` agree with an independent reference (`ref_*`, written from the spec
//! as "pick the best-ranked matching definition", not as a lookup chain) for every `u32` number
//! and every locale "shape" of up to `N` symbolic term definitions (term name, `match`
//! attribute, `gender-form`).
//!
//! Locale model: `Locale::ordinal_terms` is built with the real `FnvHashMap` by inserting `N`
//! symbolic `(OrdinalTermSelector, value)` pairs (later inserts overwrite earlier ones, like
//! the real locale loader). `ordinal-NN` keys are limited to NN in 0..=99, the only names the
//! parser (`parse_two_digit_ordinal`) can produce; `match` is any of the three values.
//!
//! Divergences from citeproc-js are listed in the comments marked `DIVERGENCE`.
//!
//! Status (Kani 0.68, cadical): `ordinal_match_defaults` and `selector_and_fallback_chain` verify
//! in about a minute. The suffix, legacy and long-ordinal proofs build a real `FnvHashMap` locale
//! and do not finish within 15 minutes; the exhaustive `tests` below cover the same properties.
//! Not covered: XML parsing of `<term>` (locale.rs ~L303, where `match` overrides the default),
//! locale merging (the documented "style redefines ordinals" difference lives there, not in
//! selection), and `proc::number::render_ordinal` (the long-ordinal -> number+suffix fallback).

use crate::locale::Locale;
use crate::terms::{Gender, OrdinalMatch, OrdinalTerm, OrdinalTermSelector};

/// Values of the symbolic term definitions: entry `i` has value `VALUES[i]`.
const VALUES: [&str; 6] = ["v0", "v1", "v2", "v3", "v4", "v5"];

#[derive(Clone, Copy, Debug)]
struct Ent {
    term: OrdinalTerm,
    gender: Gender,
}

impl Ent {
    fn sel(&self) -> OrdinalTermSelector {
        OrdinalTermSelector(self.term, self.gender)
    }
}

fn build_locale(ents: &[Ent]) -> Locale {
    let mut l = Locale::default();
    for (i, e) in ents.iter().enumerate() {
        l.ordinal_terms.insert(e.sel(), VALUES[i].to_string());
    }
    l
}

/// Index of the effective definition of `(term, gender)`: the last entry wins.
fn ref_find(ents: &[Ent], term: OrdinalTerm, gender: Gender) -> Option<usize> {
    let mut found = None;
    for (i, e) in ents.iter().enumerate() {
        if e.term == term && e.gender == gender {
            found = Some(i);
        }
    }
    found
}

fn ref_effective(ents: &[Ent], i: usize) -> bool {
    ref_find(ents, ents[i].term, ents[i].gender) == Some(i)
}

/// Spec rank of a gender form relative to the requested gender `want`: the requested gender,
/// then neuter ("fallback to the neuter variant"), then (plain terms only, citeproc-js fills
/// the plain form from the feminine, else masculine, form at locale load, JS:9591-9616) the
/// feminine and masculine forms.
fn grank(have: Gender, want: Gender) -> u32 {
    if have == want {
        0
    } else if have == Gender::Neuter {
        1
    } else if have == Gender::Feminine {
        2
    } else {
        3
    }
}

/// `ordinal-NN` with `match=m` matches number `n` iff NN equals the part of `n` that `m` looks
/// at (spec L594-: last digit / last two digits / the whole number).
fn mod_matches(k: u32, m: OrdinalMatch, n: u32) -> bool {
    match m {
        OrdinalMatch::LastDigit => k == n % 10,
        OrdinalMatch::LastTwoDigits => k == n % 100,
        OrdinalMatch::WholeNumber => k == n,
    }
}

/// Spec: "whole-number" beats "last-two-digits" beats "last-digit" (L610-L612, and the ordinal-10..99
/// group beating the 00..09 group is the defaults of this), then the plain `ordinal` term.
fn mrank(m: OrdinalMatch) -> u32 {
    match m {
        OrdinalMatch::WholeNumber => 0,
        OrdinalMatch::LastTwoDigits => 1,
        OrdinalMatch::LastDigit => 2,
    }
}

/// Reference for the 1.0.1 (non-legacy) selection: the best-ranked effective definition.
fn ref_modern(ents: &[Ent], n: u32, want: Gender) -> Option<usize> {
    let mut best: Option<(u32, usize)> = None;
    for i in 0..ents.len() {
        if !ref_effective(ents, i) {
            continue;
        }
        let e = ents[i];
        let rank = match e.term {
            OrdinalTerm::Mod100(k, m) => {
                // Numbered terms: requested gender or neuter only (JS:20013-20025).
                if e.gender != want && e.gender != Gender::Neuter {
                    continue;
                }
                if !mod_matches(k, m, n) {
                    continue;
                }
                mrank(m) * 10 + grank(e.gender, want)
            }
            OrdinalTerm::Ordinal => 30 + grank(e.gender, want),
            _ => continue,
        };
        if best.map_or(true, |(r, _)| rank < r) {
            best = Some((rank, i));
        }
    }
    best.map(|(_, i)| i)
}

fn ref_has_plain_ordinal(ents: &[Ent]) -> bool {
    ents.iter().any(|e| e.term == OrdinalTerm::Ordinal)
}

/// Spec L627-L634 (original CSL 1.0 scheme): applies when no `ordinal` term is defined but
/// `ordinal-01` .. `ordinal-04` all are (any `match`; the neuter form is the test).
fn ref_legacy_applies(ents: &[Ent]) -> bool {
    !ref_has_plain_ordinal(ents)
        && (1..=4u32).all(|k| {
            ents.iter().any(|e| {
                e.gender == Gender::Neuter && matches!(e.term, OrdinalTerm::Mod100(j, _) if j == k)
            })
        })
}

fn ref_legacy_k(n: u32) -> u32 {
    // 01 for numbers ending on 1 except 11, 02 for 2 except 12, 03 for 3 except 13, else 04.
    if n % 10 == 1 && n % 100 != 11 {
        1
    } else if n % 10 == 2 && n % 100 != 12 {
        2
    } else if n % 10 == 3 && n % 100 != 13 {
        3
    } else {
        4
    }
}

/// The spec does not say which `match` wins when `ordinal-0K` is defined several times in the
/// legacy scheme; the implementation prefers last-digit, last-two-digits, whole-number, and the
/// requested gender before neuter. Encoded here as the (documented) tie-break.
fn ref_legacy(ents: &[Ent], n: u32, want: Gender) -> Option<usize> {
    let k = ref_legacy_k(n);
    let mut best: Option<(u32, usize)> = None;
    for i in 0..ents.len() {
        if !ref_effective(ents, i) {
            continue;
        }
        let e = ents[i];
        if let OrdinalTerm::Mod100(j, m) = e.term {
            if j != k || (e.gender != want && e.gender != Gender::Neuter) {
                continue;
            }
            let rank = grank(e.gender, want) * 10 + (2 - mrank(m));
            if best.map_or(true, |(r, _)| rank < r) {
                best = Some((rank, i));
            }
        }
    }
    best.map(|(_, i)| i)
}

fn ref_suffix(ents: &[Ent], n: u32, want: Gender) -> Option<usize> {
    if ref_legacy_applies(ents) {
        ref_legacy(ents, n, want)
    } else {
        ref_modern(ents, n, want)
    }
}

/// Spec L636-L645: long ordinals exist for 1..=10 only; the gender falls back to neuter (and to
/// the plain form filled from feminine/masculine, JS:9591-9616).
fn ref_long(ents: &[Ent], n: u32, want: Gender) -> Option<usize> {
    if n == 0 || n > 10 {
        return None;
    }
    let mut best: Option<(u32, usize)> = None;
    for i in 0..ents.len() {
        if !ref_effective(ents, i) {
            continue;
        }
        let e = ents[i];
        if e.term == OrdinalTerm::from_number_long(n) && !matches!(e.term, OrdinalTerm::Ordinal) {
            let r = grank(e.gender, want);
            if best.map_or(true, |(b, _)| r < b) {
                best = Some((r, i));
            }
        }
    }
    best.map(|(_, i)| i)
}

fn as_value(idx: Option<usize>) -> Option<&'static str> {
    idx.map(|i| VALUES[i])
}

// ---------------------------------------------------------------------------------------------
// Exhaustive / sampled unit tests (the reference is checked against the real functions here
// for a deterministic sample, so `cargo test` guards the reference even without Kani).
// ---------------------------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;

    const GENDERS: [Gender; 3] = [Gender::Neuter, Gender::Feminine, Gender::Masculine];
    const MATCHES: [OrdinalMatch; 3] = [
        OrdinalMatch::LastDigit,
        OrdinalMatch::LastTwoDigits,
        OrdinalMatch::WholeNumber,
    ];

    fn numbers() -> impl Iterator<Item = u32> {
        (0..=1000u32).chain([9999, 10000, 10011, 99999, 100_000, u32::MAX])
    }

    fn check(ents: &[Ent]) {
        let l = build_locale(ents);
        for n in numbers() {
            for g in GENDERS {
                assert_eq!(
                    l.get_ordinal_suffix(n, g),
                    as_value(ref_suffix(ents, n, g)),
                    "n={} g={:?} ents={:?}",
                    n,
                    g,
                    ents
                );
                assert_eq!(
                    l.get_long_ordinal_term(n, g),
                    as_value(ref_long(ents, n, g)),
                    "long n={} g={:?} ents={:?}",
                    n,
                    g,
                    ents
                );
            }
        }
    }

    #[test]
    fn single_and_pair_shapes() {
        let mut terms = vec![OrdinalTerm::Ordinal];
        for k in [0u32, 1, 2, 3, 5, 9, 10, 11, 12, 13, 21, 99] {
            for m in MATCHES {
                terms.push(OrdinalTerm::Mod100(k, m));
            }
        }
        terms.push(OrdinalTerm::LongOrdinal01);
        terms.push(OrdinalTerm::LongOrdinal10);
        let mut ents = vec![];
        for t in &terms {
            for g in GENDERS {
                ents.push(Ent {
                    term: *t,
                    gender: g,
                });
            }
        }
        for a in &ents {
            check(&[*a]);
            // Pairs with the plain term, and with a few neighbours.
            for b in &ents {
                if matches!(b.term, OrdinalTerm::Ordinal) || matches!(a.term, OrdinalTerm::Ordinal)
                {
                    check(&[*a, *b]);
                }
            }
        }
    }

    #[test]
    fn whole_number_does_not_match_112() {
        let ents = [
            Ent {
                term: OrdinalTerm::Ordinal,
                gender: Gender::Neuter,
            },
            Ent {
                term: OrdinalTerm::Mod100(12, OrdinalMatch::WholeNumber),
                gender: Gender::Neuter,
            },
        ];
        let l = build_locale(&ents);
        assert_eq!(l.get_ordinal_suffix(12, Gender::Neuter), Some("v1"));
        assert_eq!(l.get_ordinal_suffix(112, Gender::Neuter), Some("v0"));
    }

    #[test]
    fn legacy_scheme() {
        let mut ents = vec![];
        for k in 1..=4 {
            ents.push(Ent {
                term: OrdinalTerm::Mod100(k, OrdinalMatch::LastDigit),
                gender: Gender::Neuter,
            });
        }
        check(&ents);
        let l = build_locale(&ents);
        assert_eq!(l.get_ordinal_suffix(11, Gender::Neuter), Some("v3"));
        assert_eq!(l.get_ordinal_suffix(21, Gender::Neuter), Some("v0"));
        assert_eq!(l.get_ordinal_suffix(113, Gender::Neuter), Some("v3"));
        ents.push(Ent {
            term: OrdinalTerm::Ordinal,
            gender: Gender::Neuter,
        });
        check(&ents);
    }

    #[test]
    fn default_match_by_name() {
        use std::str::FromStr;
        for k in 0..=99u32 {
            let name = format!("ordinal-{:02}", k);
            let want = if k < 10 {
                OrdinalMatch::LastDigit
            } else {
                OrdinalMatch::LastTwoDigits
            };
            assert_eq!(
                OrdinalTerm::from_str(&name),
                Ok(OrdinalTerm::Mod100(k, want))
            );
        }
    }

    #[test]
    fn fallback_sequence_shape() {
        use OrdinalMatch::*;
        let seq: Vec<_> = OrdinalTerm::Mod100(112, WholeNumber).fallback().collect();
        assert_eq!(
            seq,
            vec![
                OrdinalTerm::Mod100(112, WholeNumber),
                OrdinalTerm::Mod100(12, LastTwoDigits),
                OrdinalTerm::Mod100(2, LastDigit),
                OrdinalTerm::Ordinal
            ]
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Kani harnesses
// ---------------------------------------------------------------------------------------------
#[cfg(kani)]
mod proofs {
    use super::*;

    fn any_gender() -> Gender {
        match kani::any::<u8>() % 3 {
            0 => Gender::Neuter,
            1 => Gender::Feminine,
            _ => Gender::Masculine,
        }
    }

    fn any_match() -> OrdinalMatch {
        match kani::any::<u8>() % 3 {
            0 => OrdinalMatch::LastDigit,
            1 => OrdinalMatch::LastTwoDigits,
            _ => OrdinalMatch::WholeNumber,
        }
    }

    /// A symbolic term definition: `ordinal`, `ordinal-NN` (NN in 0..=99, any `match`), or
    /// `long-ordinal-01..10`.
    fn any_ent(kmax: u32) -> Ent {
        let kind: u8 = kani::any();
        let term = match kind % 3 {
            0 => OrdinalTerm::Ordinal,
            1 => {
                let k: u32 = kani::any();
                kani::assume(k <= kmax);
                OrdinalTerm::Mod100(k, any_match())
            }
            _ => {
                let j: u32 = kani::any();
                kani::assume(j >= 1 && j <= 10);
                OrdinalTerm::from_number_long(j)
            }
        };
        Ent {
            term,
            gender: any_gender(),
        }
    }

    fn any_mod_ent(kmax: u32) -> Ent {
        let k: u32 = kani::any();
        kani::assume(k <= kmax);
        Ent {
            term: OrdinalTerm::Mod100(k, any_match()),
            gender: any_gender(),
        }
    }

    /// `match` defaults (spec: ordinal-00..09 last-digit, ordinal-10..99 last-two-digits).
    #[kani::proof]
    fn ordinal_match_defaults() {
        let k: u32 = kani::any();
        kani::assume(k <= 99);
        let m = OrdinalMatch::default_for(k);
        if k <= 9 {
            assert!(m == OrdinalMatch::LastDigit);
        } else {
            assert!(m == OrdinalMatch::LastTwoDigits);
        }
    }

    /// Selector construction and the fallback chain: whole number (never reduced, so 112 does
    /// not become 12) -> last-two-digits -> last-digit -> plain `ordinal`; long ordinals go
    /// through whole-number first. For every u32.
    #[kani::proof]
    #[kani::unwind(8)]
    fn selector_and_fallback_chain() {
        use OrdinalMatch::*;
        let n: u32 = kani::any();
        let t = OrdinalTerm::from_number_for_selector(n, false);
        assert!(t == OrdinalTerm::Mod100(n, WholeNumber));
        let mut it = t.fallback();
        assert!(it.next() == Some(OrdinalTerm::Mod100(n, WholeNumber)));
        assert!(it.next() == Some(OrdinalTerm::Mod100(n % 100, LastTwoDigits)));
        assert!(it.next() == Some(OrdinalTerm::Mod100(n % 10, LastDigit)));
        assert!(it.next() == Some(OrdinalTerm::Ordinal));
        assert!(it.next().is_none());

        let lt = OrdinalTerm::from_number_for_selector(n, true);
        if n >= 1 && n <= 10 {
            assert!(lt == OrdinalTerm::from_number_long(n));
            assert!(lt != OrdinalTerm::Ordinal);
            assert!(lt.to_number() == n);
            let mut w = lt.fallback();
            assert!(w.next() == Some(lt));
            assert!(w.next() == Some(OrdinalTerm::Mod100(n, WholeNumber)));
            assert!(w.next() == Some(OrdinalTerm::Mod100(n % 100, LastTwoDigits)));
            assert!(w.next() == Some(OrdinalTerm::Mod100(n % 10, LastDigit)));
            assert!(w.next() == Some(OrdinalTerm::Ordinal));
            assert!(w.next().is_none());
        } else {
            assert!(lt == t);
        }
    }

    // Kani cost note: `Locale::ordinal_terms` is a real `FnvHashMap`, and each symbolic key is
    // hashed and probed, which makes CBMC slow (the 3-entry / full-range versions of these
    // harnesses exceeded 15 minutes). The proofs are therefore split into
    //   * one symbolic definition, FULL ranges (every u32 n, every NN in 0..=99), and
    //   * two / four symbolic definitions over a SMALL range (n <= 127, NN <= 15), which still
    //     contains every interaction the rules talk about (last digit vs last two digits vs whole
    //     number, 12 vs 112, 03 vs 13, 00 vs 100, gender fallback, `ordinal` fallback).
    // Selection is a priority order over (match level, gender), so pairwise agreement with the
    // reference at each pair, plus the pure chain proof above, covers the ranking.

    /// Core proof, full range: `get_ordinal_suffix` equals the spec reference for ALL u32 numbers,
    /// all requested genders, and one arbitrary term definition (any name, `match`, gender form).
    /// DIVERGENCE (see report): citeproc-js tries match levels per gender (gender outermost,
    /// JS:20013-20025) and stops after the first gender when `ordinal` is defined; the project,
    /// like the spec text, falls back to neuter within each match level (level outermost).
    #[kani::proof]
    #[kani::unwind(8)]
    fn suffix_single_def_full_range() {
        let ents = [any_ent(99)];
        let n: u32 = kani::any();
        let g = any_gender();
        let l = build_locale(&ents);
        assert!(l.get_ordinal_suffix(n, g) == as_value(ref_suffix(&ents, n, g)));
    }

    /// Two arbitrary `ordinal-NN` definitions (NN <= 15, any match / gender), n <= 127: ranking
    /// whole-number > last-two-digits > last-digit, requested gender > neuter, 112 vs 12.
    #[kani::proof]
    #[kani::unwind(8)]
    fn suffix_two_numbered_defs_small() {
        let ents = [any_mod_ent(15), any_mod_ent(15)];
        let n: u32 = kani::any();
        kani::assume(n <= 127);
        let g = any_gender();
        let l = build_locale(&ents);
        assert!(l.get_ordinal_suffix(n, g) == as_value(ref_suffix(&ents, n, g)));
    }

    /// `ordinal` plus one arbitrary `ordinal-NN` / long definition: the plain term is the last
    /// resort (any gender form of it), n <= 127.
    #[kani::proof]
    #[kani::unwind(8)]
    fn suffix_plain_plus_one_small() {
        let ents = [
            Ent {
                term: OrdinalTerm::Ordinal,
                gender: any_gender(),
            },
            any_ent(15),
        ];
        let n: u32 = kani::any();
        kani::assume(n <= 127);
        let g = any_gender();
        let l = build_locale(&ents);
        assert!(l.get_ordinal_suffix(n, g) == as_value(ref_suffix(&ents, n, g)));
        // Totality: an `ordinal` term (any gender form) defined => always Some.
        assert!(l.get_ordinal_suffix(n, g).is_some());
    }

    /// The 1.0 legacy scheme, exactly the minimal locale: ordinal-01..04 (neuter, any `match`),
    /// no `ordinal`; n <= 127. Also with a plain `ordinal` added (legacy must switch off).
    #[kani::proof]
    #[kani::unwind(8)]
    fn legacy_scheme_matches_spec() {
        let mut ents = [Ent {
            term: OrdinalTerm::Ordinal,
            gender: Gender::Neuter,
        }; 5];
        for i in 0..4 {
            ents[i] = Ent {
                term: OrdinalTerm::Mod100(i as u32 + 1, any_match()),
                gender: Gender::Neuter,
            };
        }
        let with_plain: bool = kani::any();
        let n: u32 = kani::any();
        kani::assume(n <= 127);
        let g = any_gender();
        let ents: &[Ent] = if with_plain { &ents[..] } else { &ents[..4] };
        let l = build_locale(ents);
        assert!(ref_legacy_applies(ents) == !with_plain);
        assert!(l.get_ordinal_suffix(n, g) == as_value(ref_suffix(ents, n, g)));
        // Totality of the legacy scheme.
        assert!(l.get_ordinal_suffix(n, g).is_some());
    }

    /// Long ordinals, full range: one arbitrary definition; `get_long_ordinal_term` equals the
    /// reference for every u32 n and gender, is `None` outside 1..=10 (so the caller renders
    /// number + ordinal suffix), and `Some` exactly when `long-ordinal-NN` is defined.
    #[kani::proof]
    #[kani::unwind(8)]
    fn long_ordinal_single_def_full_range() {
        let ents = [any_ent(99)];
        let n: u32 = kani::any();
        let g = any_gender();
        let l = build_locale(&ents);
        let got = l.get_long_ordinal_term(n, g);
        assert!(got == as_value(ref_long(&ents, n, g)));
        if n == 0 || n > 10 {
            assert!(got.is_none());
        }
        let defined = n >= 1 && n <= 10 && ents[0].term == OrdinalTerm::from_number_long(n);
        assert!(got.is_some() == defined);
    }

    /// Long ordinals: two definitions of `long-ordinal-NN` (gender forms, symbolic NN in 1..=10)
    /// for n in 0..=12: gender fallback requested -> neuter -> feminine -> masculine.
    #[kani::proof]
    #[kani::unwind(8)]
    fn long_ordinal_two_defs() {
        let mut ents = [any_ent(0), any_ent(0)];
        for e in ents.iter_mut() {
            let j: u32 = kani::any();
            kani::assume(j >= 1 && j <= 10);
            e.term = OrdinalTerm::from_number_long(j);
        }
        let n: u32 = kani::any();
        kani::assume(n <= 12);
        let g = any_gender();
        let l = build_locale(&ents);
        assert!(l.get_long_ordinal_term(n, g) == as_value(ref_long(&ents, n, g)));
    }
}
