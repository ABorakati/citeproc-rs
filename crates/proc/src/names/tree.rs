// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! The output tree of one `cs:names` variable, built the way `CSL.NameOutput` builds it.
//!
//! Every function names the citeproc-js function it copies and its lines in
//! `citeproc_commonjs.js` (1.4.63), as `JS:<lines>`. Levels follow citeproc-js: every `_join`
//! makes one level (`E`) with one wrapper level (`W`) per element, delimiters between names and
//! name parts are suffixes of the element in front of them, the last separator is a blob of its
//! own, `cs:name` decorations and affixes sit on a wrapper per name, and `cs:et-al` joins add one
//! more level with the `cs:name` strings.

use super::initials::initialize;
use super::{appended, NameToken, OneNameVar};
use crate::disamb::names::{DisambNameRatchet, NameIR};
use crate::prelude::*;
use citeproc_io::PersonName;
use citeproc_io::output::markup::DecorScope;
use citeproc_unicode::starts_with_romanesque;
use csl::{Affixes, DelimiterPrecedes, DemoteNonDroppingParticle, Formatting, NameAnd, NameForm};
use csl::{NamePart, Position};

/// A `CSL.Blob` whose `strings.prefix` and `strings.suffix` are still just strings: the single
/// blob of `build` receives them in [`Piece::finish`]. `_join` appends delimiters to `suffix`
/// of an element after the element was made (JS:12826, 12839), which a finished blob cannot take
/// back.
pub(super) struct Piece<O: OutputFormat> {
    build: O::Build,
    prefix: SmartString,
    suffix: SmartString,
}

impl<O: OutputFormat> Piece<O> {
    /// `None` for what citeproc-js calls an empty blob (`!blob.blobs.length`, JS:12669-12676).
    pub(super) fn new(fmt: &O, build: O::Build) -> Option<Self> {
        if fmt.is_empty(&build) {
            None
        } else {
            Some(Piece::kept(build))
        }
    }

    /// A blob that stays in a join even when it has no content: citeproc-js purges the final
    /// join (`and`, `…`) only after it applied the delimiters (JS:12828, 12841).
    fn kept(build: O::Build) -> Self {
        Piece {
            build,
            prefix: SmartString::new(),
            suffix: SmartString::new(),
        }
    }

    /// `blob.strings.prefix = tok.strings.prefix; blob.strings.suffix = tok.strings.suffix`
    /// (JS:13851-13857, 13874-13882, 13906-13912).
    fn set_affixes(&mut self, affixes: Option<&Affixes>) {
        self.prefix = affixes.map_or_else(SmartString::new, |a| a.prefix.clone());
        self.suffix = affixes.map_or_else(SmartString::new, |a| a.suffix.clone());
    }

    /// `blob.strings.suffix += s` (JS:12826, 12839).
    fn add_suffix(&mut self, s: &str) {
        self.suffix.push_str(s);
    }

    pub(super) fn finish(self, fmt: &O) -> O::Build {
        if self.prefix.is_empty() && self.suffix.is_empty() {
            return self.build;
        }
        let affixes = Affixes {
            prefix: self.prefix,
            suffix: self.suffix,
        };
        fmt.affixed(self.build, Some(&affixes))
    }
}

/// `CSL.NameOutput.prototype._join` (JS:12814-12857): purge, add the delimiter to the suffix of
/// the elements in front, then one level with one wrapper level per element.
fn join<O: OutputFormat>(
    fmt: &O,
    blobs: Vec<Option<Piece<O>>>,
    delimiter: &str,
    final_join: Option<Piece<O>>,
) -> Option<Piece<O>> {
    let mut blobs: Vec<Piece<O>> = blobs.into_iter().flatten().collect();
    if blobs.is_empty() {
        return None;
    }
    if blobs.len() > 1 {
        if blobs.len() == 2 {
            match final_join {
                None => blobs[0].add_suffix(delimiter),
                Some(final_join) => blobs.insert(1, final_join),
            }
        } else {
            let offset = usize::from(final_join.is_some());
            let last = blobs.pop().expect("more than two blobs");
            let n = blobs.len();
            for blob in &mut blobs[..n - offset] {
                blob.add_suffix(delimiter);
            }
            if let Some(final_join) = final_join {
                blobs.push(final_join);
            }
            blobs.push(last);
        }
    }
    let wrapped: Vec<O::Build> = blobs
        .into_iter()
        .map(|blob| fmt.group(vec![blob.finish(fmt)], "", None))
        .collect();
    Piece::new(fmt, fmt.group(wrapped, "", None))
}

