// Regenerates expected.json: the exact bibliography output of citeproc-js for items.json, in
// html, text and rtf, for every style under styles/ and display/.
//
//   bun generate-expected.ts <path to citeproc_commonjs.js> <path to locales-en-US.xml>
//
// The citeproc-js used is recorded in expected.json ("citeprocJs").
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const [citeprocPath, localePath] = process.argv.slice(2);
if (!citeprocPath || !localePath) throw new Error("usage: bun generate-expected.ts <citeproc_commonjs.js> <locales-en-US.xml>");
const CSL = (await import(pathToFileURL(resolve(citeprocPath)).href)).default;
const dir = dirname(resolve(import.meta.path));
const items: { id: string }[] = JSON.parse(readFileSync(join(dir, "items.json"), "utf8"));
const locale = readFileSync(localePath, "utf8");
const byId = new Map(items.map((i) => [i.id, i]));

const out: Record<string, unknown> = { citeprocJs: CSL.PROCESSOR_VERSION };
for (const group of ["styles", "display"]) {
	const styles: Record<string, Record<string, unknown>> = {};
	for (const file of readdirSync(join(dir, group)).filter((f) => f.endsWith(".csl")).sort()) {
		const xml = readFileSync(join(dir, group, file), "utf8");
		const perFormat: Record<string, unknown> = {};
		for (const fmt of ["html", "text", "rtf"]) {
			const sys = { retrieveLocale: () => locale, retrieveItem: (id: string) => byId.get(id) };
			const engine = new CSL.Engine(sys, xml, "en-US", false);
			engine.setOutputFormat(fmt);
			engine.updateItems(items.map((i) => i.id));
			const [params, entries] = engine.makeBibliography();
			perFormat[fmt] = { bibstart: params.bibstart, bibend: params.bibend, entries };
		}
		styles[file.slice(0, -4)] = perFormat;
	}
	out[group] = styles;
}
writeFileSync(join(dir, "expected.json"), JSON.stringify(out, null, 1) + "\n");
