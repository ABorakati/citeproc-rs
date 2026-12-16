// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2019 Corporation for Digital Scholarship

use std::borrow::Cow;
/// use GivenNameToken::*;
/// "John R L" == &[Name("John"), Initial("R"), Initial("L")]
/// "Jean-Luc K" = &[Name("Jean"), HyphenSegment("Luc", false), Initial("K")]
/// "R. L." = &[Initial("R"), Initial("L")]
///
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum GivenNameToken<'n> {
    Name(&'n str),
    Initial(&'n str),
    HyphenSegment(&'n str, bool),
    Other(&'n str),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct TaggedToken<'n> {
    open: &'n str,
    token: GivenNameToken<'n>,
    close: &'n str,
}

use self::GivenNameToken::*;

/// Emit an initialized token's text with `with` (e.g. `". "`) while placing any
/// non-whitespace prefix of `with` inside `close` tags and trailing whitespace
/// outside `close` tags, matching `citeproc-js` (`CSL.Util.Names.mergetag`):
/// `("<b>", "J", "</b>", ". ")` => `"<b>J.</b> "`.
fn push_initialized_with_tags(
    build: &mut String,
    open: &str,
    write_init: impl FnOnce(&mut String),
    close: &str,
    with: &str,
) {
    let non_ws = with.trim_end();
    let ws = &with[non_ws.len()..];
    build.push_str(open);
    write_init(build);
    build.push_str(non_ws);
    build.push_str(close);
    build.push_str(ws);
}

pub fn initialize<'n>(
    given_name: &'n str,
    initialize: bool,
    with: Option<&str>,
    initialize_with_hyphens: bool,
) -> Cow<'n, str> {
    if let Some(with) = with {
        #[derive(Copy, Clone, PartialEq)]
        enum State {
            Start,
            AfterInitial,
            AfterName,
        }

        let mut state = State::Start;
        let mut build = String::with_capacity(given_name.len());

        let mut process_token = |tagged: TaggedToken| {
            let TaggedToken { open, token, close } = tagged;
            state = match token {
                Name(ref n) => {
                    if initialize {
                        if state == State::AfterName {
                            // Exactly one space please
                            build.truncate(build.trim_end().len());
                            build.push(' ');
                        }
                        push_initialized_with_tags(
                            &mut build,
                            open,
                            |build| {
                                // name_LongAbbreviation.txt i.e. GIven => Gi.
                                if n.chars().any(|c| c.is_lowercase()) {
                                    let mut iter = n.chars();
                                    let mut seen_one = false;
                                    while let Some(c) = iter.next() {
                                        let upper = c.is_uppercase();
                                        if upper && seen_one {
                                            build.extend(c.to_lowercase());
                                            continue;
                                        } else if upper {
                                            build.push(c);
                                            seen_one = true;
                                            continue;
                                        } else if !seen_one {
                                            build.push(c);
                                        }
                                        break;
                                    }
                                } else if let Some(first) = n.chars().next() {
                                    build.push(first);
                                }
                            },
                            close,
                            with,
                        );
                        State::AfterInitial
                    } else {
                        if state != State::Start {
                            build.truncate(build.trim_end().len());
                            build.push(' ');
                        }
                        build.push_str(open);
                        build.push_str(n);
                        build.push_str(close);
                        State::AfterName
                    }
                }
                Initial(ref n) => {
                    if state == State::AfterName {
                        // Exactly one space please
                        build.truncate(build.trim_end().len());
                        build.push(' ');
                    }
                    push_initialized_with_tags(
                        &mut build,
                        open,
                        |build| build.push_str(n),
                        close,
                        with,
                    );
                    State::AfterInitial
                }
                HyphenSegment(ref n, had_dot) => {
                    let first_char = n.chars().next();
                    let starts_lowercase = first_char.map_or(true, |c| c.is_lowercase());
                    let starts_initial =
                        first_char.is_some_and(citeproc_unicode::is_name_initial_start);
                    if starts_lowercase {
                        if !initialize {
                            if initialize_with_hyphens {
                                build.truncate(build.trim_end().len());
                                build.push('-');
                            } else if state != State::Start {
                                build.truncate(build.trim_end().len());
                                build.push(' ');
                            }
                            build.push_str(open);
                            build.push_str(n);
                            build.push_str(close);
                            State::AfterName
                        } else if !initialize_with_hyphens {
                            // citeproc-js replaces '-' with ' ' before initializing when
                            // initialize-with-hyphen="false", so "Joon-ho" becomes "J ho".
                            if state != State::Start {
                                build.truncate(build.trim_end().len());
                                build.push(' ');
                            }
                            build.push_str(open);
                            build.push_str(n);
                            build.push_str(close);
                            State::AfterName
                        } else {
                            // name_LowercaseSurnameSuffix.txt: "Guo-ping" => "G"
                            state
                        }
                    } else if !starts_initial {
                        // Non-initializable segment (e.g. Hebrew vav `דוד-ויקטור` -> `ד.-ויקטור`
                        // or non-Romanesque script): preserve intact.
                        if initialize_with_hyphens {
                            build.truncate(build.trim_end().len());
                            build.push('-');
                        } else if state != State::Start {
                            build.truncate(build.trim_end().len());
                            build.push(' ');
                        }
                        build.push_str(open);
                        build.push_str(n);
                        build.push_str(close);
                        State::AfterName
                    } else if initialize {
                        if initialize_with_hyphens {
                            // Trim trailing whitespace from the previous with, as you don't want
                            // J. -L., you want J.-L.
                            build.truncate(build.trim_end().len());
                            build.push('-');
                        } else if state == State::AfterName {
                            build.truncate(build.trim_end().len());
                            build.push(' ');
                        }
                        push_initialized_with_tags(
                            &mut build,
                            open,
                            |build| {
                                if let Some(first) = n.chars().next() {
                                    build.push(first);
                                }
                            },
                            close,
                            with,
                        );
                        State::AfterInitial
                    } else {
                        let char_count = n.chars().count();
                        let is_abbrev = had_dot || char_count == 1;
                        if is_abbrev {
                            if initialize_with_hyphens {
                                if state != State::AfterInitial || char_count != 1 {
                                    build.truncate(build.trim_end().len());
                                    build.push('-');
                                }
                            } else if state == State::AfterName {
                                build.truncate(build.trim_end().len());
                                build.push(' ');
                            }
                            push_initialized_with_tags(
                                &mut build,
                                open,
                                |build| build.push_str(n),
                                close,
                                with,
                            );
                            State::AfterInitial
                        } else {
                            if initialize_with_hyphens {
                                build.truncate(build.trim_end().len());
                                build.push('-');
                            } else if state != State::Start {
                                build.truncate(build.trim_end().len());
                                build.push(' ');
                            }
                            build.push_str(open);
                            build.push_str(n);
                            build.push_str(close);
                            State::AfterName
                        }
                    }
                }
                Other(ref n) => {
                    if state != State::Start {
                        // Exactly one space please
                        build.truncate(build.trim_end().len());
                        build.push(' ');
                    }
                    build.push_str(open);
                    build.push_str(n);
                    build.push_str(close);
                    State::AfterName
                }
            }
        };

        for token in tokenize(given_name) {
            process_token(token)
        }

        // citeproc-js ends `CSL.Util.Names.doInitialize` and `doNormalize` by turning each run
        // of ASCII whitespace into one space (citeproc_commonjs.js:19194, 19252), so
        // `initialize-with=".  "` gives `J. P.`, while U+00A0 is left alone.
        let trimmed = build.trim();
        let mut out = String::with_capacity(trimmed.len());
        let mut prev_ascii_space = false;
        for c in trimmed.chars() {
            let ascii_space = matches!(c, '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ');
            if !ascii_space {
                out.push(c);
            } else if !prev_ascii_space {
                out.push(' ');
            }
            prev_ascii_space = ascii_space;
        }
        Cow::Owned(out)
    } else {
        Cow::Borrowed(given_name)
    }
}

// Need:
// Ph.  => [Initial("Ph")]
// MA.  => [Initial("M"), Initial("A")]
// M.A. => [Initial("M"), Initial("A")]
// MA   => [Initial("M"), Initial("A")]
// Ma   => [Name("Ma")]
// aa   => [Other("aa")]

/// Parse zero or more leading opening/inline HTML tags (`<b>`, `<i>`, `<span ...>`, etc.)
/// or closing tags (`</b>`, `</span>`, etc.).
fn html_tag(inp: &str) -> Option<(&str, &str)> {
    let after_lt = inp.strip_prefix('<')?;
    let end = after_lt.find(|c| c == '>' || c == '<')?;
    if end == 0 || !after_lt[end..].starts_with('>') {
        return None;
    }
    let (tag, rem) = inp.split_at(1 + end + 1);
    Some((rem, tag))
}

fn leading_html_tags(inp: &str) -> (&str, &str) {
    let mut rem = inp;
    while let Some((next, _)) = html_tag(rem) {
        rem = next;
    }
    let consumed = inp.len() - rem.len();
    (&inp[..consumed], rem)
}

fn trailing_close_tags(inp: &str) -> (&str, &str) {
    let mut rem = inp;
    while rem.starts_with("</") {
        if let Some((next, _)) = html_tag(rem) {
            rem = next;
        } else {
            break;
        }
    }
    let consumed = inp.len() - rem.len();
    (&inp[..consumed], rem)
}

fn initial_start_char(inp: &str) -> Option<(&str, &str)> {
    let ch = inp.chars().next()?;
    if citeproc_unicode::is_name_initial_start(ch) {
        let (matched, rem) = inp.split_at(ch.len_utf8());
        Some((rem, matched))
    } else {
        None
    }
}

fn normal(c: char) -> bool {
    !(c == '.' || c == '-' || c == '<' || c == '>')
}

fn take_while_normal(inp: &str) -> (&str, &str) {
    let end = inp.find(|c| !normal(c)).unwrap_or(inp.len());
    let (matched, rem) = inp.split_at(end);
    (rem, matched)
}

fn take_while1_normal(inp: &str) -> Option<(&str, &str)> {
    let (rem, matched) = take_while_normal(inp);
    if matched.is_empty() {
        None
    } else {
        Some((rem, matched))
    }
}

// Don't need to be certain there's a dot on the end, as the whole-string-no-dots case is
// already handled by name().
// "M.Ph" => ["M", "Ph"]
// "Ph."  => ["Ph"]
fn without_dot(inp: &str) -> Option<(&str, &str)> {
    let (after_first, _) = initial_start_char(inp)?;
    let (rem, _) = take_while_normal(after_first);
    let consumed = inp.len() - rem.len();
    Some((rem, &inp[..consumed]))
}

// "P" => "P"
// "Ph" => "Ph"
// "Ph." => "Ph"
fn initial_maybe_dot(inp: &str) -> Option<(&str, GivenNameToken<'_>)> {
    let (rem, init) = without_dot(inp)?;
    let rem = rem.strip_prefix('.').unwrap_or(rem);
    Some((rem, GivenNameToken::Initial(init)))
}

// "P." => "P"
// "Ph." => "Ph"
// "PA." => "PA"
fn initial_with_dot(inp: &str) -> Option<(&str, GivenNameToken<'_>)> {
    let (rem, init) = without_dot(inp)?;
    let rem = rem.strip_prefix('.')?;
    Some((rem, GivenNameToken::Initial(init)))
}

// Anything starting with an initializable character and no dots/hyphens/tags in it.
fn name(inp: &str) -> Option<(&str, GivenNameToken<'_>)> {
    let (after_first, _) = initial_start_char(inp)?;
    let (rem, _) = take_while1_normal(after_first)?;
    let consumed = inp.len() - rem.len();
    Some((rem, GivenNameToken::Name(&inp[..consumed])))
}

fn hyphen(inp: &str) -> Option<(&str, TaggedToken<'_>)> {
    let after_dash = inp.strip_prefix('-')?;
    let (open, after_open) = leading_html_tags(after_dash);
    let (after_seg, seg) = take_while1_normal(after_open)?;
    let after_dot_opt = after_seg.strip_prefix('.');
    let had_dot = after_dot_opt.is_some();
    let after_dot = after_dot_opt.unwrap_or(after_seg);
    let (close, rem) = trailing_close_tags(after_dot);
    Some((
        rem,
        TaggedToken {
            open,
            token: GivenNameToken::HyphenSegment(seg, had_dot),
            close,
        },
    ))
}

// E.g. "de"
fn other(inp: &str) -> (&str, GivenNameToken<'_>) {
    ("", GivenNameToken::Other(inp))
}

fn tagged_token(inp: &str, state: IterState) -> Option<(&str, TaggedToken<'_>)> {
    if let Some(res) = hyphen(inp) {
        return Some(res);
    }
    let (open, after_open) = leading_html_tags(inp);
    if after_open.is_empty() {
        // Standalone tags with no text after them: preserve as Other
        return Some((
            "",
            TaggedToken {
                open: "",
                token: GivenNameToken::Other(inp),
                close: "",
            },
        ));
    }
    let (after_tok, tok) = match state {
        IterState::Start => initial_with_dot(after_open)
            .or_else(|| name(after_open))
            .or_else(|| initial_maybe_dot(after_open))
            .unwrap_or_else(|| other(after_open)),
        IterState::TriedFull => {
            initial_maybe_dot(after_open).unwrap_or_else(|| other(after_open))
        }
    };
    let (close, mut rem) = trailing_close_tags(after_tok);
    // Handle a trailing dot placed immediately after a closing tag, e.g. `<b>J</b>.`
    if matches!(tok, GivenNameToken::Initial(_)) {
        if let Some(after_dot) = rem.strip_prefix('.') {
            rem = after_dot;
        }
    }
    Some((
        rem,
        TaggedToken {
            open,
            token: tok,
            close,
        },
    ))
}

#[derive(Copy, Clone)]
enum IterState {
    Start,
    TriedFull,
}

/// Split `given_name` on Unicode whitespace outside `<...>` HTML tags so attributes
/// such as `<span style="font-variant: small-caps;">John</span>` are never split.
fn split_words_preserving_tags(given_name: &str) -> Vec<&str> {
    let mut words = Vec::new();
    let mut in_tag = false;
    let mut start = 0;
    for (idx, ch) in given_name.char_indices() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if c.is_whitespace() && !in_tag => {
                if start < idx {
                    words.push(&given_name[start..idx]);
                }
                start = idx + c.len_utf8();
            }
            _ => {}
        }
    }
    if start < given_name.len() {
        words.push(&given_name[start..]);
    }
    words
}

