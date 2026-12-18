// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2018 Corporation for Digital Scholarship

//! Engine benchmarks through the public `Processor` API.
//!
//! Each style (author-date `apa`, numeric `ieee`, note `aglc`) is loaded with `N` references and
//! `N` clusters, then measured on:
//!
//! * `cold`: build the processor, insert everything, and render every cluster and the
//!   bibliography (`batched_updates`).
//! * `warm_edit_reference`: change one reference in the middle of the document, then
//!   `batched_updates` (changed clusters and bibliography entries).
//! * `warm_edit_cluster`: change the suffix of one cite, then `batched_updates`.
//! * `warm_insert_remove_cluster`: insert a cluster in the middle, re-order, `batched_updates`,
//!   then remove it again, so every iteration starts from the same document.
//!
//! Run with `cargo bench -p citeproc --bench some` (`-- warm_edit` to select). `N` is 150, as in
//! the README tables; set `CITEPROC_BENCH_N` to change it.

#[cfg(feature = "jemalloc")]
use jemallocator::Jemalloc;
#[cfg(feature = "jemalloc")]
#[global_allocator]
static A: Jemalloc = Jemalloc;

#[cfg(all(not(feature = "jemalloc"), not(target_arch = "wasm32")))]
#[global_allocator]
static A: rusty_alloc_api::RustyAlloc = rusty_alloc_api::RustyAlloc;

#[cfg(all(not(feature = "jemalloc"), target_arch = "wasm32"))]
#[global_allocator]
static A: std::alloc::System = std::alloc::System;

#[macro_use]
extern crate criterion;

use criterion::{black_box, BatchSize, Criterion};
use std::sync::Arc;

use citeproc::prelude::*;
use citeproc_io::{Date, DateOrRange, Name, NumberLike, PersonName};
use csl::{CslType, DateVariable, NameVariable, NumberVariable, Variable};

static APA: &str = include_str!("./data/apa.csl");
static IEEE: &str = include_str!("./data/ieee.csl");
static AGLC: &str = include_str!("./data/australian-guide-to-legal-citation.csl");

const STYLES: [(&str, &str, bool); 3] = [("apa", APA, false), ("ieee", IEEE, false), ("aglc", AGLC, true)];

fn n_items() -> usize {
    std::env::var("CITEPROC_BENCH_N")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(150)
}

fn fetcher() -> Arc<dyn LocaleFetcher> {
    Arc::new(citeproc_db::PredefinedLocales::bundled_en_us())
}

const FAMILIES: [&str; 12] = [
    "Okafor", "Lindqvist", "Marchetti", "Tanaka", "Haddad", "Novak", "Pereira", "Ito", "Bianchi",
    "Svensson", "Adeyemi", "Kowalski",
];
const GIVENS: [&str; 8] = [
    "Ada", "Tunde", "Chiara", "Kenji", "Lorenzo", "Ingrid", "Samir", "Maria",
];

fn person(family: &str, given: &str) -> Name {
    Name::Person(PersonName {
        family: Some(family.into()),
        given: Some(given.into()),
        is_latin_cyrillic: true,
        ..Default::default()
    })
}

/// A journal article with 1-4 authors. Several items share a first author and year, so author-date
/// styles have to disambiguate (year suffixes, given names) and numeric styles do not.
fn reference(i: usize, title_variant: u32) -> Reference {
    let mut r = Reference::empty(format!("item{}", i).into(), CslType::ArticleJournal);
    let authors = (0..1 + i % 4)
        .map(|k| {
            person(
                FAMILIES[(i / 2 + k * 5) % FAMILIES.len()],
                GIVENS[(i + k * 3) % GIVENS.len()],
            )
        })
        .collect();
    r.name.insert(NameVariable::Author, authors);
    r.ordinary.insert(
        Variable::Title,
        format!("Outcomes of study {} after intervention {}", i, title_variant),
    );
    r.ordinary.insert(
        Variable::ContainerTitle,
        format!("Journal of Clinical Studies {}", i % 7),
    );
    r.number
        .insert(NumberVariable::Volume, NumberLike::Num((10 + i % 40) as u32));
    r.number
        .insert(NumberVariable::Issue, NumberLike::Num((1 + i % 12) as u32));
    r.number.insert(
        NumberVariable::Page,
        NumberLike::Str(format!("{}-{}", 100 + i, 110 + i).into()),
    );
    r.date.insert(
        DateVariable::Issued,
        DateOrRange::Single(Date::new(2000 + (i / 3 % 20) as i32, 0, 0)),
    );
    r
}

/// Cluster `i` cites reference `i`; every fifth one also cites the previous item, so grouping,
/// collapsing and ibid / subsequent positions all do some work.
fn cluster(i: usize, suffix: &'static str) -> Cluster {
    let mut first = Cite::basic(format!("item{}", i));
    if !suffix.is_empty() {
        first.suffix = Some(suffix.into());
    }
    let mut cites = vec![first];
    if i % 5 == 4 {
        cites.push(Cite::basic(format!("item{}", i - 1)));
    }
    Cluster {
        id: ClusterId::new(i as u32 + 1),
        cites,
        mode: None,
    }
}

