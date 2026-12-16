// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2018 Corporation for Digital Scholarship

use crate::attr::{EnumGetAttribute, EnumParseError, EnumProperty};
use crate::Atom;
use std::cmp::Ordering;
use std::str::FromStr;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Vec<String>,
    pub build: Vec<String>,
}

impl Version {
    pub const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Version {
            major,
            minor,
            patch,
            pre: Vec::new(),
            build: Vec::new(),
        }
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }

    pub fn parse(s: &str) -> Result<Self, ReqParseError> {
        let s = s.trim();
        if s.is_empty() {
            return Err(ReqParseError::InvalidVersionRequirement);
        }
        let (before_build, build) = if let Some((head, b)) = s.split_once('+') {
            (head, parse_identifiers(b)?)
        } else {
            (s, Vec::new())
        };
        let (core, pre) = if let Some((head, p)) = before_build.split_once('-') {
            (head, parse_identifiers(p)?)
        } else {
            (before_build, Vec::new())
        };
        let mut parts = core.split('.');
        let major = parts
            .next()
            .ok_or(ReqParseError::InvalidVersionRequirement)
            .and_then(parse_numeric_component)?;
        let minor = parts
            .next()
            .ok_or(ReqParseError::InvalidVersionRequirement)
            .and_then(parse_numeric_component)?;
        let patch = parts
            .next()
            .ok_or(ReqParseError::InvalidVersionRequirement)
            .and_then(parse_numeric_component)?;
        if parts.next().is_some() {
            return Err(ReqParseError::InvalidVersionRequirement);
        }
        Ok(Version {
            major,
            minor,
            patch,
            pre,
            build,
        })
    }
}

impl FromStr for Version {
    type Err = ReqParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Version::parse(s)
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| cmp_pre(&self.pre, &other.pre))
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.pre.is_empty() {
            write!(f, "-{}", self.pre.join("."))?;
        }
        if !self.build.is_empty() {
            write!(f, "+{}", self.build.join("."))?;
        }
        Ok(())
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for Version {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.collect_str(self)
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Op {
    Ex,
    Gt,
    GtEq,
    Lt,
    LtEq,
}

impl std::fmt::Display for Op {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Op::Ex => f.write_str("="),
            Op::Gt => f.write_str(">"),
            Op::GtEq => f.write_str(">="),
            Op::Lt => f.write_str("<"),
            Op::LtEq => f.write_str("<="),
        }
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Compat {
    Cargo,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Predicate {
    pub op: Op,
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Vec<String>,
}

impl Predicate {
    fn exact(version: &Version) -> Predicate {
        Predicate {
            op: Op::Ex,
            major: version.major,
            minor: version.minor,
            patch: version.patch,
            pre: version.pre.clone(),
        }
    }

    pub fn matches(&self, ver: &Version) -> bool {
        match self.op {
            Op::Ex => self.matches_exact(ver),
            Op::Gt => self.matches_greater(ver),
            Op::GtEq => self.matches_exact(ver) || self.matches_greater(ver),
            Op::Lt => !self.matches_exact(ver) && !self.matches_greater(ver),
            Op::LtEq => !self.matches_greater(ver),
        }
    }

    fn matches_exact(&self, ver: &Version) -> bool {
        self.major == ver.major
            && self.minor == ver.minor
            && self.patch == ver.patch
            && self.pre == ver.pre
    }

    fn pre_tag_is_compatible(&self, ver: &Version) -> bool {
        !ver.is_prerelease()
            || (self.major == ver.major
                && self.minor == ver.minor
                && self.patch == ver.patch
                && !self.pre.is_empty())
    }

    fn matches_greater(&self, ver: &Version) -> bool {
        if self.major != ver.major {
            return ver.major > self.major;
        }
        if self.minor != ver.minor {
            return ver.minor > self.minor;
        }
        if self.patch != ver.patch {
            return ver.patch > self.patch;
        }
        if !self.pre.is_empty() {
            return ver.pre.is_empty() || cmp_pre(&ver.pre, &self.pre) == Ordering::Greater;
        }
        false
    }
}

impl std::fmt::Display for Predicate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}{}.{}.{}", self.op, self.major, self.minor, self.patch)?;
        if !self.pre.is_empty() {
            write!(f, "-{}", self.pre.join("."))?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Range {
    pub predicates: Vec<Predicate>,
    pub compat: Compat,
}

impl Range {
    fn matches(&self, ver: &Version) -> bool {
        if self.predicates.is_empty() {
            return !ver.is_prerelease();
        }
        self.predicates.iter().all(|p| p.matches(ver))
            && self.predicates.iter().any(|p| p.pre_tag_is_compatible(ver))
    }
}

impl std::fmt::Display for Range {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.predicates.is_empty() {
            return f.write_str("*");
        }
        for (i, pred) in self.predicates.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{}", pred)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VersionReq {
    pub ranges: Vec<Range>,
    pub compat: Compat,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReqParseError {
    InvalidVersionRequirement,
}

impl std::fmt::Display for ReqParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReqParseError::InvalidVersionRequirement => {
                f.write_str("the given version requirement is invalid")
            }
        }
    }
}

