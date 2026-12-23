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
use csl::{FontStyle, FontVariant, FontWeight, VerticalAlignment};

pub type DecorList = Vec<Decor>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AttrKind {
    Weight,
    Style,
    Variant,
}

impl AttrKind {
    #[inline]
    fn normal_cmd(self) -> FormatCmd {
        match self {
            AttrKind::Weight => FormatCmd::FontWeightNormal,
            AttrKind::Style => FormatCmd::FontStyleNormal,
            AttrKind::Variant => FormatCmd::FontVariantNormal,
        }
    }
}

#[derive(Clone, Copy, Default, Debug)]
struct Mru3 {
    slots: [Option<AttrKind>; 3],
}

impl Mru3 {
    #[inline]
    fn push_front(&mut self, attr: AttrKind) {
        if self.slots[0] == Some(attr) {
            return;
        }
        if self.slots[1] == Some(attr) {
            self.slots[1] = self.slots[0];
            self.slots[0] = Some(attr);
            return;
        }
        self.slots[2] = self.slots[1];
        self.slots[1] = self.slots[0];
        self.slots[0] = Some(attr);
    }

    #[inline]
    fn push_back_if_absent(&mut self, attr: AttrKind) {
        for slot in &mut self.slots {
            match *slot {
                Some(a) if a == attr => return,
                Some(_) => continue,
                None => {
                    *slot = Some(attr);
                    return;
                }
            }
        }
    }
}

#[derive(Clone, Copy, Default, Debug)]
struct DecorLayer {
    font_style: Option<FontStyle>,
    font_weight: Option<FontWeight>,
    font_variant: Option<FontVariant>,
    vertical_align: Option<VerticalAlignment>,
    quotes_inner: Option<bool>,
    mru: Mru3,
}

impl DecorLayer {
    #[inline]
    fn record_format_front(&mut self, cmd: FormatCmd) {
        match cmd {
            FormatCmd::FontStyleItalic => {
                self.font_style = Some(FontStyle::Italic);
                self.mru.push_front(AttrKind::Style);
            }
            FormatCmd::FontStyleOblique => {
                self.font_style = Some(FontStyle::Oblique);
                self.mru.push_front(AttrKind::Style);
            }
            FormatCmd::FontStyleNormal => {
                self.font_style = Some(FontStyle::Normal);
                self.mru.push_front(AttrKind::Style);
            }
            FormatCmd::FontWeightBold => {
                self.font_weight = Some(FontWeight::Bold);
                self.mru.push_front(AttrKind::Weight);
            }
            FormatCmd::FontWeightNormal => {
                self.font_weight = Some(FontWeight::Normal);
                self.mru.push_front(AttrKind::Weight);
            }
            FormatCmd::FontWeightLight => {
                self.font_weight = Some(FontWeight::Light);
                self.mru.push_front(AttrKind::Weight);
            }
            FormatCmd::FontVariantSmallCaps => {
                self.font_variant = Some(FontVariant::SmallCaps);
                self.mru.push_front(AttrKind::Variant);
            }
            FormatCmd::FontVariantNormal => {
                self.font_variant = Some(FontVariant::Normal);
                self.mru.push_front(AttrKind::Variant);
            }
            FormatCmd::VerticalAlignmentSuperscript => {
                self.vertical_align = Some(VerticalAlignment::Superscript);
            }
            FormatCmd::VerticalAlignmentSubscript => {
                self.vertical_align = Some(VerticalAlignment::Subscript);
            }
            FormatCmd::VerticalAlignmentBaseline => {
                self.vertical_align = Some(VerticalAlignment::Baseline);
            }
            FormatCmd::TextDecorationUnderline
            | FormatCmd::TextDecorationNone
            | FormatCmd::DisplayBlock
            | FormatCmd::DisplayIndent
            | FormatCmd::DisplayLeftMargin
            | FormatCmd::DisplayRightInline => {}
        }
    }

