use crate::db::{with_bib_context, with_cite_context};
use crate::prelude::*;
use citeproc_db::{ClusterData, ClusterId, ClusterNumber};
use citeproc_io::{ClusterMode, DateOrRange};
use csl::{style::*, terms::*, variables::*, Atom};
use csl::FnvHashMap;
use std::sync::Arc;

use citeproc_unicode::{CollationOptions, CollationSortKey, LocaleCollator};
use std::cell::RefCell;

/// `CSL.getSortCompare` (JS:2721-2762): `localeCompare` with `sensitivity: "base"`,
/// `ignorePunctuation: true` and `numeric: true`, so `Sorensen` and `Sørensen` are equal.
fn make_collator(lang: &str) -> LocaleCollator {
    LocaleCollator::with_options(lang, CollationOptions::citeproc_js())
}

thread_local! {
    static COLLATOR_CACHE: RefCell<Vec<(String, LocaleCollator)>> = const { RefCell::new(Vec::new()) };
}

fn with_collator<R>(lang: &str, f: impl FnOnce(&LocaleCollator) -> R) -> R {
    COLLATOR_CACHE.with(|cache| {
        {
            let entries = cache.borrow();
            if let Some((_, collator)) = entries.iter().find(|(l, _)| l == lang) {
                return f(collator);
            }
        }
        let collator = make_collator(lang);
        let result = f(&collator);
        let mut entries = cache.borrow_mut();
        if entries.len() >= 8 {
            entries.clear();
        }
        if !entries.iter().any(|(l, _)| l == lang) {
            entries.push((lang.to_owned(), collator));
        }
        result
    })
}

/// Match `citeproc-js` (`node_key.js:197` + `sort.js:9-42`): replace ASCII spaces with the
/// non-punctuation separator `|` and append a trailing `|` on text segments so word boundaries
/// sort before letters even under UCA `ignore_punctuation: true` (e.g. `"A Hansen"` < `"Ab Delrahman"`),
/// while leading/embedded punctuation such as `[s.n.]` or `*Data Protection Act 2018*` is ignored.
/// Leaves `natural_sort` private-use sentinel segments (`\u{E000}..\u{E005}`) intact.
fn encode_sort_spaces(s: SmartString) -> SmartString {
    if s.is_empty() {
        return s;
    }
    let mut out = SmartString::new();
    let mut in_sentinel = false;
    let mut has_plain_text = false;
    let mut prev_char: Option<char> = None;
    let mut iter = s.chars().peekable();
    while let Some(ch) = iter.next() {
        match ch {
            natural_sort::DATE_START
            | natural_sort::NUM_START
            | natural_sort::CITATION_NUM_START => {
                in_sentinel = true;
                out.push(ch);
            }
            natural_sort::DATE_END
            | natural_sort::NUM_END
            | natural_sort::CITATION_NUM_END => {
                in_sentinel = false;
                out.push(ch);
            }
            ' ' if !in_sentinel => {
                has_plain_text = true;
                out.push('|');
            }
            '\'' | '\u{2019}'
                if !in_sentinel
                    && prev_char.map_or(false, char::is_lowercase)
                    && iter.peek().copied().map_or(false, char::is_uppercase) =>
            {
                // Match `citeproc-js` (`d'Wander` -> `d|Wander|`, `d'Alembert` -> `d|Alembert|`)
                // while leaving uppercase surnames like `O'Brien` unsplit (`OBrien`).
                has_plain_text = true;
                out.push('|');
            }
            _ => {
                if !in_sentinel {
                    has_plain_text = true;
                }
                out.push(ch);
            }
        }
        prev_char = Some(ch);
    }
    if has_plain_text && !in_sentinel {
        out.push('|');
    }
    out
}

/// `CSL.Util.padding` (`citeproc_commonjs.js:19937-19950`): finds the first (optionally negative)
/// integer anywhere in the string and zero-pads it to 20 digits; strings without digits are
/// returned unchanged and are then sorted as text.
fn js_number_sort_key(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let neg = i > 0 && bytes[i - 1] == b'-';
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let digits = &raw[start..i];
            let key = if neg {
                // JS: `99999999999999999999 + num` in f64 arithmetic.
                let n: f64 = digits.parse().unwrap_or(0.0);
                format!("{}", 99999999999999999999f64 - n)
            } else {
                digits.trim_start_matches('0').to_string()
            };
            return format!("{:0>20}", key);
        }
        i += 1;
    }
    raw.to_string()
}

fn sort_lang(db: &dyn IrDatabase) -> String {
    db.default_lang().to_string()
}

mod lexical;
pub mod natural_sort;
mod output_format;
pub(crate) use output_format::SortStringFormat;

fn plain_macro_element(macro_name: SmartString) -> TextElement {
    TextElement {
        source: TextSource::Macro(macro_name),
        formatting: None,
        affixes: Default::default(),
        quotes: false,
        strip_periods: false,
        text_case: TextCase::None,
        display: None,
    }
}

fn ctx_sort_string(
    db: &dyn IrDatabase,
    ctx: &CiteContext<Markup, Markup>,
    macro_name: SmartString,
) -> SmartString {
    let mut walker = SortingWalker::new(db, &ctx);
    let text = plain_macro_element(macro_name.clone());
    let (string, _gv) = walker.text_macro(&text, &macro_name);
    string
}

/// Distinguish between uncited and cited items for sorting the `citation-number` variable or
/// macro.
///
/// In sorting routines, we use BibNumber::cited_only() because we want (a) uncited items to be
/// mixed into a bibliography only if people literally specify a sort key that would do that, but
/// we also (b) want the 'demoting none' behaviour to apply to citation-number when it is used, and
/// for those uncited items to be very much last; finally (c) any time we actually *render* a
/// citation-number, it is still the position in the bibliography.
///
/// No sort keys at all                 =>  uncited items go last
/// key variable="title"                =>  uncited items mixed into bibliography
/// key variable="citation-number"      =>  uncited items go last
/// key variable="citation-number" desc =>  uncited items STILL go last
/// citation-number, title              =>  uncited items AT END are sorted by title among themselves
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BibNumber {
    Cited(u32),
    Uncited(u32),
}

impl BibNumber {
    pub fn get(&self) -> u32 {
        match *self {
            BibNumber::Cited(b) | BibNumber::Uncited(b) => b,
        }
    }
    pub fn cited_only(&self) -> Option<u32> {
        match *self {
            BibNumber::Cited(b) => Some(b),
            _ => None,
        }
    }
}

/// Per-reference bibliography sort key for styles whose `<bibliography><sort>` does not read
/// `citation-number`. Memoizing per reference lets warm single-item title/author edits reuse
/// N-1 cached keys in O(1) and lets cold builds compute all N keys in parallel via Rayon.
pub fn bib_sort_key(db: &dyn IrDatabase, ref_id: Atom) -> Option<Arc<Demoting>> {
    let style = db.style();
    let sort = style.bibliography.as_ref()?.sort.as_ref()?;
    if sort.keys.is_empty() || db.style_bib_sort_uses_citation_number() {
        return None;
    }
    let refr_arc = db.reference(ref_id.clone());
    let dummy_cnum = BibNumber::Cited(0);
    let lang = sort_lang(db);
    with_collator(&lang, |collator| {
        with_bib_context(
            db,
            ref_id,
            refr_arc.as_deref(),
            None,
            None,
            None,
            |_, mut a_ctx| {
                Some(Arc::new(ctx_sort_items(
                    db,
                    CiteOrBib::Bibliography,
                    &mut a_ctx,
                    dummy_cnum,
                    sort,
                    0,
                    collator,
                )))
            },
            |_, _, _| None,
        )
    })
}

pub fn style_bib_sort_uses_citation_number(db: &dyn IrDatabase) -> bool {
    let style = db.style();
    match style
        .bibliography
        .as_ref()
        .and_then(|b| b.sort.as_ref())
    {
        Some(sort) if !sort.keys.is_empty() => sort_uses_citation_number(&style, sort),
        _ => true,
    }
}

pub fn style_cite_sort_uses_citation_number(db: &dyn IrDatabase) -> bool {
    let style = db.style();
    style
        .citation
        .sort
        .as_ref()
        .filter(|s| !s.keys.is_empty())
        .map_or(false, |s| sort_uses_citation_number(&style, s))
}

pub fn sorted_refs(db: &dyn IrDatabase) -> Arc<(Vec<Atom>, FnvHashMap<Atom, BibNumber>)> {
    let style = db.style();
    let bib = match style.bibliography {
        None => None,
        Some(ref b) => b.sort.as_ref(),
    };

    let mut citation_numbers = FnvHashMap::default();

    // Construct preordered, which will then be stably sorted. It contains:
    // - All refs from all cites, in the order they appear (excluding non-existent)
    // - Then, all of the uncited reference ids.
    //
    // first, compute refs in the order that they are cited.
    // stable sorting will cause this to be the final tiebreaker.
    let all = db.all_keys();
    let cited_keys_ordered = db.cited_keys_ordered();
    let cited_keys = db.cited_keys();
    let disamb_participants = db.disamb_participants();
    let mut preordered = Vec::with_capacity(all.len());

    // Put all the cited refs in.
    // Match `citeproc-js` (`api_cite.js:258-347`, `registry.js:450-478`):
    // - When `<bibliography>` has no `<sort>` (`nosort`), `registry.reflist` is rebuilt from
    //   `mylist` after `<citation><sort>` mutates each cluster's `sortedItems`, so first-appearance
    //   order (and `citation-number` / unsorted bibliography order) follows `<citation><sort>`.
    // - When `<bibliography>` has `<sort>` (`!nosort`), each newly-cited item is inserted into
    //   `registry.reflist` at `api_cite.js:289` *before* `<citation><sort>` runs at `api_cite.js:297`,
    //   so ties in `<bibliography><sort>` preserve original document input order.
    let has_bib_sort = style
        .bibliography
        .as_ref()
        .and_then(|b| b.sort.as_ref())
        .is_some_and(|s| !s.keys.is_empty());
    let mut i = 1;
    if !has_bib_sort {
        if let Some(cite_sort) = style
            .citation
            .sort
            .as_ref()
            .filter(|s| !s.keys.is_empty() && !db.style_cite_sort_uses_citation_number())
        {
            let dummy_cnum = BibNumber::Cited(0);
            for &cid in db.clusters_ordered().iter() {
                if db.cluster_note_number(cid).is_none() {
                    continue;
                }
                let cites = db.cluster_cites(cid);
                let mut ordered_cites: Vec<CiteId> = (*cites).clone();
                if ordered_cites.len() > 1 {
                    let lang = sort_lang(db);
                    let mut keyed: Vec<(CiteId, Option<Demoting>)> =
                        with_collator(&lang, |collator| {
                            ordered_cites
                                .into_iter()
                                .map(|a| {
                                    let key = with_cite_context(
                                        db,
                                        a,
                                        None,
                                        None,
                                        true,
                                        None,
                                        |mut a_ctx| {
                                            ctx_sort_items(
                                                db,
                                                CiteOrBib::Citation,
                                                &mut a_ctx,
                                                dummy_cnum,
                                                cite_sort,
                                                0,
                                                collator,
                                            )
                                        },
                                    );
                                    (a, key)
                                })
                                .collect()
                        });
                    keyed.sort_by(|(_, ka), (_, kb)| {
                        compare_opt_demoting(ka.as_ref(), kb.as_ref())
                    });
                    ordered_cites = keyed.into_iter().map(|(id, _)| id).collect();
                }
                for cite_id in ordered_cites {
                    let ref_id = &cite_id.lookup(db).ref_id;
                    if all.contains(ref_id) && !citation_numbers.contains_key(ref_id) {
                        preordered.push(ref_id.clone());
                        citation_numbers.insert(ref_id.clone(), BibNumber::Cited(i as u32));
                        i += 1;
                    }
                }
            }
        }
    }
    for id in cited_keys_ordered.iter() {
        if !citation_numbers.contains_key(id) {
            preordered.push(id.clone());
            citation_numbers.insert(id.clone(), BibNumber::Cited(i as u32));
            i += 1;
        }
    }
    // "The rest" ie the uncited items
    for id in disamb_participants.iter() {
        if !cited_keys.contains(id) && !citation_numbers.contains_key(id) {
            preordered.push(id.clone());
            citation_numbers.insert(id.clone(), BibNumber::Uncited(i as u32));
            i += 1;
        }
    }

    let max_cnum = preordered.len() as u32;
    let mut reverse = false;
    let now_sorted = if db.bibliography_no_sort() {
        preordered
    } else if let Some(ref sort) = bib {
        if sort.keys.is_empty() {
            let mut present = Vec::with_capacity(preordered.len());
            let mut missing = Vec::new();
            for id in preordered {
                if db.reference(id.clone()).is_none() {
                    missing.push(id);
                } else {
                    present.push(id);
                }
            }
            present.extend(missing);
            present
        } else if sort.keys.len() == 1
            && sort.keys[0].sort_source
                == SortSource::Variable(AnyVariable::Number(NumberVariable::CitationNumber))
        {
            let is_desc = matches!(sort.keys[0].direction, Some(SortDirection::Descending));
            let mut present_cited = Vec::with_capacity(preordered.len());
            let mut present_uncited = Vec::new();
            let mut missing = Vec::new();
            for id in preordered {
                if db.reference(id.clone()).is_none() {
                    missing.push(id);
                } else if is_desc
                    && matches!(citation_numbers.get(&id), Some(BibNumber::Uncited(_)))
                {
                    present_uncited.push(id);
                } else {
                    present_cited.push(id);
                }
            }
            if is_desc && !present_cited.is_empty() {
                reverse = true;
                present_cited.reverse();
            }
            present_cited.extend(present_uncited);
            present_cited.extend(missing);
            present_cited
        } else {
            let uses_cnum = db.style_bib_sort_uses_citation_number();
            let mut keyed: Vec<(Atom, Option<Arc<Demoting>>)> = if !uses_cnum {
                preordered
                    .into_iter()
                    .map(|a| {
                        let demoting = db.bib_sort_key(a.clone());
                        (a, demoting)
                    })
                    .collect()
            } else {
                let lang = sort_lang(db);
                with_collator(&lang, |collator| {
                    preordered
                        .into_iter()
                        .map(|a| {
                            let a_cnum = citation_numbers
                                .get(&a)
                                .expect(
                                    "must have an citation_number entry for every bibliography item",
                                )
                                .clone();
                            let refr_arc = db.reference(a.clone());
                            let demoting = with_bib_context(
                                db,
                                a.clone(),
                                refr_arc.as_deref(),
                                a_cnum.cited_only(),
                                None,
                                None,
                                |_, mut a_ctx| {
                                    Some(Arc::new(ctx_sort_items(
                                        db,
                                        CiteOrBib::Bibliography,
                                        &mut a_ctx,
                                        a_cnum,
                                        sort,
                                        max_cnum,
                                        collator,
                                    )))
                                },
                                |_, _, _| None,
                            );
                            log::debug!("(Bibliography) sort items for {:?}: {:?}", a_cnum, demoting);
                            if let Some(d) = &demoting {
                                if d.fake_cnum.is_some() {
                                    reverse = true;
                                }
                            }
                            (a, demoting)
                        })
                        .collect()
                })
            };
            #[cfg(all(feature = "rayon", not(target_arch = "wasm32")))]
            if keyed.len() >= 128 {
                use rayon::prelude::*;
                keyed.par_sort_by(|(_, ka), (_, kb)| {
                    compare_opt_demoting(ka.as_deref(), kb.as_deref())
                });
            } else {
                keyed.sort_by(|(_, ka), (_, kb)| {
                    compare_opt_demoting(ka.as_deref(), kb.as_deref())
                });
            }
            #[cfg(not(all(feature = "rayon", not(target_arch = "wasm32"))))]
            keyed.sort_by(|(_, ka), (_, kb)| compare_opt_demoting(ka.as_deref(), kb.as_deref()));
            keyed.into_iter().map(|(a, _)| a).collect()
        }
    } else {
        // In the absence of cs:sort, cites and bibliographic entries appear in the order in which
        // they are cited. The uncited ones come last.
        preordered
    };
    for (i, ref_id) in now_sorted.iter().enumerate() {
        let mut i = i as u32 + 1u32;
        if reverse {
            i = max_cnum + 1 - i;
        }
        if let Some(bn) = citation_numbers.get_mut(&ref_id) {
            match bn {
                BibNumber::Cited(x) => *x = i,
                BibNumber::Uncited(x) => *x = i,
            }
        }
    }
    Arc::new((now_sorted, citation_numbers))
}

