// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2019 Corporation for Digital Scholarship

//! The flip-flop pass: `CSL.Util.FlipFlopper.processTags` (citeproc_commonjs.js:21628-21732) and
//! its `TagReg` / `Stack` (:21459-21526, :21528-21625) on the blob tree.
//!
//! citeproc-js resolves the tags of a field's text while it appends the string, against
//! `blob.alldecor`, the decorations of the blob and of its ancestors at that moment. The tree
//! here is built bottom-up, so the tags of an ingested leaf stay unresolved (`Decor::Tag`,
//! `Decor::TextQuote`, `Decor::NoDecor`, `Decor::NoCase`) until this pass walks the finished tree
//! and resolves each against the same chain of decorations.

use crate::output::queue::{format_name_value, Blob, Content, Decor, DecorScope};
use crate::output::FormatCmd;

type Pair = (&'static str, std::string::String);
/// A set of decorations as citeproc-js keeps them in `alldecor`.
type DecorSet = Vec<Pair>;

fn pairs(decorations: &[Decor]) -> DecorSet {
    decorations
        .iter()
        .map(|d| {
            let (n, v) = d.name_value();
            (n, v)
        })
        .collect()
}

fn format_cmd_for(attr: &str, value: &str) -> Option<FormatCmd> {
    use FormatCmd::*;
    Some(match (attr, value) {
        ("@font-style", "italic") => FontStyleItalic,
        ("@font-style", "oblique") => FontStyleOblique,
        ("@font-style", "normal") => FontStyleNormal,
        ("@font-weight", "bold") => FontWeightBold,
        ("@font-weight", "normal") => FontWeightNormal,
        ("@font-weight", "light") => FontWeightLight,
        ("@font-variant", "small-caps") => FontVariantSmallCaps,
        ("@font-variant", "normal") => FontVariantNormal,
        ("@vertical-align", "sup") => VerticalAlignmentSuperscript,
        ("@vertical-align", "sub") => VerticalAlignmentSubscript,
        ("@vertical-align", "baseline") => VerticalAlignmentBaseline,
        _ => return None,
    })
}

/// `_nestingData[tag]`: the attribute, the outer value, and the flip-flop of an enclosing value.
fn nesting_data(cmd: FormatCmd) -> Option<(&'static str, &'static str, fn(&str) -> Option<&'static str>)> {
    use FormatCmd::*;
    Some(match cmd {
        FontStyleItalic => ("@font-style", "italic", |v| match v {
            "italic" => Some("normal"),
            "normal" => Some("italic"),
            _ => None,
        }),
        FontWeightBold => ("@font-weight", "bold", |v| match v {
            "bold" => Some("normal"),
            "normal" => Some("bold"),
            _ => None,
        }),
        FontVariantSmallCaps => ("@font-variant", "small-caps", |v| match v {
            "small-caps" => Some("normal"),
            "normal" => Some("small-caps"),
            _ => None,
        }),
        VerticalAlignmentSuperscript => ("@vertical-align", "sup", |v| match v {
            "sub" | "sup" => Some("sup"),
            _ => None,
        }),
        VerticalAlignmentSubscript => ("@vertical-align", "sub", |v| match v {
            "sup" | "sub" => Some("sub"),
            _ => None,
        }),
        _ => return None,
    })
}

/// The value of the first decoration named `attr` in `[layout] ++ alldecor`, searched like
/// `TagReg.set` (:21461-21490): from the last set (the outermost ancestor) to the first (the
/// layout decorations), each set from its end.
fn find_decor(layout: &DecorSet, chain: &[DecorSet], attr: &str) -> Option<std::string::String> {
    for set in chain.iter().rev() {
        // The `normal` decorations of a `nodecor` span are in the `alldecor` of its blobs only,
        // `TagReg` looks at its own stack, where the span is `[@class, nodecor]` (:21461-21498).
        if is_nodecor_set(set) {
            continue;
        }
        for (n, v) in set.iter().rev() {
            if *n == attr {
                return Some(v.clone());
            }
        }
    }
    for (n, v) in layout.iter().rev() {
        if *n == attr {
            return Some(v.clone());
        }
    }
    None
}

fn is_nodecor_set(set: &DecorSet) -> bool {
    matches!(set.first(), Some(("@class", v)) if v == "nodecor")
}

fn has_pending_tags(blobs: &[Blob]) -> bool {
    for blob in blobs {
        if blob.decorations.iter().any(|d| {
            matches!(
                d,
                Decor::Tag(_) | Decor::TextQuote { .. } | Decor::NoDecor | Decor::NoCase
            )
        }) {
            return true;
        }
        if let Content::Blobs(ref children) = blob.content {
            if has_pending_tags(children) {
                return true;
            }
        }
    }
    false
}

/// Resolves the pending tags of every blob under `roots` against `layout`, the decorations
/// around the whole render (`layout_decorations`). Pending `NoCase` levels are removed.
pub fn resolve(roots: &mut Vec<Blob>, layout: &[Decor]) {
    if !has_pending_tags(roots) {
        return;
    }
    let layout = pairs(layout);
    let mut out = Vec::with_capacity(roots.len());
    for mut root in roots.drain(..) {
        if visit(&mut root, &[], &layout) {
            if let Content::Blobs(inner) = root.content {
                out.extend(inner);
                continue;
            }
            continue;
        }
        out.push(root);
    }
    *roots = out;
}

fn is_pending(d: &Decor) -> bool {
    matches!(
        d,
        Decor::Tag(_) | Decor::TextQuote { .. } | Decor::NoDecor | Decor::NoCase
    )
}

/// `chain` is `blob.alldecor` of the parent (parent's own set first, then its ancestors').
/// Returns whether the blob was a `nocase` span (to be replaced by its children).
fn visit(blob: &mut Blob, parent_chain: &[DecorSet], layout: &DecorSet) -> bool {
    let mut chain_for_children: Vec<DecorSet>;
    let pending = blob.decorations.first().map_or(false, is_pending);
    let mut was_nocase = false;
    if pending {
        // `newblob.alldecor = latest.alldecor.slice(); newblob.alldecor.push([decor])`
        let decor = blob.decorations[0].clone();
        was_nocase = decor == Decor::NoCase;
        let (resolved, set) = resolve_one(&decor, layout, parent_chain);
        blob.decorations = resolved;
        chain_for_children = parent_chain.to_vec();
        chain_for_children.push(set);
    } else if blob.scope != DecorScope::Descendants {
        // A wrapper `append(blob, token)` made around finished blobs, or a level they were
        // pushed into afterwards: the tags inside were resolved when they were appended, before
        // `Blob.push` could copy its decorations (JS:18646-18653).
        chain_for_children = parent_chain.to_vec();
    } else {
        // `blob.alldecor = [blob.decorations].concat(parent.alldecor)` (Blob.push)
        chain_for_children = Vec::with_capacity(parent_chain.len() + 1);
        chain_for_children.push(pairs(&blob.decorations));
        chain_for_children.extend(parent_chain.iter().cloned());
    }
    if let Content::Blobs(kids) = &mut blob.content {
        let mut flat: Vec<Blob> = Vec::with_capacity(kids.len());
        // The strings on both sides of a `nocase` span are one string in citeproc-js, which
        // blanks the tags (:21677-21680, 21707-21713).
        let mut join_next = false;
        let plain_text = |b: &Blob| {
            matches!(b.content, Content::Text(_))
                && b.decorations.is_empty()
                && b.prefix.is_empty()
                && b.suffix.is_empty()
                && b.lead.is_empty()
                && b.delimiter.is_empty()
                && b.num.is_none()
        };
        let push = |flat: &mut Vec<Blob>, b: Blob, join: bool| {
            if join && plain_text(&b) {
                if let Some(last) = flat.last_mut() {
                    if plain_text(last) {
                        if let (Content::Text(a), Content::Text(t)) = (&mut last.content, &b.content) {
                            a.push_str(t);
                            return;
                        }
                    }
                }
            }
            flat.push(b);
        };
        for mut kid in kids.drain(..) {
            let nocase = visit(&mut kid, &chain_for_children, layout);
            // A `nocase` span leaves no blob behind (:21700-21703).
            if nocase {
                if let Content::Blobs(inner) = kid.content {
                    for (n, b) in inner.into_iter().enumerate() {
                        push(&mut flat, b, n == 0);
                    }
                    join_next = true;
                    continue;
                }
            }
            push(&mut flat, kid, join_next);
            join_next = false;
        }
        *kids = flat;
    }
    was_nocase
}

fn resolve_one(decor: &Decor, layout: &DecorSet, chain: &[DecorSet]) -> (Vec<Decor>, DecorSet) {
    match decor {
        Decor::Tag(cmd) => {
            let Some((attr, outer, flip)) = nesting_data(*cmd) else {
                return (vec![Decor::Format(*cmd)], pairs(&[Decor::Format(*cmd)]));
            };
            let value = match find_decor(layout, chain, attr) {
                None => outer.to_string(),
                Some(v) => flip(&v).map_or(v, |x| x.to_string()),
            };
            let resolved = format_cmd_for(attr, &value).map_or(Decor::Format(*cmd), Decor::Format);
            let set = pairs(std::slice::from_ref(&resolved));
            (vec![resolved], set)
        }
        Decor::TextQuote { inner, localized } => {
            // `TagReg.set` (JS:21461-21498): the value of `@quotes` around the text flips
            // (`true` to `inner` and back, `false` to `true`); without one the tag takes the
            // form `outer` it was given.
            let outer = if *inner { "inner" } else { "true" };
            let value = match find_decor(layout, chain, "@quotes") {
                None => outer,
                Some(v) => match v.as_str() {
                    "true" => "inner",
                    "inner" => "true",
                    _ => "true",
                },
            };
            let resolved = Decor::Quotes {
                inner: value == "inner",
                localized: localized.clone(),
            };
            let set = pairs(std::slice::from_ref(&resolved));
            (vec![resolved], set)
        }
        Decor::NoDecor => {
            // :21542-21570: a `normal` for each of the font-weight, font-style and font-variant
            // decorations found in `[layout] ++ alldecor`, searched from the end.
            let mut seen: Vec<&'static str> = Vec::new();
            let mut decorations = Vec::new();
            let mut visit_set = |set: &DecorSet| {
                for (n, _) in set.iter().rev() {
                    if matches!(*n, "@font-weight" | "@font-style" | "@font-variant")
                        && !seen.contains(n)
                    {
                        if let Some(cmd) = format_cmd_for(n, "normal") {
                            decorations.push(Decor::Format(cmd));
                        }
                        seen.push(n);
                    }
                }
            };
            for set in chain.iter().rev() {
                visit_set(set);
            }
            visit_set(layout);
            let mut set: DecorSet = vec![("@class", "nodecor".to_string())];
            set.extend(pairs(&decorations));
            (decorations, set)
        }
        Decor::NoCase => (Vec::new(), Vec::new()),
        other => (vec![other.clone()], pairs(std::slice::from_ref(other))),
    }
}

/// Whether `cmd` names a `@font-*` decoration with an attribute (used by tests).
#[allow(dead_code)]
pub(crate) fn attr_of(cmd: FormatCmd) -> Option<&'static str> {
    format_name_value(cmd).map(|(n, _)| n)
}

