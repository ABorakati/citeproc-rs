//! Executable model of the CSL 1.0.2 "Disambiguation" section, checked end-to-end against the
//! engine. The same model (plus SMT proofs about it) lives in
//! `scripts/formal_csl_disambiguation.py`; the ladder-level checks that need crate-private
//! items live in `crates/proc/src/disamb/spec_tests.rs`.
//!
//! Spec quotes (specification.rst, "Disambiguation"):
//!
//! * S1 "Four methods ... are always tried in the following order: 1. Expand names (adding
//!   initials or full given names) 2. Show more names 3. Render the cite with the
//!   `disambiguate` attribute of `cs:choose` conditions testing "true" 4. Add a year-suffix"
//! * S2 `year-suffix`: "This final disambiguation method is always successful. The assignment
//!   of year-suffixes follows the order of the bibliographies entries, and additional letters
//!   are used once "z" is reached".
//! * S3 `by-cite`: "Only ambiguous names in ambiguous cites are affected, and disambiguation
//!   stops after the first name that eliminates cite ambiguity."
//! * S4 `all-names`: "All rendered ambiguous names, in both ambiguous and unambiguous cites,
//!   are subject to disambiguation. ... Names that cannot be disambiguated remain in their
//!   original form."
//! * S5 `primary-name`: "As "all-names", but disambiguation is limited to the first name of
//!   each cite."
//! * S6 `disambiguate-add-names`: "names that would otherwise be hidden as a result of et-al
//!   abbreviation are added one by one to all members of a set of ambiguous cites, until no
//!   more cites in the set can be disambiguated by adding names."
//!
//! Everything is deterministic: random inputs come from a fixed-seed xorshift generator.

use crate::engine::{CiteInput, ClusterInput, Engine, OutputFormatKind};
use citeproc_io::output::markup::FormatOptions;
use citeproc_io::Reference;
use serde_json::{json, Value};

// ---------------------------------------------------------------------------------------------
// harness

#[derive(Clone, Debug)]
struct Person {
    family: &'static str,
    given: &'static str,
}

#[derive(Clone, Debug)]
struct Item {
    id: String,
    title: String,
    year: u32,
    authors: Vec<Person>,
}

impl Item {
    fn json(&self) -> Value {
        let authors: Vec<Value> = self
            .authors
            .iter()
            .map(|p| json!({ "family": p.family, "given": p.given }))
            .collect();
        json!({
            "id": self.id, "type": "article-journal", "title": self.title,
            "author": authors, "issued": { "date-parts": [[self.year]] }
        })
    }
}

#[derive(Clone, Debug)]
struct Cfg {
    add_names: bool,
    add_given: bool,
    rule: Option<&'static str>,
    year_suffix: bool,
    et_al_min: Option<u32>,
    et_al_use_first: u32,
    form: &'static str,
    initialize_with: Option<&'static str>,
    initialize: bool,
    /// Render `<if disambiguate="true"> title` after the year.
    disambiguate_cond: bool,
}

impl Default for Cfg {
    fn default() -> Self {
        Cfg {
            add_names: false,
            add_given: false,
            rule: None,
            year_suffix: false,
            et_al_min: None,
            et_al_use_first: 1,
            form: "short",
            initialize_with: Some("."),
            initialize: true,
            disambiguate_cond: false,
        }
    }
}

impl Cfg {
    fn style(&self) -> String {
        let mut cit = String::new();
        if self.add_names {
            cit += r#" disambiguate-add-names="true""#;
        }
        if self.add_given {
            cit += r#" disambiguate-add-givenname="true""#;
        }
        if let Some(r) = self.rule {
            cit += &format!(r#" givenname-disambiguation-rule="{}""#, r);
        }
        if self.year_suffix {
            cit += r#" disambiguate-add-year-suffix="true""#;
        }
        if let Some(m) = self.et_al_min {
            cit += &format!(
                r#" et-al-min="{}" et-al-use-first="{}""#,
                m, self.et_al_use_first
            );
        }
        let mut name = format!(r#"<name form="{}" delimiter=", ""#, self.form);
        if let Some(iw) = self.initialize_with {
            name += &format!(r#" initialize-with="{}""#, iw);
        }
        if !self.initialize {
            name += r#" initialize="false""#;
        }
        name += "/>";
        let cond = if self.disambiguate_cond {
            r#"<choose><if disambiguate="true"><text variable="title" prefix=" "/></if></choose>"#
        } else {
            ""
        };
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?><style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0"><info><title>t</title><id>t</id><updated>2020-01-01T00:00:00+00:00</updated></info><citation{cit}><layout delimiter="; "><group delimiter=" "><names variable="author">{name}</names><date variable="issued"><date-part name="year"/></date></group>{cond}</layout></citation><bibliography><sort><key variable="title"/></sort><layout><text variable="title"/></layout></bibliography></style>"#
        )
    }
}

/// Renders all items as one cluster, in the given order, and returns each cite's text.
fn render(cfg: &Cfg, items: &[Item]) -> Vec<String> {
    let mut engine = Engine::new(&cfg.style(), None, false, None).expect("style parses");
    engine.set_output_format(OutputFormatKind::Plain);
    engine.set_format_options(FormatOptions::test_suite());
    engine.update_items(
        items
            .iter()
            .map(|i| serde_json::from_value::<Reference>(i.json()).unwrap()),
    );
    let cites = items.iter().map(|i| CiteInput::new(i.id.clone())).collect();
    let cluster = ClusterInput::new(Some("c0".to_owned()), cites, 0);
    let out = engine.rebuild_processor_state(vec![cluster], None).unwrap();
    let text = out[0].2.trim().to_owned();
    let parts: Vec<String> = text.split("; ").map(|s| s.to_owned()).collect();
    assert_eq!(parts.len(), items.len(), "cite count: {:?}", text);
    // Optional differential-testing hook: `DISAMB_SPEC_DUMP=/path/file.jsonl cargo test ...`
    // appends one `{style, items, got}` line per render, which
    // `scripts/formal_csl_disambiguation.py --citeproc-js` replays through citeproc-js.
    if let Ok(path) = std::env::var("DISAMB_SPEC_DUMP") {
        use std::io::Write;
        let line = json!({
            "style": cfg.style(),
            "items": items.iter().map(|i| i.json()).collect::<Vec<_>>(),
            "got": parts,
        });
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        writeln!(f, "{}", line).unwrap();
    }
    parts
}

/// Fixed-seed xorshift64*; no dependency on `rand`.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self) -> bool {
        self.next() & 1 == 1
    }
}

