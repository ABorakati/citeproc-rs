use super::InlineElement;
use crate::output::micro_html::MicroNode;
use crate::String;

#[test]
fn normalise() {
    let mut nodes = vec![
        InlineElement::Text("a".into()),
        InlineElement::Text("b".into()),
    ];
    normalise_text_elements(&mut nodes);
    assert_eq!(&nodes[..], &[InlineElement::Text("ab".into())][..]);
    let mut nodes = vec![
        InlineElement::Micro(MicroNode::parse("a", &Default::default())),
        InlineElement::Micro(MicroNode::parse("b", &Default::default())),
    ];
    normalise_text_elements(&mut nodes);
    assert_eq!(&nodes[..], &[InlineElement::Text("ab".into())][..]);
}

/// The two punctuation characters (`is_punc`) that touch at the join of `base` and `suff`, if
/// both sides are punctuation.
///
/// Whitespace between them keeps them apart. citeproc-js merges punctuation only across a literal
/// adjacency: `mergeChars()` compares `slice(-1)` of the left string with `slice(0, 1)` of the
/// right one (`CSL.Output.Queue.adjust`, citeproc_commonjs.js:5963-6020, called from `leftward()`
/// :6107-6111 and `downward()` :6195-6248). `upward()` moves a trailing space of the last child
/// in front of the parent suffix (:6054-6064), so `T. ` + `.` stays `T. .` and `x, ` + `, ` stays
/// `x, , `.
fn adjacent_punc(base: &str, suff: &str) -> Option<(char, char)> {
    let last = base.chars().next_back().filter(|&c| is_punc(c))?;
    let first = suff.chars().next().filter(|&c| is_punc(c))?;
    Some((last, first))
}

/// What `FULL_MONTY_PLAIN` says about the pair, if it merges them: the replacement string.
fn merged_pair(last: char, first: char) -> Option<&'static str> {
    // Two punctuation characters (all ASCII), so 2 bytes.
    let pair = [last as u8, first as u8];
    FULL_MONTY_PLAIN.get(&pair[..]).copied().flatten()
}

fn smash_string_push(base: &mut String, suff: &str) {
    trace!("smash_string_push {:?} <- {:?}", base, suff);
    let Some((last, first)) = adjacent_punc(base, suff) else {
        // Whitespace on both sides of the join: keep one of the spaces. citeproc-js only drops
        // a space where a space meets a space (`upward`, `downward`, citeproc_commonjs.js:6044,
        // 6059, 6067, 6206, 6228, 6239). A run of spaces inside one affix or delimiter
        // (`delimiter=",  "`) stays whole, and its HTML `text_escape` (:22170) prints it as
        // U+00A0 and a space.
        // `downward()` and `upward()` compare the same character: a space meets a space, a
        // no-break space meets a no-break space (`PUNCT_OR_SPACE` holds both, :5853-5854).
        if !same_space_joint(base, suff) {
            base.push_str(suff);
            return;
        }
        let btrim = base.trim_end_matches(smash_trim);
        let b_spaces = base.len() - btrim.len();
        let trimmed_len = btrim.len();
        let keep_space_len = base[trimmed_len..]
            .chars()
            .next()
            .map_or(0, char::len_utf8);
        base.truncate(trimmed_len + keep_space_len);
        let suff = if b_spaces > 0 {
            suff.trim_start_matches(smash_trim)
        } else {
            suff
        };
        base.push_str(suff);
        return;
    };
    // Smash across the boundary
    if let Some(replacement) = merged_pair(last, first) {
        trace!("smash_string_push REPLACING {:?}{:?} with {:?}", last, first, replacement);
        base.truncate(base.len() - last.len_utf8());
        base.push_str(replacement);
        base.push_str(&suff[first.len_utf8()..]);
    } else {
        base.push_str(suff);
    }
}

fn smash_trim(c: char) -> bool {
    c == ' ' || c == '\u{a0}'
}

#[cfg(test)]
fn smash_just_punc(base: &mut String, suff: &mut String) {
    smash_just_punc_inner(base, suff, false);
}

fn smash_just_punc_inner(base: &mut String, suff: &mut String, preserve_outer_space: bool) {
    trace!("smash_just_punc {:?} <- {:?}", base, suff);
    let Some((last, first)) = adjacent_punc(base, suff) else {
        let strim_len = if same_space_joint(base, suff) {
            suff.chars()
                .take_while(|&c| smash_trim(c))
                .map(|c| c.len_utf8())
                .sum::<usize>()
        } else {
            0
        };
        // As in `smash_string_push`: a run of spaces in `base` only shrinks where `suff` also
        // starts with a space.
        if strim_len == 0 {
            return;
        }
        let btrim = base.trim_end_matches(smash_trim);
        let trimmed_len = btrim.len();
        let b_spaces = base.len() - trimmed_len;
        let keep_space_len = base[trimmed_len..]
            .chars()
            .next()
            .map_or(0, char::len_utf8);
        base.truncate(trimmed_len + keep_space_len);
        // Match citeproc-js `queue.js:1167` (`!childDecorations`): do not strip a leading
        // space on a following sibling across a formatted tag boundary (e.g. `<i>..., </i> ACM`).
        if !preserve_outer_space && b_spaces > 0 && strim_len > 0 {
            *suff = suff[strim_len..].into();
        }
        return;
    };
    // Smash across the boundary
    if let Some(replacement) = merged_pair(last, first) {
        // A suffix migrates into a decorated child only when the pair merges into ONE character
        // (`allowMigration`, `blobHasDescendantMergingPunctuation`, citeproc_commonjs.js:5917-5933,
        // 6184-6204). `<b>,</b>` followed by `.` stays apart: `,.` is two characters.
        if preserve_outer_space && replacement.chars().count() > 1 {
            return;
        }
        trace!("smash_just_punc REPLACING {:?}{:?} with {:?}", last, first, replacement);
        base.truncate(base.len() - last.len_utf8());
        base.push_str(replacement);
        *suff = suff[first.len_utf8()..].into();
    }
}

#[cfg(test)]
mod smash_tests {
    use super::*;

    #[test]
    fn smash_just_punc_keeps_punctuation_apart_across_whitespace() {
        // citeproc-js merges only literally adjacent punctuation (`mergeChars()`), so whitespace
        // between two periods keeps both.
        for (b, s) in [("Foo.", " ."), ("Foo.", " . bar"), ("Foo.", "\u{a0}."), ("Foo. ", ".")] {
            let mut base = String::from(b);
            let mut suff = String::from(s);
            smash_just_punc(&mut base, &mut suff);
            assert_eq!((base.as_str(), suff.as_str()), (b, s));
        }

        let mut base = String::from("Foo.");
        let mut suff = String::from(". bar");
        smash_just_punc(&mut base, &mut suff);
        assert_eq!((base.as_str(), suff.as_str()), ("Foo.", " bar"));
    }

    #[test]
    fn smash_collapses_multiple_spaces_safely_with_nbsp() {
        let mut base = String::from("Foo   ");
        smash_string_push(&mut base, "  bar");
        assert_eq!(base, "Foo bar");

        let mut base = String::from("Foo\u{a0} ");
        smash_string_push(&mut base, " bar");
        assert_eq!(base, "Foo\u{a0}bar");

        let mut base = String::from("Foo   ");
        let mut suff = String::from("  bar");
        smash_just_punc(&mut base, &mut suff);
        assert_eq!(base, "Foo ");
        assert_eq!(suff, "bar");

        let mut base = String::from("Foo\u{a0} ");
        let mut suff = String::from(" bar");
        smash_just_punc(&mut base, &mut suff);
        assert_eq!(base, "Foo\u{a0}");
        assert_eq!(suff, "bar");
    }

    #[test]
    fn smash_string_push_merges_only_literally_adjacent_punctuation() {
        for (b, s, want) in [
            // whitespace between the two marks keeps both (`<i>T</i>, , 1965`, `(n.d.). .`)
            ("T, ", ", 1965", "T, , 1965"),
            ("T. ", ".", "T. ."),
            ("T. ", ". CT", "T. . CT"),
            ("vol. 489. ", ", p. 143", "vol. 489. , p. 143"),
            ("T,", " ,x", "T, ,x"),
            // adjacent marks merge as in `punctuation_FullMontyPlain`
            ("T.", ". CT", "T. CT"),
            ("T,", ", x", "T, x"),
            ("T:", ".", "T:"),
            // an abbreviation period keeps the comma (`ed., `)
            ("ed.", ", ", "ed., "),
        ] {
            let mut base = String::from(b);
            smash_string_push(&mut base, s);
            assert_eq!(base, want, "{:?} + {:?}", b, s);
        }
    }

    /// citeproc-js escapes each affix and delimiter on its own, so a run of spaces inside one of
    /// them is never merged away: style acta-adriatica (`<group delimiter=",  ">`) prints
    /// "preprint,\u{a0} Cold Spring Harbor Laboratory" in HTML.
    #[test]
    fn smash_keeps_a_run_of_spaces_from_one_delimiter() {
        use crate::output::markup::Markup;
        use crate::output::OutputFormat;

        let mut base = String::from("preprint,  ");
        smash_string_push(&mut base, "Cold");
        assert_eq!(base, "preprint,  Cold");

        let mut base = String::from("preprint,  ");
        let mut suff = String::from("Cold");
        smash_just_punc(&mut base, &mut suff);
        assert_eq!((base.as_str(), suff.as_str()), ("preprint,  ", "Cold"));

        let fmt = Markup::test_html();
        let rendered = fmt.output(
            fmt.seq([
                fmt.plain("preprint"),
                fmt.plain(",  "),
                fmt.plain("Cold Spring Harbor Laboratory"),
            ]),
            false,
        );
        assert_eq!(rendered, "preprint,\u{a0} Cold Spring Harbor Laboratory");
    }

    /// citeproc-js 1.4.63 (style british-journal-of-haematology): a bold `,` followed by the
    /// layout suffix `.` prints `<b>,</b>.`. A suffix only migrates into a decorated child when
    /// the two marks merge into one character (`allowMigration`, citeproc_commonjs.js:5917-5933,
    /// 6184-6204), and `,.` has two.
    #[test]
    fn two_character_punctuation_stays_outside_a_decorated_node() {
        use crate::output::markup::Markup;
        use crate::output::OutputFormat;
        use csl::{FontWeight, Formatting};

        let fmt = Markup::test_html();
        let bold = Formatting {
            font_weight: Some(FontWeight::Bold),
            ..Default::default()
        };
        let rendered = fmt.output(
            fmt.seq([fmt.with_format(fmt.plain(","), Some(bold)), fmt.plain(".")]),
            false,
        );
        assert_eq!(rendered, "<b>,</b>.");
    }

