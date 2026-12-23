// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2020 Corporation for Digital Scholarship

use crate::disamb::names::RefNameIR;
use crate::disamb::SharedNfa;
use crate::prelude::*;
use citeproc_io::output::LocalizedQuotes;
use csl::{Affixes, Formatting};
use std::rc::Rc;

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub enum RefIR {
    /// A piece of output that a cite can match in the final DFA.
    /// e.g.
    ///
    /// ```txt
    /// EdgeData::Output(r#"<span style="font-weight: bold;">"#)
    /// EdgeData::Output("Some title, <i>23/4/1969</i>")
    /// EdgeData::Locator
    /// ```
    Edge(Option<EdgeData>),

    /// When constructing RefIR, we know whether the names variables exist or not.
    /// So we don't have to handle 'substitute' any special way -- just drill down into the
    /// names element, apply its formatting, and end up with
    ///
    /// ```txt
    /// [
    ///     Edge("<whatever formatting>"),
    ///     // whatever the substitute element outputted
    ///     Edge("</whatever>")
    /// ]
    /// ```
    ///
    /// The Nfa represents all the edge streams that a Names block can output for one of its
    /// variables.
    Name(RefNameIR, SharedNfa),

    /// A non-string EdgeData can be surrounded by a Seq with other strings to apply its
    /// formatting. This will use `OutputFormat::stack_preorder() / ::stack_postorder()`.
    ///
    /// ```txt
    /// RefIR::Seq(vec![
    ///     EdgeData::Output("<i>"),
    ///     EdgeData::Locator,
    ///     EdgeData::Output("</i>"),
    /// ])
    /// ```
    Seq(Rc<RefIrSeq>),
    // Could use this to apply a FreeCond set to a reference to create a path through the
    // constructed NFA.
    // See the module level documentation for `disamb`.
    // Branch(Arc<Conditions>, Box<IR<O>>),
}

impl PartialEq for RefIR {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (RefIR::Edge(a), RefIR::Edge(b)) => a == b,
            (RefIR::Name(na, a), RefIR::Name(nb, b)) => na == nb && a == b,
            (RefIR::Seq(a), RefIR::Seq(b)) => std::ptr::eq(a.as_ref(), b.as_ref()) || a == b,
            _ => false,
        }
    }
}

impl Default for RefIR {
    fn default() -> Self {
        RefIR::Edge(None)
    }
}

pub(crate) const FLAG_HAS_EXPLICIT_YSH: u8 = 1 << 0;
pub(crate) const FLAG_HAS_PLAIN_YSH: u8 = 1 << 1;
pub(crate) const FLAG_HAS_EDGES: u8 = 1 << 2;

#[derive(Debug, Default, PartialEq, Clone)]
pub struct RefIrSeq {
    pub contents: Vec<RefIR>,
    pub formatting: Option<Formatting>,
    pub affixes: Option<Affixes>,
    pub delimiter: Option<SmartString>,
    pub quotes: Option<LocalizedQuotes>,
    pub text_case: TextCase,
    pub should_inherit_delim: bool,
    pub(crate) flags: u8,
}

impl RefIrSeq {
    #[inline]
    pub(crate) fn recompute_flags(&mut self) {
        let mut flags = 0u8;
        for item in &self.contents {
            flags |= item.flags();
        }
        self.flags = flags;
    }
}

impl RefIR {
    #[inline]
    pub(crate) fn seq(mut seq: RefIrSeq) -> Self {
        seq.recompute_flags();
        RefIR::Seq(Rc::new(seq))
    }

    #[inline]
    pub(crate) fn flags(&self) -> u8 {
        match self {
            RefIR::Edge(None) => 0,
            RefIR::Edge(Some(EdgeData::YearSuffixExplicit)) => {
                FLAG_HAS_EDGES | FLAG_HAS_EXPLICIT_YSH
            }
            RefIR::Edge(Some(EdgeData::YearSuffixPlain)) => FLAG_HAS_EDGES | FLAG_HAS_PLAIN_YSH,
            RefIR::Edge(Some(_)) => FLAG_HAS_EDGES,
            RefIR::Name(_, nfa) => {
                if nfa.is_empty() {
                    0
                } else {
                    FLAG_HAS_EDGES
                }
            }
            RefIR::Seq(seq) => seq.flags,
        }
    }

    #[inline]
    pub(crate) fn has_edges(&self) -> bool {
        (self.flags() & FLAG_HAS_EDGES) != 0
    }

    pub fn debug(&self, db: &dyn IrDatabase) -> String {
        match self {
            RefIR::Edge(Some(e)) => format!("{:?}", e),
            RefIR::Edge(None) => "None".into(),
            RefIR::Seq(seq) => {
                let mut s = String::new();
                s.push_str("[");
                let mut seen = false;
                for x in &seq.contents {
                    if seen {
                        s.push_str(",");
                    }
                    seen = true;
                    s.push_str(&x.debug(db));
                }
                s.push_str("]");
                s
            }
            RefIR::Name(rnir, _nfa) => format!("NameVariable::{:?}", rnir.variable),
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            RefIR::Edge(None) => true,
            RefIR::Seq(seq) => seq.contents.is_empty(),
            RefIR::Name(_rnir, nfa) => nfa.is_empty(),
            _ => false,
        }
    }