impl std::error::Error for ReqParseError {}

#[derive(Copy, Clone)]
enum ParsedOp {
    Ex,
    Gt,
    GtEq,
    Lt,
    LtEq,
    Caret,
    Tilde,
}

enum PartialVersion {
    WildcardOnly,
    Major(u64),
    MajorMinor(u64, u64),
    MajorMinorPatch(u64, u64, u64, Vec<String>),
}

fn is_wildcard(s: &str) -> bool {
    matches!(s, "*" | "x" | "X")
}

fn parse_numeric_component(s: &str) -> Result<u64, ReqParseError> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ReqParseError::InvalidVersionRequirement);
    }
    if s.len() > 1 && s.starts_with('0') {
        return Err(ReqParseError::InvalidVersionRequirement);
    }
    s.parse::<u64>()
        .map_err(|_| ReqParseError::InvalidVersionRequirement)
}

fn parse_identifiers(s: &str) -> Result<Vec<String>, ReqParseError> {
    if s.is_empty() {
        return Err(ReqParseError::InvalidVersionRequirement);
    }
    let mut out = Vec::new();
    for seg in s.split('.') {
        if seg.is_empty()
            || !seg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(ReqParseError::InvalidVersionRequirement);
        }
        out.push(seg.to_owned());
    }
    Ok(out)
}