fn positions(n: usize, note: bool) -> Vec<ClusterPosition> {
    (0..n)
        .map(|i| {
            let id = ClusterId::new(i as u32 + 1);
            if note {
                ClusterPosition::note(id, i as u32 + 1)
            } else {
                ClusterPosition::in_text(id)
            }
        })
        .collect()
}

fn new_processor(style: &str) -> Processor {
    Processor::new(InitOptions {
        style,
        fetcher: Some(fetcher()),
        test_mode: true,
        ..Default::default()
    })
    .expect("style parses")
}

fn load(proc: &mut Processor, n: usize, note: bool) {
    proc.reset_references((0..n).map(|i| reference(i, 0)).collect());
    proc.init_clusters((0..n).map(|i| cluster(i, "")).collect());
    proc.set_cluster_order(&positions(n, note)).unwrap();
}

/// A processor that has already rendered everything once, like a document that is open.
fn warm_processor(style: &str, n: usize, note: bool) -> Processor {
    let mut proc = new_processor(style);
    load(&mut proc, n, note);
    let first = proc.batched_updates();
    // Guard against benchmarking an empty render.
    assert_eq!(first.clusters.len(), n);
    assert_eq!(
        first
            .bibliography
            .as_ref()
            .map(|b| b.updated_entries.len())
            .unwrap_or(0),
        n
    );
    proc
}

fn bench_cold(c: &mut Criterion) {
    let n = n_items();
    let mut group = c.benchmark_group("cold");
    group.sample_size(10);
    for &(name, style, note) in STYLES.iter() {
        group.bench_function(name, |b| {
            b.iter(|| {
                let mut proc = new_processor(style);
                load(&mut proc, n, note);
                black_box(proc.batched_updates())
            })
        });
    }
    group.finish();
}

fn bench_warm_edit_reference(c: &mut Criterion) {
    let n = n_items();
    let mid = n / 2;
    let mut group = c.benchmark_group("warm_edit_reference");
    for &(name, style, note) in STYLES.iter() {
        let mut proc = warm_processor(style, n, note);
        let mut variant = 0u32;
        // The edit must really change the output, or this would measure a no-op.
        proc.insert_reference(reference(mid, 1));
        let probe = proc.batched_updates();
        assert!(
            probe
                .bibliography
                .map_or(false, |b| !b.updated_entries.is_empty()),
            "{}: editing a title must change a bibliography entry",
            name
        );
        group.bench_function(name, |b| {
            b.iter(|| {
                variant += 1;
                proc.insert_reference(reference(mid, variant));
                black_box(proc.batched_updates())
            })
        });
    }
    group.finish();
}

fn bench_warm_edit_cluster(c: &mut Criterion) {
    let n = n_items();
    let mid = n / 2;
    let mut group = c.benchmark_group("warm_edit_cluster");
    for &(name, style, note) in STYLES.iter() {
        let mut proc = warm_processor(style, n, note);
        let mut flip = false;
        proc.insert_cluster(cluster(mid, " (see also)"));
        let probe = proc.batched_updates();
        assert!(
            !probe.clusters.is_empty(),
            "{}: editing a cite must change its cluster",
            name
        );
        group.bench_function(name, |b| {
            b.iter(|| {
                flip = !flip;
                proc.insert_cluster(cluster(mid, if flip { "" } else { " (see also)" }));
                black_box(proc.batched_updates())
            })
        });
    }
    group.finish();
}

fn bench_warm_insert_remove_cluster(c: &mut Criterion) {
    let n = n_items();
    let mid = n / 2;
    let mut group = c.benchmark_group("warm_insert_remove_cluster");
    for &(name, style, note) in STYLES.iter() {
        let mut proc = warm_processor(style, n, note);
        let base = positions(n, note);
        // A new cluster in the middle citing a reference that is already in the document.
        let extra_id = ClusterId::new(n as u32 + 1000);
        let extra = Cluster {
            id: extra_id,
            cites: vec![Cite::basic(format!("item{}", mid / 2))],
            mode: None,
        };
        let mut with_extra = base.clone();
        let at = mid;
        with_extra.insert(
            at,
            if note {
                ClusterPosition::note(extra_id, at as u32 + 1)
            } else {
                ClusterPosition::in_text(extra_id)
            },
        );
        if note {
            for (k, p) in with_extra.iter_mut().enumerate() {
                *p = ClusterPosition::note(p.id.unwrap(), k as u32 + 1);
            }
        }
        group.bench_function(name, |b| {
            b.iter_batched(
                || (),
                |_| {
                    proc.insert_cluster(extra.clone());
                    proc.set_cluster_order(&with_extra).unwrap();
                    let inserted = proc.batched_updates();
                    proc.remove_cluster(extra_id);
                    proc.set_cluster_order(&base).unwrap();
                    let removed = proc.batched_updates();
                    black_box((inserted, removed))
                },
                BatchSize::PerIteration,
            )
        });
    }
    group.finish();
}

criterion_group! {
    name = benches;
    config = Criterion::default().sample_size(30);
    targets = bench_cold, bench_warm_edit_reference, bench_warm_edit_cluster,
        bench_warm_insert_remove_cluster
}
criterion_main!(benches);