fn tokenize<'a>(given_name: &'a str) -> impl Iterator<Item = TaggedToken<'a>> {
    struct TokenIter<'a> {
        state: IterState,
        remain: &'a str,
    }

    impl<'a> Iterator for TokenIter<'a> {
        type Item = TaggedToken<'a>;
        fn next(&mut self) -> Option<Self::Item> {
            if self.remain.is_empty() {
                None
            } else if let Some((remainder, token)) = tagged_token(self.remain, self.state) {
                if remainder.len() >= self.remain.len() {
                    // Guard against zero-progress loops on malformed input
                    let fallback = self.remain;
                    self.remain = "";
                    return Some(TaggedToken {
                        open: "",
                        token: GivenNameToken::Other(fallback),
                        close: "",
                    });
                }
                self.state = IterState::TriedFull;
                self.remain = remainder;
                Some(token)
            } else {
                None
            }
        }
    }

    split_words_preserving_tags(given_name)
        .into_iter()
        .flat_map(|word| TokenIter {
            state: IterState::Start,
            remain: word,
        })
}

#[test]
fn test_tokenize() {
    fn tok(inp: &str) -> Vec<GivenNameToken<'_>> {
        tokenize(inp).map(|t| t.token).collect()
    }
    assert_eq!(
        &tok("Ph. M.E.")[..],
        &[
            GivenNameToken::Initial("Ph"),
            GivenNameToken::Initial("M"),
            GivenNameToken::Initial("E"),
        ][..]
    );
    assert_eq!(&tok("ME")[..], &[GivenNameToken::Name("ME")][..]);
    assert_eq!(&tok("ME.")[..], &[GivenNameToken::Initial("ME")][..]);
    assert_eq!(
        &tok("A. Alan")[..],
        &[GivenNameToken::Initial("A"), GivenNameToken::Name("Alan")][..]
    );
}

