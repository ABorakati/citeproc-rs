// Part 3 of the cite-position lattice verification: `db::cite_positions`.
//
// NOT a Kani proof. `cite_positions` reads clusters, cites and the style through the salsa
// `IrDatabase` (interned ids, `Arc<Cite>`, hash maps, `dyn` calls), which is outside what CBMC
// can unwind usefully. Extracting a "pure core" would mean copying production code into the
// harness, which the verification rules forbid. So this file is a `cfg(test)` EXHAUSTIVE
// ENUMERATION through a real `MockProcessor`: every document in a bounded universe is run
// through the real `cite_positions` and compared with an independent reference written from
// CSL 1.0.2 (spec L1506-1545, L1745-1752) plus the citeproc-js semantics listed below.
//
// Universe (all combinations are enumerated, none sampled):
//   refs {a, b}; locators {none, "1", "2"} (same/different/absent);
//   2-cluster documents: each cluster has 1..=2 cites over (ref x locator) = 6 options;
//   3-cluster documents: (1..=2 cites, refs only) and (1 cite, refs x {none,"1"} locators);
//   numberings: note->note gaps 0 (same note, `IntraNote::Multi`), 1, 2, 3, in-text->in-text,
//   note->in-text, in-text->note (and the 3-cluster analogues);
//   near-note-distance in {0, 1, 2}; style tracks position (frnn on) and does not (frnn off).
//
// Bound / not covered: <= 3 clusters, <= 2 cites per cluster, 2 refs, no `OutsideFlow` clusters,
// no non-monotonic note numbering reset (api_cite.js:368-373), no author-only/suppress-author
// cites, no `salsa` incremental re-evaluation (each document is a fresh input set).
//
// citeproc-js semantics encoded by the reference (divergences from the spec text):
//   * near-note and far-note are NOT in CSL 1.0.2 text of position; near-note is spec'd
//     (L1536, L1749) but far-note = subsequent && !near-note is citeproc-js (attributes.js);
//     an ibid is also near-note when the notes are within near-note-distance.
//   * in-text cites (noteIndex == 0) are never far-note, every non-first in-text cite is near-note
//     (api_cite.js:7603).
//   * first-reference-note-number is only computed when the style tests position
//     (`Style::tracks_position`), and is suppressed when the cite is in the same note as the first.
//   * a cite whose predecessor has a locator and which has none is plain "subsequent"
//     (spec L1533-1534), i.e. near/far-note by distance, not ibid.

use super::*;
use crate::test::MockProcessor;
use citeproc_io::{Locator, Locators, NumberLike};
use csl::LocatorType;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Num {
    /// note number, and Some(index) if several clusters share the note
    Note(u32, Option<u32>),
    InText(u32),
}
impl Num {
    fn is_note(self) -> bool {
        matches!(self, Num::Note(..))
    }
    fn note(self) -> u32 {
        match self {
            Num::Note(n, _) => n,
            _ => unreachable!(),
        }
    }
}

/// (ref index, locator: 0 none / 1 "1" / 2 "2")
type CiteSpec = (u8, u8);
type Doc = Vec<(Num, Vec<CiteSpec>)>;

fn ref_name(r: u8) -> &'static str {
    ["a", "b"][r as usize]
}

fn style_text(nnd: u32, tracks: bool) -> String {
    let test = if tracks {
        r#"<choose><if position="first"><text value=""/></if></choose>"#
    } else {
        ""
    };
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
  <citation near-note-distance="{}"><layout delimiter="; "><text variable="title"/>{}</layout></citation>
</style>"#,
        nnd, test
    )
}