fn sort_uses_citation_number(style: &Style, sort: &Sort) -> bool {
    fn elements_use_citation_number<'a>(
        style: &'a Style,
        els: &'a [Element],
        visited: &mut csl::FnvHashSet<&'a str>,
    ) -> bool {
        for el in els {
            match el {
                Element::Text(TextElement {
                    source: TextSource::Variable(StandardVariable::Number(NumberVariable::CitationNumber), _),
                    ..
                }) => return true,
                Element::Text(TextElement {
                    source: TextSource::Macro(name),
                    ..
                }) => {
                    if visited.insert(name.as_str()) {
                        if let Some(mac) = style.macros.get(name) {
                            if elements_use_citation_number(style, mac, visited) {
                                return true;
                            }
                        }
                    }
                }
                Element::Number(num) if num.variable == NumberVariable::CitationNumber => {
                    return true;
                }
                Element::Label(lab) if lab.variable == NumberVariable::CitationNumber => {
                    return true;
                }
                Element::Group(g) => {
                    if elements_use_citation_number(style, &g.elements, visited) {
                        return true;
                    }
                }
                Element::Choose(c) => {
                    let Choose(ref head, ref rest, ref last) = **c;
                    let conds_use_cnum = |conds: &Conditions| {
                        conds.1.iter().any(|cs| {
                            cs.conds.iter().any(|cond| {
                                matches!(
                                    cond,
                                    Cond::Variable(AnyVariable::Number(
                                        NumberVariable::CitationNumber
                                    )) | Cond::IsNumeric(AnyVariable::Number(
                                        NumberVariable::CitationNumber
                                    )) | Cond::IsMultiple(AnyVariable::Number(
                                        NumberVariable::CitationNumber
                                    ))
                                )
                            })
                        })
                    };
                    if conds_use_cnum(&head.0)
                        || elements_use_citation_number(style, &head.1, visited)
                    {
                        return true;
                    }
                    for branch in rest {
                        if conds_use_cnum(&branch.0)
                            || elements_use_citation_number(style, &branch.1, visited)
                        {
                            return true;
                        }
                    }
                    if elements_use_citation_number(style, &last.0, visited) {
                        return true;
                    }
                }
                Element::Names(n) => {
                    if let Some(subs) = &n.substitute {
                        if elements_use_citation_number(style, &subs.0, visited) {
                            return true;
                        }
                    }
                }
                _ => {}
            }
        }
        false
    }

    let mut visited = csl::FnvHashSet::default();
    sort.keys.iter().any(|k| match &k.sort_source {
        SortSource::Variable(AnyVariable::Number(NumberVariable::CitationNumber)) => true,
        SortSource::Macro(name) => {
            if visited.insert(name.as_str()) {
                style
                    .macros
                    .get(name)
                    .map_or(false, |mac| elements_use_citation_number(style, mac, &mut visited))
            } else {
                false
            }
        }
        _ => false,
    })
}

pub fn clusters_cites_sorted(db: &dyn IrDatabase) -> Arc<Vec<ClusterData>> {
    let cluster_ids = db.clusters_ordered();
    let clusters: Vec<_> = cluster_ids
        .iter()
        // No number? Not considered to be in document, position participant.
        // Although may be disamb participant.
        .filter_map(|&id| db.cluster_data_sorted(id))
        .collect();
    Arc::new(clusters)
}

pub fn cluster_data_sorted(db: &dyn IrDatabase, id: ClusterId) -> Option<ClusterData> {
    db.cluster_note_number(id).map(|mut number| {
        // mode = AuthorOnly means number should be ignored, cluster placed outside flow of
        // document.
        if let Some(ClusterMode::AuthorOnly) = db.cluster_mode(id) {
            number = ClusterNumber::OutsideFlow;
        }
        let mut cites = db.cluster_cites(id);
        let style = db.style();
        if cites.len() > 1 {
            if let Some(sort) = style.citation.sort.as_ref() {
                // Order of operations: bib gets sorted first, so cites can be sorted by
                // citation-number.
                let sorted_refs_arc = db.sorted_refs();
                let (_keys, citation_numbers_by_id) = &*sorted_refs_arc;
                let max_cnum = citation_numbers_by_id.len() as u32;
                let getter = |cite_id: &CiteId| -> Option<BibNumber> {
                    let cite = cite_id.lookup(db);
                    let cnum = db.reference(cite.ref_id.clone()).map(|refr| {
                        citation_numbers_by_id
                            .get(&refr.id)
                            .expect("every cited reference should appear in sorted_refs")
                            .clone()
                    });
                    cnum
                };
                if sort.keys.len() == 1
                    && sort.keys[0].sort_source
                        == SortSource::Variable(AnyVariable::Number(
                            NumberVariable::CitationNumber,
                        ))
                {
                    let is_desc =
                        matches!(sort.keys[0].direction, Some(SortDirection::Descending));
                    let mut keyed: Vec<(CiteId, Option<Option<u32>>)> = (*cites)
                        .iter()
                        .copied()
                        .map(|a| {
                            let val = getter(&a).map(|a_cnum| {
                                if is_desc {
                                    a_cnum.cited_only()
                                } else {
                                    Some(a_cnum.get())
                                }
                            });
                            (a, val)
                        })
                        .collect();
                    keyed.sort_by(|(_, ka), (_, kb)| match (ka, kb) {
                        (None, None) => Ordering::Equal,
                        (None, Some(_)) => Ordering::Greater,
                        (Some(_), None) => Ordering::Less,
                        (Some(ia), Some(ib)) => match (ia, ib) {
                            (None, None) => Ordering::Equal,
                            (None, Some(_)) => Ordering::Greater,
                            (Some(_), None) => Ordering::Less,
                            (Some(x), Some(y)) => {
                                let ord = x.cmp(y);
                                if is_desc {
                                    ord.reverse()
                                } else {
                                    ord
                                }
                            }
                        },
                    });
                    let neu: Vec<CiteId> = keyed.into_iter().map(|(id, _)| id).collect();
                    cites = Arc::new(neu);
                } else {
                    let lang = sort_lang(db);
                    let mut keyed: Vec<(CiteId, Option<Demoting>)> =
                        with_collator(&lang, |collator| {
                            (*cites)
                                .iter()
                                .copied()
                                .map(|a| {
                                    let key = getter(&a).and_then(|a_cnum| {
                                        let demoting = with_cite_context(
                                            db,
                                            a,
                                            a_cnum.cited_only(),
                                            // not set because this is per-sort-key, which we will set in
                                            // ctx_sort_items
                                            None,
                                            true,
                                            // Year suffix not available in sorting routines. Is that right?
                                            None,
                                            |mut a_ctx| {
                                                ctx_sort_items(
                                                    db,
                                                    CiteOrBib::Citation,
                                                    &mut a_ctx,
                                                    a_cnum,
                                                    sort,
                                                    max_cnum,
                                                    collator,
                                                )
                                            },
                                        );
                                        log::debug!("sort items for {:?}: {:?}", a_cnum, demoting);
                                        demoting
                                    });
                                    (a, key)
                                })
                                .collect()
                        });
                    // Match citeproc-js `Comparifier.compareCompositeKeys` (registry.js:708-718):
                    // `compareCompositeKeys(a, b)` invokes `compareKeys(a[1], b[1])` where `a[1]` is the
                    // cite item object whose `.seq` is `undefined`. Equal citation sort keys therefore
                    // compare Equal, and stable sorting preserves citation input order.
                    keyed.sort_by(|(_, ka), (_, kb)| {
                        compare_opt_demoting(ka.as_ref(), kb.as_ref())
                    });
                    let neu: Vec<CiteId> = keyed.into_iter().map(|(id, _)| id).collect();
                    cites = Arc::new(neu);
                }
            }
        }
        ClusterData { id, number, cites }
    })
}

/// Whether citeproc-js sorts the cites of a cluster grouped by author (`opt.grouped_sort`,
/// citeproc_commonjs.js:9901-9907): an in-text style with `collapse`, or a style with a
/// `cite-group-delimiter` that renders neither by position nor by citation number (note styles
/// with a `cite-group-delimiter` are not grouped). Numeric collapsing sorts by number instead,
/// and there is nothing to group without a `<sort>`.
pub(crate) fn uses_grouped_sort(style: &csl::Style, cites_use_citation_number: bool) -> bool {
    let citation = &style.citation;
    let has_citation_sort = citation.sort.as_ref().map_or(false, |s| !s.keys.is_empty());
    let has_cite_group = citation
        .cite_group_delimiter
        .as_opt_str()
        .map_or(false, |s| !s.is_empty());
    has_citation_sort
        && citation.collapse != Some(Collapse::CitationNumber)
        && ((style.class == csl::StyleClass::InText && citation.collapse.is_some())
            || (has_cite_group
                && style.class != csl::StyleClass::Note
                && !style.tracks_position
                && !cites_use_citation_number))
}

