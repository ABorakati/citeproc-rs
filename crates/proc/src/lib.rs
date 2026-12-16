// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2018 Corporation for Digital Scholarship

#[macro_use]
extern crate log;

// #[macro_use]
extern crate citeproc_db;

use citeproc_io::output::OutputFormat;
use smallvec::SmallVec;

macro_rules! smart_format {
    ($lit:literal, $($expr:expr),*) => {
        {
            use std::fmt::Write;
            let mut smart = $crate::prelude::SmartString::new();
            write!(&mut smart, $lit, $($expr),*).expect("a formatting trait implementation returned an error");
            smart
        }
    }
}

mod choose;
mod citation_label;
mod cite_context;
mod cluster;
mod date;
pub mod db;
pub mod disamb;
mod element;
mod group;
mod helpers;
mod ir;
mod names;
mod number;
mod page_range;
mod ref_ir;
mod renderer;
mod sort;
mod tree;
mod walker;

pub use crate::cluster::built_cluster_before_output;
pub use crate::db::bib_item_preview;
pub use crate::db::safe_default;
pub use crate::sort::BibNumber;

pub(crate) mod prelude {
    pub(crate) trait AsRefOptStr {
        fn as_opt_str(&self) -> Option<&str>;
    }
    impl AsRefOptStr for Option<SmartString> {
        fn as_opt_str(&self) -> Option<&str> {
            self.as_ref().map(|x| x.as_str())
        }
    }
    impl<'a> AsRefOptStr for Option<&'a SmartString> {
        fn as_opt_str(&self) -> Option<&str> {
            self.as_ref().map(|x| x.as_str())
        }
    }
    pub use crate::ir::IrSum;
    pub type IrArena<O = Markup> = indextree::Arena<IrSum<O>>;
    pub use crate::cite_context::RenderContext;
    pub use crate::db::{ImplementationDetails, IrDatabase};
    pub use crate::renderer::GenericContext;
    pub(crate) use crate::tree::{IrTree, IrTreeMut, IrTreeRef};
    pub use crate::walker::{StyleWalker, WalkerFoldType};

    pub use citeproc_db::{CiteDatabase, CiteId, LocaleDatabase, StyleDatabase};
    pub use citeproc_io::output::markup::Markup;
    pub use citeproc_io::output::OutputFormat;
    pub use citeproc_io::IngestOptions;
    pub use citeproc_io::SmartString;
    pub use csl::CiteOrBib;
    pub use indextree::{Node, NodeId};

    pub use csl::{Affixes, DisplayMode, Element, Formatting, TextCase};

    pub use crate::cite_context::CiteContext;
    pub use crate::group::GroupVars;
    pub use crate::ir::*;
    pub use crate::ref_ir::*;

    pub(crate) type MarkupBuild = <Markup as OutputFormat>::Build;
    pub(crate) type MarkupOutput = <Markup as OutputFormat>::Output;
    pub(crate) use crate::disamb::{Disambiguation, EdgeData, RefContext};
    pub(crate) use crate::helpers::*;
    pub(crate) use crate::renderer::Renderer;
    pub(crate) use crate::{IrState, Proc};
    pub(crate) const CSL_STYLE_ERROR: &'static str =
        "[CSL STYLE ERROR: reference with no printed form.]";
    pub(crate) const CLUSTER_NO_PRINTED_FORM: &'static str = "[NO_PRINTED_FORM]";
}

use prelude::*;

#[cfg(test)]
mod test;

#[cfg(test)]
mod author_only_tests;

pub use self::ir::IR;

// TODO: function to walk the entire tree for a <text variable="year-suffix"> to work out which
// nodes are possibly disambiguate-able in year suffix mode and if such a node should be inserted
// at the end of the layout block before the suffix. (You would only insert an IR node, not in the
// actual style, to keep it immutable and plain-&borrow-thread-shareable).
// TODO: also to figure out which macros are needed
// TODO: juris-m module loading in advance? probably in advance.

// Levels 1-3 will also have to update the ConditionalDisamb's current render

pub(crate) trait Proc<'c, O, I>
where
    O: OutputFormat,
    I: OutputFormat,
{
    fn intermediate(
        &self,
        db: &dyn IrDatabase,
        state: &mut IrState,
        ctx: &CiteContext<'c, O, I>,
        arena: &mut IrArena<O>,
    ) -> NodeId;
}

use csl::{Affixes, DisplayMode, Formatting, Name, NameEtAl, NameLabelInput, Names};
use csl::{AnyVariable, DateVariable, NameAsSortOrder, NameVariable, NumberVariable, Variable};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum DidSupplyName {
    NameEl,
    SortKey,
    None,
}

