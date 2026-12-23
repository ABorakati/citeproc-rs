// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2020 Corporation for Digital Scholarship

//! The cs:info element contains the style’s metadata. Its structure is based on the Atom
//! Syndication Format. In independent styles, cs:info has the following child elements:
//! - cs:id (mandatory) - a URI (but in practice only a URL)
//! - cs:title (mandatory) [xml:lang]
//! - cs:title-short
//! - cs:updated (mandatory)
//! - cs:category
//! - cs:author and cs:contributor
//!     > Within these elements, the child element cs:name must appear once, while cs:email and
//!     cs:uri each may appear once. These child elements should contain respectively the name,
//!     email address and URI of the author or contributor.
//! - cs:issn, cs:eissn, cs:issnl
//! - cs:link rel="self | template | documentation" href="URI" [xml:lang]
//! - cs:rights [xml:lang]
//! - cs:summary
//!
//! In dependent styles:
//! - cs:link must be used with rel set to 'independent-parent' and href pointing to the URI (id) of the
//! independent parent style.
//! - cs:link should not be used with rel set to template

use crate::terms::Category;
use crate::Lang;
#[cfg(feature = "serde")]
use serde::Serialize;
use std::fmt;
use std::marker::PhantomData;
use std::str::FromStr;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub nanos: u32,
    pub offset_minutes: i16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimestampParseError;

impl fmt::Display for TimestampParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid ISO-8601 / RFC-3339 timestamp")
    }
}

impl std::error::Error for TimestampParseError {}

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

fn parse_ascii_digits_u32(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() {
        return None;
    }
    let mut val: u32 = 0;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        val = val * 10 + (b - b'0') as u32;
    }
    Some(val)
}

impl Timestamp {
    pub fn parse(s: &str) -> Result<Self, TimestampParseError> {
        let b = s.as_bytes();
        if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
            return Err(TimestampParseError);
        }
        let year = parse_ascii_digits_u32(&b[0..4]).ok_or(TimestampParseError)? as i32;
        let month = parse_ascii_digits_u32(&b[5..7]).ok_or(TimestampParseError)? as u8;
        let day = parse_ascii_digits_u32(&b[8..10]).ok_or(TimestampParseError)? as u8;
        if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
            return Err(TimestampParseError);
        }
        if b.len() == 10 {
            return Ok(Timestamp {
                year,
                month,
                day,
                hour: 0,
                minute: 0,
                second: 0,
                nanos: 0,
                offset_minutes: 0,
            });
        }
        if b.len() < 19
            || !matches!(b[10], b'T' | b't' | b' ')
            || b[13] != b':'
            || b[16] != b':'
        {
            return Err(TimestampParseError);
        }
        let hour = parse_ascii_digits_u32(&b[11..13]).ok_or(TimestampParseError)? as u8;
        let minute = parse_ascii_digits_u32(&b[14..16]).ok_or(TimestampParseError)? as u8;
        let second = parse_ascii_digits_u32(&b[17..19]).ok_or(TimestampParseError)? as u8;
        if hour > 23 || minute > 59 || second > 60 {
            return Err(TimestampParseError);
        }

        let mut pos = 19;
        let mut nanos: u32 = 0;
        if b.get(pos) == Some(&b'.') {
            pos += 1;
            if pos >= b.len() || !b[pos].is_ascii_digit() {
                return Err(TimestampParseError);
            }
            let mut frac_digits = 0u32;
            while pos < b.len() && b[pos].is_ascii_digit() {
                if frac_digits < 9 {
                    nanos = nanos * 10 + (b[pos] - b'0') as u32;
                }
                frac_digits += 1;
                pos += 1;
            }
            while frac_digits < 9 {
                nanos *= 10;
                frac_digits += 1;
            }
        }

        let offset_minutes = if pos == b.len() {
            0
        } else if pos + 1 == b.len() && matches!(b[pos], b'Z' | b'z') {
            0
        } else if matches!(b[pos], b'+' | b'-') {
            let sign: i16 = if b[pos] == b'-' { -1 } else { 1 };
            let rest = &b[pos + 1..];
            let (off_h, off_m) = if rest.len() == 5 && rest[2] == b':' {
                (
                    parse_ascii_digits_u32(&rest[0..2]).ok_or(TimestampParseError)?,
                    parse_ascii_digits_u32(&rest[3..5]).ok_or(TimestampParseError)?,
                )
            } else if rest.len() == 4 {
                (
                    parse_ascii_digits_u32(&rest[0..2]).ok_or(TimestampParseError)?,
                    parse_ascii_digits_u32(&rest[2..4]).ok_or(TimestampParseError)?,
                )
            } else {
                return Err(TimestampParseError);
            };
            if off_h > 23 || off_m > 59 {
                return Err(TimestampParseError);
            }
            sign * (off_h as i16 * 60 + off_m as i16)
        } else {
            return Err(TimestampParseError);
        };

        Ok(Timestamp {
            year,
            month,
            day,
            hour,
            minute,
            second,
            nanos,
            offset_minutes,
        })
    }
}