#[test]
fn test_initialize_true_empty() {
    fn init(given_name: &str) -> Cow<'_, str> {
        initialize(given_name, true, Some(""), false)
    }
    assert_eq!(init("ME"), "M");
    assert_eq!(init("ME."), "ME");
    assert_eq!(init("A. Alan"), "AA");
    assert_eq!(init("John R L"), "JRL");
    assert_eq!(init("Jean-Luc K"), "JLK");
    assert_eq!(init("R. L."), "RL");
    assert_eq!(init("R L"), "RL");
    assert_eq!(init("John R.L."), "JRL");
    assert_eq!(init("John R L de Bortoli"), "JRL de B");
}

#[test]
fn test_initialize_true_period() {
    fn init(given_name: &str) -> Cow<'_, str> {
        initialize(given_name, true, Some("."), true)
    }
    assert_eq!(init("ME"), "M.");
    assert_eq!(init("ME."), "ME.");
    assert_eq!(init("A. Alan"), "A.A.");
    assert_eq!(init("John R L"), "J.R.L.");
    assert_eq!(init("Jean-Luc K"), "J.-L.K.");
    assert_eq!(init("R. L."), "R.L.");
    assert_eq!(init("R L"), "R.L.");
    assert_eq!(init("John R.L."), "J.R.L.");
    assert_eq!(init("John R L de Bortoli"), "J.R.L. de B.");
    assert_eq!(init("好 好"), "好 好");
}

