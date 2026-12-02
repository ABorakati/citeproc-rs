//! `BibliographyParams::max_offset` (citeproc-js `maxoffset`): the largest left margin of an
//! entry, counted as citeproc-js counts it (`CSL.Output.Queue.string` sums the escaped text
//! length of the first field into `registry[id].offset`, `CSL.Engine.prototype.makeBibliography`
//! takes the maximum). Every expected value below was produced by citeproc-js 1.4.63 for the
//! same style, items and output format (`text` there is `Plain` here).

use crate::engine::{BibFilterCondition, BibSectionFilter, Engine, OutputFormatKind};
use citeproc_io::Reference;

#[derive(Clone, Copy)]
struct Item {
    title: &'static str,
    container: Option<&'static str>,
    authors: &'static [(&'static str, &'static str)],
    year: i32,
    url: Option<&'static str>,
}

enum Items {
    /// Items `Title k` / `Journal k` by `Doe, Jon`, published in `1999 + k`.
    Seq(usize),
    Explicit(&'static [Item]),
}

struct Case {
    name: &'static str,
    bib_attrs: &'static str,
    layout_attrs: &'static str,
    layout: &'static str,
    items: Items,
    /// Id of an entry left out through a bibliography section.
    exclude: Option<&'static str>,
    expected: &'static [(OutputFormatKind, usize)],
}

fn style(case: &Case) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info><title>t</title><id>t</id><updated>2020-01-01T00:00:00+00:00</updated></info>
  <citation><layout><text variable="citation-number"/></layout></citation>
  <bibliography {}>
    <layout {}>{}</layout>
  </bibliography>
</style>"#,
        case.bib_attrs, case.layout_attrs, case.layout
    )
}

fn reference(
    index: usize,
    title: &str,
    container: Option<&str>,
    authors: &[(&str, &str)],
    year: i32,
    url: Option<&str>,
) -> Reference {
    let authors: Vec<_> = authors
        .iter()
        .map(|(family, given)| serde_json::json!({ "family": family, "given": given }))
        .collect();
    let mut csl_json = serde_json::json!({
        "id": format!("r{}", index + 1),
        "type": "book",
        "title": title,
        "author": authors,
        "issued": { "date-parts": [[year]] },
    });
    if let Some(container) = container {
        csl_json["container-title"] = container.into();
    }
    if let Some(url) = url {
        csl_json["URL"] = url.into();
    }
    serde_json::from_value(csl_json).unwrap()
}

fn references(items: &Items) -> Vec<Reference> {
    match items {
        Items::Seq(n) => (1..=*n)
            .map(|k| {
                let (title, container) = (format!("Title {k}"), format!("Journal {k}"));
                reference(k - 1, &title, Some(&container), &[("Doe", "Jon")], 1999 + k as i32, None)
            })
            .collect(),
        Items::Explicit(items) => items
            .iter()
            .enumerate()
            .map(|(i, it)| reference(i, it.title, it.container, it.authors, it.year, it.url))
            .collect(),
    }
}

