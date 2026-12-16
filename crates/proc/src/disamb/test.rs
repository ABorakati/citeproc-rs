// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2019 Corporation for Digital Scholarship

use super::free::{FreeCond, FreeCondSets};
use super::get_free_conds;
use crate::prelude::*;
use crate::test::MockProcessor;
use citeproc_db::{ClusterNumber, IntraNote};
use citeproc_io::output::markup::Markup;
use citeproc_io::{Cite, Reference};

use csl::CslType;
use csl::Variable;

macro_rules! style_text_layout {
    ($ex:expr) => {{
        &format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
    <style class="in-text" version="1.0.1">
        <citation>
            <layout>
                {}
            </layout>
        </citation>
    </style>"#,
            $ex
        )
    }};
}

#[test]
fn whole_apa() {
    let mut db = MockProcessor::new();

    db.set_style_text(include_str!("../../tests/data/apa.csl"));
    // let style = Style::from_str(&).unwrap();
    let fcs = get_free_conds(&db);
    dbg!(&fcs);
}

#[test]
fn whole_agcl() {
    let mut db = MockProcessor::new();

    db.set_style_text(include_str!("../../tests/data/aglc.csl"));
    // let style = Style::from_str(&).unwrap();
    let fcs = get_free_conds(&db);
    dbg!(&fcs);
}

#[test]
fn test_locator_macro() {
    let mut db = MockProcessor::new();
    db.set_style_text(style_text_layout!(
        r#"<choose>
      <if locator="page">
        <text variable="locator"/>
      </if>
      <else-if variable="locator">
        <group delimiter=" " >
          <label variable="locator" form="short" />
          <text variable="locator" />
        </group>
      </else-if>
    </choose>"#
    ));
    let fcs = get_free_conds(&db);
    let mut correct = FreeCondSets::empty();
    correct.0.insert(FreeCond::LOCATOR | FreeCond::LT_PAGE);
    correct
        .0
        .insert(FreeCond::LOCATOR | FreeCond::LT_PAGE_FALSE);
    correct
        .0
        .insert(FreeCond::LOCATOR_FALSE | FreeCond::LT_PAGE_FALSE);
    assert_eq!(fcs, correct);
}

use crate::disamb::{create_dfa, create_ref_ir};

#[test]
fn test() {
    let db = &mut MockProcessor::new();
    db.set_style_text(style_text_layout!(
        r#"<group delimiter=", ">
          <group delimiter=" ">
              <text variable="title" />
              <text variable="container-title" />
          </group>
          <group delimiter=" ">
          <text variable="locator" />
          <label variable="locator" form="short" />
          </group>
        </group>"#
    ));
    let mut refr = Reference::empty("ref_id".into(), CslType::Book);
    refr.ordinary.insert(Variable::Title, "The Title".into());
    // let's be intentionally deceptive
    let mut refr2 = Reference::empty("other_ref".into(), CslType::Book);
    refr2.ordinary.insert(Variable::Title, "The".into());
    refr2
        .ordinary
        .insert(Variable::ContainerTitle, "Title".into());

    let vec = create_ref_ir::<Markup>(db, &refr);
    for (fc, ir) in &vec {
        println!("{:?}:\n    {}", fc, ir.debug(db));
    }
    let dfa = create_dfa::<Markup>(db, &refr);
    println!("{}", dfa.debug_graph(db));

    let _vec = create_ref_ir::<Markup>(db, &refr2);
    let dfa2 = create_dfa::<Markup>(db, &refr2);
    println!("{}", dfa2.debug_graph(db));

    db.insert_references(vec![refr, refr2]);
    use citeproc_db::ClusterId;
    let mut interner = string_interner::StringInterner::<ClusterId>::new();
    let id = interner.get_or_intern("1");
    db.init_clusters(vec![(
        id,
        ClusterNumber::Note(IntraNote::Single(1)),
        vec![Cite::basic("ref_id")],
    )]);
    let cite_ids = db.cluster_cites(id);

    let get_stream = |ind: usize| {
        let id = cite_ids[ind];
        let gen0 = db.ir_gen0(id);
        gen0.tree_ref().to_edge_stream(&db.get_formatter())
    };

    let cite_edges = get_stream(0);
    dbg!(&cite_edges);
    assert!(dfa.accepts_data(&cite_edges));
    println!("dfa2?");
    assert!(dfa2.accepts_data(&cite_edges));
}

