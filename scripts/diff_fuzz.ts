#!/usr/bin/env bun
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

/**
 * Differential Fuzzer + Official CSL Styles Repository Parity Suite
 *
 * Compares `citeproc-rs` (`target/release/citeproc-parity`) directly against
 * live `citeproc-js` 2.4.63 across:
 *   1. Seeded adversarial differential fuzzing (`--mode fuzz --count 150 --seed 42`)
 *   2. Diverse independent styles sampled from `citation-style-language/styles`
 *      (`--mode styles-repo --count 100`)
 *   3. Combined execution (`--mode all`, default)
 *
 * Usage:
 *   bun scripts/diff_fuzz.ts --mode fuzz --count 150 --seed 42
 *   bun scripts/diff_fuzz.ts --mode styles-repo --count 100
 *   bun scripts/diff_fuzz.ts --mode all --timeout-ms 3000
 */

import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import type { Subprocess } from "bun";

// ---------------------------------------------------------------------------
// Types (Zinc JSONL Parity Contract)
// ---------------------------------------------------------------------------

export type CslItem = { id: string; type: string; [variable: string]: unknown };

export interface ClusterItem {
	id: string;
	locator?: string;
	label?: string;
	prefix?: string;
	suffix?: string;
	"suppress-author"?: boolean;
	"author-only"?: boolean;
}

export interface Cluster {
	id: string;
	noteIndex: number;
	items: ClusterItem[];
}

export interface Job {
	id: string;
	corpus: string;
	style: string;
	locale?: string;
	items: CslItem[];
	mode: "citation" | "bibliography";
	clusters?: Cluster[];
	uncited?: string[];
	format?: "html" | "text";
	tags?: string[];
}

export interface EngineResult {
	id: string;
	ok: boolean;
	output?: string;
	error?: string;
	ms: number;
	timedOut?: boolean;
	panicked?: boolean;
	crashed?: boolean;
}

interface StyleMeta {
	slug: string;
	filename: string;
	xml: string;
	defaultLocale: string;
	lang: string;
	styleClass: "in-text" | "note";
	citationFormat: string;
	fields: string[];
	title: string;
}

type DiffCategory =
	| "timeout"
	| "panic"
	| "crash"
	| "engine_error_rs"
	| "engine_error_js"
	| "html_markup_only"
	| "case_only"
	| "punctuation_spacing_only"
	| "sort_order_only"
	| "disambiguation"
	| "date_formatting"
	| "name_formatting"
	| "locator_affix"
	| "collapse_or_position"
	| "other_content";

interface DiffRecord {
	jobId: string;
	styleTag: string;
	mode: string;
	tags: string[];
	category: DiffCategory;
	jsOk: boolean;
	rsOk: boolean;
	jsError?: string;
	rsError?: string;
	jsOutput: string;
	rsOutput: string;
	jsNorm: string;
	rsNorm: string;
	firstDiffJsLine: string;
	firstDiffRsLine: string;
	jsMs: number;
	rsMs: number;
}

interface SuiteRunSummary {
	name: string;
	corpusPath: string;
	totalJobs: number;
	bothOk: number;
	agreeHtml: number;
	agreeText: number;
	differHtml: number;
	rsPanics: number;
	rsCrashes: number;
	rsTimeouts: number;
	rsErrors: number;
	jsErrors: number;
	agreementHtmlPct: number;
	agreementTextPct: number;
	jsTotalMs: number;
	rsTotalMs: number;
	jsMedianMs: number;
	rsMedianMs: number;
	rsP95Ms: number;
	categoryCounts: Record<string, number>;
	byTag: Map<string, { jobs: number; agree: number; differ: number; timeouts: number; errors: number; panics: number }>;
	diffs: DiffRecord[];
}

// ---------------------------------------------------------------------------
// CLI Arguments
// ---------------------------------------------------------------------------

interface CliOptions {
	mode: "fuzz" | "styles-repo" | "all";
	fuzzCount: number;
	stylesCount: number;
	seed: number;
	timeoutMs: number;
	binary: string;
	cacheDir: string;
	localesDir: string;
	citeprocJsPath: string;
	zincItemsPath: string;
	reportPath: string;
	generateOnly: boolean;
	noFetch: boolean;
	limit?: number;
}

const SCRIPT_DIR = dirname(Bun.main);
const REPO_ROOT = resolve(SCRIPT_DIR, "..");

function printHelp(): void {
	console.log(`Differential Fuzzer & Official CSL Styles Repository Parity Suite

Usage:
  bun scripts/diff_fuzz.ts [options]

Options:
  --mode <fuzz|styles-repo|all>  Execution mode (default: all)
  --count <N>                    Job count for fuzz (default: 150) or style count for styles-repo (default: 100)
  --fuzz-count <N>               Explicit fuzz job count (default: 150)
  --styles-count <N>             Explicit styles-repo style count (default: 100)
  --seed <N>                     Deterministic PRNG seed (default: 42)
  --timeout-ms <N>               Per-job timeout in ms for citeproc-parity (default: 3000)
  --binary <path>                Path to citeproc-parity binary (default: <repo>/target/release/citeproc-parity)
  --cache-dir <path>             Cache directory for corpora/styles/reports (default: /home/antigravity/refs/parity-cache)
  --locales-dir <path>           CSL locales directory (default: /home/antigravity/refs/csl-locales)
  --citeproc-js <path>           Path to citeproc_commonjs.js (default: /home/antigravity/refs/citeproc-js/citeproc_commonjs.js)
  --report <path>                Output markdown report path (default: <cache-dir>/reports/fuzz-and-styles-report.md)
  --generate-only                Only emit JSONL corpora without running engines
  --no-fetch                     Do not fetch from GitHub; use cached styles only
  --limit <N>                    Limit jobs executed per suite (debugging)
  --help                         Show this message
`);
}

function parseArgs(argv: string[]): CliOptions {
	const cacheDir = process.env.ZN_PARITY_CACHE ?? "/home/antigravity/refs/parity-cache";
	const opts: CliOptions = {
		mode: "all",
		fuzzCount: 150,
		stylesCount: 100,
		seed: 42,
		timeoutMs: 3000,
		binary: join(REPO_ROOT, "target", "release", "citeproc-parity"),
		cacheDir,
		localesDir: "/home/antigravity/refs/csl-locales",
		citeprocJsPath: "/home/antigravity/refs/citeproc-js/citeproc_commonjs.js",
		zincItemsPath: "/home/antigravity/refs/zinc/tools/csl-parity/corpus/zinc-items.json",
		reportPath: join(cacheDir, "reports", "fuzz-and-styles-report.md"),
		generateOnly: false,
		noFetch: false,
	};

	let genericCount: number | undefined;
	let customReport = false;

	for (let i = 0; i < argv.length; i++) {
		const flag = argv[i];
		const next = (): string => {
			const v = argv[++i];
			if (v === undefined) throw new Error(`${flag} requires a value`);
			return v;
		};
		switch (flag) {
			case "--help":
			case "-h":
				printHelp();
				process.exit(0);
			case "--mode": {
				const v = next();
				if (v !== "fuzz" && v !== "styles-repo" && v !== "all") {
					throw new Error(`Invalid --mode "${v}". Expected fuzz, styles-repo, or all.`);
				}
				opts.mode = v;
				break;
			}
			case "--count": {
				const n = Number(next());
				if (!Number.isInteger(n) || n < 1) throw new Error("--count must be a positive integer");
				genericCount = n;
				break;
			}
			case "--fuzz-count": {
				const n = Number(next());
				if (!Number.isInteger(n) || n < 1) throw new Error("--fuzz-count must be a positive integer");
				opts.fuzzCount = n;
				break;
			}
			case "--styles-count": {
				const n = Number(next());
				if (!Number.isInteger(n) || n < 1) throw new Error("--styles-count must be a positive integer");
				opts.stylesCount = n;
				break;
			}
			case "--seed": {
				const n = Number(next());
				if (!Number.isFinite(n)) throw new Error("--seed must be a number");
				opts.seed = n >>> 0;
				break;
			}
			case "--timeout-ms": {
				const n = Number(next());
				if (!Number.isFinite(n) || n < 100) throw new Error("--timeout-ms must be >= 100");
				opts.timeoutMs = Math.round(n);
				break;
			}
			case "--binary":
				opts.binary = resolve(next());
				break;
			case "--cache-dir":
				opts.cacheDir = resolve(next());
				if (!customReport) opts.reportPath = join(opts.cacheDir, "reports", "fuzz-and-styles-report.md");
				break;
			case "--locales-dir":
				opts.localesDir = resolve(next());
				break;
			case "--citeproc-js":
				opts.citeprocJsPath = resolve(next());
				break;
			case "--report":
				opts.reportPath = resolve(next());
				customReport = true;
				break;
			case "--generate-only":
				opts.generateOnly = true;
				break;
			case "--no-fetch":
				opts.noFetch = true;
				break;
			case "--limit": {
				const n = Number(next());
				if (!Number.isInteger(n) || n < 1) throw new Error("--limit must be a positive integer");
				opts.limit = n;
				break;
			}
			default:
				throw new Error(`Unknown flag: ${flag}`);
		}
	}

	if (genericCount !== undefined) {
		if (opts.mode === "fuzz") opts.fuzzCount = genericCount;
		else if (opts.mode === "styles-repo") opts.stylesCount = genericCount;
		else {
			opts.fuzzCount = genericCount;
			opts.stylesCount = genericCount;
		}
	}

	return opts;
}

// ---------------------------------------------------------------------------
// Deterministic PRNG (mulberry32)
// ---------------------------------------------------------------------------

class Rng {
	private state: number;

	constructor(seed: number) {
		this.state = seed >>> 0;
	}

	next(): number {
		let t = (this.state += 0x6d2b79f5);
		t = Math.imul(t ^ (t >>> 15), t | 1);
		t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
		return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
	}

	int(min: number, maxInclusive: number): number {
		return min + Math.floor(this.next() * (maxInclusive - min + 1));
	}

	bool(prob = 0.5): boolean {
		return this.next() < prob;
	}

	pick<T>(arr: readonly T[]): T {
		return arr[Math.floor(this.next() * arr.length)]!;
	}

	shuffle<T>(arr: readonly T[]): T[] {
		const copy = [...arr];
		for (let i = copy.length - 1; i > 0; i--) {
			const j = Math.floor(this.next() * (i + 1));
			[copy[i], copy[j]] = [copy[j]!, copy[i]!];
		}
		return copy;
	}

	sample<T>(arr: readonly T[], count: number): T[] {
		return this.shuffle(arr).slice(0, Math.min(count, arr.length));
	}
}

// ---------------------------------------------------------------------------
// Normalization (aligned with Zinc tools/csl-parity/normalize.ts)
// ---------------------------------------------------------------------------

const NAMED_ENTITIES: Record<string, string> = {
	amp: "&",
	lt: "<",
	gt: ">",
	quot: '"',
	apos: "'",
	nbsp: "\u00a0",
	ndash: "\u2013",
	mdash: "\u2014",
	lsquo: "\u2018",
	rsquo: "\u2019",
	ldquo: "\u201c",
	rdquo: "\u201d",
	hellip: "\u2026",
};

function decodeEntities(s: string): string {
	return s.replace(/&(#[xX][0-9a-fA-F]+|#\d+|[a-zA-Z][a-zA-Z0-9]*);/g, (match, body: string) => {
		if (body[0] === "#") {
			const hex = body[1] === "x" || body[1] === "X";
			const code = hex ? Number.parseInt(body.slice(2), 16) : Number.parseInt(body.slice(1), 10);
			return Number.isFinite(code) && code > 0 && code <= 0x10ffff ? String.fromCodePoint(code) : match;
		}
		return NAMED_ENTITIES[body] ?? match;
	});
}

function canonicalizeHtmlEntities(s: string): string {
	return s.replace(/&(#[xX][0-9a-fA-F]+|#\d+|[a-zA-Z][a-zA-Z0-9]*);/g, (match, body: string) => {
		if (body[0] === "#") {
			const hex = body[1] === "x" || body[1] === "X";
			const code = hex ? Number.parseInt(body.slice(2), 16) : Number.parseInt(body.slice(1), 10);
			if (code === 38) return "&amp;";
			if (code === 60) return "&lt;";
			if (code === 62) return "&gt;";
			return Number.isFinite(code) && code > 0 && code <= 0x10ffff ? String.fromCodePoint(code) : match;
		}
		if (body === "amp" || body === "lt" || body === "gt") return `&${body};`;
		return NAMED_ENTITIES[body] ?? match;
	});
}

function unifyChars(s: string): string {
	return s
		.replace(/[\u2018\u2019\u201a\u201b\u2032]/g, "'")
		.replace(/[\u201c\u201d\u201e\u201f\u2033]/g, '"')
		.replace(/[\u2010\u2011\u2012\u2013\u2014\u2015\u2212]/g, "-")
		.replace(/[\u00a0\u2002-\u200a\u202f\u3000]/g, " ")
		.replace(/[\u200b\ufeff]/g, "");
}

