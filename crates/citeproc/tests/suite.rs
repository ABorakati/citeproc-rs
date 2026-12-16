// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2019 Corporation for Digital Scholarship

#[cfg(all(feature = "test-allocator-dlmalloc", not(windows)))]
#[global_allocator]
static A: dlmalloc::GlobalDlmalloc = dlmalloc::GlobalDlmalloc;

#[cfg(all(
    not(all(feature = "test-allocator-dlmalloc", not(windows))),
    all(feature = "test-allocator-rusty-alloc", not(target_arch = "wasm32"))
))]
#[global_allocator]
static A: rusty_alloc_api::RustyAlloc = rusty_alloc_api::RustyAlloc;

#[cfg(all(
    not(all(feature = "test-allocator-dlmalloc", not(windows))),
    not(all(feature = "test-allocator-rusty-alloc", not(target_arch = "wasm32")))
))]
#[global_allocator]
static A: std::alloc::System = std::alloc::System;

mod test_format;
use test_format::{humans::parse_human_test, yaml::parse_yaml_test};

use std::collections::HashSet;
use std::fs::{self, read_to_string};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Once};

fn manifest_data_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data")
}

fn ignore_file(file: &str) -> HashSet<String> {
    let mut m = HashSet::new();
    for name in file.lines() {
        if name.trim_start().starts_with('#') || name.trim().is_empty() {
            continue;
        }
        m.insert(name.to_string());
    }
    m
}

static IGNORES: LazyLock<HashSet<String>> = LazyLock::new(|| {
    let ignores = read_to_string(manifest_data_dir().join("ignore.txt")).unwrap();
    ignore_file(&ignores)
});

static SNAPSHOTS: LazyLock<HashSet<String>> = LazyLock::new(|| {
    let snapshot = include_str!("./data/snapshot.txt");
    ignore_file(snapshot)
});

fn is_ignore(path: &Path) -> bool {
    let fname = path.file_name().unwrap().to_string_lossy();
    IGNORES.contains(&fname.into_owned())
}

fn is_snapshot(path: &Path) -> bool {
    let fname = path.file_name().unwrap().to_string_lossy();
    SNAPSHOTS.contains(&fname.into_owned())
}

static INIT: Once = Once::new();
fn setup() {
    INIT.call_once(|| {
        let _ = env_logger::try_init();
    });
}

fn collect_files_with_ext(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if !dir.exists() {
        return out;
    }
    fn walk(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
        let entries = fs::read_dir(dir).unwrap_or_else(|e| {
            panic!(
                "failed to read test fixture directory {}: {}",
                dir.display(),
                e
            )
        });
        for entry in entries {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, ext, out);
            } else if path.extension().and_then(|s| s.to_str()) == Some(ext) {
                out.push(path);
            }
        }
    }
    walk(dir, ext, &mut out);
    out.sort();
    out
}

fn check_human_txt_fixture(path: &Path, csl_features: Option<csl::Features>) -> Option<String> {
    setup();
    let input = read_to_string(path).unwrap();
    let mut test_case = parse_human_test(&input, csl_features);
    if let Some(res) = test_case.execute() {
        let pass = res == test_case.result;
        if !pass && is_snapshot(path) {
            let name = path.file_name().unwrap().to_string_lossy();
            insta::assert_snapshot!(name.as_ref(), res);
        } else if !pass {
            return Some(format!(
                "=== {} ===\nACTUAL:\n{}\nEXPECTED:\n{}\n",
                path.file_name().unwrap().to_string_lossy(),
                res,
                test_case.result
            ));
        }
    }
    None
}

#[test]
fn csl_test_suite() {
    let dir = manifest_data_dir().join("test-suite/processor-tests/humans");
    let files: Vec<PathBuf> = collect_files_with_ext(&dir, "txt")
        .into_iter()
        .filter(|p| !is_ignore(p))
        .collect();
    if files.is_empty() {
        eprintln!(
            "skipping csl_test_suite: submodule directory {} is not populated",
            dir.display()
        );
        return;
    }
    let mut failures = Vec::new();
    for path in &files {
        if let Some(err) = check_human_txt_fixture(path, None) {
            failures.push(err);
        }
    }
    assert!(
        failures.is_empty(),
        "{} / {} csl_test_suite fixtures failed:\n{}",
        failures.len(),
        files.len(),
        failures.join("\n")
    );
}

#[test]
fn humans() {
    setup();
    let dir = manifest_data_dir().join("humans");
    let files: Vec<PathBuf> = collect_files_with_ext(&dir, "yml")
        .into_iter()
        .filter(|p| !is_ignore(p))
        .collect();
    assert!(
        files.len() >= 35,
        "expected at least 35 active YAML test fixtures in {}, found {}",
        dir.display(),
        files.len()
    );
    let mut failures = Vec::new();
    for path in &files {
        let input = read_to_string(path).unwrap();
        let mut test_case = parse_yaml_test(&input)
            .unwrap_or_else(|e| panic!("failed to parse {}: {}", path.display(), e));
        if let Some(res) = test_case.execute() {
            if res != test_case.result {
                failures.push(format!(
                    "=== {} ===\nACTUAL:\n{}\nEXPECTED:\n{}\n",
                    path.file_name().unwrap().to_string_lossy(),
                    res,
                    test_case.result
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} / {} YAML fixtures failed:\n{}",
        failures.len(),
        files.len(),
        failures.join("\n")
    );
}

#[test]
fn fixtures_local() {
    let dir = manifest_data_dir().join("fixtures-local");
    let files: Vec<PathBuf> = collect_files_with_ext(&dir, "txt")
        .into_iter()
        .filter(|p| !is_ignore(p))
        .collect();
    assert!(
        files.len() >= 16,
        "expected at least 16 active local fixtures in {}, found {}",
        dir.display(),
        files.len()
    );
    let mut failures = Vec::new();
    for path in &files {
        if let Some(err) = check_human_txt_fixture(
            path,
            Some(csl::Features {
                custom_intext: true,
                ..Default::default()
            }),
        ) {
            failures.push(err);
        }
    }
    assert!(
        failures.is_empty(),
        "{} / {} local fixtures failed:\n{}",
        failures.len(),
        files.len(),
        failures.join("\n")
    );
}
