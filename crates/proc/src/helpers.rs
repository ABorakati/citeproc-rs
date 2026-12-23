// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2018 Corporation for Digital Scholarship

use crate::prelude::*;

use citeproc_io::output::markup::Markup;

/// When a group or a macro call inside a group renders nothing and has not touched a variable
/// (`Plain`), citeproc-js forgets the variables the enclosing group tried before it: the closing
/// inner group copies its own `variable_attempt` (false) over its parent's
/// (citeproc_commonjs.js:10753-10755; every `cs:text macro` is wrapped in a group, :15343-15356).
/// `<group><text variable="page"/><text term="in"/><text macro="empty"/></group>` therefore
/// renders its term although `page` is missing.
fn resets_variable_attempt(
    el: &Element,
    overall: GroupVars,
    child: GroupVars,
    rendered: bool,
) -> bool {
    let is_group_or_macro = match el {
        Element::Group(_) => true,
        Element::Text(t) => matches!(t.source, csl::TextSource::Macro(_)),
        _ => false,
    };
    is_group_or_macro && !rendered && overall == GroupVars::Missing && child == GroupVars::Plain
}

/// Elements that leave an empty blob in the level of citeproc-js when they render nothing: a
/// `<text macro>` (its outer group), `<names>` (its level), and in a bibliography a top-level
/// element with `@display` (its `bib_first` wrapper level is opened at the start of the element,
/// `substituteStart`, citeproc_commonjs.js:19651).
pub(crate) fn leaves_empty_blob(el: &Element, in_bibliography: bool) -> bool {
    let display = match el {
        Element::Names(_) => return true,
        Element::Text(t) => {
            if matches!(t.source, csl::TextSource::Macro(_)) {
                return true;
            }
            t.display
        }
        Element::Number(n) => n.display,
        Element::Group(g) => g.display,
        Element::Date(d) => match &**d {
            csl::BodyDate::Indep(d) => d.display,
            csl::BodyDate::Local(d) => d.display,
        },
        Element::Label(_) | Element::Choose(_) => None,
    };
    in_bibliography && display.is_some()
}

