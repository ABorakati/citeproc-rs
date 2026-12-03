// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2019 Corporation for Digital Scholarship

use crate::output::markup::InlineElement;
use crate::output::micro_html::MicroNode;
use crate::output::FormatCmd;
use csl::{FontStyle, FontVariant, FontWeight, Formatting, TextDecoration, VerticalAlignment};

#[derive(Default, Debug, Copy, Clone, PartialEq)]
pub struct FlipFlopState {
    in_inner_quotes: bool,
    font_style: FontStyle,
    text_decoration: TextDecoration,
    font_weight: FontWeight,
    font_variant: FontVariant,
    vertical_alignment: VerticalAlignment,
}

impl FlipFlopState {
    pub fn from_formatting(f: Formatting) -> Self {
        FlipFlopState {
            in_inner_quotes: false,
            font_weight: f.font_weight.unwrap_or_default(),
            font_style: f.font_style.unwrap_or_default(),
            font_variant: f.font_variant.unwrap_or_default(),
            text_decoration: f.text_decoration.unwrap_or_default(),
            vertical_alignment: f.vertical_alignment.unwrap_or_default(),
        }
    }
    pub fn flip_flop_inlines(&self, inlines: &[InlineElement]) -> Vec<InlineElement> {
        let mut new = Vec::with_capacity(inlines.len());
        inlines.iter().for_each(|inl| match flip_flop(inl, self) {
            Ok(x) => new.push(x),
            Err(vec) => new.extend(vec.into_iter()),
        });
        new
    }
    /// Retval is whether any change resulted
    pub fn push_cmd(&mut self, cmd: FormatCmd) -> bool {
        let old = self.clone();
        match cmd {
            FormatCmd::FontStyleItalic => self.font_style = FontStyle::Italic,
            FormatCmd::FontStyleOblique => self.font_style = FontStyle::Oblique,
            FormatCmd::FontStyleNormal => self.font_style = FontStyle::Normal,
            FormatCmd::FontWeightBold => self.font_weight = FontWeight::Bold,
            FormatCmd::FontWeightNormal => self.font_weight = FontWeight::Normal,
            FormatCmd::FontWeightLight => self.font_weight = FontWeight::Light,
            FormatCmd::FontVariantSmallCaps => self.font_variant = FontVariant::SmallCaps,
            FormatCmd::FontVariantNormal => self.font_variant = FontVariant::Normal,
            FormatCmd::TextDecorationUnderline => self.text_decoration = TextDecoration::Underline,
            FormatCmd::TextDecorationNone => self.text_decoration = TextDecoration::None,
            FormatCmd::VerticalAlignmentSuperscript => {
                self.vertical_alignment = VerticalAlignment::Superscript
            }
            FormatCmd::VerticalAlignmentSubscript => {
                self.vertical_alignment = VerticalAlignment::Subscript
            }
            FormatCmd::VerticalAlignmentBaseline => {
                self.vertical_alignment = VerticalAlignment::Baseline
            }
            _ => return false,
            // FormatCmd::DisplayBlock,
            // FormatCmd::DisplayIndent,
            // FormatCmd::DisplayLeftMargin,
            // FormatCmd::DisplayRightInline,
        }
        *self != old
    }
}