impl FromStr for Timestamp {
    type Err = TimestampParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Timestamp::parse(s)
    }
}

impl Default for Timestamp {
    fn default() -> Self {
        Timestamp {
            year: 2000,
            month: 1,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
            nanos: 0,
            offset_minutes: 0,
        }
    }
}

fn write_nanos(f: &mut fmt::Formatter<'_>, nanos: u32) -> fmt::Result {
    if nanos == 0 {
        return Ok(());
    }
    let mut buf = [0u8; 9];
    let mut n = nanos;
    for i in (0..9).rev() {
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    let mut end = 9;
    while end > 0 && buf[end - 1] == b'0' {
        end -= 1;
    }
    let frac = std::str::from_utf8(&buf[..end]).unwrap();
    write!(f, ".{}", frac)
}

impl fmt::Debug for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.offset_minutes < 0 { '-' } else { '+' };
        let abs_off = self.offset_minutes.unsigned_abs();
        let off_h = abs_off / 60;
        let off_m = abs_off % 60;
        write!(
            f,
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )?;
        write_nanos(f, self.nanos)?;
        write!(f, "{}{:02}:{:02}", sign, off_h, off_m)
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )?;
        write_nanos(f, self.nanos)?;
        if self.offset_minutes == 0 {
            f.write_str("Z")
        } else {
            let sign = if self.offset_minutes < 0 { '-' } else { '+' };
            let abs_off = self.offset_minutes.unsigned_abs();
            let off_h = abs_off / 60;
            let off_m = abs_off % 60;
            write!(f, "{}{:02}:{:02}", sign, off_h, off_m)
        }
    }
}

#[cfg(feature = "serde")]
impl Serialize for Timestamp {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.collect_str(self)
    }
}

/// Whether `s` is safe to make a link of: it starts with `http://`, `https://`, `ftp://` or
/// `mailto:` (in any case) and holds no ASCII control character, which browsers would strip.
pub fn is_web_url(s: &str) -> bool {
    ["http://", "https://", "ftp://", "mailto:"]
        .iter()
        .any(|scheme| {
            s.len() >= scheme.len()
                && s.as_bytes()[..scheme.len()].eq_ignore_ascii_case(scheme.as_bytes())
        })
        && !s.bytes().any(|b| b.is_ascii_control())
}

/// The spec says URI in a great many places, but suggests that these be actual URLs. We tell the two apart by their start, and keep the text as written either way.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Ord, PartialOrd)]
#[cfg_attr(feature = "serde", derive(Serialize))]
#[cfg_attr(feature = "serde", serde(untagged))]
pub enum Uri {
    Url(String),
    Identifier(String),
}

impl Uri {
    fn parse(s: &str) -> Self {
        if is_web_url(s) {
            Uri::Url(s.to_owned())
        } else {
            Uri::Identifier(s.to_owned())
        }
    }
}