    pub(crate) fn keep_first_ysh(
        &mut self,
        ysh_explicit_edge: &EdgeData,
        ysh_plain_edge: &EdgeData,
        ysh_edge: &EdgeData,
    ) {
        let mut found_explicit = false;
        let mut saw_plain = false;
        self.visit_ysh_first_pass(
            ysh_explicit_edge,
            ysh_plain_edge,
            ysh_edge,
            &mut found_explicit,
            &mut saw_plain,
        );
        if saw_plain {
            let replacement = if found_explicit {
                None
            } else {
                Some(ysh_edge.clone())
            };
            self.visit_ysh(ysh_plain_edge, &mut |opt_e| {
                *opt_e = replacement.clone();
                true
            });
        }
    }

    fn contains_ysh(&self, ysh_explicit_edge: &EdgeData, ysh_plain_edge: &EdgeData) -> bool {
        match self {
            RefIR::Edge(Some(e)) => e == ysh_explicit_edge || e == ysh_plain_edge,
            RefIR::Edge(None) | RefIR::Name(_, _) => false,
            RefIR::Seq(seq) => seq
                .contents
                .iter()
                .any(|ch| ch.contains_ysh(ysh_explicit_edge, ysh_plain_edge)),
        }
    }

    fn contains_edge(&self, target: &EdgeData) -> bool {
        match self {
            RefIR::Edge(Some(e)) => e == target,
            RefIR::Edge(None) | RefIR::Name(_, _) => false,
            RefIR::Seq(seq) => seq.contents.iter().any(|ch| ch.contains_edge(target)),
        }
    }

    fn visit_ysh_first_pass(
        &mut self,
        ysh_explicit_edge: &EdgeData,
        ysh_plain_edge: &EdgeData,
        ysh_edge: &EdgeData,
        found_explicit: &mut bool,
        saw_plain: &mut bool,
    ) {
        match self {
            RefIR::Edge(ref mut opt_e) => {
                if let Some(e) = opt_e.as_ref() {
                    if e == ysh_explicit_edge {
                        if !*found_explicit {
                            *found_explicit = true;
                            *opt_e = Some(ysh_edge.clone());
                        } else {
                            *opt_e = None;
                        }
                    } else if e == ysh_plain_edge {
                        if *found_explicit || *saw_plain {
                            *opt_e = None;
                        } else {
                            *saw_plain = true;
                        }
                    }
                }
            }
            RefIR::Seq(seq) => {
                if (seq.flags & (FLAG_HAS_EXPLICIT_YSH | FLAG_HAS_PLAIN_YSH)) == 0 {
                    return;
                }
                let seq_mut = Rc::make_mut(seq);
                for ir in seq_mut.contents.iter_mut() {
                    ir.visit_ysh_first_pass(
                        ysh_explicit_edge,
                        ysh_plain_edge,
                        ysh_edge,
                        found_explicit,
                        saw_plain,
                    );
                }
                seq_mut.recompute_flags();
            }
            RefIR::Name(_, _) => {}
        }
    }

    pub(crate) fn visit_ysh<F>(&mut self, ysh_edge: &EdgeData, callback: &mut F) -> bool
    where
        F: FnMut(&mut Option<EdgeData>) -> bool,
    {
        match self {
            RefIR::Edge(ref mut opt_e) if opt_e.as_ref() == Some(ysh_edge) => callback(opt_e),
            RefIR::Seq(seq) => {
                if *ysh_edge == EdgeData::YearSuffixPlain {
                    if (seq.flags & FLAG_HAS_PLAIN_YSH) == 0 {
                        return false;
                    }
                } else if *ysh_edge == EdgeData::YearSuffixExplicit {
                    if (seq.flags & FLAG_HAS_EXPLICIT_YSH) == 0 {
                        return false;
                    }
                } else if !seq.contents.iter().any(|ch| ch.contains_edge(ysh_edge)) {
                    return false;
                }
                let seq_mut = Rc::make_mut(seq);
                for ir in seq_mut.contents.iter_mut() {
                    if ir.visit_ysh(ysh_edge, callback) {
                        seq_mut.recompute_flags();
                        return true;
                    }
                }
                false
            }
            _ => false,
        }
    }
}

// #[derive(Debug, Clone)]
// pub struct RefIrNameCounter {
//     name_irs: Vec<RefNameIR>,
// }
// impl RefIrNameCounter {
//     fn count(&self) -> u32 {
//         500
//     }
//     pub fn render_ref(&self, db: &dyn IrDatabase, ctx: &RefContext<'_, Markup>, stack: Formatting, piq: Option<bool>) -> (RefIR, GroupVars) {
//         let count = self.count();
//         let fmt = ctx.format;
//         let out = fmt.output_in_context(fmt.text_node(format!("{}", count), None), stack, piq);
//         let edge = db.edge(EdgeData::<Markup>::Output(out));
//         (RefIR::Edge(Some(edge)), GroupVars::Important)
//     }
// }
