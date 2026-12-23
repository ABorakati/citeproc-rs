// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2018 Corporation for Digital Scholarship

//! Describes the `<style>` element and all its children, and parses it from an XML tree.

mod small_string;
pub use small_string::SmartString;
pub mod atom;
pub use atom::Atom;

#[macro_use]
extern crate log;

use std::sync::Arc;

pub mod error;
pub mod fast_hash;
pub use fast_hash::{
    FastBuildHasher, FastHashMap, FastHashSet, FastHasher, FnvBuildHasher, FnvHashMap, FnvHashSet,
    FnvHasher,
};

macro_rules! append_invalid_err {
    ($res:expr, $errs:expr) => {
        match $res {
            Ok(x) => Ok(x),
            Err(e) => {
                $errs.push(e);
                Err($crate::error::ChildGetterError)
            }
        }
    };
}

macro_rules! append_err {
    ($res:expr, $errs:expr) => {
        match $res {
            Ok(x) => Ok(x),
            Err(e) => {
                $errs.extend(e.0.into_iter());
                Err($crate::error::ChildGetterError)
            }
        }
    };
}

mod from_node;
use from_node::*;

#[cfg(test)]
macro_rules! assert_snapshot_parse {
    (Style, $xml:literal, $o:expr) => {
        ::insta::assert_debug_snapshot!($crate::Style::parse_for_test(
            ::indoc::indoc!($xml),
            Some($o)
        )
        .expect("should have parsed successfully"));
    };
    (Style, $xml:literal) => {
        ::insta::assert_debug_snapshot!($crate::Style::parse_for_test(::indoc::indoc!($xml), None)
            .expect("should have parsed successfully"));
    };
    ($ty:ty, $xml:literal, $options:expr) => {
        ::insta::assert_debug_snapshot!($crate::from_node::parse_as_with::<$ty>(
            ::indoc::indoc!($xml),
            Some($options)
        )
        .expect("did not parse"));
    };
    ($ty:ty, $xml:literal) => {
        ::insta::assert_debug_snapshot!($crate::from_node::parse_as_with::<$ty>(
            ::indoc::indoc!($xml),
            None
        )
        .expect("did not parse"));
    };
}

#[cfg(test)]
macro_rules! assert_snapshot_err {
    (Style, $xml:literal, $o:expr) => {
        ::insta::assert_debug_snapshot!($crate::Style::parse_for_test(
            ::indoc::indoc!($xml),
            Some($o)
        )
        .expect_err("should have failed with errors"));
    };
    (Style, $xml:literal) => {
        ::insta::assert_debug_snapshot!($crate::Style::parse_for_test(::indoc::indoc!($xml), None)
            .expect_err("should have failed with errors"));
    };
    ($ty:ty, $xml:literal, $options:expr) => {
        ::insta::assert_debug_snapshot!($crate::from_node::parse_as_with::<$ty>(
            ::indoc::indoc!($xml),
            Some($options)
        )
        .expect_err("should have failed with errors"));
    };
    ($ty:ty, $xml:literal) => {
        ::insta::assert_debug_snapshot!($crate::from_node::parse_as_with::<$ty>(
            ::indoc::indoc!($xml),
            None
        )
        .expect_err("should have failed with errors"));
    };
}

pub(crate) mod attr;
pub use self::attr::GetAttribute;
pub mod locale;
pub mod style;
#[doc(hidden)]
pub mod sync;
pub mod terms;
pub mod variables;
pub mod version;
pub mod xml_json;

#[cfg(test)]
mod test;

pub use self::error::*;
pub use self::from_node::ParseOptions;
pub use self::locale::*;
pub use self::style::{dependent::*, info::*, *};
pub use self::terms::*;
pub use self::variables::*;
pub use self::version::*;
pub use self::xml_json::{
    parse_citeproc_js_locale_json, parse_citeproc_js_style_json,
    parse_citeproc_js_style_json_with_opts, xml_json_to_xml,
};

use self::attr::*;
use roxmltree::{Children, Node};

use roxmltree::Document;
use std::str::FromStr;

/// Parses XML, accepting a DTD (roxmltree rejects one unless asked to).
pub(crate) fn parse_xml(xml: &str) -> Result<Document<'_>, roxmltree::Error> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    Document::parse_with_options(xml, options)
}

impl FromStr for Style {
    type Err = StyleError;
    fn from_str(xml: &str) -> Result<Self, Self::Err> {
        Style::parse(xml)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CiteOrBib {
    Citation,
    Bibliography,
}

impl Style {
    /// Parses a style from an CSL string as XML.
    pub fn parse(xml: &str) -> Result<Self, StyleError> {
        Style::parse_with_opts(xml, ParseOptions::default())
    }
    pub fn parse_with_opts(xml: &str, options: ParseOptions) -> Result<Self, StyleError> {
        let converted;
        let xml_str = if xml.trim_start().starts_with('{') {
            converted = crate::xml_json::xml_json_to_xml(xml)?;
            converted.as_str()
        } else {
            xml
        };
        let doc = parse_xml(xml_str)?;
        let node = &doc.root_element();
        check_nesting_depth(node)?;

        if node.tag_name().name() != "style" {
            return Err(StyleError::Invalid(CslError(vec![InvalidCsl {
                severity: Severity::Error,
                range: node.range(),
                message: format!(
                    "root node must be a `<style>` node, was `<{}>` instead",
                    node.tag_name().name()
                ),
                hint: "".into(),
            }])));
        }

        // We don't know which features will be enabled yet, but we get that in
        // Style::from_node_custom
        let parse_info = ParseInfo {
            options,
            ..Default::default()
        };

        // If there is actually no info block (testing only!), it can't be a dependent style.
        let mut errors = Vec::new();
        let info = if parse_info.options.allow_no_info {
            let mut throw_out = Vec::new();
            Ok(max_one_child::<Info>(node, &parse_info, &mut throw_out)
                .ok()
                .flatten()
                .unwrap_or_default())
        } else {
            exactly_one_child::<Info>(node, &parse_info, &mut errors)
        };
        if !errors.is_empty() {
            return Err(StyleError::Invalid(CslError(errors)));
        }
        let info = info.map_err(|_| StyleError::Invalid(CslError(Vec::new())))?;

        if let Some(parent_id) = info.independent_parent_id() {
            return Err(StyleError::DependentStyle {
                required_parent: parent_id,
            }
            .into());
        }

        let style = Style::from_node_custom(node, &parse_info, info)?;
        Ok(style)
    }
    #[doc(hidden)]
    pub fn parse_for_test(xml: &str, options: Option<ParseOptions>) -> Result<Self, StyleError> {
        Self::parse_with_opts(
            xml,
            ParseOptions {
                allow_no_info: true,
                ..options.unwrap_or_else(Default::default)
            },
        )
    }
    pub fn is_dependent(&self) -> bool {
        self.info.parent.is_some()
    }
    pub fn independent_parent(&self) -> Option<&ParentLink> {
        self.info.parent.as_ref()
    }
    pub fn get_layout(&self, loc: CiteOrBib) -> Option<&Layout> {
        match loc {
            CiteOrBib::Citation => Some(&self.citation.layout),
            CiteOrBib::Bibliography => self.bibliography.as_ref().map(|b| &b.layout),
        }
    }
}

impl Info {
    pub fn parse_from_style(xml: &str) -> Result<Self, StyleError> {
        let doc = parse_xml(xml)?;
        let node = &doc.root_element();
        let parse_info = ParseInfo::default();
        let mut errors = Vec::new();
        let info = exactly_one_child(node, &parse_info, &mut errors)?;
        if !errors.is_empty() {
            return Err(StyleError::Invalid(CslError(errors)));
        }
        Ok(info)
    }
    pub fn independent_parent_id(&self) -> Option<String> {
        self.parent.as_ref().map(|p| p.href.to_string())
    }
}

/// Something is Independent if what it represents is computed during processing, based on a Cite
/// and the rest of a document. That is, it is not sourced directly from a Reference.
pub trait IsIndependent {
    fn is_independent(&self) -> bool;
}

impl AttrChecker for Formatting {
    fn filter_attribute(attr: &str) -> bool {
        attr == "font-style"
            || attr == "font-variant"
            || attr == "font-weight"
            || attr == "vertical-align"
            || attr == "text-decoration"
    }
}

impl FromNode for Affixes {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        Ok(Affixes {
            prefix: SmartString::attribute_default(node, "prefix", info)?,
            suffix: SmartString::attribute_default(node, "suffix", info)?,
        })
    }
}

impl FromNode for RangeDelimiter {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        Ok(RangeDelimiter(SmartString::attribute_default_with(
            node,
            "range-delimiter",
            info,
            || "\u{2013}".into(),
        )?))
    }
}

impl AttrChecker for RangeDelimiter {
    fn filter_attribute(attr: &str) -> bool {
        attr == "range-delimiter"
    }
}

impl AttrChecker for Affixes {
    fn filter_attribute(attr: &str) -> bool {
        attr == "prefix" || attr == "suffix"
    }
}

impl FromNode for Formatting {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        Ok(Formatting {
            font_style: attribute_option_forgiving(node, "font-style", info),
            font_variant: attribute_option_forgiving(node, "font-variant", info),
            font_weight: attribute_option_forgiving(node, "font-weight", info),
            text_decoration: attribute_option_forgiving(node, "text-decoration", info),
            vertical_alignment: attribute_option_forgiving(node, "vertical-align", info),
            // TODO: carry options from root
            // hyperlink: String::from(""),
        })
    }
}

fn split_layouts(
    node: &Node,
    parent_tag: &str,
    info: &ParseInfo,
) -> FromNodeResult<(Layout, Vec<Layout>)> {
    let layout_nodes: Vec<_> = node
        .children()
        .filter(|n| n.has_tag_name("layout"))
        .collect();
    if layout_nodes.is_empty() {
        return Err(InvalidCsl::new(
            node,
            format!("<{}> must contain at least one <layout>", parent_tag),
        )
        .into());
    }
    let mut parsed: Vec<Layout> = layout_nodes
        .iter()
        .map(|ln| Layout::from_node(ln, info))
        .partition_results()?;
    // In CSL-M multi-layout styles, locale-specific layouts come before the default (no-locale) layout.
    let default_idx = parsed
        .iter()
        .rposition(|l| l.locale.is_empty())
        .unwrap_or(parsed.len() - 1);
    let default_layout = parsed.remove(default_idx);
    Ok((default_layout, parsed))
}

