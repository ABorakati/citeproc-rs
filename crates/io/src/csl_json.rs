// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2018 Corporation for Digital Scholarship

// We implement serde::de::Deserialize for CSL-JSON spec for now.
// If you want to add a new input format, you can write one
// e.g. with a bibtex parser https://github.com/charlesvdv/nom-bibtex

mod cow_str;

use crate::names::{Name, PersonName};
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::de::IgnoredAny;
use std::borrow::Cow;
use std::fmt;

// You have to know which variant we're using before parsing a reference.
// Why? Because some variables are numbers in CSL-M, but standard vars in CSL. And other
// differences.
// It might be possible to go without this, by making anything that's a number in either variant
// Definitely a number, and enforcing it on the proc phase.
use csl::{AnyVariable, Atom, CslType, Features, GetAttribute, Lang, NumberVariable, Variable};

use super::date::{Date, DateOrRange};
use super::reference::Reference;
use fnv::FnvHashMap;
use std::marker::PhantomData;

struct LanguageVisitor;

impl<'de> Visitor<'de> for LanguageVisitor {
    type Value = (Option<Lang>, Option<String>);

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("a language code string")
    }

    fn visit_str<E>(self, key: &str) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        if key.trim().is_empty() {
            return Ok((None, None));
        }
        let raw = Some(key.to_owned());
        match Lang::parse(key) {
            Ok(lang) => Ok((Some(lang), raw)),
            Err((_garbage, Some(half_parsed))) => Ok((Some(half_parsed), raw)),
            // For non-English garbage parses, see locale_TitleCaseGarbageLangEmptyLocale
            Err((_remain, None)) => Ok((Some(Lang::klingon()), raw)),
        }
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        Ok((None, None))
    }

    fn visit_none<E>(self) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        Ok((None, None))
    }

    fn visit_bool<E>(self, _v: bool) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        Ok((None, None))
    }

    fn visit_i64<E>(self, _v: i64) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        Ok((None, None))
    }

    fn visit_u64<E>(self, _v: u64) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        Ok((None, None))
    }

    fn visit_f64<E>(self, _v: f64) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        Ok((None, None))
    }

    fn visit_seq<V>(self, mut seq: V) -> Result<Self::Value, V::Error>
    where
        V: SeqAccess<'de>,
    {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok((None, None))
    }

    fn visit_map<V>(self, mut map: V) -> Result<Self::Value, V::Error>
    where
        V: MapAccess<'de>,
    {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok((None, None))
    }
}

pub struct MaybeDate(Option<DateOrRange>);

pub struct WrapLang(Option<Lang>, Option<String>);

impl<'de> Deserialize<'de> for WrapLang {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer
            .deserialize_any(LanguageVisitor)
            .map(|(lang, raw)| WrapLang(lang, raw))
    }
}

struct CslVariantVisitor<T>(Features, &'static [&'static str], PhantomData<T>);

impl<'de, T: GetAttribute> Visitor<'de> for CslVariantVisitor<T> {
    type Value = T;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("any variable")
    }

    fn visit_str<E>(self, key: &str) -> Result<T, E>
    where
        E: de::Error,
    {
        T::get_attr(key, &self.0).map_err(|_e| de::Error::unknown_field(key, self.1))
    }
}

