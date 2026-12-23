// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2018 Corporation for Digital Scholarship

use crate::error::{ExpName, InvalidCsl, NeedVarType, UnknownAttributeValue};
use crate::{Features, ParseInfo, SmartString};
use roxmltree::{Attribute, ExpandedName, Node};
use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnumParseError {
    VariantNotFound,
}

impl fmt::Display for EnumParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EnumParseError::VariantNotFound => f.write_str("Matching variant not found"),
        }
    }
}

impl std::error::Error for EnumParseError {}

pub trait EnumProperty {
    fn get_str(&self, prop: &str) -> Option<&'static str> {
        let _ = prop;
        None
    }
}

#[allow(dead_code)]
pub trait IntoEnumIterator: Sized {
    type Iterator: Iterator<Item = Self>;
    fn iter() -> Self::Iterator;
}

/// Attribute lookup by exact name: a plain name only finds an unprefixed attribute.
///
/// CSL attributes are unprefixed. Since roxmltree 0.21, `Node::attribute("a")` also finds another
/// namespace's `a` (such as `xml:a` or `foo:a`), so use these instead.
pub(crate) trait ExactAttribute<'a, 'input: 'a> {
    fn exact_attribute_node<'n, 'm>(
        &self,
        name: impl Into<ExpandedName<'n, 'm>>,
    ) -> Option<Attribute<'a, 'input>>;

    fn exact_attribute<'n, 'm>(&self, name: impl Into<ExpandedName<'n, 'm>>) -> Option<&'a str> {
        self.exact_attribute_node(name).map(|a| a.value())
    }

    fn has_exact_attribute<'n, 'm>(&self, name: impl Into<ExpandedName<'n, 'm>>) -> bool {
        self.exact_attribute_node(name).is_some()
    }
}

impl<'a, 'input> ExactAttribute<'a, 'input> for Node<'a, 'input> {
    fn exact_attribute_node<'n, 'm>(
        &self,
        name: impl Into<ExpandedName<'n, 'm>>,
    ) -> Option<Attribute<'a, 'input>> {
        let name = name.into();
        self.attributes()
            .find(|a| a.name() == name.name() && a.namespace() == name.namespace())
    }
}

pub trait GetAttribute
where
    Self: Sized,
{
    fn get_attr(attr_value: &str, features: &Features) -> Result<Self, UnknownAttributeValue>;
}

impl<T> GetAttributeExtensions for T where T: GetAttribute {}
pub(crate) trait GetAttributeExtensions: GetAttribute {
    fn attribute_option(
        node: &Node,
        attr: impl Into<ExpName>,
        info: &ParseInfo,
    ) -> Result<Option<Self>, InvalidCsl> {
        let attr = attr.into();
        match node.exact_attribute(attr.clone()) {
            Some(a) => match Self::get_attr(a, &info.features) {
                Ok(val) => Ok(Some(val)),
                Err(e) => Err(InvalidCsl::attr_val(node, attr, &e.value)),
            },
            None => Ok(None),
        }
    }
    fn attribute_default(
        node: &Node,
        attr: impl Into<ExpName>,
        info: &ParseInfo,
    ) -> Result<Self, InvalidCsl>
    where
        Self: Default,
    {
        let attr = attr.into();
        Self::attribute_option(node, attr, info).map(|opt| opt.unwrap_or_else(Default::default))
    }
    fn attribute_default_val(
        node: &Node,
        attr: &'static str,
        info: &ParseInfo,
        default: Self,
    ) -> Result<Self, InvalidCsl>
    where
        Self: Copy,
    {
        Self::attribute_option(node, attr, info).map(|opt| opt.unwrap_or(default))
    }
    fn attribute_default_with(
        node: &Node,
        attr: &'static str,
        info: &ParseInfo,
        default: impl FnOnce() -> Self,
    ) -> Result<Self, InvalidCsl> {
        Self::attribute_option(node, attr, info).map(|opt| opt.unwrap_or_else(default))
    }
}

impl GetAttribute for bool {
    fn get_attr(attr_value: &str, _features: &Features) -> Result<Self, UnknownAttributeValue> {
        match attr_value {
            "true" => Ok(true),
            "false" => Ok(false),
            s => Err(UnknownAttributeValue::new(s)),
        }
    }
}

impl GetAttribute for SmartString {
    fn get_attr(attr_value: &str, _features: &Features) -> Result<Self, UnknownAttributeValue> {
        Ok(attr_value.into())
    }
}

#[doc(hidden)]
pub trait EnumGetAttribute: FromStr + EnumProperty {}

impl<T: EnumGetAttribute> GetAttribute for T {
    fn get_attr(s: &str, features: &Features) -> Result<Self, UnknownAttributeValue> {
        match T::from_str(s) {
            Ok(a) => features
                .filter_arg(a)
                .ok_or_else(|| UnknownAttributeValue::new(s)),
            Err(_) => Err(UnknownAttributeValue::new(s)),
        }
    }
}

