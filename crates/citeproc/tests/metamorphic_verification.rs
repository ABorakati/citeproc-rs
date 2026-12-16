//! Stateful SplitMix64 metamorphic oracle and multi-threaded read-stress tests
//! for `citeproc::Processor`.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use citeproc::io::output::markup::FormatOptions;
use citeproc::io::{Cite, DateOrRange, Locator, Locators, Name, NumberLike, PersonName, Reference};
use citeproc::prelude::*;
use citeproc::csl::variables::*;
use citeproc::csl::{Atom, CslType, FnvHashMap, LocatorType};

// ---------------------------------------------------------------------------
// Deterministic SplitMix64 PRNG (zero external dependencies)
// ---------------------------------------------------------------------------

struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn next_usize(&mut self, upper: usize) -> usize {
        if upper == 0 {
            return 0;
        }
        (self.next_u64() % (upper as u64)) as usize
    }

    fn next_bool(&mut self) -> bool {
        (self.next_u64() & 1) == 1
    }
}

// ---------------------------------------------------------------------------
// 5 diverse inline CSL styles
// ---------------------------------------------------------------------------

const STYLE_AUTHOR_DATE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info>
    <title>Metamorphic Author-Date</title>
    <id>http://example.org/styles/meta-author-date</id>
    <updated>2026-01-01T00:00:00+00:00</updated>
  </info>
  <macro name="author-short">
    <names variable="author">
      <name form="short" and="symbol" delimiter=", " initialize-with=". "/>
      <substitute>
        <names variable="editor"/>
        <text variable="title" form="short"/>
      </substitute>
    </names>
  </macro>
  <macro name="author-bib">
    <names variable="author">
      <name name-as-sort-order="all" and="symbol" sort-separator=", " initialize-with=". " delimiter=", " delimiter-precedes-last="always"/>
      <substitute>
        <names variable="editor"/>
        <text variable="title"/>
      </substitute>
    </names>
  </macro>
  <macro name="issued-year">
    <date variable="issued">
      <date-part name="year"/>
    </date>
  </macro>
  <citation et-al-min="3" et-al-use-first="1" disambiguate-add-names="true" disambiguate-add-givenname="true" disambiguate-add-year-suffix="true" givenname-disambiguation-rule="primary-name-with-initials" collapse="year">
    <sort>
      <key macro="author-short"/>
      <key macro="issued-year"/>
    </sort>
    <layout prefix="(" suffix=")" delimiter="; ">
      <group delimiter=", ">
        <text macro="author-short"/>
        <text macro="issued-year"/>
        <group delimiter=" ">
          <label variable="locator" form="short"/>
          <text variable="locator"/>
        </group>
      </group>
    </layout>
  </citation>
  <bibliography hanging-indent="true" et-al-min="8" et-al-use-first="6">
    <sort>
      <key macro="author-bib"/>
      <key macro="issued-year"/>
      <key variable="title"/>
    </sort>
    <layout suffix=".">
      <group delimiter=". ">
        <text macro="author-bib"/>
        <text macro="issued-year" prefix="(" suffix=")"/>
        <text variable="title"/>
        <text variable="page" prefix="pp. "/>
      </group>
    </layout>
  </bibliography>
</style>"#;

