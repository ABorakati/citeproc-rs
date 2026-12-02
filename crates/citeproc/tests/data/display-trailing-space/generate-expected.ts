// Regenerates cases.json: the exact bibliography entries of citeproc-js (html, text and rtf) for
// small styles whose last display div ends in 0, 1, 2 or 3 spaces, in every arrangement that
// decides where citeproc-js's `upward()` (CSL.Output.Queue.adjust) leaves those spaces: leaf
// suffix, group suffix, layout suffix, decorated and undecorated parents, nested display groups.
// The styles are defined here; the Rust test (`display_trailing_space_tests.rs`) reads cases.json.
//
// A case with "gap": true has two or more spaces in a row inside one affix (`suffix="x  "`,
// `suffix="  "`). citeproc-rs writes such a run differently from citeproc-js even where no div is
// involved (it reads an affix of only spaces as one space, and writes a pair of spaces inside one
// text as a no-break space plus a space), which is a separate difference from the trailing-space
// rule, so the Rust test checks those cases in a separate, ignored test. A trailing run of
// several spaces made of single-space affixes (leaf, group and layout suffix) is a main case.
//
//   bun generate-expected.ts <path to citeproc_commonjs.js> <path to locales-en-US.xml>
//
// The citeproc-js used is recorded in cases.json ("citeprocJs").
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const [citeprocPath, localePath] = process.argv.slice(2);
if (!citeprocPath || !localePath) throw new Error("usage: bun generate-expected.ts <citeproc_commonjs.js> <locales-en-US.xml>");
const CSL = (await import(pathToFileURL(resolve(citeprocPath)).href)).default;
const dir = dirname(resolve(import.meta.path));
const locale = readFileSync(localePath, "utf8");

const wrap = (layoutSuffix: string, body: string) => `<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0" default-locale="en-US">
  <info><title>t</title><id>http://example.org/t</id><updated>2020-01-01T00:00:00+00:00</updated></info>
  <citation><layout><text variable="title"/></layout></citation>
  <bibliography><layout suffix="${layoutSuffix}">${body}</layout></bibliography>
</style>`;

const item = { id: "i", type: "book", title: "T", publisher: "P", "container-title": "C" };
const modes = ["block", "indent", "left-margin", "right-inline"];

// suffixes ending in 0, 1, 2 and 3 spaces; the ones made only of spaces, but 2 or more, are gaps
const leafSuffixes = ["", " ", "x ", "x  ", "x   "];
const gapSuffixes = ["  ", "   "];
const label = (s: string) => `[${s}]`;

const cases: { name: string; layoutSuffix: string; body: string; gap: boolean }[] = [];
const add = (name: string, layoutSuffix: string, body: string, gap = false) =>
  cases.push({ name, layoutSuffix, body, gap: gap || /  /.test(layoutSuffix) || /(prefix|suffix)="[^"]*  [^"]*"/.test(body) });