pub(crate) fn attribute_int(
    node: &Node,
    attr: &'static str,
    default: u32,
) -> Result<u32, InvalidCsl> {
    match node.exact_attribute(attr) {
        Some(s) => {
            let parsed = u32::from_str_radix(s.trim(), 10);
            parsed.map_err(|e| InvalidCsl::bad_int(node, attr, &e))
        }
        None => Ok(default),
    }
}

pub(crate) fn attribute_option_int(
    node: &Node,
    attr: &'static str,
) -> Result<Option<u32>, InvalidCsl> {
    match node.exact_attribute(attr) {
        Some(s) => {
            let parsed = u32::from_str_radix(s.trim(), 10);
            parsed
                .map(Some)
                .map_err(|e| InvalidCsl::bad_int(node, attr, &e))
        }
        None => Ok(None),
    }
}

pub(crate) fn attribute_string(node: &Node, attr: &'static str) -> String {
    node.exact_attribute(attr)
        .map(String::from)
        .unwrap_or_else(|| String::from(""))
}

pub(crate) fn attribute_required<T: GetAttribute>(
    node: &Node,
    attr: impl Into<ExpName>,
    info: &ParseInfo,
) -> Result<T, InvalidCsl> {
    let attr = attr.into();
    match node.exact_attribute(attr) {
        Some(a) => match T::get_attr(a, &info.features) {
            Ok(val) => Ok(val),
            Err(e) => Err(InvalidCsl::attr_val(node, attr, &e.value)),
        },
        None => Err(InvalidCsl::missing(node, attr)),
    }
}

use super::variables::*;

pub(crate) fn attribute_var_type<T: GetAttribute>(
    node: &Node,
    attr: &'static str,
    need: NeedVarType,
    info: &ParseInfo,
) -> Result<T, InvalidCsl> {
    match node.exact_attribute(attr) {
        Some(a) => match T::get_attr(a, &info.features) {
            Ok(val) => Ok(val),
            Err(e) => Err(InvalidCsl::wrong_var_type(
                node,
                attr,
                &e.value,
                need,
                AnyVariable::get_attr(a, &info.features).ok(),
            )),
        },
        None => Err(InvalidCsl::new(
            node,
            &format!("Must have '{:?}' attribute", attr),
        )),
    }
}

#[inline]
pub(crate) fn attribute_option<T: GetAttribute>(
    node: &Node,
    attr: impl Into<ExpName>,
    info: &ParseInfo,
) -> Result<Option<T>, InvalidCsl> {
    T::attribute_option(node, attr, info)
}

#[inline]
pub(crate) fn attribute_option_forgiving<T: GetAttribute>(
    node: &Node,
    attr: impl Into<ExpName>,
    info: &ParseInfo,
) -> Option<T> {
    let attr = attr.into();
    match node.exact_attribute(attr) {
        Some(a) => match T::get_attr(a, &info.features) {
            Ok(val) => Some(val),
            Err(_) => {
                log::warn!(
                    "ignoring unknown attribute value {:?}=\"{}\" on <{}>",
                    attr,
                    a,
                    node.tag_name().name()
                );
                None
            }
        },
        None => None,
    }
}

pub(crate) fn attribute_optional<T: Default + GetAttribute>(
    node: &Node,
    attr: impl Into<ExpName>,
    info: &ParseInfo,
) -> Result<T, InvalidCsl> {
    T::attribute_default(node, attr, info)
}

#[inline]
pub(crate) fn attribute_optional_forgiving<T: Default + GetAttribute>(
    node: &Node,
    attr: impl Into<ExpName>,
    info: &ParseInfo,
) -> T {
    attribute_option_forgiving(node, attr, info).unwrap_or_else(Default::default)
}

#[allow(dead_code)]
pub(crate) fn attribute_array_var<T: GetAttribute>(
    node: &Node,
    attr: &'static str,
    need: NeedVarType,
    info: &ParseInfo,
) -> Result<Vec<T>, InvalidCsl> {
    match node.exact_attribute(attr) {
        Some(array) => {
            let split: Result<Vec<_>, _> = array
                .split(' ')
                .filter(|a| !a.is_empty())
                .map(|a| T::get_attr(a, &info.features))
                .collect();
            match split {
                Ok(val) => Ok(val),
                Err(e) => Err(InvalidCsl::wrong_var_type(
                    node,
                    attr,
                    &e.value,
                    need,
                    AnyVariable::get_attr(&e.value, &info.features).ok(),
                )),
            }
        }
        None => Ok(vec![]),
    }
}

#[allow(dead_code)]
pub(crate) fn attribute_array<T: GetAttribute>(
    node: &Node,
    attr: &'static str,
    info: &ParseInfo,
) -> Result<Vec<T>, InvalidCsl> {
    match node.exact_attribute(attr) {
        Some(array) => {
            let split: Result<Vec<_>, _> = array
                .split(' ')
                .filter(|a| !a.is_empty())
                .map(|a| T::get_attr(a, &info.features))
                .collect();
            match split {
                Ok(val) => Ok(val),
                Err(e) => Err(InvalidCsl::attr_val(node, attr, &e.value)),
            }
        }
        None => Ok(vec![]),
    }
}