    #[test]
    fn phase7_piq_outside_formatted_and_space_and_left_margin_punc() {
        use crate::output::markup::Markup;
        use crate::output::{LocalizedQuotes, OutputFormat};
        use csl::{DisplayMode, FontStyle, Formatting};

        let fmt = Markup::test_html();
        let italic = Formatting {
            font_style: Some(FontStyle::Italic),
            ..Default::default()
        };

        // 1. annals-of-the-new-york-academy-of-sciences: period moves inside quotes, OUTSIDE <i>
        let title = fmt.with_format(
            fmt.ingest("<i>Elements</i> of philosophy in outline", &Default::default()),
            Some(italic),
        );
        let quoted_title = fmt.quoted(title, LocalizedQuotes::default());
        let rendered = fmt.output(fmt.seq([quoted_title, fmt.plain(". ")]), true);
        assert_eq!(
            rendered,
            "“<i><span style=\"font-style:normal;\">Elements</span> of philosophy in outline</i>.” "
        );

        // When inside <i> already ends with punctuation (`?` + `.` -> `?`), keep `?` inside <i>
        let title_q = fmt.with_format(fmt.plain("Really?"), Some(italic));
        let quoted_q = fmt.quoted(title_q, LocalizedQuotes::default());
        assert_eq!(
            fmt.output(fmt.seq([quoted_q, fmt.plain(".")]), true),
            "“<i>Really?</i>”"
        );

        // When inside <i> ends with `.` and outside is `,` -> keep `.` inside <i>, add `,` outside <i>
        let title_dot = fmt.with_format(fmt.plain("Etc."), Some(italic));
        let quoted_dot = fmt.quoted(title_dot, LocalizedQuotes::default());
        assert_eq!(
            fmt.output(fmt.seq([quoted_dot, fmt.plain(", ")]), true),
            "“<i>Etc.</i>,” "
        );

        // 2. aerosol-science-and-technology: space preserved across non-empty formatted boundary
        let container = fmt.with_format(fmt.plain(", in Proc., "), Some(italic));
        let rendered_space = fmt.output(fmt.seq([container, fmt.plain(" ACM")]), false);
        assert_eq!(rendered_space, "<i>, in Proc., </i> ACM");

        // Empty formatting (e.g. stripped orphan normal) still collapses duplicate spaces
        let unformatted = fmt.with_format(fmt.plain("foo "), Some(Formatting::default()));
        assert_eq!(
            fmt.output(fmt.seq([unformatted, fmt.plain(" bar")]), false),
            "foo bar"
        );

        // 3. angewandte-chemie: leading comma in csl-right-inline migrates leftward to csl-left-margin
        let left = fmt.with_display(fmt.plain("32."), Some(DisplayMode::LeftMargin), true);
        let right = fmt.with_display(
            fmt.seq([
                fmt.plain(", "),
                fmt.with_format(fmt.plain("Data Protection Act 2018"), Some(italic)),
                fmt.plain(", 2018."),
            ]),
            Some(DisplayMode::RightInline),
            true,
        );
        assert_eq!(
            fmt.output(fmt.seq([left, right]), false),
            "\n    <div class=\"csl-left-margin\">32.,</div><div class=\"csl-right-inline\"> <i>Data Protection Act 2018</i>, 2018.</div>\n  "
        );

        // Leading space (not punctuation) in csl-right-inline is untouched when left-margin doesn't end with space
        let left2 = fmt.with_display(fmt.plain("[1]"), Some(DisplayMode::LeftMargin), true);
        let right2 = fmt.with_display(fmt.plain(" B. D’Arcus"), Some(DisplayMode::RightInline), true);
        assert_eq!(
            fmt.output(fmt.seq([left2, right2]), false),
            "<div class=\"csl-left-margin\">[1]</div><div class=\"csl-right-inline\"> B. D’Arcus</div>"
        );

        // 4. din-1505-2-alphanumeric: duplicate leading space in csl-right-inline stripped when csl-left-margin ends with space
        let left3 = fmt.with_display(fmt.plain("[Data18] "), Some(DisplayMode::LeftMargin), true);
        let right3 = fmt.with_display(fmt.plain(" Data Protection Act 2018."), Some(DisplayMode::RightInline), true);
        assert_eq!(
            fmt.output(fmt.seq([left3, right3]), false),
            "<div class=\"csl-left-margin\">[Data18] </div><div class=\"csl-right-inline\">Data Protection Act 2018.</div>"
        );

        // 5. wolters-kluwerbrede: leading comma after csl-block migrates leftward inside csl-block
        let blk = fmt.with_display(
            fmt.seq([
                fmt.with_format(fmt.plain("Efficient indexing at scale"), Some(italic)),
                fmt.plain(" 2021"),
            ]),
            Some(DisplayMode::Block),
            true,
        );
        assert_eq!(
            fmt.output(fmt.seq([blk, fmt.plain(", ACM 2021, p. 201-210.")]), false),
            "<div class=\"csl-block\"><i>Efficient indexing at scale</i> 2021,</div> ACM 2021, p. 201-210."
        );
    }

    #[test]
    fn phase9_formatted_punc_ellipsis_and_div_boundaries() {
        use crate::output::links::try_link_affixed_opt;
        use crate::output::markup::Markup;
        use crate::output::{LocalizedQuotes, OutputFormat};
        use csl::{DisplayMode, FontStyle, Formatting, Variable};

        let fmt = Markup::test_html();
        let italic = Formatting {
            font_style: Some(FontStyle::Italic),
            ..Default::default()
        };

        // 1. Multiple consecutive periods after formatted span ending in period
        // (e.g. `<i>art. cit.</i>` + `.` + `.`, or `<i>ed.</i>` + `.` + `. ` + `<i>Handbook</i>`)
        let art_cit = fmt.with_format(fmt.plain("art. cit."), Some(italic));
        assert_eq!(
            fmt.output(fmt.seq([art_cit, fmt.plain("."), fmt.plain(".")]), false),
            "<i>art. cit.</i>"
        );
        let ed = fmt.with_format(fmt.plain("ed."), Some(italic));
        let handbook = fmt.with_format(fmt.plain("Handbook"), Some(italic));
        assert_eq!(
            fmt.output(
                fmt.seq([ed, fmt.plain("."), fmt.plain(". "), handbook]),
                false
            ),
            "<i>ed.</i> <i>Handbook</i>"
        );

        // 2. Literal ellipsis `...` after closing quote must not be smashed to `..`
        let fr_quotes = LocalizedQuotes {
            outer: ("«\u{a0}".into(), "\u{a0}»".into()),
            ..Default::default()
        };
        let q_title = fmt.quoted(fmt.plain("Renal outcomes"), fr_quotes);
        assert_eq!(
            fmt.output(fmt.seq([q_title, fmt.plain("..."), fmt.plain(", p. 48.")]), false),
            "«\u{a0}Renal outcomes\u{a0}»..., p. 48."
        );
        let q_title_en = fmt.quoted(fmt.plain("Renal outcomes"), LocalizedQuotes::default());
        assert_eq!(
            fmt.output(fmt.seq([q_title_en, fmt.plain("...")]), true),
            "“Renal outcomes”..."
        );

        // 3. Trailing period after display div ending in a Link migrates inside `</div>`
        let (url_link, _) =
            try_link_affixed_opt(Variable::URL, "https://example.org/guidance/data-sharing", None)
                .unwrap();
        let left_link = fmt.with_display(fmt.link(url_link), Some(DisplayMode::LeftMargin), true);
        assert_eq!(
            fmt.output(fmt.seq([left_link, fmt.plain(".")]), false),
            "\n    <div class=\"csl-left-margin\">https://example.org/guidance/data-sharing.</div>"
        );

        // 4. Leading duplicate period inside display block after text ending in period is suppressed
        let blk_url = fmt.with_display(
            fmt.plain(". https://doi.org/10.1101/x"),
            Some(DisplayMode::Block),
            true,
        );
        assert_eq!(
            fmt.output(fmt.seq([fmt.plain("bioRxiv."), blk_url]), false),
            "bioRxiv.\n<div class=\"csl-block\"> https://doi.org/10.1101/x</div>"
        );

        // 5. Trailing layout period migrates inside display div even when div ends with space
        let left_sp = fmt.with_display(
            fmt.plain("2001 Smith v Jones. "),
            Some(DisplayMode::LeftMargin),
            true,
        );
        assert_eq!(
            fmt.output(fmt.seq([left_sp, fmt.plain(".")]), false),
            "<div class=\"csl-left-margin\">2001 Smith v Jones. .</div>"
        );
    }
}

impl InlineElement {
    // If returns Some, insert the string before the micro.
    fn normalise_micro_single_text(&mut self) -> Option<Vec<InlineElement>> {
        if let InlineElement::Micro(ref mut m) = self {
            let len = m.len();
            if len == 1 {
                if let Some(text) = m.first_mut().unwrap().take_text() {
                    *self = InlineElement::Text(text);
                    return Some(Vec::new());
                }
            } else if len > 1 {
                let mut vec = vec![];
                while let Some(text) = m.first_mut().unwrap().take_text() {
                    m.remove(0);
                    vec.push(InlineElement::Text(text));
                }
                if vec.len() > 0 {
                    return Some(vec);
                }
            }
        }
        None
    }
}

/// Keeps a group delimiter that ends in punctuation apart from punctuation that starts the next
/// child (its prefix, or its own text). citeproc-js never merges the two: `downward()` copies the
/// delimiter's first character onto the *previous* sibling's suffix without merging it
/// (citeproc_commonjs.js:6149-6158) and only drops a character that repeats exactly
/// (`upward()`, :6065-6072); `leftward()` skips siblings under a delimiter (:6097). A group
/// `delimiter=";"` over `<text variable="page" prefix=":"/>` therefore gives `;:A4`.
///
/// The next child's leading text is moved into the delimiter text, so that no later step sees
/// the boundary (as in [`prepend_prefix`]). A repeated character is left to the usual merge.
pub fn keep_delimiter_apart(delim: &mut Vec<InlineElement>, next: &mut Vec<InlineElement>) {
    let Some(InlineElement::Text(dtext)) = delim.last_mut() else {
        return;
    };
    let Some(last) = dtext.chars().next_back().filter(|&c| is_punc(c)) else {
        return;
    };
    let Some(InlineElement::Micro(micros)) = next.first_mut() else {
        return;
    };
    let Some(MicroNode::Text(lead)) = micros.first_mut() else {
        return;
    };
    match lead.chars().next() {
        Some(first) if is_punc(first) && first != last => {
            dtext.push_str(lead.as_str());
            lead.clear();
        }
        _ => return,
    }
    micros.remove(0);
    if micros.is_empty() {
        next.remove(0);
    }
}

pub fn normalise_text_elements(slice: &mut Vec<InlineElement>) {
    splice_numeric_chains(slice);
    absorb_pinned_suffix_spaces(slice);
    split_delimiter_spaces(slice);
    let mut ix = 0;
    for inl in slice.iter_mut() {
        match inl {
            InlineElement::Micro(micros) => normalise_text_elements_micro(micros),
            _ => {}
        }
    }
    while ix < slice.len().saturating_sub(1) {
        let mut pop_tail = false;
        if let Some(head) = slice.get_mut(ix) {
            if let Some(before_head) = head.normalise_micro_single_text() {
                drop(slice.splice(ix..ix, before_head.into_iter()));
                continue;
            }
        }
        if let Some(tail_head) = slice.get_mut(ix + 1) {
            if let Some(before) = tail_head.normalise_micro_single_text() {
                drop(slice.splice(ix + 1..ix + 1, before.into_iter()));
                continue;
            }
        }
        if let Some((head, tail)) = (&mut slice[ix..]).split_first_mut() {
            if let Some(head_2) = tail.first_mut() {
                match (head, head_2) {
                    (InlineElement::Text(s), InlineElement::Text(s2)) => {
                        if !escaped_apart(s, s2) {
                            smash_string_push(s, &s2);
                            pop_tail = true;
                        }
                    }
                    (InlineElement::Formatted(children, f), InlineElement::Text(s2)) => {
                        let has_tags = *f != csl::Formatting::default()
                            || pin_of_parts(children, f).is_some();
                        match children.last_mut().and_then(find_string_right_f) {
                            Some(s1) => smash_just_punc_inner(s1, s2, has_tags),
                            None => {}
                        }
                        if s2.is_empty() {
                            pop_tail = true;
                        }
                    }
                    (InlineElement::Formatted(children, f), InlineElement::Micro(ms2)) => {
                        trace!("formatted, micro");
                        let has_tags = *f != csl::Formatting::default()
                            || pin_of_parts(children, f).is_some();
                        match children.last_mut().and_then(find_string_right_f) {
                            Some(s1) => match ms2.first_mut().and_then(find_string_left_micro) {
                                Some(s2) => smash_just_punc_inner(s1, s2, has_tags),
                                None => {}
                            },
                            None => {}
                        }
                        while matches!(ms2.first(), Some(MicroNode::Text(t)) if t.is_empty()) {
                            ms2.remove(0);
                        }
                        if ms2.is_empty() {
                            pop_tail = true;
                        }
                    }
                    (InlineElement::Text(s1), InlineElement::Div(_, right)) => {
                        migrate_leftward_punc_from_div_to_str(s1, right);
                    }
                    (InlineElement::Micro(ms1), InlineElement::Div(_, right)) => {
                        if let Some(MicroNode::Text(s1)) = ms1.last_mut() {
                            migrate_leftward_punc_from_div_to_str(s1, right);
                        }
                    }
                    (InlineElement::Div(_, left), InlineElement::Div(_, right)) => {
                        migrate_leftward_across_div_pair(left, right);
                    }
                    (InlineElement::Div(_, left), InlineElement::Text(s2)) => {
                        migrate_leftward_punc_into_div_str(left, s2);
                        if s2.is_empty() {
                            pop_tail = true;
                        }
                    }
                    (InlineElement::Div(_, left), InlineElement::Micro(ms2)) => {
                        if let Some(s2) = ms2.first_mut().and_then(find_string_left_micro) {
                            migrate_leftward_punc_into_div_str(left, s2);
                        }
                        while matches!(ms2.first(), Some(MicroNode::Text(t)) if t.is_empty()) {
                            ms2.remove(0);
                        }
                        if ms2.is_empty() {
                            pop_tail = true;
                        }
                    }
                    (InlineElement::Micro(ms), InlineElement::Micro(ms2)) => {
                        // Only join if it doesn't end with a quoted
                        let apart = match (ms.last(), ms2.first()) {
                            (Some(MicroNode::Text(a)), Some(MicroNode::Text(b))) => {
                                escaped_apart(a, b)
                            }
                            _ => false,
                        };
                        if !apart
                            && ms.last().map_or(false, |x| match x {
                                MicroNode::Text(_) => true,
                                _ => false,
                            })
                        {
                            ms.extend(ms2.drain(..));
                            pop_tail = true;
                        }
                    }
                    _ => {}
                }
            }
        }
        if pop_tail {
            slice.remove(ix + 1);
            continue;
        }
        ix += 1;
    }
    for inl in slice.iter_mut() {
        match inl {
            InlineElement::Quoted { inlines, .. }
            | InlineElement::Div(_, inlines)
            | InlineElement::Formatted(inlines, _) => normalise_text_elements(inlines),
            InlineElement::Micro(micros) => normalise_text_elements_micro(micros),
            _ => {}
        }
    }
}

