//! Name-part order (CSL 1.0.2 specification.rst:1169-1287, "Name-part Order") and the demote
//! sort keys (specification.rst:1944-1990), checked against the real `ord` tables, the real
//! `pn_filtered_parts`, and (in `cargo test`) the real renderers.
//!
//! Slots: G given, DP dropping-particle, NDP non-dropping-particle, F family, S suffix.
//! Presence mask bits: G=1, F=2, DP=4, NDP=8, S=16 (all 32 masks).
//!
//! What is verified, and how
//! * Kani (`cfg(kani)`), over ALL (latin, long, naso, demote, mask) combinations, with
//!   particles and names reduced to one-letter strings:
//!   - `get_sort_order` equals the sort-key table of the spec (descending priority).
//!   - `get_display_order` + `pn_filtered_parts` give the flat order the sort-key display
//!     (`is_sort_key == true`) uses, and are equal to the citeproc-js `sort_key_flag` branch
//!     (`ref_flat_sort_key`) everywhere.
//! * `cargo test` (`cfg(test)`), exhaustively with the same domain, on the REAL render path
//!   (`render_person_name` -> `person_piece` -> `personal_blob`, which is what a displayed name
//!   uses; it does not go through the `ord` tables) and on the real `person_name_sort_keys`.
//!
//! NOT covered: delimiters and spaces between parts (the tests tokenize on `,`/white space),
//! affixes, formatting, initials, `static-ordering`/`reverse-ordering`, mixed-script names
//! (JS `_isRomanesque` 0/1/2: only `is_latin_cyrillic` true/false is modelled), particles that
//! sit in the `family` field (split by `citeproc_io::names::split_nondrop_family`, the io
//! crate), `Some("")` parts (treated as absent, as `pn_filter_part` does), names without a
//! family field (the rs input normalization differs from citeproc-js there, reported
//! separately), and the key-string assembly of `person_name_sort_keys` under Kani (it calls
//! the HTML stripper; the exhaustive `cargo test` covers it instead).
//!
//! DIVERGENCES FROM THE SPEC that the project follows (citeproc-js 1.4.63), encoded below:
//! * short + name-as-sort-order + demote="display-and-sort" is `[family, ndp]` ("Gogh, van"),
//!   spec 1228-1233 says `[ndp, family]` ("van Gogh"). JS:13848-13866 (the `else` of
//!   `demote === "never"`: `join([family, second])` with `second = join([given, dp, ndp])`,
//!   given/dp being false for short).
//! * Short form: dropping-particle and suffix are dropped too (JS:13768-13771,
//!   `if (given === false) { dropping_particle = false; suffix = false; }`), matching the spec
//!   short table (ndp, family only).
//! * Non-latin names: JS:13811 `join([ndp, family, given])`, so a non-dropping-particle is
//!   shown first; spec 1264-1283 lists only family, given (and no particles or suffix).
//! * Sort keys: citeproc-js keeps all four key slots even when empty (`node_key.js`), so
//!   `person_name_sort_keys` always emits `get_sort_order(..).len()` keys.
use super::ord::{get_display_order, get_sort_order, NamePartToken as T};
#[cfg(test)]
use super::{pn_filter_part, pn_filtered_parts};
#[cfg(test)]
use citeproc_io::PersonName;
use csl::DemoteNonDroppingParticle as DNDP;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Slot {
    G,
    Dp,
    Ndp,
    F,
    S,
}
use Slot::*;

pub(crate) const HAS_G: u8 = 1;
pub(crate) const HAS_F: u8 = 2;
pub(crate) const HAS_DP: u8 = 4;
pub(crate) const HAS_NDP: u8 = 8;
pub(crate) const HAS_S: u8 = 16;

pub(crate) fn has(mask: u8, s: Slot) -> bool {
    mask & match s {
        G => HAS_G,
        F => HAS_F,
        Dp => HAS_DP,
        Ndp => HAS_NDP,
        S => HAS_S,
    } != 0
}

/// A short ordered list of slots (at most 5), no allocation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Seq {
    pub len: usize,
    pub s: [Slot; 5],
}