impl fmt::Display for Uri {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Uri::Url(u) => write!(f, "{}", u),
            Uri::Identifier(u) => write!(f, "{}", u),
        }
    }
}

impl<'a> From<&'a str> for Uri {
    fn from(s: &'a str) -> Self {
        Self::parse(s)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct LocalizedString {
    pub value: String,
    pub lang: Option<Lang>,
}

struct StringTag<H: LSVariant>(String, PhantomData<H>);

impl<H: LSVariant> From<StringTag<H>> for String {
    fn from(other: StringTag<H>) -> Self {
        other.0
    }
}

#[derive(Debug, PartialEq)]
struct LSHelper<H: LSVariant> {
    string: LocalizedString,
    _marker: PhantomData<H>,
}

trait LSVariant {
    const TAG: &'static str;
    const HINT: Option<&'static str>;
}

impl<H: LSVariant> From<LSHelper<H>> for LocalizedString {
    fn from(other: LSHelper<H>) -> Self {
        other.string
    }
}

macro_rules! mk_hint {
    ($t:ident, $tag:literal, $h:expr) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        struct $t;
        impl LSVariant for $t {
            const TAG: &'static str = $tag;
            const HINT: Option<&'static str> = $h;
        }
    };
}
mk_hint!(
    TitleHint,
    "title",
    Some("enter a full title for this style, like \"My Example Citation Style, 3rd Edition\"")
);
mk_hint!(
    TitleShortHint,
    "title-short",
    Some("enter a short title for this style, like \"MECS 3\"")
);
mk_hint!(
    SummaryHint,
    "summary",
    Some("give a short description of this style")
);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct Rights {
    pub value: String,
    pub lang: Option<Lang>,
    pub license: Option<Uri>,
}

impl FromNode for Rights {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        Ok(Rights {
            value: node.text().unwrap_or("").to_owned(),
            license: attribute_option(node, "license", info)?,
            lang: attribute_option(node, LANG_ATTR, info)?,
        })
    }
    fn select_child(node: &Node) -> bool {
        node.has_tag_name("rights")
    }
    const CHILD_DESC: &'static str = "rights";
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum CitationFormat {
    AuthorDate,
    Author,
    Numeric,
    Label,
    Note,
}

impl CitationFormat {
    pub const fn as_str(&self) -> &'static str {
        match self {
            CitationFormat::AuthorDate => "author-date",
            CitationFormat::Author => "author",
            CitationFormat::Numeric => "numeric",
            CitationFormat::Label => "label",
            CitationFormat::Note => "note",
        }
    }
}

impl AsRef<str> for CitationFormat {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl std::str::FromStr for CitationFormat {
    type Err = crate::attr::EnumParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "author-date" => Ok(CitationFormat::AuthorDate),
            "author" => Ok(CitationFormat::Author),
            "numeric" => Ok(CitationFormat::Numeric),
            "label" => Ok(CitationFormat::Label),
            "note" => Ok(CitationFormat::Note),
            _ => Err(crate::attr::EnumParseError::VariantNotFound),
        }
    }
}

impl crate::attr::EnumProperty for CitationFormat {}
impl EnumGetAttribute for CitationFormat {}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum Rel {
    #[cfg_attr(feature = "serde", serde(rename = "self"))]
    RelSelf,
    Documentation,
    /// Not allowed in dependent styles
    Template,
}

impl Rel {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Rel::RelSelf => "self",
            Rel::Documentation => "documentation",
            Rel::Template => "template",
        }
    }
}

impl AsRef<str> for Rel {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl std::str::FromStr for Rel {
    type Err = crate::attr::EnumParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "self" => Ok(Rel::RelSelf),
            "documentation" => Ok(Rel::Documentation),
            "template" => Ok(Rel::Template),
            _ => Err(crate::attr::EnumParseError::VariantNotFound),
        }
    }
}

