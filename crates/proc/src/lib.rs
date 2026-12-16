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
use std::collections::HashSet;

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
pub mod store;
mod tree;
mod walker;

pub use crate::cluster::built_cluster_before_output;
pub use crate::db::bib_item_preview;
pub use crate::db::safe_default;
pub use crate::sort::BibNumber;
pub use crate::store::IrStore;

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

use fnv::FnvHashSet;

#[derive(Default, Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) struct VarBitSet([u64; 4]);

impl VarBitSet {
    #[inline]
    pub(crate) fn insert(&mut self, var: AnyVariable) {
        let (word, mask) = var.bit_index();
        self.0[word] |= mask;
    }

    #[inline]
    pub(crate) fn contains(&self, var: AnyVariable) -> bool {
        let (word, mask) = var.bit_index();
        (self.0[word] & mask) != 0
    }
}

#[derive(Default, Debug, PartialEq, Eq, Clone)]
pub struct IrState {
    /// This can be a set because macros are strictly non-recursive.
    /// So the same macro name anywhere above indicates attempted recursion.
    /// When you exit a frame, delete from the set.
    macro_stack: HashSet<SmartString>,
    pub name_override: NameOverrider,
    suppressed_bits: VarBitSet,
    suppressed: FnvHashSet<AnyVariable>,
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
                let any = AnyVariable::Name(var);
                self.suppressed_bits.insert(any);
                self.suppressed.insert(any);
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
                let any = AnyVariable::Date(var);
                self.suppressed_bits.insert(any);
                self.suppressed.insert(any);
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
                let any = AnyVariable::Ordinary(var);
                self.suppressed_bits.insert(any);
                self.suppressed.insert(any);
                if var == Variable::Title {
                    let short = AnyVariable::Ordinary(Variable::TitleShort);
                    self.suppressed_bits.insert(short);
                    self.suppressed.insert(short);
                } else if var == Variable::TitleShort {
                    let title = AnyVariable::Ordinary(Variable::Title);
                    self.suppressed_bits.insert(title);
                    self.suppressed.insert(title);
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
                let any = AnyVariable::Number(var);
                self.suppressed_bits.insert(any);
                self.suppressed.insert(any);
            }
            f(self)
        }
    }

    #[inline]
    pub fn is_suppressed_name(&self, var: NameVariable) -> bool {
        self.suppressed_bits.contains(AnyVariable::Name(var))
    }

    #[inline]
    pub fn is_suppressed_ordinary(&self, var: Variable) -> bool {
        self.suppressed_bits.contains(AnyVariable::Ordinary(var))
    }

    #[inline]
    pub fn is_suppressed_num(&self, var: NumberVariable) -> bool {
        self.suppressed_bits.contains(AnyVariable::Number(var))
    }

    #[inline]
    pub fn is_suppressed_date(&self, var: DateVariable) -> bool {
        self.suppressed_bits.contains(AnyVariable::Date(var))
    }

    pub(crate) fn is_strip_periods(&self) -> bool {
        self.strip_periods_depth > 0
    }

    pub(crate) fn suppressed_set(&self) -> &FnvHashSet<AnyVariable> {
        &self.suppressed
    }

    pub(crate) fn extend_suppressed(&mut self, vars: &[AnyVariable]) {
        for &v in vars {
            self.suppressed_bits.insert(v);
        }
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
        if self.macro_stack.contains(macro_name) {
            log::error!(
                "macro recursion: {} called from within itself; rendering nothing",
                macro_name
            );
            return false;
        }
        self.macro_stack.insert(macro_name.clone());
        // The macro body is not lexically inside the `<substitute>` that called it.
        self.macro_scopes
            .push(std::mem::replace(&mut self.name_override.direct_in_substitute, false));
        true
    }

    pub fn pop_macro(&mut self, macro_name: &SmartString) {
        self.macro_stack.remove(macro_name);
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
    fn var_bitset_delegates_to_any_variable_bit_index_and_matches_suppressed_set() {
        let vars = [
            AnyVariable::Ordinary(Variable::Title),
            AnyVariable::Ordinary(Variable::TitleShort),
            AnyVariable::Ordinary(Variable::ContainerTitle),
            AnyVariable::Ordinary(Variable::ContainerTitleShort),
            AnyVariable::Ordinary(Variable::JournalAbbreviation),
            AnyVariable::Ordinary(Variable::CitationLabel),
            AnyVariable::Ordinary(Variable::URL),
            AnyVariable::Ordinary(Variable::DOI),
            AnyVariable::Ordinary(Variable::Language),
            AnyVariable::Ordinary(Variable::Jurisdiction),
            AnyVariable::Ordinary(Variable::Country),
            AnyVariable::Ordinary(Variable::CourtClass),
            AnyVariable::Ordinary(Variable::YearSuffix),
            AnyVariable::Ordinary(Variable::Authority),
            AnyVariable::Number(NumberVariable::Locator),
            AnyVariable::Number(NumberVariable::LocatorExtra),
            AnyVariable::Number(NumberVariable::FirstReferenceNoteNumber),
            AnyVariable::Number(NumberVariable::CitationNumber),
            AnyVariable::Number(NumberVariable::Page),
            AnyVariable::Number(NumberVariable::PageFirst),
            AnyVariable::Number(NumberVariable::Volume),
            AnyVariable::Number(NumberVariable::Issue),
            AnyVariable::Number(NumberVariable::Number),
            AnyVariable::Number(NumberVariable::Edition),
            AnyVariable::Number(NumberVariable::ChapterNumber),
            AnyVariable::Number(NumberVariable::CollectionNumber),
            AnyVariable::Number(NumberVariable::NumberOfPages),
            AnyVariable::Number(NumberVariable::NumberOfVolumes),
            AnyVariable::Name(NameVariable::Author),
            AnyVariable::Name(NameVariable::Editor),
            AnyVariable::Name(NameVariable::Translator),
            AnyVariable::Name(NameVariable::Director),
            AnyVariable::Name(NameVariable::Composer),
            AnyVariable::Name(NameVariable::Dummy),
            AnyVariable::Date(DateVariable::Issued),
            AnyVariable::Date(DateVariable::Accessed),
            AnyVariable::Date(DateVariable::OriginalDate),
            AnyVariable::Date(DateVariable::EventDate),
        ];

        let mut bits = VarBitSet::default();
        let mut set = FnvHashSet::default();
        for (idx, &v) in vars.iter().enumerate() {
            let (word, mask) = v.bit_index();
            assert!(word < 4, "bit_index word out of range for {:?}", v);
            assert_eq!(mask.count_ones(), 1, "bit_index mask must be single bit for {:?}", v);
            assert!(!bits.contains(v));
            if idx % 2 == 0 {
                bits.insert(v);
                set.insert(v);
            }
        }
        for &v in &vars {
            assert_eq!(bits.contains(v), set.contains(&v));
        }

        let mut state = IrState::new();
        state.name_override.in_substitute = true;
        let _: Option<()> = state.maybe_suppress(Variable::Title, |_| Some(()));
        assert!(state.is_suppressed_ordinary(Variable::Title));
        assert!(state.is_suppressed_ordinary(Variable::TitleShort));
        assert!(state.suppressed_set().contains(&AnyVariable::Ordinary(Variable::Title)));
        assert!(state.suppressed_set().contains(&AnyVariable::Ordinary(Variable::TitleShort)));
        state.extend_suppressed(&[
            AnyVariable::Number(NumberVariable::Volume),
            AnyVariable::Date(DateVariable::Issued),
            AnyVariable::Name(NameVariable::Author),
        ]);
        assert!(state.is_suppressed_num(NumberVariable::Volume));
        assert!(state.is_suppressed_date(DateVariable::Issued));
        assert!(state.is_suppressed_name(NameVariable::Author));
    }
}