/// Two strings that citeproc-js escapes on its own (`text_escape` runs per string,
/// citeproc_commonjs.js:5457, :5565) and whose joint is no space it removes: a whitespace
/// character ends the first and a no-break space (or another whitespace that is no `" "`)
/// starts the second. Merged, the `\s\s` of `text_escape` would pair them.
fn escaped_apart(a: &str, b: &str) -> bool {
    a.chars().next_back().map_or(false, char::is_whitespace)
        && b.chars().next().map_or(false, char::is_whitespace)
        && !same_space_joint(a, b)
}

/// Whether `a` ends and `b` starts with the same space character (`" "` or U+00A0).
fn same_space_joint(a: &str, b: &str) -> bool {
    match (a.chars().next_back(), b.chars().next()) {
        (Some(x), Some(y)) => x == y && smash_trim(x),
        _ => false,
    }
}

pub fn normalise_text_elements_micro(slice: &mut Vec<MicroNode>) {
    let mut ix = 0;
    while ix < slice.len().saturating_sub(1) {
        let mut pop_tail = false;
        if let Some((head, tail)) = (&mut slice[ix..]).split_first_mut() {
            if let Some(head_2) = tail.first_mut() {
                match (head, head_2) {
                    (MicroNode::Text(ref mut s), MicroNode::Text(s2)) => {
                        smash_string_push(s, &s2);
                        pop_tail = true;
                    }
                    _ => {}
                }
            }
        }
        if pop_tail {
            slice.remove(ix + 1);
        } else {
            ix += 1;
        }
    }
    for inl in slice.iter_mut() {
        match inl {
            MicroNode::Quoted { children, .. }
            | MicroNode::NoDecor(children)
            | MicroNode::NoCase(children)
            | MicroNode::Formatted(children, _) => normalise_text_elements_micro(children),
            _ => {}
        }
    }
}

/// A delimiter that starts with the character a decorated node's suffix ends with absorbs it
/// (`downward()`, citeproc_commonjs.js:6225-6232: the child's suffix loses its last character).
/// Called before the nodes merge, while delimiters are still the only plain [`InlineElement::Text`]
/// that follow such a suffix.
///
/// The same rule runs on a space that [`upward_last_space`] moved up exactly one level: its
/// carrier's last child is the node whose suffix still ends with a space, so the moved space is
/// dropped (:6206). A space that climbed further has no such child under it and stays.
fn absorb_pinned_suffix_spaces(slice: &mut Vec<InlineElement>) {
    let mut ix = 0;
    while ix < slice.len() {
        let absorbed = if moved_depth(&slice[ix]) == Some(2) {
            ix > 0
                && last_text(&slice[ix - 1])
                    .and_then(|s| s.chars().next_back())
                    .map_or(false, |c| c == ' ')
        } else {
            match (pin_of(&slice[ix]), slice.get(ix + 1)) {
                (Some((Pin::DecoratedSuffix, spaces)), Some(InlineElement::Text(next))) => spaces
                    .chars()
                    .next_back()
                    .map_or(false, |c| next.starts_with(c)),
                _ => false,
            }
        };
        if absorbed {
            slice.remove(ix);
        } else {
            ix += 1;
        }
    }
}

/// A delimiter that starts with a space, after a suffix that ends with one: citeproc-js drops
/// the last character of the child's suffix and keeps the whole delimiter (`downward()`,
/// citeproc_commonjs.js:6225-6232), and the two are escaped on their own (:5457, :5513), so
/// `thesis,  ` + ` ` prints as two plain spaces. The delimiter's spaces become a node the later
/// merges leave alone. Only a [`InlineElement::Micro`] before it is an affix: content edges are
/// pinned ([`pin_content_edges`]).
fn split_delimiter_spaces(slice: &mut Vec<InlineElement>) {
    let mut ix = 1;
    while ix < slice.len() {
        let lead = match &slice[ix] {
            InlineElement::Text(d) if d.starts_with(' ') => {
                d.len() - d.trim_start_matches(smash_trim).len()
            }
            _ => 0,
        };
        let ends_in_space = lead > 0
            && matches!(
                &slice[ix - 1],
                InlineElement::Micro(nodes)
                    if matches!(nodes.last(), Some(MicroNode::Text(s)) if s.ends_with(' '))
            );
        if !ends_in_space {
            ix += 1;
            continue;
        }
        if let InlineElement::Micro(nodes) = &mut slice[ix - 1] {
            if let Some(MicroNode::Text(s)) = nodes.last_mut() {
                s.truncate(s.len() - 1);
                if s.is_empty() {
                    nodes.pop();
                }
            }
        }
        let (spaces, rest) = match &slice[ix] {
            InlineElement::Text(d) => (String::from(&d[..lead]), String::from(&d[lead..])),
            _ => unreachable!(),
        };
        let rest_is_empty = rest.is_empty();
        let mut repl = vec![pinned_space(Pin::Content, &spaces)];
        if !rest.is_empty() {
            repl.push(InlineElement::Text(rest));
        }
        let n = repl.len();
        let last_space = spaces.chars().next_back();
        drop(slice.splice(ix..=ix, repl));
        ix += n;
        // The delimiter now ends with a space: the next child's prefix loses a leading one
        // (`downward()`, :6218-6224).
        if rest_is_empty {
            if let Some(InlineElement::Micro(nodes)) = slice.get_mut(ix) {
                if let Some(MicroNode::Text(s)) = nodes.first_mut() {
                    if s.chars().next() == last_space {
                        s.remove(0);
                        if s.is_empty() {
                            nodes.remove(0);
                        }
                    }
                }
            }
        }
    }
}

/// Replaces each [`InlineElement::Numeric`] in `slice` by its joined chain
/// ([`join_numeric_chain`]), so that the rest of the punctuation pass sees plain nodes.
fn splice_numeric_chains(slice: &mut Vec<InlineElement>) {
    let mut ix = 0;
    while ix < slice.len() {
        if !matches!(slice[ix], InlineElement::Numeric(_)) {
            ix += 1;
            continue;
        }
        if let InlineElement::Numeric(chain) = slice.remove(ix) {
            // The number and its own suffix only: the next node is the number's own sibling.
            let is_blob = chain_is_blob(&chain);
            let joined = join_numeric_chain(chain);
            let n = joined.len();
            drop(slice.splice(ix..ix, joined));
            ix += n;
            if is_blob && n > 0 {
                keep_space_after_number(slice, ix);
            }
        }
    }
}

/// citeproc-js drops a space that starts a sibling's prefix and repeats the space that ends the
/// suffix before it, but not after a number (`downward()`, `!blobIsNumber(child)`,
/// citeproc_commonjs.js:6236), so `<text variable="issue" suffix=", "/>` and
/// `<text variable="page" prefix=" s. "/>` give `2,  s. 56`. A group delimiter is another rule
/// (:6225-6232, without that check), so only a prefix (a [`InlineElement::Micro`]; delimiters are
/// [`InlineElement::Text`]) is kept. The kept space goes into a node without formatting at
/// `ix`, which the later steps do not merge with the space before it.
fn keep_space_after_number(slice: &mut Vec<InlineElement>, ix: usize) {
    let space = slice[..ix]
        .last()
        .and_then(last_text)
        .and_then(|s| s.chars().next_back())
        .filter(|&c| smash_trim(c));
    let Some(space) = space else {
        return;
    };
    let Some(InlineElement::Micro(next)) = slice.get_mut(ix) else {
        return;
    };
    let Some(s) = next.first_mut().and_then(find_string_left_micro) else {
        return;
    };
    if !s.starts_with(space) {
        return;
    }
    *s = s[space.len_utf8()..].into();
    remove_empty_left(slice, ix);
    let mut buf = [0u8; 4];
    slice.insert(
        ix,
        InlineElement::Formatted(
            vec![InlineElement::Text(space.encode_utf8(&mut buf).into())],
            csl::Formatting::default(),
        ),
    );
}