const CASES: &[Case] = &[
    Case {
        name: "numeric_brackets",
        bib_attrs: "second-field-align=\"flush\"",
        layout_attrs: "",
        layout: "<text variable=\"citation-number\" prefix=\"[\" suffix=\"]\"/><text variable=\"title\"/>",
        items: Items::Seq(12),
        exclude: None,
        expected: &[(OutputFormatKind::Html, 4), (OutputFormatKind::Plain, 4), (OutputFormatKind::Rtf, 4)],
    },
    Case {
        name: "numeric_dot",
        bib_attrs: "second-field-align=\"flush\"",
        layout_attrs: "",
        layout: "<text variable=\"citation-number\" suffix=\".\"/><text variable=\"title\"/>",
        items: Items::Seq(12),
        exclude: None,
        expected: &[(OutputFormatKind::Html, 3), (OutputFormatKind::Plain, 3), (OutputFormatKind::Rtf, 3)],
    },
    Case {
        name: "numeric_dot_space",
        bib_attrs: "second-field-align=\"flush\"",
        layout_attrs: "",
        layout: "<text variable=\"citation-number\" suffix=\". \"/><text variable=\"title\"/>",
        items: Items::Seq(12),
        exclude: None,
        expected: &[(OutputFormatKind::Html, 4), (OutputFormatKind::Plain, 4), (OutputFormatKind::Rtf, 4)],
    },
    Case {
        name: "bold_parens",
        bib_attrs: "second-field-align=\"flush\"",
        layout_attrs: "",
        layout: "<text variable=\"citation-number\" font-weight=\"bold\" prefix=\"(\" suffix=\") \"/><text variable=\"title\"/>",
        items: Items::Seq(12),
        exclude: None,
        expected: &[(OutputFormatKind::Html, 5), (OutputFormatKind::Plain, 5), (OutputFormatKind::Rtf, 5)],
    },
    Case {
        name: "margin",
        bib_attrs: "second-field-align=\"margin\"",
        layout_attrs: "",
        layout: "<text variable=\"citation-number\" prefix=\"[\" suffix=\"]\"/><text variable=\"title\"/>",
        items: Items::Seq(12),
        exclude: None,
        expected: &[(OutputFormatKind::Html, 4), (OutputFormatKind::Plain, 4), (OutputFormatKind::Rtf, 4)],
    },
    Case {
        name: "label",
        bib_attrs: "second-field-align=\"flush\"",
        layout_attrs: "",
        layout: "<text variable=\"citation-label\" prefix=\"[\" suffix=\"] \"/><text variable=\"title\"/>",
        items: Items::Seq(3),
        exclude: None,
        expected: &[(OutputFormatKind::Html, 8), (OutputFormatKind::Plain, 8), (OutputFormatKind::Rtf, 8)],
    },
    Case {
        name: "empty_first_field_in_some",
        bib_attrs: "second-field-align=\"flush\"",
        layout_attrs: "",
        layout: "<text variable=\"container-title\" suffix=\".\"/><text variable=\"title\"/>",
        items: Items::Explicit(&[Item { title: "Title 1", container: Some("Journal 1"), authors: &[("Doe", "Jon")], year: 2000, url: None }, Item { title: "Title 2", container: None, authors: &[("Doe", "Jon")], year: 2001, url: None }, Item { title: "Title 3", container: Some("Journal 3"), authors: &[("Doe", "Jon")], year: 2002, url: None }]),
        exclude: None,
        expected: &[(OutputFormatKind::Html, 10), (OutputFormatKind::Plain, 10), (OutputFormatKind::Rtf, 10)],
    },
    Case {
        name: "empty_first_field_in_all",
        bib_attrs: "second-field-align=\"flush\"",
        layout_attrs: "",
        layout: "<text variable=\"container-title\" suffix=\".\"/><text variable=\"title\"/>",
        items: Items::Explicit(&[Item { title: "Title 1", container: None, authors: &[("Doe", "Jon")], year: 2000, url: None }, Item { title: "Title 2", container: None, authors: &[("Doe", "Jon")], year: 2001, url: None }]),
        exclude: None,
        expected: &[(OutputFormatKind::Html, 0), (OutputFormatKind::Plain, 0), (OutputFormatKind::Rtf, 0)],
    },
    Case {
        name: "no_second_field_align",
        bib_attrs: "",
        layout_attrs: "",
        layout: "<text variable=\"citation-number\" suffix=\". \"/><text variable=\"title\"/>",
        items: Items::Seq(3),
        exclude: None,
        expected: &[(OutputFormatKind::Html, 0), (OutputFormatKind::Plain, 0), (OutputFormatKind::Rtf, 0)],
    },
    Case {
        name: "layout_prefix",
        bib_attrs: "second-field-align=\"flush\"",
        layout_attrs: "prefix=\"(\" suffix=\")\"",
        layout: "<text variable=\"citation-number\" suffix=\".\"/><text variable=\"title\"/>",
        items: Items::Seq(3),
        exclude: None,
        expected: &[(OutputFormatKind::Html, 3), (OutputFormatKind::Plain, 3), (OutputFormatKind::Rtf, 3)],
    },
    Case {
        name: "escaped_characters",
        bib_attrs: "second-field-align=\"flush\"",
        layout_attrs: "",
        layout: "<text variable=\"title\" suffix=\".\"/><text variable=\"container-title\"/>",
        items: Items::Explicit(&[Item { title: "A & B", container: Some("Journal 1"), authors: &[("Doe", "Jon")], year: 2000, url: None }, Item { title: "𝒳𝒴 é ü", container: Some("Journal 2"), authors: &[("Doe", "Jon")], year: 2001, url: None }, Item { title: "Plain", container: Some("Journal 3"), authors: &[("Doe", "Jon")], year: 2002, url: None }]),
        exclude: None,
        expected: &[(OutputFormatKind::Html, 10), (OutputFormatKind::Plain, 9)],
    },
    Case {
        name: "rtf_escaped_characters",
        bib_attrs: "second-field-align=\"flush\"",
        layout_attrs: "",
        layout: "<text variable=\"title\" suffix=\".\"/><text variable=\"container-title\"/>",
        items: Items::Explicit(&[Item { title: "A & B", container: Some("Journal 1"), authors: &[("Doe", "Jon")], year: 2000, url: None }, Item { title: "x {y} \\z", container: Some("Journal 2"), authors: &[("Doe", "Jon")], year: 2001, url: None }, Item { title: "Plain", container: Some("Journal 3"), authors: &[("Doe", "Jon")], year: 2002, url: None }]),
        exclude: None,
        expected: &[(OutputFormatKind::Html, 10), (OutputFormatKind::Plain, 9), (OutputFormatKind::Rtf, 12)],
    },
    Case {
        name: "text_case_and_italics",
        bib_attrs: "second-field-align=\"flush\"",
        layout_attrs: "",
        layout: "<text variable=\"title\" text-case=\"uppercase\" font-style=\"italic\" suffix=\" \"/><text variable=\"container-title\"/>",
        items: Items::Explicit(&[Item { title: "foo bar", container: Some("Journal 1"), authors: &[("Doe", "Jon")], year: 2000, url: None }, Item { title: "Hello <i>x</i> & y", container: Some("Journal 2"), authors: &[("Doe", "Jon")], year: 2001, url: None }]),
        exclude: None,
        expected: &[(OutputFormatKind::Html, 16), (OutputFormatKind::Plain, 12), (OutputFormatKind::Rtf, 12)],
    },
    Case {
        name: "names",
        bib_attrs: "second-field-align=\"flush\"",
        layout_attrs: "",
        layout: "<names variable=\"author\"><name form=\"short\"/></names><text variable=\"title\" prefix=\" \"/>",
        items: Items::Explicit(&[Item { title: "Title 1", container: Some("Journal 1"), authors: &[("Doe", "Jon")], year: 2000, url: None }, Item { title: "Title 2", container: Some("Journal 2"), authors: &[("Doe", "Jane"), ("Smith", "Bob")], year: 2001, url: None }]),
        exclude: None,
        expected: &[(OutputFormatKind::Html, 10), (OutputFormatKind::Plain, 10), (OutputFormatKind::Rtf, 10)],
    },
    Case {
        name: "subsequent_author_substitute",
        bib_attrs: "second-field-align=\"flush\" subsequent-author-substitute=\"---\"",
        layout_attrs: "",
        layout: "<names variable=\"author\"><name/></names><text variable=\"title\" prefix=\" \"/>",
        items: Items::Seq(3),
        exclude: None,
        expected: &[(OutputFormatKind::Html, 7), (OutputFormatKind::Plain, 7), (OutputFormatKind::Rtf, 7)],
    },
    Case {
        name: "url",
        bib_attrs: "second-field-align=\"flush\"",
        layout_attrs: "",
        layout: "<text variable=\"URL\" suffix=\" \"/><text variable=\"title\"/>",
        items: Items::Explicit(&[Item { title: "Title 1", container: Some("Journal 1"), authors: &[("Doe", "Jon")], year: 2000, url: Some("https://x.org/a?b=1&c=2") }, Item { title: "Title 2", container: Some("Journal 2"), authors: &[("Doe", "Jon")], year: 2001, url: Some("http://y.org") }]),
        exclude: None,
        expected: &[(OutputFormatKind::Html, 28), (OutputFormatKind::Plain, 24), (OutputFormatKind::Rtf, 24)],
    },
    Case {
        name: "duplicate_period",
        bib_attrs: "second-field-align=\"flush\"",
        layout_attrs: "",
        layout: "<text variable=\"title\" suffix=\".\"/><text variable=\"container-title\"/>",
        items: Items::Explicit(&[Item { title: "Foo.", container: Some("Journal 1"), authors: &[("Doe", "Jon")], year: 2000, url: None }, Item { title: "Bar", container: Some("Journal 2"), authors: &[("Doe", "Jon")], year: 2001, url: None }]),
        exclude: None,
        expected: &[(OutputFormatKind::Html, 4), (OutputFormatKind::Plain, 4), (OutputFormatKind::Rtf, 4)],
    },
    Case {
        name: "quoted_title",
        bib_attrs: "second-field-align=\"flush\"",
        layout_attrs: "",
        layout: "<text variable=\"title\" quotes=\"true\" suffix=\",\"/><text variable=\"container-title\"/>",
        items: Items::Explicit(&[Item { title: "Foo.", container: Some("Journal 1"), authors: &[("Doe", "Jon")], year: 2000, url: None }, Item { title: "Bar", container: Some("Journal 2"), authors: &[("Doe", "Jon")], year: 2001, url: None }]),
        exclude: None,
        expected: &[(OutputFormatKind::Html, 5), (OutputFormatKind::Plain, 5), (OutputFormatKind::Rtf, 5)],
    },
    Case {
        name: "whole_entry_is_first_field",
        bib_attrs: "second-field-align=\"flush\"",
        layout_attrs: "",
        layout: "<text variable=\"title\"/>",
        items: Items::Seq(2),
        exclude: None,
        expected: &[(OutputFormatKind::Html, 7), (OutputFormatKind::Plain, 7), (OutputFormatKind::Rtf, 7)],
    },
    Case {
        name: "excluded_entry_not_counted",
        bib_attrs: "second-field-align=\"flush\"",
        layout_attrs: "",
        layout: "<text variable=\"citation-number\" prefix=\"[\" suffix=\"]\"/><text variable=\"title\"/>",
        items: Items::Seq(10),
        exclude: Some("r10"),
        expected: &[(OutputFormatKind::Html, 3)],
    },
];

#[test]
fn max_offset_matches_citeproc_js() {
    for case in CASES {
        for &(format, expected) in case.expected {
            let mut engine = Engine::new(&style(case), None, false, None).unwrap();
            engine.set_output_format(format);
            engine.update_items(references(&case.items));
            let filter = case.exclude.map(|id| BibSectionFilter {
                exclude: Some(vec![BibFilterCondition::eq_str("id", id)]),
                ..Default::default()
            });
            let bib = engine.make_bibliography(filter.as_ref()).unwrap();
            assert_eq!(
                bib.params.max_offset, expected,
                "{} ({format:?}): entries {:?}",
                case.name, bib.entries
            );
            if filter.is_none() {
                let meta = engine.processor().get_bibliography_meta().unwrap();
                assert_eq!(
                    meta.max_offset as usize, expected,
                    "{} ({format:?}): bibliography meta",
                    case.name
                );
            }
        }
    }
}