/// Stateful nested parenthesis flip-flopper matching `citeproc-js`
/// `CSL.checkNestedBrace` (`src/load.js:250-280`).
///
/// Tracks open parenthesis nesting depth across sequential text segments
/// (e.g. layout/citation/item affixes in `class="note"` styles) and alternates:
/// - depth 0 -> `(`, depth 1 -> `[`, depth 2 -> `(`, ...
/// - matching `)` closes `]` at even positive depth and `)` at odd depth.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParenFlipFlopper {
    depth: usize,
}

impl ParenFlipFlopper {
    pub fn new() -> Self {
        Self { depth: 0 }
    }

    pub fn depth(&self) -> usize {
        self.depth
    }

    /// Flip-flop parentheses in `s` in-place based on current nesting depth,
    /// updating `self.depth`.
    pub fn update_in_place(&mut self, s: &mut crate::String) {
        if !s.contains('(') && !s.contains(')') {
            return;
        }
        let mut out = crate::String::new();
        for ch in s.chars() {
            match ch {
                '(' => {
                    if self.depth % 2 == 1 {
                        out.push('[');
                    } else {
                        out.push('(');
                    }
                    self.depth += 1;
                }
                ')' => {
                    if self.depth > 0 {
                        if self.depth % 2 == 0 {
                            out.push(']');
                        } else {
                            out.push(')');
                        }
                        self.depth -= 1;
                    } else {
                        out.push(')');
                    }
                }
                _ => out.push(ch),
            }
        }
        *s = out;
    }