const STYLE_NOTE_HUMANITIES: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
  <info>
    <title>Metamorphic Humanities Note</title>
    <id>http://example.org/styles/meta-note-humanities</id>
    <updated>2026-01-01T00:00:00+00:00</updated>
  </info>
  <macro name="author-full">
    <names variable="author">
      <name and="text" delimiter=", "/>
      <substitute>
        <text variable="title"/>
      </substitute>
    </names>
  </macro>
  <macro name="author-short">
    <names variable="author">
      <name form="short" and="text" delimiter=", "/>
      <substitute>
        <text variable="title" form="short"/>
      </substitute>
    </names>
  </macro>
  <macro name="author-bib">
    <names variable="author">
      <name name-as-sort-order="first" and="text" sort-separator=", " delimiter=", "/>
      <substitute>
        <text variable="title"/>
      </substitute>
    </names>
  </macro>
  <macro name="issued-year">
    <date variable="issued">
      <date-part name="year"/>
    </date>
  </macro>
  <citation near-note-distance="3" et-al-min="4" et-al-use-first="1" disambiguate-add-names="true" disambiguate-add-givenname="true" givenname-disambiguation-rule="by-cite">
    <layout suffix="." delimiter="; ">
      <choose>
        <if position="ibid-with-locator">
          <group delimiter=", ">
            <text term="ibid" text-case="capitalize-first"/>
            <text variable="locator"/>
          </group>
        </if>
        <else-if position="ibid">
          <text term="ibid" text-case="capitalize-first"/>
        </else-if>
        <else-if position="near-note">
          <group delimiter=", ">
            <text macro="author-short"/>
            <choose>
              <if disambiguate="true">
                <text variable="title" form="short" quotes="true"/>
              </if>
            </choose>
            <text variable="first-reference-note-number" prefix="(n " suffix=")"/>
            <text variable="locator"/>
          </group>
        </else-if>
        <else-if position="subsequent">
          <group delimiter=", ">
            <text macro="author-short"/>
            <text variable="title" form="short" quotes="true"/>
            <text variable="locator"/>
          </group>
        </else-if>
        <else>
          <group delimiter=", ">
            <text macro="author-full"/>
            <text variable="title" quotes="true"/>
            <text macro="issued-year" prefix="(" suffix=")"/>
            <text variable="page" prefix="pp. "/>
            <text variable="locator"/>
          </group>
        </else>
      </choose>
    </layout>
  </citation>
  <bibliography subsequent-author-substitute="———" subsequent-author-substitute-rule="complete-all">
    <sort>
      <key macro="author-bib"/>
      <key macro="issued-year"/>
      <key variable="title"/>
    </sort>
    <layout suffix=".">
      <group delimiter=". ">
        <text macro="author-bib"/>
        <text variable="title" quotes="true"/>
        <text macro="issued-year"/>
      </group>
    </layout>
  </bibliography>
</style>"#;

const STYLE_ALPHA_LABEL: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info>
    <title>Metamorphic Alpha Citation-Label</title>
    <id>http://example.org/styles/meta-alpha-label</id>
    <updated>2026-01-01T00:00:00+00:00</updated>
  </info>
  <citation disambiguate-add-year-suffix="true">
    <layout prefix="[" suffix="]" delimiter="; ">
      <group delimiter=", ">
        <text variable="citation-label"/>
        <text variable="locator" prefix="p. "/>
      </group>
    </layout>
  </citation>
  <bibliography second-field-align="flush">
    <sort>
      <key variable="citation-label"/>
      <key variable="title"/>
    </sort>
    <layout suffix=".">
      <text variable="citation-label" prefix="[" suffix="]"/>
      <group delimiter=". ">
        <names variable="author">
          <name name-as-sort-order="first" sort-separator=", " delimiter=", "/>
        </names>
        <text variable="title"/>
        <date variable="issued">
          <date-part name="year"/>
        </date>
      </group>
    </layout>
  </bibliography>
</style>"#;

const STYLE_NUMERIC: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info>
    <title>Metamorphic Numeric</title>
    <id>http://example.org/styles/meta-numeric</id>
    <updated>2026-01-01T00:00:00+00:00</updated>
  </info>
  <citation collapse="citation-number">
    <sort>
      <key variable="citation-number"/>
    </sort>
    <layout prefix="[" suffix="]" delimiter=", ">
      <group delimiter=", ">
        <text variable="citation-number"/>
        <text variable="locator" prefix="p. "/>
      </group>
    </layout>
  </citation>
  <bibliography second-field-align="flush">
    <layout suffix=".">
      <text variable="citation-number" prefix="[" suffix="]"/>
      <group delimiter=". ">
        <names variable="author">
          <name name-as-sort-order="all" sort-separator=" " initialize-with="" delimiter=", "/>
        </names>
        <text variable="title"/>
        <date variable="issued">
          <date-part name="year"/>
        </date>
      </group>
    </layout>
  </bibliography>
</style>"#;

const STYLE_RTF_AUTHOR_DATE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info>
    <title>Metamorphic RTF Author-Date + SAS</title>
    <id>http://example.org/styles/meta-rtf-ad</id>
    <updated>2026-01-01T00:00:00+00:00</updated>
  </info>
  <macro name="author-short">
    <names variable="author">
      <name form="short" and="text" delimiter=", " initialize-with=". "/>
      <substitute>
        <text variable="title" form="short"/>
      </substitute>
    </names>
  </macro>
  <macro name="author-bib">
    <names variable="author">
      <name name-as-sort-order="first" and="text" sort-separator=", " delimiter=", "/>
      <substitute>
        <text variable="title"/>
      </substitute>
    </names>
  </macro>
  <macro name="issued-year">
    <date variable="issued">
      <date-part name="year"/>
    </date>
  </macro>
  <citation et-al-min="3" et-al-use-first="1" disambiguate-add-names="true" disambiguate-add-givenname="true" disambiguate-add-year-suffix="true" givenname-disambiguation-rule="by-cite" collapse="year-suffix">
    <sort>
      <key macro="author-short"/>
      <key macro="issued-year"/>
    </sort>
    <layout prefix="(" suffix=")" delimiter="; ">
      <group delimiter=", ">
        <group delimiter=" ">
          <text macro="author-short"/>
          <text macro="issued-year"/>
        </group>
        <text variable="locator"/>
      </group>
    </layout>
  </citation>
  <bibliography subsequent-author-substitute="---" subsequent-author-substitute-rule="complete-all">
    <sort>
      <key macro="author-bib"/>
      <key macro="issued-year"/>
      <key variable="title"/>
    </sort>
    <layout suffix=".">
      <group delimiter=". ">
        <text macro="author-bib"/>
        <text macro="issued-year"/>
        <text variable="title" font-style="italic"/>
        <text variable="page"/>
      </group>
    </layout>
  </bibliography>