#[test]
fn test_bounded_dfa_fallback_nfa_matches_exact() {
    use super::finite_automata::{EdgeData, Nfa};
    let mut nfa = Nfa::new();
    let a = || EdgeData::Output("Smith".into());
    let sp = || EdgeData::Output(" ".into());
    let y1 = || EdgeData::Output("2001".into());
    let y2 = || EdgeData::Output("2002".into());
    let y3 = || EdgeData::Output("2003".into());
    nfa.add_complete_sequence(vec![a(), sp(), y1()]);
    nfa.add_complete_sequence(vec![a(), sp(), y2()]);
    nfa.add_complete_sequence(vec![a(), sp(), y3()]);

    // Force subset construction to hit the cap (max_states = 2) so it falls back to direct NFA.
    let capped = nfa.clone().brzozowski_minimise_capped(2, false);
    assert!(capped.fallback_nfa.is_some());
    assert!(!capped.exceeded_budget);
    assert!(capped.accepts_data(&[a(), sp(), y1()]));
    assert!(capped.accepts_data(&[EdgeData::Output("Smith 2002".into())]));
    assert!(!capped.accepts_data(&[a(), sp(), EdgeData::Output("2004".into())]));
}

#[test]
fn test_frnn_intext_subsequent_disambiguates() {
    let mut db = MockProcessor::new();
    db.set_style_text(
        r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
  <citation>
    <layout delimiter="; " suffix=".">
      <choose>
        <if position="first">
          <names variable="author"><name/></names>
          <text prefix=", " variable="title"/>
        </if>
        <else-if position="subsequent">
          <names variable="author"><name form="short"/></names>
          <choose>
            <if disambiguate="true">
              <text prefix=", " variable="title"/>
            </if>
          </choose>
          <text prefix=", supra note " value=""/>
          <text variable="first-reference-note-number"/>
        </else-if>
      </choose>
    </layout>
  </citation>
</style>"#,
    );

    let mut r1 = Reference::empty("ITEM-1".into(), CslType::Book);
    r1.ordinary.insert(Variable::Title, "His Book".into());
    r1.name.insert(
        csl::NameVariable::Author,
        vec![citeproc_io::Name::Person(citeproc_io::PersonName {
            family: Some("Doe".into()),
            given: Some("John".into()),
            ..Default::default()
        })],
    );
    let mut r2 = Reference::empty("ITEM-2".into(), CslType::Book);
    r2.ordinary.insert(Variable::Title, "His Other Book".into());
    r2.name.insert(
        csl::NameVariable::Author,
        vec![citeproc_io::Name::Person(citeproc_io::PersonName {
            family: Some("Doe".into()),
            given: Some("John".into()),
            ..Default::default()
        })],
    );
    db.insert_references(vec![r1, r2]);

    use citeproc_db::ClusterId;
    let mut interner = string_interner::StringInterner::<ClusterId>::new();
    let c1 = interner.get_or_intern("c1");
    let c2 = interner.get_or_intern("c2");
    db.init_clusters(vec![
        (
            c1,
            ClusterNumber::InText(1),
            vec![Cite::basic("ITEM-1"), Cite::basic("ITEM-2")],
        ),
        (c2, ClusterNumber::InText(2), vec![Cite::basic("ITEM-1")]),
    ]);
    db.set_clusters_ordered(std::sync::Arc::new(vec![c1, c2]));

    let out = db.built_cluster(c2);
    assert!(
        out.contains("His Book"),
        "expected disambiguate=\"true\" to add title on in-text subsequent cite without FRNN, got: {}",
        out
    );
}

#[test]
fn test_unique_name_configurations_dedupes_macro_dag() {
    let mut db = MockProcessor::new();
    db.set_style_text(
        r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <macro name="m0">
    <names variable="author"><name form="short" initialize-with=". "/></names>
  </macro>
  <macro name="m1"><text macro="m0"/><text macro="m0"/></macro>
  <macro name="m2"><text macro="m1"/><text macro="m1"/></macro>
  <macro name="m3"><text macro="m2"/><text macro="m2"/></macro>
  <citation disambiguate-add-givenname="true" givenname-disambiguation-rule="all-names">
    <layout delimiter="; ">
      <text macro="m3"/>
    </layout>
  </citation>
</style>"#,
    );
    let configs = db.unique_name_configurations();
    assert_eq!(configs.len(), 1);

    let mut r1 = Reference::empty("r1".into(), CslType::Book);
    r1.name.insert(
        csl::NameVariable::Author,
        vec![citeproc_io::Name::Person(citeproc_io::PersonName {
            family: Some("Smith".into()),
            given: Some("John".into()),
            ..Default::default()
        })],
    );
    let mut r2 = Reference::empty("r2".into(), CslType::Book);
    r2.name.insert(
        csl::NameVariable::Author,
        vec![citeproc_io::Name::Person(citeproc_io::PersonName {
            family: Some("Smith".into()),
            given: Some("Alice".into()),
            ..Default::default()
        })],
    );
    db.insert_references(vec![r1, r2]);
    use citeproc_db::ClusterId;
    let mut interner = string_interner::StringInterner::<ClusterId>::new();
    let c1 = interner.get_or_intern("c1");
    db.init_clusters(vec![(
        c1,
        ClusterNumber::InText(1),
        vec![Cite::basic("r1"), Cite::basic("r2")],
    )]);
    db.set_clusters_ordered(std::sync::Arc::new(vec![c1]));
    let disamb = db.disambiguated_person_names();
    assert_eq!(
        disamb.len(),
        2,
        "global givenname disambiguation should disambiguate both authors despite repeated macro calls"
    );
}