// -------------------------------------------------------------------------------------------
// Independent reference (spec + citeproc-js), a whole-history scan rather than the engine's
// incremental state machine.
// -------------------------------------------------------------------------------------------
fn reference(doc: &Doc, nnd: u32, tracks: bool) -> Vec<Vec<(Position, Option<u32>)>> {
    let mut out = Vec::new();
    for (ci, (num, cites)) in doc.iter().enumerate() {
        let mut row = Vec::new();
        for (j, &(r, loc)) in cites.iter().enumerate() {
            // earlier cites of the same stream (note vs in-text), in document order
            let mut earlier: Vec<(usize, usize, Num, CiteSpec)> = Vec::new();
            for (cj, (n2, cs2)) in doc.iter().enumerate().take(ci + 1) {
                if n2.is_note() != num.is_note() {
                    continue;
                }
                for (k, &c2) in cs2.iter().enumerate() {
                    if cj < ci || k < j {
                        earlier.push((cj, k, *n2, c2));
                    }
                }
            }
            let same_ref: Vec<_> = earlier.iter().filter(|e| e.3 .0 == r).collect();
            if same_ref.is_empty() {
                row.push((Position::First, None));
                continue;
            }
            // --- is the cite eligible to be ibid? (spec L1514-1524) ---
            // returns (prev cite spec, near)
            let mut ibid_prev: Option<(CiteSpec, bool)> = None;
            if j > 0 {
                // (a) immediately follows a cite of the same item within the same citation
                if cites[j - 1].0 == r {
                    ibid_prev = Some((cites[j - 1], true));
                }
            } else if let Some(&(pcj, _, _, _)) = earlier.iter().rev().find(|e| e.0 < ci) {
                // (b) first cite of the citation; previous citation (same stream)
                let (pnum, pcites) = &doc[pcj];
                match (num, pnum) {
                    (Num::InText(_), Num::InText(_)) => {
                        if pcites.last().unwrap().0 == r {
                            // citeproc-js quirk (api_cite.js: `citations[j-1].sortedItems[0][1]`):
                            // the ref identity is the LAST cite of the previous citation but the
                            // locator is compared against its FIRST cite.
                            ibid_prev = Some((pcites[0], true));
                        }
                    }
                    (Num::Note(n, _), Num::Note(pn, _)) => {
                        if *n == *pn {
                            // same note: previous citation's last cite (citeproc-js case 2 take 2)
                            if pcites.last().unwrap().0 == r {
                                ibid_prev = Some((pcites[0], true)); // same js quirk as in-text
                            }
                        } else if *n == pn + 1 {
                            // consecutive notes: the previous citation is the only citation in its
                            // note and consists of a single cite of the same item (spec L1521,
                            // citeproc-js `citationsInNote[prevNote] === 1`).
                            let in_prev_note = doc
                                .iter()
                                .filter(|(x, _)| x.is_note() && x.note() == *pn)
                                .count();
                            if in_prev_note == 1 && pcites.len() == 1 && pcites[0].0 == r {
                                ibid_prev = Some((pcites[0], 1 <= nnd));
                            }
                        }
                    }
                    _ => unreachable!(),
                }
            }
            // --- last cite of this ref in the stream, for the near-note distance ---
            let last = *same_ref.last().unwrap();
            let near_by_distance = match num {
                Num::InText(_) => true, // citeproc-js: every non-first in-text cite is near-note
                Num::Note(n, _) => n - last.2.note() <= nnd,
            };
            let pos = match ibid_prev {
                Some((p, near)) => {
                    let (pl, cl) = (p.1, loc);
                    // spec L1526-1534
                    let kind = if pl == 0 && cl == 0 {
                        Some(false) // ibid
                    } else if pl == 0 && cl != 0 {
                        Some(true) // ibid-with-locator
                    } else if pl != 0 && cl == 0 {
                        None // only "subsequent"
                    } else if pl == cl {
                        Some(false)
                    } else {
                        Some(true)
                    };
                    match (kind, near) {
                        (Some(false), false) => Position::Ibid,
                        (Some(false), true) => Position::IbidNear,
                        (Some(true), false) => Position::IbidWithLocator,
                        (Some(true), true) => Position::IbidWithLocatorNear,
                        (None, _) => {
                            if near_by_distance {
                                Position::NearNote
                            } else {
                                Position::FarNote
                            }
                        }
                    }
                }
                None => {
                    if near_by_distance {
                        Position::NearNote
                    } else {
                        Position::FarNote
                    }
                }
            };
            let frnn = match num {
                Num::InText(_) => None,
                Num::Note(n, _) => {
                    let first_n = same_ref[0].2.note();
                    if tracks && *n != first_n {
                        Some(first_n)
                    } else {
                        None
                    }
                }
            };
            row.push((pos, frnn));
        }
        out.push(row);
    }
    out
}