impl FromNode for Citation {
    fn select_child(node: &Node) -> bool {
        node.has_tag_name("citation")
    }
    const CHILD_DESC: &'static str = "citation";
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        let (layout, locale_layouts) = split_layouts(node, "citation", info)?;
        let sorts: Vec<_> = node.children().filter(|n| n.has_tag_name("sort")).collect();
        if sorts.len() > 1 {
            return Err(InvalidCsl::new(node, "<citation> can only contain one <sort>").into());
        }
        let sort = if sorts.is_empty() {
            None
        } else {
            Some(Sort::from_node(&sorts[0], info)?)
        };
        Ok(Citation {
            disambiguate_add_names: bool::attribute_default_val(
                node,
                "disambiguate-add-names",
                info,
                false,
            )?,
            disambiguate_add_givenname: bool::attribute_default_val(
                node,
                "disambiguate-add-givenname",
                info,
                false,
            )?,
            givenname_disambiguation_rule: attribute_optional_forgiving(
                node,
                "givenname-disambiguation-rule",
                info,
            ),
            disambiguate_add_year_suffix: bool::attribute_default_val(
                node,
                "disambiguate-add-year-suffix",
                info,
                false,
            )?,
            layout,
            locale_layouts,
            name_inheritance: Name::from_node(&node, info)?,
            names_delimiter: attribute_option(node, "names-delimiter", info)?,
            near_note_distance: attribute_option_int(node, "near-note-distance")?.unwrap_or(5),
            cite_group_delimiter: attribute_option(node, "cite-group-delimiter", info)?,
            year_suffix_delimiter: attribute_option(node, "year-suffix-delimiter", info)?,
            after_collapse_delimiter: attribute_option(node, "after-collapse-delimiter", info)?,
            collapse: attribute_option_forgiving(node, "collapse", info),
            sort,
        })
    }
}

impl FromNode for Sort {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        Ok(Sort {
            keys: node
                .children()
                .filter(|n| n.has_tag_name("key"))
                .map(|node| SortKey::from_node(&node, info))
                .partition_results()?,
        })
    }
}

impl FromNode for SortKey {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        Ok(SortKey {
            sort_source: SortSource::from_node(node, info)?,
            names_min: attribute_option_int(node, "names-min")?,
            names_use_first: attribute_option_int(node, "names-use-first")?,
            names_use_last: attribute_option(node, "names-use-last", info)?,
            direction: attribute_option(node, "sort", info)?,
        })
    }
}

impl FromNode for SortSource {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        let macro_ = node.exact_attribute("macro");
        let variable = node.exact_attribute("variable");
        let err = "<key> must have either a `macro` or `variable` attribute";
        match (macro_, variable) {
            (Some(mac), None) => {
                let mac: SmartString = mac.into();
                if let Some(ms) = info.macros.as_ref() {
                    if !ms.contains(&mac) {
                        return Err(
                            InvalidCsl::new(node, format!("macro `{}` not defined", mac)).into(),
                        );
                    }
                }
                Ok(SortSource::Macro(mac))
            }
            (None, Some(v)) => match AnyVariable::get_attr(v, &info.features) {
                Ok(av) => Ok(SortSource::Variable(av)),
                Err(_) => Ok(SortSource::CustomVariable(Atom::from(v))),
            },
            _ => Err(InvalidCsl::new(node, err).into()),
        }
    }
}

impl FromNode for InText {
    fn select_child(node: &Node) -> bool {
        node.has_tag_name("intext")
    }
    const CHILD_DESC: &'static str = "intext";
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        let mut errors = Vec::new();
        let layout = exactly_one_child::<Layout>(node, &info, &mut errors);
        if !errors.is_empty() {
            return Err(CslError(errors));
        }
        Ok(InText {
            layout: layout?,
            cite_group_delimiter: attribute_option(node, "cite-group-delimiter", info)?,
            and: attribute_option(node, "and", info)?,
            after_collapse_delimiter: attribute_option(node, "after-collapse-delimiter", info)?,
        })
    }
}

impl FromNode for Bibliography {
    fn select_child(node: &Node) -> bool {
        node.has_tag_name("bibliography")
    }
    const CHILD_DESC: &'static str = "bibliography";
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        // TODO: make sure that all elements are under the control of a display attribute
        //       if any of them are
        let (layout, locale_layouts) = split_layouts(node, "bibliography", info)?;
        let line_spacing = attribute_int(node, "line-spacing", 1)?;
        if line_spacing < 1 {
            return Err(InvalidCsl::new(node, "line-spacing must be >= 1").into());
        }
        let entry_spacing = attribute_int(node, "entry-spacing", 1)?;
        let sorts: Vec<_> = node.children().filter(|n| n.has_tag_name("sort")).collect();
        if sorts.len() > 1 {
            return Err(InvalidCsl::new(node, "<bibliography> can only contain one <sort>").into());
        }
        let sort = if sorts.is_empty() {
            None
        } else {
            Some(Sort::from_node(&sorts[0], info)?)
        };
        Ok(Bibliography {
            sort,
            layout,
            locale_layouts,
            hanging_indent: bool::attribute_default_val(node, "hanging-indent", info, false)?,
            second_field_align: attribute_option_forgiving(node, "second-field-align", info),
            line_spacing,
            entry_spacing,
            name_inheritance: Name::from_node(&node, info)?,
            subsequent_author_substitute: attribute_option(
                node,
                "subsequent-author-substitute",
                info,
            )?,
            subsequent_author_substitute_rule: attribute_optional_forgiving(
                node,
                "subsequent-author-substitute-rule",
                info,
            ),
            names_delimiter: attribute_option(node, "names-delimiter", info)?,
        })
    }
}

impl FromNode for Layout {
    const CHILD_DESC: &'static str = "layout";
    fn select_child(node: &Node) -> bool {
        node.has_tag_name("layout")
    }
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        let elements = node
            .children()
            .filter(|n| n.is_element())
            .map(|el| Element::from_node(&el, info))
            .partition_results()?;
        let locale = node.exact_attribute("locale")
            .map(|s| {
                s.split_whitespace()
                    .filter_map(|tok| match Lang::get_attr(tok, &info.features) {
                        Ok(l) => Some(l),
                        Err(_) => {
                            warn!("ignoring unknown layout locale \"{}\"", tok);
                            None
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(Layout {
            formatting: Option::from_node(node, info)?,
            affixes: Option::from_node(node, info)?,
            delimiter: attribute_option(node, "delimiter", info)?,
            locale,
            elements,
        })
    }
}

impl TextTermSelector {
    fn from_term_and_form<E, FRT, FRTE>(
        term: &AnyTermName,
        read_term_form: FRT,
        read_term_form_extended: FRTE,
    ) -> Result<Self, E>
    where
        FRT: Fn() -> Result<TermForm, E>,
        FRTE: Fn() -> Result<TermFormExtended, E>,
    {
        use self::terms::AnyTermName::*;
        match *term {
            Number(v) => Ok(TextTermSelector::Gendered(GenderedTermSelector::Number(
                v,
                read_term_form()?,
            ))),
            Month(t) => Ok(TextTermSelector::Gendered(GenderedTermSelector::Month(
                t,
                read_term_form()?,
            ))),
            Season(t) => Ok(TextTermSelector::Gendered(GenderedTermSelector::Season(
                t,
                read_term_form()?,
            ))),
            Loc(t) => Ok(TextTermSelector::Gendered(GenderedTermSelector::Locator(
                t,
                read_term_form()?,
            ))),
            Misc(t) => Ok(TextTermSelector::Simple(SimpleTermSelector::Misc(
                t,
                read_term_form_extended()?,
            ))),
            Category(t) => Ok(TextTermSelector::Simple(SimpleTermSelector::Category(
                t,
                read_term_form()?,
            ))),
            Quote(t) => Ok(TextTermSelector::Simple(SimpleTermSelector::Quote(t))),
            Numbered(n) => Ok(TextTermSelector::Simple(SimpleTermSelector::Numbered(
                n,
                read_term_form_extended()?,
            ))),
            Role(t) => Ok(TextTermSelector::Role(RoleTermSelector(
                t,
                read_term_form_extended()?,
            ))),
            Ordinal(t) => Ok(TextTermSelector::Ordinal(t)),
        }
    }

    pub fn from_term_form_unwrap(term: &str, form: Option<&str>, features: &Features) -> Self {
        let term =
            AnyTermName::get_attr(term, features).expect("Could not parse input term as a term.");
        if let Some(form) = form {
            let term_form = || {
                Ok(TermForm::get_attr(form, features)
                    .expect("Could not parse input term as a term."))
            };
            let term_form_extended = || {
                Ok(TermFormExtended::get_attr(form, features)
                    .expect("Could not parse input term as a term."))
            };
            TextTermSelector::from_term_and_form::<(), _, _>(&term, term_form, term_form_extended)
                .unwrap()
        } else {
            TextTermSelector::from_term_and_form::<(), _, _>(
                &term,
                || Ok(Default::default()),
                || Ok(Default::default()),
            )
            .unwrap()
        }
    }
}

impl FromNode for TextTermSelector {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        // we already know term is on there
        let term = attribute_required(node, "term", info)?;
        Ok(TextTermSelector::from_term_and_form(
            &term,
            || TermForm::from_node(node, info),
            || TermFormExtended::from_node(node, info),
        )?)
    }
}

impl FromNode for LabelElement {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        Ok(LabelElement {
            variable: attribute_var_type(node, "variable", NeedVarType::NumberVariable, info)?,
            form: attribute_optional_forgiving(node, "form", info),
            formatting: Option::from_node(node, info)?,
            affixes: Option::from_node(node, info)?,
            strip_periods: bool::attribute_default_val(node, "strip-periods", info, false)?,
            text_case: attribute_optional_forgiving(node, "text-case", info),
            plural: attribute_optional_forgiving(node, "plural", info),
        })
    }
}

impl FromNode for TextElement {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        let macro_ = node.exact_attribute("macro");
        let value = node.exact_attribute("value");
        let variable = node.exact_attribute("variable");
        let term = node.exact_attribute("term");
        let invalid = "<text> without a `variable`, `macro`, `term` or `value` is invalid";

        let source = match (macro_, value, variable, term) {
            (Some(mac), None, None, None) => {
                let mac: SmartString = mac.into();
                if let Some(ms) = info.macros.as_ref() {
                    if !ms.contains(&mac) {
                        return Err(
                            InvalidCsl::new(node, format!("macro `{}` not defined", mac)).into(),
                        );
                    }
                }
                TextSource::Macro(mac)
            }
            (None, Some(val), None, None) => TextSource::Value(val.into()),
            (None, None, Some(vv), None) => {
                let form: VariableForm = attribute_optional_forgiving(node, "form", info);
                match StandardVariable::get_attr(vv, &info.features) {
                    Ok(sv) => TextSource::Variable(sv, form),
                    Err(_) => TextSource::CustomVariable(Atom::from(vv), form),
                }
            }
            (None, None, None, Some(tt)) => {
                let plural = bool::attribute_default_val(node, "plural", info, false)?;
                match TextTermSelector::from_node(node, info) {
                    Ok(sel) => TextSource::Term(sel, plural),
                    Err(_) => {
                        let form: TermFormExtended =
                            attribute_optional_forgiving(node, "form", info);
                        TextSource::CustomTerm(Atom::from(tt), form, plural)
                    }
                }
            }
            _ => return Err(InvalidCsl::new(node, invalid).into()),
        };

        let formatting = Option::from_node(node, info)?;
        let affixes = Option::from_node(node, info)?;
        let quotes = bool::attribute_default_val(node, "quotes", info, false)?;
        let strip_periods = bool::attribute_default_val(node, "strip-periods", info, false)?;
        let text_case = attribute_optional_forgiving(node, "text-case", info);
        let display = attribute_option_forgiving(node, "display", info);

        Ok(TextElement {
            source,
            formatting,
            affixes,
            quotes,
            strip_periods,
            text_case,
            display,
        })
    }
}

impl FromNode for NumberElement {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        Ok(NumberElement {
            variable: attribute_var_type(node, "variable", NeedVarType::NumberVariable, info)?,
            form: attribute_optional_forgiving(node, "form", info),
            formatting: Option::from_node(node, info)?,
            affixes: Option::from_node(node, info)?,
            text_case: attribute_optional_forgiving(node, "text-case", info),
            display: attribute_option_forgiving(node, "display", info),
        })
    }
}

