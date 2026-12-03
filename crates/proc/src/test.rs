use crate::prelude::*;
use citeproc_db::{
    CiteData, ClusterId, ClusterNumber, LocaleFetcher, PredefinedLocales, StyleDatabase,
};
use citeproc_io::{output::markup::Markup, Cite, Reference};

use csl::Style;
use fnv::FnvHashSet;
use std::sync::Arc;

#[allow(dead_code)]
pub fn with_test_style<T>(s: &str, f: impl Fn(Style) -> T) -> T {
    let sty = Style::parse_for_test(
        &format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
{}"#,
            s
        ),
        None,
    )
    .unwrap();
    f(sty)
}

pub fn test_style_layout(s: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
    <style class="note" version="1.0.1">
        <citation>
            <layout>
                {}
            </layout>
        </citation>
    </style>
"#,
        s
    )
}

pub fn with_test_citation<T>(mut f: impl FnMut(Style) -> T, s: &str) -> T {
    let sty = Style::parse_for_test(&test_style_layout(s), None).unwrap();
    f(sty)
}

#[allow(clippy::large_enum_variant)]
#[salsa::database(
    citeproc_db::StyleDatabaseStorage,
    citeproc_db::LocaleDatabaseStorage,
    citeproc_db::CiteDatabaseStorage,
    crate::db::IrDatabaseStorage
)]
pub struct MockProcessor {
    storage: salsa::Storage<Self>,
    fetcher: Arc<dyn LocaleFetcher>,
    formatter: Markup,
}

impl salsa::Database for MockProcessor {}

impl ImplementationDetails for MockProcessor {
    fn get_formatter(&self) -> Markup {
        self.formatter.clone()
    }
    fn lookup_cluster_id(&self, _symbol: ClusterId) -> Option<SmartString> {
        None
    }
}

impl citeproc_db::HasFetcher for MockProcessor {
    fn get_fetcher(&self) -> Arc<dyn LocaleFetcher> {
        self.fetcher.clone()
    }
}

impl MockProcessor {
    pub fn rtf() -> Self {
        let mut new = Self::new();
        new.formatter = Markup::rtf();
        new
    }
    pub fn new() -> Self {
        let fetcher = Arc::new(PredefinedLocales::bundled_en_us());
        let mut db = MockProcessor {
            storage: Default::default(),
            fetcher,
            formatter: Markup::html(),
        };
        citeproc_db::safe_default(&mut db);
        crate::safe_default(&mut db);
        db
    }

    pub fn set_style_text(&mut self, style_text: &str) {
        let style = Style::parse_for_test(style_text, None).unwrap();
        use salsa::Durability;
        self.set_style_with_durability(Arc::new(style), Durability::MEDIUM);
    }

    pub fn init_clusters(&mut self, clusters: Vec<(ClusterId, ClusterNumber, Vec<Cite<Markup>>)>) {
        let mut cluster_ids = FnvHashSet::default();
        cluster_ids.reserve(clusters.len());
        for cluster in clusters {
            let (cluster_id, note_number, cites) = cluster;
            let mut ids = Vec::new();
            for (index, cite) in cites.into_iter().enumerate() {
                let cite_id = self.cite(CiteData::RealCite {
                    cluster: cluster_id,
                    index: index as u32,
                    cite: Arc::new(cite),
                });
                ids.push(cite_id);
            }
            self.set_cluster_cites(cluster_id, Arc::new(ids));
            self.set_cluster_note_number(cluster_id, Some(note_number));
            self.set_cluster_mode(cluster_id, None);
            cluster_ids.insert(cluster_id);
        }
        self.set_all_cluster_ids(Arc::new(cluster_ids));
    }

    pub fn insert_references(&mut self, refs: Vec<Reference>) {
        let keys = refs.iter().map(|r| r.id.clone()).collect();
        for r in refs {
            self.set_reference_input(r.id.clone(), Arc::new(r));
        }
        self.set_all_keys(Arc::new(keys));
    }