#[derive(Debug, Deserialize)]
#[serde(field_identifier, rename_all = "kebab-case")]
enum Field<'a> {
    Id,
    Type,
    Language,
    Custom,
    // don't use plain `&'a str`, because that would fail when parsing from a serde::Value.
    #[serde(borrow, deserialize_with = "cow_str::deserialize_cow_str")]
    Any(Cow<'a, str>),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Hash)]
#[serde(untagged)]
pub enum NumberLike {
    Str(String),
    Num(u32),
}

impl NumberLike {
    pub fn into_string(self) -> String {
        match self {
            NumberLike::Str(s) => s,
            NumberLike::Num(i) => i.to_string(),
        }
    }
    pub fn to_number(&self) -> Result<u32, std::num::ParseIntError> {
        match self {
            NumberLike::Str(s) => s.parse(),
            NumberLike::Num(i) => Ok(*i),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum RelaxedBool {
    Str(String),
    Num(i32),
    Bool(bool),
}

impl Into<bool> for RelaxedBool {
    fn into(self) -> bool {
        self.to_bool()
    }
}

impl RelaxedBool {
    pub fn deserialize_bool<'de, D: serde::de::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
        Self::deserialize(d).map(|circa| circa.to_bool())
    }
    pub fn deserialize_option_bool<'de, D: serde::de::Deserializer<'de>>(
        d: D,
    ) -> Result<Option<bool>, D::Error> {
        LenientRelaxedBool::deserialize(d).map(|b| b.0)
    }
    pub fn to_bool(&self) -> bool {
        match *self {
            RelaxedBool::Str(ref s) => s == "true" || s == "1",
            RelaxedBool::Num(n) => n != 0i32,
            RelaxedBool::Bool(value) => value,
        }
    }
}

struct LenientRelaxedBool(Option<bool>);

impl<'de> Deserialize<'de> for LenientRelaxedBool {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = LenientRelaxedBool;
            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a boolean, number, or string")
            }
            fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
                Ok(LenientRelaxedBool(Some(v)))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
                Ok(LenientRelaxedBool(Some(v != 0)))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
                Ok(LenientRelaxedBool(Some(v != 0)))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
                Ok(LenientRelaxedBool(Some(v != 0.0)))
            }
            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
                Ok(LenientRelaxedBool(Some(v == "true" || v == "1")))
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(LenientRelaxedBool(None))
            }
            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(LenientRelaxedBool(None))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(LenientRelaxedBool(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(LenientRelaxedBool(None))
            }
        }
        deserializer.deserialize_any(V)
    }
}

struct LenientString(Option<String>);

impl<'de> Deserialize<'de> for LenientString {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = LenientString;
            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a string or number")
            }
            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
                Ok(LenientString(Some(v.to_owned())))
            }
            fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
                Ok(LenientString(Some(v)))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
                Ok(LenientString(Some(v.to_string())))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
                Ok(LenientString(Some(v.to_string())))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
                Ok(LenientString(Some(v.to_string())))
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(LenientString(None))
            }
            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(LenientString(None))
            }
            fn visit_bool<E>(self, _v: bool) -> Result<Self::Value, E> {
                Ok(LenientString(None))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(LenientString(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(LenientString(None))
            }
        }
        deserializer.deserialize_any(V)
    }
}

struct LenientNumberLike(Option<NumberLike>);

impl<'de> Deserialize<'de> for LenientNumberLike {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = LenientNumberLike;
            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a number or string")
            }
            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
                Ok(LenientNumberLike(Some(NumberLike::Str(v.to_owned()))))
            }
            fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
                Ok(LenientNumberLike(Some(NumberLike::Str(v))))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
                if v <= u64::from(u32::MAX) {
                    Ok(LenientNumberLike(Some(NumberLike::Num(v as u32))))
                } else {
                    Ok(LenientNumberLike(Some(NumberLike::Str(v.to_string()))))
                }
            }
            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
                if v >= 0 && v <= i64::from(u32::MAX) {
                    Ok(LenientNumberLike(Some(NumberLike::Num(v as u32))))
                } else {
                    Ok(LenientNumberLike(Some(NumberLike::Str(v.to_string()))))
                }
            }
            fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
                Ok(LenientNumberLike(Some(NumberLike::Str(v.to_string()))))
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(LenientNumberLike(None))
            }
            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(LenientNumberLike(None))
            }
            fn visit_bool<E>(self, _v: bool) -> Result<Self::Value, E> {
                Ok(LenientNumberLike(None))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(LenientNumberLike(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(LenientNumberLike(None))
            }
        }
        deserializer.deserialize_any(V)
    }
}

struct LenientNames(Option<Vec<Name>>);