/// Performs citeproc-js grouped citation sorting (`node_citation.js:45-62`, `api_cite.js:306-346`)
/// using the disambiguated rendered first-names `authorstring` of each cite.
///
/// In `citeproc-js`, when `grouped_sort` is active (in-text style with `collapse` or non-note
/// non-numeric style with `cite-group-delimiter`, plus non-empty `<citation><sort>`):
/// 1. Compute normal `<citation><sort>` keys `[k1, k2, ...]` for each cite.
/// 2. Prepend the disambiguated `authorstring` (plain text of the first `<names>` block) as key 0
///    with direction copied from `k1`, and stably sort by `[authorstring, k1, k2, ...]`.
/// 3. Walk the sorted cites `i = 0..len`; for each contiguous run of equal `authorstring`, record
///    `anchor_idx` = index of the first cite in that run, and replace key 0 with `(k1[anchor_idx], i)`.
/// 4. Stably sort by `[(k1[anchor_idx], i), k1, k2, ...]` with key 0's direction copied from `k1`.
pub(crate) fn grouped_sort_cluster(
    db: &dyn IrDatabase,
    irs: &mut Vec<crate::cluster::CiteInCluster<Markup>>,
) {
    let style = db.style();
    let sort = match style.citation.sort.as_ref() {
        Some(s) if !s.keys.is_empty() && irs.len() > 1 => s,
        _ => return,
    };
    let sorted_refs_arc = db.sorted_refs();
    let (_keys, citation_numbers_by_id) = &*sorted_refs_arc;
    let max_cnum = citation_numbers_by_id.len() as u32;
    let lang = sort_lang(db);
    let plain_fmt = Markup::plain();

    let dir0 = sort.keys[0].direction;
    let is_desc0 = dir0 == Some(SortDirection::Descending);

    struct Entry {
        orig_idx: usize,
        /// `None` if the cite renders no names.
        authorstring: Option<SmartString>,
        author_key: CollationSortKey,
        demoting: Option<Demoting>,
        anchor_step1_idx: usize,
        step1_pos: usize,
    }

    // citeproc-js groups by the author string of the ambiguity form, not by the names each cite
    // shows. That form is a subsequent cite with no locator, so the two can only differ if the style
    // renders by position, or by the locator that this cite has.
    let deps = db.style_direct_deps().0;
    let renders_by_position = deps.pos_first_or_subsequent || deps.pos_any_fine;

    let order: Vec<usize> = with_collator(&lang, |key_collator| {
        let mut entries: Vec<Entry> = irs
            .iter()
            .enumerate()
            .map(|(orig_idx, cite_in_cluster)| {
                let differs = renders_by_position
                    || (deps.uses_locator && cite_in_cluster.has_input_locator);
                let ambiguity_form = if differs {
                    crate::db::ir_ambiguity_form(db, cite_in_cluster.cite_id)
                } else {
                    None
                };
                let tree = ambiguity_form
                    .as_ref()
                    .map_or_else(|| cite_in_cluster.gen4.tree_ref(), |gen| gen.tree_ref());
                let authorstring = tree
                    .first_names_block()
                    .and_then(|node| tree.with_node(node).flatten(&plain_fmt, None))
                    .map(|flat| plain_fmt.output(flat, false))
                    .filter(|s| !s.is_empty());
                let author_key = key_collator.sort_key(authorstring.as_deref().unwrap_or(""));
                let cite_id = cite_in_cluster.cite_id;
                let demoting = db
                    .reference(cite_in_cluster.cite.ref_id.clone())
                    .and_then(|refr| citation_numbers_by_id.get(&refr.id).cloned())
                    .and_then(|a_cnum| {
                        with_cite_context(
                            db,
                            cite_id,
                            a_cnum.cited_only(),
                            None,
                            true,
                            None,
                            |mut a_ctx| {
                                ctx_sort_items(
                                    db,
                                    CiteOrBib::Citation,
                                    &mut a_ctx,
                                    a_cnum,
                                    sort,
                                    max_cnum,
                                    key_collator,
                                )
                            },
                        )
                    });
                Entry {
                    orig_idx,
                    authorstring,
                    author_key,
                    demoting,
                    anchor_step1_idx: 0,
                    step1_pos: 0,
                }
            })
            .collect();

        // Pass 1: stably sort by [authorstring (dir0), ...citation sort keys]
        entries.sort_by(|a, b| {
            // A cite without names has no author string: it goes last in either direction.
            let auth_ord = match (&a.authorstring, &b.authorstring) {
                (Some(_), Some(_)) if is_desc0 => b.author_key.cmp(&a.author_key),
                (Some(_), Some(_)) => a.author_key.cmp(&b.author_key),
                (a, b) => b.is_some().cmp(&a.is_some()),
            };
            auth_ord.then_with(|| compare_opt_demoting(a.demoting.as_ref(), b.demoting.as_ref()))
        });

        // Rewrite key 0 for each contiguous authorstring group to (first_key_of_group_head, i)
        let mut group_head = 0usize;
        for i in 0..entries.len() {
            if i == 0 || entries[i].authorstring != entries[group_head].authorstring {
                group_head = i;
            }
            entries[i].anchor_step1_idx = group_head;
            entries[i].step1_pos = i;
        }

        // Pass 2: stably sort indices by [(first_key[anchor], step1_pos) (dir0), ...citation sort keys]
        let mut order: Vec<usize> = (0..entries.len()).collect();
        order.sort_by(|&ia, &ib| {
            let ea = &entries[ia];
            let eb = &entries[ib];
            let anchor_a = entries[ea.anchor_step1_idx]
                .demoting
                .as_ref()
                .and_then(|d| d.items.first());
            let anchor_b = entries[eb.anchor_step1_idx]
                .demoting
                .as_ref()
                .and_then(|d| d.items.first());
            let key0_ord = match (anchor_a, anchor_b) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(ka), Some(kb)) => Demoting::cmp_key0(ka, kb, key_collator),
            };
            key0_ord
                .then_with(|| {
                    let pos_ord = ea.step1_pos.cmp(&eb.step1_pos);
                    if is_desc0 {
                        pos_ord.reverse()
                    } else {
                        pos_ord
                    }
                })
                .then_with(|| compare_opt_demoting(ea.demoting.as_ref(), eb.demoting.as_ref()))
        });

        order
            .into_iter()
            .map(|idx| entries[idx].orig_idx)
            .collect()
    });

    // Reorder `irs` in-place via indexed extraction
    let mut slots: Vec<Option<crate::cluster::CiteInCluster<Markup>>> =
        irs.drain(..).map(Some).collect();
    for orig in order {
        if let Some(cite) = slots[orig].take() {
            irs.push(cite);
        }
    }
}

/// May be None if the cite's reference does not exist.
pub fn bib_number(db: &dyn IrDatabase, id: CiteId) -> Option<BibNumber> {
    let cite = id.lookup(db);
    let arc = db.sorted_refs();
    let (_, ref lookup_ref_ids) = &*arc;
    lookup_ref_ids.get(&cite.ref_id).cloned()
}

#[derive(Debug, PartialEq, Eq)]
struct SortItem {
    direction: Option<SortDirection>,
    value: SortValue,
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct CollatedStr(CollationSortKey);

#[derive(Debug, Clone, PartialEq, Eq)]
enum SortDate {
    Single(citeproc_io::Date),
    Range(citeproc_io::Date, citeproc_io::Date),
    Literal(CollatedStr),
}

#[derive(Debug, PartialEq, Eq)]
enum SortValue {
    Macro(Option<u32>, Option<NaturalCmp>),
    Cnum(Option<u32>),
    OrdinaryVariable(Option<CollatedStr>),
    Number(Option<citeproc_io::NumericValueOwned>),
    Names(Option<Vec<CollatedStr>>),
    Date(Option<SortDate>),
}

use std::cmp::Ordering;
#[derive(Debug)]
enum Demoted {
    Left,
    Right,
}
use natural_sort::NaturalCmp;

/// This implements the part of the spec
#[derive(Debug, Eq, PartialEq)]
pub struct Demoting {
    fake_cnum: Option<u32>,
    items: Vec<SortItem>,
}

fn compare_opt_demoting(a: Option<&Demoting>, b: Option<&Demoting>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(da), Some(db)) => da.cmp_keys(db),
    }
}

/// citeproc-js `CSL.dateAsSortKey` (citeproc_commonjs.js:18948-18973) builds the key from
/// year/month/day only; a season is not a month, so a date with a season sorts as year-only.
fn compare_sort_date(a: &citeproc_io::Date, b: &citeproc_io::Date) -> Ordering {
    let key = |d: &citeproc_io::Date| (d.year, if d.month <= 12 { d.month } else { 0 }, d.day);
    key(a).cmp(&key(b))
}

fn compare_date_or_range(a: &SortDate, b: &SortDate) -> Ordering {
    match (a, b) {
        (SortDate::Single(a), SortDate::Single(b)) => compare_sort_date(a, b),
        (SortDate::Single(a), SortDate::Range(b1, _b2)) => {
            compare_sort_date(a, b1).then(Ordering::Less)
        }
        (SortDate::Range(a1, _a2), SortDate::Single(b)) => {
            compare_sort_date(a1, b).then(Ordering::Greater)
        }
        (SortDate::Range(a1, a2), SortDate::Range(b1, b2)) => {
            compare_sort_date(a1, b1).then_with(|| compare_sort_date(a2, b2))
        }
        (SortDate::Literal(a), SortDate::Literal(b)) => a.cmp(b),
        // Structured dates sort before literal date strings.
        (SortDate::Literal(_), _) => Ordering::Greater,
        (_, SortDate::Literal(_)) => Ordering::Less,
    }
}

fn compare_name_keys(a: &[CollatedStr], b: &[CollatedStr]) -> Ordering {
    a.cmp(b)
}

impl SortItem {
    /// `citeproc-js` stores a key whose string is empty as `undefined`
    /// (`citeproc_commonjs.js:11253-11255`).
    fn is_undefined(&self) -> bool {
        match &self.value {
            SortValue::Macro(cnum, text) => cnum.is_none() && text.is_none(),
            SortValue::Cnum(n) => n.is_none(),
            SortValue::OrdinaryVariable(v) => v.is_none(),
            SortValue::Number(v) => v.is_none(),
            SortValue::Names(v) => v.is_none(),
            SortValue::Date(v) => v.is_none(),
        }
    }

    /// How the text `"undefined"` orders against the string of this defined key.
    fn undefined_text_cmp(&self, collator: &LocaleCollator) -> Ordering {
        const UNDEFINED: &str = "undefined";
        match &self.value {
            // Keys made of digits (dates, numbers, citation numbers) order before letters.
            SortValue::Cnum(_)
            | SortValue::Number(_)
            | SortValue::Date(_)
            | SortValue::Macro(Some(_), _) => Ordering::Greater,
            SortValue::Macro(None, Some(text)) => NaturalCmp::with_collator(UNDEFINED, collator)
                .map_or(Ordering::Greater, |undefined| undefined.cmp_keys(text)),
            SortValue::Macro(None, None) => Ordering::Equal,
            SortValue::OrdinaryVariable(Some(text)) => {
                CollatedStr(collator.sort_key(UNDEFINED)).cmp(text)
            }
            SortValue::OrdinaryVariable(None) => Ordering::Equal,
            SortValue::Names(Some(names)) => {
                compare_name_keys(&[CollatedStr(collator.sort_key(UNDEFINED))], names)
            }
            SortValue::Names(None) => Ordering::Equal,
        }
    }
}

impl Demoting {
    fn cmp_item(aa: &SortItem, bb: &SortItem) -> Ordering {
        let dir = aa.direction;
        debug_assert_eq!(dir, bb.direction);
        use SortValue::*;
        let (ordering, demoted) = match (&aa.value, &bb.value) {
            (Cnum(a), Cnum(b)) => compare_demoting_none_with(a.as_ref(), b.as_ref(), Ord::cmp),
            (Macro(cnum_a, a), Macro(cnum_b, b)) => {
                let (cnum_ord, cnum_dem) =
                    compare_demoting_none_with(cnum_a.as_ref(), cnum_b.as_ref(), Ord::cmp);
                if cnum_ord != Ordering::Equal || cnum_dem.is_some() {
                    (cnum_ord, cnum_dem)
                } else {
                    compare_demoting_none_with(a.as_ref(), b.as_ref(), |x, y| x.cmp_keys(y))
                }
            }
            (OrdinaryVariable(a), OrdinaryVariable(b)) => {
                compare_demoting_none_with(a.as_ref(), b.as_ref(), Ord::cmp)
            }
            (Number(a), Number(b)) => compare_demoting_none_with(a.as_ref(), b.as_ref(), |x, y| {
                x.partial_cmp(y).unwrap_or(Ordering::Equal)
            }),
            (Names(a), Names(b)) => compare_demoting_none_with(a.as_ref(), b.as_ref(), |x, y| {
                compare_name_keys(x, y)
            }),
            (Date(a), Date(b)) => {
                compare_demoting_none_with(a.as_ref(), b.as_ref(), compare_date_or_range)
            }
            _ => (Ordering::Equal, None),
        };
        match (dir, demoted) {
            // Wants to be reversed, but overridden by demotion
            (_, Some(Demoted::Left)) => Ordering::Greater,
            (_, Some(Demoted::Right)) => Ordering::Less,
            (Some(SortDirection::Descending), _) => ordering.reverse(),
            _ => ordering,
        }
    }

    /// Compares key 0 of two cites in the second pass of citeproc-js grouped sorting.
    ///
    /// citeproc-js (`citeproc_commonjs.js:7254-7264`) replaces key 0 by the string
    /// `"" + thiskey + i`, `thiskey` being the first sort key of the first cite of the author
    /// group. A key that rendered empty is `undefined` (`11253-11255`), so key 0 is the text
    /// `"undefined" + i`. `Comparifier.compareKeys` (`23478-23492`) only demotes an `undefined`
    /// key when the key itself is `undefined`, which key 0 never is: the text sorts like any
    /// other string (`getSortCompare`, `2754-2760`), after digit keys such as dates, and its
    /// direction (copied from the first key) applies. For `<key macro="issued"
    /// sort="descending"/>` an undated cite therefore comes first.
    fn cmp_key0(aa: &SortItem, bb: &SortItem, collator: &LocaleCollator) -> Ordering {
        let ordering = match (aa.is_undefined(), bb.is_undefined()) {
            (false, false) => return Self::cmp_item(aa, bb),
            // `"undefined" + i` against `"undefined" + j`: the cites' positions decide.
            (true, true) => Ordering::Equal,
            (true, false) => bb.undefined_text_cmp(collator),
            (false, true) => aa.undefined_text_cmp(collator).reverse(),
        };
        match aa.direction {
            Some(SortDirection::Descending) => ordering.reverse(),
            _ => ordering,
        }
    }

    fn cmp_keys(&self, other: &Self) -> Ordering {
        debug_assert_eq!(self.items.len(), other.items.len());

        let mut ord = Ordering::Equal;
        for (aa, bb) in self.items.iter().zip(other.items.iter()) {
            ord = Self::cmp_item(aa, bb);
            if ord != Ordering::Equal {
                break;
            }
        }
        ord
    }
}

fn compare_demoting_none_with<T>(
    aa: Option<&T>,
    bb: Option<&T>,
    cmp: impl FnOnce(&T, &T) -> Ordering,
) -> (Ordering, Option<Demoted>) {
    match (aa, bb) {
        (None, None) => (Ordering::Equal, None),
        (None, Some(_)) => (Ordering::Greater, Some(Demoted::Left)),
        (Some(_), None) => (Ordering::Less, Some(Demoted::Right)),
        (Some(aaa), Some(bbb)) => (cmp(aaa, bbb), None),
    }
}