impl Seq {
    pub(crate) const fn new() -> Self {
        Seq { len: 0, s: [G; 5] }
    }
    pub(crate) fn push(&mut self, x: Slot) {
        self.s[self.len] = x;
        self.len += 1;
    }
    pub(crate) fn of(xs: &[Slot]) -> Self {
        let mut r = Seq::new();
        let mut i = 0;
        while i < xs.len() {
            r.push(xs[i]);
            i += 1;
        }
        r
    }
    pub(crate) fn filtered(&self, mask: u8) -> Seq {
        let mut r = Seq::new();
        let mut i = 0;
        while i < self.len {
            if has(mask, self.s[i]) {
                r.push(self.s[i]);
            }
            i += 1;
        }
        r
    }
}

// ---------------------------------------------------------------------------------------------
// References, written from the spec tables (and citeproc-js where noted); no production code.
// ---------------------------------------------------------------------------------------------

/// The spec's sort keys (1244-1263 "Sorting order ..."; 1264-1283 for non-latin), each key a
/// list of slots concatenated with a space, in descending priority. `None` = spec has no key.
/// Returns (number of keys, keys).
pub(crate) fn ref_sort(latin: bool, long: bool, demote: DNDP) -> (usize, [Seq; 4]) {
    let e = Seq::new();
    if !latin {
        // spec: family-first scripts: 1) family 2) given (long) / 1) family (short)
        return if long {
            (2, [Seq::of(&[F]), Seq::of(&[G]), e, e])
        } else {
            (1, [Seq::of(&[F]), e, e, e])
        };
    }
    match demote {
        // never: 1) ndp + family 2) dp 3) given 4) suffix
        DNDP::Never => (
            4,
            [
                Seq::of(&[Ndp, F]),
                Seq::of(&[Dp]),
                Seq::of(&[G]),
                Seq::of(&[S]),
            ],
        ),
        // sort-only / display-and-sort: 1) family 2) dp + ndp 3) given 4) suffix
        DNDP::SortOnly | DNDP::DisplayAndSort => (
            4,
            [
                Seq::of(&[F]),
                Seq::of(&[Dp, Ndp]),
                Seq::of(&[G]),
                Seq::of(&[S]),
            ],
        ),
    }
}

/// Display order of the parts that are present, as rendered for a name.
///
/// `naso` = name-as-sort-order is active for this name (the position, `first`/`all`, is decided
/// by the caller). Spec tables at 1176-1233; deviations (JS-PARITY) are marked.
pub(crate) fn ref_display(latin: bool, long: bool, naso: bool, demote: DNDP, mask: u8) -> Seq {
    let full = if !latin {
        // spec: long: family, given; short: family. JS-PARITY (JS:13811): non-dropping-particle
        // comes first; dropping-particle and suffix are never joined.
        if long {
            Seq::of(&[Ndp, F, G])
        } else {
            Seq::of(&[Ndp, F])
        }
    } else if !long {
        // spec 1226: short: non-dropping-particle, family. JS-PARITY (JS:13848-13866): with
        // name-as-sort-order and display-and-sort the particle is demoted: "Gogh, van".
        if naso && demote == DNDP::DisplayAndSort {
            Seq::of(&[F, Ndp])
        } else {
            Seq::of(&[Ndp, F])
        }
    } else if !naso {
        Seq::of(&[G, Dp, Ndp, F, S])
    } else if demote == DNDP::DisplayAndSort {
        Seq::of(&[F, G, Dp, Ndp, S])
    } else {
        Seq::of(&[Ndp, F, G, Dp, S])
    };
    let mut m = mask;
    // JS:13768-13771: `given === false` (the short form; an absent given name is NOT false)
    // => no dropping-particle, no suffix.
    if !long || !latin {
        m &= !(HAS_DP | HAS_S);
    }
    full.filtered(m)
}