pub fn sequence<'c, O, I>(
    db: &dyn IrDatabase,
    state: &mut IrState,
    ctx: &CiteContext<'c, O, I>,
    arena: &mut IrArena<O>,
    els: &[Element],
    implicit_conditional: bool,
    seq_template: Option<&dyn Fn() -> IrSeq>,
) -> NodeId
where
    O: OutputFormat,
    I: OutputFormat,
{
    if els.is_empty() {
        return arena.new_node((IR::Rendered(None), GroupVars::Plain));
    }

    let mut overall_gv = GroupVars::Plain;
    let mut dropped_gv = GroupVars::Plain;
    let mut self_node: Option<NodeId> = None;
    let mut orphan_leaf: Option<NodeId> = None;

    let saved_names_seen = state.names_seen;
    let (saved_guard, stop_after_first) = state.name_override.enter_sequence(implicit_conditional);
    let (mut head_blob, mut tail_blob) = (false, false);
    for (idx, el) in els.iter().enumerate() {
        let child = el.intermediate(db, state, ctx, arena);
        let (ref ch_ir, ch_gv) = *arena.get(child).unwrap().get();
        // we either append the child node to our node, or add it to the "dropped_gv" which means
        // that some element that did not render, but was Missing, may cause a group to hide
        // itself.
        //
        // We will not throw away Unresolved* nodes, because they could change in future, so it is
        // crucial that they stay in the tree so that disambiguation routines can search for them
        // and modify those nodes to have content (or remove the content, etc).
        //
        // Empty child nodes must be thrown out, because "did not render anything" is a property used by
        // e.g. <substitute> to decide whether to render something else, etc. Not rendering is
        // determined by collapsing a seq with no child nodes at all into IR::Rendered(None)
        //
        // keep this in sync with same bit in implementation of `ref_sequence` below
        let rendered = match ch_ir {
            IR::Rendered(None) if !ch_gv.is_unresolved() => {
                dropped_gv = dropped_gv.neighbour(ch_gv);
                if self_node.is_none()
                    && orphan_leaf.is_none()
                    && child.children(arena).next().is_none()
                {
                    orphan_leaf = Some(child);
                } else if child.children(arena).next().is_none() {
                    child.remove_subtree(arena);
                }
                false
            }
            _ => {
                let sn = *self_node.get_or_insert_with(|| {
                    orphan_leaf
                        .take()
                        .unwrap_or_else(|| arena.new_node((IR::Rendered(None), GroupVars::Plain)))
                });
                sn.append(child, arena);
                true
            }
        };
        if !rendered && leaves_empty_blob(el, ctx.in_bibliography) {
            head_blob |= idx == 0;
            tail_blob |= idx + 1 == els.len();
        }
        overall_gv = if resets_variable_attempt(el, overall_gv, ch_gv, rendered) {
            GroupVars::Plain
        } else {
            overall_gv.neighbour(ch_gv)
        };
        // Match citeproc-js (`CSL.Util.substituteStart`, citeproc_commonjs.js:19675-19710): the
        // elements of a `<choose>` branch inside `<substitute>` are guarded one by one, so
        // once one renders the rest are skipped.
        if rendered && stop_after_first {
            break;
        }
    }
    state.name_override.leave_sequence(saved_guard);

    let is_empty = self_node.is_none();
    let ir = if is_empty {
        IR::Rendered(None)
    } else {
        let mut seq = IrSeq {
            dropped_gv: if implicit_conditional {
                Some(dropped_gv)
            } else {
                None
            },
            ..if let Some(tmpl) = seq_template {
                tmpl()
            } else {
                Default::default()
            }
        };
        seq.layout_head_blob = seq.is_layout && head_blob;
        seq.layout_tail_blob = seq.is_layout && tail_blob;
        if !ctx.in_bibliography {
            seq.display = None;
        }
        IR::Seq(Box::new(seq))
    };

    let (set_ir, set_gv) = if implicit_conditional {
        overall_gv.implicit_conditional(ir, is_empty)
    } else {
        (ir, overall_gv)
    };
    if implicit_conditional
        && (matches!(set_ir, IR::Rendered(None)) || !set_gv.should_render_tree(true))
    {
        state.names_seen = saved_names_seen;
    }

    if let Some(sn) = self_node {
        let (self_ir, self_gv) = arena.get_mut(sn).unwrap().get_mut();
        *self_ir = set_ir;
        *self_gv = set_gv;
        sn
    } else if let Some(orphan) = orphan_leaf {
        let (self_ir, self_gv) = arena.get_mut(orphan).unwrap().get_mut();
        *self_ir = set_ir;
        *self_gv = set_gv;
        orphan
    } else {
        arena.new_node((set_ir, set_gv))
    }
}

pub fn ref_sequence<'c>(
    db: &dyn IrDatabase,
    state: &mut IrState,
    ctx: &RefContext<'c, Markup>,
    els: &[Element],
    implicit_conditional: bool,
    formatting: Option<Formatting>,
    seq_template: Option<&dyn Fn() -> RefIrSeq>,
) -> (RefIR, GroupVars) {
    let _fmt = &ctx.format;

    let mut contents = Vec::with_capacity(els.len());
    let mut overall_gv = GroupVars::new();
    let fmting = formatting.unwrap_or_default();

    let saved_names_seen = state.names_seen;
    let (saved_guard, stop_after_first) = state.name_override.enter_sequence(implicit_conditional);
    for el in els {
        let (ch_ir, ch_gv) = el.ref_ir(db, ctx, state, fmting);
        // keep this in sync with same bit in implementation of `sequence` above
        let rendered = match &ch_ir {
            RefIR::Edge(None) if !ch_gv.is_unresolved() => {
                // drop these, no need to keep dropped_gv as RefIR does not need to be mutated
                // later so storing overall_gv is sufficient to know if it needs to be output.
                false
            }
            _ => {
                contents.push(ch_ir);
                true
            }
        };
        overall_gv = if resets_variable_attempt(el, overall_gv, ch_gv, rendered) {
            GroupVars::Plain
        } else {
            overall_gv.neighbour(ch_gv)
        };
        if rendered && stop_after_first {
            break;
        }
    }
    state.name_override.leave_sequence(saved_guard);

    let (res_ir, res_gv) = if !contents.iter().any(|x| !matches!(x, RefIR::Edge(None))) {
        (RefIR::Edge(None), overall_gv)
    } else {
        let mut seq = if let Some(tmpl) = seq_template {
            tmpl()
        } else {
            Default::default()
        };
        seq.contents = contents;
        seq.formatting = formatting;
        if implicit_conditional {
            let is_empty = seq.contents.is_empty();
            overall_gv.implicit_conditional(RefIR::Seq(std::rc::Rc::new(seq)), is_empty)
        } else {
            (RefIR::Seq(std::rc::Rc::new(seq)), overall_gv)
        }
    };
    if implicit_conditional
        && (matches!(res_ir, RefIR::Edge(None)) || !res_gv.should_render_tree(true))
    {
        state.names_seen = saved_names_seen;
    }
    (res_ir, res_gv)
}

