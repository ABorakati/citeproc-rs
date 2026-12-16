// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! The top of a bibliography entry, as `CSL.getBibliographyEntries` builds it
//! (citeproc_commonjs.js:8880-8968): a `bib_entry` level carrying the layout's decorations, around
//! the layout level, around the layout's elements. With `second-field-align` the first element
//! sits in a `bib_first` level and the others in one `bib_other` level (`CSL.Util.substituteStart`
//! / `substituteEnd`, JS:19640-19830).

use crate::prelude::*;
use citeproc_io::output::markup::Blob;

/// Whether the first element of the layout has an `@display` attribute: citeproc-js then sets
/// `opt.using_display` (JS:17416-17419, true only while the bibliography has two tokens), and
/// places the layout suffix on the last child of the layout (JS:11388-11389).
fn first_element_has_display(bib: &csl::Bibliography) -> bool {
    match bib.layout.elements.first() {
        Some(Element::Text(t)) => t.display.is_some(),
        Some(Element::Number(n)) => n.display.is_some(),
        Some(Element::Group(g)) => g.display.is_some(),
        Some(Element::Names(n)) => n.display.is_some(),
        _ => false,
    }
}

/// The queue roots of one bibliography entry: `[bib_entry]`. `None` when nothing rendered.
pub(crate) fn bib_entry_roots(
    fmt: &Markup,
    tree: IrTreeRef<'_, Markup>,
    bib: Option<&csl::Bibliography>,
) -> Option<MarkupBuild> {
    let (layout_seq, gv) = match tree.get_node()?.get() {
        (IR::Seq(seq), gv) if seq.is_layout => (seq, *gv),
        _ => return tree.flatten(fmt, None),
    };
    if !gv.should_render_tree(layout_seq.is_implicit_conditional()) {
        return None;
    }
    let sfa = bib.map_or(false, |b| b.second_field_align.is_some());
    let using_display = bib.map_or(false, first_element_has_display);

    let affixes = crate::renderer::decode_affixes(layout_seq.affixes.as_ref());
    let layout_prefix = affixes.as_ref().map_or("", |a| a.prefix.as_str());
    let layout_suffix = affixes.as_ref().map_or("", |a| a.suffix.as_str());

    let mut layout_children: Vec<Blob> = Vec::new();
    // Whether the child that takes the layout prefix / suffix rendered anything: when it did not,
    // citeproc-js puts them on an empty blob that `purgeEmptyBlobs` removes.
    let mut prefix_target_empty = false;
    let mut suffix_target_empty = false;
    let mut children = tree.children();
    if sfa {
        // JS:19651-19665, 19815: the first layout element in `bib_first`, the rest in `bib_other`.
        let first = if layout_seq.first_field_empty {
            None
        } else {
            children.next().and_then(|c| c.flatten(fmt, None))
        };
        let rest: Vec<Blob> = children
            .filter_map(|c| c.flatten(fmt, None))
            .flatten()
            .collect();
        match first {
            Some(first) => {
                let mut bib_first = fmt.with_display(first, Some(DisplayMode::LeftMargin), true);
                for b in bib_first.iter_mut() {
                    b.first_blob = true;
                }
                layout_children.extend(bib_first);
            }
            None => prefix_target_empty = true,
        }
        if rest.is_empty() {
            suffix_target_empty = true;
        } else {
            let other = fmt.with_display(
                smallvec::SmallVec::from_vec(rest),
                Some(DisplayMode::RightInline),
                true,
            );
            layout_children.extend(other);
        }
        if let Some(first) = layout_children.first_mut() {
            if !prefix_target_empty && !layout_prefix.is_empty() {
                let mut p = SmartString::from(layout_prefix);
                p.push_str(&first.prefix);
                first.prefix = p;
            }
        }
        if !suffix_target_empty {
            if let Some(last) = layout_children.last_mut() {
                last.suffix = layout_suffix.into();
            }
        }
    } else {
        prefix_target_empty = layout_seq.layout_head_blob;
        suffix_target_empty = layout_seq.layout_tail_blob;
        for child in children {
            if let Some(built) = child.flatten(fmt, None) {
                layout_children.extend(built);
            }
        }
        if layout_children.is_empty() {
            return None;
        }
        // JS:8945-8957
        if !prefix_target_empty && !layout_prefix.is_empty() {
            if let Some(first) = layout_children.first_mut() {
                let mut p = SmartString::from(layout_prefix);
                p.push_str(&first.prefix);
                first.prefix = p;
            }
        }
        if using_display && !suffix_target_empty {
            // JS:11388-11389
            if let Some(last) = layout_children.last_mut() {
                last.suffix = layout_suffix.into();
            }
        }
    }
    let mut layout = Blob::level(layout_children);
    if !sfa && !using_display {
        // JS:11390-11391: `topblob.strings.suffix = suffix` on the layout level
        layout.suffix = layout_suffix.into();
    }
    let entry: MarkupBuild = smallvec::smallvec![Blob::level(vec![layout])];
    // The decorations of the layout sit on `bib_entry` (JS:8880-8882): inside them go the layout
    // prefix and suffix.
    Some(fmt.with_format(entry, layout_seq.formatting))
}