// ---------------------------------------------------------------------------------------------
// spec model: name ladder

const GIVENS: &[&str] = &["John", "Jane", "Jack", "Mary", "John Paul", "Jim Peter"];
const FAMILIES: &[&str] = &["Doe", "Roe", "Poe"];

fn initials(given: &str, iw: &str) -> String {
    given
        .split(' ')
        .map(|g| format!("{}{}", g.chars().next().unwrap(), iw))
        .collect::<Vec<_>>()
        .join("")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    Short,
    Initials,
    Full,
}

/// Spec "Expansion of Individual Names", as the list of levels a name can occupy, in order.
/// `form_short`: the `<name form>`; `iw`: whether `initialize-with` is set;
/// `initialize`: its value. Returns (start level, reachable levels with `all-names`).
fn ladder(form_short: bool, iw: bool, initialize: bool) -> Vec<Level> {
    let init_active = iw && initialize;
    let mut v = vec![];
    if form_short {
        v.push(Level::Short);
    }
    if init_active {
        v.push(Level::Initials);
    }
    v.push(Level::Full);
    v
}

fn render_person(p: &Person, level: Level, iw: Option<&str>) -> String {
    match level {
        Level::Short => p.family.to_owned(),
        Level::Initials => format!("{} {}", initials(p.given, iw.unwrap()), p.family),
        Level::Full => format!("{} {}", p.given, p.family),
    }
}

/// Render a list of names in the test style (delimiter ", ", et-al contextual).
fn join_names(names: &[String], hidden: bool) -> String {
    let mut s = names.join(", ");
    if hidden {
        if names.len() >= 2 {
            s += ",";
        }
        s += " et al.";
    }
    s
}

// ---------------------------------------------------------------------------------------------
// random scenario generation

fn gen_items(rng: &mut Rng) -> Vec<Item> {
    let n = 2 + rng.below(4);
    // titles are a shuffled permutation of letters so that bib order != item order
    let mut letters: Vec<char> = ('a'..='h').collect();
    for i in (1..letters.len()).rev() {
        letters.swap(i, rng.below(i + 1));
    }
    (0..n)
        .map(|i| {
            let na = 1 + rng.below(3);
            let authors = (0..na)
                .map(|_| Person {
                    family: FAMILIES[rng.below(2)],
                    given: GIVENS[rng.below(GIVENS.len())],
                })
                .collect();
            Item {
                id: format!("i{}", i),
                title: format!("Title {}", letters[i]),
                year: 2000 + rng.below(2) as u32,
                authors,
            }
        })
        .collect()
}

fn gen_cfg(rng: &mut Rng) -> Cfg {
    Cfg {
        add_names: rng.chance(),
        add_given: rng.chance(),
        rule: [
            None,
            Some("all-names"),
            Some("all-names-with-initials"),
            Some("primary-name"),
            Some("primary-name-with-initials"),
            Some("by-cite"),
        ][rng.below(6)],
        year_suffix: false,
        et_al_min: if rng.chance() {
            Some(2 + rng.below(2) as u32)
        } else {
            None
        },
        et_al_use_first: 1,
        form: if rng.chance() { "short" } else { "long" },
        initialize_with: if rng.below(3) == 0 { None } else { Some(".") },
        initialize: rng.below(4) != 0,
        disambiguate_cond: false,
    }
}

fn strip_suffix(cite: &str) -> String {
    // year is the last digit run; the year-suffix is the lowercase run directly after it.
    let t = cite.trim_end_matches(|c: char| c.is_ascii_lowercase());
    t.to_owned()
}

// ---------------------------------------------------------------------------------------------
// P-S1/S2: year-suffix is the last step, always successful, never perturbs earlier steps