    #[allow(dead_code)]
    pub fn insert_cites(&mut self, cluster_id: ClusterId, cites: &[Cite<Markup>]) {
        let all_cluster_ids = self.all_cluster_ids();
        if !all_cluster_ids.contains(&cluster_id) {
            let mut new_all = (*all_cluster_ids).clone();
            new_all.insert(cluster_id);
            self.set_all_cluster_ids(Arc::new(new_all));
            self.set_cluster_note_number(cluster_id, None);
            self.set_cluster_mode(cluster_id, None);
        }

        let mut ids = Vec::new();
        for (index, cite) in cites.iter().enumerate() {
            let cite_id = self.cite(CiteData::RealCite {
                cluster: cluster_id,
                index: index as u32,
                cite: Arc::new(cite.clone()),
            });
            ids.push(cite_id);
        }
        self.set_cluster_cites(cluster_id, Arc::new(ids));
    }
}

#[cfg(test)]
mod wave2b_tests {
    use super::*;
    use citeproc_db::IntraNote;
    use citeproc_io::{Date, DateOrRange, Name, NumberLike, PersonName};
    use csl::{Atom, CslType, DateVariable, NameVariable, NumberVariable, Variable};

    fn make_person(family: &str, given: &str) -> Name {
        Name::Person(PersonName {
            family: Some(family.into()),
            given: Some(given.into()),
            is_latin_cyrillic: true,
            ..Default::default()
        })
    }