/// `chain` holds a number and, after it, the suffixes of the nodes that end in it, innermost
/// first ([`append_suffix`]). citeproc-js keeps the number as a `CSL.NumericBlob` while it moves
/// punctuation, and never merges a parent's suffix into a child that ends in a number
/// (`downward()`, `if (!blobEndsInNumber(child))`, citeproc_commonjs.js:6193), so `8` + `:` + `.`
/// stays `8:.`. Only its duplicate controls run on each suffix, outermost first because
/// `downward()` works top-first (:6206-6224):
/// 1. a space that ends the child's suffix and starts the parent's is kept once (:6206, and
///    `upward()` :6054-6064);
/// 2. when the child's suffix starts with punctuation or a space and ends with the character the
///    parent's suffix starts with, the parent's suffix loses its last character (:6209-6219);
/// 3. a punctuation mark that starts the parent's suffix and repeats the last character of the
///    nearest non-empty suffix below it, or of the text below it, is dropped (`matchLastChar`,
///    :5935-5961, :6221-6224).
///
/// Before them runs `upward()` (:6054-6064), bottom first: a space that ends a suffix moves to
/// the start of the parent's suffix, once (`8–93` + `.` + `. ` gives `8–93.` + `.` + ` `, and the
/// rules then leave `8–93. `). The last suffix's parent lies outside the chain, so an empty slot
/// stands for it.
///
/// Rules 1 and 2 read the child's own suffix, so they do not run against the number itself.
/// `chain[1]` is the number's own suffix, empty when it has none (`own_suffix_slot` in the
/// renderer); a group or macro around it adds its own, empty or not (`numeric_group_slot`).
/// The suffixes are then appended as they are, and the result replaces the `Numeric` in its
/// parent.
fn join_numeric_chain(mut chain: Vec<InlineElement>) -> Vec<InlineElement> {
    chain.push(InlineElement::Micro(Vec::new()));
    for k in 1..chain.len() - 1 {
        let (left, right) = chain.split_at_mut(k + 1);
        if let (InlineElement::Micro(child), InlineElement::Micro(parent)) =
            (&mut left[k], &mut right[0])
        {
            upward_space(child, parent);
        }
    }
    for k in (1..chain.len()).rev() {
        let (left, right) = chain.split_at_mut(k);
        let (child_first, child_last) = if k > 1 {
            let child = &left[k - 1];
            (
                first_text(child).and_then(|s| s.chars().next()),
                last_text(child).and_then(|s| s.chars().next_back()),
            )
        } else {
            (None, None)
        };
        let below_last = left
            .iter()
            .rev()
            .filter_map(last_text)
            .find_map(|s| s.chars().next_back());
        if let InlineElement::Micro(parent) = &mut right[0] {
            numeric_suffix_dupes(child_first, child_last, below_last, parent);
        }
    }
    let mut out: Vec<InlineElement> = Vec::with_capacity(chain.len());
    for el in chain {
        match el {
            InlineElement::Micro(suffix) if !out.is_empty() => {
                if !suffix.is_empty() {
                    append_numeric_suffix(&mut out, suffix);
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// The duplicate controls of [`join_numeric_chain`] for one parent suffix: `child_first` and
/// `child_last` are the ends of the child's suffix (`None` for the number itself), `below_last`
/// is the last character below the parent's suffix.
fn numeric_suffix_dupes(
    child_first: Option<char>,
    child_last: Option<char>,
    below_last: Option<char>,
    parent: &mut Vec<MicroNode>,
) {
    if child_last == Some(' ') {
        if let Some(MicroNode::Text(p)) = parent.first_mut() {
            if p.starts_with(' ') {
                p.remove(0);
            }
        }
    }
    let child_starts_punc_or_space =
        child_first.map_or(false, |c| is_punc(c) || c == ' ' || c == '\u{a0}');
    if child_starts_punc_or_space {
        if let (Some(c), [MicroNode::Text(p)]) = (child_last, parent.as_mut_slice()) {
            if p.starts_with(c) {
                p.pop();
            }
        }
    }
    if let (Some(c), Some(MicroNode::Text(p))) = (below_last, parent.first_mut()) {
        if is_punc(c) && p.starts_with(c) {
            p.remove(0);
        }
    }
    parent.retain(|m| !matches!(m, MicroNode::Text(t) if t.is_empty()));
}

/// Appends one suffix of a number chain to `out` without merging its punctuation. Leading plain
/// text joins the text before it, so no later step sees a boundary there. When the text before
/// sits inside formatting and both sides are punctuation, the suffix goes into a node without
/// formatting, which the later steps do not merge into what precedes it.
fn append_numeric_suffix(out: &mut Vec<InlineElement>, mut suffix: Vec<MicroNode>) {
    if let Some(MicroNode::Text(_)) = suffix.first() {
        let prev = match out.last_mut() {
            Some(InlineElement::Text(prev)) => Some(prev),
            Some(InlineElement::Micro(prev_nodes)) => match prev_nodes.last_mut() {
                Some(MicroNode::Text(prev)) => Some(prev),
                _ => None,
            },
            _ => None,
        };
        if let Some(prev) = prev {
            if let MicroNode::Text(first) = suffix.remove(0) {
                prev.push_str(&first);
            }
            if !suffix.is_empty() {
                out.push(InlineElement::Micro(suffix));
            }
            return;
        }
    }
    let left_punc = out
        .last()
        .and_then(last_text)
        .and_then(|s| s.chars().next_back())
        .map_or(false, is_punc);
    let right_punc = suffix
        .first()
        .and_then(first_text_micro)
        .and_then(|s| s.chars().next())
        .map_or(false, is_punc);
    if left_punc && right_punc {
        out.push(InlineElement::Formatted(
            vec![InlineElement::Micro(suffix)],
            csl::Formatting::default(),
        ));
    } else {
        out.push(InlineElement::Micro(suffix));
    }
}

/// The text `el` ends with, through formatting and numbers. A quote or a link ends in no text.
fn last_text(el: &InlineElement) -> Option<&str> {
    match el {
        InlineElement::Text(s) => Some(s.as_str()),
        InlineElement::Micro(nodes) => nodes.last().and_then(last_text_micro),
        InlineElement::Formatted(inner, _)
        | InlineElement::Div(_, inner)
        | InlineElement::Numeric(inner) => inner.last().and_then(last_text),
        InlineElement::Quoted { .. } | InlineElement::Linked(_) => None,
    }
}

fn last_text_micro(m: &MicroNode) -> Option<&str> {
    match m {
        MicroNode::Text(s) => Some(s.as_str()),
        MicroNode::Formatted(children, _)
        | MicroNode::NoCase(children)
        | MicroNode::NoDecor(children) => children.last().and_then(last_text_micro),
        MicroNode::Quoted { .. } => None,
    }
}

/// The text `el` starts with, through formatting and numbers.
fn first_text(el: &InlineElement) -> Option<&str> {
    match el {
        InlineElement::Text(s) => Some(s.as_str()),
        InlineElement::Micro(nodes) => nodes.first().and_then(first_text_micro),
        InlineElement::Formatted(inner, _)
        | InlineElement::Div(_, inner)
        | InlineElement::Numeric(inner) => inner.first().and_then(first_text),
        InlineElement::Quoted { .. } | InlineElement::Linked(_) => None,
    }
}

fn first_text_micro(m: &MicroNode) -> Option<&str> {
    match m {
        MicroNode::Text(s) => Some(s.as_str()),
        MicroNode::Formatted(children, _)
        | MicroNode::NoCase(children)
        | MicroNode::NoDecor(children) => children.first().and_then(first_text_micro),
        MicroNode::Quoted { .. } => None,
    }
}

enum Motion {
    RemovedAndRetry(usize),
    RemovedNoChanges(usize),
}

// Basically, affixes go outside Quoted elements. So we can just look for text elements that come
// right after quoted ones.
pub fn move_punctuation(slice: &mut Vec<InlineElement>, punctuation_in_quote: Option<bool>) {
    trace!("move_punctuation {:?} {:?}", slice, punctuation_in_quote);
    normalise_text_elements(slice);

    if slice.len() > 1 {
        // Basically windows(2)/peekable() iteration, but &mut.
        let mut len = slice.len();
        let mut ix = 0;
        while ix < len - 1 {
            // It's not that a style can have "no piq moving", it's just that we don't do it
            // until the very end, so we need to disable it until producing the final cluster
            // output
            let mut new_ix = ix + 1;
            if let Some(piq) = punctuation_in_quote {
                if let Some(motion) = move_around_quote(slice, ix, piq) {
                    match motion {
                        Motion::RemovedAndRetry(removed) => {
                            len -= removed;
                            new_ix = ix;
                        }
                        Motion::RemovedNoChanges(removed) => {
                            len -= removed;
                        }
                    }
                }
            }
            ix = new_ix;
        }
    }

    // recurse manually over the 0 or 1 items in it, and their children
    for inl in slice.iter_mut() {
        match inl {
            InlineElement::Quoted { inlines, .. }
            | InlineElement::Div(_, inlines)
            | InlineElement::Formatted(inlines, _) => {
                move_punctuation(inlines, punctuation_in_quote)
            }
            _ => {}
        }
    }
}

fn can_move_in(ch: char) -> bool {
    is_punc(ch) && ch != ':' && ch != ';'
}

fn can_move_out(ch: char) -> bool {
    is_punc(ch) && ch != '.' && ch != '!' && ch != '?'
}

/// Return value = how many extra inlines were consumed by moving al the text out and then being
/// removed.
fn move_around_quote(els: &mut Vec<InlineElement>, ix: usize, piq: bool) -> Option<Motion> {
    debug!("move_around_quote {:?} {:?} {:?}", els.get(ix), ix, piq);
    if let Some(mut insertion_point) = find_right_quote(els, ix, piq) {
        // Last element burrowed down to a right quotation mark
        let mut has_two_puncs = None;
        let mut outside_char = {
            let suffix = insertion_point.next_string_mut()?;

            if let Some(first) = suffix.chars().nth(0) {
                if let Some(second) = suffix.chars().nth(1) {
                    if is_punc(first) && is_punc(second) {
                        has_two_puncs = Some(second)
                    }
                }
                first as char
            } else {
                // the string is empty! let's fix it just because;
                warn!("found empty string in move_punctuation");
                return None;
            }
        };

        let mut inside_char = {
            // Will always be Some, as we established this with ends_with_punctuation()
            let insert = insertion_point.last_string_mut()?;
            insert.chars().rev().nth(0)?
        };

        let mut pop_count = 1;
        let mut out_remove_count = 1;
        let mut inside_authentic = true;

        if !is_punc(inside_char) && !is_punc(outside_char) {
            return None;
        } else if !is_punc(inside_char) {
            if !piq {
                return None;
            }
            if let Some(second) = has_two_puncs {
                if outside_char == second {
                    // Two identical consecutive punctuation chars in a single text node
                    // (e.g. literal `"..."` ellipsis) were not produced by merging two
                    // separate affixes (already collapsed by `normalise_text_elements`)
                    // and must not be smashed or pulled inside quotes.
                    return None;
                }
                inside_authentic = false;
                pop_count = 0;
                out_remove_count = 2;
                inside_char = outside_char;
                outside_char = second;
            // Continue onwards
            } else if can_move_in(outside_char) {
                {
                    let mut buf = [0u8; 4];
                    insertion_point.push_inside(outside_char.encode_utf8(&mut buf));
                }
                {
                    let outside = insertion_point.next_string_mut()?;
                    outside.remove(0);
                }
                return Some(Motion::RemovedAndRetry(remove_empty_left(els, ix + 1)));
            }
        } else if !is_punc(outside_char) {
            if !piq && can_move_out(inside_char) {
                {
                    let insert = insertion_point.last_string_mut()?;
                    insert.pop();
                }
                {
                    let outside = insertion_point.next_string_mut()?;
                    outside.insert(0, inside_char);
                }
                return Some(Motion::RemovedAndRetry(remove_empty_left(els, ix + 1)));
            }
        }

        // The lookup tables only contain pairs of ASCII punctuation. Anything else (notably a
        // non-ASCII char, which `as u8` would truncate, e.g. U+013A 'ĺ' -> b':') is no match.
        if !is_punc(inside_char) || !is_punc(outside_char) {
            return None;
        }
        let bytes: [u8; 2] = [inside_char as u8, outside_char as u8];

        // XXX: this shouldn't examine characters from inside a quote (i.e. in the original field);
        // it should look at sequences of characters in a row that appear next to a quote.

        debug!("looking up [{:?}, {:?}]", inside_char, outside_char);

        let result = if piq {
            QUOTES_BOTH_PUNC_IN.get(&bytes[..])
        } else {
            QUOTES_BOTH_PUNC_OUT.get(&bytes[..])
        }?;

        match *result {
            Where::In(in_str) => {
                if pop_count == 0 {
                    insertion_point.push_inside(in_str);
                } else if pop_count == 1 && in_str.starts_with(inside_char) {
                    let rest = &in_str[inside_char.len_utf8()..];
                    if !rest.is_empty() {
                        insertion_point.push_inside(rest);
                    }
                } else {
                    let insert = insertion_point.last_string_mut()?;
                    for _ in 0..pop_count {
                        insert.pop();
                    }
                    insert.push_str(in_str);
                }
                {
                    let outside = insertion_point.next_string_mut()?;
                    for _ in 0..out_remove_count {
                        outside.remove(0);
                    }
                }
                return Some(Motion::RemovedAndRetry(remove_empty_left(els, ix + 1)));
            }
            Where::Out(in_str) => {
                // magic_PunctuationInQuoteFalseSuppressExtra.txt -- the ? came from a field, i.e.
                // inside a parsed MicroNode, so . This is approximate, has a false positive for
                // question marks from style-provided text nodes inside InlineElement::Quoted. But
                // those are pretty rare, so don't bother for now. (Only appears in one style:
                // universite-du-quebec-a-montreal.csl)
                let moves_out = !inside_authentic || can_move_out(inside_char);
                if moves_out {
                    let insert = insertion_point.last_string_mut()?;
                    for _ in 0..pop_count {
                        insert.pop();
                    }
                }
                {
                    let outside = insertion_point.next_string_mut()?;
                    for _ in 0..out_remove_count {
                        outside.remove(0);
                    }
                    if moves_out {
                        outside.insert_str(0, in_str);
                    } else {
                        // don't include the first char
                        outside.insert_str(0, &in_str[1..]);
                    }
                }
                drop(insertion_point);
                return None;
            }
            Where::Split(inn, out) => {
                if pop_count == 0 {
                    let mut buf = [0u8; 4];
                    insertion_point.push_inside(inn.encode_utf8(&mut buf));
                } else if pop_count == 1 && inn == inside_char {
                    // Existing punctuation inside the quote is unchanged; keep it in its span.
                } else {
                    let insert = insertion_point.last_string_mut()?;
                    for _ in 0..pop_count {
                        insert.pop();
                    }
                    insert.push(inn);
                }
                {
                    let outside = insertion_point.next_string_mut()?;
                    for _ in 0..out_remove_count {
                        outside.remove(0);
                    }
                    outside.insert(0, out);
                }
                drop(insertion_point);
                return None;
            }
        }
    }
    None
}

use phf::phf_map;

enum Where {
    // Leave no punctuation on the right of the quote, and replace the last char inside with this
    In(&'static str),
    // Leave no punctuation inside the quote, and replace the char on the right with this
    Out(&'static str),
    Split(char, char),
}

pub fn is_punc(c: char) -> bool {
    c == '.' || c == ',' || c == '!' || c == '?' || c == ';' || c == ':'
}

fn is_punc_space(c: char) -> bool {
    is_punc(c) || c.is_whitespace()
}

fn find_string_left_micro(m: &mut MicroNode) -> Option<&mut String> {
    match m {
        MicroNode::Text(string) => Some(string),
        MicroNode::NoDecor(nodes) | MicroNode::NoCase(nodes) | MicroNode::Formatted(nodes, _) => {
            nodes.first_mut().and_then(find_string_left_micro)
        }
        _ => None,
    }
}

fn find_string_left(next: &mut InlineElement) -> Option<&mut String> {
    match next {
        InlineElement::Text(ref mut string) => Some(string),
        InlineElement::Micro(ref mut micros) => micros.first_mut().and_then(find_string_left_micro),
        InlineElement::Quoted { .. } => None,
        InlineElement::Numeric(children) => children.first_mut().and_then(find_string_left),
        _ => None,
    }
}

/// Allows finding formatting?
fn find_string_right_f(next: &mut InlineElement) -> Option<&mut String> {
    match next {
        InlineElement::Text(ref mut string) => Some(string),
        InlineElement::Micro(ref mut micros) => {
            micros.last_mut().and_then(find_string_right_f_micro)
        }
        InlineElement::Formatted(children, _) => children.last_mut().and_then(find_string_right_f),
        InlineElement::Quoted { .. } => None,
        InlineElement::Numeric(children) => children.last_mut().and_then(find_string_right_f),
        _ => None,
    }
}

fn find_string_right_f_micro(m: &mut MicroNode) -> Option<&mut String> {
    match m {
        MicroNode::Text(string) => Some(string),
        MicroNode::NoDecor(nodes) | MicroNode::NoCase(nodes) | MicroNode::Formatted(nodes, _) => {
            nodes.last_mut().and_then(find_string_right_f_micro)
        }
        _ => None,
    }
}

fn find_string_right_unformatted(el: &mut InlineElement) -> Option<&mut String> {
    match el {
        InlineElement::Text(ref mut string) => Some(string),
        InlineElement::Micro(ref mut micros) => match micros.last_mut() {
            Some(MicroNode::Text(string)) => Some(string),
            _ => None,
        },
        _ => None,
    }
}

/// Match citeproc-js `queue.js` `upward()` + `leftward()` + `downward()`
/// (`src/queue.js:977-994, 1027-1047, 1164-1172`):
/// `@display` is not in `blobHasDecorations`, so:
/// 1. Leading punctuation on an unformatted following sibling (plain text, micro, or div)
///    migrates/merges leftward into the preceding display div's suffix (e.g.
///    `angewandte-chemie`: `32.` + `, <i>Title</i>`, or `wolters-kluwerbrede`:
///    `<div class="csl-block"><i>Title</i> 2021</div>` + `, ACM`).
/// 2. When a display div ends with a space (`' '` or `'\u{a0}'`) and the immediately following
///    display div starts with the exact same space (e.g. `din-1505-2-alphanumeric`:
///    `[Data18] ` + ` Data Protection...`), strip the duplicate leading space from the right div.
///    `downward()` drops it only when the left node is no number (`!blobIsNumber(child)`,
///    citeproc_commonjs.js:6236): a left margin that holds just a `citation-number` keeps both
///    spaces (`american-journal-of-plant-sciences`: `32 ` + ` (2018) Data Protection...`).
fn migrate_leftward_across_div_pair(
    left: &mut Vec<InlineElement>,
    right: &mut Vec<InlineElement>,
) {
    // Strip duplicate leading space on right div if left div ends with the same space.
    let left_trailing_space = (if is_numeric_blob(left) {
        None
    } else {
        match left.last_mut() {
            Some(InlineElement::Numeric(chain)) => chain
                .iter()
                .rev()
                .filter_map(last_text)
                .find_map(|s| s.chars().next_back()),
            Some(el) => find_string_right_unformatted(el).and_then(|s| s.chars().next_back()),
            None => None,
        }
    })
    .filter(|&c| smash_trim(c));
    if let Some(l_space) = left_trailing_space {
        if let Some(s2) = right.first_mut().and_then(find_string_left) {
            if s2.starts_with(l_space) {
                s2.remove(0);
                remove_empty_left(right, 0);
                return;
            }
        }
    }
    if let Some(s2) = right.first_mut().and_then(find_string_left) {
        migrate_leftward_punc_into_div_str(left, s2);
    }
    remove_empty_left(right, 0);
}

/// citeproc-js's `blobIsNumber` (citeproc_commonjs.js:5866-5868) for the contents of a display
/// node: one number chain that no group or macro wraps ([`chain_is_blob`]), maybe after its own
/// prefix (which citeproc-js keeps on the `CSL.NumericBlob`).
fn is_numeric_blob(els: &[InlineElement]) -> bool {
    match els {
        [InlineElement::Numeric(chain)] | [InlineElement::Micro(_), InlineElement::Numeric(chain)] => {
            chain_is_blob(chain)
        }
        _ => false,
    }
}

/// Whether the node that ends in this number chain is the number itself (`blobIsNumber`,
/// citeproc_commonjs.js:5866-5868): the chain holds the number and at most its own suffix. A
/// group or macro that wraps it adds a suffix entry ([`numeric_group_slot`]), and a decorated
/// group around it starts the chain with that group.
fn chain_is_blob(chain: &[InlineElement]) -> bool {
    chain.len() <= 2
        && !matches!(chain.first(), Some(InlineElement::Formatted(inner, _)) if ends_in_numeric(inner))
}

/// `upward()` for one suffix of a number chain (citeproc_commonjs.js:6054-6064): a space that
/// ends `child` moves to the start of `parent`, unless `parent` already starts with one.
fn upward_space(child: &mut Vec<MicroNode>, parent: &mut Vec<MicroNode>) {
    let Some(MicroNode::Text(c)) = child.last_mut() else {
        return;
    };
    if !c.ends_with(' ') {
        return;
    }
    c.pop();
    if c.is_empty() {
        child.pop();
    }
    match parent.first_mut() {
        Some(MicroNode::Text(p)) if p.starts_with(' ') => {}
        Some(MicroNode::Text(p)) => p.insert(0, ' '),
        _ => parent.insert(0, MicroNode::Text(" ".into())),
    }
}

fn migrate_leftward_punc_into_div_str(left: &mut Vec<InlineElement>, s2: &mut String) {
    let p = match s2.chars().next() {
        Some(ch) if is_punc(ch) => ch,
        _ => return,
    };
    if ends_in_numeric(left) {
        // `leftward()` moves the mark into the display node's suffix (citeproc_commonjs.js:6107-6111),
        // and `downward()` then leaves it unmerged after the number the node ends in (:6193).
        let mut buf = [0u8; 4];
        append_suffix(left, vec![MicroNode::Text(p.encode_utf8(&mut buf).into())]);
        s2.remove(0);
        return;
    }
    if let Some(s1) = left.last_mut().and_then(find_string_right_unformatted) {
        if s1.is_empty() {
            return;
        }
        let b_last = match s1.chars().rev().next() {
            Some(ch) => ch,
            None => return,
        };
        if b_last == p {
            s2.remove(0);
        } else if is_punc(b_last) {
            let mut work_area = [0u8; 8];
            let l1 = b_last.encode_utf8(&mut work_area).len();
            let l2 = p.encode_utf8(&mut work_area[l1..]).len();
            let pair = &work_area[..l1 + l2];
            if let Some(Some(replacement)) = FULL_MONTY_PLAIN.get(pair) {
                let new_len = s1.len() - l1;
                s1.truncate(new_len);
                s1.push_str(replacement);
            } else {
                s1.push(p);
            }
            s2.remove(0);
        } else {
            s1.push(p);
            s2.remove(0);
        }
    } else if let Some(s1) = left.last_mut().and_then(find_string_right_f) {
        // Tail inside the div is formatted (e.g. `<i>Title</i>`); in citeproc-js
        // `child.strings.suffix` renders outside the inner formatting tag and inside `</div>`.
        if s1.is_empty() {
            return;
        }
        let b_last = match s1.chars().rev().next() {
            Some(ch) => ch,
            None => return,
        };
        if b_last == p {
            s2.remove(0);
        } else {
            let mut buf = [0u8; 4];
            left.push(InlineElement::Text(p.encode_utf8(&mut buf).into()));
            s2.remove(0);
        }
    } else if matches!(
        left.last(),
        Some(InlineElement::Linked(_) | InlineElement::Quoted { .. })
    ) {
        // Tail inside the div is a link (URL/DOI) or quoted span; in citeproc-js
        // `@display` wraps `blob.strings.suffix`, so trailing layout/sibling
        // punctuation renders inside `</div>` (e.g. `...data-sharing.</div>`).
        let mut buf = [0u8; 4];
        left.push(InlineElement::Text(p.encode_utf8(&mut buf).into()));
        s2.remove(0);
    }
}

/// Match citeproc-js `upward()` + `leftward()` (`src/queue.js:978-982, 1027-1047`):
/// When an unformatted sibling precedes a display div whose first element starts with
/// punctuation (e.g. `arctic`: `...bioRxiv.` + `<div class="csl-block">. https://...</div>`),
/// the leading punctuation migrates upward to the div's prefix and merges/deduplicates
/// leftward against the preceding sibling.
fn migrate_leftward_punc_from_div_to_str(s1: &mut String, right: &mut Vec<InlineElement>) {
    if s1.is_empty() || s1.ends_with(smash_trim) {
        return;
    }
    let s2 = match right.first_mut().and_then(find_string_left) {
        Some(s) => s,
        None => return,
    };
    let p = match s2.chars().next() {
        Some(ch) if is_punc(ch) => ch,
        _ => return,
    };
    let b_last = match s1.chars().rev().next() {
        Some(ch) => ch,
        None => return,
    };
    if b_last == p {
        s2.remove(0);
    } else if is_punc(b_last) {
        let mut work_area = [0u8; 8];
        let l1 = b_last.encode_utf8(&mut work_area).len();
        let l2 = p.encode_utf8(&mut work_area[l1..]).len();
        let pair = &work_area[..l1 + l2];
        if let Some(Some(replacement)) = FULL_MONTY_PLAIN.get(pair) {
            let new_len = s1.len() - l1;
            s1.truncate(new_len);
            s1.push_str(replacement);
        } else {
            s1.push(p);
        }
        s2.remove(0);
    } else {
        s1.push(p);
        s2.remove(0);
    }
    remove_empty_left(right, 0);
}

fn remove_empty_left(els: &mut Vec<InlineElement>, ix: usize) -> usize {
    fn should_remove(node: &mut InlineElement) -> bool {
        match node {
            InlineElement::Text(s) => s.is_empty(),
            InlineElement::Micro(m) => {
                remove_empty_left_micro(m);
                m.is_empty()
            }
            _ => false,
        }
    }
    fn should_remove_micro(node: &mut MicroNode) -> bool {
        match node {
            MicroNode::Text(s) => s.is_empty(),
            _ => false,
        }
    }
    fn remove_empty_left_micro(els: &mut Vec<MicroNode>) {
        while !els.is_empty() {
            if should_remove_micro(&mut els[0]) {
                els.remove(0);
            } else {
                return;
            }
        }
    }
    let mut total = 0;
    while els.len() > ix {
        if should_remove(&mut els[ix]) {
            total += 1;
            els.remove(ix);
        } else {
            return total;
        }
    }
    total
}

// The following functions search inwards, right-leaning, through formatting and as many quotes as possible.
//
// We're trying to find | in these, from $:
//
// "Quoted|"$
// <i>"Quoted|"</i>$
// <i>"'Quoted|'"</i>$
//
// Additionally, we are trying to avoid doubling up. If there's already punctuation right before |,
// don't actually insert anything.

fn find_right_quote<'a>(
    els: &'a mut Vec<InlineElement>,
    ix: usize,
    _punctuation_in_quote: bool,
) -> Option<RightQuoteInsertionPoint<'a>> {
    // outside needs to return OutsideInline/OutsideMicro which need to append to the vector that
    // contains a Quoted, rather than the vector inside it. These variants still have access to the
    // quoted, through find_right_quote_inside(els.get_mut(ix)) later on
    // if punctuation_in_quote {
    (&mut els[ix..])
        .split_first_mut()
        .and_then(|(this_last, rest)| {
            let next = rest.first_mut()?;
            find_string_left(next)
                .and_then(move |suffix| find_right_quote_inside(this_last, suffix))
        })
    // } else {
    //     (&mut els[ix..])
    //         .split_first_mut()
    //         .and_then(|(this_last, rest)| {
    //             let next = rest.first_mut()?;
    //             find_string_left(next).and_then(move |suffix| find_right_quote_inside(this_last, suffix))
    //         })
    //     find_right_quote_outside(els, ix)
    // }
}

fn has_right_quote_inside(el: &InlineElement) -> bool {
    match el {
        InlineElement::Quoted { .. } => true,
        InlineElement::Micro(micros) => micros.last().map_or(false, has_right_quote_inside_micro),
        InlineElement::Div(_, inlines) | InlineElement::Formatted(inlines, _) => {
            inlines.last().map_or(false, has_right_quote_inside)
        }
        _ => false,
    }
}

fn has_right_quote_inside_micro(micro: &MicroNode) -> bool {
    match micro {
        MicroNode::Quoted { .. } => true,
        MicroNode::NoDecor(nodes) | MicroNode::NoCase(nodes) | MicroNode::Formatted(nodes, _) => {
            nodes.last().map_or(false, has_right_quote_inside_micro)
        }
        _ => false,
    }
}

fn find_right_quote_inside<'a>(
    el: &'a mut InlineElement,
    next: &'a mut String,
) -> Option<RightQuoteInsertionPoint<'a>> {
    match el {
        InlineElement::Quoted { inlines, .. } => {
            // prefer to dive deeper, and catch "'inner quotes,'" too.
            if inlines.last().map_or(false, has_right_quote_inside) {
                return find_right_quote_inside(inlines.last_mut().unwrap(), next);
            }
            Some(RightQuoteInsertionPoint::InsideInline(inlines, next))
        }
        InlineElement::Micro(micros) => micros
            .last_mut()
            .and_then(move |x| find_right_quote_inside_micro(x, next)),
        InlineElement::Div(_, inlines) | InlineElement::Formatted(inlines, _) => inlines
            .last_mut()
            .and_then(move |x| find_right_quote_inside(x, next)),
        _ => None,
    }
}

fn find_right_quote_inside_micro<'b>(
    micro: &'b mut MicroNode,
    next: &'b mut String,
) -> Option<RightQuoteInsertionPoint<'b>> {
    match micro {
        MicroNode::Quoted { children, .. } => {
            // prefer to dive deeper, and catch "'inner quotes,'" too.
            if children.last().map_or(false, has_right_quote_inside_micro) {
                return find_right_quote_inside_micro(children.last_mut().unwrap(), next);
            }
            Some(RightQuoteInsertionPoint::InsideMicro(children, next))
        }
        // Dive into formatted bits
        MicroNode::NoDecor(nodes) | MicroNode::NoCase(nodes) | MicroNode::Formatted(nodes, _) => {
            nodes
                .last_mut()
                .and_then(move |x| find_right_quote_inside_micro(x, next))
        }
        _ => None,
    }
}

/// "Insertion" == push to one of these vectors.
#[derive(Debug)]
enum RightQuoteInsertionPoint<'a> {
    InsideInline(&'a mut Vec<InlineElement>, &'a mut String),
    InsideMicro(&'a mut Vec<MicroNode>, &'a mut String),
    OutsideInline {
        list: &'a mut Vec<InlineElement>,
        quoted_index: usize,
    },
    OutsideMicro {
        list: &'a mut Vec<MicroNode>,
        quoted_index: usize,
    },
}