fn cmp_pre(a: &[String], b: &[String]) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        (false, false) => {}
    }
    for (x, y) in a.iter().zip(b.iter()) {
        let x_num = x.bytes().all(|c| c.is_ascii_digit()).then(|| x.parse::<u64>().ok()).flatten();
        let y_num = y.bytes().all(|c| c.is_ascii_digit()).then(|| y.parse::<u64>().ok()).flatten();
        let ord = match (x_num, y_num) {
            (Some(xn), Some(yn)) => xn.cmp(&yn),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => x.cmp(y),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

fn parse_partial(s: &str) -> Result<PartialVersion, ReqParseError> {
    if s.is_empty() {
        return Err(ReqParseError::InvalidVersionRequirement);
    }
    if is_wildcard(s) {
        return Ok(PartialVersion::WildcardOnly);
    }
    let (before_build, _) = if let Some((head, b)) = s.split_once('+') {
        let _ = parse_identifiers(b)?;
        (head, ())
    } else {
        (s, ())
    };
    let (core, pre) = if let Some((head, p)) = before_build.split_once('-') {
        (head, Some(parse_identifiers(p)?))
    } else {
        (before_build, None)
    };
    let segs: Vec<&str> = core.split('.').collect();
    match segs.as_slice() {
        [maj] => {
            if pre.is_some() {
                return Err(ReqParseError::InvalidVersionRequirement);
            }
            if is_wildcard(maj) {
                Ok(PartialVersion::WildcardOnly)
            } else {
                Ok(PartialVersion::Major(parse_numeric_component(maj)?))
            }
        }
        [maj, min] => {
            if pre.is_some() {
                return Err(ReqParseError::InvalidVersionRequirement);
            }
            let major = parse_numeric_component(maj)?;
            if is_wildcard(min) {
                Ok(PartialVersion::Major(major))
            } else {
                Ok(PartialVersion::MajorMinor(
                    major,
                    parse_numeric_component(min)?,
                ))
            }
        }
        [maj, min, pat] => {
            let major = parse_numeric_component(maj)?;
            if is_wildcard(min) {
                if pre.is_some() || !is_wildcard(pat) {
                    return Err(ReqParseError::InvalidVersionRequirement);
                }
                return Ok(PartialVersion::Major(major));
            }
            let minor = parse_numeric_component(min)?;
            if is_wildcard(pat) {
                if pre.is_some() {
                    return Err(ReqParseError::InvalidVersionRequirement);
                }
                Ok(PartialVersion::MajorMinor(major, minor))
            } else {
                let patch = parse_numeric_component(pat)?;
                Ok(PartialVersion::MajorMinorPatch(
                    major,
                    minor,
                    patch,
                    pre.unwrap_or_default(),
                ))
            }
        }
        _ => Err(ReqParseError::InvalidVersionRequirement),
    }
}

fn pred(op: Op, major: u64, minor: u64, patch: u64, pre: Vec<String>) -> Predicate {
    Predicate {
        op,
        major,
        minor,
        patch,
        pre,
    }
}

fn checked_inc(v: u64) -> Result<u64, ReqParseError> {
    v.checked_add(1)
        .ok_or(ReqParseError::InvalidVersionRequirement)
}

impl VersionReq {
    pub fn any() -> VersionReq {
        VersionReq {
            ranges: Vec::new(),
            compat: Compat::Cargo,
        }
    }

    pub fn exact(version: &Version) -> VersionReq {
        VersionReq {
            ranges: vec![Range {
                predicates: vec![Predicate::exact(version)],
                compat: Compat::Cargo,
            }],
            compat: Compat::Cargo,
        }
    }

    pub fn parse(s: &str) -> Result<VersionReq, ReqParseError> {
        let s = s.trim();
        if s.is_empty() {
            return Err(ReqParseError::InvalidVersionRequirement);
        }
        let mut predicates = Vec::new();
        for raw_part in s.split(',') {
            let part = raw_part.trim();
            if part.is_empty() {
                return Err(ReqParseError::InvalidVersionRequirement);
            }
            let (op, rest) = if let Some(r) = part.strip_prefix(">=") {
                (Some(ParsedOp::GtEq), r)
            } else if let Some(r) = part.strip_prefix("<=") {
                (Some(ParsedOp::LtEq), r)
            } else if let Some(r) = part.strip_prefix("~>") {
                (Some(ParsedOp::Tilde), r)
            } else if let Some(r) = part.strip_prefix('=') {
                (Some(ParsedOp::Ex), r)
            } else if let Some(r) = part.strip_prefix('>') {
                (Some(ParsedOp::Gt), r)
            } else if let Some(r) = part.strip_prefix('<') {
                (Some(ParsedOp::Lt), r)
            } else if let Some(r) = part.strip_prefix('^') {
                (Some(ParsedOp::Caret), r)
            } else if let Some(r) = part.strip_prefix('~') {
                (Some(ParsedOp::Tilde), r)
            } else {
                (None, part)
            };
            let ver_str = rest.trim_start();
            let partial = parse_partial(ver_str)?;
            match (op, partial) {
                (None, PartialVersion::WildcardOnly) => {}
                (Some(_), PartialVersion::WildcardOnly) => {
                    return Err(ReqParseError::InvalidVersionRequirement);
                }
                (None, PartialVersion::Major(m)) => {
                    predicates.push(pred(Op::GtEq, m, 0, 0, Vec::new()));
                    predicates.push(pred(Op::Lt, checked_inc(m)?, 0, 0, Vec::new()));
                }
                (None, PartialVersion::MajorMinor(m, n)) => {
                    predicates.push(pred(Op::GtEq, m, n, 0, Vec::new()));
                    predicates.push(pred(Op::Lt, m, checked_inc(n)?, 0, Vec::new()));
                }
                (None, PartialVersion::MajorMinorPatch(m, n, p, pre))
                | (Some(ParsedOp::Caret), PartialVersion::MajorMinorPatch(m, n, p, pre)) => {
                    predicates.push(pred(Op::GtEq, m, n, p, pre));
                    if m > 0 {
                        predicates.push(pred(Op::Lt, checked_inc(m)?, 0, 0, Vec::new()));
                    } else if n > 0 {
                        predicates.push(pred(Op::Lt, 0, checked_inc(n)?, 0, Vec::new()));
                    } else {
                        predicates.push(pred(Op::Lt, 0, 0, checked_inc(p)?, Vec::new()));
                    }
                }
                (Some(ParsedOp::Caret), PartialVersion::Major(m)) => {
                    predicates.push(pred(Op::GtEq, m, 0, 0, Vec::new()));
                    predicates.push(pred(Op::Lt, checked_inc(m)?, 0, 0, Vec::new()));
                }
                (Some(ParsedOp::Caret), PartialVersion::MajorMinor(m, n)) => {
                    predicates.push(pred(Op::GtEq, m, n, 0, Vec::new()));
                    if m > 0 {
                        predicates.push(pred(Op::Lt, checked_inc(m)?, 0, 0, Vec::new()));
                    } else {
                        predicates.push(pred(Op::Lt, 0, checked_inc(n)?, 0, Vec::new()));
                    }
                }
                (Some(ParsedOp::Tilde), PartialVersion::Major(m)) => {
                    predicates.push(pred(Op::GtEq, m, 0, 0, Vec::new()));
                    predicates.push(pred(Op::Lt, checked_inc(m)?, 0, 0, Vec::new()));
                }
                (Some(ParsedOp::Tilde), PartialVersion::MajorMinor(m, n)) => {
                    predicates.push(pred(Op::GtEq, m, n, 0, Vec::new()));
                    predicates.push(pred(Op::Lt, m, checked_inc(n)?, 0, Vec::new()));
                }
                (Some(ParsedOp::Tilde), PartialVersion::MajorMinorPatch(m, n, p, pre)) => {
                    predicates.push(pred(Op::GtEq, m, n, p, pre));
                    predicates.push(pred(Op::Lt, m, checked_inc(n)?, 0, Vec::new()));
                }
                (
                    Some(
                        cmp_op @ (ParsedOp::Ex
                        | ParsedOp::Gt
                        | ParsedOp::GtEq
                        | ParsedOp::Lt
                        | ParsedOp::LtEq),
                    ),
                    partial,
                ) => {
                    let op = match cmp_op {
                        ParsedOp::Ex => Op::Ex,
                        ParsedOp::Gt => Op::Gt,
                        ParsedOp::GtEq => Op::GtEq,
                        ParsedOp::Lt => Op::Lt,
                        ParsedOp::LtEq => Op::LtEq,
                        ParsedOp::Caret | ParsedOp::Tilde => unreachable!(),
                    };
                    let (m, n, p, pre) = match partial {
                        PartialVersion::Major(m) => (m, 0, 0, Vec::new()),
                        PartialVersion::MajorMinor(m, n) => (m, n, 0, Vec::new()),
                        PartialVersion::MajorMinorPatch(m, n, p, pre) => (m, n, p, pre),
                        PartialVersion::WildcardOnly => unreachable!(),
                    };
                    predicates.push(pred(op, m, n, p, pre));
                }
            }
        }
        Ok(VersionReq {
            ranges: vec![Range {
                predicates,
                compat: Compat::Cargo,
            }],
            compat: Compat::Cargo,
        })
    }

    pub fn matches(&self, version: &Version) -> bool {
        if self.ranges.is_empty() {
            return true;
        }
        self.ranges.iter().any(|r| r.matches(version))
    }

    pub fn is_exact(&self) -> bool {
        if let [range] = self.ranges.as_slice() {
            if let [p] = range.predicates.as_slice() {
                return p.op == Op::Ex;
            }
        }
        false
    }
}

impl FromStr for VersionReq {
    type Err = ReqParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        VersionReq::parse(s)
    }
}

impl std::fmt::Display for VersionReq {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.ranges.is_empty() {
            return f.write_str("*");
        }
        for (i, range) in self.ranges.iter().enumerate() {
            if i > 0 {
                f.write_str(" || ")?;
            }
            write!(f, "{}", range)?;
        }
        Ok(())
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for VersionReq {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.collect_str(self)
    }
}

pub const COMPILED_VERSION: Version = Version {
    major: 1,
    minor: 0,
    patch: 2,
    pre: Vec::new(),
    build: Vec::new(),
};
pub const COMPILED_VERSION_M: Version = Version {
    major: 1,
    minor: 1,
    patch: 0,
    pre: Vec::new(),
    build: Vec::new(),
};

#[derive(Debug, PartialEq, Eq, Clone)]
pub struct CslVersionReq(pub VersionReq);

#[cfg(feature = "serde")]
impl serde::Serialize for CslVersionReq {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.0.to_string())
    }
}