function normalizeHtml(s: string): string {
	let t = unifyChars(canonicalizeHtmlEntities((s ?? "").replace(/\r\n?/g, "\n")));
	t = t.replace(/<div class="csl-bib-body"[^>]*>/g, "\n").replace(/<div class="csl-entry"[^>]*>/g, "\n");
	let open = 0;
	t = t.replace(/<div\b[^>]*>|<\/div>/g, (tag) => {
		if (tag.startsWith("</")) {
			if (open === 0) return "\n";
			open--;
			return tag;
		}
		open++;
		return tag;
	});
	return t.replace(/>\s+</g, "><").replace(/\s+/g, " ").trim();
}

function normalizeText(s: string): string {
	return decodeEntities(normalizeHtml((s ?? "").replace(/<[^>]*>/g, "")));
}

function normalizeLines(s: string): string[] {
	return (s ?? "")
		.split("\n")
		.map((line) => normalizeHtml(line))
		.filter((line) => line.length > 0);
}

// ---------------------------------------------------------------------------
// Style XML Metadata Helpers
// ---------------------------------------------------------------------------

function parseStyleMeta(slug: string, filename: string, xml: string): StyleMeta {
	const styleTag = xml.match(/<style\b[^>]*>/)?.[0] ?? "";
	const classMatch = styleTag.match(/\bclass="([^"]+)"/)?.[1];
	const styleClass: "in-text" | "note" = classMatch === "note" ? "note" : "in-text";
	const defaultLocale = styleTag.match(/\bdefault-locale="([^"]+)"/)?.[1] ?? "";
	const lang = defaultLocale ? defaultLocale.split("-")[0]!.toLowerCase() : "en";
	const citationFormat =
		xml.match(/<category\b[^>]*\bcitation-format="([^"]+)"/)?.[1] ??
		(styleClass === "note" ? "note" : "unknown");
	const fields: string[] = [];
	for (const m of xml.matchAll(/<category\b[^>]*\bfield="([^"]+)"/g)) {
		if (m[1]) fields.push(m[1]);
	}
	const title = xml.match(/<title>([\s\S]*?)<\/title>/)?.[1]?.trim() ?? slug;
	return { slug, filename, xml, defaultLocale, lang, styleClass, citationFormat, fields, title };
}

function isIndependentStyleXml(xml: string): boolean {
	return xml.includes("<style") && !/<link\b[^>]*\brel="independent-parent"/.test(xml);
}

// ---------------------------------------------------------------------------
// Part 1: Seeded Adversarial Differential Fuzzer
// ---------------------------------------------------------------------------

const FUZZ_PREFERRED_STYLES = [
	"apa",
	"vancouver",
	"elsevier-vancouver",
	"national-library-of-medicine",
	"chicago-author-date",
	"chicago-note-bibliography",
	"ieee",
	"harvard-cite-them-right",
	"nature",
	"science",
	"modern-language-association",
	"oscola",
	"bluebook-law-review",
	"deutsche-gesellschaft-fur-psychologie",
	"american-medical-association",
	"springer-basic-author-date",
	"springer-vancouver-brackets",
	"bibtex",
	"iso690-author-date-en",
	"american-chemical-society",
	"angewandte-chemie",
	"cell",
	"the-lancet",
	"bmj",
	"cambridge-university-press-author-date",
	"american-sociological-association",
	"american-political-science-association",
	"elsevier-harvard",
	"royal-society-of-chemistry",
	"annual-reviews",
];

const EDGE_DATES: Record<string, unknown>[] = [
	{ "date-parts": [[2020, 3, 10], [2020, 3, 14]] },
	{ "date-parts": [[2019, 11], [2020, 2]] },
	{ "date-parts": [[2018], [2021]] },
	{ "date-parts": [[2022, 6, 28], [2022, 7, 3]] },
	{ "date-parts": [[-44, 3, 15]] },
	{ "date-parts": [[-384]] },
	{ "date-parts": [[-500], [-400]] },
	{ "date-parts": [[2021]], season: 1 },
	{ "date-parts": [[2021]], season: 2 },
	{ "date-parts": [[2021]], season: 3 },
	{ "date-parts": [[2021]], season: 4 },
	{ "date-parts": [[2019]], season: "2" },
	{ "date-parts": [[1995]], circa: true },
	{ "date-parts": [[1840], [1845]], circa: true },
	{ raw: "2004?" },
	{ raw: "1999~/2001~" },
	{ raw: "2020-05-01/2020-05-12" },
	{ raw: "1984-03" },
	{ raw: "2015-21" },
	{ raw: "197X" },
	{ literal: "in press" },
	{ literal: "n.d." },
	{ literal: "forthcoming" },
	{ literal: "Spring 1998" },
	{ "date-parts": [[2023, 1, 1]] },
	{ "date-parts": [[2020]] },
];

const PARTICLE_NAMES: Record<string, unknown>[] = [
	{ family: "Berg", given: "Jan", "non-dropping-particle": "van der" },
	{ family: "Cruz", given: "María", "non-dropping-particle": "de la" },
	{ family: "Alembert", given: "Jean-le-Rond", "non-dropping-particle": "d'" },
	{ family: "Khwarizmi", given: "Muhammad", "non-dropping-particle": "al-" },
	{ family: "Guttenberg", given: "Karl-Theodor", "dropping-particle": "von und zu" },
	{ family: "Humboldt", given: "Alexander", "dropping-particle": "von" },
	{ family: "Beethoven", given: "Ludwig", "non-dropping-particle": "van" },
	{ family: "La Fontaine", given: "Jean", "dropping-particle": "de" },
	{ family: "Sina", given: "Abu Ali", "non-dropping-particle": "ibn" },
	{ family: "Heijden", given: "Pieter", "non-dropping-particle": "van der", "dropping-particle": "ter" },
];

const INSTITUTIONAL_NAMES: Record<string, unknown>[] = [
	{ literal: "World Health Organization" },
	{ literal: "U.S. Department of Health & Human Services" },
	{ literal: "Max-Planck-Institut für Informatik" },
	{ literal: "National Academies of Sciences, Engineering, and Medicine" },
	{ literal: "Committee on <i>Homo sapiens</i> Genetics" },
	{ literal: "European Centre for Disease Prevention and Control (ECDC)" },
];

const CJK_NAMES: Record<string, unknown>[] = [
	{ family: "王", given: "伟" },
	{ family: "山田", given: "太郎" },
	{ family: "김", given: "철수" },
	{ family: "陳", given: "小明" },
	{ family: "鈴木", given: "花子" },
	{ family: "李", given: "明" },
];

const RTL_AND_INDIC_NAMES: Record<string, unknown>[] = [
	{ family: "الحسن", given: "محمد" },
	{ family: "المنصور", given: "فاطمة" },
	{ family: "الرازي", given: "أبو بكر" },
	{ family: "כהן", given: "דוד" },
	{ family: "לוי", given: "שרה" },
	{ family: "สุขสม", given: "สมชาย" },
	{ family: "शर्मा", given: "अमित" },
	{ family: "वर्मा", given: "प्रिया" },
];

const SPECIAL_NAMES: Record<string, unknown>[] = [
	{ family: "Picard", given: "Jean-Luc" },
	{ family: "Park", given: "Seo-yeon" },
	{ family: "Dupont-Moretti", given: "Anne-Marie" },
	{ family: "García-Márquez", given: "Gabriel" },
	{ family: "O'Connor", given: "Siobhán" },
	{ family: "King", given: "Martin Luther", suffix: "Jr." },
	{ family: "Thurston", given: "William P.", suffix: "III", "comma-suffix": true },
	{ family: "Rockefeller", given: "John D.", suffix: "Sr." },
	{ family: "<i>von</i> Neumann", given: "John" },
	{ family: "İstanbuloğlu", given: "İbrahim" },
	{ family: "Østergård", given: "Søren" },
	{ family: "Łukasiewicz", given: "Jan" },
	{ family: "Müller-Weiß", given: "Jürgen" },
	{ family: "Dvořák", given: "Antonín" },
	{ family: "McAllister", given: "Fiona A." },
];

const POOL_FIRST_NAMES = [
	"Alice", "Bob", "Claire", "David", "Elena", "Farah", "Gabriel", "Hana",
	"Ivan", "Johanna", "Kenji", "Lucia", "Ming", "Nadia", "Omar", "Pieter",
	"Quinn", "Rohan", "Sara", "Tunde", "Ulla", "Viktor", "Wei-Ling", "Xavier",
	"Yuki", "Zara", "Jean-Pierre", "Seo-jun", "İsmail", "Åsa",
];

const POOL_LAST_NAMES = [
	"Abbott", "Bello", "Castro", "Dimitrov", "Ekwueme", "Fischer", "Gupta", "Haddad",
	"Ito", "Jansen", "Kaur", "Lindqvist", "Moreau", "Nakamura", "Okonkwo", "Petrov",
	"Ruiz", "Silva", "Tan", "Ueda", "Varga", "Walsh", "Xu", "Yamamoto", "Zimmermann",
];

const EDGE_TITLES = [
	'<i>Homo sapiens</i> and <b>RNA</b>: a <span class="nocase">pH-dependent</span> study of H<sub>2</sub>O at 10<sup>-6</sup> M',
	'Nested <i>italics with <i>inner flip-flop</i> and <sc>Small Caps</sc></i> in modern prose',
	'The "quoted" problem: \'single\' & “curly” ‘quotes’ in R & D',
	"L'homme, O'Reilly's theorem, and teachers' '90s archives: a critical reassessment",
	'Wait — what? A study of Dr. Smith\'s U.S.A. data! (Part II)',
	'İstanbul\'da iklim değişikliği: İyi işlenmiş veri ve ıslah süreçleri',
	'α-Helix, β-catenin & γ-ray attenuation where p < 0.05 and A < B > C',
	'Title ending with a question mark?',
	'Title ending with an exclamation point!',
	'AT&T & Bell Labs: <span class="nocase">iPhone</span> vs. <span class="nocase">eBay</span> pricing (x <= y && z >= 0)',
	'Über die Größenordnung: café, naïve, façade, œuvre & Łódź',
	'The role of <span style="font-variant:small-caps;">DNA</span> methylation in <i>Drosophila melanogaster</i>',
	'Simple clean baseline title for comparison',
	'A very short title: subtitle after colon — and em-dash',
	'"Quoted title inside double quotes?" A reply to \'single-quoted\' critics',
];

const EDGE_CONTAINERS = [
	"Journal of Clinical Pharmacology",
	"Zeitschrift für Klinische Hygiene & Medizin",
	"Proceedings of the 12th Symposium on R & D Systems",
	"Annales d'Histoire Économique",
	"<i>Nature</i> Reviews Molecular Cell Biology",
	"Journal of α- & β-Spectroscopy",
	"Revue Française de Sociologie",
	"Turkish Journal of İstanbul Studies",
];

const EDGE_NOTE_HACKS = [
	"DOI: 10.1000/fuzz.1859\nOriginal Date: 1859",
	"PMID: 12345678\nPMCID: PMC987654\nOriginal Title: Urtext der Methode",
	"Status: in press\nArchive: arXiv\nArchive Location: 2401.00001",
	"Original Publisher: Clarendon Press\nOriginal Publisher Place: Oxford\nOriginal Date: 1890",
	"tex.ids: smith2020fuzz\nISBN: 978-0-123-45678-9",
	"Plain ordinary note without cheater fields.",
];

const EDGE_LOCATORS: Array<{ locator?: string; label?: string }> = [
	{ locator: "12-15", label: "page" },
	{ locator: "101-108", label: "page" },
	{ locator: "S12-S15", label: "page" },
	{ locator: "p. 5" },
	{ locator: "ch. 2, pp. 10-12" },
	{ locator: "iv-ix", label: "page" },
	{ locator: "123, 125-128, 200", label: "page" },
	{ locator: "§4(a)(2)", label: "section" },
	{ locator: "3", label: "chapter" },
	{ locator: "4", label: "paragraph" },
	{ locator: "2", label: "figure" },
	{ locator: "1a-1d", label: "folio" },
	{ locator: "e102-e105", label: "page" },
	{ locator: "42", label: "line" },
	{ locator: "7", label: "table" },
	{ locator: "2", label: "volume" },
];

const EDGE_PREFIXES = [
	"see (cf. ",
	"e.g., ",
	"<i>contra</i> ",
	"see also ",
	"compare ",
	"quoted in ",
	"",
];

const EDGE_SUFFIXES = [
	"); also",
	", passim",
	" [emphasis added]",
	"; and references therein",
	" (especially Table 2)",
	"",
];

const CSL_TYPES = [
	"article-journal",
	"book",
	"chapter",
	"paper-conference",
	"thesis",
	"webpage",
	"report",
	"legislation",
	"legal_case",
	"patent",
	"dataset",
	"article-newspaper",
	"entry-encyclopedia",
	"manuscript",
	"motion_picture",
	"personal_communication",
	"review-book",
	"speech",
];