#[test]
fn test_chicago_and_large_styles_bounded_fast() {
    use std::time::Instant;
    let styles = [
        "/home/antigravity/refs/parity-cache/styles/chicago-author-date.csl",
        "/home/antigravity/refs/parity-cache/styles/chicago-note-bibliography.csl",
    ];
    for path in &styles {
        let Ok(xml) = std::fs::read_to_string(path) else {
            continue;
        };
        let mut db = MockProcessor::new();
        db.set_style_text(&xml);
        let t0 = Instant::now();
        let fcs = get_free_conds(&db);
        assert!(fcs.0.len() <= super::MAX_BRANCH_RUNS);
        let mut refr = Reference::empty("r1".into(), CslType::Book);
        refr.ordinary.insert(Variable::Title, "The Book".into());
        refr.name.insert(
            csl::NameVariable::Author,
            vec![citeproc_io::Name::Person(citeproc_io::PersonName {
                family: Some("Smith".into()),
                given: Some("John".into()),
                ..Default::default()
            })],
        );
        let dfa = create_dfa::<Markup>(&db, &refr);
        let elapsed = t0.elapsed();
        assert!(
            elapsed.as_millis() < 2000,
            "style {} took too long in debug: {:?} (dfa_nodes={})",
            path,
            elapsed,
            dfa.graph.node_count()
        );
    }
}

#[test]
fn test_chicago_no_over_disambiguation_across_name_configs_and_secondary_authors() {
    let mut db = MockProcessor::new();
    // Mirrors Chicago 18th author-date: multiple `<name>` configs for `author`
    // (`form="short" initialize="true"`, `form="short" initialize="false"`, and `form="long" initialize="false"`)
    // plus `givenname-disambiguation-rule="primary-name"`.
    db.set_style_text(
        r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0" initialize-with=". ">
  <macro name="author-inline">
    <choose>
      <if type="interview">
        <names variable="author">
          <name and="text" initialize="false"/>
        </names>
      </if>
      <else-if type="personal_communication">
        <names variable="author">
          <name and="text" form="short" initialize="false"/>
        </names>
      </else-if>
      <else>
        <names variable="author">
          <name and="text" form="short" initialize="true"/>
        </names>
      </else>
    </choose>
  </macro>
  <citation disambiguate-add-givenname="true" givenname-disambiguation-rule="primary-name" et-al-min="3" et-al-use-first="1">
    <layout prefix="(" suffix=")" delimiter="; ">
      <group delimiter=" ">
        <text macro="author-inline"/>
        <date variable="issued"><date-part name="year"/></date>
      </group>
    </layout>
  </citation>
</style>"#,
    );

    let person = |family: &str, given: &str| {
        citeproc_io::Name::Person(citeproc_io::PersonName {
            family: Some(family.into()),
            given: Some(given.into()),
            is_latin_cyrillic: true,
            ..Default::default()
        })
    };
    let mk_ref = |id: &str, authors: Vec<citeproc_io::Name>, year: i32| {
        let mut r = Reference::empty(id.into(), CslType::ArticleJournal);
        r.name.insert(csl::NameVariable::Author, authors);
        r.date.insert(
            csl::DateVariable::Issued,
            citeproc_io::DateOrRange::Single(citeproc_io::Date::new(year, 0, 0)),
        );
        r
    };

    // Unique primary author `Chen` with secondary author `David R. Patel`,
    // plus unique primary author `Priya Patel` (must NOT collide with secondary `David R. Patel`),
    // plus colliding primary authors `Omar Ahmed` and `Samira Ahmed`.
    db.insert_references(vec![
        mk_ref(
            "chen",
            vec![
                person("Chen", "Mei-Ling"),
                person("Patel", "David R."),
                person("Lindqvist", "Lukas"),
            ],
            2023,
        ),
        mk_ref("patel", vec![person("Patel", "Priya"), person("Silva", "Mateo")], 2024),
        mk_ref("ahmed1", vec![person("Ahmed", "Omar")], 2021),
        mk_ref("ahmed2", vec![person("Ahmed", "Samira")], 2021),
    ]);

    use citeproc_db::ClusterId;
    let mut interner = string_interner::StringInterner::<ClusterId>::new();
    let c1 = interner.get_or_intern("c1");
    let c2 = interner.get_or_intern("c2");
    let c3 = interner.get_or_intern("c3");
    db.init_clusters(vec![
        (c1, ClusterNumber::InText(1), vec![Cite::basic("chen")]),
        (c2, ClusterNumber::InText(2), vec![Cite::basic("patel")]),
        (
            c3,
            ClusterNumber::InText(3),
            vec![Cite::basic("ahmed1"), Cite::basic("ahmed2")],
        ),
    ]);
    db.set_clusters_ordered(std::sync::Arc::new(vec![c1, c2, c3]));

    assert_eq!(db.built_cluster(c1).as_str(), "(Chen et al. 2023)");
    assert_eq!(db.built_cluster(c2).as_str(), "(Patel and Silva 2024)");
    assert_eq!(
        db.built_cluster(c3).as_str(),
        "(O. Ahmed 2021; S. Ahmed 2021)"
    );
}