impl FromNode for Group {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        let elements = node
            .children()
            .filter(|n| n.is_element())
            .map(|el| Element::from_node(&el, info))
            .partition_results()?;
        Ok(Group {
            elements,
            formatting: Option::from_node(node, info)?,
            delimiter: attribute_option(node, "delimiter", info)?,
            affixes: Option::from_node(node, info)?,
            display: attribute_option(node, "display", info)?,
            // TODO: CSL-M only
            is_parallel: bool::attribute_default_val(node, "is-parallel", info, false)?,
        })
    }
}

impl FromNode for Else {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        let elements = node
            .children()
            .filter(|n| n.is_element())
            .map(|el| Element::from_node(&el, info))
            .partition_results()?;
        Ok(Else(elements))
    }
}

impl FromNode for Match {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        Ok(attribute_optional(node, "match", info)?)
    }
}

#[derive(Debug)]
enum ConditionError {
    Unconditional(InvalidCsl),
    Invalid(CslError),
}

impl ConditionError {
    fn into_inner(self) -> CslError {
        match self {
            ConditionError::Unconditional(e) => CslError(vec![e]),
            ConditionError::Invalid(e) => e,
        }
    }
}

impl From<InvalidCsl> for ConditionError {
    fn from(err: InvalidCsl) -> Self {
        ConditionError::Invalid(CslError::from(err))
    }
}

impl From<CslError> for ConditionError {
    fn from(err: CslError) -> Self {
        ConditionError::Invalid(err)
    }
}

impl From<Vec<CslError>> for ConditionError {
    fn from(err: Vec<CslError>) -> Self {
        ConditionError::Invalid(CslError::from(err))
    }
}

fn parse_cond_list<T: GetAttribute>(
    node: &Node,
    attr: &str,
    info: &ParseInfo,
    known: &mut Vec<T>,
    unknown: &mut Vec<Atom>,
) {
    if let Some(raw) = node.exact_attribute(attr) {
        for tok in raw.split_whitespace() {
            match T::get_attr(tok, &info.features) {
                Ok(val) => known.push(val),
                Err(_) => unknown.push(Atom::from(tok)),
            }
        }
    }
}

fn parse_cond_date_list(
    node: &Node,
    attr: &str,
    info: &ParseInfo,
    known: &mut Vec<DateVariable>,
    custom_conditions: &mut Vec<(Atom, Atom)>,
) {
    if let Some(raw) = node.exact_attribute(attr) {
        for tok in raw.split_whitespace() {
            match DateVariable::get_attr(tok, &info.features) {
                Ok(val) => known.push(val),
                Err(_) => custom_conditions.push((Atom::from(attr), Atom::from(tok))),
            }
        }
    }
}

fn parse_cond_strings(node: &Node, attr: &str) -> Vec<SmartString> {
    node.exact_attribute(attr)
        .map(|s| s.split_whitespace().map(SmartString::from).collect())
        .unwrap_or_default()
}

fn parse_cond_bool(node: &Node, attr: &str) -> Option<bool> {
    node.exact_attribute(attr).map(|v| match v {
        "false" => false,
        "true" => true,
        other => {
            log::debug!("treating {}=\"{}\" as true", attr, other);
            true
        }
    })
}

impl ConditionParser {
    fn from_node_custom(node: &Node, info: &ParseInfo) -> Result<Self, ConditionError> {
        let mut custom_type = Vec::new();
        let mut custom_variable = Vec::new();
        let mut custom_is_numeric = Vec::new();
        let mut custom_locator = Vec::new();
        let mut custom_position = Vec::new();
        let mut custom_is_plural = Vec::new();
        let mut custom_conditions = Vec::new();

        let mut variable = Vec::new();
        parse_cond_list(node, "variable", info, &mut variable, &mut custom_variable);

        let mut position = Vec::new();
        parse_cond_list(node, "position", info, &mut position, &mut custom_position);

        let mut is_plural = Vec::new();
        parse_cond_list(
            node,
            "is-plural",
            info,
            &mut is_plural,
            &mut custom_is_plural,
        );

        let mut csl_type = Vec::new();
        parse_cond_list(node, "type", info, &mut csl_type, &mut custom_type);

        let mut locator = Vec::new();
        parse_cond_list(node, "locator", info, &mut locator, &mut custom_locator);

        let mut is_numeric = Vec::new();
        parse_cond_list(
            node,
            "is-numeric",
            info,
            &mut is_numeric,
            &mut custom_is_numeric,
        );

        let mut is_uncertain_date = Vec::new();
        parse_cond_date_list(
            node,
            "is-uncertain-date",
            info,
            &mut is_uncertain_date,
            &mut custom_conditions,
        );

        let mut has_year_only = Vec::new();
        parse_cond_date_list(
            node,
            "has-year-only",
            info,
            &mut has_year_only,
            &mut custom_conditions,
        );

        let mut has_month_or_season = Vec::new();
        parse_cond_date_list(
            node,
            "has-month-or-season",
            info,
            &mut has_month_or_season,
            &mut custom_conditions,
        );
        parse_cond_date_list(
            node,
            "has-to-month-or-season",
            info,
            &mut has_month_or_season,
            &mut custom_conditions,
        );

        let mut has_day = Vec::new();
        parse_cond_date_list(node, "has-day", info, &mut has_day, &mut custom_conditions);

        let mut is_multiple = Vec::new();
        let mut custom_is_multiple = Vec::new();
        parse_cond_list(
            node,
            "is-multiple",
            info,
            &mut is_multiple,
            &mut custom_is_multiple,
        );
        for tok in custom_is_multiple {
            custom_conditions.push((Atom::from("is-multiple"), tok));
        }

        // Capture any unknown / future condition attributes so styles never fail as unconditional
        for attr in node.attributes() {
            match attr.name() {
                "match"
                | "jurisdiction"
                | "subjurisdictions"
                | "context"
                | "disambiguate"
                | "variable"
                | "position"
                | "is-plural"
                | "type"
                | "locator"
                | "is-uncertain-date"
                | "is-numeric"
                | "has-year-only"
                | "has-month-or-season"
                | "has-to-month-or-season"
                | "has-day"
                | "container-multiple"
                | "container-subsequent"
                | "country"
                | "court-class"
                | "locale"
                | "number"
                | "page"
                | "is-multiple"
                | "has-subunit"
                | "cite-form" => {}
                other => {
                    custom_conditions.push((Atom::from(other), Atom::from(attr.value())));
                }
            }
        }

        let cond = ConditionParser {
            // citeproc-js throws on an unknown `match` (`state.fun.match[this.match] is not a function`).
            match_type: attribute_optional(node, "match", info)?,
            jurisdiction: attribute_option(node, "jurisdiction", info)?,
            subjurisdictions: attribute_option_int(node, "subjurisdictions")?,
            context: attribute_option_forgiving(node, "context", info),
            disambiguate: parse_cond_bool(node, "disambiguate"),
            variable,
            position,
            is_plural,
            csl_type,
            locator,
            is_uncertain_date,
            is_numeric,
            has_year_only,
            has_month_or_season,
            has_day,
            container_multiple: parse_cond_bool(node, "container-multiple"),
            container_subsequent: parse_cond_bool(node, "container-subsequent"),
            country: parse_cond_strings(node, "country"),
            court_class: parse_cond_strings(node, "court-class"),
            locale: parse_cond_strings(node, "locale"),
            number: parse_cond_strings(node, "number"),
            page: parse_cond_strings(node, "page"),
            is_multiple,
            has_subunit: parse_cond_bool(node, "has-subunit"),
            cite_form: parse_cond_strings(node, "cite-form"),
            custom_type,
            custom_variable,
            custom_is_numeric,
            custom_locator,
            custom_position,
            custom_is_plural,
            custom_conditions,
        };
        // technically, only a match="..." on an <if> is ignored when a <conditions> block is
        // present, but that's ok
        if cond.is_empty() {
            Err(ConditionError::Unconditional(InvalidCsl::new(
                node,
                "Unconditional <choose> branch",
            )))
        } else {
            Ok(cond)
        }
    }
}

impl FromNode for Conditions {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        // citeproc-js throws on an unknown `match` (`state.fun.match[this.match] is not a function`).
        let match_type = attribute_optional(node, "match", info)?;
        let conds = node
            .children()
            .filter(|n| n.has_tag_name("condition"))
            .map(|el| CondSet::from_node_custom(&el, info).map_err(|e| e.into_inner()))
            .partition_results()?;
        if conds.is_empty() {
            Err(InvalidCsl::new(node, "Unconditional <choose> branch").into())
        } else {
            Ok(Conditions(match_type, conds))
        }
    }
}