function makeAuthorList(rng: Rng, count: number, flavor: string): Record<string, unknown>[] {
	const out: Record<string, unknown>[] = [];
	for (let i = 0; i < count; i++) {
		if (flavor === "particles" && i < 3) {
			out.push(structuredClone(rng.pick(PARTICLE_NAMES)));
		} else if (flavor === "institutional" && i === 0) {
			out.push(structuredClone(rng.pick(INSTITUTIONAL_NAMES)));
		} else if (flavor === "cjk" && i < 3) {
			out.push(structuredClone(rng.pick(CJK_NAMES)));
		} else if (flavor === "rtl-indic" && i < 3) {
			out.push(structuredClone(rng.pick(RTL_AND_INDIC_NAMES)));
		} else if (flavor === "special" && i < 3) {
			out.push(structuredClone(rng.pick(SPECIAL_NAMES)));
		} else {
			const r = rng.next();
			if (r < 0.13) out.push(structuredClone(rng.pick(PARTICLE_NAMES)));
			else if (r < 0.21) out.push(structuredClone(rng.pick(CJK_NAMES)));
			else if (r < 0.28) out.push(structuredClone(rng.pick(RTL_AND_INDIC_NAMES)));
			else if (r < 0.38) out.push(structuredClone(rng.pick(SPECIAL_NAMES)));
			else if (r < 0.44 && count <= 2) out.push(structuredClone(rng.pick(INSTITUTIONAL_NAMES)));
			else {
				out.push({
					family: rng.pick(POOL_LAST_NAMES),
					given: rng.pick(POOL_FIRST_NAMES),
				});
			}
		}
	}
	return out;
}

function makeEdgeItem(rng: Rng, id: string, theme: string): CslItem {
	const type = theme === "malformed-sparse" ? rng.pick(CSL_TYPES) : rng.pick([
		"article-journal", "article-journal", "article-journal",
		"book", "book", "chapter", "paper-conference", "report",
		"webpage", "thesis", "legislation", "legal_case", "dataset", "patent",
	]);

	const item: CslItem = { id, type };

	// Title
	if (theme === "edge-strings" || rng.bool(0.45)) {
		item.title = rng.pick(EDGE_TITLES);
	} else if (theme === "malformed-sparse" && rng.bool(0.15)) {
		// Intentionally omit or empty title
		if (rng.bool(0.5)) item.title = "";
	} else {
		item.title = `Study on ${rng.pick(["clinical", "quantum", "regional", "historical", "comparative"])} outcomes (${id})`;
	}

	// Authors / Editors / Translators
	if (theme === "edge-names") {
		const count = rng.pick([1, 2, 3, 4, 6, 7, 10, 19, 20, 21, 25]);
		const flavor = rng.pick(["particles", "institutional", "cjk", "special", "mixed"]);
		item.author = makeAuthorList(rng, count, flavor);
	} else if (theme === "malformed-sparse" && rng.bool(0.25)) {
		if (rng.bool(0.5)) {
			item.editor = makeAuthorList(rng, rng.int(1, 3), "mixed");
		}
		// else no author at all (title substitution)
	} else {
		const count = rng.pick([1, 1, 2, 2, 3, 4, 6, 8, 22]);
		item.author = makeAuthorList(rng, count, "mixed");
		if (type === "chapter" || rng.bool(0.18)) {
			item.editor = makeAuthorList(rng, rng.int(1, 2), "mixed");
		}
		if (type === "book" && rng.bool(0.2)) {
			item.translator = makeAuthorList(rng, 1, "special");
		}
	}

	// Dates
	if (theme === "edge-dates") {
		item.issued = structuredClone(rng.pick(EDGE_DATES));
		if (rng.bool(0.35)) item["original-date"] = structuredClone(rng.pick([
			{ "date-parts": [[1859]] },
			{ "date-parts": [[-44, 3, 15]] },
			{ "date-parts": [[1920], [1922]], circa: true },
		]));
		if (rng.bool(0.25)) item.accessed = { "date-parts": [[2024, rng.int(1, 12), rng.int(1, 28)]] };
	} else if (!(theme === "malformed-sparse" && rng.bool(0.25))) {
		if (rng.bool(0.35)) {
			item.issued = structuredClone(rng.pick(EDGE_DATES));
		} else {
			item.issued = { "date-parts": [[rng.int(1985, 2025), ...(rng.bool(0.4) ? [rng.int(1, 12)] : [])]] };
		}
	}

	// Type-specific fields
	if (type === "article-journal" || type === "article-newspaper" || type === "chapter" || type === "paper-conference") {
		item["container-title"] = rng.pick(EDGE_CONTAINERS);
		item.volume = rng.bool(0.15) && theme === "malformed-sparse" ? rng.int(1, 50) : String(rng.int(1, 80));
		if (rng.bool(0.6)) item.issue = rng.pick(["1", "2", "3-4", "Suppl 1", "Special Issue"]);
		if (rng.bool(0.8)) item.page = rng.pick(["12-15", "101-108", "S12–S15", "e000145", "45-67", "1001-1019", "A4"]);
	}
	if (type === "book" || type === "chapter" || type === "report" || type === "thesis") {
		item.publisher = rng.pick(["Academic Press", "Oxford University Press", "Éditions du Seuil", "Springer-Verlag", "Example & Sons"]);
		item["publisher-place"] = rng.pick(["London", "New York", "Paris", "Berlin", "İstanbul", "東京"]);
		if (rng.bool(0.3)) item.edition = rng.pick(["2nd", "3", "rev. ed."]);
	}
	if (type === "webpage" || rng.bool(0.3)) {
		item.URL = `https://example.org/ref/${id}?a=1&b=2`;
		if (type === "webpage") item.accessed = { "date-parts": [[2024, 6, 15]] };
	}
	if (rng.bool(0.35)) {
		item.DOI = `10.1000/fuzz.${id}`;
	}
	if (type === "legal_case" || type === "legislation") {
		item.authority = rng.pick(["House of Lords", "Supreme Court", "Parliament of the United Kingdom"]);
		item["container-title"] = rng.pick(["Law Reports", "U.S. Reports", "UK Public General Acts"]);
		item.volume = String(rng.int(1, 500));
		item.page = String(rng.int(1, 400));
	}
	if (type === "patent") {
		item.number = "US 10,987,654 B2";
		item.publisher = "U.S. Patent and Trademark Office";
	}
	if (type === "dataset") {
		item.version = "2.1.0";
		item.publisher = "Zenodo";
	}
	if (type === "thesis") {
		item.genre = "PhD thesis";
	}

	// Note field cheater hacks
	if (theme === "edge-strings" || (theme === "kitchen-sink" && rng.bool(0.4)) || rng.bool(0.15)) {
		item.note = rng.pick(EDGE_NOTE_HACKS);
	}

	// Null / empty / missing optional fields
	if (theme === "malformed-sparse" || rng.bool(0.2)) {
		item.abstract = null;
		item.ISSN = "";
		if (rng.bool(0.4)) item.issue = null;
		if (rng.bool(0.3)) item.publisher = "";
	}

	return item;
}

function makeDisambiguationPack(rng: Rng, prefix: string): CslItem[] {
	const year = rng.pick([2019, 2020, 2021, 2022]);
	const surname = rng.pick(["Smith", "Müller", "Chen", "Patel", "Dubois"]);
	return [
		// Collision 1: Same surname + same year, different given names
		{
			id: `${prefix}-gn1`,
			type: "article-journal",
			title: "Given-name collision study alpha",
			author: [{ family: surname, given: "Alice" }],
			"container-title": "Journal of Disambiguation",
			volume: "10",
			page: "1-12",
			issued: { "date-parts": [[year]] },
		},
		{
			id: `${prefix}-gn2`,
			type: "article-journal",
			title: "Given-name collision study beta",
			author: [{ family: surname, given: "Arthur" }],
			"container-title": "Journal of Disambiguation",
			volume: "10",
			page: "13-24",
			issued: { "date-parts": [[year]] },
		},
		{
			id: `${prefix}-gn3`,
			type: "article-journal",
			title: "Given-name collision study gamma",
			author: [{ family: surname, given: "Beatrice" }],
			"container-title": "Journal of Disambiguation",
			volume: "10",
			page: "25-36",
			issued: { "date-parts": [[year]] },
		},
		// Collision 2: Same exact author + same year, different titles (year-suffix)
		{
			id: `${prefix}-ys1`,
			type: "article-journal",
			title: "First paper in the same year",
			author: [{ family: "Brandt", given: "Lars" }, { family: "Ruiz", given: "Marisol" }],
			"container-title": "Annual Methods",
			volume: "4",
			page: "10-20",
			issued: { "date-parts": [[year]] },
		},
		{
			id: `${prefix}-ys2`,
			type: "article-journal",
			title: "Second paper in the same year",
			author: [{ family: "Brandt", given: "Lars" }, { family: "Ruiz", given: "Marisol" }],
			"container-title": "Annual Methods",
			volume: "4",
			page: "21-35",
			issued: { "date-parts": [[year]] },
		},
		{
			id: `${prefix}-ys3`,
			type: "article-journal",
			title: "Third paper in the same year",
			author: [{ family: "Brandt", given: "Lars" }, { family: "Ruiz", given: "Marisol" }],
			"container-title": "Annual Methods",
			volume: "4",
			page: "36-50",
			issued: { "date-parts": [[year]] },
		},
		// Collision 3: Same first 2 authors + same year + 3rd author differs (disambiguate-add-names)
		{
			id: `${prefix}-an1`,
			type: "article-journal",
			title: "Third-author divergence: cohort A",
			author: [
				{ family: "Okonkwo", given: "Ifeoma" },
				{ family: "Yamamoto", given: "Kenji" },
				{ family: "Alpha", given: "Nora" },
				{ family: "Fischer", given: "Jan" },
			],
			"container-title": "Cohort Science",
			volume: "7",
			page: "100-110",
			issued: { "date-parts": [[year]] },
		},
		{
			id: `${prefix}-an2`,
			type: "article-journal",
			title: "Third-author divergence: cohort B",
			author: [
				{ family: "Okonkwo", given: "Ifeoma" },
				{ family: "Yamamoto", given: "Kenji" },
				{ family: "Beta", given: "Otto" },
				{ family: "Fischer", given: "Jan" },
			],
			"container-title": "Cohort Science",
			volume: "7",
			page: "111-125",
			issued: { "date-parts": [[year]] },
		},
	];
}

function makeMultiscriptPack(prefix: string): CslItem[] {
	return [
		{
			id: `${prefix}-ar-1`,
			type: "article-journal",
			title: "دراسة سريرية حول الصحة العامة في العربية",
			author: [
				{ family: "الحسن", given: "محمد" },
				{ family: "المنصور", given: "فاطمة" },
				{ family: "الرازي", given: "أبو بكر" },
				{ family: "ابن سينا", given: "علي" },
			],
			"container-title": "المجلة الطبية العربية",
			volume: "18",
			issue: "2",
			page: "44-59",
			issued: { "date-parts": [[2023, 5]] },
			language: "ar",
		},
		{
			id: `${prefix}-he-1`,
			type: "article-journal",
			title: "מחקר קליני על בריאות הציבור ורפואה מונעת",
			author: [
				{ family: "כהן", given: "דוד" },
				{ family: "לוי", given: "שרה" },
			],
			"container-title": "כתב העת הישראלי לרפואה",
			volume: "12",
			page: "101-118",
			issued: { "date-parts": [[2022, 11]] },
			language: "he-IL",
		},
		{
			id: `${prefix}-th-1`,
			type: "article-journal",
			title: "การศึกษาเชิงคลินิกด้านสาธารณสุขในประเทศไทย",
			author: [{ family: "สุขสม", given: "สมชาย" }],
			"container-title": "วารสารสาธารณสุขไทย",
			volume: "31",
			issue: "4",
			page: "220-235",
			issued: { "date-parts": [[2021, 8]] },
			language: "th-TH",
		},
		{
			id: `${prefix}-hi-1`,
			type: "article-journal",
			title: "सार्वजनिक स्वास्थ्य और नैदानिक अनुसंधान का अध्ययन",
			author: [
				{ family: "शर्मा", given: "अमित" },
				{ family: "वर्मा", given: "प्रिया" },
			],
			"container-title": "भारतीय चिकित्सा पत्रिका",
			volume: "45",
			issue: "1",
			page: "12-27",
			issued: { "date-parts": [[2022, 3]] },
			language: "hi-IN",
		},
		// Pure CJK (non-Romanesque leaf italic suppression)
		{
			id: `${prefix}-ja-pure`,
			type: "article-journal",
			title: "地域医療における遠隔診療の有効性に関する縦断研究",
			author: [
				{ family: "山田", given: "太郎" },
				{ family: "佐藤", given: "花子" },
			],
			"container-title": "日本公衆衛生雑誌",
			volume: "68",
			issue: "4",
			page: "210-219",
			issued: { "date-parts": [[2021, 4]] },
			language: "ja-JP",
		},
		{
			id: `${prefix}-zh-pure`,
			type: "article-journal",
			title: "基于多中心队列的慢性病风险预测模型研究",
			author: [
				{ family: "张", given: "伟" },
				{ family: "李", given: "敏" },
				{ family: "陈", given: "浩" },
			],
			"container-title": "中华流行病学杂志",
			volume: "43",
			issue: "7",
			page: "1024-1031",
			issued: { "date-parts": [[2022, 7]] },
			language: "zh-CN",
		},
		{
			id: `${prefix}-ko-pure`,
			type: "article-journal",
			title: "한국 임상역학의 장기 추적 연구",
			author: [{ family: "김", given: "철수" }],
			"container-title": "대한예방의학회지",
			volume: "54",
			page: "88-96",
			issued: { "date-parts": [[2021]] },
			language: "ko-KR",
		},
		// Mixed Latin + CJK (contains Romanesque chars -> preserves leaf italic)
		{
			id: `${prefix}-ja-mixed`,
			type: "article-journal",
			title: "COVID-19 パンデミックにおける遠隔医療の評価",
			author: [{ family: "鈴木", given: "花子" }],
			"container-title": "Journal of 日本医学会",
			volume: "19",
			page: "33-45",
			issued: { "date-parts": [[2023]] },
			language: "ja-JP",
		},
		{
			id: `${prefix}-zh-mixed`,
			type: "article-journal",
			title: "CRISPR-Cas9 基因编辑临床应用研究",
			author: [{ family: "王", given: "伟" }],
			"container-title": "中国 RNA 研究杂志",
			volume: "27",
			page: "150-162",
			issued: { "date-parts": [[2024]] },
			language: "zh-CN",
		},
	];
}