for (const mode of modes) {
  // the only div, with the leaf suffix, and layout suffixes with and without spaces
  for (const ls of ["", ".", " ", ". ", ".  "]) {
    for (const s of leafSuffixes) {
      add(`${mode}/leaf${label(s)}/layout${label(ls)}`, ls, `<group display="${mode}"><text variable="title" suffix="${s}"/></group>`);
    }
  }
  for (const s of gapSuffixes) {
    add(`${mode}/leaf${label(s)}/layout[]`, "", `<group display="${mode}"><text variable="title" suffix="${s}"/></group>`, true);
    add(`${mode}/leaf${label(s)}/layout[.]`, ".", `<group display="${mode}"><text variable="title" suffix="${s}"/></group>`, true);
  }
  add(`${mode}/leaf[ ]/layout[  ]`, "  ", `<group display="${mode}"><text variable="title" suffix=" "/></group>`, true);
  // the display group's own suffix, with and without a leaf suffix below it
  for (const g of [" ", "x ", "x  "]) {
    for (const s of ["", " ", "x ", "x  "]) {
      add(`${mode}/groupsuffix${label(g)}/leaf${label(s)}`, "", `<group display="${mode}" suffix="${g}"><text variable="title" suffix="${s}"/></group>`);
    }
  }
  for (const s of ["", " ", "  "]) {
    add(`${mode}/groupsuffix[  ]/leaf${label(s)}`, "", `<group display="${mode}" suffix="  "><text variable="title" suffix="${s}"/></group>`, true);
  }
  add(`${mode}/groupsuffix[ ]/leaf[  ]`, "", `<group display="${mode}" suffix=" "><text variable="title" suffix="  "/></group>`, true);
  // the display group is first, a second div follows (the space of the first div is not trailing)
  add(`${mode}/not-last`, ".", `<group display="${mode}"><text variable="title" suffix=" "/></group><group display="right-inline"><text variable="publisher"/></group>`);
  // a decorated leaf: its suffix is outside the decoration
  for (const s of [" ", "x ", "x  "]) {
    add(`${mode}/italic-leaf${label(s)}`, ".", `<group display="${mode}"><text variable="title" font-style="italic" suffix="${s}"/></group>`);
  }
  // a decorated parent between the leaf and the div: the space cannot leave the decoration
  add(`${mode}/italic-group-leaf1`, ".", `<group display="${mode}"><group font-style="italic"><text variable="title" suffix=" "/></group></group>`);
  add(`${mode}/italic-group-suffix1`, ".", `<group display="${mode}"><group font-style="italic" suffix=" "><text variable="title"/></group></group>`);
  add(`${mode}/italic-group-suffix1-leaf1`, ".", `<group display="${mode}"><group font-style="italic" suffix=" "><text variable="title" suffix=" "/></group></group>`);
  // the display group itself is decorated
  add(`${mode}/decorated-display-leaf1`, ".", `<group display="${mode}" font-style="italic"><text variable="title" suffix=" "/></group>`);
  add(`${mode}/decorated-display-suffix1`, ".", `<group display="${mode}" font-style="italic" suffix=" "><text variable="title"/></group>`);
  add(`${mode}/decorated-display-suffix1-no-layout`, "", `<group display="${mode}" font-style="italic" suffix=" "><text variable="title"/></group>`);
  // undecorated groups between the leaf and the div
  for (const s of [" ", "x ", "x  "]) {
    add(`${mode}/plain-group-leaf${label(s)}`, ".", `<group display="${mode}"><group><text variable="title" suffix="${s}"/></group></group>`);
    add(`${mode}/plain-group-leaf${label(s)}/no-layout`, "", `<group display="${mode}"><group><text variable="title" suffix="${s}"/></group></group>`);
  }
  add(`${mode}/plain-group-suffix1`, ".", `<group display="${mode}"><group suffix=" "><text variable="title"/></group></group>`);
  add(`${mode}/plain-group-suffix1/no-layout`, "", `<group display="${mode}"><group suffix=" "><text variable="title"/></group></group>`);
  add(`${mode}/plain-group-suffix1-leaf1`, ".", `<group display="${mode}"><group suffix=" "><text variable="title" suffix=" "/></group></group>`);
  add(`${mode}/two-leaves`, ".", `<group display="${mode}"><text variable="title" suffix=" "/><text variable="publisher" suffix=" "/></group>`);
  add(`${mode}/two-leaves/no-layout`, "", `<group display="${mode}"><text variable="title" suffix=" "/><text variable="publisher" suffix=" "/></group>`);
  add(`${mode}/delimiter`, ".", `<group display="${mode}" delimiter=" "><text variable="title"/><text variable="publisher" suffix=" "/></group>`);
  // the last leaf is empty, so the space of the one before it is the last one
  add(`${mode}/leaf-then-empty`, ".", `<group display="${mode}"><text variable="title" suffix=" "/><text variable="volume" suffix=" "/></group>`);
  add(`${mode}/leaf-then-empty/no-layout`, "", `<group display="${mode}"><text variable="title" suffix=" "/><text variable="volume" suffix=" "/></group>`);
  // a trailing run of spaces from four different single-space suffixes
  for (const ls of [" ", ". ", ""]) {
    add(`${mode}/four-levels/layout${label(ls)}`, ls, `<group display="${mode}" suffix=" "><group suffix=" "><text variable="title" suffix=" "/></group></group>`);
    add(`${mode}/four-levels-two-leaves/layout${label(ls)}`, ls, `<group display="${mode}" suffix=" "><group suffix=" "><text variable="title" suffix=" "/><text variable="publisher" suffix=" "/></group></group>`);
  }
}
// nested display groups
for (const outer of modes) {
  for (const inner of modes) {
    for (const s of ["", " ", "x ", "x  "]) {
      add(`nested/${outer}>${inner}/leaf${label(s)}`, ".", `<group display="${outer}"><group display="${inner}"><text variable="title" suffix="${s}"/></group></group>`);
      add(`nested/${outer}>${inner}/leaf${label(s)}/no-layout`, "", `<group display="${outer}"><group display="${inner}"><text variable="title" suffix="${s}"/></group></group>`);
    }
    add(`nested/${outer}>${inner}/inner-suffix1`, ".", `<group display="${outer}"><group display="${inner}" suffix=" "><text variable="title"/></group></group>`);
    add(`nested/${outer}>${inner}/outer-suffix1`, ".", `<group display="${outer}" suffix=" "><group display="${inner}"><text variable="title"/></group></group>`);
    add(`nested/${outer}>${inner}/both-suffix1`, ".", `<group display="${outer}" suffix=" "><group display="${inner}" suffix=" "><text variable="title"/></group></group>`);
    add(`nested/${outer}>${inner}/two-inner`, ".", `<group display="${outer}"><group display="${inner}"><text variable="title" suffix=" "/></group><group display="${inner}"><text variable="publisher" suffix=" "/></group></group>`);
  }
}
// no display group at all: the trailing space stays in the entry
for (const ls of ["", ".", " ", ". "]) {
  for (const s of ["", " ", "x ", "x  "]) {
    add(`plain/leaf${label(s)}/layout${label(ls)}`, ls, `<text variable="title" suffix="${s}"/>`);
  }
  add(`plain/italic-group/layout${label(ls)}`, ls, `<group font-style="italic"><text variable="title" suffix=" "/></group>`);
}

const formats = ["html", "text", "rtf"];
const out = cases.map((c) => {
  const style = wrap(c.layoutSuffix, c.body);
  const entries: Record<string, string[]> = {};
  for (const fmt of formats) {
    const sys = { retrieveLocale: () => locale, retrieveItem: () => item };
    const engine = new CSL.Engine(sys, style, "en-US", false);
    engine.setOutputFormat(fmt);
    engine.updateItems([item.id]);
    const bib = engine.makeBibliography();
    entries[fmt] = bib ? bib[1] : [];
  }
  return { name: c.name, gap: c.gap, style, entries };
});

writeFileSync(join(dir, "cases.json"), JSON.stringify({ citeprocJs: CSL.PROCESSOR_VERSION, item, cases: out }, null, 1) + "\n");
console.log(out.length, "cases,", out.filter((c) => c.gap).length, "gaps");