#[test]
fn test_initialize_true_period_space() {
    fn init(given_name: &str) -> Cow<'_, str> {
        initialize(given_name, true, Some(". "), true)
    }
    assert_eq!(init("ME"), "M.");
    assert_eq!(init("ME."), "ME.");
    assert_eq!(init("A. Alan"), "A. A.");
    assert_eq!(init("John R L"), "J. R. L.");
    assert_eq!(init("Jean-Luc K"), "J.-L. K.");
    assert_eq!(init("R. L."), "R. L.");
    assert_eq!(init("R L"), "R. L.");
    assert_eq!(init("John R.L."), "J. R. L.");
    assert_eq!(init("John R L de Bortoli"), "J. R. L. de B.");
    assert_eq!(init("好 好"), "好 好");
}

#[test]
fn test_initialize_false_period() {
    fn init(given_name: &str) -> Cow<'_, str> {
        initialize(given_name, false, Some("."), true)
    }
    assert_eq!(init("ME"), "ME");
    assert_eq!(init("ME."), "ME.");
    assert_eq!(init("A. Alan"), "A. Alan");
    assert_eq!(init("John R L"), "John R.L.");
    assert_eq!(init("Jean-Luc K"), "Jean-Luc K.");
    assert_eq!(init("R. L."), "R.L.");
    assert_eq!(init("R L"), "R.L.");
    assert_eq!(init("John R.L."), "John R.L.");
    assert_eq!(init("John R L de Bortoli"), "John R.L. de Bortoli");
    assert_eq!(init("好 好"), "好 好");
    assert_eq!(init("Immel, Ph. M.E."), "Immel, Ph.M.E.")
}

