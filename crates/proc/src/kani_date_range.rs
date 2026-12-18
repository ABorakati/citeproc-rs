//! Kani proofs for the date-range collapse and range-delimiter decision of `plan_parts`.
//!
//! What is harnessed: the pure decision core that `plan_parts` calls, `collapse_parts` (which
//! parts are repeated for start and end, `date_collapse_at`, JS:9945-9985) and `collapse_ready`
//! (the first `cs:date-part` by which every collapsing part was executed, JS:10190-10197, and so
//! the part whose `range-delimiter` is used, JS:10234-10240). The string rendering is not
//! harnessed.
//!
//! Reference (independent of the production code): for display order `order` (a permutation of a
//! subset of day, month, year):
//!   P = parts that are in the date and have an end value (end non-zero, or an open end `[0]`
//!       whose start has the part),
//!   C = parts of P from the first (year > month > day) whose start and end differ; when none
//!       differs, `{day}` if P is all of year, month and day, else empty,
//!   delimiter part = the part of C that comes LAST in `order`.
//! Parts of C are written twice (start and end); the others are written once.
//!
//! DIVERGENCE FROM THE SPEC (the project follows citeproc-js):
//!   spec (specification.rst:861): the delimiter is drawn from the `cs:date-part` matching the
//!   largest date part that differs.
//!   citeproc-js (citeproc_commonjs.js:10190-10240): the delimiter is the `range-delimiter` of
//!   the part that completes the collapse, the last of `date_collapse_at` in display order, not
//!   the largest differing part. They agree when the largest differing part is also the last of
//!   C in display order (always for day-month-year; not for month-day-year, year-month-day,
//!   day-year-month and others). `delimiter_is_spec_part_or_a_later_one` proves the exact shape
//!   of the divergence.
use super::*;

const PARTS: [WhichDelim; 3] = [WhichDelim::Year, WhichDelim::Month, WhichDelim::Day];

fn idx(w: WhichDelim) -> usize {
    match w {
        WhichDelim::Year => 0,
        WhichDelim::Month => 1,
        WhichDelim::Day => 2,
    }
}

fn val(d: &Date, i: usize) -> u32 {
    match i {
        0 => d.year as u32,
        1 => d.month,
        _ => d.day,
    }
}

/// Reference C as a bitmask over (year, month, day), and P.
fn ref_sets(first: &Date, second: &Date, has: [bool; 3]) -> ([bool; 3], [bool; 3]) {
    let open = second.year == 0 && second.month == 0 && second.day == 0;
    let mut p = [false; 3];
    for i in 0..3 {
        p[i] = has[i] && (val(second, i) != 0 || (open && val(first, i) != 0));
    }
    let mut c = [false; 3];
    let mut found = false;
    for i in 0..3 {
        if p[i] && val(first, i) != val(second, i) {
            found = true;
        }
        c[i] = p[i] && found;
    }
    if !found && p[0] && p[1] && p[2] {
        c[2] = true;
    }
    (p, c)
}

/// Spec's part: largest differing part among P.
#[cfg(kani)]
fn spec_part(first: &Date, second: &Date, p: [bool; 3]) -> Option<usize> {
    (0..3).find(|&i| p[i] && val(first, i) != val(second, i))
}

/// The display order: `n` distinct parts. Returns the order and which parts are present.
#[cfg(kani)]
fn fixed_order(n: usize, a: usize, b: usize, c: usize) -> ([WhichDelim; 3], usize, [bool; 3]) {
    let order = [PARTS[a], PARTS[b], PARTS[c]];
    let mut has = [false; 3];
    for k in 0..n {
        has[idx(order[k])] = true;
    }
    (order, n, has)
}

#[cfg(kani)]
fn symbolic_dates() -> (Date, Date) {
    let mut ds = [Date::new(0, 0, 0), Date::new(0, 0, 0)];
    for d in ds.iter_mut() {
        d.year = kani::any();
        d.month = kani::any();
        d.day = kani::any();
        kani::assume((0..=3).contains(&d.year));
        kani::assume(d.month <= 12);
        kani::assume(d.day <= 31);
    }
    (ds[0], ds[1])
}

/// The loop of `plan_parts`: the first part in display order at which `collapse_ready` holds.
fn production_delimiter_part(
    collapse_at: &[WhichDelim],
    order: &[WhichDelim],
) -> Option<WhichDelim> {
    if collapse_at.is_empty() {
        return None;
    }
    let mut donesies = Vec::new();
    for &which in order {
        donesies.push(which);
        if collapse_ready(collapse_at, &donesies) {
            return Some(which);
        }
    }
    None
}

