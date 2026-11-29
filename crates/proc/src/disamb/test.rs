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