/// The flat order of a name rendered as a sort key (`is_sort_key == true`): citeproc-js
/// `sort_key_flag` branch (JS:13817-13828). `demote` is the *effective* option (rs maps
/// sort-only to display-and-sort before calling the table).
pub(crate) fn ref_flat_sort_key(latin: bool, long: bool, demote: DNDP, mask: u8) -> Seq {
    let eff = if demote == DNDP::SortOnly {
        DNDP::DisplayAndSort
    } else {
        demote
    };
    let mut m = mask;
    if !latin {
        // JS:13811 non-latin branch comes first
        m &= !(HAS_DP | HAS_S);
        return if long {
            Seq::of(&[Ndp, F, G])
        } else {
            Seq::of(&[Ndp, F])
        }
        .filtered(m);
    }
    if !long {
        m &= !(HAS_G | HAS_DP | HAS_S);
    }
    // JS:13818-13822 never: join([ndp, family]) , dp, then given (sort_sep), then suffix
    // JS:13823-13827 else : family, then join([given, dp, ndp]), then suffix
    match eff {
        DNDP::Never => Seq::of(&[Ndp, F, Dp, G, S]),
        _ => Seq::of(&[F, G, Dp, Ndp, S]),
    }
    .filtered(m)
}

// ---------------------------------------------------------------------------------------------
// Models of the production tokens (what the render loop emits for each token, given presence).
// ---------------------------------------------------------------------------------------------

/// Slots a token emits in `render_person_name_with_locale` (names.rs:1430-1560) when kept by
/// `pn_filter_part`: `Given*` needs a given name (and appends dp / ndp only if present),
/// `Family*` needs a family (and pulls dp, ndp, suffix by variant).
pub(crate) fn token_slots(t: T, mask: u8, out: &mut Seq) {
    let mut put = |s: Slot| {
        if has(mask, s) {
            out.push(s)
        }
    };
    match t {
        T::Given => put(G),
        T::GivenAndDropping => {
            put(G);
            put(Dp)
        }
        T::GivenAndBoth => {
            put(G);
            put(Dp);
            put(Ndp)
        }
        T::Family => put(F),
        T::FamilyDropped => {
            put(Ndp);
            put(F)
        }
        T::FamilyFull => {
            put(Dp);
            put(Ndp);
            put(F);
            put(S)
        }
        T::NonDroppingParticle => put(Ndp),
        T::DroppingParticle => put(Dp),
        T::Suffix => put(S),
        T::SortSeparator | T::Space => {}
    }
}

#[cfg(test)]
pub(crate) fn person(mask: u8, latin: bool) -> PersonName {
    // Build the full name once, then remove the absent parts (keeps the Kani state small).
    let mut pn = PersonName {
        given: Some("g".into()),
        family: Some("f".into()),
        dropping_particle: Some("d".into()),
        non_dropping_particle: Some("n".into()),
        suffix: Some("s".into()),
        is_latin_cyrillic: latin,
        ..Default::default()
    };
    if mask & HAS_G == 0 {
        pn.given = None;
    }
    if mask & HAS_F == 0 {
        pn.family = None;
    }
    if mask & HAS_DP == 0 {
        pn.dropping_particle = None;
    }
    if mask & HAS_NDP == 0 {
        pn.non_dropping_particle = None;
    }
    if mask & HAS_S == 0 {
        pn.suffix = None;
    }
    pn
}

/// Mirror of `pn_filter_part` on the presence mask (Kani cannot afford `PersonName`: its
/// `SmartString` fields exhaust CBMC even for one concrete name). `cargo test`
/// (`token_kept_mirrors_pn_filter_part`) checks it against the real function for all masks.
pub(crate) fn token_kept(t: T, mask: u8) -> bool {
    match t {
        T::Given | T::GivenAndDropping | T::GivenAndBoth => has(mask, G),
        T::Family | T::FamilyDropped | T::FamilyFull => has(mask, F),
        T::NonDroppingParticle => has(mask, Ndp),
        T::DroppingParticle => has(mask, Dp),
        T::Suffix => has(mask, S),
        T::SortSeparator | T::Space => true,
    }
}