/// The last character citeproc-js tests in `hasJoiningPunctuation` (JS:13786-13798).
fn has_joining_punctuation(s: &str) -> bool {
    s.chars()
        .next_back()
        .map_or(false, |c| matches!(c, '\u{2019}' | '\'' | '-' | ' '))
}

impl<'a, O: OutputFormat> OneNameVar<'a, O> {
    /// A name part's text as it prints.
    pub(super) fn stripped<'s>(&self, text: &'s str) -> std::borrow::Cow<'s, str> {
        if self.strip_periods && text.contains('.') {
            text.replace('.', "").into()
        } else {
            text.into()
        }
    }

    fn leaf(
        &self,
        part: &Option<NamePart>,
        text: Option<&str>,
        is_english: bool,
        locale: Option<&csl::Atom>,
    ) -> Option<Piece<O>> {
        let text = self.stripped(text?);
        if text.is_empty() {
            return None;
        }
        Piece::new(
            self.fmt,
            self.format_with_part(part, &text, is_english, locale),
        )
    }

    /// `CSL.Util.Names.initializeWith(suffix, initialize-with, true)` (JS:14106-14108,
    /// 19056-19117, 19149-19195) for a suffix of one word: with `initialize-with` an abbreviation
    /// loses its period (`Jr.` is `Jr`), and gets the terminator back with the trailing white
    /// space cut: `Jr.` for `.`, `Jr` for `""` or a space. A suffix that is no abbreviation stays.
    fn normalized_suffix<'s>(&self, suffix: &'s str) -> std::borrow::Cow<'s, str> {
        let Some(with) = self.name_el.initialize_with.as_deref() else {
            return suffix.into();
        };
        let is_abbreviation = suffix.chars().count() > 1 && suffix.ends_with('.');
        if suffix.contains(char::is_whitespace) || !is_abbreviation {
            return suffix.into();
        }
        let word = &suffix[..suffix.len() - 1];
        let mut out = String::from(word);
        out.push_str(with);
        let trimmed = out
            .trim_end_matches(|c: char| {
                matches!(c, '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{feff}' | '\u{a0}')
            })
            .len();
        out.truncate(trimmed);
        out.into()
    }

    /// `_nameSuffix` (JS:14102-14123): a final `.` leaves the text and joins the leaf suffix.
    fn suffix_leaf(&self, suffix: &str) -> Option<Piece<O>> {
        let stripped = self.stripped(suffix);
        let (text, period) = match stripped.strip_suffix('.') {
            Some(text) => (text, "."),
            None => (stripped.as_ref(), ""),
        };
        let build = self
            .fmt
            .text_node(appended(SmartString::from(text)), None);
        let mut piece = Piece::new(self.fmt, build)?;
        piece.suffix = period.into();
        Some(piece)
    }

    /// One personal name as `CSL.NameOutput._renderNames` leaves it in the list (JS:13663-13667):
    /// the blob of `_renderOnePersonalName` inside a wrapper with the `cs:name` decorations and
    /// affixes. The flag is `blob.isInverted`.
    pub(super) fn person_piece(
        &self,
        pn: &PersonName,
        seen_one: bool,
        is_english: bool,
        locale: Option<&csl::Atom>,
    ) -> Option<(Piece<O>, bool)> {
        let (blob, inverted) = self.personal_blob(pn, seen_one, is_english, locale)?;
        let fmt = self.fmt;
        let wrapper = fmt.group(
            vec![blob.finish(fmt)],
            "",
            self.name_el.formatting,
        );
        // `append(blob, token)` makes the wrapper; nothing is pushed into it (JS:5314, 13665)
        let wrapper = fmt.decor_scope(wrapper, DecorScope::Wrapper);
        let mut piece = Piece::new(fmt, wrapper)?;
        piece.set_affixes(self.name_el.affixes.as_ref());
        Some((piece, inverted))
    }

    /// `CSL.NameOutput.prototype._renderOnePersonalName` (JS:13763-13938), without the sort-key
    /// branch.
    fn personal_blob(
        &self,
        pn: &PersonName,
        seen_one: bool,
        is_english: bool,
        locale: Option<&csl::Atom>,
    ) -> Option<(Piece<O>, bool)> {
        let fmt = self.fmt;
        let el = self.name_el;
        let family_part = &el.name_part_family;
        let given_part = &el.name_part_given;
        // `useLevel === 0` (JS:14080-14083, 13771-13774): the given name, the dropping particle
        // and the suffix are `false`.
        let short = el.form == Some(NameForm::Short);

        // JS:14073-14088: the given name, initialized or not
        let given_text: Option<SmartString> = if short {
            None
        } else {
            pn.given.as_ref().filter(|g| !g.is_empty()).map(|g| {
                let initialized = initialize(
                    g,
                    el.initialize.unwrap_or(true),
                    if pn.family.is_some() {
                        el.initialize_with.as_ref().map(|s| s.as_ref())
                    } else {
                        None
                    },
                    self.initialize_with_hyphen,
                );
                SmartString::from(initialized.as_ref())
            })
        };

        let dp = if short {
            None
        } else {
            self.leaf(
                given_part,
                pn.dropping_particle.as_deref(),
                is_english,
                locale,
            )
        };
        let ndp = self.leaf(
            family_part,
            pn.non_dropping_particle.as_deref(),
            is_english,
            locale,
        );
        let family = self.leaf(family_part, pn.family.as_deref(), is_english, locale);
        let given = self.leaf(given_part, given_text.as_deref(), is_english, locale);
        let suffix = if short {
            None
        } else {
            pn.suffix
                .as_deref()
                .filter(|s| !s.is_empty())
                .and_then(|s| self.suffix_leaf(&self.normalized_suffix(s)))
        };

        let nbspace = self.name_part_space;
        let has_hyphenated_ndp = ndp.is_some()
            && pn
                .non_dropping_particle
                .as_deref()
                .map_or(false, has_joining_punctuation);

        // JS:13810-13812: no romanesque characters in the family name
        if !pn.is_latin_cyrillic {
            let blob = join(fmt, vec![ndp, family, given], "", None)?;
            return Some((blob, false));
        }

        if self.naso(seen_one) {
            // JS:13831-13888
            let mut sort_sep = el.sort_separator.as_deref().unwrap_or(", ");
            if matches!(given_text.as_deref(), Some("Lord") | Some("Lady")) {
                sort_sep = ", ";
            }
            let (family, second) = if self.demote_non_dropping_particle
                == DemoteNonDroppingParticle::DisplayAndSort
            {
                let second = join(fmt, vec![given, dp], " ", None);
                let mut second = join(fmt, vec![second, ndp], " ", None);
                if let (Some(second), Some(part)) = (second.as_mut(), given_part) {
                    second.set_affixes(part.affixes.as_ref());
                }
                let mut family = family;
                if let (Some(family), Some(part)) = (family.as_mut(), family_part) {
                    family.set_affixes(part.affixes.as_ref());
                }
                (family, second)
            } else {
                let mut first = join(
                    fmt,
                    vec![ndp, family],
                    if has_hyphenated_ndp { "" } else { nbspace },
                    None,
                );
                if let (Some(first), Some(part)) = (first.as_mut(), family_part) {
                    first.set_affixes(part.affixes.as_ref());
                }
                let mut second = join(fmt, vec![given, dp], " ", None);
                if let (Some(second), Some(part)) = (second.as_mut(), given_part) {
                    second.set_affixes(part.affixes.as_ref());
                }
                (first, second)
            };
            let merged = join(fmt, vec![family, second], sort_sep, None);
            let blob = join(fmt, vec![merged, suffix], sort_sep, None)?;
            return Some((blob, true));
        }

        // JS:13889-13927: plain vanilla
        let mut dp = dp;
        let mut family = family;
        if let (Some(dp_text), Some(_), None) = (
            pn.dropping_particle.as_deref().filter(|s| !s.is_empty()),
            pn.family.as_deref().filter(|s| !s.is_empty()),
            pn.non_dropping_particle.as_deref().filter(|s| !s.is_empty()),
        ) {
            let last = dp_text.chars().next_back();
            let rest = &dp_text[..dp_text.len() - last.map_or(0, char::len_utf8)];
            if matches!(last, Some('\'') | Some('\u{2bc}') | Some('\u{2019}') | Some('-'))
                && rest != "de"
            {
                family = join(fmt, vec![dp.take(), family], "", None);
            }
        }
        let second = if has_hyphenated_ndp {
            let second = join(fmt, vec![ndp, family], "", None);
            join(fmt, vec![dp, second], nbspace, None)
        } else {
            join(fmt, vec![dp, ndp, family], nbspace, None)
        };
        let suffix_sep = if pn.comma_suffix { ", " } else { " " };
        let mut second = join(fmt, vec![second, suffix], suffix_sep, None);
        if let (Some(second), Some(part)) = (second.as_mut(), family_part) {
            second.set_affixes(part.affixes.as_ref());
        }
        let mut given = given;
        if let (Some(given), Some(part)) = (given.as_mut(), given_part) {
            given.set_affixes(part.affixes.as_ref());
        }
        // initialize-with holding a no-break space counts for a given name of
        // `initializationLevel === 1` (JS:13918-13926): `form="long"` with an `initialize-with`
        // (`defaultLevel`, JS:14055-14061), whether or not `initialize` is false
        let space = if el.form != Some(NameForm::Short)
            && el
                .initialize_with
                .as_deref()
                .map_or(false, |w| w.chars().any(|c| c == '\u{a0}' || c == '\u{feff}'))
        {
            nbspace
        } else {
            " "
        };
        let blob = join(fmt, vec![given, second], space, None)?;
        Some((blob, false))
    }

    /// `_renderInstitutionName` (JS:13416-13507) for a default institution (`long` parts only,
    /// no pipes): `E{isInstitution} > W > E > W > T`. A `cs:name` wrapper is not applied.
    pub(super) fn institution_piece(&self, leaf: O::Build) -> Option<Piece<O>> {
        let fmt = self.fmt;
        // JS:13611-13614: the part-separator is the name delimiter, but a single part does not
        // use it
        let part = join(fmt, vec![Piece::new(fmt, leaf)], "", None);
        join(fmt, vec![part], " ", None)
    }
}