#[allow(dead_code)]
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct CslCslMVersionReq(pub CslVariant, pub VersionReq);

impl CslVersionReq {
    pub(crate) fn current_csl() -> Self {
        CslVersionReq(VersionReq::exact(&COMPILED_VERSION))
    }
}

#[derive(Debug, PartialEq, Eq, Copy, Clone)]
pub enum CslVariant {
    Csl,
    CslM,
}

impl CslVariant {
    pub const fn as_str(&self) -> &'static str {
        match self {
            CslVariant::Csl => "CSL",
            CslVariant::CslM => "CSL-M",
        }
    }
}

impl AsRef<str> for CslVariant {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl FromStr for CslVariant {
    type Err = EnumParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "csl" | "CSL" => Ok(CslVariant::Csl),
            "csl-m" | "CSL-M" => Ok(CslVariant::CslM),
            _ => Err(EnumParseError::VariantNotFound),
        }
    }
}

impl EnumProperty for CslVariant {}
impl EnumGetAttribute for CslVariant {}

impl Default for CslVariant {
    fn default() -> Self {
        CslVariant::Csl
    }
}

impl CslVariant {
    pub fn filter_arg<T: EnumProperty>(self, val: T) -> Option<T> {
        let version = match self {
            CslVariant::Csl => "csl",
            CslVariant::CslM => "cslM",
        };
        if let Some("0") = val.get_str(version) {
            return None;
        }
        Some(val)
    }
}