    #[inline]
    fn record_decor_rev_if_absent(&mut self, decors: &[Decor]) {
        for d in decors.iter().rev() {
            match d {
                Decor::Format(cmd) | Decor::Tag(cmd) => match cmd {
                    FormatCmd::FontStyleItalic => {
                        if self.font_style.is_none() {
                            self.font_style = Some(FontStyle::Italic);
                        }
                        self.mru.push_back_if_absent(AttrKind::Style);
                    }
                    FormatCmd::FontStyleOblique => {
                        if self.font_style.is_none() {
                            self.font_style = Some(FontStyle::Oblique);
                        }
                        self.mru.push_back_if_absent(AttrKind::Style);
                    }
                    FormatCmd::FontStyleNormal => {
                        if self.font_style.is_none() {
                            self.font_style = Some(FontStyle::Normal);
                        }
                        self.mru.push_back_if_absent(AttrKind::Style);
                    }
                    FormatCmd::FontWeightBold => {
                        if self.font_weight.is_none() {
                            self.font_weight = Some(FontWeight::Bold);
                        }
                        self.mru.push_back_if_absent(AttrKind::Weight);
                    }
                    FormatCmd::FontWeightNormal => {
                        if self.font_weight.is_none() {
                            self.font_weight = Some(FontWeight::Normal);
                        }
                        self.mru.push_back_if_absent(AttrKind::Weight);
                    }
                    FormatCmd::FontWeightLight => {
                        if self.font_weight.is_none() {
                            self.font_weight = Some(FontWeight::Light);
                        }
                        self.mru.push_back_if_absent(AttrKind::Weight);
                    }
                    FormatCmd::FontVariantSmallCaps => {
                        if self.font_variant.is_none() {
                            self.font_variant = Some(FontVariant::SmallCaps);
                        }
                        self.mru.push_back_if_absent(AttrKind::Variant);
                    }
                    FormatCmd::FontVariantNormal => {
                        if self.font_variant.is_none() {
                            self.font_variant = Some(FontVariant::Normal);
                        }
                        self.mru.push_back_if_absent(AttrKind::Variant);
                    }
                    FormatCmd::VerticalAlignmentSuperscript => {
                        if self.vertical_align.is_none() {
                            self.vertical_align = Some(VerticalAlignment::Superscript);
                        }
                    }
                    FormatCmd::VerticalAlignmentSubscript => {
                        if self.vertical_align.is_none() {
                            self.vertical_align = Some(VerticalAlignment::Subscript);
                        }
                    }
                    FormatCmd::VerticalAlignmentBaseline => {
                        if self.vertical_align.is_none() {
                            self.vertical_align = Some(VerticalAlignment::Baseline);
                        }
                    }
                    FormatCmd::TextDecorationUnderline
                    | FormatCmd::TextDecorationNone
                    | FormatCmd::DisplayBlock
                    | FormatCmd::DisplayIndent
                    | FormatCmd::DisplayLeftMargin
                    | FormatCmd::DisplayRightInline => {}
                },
                Decor::Quotes { inner, .. } | Decor::TextQuote { inner, .. } => {
                    if self.quotes_inner.is_none() {
                        self.quotes_inner = Some(*inner);
                    }
                }
                Decor::Display(_) | Decor::Link(_) | Decor::NoDecor | Decor::NoCase => {}
            }
        }
    }
}

/// Zero-allocation decoration environment passed by value down `visit`, matching the exact
/// `[layout] ++ alldecor` lookup precedence (`pending` overrides `desc` which overrides `layout`,
/// while `Decor::NoDecor` spans are skipped for `find_decor` via `is_nodecor_set` semantics
/// and tracked via a 3-slot MRU stack).
#[derive(Clone, Copy, Default, Debug)]
struct DecorEnv {
    pending: DecorLayer,
    desc: DecorLayer,
    layout: DecorLayer,
}