#[test]
fn test_apa_no_initials_disambiguates_givenname_without_year_suffix() {
    let mut db = MockProcessor::new();
    db.set_style_text(
        r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0" initialize="false" initialize-with=". ">
  <citation disambiguate-add-givenname="true" disambiguate-add-year-suffix="true" givenname-disambiguation-rule="primary-name-with-initials">
    <layout prefix="(" suffix=")" delimiter="; ">
      <group delimiter=", ">
        <names variable="author"><name form="short" and="symbol"/></names>
        <date variable="issued"><date-part name="year"/></date>
      </group>
    </layout>
  </citation>
  <bibliography>
    <layout>
      <group delimiter=" ">
        <names variable="author"><name name-as-sort-order="all"/></names>
        <date variable="issued" prefix="(" suffix=")"><date-part name="year"/></date>
      </group>
    </layout>
  </bibliography>
</style>"#,
    );

    let mk_ref = |id: &str, given: &str| {
        let mut r = Reference::empty(id.into(), CslType::ArticleJournal);
        r.name.insert(
            csl::NameVariable::Author,
            vec![citeproc_io::Name::Person(citeproc_io::PersonName {
                family: Some("Ahmed".into()),
                given: Some(given.into()),
                is_latin_cyrillic: true,
                ..Default::default()
            })],
        );
        r.date.insert(
            csl::DateVariable::Issued,
            citeproc_io::DateOrRange::Single(citeproc_io::Date::new(2016, 0, 0)),
        );
        r
    };

    db.insert_references(vec![mk_ref("r1", "Omar"), mk_ref("r2", "Sara")]);
    use citeproc_db::ClusterId;
    let mut interner = string_interner::StringInterner::<ClusterId>::new();
    let c1 = interner.get_or_intern("c1");
    db.init_clusters(vec![(
        c1,
        ClusterNumber::InText(1),
        vec![Cite::basic("r1"), Cite::basic("r2")],
    )]);
    db.set_clusters_ordered(std::sync::Arc::new(vec![c1]));

    assert_eq!(
        db.built_cluster(c1).as_str(),
        "(Omar Ahmed, 2016; Sara Ahmed, 2016)"
    );
    assert!(db.year_suffixes().is_empty());
}

#[test]
fn test_name_element_formatting_does_not_break_year_suffix_dfa() {
    let mut db = MockProcessor::new();
    db.set_style_text(
        r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
  <citation disambiguate-add-year-suffix="true">
    <layout delimiter=" ; ">
      <group delimiter=" ">
        <names variable="author">
          <name form="short" font-variant="normal" and="text">
            <name-part name="family" font-variant="small-caps"/>
          </name>
        </names>
        <date variable="issued"><date-part name="year"/></date>
      </group>
    </layout>
  </citation>
</style>"#,
    );

    let mk_ref = |id: &str, title: &str| {
        let mut r = Reference::empty(id.into(), CslType::ArticleJournal);
        r.ordinary.insert(Variable::Title, title.into());
        r.name.insert(
            csl::NameVariable::Author,
            vec![citeproc_io::Name::Person(citeproc_io::PersonName {
                family: Some("Ahmed".into()),
                given: Some("Omar".into()),
                is_latin_cyrillic: true,
                ..Default::default()
            })],
        );
        r.date.insert(
            csl::DateVariable::Issued,
            citeproc_io::DateOrRange::Single(citeproc_io::Date::new(2016, 0, 0)),
        );
        r
    };

    db.insert_references(vec![mk_ref("r1", "A"), mk_ref("r2", "B")]);
    use citeproc_db::ClusterId;
    let mut interner = string_interner::StringInterner::<ClusterId>::new();
    let c1 = interner.get_or_intern("c1");
    db.init_clusters(vec![(
        c1,
        ClusterNumber::InText(1),
        vec![Cite::basic("r1"), Cite::basic("r2")],
    )]);
    db.set_clusters_ordered(std::sync::Arc::new(vec![c1]));

    let out = db.built_cluster(c1);
    assert!(
        out.contains("2016a") && out.contains("2016b"),
        "expected year suffixes when <name> has font-variant=\"normal\", got: {}",
        out
    );
}