#[test]
fn test_initialize_false_period_space() {
    fn init(given_name: &str) -> Cow<'_, str> {
        initialize(given_name, false, Some(". "), true)
    }
    assert_eq!(init("ME"), "ME");
    assert_eq!(init("ME."), "ME.");
    assert_eq!(init("A. Alan"), "A. Alan");
    assert_eq!(init("John R L"), "John R. L.");
    assert_eq!(init("Jean-Luc K"), "Jean-Luc K.");
    assert_eq!(init("R. L."), "R. L.");
    assert_eq!(init("R L"), "R. L.");
    assert_eq!(init("John R.L."), "John R. L.");
    assert_eq!(init("John R L de Bortoli"), "John R. L. de Bortoli");
    assert_eq!(init("好 好"), "好 好");
    assert_eq!(init("Immel, Ph. M.E."), "Immel, Ph. M. E.")
}

#[test]
fn test_in_text_markup_initialize_and_normalize() {
    assert_eq!(
        initialize("<b>John</b> Quiggly", true, Some(". "), true),
        "<b>J.</b> Q."
    );
    assert_eq!(
        initialize("<b>John</b>-Quiggly", true, Some(". "), true),
        "<b>J.</b>-Q."
    );
    assert_eq!(
        initialize("<b>J</b> Q", true, Some(". "), true),
        "<b>J.</b> Q."
    );
    assert_eq!(
        initialize("<b>J</b>-Q", true, Some(". "), true),
        "<b>J.</b>-Q."
    );
    assert_eq!(
        initialize("<b>J</b> Q", false, Some(". "), true),
        "<b>J.</b> Q."
    );
    assert_eq!(
        initialize("<b>John</b> Q", false, Some(". "), true),
        "<b>John</b> Q."
    );
    assert_eq!(
        initialize("<i><b>John</b></i>-<i>Quiggly</i>", true, Some(". "), true),
        "<i><b>J.</b></i>-<i>Q.</i>"
    );
    assert_eq!(
        initialize(
            r#"<span style="font-variant: small-caps;">John</span> Q"#,
            true,
            Some(". "),
            true
        ),
        r#"<span style="font-variant: small-caps;">J.</span> Q."#
    );
}