impl crate::attr::EnumProperty for Rel {}
impl EnumGetAttribute for Rel {}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct Link {
    pub href: Uri,
    pub rel: Rel,
    pub lang: Option<Lang>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct ParentLink {
    pub href: Uri,
    pub lang: Option<Lang>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct Info {
    /// Mandatory
    pub id: Uri,
    /// Mandatory
    pub updated: Timestamp,
    /// Mandatory
    pub title: LocalizedString,

    pub title_short: Option<LocalizedString>,
    pub rights: Option<Rights>,
    pub summary: Option<LocalizedString>,
    pub parent: Option<ParentLink>,
    pub links: Vec<Link>,

    /// `<category citation-format="...">`
    pub citation_format: Option<CitationFormat>,
    /// 0 or more `<category field="...">` elements
    pub categories: Vec<Category>,

    pub issn: Option<String>,
    pub eissn: Option<String>,
    pub issnl: Option<String>,
}

use crate::attr::*;
use crate::error::UnknownAttributeValue;
use crate::from_node::{
    exactly_one_child, many_children, max_one_child, FromNode, FromNodeResult, ParseInfo,
};
use crate::locale::LANG_ATTR;
use crate::version::Features;
use roxmltree::Node;

impl GetAttribute for Uri {
    fn get_attr(s: &str, _: &Features) -> Result<Self, UnknownAttributeValue> {
        Ok(Self::parse(s))
    }
}

impl<H: LSVariant> FromNode for LSHelper<H> {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        let value = node
            .text()
            .filter(|x| !x.is_empty())
            .ok_or_else(|| InvalidCsl::no_content(node, "text", H::HINT))?;
        Ok(LSHelper {
            string: LocalizedString {
                value: value.to_owned(),
                lang: attribute_option(node, LANG_ATTR, info)?,
            },
            _marker: PhantomData,
        })
    }
    fn select_child(node: &Node) -> bool {
        node.has_tag_name(H::TAG)
    }
    const CHILD_DESC: &'static str = H::TAG;
}

impl<H: LSVariant> FromNode for StringTag<H> {
    fn from_node(node: &Node, _info: &ParseInfo) -> FromNodeResult<Self> {
        let value = node
            .text()
            .filter(|x| !x.is_empty())
            .ok_or_else(|| InvalidCsl::no_content(node, "text", H::HINT))?;
        Ok(StringTag(value.to_owned(), PhantomData))
    }
    fn select_child(node: &Node) -> bool {
        node.has_tag_name(H::TAG)
    }
    const CHILD_DESC: &'static str = H::TAG;
}

use crate::error::{CslError, InvalidCsl};

const DATETIME_HINT: &str = "e.g. \"2019-11-26T19:32:52Z\"";

struct UpdatedNode(Timestamp);
impl FromNode for UpdatedNode {
    fn from_node(node: &Node, _info: &ParseInfo) -> FromNodeResult<Self> {
        let txt = node
            .text()
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .ok_or_else(|| {
                InvalidCsl::no_content(
                    node,
                    "a DateTime representing when the style was last updated",
                    Some(DATETIME_HINT),
                )
            })?;
        let dt = Timestamp::parse(txt).map_err(|e| {
            InvalidCsl::new(
                node,
                format!(
                    "Could not parse DateTime, expected {} ({})",
                    DATETIME_HINT, e
                ),
            )
        })?;
        Ok(UpdatedNode(dt))
    }
    fn select_child(node: &Node) -> bool {
        node.has_tag_name("updated")
    }
    const CHILD_DESC: &'static str = "updated";
}

struct IdNode(Uri);
impl FromNode for IdNode {
    fn from_node(node: &Node, _info: &ParseInfo) -> FromNodeResult<Self> {
        let txt = node.text().filter(|x| !x.is_empty()).ok_or_else(|| {
            InvalidCsl::no_content(
                node,
                "a URI (preferably a URL) uniquely identifying the style",
                None,
            )
        })?;
        Ok(IdNode(Uri::parse(txt)))
    }
    fn select_child(node: &Node) -> bool {
        node.has_tag_name("id")
    }
    const CHILD_DESC: &'static str = "id";
}

impl<'a> From<&'a str> for LocalizedString {
    fn from(other: &'a str) -> Self {
        LocalizedString {
            value: other.into(),
            lang: None,
        }
    }
}

impl FromNode for CitationFormat {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        Ok(attribute_required(node, "citation-format", info)?)
    }
    fn select_child(node: &Node) -> bool {
        node.has_tag_name("category") && node.has_exact_attribute("citation-format")
    }
    const CHILD_DESC: &'static str = "category citation-format=\"...\"";
}