/// Real `get_display_order`, host-filtered by presence (see `token_kept`), expanded to slots.
/// The delimiter clean-up of the real `pn_filtered_parts` does not change which slots appear
/// or their order (checked in `cargo test` by `production_display_real`).
pub(crate) fn production_display(
    latin: bool,
    long: bool,
    naso: bool,
    demote: DNDP,
    is_sort_key: bool,
    mask: u8,
) -> Seq {
    let order = get_display_order(latin, long, naso, demote, is_sort_key);
    let mut out = Seq::new();
    for t in order {
        if token_kept(*t, mask) {
            token_slots(*t, mask, &mut out);
        }
    }
    out
}

/// Same as `production_display` but through the real `pn_filtered_parts` and a real
/// `PersonName` (tests only).
#[cfg(test)]
pub(crate) fn production_display_real(
    latin: bool,
    long: bool,
    naso: bool,
    demote: DNDP,
    is_sort_key: bool,
    mask: u8,
) -> Seq {
    let pn = person(mask, latin);
    let order = get_display_order(latin, long, naso, demote, is_sort_key);
    let mut out = Seq::new();
    for t in pn_filtered_parts(&pn, order) {
        token_slots(t, mask, &mut out);
    }
    out
}

/// Real `get_sort_order` as keys of slots.
pub(crate) fn production_sort(latin: bool, long: bool, demote: DNDP) -> (usize, [Seq; 4]) {
    let order = get_sort_order(latin, long, demote);
    let mut keys = [Seq::new(); 4];
    let mut n = 0;
    for key in order {
        for t in key.iter() {
            match t {
                T::NonDroppingParticle => keys[n].push(Ndp),
                T::DroppingParticle => keys[n].push(Dp),
                T::Given => keys[n].push(G),
                T::Family => keys[n].push(F),
                T::Suffix => keys[n].push(S),
                _ => panic!("unexpected token in a sort order"),
            }
        }
        n += 1;
    }
    (n, keys)
}