impl<'de> Deserialize<'de> for LenientNames {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = LenientNames;
            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a sequence of names")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut names = Vec::new();
                while let Some(elem) = seq.next_element::<Option<Name>>()? {
                    if let Some(name) = elem {
                        names.push(name);
                    }
                }
                if names.is_empty() {
                    Ok(LenientNames(None))
                } else {
                    Ok(LenientNames(Some(names)))
                }
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(LenientNames(None))
            }
            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(LenientNames(None))
            }
            fn visit_bool<E>(self, _v: bool) -> Result<Self::Value, E> {
                Ok(LenientNames(None))
            }
            fn visit_i64<E>(self, _v: i64) -> Result<Self::Value, E> {
                Ok(LenientNames(None))
            }
            fn visit_u64<E>(self, _v: u64) -> Result<Self::Value, E> {
                Ok(LenientNames(None))
            }
            fn visit_f64<E>(self, _v: f64) -> Result<Self::Value, E> {
                Ok(LenientNames(None))
            }
            fn visit_str<E>(self, _v: &str) -> Result<Self::Value, E> {
                Ok(LenientNames(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(LenientNames(None))
            }
        }
        deserializer.deserialize_any(V)
    }
}

struct CustomObject(Vec<(Atom, String)>);

impl<'de> Deserialize<'de> for CustomObject {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = CustomObject;
            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a custom fields object or scalar")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries = Vec::new();
                while let Some(key) = map.next_key::<String>()? {
                    if let LenientString(Some(val)) = map.next_value::<LenientString>()? {
                        entries.push((Atom::from(key), val));
                    }
                }
                Ok(CustomObject(entries))
            }
            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
                Ok(CustomObject(vec![(Atom::from("custom"), v.to_owned())]))
            }
            fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
                Ok(CustomObject(vec![(Atom::from("custom"), v)]))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
                Ok(CustomObject(vec![(Atom::from("custom"), v.to_string())]))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
                Ok(CustomObject(vec![(Atom::from("custom"), v.to_string())]))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
                Ok(CustomObject(vec![(Atom::from("custom"), v.to_string())]))
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(CustomObject(Vec::new()))
            }
            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(CustomObject(Vec::new()))
            }
            fn visit_bool<E>(self, _v: bool) -> Result<Self::Value, E> {
                Ok(CustomObject(Vec::new()))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(CustomObject(Vec::new()))
            }
        }
        deserializer.deserialize_any(V)
    }
}

struct WrapType {
    csl_type: CslType,
    custom_type: Option<Atom>,
}

fn parse_csl_type_lenient(raw: &str) -> WrapType {
    match CslType::get_attr(raw, &Features::new()) {
        Ok(csl_type) => WrapType {
            csl_type,
            custom_type: None,
        },
        Err(_) => WrapType {
            csl_type: CslType::Document,
            custom_type: Some(Atom::from(raw)),
        },
    }
}

impl<'de> Deserialize<'de> for WrapType {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = WrapType;
            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a CSL item type string")
            }
            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
                Ok(parse_csl_type_lenient(v))
            }
            fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
                Ok(parse_csl_type_lenient(&v))
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(WrapType {
                    csl_type: CslType::Document,
                    custom_type: None,
                })
            }
            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(WrapType {
                    csl_type: CslType::Document,
                    custom_type: None,
                })
            }
            fn visit_bool<E>(self, _v: bool) -> Result<Self::Value, E> {
                Ok(WrapType {
                    csl_type: CslType::Document,
                    custom_type: None,
                })
            }
            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
                Ok(parse_csl_type_lenient(&v.to_string()))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
                Ok(parse_csl_type_lenient(&v.to_string()))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
                Ok(parse_csl_type_lenient(&v.to_string()))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(WrapType {
                    csl_type: CslType::Document,
                    custom_type: None,
                })
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(WrapType {
                    csl_type: CslType::Document,
                    custom_type: None,
                })
            }
        }
        deserializer.deserialize_any(V)
    }
}

#[derive(Debug)]
struct WrapVar(AnyVariable);

impl<'de> Deserialize<'de> for WrapVar {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        const FIELDS: &[&str] = &["any CSL variable"];
        deserializer
            .deserialize_identifier(CslVariantVisitor(
                Features::new(),
                FIELDS,
                Default::default(),
            ))
            .map(WrapVar)
    }
}

impl<'de> Deserialize<'de> for Reference {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ReferenceVisitor;

        impl<'de> Visitor<'de> for ReferenceVisitor {
            type Value = Reference;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("struct Reference")
            }