#[derive(Debug, Eq, Clone, PartialEq)]
pub struct NamesInheritance {
    pub name: Name,
    // Name gets merged from context, starting from scratch
    // So if you supply <name/> at all, you start from context.
    did_supply_name: DidSupplyName,
    pub label: Option<NameLabelInput>,
    pub delimiter: Option<SmartString>,
    pub et_al: Option<NameEtAl>,
    pub formatting: Option<Formatting>,
    pub display: Option<DisplayMode>,
    pub affixes: Option<Affixes>,
    pub is_english: bool,
    pub locale: Option<csl::Atom>,
    pub and_symbol_term: Option<SmartString>,
    // CSL-M: institutions
    // pub with: Option<NameWith>,
    // CSL-M: institutions
    // pub institution: Option<Institution>,
}

use csl::SortKey;

impl NamesInheritance {
    fn override_with(&self, ctx_name: &Name, ctx_delim: &Option<SmartString>, other: Self) -> Self {
        NamesInheritance {
            // Name gets merged from context, starting from scratch
            // So if you supply <name/> at all, you start from context.
            name: match other.did_supply_name {
                DidSupplyName::NameEl => ctx_name.merge(&other.name),
                DidSupplyName::SortKey => self.name.merge(&other.name),
                DidSupplyName::None => self.name.clone(),
            },
            did_supply_name: DidSupplyName::NameEl,
            // The rest will just replace whatever's in the inheritance
            et_al: other.et_al.or_else(|| self.et_al.clone()),
            label: other.label.or_else(|| self.label.clone()),
            delimiter: other
                .delimiter
                .or_else(|| self.delimiter.clone())
                .or_else(|| ctx_delim.as_ref().map(|x| x.clone())),
            formatting: other.formatting.or(self.formatting),
            display: other.display.or(self.display),
            affixes: other.affixes.or_else(|| self.affixes.clone()),
            is_english: other.is_english || self.is_english,
            locale: other.locale.or_else(|| self.locale.clone()),
            and_symbol_term: other
                .and_symbol_term
                .or_else(|| self.and_symbol_term.clone()),
        }
    }
    fn from_names(ctx_name: &Name, ctx_delim: &Option<SmartString>, names: &Names) -> Self {
        NamesInheritance {
            name: ctx_name.merge(names.name.as_ref().unwrap_or(&Name::empty())),
            did_supply_name: if names.name.is_some() {
                DidSupplyName::NameEl
            } else {
                DidSupplyName::None
            },
            label: names.label.clone(),
            delimiter: names
                .delimiter
                .as_opt_str()
                .or(ctx_delim.as_opt_str())
                .map(Into::into),
            et_al: names.et_al.clone(),
            formatting: names.formatting,
            display: names.display,
            affixes: names.affixes.clone(),
            is_english: false,
            locale: None,
            and_symbol_term: None,
        }
    }
    fn from_sort_key(sort_key: &SortKey) -> Self {
        let name_el = Name {
            et_al_min: sort_key.names_min,
            et_al_subsequent_min: sort_key.names_min,
            et_al_use_first: sort_key.names_use_first,
            et_al_subsequent_use_first: sort_key.names_use_first,
            et_al_use_last: sort_key.names_use_last,
            name_as_sort_order: Some(NameAsSortOrder::All),
            ..Default::default()
        };
        NamesInheritance {
            name: name_el,
            did_supply_name: DidSupplyName::SortKey, // makes no difference
            delimiter: None,
            label: None,
            et_al: None,
            formatting: None,
            display: None,
            affixes: None,
            is_english: false,
            locale: None,
            and_symbol_term: None,
        }
    }
}

/// 256-bit inline `Copy` bitset over `AnyVariable`:
/// - word 0: `Variable` (62 variants, bits 0..62; bits 64+ overflow to word 3)
/// - word 1 low 32 bits: `NumberVariable` (27 variants, bits 0..27)
/// - word 1 high 32 bits: `NameVariable` (31 variants, bits 32..63)
/// - word 2: `DateVariable` (11 variants, bits 0..11)
#[derive(Default, Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) struct VarBitSet([u64; 4]);