#[test]
fn test_subsequent_author_substitute_substituted_names_and_anonymous() {
    let mut db = MockProcessor::new();
    db.set_style_text(
        r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <macro name="anon">
    <text term="anonymous" form="short" text-case="capitalize-first"/>
  </macro>
  <macro name="author">
    <names variable="author">
      <name name-as-sort-order="first" sort-separator=", "/>
      <label form="short" prefix=" " strip-periods="true"/>
      <substitute>
        <names variable="editor"/>
        <text macro="anon"/>
      </substitute>
    </names>
  </macro>
  <citation>
    <layout><text macro="author"/></layout>
  </citation>
  <bibliography subsequent-author-substitute="---">
    <layout suffix=".">
      <group delimiter=". ">
        <text macro="author"/>
        <text variable="title"/>
      </group>
    </layout>
  </bibliography>
</style>"#,
    );

    let doe = citeproc_io::Name::Person(citeproc_io::PersonName {
        family: Some("Doe".into()),
        given: Some("John".into()),
        is_latin_cyrillic: true,
        ..Default::default()
    });
    let mut r_ed = Reference::empty("r_ed".into(), CslType::Book);
    r_ed.name.insert(csl::NameVariable::Editor, vec![doe.clone()]);
    r_ed.ordinary.insert(Variable::Title, "Edited".into());

    let mut r_au = Reference::empty("r_au".into(), CslType::Book);
    r_au.name.insert(csl::NameVariable::Author, vec![doe.clone()]);
    r_au.ordinary.insert(Variable::Title, "Authored".into());

    let mut r_ed2 = Reference::empty("r_ed2".into(), CslType::Book);
    r_ed2.name.insert(csl::NameVariable::Editor, vec![doe]);
    r_ed2.ordinary.insert(Variable::Title, "Edited 2".into());

    let mut r_anon1 = Reference::empty("r_anon1".into(), CslType::LegalCase);
    r_anon1.ordinary.insert(Variable::Title, "Smith v Jones".into());

    let mut r_anon2 = Reference::empty("r_anon2".into(), CslType::Legislation);
    r_anon2
        .ordinary
        .insert(Variable::Title, "Data Protection Act 2018".into());

    db.insert_references(vec![r_ed, r_au, r_ed2, r_anon1, r_anon2]);
    use citeproc_db::ClusterId;
    let mut interner = string_interner::StringInterner::<ClusterId>::new();
    let c1 = interner.get_or_intern("c1");
    db.init_clusters(vec![(
        c1,
        ClusterNumber::InText(1),
        vec![
            Cite::basic("r_ed"),
            Cite::basic("r_au"),
            Cite::basic("r_ed2"),
            Cite::basic("r_anon1"),
            Cite::basic("r_anon2"),
        ],
    )]);
    db.set_clusters_ordered(std::sync::Arc::new(vec![c1]));

    let bib = db.get_bibliography_map();
    assert_eq!(bib[&csl::Atom::from("r_ed")].as_str(), "Doe, John ed. Edited.");
    // Author following same-name Editor -> substitutes without label
    assert_eq!(bib[&csl::Atom::from("r_au")].as_str(), "---. Authored.");
    // Editor following same-name Author -> substitutes and preserves `ed` label
    assert_eq!(bib[&csl::Atom::from("r_ed2")].as_str(), "--- ed. Edited 2.");
    // Consecutive authorless items substituting `<text term="anonymous"/>` must NOT become `---`
    assert_eq!(bib[&csl::Atom::from("r_anon1")].as_str(), "Anon. Smith v Jones.");
    assert_eq!(
        bib[&csl::Atom::from("r_anon2")].as_str(),
        "Anon. Data Protection Act 2018."
    );
}