    #[test]
    fn second_field_align_margin_splits_first_field() {
        let mut db = MockProcessor::new();
        let mut r = Reference::empty("r1".into(), CslType::Book);
        r.ordinary.insert(Variable::Title, "Test Book".into());
        db.insert_references(vec![r]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <citation><layout><text variable="citation-number"/></layout></citation>
              <bibliography second-field-align="margin">
                <layout>
                  <text variable="citation-number" suffix="."/>
                  <text variable="title"/>
                </layout>
              </bibliography>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("r1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        let bib = db.get_bibliography_map();
        let entry = bib.get(&Atom::from("r1")).unwrap();
        assert!(
            entry.contains("csl-left-margin") && entry.contains("csl-right-inline"),
            "expected left-margin and right-inline divs, got: {}",
            entry
        );
    }

    #[test]
    fn explicit_year_suffix_in_cite_suppresses_implicit_in_bib() {
        let mut db = MockProcessor::new();
        let make_ref = |id: &str, title: &str| {
            let mut r = Reference::empty(id.into(), CslType::Book);
            r.name
                .insert(NameVariable::Author, vec![make_person("Smith", "Jane")]);
            r.ordinary.insert(Variable::Title, title.into());
            r.date.insert(
                DateVariable::Issued,
                DateOrRange::Single(Date::new(2020, 0, 0)),
            );
            r
        };
        db.insert_references(vec![make_ref("r1", "Alpha"), make_ref("r2", "Beta")]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <citation disambiguate-add-year-suffix="true">
                <layout delimiter="; ">
                  <names variable="author"><name form="short"/></names>
                  <date variable="issued" prefix=" "><date-part name="year"/></date>
                  <text variable="year-suffix" prefix="-"/>
                </layout>
              </citation>
              <bibliography>
                <layout>
                  <names variable="author"><name form="short"/></names>
                  <date variable="issued" prefix=" "><date-part name="year"/></date>
                </layout>
              </bibliography>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("r1"), Cite::basic("r2")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        let cite_out = db.built_cluster(ClusterId::new(1));
        assert_eq!(cite_out.as_str(), "Smith 2020-a; Smith 2020-b");
        let bib = db.get_bibliography_map();
        // Because citation uses explicit `<text variable="year-suffix"/>`, bibliography MUST NOT
        // attach an implicit year-suffix to `<date-part name="year"/>`.
        assert_eq!(bib.get(&Atom::from("r1")).unwrap().as_str(), "Smith 2020");
        assert_eq!(bib.get(&Atom::from("r2")).unwrap().as_str(), "Smith 2020");
    }

    #[test]
    fn cite_suffix_preserves_explicit_trailing_space() {
        let mut db = MockProcessor::new();
        let mut r = Reference::empty("vance".into(), CslType::Book);
        r.name
            .insert(NameVariable::Author, vec![make_person("Vance", "Leonard")]);
        r.date.insert(
            DateVariable::Issued,
            DateOrRange::Single(Date::new(2009, 0, 0)),
        );
        db.insert_references(vec![r]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <citation>
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=", ">
                    <names variable="author"><name form="short"/></names>
                    <date variable="issued"><date-part name="year"/></date>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        let mut c1 = Cite::basic("vance");
        c1.prefix = Some("cf. ".into());
        c1.suffix = Some("; ".into());

        let mut c2 = Cite::basic("vance");
        c2.suffix = Some(" is another.".into());

        db.init_clusters(vec![
            (ClusterId::new(1), ClusterNumber::InText(1), vec![c1]),
            (ClusterId::new(2), ClusterNumber::InText(2), vec![c2]),
        ]);
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(cf. Vance, 2009; )"
        );
        // Synthetic trailing space after '.' is still stripped at final position.
        assert_eq!(
            db.built_cluster(ClusterId::new(2)).as_str(),
            "(Vance, 2009 is another.)"
        );
    }

    #[test]
    fn citation_sort_tiebreaks_by_bibliography_order() {
        // Mirrors zinc/harvard-cite-them-right/citation:
        // Sara Ahmed (2016) cited before Omar Ahmed (2016), citation sorts by author-short + year
        // (both "Ahmed", "2016"), bibliography sorts by full author ("Ahmed, O." < "Ahmed, S.").
        let mut db = MockProcessor::new();
        let make_ahmed = |id: &str, given: &str| {
            let mut r = Reference::empty(id.into(), CslType::ArticleJournal);
            r.name
                .insert(NameVariable::Author, vec![make_person("Ahmed", given)]);
            r.date.insert(
                DateVariable::Issued,
                DateOrRange::Single(Date::new(2016, 0, 0)),
            );
            r
        };
        db.insert_references(vec![make_ahmed("sara", "Sara"), make_ahmed("omar", "Omar")]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <macro name="author-short">
                <names variable="author"><name form="short" initialize-with=". "/></names>
              </macro>
              <macro name="author-bib">
                <names variable="author"><name name-as-sort-order="all" initialize-with=". "/></names>
              </macro>
              <macro name="year-date">
                <date variable="issued"><date-part name="year"/></date>
              </macro>
              <citation disambiguate-add-givenname="true" givenname-disambiguation-rule="by-cite" collapse="year">
                <sort>
                  <key macro="author-short"/>
                  <key macro="year-date"/>
                </sort>
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=", ">
                    <text macro="author-short"/>
                    <text macro="year-date"/>
                  </group>
                </layout>
              </citation>
              <bibliography>
                <sort>
                  <key macro="author-bib"/>
                  <key macro="year-date"/>
                </sort>
                <layout>
                  <text macro="author-bib"/>
                </layout>
              </bibliography>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("sara"), Cite::basic("omar")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(O. Ahmed, 2016; S. Ahmed, 2016)"
        );
    }

    #[test]
    fn custom_term_and_number_text_case_and_imperial_date() {
        let mut db = MockProcessor::new();
        let mut r = Reference::empty("r1".into(), CslType::Book);
        r.number
            .insert(NumberVariable::Volume, NumberLike::Str("3".into()));
        r.number
            .insert(NumberVariable::Edition, NumberLike::Str("1".into()));
        r.number
            .insert(NumberVariable::Page, NumberLike::Str("1496-1504".into()));
        r.date.insert(
            DateVariable::Issued,
            DateOrRange::Single(Date::new(2020, 5, 1)),
        );
        r.date.insert(
            DateVariable::OriginalDate,
            DateOrRange::Single(Date::new(-100, 0, 0)),
        );
        db.insert_references(vec![r]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0.2" class="in-text" page-range-format="chicago-16">
              <locale xml:lang="en">
                <terms>
                  <term name="my-custom-term">custom label</term>
                </terms>
              </locale>
              <citation>
                <layout>
                  <group delimiter=" | ">
                    <text term="my-custom-term"/>
                    <number variable="volume" form="roman" text-case="uppercase"/>
                    <number variable="edition" form="long-ordinal" text-case="capitalize-first"/>
                    <text variable="page"/>
                    <date variable="issued"><date-part name="year" form="imperial"/></date>
                    <date variable="original-date"><date-part name="year" text-case="lowercase"/></date>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("r1")],
        )]);
        let out = db.built_cluster(ClusterId::new(1));
        assert_eq!(
            out.as_str(),
            "custom label | III | First | 1496\u{2013}504 | 令和2 | 100 BC"
        );
    }