static ALL_ORDINARY_VARS: [AnyVariable; 62] = [
    AnyVariable::Ordinary(Variable::JournalAbbreviation),
    AnyVariable::Ordinary(Variable::Abstract),
    AnyVariable::Ordinary(Variable::Annote),
    AnyVariable::Ordinary(Variable::Archive),
    AnyVariable::Ordinary(Variable::ArchiveLocation),
    AnyVariable::Ordinary(Variable::ArchivePlace),
    AnyVariable::Ordinary(Variable::Authority),
    AnyVariable::Ordinary(Variable::CitationLabel),
    AnyVariable::Ordinary(Variable::CollectionTitle),
    AnyVariable::Ordinary(Variable::CollectionTitleShort),
    AnyVariable::Ordinary(Variable::ContainerTitle),
    AnyVariable::Ordinary(Variable::ContainerTitleShort),
    AnyVariable::Ordinary(Variable::Dimensions),
    AnyVariable::Ordinary(Variable::DOI),
    AnyVariable::Ordinary(Variable::Event),
    AnyVariable::Ordinary(Variable::EventPlace),
    AnyVariable::Ordinary(Variable::Genre),
    AnyVariable::Ordinary(Variable::ISBN),
    AnyVariable::Ordinary(Variable::ISSN),
    AnyVariable::Ordinary(Variable::Jurisdiction),
    AnyVariable::Ordinary(Variable::Keyword),
    AnyVariable::Ordinary(Variable::Medium),
    AnyVariable::Ordinary(Variable::Note),
    AnyVariable::Ordinary(Variable::OriginalPublisher),
    AnyVariable::Ordinary(Variable::OriginalPublisherPlace),
    AnyVariable::Ordinary(Variable::OriginalTitle),
    AnyVariable::Ordinary(Variable::PMCID),
    AnyVariable::Ordinary(Variable::PMID),
    AnyVariable::Ordinary(Variable::Publisher),
    AnyVariable::Ordinary(Variable::PublisherPlace),
    AnyVariable::Ordinary(Variable::References),
    AnyVariable::Ordinary(Variable::ReviewedTitle),
    AnyVariable::Ordinary(Variable::Scale),
    AnyVariable::Ordinary(Variable::Source),
    AnyVariable::Ordinary(Variable::Status),
    AnyVariable::Ordinary(Variable::Title),
    AnyVariable::Ordinary(Variable::TitleShort),
    AnyVariable::Ordinary(Variable::URL),
    AnyVariable::Ordinary(Variable::YearSuffix),
    AnyVariable::Ordinary(Variable::CitationKey),
    AnyVariable::Ordinary(Variable::EventTitle),
    AnyVariable::Ordinary(Variable::PartTitle),
    AnyVariable::Ordinary(Variable::ReviewedGenre),
    AnyVariable::Ordinary(Variable::ArchiveCollection),
    AnyVariable::Ordinary(Variable::VolumeTitle),
    AnyVariable::Ordinary(Variable::VolumeTitleShort),
    AnyVariable::Ordinary(Variable::Hereinafter),
    AnyVariable::Ordinary(Variable::Committee),
    AnyVariable::Ordinary(Variable::DocumentName),
    AnyVariable::Ordinary(Variable::GazetteFlag),
    AnyVariable::Ordinary(Variable::AdminFlag),
    AnyVariable::Ordinary(Variable::Country),
    AnyVariable::Ordinary(Variable::CourtClass),
    AnyVariable::Ordinary(Variable::LanguageName),
    AnyVariable::Ordinary(Variable::LanguageNameOriginal),
    AnyVariable::Ordinary(Variable::LocatorRevision),
    AnyVariable::Ordinary(Variable::TitleMain),
    AnyVariable::Ordinary(Variable::TitleSub),
    AnyVariable::Ordinary(Variable::AltContainerTitle),
    AnyVariable::Ordinary(Variable::AltTitle),
    AnyVariable::Ordinary(Variable::License),
    AnyVariable::Ordinary(Variable::Language),
];