#[test]
fn test_lowercase_hyphenated_given_names() {
    // MLA 9 / Chicago Notes / OSCOLA: initialize="false" preserves lowercase hyphen segments
    assert_eq!(initialize("Joon-ho", false, Some(". "), true), "Joon-ho");
    assert_eq!(initialize("Joon-ho", false, Some(""), true), "Joon-ho");
    assert_eq!(initialize("Seo-yeon", false, Some(". "), true), "Seo-yeon");
    // AMA / GB/T 7714: initialize="true", initialize-with-hyphen="false" replaces '-' with ' '
    assert_eq!(initialize("Joon-ho", true, Some(""), false), "J ho");
    assert_eq!(initialize("Seo-yeon", true, Some(""), false), "S yeon");
    assert_eq!(initialize("Joon-ho", true, Some(". "), false), "J. ho");
    // name_LowercaseSurnameSuffix.txt: initialize="true", initialize-with-hyphen="true"
    assert_eq!(initialize("Guo-ping", true, Some(""), true), "G");
    assert_eq!(initialize("Joon-ho", true, Some(""), true), "J");
}

#[test]
fn test_unicode_whitespace_splitting() {
    assert_eq!(
        initialize("John\u{00A0}Quiggly", true, Some(". "), true),
        "J. Q."
    );
    assert_eq!(
        initialize("<b>John</b>\tQuiggly", true, Some(". "), true),
        "<b>J.</b> Q."
    );
}