    #[test]
    fn csl_m_conditions_and_nand_never_panic() {
        let mut db = MockProcessor::new();
        let mut r = Reference::empty("r1".into(), CslType::Book);
        r.number
            .insert(NumberVariable::Page, NumberLike::Str("10, 20".into()));
        r.ordinary.insert(Variable::Title, "Multi".into());
        db.insert_references(vec![r]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.1mlz1" class="note">
              <citation>
                <layout>
                  <choose>
                    <if is-multiple="page">
                      <text value="multi"/>
                    </if>
                    <else-if match="nand" position="ibid subsequent">
                      <text value="nand"/>
                    </else-if>
                    <else-if type="nonexistent-future-type">
                      <text value="bad"/>
                    </else-if>
                  </choose>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::Note(IntraNote::Single(1)),
            vec![Cite::basic("r1")],
        )]);
        assert_eq!(db.built_cluster(ClusterId::new(1)).as_str(), "multi");
    }

    /// citeproc-js 1.4.63 parity corpus: report number `2022-4-7890` renders as `2022-4–7890`
    /// through `<text variable="number"/>` (e.g. academy-of-management-perspectives) and
    /// `<number variable="number"/>` (e.g. bioscience). A legal_case `number` keeps its
    /// hyphens (`citeproc_commonjs.js:20726-20728`).
    #[test]
    fn number_hyphen_chain_puts_the_range_on_the_last_pair() {
        let mut db = MockProcessor::new();
        let mut report = Reference::empty("r1".into(), CslType::Report);
        report
            .number
            .insert(NumberVariable::Number, NumberLike::Str("2022-4-7890".into()));
        let mut case = Reference::empty("r2".into(), CslType::LegalCase);
        case.number
            .insert(NumberVariable::Number, NumberLike::Str("2022-4-7890".into()));
        db.insert_references(vec![report, case]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <citation>
                <layout>
                  <group delimiter=" | ">
                    <text variable="number"/>
                    <number variable="number"/>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![
            (
                ClusterId::new(1),
                ClusterNumber::InText(1),
                vec![Cite::basic("r1")],
            ),
            (
                ClusterId::new(2),
                ClusterNumber::InText(2),
                vec![Cite::basic("r2")],
            ),
        ]);
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "2022-4\u{2013}7890 | 2022-4\u{2013}7890"
        );
        assert!(db
            .built_cluster(ClusterId::new(2))
            .as_str()
            .starts_with("2022-4-7890 | "));
    }

    fn no_date_group_vars_refs(db: &mut MockProcessor) {
        let mk = |id: &str, issued: Option<i32>| {
            let mut r = Reference::empty(id.into(), CslType::Book);
            r.name
                .insert(NameVariable::Author, vec![make_person("Doe", "John")]);
            if let Some(year) = issued {
                r.date.insert(
                    DateVariable::Issued,
                    DateOrRange::Single(Date::new(year, 0, 0)),
                );
            }
            r
        };
        db.insert_references(vec![mk("undated-1", None), mk("undated-2", None)]);
    }

    #[test]
    fn no_date_term_is_dropped_with_a_macro_that_attempted_another_date() {
        // `american-journal-of-sociology`, `l-homme`, `wiener-digitale-revue`, ...: in
        // citeproc-js `<text term="no date"/>` only sets `term_intended` (node_text.js, term
        // branch), while the empty `original-date` sets `variable_attempt`. The macro is a real
        // group, so it is suppressed as a whole and nothing follows the author.
        let mut db = MockProcessor::new();
        let mut mirza = Reference::empty("mirza".into(), CslType::Book);
        mirza
            .name
            .insert(NameVariable::Author, vec![make_person("Mirza", "Tariq")]);
        let mut stone = Reference::empty("stone".into(), CslType::Book);
        stone
            .name
            .insert(NameVariable::Author, vec![make_person("Stone", "Ellis")]);
        stone.date.insert(
            DateVariable::Issued,
            DateOrRange::Single(Date::new(2012, 0, 0)),
        );
        db.insert_references(vec![mirza, stone]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <macro name="issued-year">
                <date date-parts="year" form="text" variable="original-date" prefix="(" suffix=") "/>
                <choose>
                  <if variable="issued">
                    <date variable="issued"><date-part name="year"/></date>
                  </if>
                  <else>
                    <text term="no date" form="short"/>
                  </else>
                </choose>
              </macro>
              <citation>
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=" ">
                    <names variable="author"><name form="short"/></names>
                    <text macro="issued-year"/>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![
            (
                ClusterId::new(1),
                ClusterNumber::InText(1),
                vec![Cite::basic("mirza")],
            ),
            (
                ClusterId::new(2),
                ClusterNumber::InText(2),
                vec![Cite::basic("stone")],
            ),
        ]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1), ClusterId::new(2)]));
        assert_eq!(db.built_cluster(ClusterId::new(1)).as_str(), "(Mirza)");
        // The dated cite is unaffected: `issued` renders, the term stays in the unused branch.
        assert_eq!(db.built_cluster(ClusterId::new(2)).as_str(), "(Stone 2012)");
    }

    #[test]
    fn no_date_term_alone_renders_in_a_macro_and_with_an_unassigned_year_suffix() {
        // `date_YearSuffixImplicitWithNoDateOneOnly`, `group_ComplexNesting`: a group holding
        // `no date` and an unassigned `year-suffix` renders `n.d.`, because citeproc-js counts
        // `year-suffix` as a successful variable (citeproc_commonjs.js:16098-16104). A macro that
        // holds only the `no date` term (`term_intended`, no `variable_attempt`) renders it too.
        let mut db = MockProcessor::new();
        let mut doe = Reference::empty("doe".into(), CslType::Book);
        doe.name
            .insert(NameVariable::Author, vec![make_person("Doe", "John")]);
        db.insert_references(vec![doe]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <macro name="year-date">
                <choose>
                  <if variable="issued">
                    <date variable="issued"><date-part name="year"/></date>
                  </if>
                  <else>
                    <text term="no date" form="short"/>
                  </else>
                </choose>
              </macro>
              <citation disambiguate-add-year-suffix="true">
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=" ">
                    <names variable="author"><name form="short"/></names>
                    <group>
                      <choose>
                        <if variable="issued">
                          <date variable="issued" form="text" date-parts="year"/>
                          <text variable="year-suffix"/>
                        </if>
                        <else>
                          <text term="no date" form="short"/>
                          <text variable="year-suffix" prefix="-"/>
                        </else>
                      </choose>
                    </group>
                    <text macro="year-date"/>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("doe")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(Doe n.d. n.d.)"
        );
    }

    #[test]
    fn no_date_year_suffix_is_added_after_the_term_when_cites_are_ambiguous() {
        // `date_YearSuffixImplicitWithNoDate`: "(John Doe n.d.-a ...; John Doe n.d.-b ...)".
        let mut db = MockProcessor::new();
        no_date_group_vars_refs(&mut db);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text">
              <citation disambiguate-add-year-suffix="true">
                <layout prefix="(" suffix=")" delimiter="; ">
                  <group delimiter=" ">
                    <names variable="author"><name form="short"/></names>
                    <group>
                      <choose>
                        <if variable="issued">
                          <date variable="issued" form="text" date-parts="year"/>
                          <text variable="year-suffix"/>
                        </if>
                        <else>
                          <text term="no date" form="short"/>
                          <text variable="year-suffix" prefix="-"/>
                        </else>
                      </choose>
                    </group>
                  </group>
                </layout>
              </citation>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("undated-1"), Cite::basic("undated-2")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "(Doe n.d.-a; Doe n.d.-b)"
        );
    }
}
