use crate::db::{with_bib_context, with_cite_context};
use crate::prelude::*;
use citeproc_db::{ClusterData, ClusterId, ClusterNumber};
use citeproc_io::{ClusterMode, DateOrRange};
use csl::{style::*, terms::*, variables::*, Atom};
use fnv::FnvHashMap;
use std::sync::Arc;

use citeproc_unicode::{CollationOptions, CollationStrength, LocaleCollator};

fn make_collator(lang: &str) -> LocaleCollator {
    LocaleCollator::with_options(
        lang,
        CollationOptions {
            numeric: true,
            ignore_punctuation: true,
            strength: CollationStrength::Secondary,
        },
    )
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
    let cited_keys = db.cited_keys();
    let disamb_participants = db.disamb_participants();
    let mut preordered = Vec::with_capacity(all.len());

    // Put all the cited refs in
    let mut i = 1;
    for id in cited_keys.iter() {
        if !citation_numbers.contains_key(id) {
            preordered.push(id.clone());
            citation_numbers.insert(id.clone(), BibNumber::Cited(i as u32));
            i += 1;
        }
    }
    // "The rest" ie the uncited items
    for id in disamb_participants.difference(&cited_keys) {
        if !citation_numbers.contains_key(id) {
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
        let collator = make_collator(&sort_lang(db));
        let mut keyed: Vec<(Atom, Option<Demoting>)> = preordered
            .into_iter()
            .map(|a| {
                let a_cnum = citation_numbers
                    .get(&a)
                    .expect("must have an citation_number entry for every bibliography item")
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
                        Some(ctx_sort_items(
                            db,
                            CiteOrBib::Bibliography,
                            &mut a_ctx,
                            a_cnum,
                            sort,
                            max_cnum,
                        ))
                    },
                    |_, _, _| None,
                );
                log::debug!("(Bibliography) sort items for {:?}: {:?}", a_cnum, demoting);
                if let Some(Demoting {
                    fake_cnum: Some(_), ..
                }) = &demoting
                {
                    reverse = true;
                }
                (a, demoting)
            })
            .collect();
        keyed.sort_by(|(_, ka), (_, kb)| compare_opt_demoting(ka.as_ref(), kb.as_ref(), &collator));
        keyed.into_iter().map(|(a, _)| a).collect()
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
        // Order of operations: bib gets sorted first, so cites can be sorted by
        // citation-number.
        let sorted_refs_arc = db.sorted_refs();
        let (_keys, citation_numbers_by_id) = &*sorted_refs_arc;
        let mut cites = db.cluster_cites(id);
        let style = db.style();
        let max_cnum = citation_numbers_by_id.len() as u32;
        if let Some(sort) = style.citation.sort.as_ref() {
            let collator = make_collator(&sort_lang(db));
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
            let mut keyed: Vec<(CiteId, Option<Demoting>)> = (*cites)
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
                                )
                            },
                        );
                        log::debug!("sort items for {:?}: {:?}", a_cnum, demoting);
                        demoting
                    });
                    (a, key)
                })
                .collect();
            // Match citeproc-js `Comparifier.compareCompositeKeys` (registry.js:708-718):
            // `compareCompositeKeys(a, b)` invokes `compareKeys(a[1], b[1])` where `a[1]` is the
            // cite item object whose `.seq` is `undefined`. Equal citation sort keys therefore
            // compare Equal, and stable sorting preserves citation input order.
            keyed.sort_by(|(_, ka), (_, kb)| {
                compare_opt_demoting(ka.as_ref(), kb.as_ref(), &collator)
            });
            let neu: Vec<CiteId> = keyed.into_iter().map(|(id, _)| id).collect();
            cites = Arc::new(neu);
        }
        ClusterData { id, number, cites }
    })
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
    let key_collator = make_collator(&lang);
    // citeproc-js `getSortCompare` (sort.js:9-13) uses `ignorePunctuation: true, numeric: true`
    // for authorstring comparison (e.g. `disambiguate_ByCiteIncremental2`).
    let author_collator = LocaleCollator::new(&lang);
    let plain_fmt = Markup::plain();

    let dir0 = sort.keys[0].direction;
    let is_desc0 = dir0 == Some(SortDirection::Descending);

    struct Entry {
        orig_idx: usize,
        authorstring: SmartString,
        demoting: Option<Demoting>,
        anchor_step1_idx: usize,
        step1_pos: usize,
    }

    let mut entries: Vec<Entry> = irs
        .iter()
        .enumerate()
        .map(|(orig_idx, cite_in_cluster)| {
            let tree = cite_in_cluster.gen4.tree_ref();
            let authorstring = tree
                .first_names_block()
                .and_then(|node| tree.with_node(node).flatten(&plain_fmt, None))
                .map(|flat| plain_fmt.output(flat, false))
                .unwrap_or_default();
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
                            )
                        },
                    )
                });
            Entry {
                orig_idx,
                authorstring,
                demoting,
                anchor_step1_idx: 0,
                step1_pos: 0,
            }
        })
        .collect();

    // Pass 1: stably sort by [authorstring (dir0), ...citation sort keys]
    entries.sort_by(|a, b| {
        let auth_ord = author_collator.compare(&a.authorstring, &b.authorstring);
        let auth_ord = if is_desc0 {
            auth_ord.reverse()
        } else {
            auth_ord
        };
        auth_ord.then_with(|| {
            compare_opt_demoting(a.demoting.as_ref(), b.demoting.as_ref(), &key_collator)
        })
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
            (Some(ka), Some(kb)) => Demoting::cmp_item(ka, kb, &key_collator),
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
            .then_with(|| {
                compare_opt_demoting(ea.demoting.as_ref(), eb.demoting.as_ref(), &key_collator)
            })
    });

    // Reorder `irs` in-place via indexed extraction
    let mut slots: Vec<Option<crate::cluster::CiteInCluster<Markup>>> =
        irs.drain(..).map(Some).collect();
    for idx in order {
        let orig = entries[idx].orig_idx;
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
#[derive(Debug, PartialEq, Eq)]
enum SortValue {
    Macro(Option<u32>, Option<NaturalCmp>),
    Cnum(Option<u32>),
    OrdinaryVariable(Option<SmartString>),
    Number(Option<citeproc_io::NumericValueOwned>),
    Names(Option<Vec<SmartString>>),
    Date(Option<DateOrRange>),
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
struct Demoting {
    fake_cnum: Option<u32>,
    items: Vec<SortItem>,
}

fn compare_opt_demoting(
    a: Option<&Demoting>,
    b: Option<&Demoting>,
    collator: &LocaleCollator,
) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(da), Some(db)) => da.cmp_with(db, collator),
    }
}