#[test]
fn test_formatted_macro_with_choose_preserves_year_suffix_and_givenname_disamb() {
    // Regression test for `archeologicke-rozhledy` and ~75 styles where a formatted
    // `<text macro="..." font-style="italic"/>` contains `<choose>` (previously
    // `Choose::ref_ir` emitted duplicate `<i>` open/close tags in RefIR).
    let mut db = MockProcessor::new();
    db.set_style_text(
        r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <macro name="author-short">
    <names variable="author">
      <name form="short" and="text" delimiter=", " initialize-with=". "/>
    </names>
  </macro>
  <macro name="year-date">
    <choose>
      <if variable="issued">
        <date variable="issued"><date-part name="year"/></date>
        <text variable="year-suffix"/>
      </if>
      <else>
        <text term="no date"/>
        <text variable="year-suffix" prefix=" "/>
      </else>
    </choose>
  </macro>
  <citation disambiguate-add-year-suffix="true" disambiguate-add-names="true" disambiguate-add-givenname="true" collapse="year">
    <layout delimiter=", " prefix="(" suffix=")">
      <group delimiter=" ">
        <text macro="author-short" font-style="italic"/>
        <text macro="year-date" font-style="italic"/>
      </group>
    </layout>
  </citation>
  <bibliography>
    <sort>
      <key macro="author-short"/>
      <key macro="year-date"/>
      <key variable="title"/>
    </sort>
    <layout suffix=".">
      <group font-style="italic" delimiter=" ">
        <text macro="author-short"/>
        <text macro="year-date"/>
      </group>
      <text variable="title" prefix=": "/>
    </layout>
  </bibliography>
</style>"#,
    );

    let mk_ref = |id: &str, authors: &[(&str, &str)], year: i32, title: &str| {
        let mut r = Reference::empty(id.into(), CslType::ArticleJournal);
        r.ordinary.insert(Variable::Title, title.into());
        r.name.insert(
            csl::NameVariable::Author,
            authors
                .iter()
                .map(|(f, g)| {
                    citeproc_io::Name::Person(citeproc_io::PersonName {
                        family: Some((*f).into()),
                        given: Some((*g).into()),
                        is_latin_cyrillic: true,
                        ..Default::default()
                    })
                })
                .collect(),
        );
        r.date.insert(
            csl::DateVariable::Issued,
            citeproc_io::DateOrRange::Single(citeproc_io::Date::new(year, 0, 0)),
        );
        r
    };

    db.insert_references(vec![
        mk_ref("b1", &[("Brandt", "Lars"), ("Ruiz", "Marisol")], 2018, "Cardiac"),
        mk_ref("b2", &[("Brandt", "Lars"), ("Ruiz", "Marisol")], 2018, "Renal"),
        mk_ref("a1", &[("Ahmed", "Omar")], 2016, "Screen"),
        mk_ref("a2", &[("Ahmed", "Sara")], 2016, "Sleep"),
    ]);

    use citeproc_db::ClusterId;
    let mut interner = string_interner::StringInterner::<ClusterId>::new();
    let c1 = interner.get_or_intern("c1");
    let c2 = interner.get_or_intern("c2");
    db.init_clusters(vec![
        (
            c1,
            ClusterNumber::InText(1),
            vec![Cite::basic("b1"), Cite::basic("b2")],
        ),
        (
            c2,
            ClusterNumber::InText(2),
            vec![Cite::basic("a1"), Cite::basic("a2")],
        ),
    ]);
    db.set_clusters_ordered(std::sync::Arc::new(vec![c1, c2]));

    let out1 = db.built_cluster(c1);
    assert!(
        out1.contains("2018a") && out1.contains("2018b"),
        "expected 2018a/2018b year suffixes, got: {}",
        out1
    );
    let out2 = db.built_cluster(c2);
    assert!(
        out2.contains("O. Ahmed") && out2.contains("S. Ahmed"),
        "expected given-name disambiguation, got: {}",
        out2
    );
}

#[test]
fn test_empty_delimiter_group_preserves_year_suffix_dfa() {
    // Regression test for styles using `<group delimiter="">` inside `<citation>`.
    let mut db = MockProcessor::new();
    db.set_style_text(
        r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation disambiguate-add-year-suffix="true">
    <layout delimiter="; " prefix="(" suffix=")">
      <group delimiter="">
        <names variable="author" suffix=" ">
          <name form="short" and="text"/>
        </names>
        <date variable="issued"><date-part name="year"/></date>
      </group>
    </layout>
  </citation>
</style>"#,
    );

    let mk_ref = |id: &str, title: &str| {
        let mut r = Reference::empty(id.into(), CslType::ArticleJournal);
        r.ordinary.insert(Variable::Title, title.into());
        r.name.insert(
            csl::NameVariable::Author,
            vec![citeproc_io::Name::Person(citeproc_io::PersonName {
                family: Some("Brandt".into()),
                given: Some("Lars".into()),
                is_latin_cyrillic: true,
                ..Default::default()
            })],
        );
        r.date.insert(
            csl::DateVariable::Issued,
            citeproc_io::DateOrRange::Single(citeproc_io::Date::new(2018, 0, 0)),
        );
        r
    };

    db.insert_references(vec![mk_ref("r1", "A"), mk_ref("r2", "B")]);
    use citeproc_db::ClusterId;
    let mut interner = string_interner::StringInterner::<ClusterId>::new();
    let c1 = interner.get_or_intern("c1");
    db.init_clusters(vec![(
        c1,
        ClusterNumber::InText(1),
        vec![Cite::basic("r1"), Cite::basic("r2")],
    )]);
    db.set_clusters_ordered(std::sync::Arc::new(vec![c1]));

    let out = db.built_cluster(c1);
    assert!(
        out.contains("2018a") && out.contains("2018b"),
        "expected year suffixes with <group delimiter=\"\">, got: {}",
        out
    );
}