impl RightQuoteInsertionPoint<'_> {
    /// Append punctuation moved inside a quote at the outer level of the quoted container
    /// (after any trailing `Formatted` / `MicroNode::Formatted` span, before the closing quote),
    /// matching citeproc-js `queue.js:1210` (`swapToTheLeft`).
    fn push_inside(&mut self, s: &str) {
        fn push_into_inlines(inlines: &mut Vec<InlineElement>, s: &str) {
            match inlines.last_mut() {
                Some(InlineElement::Text(last)) => last.push_str(s),
                Some(InlineElement::Micro(micros))
                    if matches!(micros.last(), Some(MicroNode::Text(_))) =>
                {
                    if let Some(MicroNode::Text(last)) = micros.last_mut() {
                        last.push_str(s);
                    }
                }
                Some(InlineElement::Formatted(inner, fmt))
                    if fmt.font_style.is_none_or(|v| v == csl::FontStyle::Normal)
                        && fmt.font_weight.is_none_or(|v| v == csl::FontWeight::Normal)
                        && fmt
                            .font_variant
                            .is_none_or(|v| v == csl::FontVariant::Normal)
                        && fmt
                            .text_decoration
                            .is_none_or(|v| v == csl::TextDecoration::None)
                        && fmt.vertical_alignment.is_none() =>
                {
                    push_into_inlines(inner, s);
                }
                _ => inlines.push(InlineElement::Text(s.into())),
            }
        }
        if s.is_empty() {
            return;
        }
        match self {
            RightQuoteInsertionPoint::InsideInline(inlines, _) => push_into_inlines(inlines, s),
            RightQuoteInsertionPoint::InsideMicro(micros, _) => match micros.last_mut() {
                Some(MicroNode::Text(last)) => last.push_str(s),
                _ => micros.push(MicroNode::Text(s.into())),
            },
            RightQuoteInsertionPoint::OutsideInline { .. }
            | RightQuoteInsertionPoint::OutsideMicro { .. } => {}
        }
    }
    fn insert_smushed(&mut self, smushed: &str) {
        match self {
            // "quoted" => "quoted,"
            RightQuoteInsertionPoint::InsideInline(..)
            | RightQuoteInsertionPoint::InsideMicro(..) => {
                if let Some(last_string) = self.last_string_mut() {
                    last_string.push_str(smushed);
                }
            }
            // "quoted" => "quoted",
            RightQuoteInsertionPoint::OutsideInline { list, quoted_index } => {
                // if let Some(next) = self.next_string_mut() {
                //     next.insert_str(0, smushed)
                // }
                list.insert(*quoted_index + 1, InlineElement::Text(smushed.into()));
            }
            RightQuoteInsertionPoint::OutsideMicro { list, quoted_index } => {
                list.insert(*quoted_index + 1, MicroNode::Text(smushed.into()));
            }
        }
    }
    fn last_string_mut(&mut self) -> Option<&mut String> {
        match self {
            // e.g. "quoted inlines;" => ';'
            RightQuoteInsertionPoint::InsideInline(inlines, _) => last_string(inlines),
            RightQuoteInsertionPoint::InsideMicro(micros, _) => last_string_micro(micros),
            // very similar; e.g. "quoted;" => ';'
            RightQuoteInsertionPoint::OutsideInline { list, quoted_index } => {
                last_string(&mut list[..*quoted_index])
            }
            RightQuoteInsertionPoint::OutsideMicro { list, quoted_index } => {
                last_string_micro(&mut list[..*quoted_index])
            }
        }
    }
    fn next_string_mut(&mut self) -> Option<&mut String> {
        match self {
            // e.g. "quoted inlines;" => ';'
            RightQuoteInsertionPoint::InsideMicro(_, string)
            | RightQuoteInsertionPoint::InsideInline(_, string) => Some(string),
            // very similar; e.g. "quoted;" => ';'
            RightQuoteInsertionPoint::OutsideInline { list, quoted_index } => {
                list.get_mut(*quoted_index).and_then(find_string_left)
            }
            RightQuoteInsertionPoint::OutsideMicro { list, quoted_index } => {
                list.get_mut(*quoted_index).and_then(find_string_left_micro)
            }
        }
    }
}

