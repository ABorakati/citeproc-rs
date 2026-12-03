//! A name list that et-al cuts short is wrapped once more in the `cs:name` formatting, as
//! citeproc-js's `_joinEtAl` does (citeproc_commonjs.js:12772-12789, `this._getToken("name")`):
//! each name carries the `cs:name` decorations, and so does the whole list with its et-al term.
//! A list that is not cut short (`_joinAnd`) has no such wrapper.
//!
//! The expected strings are the citeproc-js 1.4.63 output of the same name elements in the
//! styles-repo parity corpus (`styles-repo/palaeontographica-abteilung-b-palaeobotany-palaeophytology`,
//! `styles-repo/din-1505-2`, `styles-repo/archiv-fur-die-civilistische-praxis`), with the en-US
//! et-al term.

use crate::engine::{CiteInput, ClusterInput, Engine, OutputFormatKind};
use citeproc_io::output::markup::FormatOptions;
use citeproc_io::Reference;
use serde_json::{json, Value};

fn style(name: &str, citation_attrs: &str, layout: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?><style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0"><info><title>t</title><id>t</id><updated>2020-01-01T00:00:00+00:00</updated></info><citation {citation_attrs}><layout delimiter="; ">{layout}</layout></citation><bibliography><layout><names variable="author">{name}</names></layout></bibliography></style>"#
    )
}

fn item(id: &str, title: &str, families: &[&str]) -> Value {
    let authors: Vec<Value> = families
        .iter()
        .map(|family| json!({ "family": family, "given": "Ann" }))
        .collect();
    json!({
        "id": id,
        "type": "article-journal",
        "title": title,
        "author": authors,
        "issued": { "date-parts": [[2020]] }
    })
}

fn citation(style_xml: &str, items: &[Value], ids: &[&str]) -> String {
    let mut engine = Engine::new(style_xml, None, false, None).unwrap();
    engine.set_output_format(OutputFormatKind::Html);
    engine.set_format_options(FormatOptions::test_suite());
    engine.update_items(
        items
            .iter()
            .map(|v| serde_json::from_value::<Reference>(v.clone()).unwrap()),
    );
    let cites = ids.iter().map(|id| CiteInput::new(*id)).collect();
    let cluster = ClusterInput::new(Some("c0".to_owned()), cites, 0);
    let rendered = engine.rebuild_processor_state(vec![cluster], None).unwrap();
    rendered[0].2.trim().to_owned()
}

const THREE: &[&str] = &["Yamamoto", "Lindqvist", "Mensah"];

fn names_only(name: &str) -> String {
    style(
        name,
        r#"et-al-min="3" et-al-use-first="1""#,
        &format!(r#"<names variable="author">{name}</names>"#),
    )
}

#[test]
fn small_caps_name_wraps_the_et_al_list() {
    let xml = names_only(r#"<name form="short" font-variant="small-caps"/>"#);
    assert_eq!(
        citation(&xml, &[item("a", "A", THREE)], &["a"]),
        r#"<span style="font-variant:small-caps;"><span style="font-variant:small-caps;">Yamamoto</span> et al.</span>"#
    );
}

#[test]
fn normal_et_al_keeps_its_span_inside_the_small_caps_wrapper() {
    let xml = names_only(
        r#"<name form="short" font-variant="small-caps"/><et-al font-variant="normal"/>"#,
    );
    assert_eq!(
        citation(&xml, &[item("a", "A", THREE)], &["a"]),
        r#"<span style="font-variant:small-caps;"><span style="font-variant:small-caps;">Yamamoto</span> <span style="font-variant:normal;">et al.</span></span>"#
    );
}

#[test]
fn italic_name_wraps_the_et_al_list_in_a_second_italic_tag() {
    let xml = names_only(r#"<name form="short" font-style="italic"/>"#);
    assert_eq!(
        citation(&xml, &[item("a", "A", THREE)], &["a"]),
        "<i><i>Yamamoto</i> et al.</i>"
    );
}

#[test]
fn a_list_that_is_not_cut_short_has_no_wrapper() {
    let xml = names_only(r#"<name form="short" and="text" font-variant="small-caps"/>"#);
    assert_eq!(
        citation(&xml, &[item("a", "A", &["Brandt", "Ruiz"])], &["a"]),
        r#"<span style="font-variant:small-caps;">Brandt</span> and <span style="font-variant:small-caps;">Ruiz</span>"#
    );
}

/// The wrapper must not stop the cite from matching its own reference during disambiguation:
/// two references with the same names and year still get year suffixes.
#[test]
fn wrapped_et_al_list_still_disambiguates_with_year_suffixes() {
    let name = r#"<name form="short" font-variant="small-caps"/>"#;
    let xml = style(
        name,
        r#"et-al-min="3" et-al-use-first="1" disambiguate-add-year-suffix="true""#,
        &format!(
            r#"<group delimiter=" "><names variable="author">{name}</names><date variable="issued"><date-part name="year"/></date></group>"#
        ),
    );
    assert_eq!(
        citation(
            &xml,
            &[item("a", "A", THREE), item("b", "B", THREE)],
            &["a", "b"]
        ),
        r#"<span style="font-variant:small-caps;"><span style="font-variant:small-caps;">Yamamoto</span> et al.</span> 2020a; <span style="font-variant:small-caps;"><span style="font-variant:small-caps;">Yamamoto</span> et al.</span> 2020b"#
    );
}