fn compare_date_or_range(a: &DateOrRange, b: &DateOrRange, collator: &LocaleCollator) -> Ordering {
    match (a, b) {
        (DateOrRange::Single(a), DateOrRange::Single(b)) => a.cmp(b),
        (DateOrRange::Single(a), DateOrRange::Range(b1, _b2)) => a.cmp(b1).then(Ordering::Less),
        (DateOrRange::Range(a1, _a2), DateOrRange::Single(b)) => a1.cmp(b).then(Ordering::Greater),
        (DateOrRange::Range(a1, a2), DateOrRange::Range(b1, b2)) => {
            a1.cmp(b1).then_with(|| a2.cmp(b2))
        }
        (DateOrRange::Literal { literal: a, .. }, DateOrRange::Literal { literal: b, .. }) => {
            let ea = encode_sort_spaces(a.as_str().into());
            let eb = encode_sort_spaces(b.as_str().into());
            collator.compare(&ea, &eb)
        }
        // Structured dates sort before literal date strings.
        (DateOrRange::Literal { .. }, _) => Ordering::Greater,
        (_, DateOrRange::Literal { .. }) => Ordering::Less,
    }
}

fn compare_name_lists(a: &[SmartString], b: &[SmartString], collator: &LocaleCollator) -> Ordering {
    for (x, y) in a.iter().zip(b.iter()) {
        let ord = collator.compare(x, y);
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

impl Demoting {
    fn cmp_item(aa: &SortItem, bb: &SortItem, collator: &LocaleCollator) -> Ordering {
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
                    compare_demoting_none_with(a.as_ref(), b.as_ref(), |x, y| {
                        x.cmp_with(y, collator)
                    })
                }
            }
            (OrdinaryVariable(a), OrdinaryVariable(b)) => {
                compare_demoting_none_with(a.as_ref(), b.as_ref(), |x, y| collator.compare(x, y))
            }
            (Number(a), Number(b)) => compare_demoting_none_with(a.as_ref(), b.as_ref(), |x, y| {
                x.partial_cmp(y).unwrap_or(Ordering::Equal)
            }),
            (Names(a), Names(b)) => compare_demoting_none_with(a.as_ref(), b.as_ref(), |x, y| {
                compare_name_lists(x, y, collator)
            }),
            (Date(a), Date(b)) => compare_demoting_none_with(a.as_ref(), b.as_ref(), |x, y| {
                compare_date_or_range(x, y, collator)
            }),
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

    fn cmp_with(&self, other: &Self, collator: &LocaleCollator) -> Ordering {
        debug_assert_eq!(self.items.len(), other.items.len());

        let mut ord = Ordering::Equal;
        for (aa, bb) in self.items.iter().zip(other.items.iter()) {
            ord = Self::cmp_item(aa, bb, collator);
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
) -> Demoting {
    let sort_string = |ctx: &mut CiteContext<Markup, Markup>,
                       macro_name: SmartString,
                       key: SortKey,
                       cnum: Option<u32>| {
        ctx.bib_number = cnum;
        if cite_or_bib == CiteOrBib::Bibliography {
            ctx.sort_key = Some(key);
            ctx_sort_string(db, ctx, macro_name)
        } else {
            ctx.sort_key = Some(key);
            ctx_sort_string(db, ctx, macro_name)
        }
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
    for key in sort.keys.iter() {
        let value = match key.sort_source {
            SortSource::Macro(ref macro_name) => {
                let a_string =
                    sort_string(a_ctx, macro_name.clone(), key.clone(), a_cnum.cited_only());
                let cnum = natural_sort::extract_citation_number(&a_string);
                let a_nat = NaturalCmp::new(encode_sort_spaces(a_string));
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
                    let got = a_ctx
                        .get_ordinary(v, VariableForm::default())
                        .map(strip_markup);
                    SortValue::OrdinaryVariable(got)
                }
                AnyVariable::Number(NumberVariable::CitationNumber) => {
                    SortValue::Cnum(fake_cnum.get().or(a_cnum.cited_only()))
                }
                AnyVariable::Number(v) => SortValue::Number(a_ctx.get_number(v).map(Into::into)),
                AnyVariable::Name(v) => {
                    let a_strings = crate::names::sort_strings_for_names(
                        db,
                        &a_ctx.reference,
                        v,
                        key,
                        cite_or_bib,
                    )
                    .map(|v| v.into_iter().map(encode_sort_spaces).collect());
                    SortValue::Names(a_strings)
                }
                AnyVariable::Date(v) => {
                    let a_date = a_ctx.reference.date.get(&v);
                    SortValue::Date(a_date.cloned())
                }
            },
            SortSource::CustomVariable(ref name) => {
                use citeproc_io::micro_html_to_string;
                let got = a_ctx
                    .reference
                    .custom(name.as_ref())
                    .filter(|v| !v.is_empty())
                    .map(|s| encode_sort_spaces(micro_html_to_string(s, &Default::default())));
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

/// A walker for producing sort strings. These are encoded with `natural_sort` components, so the
/// output is destined for comparing with the `NaturalCmp` wrapper.
///
/// The cite context has to produce text of a different format to usual, SortStringFormat.
/// This does some extra normalisation / irrelevant character removal, and does not have formatting
/// at all.
struct SortingWalker<'a, I: OutputFormat> {
    db: &'a dyn IrDatabase,
    /// the cite is in its original format, but the formatter is PlainText
    ctx: CiteContext<'a, SortStringFormat, I>,
    state: IrState,
    /// Use this for generating names and dates, and not creating a new one each time
    arena: IrArena<SortStringFormat>,
}

impl<'a, I: OutputFormat> SortingWalker<'a, I> {
    pub fn new<O: OutputFormat>(db: &'a dyn IrDatabase, ctx: &'a CiteContext<'a, O, I>) -> Self {
        let plain_ctx = ctx.change_format(SortStringFormat);
        SortingWalker {
            db,
            ctx: plain_ctx,
            state: Default::default(),
            arena: Default::default(),
        }
    }

    fn renderer(&'a self) -> Renderer<'a, SortStringFormat, I> {
        Renderer::gen(GenericContext::Cit(&self.ctx))
    }
}

impl<'a, O: OutputFormat> StyleWalker for SortingWalker<'a, O> {
    type Output = (SmartString, GroupVars);
    type Checker = CiteContext<'a, SortStringFormat, O>;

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
        for el in iter {
            let (child, gv) = self.element(el);
            gv_acc = gv_acc.neighbour(gv);
            output = match output {
                Some(ref mut s) => {
                    s.push_str(&child);
                    continue;
                }
                None => Some(child),
            }
        }
        let out = output.unwrap_or_default();
        let is_empty = out.is_empty();
        match fold_type {
            WalkerFoldType::Group(_g) => gv_acc.implicit_conditional(out, is_empty),
            _ => (out, gv_acc),
        }
    }

    fn text_value(&mut self, text: &TextElement, value: &SmartString) -> Self::Output {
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
        let renderer = self.renderer();
        let res = match svar {
            StandardVariable::Number(nvar) => self.ctx.get_number(nvar).map(|nval| {
                if nvar == NumberVariable::CitationNumber {
                    renderer.number_sort_string(nvar, NumericForm::Numeric, &nval)
                } else {
                    renderer.text_variable(text, svar, nval.verbatim())
                }
            }),
            StandardVariable::Ordinary(var) => self
                .ctx
                .get_ordinary(var, form)
                .map(|val| renderer.text_variable(text, svar, &val)),
        };
        let gv = GroupVars::rendered_if(res.is_some());
        (res.unwrap_or_default(), gv)
    }

    fn text_custom_variable(
        &mut self,
        text: &TextElement,
        name: &Atom,
        _form: VariableForm,
    ) -> Self::Output {
        let renderer = self.renderer();
        let res = self
            .ctx
            .reference
            .custom(name.as_ref())
            .filter(|v| !v.is_empty())
            .map(|val| renderer.text_custom_variable(text, val));
        let gv = GroupVars::rendered_if(res.is_some());
        (res.unwrap_or_default(), gv)
    }

    // TODO: reinstate variable suppression
    fn number(&mut self, number: &NumberElement) -> Self::Output {
        let renderer = self.renderer();
        let var = number.variable;
        let content = self
            .ctx
            .get_number(var)
            .map(|val| renderer.number_sort_string(var, number.form, &val));
        let gv = GroupVars::rendered_if(content.is_some());
        (content.unwrap_or_default(), gv)
    }

    fn label(&mut self, label: &LabelElement) -> Self::Output {
        let renderer = self.renderer();
        let var = label.variable;
        let content = self
            .ctx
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
        let node =
            crate::names::intermediate(names, self.db, &mut self.state, &self.ctx, &mut self.arena);
        let tree = IrTreeRef::new(node, &self.arena);
        let gv = tree.get_node().unwrap().get().1;
        (tree.flatten(&self.ctx.format, None).unwrap_or_default(), gv)
    }

    // The spec is not functional. Specificlly, negative/BCE years won't work. So the year must be
    // interpreted as a number, and the rest can still be a string. Hence CmpDate below.
    //
    fn date(&mut self, date: &BodyDate) -> Self::Output {
        let node = date.intermediate(self.db, &mut self.state, &self.ctx, &mut self.arena);
        let tree = IrTreeRef::new(node, &self.arena);
        let gv = tree.get_node().unwrap().get().1;
        (tree.flatten(&self.ctx.format, None).unwrap_or_default(), gv)
    }

    fn text_macro(&mut self, text: &TextElement, name: &SmartString) -> Self::Output {
        let style = self.ctx.style;
        let macro_elements = match style.macros.get(name) {
            Some(els) => els,
            None => {
                log::warn!("undefined macro referenced in sort walker: {}", name);
                return self.default();
            }
        };

        self.state.push_macro(name);
        let ret = self.fold(macro_elements, WalkerFoldType::Macro(text));
        self.state.pop_macro(name);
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

    assert_eq!(
        sort_string_bibliography(
            &db,
            "ref_id".into(),
            "indep".into(),
            SortKey::macro_named("indep")
        ),
        Some(Arc::new(
            "title\u{e000}P0000002000_01/P0000000000_00\u{e001}".into()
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
            "\u{e000}P0000002000_/P0000000000_\u{e001}".into()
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
            "\u{e000}P0000002000_/P0000000000_\u{e001}".into()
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
            "\u{e000}P0000002000_/P0000000000_\u{e001}".into()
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
            "d&#x27;Alembert, J."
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
    fn compare_opt_demoting_places_none_after_some() {
        let collator = make_collator("en-US");
        let some = Demoting {
            fake_cnum: None,
            items: vec![],
        };
        assert_eq!(
            compare_opt_demoting(None, Some(&some), &collator),
            Ordering::Greater
        );
        assert_eq!(
            compare_opt_demoting(Some(&some), None, &collator),
            Ordering::Less
        );
        assert_eq!(compare_opt_demoting(None, None, &collator), Ordering::Equal);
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
}