impl CondSet {
    fn from_node_custom(node: &Node, info: &ParseInfo) -> Result<Self, ConditionError> {
        ConditionParser::from_node_custom(node, info).map(CondSet::from)
    }
}

impl FromNode for IfThen {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        let tag = "if or else-if";

        // CSL 1.0.1 <if match="MMM" vvv ></if> equivalent to
        // CSL-M <if><conditions match="all"><condition match="MMM" vvv /></conditions></if>

        // these are 'inline' ones directly on an if / if-else node
        let own_conditions: Result<Conditions, ConditionError> =
            CondSet::from_node_custom(node, info).map(|c| Conditions(Match::All, vec![c]));

        // these are child nodes (always accepted for CSL-M / forward compatibility)
        let sub_conditions: Result<Option<Conditions>, CslError> =
            max1_child(tag, "conditions", node.children(), info);

        use self::ConditionError::*;

        let conditions: Conditions = (match (own_conditions, sub_conditions) {
            // just an if block
            (Ok(own), Ok(None)) => Ok(own),
            // just an if block, that failed
            (Err(e), Ok(None)) => Err(e.into_inner()),
            // no conds on if block, but error in <conditions>
            (Err(Unconditional(_)), Err(esub)) => Err(esub),
            // no conds on if block, but <conditions> present
            (Err(Unconditional(_)), Ok(Some(sub))) => Ok(sub),
            // if block has conditions, and <conditions> was also present
            (Err(Invalid(_)), Ok(Some(_)))
            | (Err(Invalid(_)), Err(_))
            | (Ok(_), Ok(Some(_)))
            | (Ok(_), Err(_)) => {
                return Err(InvalidCsl::new(
                    node,
                    &format!(
                        "{} can only have its own conditions OR a <conditions> block",
                        tag
                    ),
                )
                .into())
            }
        })?;
        let elements = node
            .children()
            .filter(|n| n.is_element() && !n.has_tag_name("conditions"))
            .map(|el| Element::from_node(&el, info))
            .partition_results()?;
        Ok(IfThen(conditions, elements))
    }
}

fn choose_el(node: &Node, info: &ParseInfo) -> Result<Element, CslError> {
    let mut if_block: Option<IfThen> = None;
    let mut elseifs = vec![];
    let mut else_block = Else(vec![]);
    let mut seen_if = false;
    let mut seen_else = false;

    let unrecognised = |el, tag| {
        if tag == "if" || tag == "else-if" || tag == "else" {
            return Err(InvalidCsl::new(
                el,
                &format!(
                    "<choose> elements out of order; found <{}> in wrong position",
                    tag
                ),
            )
            .into());
        }
        Err(InvalidCsl::new(el, &format!("Unrecognised element {} in <choose>", tag)).into())
    };

    for el in node.children().filter(|n| n.is_element()) {
        // TODO: figure out why doing this without a clone causes 'borrowed value does not
        // live long enough' problems.
        let tn = el.tag_name();
        let tag = tn.name().to_owned();
        if !seen_if {
            if tag == "if" {
                seen_if = true;
                if_block = Some(IfThen::from_node(&el, info)?);
            } else {
                return Err(InvalidCsl::new(&el, "<choose> blocks must begin with an <if>").into());
            }
        } else if !seen_else {
            if tag == "else-if" {
                elseifs.push(IfThen::from_node(&el, info)?);
            } else if tag == "else" {
                seen_else = true;
                else_block = Else::from_node(&el, info)?;
            } else {
                return unrecognised(&el, tag);
            }
        } else {
            return unrecognised(&el, tag);
        }
    }

    let _if = if_block.ok_or_else(|| InvalidCsl::new(node, "<choose> blocks must have an <if>"))?;

    Ok(Element::Choose(Arc::new(Choose(_if, elseifs, else_block))))
}

pub(crate) fn max1_child<T: FromNode>(
    parent_tag: &str,
    child_tag: &str,
    els: Children,
    info: &ParseInfo,
) -> Result<Option<T>, CslError> {
    // TODO: remove the allocation here, with a cloned iterator / peekable
    let subst_els: Vec<_> = els.filter(|n| n.has_tag_name(child_tag)).collect();
    if subst_els.len() > 1 {
        return Err(InvalidCsl::new(
            &subst_els[1],
            &format!(
                "There can only be one <{}> in a <{}> block.",
                child_tag, parent_tag
            ),
        )
        .into());
    }
    let substs = subst_els
        .iter()
        .map(|el| T::from_node(&el, info))
        .partition_results()?;
    let substitute = substs.into_iter().nth(0);
    Ok(substitute)
}

impl AttrChecker for TextCase {
    fn filter_attribute(attr: &str) -> bool {
        attr == "text-case"
    }
}

impl<T> AttrChecker for Option<T>
where
    T: AttrChecker,
{
    fn filter_attribute(attr: &str) -> bool {
        T::filter_attribute(attr)
    }
    fn filter_attribute_full(attr: &roxmltree::Attribute) -> bool {
        T::filter_attribute_full(attr)
    }
}

impl FromNode for TextCase {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        Ok(attribute_optional_forgiving(node, "text-case", info))
    }
}

/// Reads the `form` of a `<date-part>`. citeproc-js throws (`CSL.Util.Dates[name][form] is not a
/// function`) for a form that the part does not define, and treats an empty `form=""` like an
/// absent one, so an unknown value is a style error here as well.
fn date_part_form<T: GetAttribute>(node: &Node, info: &ParseInfo) -> Result<Option<T>, InvalidCsl> {
    if node.exact_attribute("form") == Some("") {
        return Ok(None);
    }
    attribute_option(node, "form", info)
}

impl DatePart {
    fn from_node_dp(node: &Node, full: bool, info: &ParseInfo) -> FromNodeResult<Self> {
        let name: DatePartName = attribute_required(node, "name", info)?;
        let has_explicit_strip_periods = node.has_exact_attribute("strip-periods");
        let (form, has_explicit_form) = match name {
            DatePartName::Year => {
                // long, short, numeric (zero-padded, accepted by citeproc-js only) and imperial
                // (CSL-M). `numeric-leading-zeros`, `ordinal` and unknown values are errors.
                let opt: Option<YearForm> = date_part_form(node, info)?;
                (DatePartForm::Year(opt.unwrap_or_default()), opt.is_some())
            }
            DatePartName::Month => {
                let opt: Option<MonthForm> = date_part_form(node, info)?;
                (
                    DatePartForm::Month(
                        opt.unwrap_or_default(),
                        bool::attribute_default_val(node, "strip-periods", info, false)?,
                    ),
                    opt.is_some(),
                )
            }
            DatePartName::Day => {
                // Leniency: citeproc-js aliases the non-spec `form="long"` of a day to `numeric`
                // (`CSL.Util.Dates.day["long"] = day.numeric`, :19523), so it is accepted and
                // rendered as `numeric`. `short`, `imperial` and unknown values are errors.
                let opt: Option<DayForm> = if node.exact_attribute("form") == Some("long") {
                    Some(DayForm::Numeric)
                } else {
                    date_part_form(node, info)?
                };
                (DatePartForm::Day(opt.unwrap_or_default()), opt.is_some())
            }
        };
        Ok(DatePart {
            form,
            has_explicit_form,
            has_explicit_strip_periods,
            // affixes are ignored on locale-date date-parts (matching citeproc-js)
            affixes: if full {
                Option::from_node(node, info)?
            } else {
                None
            },
            formatting: Option::from_node(node, info)?,
            text_case: attribute_option_forgiving(node, "text-case", info),
            range_delimiter: Option::from_node(node, info)?,
        })
    }
}

impl FromNode for IndependentDate {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        let elements = node
            .children()
            .filter(|n| n.is_element() && n.has_tag_name("date-part"))
            .map(|el| DatePart::from_node_dp(&el, true, info))
            .partition_results()?;
        Ok(IndependentDate {
            variable: attribute_var_type(node, "variable", NeedVarType::Date, info)?,
            date_parts: elements,
            text_case: attribute_optional_forgiving(node, "text-case", info),
            affixes: Option::from_node(node, info)?,
            formatting: Option::from_node(node, info)?,
            display: attribute_option_forgiving(node, "display", info),
            delimiter: attribute_option(node, "delimiter", info)?,
        })
    }
}

impl FromNode for LocalizedDate {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        let elements = node
            .children()
            .filter(|n| n.is_element() && n.has_tag_name("date-part"))
            // no affixes if you're calling a locale date
            .map(|el| DatePart::from_node_dp(&el, false, info))
            .partition_results()?;
        Ok(LocalizedDate {
            variable: attribute_var_type(node, "variable", NeedVarType::Date, info)?,
            parts_selector: attribute_optional_forgiving(node, "date-parts", info),
            date_parts: elements,
            form: attribute_required(node, "form", info)?,
            affixes: Option::from_node(node, info)?,
            formatting: Option::from_node(node, info)?,
            display: attribute_option_forgiving(node, "display", info),
            text_case: attribute_optional_forgiving(node, "text-case", info),
        })
    }
}

impl FromNode for BodyDate {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        if node.has_exact_attribute("form") {
            Ok(BodyDate::Local(LocalizedDate::from_node(node, info)?))
        } else {
            Ok(BodyDate::Indep(IndependentDate::from_node(node, info)?))
        }
    }
}

fn empty_group() -> Element {
    Element::Group(Group {
        elements: Vec::new(),
        formatting: None,
        delimiter: None,
        affixes: None,
        display: None,
        is_parallel: false,
    })
}