/// citeproc-js collapses ASCII whitespace runs in initialized given names
/// (`CSL.Util.Names.doInitialize`, citeproc_commonjs.js:19252): the style
/// trends-in-glycoscience-and-glycotechnology has `initialize-with=".  "`, and citeproc-js prints
/// "Santos, J. P." for given "João Pedro". U+00A0 from `initialize-with=".&#160;"` stays
/// (style bibliotheque-d-archeologie-mediterraneenne-et-africaine-biama: "W.\u{a0}L.\u{a0}Tan").
#[test]
fn test_initialize_collapses_ascii_space_runs() {
    assert_eq!(initialize("João Pedro", true, Some(".  "), true), "J. P.");
    assert_eq!(initialize("Wei Ling", true, Some(".\u{a0}"), true), "W.\u{a0}L.");
}

#[test]
fn test_multilingual_script_initialization() {
    // Arabic: caseless Romanesque — single-word, multi-word, harakat combining marks, hyphenated
    assert_eq!(initialize("محمد", true, Some(". "), true), "م.");
    assert_eq!(initialize("محمد", true, Some(""), true), "م");
    assert_eq!(initialize("محمد", false, Some(". "), true), "محمد");
    assert_eq!(initialize("مُحَمَّد", true, Some(". "), true), "م.");
    assert_eq!(initialize("أبو بكر", true, Some(". "), true), "أ. ب.");
    assert_eq!(initialize("أبو بكر", true, Some(""), true), "أب");
    assert_eq!(initialize("عبد-الله", true, Some(". "), true), "ع.-ا.");
    assert_eq!(initialize("عبد-الله", true, Some(""), true), "ع-ا");
    assert_eq!(initialize("أبو ب", false, Some(". "), true), "أبو ب.");
    assert_eq!(initialize("<b>محمد</b>", true, Some(". "), true), "<b>م.</b>");

    // Hebrew: caseless Romanesque, except U+05D5 Vav (excluded by citeproc-js)
    assert_eq!(initialize("דוד", true, Some(". "), true), "ד.");
    assert_eq!(initialize("דוד", true, Some(""), true), "ד");
    assert_eq!(initialize("דוד", false, Some(". "), true), "דוד");
    assert_eq!(initialize("שרה", true, Some(". "), true), "ש.");
    assert_eq!(initialize("דוד בן", true, Some(". "), true), "ד. ב.");
    assert_eq!(initialize("דוד-יוסף", true, Some(". "), true), "ד.-י.");
    assert_eq!(initialize("ויקטור", true, Some(". "), true), "ויקטור");
    assert_eq!(initialize("דוד ויקטור", true, Some(". "), true), "ד. ויקטור");
    assert_eq!(initialize("דוד ויקטור", true, Some(""), true), "ד ויקטור");
    assert_eq!(initialize("דוד-ויקטור", true, Some(". "), true), "ד.-ויקטור");
    assert_eq!(initialize("דוד-ויקטור", true, Some(""), true), "ד-ויקטור");

    // Thai: caseless Romanesque (including leading vowels U+0E40..U+0E44)
    assert_eq!(initialize("สมชาย", true, Some(". "), true), "ส.");
    assert_eq!(initialize("สมชาย", true, Some(""), true), "ส");
    assert_eq!(initialize("สมชาย", false, Some(". "), true), "สมชาย");
    assert_eq!(initialize("เกียรติศักดิ์", true, Some(". "), true), "เ.");
    assert_eq!(initialize("สมชาย พงษ์", true, Some(". "), true), "ส. พ.");
    assert_eq!(initialize("สมชาย พงษ์", true, Some(""), true), "สพ");
    assert_eq!(initialize("ส. ช.", true, Some(". "), true), "ส. ช.");

    // Devanagari & CJK: non-Romanesque — never initialized
    assert_eq!(initialize("अमित", true, Some(". "), true), "अमित");
    assert_eq!(initialize("अमित", true, Some(""), true), "अमित");
    assert_eq!(initialize("अमित कुमार", true, Some(". "), true), "अमित कुमार");
    assert_eq!(initialize("प्रिया", true, Some(". "), true), "प्रिया");
    assert_eq!(initialize("太郎", true, Some(". "), true), "太郎");
    assert_eq!(initialize("철수", true, Some(". "), true), "철수");
    assert_eq!(initialize("小明", true, Some(""), true), "小明");
}