/// How the shown names are joined: `etal_spec[pos].freeters` (JS:13298-13328).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ListEnd {
    And,
    EtAl,
    Ellipsis,
}

impl<O: OutputFormat> NameIR<O> {
    /// The tree of this variable as `CSL.NameOutput.outputNames` builds it (JS:12028-12075):
    /// the join of the list in `E{W{..}}` (`varblob`), inside the level `_applyLabels` makes for a
    /// `cs:label`. The levels around it (`cs:names` wrapper, top `E` with the `names-delimiter`)
    /// are IR sequences.
    pub(crate) fn build_tree(
        &self,
        fmt: &O,
        position: Position,
        substitute: Option<(u32, &str)>,
    ) -> Option<O::Build> {
        let el = &self.names_inheritance.name;
        let runner = self.one_name_var(el, fmt);
        let is_english = self.names_inheritance.is_english;
        let locale = self.names_inheritance.locale.as_ref();
        let and_text = self.and_text();
        let tokens = runner.name_tokens(
            position,
            &self.disamb_names,
            false,
            self.etal_term.as_ref(),
            starts_with_romanesque(and_text),
        );

        let (mut subst_count, subst_text) = substitute.unwrap_or((0, ""));
        let subst_text = crate::renderer::decode_xml_numeric_entities(subst_text);
        let mut end = ListEnd::And;
        let mut etal: Option<(&SmartString, Option<Formatting>)> = None;
        let mut shown: Vec<(Piece<O>, bool, bool)> = Vec::new();
        let mut cloned_runner = runner.clone();
        for token in &tokens {
            match token {
                NameToken::Name(index) => {
                    let (piece, inverted, institution) = match self.disamb_names.get(*index)? {
                        DisambNameRatchet::Literal { literal, .. } => {
                            (runner.institution_piece(literal.clone()), false, true)
                        }
                        DisambNameRatchet::Person(ratchet) => {
                            cloned_runner.name_el = &ratchet.data.el;
                            let value = &ratchet.data.value;
                            let seen_one = !ratchet.data.primary;
                            if value.is_literal {
                                let leaf = cloned_runner.literal_leaf(value, is_english, locale);
                                (cloned_runner.institution_piece(leaf), false, true)
                            } else {
                                match cloned_runner.person_piece(value, seen_one, is_english, locale)
                                {
                                    Some((piece, inverted)) => (Some(piece), inverted, false),
                                    None => (None, false, false),
                                }
                            }
                        }
                    };
                    let Some(piece) = piece else { continue };
                    // `subsequent-author-substitute` replaces the blobs of the name blob
                    // (`name_node.children`, JS:19836-19915): the wrapper stays
                    let piece = if subst_count > 0 {
                        subst_count -= 1;
                        self.substituted(&runner, piece, institution, subst_text.as_ref())
                    } else {
                        piece
                    };
                    shown.push((piece, inverted, institution));
                }
                NameToken::EtAl(text, formatting) => {
                    end = ListEnd::EtAl;
                    etal = Some((text, *formatting));
                }
                NameToken::Ellipsis => end = ListEnd::Ellipsis,
                NameToken::Delimiter | NameToken::And | NameToken::Space => {}
            }
        }

        // `_setEtAlParameter` (JS:13307-13328): a list that was cut short ends in the et-al term,
        // even when the term is empty
        if end == ListEnd::And && shown.len() < self.disamb_names.len() {
            end = ListEnd::EtAl;
        }
        let delimiter = el.delimiter.as_opt_str().unwrap_or(", ");
        let list = self.join_persons(fmt, &runner, shown, end, etal, delimiter)?;
        let varblob = join(fmt, vec![Some(list)], "", None)?.finish(fmt);

        // `_applyLabels` (JS:12213-12255)
        let label = &self.names_inheritance.label;
        Some(match label {
            Some(label) => {
                let text = self.built_label.clone().unwrap_or_default();
                let children = if label.after_name {
                    vec![varblob, text]
                } else {
                    vec![text, varblob]
                };
                fmt.group(children, "", None)
            }
            None => varblob,
        })
    }