use csl::{FnvBuildHasher, FnvHashSet};
pub fn fnv_set_with_cap<T: std::hash::Hash + std::cmp::Eq>(cap: usize) -> FnvHashSet<T> {
    FnvHashSet::with_capacity_and_hasher(cap, FnvBuildHasher::default())
}

use csl::{StandardVariable, TextCase, TextElement, TextSource, Variable, VariableForm};
pub fn plain_text_element(v: Variable) -> TextElement {
    TextElement {
        source: TextSource::Variable(StandardVariable::Ordinary(v), VariableForm::Long),
        formatting: None,
        affixes: None,
        quotes: false,
        strip_periods: false,
        text_case: TextCase::None,
        display: None,
    }
}

/// Returns `true` if any reachable element in the style's citation, intext, or bibliography
/// layout explicitly renders `<text variable="year-suffix"/>`.
///
/// Per the CSL specification and `citeproc-js` (`state.opt.has_year_suffix`), when a style
/// explicitly renders `year-suffix`, implicit year-suffix attachment on `<date>` year parts
/// is disabled across the entire style (both citation and bibliography).
pub(crate) fn style_uses_explicit_year_suffix(style: &csl::Style) -> bool {
    fn elements_have_ys<'a>(
        els: &'a [csl::Element],
        style: &'a csl::Style,
        visited: &mut FnvHashSet<&'a str>,
    ) -> bool {
        for el in els {
            match el {
                csl::Element::Text(t) => match &t.source {
                    TextSource::Variable(StandardVariable::Ordinary(Variable::YearSuffix), _) => {
                        return true;
                    }
                    TextSource::Macro(name) => {
                        if visited.insert(name.as_str()) {
                            if let Some(m) = style.macros.get(name) {
                                if elements_have_ys(m, style, visited) {
                                    return true;
                                }
                            }
                        }
                    }
                    _ => {}
                },
                csl::Element::Group(g) => {
                    if elements_have_ys(&g.elements, style, visited) {
                        return true;
                    }
                }
                csl::Element::Choose(ch) => {
                    let csl::Choose(ref head, ref rest, ref last) = **ch;
                    if elements_have_ys(&head.1, style, visited) {
                        return true;
                    }
                    for b in rest {
                        if elements_have_ys(&b.1, style, visited) {
                            return true;
                        }
                    }
                    if elements_have_ys(&last.0, style, visited) {
                        return true;
                    }
                }
                csl::Element::Names(ns) => {
                    if let Some(ref subst) = ns.substitute {
                        if elements_have_ys(&subst.0, style, visited) {
                            return true;
                        }
                    }
                }
                _ => {}
            }
        }
        false
    }

    let mut visited = FnvHashSet::default();
    if elements_have_ys(&style.citation.layout.elements, style, &mut visited) {
        return true;
    }
    if let Some(ref intext) = style.intext {
        if elements_have_ys(&intext.layout.elements, style, &mut visited) {
            return true;
        }
    }
    if let Some(ref bib) = style.bibliography {
        if elements_have_ys(&bib.layout.elements, style, &mut visited) {
            return true;
        }
    }
    false
}

/// Unstable `#[feature(slice_group_by)]`: <https://github.com/rust-lang/rust/issues/80552>
///
/// Used under the MIT license from the implementation PR by Kerollmops
pub(crate) mod slice_group_by {
    use core::fmt;
    use core::iter::FusedIterator;
    use core::mem;

    /// An iterator over slice in (non-overlapping) chunks separated by a predicate.
    ///
    /// This struct is created by the [`group_by`] method on [slices].
    ///
    /// [`group_by`]: ../../std/primitive.slice.html#method.group_by
    /// [slices]: ../../std/primitive.slice.html
    // #[unstable(feature = "slice_group_by", issue = "80552")]
    pub struct GroupBy<'a, T: 'a, P> {
        slice: &'a [T],
        predicate: P,
    }