fn ctx_sort_items(
    db: &dyn IrDatabase,
    // Cached lookup from (id, macro name, sort key) -> a comparable string
    cite_or_bib: CiteOrBib,
    a_ctx: &mut CiteContext<'_, Markup, Markup>,
    a_cnum: BibNumber,
    sort: &Sort,
    max_cnum: u32,
    collator: &LocaleCollator,
) -> Demoting {
    // Match `citeproc-js` (`registry.js:795`): `CSL.getSortKeys(Item, key_type)` calls
    // `CSL.getCite.call(this, Item)` without a cite-level `item` object, so cite-level
    // locators/prefixes/suffixes are not visible during citation sort-key evaluation.
    let basic_cite = citeproc_io::Cite::basic(a_ctx.cite.ref_id.clone());
    let mut sort_ctx = a_ctx.clone();
    if cite_or_bib == CiteOrBib::Citation {
        sort_ctx.cite = &basic_cite;
    }

    let sort_string = |ctx: &mut CiteContext<Markup, Markup>,
                       macro_name: SmartString,
                       key: SortKey,
                       cnum: Option<u32>| {
        ctx.bib_number = cnum;
        ctx.sort_key = Some(key);
        ctx_sort_string(db, ctx, macro_name)
    };

    use std::cell::Cell;
    let fake_cnum = Cell::new(None);
    let mut items = Vec::with_capacity(sort.keys.len());
    let mut push_item = |item: SortItem| {
        // Reverse direction after we have seen a descending / citation-number key
        if cite_or_bib == CiteOrBib::Bibliography {
            if let SortItem {
                direction: Some(SortDirection::Descending),
                value: SortValue::Cnum(Some(_)) | SortValue::Macro(Some(_), _),
            } = item
            {
                fake_cnum.set(a_cnum.cited_only().map(|a| max_cnum + 1 - a));
            } else if let SortItem {
                direction: Some(SortDirection::Ascending),
                value: SortValue::Cnum(Some(_)) | SortValue::Macro(Some(_), _),
            } = item
            {
                fake_cnum.set(None);
            }
        }
        items.push(item);
    };
    // citeproc-js sorts on `registry.registry[Item.id].seq` for every registered item, cited or
    // not (`CSL.Node.key` citation-number branch, citeproc_commonjs.js:11155-11174, and the
    // `citation-number` text branch for sort areas, :15407-15421). Uncited items are numbered
    // after the cited ones in registration order (`CSL.Registry.prototype.init`, :22966-22976,
    // `rebuildlist`, :23244-23253), so an ascending `citation-number` key tie-breaks them by
    // that order instead of leaving them equal. Descending keys keep the demoting behaviour
    // documented on `BibNumber`.
    let key_cnum = |key: &SortKey| -> Option<u32> {
        if matches!(key.direction, Some(SortDirection::Descending)) {
            a_cnum.cited_only()
        } else {
            Some(a_cnum.get())
        }
    };
    for key in sort.keys.iter() {
        let value = match key.sort_source {
            SortSource::Macro(ref macro_name) => {
                let a_string = sort_string(
                    &mut sort_ctx,
                    macro_name.clone(),
                    key.clone(),
                    key_cnum(key),
                );
                let cnum = natural_sort::extract_citation_number(&a_string);
                let encoded = encode_sort_spaces(a_string);
                let a_nat = NaturalCmp::with_collator(&encoded, collator);
                SortValue::Macro(cnum, a_nat)
            }
            // For variables, we're not going to use the CiteContext wrappers, because if a
            // variable is not defined directly on the reference, it shouldn't be sortable-by, so
            // will just come back as None from reference.xxx.get() and produce Equal.
            SortSource::Variable(any) => match any {
                AnyVariable::Ordinary(v) => {
                    use citeproc_io::micro_html_to_string;
                    fn strip_markup(s: impl AsRef<str>) -> SmartString {
                        encode_sort_spaces(micro_html_to_string(s.as_ref(), &Default::default()))
                    }
                    let got = sort_ctx
                        .get_ordinary(v, VariableForm::default())
                        .map(|s| CollatedStr(collator.sort_key(&strip_markup(s))));
                    SortValue::OrdinaryVariable(got)
                }
                AnyVariable::Number(NumberVariable::CitationNumber) => {
                    SortValue::Cnum(fake_cnum.get().or(key_cnum(key)))
                }
                AnyVariable::Number(v) => {
                    // Match `citeproc-js` (`CSL.Util.padding`, `citeproc_commonjs.js:19937`): a
                    // number-variable key is the raw value with its first integer zero-padded; a
                    // value with no digits stays text and is compared with the text collator
                    // (so `alpha` < `Beta` < `Gamma`, as for ordinary variables).
                    let got = sort_ctx.get_number(v).map(|nv| {
                        let raw: &str = match &nv {
                            citeproc_io::NumericValue::Tokens(raw, _, _) => raw.as_ref(),
                            citeproc_io::NumericValue::Str(raw) => raw.as_ref(),
                        };
                        CollatedStr(collator.sort_key(&js_number_sort_key(raw)))
                    });
                    SortValue::OrdinaryVariable(got)
                }
                AnyVariable::Name(v) => {
                    if sort_ctx.name_citation.form == Some(NameForm::Short) {
                        // Match `citeproc-js` (`node_key.js:81-88`): `<key variable="author"/>`
                        // synthesizes `<names><name name-as-sort-order="all" sort-separator=" "/></names>`
                        // without overriding `form="long"`, so an inherited `name-form="short"` on
                        // `<citation>`/`<bibliography>`/`<style>` sorts by surname only.
                        sort_ctx.bib_number = a_cnum.cited_only();
                        sort_ctx.sort_key = Some(key.clone());
                        let synth_names = Names {
                            variables: vec![v],
                            name: Some(Name {
                                name_as_sort_order: Some(NameAsSortOrder::All),
                                sort_separator: Some(" ".into()),
                                et_al_min: key.names_min,
                                et_al_subsequent_min: key.names_min,
                                et_al_use_first: key.names_use_first,
                                et_al_subsequent_use_first: key.names_use_first,
                                et_al_use_last: key.names_use_last,
                                ..Default::default()
                            }),
                            ..Default::default()
                        };
                        let mut walker = SortingWalker::new(db, &sort_ctx);
                        let (s, _gv) = walker.names(&synth_names);
                        let encoded = if s.is_empty() {
                            None
                        } else {
                            let encoded = encode_sort_spaces(s);
                            Some(CollatedStr(collator.sort_key(&encoded)))
                        };
                        SortValue::OrdinaryVariable(encoded)
                    } else {
                        let a_strings = crate::names::sort_strings_for_names(
                            db,
                            &sort_ctx.reference,
                            v,
                            key,
                            cite_or_bib,
                        )
                        .map(|v| {
                            v.into_iter()
                                .map(|s| {
                                    let encoded = encode_sort_spaces(s);
                                    CollatedStr(collator.sort_key(&encoded))
                                })
                                .collect()
                        });
                        SortValue::Names(a_strings)
                    }
                }
                AnyVariable::Date(v) => {
                    let a_date = sort_ctx.reference.date.get(&v).map(|d| match d {
                        DateOrRange::Single(dt) => SortDate::Single(dt.clone()),
                        DateOrRange::Range(d1, d2) => SortDate::Range(d1.clone(), d2.clone()),
                        DateOrRange::Literal { literal, .. } => {
                            let encoded = encode_sort_spaces(literal.as_str().into());
                            SortDate::Literal(CollatedStr(collator.sort_key(&encoded)))
                        }
                    });
                    SortValue::Date(a_date)
                }
            },
            SortSource::CustomVariable(ref name) => {
                use citeproc_io::micro_html_to_string;
                let got = sort_ctx
                    .reference
                    .custom(name.as_ref())
                    .filter(|v| !v.is_empty())
                    .map(|s| {
                        let encoded =
                            encode_sort_spaces(micro_html_to_string(s, &Default::default()));
                        CollatedStr(collator.sort_key(&encoded))
                    });
                SortValue::OrdinaryVariable(got)
            }
        };
        let item = SortItem {
            direction: key.direction,
            value,
        };
        push_item(item)
    }
    Demoting {
        items,
        fake_cnum: fake_cnum.get(),
    }
}

/// Match `citeproc-js` (`xmldom.js:449-459`, `xmljson.js:480-494`): a macro is flagged
/// `macro-has-date` iff its direct XML subtree contains a `<date>` element (without
/// recursing into macros invoked via `<text macro="..."/>`).
fn element_directly_contains_date(el: &Element) -> bool {
    match el {
        Element::Date(_) => true,
        Element::Group(g) => macro_directly_contains_date(&g.elements),
        Element::Choose(c) => {
            let csl::style::Choose(ref iff, ref elseifs, ref elsee) = **c;
            macro_directly_contains_date(&iff.1)
                || elseifs.iter().any(|ei| macro_directly_contains_date(&ei.1))
                || macro_directly_contains_date(&elsee.0)
        }
        Element::Names(n) => n
            .substitute
            .as_ref()
            .map_or(false, |s| macro_directly_contains_date(&s.0)),
        _ => false,
    }
}

fn macro_directly_contains_date(elements: &[Element]) -> bool {
    elements.iter().any(element_directly_contains_date)
}

/// Normalizes `\u{E002}...\u{E003}` sort-number tokens emitted by `renderer.number_sort_string`
/// so multi-number ranges (e.g. `"77-85"` -> `"\u{E002}00000077,00000085\u{E003}"`) wrap each
/// 8-digit component individually and non-numeric values (e.g. `"e123"`) remain plain text
/// instead of causing `natural_sort::TokenIterator` to halt and truncate the rest of the key.
fn sanitize_num_sort_token(s: SmartString) -> SmartString {
    if !s.starts_with(natural_sort::NUM_START) || !s.ends_with(natural_sort::NUM_END) {
        return s;
    }
    let inner = &s[natural_sort::NUM_START.len_utf8()..s.len() - natural_sort::NUM_END.len_utf8()];
    if inner.is_empty() {
        return SmartString::new();
    }
    if inner.len() <= 8 && inner.bytes().all(|b| b.is_ascii_digit()) {
        return s;
    }
    let parts: Vec<&str> = inner.split(',').collect();
    if parts
        .iter()
        .all(|p| !p.is_empty() && p.len() <= 8 && p.bytes().all(|b| b.is_ascii_digit()))
    {
        let mut out = SmartString::new();
        for (idx, p) in parts.into_iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            out.push(natural_sort::NUM_START);
            out.push_str(p);
            out.push(natural_sort::NUM_END);
        }
        out
    } else {
        SmartString::from(inner)
    }
}

/// A walker for producing sort strings. These are encoded with `natural_sort` components, so the
/// output is destined for comparing with the `NaturalCmp` wrapper.
///
/// The cite context has to produce text of a different format to usual, SortStringFormat.
/// This does some extra normalisation / irrelevant character removal, and does not have formatting
/// at all.
struct SortingWalker<'a, I: OutputFormat> {
    db: &'a dyn IrDatabase,
    /// the cite is in its original format, but the formatter is PlainText
    ctx: crate::choose::OwnedCiteCondChecker<'a, SortStringFormat, I>,
    state: IrState,
    /// Use this for generating names and dates, and not creating a new one each time
    arena: IrArena<SortStringFormat>,
    /// Match `citeproc-js` (`util_nodes.js:80-88, 134-141`, `queue.js:181-188`): while
    /// evaluating a macro whose direct XML contains `<date>` inside a sort key, only
    /// `<date>` elements emit output; non-date text/variables/names are suppressed.
    doing_macro_with_date: bool,
}

impl<'a, I: OutputFormat> SortingWalker<'a, I> {
    pub fn new<O: OutputFormat>(db: &'a dyn IrDatabase, ctx: &'a CiteContext<'a, O, I>) -> Self {
        let plain_ctx = ctx.change_format(SortStringFormat);
        SortingWalker {
            db,
            ctx: crate::choose::OwnedCiteCondChecker(plain_ctx),
            state: Default::default(),
            arena: Default::default(),
            doing_macro_with_date: false,
        }
    }

    fn renderer(&'a self) -> Renderer<'a, SortStringFormat, I> {
        Renderer::gen(GenericContext::Cit(&self.ctx.0))
    }

    /// Match citeproc-js for a `<names>` element whose `<name form="count"/>` renders in a
    /// sort key. `CSL.NameOutput.prototype.outputNames` (citeproc_commonjs.js:11997-12003)
    /// appends `names_count` whenever `state.tmp.extension` is set (sort keys, :23577), so an
    /// empty name list adds `"0"`. Whether `<substitute>` runs is decided by
    /// `can_substitute`, which only a non-empty name variable clears (`reinit`, :11886-11893;
    /// `substituteStart`, :19693-19702), not by the appended count. Each empty `<names>`
    /// therefore adds another `"0"` until one with names adds its count: an item with only
    /// two editors keys as `"02"`, an item with no names at all as `"00"`. `CSL.getSortCompare`
    /// compares keys with `numeric: true` (:2727-2739), so `"02"` collates as 2 and `"00"` as 0:
    /// the leading zeros merge into the count that follows them (an editors-only item sorts after
    /// a one-author item). A substitute that renders text keeps the zero in front (`"0Title"`).
    fn names_count(&mut self, names: &Names) -> (SmartString, GroupVars) {
        let mut without_sub = names.clone();
        without_sub.substitute = None;
        let node = crate::names::intermediate(
            &without_sub,
            self.db,
            &mut self.state,
            &self.ctx.0,
            &mut self.arena,
        );
        let tree = IrTreeRef::new(node, &self.arena);
        let out = tree.flatten(&self.ctx.0.format, None).unwrap_or_default();
        if !out.is_empty() {
            return (out, GroupVars::Important);
        }
        // The same token `IrNameCounter::render_cite` (ir.rs) builds for a count in a sort key.
        let mut acc = self.ctx.0.format.affixed_text(
            smart_format!("{:08}", 0u32),
            None,
            Some(&natural_sort::num_affixes()),
        );
        if let Some(subst) = names.substitute.as_ref() {
            let names_inheritance = self.state.name_override.inherited_names_options(
                &self.ctx.0.name_citation,
                &self.ctx.0.names_delimiter,
                names,
            );
            for el in subst.0.iter() {
                let saved_state = self.state.clone();
                let old = self
                    .state
                    .name_override
                    .replace_name_overrides_for_substitute(names_inheritance.clone());
                let names_without_values = match el {
                    Element::Names(sub) => !sub.variables.iter().any(|var| {
                        self.ctx
                            .0
                            .reference
                            .name
                            .get(var)
                            .map_or(false, |list| !list.is_empty())
                    }),
                    _ => false,
                };
                let (sub_out, _sub_gv) = self.element(el);
                if names_without_values {
                    // Its count of 0 is appended and `can_substitute` stays set. Another leading
                    // `"0"` does not change the numeric key, so `acc` keeps one zero.
                    self.state = saved_state;
                    continue;
                }
                if !sub_out.is_empty() {
                    self.state.name_override.restore_name_overrides(old);
                    if sub_out.starts_with(natural_sort::NUM_START) {
                        // `"0" + "2"` is the number 2 under numeric collation.
                        return (sub_out, GroupVars::Important);
                    }
                    acc.push_str(&sub_out);
                    return (acc, GroupVars::Important);
                }
                self.state = saved_state;
            }
        }
        (acc, GroupVars::Important)
    }
}

impl<'a, O: OutputFormat> StyleWalker for SortingWalker<'a, O> {
    type Output = (SmartString, GroupVars);
    type Checker = crate::choose::OwnedCiteCondChecker<'a, SortStringFormat, O>;