            fn visit_map<V>(self, mut map: V) -> Result<Self::Value, V::Error>
            where
                V: MapAccess<'de>,
            {
                let mut id: Option<String> = None;
                let mut csl_type: Option<WrapType> = None;
                let mut language = None;
                let mut ordinary = FnvHashMap::default();
                let mut number = FnvHashMap::default();
                let mut name = FnvHashMap::default();
                let mut date = FnvHashMap::default();
                let mut custom = FnvHashMap::default();
                while let Some(key) = map.next_key()? {
                    match key {
                        Field::Id => {
                            if let LenientString(Some(s)) = map.next_value()? {
                                id = Some(s);
                            }
                        }
                        Field::Type => {
                            csl_type = Some(map.next_value()?);
                        }
                        Field::Language => {
                            let wrap: WrapLang = map.next_value()?;
                            language = wrap.0;
                            if let Some(raw) = wrap.1 {
                                ordinary.insert(Variable::Language, raw);
                            }
                        }
                        Field::Custom => {
                            let CustomObject(entries) = map.next_value()?;
                            for (k, v) in entries {
                                custom.insert(k, v);
                            }
                        }
                        Field::Any(var_name) => {
                            match AnyVariable::get_attr(&var_name, &Features::default()) {
                                Err(_unknown) => {
                                    // Preserve unrecognized string/number fields in `custom`
                                    // instead of discarding them.
                                    if let LenientString(Some(val)) = map.next_value()? {
                                        custom.insert(Atom::from(var_name.as_ref()), val);
                                    } else {
                                        log::warn!("reference had unknown non-scalar variable `{}`", var_name);
                                    }
                                }
                                Ok(AnyVariable::Ordinary(v)) => {
                                    if let LenientString(Some(val)) = map.next_value()? {
                                        ordinary.insert(v, val);
                                    }
                                }
                                Ok(AnyVariable::Number(v)) => {
                                    if let LenientNumberLike(Some(val)) = map.next_value()? {
                                        number.insert(v, val);
                                    }
                                }
                                Ok(AnyVariable::Name(v)) => {
                                    if let LenientNames(Some(names)) = map.next_value()? {
                                        name.insert(v, names);
                                    }
                                }
                                Ok(AnyVariable::Date(v)) => {
                                    if let MaybeDate(Some(d)) = map.next_value()? {
                                        date.insert(v, d);
                                    }
                                }
                            }
                        }
                    }
                }

                let mut resolved_type = csl_type.unwrap_or(WrapType {
                    csl_type: CslType::Article,
                    custom_type: None,
                });

                // Run citeproc-js `parseNoteFieldHacks` on `note` (Zotero Extra / cheater syntax).
                if let Some(note_str) = ordinary.get(&Variable::Note).cloned() {
                    let parsed = crate::extra::parse_note_field_hacks(&note_str);
                    if let Some(raw_type) = parsed.csl_type {
                        resolved_type = parse_csl_type_lenient(&raw_type);
                    }
                    let features = Features::default();
                    for (k, v) in parsed.ordinary {
                        match AnyVariable::get_attr(&k, &features) {
                            Ok(AnyVariable::Ordinary(var)) => {
                                ordinary.entry(var).or_insert(v);
                            }
                            Ok(AnyVariable::Number(var)) => {
                                number.entry(var).or_insert_with(|| NumberLike::Str(v));
                            }
                            Ok(AnyVariable::Date(var)) => {
                                date.entry(var).or_insert_with(|| DateOrRange::parse_raw(&v));
                            }
                            Ok(AnyVariable::Name(var)) => {
                                name.entry(var)
                                    .or_insert_with(|| vec![Name::from_literal(v)]);
                            }
                            Err(_) => {
                                custom.entry(Atom::from(k)).or_insert(v);
                            }
                        }
                    }
                    for (k, v) in parsed.dates {
                        match AnyVariable::get_attr(&k, &features) {
                            Ok(AnyVariable::Date(var)) => {
                                date.entry(var).or_insert_with(|| DateOrRange::parse_raw(&v));
                            }
                            Ok(AnyVariable::Ordinary(var)) => {
                                ordinary.entry(var).or_insert(v);
                            }
                            Ok(AnyVariable::Number(var)) => {
                                number.entry(var).or_insert_with(|| NumberLike::Str(v));
                            }
                            _ => {
                                custom.entry(Atom::from(k)).or_insert(v);
                            }
                        }
                    }
                    for (k, extra_names) in parsed.names {
                        if extra_names.is_empty() {
                            continue;
                        }
                        let join_extra_names = || {
                            let mut out = String::new();
                            for (idx, en) in extra_names.iter().enumerate() {
                                if idx > 0 {
                                    out.push_str("; ");
                                }
                                match en {
                                    crate::extra::ParsedExtraName::Literal(lit) => {
                                        out.push_str(lit);
                                    }
                                    crate::extra::ParsedExtraName::Person { family, given } => {
                                        out.push_str(family);
                                        if !given.is_empty() {
                                            out.push_str(" || ");
                                            out.push_str(given);
                                        }
                                    }
                                }
                            }
                            out
                        };
                        match AnyVariable::get_attr(&k, &features) {
                            Ok(AnyVariable::Name(var)) => {
                                let converted: Vec<Name> = extra_names
                                    .into_iter()
                                    .map(|en| match en {
                                        crate::extra::ParsedExtraName::Literal(lit) => {
                                            Name::from_literal(lit)
                                        }
                                        crate::extra::ParsedExtraName::Person { family, given } => {
                                            Name::Person(PersonName::from_family_given(
                                                family, given,
                                            ))
                                        }
                                    })
                                    .collect();
                                name.entry(var).or_insert(converted);
                            }
                            Ok(AnyVariable::Ordinary(var)) => {
                                let val = join_extra_names();
                                ordinary.entry(var).or_insert(val);
                            }
                            Ok(AnyVariable::Number(var)) => {
                                let val = join_extra_names();
                                number.entry(var).or_insert_with(|| NumberLike::Str(val));
                            }
                            _ => {
                                let val = join_extra_names();
                                custom.entry(Atom::from(k)).or_insert(val);
                            }
                        }
                    }
                    match parsed.remaining_note {
                        Some(rem) => {
                            ordinary.insert(Variable::Note, rem);
                        }
                        None => {
                            ordinary.remove(&Variable::Note);
                        }
                    }
                }

                // Auto-populate `page-first` from `page` when not explicitly provided
                // (matching `citeproc-js/src/build.js:619-626`).
                if !number.contains_key(&NumberVariable::PageFirst) {
                    let page_first = match number.get(&NumberVariable::Page) {
                        Some(NumberLike::Str(page)) => {
                            crate::extra::extract_page_first(page).map(NumberLike::Str)
                        }
                        Some(NumberLike::Num(n)) => Some(NumberLike::Num(*n)),
                        None => None,
                    };
                    if let Some(pf) = page_first {
                        number.insert(NumberVariable::PageFirst, pf);
                    }
                }

                Ok(Reference {
                    id: id
                        .map(Atom::from)
                        .ok_or_else(|| de::Error::missing_field("id"))?,
                    csl_type: resolved_type.csl_type,
                    language,
                    ordinary,
                    number,
                    name,
                    date,
                    custom,
                    custom_type: resolved_type.custom_type,
                })
            }
        }

        const FIELDS: &[&str] = &["id", "type", "any variable name"];
        deserializer.deserialize_struct("Reference", FIELDS, ReferenceVisitor)
    }
}