</style>"#;

#[derive(Clone, Copy)]
struct StyleConfig {
    name: &'static str,
    xml: &'static str,
    is_note: bool,
    format: SupportedFormat,
}

const STYLE_CONFIGS: &[StyleConfig] = &[
    StyleConfig {
        name: "author-date-collapse-year",
        xml: STYLE_AUTHOR_DATE,
        is_note: false,
        format: SupportedFormat::Html,
    },
    StyleConfig {
        name: "humanities-note-ibid-near-sas",
        xml: STYLE_NOTE_HUMANITIES,
        is_note: true,
        format: SupportedFormat::Html,
    },
    StyleConfig {
        name: "alpha-citation-label",
        xml: STYLE_ALPHA_LABEL,
        is_note: false,
        format: SupportedFormat::Plain,
    },
    StyleConfig {
        name: "numeric-collapse",
        xml: STYLE_NUMERIC,
        is_note: false,
        format: SupportedFormat::Html,
    },
    StyleConfig {
        name: "rtf-author-date-sas",
        xml: STYLE_RTF_AUTHOR_DATE,
        is_note: false,
        format: SupportedFormat::Rtf,
    },
];

// ---------------------------------------------------------------------------
// Reference & Cluster generators
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct ClusterSpec {
    id: String,
    cites: Vec<Cite<Markup>>,
    note: Option<u32>,
}

fn random_person(rng: &mut SplitMix64) -> Name {
    const FAMILIES: &[&str] = &[
        "Smith", "Brown", "Dijk", "Cruz", "Garcia", "Müller", "Patel", "Tanaka",
    ];
    const GIVENS: &[&str] = &[
        "Alice",
        "Aaron",
        "Benjamin",
        "A.",
        "A. B.",
        "Jean-Luc",
        "Maria",
        "Elena",
    ];
    let family = FAMILIES[rng.next_usize(FAMILIES.len())];
    let given = GIVENS[rng.next_usize(GIVENS.len())];
    let mode = rng.next_usize(5);
    match mode {
        0 => Name::Person(PersonName {
            family: Some(family.into()),
            given: Some(given.into()),
            non_dropping_particle: Some("van".into()),
            is_latin_cyrillic: true,
            ..Default::default()
        }),
        1 => Name::Person(PersonName {
            family: Some(family.into()),
            given: Some(given.into()),
            dropping_particle: Some("de la".into()),
            is_latin_cyrillic: true,
            ..Default::default()
        }),
        2 => Name::Person(PersonName::from_family_given(
            format!("van {family}"),
            given,
        )),
        3 => Name::Person(PersonName::from_family_given(
            format!("de la {family}"),
            given,
        )),
        _ => Name::Person(PersonName {
            family: Some(family.into()),
            given: Some(given.into()),
            is_latin_cyrillic: true,
            ..Default::default()
        }),
    }
}