impl FromNode for Category {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        Ok(attribute_required(node, "field", info)?)
    }
    fn select_child(node: &Node) -> bool {
        node.has_tag_name("category") && node.has_exact_attribute("field")
    }
    const CHILD_DESC: &'static str = "category field=\"...\"";
}

impl FromNode for Link {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        Ok(Link {
            rel: attribute_required(node, "rel", info)?,
            href: attribute_required(node, "href", info)?,
            lang: attribute_option(node, LANG_ATTR, info)?,
        })
    }
    fn select_child(node: &Node) -> bool {
        node.has_tag_name("link") && node.exact_attribute("rel") != Some("independent-parent")
    }
    const CHILD_DESC: &'static str = "link";
}

impl FromNode for ParentLink {
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        Ok(ParentLink {
            href: attribute_required(node, "href", info)?,
            lang: attribute_option(node, LANG_ATTR, info)?,
        })
    }
    fn select_child(node: &Node) -> bool {
        node.has_tag_name("link") && node.exact_attribute("rel") == Some("independent-parent")
    }
    const CHILD_DESC: &'static str = "link rel=\"independent-parent\"";
}

impl FromNode for Info {
    fn select_child(node: &Node) -> bool {
        node.has_tag_name("info")
    }
    const CHILD_DESC: &'static str = "info";
    fn from_node(node: &Node, info: &ParseInfo) -> FromNodeResult<Self> {
        let mut errors: Vec<InvalidCsl> = Vec::new();
        let id = exactly_one_child::<IdNode>(node, info, &mut errors);
        let updated = exactly_one_child::<UpdatedNode>(node, info, &mut errors);
        let title = exactly_one_child::<LSHelper<TitleHint>>(node, info, &mut errors);
        let title_short = max_one_child::<LSHelper<TitleShortHint>>(node, info, &mut errors);
        let summary = max_one_child::<LSHelper<SummaryHint>>(node, info, &mut errors);
        let rights = max_one_child(node, info, &mut errors);
        let citation_format = max_one_child::<CitationFormat>(node, info, &mut errors);
        let categories: Vec<Category> = node
            .children()
            .filter(Category::select_child)
            .filter_map(|child| match Category::from_node(&child, info) {
                Ok(c) => Some(c),
                Err(e) => {
                    log::warn!("ignoring unknown <category field>: {}", e);
                    None
                }
            })
            .collect();
        let parent_link = max_one_child::<ParentLink>(node, info, &mut errors);
        let links = many_children::<Link>(node, info, &mut errors);
        if parent_link.as_ref().map_or(false, |x| x.is_some()) {
            if let Ok(links) = links.as_ref() {
                for link in links {
                    if link.rel == Rel::Template {
                        errors.push(InvalidCsl::new(
                            node,
                            "link rel=\"template\" not permitted in a dependent style",
                        ))
                    }
                }
            }
        }
        mk_hint!(IssnHint, "issn", None);
        mk_hint!(EIssnHint, "eissn", None);
        mk_hint!(IssnLHint, "issnl", None);
        let issn = many_children::<StringTag<IssnHint>>(node, info, &mut errors)
            .map(|v| v.into_iter().next());
        let eissn = many_children::<StringTag<EIssnHint>>(node, info, &mut errors)
            .map(|v| v.into_iter().next());
        let issnl = many_children::<StringTag<IssnLHint>>(node, info, &mut errors)
            .map(|v| v.into_iter().next());
        if !errors.is_empty() {
            return Err(CslError(errors));
        }
        Ok(Info {
            id: id?.0,
            updated: updated?.0,
            title: title?.into(),
            title_short: title_short?.map(Into::into),
            summary: summary?.map(Into::into),
            rights: rights?,
            citation_format: citation_format?,
            categories,
            parent: parent_link?,
            links: links?,
            issn: issn?.map(|x| x.0),
            eissn: eissn?.map(|x| x.0),
            issnl: issnl?.map(|x| x.0),
        })
    }
}