#[test]
fn test_global_with_initials_three_same_surname_authors_no_rollback() {
    let mut db = MockProcessor::new();
    db.set_style_text(
        r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation disambiguate-add-givenname="true" givenname-disambiguation-rule="all-names-with-initials">
    <layout delimiter="; ">
      <group delimiter=" ">
        <names variable="author">
          <name form="short" initialize-with=". "/>
        </names>
        <date variable="issued"><date-part name="year"/></date>
      </group>
    </layout>
  </citation>
</style>"#,
    );
    let mk_ref = |id: &str, given: &str, year: i32| {
        let mut r = Reference::empty(id.into(), CslType::Book);
        r.name.insert(
            csl::NameVariable::Author,
            vec![citeproc_io::Name::Person(citeproc_io::PersonName {
                family: Some("Smith".into()),
                given: Some(given.into()),
                is_latin_cyrillic: true,
                ..Default::default()
            })],
        );
        r.date.insert(
            csl::DateVariable::Issued,
            citeproc_io::DateOrRange::Single(citeproc_io::Date::new(year, 0, 0)),
        );
        r
    };
    db.insert_references(vec![
        mk_ref("r1", "Alice", 2020),
        mk_ref("r2", "John", 2021),
        mk_ref("r3", "James", 2022),
    ]);
    use citeproc_db::ClusterId;
    let c1 = ClusterId::new(1);
    db.init_clusters(vec![(
        c1,
        ClusterNumber::InText(1),
        vec![Cite::basic("r1"), Cite::basic("r2"), Cite::basic("r3")],
    )]);
    db.set_clusters_ordered(std::sync::Arc::new(vec![c1]));

    let out = db.built_cluster(c1);
    assert_eq!(out.as_str(), "A. Smith 2020; J. Smith 2021; J. Smith 2022");
}