    /// Return a new string with nested parentheses flip-flopped according to
    /// current nesting depth, updating `self.depth`.
    pub fn update(&mut self, s: &str) -> crate::String {
        let mut out: crate::String = s.into();
        self.update_in_place(&mut out);
        out
    }
}

/// Flip-flop nested parentheses across a blob tree (prefix, content, suffix, in document
/// order), leaving links untouched.
pub fn flip_flop_parens_blobs(blobs: &mut [Blob]) {
    let mut state = ParenFlipFlopper::new();
    parens_with_state(blobs, &mut state);
}

fn parens_with_state(blobs: &mut [Blob], state: &mut ParenFlipFlopper) {
    for blob in blobs {
        let is_link = blob.decorations.iter().any(|d| matches!(d, Decor::Link(_)));
        state.update_in_place(&mut blob.prefix);
        state.update_in_place(&mut blob.lead);
        match &mut blob.content {
            Content::Text(t) => {
                if !is_link {
                    state.update_in_place(t)
                }
            }
            Content::Blobs(kids) => parens_with_state(kids, state),
        }
        state.update_in_place(&mut blob.suffix);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_paren_flipflop_note_citations() {
        // From citeproc-js `affix_FlipflopParens.txt`
        let mut ff = ParenFlipFlopper::new();
        assert_eq!(
            ff.update("Comment. (Inside parens Smith, Stephen’s Book (2000); and Jones, John’s Book (2001), ending parens)."),
            "Comment. (Inside parens Smith, Stephen’s Book [2000]; and Jones, John’s Book [2001], ending parens)."
        );
        assert_eq!(ff.depth(), 0);

        // Unclosed outer paren still flips inner parens
        let mut ff2 = ParenFlipFlopper::new();
        assert_eq!(
            ff2.update("Comment. (Inside parens Smith, Stephen’s Book (2000); and Jones, John’s Book (2001), no ending parens."),
            "Comment. (Inside parens Smith, Stephen’s Book [2000]; and Jones, John’s Book [2001], no ending parens."
        );
        assert_eq!(ff2.depth(), 1);
    }

    #[test]
    fn test_paren_flipflop_three_levels_citation_affixes() {
        // From citeproc-js `affix_CitationAffixes.txt`
        let mut ff = ParenFlipFlopper::new();
        assert_eq!(
            ff.update("(BEFORE: Comment. (Inside parens (Smith), 2000; and (Jones), 2001, ending parens). AFTER)"),
            "(BEFORE: Comment. [Inside parens (Smith), 2000; and (Jones), 2001, ending parens]. AFTER)"
        );
        assert_eq!(ff.depth(), 0);
    }

    #[test]
    fn test_paren_flipflop_blob_tree() {
        let mut tree = vec![
            Blob::text("Comment. (Inside "),
            Blob::text("Book (2000)"),
            Blob::text(" end)."),
        ];
        flip_flop_parens_blobs(&mut tree);
        assert_eq!(
            tree,
            vec![
                Blob::text("Comment. (Inside "),
                Blob::text("Book [2000]"),
                Blob::text(" end)."),
            ]
        );
    }
}