impl FromNode for Element {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        match node.tag_name().name() {
            "text" => Ok(Element::Text(TextElement::from_node(node, info)?)),
            "label" => match node.exact_attribute("variable") {
                Some(v) if NumberVariable::get_attr(v, &info.features).is_ok() => {
                    Ok(Element::Label(LabelElement::from_node(node, info)?))
                }
                Some(v) => {
                    warn!("ignoring <label> with unknown variable \"{}\"", v);
                    Ok(empty_group())
                }
                None => {
                    warn!("ignoring <label> without variable attribute");
                    Ok(empty_group())
                }
            },
            "number" => match node.exact_attribute("variable") {
                Some(v) if NumberVariable::get_attr(v, &info.features).is_ok() => {
                    Ok(Element::Number(NumberElement::from_node(node, info)?))
                }
                Some(v) => Ok(Element::Text(TextElement {
                    source: TextSource::CustomVariable(Atom::from(v), VariableForm::Long),
                    formatting: Option::from_node(node, info)?,
                    affixes: Option::from_node(node, info)?,
                    quotes: false,
                    strip_periods: false,
                    text_case: attribute_optional_forgiving(node, "text-case", info),
                    display: attribute_option_forgiving(node, "display", info),
                })),
                None => {
                    warn!("ignoring <number> without variable attribute");
                    Ok(empty_group())
                }
            },
            "group" | "alternative" => Ok(Element::Group(Group::from_node(node, info)?)),
            "alternative-text" => Ok(empty_group()),
            "names" => Ok(Element::Names(Arc::new(Names::from_node(node, info)?))),
            "choose" => Ok(choose_el(node, info)?),
            "date" => match node.exact_attribute("variable") {
                Some(v) if DateVariable::get_attr(v, &info.features).is_ok() => {
                    Ok(Element::Date(Arc::new(BodyDate::from_node(node, info)?)))
                }
                Some(v) => {
                    warn!("ignoring <date> with unknown variable \"{}\"", v);
                    Ok(empty_group())
                }
                None => {
                    warn!("ignoring <date> without variable attribute");
                    Ok(empty_group())
                }
            },
            other => {
                warn!("ignoring unrecognised CSL element <{}>", other);
                Ok(empty_group())
            }
        }
    }
}

impl FromNode for MacroMap {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        let elements: Result<Vec<_>, _> = node
            .children()
            .filter(|n| n.is_element())
            .map(|el| Element::from_node(&el, info))
            .collect();
        let name = match node.exact_attribute("name") {
            Some(n) => n,
            None => {
                return Err(InvalidCsl::new(node, "<macro> must have a `name` attribute.").into());
            }
        };
        Ok(MacroMap {
            name: name.into(),
            elements: elements?,
        })
    }
    fn select_child(node: &Node) -> bool {
        node.has_tag_name("macro")
    }
    const CHILD_DESC: &'static str = "macro";
}

struct MacroHeader {
    name: SmartString,
}

impl FromNode for MacroHeader {
    fn from_node(node: &Node, _info: &ParseInfo) -> FromNodeResult<Self> {
        let name = match node.exact_attribute("name") {
            Some(n) => n,
            None => {
                return Err(InvalidCsl::new(node, "<macro> must have a `name` attribute.").into());
            }
        };
        Ok(MacroHeader { name: name.into() })
    }
    fn select_child(node: &Node) -> bool {
        node.has_tag_name("macro")
    }
    const CHILD_DESC: &'static str = "macro";
}

fn write_slot_once<T: FromNode>(
    el: &Node,
    info: &ParseInfo,
    slot: &mut Option<T>,
) -> FromNodeResult<()> {
    if slot.is_some() {
        return Err(InvalidCsl::new(
            &el,
            &format!(
                "There can only be one <{}> in a <names> block.",
                el.tag_name().name(),
            ),
        )
        .into());
    }
    let t = T::from_node(el, info)?;
    *slot = Some(t);
    Ok(())
}

impl FromNode for Names {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        let mut name = None;
        let mut label: Option<NameLabelInput> = None;
        let mut et_al = None;
        let mut with = None;
        let mut institution = None;
        let mut substitute = None;
        for child in node.children().filter(|child| child.is_element()) {
            let tag_name = child.tag_name().name();
            match tag_name {
                "name" => write_slot_once(&child, info, &mut name)?,
                "institution" => write_slot_once(&child, info, &mut institution)?,
                "et-al" => write_slot_once(&child, info, &mut et_al)?,
                "label" => {
                    write_slot_once(&child, info, &mut label)?;
                    if let Some(ref mut label) = label {
                        label.after_name = name.is_some();
                    }
                }
                "with" => write_slot_once(&child, info, &mut with)?,
                "substitute" => write_slot_once(&child, info, &mut substitute)?,
                other => {
                    warn!("ignoring unknown element <{}> inside <names>", other);
                }
            }
        }

        let variables = node.exact_attribute("variable")
            .map(|s| {
                s.split_whitespace()
                    .filter_map(|tok| match NameVariable::get_attr(tok, &info.features) {
                        Ok(nv) => Some(nv),
                        Err(_) => {
                            warn!("ignoring unknown name variable \"{}\"", tok);
                            None
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();

        Ok(Names {
            variables,
            name,
            institution,
            with,
            et_al,
            label,
            substitute,
            affixes: Option::from_node(node, info)?,
            formatting: Option::from_node(node, info)?,
            display: attribute_option_forgiving(node, "display", info),
            delimiter: attribute_option(node, "delimiter", info)?,
        })
    }
}

impl FromNode for Institution {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        use crate::style::InstitutionUseFirst::*;
        let uf = node.exact_attribute("use-first");
        let suf = node.exact_attribute("substitute-use-first");
        let use_first = match (uf, suf) {
            (Some(_), _) => Some(Normal(attribute_int(node, "use-first", 1)?)),
            (None, Some(_)) => Some(Substitute(attribute_int(node, "substitute-use-first", 1)?)),
            (None, None) => None,
        };

        let institution_parts = node
            .children()
            .filter(|n| n.is_element() && n.has_tag_name("institution-part"))
            .map(|el| InstitutionPart::from_node(&el, info))
            .partition_results()?;

        let and = match node.exact_attribute("and") {
            Some("none") | None => None,
            Some(_) => attribute_option_forgiving(node, "and", info),
        };

        Ok(Institution {
            and,
            delimiter: attribute_option(node, "delimiter", info)?,
            use_first,
            use_last: attribute_option_int(node, "use-last")?,
            reverse_order: bool::attribute_default_val(node, "reverse-order", info, false)?,
            parts_selector: attribute_optional_forgiving(node, "institution-parts", info),
            institution_parts,
        })
    }
}

impl FromNode for InstitutionPart {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        Ok(InstitutionPart {
            name: InstitutionPartName::from_node(node, info)?,
            formatting: Option::from_node(node, info)?,
            affixes: Option::from_node(node, info)?,
            strip_periods: bool::attribute_default_val(node, "strip-periods", info, false)?,
        })
    }
}

impl FromNode for InstitutionPartName {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        match node.exact_attribute("name") {
            Some("long") => Ok(InstitutionPartName::Long(bool::attribute_default_val(
                node, "if-short", info, false,
            )?)),
            Some("short") => Ok(InstitutionPartName::Short),
            Some(ref val) => Err(InvalidCsl::attr_val(node, "name", val).into()),
            None => Err(InvalidCsl::missing(node, "name").into()),
        }
    }
}

impl FromNode for Name {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        // for inheriting from cs:style/cs:citation/cs:bibliography
        let mut delim_attr = "delimiter";
        let mut form_attr = "form";
        let mut name_part_given = None;
        let mut name_part_family = None;
        if node.tag_name().name() != "name" {
            delim_attr = "name-delimiter";
            form_attr = "name-form";
        } else {
            let parts = |val| {
                node.children()
                    .filter(move |el| {
                        el.is_element()
                            && el.has_tag_name("name-part")
                            && el.exact_attribute("name") == Some(val)
                    })
                    .map(|el| NamePart::from_node(&el, info))
                    .filter_map(|np| np.ok())
            };
            name_part_given = parts("given").nth(0);
            name_part_family = parts("family").nth(0);
        }
        Ok(Name {
            and: attribute_option_forgiving(node, "and", info),
            delimiter: attribute_option(node, delim_attr, info)?,
            delimiter_precedes_et_al: attribute_option_forgiving(
                node,
                "delimiter-precedes-et-al",
                info,
            ),
            delimiter_precedes_last: attribute_option_forgiving(
                node,
                "delimiter-precedes-last",
                info,
            ),
            et_al_min: attribute_option_int(node, "et-al-min")?,
            et_al_use_last: bool::attribute_option(node, "et-al-use-last", info)?,
            et_al_use_first: attribute_option_int(node, "et-al-use-first")?,
            et_al_subsequent_min: attribute_option_int(node, "et-al-subsequent-min")?,
            et_al_subsequent_use_first: attribute_option_int(node, "et-al-subsequent-use-first")?,
            form: attribute_option_forgiving(node, form_attr, info),
            // Match citeproc-js `CSL.Attributes["@initialize"]` (citeproc_commonjs.js:17192-17196):
            // only `initialize="false"` is stored, so `initialize="true"` cannot override a
            // `false` inherited from `cs:style`, `cs:citation` or `cs:bibliography`.
            initialize: bool::attribute_option(node, "initialize", info)?.filter(|on| !*on),
            initialize_with: attribute_option(node, "initialize-with", info)?,
            name_as_sort_order: attribute_option_forgiving(node, "name-as-sort-order", info),
            sort_separator: attribute_option(node, "sort-separator", info)?,
            formatting: Option::from_node(node, info)?,
            affixes: Option::from_node(node, info)?,
            name_part_given,
            institution_family: name_part_family.clone(),
            name_part_family,
        })
    }
}

impl FromNode for NameEtAl {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        Ok(NameEtAl {
            term: attribute_string(node, "term"),
            formatting: Option::from_node(node, info)?,
        })
    }
}

impl FromNode for NameWith {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        Ok(NameWith {
            formatting: Option::from_node(node, info)?,
            affixes: Option::from_node(node, info)?,
        })
    }
}

impl FromNode for NamePart {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        Ok(NamePart {
            name: attribute_required(node, "name", info)?,
            text_case: TextCase::from_node(node, info)?,
            formatting: Option::from_node(node, info)?,
            affixes: Option::from_node(node, info)?,
        })
    }
}

impl FromNode for NameLabelInput {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        Ok(NameLabelInput {
            form: attribute_option_forgiving(node, "form", info),
            plural: attribute_option_forgiving(node, "plural", info),
            strip_periods: bool::attribute_option(node, "strip-periods", info)?,
            formatting: Option::from_node(node, info)?,
            affixes: Option::from_node(node, info)?,
            text_case: attribute_option_forgiving(node, "text-case", info),
            // Context-dependent; we set this in Names::from_node()
            after_name: false,
        })
    }
}

impl FromNode for Substitute {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        let els = node
            .children()
            .filter(|n| n.is_element())
            .map(|el| Element::from_node(&el, info))
            .partition_results()?;
        Ok(Substitute(els))
    }
}

struct TextContent(Option<String>);