fn random_reference(rng: &mut SplitMix64, id: &str) -> Reference {
    const TITLES: &[&str] = &[
        "On <i>In Vivo</i> Metaphors &amp; Citations",
        "Notes on <i>Quixotic</i> Syntax in {RTF}",
        "A Study of <sc>Small Caps</sc> and \"Quotes\"",
        "Comparative Analysis: Part II",
        "Empirical Validation of <i>Incremental</i> Rules",
        "Zonal Morphology — A Survey",
        "<i>Homo Sapiens</i> and Modern Law",
        "French Punctuation : A Guide ; Really ?",
    ];
    const SHORT_TITLES: &[&str] = &[
        "<i>In Vivo</i>",
        "<i>Quixotic</i>",
        "Small Caps",
        "Part II",
        "Incremental",
        "Survey",
        "<i>H. Sapiens</i>",
        "Guide",
    ];
    const RAW_DATES: &[&str] = &[
        "2020",
        "2021",
        "2022",
        "2020-05-15",
        "2021-03",
        "Spring 2020",
        "ca. 2019",
        "2019/2021",
    ];
    const PAGES: &[&str] = &["12-34", "45-52", "101-118", "1-9", "e42", "300-315"];

    let mut r = Reference::empty(Atom::from(id), CslType::ArticleJournal);
    let n_authors = match rng.next_usize(10) {
        0 => 0, // occasional anonymous entry for <substitute>
        1..=5 => 1,
        6..=8 => 2,
        _ => 4, // multi-author for et-al + add-names disambiguation
    };
    if n_authors > 0 {
        let authors: Vec<Name> = (0..n_authors).map(|_| random_person(rng)).collect();
        r.name.insert(NameVariable::Author, authors);
    }

    let t_idx = rng.next_usize(TITLES.len());
    let serial = rng.next_u64() % 1000;
    r.ordinary
        .insert(Variable::Title, format!("{} #{serial}", TITLES[t_idx]).into());
    r.ordinary.insert(
        Variable::TitleShort,
        format!("{} #{serial}", SHORT_TITLES[t_idx]).into(),
    );
    r.ordinary
        .insert(Variable::ContainerTitle, "Journal of Metamorphic Tests".into());

    let d_str = RAW_DATES[rng.next_usize(RAW_DATES.len())];
    r.date
        .insert(DateVariable::Issued, DateOrRange::parse_raw(d_str));

    if rng.next_bool() {
        let page = PAGES[rng.next_usize(PAGES.len())];
        r.number
            .insert(NumberVariable::Page, NumberLike::Str(page.into()));
    }
    r
}

fn random_cite(rng: &mut SplitMix64, ref_ids: &[String]) -> Cite<Markup> {
    let rid = &ref_ids[rng.next_usize(ref_ids.len())];
    let mut c = Cite::basic(rid);
    if rng.next_bool() {
        let page = 1 + rng.next_usize(250);
        let loc_str = if rng.next_bool() {
            format!("{page}")
        } else {
            format!("{page}-{}", page + 1 + rng.next_usize(12))
        };
        c.locators = Some(Locators::Single(Locator {
            loc_type: LocatorType::Page,
            locator: NumberLike::Str(loc_str.into()),
        }));
    }
    c
}

fn random_cites(rng: &mut SplitMix64, ref_ids: &[String]) -> Vec<Cite<Markup>> {
    if ref_ids.is_empty() {
        return Vec::new();
    }
    let count = 1 + rng.next_usize(3);
    (0..count).map(|_| random_cite(rng, ref_ids)).collect()
}

// ---------------------------------------------------------------------------
// Incremental Client Mirror + Cold Oracle Verification
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ClientMirror {
    clusters: FnvHashMap<ClusterId, Arc<SmartString>>,
    bib_entries: FnvHashMap<Atom, Arc<SmartString>>,
    bib_order: Vec<Atom>,
}

impl ClientMirror {
    fn apply(&mut self, summary: UpdateSummary) {
        for (cid, text) in summary.clusters {
            self.clusters.insert(cid, text);
        }
        if let Some(bib) = summary.bibliography {
            for (id, val) in bib.updated_entries {
                let normalized = if val.is_empty() {
                    Arc::new(SmartString::from(
                        "[CSL STYLE ERROR: reference with no printed form.]",
                    ))
                } else {
                    val
                };
                self.bib_entries.insert(id, normalized);
            }
            if let Some(order) = bib.entry_ids {
                self.bib_order = order;
                let keep: HashSet<&Atom> = self.bib_order.iter().collect();
                self.bib_entries.retain(|k, _| keep.contains(k));
            }
        }
    }

    fn remove_cluster(&mut self, cid: ClusterId) {
        self.clusters.remove(&cid);
    }