#[test]
fn test_compute_ref_first_edges_matches_dfa() {
    use crate::disamb::compute_ref_first_edges;

    let person = |family: &str, given: &str| {
        citeproc_io::Name::Person(citeproc_io::PersonName {
            family: Some(family.into()),
            given: Some(given.into()),
            is_latin_cyrillic: true,
            ..Default::default()
        })
    };

    let mut r_single = Reference::empty("r_single".into(), CslType::Book);
    r_single.ordinary.insert(Variable::Title, "Single Work".into());
    r_single
        .name
        .insert(csl::NameVariable::Author, vec![person("Smith", "Jane")]);
    r_single.date.insert(
        csl::DateVariable::Issued,
        citeproc_io::DateOrRange::Single(citeproc_io::Date::new(2020, 0, 0)),
    );

    let mut r_multi = Reference::empty("r_multi".into(), CslType::ArticleJournal);
    r_multi.ordinary.insert(Variable::Title, "Team Work".into());
    r_multi.name.insert(
        csl::NameVariable::Author,
        vec![
            person("Brown", "Alice"),
            person("Green", "Bob"),
            person("White", "Carol"),
        ],
    );
    r_multi.date.insert(
        csl::DateVariable::Issued,
        citeproc_io::DateOrRange::Single(citeproc_io::Date::new(2021, 0, 0)),
    );

    let mut r_authorless = Reference::empty("r_authorless".into(), CslType::Book);
    r_authorless
        .ordinary
        .insert(Variable::Title, "Anonymous Report".into());
    r_authorless.date.insert(
        csl::DateVariable::Issued,
        citeproc_io::DateOrRange::Single(citeproc_io::Date::new(2019, 0, 0)),
    );

    let r_empty = Reference::empty("r_empty".into(), CslType::Book);

    // 1. Standard author-date style
    let author_date_csl = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation disambiguate-add-year-suffix="true" disambiguate-add-givenname="true">
    <layout prefix="(" suffix=")" delimiter="; ">
      <group delimiter=", ">
        <names variable="author">
          <name form="short" and="text" initialize-with=". "/>
          <substitute><text variable="title"/></substitute>
        </names>
        <date variable="issued"><date-part name="year"/></date>
      </group>
    </layout>
  </citation>
</style>"#;

    // 2. Multi-author style with et-al expansion and subsequent-min
    let multi_author_csl = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation disambiguate-add-names="true" disambiguate-add-givenname="true" givenname-disambiguation-rule="all-names" et-al-min="3" et-al-use-first="1" et-al-subsequent-min="2" et-al-subsequent-use-first="1">
    <layout delimiter="; ">
      <group delimiter=" ">
        <names variable="author">
          <name form="short" and="symbol" initialize-with=". "/>
        </names>
        <date variable="issued"><date-part name="year"/></date>
      </group>
    </layout>
  </citation>
</style>"#;

    // 3. Authorless / fallback substitute style
    let authorless_csl = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <citation>
    <layout delimiter="; ">
      <names variable="author">
        <name form="short"/>
        <substitute>
          <names variable="editor"/>
          <text variable="title"/>
        </substitute>
      </names>
      <date prefix=" " variable="issued"><date-part name="year"/></date>
    </layout>
  </citation>
</style>"#;

    // 4. Note / ibid style with position and locator branches
    let note_ibid_csl = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
  <citation disambiguate-add-names="true">
    <layout delimiter="; " suffix=".">
      <choose>
        <if position="ibid-with-locator">
          <text term="ibid"/>
          <text prefix=", " variable="locator"/>
        </if>
        <else-if position="ibid">
          <text term="ibid"/>
        </else-if>
        <else-if position="subsequent">
          <names variable="author"><name form="short"/></names>
          <text prefix=", " variable="locator"/>
        </else-if>
        <else>
          <names variable="author"><name/></names>
          <text prefix=", " variable="title"/>
        </else>
      </choose>
    </layout>
  </citation>
</style>"#;

    // 5. Formatted-prefix style (prefix + font-style + empty leading group)
    let formatted_prefix_csl = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <macro name="lead">
    <group prefix="[" suffix="]" font-style="italic">
      <names variable="author">
        <name form="short"/>
      </names>
    </group>
  </macro>
  <citation>
    <layout delimiter="; ">
      <text macro="lead"/>
      <text variable="title" prefix=" " font-style="italic"/>
      <date variable="issued" prefix=" (" suffix=")"><date-part name="year"/></date>
    </layout>
  </citation>
</style>"#;

    let styles = [
        ("author_date", author_date_csl),
        ("multi_author", multi_author_csl),
        ("authorless", authorless_csl),
        ("note_ibid", note_ibid_csl),
        ("formatted_prefix", formatted_prefix_csl),
    ];
    let refs = [
        ("single", &r_single),
        ("multi", &r_multi),
        ("authorless", &r_authorless),
        ("empty", &r_empty),
    ];

    for (style_name, xml) in styles {
        let mut db = MockProcessor::new();
        db.set_style_text(xml);
        for (ref_name, refr) in refs {
            let expected = create_dfa::<Markup>(&db, refr).first_edges();
            let actual = compute_ref_first_edges(&db, refr);
            assert_eq!(
                actual, expected,
                "first_edges mismatch for style={}, ref={}",
                style_name, ref_name
            );
        }
    }

    let mut db = MockProcessor::new();
    db.set_style_text(note_ibid_csl);
    assert!(db.style_direct_deps().0.has_ibid);
    db.set_style_text(author_date_csl);
    assert!(!db.style_direct_deps().0.has_ibid);

    let eval_obs = |xml: &str, refr: &Reference| -> u8 {
        let mut db = MockProcessor::new();
        db.set_style_text(xml);
        let style = db.style();
        let locale = db.default_locale();
        let fmt = db.get_formatter();
        let (names_delimiter, name_el) = db.name_info_citation();
        let name_nfa_cache = std::cell::RefCell::new(super::NameNfaCache::default());
        let mut ctx = super::RefContext::from_parts_with_disamb_flag(
            &fmt,
            &style,
            &locale,
            refr,
            csl::Position::First,
            None,
            false,
            false,
            false,
            false,
            names_delimiter,
            name_el,
            crate::CiteOrBib::Citation,
            false,
        );
        ctx.first_edge_only = true;
        ctx.uses_explicit_year_suffix = Some(db.style_uses_explicit_year_suffix());
        ctx.name_nfa_cache = Some(&name_nfa_cache);
        ctx.observed_dyn.set(0);
        let mut state = crate::IrState::new();
        let _ = <csl::Style as super::Disambiguation<Markup>>::ref_ir(
            &*style,
            &db,
            &ctx,
            &mut state,
            Formatting::default(),
        );
        ctx.observed_dyn.get()
    };
    assert_eq!(eval_obs(author_date_csl, &r_single), 0);
    assert_eq!(eval_obs(author_date_csl, &r_multi), 0);
    assert_eq!(eval_obs(multi_author_csl, &r_single), 0);
    assert_ne!(eval_obs(multi_author_csl, &r_multi) & super::OBS_POSITION, 0);
    assert_ne!(eval_obs(note_ibid_csl, &r_single) & super::OBS_POSITION, 0);
}
