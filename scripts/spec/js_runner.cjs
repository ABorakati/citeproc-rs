// Runs CSL jobs through citeproc-js. Reads JSONL jobs on stdin, writes JSONL results on stdout.
// The job and result format is the same as `citeproc-parity` (crates/parity/src/main.rs), and the
// driver mirrors the CiteprocJsRunner in scripts/diff_fuzz.ts.
//
// Usage: node scripts/spec/js_runner.cjs /path/to/citeproc_commonjs.js /path/to/locales-dir
"use strict";
const fs = require("fs");
const path = require("path");
const readline = require("readline");

const [cslPath, localesDir] = process.argv.slice(2);
const CSL = require(path.resolve(cslPath));
const CLUSTER_ITEM_KEYS = ["locator", "label", "prefix", "suffix", "suppress-author", "author-only"];
const PRIMARY = {
  en: "en-US", de: "de-DE", fr: "fr-FR", es: "es-ES", it: "it-IT", nl: "nl-NL", pt: "pt-PT",
  ja: "ja-JP", zh: "zh-CN", ru: "ru-RU", pl: "pl-PL", sv: "sv-SE", da: "da-DK", tr: "tr-TR",
  ar: "ar", he: "he-IL", th: "th-TH", hi: "hi-IN", ko: "ko-KR",
};
const localeCache = new Map();

function loadLocale(lang) {
  if (localeCache.has(lang)) return localeCache.get(lang);
  const cands = [`locales-${lang}.xml`];
  const mapped = PRIMARY[String(lang).toLowerCase()];
  if (mapped) cands.push(`locales-${mapped}.xml`);
  cands.push("locales-en-US.xml");
  for (const c of cands) {
    const p = path.join(localesDir, c);
    if (fs.existsSync(p)) {
      const xml = fs.readFileSync(p, "utf8");
      localeCache.set(lang, xml);
      return xml;
    }
  }
  throw new Error(`No locale XML for ${lang}`);
}

const oneLine = (s) => String(s ?? "").trim().replace(/\s*\r?\n\s*/g, " ");

function processClusters(engine, clusters) {
  const pre = [];
  const latest = new Map();
  for (const c of clusters) {
    const cluster = {
      citationID: c.id,
      citationItems: (c.items || []).map((it) => {
        const o = { id: it.id };
        for (const k of CLUSTER_ITEM_KEYS) if (it[k] !== undefined) o[k] = it[k];
        return o;
      }),
      properties: { noteIndex: c.noteIndex || 0 },
    };
    const ordered = [...pre.map((p) => p[0]), c.id];
    const res = engine.processCitationCluster(cluster, pre.slice(), []);
    for (const u of Array.isArray(res && res[1]) ? res[1] : []) {
      if (!Array.isArray(u)) continue;
      const [index, text, id] = u;
      const key = id !== undefined ? id : ordered[index];
      if (key !== undefined) latest.set(key, String(text));
    }
    pre.push([c.id, c.noteIndex || 0]);
  }
  return clusters.map((c) => oneLine(latest.get(c.id) ?? ""));
}

function runJob(job) {
  const t0 = Date.now();
  try {
    const items = new Map((job.items || []).map((it) => [it.id, JSON.parse(JSON.stringify(it))]));
    const sys = {
      retrieveLocale: loadLocale,
      retrieveItem: (id) => {
        if (!items.has(id)) throw new Error(`unknown item ${id}`);
        return items.get(id);
      },
    };
    const engine = new CSL.Engine(sys, job.style, job.locale || "en-US", false);
    engine.setOutputFormat(job.format || "html");
    const allIds = (job.items || []).map((it) => it.id);
    const clusters = job.clusters || [];
    let output;
    if (job.mode === "citation") {
      engine.updateItems(allIds);
      output = processClusters(engine, clusters).join("\n");
    } else {
      if (clusters.length > 0) processClusters(engine, clusters);
      if (job.uncited) engine.updateUncitedItems(job.uncited);
      else if (clusters.length === 0) engine.updateItems(allIds);
      const bib = engine.makeBibliography();
      output = bib && Array.isArray(bib[1]) ? bib[1].map(oneLine).join("\n") : "";
    }
    return { id: job.id, ok: true, output, ms: Date.now() - t0 };
  } catch (e) {
    return { id: job.id, ok: false, error: e && e.message ? e.message : String(e), ms: Date.now() - t0 };
  }
}

const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  process.stdout.write(JSON.stringify(runJob(JSON.parse(line))) + "\n");
});