impl FromNode for TextContent {
    fn from_node(node: &Node, _info: &ParseInfo) -> FromNodeResult<Self> {
        let opt_s = node.text().and_then(|s| {
            if s.trim().is_empty() {
                None
            } else {
                let t = s.trim_matches('\n');
                if t.is_empty() {
                    None
                } else {
                    Some(String::from(t))
                }
            }
        });
        Ok(TextContent(opt_s))
    }
}

impl FromNode for TermPlurality {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        let always: Option<String> = TextContent::from_node(node, info)?.0.map(|s| s.into());
        let single: Option<TextContent> = max1_child("term", "single", node.children(), info)?;
        let multiple: Option<TextContent> = max1_child("term", "multiple", node.children(), info)?;
        match (always, single, multiple) {
            // empty term is valid
            (None, None, None) => Ok(TermPlurality::Invariant("".into())),
            // <term>plain text content</term>
            (Some(a), None, None) => Ok(TermPlurality::Invariant(a)),
            // <term> ANYTHING <single> s </single> <multiple> m </multiple></term>
            (_, Some(s), Some(m)) => Ok(TermPlurality::Pluralized {
                single: s.0.unwrap_or_else(|| "".into()),
                multiple: m.0.unwrap_or_else(|| "".into()),
            }),
            // forgiving: single-only or multiple-only
            (_, Some(s), None) => Ok(TermPlurality::Invariant(s.0.unwrap_or_default())),
            (_, None, Some(m)) => Ok(TermPlurality::Invariant(m.0.unwrap_or_default())),
        }
    }
}

impl OrdinalMatch {
    pub fn default_for(n: u32) -> Self {
        if n < 10 {
            OrdinalMatch::LastDigit
        } else {
            OrdinalMatch::LastTwoDigits
        }
    }
}

impl FromNode for TermFormExtended {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        Ok(attribute_optional_forgiving(node, "form", info))
    }
}

impl FromNode for TermForm {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        Ok(attribute_optional_forgiving(node, "form", info))
    }
}

fn is_cslm_version_str(version: &str) -> bool {
    let v = version.trim();
    v.contains("mlz") || v.starts_with("1.1")
}

impl FromNode for CslVersionReq {
    fn from_node(node: &Node, _info: &ParseInfo) -> FromNodeResult<Self> {
        let raw_version = attribute_string(node, "version");
        let version = raw_version.trim();
        // Strip CSL-M suffix such as "1.1mlz1" -> "1.1"
        let normalized = if let Some(idx) = version.find("mlz") {
            &version[..idx]
        } else {
            version
        };
        let req = if version.is_empty() {
            VersionReq::parse(">=0.0.0").unwrap()
        } else {
            match VersionReq::parse(normalized) {
                Ok(r) => r,
                Err(_) if normalized.starts_with("1.") => VersionReq::exact(&COMPILED_VERSION_M),
                Err(_) => {
                    return Err(InvalidCsl::new(
                        node,
                        &format!("could not parse version string \"{}\"", &raw_version),
                    )
                    .into());
                }
            }
        };
        // Accept CSL 1.0.x, CSL 1.1 / CSL-M 1.1mlz*, and forward-compatible CSL 1.x versions
        let supported_1x = Version {
            major: 1,
            minor: 99,
            patch: 0,
            pre: Vec::new(),
            build: Vec::new(),
        };
        let matches_1x = req.matches(&COMPILED_VERSION)
            || req.matches(&COMPILED_VERSION_M)
            || req.matches(&supported_1x)
            || normalized.starts_with("1.");
        if !matches_1x {
            return Err(InvalidCsl::new(
                node,
                &format!(
                    "Unsupported CSL version: \"{}\". This engine supports {}.",
                    req, COMPILED_VERSION
                ),
            )
            .into());
        }
        Ok(CslVersionReq(req))
    }
}

impl FromNode for CslCslMVersionReq {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        let version = attribute_string(node, "version");
        let variant: CslVariant;
        let req = if version.ends_with("mlz1") {
            variant = CslVariant::CslM;
            VersionReq::parse(version.trim_end_matches("mlz1")).map_err(|_| {
                InvalidCsl::new(
                    node,
                    &"unsupported \"1.1mlz1\"-style version string (use variant=\"csl-m\" version=\"1.x\", for example)".to_string(),
                    )
            })?
        } else {
            // TODO: bootstrap attribute_optional with a dummy CslVariant::Csl
            variant = attribute_optional(node, "variant", info)?;
            VersionReq::parse(&version).map_err(|_| {
                InvalidCsl::new(
                    node,
                    &format!("could not parse version string \"{}\"", &version),
                )
            })?
        };
        let supported = match variant {
            CslVariant::Csl => COMPILED_VERSION,
            CslVariant::CslM => COMPILED_VERSION_M,
        };
        if !req.matches(&supported) {
            return Err(InvalidCsl::new(
                node,
                &format!(
                    "Unsupported version for variant {:?}: \"{}\". This engine supports {}.",
                    variant, req, supported
                ),
            )
            .into());
        }
        Ok(CslCslMVersionReq(variant, req))
    }
}

impl FromNode for Features {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        let mut features = info
            .options
            .features
            .clone()
            .unwrap_or_else(Default::default);
        let input = node
            .children()
            .filter(|n| n.is_element() && n.has_tag_name("feature"))
            .filter_map(|el| el.exact_attribute("name"));
        read_features_into(input, &mut features)
            .map_err(|s| InvalidCsl::new(node, &format!("Unrecognised feature flag `{}`", s)))?;
        Ok(features)
    }
    fn select_child(node: &Node) -> bool {
        node.has_tag_name("features")
    }
    const CHILD_DESC: &'static str = "features";
}

/// Maximum element nesting depth accepted in style/locale XML. Real-world CSL styles nest at
/// most 19 levels; kept at 128 (6.7x) because 20x (380) overflows a 2 MiB debug stack in the
/// recursive `FromNode` conversion.
pub const MAX_XML_NESTING_DEPTH: usize = 128;

/// Maximum length of a chain of macros calling macros. Real-world CSL styles nest at most 12
/// calls deep; 256 is >20x that while stopping pathological chains from overflowing the stack.
pub const MAX_MACRO_CALL_DEPTH: usize = 256;

/// Maximum worst-case expanded element count across a style's citation, bibliography, in-text
/// layouts, and sort keys (taking the max across mutually exclusive `<choose>` branches).
/// Real-world CSL styles reach at most 2,784 total; 65,536 is >23x that while rejecting
/// exponential macro-doubling DAGs before rendering can exhaust memory.
pub const MAX_EXPANDED_ELEMENTS: u64 = 65_536;

/// Returns an error if any element in the document under `root` is nested deeper than
/// [`MAX_XML_NESTING_DEPTH`]. Iterative, so it is itself safe on arbitrarily deep input.
pub(crate) fn check_nesting_depth(root: &Node) -> Result<(), StyleError> {
    let mut stack: Vec<(Node, usize)> = vec![(*root, 1)];
    while let Some((node, depth)) = stack.pop() {
        if depth > MAX_XML_NESTING_DEPTH {
            return Err(StyleError::Invalid(CslError(vec![InvalidCsl::new(
                &node,
                format!(
                    "XML elements are nested too deeply (more than {} levels)",
                    MAX_XML_NESTING_DEPTH
                ),
            )])));
        }
        for child in node.children().filter(|c| c.is_element()) {
            stack.push((child, depth + 1));
        }
    }
    Ok(())
}

/// Names of macros directly referenced (via `<text macro="..."/>`) from `elements`, in
/// document order, without duplicates.
fn macro_refs(elements: &[Element]) -> Vec<&SmartString> {
    let mut out: Vec<&SmartString> = Vec::new();
    let mut stack: Vec<&Element> = elements.iter().rev().collect();
    while let Some(el) = stack.pop() {
        match el {
            Element::Text(TextElement {
                source: TextSource::Macro(m),
                ..
            }) => {
                if !out.contains(&m) {
                    out.push(m);
                }
            }
            Element::Group(g) => stack.extend(g.elements.iter().rev()),
            Element::Choose(c) => {
                let Choose(if_, else_ifs, else_) = &**c;
                stack.extend(else_.0.iter().rev());
                for branch in else_ifs.iter().rev() {
                    stack.extend(branch.1.iter().rev());
                }
                stack.extend(if_.1.iter().rev());
            }
            Element::Names(n) => {
                if let Some(subst) = &n.substitute {
                    stack.extend(subst.0.iter().rev());
                }
            }
            Element::Text(_) | Element::Label(_) | Element::Number(_) | Element::Date(_) => {}
        }
    }
    out
}

/// Detects macro cycles (`a -> a`, `a -> b -> a`, ...) and over-long macro call chains.
/// On success, returns the macros in topological post-order (every callee before its callers).
/// On error, returns the offending macro name and a human-readable message.
fn check_macro_graph(
    macros: &FnvHashMap<SmartString, Vec<Element>>,
) -> Result<Vec<SmartString>, (SmartString, String)> {
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        OnPath,
        Done(usize),
    }
    let mut names: Vec<&SmartString> = macros.keys().collect();
    names.sort();
    let callees: FnvHashMap<&SmartString, Vec<&SmartString>> = names
        .iter()
        .map(|&n| {
            let refs = macro_refs(&macros[n])
                .into_iter()
                .filter(|r| macros.contains_key(*r))
                .collect();
            (n, refs)
        })
        .collect();

    let mut marks: FnvHashMap<&SmartString, Mark> =
        FnvHashMap::with_capacity_and_hasher(names.len(), Default::default());
    let mut post_order: Vec<SmartString> = Vec::with_capacity(names.len());
    for &start in &names {
        if marks.contains_key(start) {
            continue;
        }
        // Iterative DFS: (macro, index of next callee to visit, deepest callee chain so far).
        let mut path: Vec<(&SmartString, usize, usize)> = vec![(start, 0, 0)];
        marks.insert(start, Mark::OnPath);
        while let Some(top) = path.last_mut() {
            let (name, next, deepest) = *top;
            if let Some(&callee) = callees[name].get(next) {
                top.1 += 1;
                match marks.get(callee) {
                    Some(Mark::OnPath) => {
                        let from = path.iter().position(|(n, ..)| *n == callee).unwrap_or(0);
                        let mut cycle: Vec<String> = path[from..]
                            .iter()
                            .map(|(n, ..)| format!("`{}`", n))
                            .collect();
                        cycle.push(format!("`{}`", callee));
                        return Err((
                            callee.clone(),
                            format!("macro recursion is not allowed: {}", cycle.join(" -> ")),
                        ));
                    }
                    Some(Mark::Done(d)) => top.2 = deepest.max(*d),
                    None => {
                        marks.insert(callee, Mark::OnPath);
                        path.push((callee, 0, 0));
                    }
                }
            } else {
                let depth = deepest + 1;
                if depth > MAX_MACRO_CALL_DEPTH {
                    return Err((
                        name.clone(),
                        format!(
                            "macro `{}` starts a chain of more than {} nested macro calls",
                            name, MAX_MACRO_CALL_DEPTH
                        ),
                    ));
                }
                marks.insert(name, Mark::Done(depth));
                post_order.push(name.clone());
                path.pop();
                if let Some(parent) = path.last_mut() {
                    parent.2 = parent.2.max(depth);
                }
            }
        }
    }
    Ok(post_order)
}