// These macros `set` and `declare_features` are from Rustc's `src/syntax/feature_gate.rs`.
// Copyright 2013-2019 The Rust Project Developers.
// Licensed under the Apache License, Version 2.0 <LICENSE-APACHE or
// https://www.apache.org/licenses/LICENSE-2.0> or the MIT license
// <LICENSE-MIT or https://opensource.org/licenses/MIT>.

macro_rules! set {
    ($field: ident) => {{
        fn f(features: &mut Features) {
            features.$field = true;
        }
        f as fn(&mut Features)
    }};
}

macro_rules! declare_features {
    ($(
        $(#[$feat_meta:meta])*
        (active, $feature: ident, $ver: expr, $issue: expr, $edition: expr),
    )+) => {
        /// Represents active features that are currently being implemented or
        /// currently being considered for addition/removal.
        const ACTIVE_FEATURES:
            &[(&str, &str, Option<u32>, Option<()>, fn(&mut Features))] =
            &[$((stringify!($feature), $ver, $issue, $edition, set!($feature))),+];

        #[cfg(feature = "serde")]
        fn is_false(b: &bool) -> bool {
            !*b
        }

        /// A set of features declared / enabled by a style.
        #[derive(Clone, Eq, PartialEq, Default)]
        #[cfg_attr(feature = "serde", derive(serde::Serialize))]
        #[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
        pub struct Features {
            /// `(name, Option<since_version>)`: already accepted features that have nevertheless been declared by a style
            #[cfg_attr(feature = "serde", serde(skip_serializing))]
            pub declared_lang_features: Vec<(Atom, Option<Atom>)>,
            $(
                $(#[$feat_meta])*
                #[cfg_attr(feature = "serde", serde(skip_serializing_if = "is_false"))]
                pub $feature: bool,
            )+
        }

        impl Features {
            pub fn new() -> Features {
                Features {
                    declared_lang_features: Vec::new(),
                    $($feature: false),+
                }
            }

            pub fn walk_feature_fields<F>(&self, mut f: F)
                where F: FnMut(&str, bool)
            {
                $(f(stringify!($feature), self.$feature);)+
            }

            pub(crate) fn filter_arg<T: EnumProperty>(&self, val: T) -> Option<T> {
                if let Some(csv) = val.get_str("feature") {
                    for feat in csv.split(',') {
                        if !self.str_enabled(feat) {
                            return None;
                        }
                    }
                }
                Some(val)
            }

            pub(crate) fn str_enabled(&self, fstr: &str) -> bool {
                match fstr {
                    $(stringify!($feature) => self.$feature,)+
                    _ => false,
                }
            }

        }

        use std::fmt;
        impl fmt::Debug for Features {
            fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
                write!(f, "Features ")?;
                let mut set = f.debug_set();
                $(
                    if self.$feature {
                        set.entry(&stringify!($feature));
                    }
                )+
                set.finish()
            }
        }

    };

    ($((removed, $feature: ident, $ver: expr, $issue: expr, None, $reason: expr),)+) => {
        /// Represents unstable features which have since been removed (it was once Active)
        const REMOVED_FEATURES: &[(&str, &str, Option<u32>, Option<&str>)] = &[
            $((stringify!($feature), $ver, $issue, $reason)),+
        ];
    };

    ($((stable_removed, $feature: ident, $ver: expr, $issue: expr, None),)+) => {
        /// Represents stable features which have since been removed (it was once Accepted)
        const STABLE_REMOVED_FEATURES: &[(&str, &str, Option<u32>, Option<&str>)] = &[
            $((stringify!($feature), $ver, $issue, None)),+
        ];
    };

    ($((accepted, $feature: ident, $ver: expr, $issue: expr, None),)+) => {
        /// Those language feature has since been Accepted (it was once Active)
        const ACCEPTED_FEATURES: &[(&str, &str, Option<u32>, Option<&str>)] = &[
            $((stringify!($feature), $ver, $issue, None)),+
        ];
    };

    ($((placeholder, $feature: ident, $ver: expr, $issue: expr, None),)+) => {
        // nothing
    };
}
// placeholders
declare_features!(
    // Processor features
    (placeholder, parallel_citations, "1.0.1", None, None),
    // includes legal_case form=short abbreviations, for now
    (placeholder, abbreviations, "1.0.1", None, None),
    (placeholder, condition_page, "1.0.1", None, None),
    (placeholder, condition_context, "1.0.1", None, None),
    (placeholder, condition_genre, "1.0.1", None, None),
    // should include Authority being an institutional author?
    (placeholder, institutions, "1.0.1", None, None),
    // layout locale matching, default-locale-sort, name-as-sort-order languages, name-never-sort
    (placeholder, multilingual, "1.0.1", None, None),
    (placeholder, hereinafter, "1.0.1", None, None),
    (placeholder, date_form_imperial, "1.0.1", None, None),
    // (currently includes the dodgy macro label-form="..." business)
    (placeholder, multiple_locators, "1.0.1", None, None),
    (placeholder, locator_extras, "1.0.1", None, None),
    (placeholder, leading_noise_words, "1.0.1", None, None),
    (placeholder, name_as_reverse_order, "1.0.1", None, None),
    (placeholder, skip_words, "1.0.1", None, None),
    (placeholder, subgroup_delimiter, "1.0.1", None, None),
    (placeholder, suppress_min_max, "1.0.1", None, None),
    (placeholder, text_case_normal, "1.0.1", None, None),
    (placeholder, year_range_format, "1.0.1", None, None),
    (placeholder, jurisdictions, "1.0.1", None, None),
    // E.g. page and page-first become numeric variables
    (placeholder, more_numerics, "1.0.1", None, None),
    (placeholder, var_license, "1.0.1", None, None),
    (placeholder, var_document_name, "1.0.1", None, None),
    (placeholder, var_part_number, "1.0.1", None, None),
    // bare if/else statements without surrounding `<choose>`
    (placeholder, bare_choose, "1.0.1", None, None),
);

// status, name, first added version, tracking issue, edition
// add an issue number as in the first None when you get tracking issues sorted
declare_features!(
    /// `<intext>` element and split cite modes
    ///
    /// - <https://github.com/zotero/zotero/issues/1580>
    /// - <https://citeproc-js.readthedocs.io/en/latest/running.html#special-citation-forms>
    (active, custom_intext, "1.1", None, None),
    /// includes cs:conditions, match="nand"
    (active, conditions, "1.0.1", None, None),
    /// includes condition matchers `has-day="issued [date vars...]"`/`has-year-only="issued"`/`has-month-or-season="issued"`
    (active, condition_date_parts, "1.0.1", None, None),
    /// `issued: "1981-09"`; `issued: "198X"` etc. Also via `"issued": { "edtf": "..." }`.
    (active, edtf_dates, "1.1", None, None),
    /// includes types: gazette, hearing, regulation
    (active, cslm_legal_types, "1.0.1", None, None),
    /// `locator-date` date variable
    (active, var_locator_date, "1.0.1", None, None),
    /// `<names variable="dummy">`
    (active, var_dummy_name, "1.0.1", None, None),
    /// variables: `publication-date`, `publication-number`, `available-date`>
    (active, var_publications, "1.0.1", None, None),
    /// variable: `supplement`
    (active, var_supplement, "1.0.1", None, None),
    /// Enables using editortranslator as a CSL-JSON and CSL variable directly, avoiding
    /// the need for "editor translator"
    ///
    /// <https://discourse.citationstyles.org/t/more-flexible-editortranslator-behavior/1498/7>
    (active, var_editortranslator, "1.0.1", None, None),
    /// article, subparagraph, rule, subsection, schedule, title as locator types
    (active, legal_locators, "1.0.1", None, None),
    /// `<text term="unpublished">`
    (active, term_unpublished, "1.0.1", None, None),
);

// status, name, first added version, tracking issue, edition, None
declare_features!(
    (accepted, supplement, "1.0.2", None, None),
    (accepted, var_volume_title, "1.0.2", None, None),
    (accepted, standard_type, "1.0.2", None, None),
    (accepted, software_type, "1.0.2", None, None),
    (accepted, periodical_type, "1.0.2", None, None),
);

// status, name, first added version, tracking issue, None, reason(str)
declare_features!((
    removed,
    legal_case_form_short,
    "1.0.1",
    None,
    None,
    Some("could be done without a breaking change")
),);

// // status, name, first added version, tracking issue, reason
// declare_features! (
//     (stable_removed, no_stack_check, "1.0.0", None, None),
// );

pub fn read_features<'a>(
    input_features: impl Iterator<Item = &'a str>,
) -> Result<Features, &'a str> {
    let mut features = Features::new();
    read_features_into(input_features, &mut features)?;
    Ok(features)
}