    /// The text of `and`: the `and` term or the symbol (JS:14765-14774).
    fn and_text(&self) -> &str {
        match self.names_inheritance.name.and {
            Some(NameAnd::Symbol) => self
                .names_inheritance
                .and_symbol_term
                .as_ref()
                .map(|x| x.as_str())
                .unwrap_or("&"),
            _ => self.and_term.as_ref().map(|x| x.as_str()).unwrap_or("and"),
        }
    }

    /// The blobs of a name that `subsequent-author-substitute` replaced (JS:19836-19915).
    fn substituted(
        &self,
        runner: &OneNameVar<'_, O>,
        piece: Piece<O>,
        institution: bool,
        text: &str,
    ) -> Piece<O> {
        let fmt = runner.fmt;
        let inner = Piece::new(
            fmt,
            fmt.group(vec![fmt.text_node(SmartString::from(text), None)], "", None),
        );
        match inner {
            None => piece,
            Some(inner) if institution => inner,
            Some(inner) => {
                // keep the wrapper of the name, with its decorations and affixes
                let wrapper = fmt.group(
                    vec![inner.finish(fmt)],
                    "",
                    self.names_inheritance.name.formatting,
                );
                match Piece::new(fmt, wrapper) {
                    Some(mut wrapper) => {
                        wrapper.set_affixes(self.names_inheritance.name.affixes.as_ref());
                        wrapper
                    }
                    None => piece,
                }
            }
        }
    }