fn last_string(is: &mut [InlineElement]) -> Option<&mut String> {
    is.last_mut().and_then(|i| match i {
        InlineElement::Micro(micros) => last_string_micro(micros),
        InlineElement::Quoted { inlines, .. }
        | InlineElement::Div(_, inlines)
        | InlineElement::Formatted(inlines, _)
        | InlineElement::Numeric(inlines) => last_string(inlines),
        InlineElement::Text(string) => Some(string),
        _ => None,
    })
}

fn last_string_micro(ms: &mut [MicroNode]) -> Option<&mut String> {
    ms.last_mut().and_then(|m| match m {
        MicroNode::Quoted { children, .. }
        | MicroNode::NoDecor(children)
        | MicroNode::NoCase(children)
        | MicroNode::Formatted(children, _) => last_string_micro(children),
        MicroNode::Text(string) => Some(string),
    })
}

/// Puts a node's prefix before its content. citeproc-js never merges a prefix with the first
/// child under it: `upward()` moves the first character of a first child's prefix up only into an
/// empty prefix (citeproc_commonjs.js:6047-6052), and `leftward()` and `downward()` merge a
/// suffix with what follows it, never a prefix (:6097-6116, :6233-6243). So a group
/// `prefix=";"` over `<text variable="page" prefix=":"/>` gives `;:A4`. Only a space that ends
/// the prefix and starts the child's prefix is kept once (:6043-6046).
///
/// When the two sides would otherwise merge (two punctuation marks, or two spaces), the
/// prefix's text takes the content's leading text, so that no later step sees the boundary.
pub fn prepend_prefix(
    mut prefix: Vec<InlineElement>,
    mut content: Vec<InlineElement>,
) -> Vec<InlineElement> {
    if let (Some(InlineElement::Micro(pnodes)), Some(first)) =
        (prefix.last_mut(), content.first_mut())
    {
        if let (Some(MicroNode::Text(ptext)), Some(ctext)) =
            (pnodes.last_mut(), first_plain_text(first))
        {
            match (ptext.chars().next_back(), ctext.chars().next()) {
                (Some(' '), Some(' ')) => {
                    ctext.remove(0);
                }
                (Some(a), Some(b)) if is_punc(a) && is_punc(b) => {
                    ptext.push_str(ctext.as_str());
                    ctext.clear();
                }
                _ => {}
            }
        }
    }
    remove_empty_left(&mut content, 0);
    prefix.extend(content);
    prefix
}

/// The text `el` starts with, outside any formatting.
fn first_plain_text(el: &mut InlineElement) -> Option<&mut String> {
    match el {
        InlineElement::Text(s) => Some(s),
        InlineElement::Micro(nodes) => match nodes.first_mut() {
            Some(MicroNode::Text(s)) => Some(s),
            _ => None,
        },
        _ => None,
    }
}

/// Adds the suffix of a node to its content. A suffix of content that ends in a number
/// ([`ends_in_numeric`]) joins the number's [`InlineElement::Numeric`] chain, so that it does
/// not merge its punctuation into the number's suffixes (see [`join_numeric_chain`]).
/// Other punctuation moves happen later; nothing is merged here while the inlines could still
/// be turned into disamb tokens.
pub fn append_suffix(pre_and_content: &mut Vec<InlineElement>, suffix: Vec<MicroNode>) {
    append_suffix_for(pre_and_content, suffix, None);
}

/// [`append_suffix`] for a node whose own decorations are known (`owner_decorated`), or, when
/// they are not, taken from the node's last element.
pub fn append_suffix_for(
    pre_and_content: &mut Vec<InlineElement>,
    suffix: Vec<MicroNode>,
    owner_decorated: Option<bool>,
) {
    if ends_in_numeric(pre_and_content) {
        if let Some(last) = pre_and_content.pop() {
            let chain = match last {
                InlineElement::Numeric(mut chain) => {
                    chain.push(InlineElement::Micro(suffix));
                    chain
                }
                // A formatted node that ends in a number: its formatting stays on it, and the
                // suffix follows it inside a new chain.
                last => vec![last, InlineElement::Micro(suffix)],
            };
            pre_and_content.push(InlineElement::Numeric(chain));
            return;
        }
    }
    push_suffix(pre_and_content, suffix, owner_decorated);
}

/// A space run that citeproc-js keeps out of its space merging.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pin {
    /// The edge of a field or literal: no rule touches it (`downward()` only compares affixes
    /// and delimiters, citeproc_commonjs.js:6206-6243).
    Content,
    /// The end of the suffix of a node with a font, vertical-align or quote decoration. A
    /// following sibling's prefix keeps its space (`!childDecorations`, :6236-6238), but a
    /// delimiter that starts with the same character still absorbs it (:6225-6232).
    DecoratedSuffix,
}

/// Wraps `spaces` in a node that has no formatting and that the later steps do not merge with
/// the text around it, so that it is escaped on its own, as citeproc-js escapes each string.
fn pinned_space(pin: Pin, spaces: &str) -> InlineElement {
    let inner = match pin {
        Pin::Content => InlineElement::Text(spaces.into()),
        Pin::DecoratedSuffix => InlineElement::Micro(vec![MicroNode::Text(spaces.into())]),
    };
    InlineElement::Formatted(vec![inner], csl::Formatting::default())
}

/// The pin `el` is, if it is [`pinned_space`] output.
fn pin_of(el: &InlineElement) -> Option<(Pin, &str)> {
    match el {
        InlineElement::Formatted(children, f) => pin_of_parts(children, f),
        _ => None,
    }
}

fn pin_of_parts<'a>(
    children: &'a [InlineElement],
    f: &csl::Formatting,
) -> Option<(Pin, &'a str)> {
    if *f != csl::Formatting::default() {
        return None;
    }
    match children {
        [InlineElement::Text(s)] if !s.is_empty() && s.chars().all(smash_trim) => {
            Some((Pin::Content, s.as_str()))
        }
        [InlineElement::Micro(m)] => match m.as_slice() {
            [MicroNode::Text(s)] if !s.is_empty() && s.chars().all(smash_trim) => {
                Some((Pin::DecoratedSuffix, s.as_str()))
            }
            _ => None,
        },
        _ => None,
    }
}