function makeNumericCollapseClusters(ids: string[], isNote: boolean): Cluster[] {
	// Exercise sequential (1–3), two-item adjacent (1,2), mixed non-sequential + ranges (1–3,5,7–9),
	// gap (1–4,9), and out-of-order inputs ([3,1,2], [9,7,8,5,2,1,3]) on numeric/Vancouver styles.
	const pick = (idxs: number[]): ClusterItem[] =>
		idxs
			.filter((k) => k >= 0 && k < ids.length)
			.map((k) => ({ id: ids[k]! }));

	const patterns: number[][] = [
		[0, 1, 2], // 1–3 sequential
		[0, 1], // 1,2 two-item adjacent (must not collapse to 1–2 under citation-number)
		[0, 1, 2, 4, 6, 7, 8], // 1–3,5,7–9 mixed ranges + singleton
		[0, 1, 2, 3, 8], // 1–4,9 range + trailing gap
		[2, 0, 1], // out-of-order 3,1,2 -> 1–3
		[8, 6, 7, 4, 1, 0, 2], // out-of-order mixed -> 1–3,5,7–9
		[3, 5], // non-adjacent pair 4,6
	];

	const clusters: Cluster[] = [];
	for (let i = 0; i < patterns.length; i++) {
		const items = pick(patterns[i]!);
		if (items.length === 0) continue;
		clusters.push({
			id: `c${clusters.length + 1}`,
			noteIndex: isNote ? clusters.length + 1 : 0,
			items,
		});
	}
	return clusters;
}

function makeClustersForJob(
	rng: Rng,
	items: CslItem[],
	isNote: boolean,
	theme: string,
): Cluster[] {
	const ids = items.map((it) => it.id);
	if (theme === "numeric-collapse") {
		return makeNumericCollapseClusters(ids, isNote);
	}
	const clusterCount = rng.int(4, 10);
	const clusters: Cluster[] = [];

	// Generate noteIndex sequence (including occasional out-of-order and duplicate noteIndex for note styles)
	const noteIndices: number[] = [];
	for (let i = 0; i < clusterCount; i++) {
		noteIndices.push(isNote ? i + 1 : 0);
	}
	if (isNote && (theme === "edge-locators-affixes" || theme === "kitchen-sink" || rng.bool(0.3))) {
		if (noteIndices.length >= 3) {
			// Swap two adjacent note indices to test out-of-order noteIndex
			const k = rng.int(0, noteIndices.length - 2);
			[noteIndices[k], noteIndices[k + 1]] = [noteIndices[k + 1]!, noteIndices[k]!];
		}
		if (noteIndices.length >= 4 && rng.bool(0.5)) {
			// Duplicate a noteIndex (multiple citations in same footnote)
			noteIndices[noteIndices.length - 1] = noteIndices[noteIndices.length - 2]!;
		}
	}

	let prevFirstId: string | undefined;
	for (let c = 0; c < clusterCount; c++) {
		const size = c === 0 ? rng.int(1, 2) : rng.pick([1, 1, 2, 2, 3, 4]);
		const chosenIds: string[] = [];

		// Intentionally repeat previous citation to trigger ibid / ibid-with-locator / subsequent
		if (prevFirstId && rng.bool(0.32)) {
			chosenIds.push(prevFirstId);
		}
		while (chosenIds.length < Math.min(size, ids.length)) {
			const candidate = rng.pick(ids);
			if (!chosenIds.includes(candidate)) chosenIds.push(candidate);
		}
		prevFirstId = chosenIds[0];

		const clusterItems: ClusterItem[] = chosenIds.map((id, idx) => {
			const ci: ClusterItem = { id };
			const heavyLoc = theme === "edge-locators-affixes" || theme === "kitchen-sink";
			if (rng.bool(heavyLoc ? 0.65 : 0.35)) {
				const loc = rng.pick(EDGE_LOCATORS);
				if (loc.locator !== undefined) ci.locator = loc.locator;
				if (loc.label !== undefined) ci.label = loc.label;
			}
			if (rng.bool(heavyLoc ? 0.45 : 0.2)) {
				const p = rng.pick(EDGE_PREFIXES);
				if (p !== "" || rng.bool(0.2)) ci.prefix = p;
			}
			if (rng.bool(heavyLoc ? 0.45 : 0.2)) {
				const s = rng.pick(EDGE_SUFFIXES);
				if (s !== "" || rng.bool(0.2)) ci.suffix = s;
			}
			// suppress-author or author-only (mutually exclusive, usually single-item cluster)
			if (chosenIds.length === 1 && idx === 0) {
				const r = rng.next();
				if (r < (heavyLoc ? 0.18 : 0.1)) ci["suppress-author"] = true;
				else if (r < (heavyLoc ? 0.32 : 0.16)) ci["author-only"] = true;
			}
			return ci;
		});

		clusters.push({
			id: `c${c + 1}`,
			noteIndex: noteIndices[c]!,
			items: clusterItems,
		});
	}

	// Ensure all items in disambiguation or multilingual-scripts packs get cited!
	if ((theme === "disambiguation" || theme === "multilingual-scripts") && ids.length >= 6) {
		clusters.push({
			id: `c${clusterCount + 1}`,
			noteIndex: isNote ? clusterCount + 1 : 0,
			items: ids.slice(0, Math.min(9, ids.length)).map((id) => ({ id })),
		});
	}

	return clusters;
}

function loadFuzzStyles(cacheDir: string): StyleMeta[] {
	const stylesDir = join(cacheDir, "styles");
	const loaded = new Map<string, StyleMeta>();
	if (existsSync(stylesDir)) {
		for (const file of readdirSync(stylesDir).sort()) {
			if (!file.endsWith(".csl")) continue;
			const slug = file.slice(0, -4);
			const xml = readFileSync(join(stylesDir, file), "utf8");
			if (!isIndependentStyleXml(xml)) continue;
			loaded.set(slug, parseStyleMeta(slug, file, xml));
		}
	}

	// Supplement with standalone vancouver.csl and bibtex.csl when available locally
	const extraStylePaths: Array<[string, string]> = [
		["vancouver", "/home/antigravity/zinc/website/word-demo/styles/vancouver.csl"],
		["bibtex", join(cacheDir, "csl-styles-sample", "bibtex.csl")],
	];
	for (const [slug, path] of extraStylePaths) {
		if (!loaded.has(slug) && existsSync(path)) {
			const xml = readFileSync(path, "utf8");
			if (isIndependentStyleXml(xml)) {
				loaded.set(slug, parseStyleMeta(slug, `${slug}.csl`, xml));
			}
		}
	}

	// Order preferred realistic styles first, then any remaining cached styles
	const ordered: StyleMeta[] = [];
	const seen = new Set<string>();
	for (const slug of FUZZ_PREFERRED_STYLES) {
		const meta = loaded.get(slug);
		if (meta) {
			ordered.push(meta);
			seen.add(slug);
		}
	}
	for (const [slug, meta] of loaded) {
		if (!seen.has(slug)) ordered.push(meta);
	}
	if (ordered.length === 0) {
		throw new Error(`No cached .csl styles found in ${stylesDir}`);
	}
	return ordered;
}

function generateFuzzJobs(count: number, seed: number, cacheDir: string): Job[] {
	const rng = new Rng(seed);
	const styles = loadFuzzStyles(cacheDir);
	const numericStyles = styles.filter((s) => s.citationFormat === "numeric");
	const themes = [
		"edge-dates",
		"edge-names",
		"disambiguation",
		"edge-strings",
		"edge-locators-affixes",
		"malformed-sparse",
		"multilingual-scripts",
		"numeric-collapse",
		"kitchen-sink",
	] as const;

	const altLocales = [
		"en-US", "en-GB", "de-DE", "fr-FR", "es-ES", "tr-TR",
		"ar", "he-IL", "th-TH", "hi-IN", "ja-JP", "zh-CN", "ko-KR",
	];
	const multiscriptLocales = ["ar", "he-IL", "th-TH", "hi-IN", "ja-JP", "zh-CN", "ko-KR", "en-US"];
	const jobs: Job[] = [];

	for (let i = 0; i < count; i++) {
		const theme = themes[i % themes.length]!;
		// Round-robin through preferred styles first so every key style gets covered, then seeded random;
		// for numeric-collapse after the first pass, bias toward numeric styles (vancouver, ieee, nature, etc.).
		const style =
			i < styles.length
				? styles[i]!
				: theme === "numeric-collapse" && numericStyles.length > 0
					? rng.pick(numericStyles)
					: rng.pick(styles);
		const mode: "citation" | "bibliography" =
			theme === "numeric-collapse" ? "citation" : rng.bool(0.6) ? "citation" : "bibliography";
		const isNote = style.styleClass === "note";

		let items: CslItem[];
		if (theme === "disambiguation") {
			items = [
				...makeDisambiguationPack(rng, `f${i}`),
				makeEdgeItem(rng, `f${i}-extra1`, "edge-dates"),
				makeEdgeItem(rng, `f${i}-extra2`, "edge-names"),
			];
		} else if (theme === "multilingual-scripts") {
			items = makeMultiscriptPack(`f${i}`);
		} else if (theme === "numeric-collapse") {
			items = [];
			for (let j = 0; j < 9; j++) {
				items.push(makeEdgeItem(rng, `f${i}-n${j + 1}`, "edge-names"));
			}
		} else {
			const itemCount = rng.int(5, 11);
			items = [];
			for (let j = 0; j < itemCount; j++) {
				items.push(makeEdgeItem(rng, `f${i}-i${j + 1}`, theme));
			}
			if (theme === "kitchen-sink") {
				items.push(...makeDisambiguationPack(rng, `f${i}-d`).slice(0, 4));
			}
		}

		const clusters = makeClustersForJob(rng, items, isNote, theme);

		// Choose locale: if style doesn't hardcode default-locale, exercise non-en-US (including RTL/Indic/CJK/tr-TR)
		let locale = "en-US";
		if (!style.defaultLocale) {
			if (theme === "multilingual-scripts") {
				locale = rng.pick(multiscriptLocales);
			} else if (theme === "edge-strings" && rng.bool(0.35)) {
				locale = "tr-TR";
			} else if (rng.bool(0.25)) {
				locale = rng.pick(altLocales);
			}
		}

		const jobId = `fuzz/${String(i + 1).padStart(3, "0")}/${style.slug}/${mode}`;
		const job: Job = {
			id: jobId,
			corpus: "fuzz",
			style: style.xml,
			locale,
			items,
			mode,
			format: "html",
			tags: [theme, style.slug, mode, style.citationFormat, `locale:${locale}`],
		};

		if (mode === "citation") {
			job.clusters = clusters;
		} else {
			// Bibliography: mix cited + uncited, or all uncited
			if (rng.bool(0.65)) {
				job.clusters = clusters;
				const citedSet = new Set(clusters.flatMap((c) => c.items.map((it) => it.id)));
				const uncited = items.map((it) => it.id).filter((id) => !citedSet.has(id));
				if (uncited.length > 0) job.uncited = uncited;
			} else {
				job.uncited = items.map((it) => it.id);
			}
		}

		jobs.push(job);
	}

	return jobs;
}

// ---------------------------------------------------------------------------
// Part 2: Official citation-style-language/styles Broad Parity Sampler
// ---------------------------------------------------------------------------