/// Owned move-flattening variant of [`bib_entry_roots`] that consumes `tree` in-place
/// via [`IrTree::flatten_owned`] without cloning leaf `Vec<Blob>` payloads.
pub(crate) fn bib_entry_roots_owned(
    fmt: &Markup,
    tree: &mut IrTree<Markup>,
    bib: Option<&csl::Bibliography>,
) -> Option<MarkupBuild> {
    let root = tree.root;
    let arena = &mut tree.arena;
    let is_renderable_layout = match arena.get(root)?.get() {
        (IR::Seq(seq), gv) if seq.is_layout => {
            if !gv.should_render_tree(seq.is_implicit_conditional()) {
                return None;
            }
            true
        }
        _ => false,
    };
    if !is_renderable_layout {
        return IrTree::flatten_owned(root, arena, fmt, None);
    }
    let IR::Seq(layout_seq) =
        std::mem::replace(&mut arena.get_mut(root)?.get_mut().0, IR::Rendered(None))
    else {
        unreachable!()
    };

    let sfa = bib.map_or(false, |b| b.second_field_align.is_some());
    let using_display = bib.map_or(false, first_element_has_display);

    let affixes = crate::renderer::decode_affixes(layout_seq.affixes.as_ref());
    let layout_prefix = affixes.as_ref().map_or("", |a| a.prefix.as_str());
    let layout_suffix = affixes.as_ref().map_or("", |a| a.suffix.as_str());

    let mut layout_children: Vec<Blob> = Vec::new();
    let mut prefix_target_empty = false;
    let mut suffix_target_empty = false;
    let mut cur = arena.first_child(root);
    if sfa {
        let first = if layout_seq.first_field_empty {
            None
        } else if let Some(c) = cur {
            cur = arena.next_sibling(c);
            IrTree::flatten_owned(c, arena, fmt, None)
        } else {
            None
        };
        let mut rest = MarkupBuild::new();
        while let Some(c) = cur {
            cur = arena.next_sibling(c);
            if let Some(built) = IrTree::flatten_owned(c, arena, fmt, None) {
                rest.extend(built);
            }
        }
        match first {
            Some(first) => {
                let mut bib_first = fmt.with_display(first, Some(DisplayMode::LeftMargin), true);
                for b in bib_first.iter_mut() {
                    b.first_blob = true;
                }
                layout_children.extend(bib_first);
            }
            None => prefix_target_empty = true,
        }
        if rest.is_empty() {
            suffix_target_empty = true;
        } else {
            let other = fmt.with_display(rest, Some(DisplayMode::RightInline), true);
            layout_children.extend(other);
        }
        if let Some(first) = layout_children.first_mut() {
            if !prefix_target_empty && !layout_prefix.is_empty() {
                let mut p = SmartString::from(layout_prefix);
                p.push_str(&first.prefix);
                first.prefix = p;
            }
        }
        if !suffix_target_empty {
            if let Some(last) = layout_children.last_mut() {
                last.suffix = layout_suffix.into();
            }
        }
    } else {
        prefix_target_empty = layout_seq.layout_head_blob;
        suffix_target_empty = layout_seq.layout_tail_blob;
        while let Some(child) = cur {
            cur = arena.next_sibling(child);
            if let Some(built) = IrTree::flatten_owned(child, arena, fmt, None) {
                layout_children.extend(built);
            }
        }
        if layout_children.is_empty() {
            return None;
        }
        if !prefix_target_empty && !layout_prefix.is_empty() {
            if let Some(first) = layout_children.first_mut() {
                let mut p = SmartString::from(layout_prefix);
                p.push_str(&first.prefix);
                first.prefix = p;
            }
        }
        if using_display && !suffix_target_empty {
            if let Some(last) = layout_children.last_mut() {
                last.suffix = layout_suffix.into();
            }
        }
    }
    let mut layout = Blob::level(layout_children);
    if !sfa && !using_display {
        layout.suffix = layout_suffix.into();
    }
    let entry: MarkupBuild = smallvec::smallvec![Blob::level(vec![layout])];
    Some(fmt.with_format(entry, layout_seq.formatting))
}
