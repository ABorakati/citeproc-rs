// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2018 Corporation for Digital Scholarship

//! Test suite for the Web and headless browsers.
//!
//! Note: `crates/wasm` is a legacy JS/WASM wrapper crate excluded from the root
//! Cargo workspace (its manifest pins legacy `wasm-bindgen 0.2.70` / `serde-serialize`
//! dependencies). Core `citeproc` `wasm32-unknown-unknown` compatibility is checked
//! continuously in `.github/workflows/ci.yml`.

#![cfg(target_arch = "wasm32")]

extern crate wasm_bindgen_test;
use wasm_bindgen::JsValue;
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

const MINIMAL_STYLE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info>
    <title>Minimal Test Style</title>
    <id>http://example.org/styles/minimal-wasm-test</id>
    <updated>2026-01-01T00:00:00+00:00</updated>
  </info>
  <citation>
    <layout prefix="(" suffix=")" delimiter="; ">
      <group delimiter=", ">
        <names variable="author"><name form="short"/></names>
        <date variable="issued"><date-part name="year"/></date>
      </group>
    </layout>
  </citation>
</style>"#;

#[wasm_bindgen_test]
fn parse_style_metadata_returns_title_and_id() {
    let meta = wasm::parseStyleMetadata(MINIMAL_STYLE).expect("style metadata should parse");
    let val: serde_json::Value = JsValue::from(meta)
        .into_serde()
        .expect("metadata should deserialize");
    assert_eq!(val["title"], "Minimal Test Style");
    assert_eq!(val["id"], "http://example.org/styles/minimal-wasm-test");
}

#[wasm_bindgen_test]
fn driver_renders_citation_cluster() {
    let opts = JsValue::from_serde(&serde_json::json!({
        "style": MINIMAL_STYLE,
        "format": "plain"
    }))
    .expect("options should serialize");
    let driver = wasm::Driver::new(opts.into()).expect("Driver::new should succeed");

    let refr = JsValue::from_serde(&serde_json::json!({
        "id": "item-1",
        "type": "article-journal",
        "author": [{ "family": "Smith", "given": "Alice" }],
        "issued": { "date-parts": [[2024]] }
    }))
    .expect("reference should serialize");
    driver
        .insert_reference(refr.into())
        .expect("insertReference should succeed");

    let cluster = JsValue::from_serde(&serde_json::json!({
        "id": "c1",
        "cites": [{ "id": "item-1" }]
    }))
    .expect("cluster should serialize");
    driver
        .insert_cluster(cluster.into())
        .expect("insertCluster should succeed");

    let pos = JsValue::from_serde(&serde_json::json!({ "id": "c1" }))
        .expect("cluster position should serialize");
    driver
        .set_cluster_order(vec![pos].into_boxed_slice())
        .expect("setClusterOrder should succeed");

    let built = driver
        .built_cluster("c1")
        .expect("builtCluster should return rendered citation");
    assert_eq!(built, "(Smith, 2024)");
}