/// Property: (a) stripping year-suffixes from the output with `disambiguate-add-year-suffix`
/// yields exactly the output without it (steps 1-3 are unaffected by step 4); (b) with it on,
/// every cite of a different item is distinct (always successful); (c) suffix letters are
/// assigned in bibliography (title) order, from "a", within each group of cites that are
/// identical after steps 1-3; singletons get none.
#[test]
fn spec_year_suffix_is_last_step_and_follows_bibliography_order() {
    let mut rng = Rng(0x9E3779B97F4A7C15);
    let mut checked = 0;
    for _ in 0..400 {
        let items = gen_items(&mut rng);
        let mut cfg = gen_cfg(&mut rng);
        let base = render(&cfg, &items);
        cfg.year_suffix = true;
        let with = render(&cfg, &items);
        let ctx = format!(
            "cfg={:?}\nitems={:?}\nbase={:?}\nwith={:?}",
            cfg, items, base, with
        );

        // (a)
        let stripped: Vec<String> = with.iter().map(|c| strip_suffix(c)).collect();
        assert_eq!(stripped, base, "(a) suffix changed earlier steps\n{}", ctx);
        // (b)
        for i in 0..with.len() {
            for j in i + 1..with.len() {
                assert_ne!(with[i], with[j], "(b) cites still ambiguous\n{}", ctx);
            }
        }
        // (c)
        for i in 0..items.len() {
            let mut group: Vec<usize> = (0..items.len()).filter(|&j| base[j] == base[i]).collect();
            group.sort_by(|&a, &b| items[a].title.cmp(&items[b].title));
            let expected = if group.len() == 1 {
                base[i].clone()
            } else {
                let rank = group.iter().position(|&j| j == i).unwrap();
                format!("{}{}", base[i], (b'a' + rank as u8) as char)
            };
            assert_eq!(
                with[i], expected,
                "(c) suffix assignment for item {}\n{}",
                i, ctx
            );
        }
        checked += 1;
    }
    assert_eq!(checked, 400);
}

// ---------------------------------------------------------------------------------------------
// S4/S5: global name disambiguation grid (exhaustive)

/// Two cites that are *not* ambiguous (different years), each with a primary author (family
/// "Doe") and a secondary author (family "Roe"). For each pair of distinct persons sharing a
/// family we ask where the spec says each name ends up.
///
/// Spec model, per family pair (p, q), for a name element `(form, initialize-with, initialize)`
/// and rule R:
///  * eligible iff `disambiguate-add-givenname` and R != by-cite (names in unambiguous cites are
///    only touched by the non-by-cite rules) and (R is all-* or the name is the primary name);
///  * ladder = [start .. Full] per `ladder()`, truncated to start..=Initials for *-with-initials;
///  * if p == q (same person) nothing happens; else both go to the first ladder level where the
///    two render differently; if no level does, both stay at the start level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    /// engine intentionally follows citeproc-js: spec says "no disambiguation attempt"
    JsWithInitialsNoInitializeWith,
}

fn rule_flags(rule: Option<&str>) -> (bool, bool, bool) {
    // (all names, with-initials only, by-cite)
    match rule {
        None | Some("by-cite") => (true, false, true),
        Some("all-names") => (true, false, false),
        Some("all-names-with-initials") => (true, true, false),
        Some("primary-name") => (false, false, false),
        Some("primary-name-with-initials") => (false, true, false),
        _ => unreachable!(),
    }
}

/// Model: the level a name of a same-family pair ends at.
fn spec_pair_level(cfg: &Cfg, primary: bool, p: &Person, q: &Person) -> (Level, Option<Verdict>) {
    let start_short = cfg.form == "short";
    let iw = cfg.initialize_with.is_some();
    let lad = ladder(start_short, iw, cfg.initialize);
    let start = lad[0];
    let (all, with_init, by_cite) = rule_flags(cfg.rule);
    let eligible = cfg.add_given && !by_cite && (all || primary);
    if !eligible || p.given == q.given {
        return (start, None);
    }
    let mut verdict = None;
    let mut cand: Vec<Level> = lad.clone();
    if with_init {
        // spec: "No disambiguation attempt is made when initialize-with is not set or when
        // initialize is set to false." Otherwise only the short -> initials step (1a).
        if !(iw && cfg.initialize) {
            cand = vec![start];
            if start_short {
                verdict = Some(Verdict::JsWithInitialsNoInitializeWith);
            }
        } else {
            cand.retain(|l| *l <= Level::Initials);
        }
    }
    let r = |per: &Person, l: Level| render_person(per, l, cfg.initialize_with);
    for l in cand {
        if r(p, l) != r(q, l) {
            return (l, verdict);
        }
    }
    (start, verdict)
}

