//! `author-only` and `suppress-author` cites, pinned to what citeproc-js 1.4.63 renders for the
//! same structure in the `styles-repo` corpus (`ankara-universitesi-sosyal-bilimler-enstitusu-hukuk-fakultesi`,
//! `health-and-human-rights-journal`, `oscola`, `law-citation-manual`).
//!
//! With `author-only` citeproc-js drops what every `cs:text`, `cs:number`, `cs:date` and later
//! `cs:names` node would output, and keeps the `cs:label`s and the affixes and delimiters of the
//! groups around what is left (`CSL.Util.substituteStart`, citeproc_commonjs.js:19596-19637).

use crate::prelude::*;
use crate::test::MockProcessor;
use citeproc_db::{ClusterId, ClusterNumber, IntraNote};
use citeproc_io::{Cite, CiteMode, Locator, Locators, Name, NumberLike, PersonName, Reference};
use csl::{CslType, LocatorType, NameVariable, NumberVariable, Variable};
use std::sync::Arc;

fn person(family: &str, given: &str) -> Name {
    Name::Person(PersonName {
        family: Some(family.into()),
        given: Some(given.into()),
        is_latin_cyrillic: true,
        ..Default::default()
    })
}

fn article(id: &str, family: &str, page: &str) -> Reference {
    let mut r = Reference::empty(id.into(), CslType::ArticleJournal);
    r.name
        .insert(NameVariable::Author, vec![person(family, "Kenji")]);
    r.ordinary
        .insert(Variable::Title, "Workforce planning".into());
    r.number
        .insert(NumberVariable::Page, NumberLike::Str(page.into()));
    r
}

fn with_mode(id: &str, mode: CiteMode) -> Cite<crate::Markup> {
    let mut c = Cite::basic(id);
    c.mode = Some(mode);
    c
}

fn with_page_locator(id: &str, page: &str) -> Cite<crate::Markup> {
    let mut c = Cite::basic(id);
    c.locators = Some(Locators::Single(Locator {
        locator: NumberLike::Str(page.into()),
        loc_type: LocatorType::Page,
    }));
    c
}

fn one_in_text_cluster(style: &str, refs: Vec<Reference>, cite: Cite<crate::Markup>) -> String {
    let mut db = MockProcessor::new();
    db.insert_references(refs);
    db.set_style_text(style);
    db.init_clusters(vec![(
        ClusterId::new(1),
        ClusterNumber::InText(1),
        vec![cite],
    )]);
    db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
    db.built_cluster(ClusterId::new(1)).to_string()
}

#[test]
fn author_only_keeps_the_label_of_a_group_whose_variable_exists() {
    // `ankara-...`, `health-and-human-rights-journal`: `K. Yamamoto, A. Lindqvist, and K. Mensah, pp.`
    // The `<text variable="page"/>` and the title are dropped, the group delimiter and the
    // label stay, and the layout prefix and suffix go.
    let style = r#"<?xml version="1.0" encoding="utf-8"?>
        <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
          <macro name="author"><names variable="author"><name form="short"/></names></macro>
          <citation>
            <layout prefix="(" suffix=")" delimiter="; ">
              <group delimiter=", ">
                <text macro="author"/>
                <text variable="title"/>
                <group delimiter=" ">
                  <label variable="page" form="short"/>
                  <text variable="page"/>
                </group>
              </group>
            </layout>
          </citation>
        </style>"#;
    let refs = || vec![article("a1", "Yamamoto", "12-15")];
    assert_eq!(
        one_in_text_cluster(style, refs(), with_mode("a1", CiteMode::AuthorOnly)),
        "Yamamoto, pp."
    );
    // a group whose variable is missing is dropped with its label
    let mut no_page = refs();
    no_page[0].number.remove(&NumberVariable::Page);
    assert_eq!(
        one_in_text_cluster(style, no_page, with_mode("a1", CiteMode::AuthorOnly)),
        "Yamamoto"
    );
}