impl Default for Info {
    fn default() -> Self {
        Info {
            id: Uri::parse("default"),
            updated: Timestamp::default(),
            title: "".into(),
            title_short: None,
            summary: None,
            rights: None,
            parent: None,
            links: Vec::new(),
            citation_format: None,
            categories: Vec::new(),
            issn: None,
            eissn: None,
            issnl: None,
        }
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn test_link() {
        assert_snapshot_parse!(Link, r#"<link rel="self" href="https://example.com" />"#);
        assert_snapshot_parse!(
            Link,
            r#"<link rel="documentation" href="literally any string here" />"#
        );
        assert_snapshot_err!(Link, r#"<link href="should have rel" />"#);
    }

    #[test]
    fn localized_string() {
        assert_snapshot_err!(LSHelper<TitleHint>, r#"<str></str>"#);
        assert_snapshot_err!(LSHelper<TitleHint>, r#"<str />"#);
        assert_snapshot_parse!(LSHelper<TitleHint>, r#"<str>content</str>"#);
        assert_snapshot_parse!(
            LSHelper<TitleHint>,
            r#"<str xml:lang="en-AU">content</str>"#
        );
    }

    #[test]
    fn test_info() {
        assert_snapshot_parse!(
            Info,
            r#"
            <info>
                <id>https://example.com/mystyle</id>
                <updated>2020-01-01T00:00:00Z</updated>
                <title>My CSL Style</title>
            </info>
        "#
        );
        assert_snapshot_parse!(
            Info,
            r#"
            <info>
                <id>https://example.com/kitchen-sink</id>
                <updated>2020-01-01T00:00:00Z</updated>
                <title xml:lang="en-AU">My Style</title>
                <title-short xml:lang="en-AU">MS</title-short>
                <summary xml:lang="en-AU">Sum</summary>
                <rights license="license-uri" xml:lang="en-AU">Rights to use</rights>
                <link rel="self" href="https://example.com/self" xml:lang="en-AU" />
                <link rel="documentation" href="https://example.com/documentation" xml:lang="en-AU" />
                <link rel="template" href="https://example.com/template" xml:lang="en-AU" />
                <!-- link rel = independent-parent -->
                <category citation-format="author-date"/>
                <category field="medicine"/>
                <issn>issn</issn>
                <eissn>eissn</eissn>
                <issnl>issnl</issnl>
            </info>
        "#
        );
    }

    #[cfg(feature = "serde")]
    #[test]
    fn info_serialize() {
        use crate::from_node::parse_as;

        insta::assert_json_snapshot!(parse_as::<Info>(indoc::indoc! {r#"
            <info>
                <id>https://example.com/mystyle</id>
                <updated>2020-01-01T00:00:00Z</updated>
                <title>My CSL Style</title>
            </info>
        "#})
        .unwrap());

        insta::assert_json_snapshot!(parse_as::<Info>(indoc::indoc!{r#"
            <info>
                <id>https://example.com/kitchen-sink</id>
                <updated>2020-01-01T00:00:00Z</updated>
                <title xml:lang="en-AU">My Style</title>
                <title-short xml:lang="en-AU">MS</title-short>
                <summary xml:lang="en-AU">Sum</summary>
                <rights license="license-uri" xml:lang="en-AU">Rights to use</rights>
                <link rel="self" href="https://example.com/self" xml:lang="en-AU" />
                <link rel="documentation" href="https://example.com/documentation" xml:lang="en-AU" />
                <link rel="template" href="https://example.com/template" xml:lang="en-AU" />
                <category citation-format="author-date"/>
                <category field="medicine"/>
                <issn>issn</issn>
                <eissn>eissn</eissn>
                <issnl>issnl</issnl>
            </info>
        "#}).unwrap());

        insta::assert_json_snapshot!(parse_as::<Info>(indoc::indoc! {r#"
            <info>
                <id>dependent-style</id>
                <updated>2020-01-01T00:00:00Z</updated>
                <title>A Dependent Style</title>
                <link rel="independent-parent" href="http://zotero.org/styles/parent-id" />
            </info>
        "#})
        .unwrap());
    }

    #[test]
    fn independent_parent() {
        assert_snapshot_parse!(
            Info,
            r#"
            <info>
                <id>https://example.com/mystyle</id>
                <updated>2020-01-01T00:00:00Z</updated>
                <title>My Style</title>
                <link rel="independent-parent" href="parent-uri" />
            </info>
        "#
        );
    }

    #[test]
    fn dependent_template_fail() {
        assert_snapshot_err!(
            Info,
            r#"
            <info>
                <id>https://example.com/mystyle</id>
                <updated>2020-01-01T00:00:00Z</updated>
                <title>My Style</title>
                <link rel="independent-parent" href="parent-uri" />
                <link rel="template" href="not-permitted" />
            </info>
        "#
        );
    }

    #[test]
    fn info_empty_is_error() {
        assert_snapshot_err!(Info, r#"<info></info>"#);
    }

    #[test]
    fn timestamp_parsing_and_formatting() {
        let z = Timestamp::parse("2020-01-01T00:00:00Z").unwrap();
        assert_eq!(format!("{:?}", z), "2020-01-01T00:00:00+00:00");
        assert_eq!(format!("{}", z), "2020-01-01T00:00:00Z");

        let lower = Timestamp::parse("2020-02-29t12:34:56.5z").unwrap();
        assert_eq!(lower.nanos, 500_000_000);
        assert_eq!(format!("{:?}", lower), "2020-02-29T12:34:56.5+00:00");
        assert_eq!(format!("{}", lower), "2020-02-29T12:34:56.5Z");

        let off_colon = Timestamp::parse("2020-03-15 08:09:10+05:30").unwrap();
        assert_eq!(off_colon.offset_minutes, 330);
        assert_eq!(format!("{:?}", off_colon), "2020-03-15T08:09:10+05:30");
        assert_eq!(format!("{}", off_colon), "2020-03-15T08:09:10+05:30");

        let off_compact = Timestamp::parse("2020-03-15T08:09:10-0530").unwrap();
        assert_eq!(off_compact.offset_minutes, -330);
        assert_eq!(format!("{:?}", off_compact), "2020-03-15T08:09:10-05:30");
        assert_eq!(format!("{}", off_compact), "2020-03-15T08:09:10-05:30");

        let naive_dt = Timestamp::parse("2024-01-01T00:00:00").unwrap();
        assert_eq!(format!("{}", naive_dt), "2024-01-01T00:00:00Z");

        let naive_d = Timestamp::parse("2000-02-29").unwrap();
        assert_eq!(format!("{:?}", naive_d), "2000-02-29T00:00:00+00:00");

        let leap_sec = Timestamp::parse("2016-12-31T23:59:60Z").unwrap();
        assert_eq!(leap_sec.second, 60);

        for invalid in [
            "",
            "2019-02-29",
            "1900-02-29",
            "2020-00-01",
            "2020-13-01",
            "2020-01-00",
            "2020-04-31",
            "2020-01-01T24:00:00Z",
            "2020-01-01T00:60:00Z",
            "2020-01-01T00:00:61Z",
            "2020-01-01T00:00:00.Z",
            "2020-01-01T00:00:00+24:00",
            "2020-01-01T00:00:00+00:60",
            "2020-01-01garbage",
        ] {
            assert!(
                Timestamp::parse(invalid).is_err(),
                "expected {:?} to fail",
                invalid
            );
        }
    }
}