    fn default(&mut self) -> Self::Output {
        Default::default()
    }
    fn get_checker(&self) -> Option<&Self::Checker> {
        Some(&self.ctx)
    }

    fn fold(&mut self, elements: &[Element], fold_type: WalkerFoldType) -> Self::Output {
        let iter = elements.iter();
        let mut output: Option<SmartString> = None;
        // Avoid allocating one new string
        let mut gv_acc = GroupVars::new();
        // Same substitute guard as `helpers::sequence`.
        let (saved_guard, stop_after_first) = self.state.name_override.enter_sequence(matches!(
            fold_type,
            WalkerFoldType::Group(_) | WalkerFoldType::Macro(_)
        ));
        for el in iter {
            let (child, gv) = self.element(el);
            gv_acc = gv_acc.neighbour(gv);
            let rendered = !child.is_empty();
            match output.as_mut() {
                Some(s) => s.push_str(&child),
                None => output = Some(child),
            }
            if rendered && stop_after_first {
                break;
            }
        }
        self.state.name_override.leave_sequence(saved_guard);
        let out = output.unwrap_or_default();
        let is_empty = out.is_empty();
        match fold_type {
            WalkerFoldType::Group(_) | WalkerFoldType::Macro(_) => {
                gv_acc.implicit_conditional(out, is_empty)
            }
            _ => (out, gv_acc),
        }
    }

    fn text_value(&mut self, text: &TextElement, value: &SmartString) -> Self::Output {
        if self.doing_macro_with_date {
            return self.default();
        }
        let renderer = self.renderer();
        let val = renderer.text_value(text, &value);
        (val.unwrap_or_default(), GroupVars::new())
    }

    fn text_term(
        &mut self,
        text: &TextElement,
        sel: TextTermSelector,
        plural: bool,
    ) -> Self::Output {
        if self.doing_macro_with_date {
            return self.default();
        }
        let renderer = self.renderer();
        let val = renderer.text_term(text, sel, plural);
        (val.unwrap_or_default(), GroupVars::new())
    }

    fn text_custom_term(
        &mut self,
        text: &TextElement,
        name: &Atom,
        form: TermFormExtended,
        plural: bool,
    ) -> Self::Output {
        if self.doing_macro_with_date {
            return self.default();
        }
        let renderer = self.renderer();
        let val = renderer.text_custom_term(text, name, form, plural);
        (val.unwrap_or_default(), GroupVars::new())
    }

    // TODO: reinstate variable suppression
    fn text_variable(
        &mut self,
        text: &TextElement,
        svar: StandardVariable,
        form: VariableForm,
    ) -> Self::Output {
        if self.doing_macro_with_date {
            return self.default();
        }
        let renderer = self.renderer();
        let res = match svar {
            StandardVariable::Number(nvar) => self.ctx.0.get_number(nvar).map(|nval| {
                if nvar == NumberVariable::CitationNumber {
                    renderer.number_sort_string(nvar, NumericForm::Numeric, &nval)
                } else {
                    renderer.text_variable(text, svar, nval.verbatim())
                }
            }),
            StandardVariable::Ordinary(var) => self
                .ctx
                .0
                .get_ordinary(var, form)
                .map(|val| renderer.text_variable(text, svar, &val)),
        };
        // Match citeproc-js (citeproc_commonjs.js:16098-16104): `year-suffix` always signals a
        // successful variable, even when it produces no output (see `IR::year_suffix`).
        let gv = if matches!(svar, StandardVariable::Ordinary(Variable::YearSuffix)) {
            GroupVars::Important
        } else {
            GroupVars::rendered_if(res.is_some())
        };
        (res.unwrap_or_default(), gv)
    }

    fn text_custom_variable(
        &mut self,
        text: &TextElement,
        name: &Atom,
        _form: VariableForm,
    ) -> Self::Output {
        if self.doing_macro_with_date {
            return self.default();
        }
        let renderer = self.renderer();
        let res = self
            .ctx
            .0
            .reference
            .custom(name.as_ref())
            .filter(|v| !v.is_empty())
            .map(|val| renderer.text_custom_variable(text, val));
        let gv = GroupVars::rendered_if(res.is_some());
        (res.unwrap_or_default(), gv)
    }

    // TODO: reinstate variable suppression
    fn number(&mut self, number: &NumberElement) -> Self::Output {
        if self.doing_macro_with_date {
            return self.default();
        }
        let renderer = self.renderer();
        let var = number.variable;
        let content = self.ctx.0.get_number(var).map(|val| {
            let raw = renderer.number_sort_string(var, number.form, &val);
            if var == NumberVariable::CitationNumber {
                raw
            } else {
                sanitize_num_sort_token(raw)
            }
        });
        let gv = GroupVars::rendered_if(content.is_some());
        (content.unwrap_or_default(), gv)
    }

    fn label(&mut self, label: &LabelElement) -> Self::Output {
        if self.doing_macro_with_date {
            return self.default();
        }
        let renderer = self.renderer();
        let var = label.variable;
        let content = self
            .ctx
            .0
            .get_number(var)
            .and_then(|val| renderer.numeric_label(label, &val));
        (content.unwrap_or_default(), GroupVars::new())
    }

    // SPEC:
    // For name sorting, there are four advantages in using the same macro rendering
    // and sorting, instead of sorting directly on the name variable.
    //
    // 1.  First, substitution is available (e.g. the "editor" variable might
    //     substitute for an empty "author" variable).
    // 2.  Secondly, et-al abbreviation can be used (using either the
    //     et-al-min/et-al-subsequent-min, et-al-use-first/et-al-subsequent-use-first,
    //     and et-al-use-last options defined for the macro, or the overriding
    //     names-min, names-use-first and names-use-last attributes set on cs:key).
    //     When et-al abbreviation occurs, the "et-al" and "and others" terms are
    //     excluded from the sort key values.
    // 3.  Thirdly, names can be sorted by just the surname (using a macro for which
    //     the form attribute on cs:name is set to "short").
    // 4.  Finally, it is possible to sort by the number of names in a name list, by
    //     calling a macro for which the form attribute on cs:name is set to "count".
    //     As for names sorted via the variable attribute, names sorted via macro are
    //     returned with the cs:name attribute name-as-sort-order set to "all".
    //
    //     So
    //
    //     1. Override naso = all,
    //     2. Exclude et-al and & others terms,
    //     3. Return count as a {:08} padded number

    fn names(&mut self, names: &Names) -> Self::Output {
        if self.doing_macro_with_date {
            return self.default();
        }
        let names_inheritance = self.state.name_override.inherited_names_options(
            &self.ctx.0.name_citation,
            &self.ctx.0.names_delimiter,
            names,
        );
        if names_inheritance.name.form == Some(NameForm::Count) {
            return self.names_count(names);
        }
        if let Some(subst) = names.substitute.as_ref() {
            let mut without_sub = names.clone();
            without_sub.substitute = None;
            let node = crate::names::intermediate(
                &without_sub,
                self.db,
                &mut self.state,
                &self.ctx.0,
                &mut self.arena,
            );
            let tree = IrTreeRef::new(node, &self.arena);
            let gv = tree.get_node().unwrap().get().1;
            let out = tree.flatten(&self.ctx.0.format, None).unwrap_or_default();
            if !out.is_empty() {
                return (out, gv);
            }
            // Evaluate `<substitute>` children through `SortingWalker` so nested macro calls
            // (e.g. `<text macro="title"/>`) respect `doing_macro_with_date` and other sort
            // walker rules, matching `citeproc-js`.
            let names_inheritance = self.state.name_override.inherited_names_options(
                &self.ctx.0.name_citation,
                &self.ctx.0.names_delimiter,
                names,
            );
            for el in subst.0.iter() {
                let saved_state = self.state.clone();
                let old = self
                    .state
                    .name_override
                    .replace_name_overrides_for_substitute(names_inheritance.clone());
                let (sub_out, sub_gv) = self.element(el);
                if !sub_out.is_empty() {
                    self.state.name_override.restore_name_overrides(old);
                    // Match `citeproc-js` (`util_names_output.js:53`, `node_group.js:309`) and
                    // `names.rs`: `<names>` attempted a variable (`Missing`), so a substitute
                    // rendering only a term/value (`Plain`) keeps `Missing` and is suppressed
                    // by an enclosing macro/group.
                    return (sub_out, GroupVars::Missing.neighbour(sub_gv));
                }
                self.state = saved_state;
                let blocks_when_empty = matches!(
                    el,
                    Element::Text(t)
                        if matches!(
                            t.source,
                            TextSource::Term(..)
                                | TextSource::CustomTerm(..)
                                | TextSource::Value(_)
                        )
                );
                if blocks_when_empty {
                    break;
                }
            }
            return (SmartString::new(), GroupVars::Missing);
        }
        let node = crate::names::intermediate(
            names,
            self.db,
            &mut self.state,
            &self.ctx.0,
            &mut self.arena,
        );
        let tree = IrTreeRef::new(node, &self.arena);
        let gv = tree.get_node().unwrap().get().1;
        (tree.flatten(&self.ctx.0.format, None).unwrap_or_default(), gv)
    }

    // The spec is not functional. Specificlly, negative/BCE years won't work. So the year must be
    // interpreted as a number, and the rest can still be a string. Hence CmpDate below.
    //
    fn date(&mut self, date: &BodyDate) -> Self::Output {
        // When an independent `<date>` only requests date-parts (e.g. month/day) that are
        // all absent on a structured date (e.g. year-only `2018`), return empty/Missing rather
        // than emitting a zero-filled `00_00/00_00` date token (which has `year: None` and
        // would erroneously sort before every real year).
        if let BodyDate::Indep(indep) = date {
            if let Some(val) = self.ctx.0.reference.date.get(&indep.variable) {
                let has_any_requested = match val {
                    DateOrRange::Single(d) => indep.date_parts.iter().any(|dp| match dp.form {
                        DatePartForm::Year(_) => d.year != 0,
                        DatePartForm::Month(_, _) => d.month != 0,
                        DatePartForm::Day(_) => d.day != 0,
                    }),
                    DateOrRange::Range(d1, d2) => {
                        indep.date_parts.iter().any(|dp| match dp.form {
                            DatePartForm::Year(_) => d1.year != 0 || d2.year != 0,
                            DatePartForm::Month(_, _) => d1.month != 0 || d2.month != 0,
                            DatePartForm::Day(_) => d1.day != 0 || d2.day != 0,
                        })
                    }
                    DateOrRange::Literal { .. } => true,
                };
                if !has_any_requested {
                    return (SmartString::new(), GroupVars::Missing);
                }
            }
        }
        let node = date.intermediate(self.db, &mut self.state, &self.ctx.0, &mut self.arena);
        let tree = IrTreeRef::new(node, &self.arena);
        let gv = tree.get_node().unwrap().get().1;
        (tree.flatten(&self.ctx.0.format, None).unwrap_or_default(), gv)
    }