const MULTILINGUAL_ITEMS: CslItem[] = [
	{
		id: "ml-de-1",
		type: "book",
		title: "Einführung in die klinische Statistik: Grundlagen & Praxis",
		author: [{ family: "Schröder", given: "Jürgen" }, { family: "Weiß", given: "Klara" }],
		publisher: "Springer-Verlag",
		"publisher-place": "Heidelberg",
		edition: "2",
		issued: { "date-parts": [[2021]] },
		language: "de-DE",
	},
	{
		id: "ml-fr-1",
		type: "article-journal",
		title: "L'évolution des politiques publiques de santé en Europe",
		author: [{ family: "Lefèvre", given: "Claire" }, { family: "Rochefoucauld", given: "Henri", "dropping-particle": "de la" }],
		"container-title": "Revue Française de Santé Publique",
		volume: "34",
		issue: "2",
		page: "115-138",
		issued: { "date-parts": [[2020, 6]] },
		language: "fr-FR",
	},
	{
		id: "ml-es-1",
		type: "article-journal",
		title: "Evaluación epidemiológica de enfermedades crónicas en América Latina",
		author: [{ family: "Gómez-Sánchez", given: "Elena" }, { family: "Peña", given: "Carlos" }],
		"container-title": "Revista Española de Salud Pública",
		volume: "95",
		page: "e202104",
		issued: { "date-parts": [[2021, 4, 12]] },
		language: "es-ES",
	},
	{
		id: "ml-it-1",
		type: "chapter",
		title: "Archivi storici e memoria urbana nell'Italia moderna",
		author: [{ family: "Bianchi", given: "Lorenzo" }],
		editor: [{ family: "Rossi", given: "Chiara" }],
		"container-title": "Studi di storia contemporanea",
		publisher: "Il Mulino",
		"publisher-place": "Bologna",
		page: "73-96",
		issued: { "date-parts": [[2019]] },
		language: "it-IT",
	},
	{
		id: "ml-nl-1",
		type: "article-journal",
		title: "Zorgcoördinatie in de eerstelijnsgeneeskunde",
		author: [{ family: "Vries", given: "Anneke", "non-dropping-particle": "de" }, { family: "Dijk", given: "Bram", "non-dropping-particle": "van" }],
		"container-title": "Nederlands Tijdschrift voor Geneeskunde",
		volume: "166",
		page: "D6412",
		issued: { "date-parts": [[2022, 3]] },
		language: "nl-NL",
	},
	{
		id: "ml-pt-1",
		type: "article-journal",
		title: "Atenção primária e vigilância epidemiológica no Brasil",
		author: [{ family: "Oliveira", given: "Beatriz" }, { family: "Santos", given: "João Pedro" }],
		"container-title": "Cadernos de Saúde Pública",
		volume: "38",
		issue: "5",
		page: "e00123421",
		issued: { "date-parts": [[2022]] },
		language: "pt-BR",
	},
	{
		id: "ml-ja-1",
		type: "article-journal",
		title: "地域医療における遠隔診療の有効性に関する縦断研究",
		author: [{ family: "山田", given: "太郎" }, { family: "佐藤", given: "花子" }],
		"container-title": "日本公衆衛生雑誌",
		volume: "68",
		issue: "4",
		page: "210-219",
		issued: { "date-parts": [[2021, 4]] },
		language: "ja-JP",
	},
	{
		id: "ml-zh-1",
		type: "article-journal",
		title: "基于多中心队列的慢性病风险预测模型研究",
		author: [{ family: "张", given: "伟" }, { family: "李", given: "敏" }, { family: "陈", given: "浩" }],
		"container-title": "中华流行病学杂志",
		volume: "43",
		issue: "7",
		page: "1024-1031",
		issued: { "date-parts": [[2022, 7]] },
		language: "zh-CN",
	},
	{
		id: "ml-ru-1",
		type: "article-journal",
		title: "Современные подходы к анализу клинических данных",
		author: [{ family: "Иванов", given: "Алексей" }, { family: "Петрова", given: "Елена" }],
		"container-title": "Вестник современной клинической медицины",
		volume: "14",
		issue: "3",
		page: "45-52",
		issued: { "date-parts": [[2021]] },
		language: "ru-RU",
	},
	{
		id: "ml-pl-1",
		type: "book",
		title: "Metodologia badań empirycznych w naukach społecznych",
		author: [{ family: "Kowalski", given: "Marek" }, { family: "Wiśniewska", given: "Zofia" }],
		publisher: "Wydawnictwo Naukowe PWN",
		"publisher-place": "Warszawa",
		issued: { "date-parts": [[2020]] },
		language: "pl-PL",
	},
	{
		id: "ml-sv-1",
		type: "report",
		title: "Jämlik vård i svenska regioner: en översikt",
		author: [{ family: "Lindström", given: "Åsa" }, { family: "Öberg", given: "Erik" }],
		publisher: "Socialstyrelsen",
		"publisher-place": "Stockholm",
		number: "2022-4-7890",
		issued: { "date-parts": [[2022]] },
		language: "sv-SE",
	},
	{
		id: "ml-da-1",
		type: "article-journal",
		title: "Digital sundhed og borgerinddragelse i Danmark",
		author: [{ family: "Sørensen", given: "Mette" }, { family: "Møller", given: "Kasper" }],
		"container-title": "Ugeskrift for Læger",
		volume: "184",
		issue: "12",
		page: "V09210712",
		issued: { "date-parts": [[2022, 3, 21]] },
		language: "da-DK",
	},
];

const STYLES_REPO_CLUSTERS: ClusterItem[][] = [
	[{ id: "zinc-jour-1" }],
	[{ id: "zinc-jour-2", locator: "45", label: "page" }],
	[{ id: "zinc-jour-3", prefix: "see also ", suffix: ", p. 2" }],
	[{ id: "zinc-jour-1", "suppress-author": true }],
	[{ id: "zinc-jour-6" }, { id: "zinc-jour-25" }],
	[{ id: "zinc-book-1", locator: "12", label: "chapter" }],
	[{ id: "zinc-jour-2" }],
	[{ id: "zinc-chap-1", locator: "3", label: "section" }],
	[{ id: "zinc-conf-1" }, { id: "zinc-thesis-1" }],
	[{ id: "zinc-report-1", locator: "7", label: "section" }],
	[{ id: "zinc-web-1" }],
	[{ id: "zinc-news-1" }],
	[{ id: "zinc-jour-1", locator: "128", label: "page" }],
	[{ id: "zinc-data-1" }, { id: "zinc-pre-1" }],
	[{ id: "zinc-pat-1" }],
	[{ id: "zinc-case-1", locator: "4", label: "paragraph" }],
	[{ id: "zinc-stat-1", locator: "5", label: "section" }],
	[{ id: "zinc-film-1" }],
	[{ id: "zinc-nodate-1" }],
	[{ id: "zinc-range-1" }, { id: "zinc-season-1" }],
	[{ id: "zinc-ital-1" }],
	[{ id: "zinc-part-1" }, { id: "zinc-part-2" }, { id: "zinc-part-3" }],
	[{ id: "zinc-orig-1", prefix: "cf. ", suffix: "; " }],
	[{ id: "zinc-jour-2" }, { id: "zinc-pair-a2" }],
	[{ id: "zinc-gn-1" }, { id: "zinc-gn-2" }],
	[{ id: "zinc-report-1" }, { id: "zinc-web-2" }],
	[{ id: "zinc-jour-3", "author-only": true }],
	[{ id: "zinc-jour-1", locator: "2" }, { id: "zinc-jour-2" }, { id: "zinc-jour-3" }],
	[{ id: "zinc-jour-25", suffix: ", passim" }],
	[{ id: "zinc-jour-6" }, { id: "zinc-book-1" }, { id: "zinc-web-1" }, { id: "zinc-pair-b1" }, { id: "zinc-pair-b2" }],
	[{ id: "zinc-uni-1" }, { id: "zinc-uni-2" }, { id: "zinc-uni-3" }],
	// Multilingual clusters
	[{ id: "ml-de-1", locator: "14-18", label: "page" }, { id: "ml-fr-1" }],
	[{ id: "ml-es-1" }, { id: "ml-it-1", locator: "80", label: "page" }],
	[{ id: "ml-nl-1" }, { id: "ml-pt-1" }],
	[{ id: "ml-ja-1" }, { id: "ml-zh-1" }],
	[{ id: "ml-ru-1" }, { id: "ml-pl-1", locator: "55", label: "page" }],
	[{ id: "ml-sv-1" }, { id: "ml-da-1" }],
];

// Stratified seed patterns to guarantee all 13 target languages and all 4 citation classes
// when sampling from the official citation-style-language/styles repository tree.
const REPO_BUCKET_PATTERNS: Array<{ bucket: string; quota: number; regex: RegExp }> = [
	{ bucket: "label", quota: 5, regex: /american-mathematical-society-label\.csl$|din-1505-2-alphanumeric\.csl$|springer-lecture-notes-in-computer-science-alphabetical\.csl$|acm-siggraph\.csl$|bibtex\.csl$/i },
	{ bucket: "zh", quota: 5, regex: /^china-national-standard-gb-t-7714|^chinese-gb7714/i },
	{ bucket: "ja", quota: 4, regex: /japanese|sist02|gengo-kenkyu|chemical-society-of-japan|tokyo-law-review/i },
	{ bucket: "ru", quota: 3, regex: /^gost-r-7-0-5/i },
	{ bucket: "pl", quota: 4, regex: /^uniwersytet-|^polish-|^biuletyn-polskiego|^politechnika-/i },
	{ bucket: "sv", quota: 4, regex: /^uppsala-|^svensk-|^swedish-|^lund-university|^university-of-gothenburg/i },
	{ bucket: "da", quota: 3, regex: /^copenhagen-university|^nys-nydanske|^politica-tidsskrift/i },
	{ bucket: "nl", quota: 4, regex: /^tijdschrift-voor|^ugent-geschiedenis|^universiteit-utrecht|^leidraad-voor-juridische/i },
	{ bucket: "pt", quota: 5, regex: /^associacao-brasileira-de-normas-tecnicas|^acta-medica-portuguesa|^anais-da-academia-brasileira/i },
	{ bucket: "it", quota: 5, regex: /^bollettino-della-societa-italiana|^civilta-italiana|^rivista-italiana|^quaderni-|^studi-e-materiali/i },
	{ bucket: "es", quota: 6, regex: /^revista-|^boletin-|^cuadernos-|^estudios-|^archivos-de-la-sociedad-espanola|^escuela-nacional/i },
	{ bucket: "fr", quota: 7, regex: /^revue-|^apa-fr-|^infoclio|^cahiers-|^annales-de-|^bulletin-de-la-societe|^collection-de-l-ecole-francaise|^iso690-.*-fr/i },
	{ bucket: "de", quota: 8, regex: /^deutsche-|^zeitschrift-|^din-1505|^historische-zeitschrift|^deutsches-|^hochschule-|^universitat-/i },
	{ bucket: "note-en", quota: 12, regex: /full-note|short-note|-note\.csl$|oscola|mhra|turabian|bluebook|oxford-|australian-guide-to-legal|mcgill-en/i },
	{ bucket: "numeric-en", quota: 12, regex: /numeric|vancouver|ieee|nature|science|lancet|ama|american-chemical|american-institute-of-physics|royal-society-of-chemistry|plos|frontiers|bmc|acm-sig-proceedings/i },
	{ bucket: "author-date-en", quota: 13, regex: /author-date|harvard|apa|asa|apsa|aaa|mla|modern-language|elsevier-harvard|springer-basic|cambridge-university-press|ecology|evolution|geology|linguistics|archaeology/i },
];

async function fetchRepoTree(sampleDir: string, noFetch: boolean): Promise<string[]> {
	const treeCache = join(sampleDir, "tree.json");
	if (existsSync(treeCache)) {
		return JSON.parse(readFileSync(treeCache, "utf8")) as string[];
	}
	if (noFetch) {
		throw new Error(`No cached styles tree at ${treeCache} and --no-fetch was specified`);
	}
	process.stderr.write("Fetching independent style list from citation-style-language/styles via gh api...\n");
	const proc = Bun.spawn(
		["gh", "api", "repos/citation-style-language/styles/git/trees/master", "--jq", '[.tree[] | select(.path | endswith(".csl")) | .path]'],
		{ stdout: "pipe", stderr: "pipe" },
	);
	const [stdout, stderr] = await Promise.all([
		new Response(proc.stdout).text(),
		new Response(proc.stderr).text(),
	]);
	const exitCode = await proc.exited;
	if (exitCode !== 0) {
		throw new Error(`gh api failed (exit ${exitCode}): ${stderr.trim()}`);
	}
	const files = JSON.parse(stdout) as string[];
	writeFileSync(treeCache, JSON.stringify(files, null, 2));
	return files;
}

async function downloadWithConcurrency<T, R>(
	items: T[],
	concurrency: number,
	fn: (item: T) => Promise<R>,
): Promise<R[]> {
	const results: R[] = new Array(items.length);
	let cursor = 0;
	async function worker(): Promise<void> {
		while (true) {
			const idx = cursor++;
			if (idx >= items.length) return;
			results[idx] = await fn(items[idx]!);
		}
	}
	await Promise.all(Array.from({ length: Math.min(concurrency, items.length) }, () => worker()));
	return results;
}

