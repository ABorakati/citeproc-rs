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

#[derive(Clone, Copy, PartialEq, Eq)]
enum FontStyleVal {
    Italic,
    Oblique,
    Normal,
}

impl FontStyleVal {
    #[inline]
    fn as_str(self) -> &'static str {
        match self {
            Self::Italic => "italic",
            Self::Oblique => "oblique",
            Self::Normal => "normal",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FontWeightVal {
    Bold,
    Normal,
    Light,
}

impl FontWeightVal {
    #[inline]
    fn as_str(self) -> &'static str {
        match self {
            Self::Bold => "bold",
            Self::Normal => "normal",
            Self::Light => "light",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FontVariantVal {
    SmallCaps,
    Normal,
}

impl FontVariantVal {
    #[inline]
    fn as_str(self) -> &'static str {
        match self {
            Self::SmallCaps => "small-caps",
            Self::Normal => "normal",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VertAlignVal {
    Sup,
    Sub,
    Baseline,
}

impl VertAlignVal {
    #[inline]
    fn as_str(self) -> &'static str {
        match self {
            Self::Sup => "sup",
            Self::Sub => "sub",
            Self::Baseline => "baseline",
        }
    }
}

#[derive(Clone, Copy, Default)]
struct DecorAttrs {
    font_style: Option<FontStyleVal>,
    font_weight: Option<FontWeightVal>,
    font_variant: Option<FontVariantVal>,
    vertical_align: Option<VertAlignVal>,
    quotes_inner: Option<bool>,
}

/// 3-byte MRU stack for seen `@font-weight` (0), `@font-style` (1), `@font-variant` (2).
#[derive(Clone, Copy, Default)]
struct Mru3 {
    mru: [u8; 3],
    mru_len: u8,
}

impl Mru3 {
    #[inline]
    fn push_front(&mut self, id: u8) {
        let len = self.mru_len as usize;
        if let Some(pos) = self.mru[..len].iter().position(|&x| x == id) {
            for j in (1..=pos).rev() {
                self.mru[j] = self.mru[j - 1];
            }
            self.mru[0] = id;
        } else {
            for j in (1..=len.min(2)).rev() {
                self.mru[j] = self.mru[j - 1];
            }
            self.mru[0] = id;
            if self.mru_len < 3 {
                self.mru_len += 1;
            }
        }
    }

    #[inline]
    fn push_back_unique(&mut self, id: u8) {
        let len = self.mru_len as usize;
        if len < 3 && !self.mru[..len].contains(&id) {
            self.mru[len] = id;
            self.mru_len += 1;
        }
    }

    #[inline]
    fn slice(&self) -> &[u8] {
        &self.mru[..self.mru_len as usize]
    }
}

#[derive(Clone, Copy, Default)]
struct LayoutEnv {
    attrs: DecorAttrs,
    mru: Mru3,
}

#[derive(Clone, Copy, Default)]
struct DecorEnv {
    pending: DecorAttrs,
    pending_mru: Mru3,
    desc: DecorAttrs,
    desc_mru: Mru3,
}

#[inline]
fn set_slot<T: Copy>(slot: &mut Option<T>, val: T, overwrite: bool) {
    if overwrite || slot.is_none() {
        *slot = Some(val);
    }
}

#[inline]
fn apply_decor_to_attrs(attrs: &mut DecorAttrs, d: &Decor, overwrite: bool) {
    match d {
        Decor::Format(cmd) | Decor::Tag(cmd) => match cmd {
            FormatCmd::FontStyleItalic => set_slot(&mut attrs.font_style, FontStyleVal::Italic, overwrite),
            FormatCmd::FontStyleOblique => set_slot(&mut attrs.font_style, FontStyleVal::Oblique, overwrite),
            FormatCmd::FontStyleNormal => set_slot(&mut attrs.font_style, FontStyleVal::Normal, overwrite),
            FormatCmd::FontWeightBold => set_slot(&mut attrs.font_weight, FontWeightVal::Bold, overwrite),
            FormatCmd::FontWeightNormal => set_slot(&mut attrs.font_weight, FontWeightVal::Normal, overwrite),
            FormatCmd::FontWeightLight => set_slot(&mut attrs.font_weight, FontWeightVal::Light, overwrite),
            FormatCmd::FontVariantSmallCaps => {
                set_slot(&mut attrs.font_variant, FontVariantVal::SmallCaps, overwrite)
            }
            FormatCmd::FontVariantNormal => {
                set_slot(&mut attrs.font_variant, FontVariantVal::Normal, overwrite)
            }
            FormatCmd::VerticalAlignmentSuperscript => {
                set_slot(&mut attrs.vertical_align, VertAlignVal::Sup, overwrite)
            }
            FormatCmd::VerticalAlignmentSubscript => {
                set_slot(&mut attrs.vertical_align, VertAlignVal::Sub, overwrite)
            }
            FormatCmd::VerticalAlignmentBaseline => {
                set_slot(&mut attrs.vertical_align, VertAlignVal::Baseline, overwrite)
            }
            _ => {}
        },
        Decor::Quotes { inner, .. } | Decor::TextQuote { inner, .. } => {
            set_slot(&mut attrs.quotes_inner, *inner, overwrite);
        }
        _ => {}
    }
}

#[inline]
fn mru_id(d: &Decor) -> Option<u8> {
    match d {
        Decor::Format(cmd) | Decor::Tag(cmd) => match cmd {
            FormatCmd::FontWeightBold | FormatCmd::FontWeightNormal | FormatCmd::FontWeightLight => Some(0),
            FormatCmd::FontStyleItalic | FormatCmd::FontStyleOblique | FormatCmd::FontStyleNormal => Some(1),
            FormatCmd::FontVariantSmallCaps | FormatCmd::FontVariantNormal => Some(2),
            _ => None,
        },
        _ => None,
    }
}

impl LayoutEnv {
    fn from_slice(layout: &[Decor]) -> Self {
        let mut env = Self::default();
        for d in layout.iter().rev() {
            apply_decor_to_attrs(&mut env.attrs, d, false);
            if let Some(id) = mru_id(d) {
                env.mru.push_back_unique(id);
            }
        }
        env
    }
}

impl DecorEnv {
    #[inline]
    fn with_descendants(mut self, decors: &[Decor]) -> Self {
        for d in decors.iter().rev() {
            apply_decor_to_attrs(&mut self.desc, d, false);
            if let Some(id) = mru_id(d) {
                self.desc_mru.push_back_unique(id);
            }
        }
        self
    }

    #[inline]
    fn with_pending(mut self, decors: &[Decor], is_nodecor: bool) -> Self {
        for d in decors {
            if !is_nodecor {
                apply_decor_to_attrs(&mut self.pending, d, true);
            }
            if let Some(id) = mru_id(d) {
                self.pending_mru.push_front(id);
            }
        }
        self
    }

    #[inline]
    fn find_attr(&self, layout: &LayoutEnv, attr: &str) -> Option<&'static str> {
        match attr {
            "@font-style" => self
                .pending
                .font_style
                .or(self.desc.font_style)
                .or(layout.attrs.font_style)
                .map(FontStyleVal::as_str),
            "@font-weight" => self
                .pending
                .font_weight
                .or(self.desc.font_weight)
                .or(layout.attrs.font_weight)
                .map(FontWeightVal::as_str),
            "@font-variant" => self
                .pending
                .font_variant
                .or(self.desc.font_variant)
                .or(layout.attrs.font_variant)
                .map(FontVariantVal::as_str),
            "@vertical-align" => self
                .pending
                .vertical_align
                .or(self.desc.vertical_align)
                .or(layout.attrs.vertical_align)
                .map(VertAlignVal::as_str),
            "@quotes" => self
                .pending
                .quotes_inner
                .or(self.desc.quotes_inner)
                .or(layout.attrs.quotes_inner)
                .map(|inner| if inner { "inner" } else { "true" }),
            _ => None,
        }
    }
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

#[inline]
fn is_nocase_at(idx: usize, flags: u64, overflow: &[usize], ov_pos: &mut usize) -> bool {
    if idx < 64 {
        ((flags >> idx) & 1) != 0
    } else if *ov_pos < overflow.len() && overflow[*ov_pos] == idx {
        *ov_pos += 1;
        true
    } else {
        false
    }
}

/// Resolves the pending tags of every blob under `roots` against `layout`, the decorations
/// around the whole render (`layout_decorations`). Pending `NoCase` levels are removed.
pub fn resolve(roots: &mut Vec<Blob>, layout: &[Decor]) {
    if !has_pending_tags(roots) {
        return;
    }
    #[cfg(debug_assertions)]
    let mut oracle_roots = roots.clone();

    let layout_env = LayoutEnv::from_slice(layout);
    let mut nocase_flags: u64 = 0;
    let mut overflow: Vec<usize> = Vec::new();
    for (idx, root) in roots.iter_mut().enumerate() {
        if visit(root, DecorEnv::default(), &layout_env) {
            if idx < 64 {
                nocase_flags |= 1u64 << idx;
            } else {
                overflow.push(idx);
            }
        }
    }
    if nocase_flags != 0 || !overflow.is_empty() {
        let mut out = Vec::with_capacity(roots.len());
        let mut ov_pos = 0usize;
        for (idx, root) in roots.drain(..).enumerate() {
            if is_nocase_at(idx, nocase_flags, &overflow, &mut ov_pos) {
                if let Content::Blobs(inner) = root.content {
                    out.extend(inner);
                }
                continue;
            }
            out.push(root);
        }
        *roots = out;
    }

    #[cfg(debug_assertions)]
    {
        resolve_legacy(&mut oracle_roots, layout);
        assert_eq!(*roots, oracle_roots, "flip_flop DecorEnv parity mismatch");
    }
}

fn is_pending(d: &Decor) -> bool {
    matches!(
        d,
        Decor::Tag(_) | Decor::TextQuote { .. } | Decor::NoDecor | Decor::NoCase
    )
}

#[inline]
fn resolve_pending_decorations(
    decorations: &mut Vec<Decor>,
    env: DecorEnv,
    layout: &LayoutEnv,
) -> (DecorEnv, bool) {
    let mut decs = std::mem::take(decorations);
    let first = decs.drain(..).next().unwrap();
    let mut was_nocase = false;
    let mut is_nodecor = false;
    match first {
        Decor::Tag(cmd) => {
            let resolved = match nesting_data(cmd) {
                None => Decor::Format(cmd),
                Some((attr, outer, flip)) => {
                    let value = match env.find_attr(layout, attr) {
                        None => outer,
                        Some(v) => flip(v).unwrap_or(v),
                    };
                    format_cmd_for(attr, value).map_or(Decor::Format(cmd), Decor::Format)
                }
            };
            decs.push(resolved);
        }
        Decor::TextQuote { inner, localized } => {
            let outer = if inner { "inner" } else { "true" };
            let value = match env.find_attr(layout, "@quotes") {
                None => outer,
                Some("true") => "inner",
                Some("inner") => "true",
                Some(_) => "true",
            };
            decs.push(Decor::Quotes {
                inner: value == "inner",
                localized,
            });
        }
        Decor::NoDecor => {
            is_nodecor = true;
            let mut seen_mask = 0u8;
            let mut push_id = |id: u8| {
                if (seen_mask & (1 << id)) == 0 {
                    seen_mask |= 1 << id;
                    let cmd = match id {
                        0 => FormatCmd::FontWeightNormal,
                        1 => FormatCmd::FontStyleNormal,
                        _ => FormatCmd::FontVariantNormal,
                    };
                    decs.push(Decor::Format(cmd));
                }
            };
            for &id in env.pending_mru.slice() {
                push_id(id);
            }
            for &id in env.desc_mru.slice() {
                push_id(id);
            }
            for &id in layout.mru.slice() {
                push_id(id);
            }
        }
        Decor::NoCase => {
            was_nocase = true;
        }
        other => decs.push(other),
    }
    let child_env = env.with_pending(&decs, is_nodecor);
    *decorations = decs;
    (child_env, was_nocase)
}

fn flatten_nocase(kids: &mut Vec<Blob>, nocase_flags: u64, overflow: &[usize]) {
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
    let mut ov_pos = 0usize;
    for (idx, kid) in kids.drain(..).enumerate() {
        if is_nocase_at(idx, nocase_flags, overflow, &mut ov_pos) {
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

/// Returns whether the blob was a `nocase` span (to be replaced by its children).
fn visit(blob: &mut Blob, env: DecorEnv, layout: &LayoutEnv) -> bool {
    let pending = blob.decorations.first().map_or(false, is_pending);
    let (child_env, was_nocase) = if pending {
        resolve_pending_decorations(&mut blob.decorations, env, layout)
    } else if blob.scope != DecorScope::Descendants {
        (env, false)
    } else {
        (env.with_descendants(&blob.decorations), false)
    };
    if let Content::Blobs(kids) = &mut blob.content {
        let mut nocase_flags: u64 = 0;
        let mut overflow: Vec<usize> = Vec::new();
        for (idx, kid) in kids.iter_mut().enumerate() {
            if visit(kid, child_env, layout) {
                if idx < 64 {
                    nocase_flags |= 1u64 << idx;
                } else {
                    overflow.push(idx);
                }
            }
        }
        if nocase_flags != 0 || !overflow.is_empty() {
            flatten_nocase(kids, nocase_flags, &overflow);
        }
    }
    was_nocase
}

#[cfg(debug_assertions)]
mod legacy_oracle {
    use super::*;

    type Pair = (&'static str, std::string::String);
    type DecorSet = Vec<Pair>;

    fn pairs(decorations: &[Decor]) -> DecorSet {
        decorations.iter().map(Decor::name_value).collect()
    }

    fn is_nodecor_set(set: &DecorSet) -> bool {
        matches!(set.first(), Some(("@class", v)) if v == "nodecor")
    }

    fn find_decor(layout: &DecorSet, chain: &[DecorSet], attr: &str) -> Option<std::string::String> {
        for set in chain.iter().rev() {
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

    fn visit_legacy(blob: &mut Blob, parent_chain: &[DecorSet], layout: &DecorSet) -> bool {
        let mut chain_for_children: Vec<DecorSet>;
        let pending = blob.decorations.first().map_or(false, is_pending);
        let mut was_nocase = false;
        if pending {
            let decor = blob.decorations[0].clone();
            was_nocase = decor == Decor::NoCase;
            let (resolved, set) = resolve_one(&decor, layout, parent_chain);
            blob.decorations = resolved;
            chain_for_children = parent_chain.to_vec();
            chain_for_children.push(set);
        } else if blob.scope != DecorScope::Descendants {
            chain_for_children = parent_chain.to_vec();
        } else {
            chain_for_children = Vec::with_capacity(parent_chain.len() + 1);
            chain_for_children.push(pairs(&blob.decorations));
            chain_for_children.extend(parent_chain.iter().cloned());
        }
        if let Content::Blobs(kids) = &mut blob.content {
            let mut nocase_flags: u64 = 0;
            let mut overflow: Vec<usize> = Vec::new();
            for (idx, kid) in kids.iter_mut().enumerate() {
                if visit_legacy(kid, &chain_for_children, layout) {
                    if idx < 64 {
                        nocase_flags |= 1u64 << idx;
                    } else {
                        overflow.push(idx);
                    }
                }
            }
            if nocase_flags != 0 || !overflow.is_empty() {
                flatten_nocase(kids, nocase_flags, &overflow);
            }
        }
        was_nocase
    }

    pub(super) fn resolve_legacy(roots: &mut Vec<Blob>, layout: &[Decor]) {
        let layout = pairs(layout);
        let mut out = Vec::with_capacity(roots.len());
        for mut root in roots.drain(..) {
            if visit_legacy(&mut root, &[], &layout) {
                if let Content::Blobs(inner) = root.content {
                    out.extend(inner);
                }
                continue;
            }
            out.push(root);
        }
        *roots = out;
    }
}

#[cfg(debug_assertions)]
use legacy_oracle::resolve_legacy;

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
        let Some(first_pos) = s.as_bytes().iter().position(|&b| b == b'(' || b == b')') else {
            return;
        };
        // SAFETY: Only ASCII `b'('` (0x28) -> `b'['` (0x5B) and `b')'` (0x29) -> `b']'` (0x5D)
        // are mutated in-place. Because bytes `< 0x80` never occur inside multi-byte UTF-8
        // sequences, 1-byte ASCII replacements preserve UTF-8 validity and byte length.
        let bytes = unsafe { s.as_bytes_mut() };
        for b in &mut bytes[first_pos..] {
            match *b {
                b'(' => {
                    if self.depth % 2 == 1 {
                        *b = b'[';
                    }
                    self.depth += 1;
                }
                b')' => {
                    if self.depth > 0 {
                        if self.depth % 2 == 0 {
                            *b = b']';
                        }
                        self.depth -= 1;
                    }
                }
                _ => {}
            }
        }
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

    #[test]
    fn test_decor_env_parity_and_nodecor_mru() {
        use crate::output::LocalizedQuotes;

        let mut tag_italic = Blob::level(vec![Blob::text("a"), {
            let mut inner_nd = Blob::level(vec![{
                let mut inner_it = Blob::level(vec![Blob::text("x")]);
                inner_it.decorations.push(Decor::Tag(FormatCmd::FontStyleItalic));
                inner_it
            }]);
            inner_nd.decorations.push(Decor::NoDecor);
            inner_nd
        }]);
        tag_italic.decorations.push(Decor::Tag(FormatCmd::FontStyleItalic));

        let mut mid = Blob::level(vec![tag_italic]);
        mid.decorations.push(Decor::Format(FormatCmd::FontWeightBold));

        let mut outer_wrapper = Blob::level(vec![mid]);
        outer_wrapper.decorations.push(Decor::Format(FormatCmd::FontVariantSmallCaps));
        outer_wrapper.scope = DecorScope::Wrapper;

        let mut nocase = Blob::level(vec![Blob::text("DNA")]);
        nocase.decorations.push(Decor::NoCase);

        let mut tq = Blob::level(vec![Blob::text("q")]);
        tq.decorations.push(Decor::TextQuote {
            inner: false,
            localized: Box::new(LocalizedQuotes::simple()),
        });

        let mut root_quote = Blob::level(vec![outer_wrapper, Blob::text("a "), nocase, Blob::text(" b"), tq]);
        root_quote.decorations.push(Decor::Quotes {
            inner: false,
            localized: Box::new(LocalizedQuotes::simple()),
        });

        let mut roots = vec![root_quote];
        let layout = [Decor::Format(FormatCmd::FontVariantSmallCaps)];
        resolve(&mut roots, &layout);

        // Verify NoCase spliced & merged adjacent plain text ("a " + "DNA" + " b" -> "a DNA b")
        let kids = roots[0].children();
        assert_eq!(kids.len(), 3);
        assert_eq!(kids[1], Blob::text("a DNA b"));
        assert_eq!(
            kids[2].decorations,
            vec![Decor::Quotes {
                inner: true,
                localized: Box::new(LocalizedQuotes::simple()),
            }]
        );
        // Inside mid -> tag_italic -> inner_nd: MRU is pending Italic first, then desc Bold, then layout SmallCaps
        let inner_nd = &kids[0].children()[0].children()[0].children()[1];
        assert_eq!(
            inner_nd.decorations,
            vec![
                Decor::Format(FormatCmd::FontStyleNormal),
                Decor::Format(FormatCmd::FontWeightNormal),
                Decor::Format(FormatCmd::FontVariantNormal),
            ]
        );
        // Tag(Italic) inside NoDecor ignores NoDecor and flips against enclosing Tag(Italic) -> Normal
        assert_eq!(
            inner_nd.children()[0].decorations,
            vec![Decor::Format(FormatCmd::FontStyleNormal)]
        );
    }
}
