//! Writes `crates/unicode/src/tables.rs`: the data that citeproc_unicode used to
//! take from ICU4X and unicode-segmentation, as plain static arrays.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

use icu_casemap::options::{LeadingAdjustment, TitlecaseOptions};
use icu_casemap::CaseMapper;
use icu_collator::provider::*;
use icu_locale::LanguageIdentifier;
use icu_properties::props::{GeneralCategory, GeneralCategoryGroup};
use icu_properties::CodePointMapData;
use icu_provider::prelude::*;
use icu_provider::prelude::yoke;

mod greek {
    include!(concat!(
        env!("HOME"),
        "/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/icu_casemap-2.4.0/src/greek_to_me/data.rs"
    ));
}

struct Ids;
mod ids {
    use icu_collator_data::*;
    pub mod icu {
        pub use icu_collator as collator;
        pub use icu_collections as collections;
    }
    make_provider!(super::Ids);
    impl_collation_tailoring_v1!(super::Ids, ITER);
    impl_collation_diacritics_v1!(super::Ids, ITER);
    impl_collation_metadata_v1!(super::Ids, ITER);
    impl_collation_reordering_v1!(super::Ids, ITER);
}

const CODE_POINTS: u32 = 0x110000;

/// Three-level tables: `DATA[MID[top[c >> 12] * 64 + (c >> 6 & 63)] * 64 + (c & 63)]`.
/// The two lower levels are shared by every table.
#[derive(Default)]
struct Tries {
    data: Vec<u32>,
    mid: Vec<u16>,
    data_blocks: HashMap<Vec<u32>, u16>,
    mid_blocks: HashMap<Vec<u16>, u16>,
}

impl Tries {
    fn add(&mut self, get: impl Fn(u32) -> u32) -> Vec<u16> {
        let mut top = Vec::new();
        for high in 0..CODE_POINTS >> 12 {
            let mut mids = Vec::new();
            for low in 0..64 {
                let start = high << 12 | low << 6;
                let block: Vec<u32> = (start..start + 64).map(&get).collect();
                let next = u16::try_from(self.data_blocks.len()).expect("data blocks");
                let index = *self.data_blocks.entry(block.clone()).or_insert_with(|| {
                    self.data.extend_from_slice(&block);
                    next
                });
                mids.push(index);
            }
            let next = u16::try_from(self.mid_blocks.len()).expect("mid blocks");
            let index = *self.mid_blocks.entry(mids.clone()).or_insert_with(|| {
                self.mid.extend_from_slice(&mids);
                next
            });
            top.push(index);
        }
        top
    }
}

struct Out(String);

impl Out {
    fn array<T: std::fmt::Display>(&mut self, name: &str, ty: &str, values: &[T]) {
        write!(self.0, "pub static {name}: [{ty}; {}] = [", values.len()).unwrap();
        for (i, v) in values.iter().enumerate() {
            if i % 16 == 0 {
                self.0.push('\n');
            }
            write!(self.0, "{v},").unwrap();
        }
        self.0.push_str("\n];\n");
    }
}

fn text(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        if c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ' {
            out.push(c);
        } else {
            write!(out, "\\u{{{:x}}}", c as u32).unwrap();
        }
    }
    out.push('"');
    out
}

