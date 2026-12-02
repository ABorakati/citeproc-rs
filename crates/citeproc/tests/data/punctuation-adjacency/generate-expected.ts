// Regenerates expected.json: the exact html output of citeproc-js for every case in cases.txt, as a
// citation and as a bibliography entry of item.json.
//
//   bun generate-expected.ts <path to citeproc_commonjs.js> <path to locales-en-US.xml> [case folder]
//
// The case folder is a sibling of this script's folder (default: this folder, `punctuation-adjacency`),
// e.g. `../literal-names`. The citeproc-js used is recorded in expected.json ("citeprocJs").
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const [citeprocPath, localePath, caseFolder = "."] = process.argv.slice(2);
if (!citeprocPath || !localePath) throw new Error("usage: bun generate-expected.ts <citeproc_commonjs.js> <locales-en-US.xml> [case folder]");
const CSL = (await import(pathToFileURL(resolve(citeprocPath)).href)).default;
const dir = resolve(dirname(resolve(import.meta.path)), caseFolder);
const item = JSON.parse(readFileSync(join(dir, "item.json"), "utf8"));
const locale = readFileSync(localePath, "utf8");
const oneLine = (s: string) => s.trim().replace(/\s*\r?\n\s*/g, " ");

const out: Record<string, unknown> = { citeprocJs: CSL.PROCESSOR_VERSION };
const cases = readFileSync(join(dir, "cases.txt"), "utf8")
	.split("\n")
	.filter((l) => l.trim() && !l.startsWith("#"));
for (const line of cases) {
	// A fourth field `author-only` makes the cite an author-only one (the bibliography is unaffected).
	const [name, body, attrs = "", mode = ""] = line.split("|||");
	// The same template as `style_xml` in the Rust test.
	const xml = `<?xml version="1.0" encoding="utf-8"?><style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0"><info><title>t</title><id>t</id><updated>2020-01-01T00:00:00+00:00</updated></info><citation><layout ${attrs}>${body}</layout></citation><bibliography><layout ${attrs}>${body}</layout></bibliography></style>`;
	const engine = () => {
		const sys = { retrieveLocale: () => locale, retrieveItem: () => structuredClone(item) };
		const e = new CSL.Engine(sys, xml, "en-US", false);
		e.setOutputFormat("html");
		e.updateItems([item.id]);
		return e;
	};
	const cite = engine().processCitationCluster(
		{ citationID: "c1", citationItems: [{ id: item.id, ...(mode === "author-only" ? { "author-only": true } : {}) }], properties: { noteIndex: 0 } },
		[],
		[],
	);
	const bib = engine().makeBibliography();
	out[name] = { citation: oneLine(cite[1][0][1]), bibliography: bib[1].map(oneLine).join("\n") };
}
writeFileSync(join(dir, "expected.json"), JSON.stringify(out, null, 1) + "\n");