fn flip_flop(
    inline: &InlineElement,
    state: &FlipFlopState,
) -> Result<InlineElement, Vec<InlineElement>> {
    match *inline {
        InlineElement::Micro(ref nodes) => {
            let nodes = flip_flop_nodes(nodes, state);
            Ok(InlineElement::Micro(nodes))
        }
        InlineElement::Formatted(ref ils, f) => {
            // Match citeproc-js `normalDecorIsOrphan` (`src/util_processor.js:161-186`):
            // Only suppress orphan `"normal"` declarations (`font-style="normal"`,
            // `font-weight="normal"`, `font-variant="normal"`) when no enclosing style
            // decoration is active. Nested non-normal CSL style attributes (e.g. `<b>`
            // inside `<b>`, `<i>` inside `<i>`, `text-decoration="none"`) are preserved
            // without deduplicating or flip-flopping; inline item-data `MicroNode` markup
            // still flip-flops against `flop`.
            let mut flop = state.clone();
            let mut new_f = f;
            if let Some(fs) = f.font_style {
                if fs == FontStyle::Normal && state.font_style == FontStyle::Normal {
                    new_f.font_style = None;
                }
                flop.font_style = fs;
            }
            if let Some(fw) = f.font_weight {
                if fw == FontWeight::Normal && state.font_weight == FontWeight::Normal {
                    new_f.font_weight = None;
                }
                flop.font_weight = fw;
            }
            if let Some(fv) = f.font_variant {
                if fv == FontVariant::Normal && state.font_variant == FontVariant::Normal {
                    new_f.font_variant = None;
                }
                flop.font_variant = fv;
            }
            if let Some(td) = f.text_decoration {
                flop.text_decoration = td;
            }
            if let Some(va) = f.vertical_alignment {
                flop.vertical_alignment = va;
            }
            let nodes = flop.flip_flop_inlines(ils);
            Ok(InlineElement::Formatted(nodes, new_f))
        }

        InlineElement::Quoted {
            is_inner: _,
            ref localized,
            ref inlines,
        } => {
            let mut flop = state.clone();
            flop.in_inner_quotes = !flop.in_inner_quotes;
            let nodes = flop.flip_flop_inlines(inlines);
            Ok(InlineElement::Quoted {
                is_inner: flop.in_inner_quotes,
                localized: localized.clone(),
                inlines: nodes,
            })
        }

        InlineElement::Div(dm, ref inlines) => {
            let nodes = state.flip_flop_inlines(inlines);
            Ok(InlineElement::Div(dm, nodes))
        }

        InlineElement::Numeric(ref inlines) => {
            let nodes = state.flip_flop_inlines(inlines);
            Ok(InlineElement::Numeric(nodes))
        }

        InlineElement::Text(ref string) if string.is_empty() => Err(vec![]),

        _ => Ok(inline.clone()),
    }

    // a => a
}
fn flip_flop_nodes(nodes: &[MicroNode], state: &FlipFlopState) -> Vec<MicroNode> {
    let mut new = Vec::with_capacity(nodes.len());
    nodes
        .iter()
        .for_each(|node| match flip_flop_node(node, state) {
            Ok(x) => new.push(x),
            Err(vec) => new.extend(vec.into_iter()),
        });
    new
}