async function loadOrFetchStylesRepoSample(
	count: number,
	seed: number,
	cacheDir: string,
	noFetch: boolean,
): Promise<StyleMeta[]> {
	const sampleDir = join(cacheDir, "csl-styles-sample");
	mkdirSync(sampleDir, { recursive: true });
	const manifestPath = join(sampleDir, "manifest.json");

	// Fast path: reuse cached manifest if exact count & seed match and all files exist
	if (existsSync(manifestPath)) {
		try {
			const manifest = JSON.parse(readFileSync(manifestPath, "utf8")) as {
				count: number;
				seed: number;
				files: string[];
			};
			if (
				manifest.count === count &&
				manifest.seed === seed &&
				manifest.files.length === count &&
				manifest.files.every((f) => existsSync(join(sampleDir, f)))
			) {
				return manifest.files.map((file) => {
					const xml = readFileSync(join(sampleDir, file), "utf8");
					return parseStyleMeta(file.slice(0, -4), file, xml);
				});
			}
		} catch {
			// fall through and rebuild manifest
		}
	}

	const allFiles = await fetchRepoTree(sampleDir, noFetch);
	const rng = new Rng(seed ^ 0x9e3779b9);

	// Build stratified candidate pool (~1.35x count so we can verify metadata and pick exact count)
	const candidateSet = new Set<string>();
	const targetCandidates = Math.min(allFiles.length, Math.max(count + 35, Math.ceil(count * 1.35)));

	for (const { quota, regex } of REPO_BUCKET_PATTERNS) {
		const matches = rng.shuffle(allFiles.filter((f) => regex.test(f) && !candidateSet.has(f)));
		const scaledQuota = Math.max(1, Math.round((quota / 100) * targetCandidates));
		for (const f of matches.slice(0, scaledQuota)) {
			candidateSet.add(f);
		}
	}

	// Top up with random styles across the entire 2,866-style repository for broad discipline diversity
	const remaining = rng.shuffle(allFiles.filter((f) => !candidateSet.has(f)));
	for (const f of remaining) {
		if (candidateSet.size >= targetCandidates) break;
		candidateSet.add(f);
	}

	const candidates = [...candidateSet];
	const RAW_BASE = "https://raw.githubusercontent.com/citation-style-language/styles/master";

	let downloaded = 0;
	let cached = 0;
	let failed = 0;

	const metas = await downloadWithConcurrency(candidates, 12, async (file): Promise<StyleMeta | null> => {
		const localPath = join(sampleDir, file);
		let xml: string;
		if (existsSync(localPath)) {
			xml = readFileSync(localPath, "utf8");
			cached++;
		} else if (noFetch) {
			failed++;
			return null;
		} else {
			try {
				const res = await fetch(`${RAW_BASE}/${encodeURIComponent(file)}`, {
					signal: AbortSignal.timeout(25_000),
				});
				if (!res.ok) {
					failed++;
					return null;
				}
				xml = await res.text();
				writeFileSync(localPath, xml);
				downloaded++;
			} catch {
				failed++;
				return null;
			}
		}
		if (!isIndependentStyleXml(xml)) return null;
		return parseStyleMeta(file.slice(0, -4), file, xml);
	});

	const valid = metas.filter((m): m is StyleMeta => m !== null);
	process.stderr.write(
		`styles-repo pool: ${valid.length} valid independent styles (${downloaded} downloaded, ${cached} cached, ${failed} failed)\n`,
	);

	// Deterministically select `count` styles maximizing coverage across target languages & citation formats
	const targetLangs = ["en", "de", "fr", "es", "it", "nl", "pt", "ja", "zh", "ru", "pl", "sv", "da"];
	const targetFormats = ["label", "note", "numeric", "author-date"];

	const selected: StyleMeta[] = [];
	const used = new Set<string>();
	const pickMeta = (m: StyleMeta): void => {
		if (used.has(m.filename) || selected.length >= count) return;
		used.add(m.filename);
		selected.push(m);
	};

	// Pass 1: ensure all 4 citation formats (especially label!) are represented
	for (const fmt of targetFormats) {
		const matches = valid.filter((m) => m.citationFormat === fmt && !used.has(m.filename));
		const take = fmt === "label" ? Math.min(4, matches.length) : Math.min(5, matches.length);
		for (const m of matches.slice(0, take)) pickMeta(m);
	}

	// Pass 2: ensure every target language has representation
	for (const lang of targetLangs) {
		const matches = valid.filter((m) => m.lang === lang && !used.has(m.filename));
		const quota = lang === "en" ? 15 : 3;
		for (const m of matches.slice(0, quota)) pickMeta(m);
	}

	// Pass 3: cover distinct discipline fields
	const seenFields = new Set<string>(selected.flatMap((m) => m.fields));
	for (const m of valid) {
		if (selected.length >= count) break;
		if (used.has(m.filename)) continue;
		if (m.fields.some((f) => !seenFields.has(f))) {
			pickMeta(m);
			for (const f of m.fields) seenFields.add(f);
		}
	}

	// Pass 4: fill remainder cleanly
	for (const m of valid) {
		if (selected.length >= count) break;
		pickMeta(m);
	}

	selected.sort((a, b) => a.slug.localeCompare(b.slug));
	writeFileSync(
		manifestPath,
		JSON.stringify(
			{
				generatedAt: new Date().toISOString(),
				count: selected.length,
				seed,
				files: selected.map((m) => m.filename),
				summary: {
					byLang: countBy(selected, (m) => m.lang),
					byFormat: countBy(selected, (m) => m.citationFormat),
					byClass: countBy(selected, (m) => m.styleClass),
				},
			},
			null,
			2,
		),
	);

	return selected;
}

function generateStylesRepoJobs(styles: StyleMeta[], zincItemsPath: string): Job[] {
	const zincItems = JSON.parse(readFileSync(zincItemsPath, "utf8")) as CslItem[];
	const items: CslItem[] = [...zincItems, ...MULTILINGUAL_ITEMS];
	const allIds = items.map((it) => it.id);

	const jobs: Job[] = [];
	for (const meta of styles) {
		const isNote = meta.styleClass === "note";
		const baseTags = [
			`lang:${meta.lang}`,
			`fmt:${meta.citationFormat}`,
			meta.slug,
			...(meta.fields.slice(0, 1).map((f) => `field:${f}`)),
		];

		jobs.push({
			id: `styles-repo/${meta.slug}/bibliography`,
			corpus: "styles-repo",
			style: meta.xml,
			locale: meta.defaultLocale || "en-US",
			items,
			mode: "bibliography",
			uncited: allIds,
			format: "html",
			tags: ["bibliography", ...baseTags],
		});

		const clusters: Cluster[] = STYLES_REPO_CLUSTERS.map((cited, idx) => ({
			id: `c${idx + 1}`,
			noteIndex: isNote ? idx + 1 : 0,
			items: cited,
		}));

		jobs.push({
			id: `styles-repo/${meta.slug}/citation`,
			corpus: "styles-repo",
			style: meta.xml,
			locale: meta.defaultLocale || "en-US",
			items,
			mode: "citation",
			clusters,
			format: "html",
			tags: ["citation", ...baseTags],
		});
	}

	return jobs;
}

// ---------------------------------------------------------------------------
// Engine 1: Live citeproc-js 2.4.63 (In-Process)
// ---------------------------------------------------------------------------

const CLUSTER_ITEM_KEYS = ["locator", "label", "prefix", "suffix", "suppress-author", "author-only"] as const;

function oneLine(s: unknown): string {
	return String(s ?? "")
		.trim()
		.replace(/\s*\r?\n\s*/g, " ");
}

class CiteprocJsRunner {
	private CSL: any;
	private localeDirs: string[];
	private localeCache = new Map<string, string>();

	constructor(citeprocJsPath: string, localeDirs: string[]) {
		// eslint-disable-next-line @typescript-eslint/no-var-requires
		this.CSL = require(citeprocJsPath);
		this.localeDirs = localeDirs;
	}

	private loadLocale(lang: string): string {
		const cached = this.localeCache.get(lang);
		if (cached !== undefined) return cached;

		const candidates: string[] = [];
		for (const dir of this.localeDirs) {
			candidates.push(join(dir, `locales-${lang}.xml`));
		}
		// Primary language fallback (e.g. "de" -> "de-DE")
		const primaryFallback: Record<string, string> = {
			en: "en-US", de: "de-DE", fr: "fr-FR", es: "es-ES", it: "it-IT",
			nl: "nl-NL", pt: "pt-PT", ja: "ja-JP", zh: "zh-CN", ru: "ru-RU",
			pl: "pl-PL", sv: "sv-SE", da: "da-DK", tr: "tr-TR",
			ar: "ar", he: "he-IL", th: "th-TH", hi: "hi-IN", ko: "ko-KR",
		};
		const mapped = primaryFallback[lang.toLowerCase()];
		if (mapped) {
			for (const dir of this.localeDirs) {
				candidates.push(join(dir, `locales-${mapped}.xml`));
			}
		}
		for (const dir of this.localeDirs) {
			candidates.push(join(dir, "locales-en-US.xml"));
		}

		for (const p of candidates) {
			if (existsSync(p)) {
				const xml = readFileSync(p, "utf8");
				this.localeCache.set(lang, xml);
				return xml;
			}
		}
		throw new Error(`No locale XML found for ${lang}`);
	}

	private processClusters(engine: any, clusters: Cluster[]): string[] {
		const pre: [string, number][] = [];
		const latest = new Map<string, string>();
		for (const c of clusters) {
			const cluster = {
				citationID: c.id,
				citationItems: c.items.map((it) => {
					const o: Record<string, unknown> = { id: it.id };
					for (const k of CLUSTER_ITEM_KEYS) {
						if (it[k] !== undefined) o[k] = it[k];
					}
					return o;
				}),
				properties: { noteIndex: c.noteIndex },
			};
			const ordered = [...pre.map((p) => p[0]), c.id];
			const res = engine.processCitationCluster(cluster, pre.slice(), []);
			const updates: unknown[] = Array.isArray(res?.[1]) ? res[1] : [];
			for (const u of updates) {
				if (!Array.isArray(u)) continue;
				const [index, text, id] = u as [number, string, string | undefined];
				const key = id ?? ordered[index];
				if (key !== undefined) latest.set(key, String(text));
			}
			pre.push([c.id, c.noteIndex]);
		}
		return clusters.map((c) => oneLine(latest.get(c.id) ?? ""));
	}

	runJob(job: Job): EngineResult {
		const t0 = performance.now();
		try {
			const items = new Map(job.items.map((it) => [it.id, structuredClone(it)] as const));
			const sys = {
				retrieveLocale: (lang: string) => this.loadLocale(lang),
				retrieveItem: (id: string) => {
					const item = items.get(id);
					if (!item) throw new Error(`unknown item ${id}`);
					return item;
				},
			};
			const engine = new this.CSL.Engine(sys, job.style, job.locale ?? "en-US", false);
			engine.setOutputFormat(job.format ?? "html");
			const allIds = job.items.map((it) => it.id);
			const clusters = job.clusters ?? [];

			let output: string;
			if (job.mode === "citation") {
				engine.updateItems(allIds);
				output = this.processClusters(engine, clusters).join("\n");
			} else {
				if (clusters.length > 0) this.processClusters(engine, clusters);
				if (job.uncited) engine.updateUncitedItems(job.uncited);
				else if (clusters.length === 0) engine.updateItems(allIds);
				const bib = engine.makeBibliography();
				if (!bib) {
					output = "";
				} else {
					const [, entries] = bib;
					output = (entries as unknown[]).map(oneLine).join("\n");
				}
			}
			return { id: job.id, ok: true, output, ms: Math.round(performance.now() - t0) };
		} catch (e) {
			return {
				id: job.id,
				ok: false,
				error: e instanceof Error ? e.message : String(e),
				ms: Math.round(performance.now() - t0),
			};
		}
	}
}

// ---------------------------------------------------------------------------
// Engine 2: citeproc-rs (`citeproc-parity`) Persistent Streaming Worker
// with strict per-job timeout & crash recovery
// ---------------------------------------------------------------------------

class CiteprocRsRunner {
	private binary: string;
	private localesDir: string;
	private timeoutMs: number;
	private proc: Subprocess<"pipe", "pipe", "pipe"> | null = null;
	private reader: ReadableStreamDefaultReader<Uint8Array> | null = null;
	private decoder = new TextDecoder();
	private buffer = "";
	private stderrChunks: string[] = [];

	constructor(binary: string, localesDir: string, timeoutMs: number) {
		this.binary = binary;
		this.localesDir = localesDir;
		this.timeoutMs = timeoutMs;
	}