/// The ids of a marker, each with its data.
fn load<M>() -> Vec<(String, String, &'static M::DataStruct)>
where
    M: DataMarker,
    Baked: DataProvider<M>,
    Ids: IterableDataProvider<M>,
    M::DataStruct: yoke::Yokeable<'static, Output = M::DataStruct>,
{
    let mut all = Vec::new();
    for id in <Ids as IterableDataProvider<M>>::iter_ids(&Ids).unwrap() {
        let response: DataResponse<M> = Baked
            .load(DataRequest { id: id.as_borrowed(), ..Default::default() })
            .unwrap();
        let data = response.payload.get_static().expect("baked data is static");
        all.push((id.locale.to_string(), id.marker_attributes.as_str().to_owned(), data));
    }
    all.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    all
}

/// Emits `NAME_IDS` (locale, attribute, index into `NAME`) and returns the distinct items.
fn index<T>(out: &mut Out, name: &str, all: &[(String, String, T)], render: impl Fn(&T) -> String) -> Vec<String> {
    let mut items: Vec<String> = Vec::new();
    let mut seen = HashMap::new();
    writeln!(out.0, "pub static {name}_IDS: [(&str, &str, u16); {}] = [", all.len()).unwrap();
    for (locale, attribute, data) in all {
        let item = render(data);
        let index = *seen.entry(item.clone()).or_insert_with(|| {
            items.push(item);
            items.len() - 1
        });
        writeln!(out.0, "({}, {}, {index}),", text(locale), text(attribute)).unwrap();
    }
    out.0.push_str("];\n");
    items
}

fn slice<T: std::fmt::Display>(values: impl Iterator<Item = T>) -> String {
    let mut out = String::from("&[");
    for v in values {
        write!(out, "{v},").unwrap();
    }
    out.push(']');
    out
}

fn collation_data(tries: &mut Tries, data: &CollationData<'_>) -> String {
    let top = tries.add(|c| data.trie.get32(c));
    format!(
        "CollationData {{ top: {}, ces: {}, ce32s: {}, contexts: {} }}",
        slice(top.into_iter()),
        slice(data.ces.iter()),
        slice(data.ce32s.iter()),
        slice(data.contexts.iter()),
    )
}

fn statics(out: &mut Out, name: &str, ty: &str, items: &[String]) {
    writeln!(out.0, "pub static {name}: [{ty}; {}] = [", items.len()).unwrap();
    for item in items {
        writeln!(out.0, "{item},").unwrap();
    }
    out.0.push_str("];\n");
}

fn collation(out: &mut Out, tries: &mut Tries) {
    let root: &CollationData = DataProvider::<CollationRootV1>::load(&Baked, Default::default())
        .unwrap()
        .payload
        .get_static()
        .unwrap();
    writeln!(out.0, "pub static ROOT: CollationData = {};", collation_data(tries, root)).unwrap();

    let jamo: &CollationJamo = DataProvider::<CollationJamoV1>::load(&Baked, Default::default())
        .unwrap()
        .payload
        .get_static()
        .unwrap();
    out.array("JAMO", "u32", &jamo.ce32s.iter().collect::<Vec<_>>());

    let special: &CollationSpecialPrimaries =
        DataProvider::<CollationSpecialPrimariesV1>::load(&Baked, Default::default())
            .unwrap()
            .payload
            .get_static()
            .unwrap();
    out.array("LAST_PRIMARIES", "u16", &special.last_primaries.iter().collect::<Vec<_>>());
    out.array("COMPRESSIBLE_BYTES", "u16", &special.compressible_bytes.iter().collect::<Vec<_>>());
    writeln!(out.0, "pub const NUMERIC_PRIMARY: u8 = {};", special.numeric_primary).unwrap();

    let tailorings = load::<CollationTailoringV1>();
    // `collation_data` adds to the tries, which dedupes equal tables again.
    let tries_cell = std::cell::RefCell::new(tries);
    let items = index(out, "TAILORING", &tailorings, |d| collation_data(&mut tries_cell.borrow_mut(), d));
    statics(out, "TAILORINGS", "CollationData", &items);

    let default: &CollationDiacritics =
        DataProvider::<CollationDiacriticsV1>::load(&Baked, Default::default())
            .unwrap()
            .payload
            .get_static()
            .unwrap();
    writeln!(out.0, "pub static ROOT_DIACRITICS: &[u16] = {};", slice(default.secondaries.iter())).unwrap();
    let items = index(out, "DIACRITICS", &load::<CollationDiacriticsV1>(), |d| slice(d.secondaries.iter()));
    statics(out, "DIACRITICS", "&[u16]", &items);

    let items = index(out, "METADATA", &load::<CollationMetadataV1>(), |d| d.bits.to_string());
    statics(out, "METADATA", "u32", &items);

    let items = index(out, "REORDERING", &load::<CollationReorderingV1>(), |d| {
        format!(
            "CollationReordering {{ min_high_no_reorder: {}, reorder_table: {}, reorder_ranges: {} }}",
            d.min_high_no_reorder,
            slice(d.reorder_table.iter()),
            slice(d.reorder_ranges.iter()),
        )
    });
    statics(out, "REORDERINGS", "CollationReordering", &items);
}

fn normalizer(out: &mut Out, tries: &mut Tries) {
    let data = icu_normalizer::provider::Baked::SINGLETON_NORMALIZER_NFD_DATA_V1;
    let tables = icu_normalizer::provider::Baked::SINGLETON_NORMALIZER_NFD_TABLES_V1;
    let top = tries.add(|c| data.trie.get32(c));
    out.array("NFD_TOP", "u16", &top);
    out.array("SCALARS16", "u16", &tables.scalars16.iter().collect::<Vec<_>>());
    let scalars: Vec<String> = tables
        .scalars24
        .iter()
        .map(|c: char| format!("'\\u{{{:x}}}'", c as u32))
        .collect();
    out.array("SCALARS32", "char", &scalars);
}

/// unicode-segmentation's own tables, whose module is private.
const SEGMENTATION: &str = include_str!(concat!(
    env!("HOME"),
    "/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/unicode-segmentation-1.13.3/src/tables.rs"
));

/// The code point of a `'\\u{..}'` literal.
fn code(s: &str) -> u32 {
    let hex = s.trim().trim_start_matches("'\\u{").trim_end_matches("}'");
    u32::from_str_radix(hex, 16).expect("a \\u escape")
}

/// The ranges `('\\u{..}', '\\u{..}')` of the table `name`.
fn pairs(name: &str) -> Vec<(u32, u32)> {
    let start = SEGMENTATION.find(&format!("const {name}:")).expect("table");
    let table = &SEGMENTATION[start..];
    let table = &table[..table.find("];").expect("end of table")];
    table
        .split('(')
        .skip(2)
        .filter_map(|entry| {
            let mut parts = entry.split(')').next()?.split(',');
            Some((code(parts.next()?), code(parts.next()?)))
        })
        .collect()
}

/// The ranges `('\u{..}', '\u{..}', CLASS)` of the table `name`.
fn ranges(name: &str) -> Vec<(u32, u32, &'static str)> {
    let start = SEGMENTATION.find(&format!("const {name}:")).expect("table");
    let table = &SEGMENTATION[start..];
    let table = &table[..table.find("];").expect("end of table")];
    table
        .split('(')
        .skip(2)
        .filter_map(|entry| {
            let mut parts = entry.split(')').next()?.split(',');
            let (low, high, class) = (parts.next()?, parts.next()?, parts.next()?);
            Some((code(low), code(high), class.trim()))
        })
        .collect()
}

/// `words::Category`, in the order of the variants there.
const WORD_CATEGORIES: [&str; 19] = [
    "WC_ALetter",
    "WC_Any",
    "WC_CR",
    "WC_Double_Quote",
    "WC_Extend",
    "WC_ExtendNumLet",
    "WC_Format",
    "WC_Hebrew_Letter",
    "WC_Katakana",
    "WC_LF",
    "WC_MidLetter",
    "WC_MidNum",
    "WC_MidNumLet",
    "WC_Newline",
    "WC_Numeric",
    "WC_Regional_Indicator",
    "WC_Single_Quote",
    "WC_WSegSpace",
    "WC_ZWJ",
];

/// Unicode properties of each code point, packed. See `props.rs`.
fn properties(out: &mut Out, tries: &mut Tries) {
    let category = CodePointMapData::<GeneralCategory>::new();
    const HEAD: GeneralCategoryGroup = GeneralCategoryGroup::Letter
        .union(GeneralCategoryGroup::Number)
        .union(GeneralCategoryGroup::Symbol)
        .union(GeneralCategoryGroup::PrivateUse);
    let mut values = vec![1u32; CODE_POINTS as usize]; // WC_Any
    for (low, high, class) in ranges("word_cat_table") {
        let class = WORD_CATEGORIES.iter().position(|c| *c == class).expect("word category") as u32;
        values[low as usize..=high as usize].fill(class);
    }
    for (low, high, class) in ranges("emoji_cat_table") {
        if class == "EC_Extended_Pictographic" {
            for v in &mut values[low as usize..=high as usize] {
                *v |= 1 << 8;
            }
        }
    }
    for (code, bits) in values.iter_mut().enumerate() {
        let gc = category.get32(code as u32);
        if GeneralCategoryGroup::Punctuation.contains(gc) {
            *bits |= 1 << 5;
        }
        if HEAD.contains(gc) {
            *bits |= 1 << 6;
        }
    }
    // unicode-segmentation's own `Alphabetic` and `N`, which it uses because its
    // Unicode version differs from that std's.
    for (low, high) in pairs("Alphabetic_table").into_iter().chain(pairs("N_table")) {
        for v in &mut values[low as usize..=high as usize] {
            *v |= 1 << 7;
        }
    }
    let top = tries.add(|c| values[c as usize]);
    out.array("PROPS_TOP", "u16", &top);
}

/// Case mappings, found by probing icu_casemap.
fn casemap(out: &mut Out, tries: &mut Tries) {
    let mapper = CaseMapper::new();
    let und = LanguageIdentifier::UNKNOWN;
    let lt: LanguageIdentifier = "lt".parse().unwrap();
    let mut options = TitlecaseOptions::default();
    options.leading_adjustment = Some(LeadingAdjustment::None);

    let mut strings: Vec<String> = Vec::new();
    let mut string_ids = HashMap::new();
    let mut records: Vec<[u32; 5]> = vec![[0; 5]];
    let mut record_ids = HashMap::from([([0u32; 5], 0u32)]);
    let mut values = Vec::with_capacity(CODE_POINTS as usize);

    for code in 0..CODE_POINTS {
        let Some(c) = char::from_u32(code) else {
            values.push(0);
            continue;
        };
        let s = c.to_string();
        let lower = |s: &str, l: &LanguageIdentifier| mapper.lowercase_to_string(s, l).into_owned();
        let upper = |s: &str, l: &LanguageIdentifier| mapper.uppercase_to_string(s, l).into_owned();

        // A mapping is a delta to one character, or an index into `CASE_STRINGS`.
        let mut mapping = |to: &str| -> u32 {
            let mut chars = to.chars();
            match (chars.next(), chars.next()) {
                (Some(d), None) => (d as i32 - code as i32) as u32 & 0x00FF_FFFF,
                _ => {
                    let id = *string_ids.entry(to.to_owned()).or_insert_with(|| {
                        strings.push(to.to_owned());
                        strings.len() - 1
                    });
                    1 << 24 | id as u32
                }
            }
        };
        let record = [
            mapping(&lower(&s, &und)),
            mapping(&upper(&s, &und)),
            mapping(&mapper.titlecase_segment_with_only_case_data_to_string(&s, &und, options)),
            mapping(&mapper.fold_string(&s)),
            mapping(&mapper.fold_turkic_string(&s)),
        ];
        let next = records.len() as u32;
        let id = *record_ids.entry(record).or_insert_with(|| {
            records.push(record);
            next
        });

        // Context properties, from what the context rules do with `c`.
        let final_sigma = |s: String| lower(&s, &und).ends_with('ς');
        let cased = final_sigma(format!("{c}Σ"));
        let ignorable = !cased && final_sigma(format!("A{c}Σ"));
        let above = lower(&format!("I{c}"), &lt).starts_with("i\u{307}");
        let other_accent = !above && lower(&format!("I{c}\u{301}"), &lt).starts_with("i\u{307}");
        let soft_dotted = upper(&format!("{c}\u{307}"), &lt) == upper(&s, &lt);
        let dot = if soft_dotted {
            1
        } else if above {
            2
        } else if other_accent {
            3
        } else {
            0
        };
        values.push(id | dot << 16 | u32::from(cased) << 18 | u32::from(ignorable) << 19);
    }
    let top = tries.add(|c| values[c as usize]);
    out.array("CASE_TOP", "u16", &top);
    writeln!(out.0, "pub static CASE_RECORDS: [[u32; 5]; {}] = [", records.len()).unwrap();
    for r in &records {
        writeln!(out.0, "[{},{},{},{},{}],", r[0], r[1], r[2], r[3], r[4]).unwrap();
    }
    out.0.push_str("];\n");
    let strings: Vec<String> = strings.iter().map(|s| text(s)).collect();
    out.array("CASE_STRINGS", "&str", &strings);

    out.array("GREEK_370", "u8", &greek::DATA_370);
    out.array("GREEK_1F00", "u8", &greek::DATA_1F00);
    let extras: BTreeMap<u32, u8> = (0..CODE_POINTS)
        .filter_map(char::from_u32)
        .filter_map(|c| Some((c as u32, greek::match_extras(c)?)))
        .collect();
    let extras: Vec<String> = extras.iter().map(|(c, v)| format!("('\\u{{{c:x}}}', {v})")).collect();
    out.array("GREEK_EXTRAS", "(char, u8)", &extras);
}

/// The data of ICU4X's locale fallback, for script priority.
fn fallback(out: &mut Out) {
    use icu_locale_fallback::provider::*;
    let likely = DataProvider::<LocaleLikelySubtagsLanguageV1>::load(&icu_locale_fallback::provider::Baked, Default::default())
        .unwrap()
        .payload;
    let likely = likely.get();
    let mut languages: Vec<String> = likely
        .language
        .iter_copied_values()
        .map(|(l, (s, r))| {
            format!("({}, {}, {})", text(l.try_into_tinystr().unwrap().as_str()), text(s.as_str()), text(r.as_str()))
        })
        .collect();
    languages.sort();
    out.array("LIKELY_LANGUAGE", "(&str, &str, &str)", &languages);
    let mut regions: Vec<(String, String, String)> = likely
        .language_region
        .iter_copied_values()
        .map(|(k, s)| {
            (
                k.0.try_into_tinystr().unwrap().as_str().to_owned(),
                k.1.try_into_tinystr().unwrap().as_str().to_owned(),
                s.as_str().to_owned(),
            )
        })
        .collect();
    regions.sort();
    let regions: Vec<String> = regions
        .iter()
        .map(|(l, r, s)| format!("({}, {}, {})", text(l), text(r), text(s)))
        .collect();
    out.array("LIKELY_LANGUAGE_REGION", "(&str, &str, &str)", &regions);
    let parents = DataProvider::<LocaleParentsV1>::load(&icu_locale_fallback::provider::Baked, Default::default())
        .unwrap()
        .payload;
    let mut all: Vec<String> = parents
        .get()
        .parents
        .iter_copied_values()
        .map(|(k, (l, s, r))| {
            format!(
                "({}, {}, {}, {})",
                text(std::str::from_utf8(k.as_bytes()).unwrap()),
                text(l.as_str()),
                text(s.as_ref().map_or("", |s| s.as_str())),
                text(r.as_ref().map_or("", |r| r.as_str())),
            )
        })
        .collect();
    all.sort();
    out.array("PARENTS", "(&str, &str, &str, &str)", &all);
}

fn main() {
    let mut out = Out(String::from(
        "// Generated by scripts/unidata. Do not edit.\n// Unicode and CLDR data, under the Unicode License v3, as ICU4X 2.4 bakes it.\n\n\
         use crate::coll::data::{CollationData, CollationReordering};\n\n",
    ));
    let mut tries = Tries::default();
    collation(&mut out, &mut tries);
    normalizer(&mut out, &mut tries);
    properties(&mut out, &mut tries);
    casemap(&mut out, &mut tries);
    fallback(&mut out);
    out.array("TRIE_MID", "u16", &tries.mid);
    out.array("TRIE_DATA", "u32", &tries.data);
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../crates/unicode/src/tables.rs");
    std::fs::write(path, &out.0).unwrap();
    println!(
        "{path}: {} bytes, {} data blocks, {} mid blocks",
        out.0.len(),
        tries.data_blocks.len(),
        tries.mid_blocks.len()
    );
}