// newtype these so we can have a different implementation
struct DateParts(Option<DateOrRange>);

struct DateInt(Option<i32>);

impl<'de> Deserialize<'de> for DateInt {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ParseIntVisitor;
        impl<'de> Visitor<'de> for ParseIntVisitor {
            type Value = DateInt;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("an integer or a string that's actually just an integer")
            }

            fn visit_string<E>(self, value: String) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                self.visit_str(&value)
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    return Ok(DateInt(None));
                }
                Ok(DateInt(trimmed.parse::<i32>().ok()))
            }

            fn visit_i8<E>(self, value: i8) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                Ok(DateInt(Some(i32::from(value))))
            }

            fn visit_i16<E>(self, value: i16) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                Ok(DateInt(Some(i32::from(value))))
            }

            fn visit_i32<E>(self, value: i32) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                Ok(DateInt(Some(value)))
            }

            fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                if value >= i64::from(i32::MIN) && value <= i64::from(i32::MAX) {
                    Ok(DateInt(Some(value as i32)))
                } else {
                    Ok(DateInt(None))
                }
            }

            fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                if value <= u64::from(i32::MAX as u32) {
                    Ok(DateInt(Some(value as i32)))
                } else {
                    Ok(DateInt(None))
                }
            }

            fn visit_f64<E>(self, _value: f64) -> Result<Self::Value, E> {
                Ok(DateInt(None))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(DateInt(None))
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(DateInt(None))
            }

            fn visit_bool<E>(self, _value: bool) -> Result<Self::Value, E> {
                Ok(DateInt(None))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(DateInt(None))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(DateInt(None))
            }
        }
        deserializer.deserialize_any(ParseIntVisitor)
    }
}