    fn text_macro(&mut self, text: &TextElement, name: &SmartString) -> Self::Output {
        let style = self.ctx.0.style;
        let macro_elements = match style.macros.get(name) {
            Some(els) => els,
            None => {
                log::warn!("undefined macro referenced in sort walker: {}", name);
                return self.default();
            }
        };

        if !self.state.push_macro(name) {
            return self.default();
        }
        let has_date = macro_directly_contains_date(macro_elements);
        if has_date {
            self.doing_macro_with_date = true;
        }
        let ret = self.fold(macro_elements, WalkerFoldType::Macro(text));
        self.state.pop_macro(name);
        if has_date {
            self.doing_macro_with_date = false;
        }
        ret
    }
}

#[cfg(test)]
fn sort_string_bibliography(
    db: &dyn IrDatabase,
    ref_id: Atom,
    macro_name: SmartString,
    key: SortKey,
) -> Option<Arc<SmartString>> {
    let refr_arc = db.reference(ref_id.clone());
    with_bib_context(
        db,
        ref_id,
        refr_arc.as_deref(),
        None,
        Some(key),
        None,
        |_bib, ctx| Some(Arc::new(ctx_sort_string(db, &ctx, macro_name))),
        |_, _, _| None,
    )
}

#[test]
fn test_date_as_macro_strip_delims() {
    use crate::test::MockProcessor;
    let mut db = MockProcessor::new();
    let mut refr = citeproc_io::Reference::empty("ref_id".into(), CslType::Book);
    use citeproc_io::{Date, DateOrRange};
    refr.ordinary.insert(Variable::Title, String::from("title"));
    refr.date.insert(
        DateVariable::Issued,
        DateOrRange::Single(Date::new(2000, 1, 1)),
    );
    db.insert_references(vec![refr]);
    db.set_style_text(r#"<?xml version="1.0" encoding="utf-8"?>
        <style version="1.0" class="note">
           <macro name="year-date">
               <date variable="issued">
                 <date-part name="year" />
               </date>
           </macro>
           <macro name="year-date-choose">
             <choose>
                 <if variable="issued">
                    <date variable="issued">
                       <date-part name="year"/>
                    </date>
                 </if>
                 <else>
                    <text term="no date" form="short"/>
                 </else>
              </choose>
           </macro>
           <macro name="local">
               <date variable="issued" date-parts="year" form="numeric"/>
           </macro>
           <macro name="term">
             <text term="anonymous"/>
           </macro>
           <macro name="indep">
             <text variable="title" />
             <date variable="issued">
               <date-part name="year" form="short" prefix="PREFIX" suffix="SUFFIX" />
               <date-part name="month" form="long" vertical-align="sup" prefix="PREFIX" suffix="SUFFIX" />
             </date>
           </macro>
           <citation><layout></layout></citation>
           <bibliography>
             <sort>
               <key macro="indep" />
             </sort>
             <layout>
             </layout>
           </bibliography>
        </style>
    "#);

    // Match citeproc-js (`doing-macro-with-date`): macros directly containing `<date>`
    // suppress non-date sibling output (such as `<text variable="title"/>`) during sorting.
    assert_eq!(
        sort_string_bibliography(
            &db,
            "ref_id".into(),
            "indep".into(),
            SortKey::macro_named("indep")
        ),
        Some(Arc::new(
            "\u{e000}P0000002000_0100/P0000000000_0000\u{e001}".into()
        ))
    );

    assert_eq!(
        sort_string_bibliography(
            &db,
            "ref_id".into(),
            "local".into(),
            SortKey::macro_named("local")
        ),
        Some(Arc::new(
            "\u{e000}P0000002000_0000/P0000000000_0000\u{e001}".into()
        ))
    );

    assert_eq!(
        sort_string_bibliography(
            &db,
            "ref_id".into(),
            "year-date".into(),
            SortKey::macro_named("year-date")
        ),
        Some(Arc::new(
            "\u{e000}P0000002000_0000/P0000000000_0000\u{e001}".into()
        ))
    );

    assert_eq!(
        sort_string_bibliography(
            &db,
            "ref_id".into(),
            "year-date-choose".into(),
            SortKey::macro_named("year-date-choose")
        ),
        Some(Arc::new(
            "\u{e000}P0000002000_0000/P0000000000_0000\u{e001}".into()
        ))
    );

    assert_eq!(
        sort_string_bibliography(
            &db,
            "ref_id".into(),
            "term".into(),
            SortKey::macro_named("term")
        ),
        Some(Arc::new("anonymous".into()))
    );
}

#[cfg(test)]
mod phase3_sort_tests {
    use super::*;
    use crate::test::MockProcessor;
    use citeproc_io::{Cite, Name, PersonName, Reference};

    fn cite_all(db: &mut MockProcessor, ids: &[&str]) {
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            ids.iter().map(|id| Cite::basic(*id)).collect(),
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
    }

    fn person_with_ndp(family: &str, given: &str, ndp: Option<&str>) -> Name {
        Name::Person(PersonName {
            family: Some(family.into()),
            given: Some(given.into()),
            non_dropping_particle: ndp.map(Into::into),
            is_latin_cyrillic: true,
            ..Default::default()
        })
    }

    #[test]
    fn harvard_sort_only_demotes_non_dropping_particles_in_macro_sort() {
        let mut db = MockProcessor::new();
        let make_ref = |id: &str, family: &str, given: &str, ndp: Option<&str>| {
            let mut r = Reference::empty(id.into(), CslType::Book);
            r.name
                .insert(NameVariable::Author, vec![person_with_ndp(family, given, ndp)]);
            r
        };
        db.insert_references(vec![
            make_ref("berg", "Berg", "Jan", Some("van der")),
            make_ref("davis", "Davis", "Clara", None),
            make_ref("cruz", "Cruz", "Maria", Some("de la")),
            make_ref("alembert", "Alembert", "Jean", Some("d'")),
            make_ref("anderson", "Anderson", "Bob", None),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0"
                   demote-non-dropping-particle="sort-only">
              <macro name="author">
                <names variable="author">
                  <name and="text" initialize-with="." name-as-sort-order="all"/>
                </names>
              </macro>
              <citation><layout><text macro="author"/></layout></citation>
              <bibliography>
                <sort>
                  <key macro="author"/>
                </sort>
                <layout><text macro="author"/></layout>
              </bibliography>
            </style>"#,
        );
        cite_all(&mut db, &["berg", "davis", "cruz", "alembert", "anderson"]);
        let sorted = db.sorted_refs();
        let ids: Vec<&str> = sorted.0.iter().map(|a| a.as_ref()).collect();
        assert_eq!(ids, vec!["alembert", "anderson", "berg", "cruz", "davis"]);
        // Also verify display preserves non-dropping particles in front of family name.
        let bib = db.get_bibliography_map();
        assert_eq!(
            bib.get(&Atom::from("alembert")).unwrap().as_str(),
            "d’Alembert, J."
        );
        assert_eq!(bib.get(&Atom::from("berg")).unwrap().as_str(), "van der Berg, J.");
    }

    #[test]
    fn sort_leading_apostrophe_on_name_particle() {
        let mut db = MockProcessor::new();
        let make_ref = |id: &str, family: &str, given: &str, ndp: Option<&str>| {
            let mut r = Reference::empty(id.into(), CslType::Book);
            r.name
                .insert(NameVariable::Author, vec![person_with_ndp(family, given, ndp)]);
            r
        };
        db.insert_references(vec![
            make_ref("ITEM-1", "Horvath", "Peter A.A.", Some("'t")),
            make_ref("ITEM-2", "Horvath", "Peter A.B.", Some("in 't")),
            make_ref("ITEM-3", "Horvath", "Peter A.C.", Some("'t")),
            make_ref("ITEM-4", "Horvath", "Peter A.D.", Some("in 't")),
            make_ref("ITEM-5", "Frinkle", "Bevis", Some("de' ")),
            make_ref("ITEM-6", "Klabdaggit", "Mizo", None),
            make_ref("ITEM-7", "Vooz", "Bablican", None),
            make_ref("ITEM-8", "Wander", "William", Some("d'")),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0"
                   demote-non-dropping-particle="never">
              <citation><layout><text value="x"/></layout></citation>
              <bibliography>
                <sort>
                  <key variable="author"/>
                </sort>
                <layout>
                  <names variable="author">
                    <name initialize-with=" " initialize="true" name-as-sort-order="all"/>
                  </names>
                </layout>
              </bibliography>
            </style>"#,
        );
        cite_all(
            &mut db,
            &[
                "ITEM-1", "ITEM-2", "ITEM-3", "ITEM-4", "ITEM-5", "ITEM-6", "ITEM-7", "ITEM-8",
            ],
        );
        let sorted = db.sorted_refs();
        let ids: Vec<&str> = sorted.0.iter().map(|a| a.as_ref()).collect();
        assert_eq!(
            ids,
            vec![
                "ITEM-8", "ITEM-5", "ITEM-2", "ITEM-4", "ITEM-6", "ITEM-1", "ITEM-3", "ITEM-7"
            ]
        );
    }

    #[test]
    fn sort_leading_a_danish_and_quotes() {
        let mut db = MockProcessor::new();
        let mut r1 = Reference::empty("ITEM-1".into(), CslType::Book);
        r1.name
            .insert(NameVariable::Author, vec![person_with_ndp("Ab Delrahman", "Hussein", None)]);
        let mut r2 = Reference::empty("ITEM-2".into(), CslType::Book);
        r2.name
            .insert(NameVariable::Author, vec![person_with_ndp("A Hansen", "Martin", None)]);
        let mut r3 = Reference::empty("ITEM-3".into(), CslType::Book);
        r3.name.insert(
            NameVariable::Author,
            vec![Name::Person(PersonName {
                family: Some("A kasernes fællesvirke".into()),
                is_latin_cyrillic: true,
                ..Default::default()
            })],
        );
        let mut r4 = Reference::empty("ITEM-4".into(), CslType::Book);
        r4.name.insert(
            NameVariable::Author,
            vec![Name::Person(PersonName {
                family: Some("B Gjengen".into()),
                is_latin_cyrillic: true,
                ..Default::default()
            })],
        );
        let mut r6 = Reference::empty("ITEM-6".into(), CslType::Broadcast);
        r6.ordinary
            .insert(Variable::Title, "A er det første bogstav i alfabetet".into());
        db.insert_references(vec![r1, r2, r3, r4, r6]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0"
                   default-locale="da-DK">
              <macro name="contributors-sort">
                <names variable="author">
                  <name name-as-sort-order="all" and="text" sort-separator=", " delimiter=", "/>
                  <substitute>
                    <text variable="title" quotes="true"/>
                  </substitute>
                </names>
              </macro>
              <citation><layout><text value="x"/></layout></citation>
              <bibliography>
                <sort>
                  <key macro="contributors-sort"/>
                </sort>
                <layout><text macro="contributors-sort"/></layout>
              </bibliography>
            </style>"#,
        );
        cite_all(&mut db, &["ITEM-1", "ITEM-2", "ITEM-3", "ITEM-4", "ITEM-6"]);
        let sorted = db.sorted_refs();
        let ids: Vec<&str> = sorted.0.iter().map(|a| a.as_ref()).collect();
        assert_eq!(ids, vec!["ITEM-6", "ITEM-2", "ITEM-3", "ITEM-1", "ITEM-4"]);

        // Also check sort_Quotes
        let mut db2 = MockProcessor::new();
        let mut q1 = Reference::empty("Q1".into(), CslType::Book);
        q1.ordinary
            .insert(Variable::Title, "Simple 'title' here C".into());
        let mut q2 = Reference::empty("Q2".into(), CslType::Book);
        q2.ordinary
            .insert(Variable::Title, "Simple title, here A".into());
        let mut q3 = Reference::empty("Q3".into(), CslType::ArticleJournal);
        q3.ordinary
            .insert(Variable::Title, "Simple title here B".into());
        db2.insert_references(vec![q1, q2, q3]);
        db2.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
              <macro name="title">
                <choose>
                  <if type="article-journal">
                    <text variable="title" quotes="true"/>
                  </if>
                  <else>
                    <text variable="title"/>
                  </else>
                </choose>
              </macro>
              <citation><layout><text macro="title"/></layout></citation>
              <bibliography>
                <sort><key macro="title"/></sort>
                <layout><text macro="title"/></layout>
              </bibliography>
            </style>"#,
        );
        cite_all(&mut db2, &["Q1", "Q2", "Q3"]);
        let sorted2 = db2.sorted_refs();
        let ids2: Vec<&str> = sorted2.0.iter().map(|a| a.as_ref()).collect();
        assert_eq!(ids2, vec!["Q2", "Q3", "Q1"]);
    }

    #[test]
    fn sort_macro_citation_number_mixed_cited_and_uncited() {
        let mut db = MockProcessor::new();
        let mk = |id: &str, title: &str| {
            let mut r = Reference::empty(id.into(), CslType::Book);
            r.ordinary.insert(Variable::Title, title.into());
            r
        };
        db.insert_references(vec![
            mk("u1", "Zebra"),
            mk("c1", "Beta"),
            mk("u2", "Alpha"),
            mk("c2", "Gamma"),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <macro name="cnum">
                <text variable="citation-number"/>
              </macro>
              <citation><layout><text variable="citation-number"/></layout></citation>
              <bibliography>
                <sort>
                  <key macro="cnum" sort="descending"/>
                  <key variable="title"/>
                </sort>
                <layout><text variable="title"/></layout>
              </bibliography>
            </style>"#,
        );
        // Only cite c1 and c2; u1 and u2 remain uncited in bibliography.
        db.set_all_uncited(Arc::new(citeproc_db::Uncited::All));
        cite_all(&mut db, &["c1", "c2"]);
        let sorted = db.sorted_refs();
        let ids: Vec<&str> = sorted.0.iter().map(|a| a.as_ref()).collect();
        // Cited items come first (descending: c2, c1), uncited items demoted after (sorted by title: u2, u1).
        assert_eq!(ids, vec!["c2", "c1", "u2", "u1"]);
    }

    #[test]
    fn ascending_citation_number_key_orders_uncited_items_by_registration() {
        // citeproc-js sorts on `registry.seq` for every registered item, so when two uncited
        // items tie on the earlier keys, `citation-number` (registration order) decides before
        // `title` does. Matches the citeproc-js 1.4.63 bibliography of
        // `harvard-coventry-university` etc.: "Renal ..." (registered first) is 2018a and
        // "Cardiac ..." (registered later) is 2018b, although "Cardiac" < "Renal" by title.
        let mut db = MockProcessor::new();
        let mk = |id: &str, title: &str| {
            let mut r = Reference::empty(id.into(), CslType::ArticleJournal);
            r.name
                .insert(NameVariable::Author, vec![person_with_ndp("Brandt", "Lars", None)]);
            r.ordinary.insert(Variable::Title, title.into());
            r
        };
        db.insert_references(vec![
            mk("renal", "Renal outcomes"),
            mk("cardiac", "Cardiac outcomes"),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation><layout><text variable="title"/></layout></citation>
              <bibliography>
                <sort>
                  <key variable="author"/>
                  <key variable="citation-number"/>
                  <key variable="title"/>
                </sort>
                <layout><text variable="title"/></layout>
              </bibliography>
            </style>"#,
        );
        db.set_all_uncited(Arc::new(citeproc_db::Uncited::All));
        cite_all(&mut db, &[]);
        let sorted = db.sorted_refs();
        let ids: Vec<&str> = sorted.0.iter().map(|a| a.as_ref()).collect();
        assert_eq!(ids, vec!["renal", "cardiac"]);
    }

    #[test]
    fn disambiguate_true_applies_to_uncited_bibliography_items() {
        // citeproc-js `@disambiguate="true"` in the bibliography (citeproc_commonjs.js:
        // 15822-15825) reads the registry's per-item `disambig.disambiguate`, which uncited
        // items have too: both ambiguous `Smith 2020` entries print `(zit.)` in a bibliography
        // without any cite (citeproc-js 1.4.63 output).
        let mut db = MockProcessor::new();
        let mk = |id: &str, title: &str, family: &str, year: i32| {
            let mut r = Reference::empty(id.into(), CslType::Book);
            r.name
                .insert(NameVariable::Author, vec![person_with_ndp(family, "A.", None)]);
            r.ordinary.insert(Variable::Title, title.into());
            r.date.insert(
                DateVariable::Issued,
                DateOrRange::Single(citeproc_io::Date::new(year, 0, 0)),
            );
            r
        };
        db.insert_references(vec![
            mk("a", "Alpha", "Smith", 2020),
            mk("b", "Beta", "Smith", 2020),
            mk("c", "Gamma", "Jones", 2019),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation>
                <layout>
                  <names variable="author"><name form="short"/></names>
                  <date variable="issued" prefix=" "><date-part name="year"/></date>
                  <choose><if disambiguate="true"><text variable="title" prefix=", "/></if></choose>
                </layout>
              </citation>
              <bibliography>
                <layout suffix=".">
                  <names variable="author"><name form="short"/></names>
                  <text variable="title" prefix=", "/>
                  <choose><if disambiguate="true"><text value=" (zit.)"/></if></choose>
                </layout>
              </bibliography>
            </style>"#,
        );
        db.set_all_uncited(Arc::new(citeproc_db::Uncited::All));
        cite_all(&mut db, &[]);
        let bib = db.get_bibliography_map();
        assert_eq!(bib[&Atom::from("a")].as_str(), "Smith, Alpha (zit.).");
        assert_eq!(bib[&Atom::from("b")].as_str(), "Smith, Beta (zit.).");
        assert_eq!(bib[&Atom::from("c")].as_str(), "Jones, Gamma.");
    }

    #[test]
    fn name_count_sort_key_is_zero_for_items_without_names() {
        // citeproc-js appends the count in sort mode even when it is 0
        // (`state.tmp.extension || names_count != 0`, citeproc_commonjs.js:11998), so authorless
        // and editorless items sort first (`0`) instead of last (missing key). Matches the
        // citeproc-js 1.4.63 bibliography of `journal-of-financial-and-quantitative-analysis`,
        // where the book with two editors sorts after the name-less items.
        let mut db = MockProcessor::new();
        let mut plain = Reference::empty("plain".into(), CslType::LegalCase);
        plain.ordinary.insert(Variable::Title, "Smith v Jones".into());
        let mut edited = Reference::empty("edited".into(), CslType::Book);
        edited.name.insert(
            NameVariable::Editor,
            vec![
                person_with_ndp("Feldman", "Ruth", None),
                person_with_ndp("Osei", "Daniel", None),
            ],
        );
        edited.ordinary.insert(Variable::Title, "Principles".into());
        let mut authored = Reference::empty("authored".into(), CslType::Book);
        authored
            .name
            .insert(NameVariable::Author, vec![person_with_ndp("Doe", "Jane", None)]);
        authored.ordinary.insert(Variable::Title, "Zebra".into());
        db.insert_references(vec![edited, authored, plain]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <macro name="author-count">
                <names variable="author">
                  <name form="count"/>
                  <substitute>
                    <names variable="editor"/>
                  </substitute>
                </names>
              </macro>
              <citation><layout><text variable="title"/></layout></citation>
              <bibliography>
                <sort>
                  <key macro="author-count"/>
                  <key variable="title"/>
                </sort>
                <layout><text variable="title"/></layout>
              </bibliography>
            </style>"#,
        );
        cite_all(&mut db, &["edited", "authored", "plain"]);
        let sorted = db.sorted_refs();
        let ids: Vec<&str> = sorted.0.iter().map(|a| a.as_ref()).collect();
        assert_eq!(ids, vec!["plain", "authored", "edited"]);
    }

    #[test]
    fn compare_opt_demoting_places_none_after_some() {
        let some = Demoting {
            fake_cnum: None,
            items: vec![],
        };
        assert_eq!(compare_opt_demoting(None, Some(&some)), Ordering::Greater);
        assert_eq!(compare_opt_demoting(Some(&some), None), Ordering::Less);
        assert_eq!(compare_opt_demoting(None, None), Ordering::Equal);
    }

    #[test]
    fn sort_ignores_leading_brackets_and_asterisks_like_citeproc_js() {
        // Reproduces `archeologies-et-sciences-de-lantiquite` (`[s.n.]` sorts under `s`, after `Patel`)
        // and `effective-altruism-wiki` (`*Data Protection Act 2018*` sorts under `D`).
        let mut db = MockProcessor::new();
        let mut adeyemi = Reference::empty("adeyemi".into(), CslType::Book);
        adeyemi
            .name
            .insert(NameVariable::Author, vec![person_with_ndp("Adeyemi", "Tunde", None)]);
        let mut patel = Reference::empty("patel".into(), CslType::Book);
        patel
            .name
            .insert(NameVariable::Author, vec![person_with_ndp("Patel", "Nisha", None)]);
        let mut sn = Reference::empty("sn".into(), CslType::Legislation);
        sn.ordinary
            .insert(Variable::Title, "Data Protection Act 2018".into());
        db.insert_references(vec![sn, patel, adeyemi]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0" default-locale="fr-FR">
              <macro name="author-bib">
                <choose>
                  <if variable="author">
                    <names variable="author">
                      <name name-as-sort-order="all" initialize-with="."/>
                    </names>
                  </if>
                  <else>
                    <text value="[s.n.]"/>
                  </else>
                </choose>
              </macro>
              <citation><layout><text macro="author-bib"/></layout></citation>
              <bibliography>
                <sort><key macro="author-bib"/></sort>
                <layout><text macro="author-bib"/></layout>
              </bibliography>
            </style>"#,
        );
        cite_all(&mut db, &["sn", "patel", "adeyemi"]);
        let sorted = db.sorted_refs();
        let ids: Vec<&str> = sorted.0.iter().map(|a| a.as_ref()).collect();
        assert_eq!(ids, vec!["adeyemi", "patel", "sn"]);
    }

    #[test]
    fn sort_doing_macro_with_date_and_substitute_macro_with_date() {
        // Reproduces `society-of-biblical-literature-author-date`, `isnad-*`, `le-tapuscrit-*`,
        // and `politica-tidsskrift-for-politisk-videnskab`: any macro whose direct XML contains
        // `<date>` suppresses non-date output during sorting (including when invoked via `<substitute>`).
        let mut db = MockProcessor::new();
        let mut gallagher = Reference::empty("gal".into(), CslType::Book);
        gallagher
            .name
            .insert(NameVariable::Author, vec![person_with_ndp("Gallagher", "Pat", None)]);
        gallagher.ordinary.insert(Variable::Title, "Guidance".into());
        gallagher
            .date
            .insert(DateVariable::Issued, DateOrRange::Single(citeproc_io::Date::new(2023, 0, 0)));

        let mut stat = Reference::empty("stat".into(), CslType::Legislation);
        stat.ordinary
            .insert(Variable::Title, "Data Protection Act 2018".into());
        stat.date
            .insert(DateVariable::Issued, DateOrRange::Single(citeproc_io::Date::new(2018, 0, 0)));

        let mut case = Reference::empty("case".into(), CslType::LegalCase);
        case.ordinary.insert(Variable::Title, "Smith v Jones".into());
        case.ordinary
            .insert(Variable::Authority, "House of Lords".into());
        case.date
            .insert(DateVariable::Issued, DateOrRange::Single(citeproc_io::Date::new(2001, 0, 0)));

        db.insert_references(vec![gallagher, stat, case]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <macro name="title-with-date-branch">
                <choose>
                  <if type="webpage">
                    <date variable="accessed"><date-part name="year"/></date>
                  </if>
                  <else>
                    <text variable="title"/>
                  </else>
                </choose>
              </macro>
              <macro name="author-or-title">
                <names variable="author">
                  <name name-as-sort-order="all"/>
                  <substitute>
                    <text macro="title-with-date-branch"/>
                  </substitute>
                </names>
              </macro>
              <macro name="issued-with-authority">
                <choose>
                  <if type="legal_case">
                    <text variable="authority" suffix=" "/>
                    <date variable="issued"><date-part name="year"/></date>
                  </if>
                  <else>
                    <date variable="issued"><date-part name="year"/></date>
                  </else>
                </choose>
              </macro>
              <citation><layout><text variable="title"/></layout></citation>
              <bibliography>
                <sort>
                  <key macro="author-or-title"/>
                  <key macro="issued-with-authority"/>
                </sort>
                <layout><text variable="title"/></layout>
              </bibliography>
            </style>"#,
        );
        cite_all(&mut db, &["gal", "stat", "case"]);
        let sorted = db.sorted_refs();
        let ids: Vec<&str> = sorted.0.iter().map(|a| a.as_ref()).collect();
        // `gal` sorts first; `case` and `stat` have empty key 0 (demoted) and sort by year 2001 < 2018.
        assert_eq!(ids, vec!["gal", "case", "stat"]);
    }

    #[test]
    fn sort_key_variable_author_inherits_short_form_and_ignores_cite_locator() {
        // Reproduces `zitierguide` / `antiquity` (`<citation name-form="short">` + `<key variable="author"/>`)
        // and `leidraad` (citation sort keys ignore cite-level locator).
        let mut db = MockProcessor::new();
        let mut s = Reference::empty("sara".into(), CslType::ArticleJournal);
        s.name
            .insert(NameVariable::Author, vec![person_with_ndp("Ahmed", "Sara", None)]);
        s.ordinary.insert(Variable::Title, "Sleep".into());
        let mut o = Reference::empty("omar".into(), CslType::ArticleJournal);
        o.name
            .insert(NameVariable::Author, vec![person_with_ndp("Ahmed", "Omar", None)]);
        o.ordinary.insert(Variable::Title, "Screen".into());
        db.insert_references(vec![s, o]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <macro name="cite-with-loc">
                <names variable="author"><name form="short"/></names>
                <text variable="locator" prefix=", p. "/>
              </macro>
              <citation name-form="short">
                <sort>
                  <key variable="author"/>
                  <key macro="cite-with-loc"/>
                </sort>
                <layout delimiter="; ">
                  <names variable="author"><name form="long" initialize-with="."/></names>
                  <text variable="locator" prefix=", p. "/>
                </layout>
              </citation>
            </style>"#,
        );
        let mut c_sara = Cite::basic("sara");
        c_sara.locators = Some(citeproc_io::Locators::Single(citeproc_io::Locator {
            locator: citeproc_io::NumberLike::Str("45".into()),
            loc_type: csl::LocatorType::Page,
        }));
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![c_sara, Cite::basic("omar")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        // Both keys tie (`Ahmed` == `Ahmed`, locator ignored), so input order `S. Ahmed; O. Ahmed` is preserved.
        assert_eq!(
            db.built_cluster(ClusterId::new(1)).as_str(),
            "S. Ahmed, p. 45; O. Ahmed"
        );
    }

    #[test]
    fn sort_multi_number_page_range_in_macro_does_not_truncate() {
        // Reproduces `hochschule-der-kunste-bern-musikforschung`: `<number variable="page"/>`
        // with a page range `"77-85"` vs `"86-93"` vs `"e123"` compares numerically without halting.
        let mut db = MockProcessor::new();
        let mk = |id: &str, page: &str, title: &str| {
            let mut r = Reference::empty(id.into(), CslType::ArticleJournal);
            r.ordinary.insert(Variable::ContainerTitle, "Journal".into());
            r.ordinary.insert(Variable::Title, title.into());
            r.number
                .insert(NumberVariable::Page, citeproc_io::NumberLike::Str(page.into()));
            r
        };
        db.insert_references(vec![
            mk("p86", "86-93", "Alpha"),
            mk("pe", "e123", "Beta"),
            mk("p77", "77-85", "Zebra"),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <macro name="sub-sort">
                <text variable="container-title"/>
                <number variable="page"/>
                <text variable="title"/>
              </macro>
              <citation><layout><text variable="title"/></layout></citation>
              <bibliography>
                <sort><key macro="sub-sort"/></sort>
                <layout><text variable="title"/></layout>
              </bibliography>
            </style>"#,
        );
        cite_all(&mut db, &["p86", "pe", "p77"]);
        let sorted = db.sorted_refs();
        let ids: Vec<&str> = sorted.0.iter().map(|a| a.as_ref()).collect();
        assert_eq!(ids, vec!["p77", "p86", "pe"]);
    }

    #[test]
    fn phase9_citation_sorted_first_appearance_order_and_citation_numbers() {
        // Reproduces `european-journal-of-ultrasound` and `atlas-of-genetics-*`:
        // when `<citation><sort>` does not depend on `citation-number` and `<bibliography>`
        // has no `<sort>`, first-appearance order (and `citation-number` assignment) follows
        // the sorted intra-cluster order.
        let mut db = MockProcessor::new();
        let mk = |id: &str, family: &str, given: &str, ndp: Option<&str>, year: i32| {
            let mut r = Reference::empty(id.into(), CslType::ArticleJournal);
            r.name.insert(
                NameVariable::Author,
                vec![citeproc_io::Name::Person(citeproc_io::PersonName {
                    family: Some(family.into()),
                    given: Some(given.into()),
                    non_dropping_particle: ndp.map(Into::into),
                    ..Default::default()
                })],
            );
            r.date
                .insert(DateVariable::Issued, DateOrRange::Single(citeproc_io::Date::new(year, 0, 0)));
            r
        };
        db.insert_references(vec![
            mk("berg", "Berg", "Jan", Some("van der"), 2014),
            mk("alembert", "Alembert", "Jean", Some("d'"), 2010),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation collapse="citation-number">
                <sort><key variable="citation-label"/></sort>
                <layout prefix="[" suffix="]" delimiter=", ">
                  <text variable="citation-number"/>
                </layout>
              </citation>
              <bibliography>
                <layout><text variable="citation-number"/> <names variable="author"><name name-as-sort-order="all"/></names></layout>
              </bibliography>
            </style>"#,
        );
        db.init_clusters(vec![(
            ClusterId::new(1),
            ClusterNumber::InText(1),
            vec![Cite::basic("berg"), Cite::basic("alembert")],
        )]);
        db.set_clusters_ordered(Arc::new(vec![ClusterId::new(1)]));
        let sorted = db.sorted_refs();
        let ids: Vec<&str> = sorted.0.iter().map(|a| a.as_ref()).collect();
        assert_eq!(ids, vec!["alembert", "berg"]);
        assert_eq!(db.built_cluster(ClusterId::new(1)).as_str(), "[1, 2]");
    }

    #[test]
    fn phase9_empty_independent_month_day_date_does_not_sort_before_earlier_year() {
        // Reproduces `journal-of-zoo-and-wildlife-medicine` & `journal-of-applied-animal-science`:
        // `<date variable="issued"><date-part name="month"/><date-part name="day"/></date>` on a
        // year-only legislation date (2018) must not emit a zero-year sentinel sorting before 2001.
        let mut db = MockProcessor::new();
        let mut case_ref = Reference::empty("case".into(), CslType::LegalCase);
        case_ref.ordinary.insert(Variable::Title, "Smith v Jones".into());
        case_ref
            .date
            .insert(DateVariable::Issued, DateOrRange::Single(citeproc_io::Date::new(2001, 0, 0)));
        let mut stat_ref = Reference::empty("stat".into(), CslType::Legislation);
        stat_ref
            .ordinary
            .insert(Variable::Title, "Data Protection Act 2018".into());
        stat_ref
            .date
            .insert(DateVariable::Issued, DateOrRange::Single(citeproc_io::Date::new(2018, 0, 0)));
        db.insert_references(vec![stat_ref, case_ref]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <macro name="author">
                <names variable="author"><name/></names>
              </macro>
              <macro name="date">
                <choose>
                  <if type="bill legislation" match="any">
                    <group delimiter=", ">
                      <date variable="issued" delimiter=" ">
                        <date-part name="month" form="short"/>
                        <date-part name="day"/>
                      </date>
                      <date variable="issued">
                        <date-part name="year"/>
                      </date>
                    </group>
                  </if>
                  <else>
                    <date variable="issued"><date-part name="year"/></date>
                  </else>
                </choose>
              </macro>
              <citation><layout><text variable="title"/></layout></citation>
              <bibliography>
                <sort>
                  <key macro="author"/>
                  <key macro="date"/>
                </sort>
                <layout><text variable="title"/></layout>
              </bibliography>
            </style>"#,
        );
        cite_all(&mut db, &["stat", "case"]);
        let sorted = db.sorted_refs();
        let ids: Vec<&str> = sorted.0.iter().map(|a| a.as_ref()).collect();
        assert_eq!(ids, vec!["case", "stat"]);
    }

    #[test]
    fn count_sort_key_appends_zero_for_each_empty_names_element() {
        // Reproduces styles-repo `lethaia` (and the other palaeontology styles sharing its
        // `<key macro="author-count"/>`). citeproc-js keys the editors-only book as "0"+"2"
        // and the items without names as "0"+"0", so the book sorts after them although its
        // year is earlier: "2001 / 2009 / 2018 / 2015".
        let mut db = MockProcessor::new();
        let dated = |id: &str, ty: CslType, title: &str, year: i32| {
            let mut r = Reference::empty(id.into(), ty);
            r.ordinary.insert(Variable::Title, title.into());
            r.date.insert(
                DateVariable::Issued,
                DateOrRange::Single(citeproc_io::Date::new(year, 0, 0)),
            );
            r
        };
        let mut book = dated("book", CslType::Book, "Principles", 2015);
        book.name.insert(
            NameVariable::Editor,
            vec![
                person_with_ndp("Feldman", "Ruth", None),
                person_with_ndp("Osei", "Daniel", None),
            ],
        );
        db.insert_references(vec![
            book,
            dated("stat", CslType::Legislation, "Data Protection Act 2018", 2018),
            dated("case", CslType::LegalCase, "Smith v Jones", 2001),
            dated("film", CslType::MotionPicture, "The Long Night", 2009),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <macro name="author">
                <names variable="author">
                  <name name-as-sort-order="all"/>
                </names>
              </macro>
              <macro name="author-count">
                <names variable="author">
                  <name form="count"/>
                  <substitute>
                    <names variable="editor"/>
                  </substitute>
                </names>
              </macro>
              <macro name="year-date">
                <date variable="issued"><date-part name="year"/></date>
              </macro>
              <citation><layout><text variable="title"/></layout></citation>
              <bibliography>
                <sort>
                  <key macro="author" names-min="1" names-use-first="1"/>
                  <key macro="author-count"/>
                  <key macro="year-date"/>
                </sort>
                <layout><text variable="title"/></layout>
              </bibliography>
            </style>"#,
        );
        cite_all(&mut db, &["book", "stat", "case", "film"]);
        let sorted = db.sorted_refs();
        let ids: Vec<&str> = sorted.0.iter().map(|a| a.as_ref()).collect();
        assert_eq!(ids, vec!["case", "film", "stat", "book"]);
    }

    #[test]
    fn grouped_sort_orders_undated_cite_as_text_undefined_against_date_keys() {
        // `aerosol-science-and-technology`, `animal`, `dosis-farmaseuttinen-aikakauskirja`,
        // `antiquites-africaines`, ...: with `collapse` citeproc-js sorts by authorstring and then
        // by the string `"" + thiskey + i` (citeproc_commonjs.js:7254-7264). The undated cite has
        // no key (`undefined`), so its key 0 is the text "undefined1", which sorts after the
        // digits of a date: first under `sort="descending"`, last under ascending.
        let render = |direction: &str| {
            let mut db = MockProcessor::new();
            let institution = |id: &str, name: &str, year: Option<i32>| {
                let mut r = Reference::empty(id.into(), CslType::Book);
                r.name.insert(
                    NameVariable::Author,
                    vec![Name::Person(PersonName {
                        family: Some(name.into()),
                        is_latin_cyrillic: true,
                        is_literal: true,
                        ..Default::default()
                    })],
                );
                if let Some(year) = year {
                    r.date.insert(
                        DateVariable::Issued,
                        DateOrRange::Single(citeproc_io::Date::new(year, 0, 0)),
                    );
                }
                r
            };
            db.insert_references(vec![
                institution("who", "World Health Organization", Some(2020)),
                institution("nci", "National Cancer Institute", None),
            ]);
            db.set_style_text(
                &r#"<?xml version="1.0" encoding="utf-8"?>
                <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
                  <macro name="author">
                    <names variable="author"><name/></names>
                  </macro>
                  <macro name="issued">
                    <choose>
                      <if variable="issued">
                        <date variable="issued"><date-part name="year"/></date>
                      </if>
                      <else>
                        <text term="no date" form="short"/>
                      </else>
                    </choose>
                  </macro>
                  <citation collapse="year">
                    <sort>
                      <key macro="issued" sort="DIRECTION"/>
                      <key macro="author"/>
                    </sort>
                    <layout prefix="(" suffix=")" delimiter="; ">
                      <group delimiter=" ">
                        <text macro="author"/>
                        <text macro="issued"/>
                      </group>
                    </layout>
                  </citation>
                </style>"#
                    .replace("DIRECTION", direction),
            );
            cite_all(&mut db, &["who", "nci"]);
            db.built_cluster(ClusterId::new(1)).to_string()
        };
        assert_eq!(
            render("descending"),
            "(National Cancer Institute n.d.; World Health Organization 2020)"
        );
        assert_eq!(
            render("ascending"),
            "(World Health Organization 2020; National Cancer Institute n.d.)"
        );
    }

    /// citeproc-js writes a date part that is not in the `<date>`'s date-parts as zeros
    /// (`CSL.dateAsSortKey`, citeproc_commonjs.js:18955-18973), so a `date-parts="year"` key ties
    /// with the year-only date of an item that sorts by the full-date macro. Pinned to the
    /// `apa-cv` bibliography job: citeproc-js lists the 2018 legislation before the 2018 patent.
    #[test]
    fn date_parts_year_sort_key_ties_with_a_full_date_key_of_a_year_only_date() {
        let mut db = MockProcessor::new();
        let mut patent = Reference::empty("pat".into(), CslType::Book);
        patent.ordinary.insert(Variable::Title, "Method".into());
        patent.date.insert(
            DateVariable::Issued,
            DateOrRange::Single(citeproc_io::Date::new(2018, 11, 13)),
        );
        let mut statute = Reference::empty("stat".into(), CslType::Legislation);
        statute.ordinary.insert(Variable::Title, "Data".into());
        statute.date.insert(
            DateVariable::Issued,
            DateOrRange::Single(citeproc_io::Date::new(2018, 0, 0)),
        );
        db.insert_references(vec![patent, statute]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <macro name="date-sort">
                <choose>
                  <if type="book">
                    <date date-parts="year" form="numeric" variable="issued"/>
                  </if>
                  <else>
                    <date variable="issued">
                      <date-part name="year"/>
                      <date-part name="month" form="numeric-leading-zeros"/>
                      <date-part name="day" form="numeric-leading-zeros"/>
                    </date>
                  </else>
                </choose>
              </macro>
              <citation><layout><text variable="title"/></layout></citation>
              <bibliography>
                <sort>
                  <key macro="date-sort"/>
                  <key variable="title"/>
                </sort>
                <layout><text variable="title"/></layout>
              </bibliography>
            </style>"#,
        );
        cite_all(&mut db, &["pat", "stat"]);
        let sorted = db.sorted_refs();
        let ids: Vec<&str> = sorted.0.iter().map(|a| a.as_ref()).collect();
        assert_eq!(ids, vec!["stat", "pat"]);
    }

    /// citeproc-js builds a date sort key from year, month and day only, so a date with a season
    /// sorts as its bare year (`CSL.dateAsSortKey`, citeproc_commonjs.js:18948-18973). Pinned to
    /// the `service-medical-de-l-assurance-maladie` bibliography job: with
    /// `<key variable="issued" sort="descending"/>` the "Summer 2021" article comes after the
    /// dated 2021 items.
    #[test]
    fn date_with_a_season_sorts_as_year_only() {
        let mut db = MockProcessor::new();
        let dated = |id: &str, title: &str, month: u32, day: u32| {
            let mut r = Reference::empty(id.into(), CslType::Book);
            r.ordinary.insert(Variable::Title, title.into());
            r.date.insert(
                DateVariable::Issued,
                DateOrRange::Single(citeproc_io::Date::new(2021, month, day)),
            );
            r
        };
        // Season 2 is stored as month 14.
        db.insert_references(vec![
            dated("season", "Hughes", 14, 0),
            dated("conf", "Lee", 9, 0),
            dated("es", "Gomez", 4, 12),
        ]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation><layout><text variable="title"/></layout></citation>
              <bibliography>
                <sort><key variable="issued" sort="descending"/></sort>
                <layout><text variable="title"/></layout>
              </bibliography>
            </style>"#,
        );
        cite_all(&mut db, &["season", "conf", "es"]);
        let sorted = db.sorted_refs();
        let ids: Vec<&str> = sorted.0.iter().map(|a| a.as_ref()).collect();
        assert_eq!(ids, vec!["conf", "es", "season"]);
    }

    #[test]
    fn sort_number_variable_with_text_value_sorts_case_insensitively() {
        // citeproc-js `CSL.Util.padding` only pads values that contain digits; `Beta`, `alpha`
        // and `Gamma` stay text and are compared with the text collator, so `alpha` < `Beta` <
        // `Gamma` (a code-point comparison would put `alpha` last).
        let mut db = MockProcessor::new();
        let mk = |id: &str, volume: &str| {
            let mut r = Reference::empty(id.into(), CslType::Book);
            r.ordinary.insert(Variable::Title, id.into());
            r.number
                .insert(NumberVariable::Volume, citeproc_io::NumberLike::Str(volume.into()));
            r
        };
        db.insert_references(vec![mk("n0", "Beta"), mk("n1", "alpha"), mk("n2", "Gamma")]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation><layout><text variable="title"/></layout></citation>
              <bibliography>
                <sort><key variable="volume"/></sort>
                <layout><text variable="title"/></layout>
              </bibliography>
            </style>"#,
        );
        cite_all(&mut db, &["n0", "n1", "n2"]);
        let sorted = db.sorted_refs();
        let ids: Vec<&str> = sorted.0.iter().map(|a| a.as_ref()).collect();
        assert_eq!(ids, vec!["n1", "n0", "n2"]);
    }

    #[test]
    fn sort_number_variable_with_digits_is_numeric() {
        let mut db = MockProcessor::new();
        let mk = |id: &str, volume: &str| {
            let mut r = Reference::empty(id.into(), CslType::Book);
            r.ordinary.insert(Variable::Title, id.into());
            r.number
                .insert(NumberVariable::Volume, citeproc_io::NumberLike::Str(volume.into()));
            r
        };
        db.insert_references(vec![mk("a", "10"), mk("b", "2"), mk("c", "100"), mk("d", "9")]);
        db.set_style_text(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
              <citation><layout><text variable="title"/></layout></citation>
              <bibliography>
                <sort><key variable="volume"/></sort>
                <layout><text variable="title"/></layout>
              </bibliography>
            </style>"#,
        );
        cite_all(&mut db, &["a", "b", "c", "d"]);
        let sorted = db.sorted_refs();
        let ids: Vec<&str> = sorted.0.iter().map(|a| a.as_ref()).collect();
        assert_eq!(ids, vec!["b", "d", "a", "c"]);
    }

    #[test]
    fn sort_demoted_particle_empty_secondary_key_sorts_first() {
        // `Berg, Mike` has no particle, `de Berg, Zed` has one. With the particle demoted the
        // family names tie and the empty particle key sorts before `de`, so Mike comes first
        // (citeproc-js and the spec). The given name only breaks later ties.
        let mut db = MockProcessor::new();
        let mk = |id: &str, given: &str, ndp: Option<&str>| {
            let mut r = Reference::empty(id.into(), CslType::Book);
            r.ordinary.insert(Variable::Title, id.into());
            r.name
                .insert(NameVariable::Author, vec![person_with_ndp("Berg", given, ndp)]);
            r
        };
        db.insert_references(vec![mk("zed", "Zed", Some("de")), mk("mike", "Mike", None)]);
        for mode in ["sort-only", "display-and-sort"] {
            db.set_style_text(&format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
            <style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0"
                   demote-non-dropping-particle="{}">
              <citation><layout><text variable="title"/></layout></citation>
              <bibliography>
                <sort><key variable="author"/></sort>
                <layout><text variable="title"/></layout>
              </bibliography>
            </style>"#,
                mode
            ));
            cite_all(&mut db, &["zed", "mike"]);
            let sorted = db.sorted_refs();
            let ids: Vec<&str> = sorted.0.iter().map(|a| a.as_ref()).collect();
            assert_eq!(ids, vec!["mike", "zed"], "{}", mode);
        }
    }
}
