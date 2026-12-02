// Regenerates cases.json: for each case below, the exact citation output of citeproc-js for a
// one-style, one-item-per-cluster document, so the French-orthography spacing of
// `CSL.Output.Queue.prototype.append` (citeproc_commonjs.js:5295) and the guillemet quote handling
// of `CSL.Util.FlipFlopper` (:21287-21304) are pinned against the real thing.
//
//   bun generate-expected.ts <path to citeproc_commonjs.js> <dir with locales-*.xml>
//
// The citeproc-js used is recorded in cases.json ("citeprocJs").
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const [citeprocPath, localesDir] = process.argv.slice(2);
if (!citeprocPath || !localesDir) throw new Error("usage: bun generate-expected.ts <citeproc_commonjs.js> <locales dir>");
// The citeproc-js file is chosen at run time, so it cannot be a static import.
const CSL = (await import(pathToFileURL(resolve(citeprocPath)).href)).default;
const dir = dirname(fileURLToPath(import.meta.url));

const NBSP = "\u00a0";
const styleOf = (defaultLocale: string | null, layout: string, macros = "") =>
	`<style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0"${defaultLocale ? ` default-locale="${defaultLocale}"` : ""}><info><id>x</id><title>x</title><updated>2020-01-01T00:00:00+00:00</updated></info>${macros}<citation><layout>${layout}</layout></citation></style>`;

type Cite = { id: string; prefix?: string; suffix?: string; locator?: string; label?: string };
type Case = { name: string; locale: string; style: string; items: Record<string, unknown>[]; cites: Cite[] };
const cases: Case[] = [];
const one = (name: string, locale: string, style: string, item: Record<string, unknown>, cite: Partial<Cite> = {}) =>
	cases.push({ name, locale, style, items: [item], cites: [{ id: String(item.id), ...cite }] });

// Field values with French typography, in every locale setting.
const titles: Record<string, string> = {
	ascii_guillemets: "His « Anonymous » Life",
	nbsp_guillemets: `Son «${NBSP}Anonyme${NBSP}» Vie`,
	tight_guillemets: "Son «Anonyme» Vie",
	punctuation: "Titre : sous-titre ; autre ? oui ! fin",
	double_spaces: "A  :  B  ;  C",
	hanging_open: "« Ouvert seulement",
	hanging_close: "Fermé seulement »",
	nested_guillemets: "« a « b » c »",
	straight_quotes: `Le "titre" de l'œuvre`,
	markup: "<i>« Italique »</i> : suite",
};
const bodies: Record<string, string> = {
	plain: `<text variable="title"/>`,
	quotes: `<text variable="title" quotes="true"/>`,
	uppercase: `<text variable="title" text-case="uppercase"/>`,
};
const settings: [string, string | null, string][] = [
	["en-US", null, "en-US"],
	["fr-FR", "fr-FR", "en-US"],
	["fr-FR-job", null, "fr-FR"],
	["de-DE", "de-DE", "en-US"],
];
for (const [sname, styleLocale, jobLocale] of settings) {
	for (const [bname, body] of Object.entries(bodies)) {
		for (const [tname, title] of Object.entries(titles)) {
			one(`${sname}|${bname}|${tname}`, jobLocale, styleOf(styleLocale, body), { id: "i", type: "book", title });
		}
	}
}