#[test]
fn test_hyphenated_given_names_and_initial_normalization() {
    let cases = [
        // (input, init, hyphen, ". ", ".", " ")
        ("J-H", true, true, "J.-H.", "J.-H.", "J-H"),
        ("J-H", true, false, "J. H.", "J.H.", "J H"),
        ("J-H", false, true, "J. H.", "J.H.", "J H"),
        ("J-H", false, false, "J. H.", "J.H.", "J H"),
        ("J.-H.", true, true, "J.-H.", "J.-H.", "J-H"),
        ("J.-H.", true, false, "J. H.", "J.H.", "J H"),
        ("J.-H.", false, true, "J. H.", "J.H.", "J H"),
        ("J.-H.", false, false, "J. H.", "J.H.", "J H"),
        ("J-P", true, true, "J.-P.", "J.-P.", "J-P"),
        ("J-P", true, false, "J. P.", "J.P.", "J P"),
        ("J-P", false, true, "J. P.", "J.P.", "J P"),
        ("J-P", false, false, "J. P.", "J.P.", "J P"),
        ("J-Pierre", true, true, "J.-P.", "J.-P.", "J-P"),
        ("J-Pierre", true, false, "J. P.", "J.P.", "J P"),
        ("J-Pierre", false, true, "J.-Pierre", "J.-Pierre", "J-Pierre"),
        ("J-Pierre", false, false, "J. Pierre", "J. Pierre", "J Pierre"),
        ("Jean-H", true, true, "J.-H.", "J.-H.", "J-H"),
        ("Jean-H", true, false, "J. H.", "J.H.", "J H"),
        ("Jean-H", false, true, "Jean-H.", "Jean-H.", "Jean-H"),
        ("Jean-H", false, false, "Jean H.", "Jean H.", "Jean H"),
        ("Jean-Luc", true, true, "J.-L.", "J.-L.", "J-L"),
        ("Jean-Luc", true, false, "J. L.", "J.L.", "J L"),
        ("Jean-Luc", false, true, "Jean-Luc", "Jean-Luc", "Jean-Luc"),
        ("Jean-Luc", false, false, "Jean Luc", "Jean Luc", "Jean Luc"),
        ("Jean-le-Rond", true, true, "J.-R.", "J.-R.", "J-R"),
        ("Jean-le-Rond", true, false, "J. le R.", "J. le R.", "J le R"),
        ("Jean-le-Rond", false, true, "Jean-le-Rond", "Jean-le-Rond", "Jean-le-Rond"),
        ("Jean-le-Rond", false, false, "Jean le Rond", "Jean le Rond", "Jean le Rond"),
    ];

    for (input, init, hyphen, exp_dot_sp, exp_dot, exp_sp) in cases {
        assert_eq!(
            initialize(input, init, Some(". "), hyphen),
            exp_dot_sp,
            "input={input:?} init={init} hyphen={hyphen} with=\". \""
        );
        assert_eq!(
            initialize(input, init, Some("."), hyphen),
            exp_dot,
            "input={input:?} init={init} hyphen={hyphen} with=\".\""
        );
        assert_eq!(
            initialize(input, init, Some(" "), hyphen),
            exp_sp,
            "input={input:?} init={init} hyphen={hyphen} with=\" \""
        );
    }

    assert_eq!(initialize("Jean-le-Rond", true, Some(""), false), "J le R");
    assert_eq!(initialize("Jean-Luc", true, Some(""), false), "JL");
    assert_eq!(initialize("J.-Ph.", false, Some(". "), true), "J.-Ph.");
    assert_eq!(initialize("J.-Ph.", false, Some("."), true), "J.-Ph.");
    assert_eq!(initialize("J.-Ph.", false, Some(" "), true), "J-Ph");
}