    fn assert_matches_processor(&self, label: &str, proc: &Processor, specs: &[ClusterSpec]) {
        let all_clusters = proc.all_clusters();
        assert_eq!(
            self.clusters.len(),
            all_clusters.len(),
            "{label}: mirror cluster count {} != processor {}",
            self.clusters.len(),
            all_clusters.len()
        );
        for spec in specs {
            let cid = proc.cluster_id(&spec.id);
            let m = self
                .clusters
                .get(&cid)
                .unwrap_or_else(|| panic!("{}: mirror missing cluster {}", label, spec.id));
            let p = all_clusters
                .get(&cid)
                .unwrap_or_else(|| panic!("{}: proc missing cluster {}", label, spec.id));
            assert_eq!(
                m.as_str(),
                p.as_str(),
                "{label}: mirror cluster {} diverged from proc.all_clusters()",
                spec.id
            );
        }

        let bib = proc.get_bibliography();
        assert_eq!(
            self.bib_order.len(),
            bib.len(),
            "{label}: mirror bib_order len {} != proc {}",
            self.bib_order.len(),
            bib.len()
        );
        for (idx, (mid, entry)) in self.bib_order.iter().zip(bib.iter()).enumerate() {
            assert_eq!(mid, &entry.id, "{label}: bib id/order mismatch at {idx}");
            let mval = self
                .bib_entries
                .get(mid)
                .unwrap_or_else(|| panic!("{}: mirror missing bib entry {}", label, mid));
            assert_eq!(
                mval.as_str(),
                entry.value.as_str(),
                "{label}: mirror bib value mismatch for {mid}"
            );
        }
    }
}

fn sync_order(proc: &mut Processor, specs: &[ClusterSpec]) {
    let order: Vec<ClusterPosition> = specs
        .iter()
        .map(|s| {
            let cid = proc.cluster_id(&s.id);
            match s.note {
                Some(n) => ClusterPosition::note(cid, n),
                None => ClusterPosition::in_text(cid),
            }
        })
        .collect();
    proc.set_cluster_order(&order).unwrap();
}

fn renumber_notes(rng: &mut SplitMix64, specs: &mut [ClusterSpec], is_note: bool) {
    if !is_note {
        for s in specs.iter_mut() {
            s.note = None;
        }
        return;
    }
    let mut n = 1u32;
    for (idx, s) in specs.iter_mut().enumerate() {
        if idx > 0 && rng.next_usize(6) != 0 {
            n += 1;
        }
        s.note = Some(n);
    }
}

fn build_cold(
    cfg: StyleConfig,
    refs: &BTreeMap<String, Reference>,
    specs: &[ClusterSpec],
) -> Processor {
    let mut p = Processor::new(InitOptions {
        style: cfg.xml,
        format: cfg.format,
        format_options: FormatOptions::default(),
        ..Default::default()
    })
    .unwrap();
    p.reset_references(refs.values().cloned().collect());
    for s in specs {
        let cid = p.cluster_id(&s.id);
        p.insert_cluster(Cluster::new(cid, s.cites.clone(), None));
    }
    sync_order(&mut p, specs);
    let _ = p.batched_updates();
    p
}

fn assert_matches_cold(
    label: &str,
    cfg: StyleConfig,
    inc: &Processor,
    refs: &BTreeMap<String, Reference>,
    specs: &[ClusterSpec],
) {
    let cold = build_cold(cfg, refs, specs);
    let inc_map = inc.all_clusters_str();
    let cold_map = cold.all_clusters_str();
    assert_eq!(
        inc_map.len(),
        cold_map.len(),
        "{label}: cluster count inc={} vs cold={}",
        inc_map.len(),
        cold_map.len()
    );
    for (cid_str, cold_val) in &cold_map {
        let inc_val = inc_map
            .get(cid_str)
            .unwrap_or_else(|| panic!("{}: incremental missing cluster {}", label, cid_str));
        assert_eq!(
            inc_val.as_str(),
            cold_val.as_str(),
            "{label}: cluster {cid_str} incremental vs cold mismatch"
        );
    }

    let inc_bib = inc.get_bibliography();
    let cold_bib = cold.get_bibliography();
    assert_eq!(
        inc_bib.len(),
        cold_bib.len(),
        "{label}: bib length inc={} vs cold={}",
        inc_bib.len(),
        cold_bib.len()
    );
    for (idx, (ib, cb)) in inc_bib.iter().zip(cold_bib.iter()).enumerate() {
        assert_eq!(
            ib.id, cb.id,
            "{label}: bib entry id/order mismatch at {idx}"
        );
        assert_eq!(
            ib.value.as_str(),
            cb.value.as_str(),
            "{label}: bib entry {} value mismatch",
            cb.id
        );
    }

    assert_eq!(
        inc.get_bibliography_meta().map(|m| m.max_offset),
        cold.get_bibliography_meta().map(|m| m.max_offset),
        "{label}: bibliography max_offset mismatch"
    );
}

// ---------------------------------------------------------------------------
// Test 1: 60 random multi-step editing sessions x 12 steps = 720 transitions
// ---------------------------------------------------------------------------