static ALL_NUMBER_VARS: [AnyVariable; 27] = [
    AnyVariable::Number(NumberVariable::ChapterNumber),
    AnyVariable::Number(NumberVariable::CollectionNumber),
    AnyVariable::Number(NumberVariable::Edition),
    AnyVariable::Number(NumberVariable::Issue),
    AnyVariable::Number(NumberVariable::Number),
    AnyVariable::Number(NumberVariable::NumberOfPages),
    AnyVariable::Number(NumberVariable::NumberOfVolumes),
    AnyVariable::Number(NumberVariable::Volume),
    AnyVariable::Number(NumberVariable::Locator),
    AnyVariable::Number(NumberVariable::Page),
    AnyVariable::Number(NumberVariable::PageFirst),
    AnyVariable::Number(NumberVariable::FirstReferenceNoteNumber),
    AnyVariable::Number(NumberVariable::FirstContainerReferenceNoteNumber),
    AnyVariable::Number(NumberVariable::CitationNumber),
    AnyVariable::Number(NumberVariable::CallNumber),
    AnyVariable::Number(NumberVariable::Division),
    AnyVariable::Number(NumberVariable::LocatorExtra),
    AnyVariable::Number(NumberVariable::Section),
    AnyVariable::Number(NumberVariable::Version),
    AnyVariable::Number(NumberVariable::PartNumber),
    AnyVariable::Number(NumberVariable::PrintingNumber),
    AnyVariable::Number(NumberVariable::SupplementNumber),
    AnyVariable::Number(NumberVariable::PublicationNumber),
    AnyVariable::Number(NumberVariable::Supplement),
    AnyVariable::Number(NumberVariable::Authority),
    AnyVariable::Number(NumberVariable::Part),
    AnyVariable::Number(NumberVariable::Printing),
];

static ALL_NAME_VARS: [AnyVariable; 31] = [
    AnyVariable::Name(NameVariable::Author),
    AnyVariable::Name(NameVariable::CollectionEditor),
    AnyVariable::Name(NameVariable::Composer),
    AnyVariable::Name(NameVariable::ContainerAuthor),
    AnyVariable::Name(NameVariable::Director),
    AnyVariable::Name(NameVariable::Editor),
    AnyVariable::Name(NameVariable::EditorialDirector),
    AnyVariable::Name(NameVariable::Illustrator),
    AnyVariable::Name(NameVariable::Interviewer),
    AnyVariable::Name(NameVariable::OriginalAuthor),
    AnyVariable::Name(NameVariable::Recipient),
    AnyVariable::Name(NameVariable::ReviewedAuthor),
    AnyVariable::Name(NameVariable::Translator),
    AnyVariable::Name(NameVariable::EditorTranslator),
    AnyVariable::Name(NameVariable::Authority),
    AnyVariable::Name(NameVariable::Dummy),
    AnyVariable::Name(NameVariable::Curator),
    AnyVariable::Name(NameVariable::ScriptWriter),
    AnyVariable::Name(NameVariable::Performer),
    AnyVariable::Name(NameVariable::Producer),
    AnyVariable::Name(NameVariable::ExecutiveProducer),
    AnyVariable::Name(NameVariable::Guest),
    AnyVariable::Name(NameVariable::Narrator),
    AnyVariable::Name(NameVariable::Chair),
    AnyVariable::Name(NameVariable::Compiler),
    AnyVariable::Name(NameVariable::Contributor),
    AnyVariable::Name(NameVariable::SeriesCreator),
    AnyVariable::Name(NameVariable::Organizer),
    AnyVariable::Name(NameVariable::Host),
    AnyVariable::Name(NameVariable::Commenter),
    AnyVariable::Name(NameVariable::AltTranslator),
];

static ALL_DATE_VARS: [AnyVariable; 11] = [
    AnyVariable::Date(DateVariable::Accessed),
    AnyVariable::Date(DateVariable::Container),
    AnyVariable::Date(DateVariable::EventDate),
    AnyVariable::Date(DateVariable::Issued),
    AnyVariable::Date(DateVariable::OriginalDate),
    AnyVariable::Date(DateVariable::Submitted),
    AnyVariable::Date(DateVariable::LocatorDate),
    AnyVariable::Date(DateVariable::PublicationDate),
    AnyVariable::Date(DateVariable::AvailableDate),
    AnyVariable::Date(DateVariable::AltIssued),
    AnyVariable::Date(DateVariable::AltEvent),
];

struct VarBitSetDiffIter {
    words: [u64; 4],
    word_idx: usize,
}

impl Iterator for VarBitSetDiffIter {
    type Item = &'static AnyVariable;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        while self.word_idx < 4 {
            let w = self.words[self.word_idx];
            if w != 0 {
                let bit = w.trailing_zeros() as usize;
                self.words[self.word_idx] = w & (w - 1);
                if let Some(var) = VarBitSet::from_word_bit(self.word_idx, bit) {
                    return Some(var);
                }
            } else {
                self.word_idx += 1;
            }
        }
        None
    }
}

impl VarBitSet {
    #[inline]
    pub(crate) fn slot(var: AnyVariable) -> (usize, u64) {
        var.bit_index()
    }