fn flip_flop_node(node: &MicroNode, state: &FlipFlopState) -> Result<MicroNode, Vec<MicroNode>> {
    match node {
        MicroNode::Quoted {
            ref children,
            ref localized,
            ..
        } => {
            let mut flop = state.clone();
            flop.in_inner_quotes = !state.in_inner_quotes;
            let nodes = flip_flop_nodes(children, &flop);
            Ok(MicroNode::Quoted {
                is_inner: flop.in_inner_quotes,
                localized: localized.clone(),
                children: nodes,
            })
        }
        MicroNode::Formatted(ref nodes, cmd) => {
            let mut flop = state.clone();
            match cmd {
                FormatCmd::FontStyleItalic
                | FormatCmd::FontStyleNormal
                | FormatCmd::FontStyleOblique => {
                    let is_italic = |x| x != FontStyle::Normal;
                    let outer = state.font_style;
                    flop.push_cmd(*cmd);
                    let inner = flop.font_style;
                    if is_italic(outer) && is_italic(inner) {
                        flop.font_style = FontStyle::Normal;
                        let nodes = flip_flop_nodes(nodes, &flop);
                        Ok(MicroNode::Formatted(nodes, FormatCmd::FontStyleNormal))
                    } else if outer == inner {
                        let nodes = flip_flop_nodes(nodes, &flop);
                        Err(nodes)
                    } else {
                        let nodes = flip_flop_nodes(nodes, &flop);
                        Ok(MicroNode::Formatted(nodes, *cmd))
                    }
                }
                FormatCmd::FontWeightBold
                | FormatCmd::FontWeightLight
                | FormatCmd::FontWeightNormal => {
                    let outer = state.font_weight;
                    flop.push_cmd(*cmd);
                    let inner = flop.font_weight;
                    if outer == inner && inner != FontWeight::Normal {
                        flop.font_weight = FontWeight::Normal;
                        let nodes = flip_flop_nodes(nodes, &flop);
                        Ok(MicroNode::Formatted(nodes, FormatCmd::FontWeightNormal))
                    } else if outer == inner {
                        let nodes = flip_flop_nodes(nodes, &flop);
                        Err(nodes)
                    } else {
                        let nodes = flip_flop_nodes(nodes, &flop);
                        Ok(MicroNode::Formatted(nodes, *cmd))
                    }
                }
                FormatCmd::FontVariantSmallCaps | FormatCmd::FontVariantNormal => {
                    let outer = state.font_variant;
                    flop.push_cmd(*cmd);
                    let inner = flop.font_variant;
                    if outer == inner && inner != FontVariant::Normal {
                        flop.font_variant = FontVariant::Normal;
                        let nodes = flip_flop_nodes(nodes, &flop);
                        Ok(MicroNode::Formatted(nodes, FormatCmd::FontVariantNormal))
                    } else if outer == inner {
                        let nodes = flip_flop_nodes(nodes, &flop);
                        Err(nodes)
                    } else {
                        let nodes = flip_flop_nodes(nodes, &flop);
                        Ok(MicroNode::Formatted(nodes, *cmd))
                    }
                }
                FormatCmd::TextDecorationUnderline | FormatCmd::TextDecorationNone => {
                    let outer = state.text_decoration;
                    flop.push_cmd(*cmd);
                    let inner = flop.text_decoration;
                    if outer == inner && inner != TextDecoration::None {
                        flop.text_decoration = TextDecoration::None;
                        let nodes = flip_flop_nodes(nodes, &flop);
                        Ok(MicroNode::Formatted(nodes, FormatCmd::TextDecorationNone))
                    } else if outer == inner {
                        let nodes = flip_flop_nodes(nodes, &flop);
                        Err(nodes)
                    } else {
                        let nodes = flip_flop_nodes(nodes, &flop);
                        Ok(MicroNode::Formatted(nodes, *cmd))
                    }
                }
                // i.e. sup and sub
                _ => {
                    let nodes = flip_flop_nodes(nodes, state);
                    Ok(MicroNode::Formatted(nodes, *cmd))
                }
            }
        }
        MicroNode::Text(_) => Ok(node.clone()),
        MicroNode::NoCase(ref nodes) => {
            let nodes = flip_flop_nodes(nodes, state);
            Ok(MicroNode::NoCase(nodes))
        }
        MicroNode::NoDecor(ref nodes) => {
            let mut flop = state.clone();
            flop.font_style = FontStyle::Normal;
            let fs = state.font_style == flop.font_style;
            flop.font_weight = FontWeight::Normal;
            let fw = state.font_weight == flop.font_weight;
            flop.font_variant = FontVariant::Normal;
            let fv = state.font_variant == flop.font_variant;
            flop.text_decoration = TextDecoration::None;
            let td = state.text_decoration == flop.text_decoration;
            let nodes = flip_flop_nodes(nodes, &flop);
            if fs && fw && fv && td {
                Err(nodes)
            } else {
                let mut out = nodes;
                if !fs {
                    out = vec![MicroNode::Formatted(out, FormatCmd::FontStyleNormal)]
                }
                if !fw {
                    out = vec![MicroNode::Formatted(out, FormatCmd::FontWeightNormal)]
                }
                if !fv {
                    out = vec![MicroNode::Formatted(out, FormatCmd::FontVariantNormal)]
                }
                if !td {
                    out = vec![MicroNode::Formatted(out, FormatCmd::TextDecorationNone)]
                }
                Err(out)
            }
        }
    }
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

fn flip_flop_parens_micros(micros: &mut [MicroNode], state: &mut ParenFlipFlopper) {
    for micro in micros {
        match micro {
            MicroNode::Text(txt) => state.update_in_place(txt),
            MicroNode::Formatted(children, _)
            | MicroNode::Quoted { children, .. }
            | MicroNode::NoCase(children)
            | MicroNode::NoDecor(children) => flip_flop_parens_micros(children, state),
        }
    }
}

/// Flip-flop nested parentheses across an `InlineElement` tree, preserving
/// links (`InlineElement::Linked`) untouched.
pub fn flip_flop_parens_inlines(inlines: &mut [InlineElement]) {
    let mut state = ParenFlipFlopper::new();
    flip_flop_parens_inlines_with_state(inlines, &mut state);
}

fn flip_flop_parens_inlines_with_state(
    inlines: &mut [InlineElement],
    state: &mut ParenFlipFlopper,
) {
    for inline in inlines {
        match inline {
            InlineElement::Text(txt) => state.update_in_place(txt),
            InlineElement::Micro(micros) => flip_flop_parens_micros(micros, state),
            InlineElement::Formatted(children, _)
            | InlineElement::Quoted {
                inlines: children, ..
            }
            | InlineElement::Div(_, children)
            | InlineElement::Numeric(children) => {
                flip_flop_parens_inlines_with_state(children, state)
            }
            InlineElement::Linked(_) => {}
        }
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
    fn test_paren_flipflop_inlines_tree() {
        let mut tree = vec![
            InlineElement::Text("Comment. (Inside ".into()),
            InlineElement::Micro(vec![MicroNode::Text("Book (2000)".into())]),
            InlineElement::Text(" end).".into()),
        ];
        flip_flop_parens_inlines(&mut tree);
        assert_eq!(
            tree,
            vec![
                InlineElement::Text("Comment. (Inside ".into()),
                InlineElement::Micro(vec![MicroNode::Text("Book [2000]".into())]),
                InlineElement::Text(" end).".into()),
            ]
        );
    }

    #[test]
    fn test_flip_flop_text_decoration_and_nested_formatting() {
        let state = FlipFlopState::default();
        let underline = Formatting {
            text_decoration: Some(TextDecoration::Underline),
            ..Default::default()
        };
        let tree = vec![InlineElement::Formatted(
            vec![InlineElement::Micro(vec![MicroNode::NoDecor(vec![
                MicroNode::Text("plain".into()),
            ])])],
            underline,
        )];
        let flipped = state.flip_flop_inlines(&tree);
        assert_eq!(
            flipped,
            vec![InlineElement::Formatted(
                vec![InlineElement::Micro(vec![MicroNode::Formatted(
                    vec![MicroNode::Text("plain".into())],
                    FormatCmd::TextDecorationNone
                )])],
                underline,
            )]
        );

        // Nested CSL italic/bold formatting is preserved (matching citeproc-js),
        // without flipping to normal, while orphan `normal` is suppressed and inline
        // MicroNode `<i>`/`<b>` still flip-flops against the enclosing CSL formatting.
        let italic = Formatting {
            font_style: Some(FontStyle::Italic),
            ..Default::default()
        };
        let nested = vec![InlineElement::Formatted(
            vec![InlineElement::Formatted(
                vec![InlineElement::Micro(vec![MicroNode::Formatted(
                    vec![MicroNode::Text("bioRxiv".into())],
                    FormatCmd::FontStyleItalic,
                )])],
                italic,
            )],
            italic,
        )];
        let flipped_nested = state.flip_flop_inlines(&nested);
        assert_eq!(
            flipped_nested,
            vec![InlineElement::Formatted(
                vec![InlineElement::Formatted(
                    vec![InlineElement::Micro(vec![MicroNode::Formatted(
                        vec![MicroNode::Text("bioRxiv".into())],
                        FormatCmd::FontStyleNormal,
                    )])],
                    italic,
                )],
                italic,
            )]
        );

        let bold = Formatting {
            font_weight: Some(FontWeight::Bold),
            ..Default::default()
        };
        let nested_bold = vec![InlineElement::Formatted(
            vec![InlineElement::Formatted(
                vec![InlineElement::Text("Adeyemi T".into())],
                bold,
            )],
            bold,
        )];
        assert_eq!(state.flip_flop_inlines(&nested_bold), nested_bold);

        // Orphan font-weight="normal" / font-style="normal" is stripped when no outer decoration
        let orphan_normal = vec![InlineElement::Formatted(
            vec![InlineElement::Text("plain".into())],
            Formatting {
                font_style: Some(FontStyle::Normal),
                font_weight: Some(FontWeight::Normal),
                font_variant: Some(FontVariant::Normal),
                ..Default::default()
            },
        )];
        assert_eq!(
            state.flip_flop_inlines(&orphan_normal),
            vec![InlineElement::Formatted(
                vec![InlineElement::Text("plain".into())],
                Formatting::default(),
            )]
        );

        // Explicit text-decoration="none" is preserved (matches citeproc-js)
        let td_none = Formatting {
            text_decoration: Some(TextDecoration::None),
            ..Default::default()
        };
        let td_tree = vec![InlineElement::Formatted(
            vec![InlineElement::Text("10.1000/zinc.0001".into())],
            td_none,
        )];
        assert_eq!(state.flip_flop_inlines(&td_tree), td_tree);
    }
}