struct OptDate(Option<Date>);

impl<'de> Deserialize<'de> for OptDate {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct SingleDatePartVisitor;

        impl<'de> Visitor<'de> for SingleDatePartVisitor {
            type Value = OptDate;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a date-part as a number or string-number, e.g. 2004, \"8\"")
            }

            fn visit_seq<V>(self, mut seq: V) -> Result<Self::Value, V::Error>
            where
                V: SeqAccess<'de>,
            {
                if let Some(DateInt(Some(year))) = seq.next_element::<DateInt>()? {
                    let month = seq
                        .next_element::<DateInt>()?
                        .unwrap_or(DateInt(None))
                        .0
                        .unwrap_or(0);
                    let day = seq
                        .next_element::<DateInt>()?
                        .unwrap_or(DateInt(None))
                        .0
                        .unwrap_or(0);

                    // ignore any additional entries in the array
                    while let Some(_) = seq.next_element::<IgnoredAny>()? {}

                    let month = Date::normalize_month_part(month);
                    let day = if day >= 1 && day <= 31 { day as u32 } else { 0 };
                    Ok(OptDate(Some(Date::new(year, month, day))))
                } else {
                    while let Some(_) = seq.next_element::<IgnoredAny>()? {}
                    Ok(OptDate(None))
                }
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(OptDate(None))
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(OptDate(None))
            }
        }

        deserializer.deserialize_any(SingleDatePartVisitor)
    }
}

impl<'de> Deserialize<'de> for DateParts {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct DatePartsVisitor;
        impl<'de> Visitor<'de> for DatePartsVisitor {
            type Value = DateParts;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a date-parts block, e.g. [[2004,8,19]]")
            }

            fn visit_seq<V>(self, mut seq: V) -> Result<Self::Value, V::Error>
            where
                V: SeqAccess<'de>,
            {
                if let Some(OptDate(Some(from))) = seq.next_element()? {
                    let result = match seq.next_element()? {
                        Some(OptDate(Some(to))) => {
                            Ok(DateParts(Some(DateOrRange::Range(from, to))))
                        }
                        _ => Ok(DateParts(Some(DateOrRange::Single(from)))),
                    };
                    // ignore any additional date arrays (nonsense)
                    while let Some(_) = seq.next_element::<IgnoredAny>()? {}
                    result
                } else {
                    while let Some(_) = seq.next_element::<IgnoredAny>()? {}
                    Ok(DateParts(None))
                }
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(DateParts(None))
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(DateParts(None))
            }
        }
        deserializer.deserialize_any(DatePartsVisitor)
    }
}