    #[inline]
    fn from_word_bit(word: usize, bit: usize) -> Option<&'static AnyVariable> {
        match word {
            0 => ALL_ORDINARY_VARS.get(bit),
            1 => {
                if bit < 32 {
                    ALL_NUMBER_VARS.get(bit)
                } else {
                    ALL_NAME_VARS.get(bit - 32)
                }
            }
            2 => ALL_DATE_VARS.get(bit),
            3 => ALL_ORDINARY_VARS.get(64 + bit),
            _ => None,
        }
    }

    #[inline]
    pub(crate) fn insert(&mut self, var: AnyVariable) -> bool {
        let (w, mask) = Self::slot(var);
        let prev = self.0[w];
        self.0[w] = prev | mask;
        (prev & mask) == 0
    }

    #[inline]
    pub(crate) fn contains(&self, var: &AnyVariable) -> bool {
        let (w, mask) = Self::slot(*var);
        (self.0[w] & mask) != 0
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        (self.0[0].count_ones()
            + self.0[1].count_ones()
            + self.0[2].count_ones()
            + self.0[3].count_ones()) as usize
    }

    #[inline]
    pub(crate) fn extend(&mut self, iter: impl IntoIterator<Item = AnyVariable>) {
        for var in iter {
            self.insert(var);
        }
    }

    #[inline]
    pub(crate) fn difference(&self, other: &Self) -> impl Iterator<Item = &'static AnyVariable> {
        VarBitSetDiffIter {
            words: [
                self.0[0] & !other.0[0],
                self.0[1] & !other.0[1],
                self.0[2] & !other.0[2],
                self.0[3] & !other.0[3],
            ],
            word_idx: 0,
        }
    }
}

impl core::iter::Extend<AnyVariable> for VarBitSet {
    #[inline]
    fn extend<T: IntoIterator<Item = AnyVariable>>(&mut self, iter: T) {
        VarBitSet::extend(self, iter);
    }
}

#[derive(Default, Debug, PartialEq, Eq, Clone)]
pub struct IrState {
    /// Stack of macros currently being expanded (macros are strictly non-recursive).
    /// Inline `SmallVec` eliminates `HashSet`'s SipHash seeding and heap allocations.
    macro_stack: SmallVec<[SmartString; 8]>,
    pub name_override: NameOverrider,
    suppressed: VarBitSet,
    pub disamb_count: u32,
    strip_periods_depth: u32,
    /// For each macro currently being expanded, the value of
    /// [`NameOverrider::direct_in_substitute`] at the call site, restored by [`IrState::pop_macro`].
    macro_scopes: Vec<bool>,
    /// A `<names>` element has been built. citeproc-js sets `term_predecessor` after every
    /// `<names>` once the session has made a `notSerious` append, which is true from the first
    /// rendered names on (`term_predecessor_name`, citeproc_commonjs.js:12130-12133), so a term
    /// after any `<names>`, even an empty one, is not capitalized as the first of an entry
    /// (:15530).
    pub names_seen: bool,
}

#[derive(Default, Debug, PartialEq, Eq, Clone)]
pub struct NameOverrider {
    name_override: Option<NamesInheritance>,
    pub in_substitute: bool,
    /// `true` while the nearest lexical container of the element being rendered is a
    /// `<substitute>` (not a macro definition called from one).
    ///
    /// citeproc-js adds an implicit `<name/>` to every `<names>` outside a `<substitute>`
    /// (`CSL.XmlJSON.prototype.addMissingNameNodes`, `isChildOfSubstitute`,
    /// citeproc_commonjs.js:1900-1965), so a childless `<names variable="..."/>` is a
    /// `CSL.SINGLETON` token only when it is written directly inside `<substitute>`. A macro
    /// expanded from a substitute always contains `CSL.START` names tokens.
    direct_in_substitute: bool,
    /// `true` while rendering an element that citeproc-js wraps in its own
    /// `<choose><if can_substitute>` guard: a direct child of `<substitute>`, or a leaf inside
    /// `<choose>` branches that are themselves direct children of `<substitute>`
    /// (`CSL.Util.substituteStart`/`substituteEnd` when `state.build.substitute_level` is 1,
    /// citeproc_commonjs.js:19675-19710, 19826-19830). `<group>` raises `substitute_level`
    /// (:10425) and a macro call is a `<group>`, so leaves inside them are not guarded.
    ///
    /// Once one guarded element renders, `state.tmp.can_substitute` is false and every
    /// following guarded element is skipped.
    substitute_guard: bool,
}

/// The part of [`NameOverrider`] that [`NameOverrider::replace_name_overrides_for_substitute`]
/// replaces, to be given back to [`NameOverrider::restore_name_overrides`].
#[derive(Debug, Clone)]
pub struct SavedNameOverrides {
    inheritance: Option<NamesInheritance>,
    direct_in_substitute: bool,
    substitute_guard: bool,
}