/// citeproc-js's `upward()` for the last child of a group (`CSL.Output.Queue.adjust`,
/// citeproc_commonjs.js:6054-6064): when the group carries no font, vertical-align or quote
/// decoration, one trailing space of the last child's suffix moves to the start of the group's
/// suffix, or is dropped if that suffix already starts with a space. The pieces are escaped
/// separately (:5457, :5565), so a run of spaces is no longer one `\s\s` pair, and a space that
/// ended the suffix of a decorated child ([`Pin::DecoratedSuffix`]) is now the suffix of an
/// undecorated node, which merges with the next sibling's prefix again.
pub fn upward_last_space(
    els: &mut Vec<InlineElement>,
    parent_decorated: bool,
    parent_suffix_first: Option<char>,
) {
    if parent_decorated {
        return;
    }
    let moves = parent_suffix_first != Some(' ');
    // A space that has moved up before is the suffix of the node it sits in, which is the last
    // child here: it climbs one more level.
    if let Some(depth) = els.last().and_then(moved_depth) {
        els.pop();
        if moves {
            els.push(moved_space(depth + 1));
        }
        return;
    }
    if let Some((Pin::DecoratedSuffix, spaces)) = els.last().and_then(pin_of) {
        let spaces: String = spaces.into();
        let Some(keep) = spaces.strip_suffix(' ') else {
            return;
        };
        els.pop();
        if !keep.is_empty() {
            els.push(pinned_space(Pin::DecoratedSuffix, keep));
        }
        if moves {
            els.push(moved_space(2));
        }
        return;
    }
    let tail = match els.last_mut() {
        // Only an affix moves: `Text` is a delimiter or a substituted string, whose spaces
        // citeproc-js never moves, and content spaces are pinned already.
        Some(InlineElement::Micro(nodes)) => match nodes.last_mut() {
            Some(MicroNode::Text(s)) => Some(s),
            _ => None,
        },
        _ => None,
    };
    let Some(s) = tail else {
        return;
    };
    // A single trailing space stays where it is unless the parent's suffix starts with a space:
    // that space is the same one, and the child loses its own (:6054-6060).
    if !s.ends_with(' ') {
        return;
    }
    let paired = s[..s.len() - 1].ends_with(smash_trim);
    if !(paired || parent_suffix_first == Some(' ')) {
        return;
    }
    s.truncate(s.len() - 1);
    if moves {
        els.push(moved_space(2));
    }
}

/// A space that [`upward_last_space`] moved up. It is `depth - 1` levels above the suffix it came
/// from, and wrapped in `depth` unformatted nodes, which the later steps do not merge with the
/// text before it, so that it is escaped on its own. Next to a following prefix it merges like
/// any suffix space.
fn moved_space(depth: usize) -> InlineElement {
    let mut el = InlineElement::Text(" ".into());
    for _ in 0..depth {
        el = InlineElement::Formatted(vec![el], csl::Formatting::default());
    }
    el
}

fn moved_depth(el: &InlineElement) -> Option<usize> {
    let mut depth = 0;
    let mut cur = el;
    loop {
        match cur {
            InlineElement::Formatted(children, f)
                if *f == csl::Formatting::default() && children.len() == 1 =>
            {
                depth += 1;
                cur = &children[0];
            }
            InlineElement::Text(s) if s.as_str() == " " && depth >= 2 => return Some(depth),
            _ => return None,
        }
    }
}

/// Splits the spaces off the ends of a field's or literal's text (see [`Pin::Content`]).
pub fn pin_content_edges(mut nodes: Vec<MicroNode>) -> Vec<InlineElement> {
    let mut lead = None;
    let mut trail = None;
    if let Some(MicroNode::Text(s)) = nodes.first_mut() {
        let n = s.len() - s.trim_start_matches(smash_trim).len();
        if n > 0 {
            lead = Some(String::from(&s[..n]));
            *s = s[n..].into();
        }
    }
    if let Some(MicroNode::Text(s)) = nodes.last_mut() {
        let keep = s.trim_end_matches(smash_trim).len();
        if keep < s.len() {
            trail = Some(String::from(&s[keep..]));
            s.truncate(keep);
        }
    }
    nodes.retain(|n| !matches!(n, MicroNode::Text(s) if s.is_empty()));
    let mut out = Vec::with_capacity(3);
    if let Some(lead) = lead {
        out.push(pinned_space(Pin::Content, &lead));
    }
    if !nodes.is_empty() {
        out.push(InlineElement::Micro(nodes));
    }
    if let Some(trail) = trail {
        out.push(pinned_space(Pin::Content, &trail));
    }
    out
}

/// Whether `el` is a node with a font, vertical-align or quote decoration of its own
/// (`blobHasDecorations(child, true)`, citeproc_commonjs.js:5882).
fn is_decorated(el: &InlineElement) -> bool {
    match el {
        InlineElement::Formatted(_, f) => *f != csl::Formatting::default(),
        InlineElement::Quoted { .. } => true,
        _ => false,
    }
}

/// Pushes the suffix of a node. A space run that ends the suffix of a decorated node is pinned
/// ([`Pin::DecoratedSuffix`]).
fn push_suffix(
    pre_and_content: &mut Vec<InlineElement>,
    mut suffix: Vec<MicroNode>,
    owner_decorated: Option<bool>,
) {
    let decorated =
        owner_decorated.unwrap_or_else(|| pre_and_content.last().map_or(false, is_decorated));
    let mut pinned = None;
    if decorated {
        if let Some(MicroNode::Text(s)) = suffix.last_mut() {
            let keep = s.trim_end_matches(smash_trim).len();
            if keep < s.len() {
                pinned = Some(String::from(&s[keep..]));
                s.truncate(keep);
            }
        }
        suffix.retain(|n| !matches!(n, MicroNode::Text(s) if s.is_empty()));
    }
    if !suffix.is_empty() {
        pre_and_content.push(InlineElement::Micro(suffix));
    }
    if let Some(spaces) = pinned {
        pre_and_content.push(pinned_space(Pin::DecoratedSuffix, &spaces));
    }
}

/// Whether `els` ends in a number chain, through formatting: citeproc-js's `blobEndsInNumber`
/// (citeproc_commonjs.js:5870-5880) follows the last child whatever its decorations. Quotes and
/// display divs are not followed: their own punctuation steps need the suffix next to them.
fn ends_in_numeric(els: &[InlineElement]) -> bool {
    match els.last() {
        Some(InlineElement::Numeric(_)) => true,
        Some(InlineElement::Formatted(inner, _)) => ends_in_numeric(inner),
        _ => false,
    }
}

/// Records a group's empty suffix in the number chain its output ends in (see
/// [`join_numeric_chain`] and [`chain_is_blob`]). Output that ends in no number is left as it is.
pub fn numeric_group_slot(els: &mut Vec<InlineElement>) {
    if ends_in_numeric(els) {
        append_suffix(els, Vec::new());
    }
}

/// From `punctuation_FullMontyQuotesIn.txt`
static QUOTES_BOTH_PUNC_IN: phf::Map<&'static [u8], Where> = phf_map! {
    // Colon
    b"::" => Where::Out(":"),
    b".:" => Where::Split('.', ':'),
    b";:" => Where::Out(";"),
    b"!:" => Where::In("!"),
    b"?:" => Where::In("?"),
    b",:" => Where::Split(',', ':'),
    // Period
    b":." => Where::Out(":"),
    b".." => Where::In("."),
    b";." => Where::Out(";"),
    b"!." => Where::In("!"),
    b"?." => Where::In("?"),
    b",." => Where::In(",."),
    // Semicolon
    b":;" => Where::Out(":;"),
    b".;" => Where::Split('.', ';'),
    b";;" => Where::Out(";"),
    b"!;" => Where::Split('!', ';'),
    b"?;" => Where::Split('?', ';'),
    b",;" => Where::Split(',', ';'),
    // Exclamation
    b":!" => Where::In("!"),
    b".!" => Where::In(".!"),
    b";!" => Where::In("!"),
    b"!!" => Where::In("!"),
    b"?!" => Where::In("?!"),
    b",!" => Where::In(",!"),
    // Question
    b":?" => Where::In("?"),
    b".?" => Where::In(".?"),
    b";?" => Where::In("?"),
    b"!?" => Where::In("!?"),
    b"??" => Where::In("?"),
    b",?" => Where::In(",?"),
    // Comma
    b":," => Where::Out(":,"),
    b".," => Where::In(".,"),
    b";," => Where::Out(";,"),
    b"!," => Where::In("!,"),
    b"?," => Where::In("?,"),
    b",," => Where::In(","),
};

/// From `punctuation_FullMontyQuotesIn.txt`
static QUOTES_BOTH_PUNC_OUT: phf::Map<&'static [u8], Where> = phf_map! {
    // Colon
    b"::" => Where::Out(":"),
    b".:" => Where::Out(".:"),
    b";:" => Where::Out(";"),
    b"!:" => Where::Out("!"),
    b"?:" => Where::Out("?"),
    b",:" => Where::Out(",:"),
    // Period
    b":." => Where::Out(":"),
    b".." => Where::Out("."),
    b";." => Where::Out(";"),
    b"!." => Where::Out("!"),
    b"?." => Where::Out("?"),
    b",." => Where::Out(",."),
    // Semicolon
    b":;" => Where::Out(":;"),
    b".;" => Where::Out(".;"),
    b";;" => Where::Out(";"),
    b"!;" => Where::Out("!;"),
    b"?;" => Where::Out("?;"),
    b",;" => Where::Out(",;"),
    // Exclamation
    b":!" => Where::Out("!"),
    b".!" => Where::Out(".!"),
    b";!" => Where::Out("!"),
    b"!!" => Where::Out("!"),
    b"?!" => Where::Out("?!"),
    b",!" => Where::Out(",!"),
    // Question
    b":?" => Where::Out("?"),
    b".?" => Where::Out(".?"),
    b";?" => Where::Out("?"),
    b"!?" => Where::Out("!?"),
    b"??" => Where::Out("?"),
    b",?" => Where::Out(",?"),
    // Comma
    b":," => Where::Out(":,"),
    b".," => Where::Out(".,"),
    b";," => Where::Out(";,"),
    b"!," => Where::Out("!,"),
    b"?," => Where::Out("?,"),
    b",," => Where::Out(","),
};

/// From `punctuation_FullMontyPlain.txt` and `punctuation_FullMontyField.txt`,
/// which have identical output. If None, do nothing.
static FULL_MONTY_PLAIN: phf::Map<&'static [u8], Option<&'static str>> = phf_map! {
    // Spaces (a0 is nbsp)
    b"  " => Some(" "),
    b"\xC2\xA0 " => Some("\u{a0}"),
    b" \xC2\xA0" => Some("\u{a0}"),

    // Colon
    b"::" => Some(":"),
    b".:" => None,
    b";:" => Some(";"),
    b"!:" => Some("!"),
    b"?:" => Some("?"),
    b",:" => None,
    // Period
    b":." => Some(":"),
    b".." => Some("."),
    b";." => Some(";"),
    b"!." => Some("!"),
    b"?." => Some("?"),
    b",." => Some(",."),
    // Semicolon
    b":;" => None,
    b".;" => None,
    b";;" => Some(";"),
    b"!;" => None,
    b"?;" => None,
    b",;" => None,
    // Exclamation
    b":!" => Some("!"),
    b".!" => None,
    b";!" => Some("!"),
    b"!!" => Some("!"),
    b"?!" => None,
    b",!" => None,
    // Question
    b":?" => Some("?"),
    b".?" => None,
    b";?" => Some("?"),
    b"!?" => None,
    b"??" => Some("?"),
    // b",?" => Some(",?"),
    // Comma
    b":," => None,
    b".," => None,
    b";," => None,
    b"!," => None,
    b"?," => None,
    b",," => Some(","),
};

use unic_segment::Words;