#[test]
fn author_only_drops_the_locator_and_its_label() {
    // citeproc-js puts `locator` into `done_vars` for an author-only item
    // (citeproc_commonjs.js:11442), so the group of `<label variable="locator"/>` and
    // `<text variable="locator"/>` is empty.
    let style = r#"<?xml version="1.0" encoding="utf-8"?>
        <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
          <citation>
            <layout delimiter="; ">
              <group delimiter=", ">
                <names variable="author"><name form="short"/></names>
                <group delimiter=" ">
                  <label variable="locator" form="short"/>
                  <text variable="locator"/>
                </group>
              </group>
            </layout>
          </citation>
        </style>"#;
    let refs = vec![article("a1", "Yamamoto", "12-15")];
    let mut cite = with_page_locator("a1", "12");
    cite.mode = Some(CiteMode::AuthorOnly);
    assert_eq!(one_in_text_cluster(style, refs, cite), "Yamamoto");
}

#[test]
fn author_only_keeps_the_first_reference_note_number_label() {
    // `oscola`: `Yamamoto, Lindqvist and Mensah (n)` for the author-only cite, and
    // `Yamamoto, Lindqvist and Mensah (n 3).` for an ordinary subsequent cite.
    let style = r#"<?xml version="1.0" encoding="utf-8"?>
        <style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
          <locale>
            <terms>
              <term form="short" name="first-reference-note-number">
                <single>n.</single>
                <multiple>nn.</multiple>
              </term>
            </terms>
          </locale>
          <macro name="label-first-reference-note-number">
            <group delimiter=" ">
              <label form="short" strip-periods="true" variable="first-reference-note-number"/>
              <text variable="first-reference-note-number"/>
            </group>
          </macro>
          <citation>
            <layout delimiter="; " suffix=".">
              <choose>
                <if position="subsequent">
                  <group delimiter=" ">
                    <names variable="author"><name form="short"/></names>
                    <text macro="label-first-reference-note-number" prefix="(" suffix=")"/>
                  </group>
                </if>
                <else>
                  <names variable="author"><name form="short"/></names>
                </else>
              </choose>
            </layout>
          </citation>
        </style>"#;
    let mut db = MockProcessor::new();
    db.insert_references(vec![
        article("a1", "Yamamoto", "12-15"),
        article("b1", "Brandt", "20-25"),
    ]);
    db.set_style_text(style);
    db.init_clusters(vec![
        (
            ClusterId::new(1),
            ClusterNumber::Note(IntraNote::Single(1)),
            vec![Cite::basic("a1")],
        ),
        (
            ClusterId::new(2),
            ClusterNumber::Note(IntraNote::Single(2)),
            vec![Cite::basic("b1")],
        ),
        (
            ClusterId::new(3),
            ClusterNumber::Note(IntraNote::Single(3)),
            vec![with_mode("a1", CiteMode::AuthorOnly)],
        ),
        (
            ClusterId::new(4),
            ClusterNumber::Note(IntraNote::Single(4)),
            vec![Cite::basic("b1")],
        ),
    ]);
    db.set_clusters_ordered(Arc::new(vec![
        ClusterId::new(1),
        ClusterId::new(2),
        ClusterId::new(3),
        ClusterId::new(4),
    ]));
    assert_eq!(db.built_cluster(ClusterId::new(3)).as_str(), "Yamamoto (n)");
    assert_eq!(db.built_cluster(ClusterId::new(4)).as_str(), "Brandt (n 2).");
}

#[test]
fn a_term_in_front_of_the_names_does_not_stop_author_only_or_suppress_author() {
    // `law-citation-manual`: `<group delimiter="，"><text term="op-cit"/><text macro="author-short"
    // suffix="书"/>...</group>` renders `K. Yamamoto等书` for the author-only cite and the
    // bare term for the suppress-author one. citeproc-js drops every `cs:text` of an author-only
    // cite, whatever its place, and only suppresses `cs:names` while nothing but terms and
    // labels were rendered (citeproc_commonjs.js:19598-19611).
    let style = r#"<?xml version="1.0" encoding="utf-8"?>
        <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
          <macro name="author-short">
            <names variable="author"><name form="short"/></names>
          </macro>
          <citation>
            <layout delimiter="; ">
              <group delimiter=", ">
                <text term="and"/>
                <text macro="author-short" suffix="!"/>
              </group>
            </layout>
          </citation>
        </style>"#;
    let refs = || vec![article("a1", "Yamamoto", "12-15")];
    assert_eq!(
        one_in_text_cluster(style, refs(), with_mode("a1", CiteMode::AuthorOnly)),
        "Yamamoto!"
    );
    assert_eq!(
        one_in_text_cluster(style, refs(), with_mode("a1", CiteMode::SuppressAuthor)),
        "and"
    );
}