impl<'de> Deserialize<'de> for MaybeDate {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(field_identifier, rename_all = "kebab-case")]
        enum DateType<'a> {
            DateParts,
            Season,
            Circa,
            Literal,
            Raw,
            Year,
            Edtf,
            #[serde(borrow, deserialize_with = "cow_str::deserialize_cow_str")]
            Unknown(Cow<'a, str>),
        }

        struct DateVisitor;

        impl<'de> Visitor<'de> for DateVisitor {
            type Value = MaybeDate;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a date")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                if value.trim().is_empty() {
                    Ok(MaybeDate(None))
                } else {
                    Ok(MaybeDate(Some(DateOrRange::parse_raw(value))))
                }
            }

            fn visit_string<E>(self, value: String) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                self.visit_str(&value)
            }

            fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
                if value >= i64::from(i32::MIN) && value <= i64::from(i32::MAX) {
                    Ok(MaybeDate(Some(DateOrRange::Single(Date::new(
                        value as i32,
                        0,
                        0,
                    )))))
                } else {
                    Ok(MaybeDate(None))
                }
            }

            fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
                if value <= u64::from(i32::MAX as u32) {
                    Ok(MaybeDate(Some(DateOrRange::Single(Date::new(
                        value as i32,
                        0,
                        0,
                    )))))
                } else {
                    Ok(MaybeDate(None))
                }
            }

            fn visit_f64<E>(self, _value: f64) -> Result<Self::Value, E> {
                Ok(MaybeDate(None))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(MaybeDate(None))
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(MaybeDate(None))
            }

            fn visit_bool<E>(self, _value: bool) -> Result<Self::Value, E> {
                Ok(MaybeDate(None))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(MaybeDate(None))
            }

            fn visit_map<V>(self, mut map: V) -> Result<Self::Value, V::Error>
            where
                V: MapAccess<'de>,
            {
                let mut found = None;
                let mut found_season: Option<NumberLike> = None;
                let mut found_circa: Option<bool> = None;
                while let Some(key) = map.next_key()? {
                    match key {
                        DateType::Raw => {
                            if let LenientString(Some(v)) = map.next_value()? {
                                if found.is_none() {
                                    found = Some(DateOrRange::parse_raw(&v));
                                }
                            }
                        }
                        DateType::Literal => {
                            if let LenientString(Some(v)) = map.next_value()? {
                                found = Some(DateOrRange::Literal {
                                    literal: v.into(),
                                    circa: false,
                                });
                            }
                        }
                        DateType::DateParts => {
                            let dp: DateParts = match map.next_value() {
                                Ok(dp) => dp,
                                Err(e) => {
                                    log::warn!("failed to parse date-parts: {:?}", e);
                                    continue;
                                }
                            };
                            if dp.0.is_some() {
                                found = dp.0;
                            }
                        }
                        DateType::Edtf => {
                            if let LenientString(Some(v)) = map.next_value()? {
                                if found.is_none() && !v.trim().is_empty() {
                                    found = Some(DateOrRange::parse_raw(&v));
                                }
                            }
                        }
                        DateType::Season => {
                            if let LenientNumberLike(Some(s)) = map.next_value()? {
                                found_season = Some(s);
                            }
                        }
                        DateType::Circa => {
                            if let LenientRelaxedBool(Some(circa)) = map.next_value()? {
                                found_circa = Some(circa);
                            }
                        }
                        DateType::Year => {
                            if let DateInt(Some(year)) = map.next_value()? {
                                let date = Date {
                                    year,
                                    month: 0,
                                    day: 0,
                                    circa: false,
                                };
                                found = Some(DateOrRange::Single(date));
                            }
                        }
                        DateType::Unknown(k) => {
                            log::warn!("unknown date variable key: {}", k);
                            let _: IgnoredAny = map.next_value()?;
                        }
                    }
                }
                Ok(found
                    .map(|mut found| {
                        if let Some(season) = found_season {
                            if let DateOrRange::Single(ref mut date) = found {
                                if !date.has_day() && !date.has_month() {
                                    if let Ok(unsigned) = season.to_number() {
                                        let normalized_season = match unsigned {
                                            1..=4 => Some(unsigned),
                                            13..=16 => Some(unsigned - 12),
                                            17..=20 => Some(unsigned - 16),
                                            21..=24 => Some(unsigned - 20),
                                            _ => None,
                                        };
                                        if let Some(s) = normalized_season {
                                            date.month = s + 12;
                                        }
                                    }
                                }
                            }
                        }
                        if let Some(circa) = found_circa {
                            found.set_circa(circa);
                        }
                        MaybeDate(Some(found))
                    })
                    .unwrap_or(MaybeDate(None)))
            }
        }

        deserializer.deserialize_any(DateVisitor)
    }
}