/// Computes the worst-case expanded element count of `elements`, substituting precomputed
/// counts from `macro_counts` and taking the max across mutually exclusive `<choose>` branches.
/// Iterative with saturating `u64` arithmetic.
fn expanded_element_count(
    elements: &[Element],
    macro_counts: &FnvHashMap<SmartString, u64>,
) -> u64 {
    enum Frame<'a> {
        Seq(&'a [Element], usize, u64),
        Choose {
            choose: &'a Choose,
            branch_idx: usize,
            max_branch: u64,
        },
    }

    let mut stack = vec![Frame::Seq(elements, 0, 0)];
    loop {
        let mut push = None;
        let finished = match stack.last_mut().unwrap() {
            Frame::Seq(slice, idx, acc) => {
                if let Some(el) = slice.get(*idx) {
                    *idx += 1;
                    match el {
                        Element::Text(t) => {
                            let extra = match &t.source {
                                TextSource::Macro(m) => macro_counts.get(m).copied().unwrap_or(0),
                                _ => 0,
                            };
                            *acc = acc.saturating_add(1u64.saturating_add(extra));
                        }
                        Element::Label(_) | Element::Number(_) | Element::Date(_) => {
                            *acc = acc.saturating_add(1);
                        }
                        Element::Group(g) => {
                            push = Some(Frame::Seq(&g.elements, 0, 1));
                        }
                        Element::Names(n) => {
                            if let Some(subst) = &n.substitute {
                                push = Some(Frame::Seq(&subst.0, 0, 1));
                            } else {
                                *acc = acc.saturating_add(1);
                            }
                        }
                        Element::Choose(c) => {
                            push = Some(Frame::Choose {
                                choose: c,
                                branch_idx: 0,
                                max_branch: 0,
                            });
                        }
                    }
                    None
                } else {
                    Some(*acc)
                }
            }
            Frame::Choose {
                choose,
                branch_idx,
                max_branch,
            } => {
                let i = *branch_idx;
                *branch_idx += 1;
                if i == 0 {
                    push = Some(Frame::Seq(&choose.0 .1, 0, 0));
                    None
                } else if i <= choose.1.len() {
                    push = Some(Frame::Seq(&choose.1[i - 1].1, 0, 0));
                    None
                } else if i == choose.1.len() + 1 {
                    push = Some(Frame::Seq(&choose.2 .0, 0, 0));
                    None
                } else {
                    Some(1u64.saturating_add(*max_branch))
                }
            }
        };

        if let Some(frame) = push {
            stack.push(frame);
        } else if let Some(val) = finished {
            stack.pop();
            match stack.last_mut() {
                Some(Frame::Seq(_, _, acc)) => *acc = acc.saturating_add(val),
                Some(Frame::Choose { max_branch, .. }) => *max_branch = (*max_branch).max(val),
                None => return val,
            }
        }
    }
}

fn expanded_sort_count(sort: &Sort, macro_counts: &FnvHashMap<SmartString, u64>) -> u64 {
    let mut total = 0u64;
    for key in &sort.keys {
        let extra = match &key.sort_source {
            SortSource::Macro(m) => macro_counts.get(m).copied().unwrap_or(0),
            _ => 0,
        };
        total = total.saturating_add(1u64.saturating_add(extra));
    }
    total
}

/// Checks that the expanded element count of citation, bibliography, in-text layouts, and
/// their sort keys does not exceed [`MAX_EXPANDED_ELEMENTS`]. Memoized per macro in
/// topological order so the check runs in linear time.
fn check_macro_expansion(
    macros: &FnvHashMap<SmartString, Vec<Element>>,
    post_order: &[SmartString],
    citation: &Citation,
    bibliography: Option<&Bibliography>,
    intext: Option<&InText>,
) -> Result<(), (&'static str, String)> {
    let mut macro_counts: FnvHashMap<SmartString, u64> =
        FnvHashMap::with_capacity_and_hasher(post_order.len(), Default::default());
    for name in post_order {
        let count = expanded_element_count(&macros[name], &macro_counts);
        macro_counts.insert(name.clone(), count);
    }

    let mut total = 0u64;
    let mut add = |tag: &'static str, n: u64| -> Result<(), (&'static str, String)> {
        total = total.saturating_add(n);
        if total > MAX_EXPANDED_ELEMENTS {
            Err((
                tag,
                format!(
                    "style expands to more than {} elements (reached at least {} in `<{}>`)",
                    MAX_EXPANDED_ELEMENTS, total, tag
                ),
            ))
        } else {
            Ok(())
        }
    };

    add(
        "citation",
        expanded_element_count(&citation.layout.elements, &macro_counts),
    )?;
    for loc in &citation.locale_layouts {
        add(
            "citation",
            expanded_element_count(&loc.elements, &macro_counts),
        )?;
    }
    if let Some(sort) = &citation.sort {
        add("citation", expanded_sort_count(sort, &macro_counts))?;
    }
    if let Some(bib) = bibliography {
        add(
            "bibliography",
            expanded_element_count(&bib.layout.elements, &macro_counts),
        )?;
        for loc in &bib.locale_layouts {
            add(
                "bibliography",
                expanded_element_count(&loc.elements, &macro_counts),
            )?;
        }
        if let Some(sort) = &bib.sort {
            add("bibliography", expanded_sort_count(sort, &macro_counts))?;
        }
    }
    if let Some(it) = intext {
        add(
            "intext",
            expanded_element_count(&it.layout.elements, &macro_counts),
        )?;
    }
    Ok(())
}

impl Style {
    fn from_node_custom(
        node: &Node,
        default_info: &ParseInfo,
        info_block: Info,
    ) -> FromNodeResult<Self> {
        let version_req = CslVersionReq::from_node(node, default_info)?;
        let raw_version = attribute_string(node, "version");
        let is_cslm = is_cslm_version_str(&raw_version);
        let mut errors: Vec<InvalidCsl> = Vec::new();

        let known_children: &[&str] = &[
            "macro",        // 1
            "info",         // 2
            "features",     // 3
            "citation",     // 4
            "bibliography", // 5
            "locale",       // 6
            "intext",       // 7
        ];

        // Parse features first so we know how to interpret the rest.
        let mut features = max_one_child::<Features>(node, default_info, &mut errors)
            .ok()
            .flatten()
            .unwrap_or_else(|| {
                default_info
                    .options
                    .features
                    .clone()
                    .unwrap_or_else(Default::default)
            });

        // Automatically enable CSL-M runtime features for CSL-M styles (1.1 / 1.1mlz*)
        if is_cslm {
            features.condition_date_parts = true;
            features.conditions = true;
        }

        // Log but do not reject unknown top-level child elements (forward compatibility)
        for child in node.children().filter(|x| x.is_element()) {
            let tag = child.tag_name().name();
            if !known_children.contains(&tag) {
                warn!("ignoring unknown top-level element <{}> in <style>", tag);
            }
        }

        // We will check again later (for MacroMap) if there are macros without names.
        let mut throwaway = Vec::new();
        let macro_headers = many_children::<MacroHeader>(node, default_info, &mut throwaway)
            .unwrap_or_else(|_| Vec::new());
        let macro_names = macro_headers
            .into_iter()
            .map(|header| header.name)
            .collect();

        // Create our own info struct, ignoring the one passed in.
        // Modular CSL-M styles may reference external jurisdiction-module macros.
        let parse_info = ParseInfo {
            options: default_info.options.clone(),
            features: features.clone(),
            macros: if is_cslm { None } else { Some(macro_names) },
        };

        let citation = exactly_one_child::<Citation>(node, &parse_info, &mut errors);
        let bibliography = max_one_child::<Bibliography>(node, &parse_info, &mut errors);
        let intext = max_one_child::<InText>(node, &parse_info, &mut errors);

        let mut macros = FnvHashMap::default();
        let mut locale_overrides = FnvHashMap::default();

        let locales_res = many_children::<Locale>(node, &parse_info, &mut errors);
        if let Ok(locales) = locales_res {
            for loc in locales {
                locale_overrides
                    .entry(loc.lang.clone())
                    .and_modify(|existing: &mut Locale| existing.merge(&loc))
                    .or_insert(loc);
            }
        }

        let macro_res = many_children::<MacroMap>(node, &parse_info, &mut errors);
        if let Ok(macro_maps) = macro_res {
            for mut mac in macro_maps {
                // Mirror citeproc-js (`util_substitute.js:69-100`, `node_text.js:6-20`):
                // macros always execute wrapped in a group (`render_nesting_level >= 1`), so
                // `@display` on elements inside macro bodies is ignored.
                for el in &mut mac.elements {
                    strip_nested_display(el, false);
                }
                macros.insert(mac.name, mac.elements);
            }
        }

        let macro_order = match check_macro_graph(&macros) {
            Ok(order) => order,
            Err((name, message)) => {
                let macro_node = node
                    .children()
                    .find(|c| {
                        c.has_tag_name("macro") && c.exact_attribute("name") == Some(name.as_str())
                    })
                    .unwrap_or(*node);
                errors.push(InvalidCsl::new(&macro_node, message));
                Vec::new()
            }
        };

        if !errors.is_empty() {
            return Err(CslError(errors));
        }

        let mut citation = citation?;
        let mut bibliography = bibliography?;
        let mut intext = intext?;

        if let Err((tag, message)) = check_macro_expansion(
            &macros,
            &macro_order,
            &citation,
            bibliography.as_ref(),
            intext.as_ref(),
        ) {
            let err_node = node
                .children()
                .find(|c| c.has_tag_name(tag))
                .unwrap_or(*node);
            return Err(CslError(vec![InvalidCsl::new(&err_node, message)]));
        }

        for el in &mut citation.layout.elements {
            strip_nested_display(el, false);
        }
        if let Some(ref mut bib) = bibliography {
            // Mirror citeproc-js (`util_substitute.js:69-97`):
            // - Only top-level layout children (`render_nesting_level === 0`, descending through
            //   `<choose>` branches) honor `display="..."`.
            // - When `second-field-align` is set on `<bibliography>`, it takes precedence over
            //   explicit `display` attributes.
            let allow_top_level_display = bib.second_field_align.is_none();
            for el in &mut bib.layout.elements {
                strip_nested_display(el, allow_top_level_display);
            }
        }
        if let Some(ref mut it) = intext {
            for el in &mut it.layout.elements {
                strip_nested_display(el, false);
            }
        }
        // citeproc-js builds the citation layout, then the bibliography, then the in-text
        // layout (citeproc_commonjs.js:3901-3911), each macro only the first time it is called.
        let mut build = NamePartBuild::default();
        assign_build_name_parts(&mut citation.layout.elements, &mut macros, &mut build);
        if let Some(bib) = &mut bibliography {
            assign_build_name_parts(&mut bib.layout.elements, &mut macros, &mut build);
        }
        if let Some(it) = &mut intext {
            assign_build_name_parts(&mut it.layout.elements, &mut macros, &mut build);
        }

        let mut style = Style {
            macros,
            version_req,
            locale_overrides,
            features,
            info: info_block,
            citation,
            bibliography,
            intext,
            class: attribute_required(node, "class", &parse_info)?,
            default_locale: attribute_option_forgiving(node, "default-locale", &parse_info),
            name_inheritance: Name::from_node(&node, &parse_info)?,
            page_range_format: attribute_option_forgiving(node, "page-range-format", &parse_info),
            demote_non_dropping_particle: attribute_optional_forgiving(
                node,
                "demote-non-dropping-particle",
                &parse_info,
            ),
            initialize_with_hyphen: bool::attribute_default_val(
                node,
                "initialize-with-hyphen",
                &parse_info,
                true,
            )?,
            names_delimiter: attribute_option(node, "names-delimiter", &parse_info)?,
            tracks_position: false,
        };
        style.tracks_position = style.update_mode_is_position();
        Ok(style)
    }
}