#[test]
fn spec_global_name_disambiguation_grid() {
    let doe = |g: &'static str| Person {
        family: "Doe",
        given: g,
    };
    let roe = |g: &'static str| Person {
        family: "Roe",
        given: g,
    };
    // same initials / different initials / same person, for primary and secondary families
    let pairs_doe = [
        (doe("John"), doe("Jane")),
        (doe("John"), doe("Mary")),
        (doe("John"), doe("John")),
    ];
    let pairs_roe = [
        (roe("Jack"), roe("Jim Peter")),
        (roe("Jack"), roe("Mary")),
        (roe("Jack"), roe("Jack")),
    ];
    let rules = [
        None,
        Some("by-cite"),
        Some("all-names"),
        Some("all-names-with-initials"),
        Some("primary-name"),
        Some("primary-name-with-initials"),
    ];
    let mut n = 0;
    let mut js_dev = 0;
    let mut mismatches = vec![];
    for rule in rules {
        for form in ["short", "long"] {
            for iw in [None, Some(".")] {
                for initialize in [true, false] {
                    for add_given in [true, false] {
                        for (pd, _) in pairs_doe.iter().enumerate() {
                            for (pr, _) in pairs_roe.iter().enumerate() {
                                let cfg = Cfg {
                                    add_given,
                                    rule,
                                    form,
                                    initialize_with: iw,
                                    initialize,
                                    ..Default::default()
                                };
                                let (d0, d1) = pairs_doe[pd].clone();
                                let (r0, r1) = pairs_roe[pr].clone();
                                let items = vec![
                                    Item {
                                        id: "a".into(),
                                        title: "A".into(),
                                        year: 2000,
                                        authors: vec![d0.clone(), r0.clone()],
                                    },
                                    Item {
                                        id: "b".into(),
                                        title: "B".into(),
                                        year: 2001,
                                        authors: vec![d1.clone(), r1.clone()],
                                    },
                                ];
                                let (ld0, v1) = spec_pair_level(&cfg, true, &d0, &d1);
                                let (lr0, v2) = spec_pair_level(&cfg, false, &r0, &r1);
                                let mut exp = vec![];
                                for (ip, (a, b, la, lb)) in
                                    [(&d0, &r0, ld0, lr0), (&d1, &r1, ld0, lr0)]
                                        .iter()
                                        .enumerate()
                                {
                                    let _ = ip;
                                    exp.push(format!(
                                        "{}, {} {}",
                                        render_person(a, *la, cfg.initialize_with),
                                        render_person(b, *lb, cfg.initialize_with),
                                        if ip == 0 { 2000 } else { 2001 }
                                    ));
                                }
                                let got = render(&cfg, &items);
                                n += 1;
                                let verdict = v1.or(v2);
                                if got != exp {
                                    if verdict.is_some() {
                                        js_dev += 1;
                                    } else {
                                        mismatches.push(format!(
                                            "{:?}\n  items={:?}\n  spec={:?}\n  got ={:?}",
                                            cfg,
                                            items
                                                .iter()
                                                .map(|i| i
                                                    .authors
                                                    .iter()
                                                    .map(|p| p.given)
                                                    .collect::<Vec<_>>())
                                                .collect::<Vec<_>>(),
                                            exp,
                                            got
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    eprintln!(
        "global name grid: {} cases, {} intentional js deviations",
        n, js_dev
    );
    assert!(
        mismatches.is_empty(),
        "{} unexpected mismatches:\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
}

// ---------------------------------------------------------------------------------------------
// S6: disambiguate-add-names

/// Model of method 2 for family-only names (`form="short"`), no given-name expansion.
/// Every item shows `use_first` names when it has >= `et_min` names (else all of them).
/// Each cite that matches more than one item then gets names added one by one ("added one by
/// one ... until no more cites in the set can be disambiguated by adding names"): with `b`
/// extra names, item j shows `min(k0_j + b, n_j)` names; the cite settles on the first `b`
/// where it matches exactly one item, else on the first `b` with the fewest matches (the
/// rollback in `NameIR::rollback`), stopping when every name is shown.
fn model_add_names(items: &[Item], et_min: Option<u32>, use_first: usize) -> Vec<String> {
    let n: Vec<usize> = items.iter().map(|i| i.authors.len()).collect();
    let k0: Vec<usize> = n
        .iter()
        .map(|&n| match et_min {
            Some(m) if n >= m as usize => use_first.min(n),
            _ => n,
        })
        .collect();
    let text = |i: usize, b: usize| -> String {
        let k = (k0[i] + b).min(n[i]);
        let names: Vec<String> = items[i].authors[..k]
            .iter()
            .map(|p| p.family.to_owned())
            .collect();
        format!("{} {}", join_names(&names, k < n[i]), items[i].year)
    };
    (0..items.len())
        .map(|i| {
            let matches = |b: usize| {
                (0..items.len())
                    .filter(|&j| text(j, b) == text(i, b))
                    .count()
            };
            let mut best_b = 0;
            let mut best = matches(0);
            let mut b = 0;
            while best > 1 && k0[i] + b < n[i] {
                b += 1;
                let m = matches(b);
                if m < best {
                    best = m;
                    best_b = b;
                }
            }
            text(i, best_b)
        })
        .collect()
}

#[test]
fn spec_add_names_matches_model() {
    let mut rng = Rng(0xDEADBEEFCAFEF00D);
    let mut changed = 0;
    let mut mismatches = vec![];
    for _ in 0..300 {
        let mut items = gen_items(&mut rng);
        // make names collide more: same first author family/given for all items
        for it in items.iter_mut() {
            it.authors[0] = Person {
                family: "Doe",
                given: "John",
            };
            it.year = 2000;
        }
        let et_min = 2 + rng.below(2) as u32;
        let cfg = Cfg {
            add_names: true,
            et_al_min: Some(et_min),
            et_al_use_first: 1,
            ..Default::default()
        };
        let got = render(&cfg, &items);
        let exp = model_add_names(&items, Some(et_min), 1);
        let none = render(
            &Cfg {
                add_names: false,
                ..cfg.clone()
            },
            &items,
        );
        if got != none {
            changed += 1;
        }
        if got != exp {
            mismatches.push(format!(
                "et_min={} authors={:?}\n  spec={:?}\n  got ={:?}",
                et_min,
                items
                    .iter()
                    .map(|i| i
                        .authors
                        .iter()
                        .map(|p| format!("{} {}", p.given, p.family))
                        .collect::<Vec<_>>())
                    .collect::<Vec<_>>(),
                exp,
                got
            ));
        }
    }
    eprintln!(
        "add-names: {} of 300 scenarios changed by the step; {} mismatches",
        changed,
        mismatches.len()
    );
    assert!(changed > 50, "scenario generator should exercise the step");
    assert!(
        mismatches.is_empty(),
        "{}",
        mismatches[..mismatches.len().min(8)].join("\n")
    );
}

// ---------------------------------------------------------------------------------------------
// S3: by-cite stops after the first name that eliminates cite ambiguity

/// Two cites in the same year, authors `[Doe_x, Roe_y]` each. Model for `by-cite` (the default
/// rule): go through the names left to right; for name `j`, find the first ladder level at which
/// the two cites differ given the earlier names' final levels and the later names at their start
/// level; if there is one, name `j` ends there and later names are untouched; if no level of
/// name `j` helps, it "remains in its original form" and we move on to the next name.
///
/// INTENTIONAL citeproc-js PARITY: without `disambiguate-add-names` citeproc-js never moves on
/// to the next name (`this.gname` only advances together with `names[gnameset]`,
/// citeproc_commonjs.js:24289-24297), so only the first name of each cite is ever expanded
/// (docs/citeproc-js-differences.md, "by-cite expands only the first name"). The model below
/// therefore only walks name 0.
#[test]
fn spec_by_cite_stops_after_first_name_that_disambiguates() {
    let doe = |g: &'static str| Person {
        family: "Doe",
        given: g,
    };
    let roe = |g: &'static str| Person {
        family: "Roe",
        given: g,
    };
    let pd = [
        (doe("John"), doe("Jane")),
        (doe("John"), doe("Mary")),
        (doe("John"), doe("John")),
    ];
    let pr = [
        (roe("Jack"), roe("Jim Peter")),
        (roe("Jack"), roe("Mary")),
        (roe("Jack"), roe("Jack")),
        (roe("Jack"), roe("Jill")), // same initials
    ];
    let mut n = 0;
    let mut bad = vec![];
    for rule in [None, Some("by-cite")] {
        for form in ["short", "long"] {
            for iw in [None, Some(".")] {
                for initialize in [true, false] {
                    for (d0, d1) in pd.iter() {
                        for (r0, r1) in pr.iter() {
                            let cfg = Cfg {
                                add_given: true,
                                rule,
                                form,
                                initialize_with: iw,
                                initialize,
                                ..Default::default()
                            };
                            let lad = ladder(form == "short", iw.is_some(), initialize);
                            let a = [d0, r0];
                            let b = [d1, r1];
                            let mut lv = [lad[0], lad[0]];
                            let r = |p: &Person, l: Level| render_person(p, l, iw);
                            let cite = |who: &[&Person; 2], lv: &[Level; 2]| {
                                format!("{}, {} 2000", r(who[0], lv[0]), r(who[1], lv[1]))
                            };
                            if cite(&a, &lv) != cite(&b, &lv) {
                                // starts ambiguous
                            }
                            let mut j = 0;
                            while j < 1 && cite(&a, &lv) == cite(&b, &lv) {
                                let mut found = None;
                                for &l in &lad {
                                    let mut t = lv;
                                    t[j] = l;
                                    if cite(&a, &t) != cite(&b, &t) {
                                        found = Some(l);
                                        break;
                                    }
                                }
                                if let Some(l) = found {
                                    lv[j] = l;
                                }
                                j += 1;
                            }
                            let items = vec![
                                Item {
                                    id: "a".into(),
                                    title: "A".into(),
                                    year: 2000,
                                    authors: vec![d0.clone(), r0.clone()],
                                },
                                Item {
                                    id: "b".into(),
                                    title: "B".into(),
                                    year: 2000,
                                    authors: vec![d1.clone(), r1.clone()],
                                },
                            ];
                            let exp = vec![cite(&a, &lv), cite(&b, &lv)];
                            let got = render(&cfg, &items);
                            n += 1;
                            if got != exp {
                                bad.push(format!(
                                    "{:?}\n  givens={:?}/{:?} {:?}/{:?}\n  spec={:?}\n  got ={:?}",
                                    cfg, d0.given, d1.given, r0.given, r1.given, exp, got
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    eprintln!("by-cite grid: {} cases, {} mismatches", n, bad.len());
    assert!(bad.is_empty(), "{}", bad[..bad.len().min(10)].join("\n"));
}

// ---------------------------------------------------------------------------------------------
// differential replay (used by scripts/formal_csl_disambiguation.py --citeproc-js)

/// `DISAMB_SPEC_REPLAY=in.jsonl DISAMB_SPEC_REPLAY_OUT=out.jsonl cargo test -p citeproc --lib
/// disamb_spec_tests::replay -- --ignored`: renders every `{style, items}` line (all items in
/// one plain-text cluster, in order) and writes `{"rs": [cite, ...]}` lines.
#[test]
#[ignore]
fn replay() {
    let (Ok(inp), Ok(outp)) = (
        std::env::var("DISAMB_SPEC_REPLAY"),
        std::env::var("DISAMB_SPEC_REPLAY_OUT"),
    ) else {
        return;
    };
    let mut out = String::new();
    for line in std::fs::read_to_string(inp)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
    {
        let v: Value = serde_json::from_str(line).unwrap();
        let style = v["style"].as_str().unwrap();
        let items = v["items"].as_array().unwrap();
        let mut engine = Engine::new(style, None, false, None).expect("style parses");
        engine.set_output_format(OutputFormatKind::Plain);
        engine.set_format_options(FormatOptions::test_suite());
        engine.update_items(
            items
                .iter()
                .map(|i| serde_json::from_value::<Reference>(i.clone()).unwrap()),
        );
        let cites = items
            .iter()
            .map(|i| CiteInput::new(i["id"].as_str().unwrap()))
            .collect();
        let cluster = ClusterInput::new(Some("c0".to_owned()), cites, 0);
        let res = engine.rebuild_processor_state(vec![cluster], None).unwrap();
        let parts: Vec<&str> = res[0].2.trim().split("; ").collect();
        out += &json!({ "rs": parts }).to_string();
        out.push('\n');
    }
    std::fs::write(outp, out).unwrap();
}

// ---------------------------------------------------------------------------------------------
// S1: step order (names -> more names -> `disambiguate="true"` -> year-suffix) and monotonicity

/// Method 3 comes after methods 1-2 and (spec) before method 4: a cite gets the
/// `<if disambiguate="true">` branch (here: the title) iff it is still ambiguous after names
/// have been expanded/added; since titles differ, no year-suffix is then needed.
///
/// INTENTIONAL citeproc-js PARITY (checked against citeproc_commonjs.js 1.4.61 / npm 2.4.63 with
/// `scripts/formal_csl_disambiguation.py --citeproc-js`): when `disambiguate-add-year-suffix` is
/// also on, the style's `disambiguate="true"` branch is *not* rendered for cites that the
/// year-suffix then separates; the output is identical to the same style with no
/// `disambiguate` branch. The spec's order (3 before 4) is therefore not observable together.
#[test]
fn spec_disambiguate_condition_runs_after_names_and_before_year_suffix() {
    let mut rng = Rng(0x1234_5678_9ABC_DEF1);
    let (mut with_title, mut without, mut js_parity) = (0, 0, 0);
    for _ in 0..300 {
        let mut items = gen_items(&mut rng);
        for it in items.iter_mut().filter(|_| rng.chance()) {
            it.authors.truncate(1);
            it.authors[0] = Person {
                family: "Doe",
                given: "John",
            };
            it.year = 2000;
        }
        let mut cfg = gen_cfg(&mut rng);
        cfg.year_suffix = rng.chance();
        let base = render(
            &Cfg {
                disambiguate_cond: false,
                year_suffix: false,
                ..cfg.clone()
            },
            &items,
        );
        cfg.disambiguate_cond = true;
        let got = render(&cfg, &items);
        if cfg.year_suffix {
            let no_cond = render(
                &Cfg {
                    disambiguate_cond: false,
                    ..cfg.clone()
                },
                &items,
            );
            assert_eq!(
                got, no_cond,
                "citeproc-js parity: year-suffix wins over disambiguate=\"true\"\n{:?}\n{:?}",
                cfg, items
            );
            js_parity += 1;
            continue;
        }
        for i in 0..items.len() {
            let ambiguous = (0..items.len()).any(|j| j != i && base[j] == base[i]);
            let exp = if ambiguous {
                with_title += 1;
                format!("{} {}", base[i], items[i].title)
            } else {
                without += 1;
                base[i].clone()
            };
            assert_eq!(
                got[i], exp,
                "item {} cfg={:?}\nitems={:?}\nbase={:?}\ngot={:?}",
                i, cfg, items, base, got
            );
        }
    }
    eprintln!("disambiguate=true: {} cites took the branch, {} did not, {} scenarios with year-suffix (js parity)", with_title, without, js_parity);
    assert!(with_title > 50 && without > 50, "generator coverage");
}

fn ambiguous_pairs(cites: &[String]) -> usize {
    let mut n = 0;
    for i in 0..cites.len() {
        for j in i + 1..cites.len() {
            if cites[i] == cites[j] {
                n += 1;
            }
        }
    }
    n
}

/// "Each step only runs if still ambiguous" / termination, observable form: switching on any
/// additional disambiguation method (add-names, add-givenname, `disambiguate` condition,
/// year-suffix) never makes the output *more* ambiguous, and never makes two cites that were
/// distinct without it identical. 16 flag subsets per scenario, all compared pairwise by
/// inclusion.
#[test]
fn spec_enabling_a_method_never_increases_ambiguity() {
    let mut rng = Rng(0x0BAD_C0DE_F00D_1234);
    let mut strictly_better = 0;
    for _ in 0..60 {
        let items = gen_items(&mut rng);
        let base_cfg = gen_cfg(&mut rng);
        let outs: Vec<Vec<String>> = (0..16u32)
            .map(|mask| {
                let mut c = base_cfg.clone();
                c.add_names = mask & 1 != 0;
                c.add_given = mask & 2 != 0;
                c.disambiguate_cond = mask & 4 != 0;
                c.year_suffix = mask & 8 != 0;
                render(&c, &items)
            })
            .collect();
        for a in 0..16usize {
            for b in 0..16usize {
                if a & b == a && a != b {
                    // b enables a superset of a's methods
                    let (pa, pb) = (ambiguous_pairs(&outs[a]), ambiguous_pairs(&outs[b]));
                    assert!(pb <= pa, "mask {:04b} -> {:04b}: {} -> {} ambiguous pairs\ncfg={:?}\nitems={:?}\n{:?}\n{:?}", a, b, pa, pb, base_cfg, items, outs[a], outs[b]);
                    if pb < pa {
                        strictly_better += 1;
                    }
                    for i in 0..items.len() {
                        for j in i + 1..items.len() {
                            if outs[a][i] != outs[a][j] {
                                assert_ne!(outs[b][i], outs[b][j], "mask {:04b} -> {:04b} re-merged items {} {}\ncfg={:?}\nitems={:?}\n{:?}\n{:?}", a, b, i, j, base_cfg, items, outs[a], outs[b]);
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(strictly_better > 100);
}

/// Regression tests for deviations found by this suite (fixed). Expected values are citeproc-js 1.4.61 (npm 2.4.63) output, which here also matches the spec
/// sentence "disambiguation stops after the first name that eliminates cite ambiguity".
fn by_cite_style(name: &str) -> Cfg {
    let _ = name;
    Cfg {
        add_given: true,
        rule: Some("by-cite"),
        ..Default::default()
    }
}

fn two_name_item(id: &str, d: &'static str, r: &'static str) -> Item {
    Item {
        id: id.into(),
        title: id.into(),
        year: 2000,
        authors: vec![
            Person {
                family: "Doe",
                given: d,
            },
            Person {
                family: "Roe",
                given: r,
            },
        ],
    }
}

#[test]
fn by_cite_stops_expanding_names_once_the_cite_is_disambiguated() {
    // form=short, initialize-with="."
    let cfg = by_cite_style("r1");
    let got = render(
        &cfg,
        &[
            two_name_item("a", "John", "Jack"),
            two_name_item("b", "Jane", "Jim Peter"),
        ],
    );
    assert_eq!(got, vec!["John Doe, Roe 2000", "Jane Doe, Roe 2000"]);
    // form=long: the first name needs its full given name, the second must stay "J. Roe"
    let cfg = Cfg {
        form: "long",
        ..by_cite_style("r2")
    };
    let got = render(
        &cfg,
        &[
            two_name_item("a", "John", "Jack"),
            two_name_item("b", "Jane", "Jill"),
        ],
    );
    assert_eq!(got, vec!["John Doe, J. Roe 2000", "Jane Doe, J. Roe 2000"]);
}

/// INTENTIONAL citeproc-js PARITY (citeproc_commonjs.js:24289-24297): without
/// `disambiguate-add-names`, `by-cite` never moves past the first name of a name set, so a clash
/// that only the second name could resolve is left alone (the CSL spec would expand it).
#[test]
fn by_cite_without_add_names_only_expands_the_first_name() {
    let cfg = Cfg {
        initialize_with: Some("."),
        ..by_cite_style("r3")
    };
    let got = render(
        &cfg,
        &[
            two_name_item("a", "John", "Jack"),
            two_name_item("b", "John", "Jim Peter"),
        ],
    );
    assert_eq!(got, vec!["Doe, Roe 2000", "Doe, Roe 2000"]);
}

/// INTENTIONAL citeproc-js PARITY (`incrementDisambig`, citeproc_commonjs.js:24273-24297): the
/// given names of the first name are raised before `disambiguate-add-names` shows another name,
/// so `Doe et al.` becomes `John Paul Doe et al.`, not `Doe, Roe, et al.` (verified against
/// npm citeproc 2.4.63).
#[test]
fn by_cite_expands_givennames_before_adding_names() {
    let cfg = Cfg {
        add_names: true,
        et_al_min: Some(3),
        et_al_use_first: 1,
        initialize_with: Some("."),
        ..by_cite_style("r4")
    };
    let item = |id: &str, g0: &'static str, g1: &'static str| Item {
        id: id.into(),
        title: id.into(),
        year: 2000,
        authors: vec![
            Person {
                family: "Doe",
                given: g0,
            },
            Person {
                family: "Roe",
                given: g1,
            },
            Person {
                family: "Doe",
                given: "Zed",
            },
        ],
    };
    let got = render(
        &cfg,
        &[
            item("a", "John Paul", "Mary"),
            item("b", "Jim Peter", "Mary"),
        ],
    );
    assert_eq!(
        got,
        vec!["John Paul Doe et al. 2000", "Jim Peter Doe et al. 2000"]
    );
}

/// INTENTIONAL citeproc-js PARITY for `*-with-initials` (`CSL.Registry.NameReg.evalname`,
/// citeproc_commonjs.js:23704-23722, and `_givenName`, :14078-14092):
///  * whether a name is expanded is decided from the *initials* of the family name's other
///    bearers, whatever `initialize` says; the expansion then renders level 1, which with
///    `initialize="false"` is the full given name (so `Doe, John` / `Doe, Jane` stay `Doe`,
///    but `Doe, John` / `Doe, Mary` become `John Doe` / `Mary Doe`);
///  * with `initialize-with` unset the rule still shows initials (`J Doe`), where the spec makes
///    no attempt.
#[test]
fn with_initials_rules_decide_by_initials() {
    let one = |id: &str, given: &'static str| Item {
        id: id.into(),
        title: id.into(),
        year: 2000,
        authors: vec![Person {
            family: "Doe",
            given,
        }],
    };
    for rule in ["all-names-with-initials", "primary-name-with-initials"] {
        let base = Cfg {
            add_given: true,
            rule: Some(rule),
            ..Default::default()
        };
        // initialize="false": same initials -> no expansion
        let cfg = Cfg {
            initialize_with: Some("."),
            initialize: false,
            ..base.clone()
        };
        assert_eq!(
            render(&cfg, &[one("a", "John"), one("b", "Jane")]),
            vec!["Doe 2000", "Doe 2000"],
            "{rule}"
        );
        // initialize="false": different initials -> full given names
        assert_eq!(
            render(&cfg, &[one("a", "John"), one("b", "Mary")]),
            vec!["John Doe 2000", "Mary Doe 2000"],
            "{rule}"
        );
        // initialize-with unset: initials without a terminator
        let cfg = Cfg {
            initialize_with: None,
            initialize: true,
            ..base.clone()
        };
        assert_eq!(
            render(&cfg, &[one("a", "John"), one("b", "Mary")]),
            vec!["J Doe 2000", "M Doe 2000"],
            "{rule}"
        );
        assert_eq!(
            render(&cfg, &[one("a", "John"), one("b", "Jane")]),
            vec!["Doe 2000", "Doe 2000"],
            "{rule}"
        );
    }
}

/// Regression: an item whose names share one family name (`[Roe, Jim Peter], [Roe, John]`)
/// had its first name excluded from global name disambiguation under every rule, because the
/// `primary-name` APA hack (`all_same_family_name`) was applied to all of them.
#[test]
fn all_names_with_initials_expands_the_first_of_several_same_family_names() {
    let cfg = Cfg {
        add_given: true,
        rule: Some("all-names-with-initials"),
        initialize_with: Some("."),
        ..Default::default()
    };
    let items = [Item {
        id: "a".into(),
        title: "a".into(),
        year: 2001,
        authors: vec![
            Person {
                family: "Roe",
                given: "Jim Peter",
            },
            Person {
                family: "Roe",
                given: "John",
            },
        ],
    }];
    assert_eq!(render(&cfg, &items), vec!["J.P. Roe, J. Roe 2001"]);
}

/// S2: "additional letters are used once "z" is reached ("z", "aa", "ab", ..., "az", "ba", etc.)".
/// 750 identical cites (> 26 + 26*26 = 702, so "zz" -> "aaa" is crossed), bibliography order
/// = title order, which differs from input order (items are fed in reverse).
#[test]
fn spec_year_suffix_sequence_past_z() {
    fn expected(n: usize) -> String {
        // independent bijective base-26 odometer: a..z, aa..zz, aaa..
        let mut len = 1;
        let mut left = n;
        while left >= 26usize.pow(len) {
            left -= 26usize.pow(len);
            len += 1;
        }
        (0..len)
            .rev()
            .map(|d| (b'a' + ((left / 26usize.pow(d)) % 26) as u8) as char)
            .collect()
    }
    let total = 750;
    let items: Vec<Item> = (0..total)
        .rev()
        .map(|i| Item {
            id: format!("i{}", i),
            title: format!("T{:04}", i),
            year: 2000,
            authors: vec![Person {
                family: "Doe",
                given: "John",
            }],
        })
        .collect();
    let cfg = Cfg {
        year_suffix: true,
        ..Default::default()
    };
    let got = render(&cfg, &items);
    for (pos, item) in items.iter().enumerate() {
        let rank: usize = item.id[1..].parse().unwrap();
        assert_eq!(
            got[pos],
            format!("Doe 2000{}", expected(rank)),
            "item {}",
            item.id
        );
    }
}