    /// `joinPersons` (JS:12678-12706).
    fn join_persons(
        &self,
        fmt: &O,
        runner: &OneNameVar<'_, O>,
        shown: Vec<(Piece<O>, bool, bool)>,
        end: ListEnd,
        etal: Option<(&SmartString, Option<Formatting>)>,
        delimiter: &str,
    ) -> Option<Piece<O>> {
        let el = &self.names_inheritance.name;
        let count = shown.len();
        if count == 0 {
            return None;
        }
        let inverted_before_last = if count > 1 { shown[count - 2].1 } else { false };
        let last_is_institution = shown.last().map_or(false, |s| s.2);
        let blobs: Vec<Option<Piece<O>>> = shown.into_iter().map(|(piece, _, _)| Some(piece)).collect();
        let after_inverted =
            el.delimiter_precedes_last == Some(DelimiterPrecedes::AfterInvertedName);
        // `_getAfterInvertedName` (JS:12741-12751)
        let with_inverted_prefix = |mut piece: Piece<O>| {
            if after_inverted && count > 1 && inverted_before_last {
                piece.prefix = delimiter.into();
            }
            piece
        };
        match end {
            ListEnd::EtAl => {
                // `_joinEtAl` (JS:12772-12789)
                let list = join(fmt, blobs, delimiter, None)?;
                let leaf = match etal {
                    Some((text, formatting)) => {
                        self.etal_leaf(runner, text, formatting, count > 1, delimiter)
                    }
                    None => O::Build::default(),
                };
                // the level carries the strings of the `cs:name` token, delimiter excepted
                let level = fmt.group(vec![list.finish(fmt), leaf], "", el.formatting);
                // only the children of this level are pushed into it (JS:12777-12786)
                let level = fmt.decor_scope(level, DecorScope::Children);
                let mut piece = Piece::new(fmt, level)?;
                piece.set_affixes(el.affixes.as_ref());
                Some(piece)
            }
            ListEnd::Ellipsis => {
                // `_joinEllipsis` (JS:12792-12805)
                let final_join = if count > 1 {
                    let mut piece = Piece::kept(fmt.text_node(SmartString::from("\u{2026}"), None));
                    // With `et-al-min="2"` citeproc-js clamps the names before the ellipsis to
                    // `et-al-min - 2 = 0` (JS:13051-13053) and renders the last name alone, so
                    // there is no citeproc-js output to copy for `et-al-use-first="1"`; keep
                    // the first name and follow the specification (`J. Smith, … B. Gates`).
                    // See docs/citeproc-js-differences.md.
                    let js_drops_first = el.et_al_min.unwrap_or(0) <= 2;
                    piece.prefix = if count > 2 || js_drops_first {
                        delimiter.into()
                    } else {
                        " ".into()
                    };
                    piece.suffix = " ".into();
                    Some(with_inverted_prefix(piece))
                } else {
                    None
                };
                join(fmt, blobs, delimiter, final_join)
            }
            ListEnd::And => {
                // `_joinAnd` (JS:12807-12811), `_getAndJoin` (JS:12753-12770)
                let final_join = if count > 1 {
                    let piece = if last_is_institution {
                        self.institution_and(fmt, count > 2, delimiter)
                    } else {
                        self.name_and(fmt, count > 2, delimiter)
                    };
                    Some(with_inverted_prefix(piece))
                } else {
                    None
                };
                join(fmt, blobs, delimiter, final_join)
            }
        }
    }