fn locators_of(l: u8) -> Option<Locators> {
    if l == 0 {
        None
    } else {
        Some(Locators::Single(Locator {
            locator: NumberLike::Str(if l == 1 { "1" } else { "2" }.into()),
            loc_type: LocatorType::Page,
        }))
    }
}

fn run_engine(db: &mut MockProcessor, doc: &Doc) -> Vec<Vec<(Position, Option<u32>)>> {
    let mut clusters = Vec::new();
    for (i, (num, cites)) in doc.iter().enumerate() {
        let cn = match num {
            Num::Note(n, None) => ClusterNumber::Note(IntraNote::Single(*n)),
            Num::Note(n, Some(k)) => ClusterNumber::Note(IntraNote::Multi(*n, *k)),
            Num::InText(k) => ClusterNumber::InText(*k),
        };
        let cs = cites
            .iter()
            .map(|&(r, l)| {
                let mut c = Cite::basic(ref_name(r));
                c.locators = locators_of(l);
                c
            })
            .collect();
        clusters.push((ClusterId::new(i as u32 + 1), cn, cs));
    }
    db.init_clusters(clusters);
    db.set_clusters_ordered(Arc::new(
        (1..=doc.len() as u32).map(ClusterId::new).collect(),
    ));
    let poss = db.cite_positions();
    (1..=doc.len() as u32)
        .map(|c| {
            db.cluster_cites(ClusterId::new(c))
                .iter()
                .map(|id| poss[id])
                .collect()
        })
        .collect()
}

fn numberings(n: usize) -> Vec<Vec<Num>> {
    // each numbering: kinds + note gaps. gap 0 => shared note (Multi), else Single.
    let mut out: Vec<Vec<Num>> = Vec::new();
    // all-note, gaps in 0..=3
    let gaps: Vec<Vec<u32>> = if n == 2 {
        (0..=3).map(|g| vec![g]).collect()
    } else {
        (0..=3)
            .flat_map(|g1| (0..=3).map(move |g2| vec![g1, g2]))
            .collect()
    };
    for gs in gaps {
        let mut notes = vec![1u32];
        for g in &gs {
            notes.push(notes.last().unwrap() + g);
        }
        let nums = notes
            .iter()
            .enumerate()
            .map(|(i, &nn)| {
                let shared = notes.iter().filter(|&&x| x == nn).count() > 1;
                if shared {
                    let idx = notes[..=i].iter().filter(|&&x| x == nn).count() as u32;
                    Num::Note(nn, Some(idx))
                } else {
                    Num::Note(nn, None)
                }
            })
            .collect();
        out.push(nums);
    }
    // all in-text
    out.push((0..n as u32).map(|i| Num::InText(i + 1)).collect());
    // mixed
    if n == 2 {
        out.push(vec![Num::Note(1, None), Num::InText(1)]);
        out.push(vec![Num::InText(1), Num::Note(1, None)]);
    } else {
        out.push(vec![Num::Note(1, None), Num::Note(2, None), Num::InText(1)]);
        out.push(vec![Num::InText(1), Num::Note(1, None), Num::Note(2, None)]);
        out.push(vec![Num::Note(1, None), Num::InText(1), Num::Note(2, None)]);
    }
    out
}

fn cluster_options(max_cites: usize, locs: &[u8]) -> Vec<Vec<CiteSpec>> {
    let singles: Vec<CiteSpec> = (0..2u8)
        .flat_map(|r| locs.iter().map(move |&l| (r, l)))
        .collect();
    let mut out: Vec<Vec<CiteSpec>> = singles.iter().map(|&c| vec![c]).collect();
    if max_cites >= 2 {
        for &a in &singles {
            for &b in &singles {
                out.push(vec![a, b]);
            }
        }
    }
    out
}

/// The part of the universe where the engine is expected to agree with citeproc-js:
///  * every citation but the last has exactly one cite, and
///  * a note shared by two citations is not directly followed by the next note number.
/// Outside it, the engine diverges from citeproc-js (see the KNOWN-FAILING tests below).
fn in_agreeing_domain(doc: &Doc) -> bool {
    let n = doc.len();
    if doc.iter().take(n - 1).any(|(_, cs)| cs.len() != 1) {
        return false;
    }
    for (num, _) in doc {
        if let Num::Note(k, _) = num {
            let shared = doc
                .iter()
                .filter(|(x, _)| matches!(x, Num::Note(m, _) if m == k))
                .count()
                > 1;
            let next = doc
                .iter()
                .any(|(x, _)| matches!(x, Num::Note(m, _) if *m == k + 1));
            if shared && next {
                return false;
            }
        }
    }
    true
}