#[test]
fn metamorphic_60_sessions_720_transitions_match_cold_oracle() {
    const SESSIONS_PER_STYLE: usize = 12;
    const STEPS_PER_SESSION: usize = 12;

    let mut total_transitions = 0usize;
    let mut rng = SplitMix64::new(0xA11C_E5EC_7200_2026);

    for (style_idx, &cfg) in STYLE_CONFIGS.iter().enumerate() {
        for local_session in 0..SESSIONS_PER_STYLE {
            let session_id = style_idx * SESSIONS_PER_STYLE + local_session;
            let mut refs: BTreeMap<String, Reference> = BTreeMap::new();
            let mut ref_seq = 0usize;
            for _ in 0..7 {
                let id = format!("r-{session_id}-{ref_seq}");
                ref_seq += 1;
                refs.insert(id.clone(), random_reference(&mut rng, &id));
            }

            let mut cluster_seq = 0usize;
            let mut specs: Vec<ClusterSpec> = Vec::new();
            let ref_ids: Vec<String> = refs.keys().cloned().collect();
            for _ in 0..6 {
                let cid_str = format!("c-{session_id}-{cluster_seq}");
                cluster_seq += 1;
                specs.push(ClusterSpec {
                    id: cid_str,
                    cites: random_cites(&mut rng, &ref_ids),
                    note: None,
                });
            }
            renumber_notes(&mut rng, &mut specs, cfg.is_note);

            let mut inc = Processor::new(InitOptions {
                style: cfg.xml,
                format: cfg.format,
                format_options: FormatOptions::default(),
                ..Default::default()
            })
            .unwrap();
            inc.reset_references(refs.values().cloned().collect());
            for s in &specs {
                let cid = inc.cluster_id(&s.id);
                inc.insert_cluster(Cluster::new(cid, s.cites.clone(), None));
            }
            sync_order(&mut inc, &specs);

            let mut mirror = ClientMirror::default();
            mirror.apply(inc.batched_updates());
            mirror.assert_matches_processor(
                &format!("session={session_id} ({}) init", cfg.name),
                &inc,
                &specs,
            );
            assert_matches_cold(
                &format!("session={session_id} ({}) init", cfg.name),
                cfg,
                &inc,
                &refs,
                &specs,
            );

            for step in 0..STEPS_PER_SESSION {
                total_transitions += 1;
                let op = rng.next_usize(6);
                let ref_ids: Vec<String> = refs.keys().cloned().collect();

                match op {
                    // Op 0: insert brand-new colliding reference (and optionally cite it)
                    0 => {
                        let new_id = format!("r-{session_id}-{ref_seq}");
                        ref_seq += 1;
                        let refr = random_reference(&mut rng, &new_id);
                        refs.insert(new_id.clone(), refr.clone());
                        inc.insert_reference(refr);
                        if !specs.is_empty() && rng.next_bool() {
                            let target = rng.next_usize(specs.len());
                            let mut cites = specs[target].cites.clone();
                            cites.push(Cite::basic(&new_id));
                            specs[target].cites = cites.clone();
                            let cid = inc.cluster_id(&specs[target].id);
                            inc.insert_cites(cid, &cites);
                        }
                    }
                    // Op 1: update existing reference (authors/particles/title/date/pages)
                    1 if !ref_ids.is_empty() => {
                        let id = ref_ids[rng.next_usize(ref_ids.len())].clone();
                        let updated = random_reference(&mut rng, &id);
                        refs.insert(id, updated.clone());
                        inc.insert_reference(updated);
                    }
                    // Op 2: remove_reference (only if > 2 refs remain)
                    2 if ref_ids.len() > 2 => {
                        let cited: HashSet<String> = specs
                            .iter()
                            .flat_map(|s| s.cites.iter().map(|c| c.ref_id.to_string()))
                            .collect();
                        let victim = ref_ids
                            .iter()
                            .find(|id| !cited.contains(id.as_str()))
                            .cloned()
                            .unwrap_or_else(|| ref_ids[rng.next_usize(ref_ids.len())].clone());
                        refs.remove(&victim);
                        inc.remove_reference(Atom::from(victim.as_str()));
                    }
                    // Op 3: insert_cites on an existing cluster (or add cluster at position 0)
                    3 if !ref_ids.is_empty() => {
                        if specs.is_empty() || rng.next_bool() {
                            let new_cid_str = format!("c-{session_id}-{cluster_seq}");
                            cluster_seq += 1;
                            let new_cites = random_cites(&mut rng, &ref_ids);
                            let cid = inc.cluster_id(&new_cid_str);
                            inc.insert_cites(cid, &new_cites);
                            let insert_at = if specs.is_empty() || rng.next_bool() {
                                0 // position 0 insert
                            } else {
                                rng.next_usize(specs.len() + 1)
                            };
                            specs.insert(
                                insert_at,
                                ClusterSpec {
                                    id: new_cid_str,
                                    cites: new_cites,
                                    note: None,
                                },
                            );
                            renumber_notes(&mut rng, &mut specs, cfg.is_note);
                            sync_order(&mut inc, &specs);
                        } else {
                            let idx = rng.next_usize(specs.len());
                            let new_cites = random_cites(&mut rng, &ref_ids);
                            specs[idx].cites = new_cites.clone();
                            let cid = inc.cluster_id(&specs[idx].id);
                            inc.insert_cites(cid, &new_cites);
                        }
                    }
                    // Op 4: set_cluster_order (shuffle / swap / delete cluster + note shuffling)
                    4 if specs.len() >= 2 => {
                        if specs.len() > 3 && rng.next_usize(3) == 0 {
                            let rm_idx = rng.next_usize(specs.len());
                            let removed = specs.remove(rm_idx);
                            let rm_cid = inc.cluster_id(&removed.id);
                            inc.remove_cluster(rm_cid);
                            mirror.remove_cluster(rm_cid);
                        } else {
                            // Fisher-Yates shuffle on cluster order
                            for i in (1..specs.len()).rev() {
                                let j = rng.next_usize(i + 1);
                                specs.swap(i, j);
                            }
                        }
                        renumber_notes(&mut rng, &mut specs, cfg.is_note);
                        sync_order(&mut inc, &specs);
                    }
                    // Op 5 (or fallback): preview_citation_cluster (must emit 0 delta on batched_updates)
                    _ => {
                        if !ref_ids.is_empty() && !specs.is_empty() {
                            let pc = PreviewCluster::new(random_cites(&mut rng, &ref_ids), None);
                            let preview_res = if rng.next_bool() {
                                let target_cid = inc.cluster_id(&specs[rng.next_usize(specs.len())].id);
                                inc.preview_citation_cluster(
                                    pc,
                                    PreviewPosition::ReplaceCluster(target_cid),
                                    None,
                                )
                            } else {
                                let insert_pos = rng.next_usize(specs.len() + 1);
                                let mut positions = Vec::with_capacity(specs.len() + 1);
                                let mut note_counter = 1u32;
                                for idx in 0..=specs.len() {
                                    if idx == insert_pos {
                                        positions.push(ClusterPosition {
                                            id: None,
                                            note: if cfg.is_note {
                                                Some(note_counter)
                                            } else {
                                                None
                                            },
                                        });
                                        note_counter += 1;
                                    }
                                    if idx < specs.len() {
                                        let cid = inc.cluster_id(&specs[idx].id);
                                        positions.push(ClusterPosition {
                                            id: Some(cid),
                                            note: if cfg.is_note {
                                                let n = note_counter;
                                                note_counter += 1;
                                                Some(n)
                                            } else {
                                                None
                                            },
                                        });
                                    }
                                }
                                inc.preview_citation_cluster(
                                    pc,
                                    PreviewPosition::MarkWithZero(&positions),
                                    Some(cfg.format),
                                )
                            };
                            let rendered = preview_res.unwrap();
                            assert!(
                                !rendered.is_empty(),
                                "session={} step={}: preview returned empty",
                                session_id,
                                step
                            );
                            let post_preview = inc.batched_updates();
                            assert!(
                                post_preview.clusters.is_empty(),
                                "session={} step={}: preview leaked cluster delta: {:?}",
                                session_id,
                                step,
                                post_preview.clusters
                            );
                            assert!(
                                post_preview.bibliography.is_none(),
                                "session={} step={}: preview leaked bibliography delta",
                                session_id,
                                step
                            );
                        }
                    }
                }

                // Every step: verify incremental batched_updates() mirror matches all_clusters() + get_bibliography()
                let delta = inc.batched_updates();
                mirror.apply(delta);
                let step_label = format!("session={session_id} ({}) step={step}", cfg.name);
                mirror.assert_matches_processor(&step_label, &inc, &specs);

                // Every 3rd step (0-based: 2, 5, 8, 11 -> covers 3rd, 6th, 9th, and final 12th step)
                if (step + 1) % 3 == 0 || step + 1 == STEPS_PER_SESSION {
                    assert_matches_cold(&step_label, cfg, &inc, &refs, &specs);
                }
            }
        }
    }

    assert_eq!(total_transitions, 720);
}