impl Features {
    pub fn try_set_feature<'a>(&mut self, feat_str: &'a str) -> Result<(), &'a str> {
        let replaced;
        let name = if feat_str.contains('-') {
            replaced = feat_str.replace('-', "_");
            replaced.as_str()
        } else {
            feat_str
        };
        if let Some((.., set)) = ACTIVE_FEATURES.iter().find(|f| name == f.0) {
            set(self);
            return Ok(());
        }

        let removed = REMOVED_FEATURES.iter().find(|f| name == f.0);
        // let stable_removed = STABLE_REMOVED_FEATURES.iter().find(|f| name == f.0);
        // if let Some((.., reason)) = removed.or(stable_removed) {
        if let Some((.., reason)) = removed {
            log::warn!("{:?}", reason);
            // feature_removed(span_handler, mi.span, *reason);
            // continue
            return Err(feat_str);
        }

        if let Some((name, since, ..)) = ACCEPTED_FEATURES.iter().find(|f| name == f.0) {
            let name = Atom::from(*name);
            let since = Some(Atom::from(*since));
            self.declared_lang_features.push((name, since));
            return Ok(());
        }

        return Err(feat_str);
    }
}

pub fn read_features_into<'a>(
    input_features: impl Iterator<Item = &'a str>,
    features: &mut Features,
) -> Result<(), &'a str> {
    for kebab in input_features {
        let _ = features.try_set_feature(kebab)?;
    }
    Ok(())
}