/// Both properties for one fixed display order `order[..n]` (distinct parts), all start and end
/// dates in the bound: years 0..=3 (0 absent; equal and differing values), months 0..=12, days
/// 0..=31, independently for start and end (so open ends, absent parts, equal and differing
/// parts).
///
/// 1. The set of repeated parts and the part supplying the range delimiter equal the reference
///    (JS behaviour), with no panic.
/// 2. The divergence from the spec is exactly this: with S the largest differing part (spec), the
///    delimiter part D is S or displayed after S; D is S for the display order day, month, year
///    (and its subsets).
#[cfg(kani)]
fn check_order(order: [WhichDelim; 3], n: usize, has: [bool; 3]) {
    let (first, second) = symbolic_dates();
    let got = collapse_parts(&first, &second, has);
    let (p, c) = ref_sets(&first, &second, has);
    let mut got_mask = [false; 3];
    for w in &got {
        got_mask[idx(*w)] = true;
    }
    assert_eq!(got_mask, c);
    assert!(got.len() <= 3);
    let want = (0..n).rev().map(|k| order[k]).find(|w| c[idx(*w)]);
    let d = production_delimiter_part(&got, &order[..n]);
    assert_eq!(d, want);
    assert_eq!(d.is_some(), got_mask.iter().any(|b| *b));
    if let Some(s) = spec_part(&first, &second, p) {
        let d = d.expect("a differing part always collapses");
        let pos = |w: WhichDelim| (0..n).find(|&k| order[k] == w).unwrap();
        assert!(pos(d) >= pos(PARTS[s]));
        let dmy_sorted = (0..n.saturating_sub(1)).all(|k| idx(order[k]) > idx(order[k + 1]));
        if dmy_sorted {
            assert_eq!(idx(d), s);
        }
    }
}

#[cfg(kani)]
macro_rules! order_harness {
    ($name:ident, $n:expr, $a:expr, $b:expr, $c:expr) => {
        #[kani::proof]
        #[kani::unwind(6)]
        fn $name() {
            let (order, n, has) = fixed_order($n, $a, $b, $c);
            check_order(order, n, has);
        }
    };
}
// indices: 0 year, 1 month, 2 day. Names list the display order.
#[cfg(kani)]
mod orders {
    use super::*;
    order_harness!(order_none, 0, 0, 1, 2);
    order_harness!(order_d, 1, 2, 1, 0);
    order_harness!(order_m, 1, 1, 0, 2);
    order_harness!(order_y, 1, 0, 1, 2);
    order_harness!(order_d_m, 2, 2, 1, 0);
    order_harness!(order_m_d, 2, 1, 2, 0);
    order_harness!(order_d_y, 2, 2, 0, 1);
    order_harness!(order_y_d, 2, 0, 2, 1);
    order_harness!(order_m_y, 2, 1, 0, 2);
    order_harness!(order_y_m, 2, 0, 1, 2);
    order_harness!(order_d_m_y, 3, 2, 1, 0);
    order_harness!(order_d_y_m, 3, 2, 0, 1);
    order_harness!(order_m_d_y, 3, 1, 2, 0);
    order_harness!(order_m_y_d, 3, 1, 0, 2);
    order_harness!(order_y_d_m, 3, 0, 2, 1);
    order_harness!(order_y_m_d, 3, 0, 1, 2);
}

#[cfg(test)]
mod reference_tests {
    use super::*;

    fn orders() -> Vec<Vec<WhichDelim>> {
        let mut v = vec![vec![]];
        for a in PARTS {
            v.push(vec![a]);
            for b in PARTS {
                if b == a {
                    continue;
                }
                v.push(vec![a, b]);
                for c in PARTS {
                    if c != a && c != b {
                        v.push(vec![a, b, c]);
                    }
                }
            }
        }
        v
    }

    #[test]
    fn production_core_equals_reference_on_a_sample() {
        let ys = [0, 1, 2];
        let ms = [0, 1, 2, 12];
        let ds = [0, 1, 2, 31];
        let mut dates = vec![];
        for &y in &ys {
            for &m in &ms {
                for &d in &ds {
                    dates.push(Date::new(y, m, d));
                }
            }
        }
        for order in orders() {
            let mut has = [false; 3];
            for w in &order {
                has[idx(*w)] = true;
            }
            for f in &dates {
                for s in &dates {
                    let got = collapse_parts(f, s, has);
                    let (_p, c) = ref_sets(f, s, has);
                    let mut mask = [false; 3];
                    for w in &got {
                        mask[idx(*w)] = true;
                    }
                    std::assert_eq!(mask, c, "f={:?} s={:?} has={:?} got={:?}", f, s, has, got);
                    let want = order.iter().rev().copied().find(|w| c[idx(*w)]);
                    std::assert_eq!(production_delimiter_part(&got, &order), want);
                }
            }
        }
    }
}