/// Clears `display` attributes on non-top-level elements, matching citeproc-js
/// (`util_substitute.js:69-100`), where `@display` is only applied when
/// `state.build.render_nesting_level === 0`. `<choose>`/`<if>`/`<else-if>`/`<else>`
/// do not increment `render_nesting_level`, whereas `<group>`, `<names>`, `<text>`,
/// `<date>`, and `<number>` do.
fn strip_nested_display(el: &mut Element, allow_top_level: bool) {
    match el {
        Element::Text(t) => {
            if !allow_top_level {
                t.display = None;
            }
        }
        Element::Number(n) => {
            if !allow_top_level {
                n.display = None;
            }
        }
        Element::Date(d) => {
            if !allow_top_level {
                match std::sync::Arc::make_mut(d) {
                    BodyDate::Indep(id) => id.display = None,
                    BodyDate::Local(ld) => ld.display = None,
                }
            }
        }
        Element::Names(n) => {
            let names = std::sync::Arc::make_mut(n);
            if !allow_top_level {
                names.display = None;
            }
            if let Some(ref mut subst) = names.substitute {
                for child in &mut subst.0 {
                    strip_nested_display(child, false);
                }
            }
        }
        Element::Group(g) => {
            if !allow_top_level {
                g.display = None;
            }
            for child in &mut g.elements {
                strip_nested_display(child, false);
            }
        }
        Element::Choose(c) => {
            let choose = std::sync::Arc::make_mut(c);
            for child in &mut choose.0 .1 {
                strip_nested_display(child, allow_top_level);
            }
            for branch in &mut choose.1 {
                for child in &mut branch.1 {
                    strip_nested_display(child, allow_top_level);
                }
            }
            for child in &mut choose.2 .0 {
                strip_nested_display(child, allow_top_level);
            }
        }
        Element::Label(_) => {}
    }
}

impl Style {
    /// Whether citeproc-js ends its build with `state.opt.update_mode === CSL.POSITION`, the
    /// only mode in which it assigns `item.position` to cites (citeproc_commonjs.js:7178,
    /// :7196, :7282). The mode is set by `@position` on a condition (:15927) and by a `cs:name`
    /// whose `et-al-subsequent-min` / `et-al-subsequent-use-first` differ from the plain
    /// option (:14741-14750), and reset to numeric by a `citation-number` variable in the
    /// citation (:15389-15393), so the last of these in build order wins. The build order is
    /// the citation layout, the bibliography layout, the in-text layout, each macro the
    /// first time it is called (`CSL.getMacroTarget`, :3009-3018).
    pub(crate) fn update_mode_is_position(&self) -> bool {
        #[derive(Clone, Copy, PartialEq)]
        enum Mode {
            None,
            Position,
            Numeric,
        }
        struct Walk<'a> {
            style: &'a Style,
            base: Name,
            built: FnvHashSet<&'a SmartString>,
            mode: Mode,
            in_citation: bool,
        }
        impl<'a> Walk<'a> {
            fn name_el(&mut self, own: Option<&Name>) {
                let inherited = match own {
                    Some(own) => self.base.merge(own),
                    None => self.base.clone(),
                };
                let differs = |sub: Option<u32>, plain: Option<u32>| matches!(sub, Some(s) if s != 0 && Some(s) != plain);
                if differs(inherited.et_al_subsequent_min, inherited.et_al_min)
                    || differs(inherited.et_al_subsequent_use_first, inherited.et_al_use_first)
                {
                    self.mode = Mode::Position;
                }
            }
            fn elements(&mut self, elements: &'a [Element]) {
                for el in elements {
                    match el {
                        Element::Text(t) => match &t.source {
                            TextSource::Macro(name) => {
                                if self.built.insert(name) {
                                    if let Some(body) = self.style.macros.get(name) {
                                        self.elements(body);
                                    }
                                }
                            }
                            TextSource::Variable(
                                StandardVariable::Number(NumberVariable::CitationNumber),
                                _,
                            ) if self.in_citation => self.mode = Mode::Numeric,
                            _ => {}
                        },
                        Element::Group(g) => self.elements(&g.elements),
                        Element::Choose(c) => {
                            let Choose(if_, else_ifs, else_) = &**c;
                            for branch in std::iter::once(if_).chain(else_ifs.iter()) {
                                let Conditions(_, sets) = &branch.0;
                                if sets
                                    .iter()
                                    .any(|s| s.conds.iter().any(|c| matches!(c, Cond::Position(_) | Cond::CustomPosition(_))))
                                {
                                    self.mode = Mode::Position;
                                }
                                self.elements(&branch.1);
                            }
                            self.elements(&else_.0);
                        }
                        Element::Names(n) => {
                            self.name_el(n.name.as_ref());
                            if let Some(subst) = &n.substitute {
                                self.elements(&subst.0);
                            }
                        }
                        Element::Number(_) | Element::Date(_) | Element::Label(_) => {}
                    }
                }
            }
        }
        let mut walk = Walk {
            style: self,
            base: self.name_citation(),
            built: Default::default(),
            mode: Mode::None,
            in_citation: true,
        };
        walk.elements(&self.citation.layout.elements);
        walk.in_citation = false;
        if let Some(bib) = &self.bibliography {
            walk.elements(&bib.layout.elements);
        }
        if let Some(it) = &self.intext {
            walk.elements(&it.layout.elements);
        }
        walk.mode == Mode::Position
    }
}

/// The build state citeproc-js keeps for `<name-part>` while it turns the style into tokens.
#[derive(Default)]
struct NamePartBuild {
    names_level: u32,
    family: Option<NamePart>,
    given: Option<NamePart>,
    built_macros: FnvHashSet<SmartString>,
}

/// Mirror citeproc-js's build of `<names>` name-parts. `CSL.Node["name-part"]` stores the part
/// in `state.build.family`/`given` (citeproc_commonjs.js:14896-14899). A non-singleton
/// `<names>` takes whatever is stored there when its end tag is built, and only the outermost
/// `<names>` clears it (:14952-14958). So a `<names>` inside `<substitute>` whose `<name>` has
/// no name-part gets the enclosing one, and an enclosing `<names>` without its own gets the
/// last one its substitute set. A macro is built only the first time it is called
/// (`CSL.getMacroTarget`, :3009-3018), and every later call runs those tokens, so the
/// context of that first call decides for all of them. Sort keys build their macros apart
/// (:3011-3012) and are not part of this.
fn assign_build_name_parts(
    elements: &mut [Element],
    macros: &mut FnvHashMap<SmartString, Vec<Element>>,
    build: &mut NamePartBuild,
) {
    for el in elements.iter_mut() {
        match el {
            Element::Text(t) => {
                if let TextSource::Macro(name) = &t.source {
                    if build.built_macros.insert(name.clone()) {
                        if let Some(mut body) = macros.remove(name) {
                            assign_build_name_parts(&mut body, macros, build);
                            macros.insert(name.clone(), body);
                        }
                    }
                }
            }
            Element::Group(g) => assign_build_name_parts(&mut g.elements, macros, build),
            Element::Choose(c) => {
                let choose = Arc::make_mut(c);
                assign_build_name_parts(&mut choose.0 .1, macros, build);
                for branch in &mut choose.1 {
                    assign_build_name_parts(&mut branch.1, macros, build);
                }
                assign_build_name_parts(&mut choose.2 .0, macros, build);
            }
            Element::Names(n) => {
                let names = Arc::make_mut(n);
                // `<names variable="..."/>` is a singleton token: no start or end tag.
                let singleton = names.name.is_none()
                    && names.label.is_none()
                    && names.et_al.is_none()
                    && names.substitute.is_none()
                    && names.with.is_none()
                    && names.institution.is_none();
                if singleton {
                    continue;
                }
                build.names_level += 1;
                if let Some(name) = &names.name {
                    if name.name_part_family.is_some() {
                        build.family = name.name_part_family.clone();
                    }
                    if name.name_part_given.is_some() {
                        build.given = name.name_part_given.clone();
                    }
                }
                if let Some(subst) = &mut names.substitute {
                    assign_build_name_parts(&mut subst.0, macros, build);
                }
                if let Some(name) = &mut names.name {
                    name.name_part_family = build.family.clone();
                    name.name_part_given = build.given.clone();
                }
                if build.names_level == 1 {
                    build.family = None;
                    build.given = None;
                }
                build.names_level -= 1;
            }
            Element::Number(_) | Element::Date(_) | Element::Label(_) => {}
        }
    }
}