/// How a `<names>` inside `<substitute>` takes its options from the `<names>` around the
/// `<substitute>`.
enum SubstituteScope {
    /// A childless `<names variable="..."/>` written directly inside `<substitute>`.
    ///
    /// citeproc-js `CSL.NameOutput.prototype.reinit` (citeproc_commonjs.js:11871-11912) only
    /// swaps the variables: `this.names` stays the outer `<names>` token, so the outer
    /// formatting, affixes, delimiter, label, et-al, name and name parts are all used, and
    /// attributes written on the substitute `<names>` itself are never read.
    Reuse,
    /// A `<names>` with a `<name>` child, or one inside a macro called from the substitute.
    ///
    /// It is a `CSL.START` token, so `CSL.NameOutput.prototype.init` (:11810) points
    /// `this.names` at it and none of the outer `<names>` options apply, except the name parts:
    /// `CSL.Node["name-part"]` stores them in `state.build`, which is only reset when the
    /// outermost `<names>` ends (`CSL.Node.names` build, :14950-14960).
    Fresh,
    /// A directly nested `<names>` with children but without `<name>`.
    Inherit,
}

impl NameOverrider {
    fn substitute_scope(&self, own_names: &Names) -> SubstituteScope {
        if !self.direct_in_substitute || own_names.name.is_some() {
            SubstituteScope::Fresh
        } else if own_names.label.is_none()
            && own_names.et_al.is_none()
            && own_names.institution.is_none()
            && own_names.with.is_none()
            && own_names.substitute.is_none()
        {
            SubstituteScope::Reuse
        } else {
            SubstituteScope::Inherit
        }
    }

    pub fn inherited_names_options(
        &self,
        ctx_name: &Name,
        ctx_delim: &Option<SmartString>,
        own_names: &Names,
    ) -> NamesInheritance {
        let over = NamesInheritance::from_names(ctx_name, ctx_delim, own_names);
        match &self.name_override {
            None => over,
            Some(stacked) => match self.substitute_scope(own_names) {
                SubstituteScope::Reuse => stacked.override_with(
                    ctx_name,
                    ctx_delim,
                    NamesInheritance {
                        delimiter: None,
                        formatting: None,
                        display: None,
                        affixes: None,
                        ..over
                    },
                ),
                SubstituteScope::Fresh => {
                    let mut fresh = over;
                    // `display` is applied once, around the outer `<names>` and everything it
                    // substitutes (`render_nesting_level`, :19640-19672 and :19787-19824).
                    fresh.display = stacked.display;
                    fresh.name.name_part_family = fresh
                        .name
                        .name_part_family
                        .or_else(|| stacked.name.name_part_family.clone());
                    fresh.name.institution_family = fresh
                        .name
                        .institution_family
                        .or_else(|| stacked.name.institution_family.clone());
                    fresh.name.name_part_given = fresh
                        .name
                        .name_part_given
                        .or_else(|| stacked.name.name_part_given.clone());
                    fresh
                }
                SubstituteScope::Inherit => stacked.override_with(ctx_name, ctx_delim, over),
            },
        }
    }

    pub fn inherited_names_options_sort_key(
        &self,
        ctx_name: &Name,
        ctx_delim: &Option<SmartString>,
        sort_key: &SortKey,
    ) -> NamesInheritance {
        let mut over = NamesInheritance::from_sort_key(sort_key);
        match &self.name_override {
            None => {
                over.name = ctx_name.merge(&over.name);
                over.delimiter = over.delimiter.or_else(|| ctx_delim.clone());
                over
            }
            Some(stacked) => stacked.override_with(ctx_name, ctx_delim, over),
        }
    }

    pub fn replace_name_overrides_for_substitute(
        &mut self,
        inheritance: NamesInheritance,
    ) -> SavedNameOverrides {
        let saved = SavedNameOverrides {
            inheritance: std::mem::replace(&mut self.name_override, Some(inheritance)),
            direct_in_substitute: self.direct_in_substitute,
            substitute_guard: self.substitute_guard,
        };
        self.in_substitute = true;
        self.direct_in_substitute = true;
        self.substitute_guard = true;
        saved
    }

    pub fn restore_name_overrides(&mut self, saved: SavedNameOverrides) {
        if saved.inheritance.is_none() {
            self.in_substitute = false;
        }
        self.name_override = saved.inheritance;
        self.direct_in_substitute = saved.direct_in_substitute;
        self.substitute_guard = saved.substitute_guard;
    }