fn enumerate(n: usize, max_cites: usize, locs: &[u8], agreeing_only: bool) -> (usize, Vec<String>) {
    let opts = cluster_options(max_cites, locs);
    let nums = numberings(n);
    let mut checked = 0usize;
    let mut mismatches = 0usize;
    let mut diffs: Vec<String> = Vec::new();
    let mut dbs: Vec<(u32, bool, MockProcessor)> = Vec::new();
    for nnd in 0..=2u32 {
        for tracks in [true, false] {
            let mut db = MockProcessor::new();
            db.set_style_text(&style_text(nnd, tracks));
            db.insert_references(vec![
                {
                    let mut r = citeproc_io::Reference::empty("a".into(), csl::CslType::Book);
                    r.ordinary.insert(csl::Variable::Title, "A".into());
                    r
                },
                {
                    let mut r = citeproc_io::Reference::empty("b".into(), csl::CslType::Book);
                    r.ordinary.insert(csl::Variable::Title, "B".into());
                    r
                },
            ]);
            dbs.push((nnd, tracks, db));
        }
    }
    let total = opts.len().pow(n as u32);
    for idx in 0..total {
        let mut sel = Vec::new();
        let mut t = idx;
        for _ in 0..n {
            sel.push(opts[t % opts.len()].clone());
            t /= opts.len();
        }
        for numbering in &nums {
            let doc: Doc = numbering.iter().cloned().zip(sel.iter().cloned()).collect();
            if agreeing_only && !in_agreeing_domain(&doc) {
                continue;
            }
            for (nnd, tracks, db) in dbs.iter_mut() {
                let want = reference(&doc, *nnd, *tracks);
                let got = run_engine(db, &doc);
                checked += 1;
                if want != got {
                    mismatches += 1;
                }
                if want != got && diffs.len() < 12 {
                    diffs.push(format!(
                        "nnd={} tracks={} doc={:?}\n   want {:?}\n   got  {:?}",
                        nnd, tracks, doc, want, got
                    ));
                }
            }
        }
    }
    eprintln!("  scenarios {} mismatching {}", checked, mismatches);
    (checked, diffs)
}

const KNOWN: &str = "KNOWN-FAILING: engine ibids when the previous citation has several cites / the previous \
note holds several cites (citeproc-js: no ibid, api_cite.js:7469 `citationsInNote === 1` counts items; \
and compares the locator against the FIRST cite of the previous citation, api_cite.js:7500)";

#[test]
fn exhaustive_cite_positions_two_clusters() {
    let (n, diffs) = enumerate(2, 2, &[0, 1, 2], true);
    eprintln!("two-cluster scenarios checked: {}", n);
    assert!(
        diffs.is_empty(),
        "{} shown:\n{}",
        diffs.len(),
        diffs.join("\n")
    );
}

#[test]
fn exhaustive_cite_positions_three_clusters_refs_only() {
    let (n, diffs) = enumerate(3, 2, &[0], true);
    eprintln!("three-cluster (refs only) scenarios checked: {}", n);
    assert!(
        diffs.is_empty(),
        "{} shown:\n{}",
        diffs.len(),
        diffs.join("\n")
    );
}

#[test]
fn exhaustive_cite_positions_three_clusters_single_cite_locators() {
    let (n, diffs) = enumerate(3, 1, &[0, 1], true);
    eprintln!(
        "three-cluster (single cite, locators) scenarios checked: {}",
        n
    );
    assert!(
        diffs.is_empty(),
        "{} shown:\n{}",
        diffs.len(),
        diffs.join("\n")
    );
}

#[test]
fn exhaustive_cite_positions_full_domain() {
    let _ = KNOWN;
    for (n, m, l) in [
        (2usize, 2usize, &[0u8, 1, 2][..]),
        (3, 2, &[0][..]),
        (3, 1, &[0, 1][..]),
    ] {
        let (_, diffs) = enumerate(n, m, l, false);
        assert!(diffs.is_empty(), "{}\n{}", KNOWN, diffs.join("\n"));
    }
}