// ---------------------------------------------------------------------------
// Test 2: Multi-threaded Arc<Processor> read stress test (4 OS threads, >24 clusters/items)
// ---------------------------------------------------------------------------

#[test]
fn multithreaded_arc_processor_read_stress_matches_cold_oracle() {
    let mut rng = SplitMix64::new(0xC0CC_0047_2026_0004);

    for &cfg in STYLE_CONFIGS {
        let mut refs: BTreeMap<String, Reference> = BTreeMap::new();
        let mut ref_ids = Vec::with_capacity(32);
        for i in 0..32usize {
            let id = format!("mt-ref-{i:02}");
            refs.insert(id.clone(), random_reference(&mut rng, &id));
            ref_ids.push(id);
        }

        let mut specs = Vec::with_capacity(32);
        for c in 0..32usize {
            let cites = match c % 4 {
                0 => vec![
                    Cite::basic(&ref_ids[c]),
                    Cite::basic(&ref_ids[(c + 1) % ref_ids.len()]),
                ],
                1 => {
                    // immediate repeat for ibid/near-note coverage
                    let prev = &ref_ids[c - 1];
                    let mut cite = Cite::basic(prev);
                    cite.locators = Some(Locators::Single(Locator {
                        loc_type: LocatorType::Page,
                        locator: NumberLike::Str(format!("{}", 10 + c).into()),
                    }));
                    vec![cite]
                }
                _ => vec![Cite::basic(&ref_ids[c])],
            };
            specs.push(ClusterSpec {
                id: format!("mt-cl-{c:02}"),
                cites,
                note: if cfg.is_note { Some((c + 1) as u32) } else { None },
            });
        }

        let mut proc = Processor::new(InitOptions {
            style: cfg.xml,
            format: cfg.format,
            format_options: FormatOptions::default(),
            ..Default::default()
        })
        .unwrap();
        proc.reset_references(refs.values().cloned().collect());
        for s in &specs {
            let cid = proc.cluster_id(&s.id);
            proc.insert_cluster(Cluster::new(cid, s.cites.clone(), None));
        }
        sync_order(&mut proc, &specs);

        let shared = Arc::new(proc);
        let handles: Vec<_> = (0..4usize)
            .map(|tid| {
                let p = Arc::clone(&shared);
                let specs = specs.clone();
                let ref_ids = ref_ids.clone();
                std::thread::spawn(move || {
                    let all_map = p.all_clusters();
                    assert_eq!(all_map.len(), specs.len());
                    let all_str = p.all_clusters_str();
                    assert_eq!(all_str.len(), specs.len());

                    let mut clusters_out = Vec::with_capacity(specs.len());
                    // Offset start index per thread so threads interleave across clusters differently
                    for k in 0..specs.len() {
                        let idx = (k + tid * 7) % specs.len();
                        let s = &specs[idx];
                        let cid = p.cluster_id(&s.id);
                        let via_id = p.get_cluster(cid).unwrap();
                        let via_str = p.get_cluster_str(&s.id).unwrap();
                        assert_eq!(via_id.as_str(), via_str.as_str());
                        assert_eq!(all_map[&cid].as_str(), via_id.as_str());
                        assert_eq!(all_str[s.id.as_str()].as_str(), via_id.as_str());
                        clusters_out.push((s.id.clone(), via_id.to_string()));
                    }
                    clusters_out.sort();

                    // Also read individual bibliography items & full bibliography
                    for k in 0..ref_ids.len() {
                        let rid = &ref_ids[(k + tid * 5) % ref_ids.len()];
                        let _ = p.get_bib_item(Atom::from(rid.as_str()));
                    }
                    let bib: Vec<(String, String)> = p
                        .get_bibliography()
                        .into_iter()
                        .map(|e| (e.id.to_string(), e.value.to_string()))
                        .collect();
                    let max_offset = p.get_bibliography_meta().map(|m| m.max_offset);
                    (clusters_out, bib, max_offset)
                })
            })
            .collect();

        let cold = build_cold(cfg, &refs, &specs);
        let mut expected_clusters: Vec<(String, String)> = cold
            .all_clusters_str()
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        expected_clusters.sort();
        let expected_bib: Vec<(String, String)> = cold
            .get_bibliography()
            .into_iter()
            .map(|e| (e.id.to_string(), e.value.to_string()))
            .collect();
        let expected_offset = cold.get_bibliography_meta().map(|m| m.max_offset);

        for (tid, h) in handles.into_iter().enumerate() {
            let (got_clusters, got_bib, got_offset) = h.join().unwrap();
            assert_eq!(
                got_clusters, expected_clusters,
                "{}: thread {tid} clusters mismatch",
                cfg.name
            );
            assert_eq!(
                got_bib, expected_bib,
                "{}: thread {tid} bibliography mismatch",
                cfg.name
            );
            assert_eq!(
                got_offset, expected_offset,
                "{}: thread {tid} max_offset mismatch",
                cfg.name
            );
        }
    }
}