pub(crate) const DEMOTES: [DNDP; 3] = [DNDP::Never, DNDP::SortOnly, DNDP::DisplayAndSort];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::names::OneNameVar;
    use crate::prelude::*;
    use csl::{NameAsSortOrder, NameForm};

    fn parts_of(s: &str) -> Seq {
        let mut r = Seq::new();
        // every part is a distinct one-letter symbol; non-latin names are joined without a space
        for w in s.chars().filter(|c| *c != ',' && !c.is_whitespace()) {
            r.push(match w {
                'g' => G,
                'f' => F,
                'd' => Dp,
                'n' => Ndp,
                's' => S,
                other => panic!("unexpected char {:?} in {:?}", other, s),
            });
        }
        r
    }

    fn runner<'a>(el: &'a csl::Name, demote: DNDP, fmt: &'a Markup) -> OneNameVar<'a, Markup> {
        OneNameVar {
            name_el: el,
            bump_name_count: 0,
            demote_non_dropping_particle: demote,
            initialize_with_hyphen: true,
            style_tracks_position: false,
            name_part_space: " ",
            strip_periods: false,
            fmt,
        }
    }

    fn name_el(long: bool, nas: Option<NameAsSortOrder>) -> csl::Name {
        let mut el = csl::Name::root_default();
        el.form = Some(if long {
            NameForm::Long
        } else {
            NameForm::Short
        });
        el.name_as_sort_order = nas;
        el
    }

    /// (name-as-sort-order, seen_one, resulting naso)
    const NASOS: [(Option<NameAsSortOrder>, bool, bool); 4] = [
        (None, false, false),
        (Some(NameAsSortOrder::All), false, true),
        (Some(NameAsSortOrder::First), false, true),
        (Some(NameAsSortOrder::First), true, false),
    ];

    #[test]
    fn token_kept_mirrors_pn_filter_part() {
        use T::*;
        let all = [
            Given,
            GivenAndDropping,
            GivenAndBoth,
            Family,
            FamilyFull,
            FamilyDropped,
            NonDroppingParticle,
            DroppingParticle,
            Suffix,
            SortSeparator,
            Space,
        ];
        for latin in [true, false] {
            for mask in 0u8..32 {
                let pn = person(mask, latin);
                for t in all {
                    assert_eq!(
                        token_kept(t, mask),
                        pn_filter_part(&pn, t),
                        "{t:?} {mask:05b}"
                    );
                }
            }
        }
    }

    /// The real `pn_filtered_parts` agrees with the model used under Kani, for every table the
    /// code can pick x all masks (also without family), and leaves no stray delimiter.
    #[test]
    fn production_display_real_and_no_stray_delimiters() {
        for latin in [true, false] {
            for long in [true, false] {
                for naso in [true, false] {
                    for sk in [true, false] {
                        for demote in DEMOTES {
                            for mask in 0u8..32 {
                                assert_eq!(
                                    production_display(latin, long, naso, demote, sk, mask),
                                    production_display_real(latin, long, naso, demote, sk, mask)
                                );
                                let pn = person(mask, latin);
                                let order = get_display_order(latin, long, naso, demote, sk);
                                let toks = pn_filtered_parts(&pn, order);
                                assert!(toks.len() <= order.len());
                                assert!(toks.first().map_or(true, |t| t.not_delim()));
                                assert!(toks.last().map_or(true, |t| t.not_delim()));
                                for w in toks.windows(2) {
                                    assert!(w[0].not_delim() || w[1].not_delim());
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Real display path against `ref_display`: all 2*4*3*32*2 combinations; names without a
    /// family are only run for panics.
    #[test]
    fn display_matches_reference() {
        let fmt = Markup::html();
        let mut bad = Vec::new();
        let mut n = 0;
        for latin in [true, false] {
            for long in [true, false] {
                for (nas, seen_one, naso) in NASOS {
                    for demote in DEMOTES {
                        let el = name_el(long, nas);
                        let r = runner(&el, demote, &fmt);
                        for mask in 0u8..32 {
                            let pn = person(mask, latin);
                            let out = fmt.output(r.render_person_name(&pn, seen_one), false);
                            if !has(mask, F) {
                                continue;
                            }
                            n += 1;
                            let got = parts_of(&out);
                            let want = ref_display(latin, long, naso, demote, mask);
                            if got != want {
                                bad.push(format!(
                                    "latin={} long={} naso={} {:?} mask={:05b}: got {:?} ({}) want {:?}",
                                    latin, long, naso, demote, mask, got, out, want
                                ));
                            }
                        }
                    }
                }
            }
        }
        assert!(
            bad.is_empty(),
            "{} of {} differ:\n{}",
            bad.len(),
            n,
            bad.join("\n")
        );
    }

    /// Real sort-key display path (`is_sort_key == true`, the `ord` tables) against the
    /// citeproc-js `sort_key_flag` reference: every combination matches, with and without
    /// name-as-sort-order (JS ignores it on this branch).
    #[test]
    fn flat_sort_key_matches_js_reference() {
        let fmt = Markup::html();
        let mut bad = Vec::new();
        for latin in [true, false] {
            for long in [true, false] {
                for nas in [None, Some(NameAsSortOrder::All)] {
                    for demote in DEMOTES {
                        let el = name_el(long, nas);
                        let r = runner(&el, demote, &fmt);
                        for mask in 0u8..32 {
                            if !has(mask, F) {
                                continue;
                            }
                            let pn = person(mask, latin);
                            let out = fmt.output(
                                r.render_person_name_with_locale(&pn, false, true, true, None),
                                false,
                            );
                            let got = parts_of(&out);
                            let want = ref_flat_sort_key(latin, long, demote, mask);
                            if got != want {
                                bad.push(format!(
                                "latin={} long={} nas={:?} {:?} mask={:05b}: got {:?} ({}) want {:?}",
                                latin, long, nas, demote, mask, got, out, want
                            ));
                            }
                        }
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{} differ:\n{}", bad.len(), bad.join("\n"));
    }

    /// Real `person_name_sort_keys`: always `get_sort_order(..).len()` keys (empty slots are
    /// kept), and each key is the reference's slots joined in order, for all 32 masks.
    #[test]
    fn sort_keys_match_reference() {
        let fmt = Markup::html();
        for latin in [true, false] {
            for long in [true, false] {
                for demote in DEMOTES {
                    let el = name_el(long, Some(NameAsSortOrder::All));
                    let r = runner(&el, demote, &fmt);
                    let (nkeys, keys) = ref_sort(latin, long, demote);
                    for mask in 0u8..32 {
                        let pn = person(mask, latin);
                        let mut out = Vec::new();
                        r.person_name_sort_keys(&pn, &mut out);
                        assert_eq!(
                            out.len(),
                            nkeys,
                            "latin={latin} long={long} {demote:?} mask={mask:05b}"
                        );
                        for (i, key) in out.iter().enumerate() {
                            let got = parts_of(key);
                            let want_f = keys[i].filtered(mask);
                            assert_eq!(got, want_f, "latin={latin} long={long} {demote:?} mask={mask:05b} key {i}: {key:?}");
                        }
                    }
                }
            }
        }
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

    fn any_demote() -> DNDP {
        let d: u8 = kani::any();
        kani::assume(d < 3);
        DEMOTES[d as usize]
    }

    fn any_mask() -> u8 {
        let m: u8 = kani::any();
        kani::assume(m < 32);
        m
    }

    /// The caller of the flat path (`render_person_name_with_locale`, names.rs:1400-1406)
    /// maps sort-only to display-and-sort before the table lookup. Restated here, NOT covered.
    fn effective_demote(d: DNDP) -> DNDP {
        if d == DNDP::SortOnly {
            DNDP::DisplayAndSort
        } else {
            d
        }
    }

    /// Spec 1244-1283 sort-key tables: ALL (latin, long, demote) = 2*2*3 = 12 cases; also
    /// proves every sort token is one of the five name parts and that the number of keys is
    /// fixed by (latin, long) alone, i.e. an absent part keeps its (empty) slot.
    #[kani::proof]
    #[kani::unwind(6)]
    fn sort_order_matches_spec_tables() {
        let latin: bool = kani::any();
        let long: bool = kani::any();
        let demote = any_demote();
        let got = production_sort(latin, long, demote);
        let want = ref_sort(latin, long, demote);
        assert_eq!(got.0, want.0);
        let mut i = 0;
        while i < want.0 {
            assert_eq!(got.1[i], want.1[i]);
            i += 1;
        }
    }

    /// Flat sort-key display order (`is_sort_key == true`), Latin long form, all 3 demote
    /// values x all 32 masks with a family: equal to the citeproc-js `sort_key_flag` order.
    #[kani::proof]
    #[kani::unwind(12)]
    fn flat_order_latin_long() {
        let naso: bool = kani::any();
        let demote = any_demote();
        let mask = any_mask();
        kani::assume(has(mask, F));
        let got = production_display(true, true, naso, effective_demote(demote), true, mask);
        let want = ref_flat_sort_key(true, true, demote, mask);
        assert_eq!(got, want);
    }

    /// Same, Latin short form.
    #[kani::proof]
    #[kani::unwind(12)]
    fn flat_order_latin_short() {
        let naso: bool = kani::any();
        let demote = any_demote();
        let mask = any_mask();
        kani::assume(has(mask, F));
        let got = production_display(true, false, naso, effective_demote(demote), true, mask);
        let want = ref_flat_sort_key(true, false, demote, mask);
        assert_eq!(got, want);
    }

    /// Same, non-Latin names, long and short.
    #[kani::proof]
    #[kani::unwind(12)]
    fn flat_order_non_latin() {
        let long: bool = kani::any();
        let naso: bool = kani::any();
        let demote = any_demote();
        let mask = any_mask();
        kani::assume(has(mask, F));
        let got = production_display(false, long, naso, effective_demote(demote), true, mask);
        let want = ref_flat_sort_key(false, long, demote, mask);
        assert_eq!(got, want);
    }
}