	private spawnWorker(): void {
		this.buffer = "";
		this.stderrChunks = [];
		const cmd = [this.binary, "--locales-dir", this.localesDir];
		this.proc = Bun.spawn(cmd, { stdin: "pipe", stdout: "pipe", stderr: "pipe" });
		this.reader = this.proc.stdout.getReader();

		// Drain stderr asynchronously so the pipe never blocks
		const stderrReader = this.proc.stderr.getReader();
		const stderrDec = new TextDecoder();
		(async () => {
			try {
				while (true) {
					const { value, done } = await stderrReader.read();
					if (done) break;
					if (value) {
						this.stderrChunks.push(stderrDec.decode(value, { stream: true }));
						if (this.stderrChunks.length > 20) this.stderrChunks.shift();
					}
				}
			} catch {
				// ignore on kill
			}
		})();
	}

	private async killWorker(): Promise<void> {
		if (this.reader) {
			try {
				await this.reader.cancel();
			} catch {
				// ignore
			}
			this.reader = null;
		}
		if (this.proc) {
			try {
				this.proc.kill();
			} catch {
				// ignore
			}
			try {
				await this.proc.exited;
			} catch {
				// ignore
			}
			this.proc = null;
		}
		this.buffer = "";
	}

	private async readLine(): Promise<string | null> {
		while (true) {
			const nl = this.buffer.indexOf("\n");
			if (nl >= 0) {
				const line = this.buffer.slice(0, nl);
				this.buffer = this.buffer.slice(nl + 1);
				return line;
			}
			if (!this.reader) return null;
			const { value, done } = await this.reader.read();
			if (done) {
				if (this.buffer.length > 0) {
					const rest = this.buffer;
					this.buffer = "";
					return rest;
				}
				return null;
			}
			this.buffer += this.decoder.decode(value, { stream: true });
		}
	}

	async runJob(job: Job): Promise<EngineResult> {
		if (!this.proc) this.spawnWorker();
		const t0 = performance.now();

		try {
			const payload = `${JSON.stringify(job)}\n`;
			this.proc!.stdin.write(payload);
			await this.proc!.stdin.flush();
		} catch (e) {
			const stderrTail = this.stderrChunks.join("").trim().slice(-500);
			await this.killWorker();
			return {
				id: job.id,
				ok: false,
				crashed: true,
				error: `stdin write failed: ${e instanceof Error ? e.message : String(e)}${stderrTail ? ` | stderr: ${stderrTail}` : ""}`,
				ms: Math.round(performance.now() - t0),
			};
		}

		let timer: ReturnType<typeof setTimeout> | undefined;
		const timeoutSentinel = Symbol("timeout");
		const timeoutPromise = new Promise<typeof timeoutSentinel>((resolve) => {
			timer = setTimeout(() => resolve(timeoutSentinel), this.timeoutMs);
		});

		const lineOrTimeout = await Promise.race([this.readLine(), timeoutPromise]);
		if (timer !== undefined) clearTimeout(timer);

		if (lineOrTimeout === timeoutSentinel) {
			await this.killWorker();
			return {
				id: job.id,
				ok: false,
				timedOut: true,
				error: `timeout after ${this.timeoutMs}ms`,
				ms: Math.round(performance.now() - t0),
			};
		}

		if (lineOrTimeout === null) {
			const exitCode = this.proc ? await this.proc.exited : -1;
			const stderrTail = this.stderrChunks.join("").trim().slice(-500);
			await this.killWorker();
			return {
				id: job.id,
				ok: false,
				crashed: true,
				error: `worker exited unexpectedly (code ${exitCode})${stderrTail ? ` | stderr: ${stderrTail}` : ""}`,
				ms: Math.round(performance.now() - t0),
			};
		}

		const elapsed = Math.round(performance.now() - t0);
		try {
			const parsed = JSON.parse(lineOrTimeout.trim()) as {
				id: string;
				ok: boolean;
				output?: string;
				error?: string;
				ms?: number;
			};
			const panicked = !parsed.ok && typeof parsed.error === "string" && parsed.error.startsWith("panic:");
			return {
				id: parsed.id ?? job.id,
				ok: parsed.ok === true,
				output: parsed.output,
				error: parsed.error,
				panicked,
				ms: parsed.ms ?? elapsed,
			};
		} catch (e) {
			await this.killWorker();
			return {
				id: job.id,
				ok: false,
				crashed: true,
				error: `invalid JSONL from worker: ${e instanceof Error ? e.message : String(e)} (raw: ${lineOrTimeout.slice(0, 200)})`,
				ms: elapsed,
			};
		}
	}

	async close(): Promise<void> {
		if (this.proc) {
			try {
				await this.proc.stdin.end();
			} catch {
				// ignore
			}
		}
		await this.killWorker();
	}
}

// ---------------------------------------------------------------------------
// Diff Categorization & Statistics
// ---------------------------------------------------------------------------

function stripPunctSpace(s: string): string {
	return s.replace(/[\p{P}\p{S}\s]+/gu, "").toLowerCase();
}

function findFirstDiffLines(jsOut: string, rsOut: string): [string, string] {
	const a = normalizeLines(jsOut);
	const b = normalizeLines(rsOut);
	const max = Math.max(a.length, b.length);
	for (let i = 0; i < max; i++) {
		const la = a[i] ?? "<missing>";
		const lb = b[i] ?? "<missing>";
		if (la !== lb) return [la, lb];
	}
	return [normalizeHtml(jsOut), normalizeHtml(rsOut)];
}

function categorizeDiff(
	job: Job,
	jsRes: EngineResult,
	rsRes: EngineResult,
	jsNorm: string,
	rsNorm: string,
	firstJsLine: string,
	firstRsLine: string,
): DiffCategory {
	if (rsRes.timedOut) return "timeout";
	if (rsRes.panicked) return "panic";
	if (rsRes.crashed) return "crash";
	if (!rsRes.ok) return "engine_error_rs";
	if (!jsRes.ok) return "engine_error_js";

	const jsText = normalizeText(jsRes.output ?? "");
	const rsText = normalizeText(rsRes.output ?? "");

	if (jsText === rsText) return "html_markup_only";
	if (jsText.toLowerCase() === rsText.toLowerCase()) return "case_only";
	if (stripPunctSpace(jsText) === stripPunctSpace(rsText)) return "punctuation_spacing_only";

	// Check if same lines in different sort order
	const jsLines = normalizeLines(jsRes.output ?? "");
	const rsLines = normalizeLines(rsRes.output ?? "");
	if (jsLines.length === rsLines.length && jsLines.length > 1) {
		const sortedJs = [...jsLines].sort().join("\n");
		const sortedRs = [...rsLines].sort().join("\n");
		if (sortedJs === sortedRs) return "sort_order_only";
	}

	// Heuristic inspection of first differing line
	const delta = `${firstJsLine} ||| ${firstRsLine}`;
	if (/\b\d{4}[a-z]\b/.test(delta) || (job.tags ?? []).includes("disambiguation")) {
		const yearSuffixJs = firstJsLine.match(/\b\d{4}[a-z]\b/g) ?? [];
		const yearSuffixRs = firstRsLine.match(/\b\d{4}[a-z]\b/g) ?? [];
		if (yearSuffixJs.join(",") !== yearSuffixRs.join(",")) return "disambiguation";
	}
	if (/\b(?:ibid\.?|op\.?\s*cit\.?|loc\.?\s*cit\.?|supra|infra)\b/i.test(delta)) {
		return "collapse_or_position";
	}
	if (/\b(?:p\.|pp\.|ch\.|chap\.|sec\.|para\.|fig\.|vol\.|§|passim)\b/i.test(delta)) {
		const locJs = (firstJsLine.match(/\b(?:p\.|pp\.|ch\.|chap\.|sec\.|para\.|fig\.|vol\.|§)\s*[\w\-]+/gi) ?? []).join("|");
		const locRs = (firstRsLine.match(/\b(?:p\.|pp\.|ch\.|chap\.|sec\.|para\.|fig\.|vol\.|§)\s*[\w\-]+/gi) ?? []).join("|");
		if (locJs !== locRs) return "locator_affix";
	}
	if (/\b(?:BC|BCE|AD|ca\.|c\.|circa|n\.d\.|in press|forthcoming|Spring|Summer|Autumn|Fall|Winter|Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)\b/i.test(delta)) {
		return "date_formatting";
	}
	if (/\b(?:et al\.?|van der|de la|von und zu|d'|al-|Jr\.|III)\b/i.test(delta)) {
		return "name_formatting";
	}
	if ((job.tags ?? []).includes("disambiguation")) return "disambiguation";
	if ((job.tags ?? []).includes("edge-dates")) return "date_formatting";
	if ((job.tags ?? []).includes("edge-names")) return "name_formatting";
	if ((job.tags ?? []).includes("edge-locators-affixes")) return "locator_affix";

	return "other_content";
}

function percentile(xs: number[], p: number): number {
	if (xs.length === 0) return 0;
	const s = [...xs].sort((a, b) => a - b);
	const idx = Math.min(s.length - 1, Math.floor((p / 100) * s.length));
	return s[idx]!;
}

function countBy<T>(arr: T[], keyFn: (item: T) => string): Record<string, number> {
	const counts: Record<string, number> = {};
	for (const item of arr) {
		const k = keyFn(item);
		counts[k] = (counts[k] ?? 0) + 1;
	}
	return Object.fromEntries(Object.entries(counts).sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])));
}

// ---------------------------------------------------------------------------
// Suite Execution
// ---------------------------------------------------------------------------

async function runSuite(
	name: string,
	corpusPath: string,
	jobs: Job[],
	jsRunner: CiteprocJsRunner,
	rsRunner: CiteprocRsRunner,
	primaryTagSelector: (job: Job) => string,
): Promise<SuiteRunSummary> {
	process.stderr.write(`\n[${name}] Running ${jobs.length} jobs (citeproc-js 2.4.63 vs citeproc-rs)...\n`);

	let bothOk = 0;
	let agreeHtml = 0;
	let agreeText = 0;
	let differHtml = 0;
	let rsPanics = 0;
	let rsCrashes = 0;
	let rsTimeouts = 0;
	let rsErrors = 0;
	let jsErrors = 0;

	const jsTimes: number[] = [];
	const rsTimes: number[] = [];
	const categoryCounts: Record<string, number> = {};
	const byTag = new Map<string, { jobs: number; agree: number; differ: number; timeouts: number; errors: number; panics: number }>();
	const diffs: DiffRecord[] = [];

	for (let i = 0; i < jobs.length; i++) {
		const job = jobs[i]!;
		const jsRes = jsRunner.runJob(job);
		const rsRes = await rsRunner.runJob(job);

		jsTimes.push(jsRes.ms);
		rsTimes.push(rsRes.ms);

		const tag = primaryTagSelector(job);
		const bucket = byTag.get(tag) ?? { jobs: 0, agree: 0, differ: 0, timeouts: 0, errors: 0, panics: 0 };
		bucket.jobs++;

		if (!jsRes.ok) jsErrors++;
		if (rsRes.panicked) {
			rsPanics++;
			bucket.panics++;
		}
		if (rsRes.crashed) {
			rsCrashes++;
			bucket.errors++;
		}
		if (rsRes.timedOut) {
			rsTimeouts++;
			bucket.timeouts++;
		} else if (!rsRes.ok) {
			rsErrors++;
			bucket.errors++;
		}

		const jsNorm = normalizeHtml(jsRes.output ?? "");
		const rsNorm = normalizeHtml(rsRes.output ?? "");
		const jsText = normalizeText(jsRes.output ?? "");
		const rsText = normalizeText(rsRes.output ?? "");

		if (jsRes.ok && rsRes.ok) {
			bothOk++;
			if (jsNorm === rsNorm) {
				agreeHtml++;
				agreeText++;
				bucket.agree++;
			} else {
				differHtml++;
				bucket.differ++;
				if (jsText === rsText) agreeText++;
				const [firstJs, firstRs] = findFirstDiffLines(jsRes.output ?? "", rsRes.output ?? "");
				const category = categorizeDiff(job, jsRes, rsRes, jsNorm, rsNorm, firstJs, firstRs);
				categoryCounts[category] = (categoryCounts[category] ?? 0) + 1;
				diffs.push({
					jobId: job.id,
					styleTag: job.tags?.find((t) => !t.includes(":") && t !== "citation" && t !== "bibliography") ?? "",
					mode: job.mode,
					tags: job.tags ?? [],
					category,
					jsOk: jsRes.ok,
					rsOk: rsRes.ok,
					jsOutput: jsRes.output ?? "",
					rsOutput: rsRes.output ?? "",
					jsNorm,
					rsNorm,
					firstDiffJsLine: firstJs,
					firstDiffRsLine: firstRs,
					jsMs: jsRes.ms,
					rsMs: rsRes.ms,
				});
			}
		} else {
			const [firstJs, firstRs] = findFirstDiffLines(jsRes.output ?? "", rsRes.output ?? "");
			const category = categorizeDiff(job, jsRes, rsRes, jsNorm, rsNorm, firstJs, firstRs);
			categoryCounts[category] = (categoryCounts[category] ?? 0) + 1;
			diffs.push({
				jobId: job.id,
				styleTag: job.tags?.[1] ?? "",
				mode: job.mode,
				tags: job.tags ?? [],
				category,
				jsOk: jsRes.ok,
				rsOk: rsRes.ok,
				jsError: jsRes.error,
				rsError: rsRes.error,
				jsOutput: jsRes.output ?? "",
				rsOutput: rsRes.output ?? "",
				jsNorm,
				rsNorm,
				firstDiffJsLine: firstJs,
				firstDiffRsLine: firstRs,
				jsMs: jsRes.ms,
				rsMs: rsRes.ms,
			});
		}

		byTag.set(tag, bucket);

		if ((i + 1) % 25 === 0 || i + 1 === jobs.length) {
			process.stderr.write(
				`  [${name}] ${i + 1}/${jobs.length} done — agree: ${agreeHtml}/${bothOk}, timeouts: ${rsTimeouts}, panics: ${rsPanics}, crashes: ${rsCrashes}\n`,
			);
		}
	}

	const agreementHtmlPct = bothOk > 0 ? Math.round((1000 * agreeHtml) / bothOk) / 10 : 0;
	const agreementTextPct = bothOk > 0 ? Math.round((1000 * agreeText) / bothOk) / 10 : 0;

	return {
		name,
		corpusPath,
		totalJobs: jobs.length,
		bothOk,
		agreeHtml,
		agreeText,
		differHtml,
		rsPanics,
		rsCrashes,
		rsTimeouts,
		rsErrors,
		jsErrors,
		agreementHtmlPct,
		agreementTextPct,
		jsTotalMs: jsTimes.reduce((a, b) => a + b, 0),
		rsTotalMs: rsTimes.reduce((a, b) => a + b, 0),
		jsMedianMs: percentile(jsTimes, 50),
		rsMedianMs: percentile(rsTimes, 50),
		rsP95Ms: percentile(rsTimes, 95),
		categoryCounts,
		byTag,
		diffs,
	};
}