    /// Called by a sequence of elements before it renders them. Returns the value to give
    /// [`NameOverrider::leave_sequence`] and whether the sequence must stop after the first
    /// element that renders. That is the case for `<choose>` branch elements
    /// (`implicit_conditional == false`) that citeproc-js guards one by one while substituting.
    /// A `<group>` or macro call hides its children from the guard while it renders.
    pub(crate) fn enter_sequence(&mut self, implicit_conditional: bool) -> (bool, bool) {
        let saved = self.substitute_guard;
        if implicit_conditional {
            self.substitute_guard = false;
        }
        (saved, saved && !implicit_conditional)
    }

    pub(crate) fn leave_sequence(&mut self, saved_guard: bool) {
        self.substitute_guard = saved_guard;
    }

    pub(crate) fn is_plain(&self) -> bool {
        !self.in_substitute
            && self.name_override.is_none()
            && !self.direct_in_substitute
            && !self.substitute_guard
    }
}

impl IrState {
    pub fn maybe_suppress_name_vars(&mut self, vars: &[NameVariable]) {
        if self.name_override.in_substitute {
            for &var in vars {
                self.suppressed.insert(AnyVariable::Name(var));
            }
        }
    }

    pub fn maybe_suppress_date<T: Default>(
        &mut self,
        var: DateVariable,
        mut f: impl FnMut(&mut Self) -> T,
    ) -> T {
        if self.is_suppressed_date(var) {
            Default::default()
        } else {
            if self.name_override.in_substitute {
                self.suppressed.insert(AnyVariable::Date(var));
            }
            f(self)
        }
    }

    pub fn maybe_suppress<T>(
        &mut self,
        var: Variable,
        mut f: impl FnMut(&mut Self) -> Option<T>,
    ) -> Option<T> {
        if self.is_suppressed_ordinary(var) {
            None
        } else {
            if self.name_override.in_substitute {
                self.suppressed.insert(AnyVariable::Ordinary(var));
                if var == Variable::Title {
                    self.suppressed
                        .insert(AnyVariable::Ordinary(Variable::TitleShort));
                } else if var == Variable::TitleShort {
                    self.suppressed
                        .insert(AnyVariable::Ordinary(Variable::Title));
                }
            }
            f(self)
        }
    }

    pub fn maybe_suppress_num<T>(
        &mut self,
        var: NumberVariable,
        mut f: impl FnMut(&mut Self) -> Option<T>,
    ) -> Option<T> {
        if self.is_suppressed_num(var) {
            None
        } else {
            if self.name_override.in_substitute {
                self.suppressed.insert(AnyVariable::Number(var));
            }
            f(self)
        }
    }

    pub fn is_suppressed_name(&self, var: NameVariable) -> bool {
        self.suppressed.contains(&AnyVariable::Name(var))
    }

    pub fn is_suppressed_ordinary(&self, var: Variable) -> bool {
        self.suppressed.contains(&AnyVariable::Ordinary(var))
    }

    pub fn is_suppressed_num(&self, var: NumberVariable) -> bool {
        self.suppressed.contains(&AnyVariable::Number(var))
    }

    pub fn is_suppressed_date(&self, var: DateVariable) -> bool {
        self.suppressed.contains(&AnyVariable::Date(var))
    }

    pub(crate) fn is_strip_periods(&self) -> bool {
        self.strip_periods_depth > 0
    }

    pub(crate) fn suppressed_set(&self) -> &VarBitSet {
        &self.suppressed
    }

    pub(crate) fn extend_suppressed(&mut self, vars: &[AnyVariable]) {
        self.suppressed.extend(vars.iter().copied());
    }
}

impl IrState {
    pub fn new() -> Self {
        IrState::default()
    }

    /// Marks `macro_name` as being expanded. Returns `false` (and changes nothing) if the
    /// macro is already being expanded, i.e. the style is recursive. Callers must then render
    /// nothing for this macro and must not call [`IrState::pop_macro`].
    ///
    /// `csl` rejects recursive styles at parse time, so this is a last line of defence: it
    /// must not panic because `catch_unwind` is unavailable on wasm32.
    #[must_use]
    pub fn push_macro(&mut self, macro_name: &SmartString) -> bool {
        if self.macro_stack.iter().any(|m| m == macro_name) {
            log::error!(
                "macro recursion: {} called from within itself; rendering nothing",
                macro_name
            );
            return false;
        }
        self.macro_stack.push(macro_name.clone());
        // The macro body is not lexically inside the `<substitute>` that called it.
        self.macro_scopes
            .push(std::mem::replace(&mut self.name_override.direct_in_substitute, false));
        true
    }

