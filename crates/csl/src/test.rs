// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2020 Corporation for Digital Scholarship

use super::*;

#[test]
fn features() {
    assert_snapshot_parse!(Features, r#"<features></features>"#);
    assert_snapshot_parse!(
        Features,
        r#"
        <features>
            <feature name="condition-date-parts" />
            <feature name="edtf-dates" />
        </features>
    "#
    );
    assert_snapshot_err!(
        Features,
        r#"
        <features>
            <feature name="edtf-dates" />
            <feature name="UNRECOGNIZED-FEATURE" />
            <feature name="SECOND-UNRECOGNIZED-FEATURE" />
        </features>
    "#
    );
}

#[test]
fn intext() {
    let features = Features {
        custom_intext: true,
        ..Default::default()
    };
    let options = ParseOptions {
        allow_no_info: true,
        features: Some(features),
        ..Default::default()
    };
    assert_snapshot_parse!(
        InText,
        r#"<intext><layout><text variable="title"/></layout></intext>"#
    );
    assert_snapshot_parse!(
        Style,
        r#"<style class="in-text">
            <citation><layout></layout></citation>
            <intext><layout><text variable="title" /></layout></intext>
        </style>"#,
        options.clone()
    );
    // <intext> is also accepted without an explicit <features> block (citeproc-js compatibility)
    let style_no_feat = Style::parse_for_test(
        indoc::indoc!(
            r#"<style class="in-text">
                <citation><layout></layout></citation>
                <intext><layout></layout></intext>
            </style>"#
        ),
        None,
    )
    .expect("<intext> should parse without explicit feature flag");
    assert!(style_no_feat.intext.is_some());
}

#[test]
fn unsupported_version() {
    assert_snapshot_err!(
        Style,
        r#"
        <style version="999.0" class="in-text">
            <citation><layout></layout></citation>
        </style>
    "#
    );
}

#[test]
fn unrecognised_macros() {
    assert_snapshot_err!(
        Style,
        r#"
        <style version="1.0" class="in-text">
            <citation>
                <layout>
                    <text macro="unknown" />
                </layout>
            </citation>
        </style>
    "#
    );
    assert_snapshot_err!(
        Style,
        r#"
        <style version="1.0" class="in-text">
            <citation>
                <sort>
                    <key macro="unknown" />
                </sort>
                <layout></layout>
            </citation>
        </style>
    "#
    );
    assert_snapshot_err!(
        Style,
        r#"
        <style version="1.0" class="in-text">
            <citation><layout></layout></citation>
            <bibliography>
                <sort>
                    <key macro="unknown" />
                </sort>
                <layout></layout>
            </bibliography>
        </style>
    "#
    );
    assert_snapshot_parse!(
        Style,
        r#"
        <style version="1.0" class="in-text">
            <macro name="known" />
            <citation>
                <layout>
                    <text macro="known" />
                </layout>
            </citation>
        </style>
    "#
    );
}

#[test]
fn missing_info() {
    // Externally, missing info should fail.
    insta::assert_debug_snapshot!(crate::Style::parse(::indoc::indoc!(
        r#"
            <style version="1.0.1" class="in-text">
                <citation><layout></layout></citation>
            </style>
        "#
    ))
    .expect_err("should have failed with errors"));
    // But internally we can ignore it.
    assert_snapshot_parse!(
        Style,
        r#"
        <style version="1.0.1" class="in-text">
            <citation><layout></layout></citation>
        </style>
    "#
    );
}

/// A DTD is accepted, and another namespace's attribute never stands in for an unprefixed one.
#[test]
fn dtd_and_foreign_namespace_attributes() {
    let plain = r#"<style version="1.0.1" class="in-text">
        <citation><layout><text variable="title" /></layout></citation>
    </style>"#;
    let decorated = r#"<!DOCTYPE style>
    <style xmlns:q="u" version="1.0.1" class="in-text">
        <citation><layout><text q:value="x" q:term="page" variable="title" /></layout></citation>
    </style>"#;
    assert_eq!(
        format!("{:?}", Style::parse_for_test(decorated, None).unwrap()),
        format!("{:?}", Style::parse_for_test(plain, None).unwrap()),
    );
}

#[test]
fn wrong_tag_name() {
    assert_snapshot_err!(
        Style,
        r#"
        <stylo version="1.0.1" class="in-text">
            <citation><layout></layout></citation>
        </stylo>
    "#
    );
    assert_snapshot_err!(
        Locale,
        r#"
        <localzzz xml:lang="en-US" version="1.0.1" class="in-text">
        </localzzz>
    "#
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn test_all_official_locales() {
    use std::fs;
    use std::path::Path;
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../locales/data");
    let mut entries: Vec<_> = fs::read_dir(&dir)
        .expect("read locales/data dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .map_or(false, |n| n.starts_with("locales-") && n.ends_with(".xml"))
        })
        .collect();
    entries.sort();
    assert!(
        entries.len() >= 63,
        "expected at least 63 locale files, found {}",
        entries.len()
    );
    let mut failures = Vec::new();
    for path in &entries {
        let xml = fs::read_to_string(path).expect("read locale xml");
        if let Err(e) = Locale::parse(&xml) {
            failures.push((
                path.file_name().unwrap().to_string_lossy().into_owned(),
                format!("{}", e),
            ));
        }
    }
    if !failures.is_empty() {
        for (name, err) in &failures {
            eprintln!("LOCALE FAIL {}: {}", name, err);
        }
        panic!(
            "{} / {} locale files failed to parse",
            failures.len(),
            entries.len()
        );
    }
}

#[test]
fn test_csl_102_features() {
    let xml = indoc::indoc!(
        r#"
        <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0.2"
               default-locale="en-US-x-sort-ja-alalc97" page-range-format="chicago-16">
          <info>
            <id>http://example.org/csl-102</id>
            <title>CSL 1.0.2 Test</title>
            <updated>2024-01-01T00:00:00</updated>
            <issn>1234-5678</issn>
            <issn>8765-4321</issn>
          </info>
          <locale xml:lang="en">
            <terms>
              <term name="editor-translator" form="short">ed. &amp; trans.</term>
              <term name="advance-online-publication">advance online publication</term>
              <term name="review-of">review of</term>
              <term name="hearing" form="verb">testimony of</term>
            </terms>
          </locale>
          <citation>
            <layout>
              <choose>
                <if type="software standard periodical collection document event performance classic hearing regulation" match="any">
                  <number variable="version"/>
                  <number variable="part-number"/>
                  <number variable="supplement-number"/>
                  <number variable="printing-number"/>
                  <label variable="version" form="short"/>
                  <label variable="section" form="symbol"/>
                  <text variable="volume-title"/>
                  <text variable="event-title"/>
                  <text variable="part-title"/>
                  <text variable="reviewed-genre"/>
                  <text variable="archive_collection"/>
                  <text variable="citation-key"/>
                  <date variable="available-date" form="text"/>
                  <names variable="editor-translator chair compiler contributor curator executive-producer guest host narrator organizer performer producer script-writer series-creator"/>
                  <text term="advance-online-publication"/>
                  <text term="preprint"/>
                  <text term="review-of"/>
                  <text term="original-work-published"/>
                  <text term="hearing" form="verb"/>
                  <text term="volume" form="verb-short"/>
                </if>
                <else-if locator="act appendix article-locator canon elocation equation rule scene subsection table timestamp title title-locator" match="any">
                  <text variable="locator"/>
                </else-if>
              </choose>
            </layout>
          </citation>
        </style>
        "#
    );
    let style = Style::parse(xml).expect("CSL 1.0.2 style should parse cleanly");
    assert_eq!(style.page_range_format, Some(PageRangeFormat::Chicago16));
    assert_eq!(style.default_locale, Some(Lang::en_us()));

    // Also test chicago-15
    assert_eq!(
        PageRangeFormat::get_attr("chicago-15", &Features::default()),
        Ok(PageRangeFormat::Chicago15)
    );
}

#[test]
fn test_cslm_features() {
    let xml = indoc::indoc!(
        r#"
        <style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.1mlz1" default-locale="ja-JP-x-translit-ja-alalc97">
          <info>
            <id>http://example.org/cslm</id>
            <title>CSL-M Test</title>
            <updated>2024-01-01T00:00:00Z</updated>
          </info>
          <locale>
            <court-class name="admin" country="fi" courts="hao kho"/>
            <terms>
              <term name="number-00">UN Sales No.</term>
              <term name="paragraph" form="static">[para]</term>
            </terms>
          </locale>
          <citation>
            <layout locale="ja">
              <text term="number-00"/>
              <date variable="issued">
                <date-part name="year" form="imperial"/>
              </date>
              <alternative prefix="(" suffix=")">
                <alternative-text/>
              </alternative>
            </layout>
            <layout>
              <choose>
                <if>
                  <conditions match="all">
                    <condition has-to-month-or-season="issued" has-year-only="issued" has-day="issued"/>
                    <condition context="alternative" container-subsequent="true" has-subunit="true" country="at" court-class="o1" is-multiple="author" cite-form="short"/>
                    <condition disambiguate="check-ambiguity-and-backreference" position="container-subsequent"/>
                  </conditions>
                  <names variable="author">
                    <name/>
                    <institution and="none" institution-parts="short-long"/>
                  </names>
                  <label variable="locator" form="static"/>
                  <number variable="version" text-case="normal"/>
                </if>
              </choose>
            </layout>
          </citation>
        </style>
        "#
    );
    let style = Style::parse(xml).expect("CSL-M 1.1mlz1 style should parse cleanly");
    assert_eq!(style.citation.locale_layouts.len(), 1);
    assert!(style.features.condition_date_parts);
    assert!(style.features.conditions);
}

#[test]
fn test_forward_compatible_open_ended_parsing() {
    let xml = indoc::indoc!(
        r#"
        <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.3"
               page-range-format="chicago-25" future-style-attr="enabled">
          <info>
            <id>http://example.org/future</id>
            <title>Future CSL 1.3 Style</title>
            <updated>2030-01-01T00:00:00Z</updated>
            <category field="quantum-computing"/>
          </info>
          <future-top-level-section foo="bar"/>
          <locale xml:lang="en-US">
            <terms>
              <term name="future-custom-term">Future Term</term>
              <term name="future-custom-term" form="short">Fut.</term>
            </terms>
          </locale>
          <citation>
            <sort>
              <key variable="future-sort-var"/>
            </sort>
            <layout>
              <choose>
                <if type="future-item-type" variable="future-var" is-numeric="future-num" locator="future-loc" future-condition="yes">
                  <text variable="future-var"/>
                  <text term="future-custom-term" form="short"/>
                  <number variable="future-num"/>
                  <label variable="future-num"/>
                  <date variable="future-date" form="text"/>
                  <names variable="author future-role"/>
                  <future-body-element attr="123"/>
                </if>
              </choose>
            </layout>
          </citation>
        </style>
        "#
    );
    let style = Style::parse(xml).expect("Future/custom CSL style should parse cleanly");
    let loc = style
        .locale_overrides
        .get(&Some(Lang::en_us()))
        .expect("inline en-US locale");
    assert_eq!(
        loc.get_custom_term(&Atom::from("future-custom-term"), TermFormExtended::Short, false),
        Some("Fut.")
    );
    assert_eq!(
        loc.get_custom_term(&Atom::from("future-custom-term"), TermFormExtended::Long, false),
        Some("Future Term")
    );
}

#[test]
fn test_phase8_date_part_flags_and_nested_display() {
    let xml = indoc::indoc!(
        r#"
        <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
          <info>
            <id>http://example.org/phase8</id>
            <title>Phase 8 Test</title>
            <updated>2024-01-01T00:00:00</updated>
          </info>
          <macro name="m">
            <text term="in" display="right-inline"/>
            <date form="numeric" variable="accessed">
              <date-part name="day"/>
              <date-part name="month" form="numeric-leading-zeros" strip-periods="true"/>
              <date-part name="year"/>
            </date>
          </macro>
          <citation>
            <layout><text variable="title"/></layout>
          </citation>
          <bibliography>
            <layout>
              <group display="block">
                <text variable="title" display="left-margin"/>
              </group>
              <group>
                <text macro="m" display="left-margin"/>
              </group>
            </layout>
          </bibliography>
        </style>
        "#
    );
    let style = Style::parse(xml).expect("style parses");
    let mac = style.macros.get(&SmartString::from("m")).unwrap();
    match &mac[0] {
        Element::Text(t) => assert_eq!(t.display, None),
        other => panic!("expected Text, got {:?}", other),
    }
    match &mac[1] {
        Element::Date(d) => match d.as_ref() {
            BodyDate::Local(ld) => {
                assert!(!ld.date_parts[0].has_explicit_form);
                assert!(!ld.date_parts[0].has_explicit_strip_periods);
                assert!(ld.date_parts[1].has_explicit_form);
                assert!(ld.date_parts[1].has_explicit_strip_periods);
                assert!(!ld.date_parts[2].has_explicit_form);
            }
            other => panic!("expected Local date, got {:?}", other),
        },
        other => panic!("expected Date, got {:?}", other),
    }
    let bib = style.bibliography.as_ref().unwrap();
    match &bib.layout.elements[0] {
        Element::Group(g) => {
            assert_eq!(g.display, Some(DisplayMode::Block));
            match &g.elements[0] {
                Element::Text(t) => assert_eq!(t.display, None),
                other => panic!("expected Text, got {:?}", other),
            }
        }
        other => panic!("expected Group, got {:?}", other),
    }
    match &bib.layout.elements[1] {
        Element::Group(g) => {
            assert_eq!(g.display, None);
            match &g.elements[0] {
                Element::Text(t) => assert_eq!(t.display, None),
                other => panic!("expected Text, got {:?}", other),
            }
        }
        other => panic!("expected Group, got {:?}", other),
    }
}



fn style_with_macros(macros: &str) -> String {
    format!(
        r#"<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">{}<citation><layout><text macro="a"/></layout></citation></style>"#,
        macros
    )
}

fn parse_err_message(xml: &str) -> String {
    match Style::parse_for_test(xml, None) {
        Err(StyleError::Invalid(CslError(errs))) => errs
            .iter()
            .map(|e| e.message.clone())
            .collect::<Vec<_>>()
            .join("\n"),
        other => panic!("expected invalid style error, got {:?}", other),
    }
}

#[test]
fn self_recursive_macro_is_rejected() {
    let msg = parse_err_message(&style_with_macros(
        r#"<macro name="a"><text macro="a"/></macro>"#,
    ));
    assert!(
        msg.contains("macro recursion is not allowed: `a` -> `a`"),
        "{}",
        msg
    );
}

#[test]
fn mutually_recursive_macros_are_rejected() {
    let msg = parse_err_message(&style_with_macros(
        r#"<macro name="a"><group><text macro="b"/></group></macro>
           <macro name="b"><names variable="author"><substitute><text macro="c"/></substitute></names></macro>
           <macro name="c"><choose><if type="book"><text value="x"/></if><else-if type="thesis"><text macro="a"/></else-if></choose></macro>"#,
    ));
    assert!(
        msg.contains("macro recursion is not allowed: `a` -> `b` -> `c` -> `a`"),
        "{}",
        msg
    );
}

#[test]
fn shared_acyclic_macros_are_accepted() {
    // Diamond: a -> b, a -> c, b -> d, c -> d. Not a cycle.
    let xml = style_with_macros(
        r#"<macro name="a"><text macro="b"/><text macro="c"/><text macro="d"/></macro>
           <macro name="b"><text macro="d"/></macro>
           <macro name="c"><text macro="d"/><text macro="d"/></macro>
           <macro name="d"><text variable="title"/></macro>"#,
    );
    Style::parse_for_test(&xml, None).expect("acyclic macros parse");
}

#[test]
fn doubling_macro_dag_is_rejected() {
    let mut macros = String::new();
    for i in 0..20 {
        let name = if i == 0 {
            "a".to_string()
        } else {
            format!("d{}", i)
        };
        macros.push_str(&format!(
            r#"<macro name="{}"><group><text macro="d{}"/><text macro="d{}"/></group></macro>"#,
            name,
            i + 1,
            i + 1
        ));
    }
    macros.push_str(r#"<macro name="d20"><text variable="title"/></macro>"#);
    let xml = style_with_macros(&macros);
    let msg = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(move || parse_err_message(&xml))
        .unwrap()
        .join()
        .expect("no stack overflow / panic");
    assert!(msg.contains("expands to more than"), "{}", msg);
}

#[test]
fn long_macro_chain_and_deep_groups_are_rejected_on_2mib_stack() {
    let mut macros = String::new();
    for i in 0..5_000 {
        let name = if i == 0 {
            "a".to_string()
        } else {
            format!("m{}", i)
        };
        if i + 1 < 5_000 {
            macros.push_str(&format!(
                r#"<macro name="{}"><text macro="m{}"/></macro>"#,
                name,
                i + 1
            ));
        } else {
            macros.push_str(&format!(
                r#"<macro name="{}"><text value="x"/></macro>"#,
                name
            ));
        }
    }
    let chain_xml = style_with_macros(&macros);
    let chain_msg = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(move || parse_err_message(&chain_xml))
        .unwrap()
        .join()
        .expect("no stack overflow / panic");
    assert!(chain_msg.contains("nested macro calls"), "{}", chain_msg);

    let depth = 5_000;
    let group_xml = format!(
        r#"<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0"><citation><layout>{}<text value="x"/>{}</layout></citation></style>"#,
        "<group>".repeat(depth),
        "</group>".repeat(depth)
    );
    let group_msg = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(move || parse_err_message(&group_xml))
        .unwrap()
        .join()
        .expect("no stack overflow / panic");
    assert!(group_msg.contains("nested too deeply"), "{}", group_msg);
}

#[test]
fn style_with_20x_depth_and_saturation_handles_cleanly() {
    // Sort-key macro DAG that doubles 100 times (saturates u64).
    let mut macros = String::new();
    for i in 0..100 {
        macros.push_str(&format!(
            r#"<macro name="s{}"><group><text macro="s{}"/><text macro="s{}"/></group></macro>"#,
            i,
            i + 1,
            i + 1
        ));
    }
    macros.push_str(r#"<macro name="s100"><text variable="title"/></macro>"#);
    let sort_xml = format!(
        r#"<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
            {}
            <citation><sort><key macro="s0"/></sort><layout><text variable="title"/></layout></citation>
        </style>"#,
        macros
    );
    let msg = parse_err_message(&sort_xml);
    assert!(msg.contains("expands to more than"), "{}", msg);

    // Unused doubling macro DAG should not break parsing a normal style.
    let unused_xml = format!(
        r#"<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
            {}
            <citation><layout><text variable="title"/></layout></citation>
        </style>"#,
        macros
    );
    Style::parse_for_test(&unused_xml, None).expect("unused doubling macros parse without overflow");

    // Verify styles just under the XML and macro depth limits still parse on a 2 MiB debug stack.
    let deep_groups = MAX_XML_NESTING_DEPTH - 4; // account for <style><citation><layout> + <text>
    let deep_xml = format!(
        r#"<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0"><citation><layout>{}<text value="x"/>{}</layout></citation></style>"#,
        "<group>".repeat(deep_groups),
        "</group>".repeat(deep_groups)
    );
    let mut chain = String::new();
    for i in 0..MAX_MACRO_CALL_DEPTH {
        let name = if i == 0 {
            "a".to_string()
        } else {
            format!("m{}", i)
        };
        if i + 1 < MAX_MACRO_CALL_DEPTH {
            chain.push_str(&format!(
                r#"<macro name="{}"><text macro="m{}"/></macro>"#,
                name,
                i + 1
            ));
        } else {
            chain.push_str(&format!(
                r#"<macro name="{}"><text value="x"/></macro>"#,
                name
            ));
        }
    }
    let deep_macro_xml = style_with_macros(&chain);
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            Style::parse_for_test(&deep_xml, None).expect("XML just under limit parses");
            Style::parse_for_test(&deep_macro_xml, None)
                .expect("macro chain just under limit parses");
        })
        .unwrap()
        .join()
        .expect("no stack overflow on 2 MiB debug stack");
}

#[test]
fn overlong_macro_chain_is_rejected() {
    let n = MAX_MACRO_CALL_DEPTH + 5;
    let mut macros = String::new();
    for i in 0..n {
        let name = if i == 0 {
            "a".to_string()
        } else {
            format!("m{}", i)
        };
        if i + 1 < n {
            macros.push_str(&format!(
                r#"<macro name="{}"><text macro="m{}"/></macro>"#,
                name,
                i + 1
            ));
        } else {
            macros.push_str(&format!(
                r#"<macro name="{}"><text value="x"/></macro>"#,
                name
            ));
        }
    }
    let msg = parse_err_message(&style_with_macros(&macros));
    assert!(msg.contains("nested macro calls"), "{}", msg);
}

#[test]
fn deeply_nested_style_is_rejected_without_overflow() {
    let depth = 100_000;
    let xml = format!(
        r#"<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0"><citation><layout>{}<text value="x"/>{}</layout></citation></style>"#,
        "<group>".repeat(depth),
        "</group>".repeat(depth)
    );
    // Run on a small-stack thread so an unbounded recursive descent would fail loudly.
    let msg = std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(move || parse_err_message(&xml))
        .unwrap()
        .join()
        .expect("no stack overflow / panic");
    assert!(msg.contains("nested too deeply"), "{}", msg);

    // Moderately nested styles are still fine.
    let ok = format!(
        r#"<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0"><citation><layout>{}<text value="x"/>{}</layout></citation></style>"#,
        "<group>".repeat(40),
        "</group>".repeat(40)
    );
    Style::parse_for_test(&ok, None).expect("40-deep style parses");
}

#[test]
fn deeply_nested_locale_is_rejected() {
    let depth = 10_000;
    let xml = format!(
        r#"<locale xmlns="http://purl.org/net/xbiblio/csl" version="1.0" xml:lang="en-US">{}{}</locale>"#,
        "<terms>".repeat(depth),
        "</terms>".repeat(depth)
    );
    assert!(Locale::parse(&xml).is_err());
}

#[test]
fn compiled_cond_set_and_bit_indices() {
    use crate::attr::IntoEnumIterator;
    use crate::FnvHashSet;

    // Every CslType has a unique single-bit mask.
    let mut seen_types = 0u64;
    for ty in <CslType as IntoEnumIterator>::iter() {
        let m = ty.bit_mask();
        assert_eq!(m.count_ones(), 1);
        assert_eq!(seen_types & m, 0, "duplicate CslType bit for {:?}", ty);
        seen_types |= m;
    }

    // Representative variable bit_index layout check across words 0, 1 (0..32, 32..64), 2.
    let (w_ord, b_ord) = AnyVariable::Ordinary(Variable::Title).bit_index();
    assert_eq!(w_ord, 0);
    assert_eq!(b_ord.count_ones(), 1);

    let (w_num, b_num) = AnyVariable::Number(NumberVariable::Volume).bit_index();
    assert_eq!(w_num, 1);
    assert_eq!(b_num.count_ones(), 1);
    assert!(b_num.trailing_zeros() < 32);

    let (w_name, b_name) = AnyVariable::Name(NameVariable::Author).bit_index();
    assert_eq!(w_name, 1);
    assert_eq!(b_name.count_ones(), 1);
    assert!(b_name.trailing_zeros() >= 32);

    let (w_date, b_date) = AnyVariable::Date(DateVariable::Issued).bit_index();
    assert_eq!(w_date, 2);
    assert_eq!(b_date.count_ones(), 1);

    // Fast type + variable CondSet.
    let mut fast_set = FnvHashSet::default();
    fast_set.insert(Cond::Type(CslType::Book));
    fast_set.insert(Cond::Variable(AnyVariable::Ordinary(Variable::Title)));
    fast_set.insert(Cond::Variable(AnyVariable::Ordinary(Variable::CitationLabel)));
    fast_set.insert(Cond::Variable(AnyVariable::Ordinary(Variable::JournalAbbreviation)));
    fast_set.insert(Cond::Variable(AnyVariable::Ordinary(Variable::ContainerTitleShort)));
    fast_set.insert(Cond::Variable(AnyVariable::Ordinary(Variable::YearSuffix)));
    fast_set.insert(Cond::Variable(AnyVariable::Name(NameVariable::Author)));
    fast_set.insert(Cond::Variable(AnyVariable::Date(DateVariable::Issued)));
    let cs = CondSet::new(Match::All, fast_set);
    assert!(!cs.compiled.has_slow_conds);
    assert!(!cs.compiled.has_disambiguate);
    assert!(cs.compiled.has_type_cond);
    assert_eq!(cs.compiled.type_mask, CslType::Book.bit_mask());
    assert_eq!(cs.compiled.var_cond_count, 7);

    // PageFirst, Hereinafter, Locator, and Disambiguate must mark has_slow_conds.
    for slow in [
        Cond::Variable(AnyVariable::Number(NumberVariable::PageFirst)),
        Cond::Variable(AnyVariable::Number(NumberVariable::Locator)),
        Cond::Variable(AnyVariable::Ordinary(Variable::Hereinafter)),
        Cond::Disambiguate(true),
    ] {
        let mut s = FnvHashSet::default();
        s.insert(slow.clone());
        let compiled = CondSet::compile_conds(&s);
        assert!(compiled.has_slow_conds, "expected slow for {:?}", slow);
        assert_eq!(
            compiled.has_disambiguate,
            matches!(slow, Cond::Disambiguate(_))
        );
    }
}

fn style_with_layout(layout: &str) -> String {
    format!(
        r#"<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0"><info><title>t</title><id>t</id><updated>2020-01-01T00:00:00+00:00</updated></info><citation><layout>{}</layout></citation></style>"#,
        layout
    )
}

#[test]
fn unknown_match_value_is_a_style_error() {
    // citeproc-js throws `state.fun.match[this.match] is not a function`.
    for m in ["some", "", "Any", "ALL"] {
        let body = format!(
            r#"<choose><if type="book" match="{}"><text value="y"/></if></choose>"#,
            m
        );
        assert!(
            Style::parse_for_test(&style_with_layout(&body), None).is_err(),
            "if match={:?}",
            m
        );
        let body = format!(
            r#"<choose><if><conditions match="{}"><condition type="book"/></conditions><text value="y"/></if></choose>"#,
            m
        );
        assert!(
            Style::parse_for_test(&style_with_layout(&body), None).is_err(),
            "conditions match={:?}",
            m
        );
    }
    for m in ["any", "all", "none", "nand"] {
        let body = format!(
            r#"<choose><if type="book" match="{}"><text value="y"/></if></choose>"#,
            m
        );
        Style::parse_for_test(&style_with_layout(&body), None)
            .unwrap_or_else(|e| panic!("match={:?} rejected: {:?}", m, e));
    }
}

#[test]
fn date_part_form_values_follow_citeproc_js() {
    let parse = |name: &str, form: &str| {
        let body = format!(
            r#"<date variable="issued"><date-part name="{}" form="{}"/></date>"#,
            name, form
        );
        Style::parse_for_test(&style_with_layout(&body), None)
    };
    // (part, form, accepted by citeproc-js)
    let table: &[(&str, &str, bool)] = &[
        ("day", "numeric", true),
        ("day", "numeric-leading-zeros", true),
        ("day", "ordinal", true),
        ("day", "long", true), // lenient: citeproc-js aliases it to numeric
        ("day", "short", false),
        ("day", "imperial", false),
        ("day", "foo", false),
        ("day", "", true),
        ("month", "long", true),
        ("month", "short", true),
        ("month", "numeric", true),
        ("month", "numeric-leading-zeros", true),
        ("month", "ordinal", false),
        ("month", "imperial", false),
        ("month", "foo", false),
        ("month", "", true),
        ("year", "long", true),
        ("year", "short", true),
        ("year", "numeric", true), // lenient: citeproc-js zero-pads to four digits
        ("year", "imperial", true),
        ("year", "numeric-leading-zeros", false),
        ("year", "ordinal", false),
        ("year", "foo", false),
        ("year", "", true),
    ];
    for (name, form, ok) in table {
        assert_eq!(
            parse(name, form).is_ok(),
            *ok,
            "<date-part name={:?} form={:?}>",
            name,
            form
        );
    }
}