    /// `name.and.single` / `name.and.multiple` (JS:14765-14828).
    fn name_and(&self, fmt: &O, multiple: bool, delimiter: &str) -> Piece<O> {
        let el = &self.names_inheritance.name;
        if el.and.is_none() {
            // JS:14820-14828: the last separator is a blob holding the delimiter
            return Piece::kept(fmt.text_node(SmartString::from(delimiter), None));
        }
        let text = self.and_text();
        let (mut single, mut many, suffix) = if starts_with_romanesque(text) {
            (" ", delimiter, " ")
        } else {
            ("", "", "")
        };
        match el.delimiter_precedes_last {
            Some(DelimiterPrecedes::Always) => single = delimiter,
            Some(DelimiterPrecedes::Never) => {
                if !many.is_empty() {
                    many = " ";
                }
            }
            Some(DelimiterPrecedes::AfterInvertedName) => {
                if !single.is_empty() {
                    single = delimiter;
                }
                if !many.is_empty() {
                    many = " ";
                }
            }
            Some(DelimiterPrecedes::Contextual) | None => {}
        }
        let mut piece = Piece::kept(fmt.text_node(appended(SmartString::from(text)), None));
        piece.prefix = if multiple { many } else { single }.into();
        piece.suffix = suffix.into();
        piece
    }