    pub fn pop_macro(&mut self, macro_name: &SmartString) {
        if self.macro_stack.last().is_some_and(|m| m == macro_name) {
            self.macro_stack.pop();
        } else if let Some(pos) = self.macro_stack.iter().rposition(|m| m == macro_name) {
            self.macro_stack.remove(pos);
        }
        if let Some(direct_in_substitute) = self.macro_scopes.pop() {
            self.name_override.direct_in_substitute = direct_in_substitute;
        }
    }

    pub fn strip_periods(&self) -> bool {
        self.strip_periods_depth > 0
    }

    pub fn push_strip_periods(&mut self) {
        self.strip_periods_depth += 1;
    }

    pub fn pop_strip_periods(&mut self) {
        self.strip_periods_depth = self.strip_periods_depth.saturating_sub(1);
    }
}

#[cfg(test)]
mod macro_stack_tests {
    use super::*;

    #[test]
    fn push_macro_refuses_recursion_without_panicking() {
        let mut state = IrState::new();
        let a: SmartString = "a".into();
        let b: SmartString = "b".into();
        assert!(state.push_macro(&a));
        assert!(state.push_macro(&b));
        assert!(!state.push_macro(&a));
        assert!(!state.push_macro(&b));
        state.pop_macro(&b);
        assert!(state.push_macro(&b));
    }

    #[test]
    fn cross_crate_var_bit_index_parity() {
        use citeproc_io::{Date, DateOrRange, Name, NumberLike, Reference};
        use csl::{Atom, CslType};
        use strum::IntoEnumIterator;

        let mut set = VarBitSet::default();
        for v in Variable::iter() {
            let av = AnyVariable::Ordinary(v);
            let mut r = Reference::empty(Atom::from("r"), CslType::Book);
            r.ordinary.insert(v, "val".into());
            let (masks, non_empty) = r.present_var_masks();
            let (w, bit) = av.bit_index();
            assert_eq!(VarBitSet::slot(av), (w, bit));
            assert_eq!(
                VarBitSet::from_word_bit(w, bit.trailing_zeros() as usize),
                Some(&av)
            );
            assert_eq!(masks[w], bit);
            assert_eq!(non_empty, bit);
            assert!(set.insert(av));
        }
        for v in NumberVariable::iter() {
            let av = AnyVariable::Number(v);
            let mut r = Reference::empty(Atom::from("r"), CslType::Book);
            r.number.insert(v, NumberLike::Num(1));
            let (masks, _) = r.present_var_masks();
            let (w, bit) = av.bit_index();
            assert_eq!(VarBitSet::slot(av), (w, bit));
            assert_eq!(
                VarBitSet::from_word_bit(w, bit.trailing_zeros() as usize),
                Some(&av)
            );
            assert_eq!(masks[w], bit);
            assert!(set.insert(av));
        }
        for v in NameVariable::iter() {
            let av = AnyVariable::Name(v);
            let mut r = Reference::empty(Atom::from("r"), CslType::Book);
            r.name.insert(v, vec![Name::from_literal("Author")]);
            let (masks, _) = r.present_var_masks();
            let (w, bit) = av.bit_index();
            assert_eq!(VarBitSet::slot(av), (w, bit));
            assert_eq!(
                VarBitSet::from_word_bit(w, bit.trailing_zeros() as usize),
                Some(&av)
            );
            if v == NameVariable::Dummy {
                assert_eq!(masks, [0; 4]);
            } else {
                assert_eq!(masks[w], bit);
            }
            assert!(set.insert(av));
        }
        for v in DateVariable::iter() {
            let av = AnyVariable::Date(v);
            let mut r = Reference::empty(Atom::from("r"), CslType::Book);
            r.date.insert(v, DateOrRange::Single(Date::new(2020, 1, 1)));
            let (masks, _) = r.present_var_masks();
            let (w, bit) = av.bit_index();
            assert_eq!(VarBitSet::slot(av), (w, bit));
            assert_eq!(
                VarBitSet::from_word_bit(w, bit.trailing_zeros() as usize),
                Some(&av)
            );
            assert_eq!(masks[w], bit);
            assert!(set.insert(av));
        }
        let total =
            Variable::COUNT + NumberVariable::COUNT + NameVariable::COUNT + DateVariable::COUNT;
        assert_eq!(set.len(), total);
        let diff: Vec<AnyVariable> = set.difference(&VarBitSet::default()).copied().collect();
        assert_eq!(diff.len(), total);
    }
}