// ---------------------------------------------------------------------------
// Markdown Report Generation
// ---------------------------------------------------------------------------

function trunc(s: string, max = 260): string {
	const one = s.replace(/\s+/g, " ").trim();
	return one.length > max ? `${one.slice(0, max)}... [len=${one.length}]` : one;
}

function renderSuiteSection(s: SuiteRunSummary, extraHeader?: string): string[] {
	const md: string[] = [];
	md.push(`## ${s.name}`, "");
	if (extraHeader) md.push(extraHeader, "");
	md.push(`Corpus: \`${s.corpusPath}\``, "");

	md.push("| Metric | Value |");
	md.push("|---|---:|");
	md.push(`| Total jobs | ${s.totalJobs} |`);
	md.push(`| Both engines OK | ${s.bothOk} |`);
	md.push(`| **Panics (citeproc-rs)** | **${s.rsPanics}** |`);
	md.push(`| **Crashes (citeproc-rs)** | **${s.rsCrashes}** |`);
	md.push(`| Timeouts (citeproc-rs) | ${s.rsTimeouts} |`);
	md.push(`| Non-panic errors (citeproc-rs) | ${s.rsErrors} |`);
	md.push(`| Errors (citeproc-js) | ${s.jsErrors} |`);
	md.push(`| **Exact HTML Agreement (of both-OK)** | **${s.agreeHtml}/${s.bothOk} (${s.agreementHtmlPct}%)** |`);
	md.push(`| Plain-Text Agreement (tags stripped) | ${s.agreeText}/${s.bothOk} (${s.agreementTextPct}%) |`);
	md.push(`| Diffs (HTML) | ${s.differHtml} |`);
	md.push(`| citeproc-js total / median ms | ${s.jsTotalMs} ms / ${s.jsMedianMs} ms |`);
	md.push(`| citeproc-rs total / median / p95 ms | ${s.rsTotalMs} ms / ${s.rsMedianMs} ms / ${s.rsP95Ms} ms |`);
	md.push("");

	// Breakdown by primary tag
	md.push("### Breakdown by Group", "");
	md.push("| Group | Jobs | Agree | Differ | Timeouts | Errors | Panics | Agreement |");
	md.push("|---|---:|---:|---:|---:|---:|---:|---:|");
	for (const [tag, b] of [...s.byTag.entries()].sort((a, b) => a[0].localeCompare(b[0]))) {
		const ok = b.agree + b.differ;
		const pct = ok > 0 ? `${(Math.round((1000 * b.agree) / ok) / 10).toFixed(1)}%` : "-";
		md.push(`| \`${tag}\` | ${b.jobs} | ${b.agree} | ${b.differ} | ${b.timeouts} | ${b.errors} | ${b.panics} | ${pct} |`);
	}
	md.push("");

	// Categorized diff counts
	const sortedCats = Object.entries(s.categoryCounts).sort((a, b) => b[1] - a[1]);
	if (sortedCats.length > 0) {
		md.push("### Categorized Diffs & Failures", "");
		md.push("| Category | Count | Example Job |");
		md.push("|---|---:|---|");
		for (const [cat, cnt] of sortedCats) {
			const ex = s.diffs.find((d) => d.category === cat);
			md.push(`| \`${cat}\` | ${cnt} | \`${ex?.jobId ?? "-"}\` |`);
		}
		md.push("");
	}

	// Highlight any timeouts, panics, crashes, or errors first
	const failures = s.diffs.filter((d) => !d.rsOk || !d.jsOk);
	if (failures.length > 0) {
		md.push(`### Timeouts, Panics & Errors (${failures.length})`, "");
		for (const f of failures.slice(0, 25)) {
			const detail = !f.rsOk ? `citeproc-rs: ${f.rsError}` : `citeproc-js: ${f.jsError}`;
			md.push(`- \`${f.jobId}\` [${f.category}] (${f.rsMs}ms): ${trunc(detail, 200)}`);
		}
		md.push("");
	}

	// Top representative diffs per category (up to 3 per category, max 30 total)
	const contentDiffs = s.diffs.filter((d) => d.rsOk && d.jsOk);
	if (contentDiffs.length > 0) {
		md.push("### Top Categorized Diff Samples", "");
		let shown = 0;
		for (const [cat] of sortedCats) {
			const inCat = contentDiffs.filter((d) => d.category === cat);
			if (inCat.length === 0) continue;
			md.push(`#### \`${cat}\` (${inCat.length} jobs)`, "");
			for (const d of inCat.slice(0, 3)) {
				if (shown >= 30) break;
				shown++;
				md.push(`- **\`${d.jobId}\`** (${d.tags.join(", ")})`);
				md.push(`  - **citeproc-js**: \`${trunc(d.firstDiffJsLine)}\``);
				md.push(`  - **citeproc-rs**: \`${trunc(d.firstDiffRsLine)}\``);
			}
			md.push("");
			if (shown >= 30) break;
		}
	}

	return md;
}

// ---------------------------------------------------------------------------
// Main
// ---------------------------------------------------------------------------

async function main(): Promise<void> {
	const opts = parseArgs(process.argv.slice(2));
	const corpusDir = join(opts.cacheDir, "corpus");
	const reportsDir = dirname(opts.reportPath);
	mkdirSync(corpusDir, { recursive: true });
	mkdirSync(reportsDir, { recursive: true });

	const runFuzz = opts.mode === "fuzz" || opts.mode === "all";
	const runStyles = opts.mode === "styles-repo" || opts.mode === "all";

	let fuzzJobs: Job[] = [];
	const fuzzCorpusPath = join(corpusDir, "fuzz.jsonl");
	if (runFuzz) {
		fuzzJobs = generateFuzzJobs(opts.fuzzCount, opts.seed, opts.cacheDir);
		writeFileSync(fuzzCorpusPath, `${fuzzJobs.map((j) => JSON.stringify(j)).join("\n")}\n`);
		process.stderr.write(`Generated ${fuzzJobs.length} adversarial fuzz jobs (seed=${opts.seed}) -> ${fuzzCorpusPath}\n`);
	}

	let stylesJobs: Job[] = [];
	let sampledStyles: StyleMeta[] = [];
	const stylesCorpusPath = join(corpusDir, "styles-repo.jsonl");
	if (runStyles) {
		sampledStyles = await loadOrFetchStylesRepoSample(opts.stylesCount, opts.seed, opts.cacheDir, opts.noFetch);
		stylesJobs = generateStylesRepoJobs(sampledStyles, opts.zincItemsPath);
		writeFileSync(stylesCorpusPath, `${stylesJobs.map((j) => JSON.stringify(j)).join("\n")}\n`);
		process.stderr.write(
			`Generated ${stylesJobs.length} styles-repo jobs (${sampledStyles.length} styles x 2 modes) -> ${stylesCorpusPath}\n`,
		);
	}

	if (opts.generateOnly) {
		console.log("Generation complete (--generate-only).");
		return;
	}

	if (!existsSync(opts.binary)) {
		throw new Error(`citeproc-parity binary not found at ${opts.binary}`);
	}

	const localeDirs = [opts.localesDir, join(opts.cacheDir, "locales")].filter((d) => existsSync(d));
	const jsRunner = new CiteprocJsRunner(opts.citeprocJsPath, localeDirs);
	const rsRunner = new CiteprocRsRunner(opts.binary, opts.localesDir, opts.timeoutMs);

	const summaries: SuiteRunSummary[] = [];
	const md: string[] = [
		"# Differential Fuzzing & Official CSL Styles Parity Report",
		"",
		`- Generated: \`${new Date().toISOString()}\``,
		`- Reference Oracle: \`citeproc-js 2.4.63\` (\`${opts.citeprocJsPath}\`)`,
		`- Target Engine: \`citeproc-rs\` (\`${opts.binary}\`)`,
		`- Per-job Timeout Guard: \`${opts.timeoutMs} ms\``,
		`- Seed: \`${opts.seed}\``,
		"",
	];

	try {
		if (runFuzz) {
			const toRun = opts.limit ? fuzzJobs.slice(0, opts.limit) : fuzzJobs;
			const fuzzSummary = await runSuite(
				"Adversarial Differential Fuzzer",
				fuzzCorpusPath,
				toRun,
				jsRunner,
				rsRunner,
				(job) => job.tags?.[0] ?? "(untagged)",
			);
			summaries.push(fuzzSummary);
			md.push(...renderSuiteSection(fuzzSummary, `Seeded deterministic PRNG (\`mulberry32\`, seed=${opts.seed}) across realistic CSL styles & nasty edge-case inputs.`));
		}

		if (runStyles) {
			const toRun = opts.limit ? stylesJobs.slice(0, opts.limit) : stylesJobs;
			const langSummary = Object.entries(countBy(sampledStyles, (m) => m.lang))
				.map(([k, v]) => `${k}:${v}`)
				.join(", ");
			const fmtSummary = Object.entries(countBy(sampledStyles, (m) => m.citationFormat))
				.map(([k, v]) => `${k}:${v}`)
				.join(", ");
			const stylesSummary = await runSuite(
				"Official citation-style-language/styles Broad Parity Sampler",
				stylesCorpusPath,
				toRun,
				jsRunner,
				rsRunner,
				(job) => job.tags?.find((t) => t.startsWith("lang:")) ?? "lang:en",
			);
			summaries.push(stylesSummary);
			md.push(
				...renderSuiteSection(
					stylesSummary,
					`Sampled **${sampledStyles.length} independent styles** across languages (${langSummary}) and citation formats (${fmtSummary}).`,
				),
			);
		}
	} finally {
		await rsRunner.close();
	}

	writeFileSync(opts.reportPath, md.join("\n"));

	// Also save machine-readable JSON summary alongside the markdown report
	const jsonReportPath = opts.reportPath.replace(/\.md$/, ".json");
	writeFileSync(
		jsonReportPath,
		JSON.stringify(
			{
				generatedAt: new Date().toISOString(),
				seed: opts.seed,
				timeoutMs: opts.timeoutMs,
				binary: opts.binary,
				suites: summaries.map((s) => ({
					...s,
					byTag: Object.fromEntries(s.byTag.entries()),
				})),
			},
			null,
			2,
		),
	);

	// Concise stdout summary
	console.log("\n=== Differential Parity Summary ===");
	for (const s of summaries) {
		console.log(
			`${s.name}: ${s.agreeHtml}/${s.bothOk} HTML exact (${s.agreementHtmlPct}%), ` +
				`${s.agreeText}/${s.bothOk} text (${s.agreementTextPct}%) | ` +
				`panics=${s.rsPanics} crashes=${s.rsCrashes} timeouts=${s.rsTimeouts} rsErr=${s.rsErrors} jsErr=${s.jsErrors} | ` +
				`rs=${s.rsTotalMs}ms (med ${s.rsMedianMs}ms) js=${s.jsTotalMs}ms (med ${s.jsMedianMs}ms)`,
		);
	}
	console.log(`Report written: ${opts.reportPath}`);
	console.log(`JSON written:   ${jsonReportPath}`);
}

main().catch((err) => {
	console.error("diff_fuzz.ts error:", err instanceof Error ? (err.stack ?? err.message) : String(err));
	process.exit(1);
});