    /// `institution.and.single` / `institution.and.multiple` (`addInstitutionNodes` JS:2020-2026,
    /// `CSL.Node.institution` JS:11006-11059): an implicit `cs:institution` inherits `and`,
    /// `delimiter`, and `delimiter-precedes-last` from `cs:name`, applying `Always` and `Never`
    /// while leaving `AfterInvertedName` to `with_inverted_prefix`.
    fn institution_and(&self, fmt: &O, multiple: bool, delimiter: &str) -> Piece<O> {
        let el = &self.names_inheritance.name;
        if el.and.is_none() {
            return Piece::kept(fmt.text_node(SmartString::from(delimiter), None));
        }
        let text = self.and_text();
        let (mut single, mut many, suffix) = if starts_with_romanesque(text) {
            (" ", delimiter, " ")
        } else {
            ("", "", "")
        };
        match el.delimiter_precedes_last {
            Some(DelimiterPrecedes::Always) => single = delimiter,
            Some(DelimiterPrecedes::Never) => {
                if !many.is_empty() {
                    many = " ";
                }
            }
            Some(DelimiterPrecedes::AfterInvertedName)
            | Some(DelimiterPrecedes::Contextual)
            | None => {}
        }
        let mut piece = Piece::kept(fmt.text_node(appended(SmartString::from(text)), None));
        piece.prefix = if multiple { many } else { single }.into();
        piece.suffix = suffix.into();
        piece
    }

    /// `et-al.single` / `et-al.multiple` (JS:13208-13221, 14981-15007).
    fn etal_leaf(
        &self,
        runner: &OneNameVar<'_, O>,
        text: &SmartString,
        formatting: Option<Formatting>,
        multiple: bool,
        delimiter: &str,
    ) -> O::Build {
        let fmt = runner.fmt;
        let el = &self.names_inheritance.name;
        let (mut single, mut many) = (" ", delimiter);
        match el.delimiter_precedes_et_al {
            Some(DelimiterPrecedes::Always) => single = delimiter,
            Some(DelimiterPrecedes::Never) => many = " ",
            Some(DelimiterPrecedes::AfterInvertedName) => {
                single = delimiter;
                many = " ";
            }
            Some(DelimiterPrecedes::Contextual) | None => {}
        }
        if !starts_with_romanesque(text) {
            if single == " " {
                single = "";
            }
            if many == " " {
                many = "";
            }
        }
        let formatting = crate::renderer::strip_non_romanesque_font_style(text, formatting);
        let leaf = fmt.text_node(appended(text.clone()), formatting);
        let affixes = Affixes {
            prefix: if multiple { many } else { single }.into(),
            suffix: SmartString::new(),
        };
        fmt.affixed(leaf, Some(&affixes))
    }
}