impl DecorEnv {
    fn from_layout(layout: &[Decor]) -> Self {
        let mut layout_layer = DecorLayer::default();
        layout_layer.record_decor_rev_if_absent(layout);
        Self {
            pending: DecorLayer::default(),
            desc: DecorLayer::default(),
            layout: layout_layer,
        }
    }

    #[inline]
    fn font_style(self) -> Option<FontStyle> {
        self.pending
            .font_style
            .or(self.desc.font_style)
            .or(self.layout.font_style)
    }

    #[inline]
    fn font_weight(self) -> Option<FontWeight> {
        self.pending
            .font_weight
            .or(self.desc.font_weight)
            .or(self.layout.font_weight)
    }

    #[inline]
    fn font_variant(self) -> Option<FontVariant> {
        self.pending
            .font_variant
            .or(self.desc.font_variant)
            .or(self.layout.font_variant)
    }

    #[inline]
    fn vertical_align(self) -> Option<VerticalAlignment> {
        self.pending
            .vertical_align
            .or(self.desc.vertical_align)
            .or(self.layout.vertical_align)
    }

    #[inline]
    fn quotes_inner(self) -> Option<bool> {
        self.pending
            .quotes_inner
            .or(self.desc.quotes_inner)
            .or(self.layout.quotes_inner)
    }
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

/// Resolves a single non-`NoCase` root known to contain pending tags.
pub fn resolve_single_known_pending(root: &mut Blob, layout: &[Decor]) {
    let env = DecorEnv::from_layout(layout);
    let nocase = visit(root, env);
    debug_assert!(!nocase);
}

/// Resolves the pending tags of `roots` when the caller already verified pending tags exist.
pub fn resolve_known_pending(roots: &mut Vec<Blob>, layout: &[Decor]) {
    let env = DecorEnv::from_layout(layout);
    let has_root_nocase = roots
        .iter()
        .any(|r| matches!(r.decorations.first(), Some(Decor::NoCase)));
    if !has_root_nocase {
        for root in roots.iter_mut() {
            let nocase = visit(root, env);
            debug_assert!(!nocase);
        }
    } else {
        let mut out = Vec::with_capacity(roots.len());
        for mut root in roots.drain(..) {
            if visit(&mut root, env) {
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
}

/// Resolves the pending tags of every blob under `roots` against `layout`, the decorations
/// around the whole render (`layout_decorations`). Pending `NoCase` levels are removed.
#[allow(dead_code)]
pub fn resolve(roots: &mut Vec<Blob>, layout: &[Decor]) {
    if !has_pending_tags(roots) {
        return;
    }
    resolve_known_pending(roots, layout);
}

fn is_pending(d: &Decor) -> bool {
    matches!(
        d,
        Decor::Tag(_) | Decor::TextQuote { .. } | Decor::NoDecor | Decor::NoCase
    )
}

/// Returns whether the blob was a `nocase` span (to be replaced by its children).
fn visit(blob: &mut Blob, env: DecorEnv) -> bool {
    let mut child_env = env;
    let pending = blob.decorations.first().map_or(false, is_pending);
    let mut was_nocase = false;
    if pending {
        let old = std::mem::take(&mut blob.decorations);
        let decor = old.into_iter().next().unwrap();
        was_nocase = matches!(decor, Decor::NoCase);
        blob.decorations = resolve_one(decor, env, &mut child_env);
    } else if blob.scope == DecorScope::Descendants && !blob.decorations.is_empty() {
        child_env.desc.record_decor_rev_if_absent(&blob.decorations);
    }

    if let Content::Blobs(kids) = &mut blob.content {
        let has_direct_nocase = kids
            .iter()
            .any(|k| matches!(k.decorations.first(), Some(Decor::NoCase)));
        if !has_direct_nocase {
            for kid in kids.iter_mut() {
                let nocase = visit(kid, child_env);
                debug_assert!(!nocase);
            }
        } else {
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
                            if let (Content::Text(a), Content::Text(t)) =
                                (&mut last.content, &b.content)
                            {
                                a.push_str(t);
                                return;
                            }
                        }
                    }
                }
                flat.push(b);
            };
            for mut kid in kids.drain(..) {
                let nocase = visit(&mut kid, child_env);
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
    }
    was_nocase
}

fn resolve_one(decor: Decor, env: DecorEnv, child_env: &mut DecorEnv) -> DecorList {
    match decor {
        Decor::Tag(cmd) => {
            let resolved_cmd = match cmd {
                FormatCmd::FontStyleItalic => match env.font_style() {
                    None | Some(FontStyle::Normal) => FormatCmd::FontStyleItalic,
                    Some(FontStyle::Italic) => FormatCmd::FontStyleNormal,
                    Some(FontStyle::Oblique) => FormatCmd::FontStyleOblique,
                },
                FormatCmd::FontWeightBold => match env.font_weight() {
                    None | Some(FontWeight::Normal) => FormatCmd::FontWeightBold,
                    Some(FontWeight::Bold) => FormatCmd::FontWeightNormal,
                    Some(FontWeight::Light) => FormatCmd::FontWeightLight,
                },
                FormatCmd::FontVariantSmallCaps => match env.font_variant() {
                    None | Some(FontVariant::Normal) => FormatCmd::FontVariantSmallCaps,
                    Some(FontVariant::SmallCaps) => FormatCmd::FontVariantNormal,
                },
                FormatCmd::VerticalAlignmentSuperscript => match env.vertical_align() {
                    None
                    | Some(VerticalAlignment::Superscript)
                    | Some(VerticalAlignment::Subscript) => {
                        FormatCmd::VerticalAlignmentSuperscript
                    }
                    Some(VerticalAlignment::Baseline) => FormatCmd::VerticalAlignmentBaseline,
                },
                FormatCmd::VerticalAlignmentSubscript => match env.vertical_align() {
                    None
                    | Some(VerticalAlignment::Superscript)
                    | Some(VerticalAlignment::Subscript) => FormatCmd::VerticalAlignmentSubscript,
                    Some(VerticalAlignment::Baseline) => FormatCmd::VerticalAlignmentBaseline,
                },
                other => other,
            };
            child_env.pending.record_format_front(resolved_cmd);
            vec![Decor::Format(resolved_cmd)]
        }
        Decor::TextQuote { inner, localized } => {
            // `TagReg.set` (JS:21461-21498): the value of `@quotes` around the text flips
            // (`true` to `inner` and back, `false` to `true`); without one the tag takes the
            // form `outer` it was given.
            let resolved_inner = match env.quotes_inner() {
                None => inner,
                Some(prev_inner) => !prev_inner,
            };
            child_env.pending.quotes_inner = Some(resolved_inner);
            vec![Decor::Quotes {
                inner: resolved_inner,
                localized,
            }]
        }
        Decor::NoDecor => {
            // :21542-21570: a `normal` for each of the font-weight, font-style and font-variant
            // decorations found in `[layout] ++ alldecor`, searched from the end.
            let mut seen = Mru3::default();
            for attr in env
                .pending
                .mru
                .slots
                .iter()
                .chain(env.desc.mru.slots.iter())
                .chain(env.layout.mru.slots.iter())
                .flatten()
            {
                seen.push_back_if_absent(*attr);
            }
            let mut decorations = DecorList::new();
            for attr in seen.slots.iter().flatten() {
                decorations.push(Decor::Format(attr.normal_cmd()));
                child_env.pending.mru.push_front(*attr);
            }
            decorations
        }
        Decor::NoCase => DecorList::new(),
        other => vec![other],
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
        if let Some(lead) = blob.lead.as_mut_string() {
            state.update_in_place(lead);
        }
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