pub fn ends_with_full_stop(els: &[InlineElement], top: bool) -> bool {
    let last = match els
        .iter()
        .rev()
        .find(|e| !matches!(e, InlineElement::Text(t) if t.trim().is_empty()))
    {
        Some(l) => l,
        None => return false,
    };
    let is_only = top && els.len() == 1;
    match last {
        InlineElement::Text(txt) if is_only => {
            // bugreports_CapsAfterOneWordPrefix
            let mut words = Words::new(txt, |s| s.chars().any(|c| c.is_alphanumeric()));
            words.next();
            let is_single_word = words.next().is_none();
            (txt.is_empty() || txt.trim_end().ends_with(".")) && !is_single_word
        }
        InlineElement::Text(txt) => txt.trim_end().ends_with("."),
        InlineElement::Formatted(inlines, _) | InlineElement::Quoted { inlines, .. } => {
            ends_with_full_stop(inlines, false)
        }
        // A number chain stands in for the nodes it holds, which used to sit at this level.
        InlineElement::Numeric(inlines) => ends_with_full_stop(inlines, top),
        InlineElement::Div(..) | InlineElement::Linked(_) => true,

        InlineElement::Micro(micros) => {
            return micro_ends_fs(micros, top);

            fn micro_ends_fs(micros: &[MicroNode], top: bool) -> bool {
                let mlast = match micros
                    .iter()
                    .rev()
                    .find(|n| !matches!(n, MicroNode::Text(t) if t.trim().is_empty()))
                {
                    Some(l) => l,
                    None => return false,
                };
                let mis_only = top && micros.len() == 1;
                match mlast {
                    MicroNode::Text(txt) if mis_only => {
                        // bugreports_CapsAfterOneWordPrefix
                        let mut words = Words::new(txt, |s| s.chars().any(|c| c.is_alphanumeric()));
                        words.next();
                        let is_single_word = words.next().is_none();
                        (txt.is_empty() || txt.trim_end().ends_with(".")) && !is_single_word
                    }
                    MicroNode::Text(txt) => txt.trim_end().ends_with("."),
                    MicroNode::Formatted(children, _)
                    | MicroNode::NoDecor(children)
                    | MicroNode::NoCase(children)
                    | MicroNode::Quoted { children, .. } => micro_ends_fs(children, false),
                }
            }
        }
    }
}

#[cfg(test)]
mod non_ascii_tests {
    use super::*;
    use crate::output::LocalizedQuotes;

    fn quoted(inner: &str, after: &str) -> Vec<InlineElement> {
        vec![
            InlineElement::Quoted {
                is_inner: false,
                localized: LocalizedQuotes::simple(),
                inlines: vec![InlineElement::Text(inner.into())],
            },
            InlineElement::Text(after.into()),
        ]
    }

    /// `'ĺ' as u8` truncates U+013A to b':'; it must not be treated as a colon.
    #[test]
    fn non_ascii_char_before_quote_end_is_not_punctuation() {
        for piq in [true, false] {
            for (inner, after) in [
                ("foo\u{13A}", ";"),
                ("foo\u{13A}", ":"),
                ("foo\u{13A}", "."),
                ("foo.", "\u{12C}"),
                ("foo;", "\u{12C}"),
                ("foo\u{22E}", ","),
            ] {
                let mut els = quoted(inner, after);
                let before = els.clone();
                move_punctuation(&mut els, Some(piq));
                // Only an ordinary, char-safe move is acceptable; the truncated
                // byte must never surface as a stray ASCII punctuation mark.
                let flat = format!("{:?}", els);
                assert!(
                    flat.contains('\u{13A}') || !inner.contains('\u{13A}'),
                    "lost non-ASCII char: {:?} -> {:?}",
                    before,
                    els
                );
                if !is_punc(inner.chars().last().unwrap())
                    && !can_move_in(after.chars().next().unwrap())
                {
                    assert_eq!(els, before, "piq={} {:?}", piq, before);
                }
            }
        }
    }
}

#[cfg(test)]
mod numeric_tests {
    use super::*;
    use csl::DisplayMode;

    fn text(s: &str) -> InlineElement {
        InlineElement::Micro(vec![MicroNode::Text(s.into())])
    }

    fn margins(left: Vec<InlineElement>) -> Option<String> {
        let mut nodes = vec![
            InlineElement::Div(DisplayMode::LeftMargin, left),
            InlineElement::Div(DisplayMode::RightInline, vec![text(" (2018) Data")]),
        ];
        normalise_text_elements(&mut nodes);
        first_text(&nodes[1]).map(String::from)
    }

    /// `downward()` drops the space of a right-inline that repeats the left margin's, but not
    /// after a number (`!blobIsNumber(child)`, citeproc_commonjs.js:6236). citeproc-js 1.4.63:
    /// american-journal-of-plant-sciences `32 </div><div class="csl-right-inline"> (2018) Data`,
    /// din-1505-2-alphanumeric `[Data18] </div><div class="csl-right-inline">Data`.
    #[test]
    fn number_left_margin_keeps_the_right_inline_space() {
        let number = InlineElement::Numeric(vec![InlineElement::Text("32".into()), text(" ")]);
        assert_eq!(margins(vec![number]).as_deref(), Some(" (2018) Data"));
        assert_eq!(margins(vec![text("[Data18] ")]).as_deref(), Some("(2018) Data"));
    }

    /// `<text variable="issue" suffix=", "/>` then `<text variable="page" prefix=" s. "/>`:
    /// citeproc-js 1.4.63 renders alkoholizmus-a-drogove-zavislosti as `2,  s. 56–64`.
    #[test]
    fn space_after_number_suffix_is_kept() {
        use crate::output::OutputFormat;
        let nodes = vec![
            InlineElement::Numeric(vec![InlineElement::Text("2".into()), text(", ")]),
            text(" s. 56"),
        ];
        let out = super::super::Markup::plain().output(nodes, false);
        assert_eq!(out.as_str(), "2,  s. 56");
    }

    fn plain(nodes: Vec<InlineElement>) -> String {
        use crate::output::OutputFormat;
        super::super::Markup::plain().output(nodes, false)
    }

    fn number(n: &str) -> Vec<InlineElement> {
        vec![InlineElement::Numeric(vec![InlineElement::Text(n.into())])]
    }

    fn suffix(s: &str) -> Vec<MicroNode> {
        vec![MicroNode::Text(s.into())]
    }

    /// bulletin-of-marine-science: `<group suffix=". ">` over `<text variable="page"
    /// suffix="."/>`. `upward()` moves the group's space up first (citeproc_commonjs.js:6054-6064),
    /// then `downward()` empties the group's `.` (:6215-6218). citeproc-js 1.4.63:
    /// `Adolescent Health 3: 86–93. </div>`.
    #[test]
    fn trailing_space_of_a_group_after_a_number_is_kept() {
        let mut b = number("86–93");
        append_suffix(&mut b, suffix("."));
        append_suffix(&mut b, suffix(". "));
        let mut nodes = vec![text("Adolescent Health 3: ")];
        nodes.extend(b);
        assert_eq!(plain(nodes).as_str(), "Adolescent Health 3: 86–93. ");
    }

    /// archaeonautica: the macro `page-bib` (`<group delimiter="&#160;" suffix=".">` over the
    /// page) inside `<group suffix=".&#9;">`. The macro group's empty suffix sits between the two
    /// (citeproc_commonjs.js:2928-2961), so `matchLastChar` (:5935-5961) drops the `.` of `.\t`.
    /// citeproc-js 1.4.63: `Il Mulino, p.\u{a0}73–96.\t</div>`.
    #[test]
    fn macro_between_number_and_group_suffix() {
        let mut b = number("73–96");
        append_suffix(&mut b, Vec::new());
        append_suffix(&mut b, suffix("."));
        numeric_group_slot(&mut b);
        append_suffix(&mut b, suffix(".\t"));
        let mut nodes = vec![text("Il Mulino, p.\u{a0}")];
        nodes.extend(b);
        assert_eq!(plain(nodes).as_str(), "Il Mulino, p.\u{a0}73–96.\t");
    }

    /// gost-r-7-0-5-2008-numeric-alphabetical: `<text macro="citation-number"/>` (the macro
    /// holds `<text variable="citation-number" suffix=". "/>`), then `<text macro="title"
    /// prefix=" "/>`. The macro's two groups make the left sibling no lone number
    /// (`blobIsNumber`, citeproc_commonjs.js:5866-5868), so `downward()` drops the repeated
    /// space (:6236-6242). citeproc-js 1.4.63: `47. Smith v Jones`.
    #[test]
    fn space_after_a_number_in_a_macro_is_dropped() {
        let mut nodes = number("47");
        append_suffix(&mut nodes, suffix(". "));
        numeric_group_slot(&mut nodes);
        nodes.push(text(" "));
        nodes.push(text("Smith v Jones"));
        assert_eq!(plain(nodes).as_str(), "47. Smith v Jones");
    }
}

/// Spaces that citeproc-js escapes per string (`text_escape`, citeproc_commonjs.js:22170 runs on
/// each affix, delimiter and field on its own) must not be merged into one `\s\s` pair.
#[cfg(test)]
mod per_string_escape_tests {
    use crate::output::markup::Markup;
    use crate::output::OutputFormat;
    use crate::IngestOptions;
    use csl::Affixes;

    fn affixes(prefix: &str, suffix: &str) -> Affixes {
        Affixes {
            prefix: prefix.into(),
            suffix: suffix.into(),
        }
    }

    /// styles european-journal-of-international-law, german-yearbook-of-international-law:
    /// `<group delimiter=" "><text variable="genre" suffix=" thesis,  "/>...` prints
    /// "(PhD thesis thesis,  available at ...)" with two plain spaces: the child's suffix loses
    /// its last space to the delimiter (`downward()`, :6225-6232).
    #[test]
    fn delimiter_keeps_its_space_next_to_a_suffix_space() {
        let fmt = Markup::test_html();
        let genre = fmt.affixed(
            fmt.ingest("PhD", &IngestOptions::default()),
            Some(&affixes("", " thesis,  ")),
        );
        let rest = fmt.ingest("available", &IngestOptions::default());
        let built = fmt.group(vec![genre, rest], " ", None);
        assert_eq!(fmt.output(built, false), "PhD thesis,  available");
    }

    /// A field's leading space is content: `txt_esc(prefix) + txt_esc(blobs)` (:5457) escapes the
    /// two apart, so a prefix " " and a field " 1" print as two plain spaces.
    #[test]
    fn content_space_is_not_merged_with_a_prefix_space() {
        let fmt = Markup::test_html();
        let built = fmt.affixed(
            fmt.ingest(" 1", &IngestOptions::default()),
            Some(&affixes(" ", "")),
        );
        assert_eq!(fmt.output(built, false), "  1");
    }

    /// style cahiers-d-ethnomusicologie: a suffix ". " and a prefix "\u{a0}:\u{a0}" print as
    /// ". \u{a0}:\u{a0}A4": a no-break space is no space for `downward()`, and the two strings
    /// are escaped apart.
    #[test]
    fn suffix_space_and_nbsp_prefix_stay_apart() {
        let fmt = Markup::test_html();
        let first = fmt.affixed(
            fmt.ingest("x", &IngestOptions::default()),
            Some(&affixes("", ". ")),
        );
        let second = fmt.affixed(
            fmt.ingest("A4", &IngestOptions::default()),
            Some(&affixes("\u{a0}:\u{a0}", "")),
        );
        let built = fmt.seq([first, second]);
        assert_eq!(fmt.output(built, false), "x. \u{a0}:\u{a0}A4");
    }

    /// style health-physics: `<group delimiter=" "><text term="in" suffix=": "/>...` prints
    /// "In: Rossi": the suffix loses its space to the delimiter, which keeps its own.
    #[test]
    fn delimiter_and_one_suffix_space_print_one_space() {
        let fmt = Markup::test_html();
        let term = fmt.affixed(
            fmt.ingest("In", &IngestOptions::default()),
            Some(&affixes("", ": ")),
        );
        let rest = fmt.ingest("Rossi", &IngestOptions::default());
        let built = fmt.group(vec![term, rest], " ", None);
        assert_eq!(fmt.output(built, false), "In: Rossi");
    }
}

#[cfg(test)]
mod delimiter_prefix_tests {
    use super::*;
    use crate::output::markup::Markup;
    use crate::output::OutputFormat;
    use csl::Affixes;

    fn group_with_prefixed_second(delimiter: &str, prefix: &str) -> String {
        let fmt = Markup::plain();
        let second = fmt.affixed_text(
            "A4".into(),
            None,
            Some(&Affixes {
                prefix: prefix.into(),
                suffix: "".into(),
            }),
        );
        let built = fmt.group(vec![fmt.plain("2023"), second], delimiter, None);
        fmt.output(built, false)
    }

    /// biomed-central: `<group delimiter=";">` over `<text variable="page" prefix=":"/>`.
    /// citeproc-js 1.4.63: `The Daily Example. 2023;:A4.`
    #[test]
    fn delimiter_does_not_merge_with_next_prefix() {
        assert_eq!(group_with_prefixed_second(";", ":").as_str(), "2023;:A4");
        // A repeated character is still dropped (`upward()`, citeproc_commonjs.js:6065-6072).
        assert_eq!(group_with_prefixed_second(",", ",").as_str(), "2023,A4");
        // Spaces between them keep the usual behaviour.
        assert_eq!(group_with_prefixed_second("; ", ":").as_str(), "2023; :A4");
    }
}