    // #[unstable(feature = "slice_group_by", issue = "80552")]
    impl<'a, T: 'a, P> GroupBy<'a, T, P> {
        pub(super) fn new(slice: &'a [T], predicate: P) -> Self {
            GroupBy { slice, predicate }
        }
    }

    // #[unstable(feature = "slice_group_by", issue = "80552")]
    impl<'a, T: 'a, P> Iterator for GroupBy<'a, T, P>
    where
        P: FnMut(&T, &T) -> bool,
    {
        type Item = &'a [T];

        #[inline]
        fn next(&mut self) -> Option<Self::Item> {
            if self.slice.is_empty() {
                None
            } else {
                let mut len = 1;
                let mut iter = self.slice.windows(2);
                while let Some([l, r]) = iter.next() {
                    if (self.predicate)(l, r) {
                        len += 1
                    } else {
                        break;
                    }
                }
                let (head, tail) = self.slice.split_at(len);
                self.slice = tail;
                Some(head)
            }
        }

        #[inline]
        fn size_hint(&self) -> (usize, Option<usize>) {
            if self.slice.is_empty() {
                (0, Some(0))
            } else {
                (1, Some(self.slice.len()))
            }
        }

        #[inline]
        fn last(mut self) -> Option<Self::Item> {
            self.next_back()
        }
    }

    // #[unstable(feature = "slice_group_by", issue = "80552")]
    impl<'a, T: 'a, P> DoubleEndedIterator for GroupBy<'a, T, P>
    where
        P: FnMut(&T, &T) -> bool,
    {
        #[inline]
        fn next_back(&mut self) -> Option<Self::Item> {
            if self.slice.is_empty() {
                None
            } else {
                let mut len = 1;
                let mut iter = self.slice.windows(2);
                while let Some([l, r]) = iter.next_back() {
                    if (self.predicate)(l, r) {
                        len += 1
                    } else {
                        break;
                    }
                }
                let (head, tail) = self.slice.split_at(self.slice.len() - len);
                self.slice = head;
                Some(tail)
            }
        }
    }

    // #[unstable(feature = "slice_group_by", issue = "80552")]
    impl<'a, T: 'a, P> FusedIterator for GroupBy<'a, T, P> where P: FnMut(&T, &T) -> bool {}

    // #[unstable(feature = "slice_group_by", issue = "80552")]
    impl<'a, T: 'a + fmt::Debug, P> fmt::Debug for GroupBy<'a, T, P> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("GroupBy")
                .field("slice", &self.slice)
                .finish()
        }
    }

    /// An iterator over slice in (non-overlapping) mutable chunks separated
    /// by a predicate.
    ///
    /// This struct is created by the [`group_by_mut`] method on [slices].
    ///
    /// [`group_by_mut`]: ../../std/primitive.slice.html#method.group_by_mut
    /// [slices]: ../../std/primitive.slice.html
    // #[unstable(feature = "slice_group_by", issue = "80552")]
    pub struct GroupByMut<'a, T: 'a, P> {
        slice: &'a mut [T],
        predicate: P,
    }

    // #[unstable(feature = "slice_group_by", issue = "80552")]
    impl<'a, T: 'a, P> GroupByMut<'a, T, P> {
        pub(super) fn new(slice: &'a mut [T], predicate: P) -> Self {
            GroupByMut { slice, predicate }
        }
    }

    // #[unstable(feature = "slice_group_by", issue = "80552")]
    impl<'a, T: 'a, P> Iterator for GroupByMut<'a, T, P>
    where
        P: FnMut(&T, &T) -> bool,
    {
        type Item = &'a mut [T];

        #[inline]
        fn next(&mut self) -> Option<Self::Item> {
            if self.slice.is_empty() {
                None
            } else {
                let mut len = 1;
                let mut iter = self.slice.windows(2);
                while let Some([l, r]) = iter.next() {
                    if (self.predicate)(l, r) {
                        len += 1
                    } else {
                        break;
                    }
                }
                let slice = mem::take(&mut self.slice);
                let (head, tail) = slice.split_at_mut(len);
                self.slice = tail;
                Some(head)
            }
        }

        #[inline]
        fn size_hint(&self) -> (usize, Option<usize>) {
            if self.slice.is_empty() {
                (0, Some(0))
            } else {
                (1, Some(self.slice.len()))
            }
        }

        #[inline]
        fn last(mut self) -> Option<Self::Item> {
            self.next_back()
        }
    }

    // #[unstable(feature = "slice_group_by", issue = "80552")]
    impl<'a, T: 'a, P> DoubleEndedIterator for GroupByMut<'a, T, P>
    where
        P: FnMut(&T, &T) -> bool,
    {
        #[inline]
        fn next_back(&mut self) -> Option<Self::Item> {
            if self.slice.is_empty() {
                None
            } else {
                let mut len = 1;
                let mut iter = self.slice.windows(2);
                while let Some([l, r]) = iter.next_back() {
                    if (self.predicate)(l, r) {
                        len += 1
                    } else {
                        break;
                    }
                }
                let slice = mem::take(&mut self.slice);
                let (head, tail) = slice.split_at_mut(slice.len() - len);
                self.slice = head;
                Some(tail)
            }
        }
    }

    // #[unstable(feature = "slice_group_by", issue = "80552")]
    impl<'a, T: 'a, P> FusedIterator for GroupByMut<'a, T, P> where P: FnMut(&T, &T) -> bool {}

    // #[unstable(feature = "slice_group_by", issue = "80552")]
    impl<'a, T: 'a + fmt::Debug, P> fmt::Debug for GroupByMut<'a, T, P> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("GroupByMut")
                .field("slice", &self.slice)
                .finish()
        }
    }

    /// Returns an iterator over the slice producing non-overlapping runs
    /// of elements using the predicate to separate them.
    ///
    /// The predicate is called on two elements following themselves,
    /// it means the predicate is called on `slice[0]` and `slice[1]`
    /// then on `slice[1]` and `slice[2]` and so on.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// let slice = &[1, 1, 1, 3, 3, 2, 2, 2];
    ///
    /// let mut iter = group_by(slice, |a, b| a == b);
    ///
    /// assert_eq!(iter.next(), Some(&[1, 1, 1][..]));
    /// assert_eq!(iter.next(), Some(&[3, 3][..]));
    /// assert_eq!(iter.next(), Some(&[2, 2, 2][..]));
    /// assert_eq!(iter.next(), None);
    /// ```
    ///
    /// This method can be used to extract the sorted subslices:
    ///
    /// ```ignore
    /// let slice = &[1, 1, 2, 3, 2, 3, 2, 3, 4];
    ///
    /// let mut iter = group_by(slice, |a, b| a <= b);
    ///
    /// assert_eq!(iter.next(), Some(&[1, 1, 2, 3][..]));
    /// assert_eq!(iter.next(), Some(&[2, 3][..]));
    /// assert_eq!(iter.next(), Some(&[2, 3, 4][..]));
    /// assert_eq!(iter.next(), None);
    /// ```
    // #[unstable(feature = "slice_group_by", issue = "80552")]
    #[inline]
    pub fn group_by<T, F>(slice: &[T], pred: F) -> GroupBy<'_, T, F>
    where
        F: FnMut(&T, &T) -> bool,
    {
        GroupBy::new(slice, pred)
    }

    /// Returns an iterator over the slice producing non-overlapping mutable
    /// runs of elements using the predicate to separate them.
    ///
    /// The predicate is called on two elements following themselves,
    /// it means the predicate is called on `slice[0]` and `slice[1]`
    /// then on `slice[1]` and `slice[2]` and so on.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// let slice = &mut [1, 1, 1, 3, 3, 2, 2, 2];
    ///
    /// let mut iter = group_by_mut(slice, |a, b| a == b);
    ///
    /// assert_eq!(iter.next(), Some(&mut [1, 1, 1][..]));
    /// assert_eq!(iter.next(), Some(&mut [3, 3][..]));
    /// assert_eq!(iter.next(), Some(&mut [2, 2, 2][..]));
    /// assert_eq!(iter.next(), None);
    /// ```
    ///
    /// This method can be used to extract the sorted subslices:
    ///
    /// ```ignore
    /// let slice = &mut [1, 1, 2, 3, 2, 3, 2, 3, 4];
    ///
    /// let mut iter = group_by_mut(slice, |a, b| a <= b);
    ///
    /// assert_eq!(iter.next(), Some(&mut [1, 1, 2, 3][..]));
    /// assert_eq!(iter.next(), Some(&mut [2, 3][..]));
    /// assert_eq!(iter.next(), Some(&mut [2, 3, 4][..]));
    /// assert_eq!(iter.next(), None);
    /// ```
    // #[unstable(feature = "slice_group_by", issue = "80552")]
    #[inline]
    pub fn group_by_mut<T, F>(slice: &mut [T], pred: F) -> GroupByMut<'_, T, F>
    where
        F: FnMut(&T, &T) -> bool,
    {
        GroupByMut::new(slice, pred)
    }
}