#[cfg(feature = "serde")]
use serde::de::{DeserializeSeed, Deserializer, Error, Unexpected, Visitor};

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for Features {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct SetFeature<'a>(&'a mut Features);
        impl<'a, 'de> Visitor<'de> for SetFeature<'a> {
            type Value = ();

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                write!(formatter, "a valid CSL feature name (kebab-case)")
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
            where
                E: Error,
            {
                self.0
                    .try_set_feature(v)
                    .map_err(|str_err| Error::invalid_value(Unexpected::Str(str_err), &self))
            }
        }

        struct SingleFeature<'a>(&'a mut Features);

        impl<'a, 'de> DeserializeSeed<'de> for SingleFeature<'a> {
            type Value = ();

            fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
            where
                D: Deserializer<'de>,
            {
                let _ = deserializer.deserialize_str(SetFeature(self.0));
                Ok(())
            }
        }

        struct FeatureVisitor;
        impl<'de> Visitor<'de> for FeatureVisitor {
            type Value = Features;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                write!(formatter, "a list of valid CSL feature names as strings")
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::SeqAccess<'de>,
            {
                let mut features = Features::new();
                while let Some(_) = seq.next_element_seed(SingleFeature(&mut features))? {}
                Ok(features)
            }
        }

        deserializer.deserialize_seq(FeatureVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_version_display_and_parse() {
        assert_eq!(COMPILED_VERSION.to_string(), "1.0.2");
        assert_eq!(COMPILED_VERSION_M.to_string(), "1.1.0");
        let v = Version::parse("1.2.3-alpha.1+build.42").unwrap();
        assert_eq!(v.major, 1);
        assert_eq!(v.minor, 2);
        assert_eq!(v.patch, 3);
        assert_eq!(v.pre, vec!["alpha", "1"]);
        assert_eq!(v.build, vec!["build", "42"]);
        assert_eq!(v.to_string(), "1.2.3-alpha.1+build.42");
        assert!(Version::parse("01.2.3").is_err());
        assert!(Version::parse("1.2").is_err());
    }

    #[test]
    fn test_version_req_parse_and_display() {
        let star = VersionReq::parse(" * ").unwrap();
        assert!(star.ranges[0].predicates.is_empty());
        assert_eq!(star.to_string(), "*");
        assert!(star.matches(&COMPILED_VERSION));
        assert!(!star.matches(&Version::parse("1.0.0-alpha").unwrap()));

        assert_eq!(VersionReq::parse("1.0.1").unwrap().to_string(), ">=1.0.1, <2.0.0");
        assert_eq!(VersionReq::parse("^1.0.1").unwrap().to_string(), ">=1.0.1, <2.0.0");
        assert_eq!(VersionReq::parse("0.2.3").unwrap().to_string(), ">=0.2.3, <0.3.0");
        assert_eq!(VersionReq::parse("0.0.3").unwrap().to_string(), ">=0.0.3, <0.0.4");
        assert_eq!(VersionReq::parse("999.0").unwrap().to_string(), ">=999.0.0, <999.1.0");
        assert_eq!(VersionReq::parse("999.0.*").unwrap().to_string(), ">=999.0.0, <999.1.0");
        assert_eq!(VersionReq::parse("~999.0").unwrap().to_string(), ">=999.0.0, <999.1.0");
        assert_eq!(VersionReq::parse("^1.2").unwrap().to_string(), ">=1.2.0, <2.0.0");
        assert_eq!(VersionReq::parse("^0.2").unwrap().to_string(), ">=0.2.0, <0.3.0");
        assert_eq!(VersionReq::parse("^0.0").unwrap().to_string(), ">=0.0.0, <0.1.0");
        assert_eq!(VersionReq::parse("1").unwrap().to_string(), ">=1.0.0, <2.0.0");
        assert_eq!(VersionReq::parse("1.*").unwrap().to_string(), ">=1.0.0, <2.0.0");
        assert_eq!(VersionReq::parse("^1").unwrap().to_string(), ">=1.0.0, <2.0.0");
        assert_eq!(VersionReq::parse("=1.0").unwrap().to_string(), "=1.0.0");
        assert_eq!(VersionReq::parse(">=1.0").unwrap().to_string(), ">=1.0.0");
        assert_eq!(VersionReq::parse(">1").unwrap().to_string(), ">1.0.0");
        assert_eq!(VersionReq::parse("<=1.2").unwrap().to_string(), "<=1.2.0");
        assert_eq!(VersionReq::parse("<2").unwrap().to_string(), "<2.0.0");
        assert_eq!(
            VersionReq::parse(">= 1.0.0, < 1.2.0").unwrap().to_string(),
            ">=1.0.0, <1.2.0"
        );
        assert_eq!(VersionReq::exact(&COMPILED_VERSION).to_string(), "=1.0.2");

        for invalid in [
            "",
            "   ",
            "garbage",
            "1.0,",
            ",1.0",
            "1.2.3.4",
            "01.2.3",
            ">= >= 1.0",
            "1.0 2.0",
            "^*",
            "1.2-alpha",
            "1.2.3-",
            "1.2.3+",
        ] {
            assert!(
                VersionReq::parse(invalid).is_err(),
                "expected {:?} to fail",
                invalid
            );
        }
    }

    #[test]
    fn test_version_req_matches() {
        let req_10 = VersionReq::parse("1.0").unwrap();
        assert!(req_10.matches(&COMPILED_VERSION));
        assert!(!req_10.matches(&COMPILED_VERSION_M));

        let req_101 = VersionReq::parse("1.0.1").unwrap();
        assert!(req_101.matches(&COMPILED_VERSION));
        assert!(req_101.matches(&COMPILED_VERSION_M));
        assert!(req_101.matches(&Version::new(1, 99, 0)));
        assert!(!req_101.matches(&Version::new(2, 0, 0)));
        assert!(!req_101.matches(&Version::new(1, 0, 0)));

        let exact = VersionReq::exact(&COMPILED_VERSION);
        assert!(exact.is_exact());
        assert!(exact.matches(&COMPILED_VERSION));
        assert!(!exact.matches(&Version::new(1, 0, 3)));
    }
}