impl<O: OutputFormat<Output = SmartString>> NameIR<O> {
    /// What `IR::Name` flattens to: the tree of [`NameIR::build_tree`], unless something replaced
    /// the nodes that [`NameIR::rendered_ntbs_to_node`] made (author-only, `complete-all`
    /// substitution): then the children are all there is.
    pub(crate) fn flatten_names(&self, tree: IrTreeRef<'_, O>, fmt: &O) -> Option<O::Build> {
        let rendered_by_nir = tree
            .children()
            .next()
            .and_then(|child| child.get_node())
            .map_or(false, |node| matches!(node.get().0, IR::Seq(_)));
        match &self.tree {
            Some(built) if rendered_by_nir => Some(built.clone()),
            _ => tree.flatten_children(fmt, None),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;
    use crate::test::MockProcessor;
    use citeproc_db::{ClusterId, ClusterNumber};
    use citeproc_io::{Cite, Name, PersonName, Reference};
    use csl::{CslType, NameVariable};
    use std::sync::Arc;

    fn literal_name(lit: &str) -> Name {
        Name::Person(PersonName {
            family: Some(lit.into()),
            is_latin_cyrillic: true,
            is_literal: true,
            ..Default::default()
        })
    }

    fn person(family: &str, given: &str) -> Name {
        Name::Person(PersonName {
            family: Some(family.into()),
            given: Some(given.into()),
            is_latin_cyrillic: true,
            ..Default::default()
        })
    }

    fn render_names(dpl: &str, and_mode: &str, authors: Vec<Name>) -> String {
        let mut db = MockProcessor::new();
        let mut r = Reference::empty("r1".into(), CslType::Report);
        r.name.insert(NameVariable::Author, authors);
        db.insert_references(vec![r]);
        db.set_style_text(&format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout>
                  <names variable="author">
                    <name name-as-sort-order="all" and="{and_mode}" sort-separator=", "
                          initialize-with=". " delimiter=", " delimiter-precedes-last="{dpl}"/>
                  </names>
                </layout>
              </citation>
            </style>"#
        ));
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("r1")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        db.built_cluster(ClusterId::new(1)).as_str().to_owned()
    }

    #[test]
    fn institution_and_respects_delimiter_precedes_last() {
        let two_insts = || vec![literal_name("Humboldt"), literal_name("ECDC")];
        let three_insts = || {
            vec![
                literal_name("Humboldt"),
                literal_name("WHO"),
                literal_name("ECDC"),
            ]
        };

        assert_eq!(render_names("always", "symbol", two_insts()), "Humboldt, &#38; ECDC");
        assert_eq!(render_names("always", "text", two_insts()), "Humboldt, and ECDC");
        assert_eq!(
            render_names("always", "symbol", three_insts()),
            "Humboldt, WHO, &#38; ECDC"
        );

        assert_eq!(render_names("never", "symbol", two_insts()), "Humboldt &#38; ECDC");
        assert_eq!(
            render_names("never", "symbol", three_insts()),
            "Humboldt, WHO &#38; ECDC"
        );

        assert_eq!(render_names("contextual", "symbol", two_insts()), "Humboldt &#38; ECDC");
        assert_eq!(
            render_names("contextual", "symbol", three_insts()),
            "Humboldt, WHO, &#38; ECDC"
        );

        assert_eq!(
            render_names("after-inverted-name", "symbol", two_insts()),
            "Humboldt &#38; ECDC"
        );
        assert_eq!(
            render_names("after-inverted-name", "symbol", three_insts()),
            "Humboldt, WHO, &#38; ECDC"
        );
        assert_eq!(
            render_names(
                "after-inverted-name",
                "symbol",
                vec![person("Doe", "Jane"), literal_name("ECDC")]
            ),
            "Doe, J., &#38; ECDC"
        );
    }
}