// Other places citeproc-js appends text: it applies the replace to names, a date literal, a text
// value, terms and cite prefix and suffix.
const person = (n: Record<string, string>) => ({ id: "i", type: "book", title: "T", author: [n] });
one("names|family", "fr-FR", styleOf("fr-FR", `<names variable="author"><name/></names>`), person({ family: "Dupont : fils", given: "Jean" }));
one("names|given", "fr-FR", styleOf("fr-FR", `<names variable="author"><name/></names>`), person({ family: "Dupont", given: "Jean ; Pierre" }));
one("names|suffix", "fr-FR", styleOf("fr-FR", `<names variable="author"><name/></names>`), person({ family: "Dupont", given: "Jean", suffix: "Jr ?" }));
one("names|literal", "fr-FR", styleOf("fr-FR", `<names variable="author"><name/></names>`), person({ literal: "Éditions : Gallimard" }));
one("names|literal_guillemets", "en-US", styleOf(null, `<names variable="author"><name/></names>`), person({ literal: "« Collectif »" }));
one(
	"names|et-al",
	"fr-FR",
	styleOf("fr-FR", `<names variable="editor"><name et-al-min="2" et-al-use-first="1"/></names>`),
	{ id: "i", type: "book", title: "T", editor: [{ family: "X : A", given: "Y" }, { family: "Z", given: "W" }] },
);
// The sort separator is a delimiter: citeproc-js does not touch it.
one("names|sort-separator", "en-US", styleOf(null, `<names variable="author"><name name-as-sort-order="all" sort-separator=" : "/></names>`), person({ family: "Dupont", given: "Jean" }));
one("date|literal", "fr-FR", styleOf("fr-FR", `<date variable="issued" form="numeric"/>`), { id: "i", type: "book", title: "T", issued: { literal: "été : 2020 ; suite ?" } });
one("date|parts-with-suffixes", "fr-FR", styleOf("fr-FR", `<date variable="issued"><date-part name="day" suffix=" : "/><date-part name="month" suffix=" ; "/><date-part name="year"/></date>`), { id: "i", type: "book", title: "T", issued: { "date-parts": [[2020, 5, 3]] } });
one("value", "fr-FR", styleOf("fr-FR", `<text value="a : b ; c ? d ! « e » f"/>`), { id: "i", type: "book", title: "T" });
one("term", "fr-FR", styleOf("fr-FR", `<text term="open-quote"/><text term="et-al"/><text term="close-quote"/>`), { id: "i", type: "book", title: "T" });
one("macro", "fr-FR", styleOf("fr-FR", `<text macro="m" prefix=" : "/>`, `<macro name="m"><text variable="title"/></macro>`), { id: "i", type: "book", title: "Titre : sous-titre" });
const book = { id: "i", type: "book", title: "Titre" };
one("cite|colon", "fr-FR", styleOf("fr-FR", `<text variable="title"/>`), book, { prefix: "voir : ", suffix: " ; fin ?" });
one("cite|guillemets", "en-US", styleOf(null, `<text variable="title"/>`), book, { prefix: "« voir », ", suffix: " « fin »" });
one("cite|nbsp-guillemets", "fr-FR", styleOf("fr-FR", `<text variable="title"/>`), book, { suffix: ` «${NBSP}fin${NBSP}»` });

// Affixes and delimiters are not appended text: citeproc-js leaves them alone.
const container = { id: "i", type: "book", title: "Titre : sous-titre", "container-title": "Journal ; X" };
one("affixes-and-delimiter", "fr-FR", styleOf("fr-FR", `<group delimiter=" : " prefix=" ( " suffix=" ) "><text variable="title"/><text variable="container-title" prefix="« " suffix=" » ?"/></group>`), container);
one("quotes-and-affixes", "fr-FR", styleOf("fr-FR", `<text variable="title" quotes="true" prefix=" « " suffix=" » "/>`), container);

// Numbers are rendered as blobs, which skip the replace, whichever element shows them.
for (const v of ["volume", "issue", "edition", "page", "number"]) {
	const item = { id: "i", type: "book", title: "T", [v]: "3 : 4 ? 6 ! 7" };
	one(`number|${v}|text`, "fr-FR", styleOf("fr-FR", `<text variable="${v}"/>`), item);
	one(`number|${v}|number`, "fr-FR", styleOf("fr-FR", `<number variable="${v}"/>`), item);
}

const localeCache = new Map<string, string>();
const retrieveLocale = (lang: string) => {
	const hit = localeCache.get(lang);
	if (hit !== undefined) return hit;
	for (const l of [lang, "en-US"]) {
		const p = join(localesDir, `locales-${l}.xml`);
		if (existsSync(p)) {
			const xml = readFileSync(p, "utf8");
			localeCache.set(lang, xml);
			return xml;
		}
	}
	throw new Error(`no locale for ${lang}`);
};

const out = cases.map((c) => {
	const byId = new Map(c.items.map((i) => [String(i.id), structuredClone(i)]));
	const sys = { retrieveLocale, retrieveItem: (id: string) => byId.get(id) };
	const engine = new CSL.Engine(sys, c.style, c.locale, false);
	engine.setOutputFormat("html");
	engine.updateItems([...byId.keys()]);
	const cluster = {
		citationID: "c1",
		citationItems: c.cites.map((x) => ({ ...x })),
		properties: { noteIndex: 1 },
	};
	const [, updates] = engine.processCitationCluster(cluster, [], []);
	return { ...c, expected: String(updates[0][1]).trim() };
});
writeFileSync(join(dir, "cases.json"), JSON.stringify({ citeprocJs: CSL.PROCESSOR_VERSION, cases: out }, null, 1) + "\n");
console.log(`${out.length} cases`);
