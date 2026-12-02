// Regenerates cases.json: the exact HTML bibliography entries of citeproc-js for small styles
// whose display groups start with a space (`prefix=" "`), in every position a display div can
// take. The styles are defined here; the Rust test (`display_leading_space_tests.rs`) reads
// cases.json only.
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

const wrap = (body: string) => `<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0" default-locale="en-US">
  <info><title>t</title><id>http://example.org/t</id><updated>2020-01-01T00:00:00+00:00</updated></info>
  <citation><layout><text variable="title"/></layout></citation>
  <bibliography><layout suffix=".">${body}</layout></bibliography>
</style>`;

const styles: Record<string, string> = {
  // block, left-margin and right-inline groups, each starting with a space
  "block-left-right": wrap(
    `<group display="block"><text variable="title" prefix=" "/></group>` +
    `<group display="left-margin"><text variable="publisher" prefix=" "/></group>` +
    `<group display="right-inline"><text variable="container-title" prefix=" "/></group>`,
  ),
  "indent-left": wrap(
    `<group display="indent"><text variable="title" prefix=" "/></group>` +
    `<group display="left-margin"><text variable="publisher" prefix=" "/></group>`,
  ),
  // the space sits on a text inside a group inside the display group
  nested: wrap(
    `<group display="left-margin"><group><text variable="publisher" prefix=" "/></group></group>` +
    `<group display="right-inline"><text variable="container-title"/></group>`,
  ),
  // the space sits outside the font-variant, as in the CSL test bugreports_SmallCapsEscape
  "small-caps": wrap(
    `<group display="block"><text variable="title"/></group>` +
    `<group display="left-margin"><text variable="publisher" prefix=" " font-variant="small-caps"/></group>` +
    `<group display="right-inline"><text variable="container-title"/></group>`,
  ),
  // the display group has a prefix of its own, so the space stays behind it
  "prefixed-group": wrap(
    `<group display="block"><text variable="title"/></group>` +
    `<group display="left-margin" prefix="["><text variable="publisher" prefix=" "/></group>` +
    `<group display="right-inline"><text variable="container-title"/></group>`,
  ),
};

const items: Record<string, Record<string, string>> = {
  all: { id: "all", type: "book", title: "T", publisher: "P", "container-title": "C" },
  "no-block": { id: "no-block", type: "book", publisher: "P", "container-title": "C" },
  "only-right": { id: "only-right", type: "book", "container-title": "C" },
};

const cases: [string, string][] = [
  ["block-left-right", "all"],
  ["block-left-right", "no-block"],
  ["block-left-right", "only-right"],
  ["indent-left", "all"],
  ["indent-left", "no-block"],
  ["nested", "all"],
  ["nested", "no-block"],
  ["nested", "only-right"],
  ["small-caps", "all"],
  ["small-caps", "no-block"],
  ["prefixed-group", "all"],
  ["prefixed-group", "no-block"],
];

const out = cases.map(([style, item]) => {
  const it = items[item];
  const sys = { retrieveLocale: () => locale, retrieveItem: () => it };
  const engine = new CSL.Engine(sys, styles[style], "en-US", false);
  engine.setOutputFormat("html");
  engine.updateItems([it.id]);
  const [, entries] = engine.makeBibliography();
  return { name: `${style}/${item}`, style: styles[style], item: it, entries };
});

writeFileSync(join(dir, "cases.json"), JSON.stringify({ citeprocJs: CSL.PROCESSOR_VERSION, cases: out }, null, 1) + "\n");
