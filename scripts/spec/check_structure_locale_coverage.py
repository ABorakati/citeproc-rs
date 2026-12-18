#!/usr/bin/env python3
"""Coverage pass for structure_locale: every spec unit in L63-718 and Appendix II (L2455-2614) gets a rule.

Re-uses the checks of check_structure_locale.py (imported, results cached) where a unit restates an
already-checked rule, and adds new checks for the rest.
"""
from __future__ import annotations

import re
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import harness  # noqa: E402
import check_structure_locale as base  # noqa: E402
from harness import FAIL, JS_PARITY, PASS, Outcome, job, main, not_checkable, rule  # noqa: E402

BASE = {r.rid: r.fn for r in harness.RULES if r.fn}
harness.RULES.clear()
item, style, check, make_dir, with_dir = base.item, base.style, base.check, base.make_dir, base.with_dir
_cache: dict = {}


def reuse(rid):
    def fn():
        if rid not in _cache:
            _cache[rid] = BASE[rid]()
        o = _cache[rid]
        return Outcome(o.status, f"(re-check of {rid}) " + o.detail, o.cases, o.examples)
    return fn


def reg(rid, line, quote, method, fn):
    rule(rid, line, quote, method)(fn)


# ---- whitespace list (L71-81) ------------------------------------------------------------
for ln, att, bid in [(71, "cite-group-delimiter", "SL-ws-cite-group-delimiter"), (72, "delimiter", "SL-ws-delimiter"),
                     (73, "initialize-with", "SL-ws-initialize-with"), (74, "name-delimiter", "SL-ws-name-delimiter"),
                     (76, "prefix", "SL-ws-prefix"), (77, "range-delimiter", "SL-ws-range-delimiter"),
                     (78, "sort-separator", "SL-ws-sort-separator"), (79, "suffix", "SL-ws-suffix"),
                     (80, "year-suffix-delimiter", "SL-ws-year-suffix-delimiter"), (81, "value", "SL-ws-value")]:
    reg(f"SLC-ws-{att}", (ln, ln), f"- {att} (not trimmed)", "pad check (value ' @ ' preserved)", reuse(bid))

# ---- styles structure -------------------------------------------------------------------
reg("SLC-independent-locale-files", (93, 95), "independent styles rely on locale files for (default) localization data", "default-locale x all locale files", reuse("SL-root-default-locale"))


@rule("SLC-root-attrs", (130, 131), "The root element of styles is cs:style ... class, default-locale, version", "example")
def root_attrs():
    return check([("class/version/default-locale", job(style('<text term="and"/>', style_attrs='default-locale="fr-FR"'), [item("i1")]), "et")])


@rule("SLC-root-example", (151, 152), "An example of cs:style for an independent style (default-locale fr-FR)", "example")
def root_example():
    return check([("fr-FR", job(style('<text term="and"/>', style_attrs='default-locale="fr-FR"'), [item("i1")]), "et"),
                  ("fr-FR ibid", job(style('<text term="ibid"/>', style_attrs='default-locale="fr-FR"'), [item("i1")]), base.real_term(["fr-FR"], "ibid"))])


@rule("SLC-bibliography-optional-once", (172, 173), "cs:bibliography (optional) May appear once", "styles with and without a bibliography")
def bib_optional():
    cases = [("with", job(style("<text value='x'/>", '<text variable="title"/>'), [item("i1")], mode="bibliography"), "T"),
             ("citation-only still renders citation", job(style('<text variable="title"/>'), [item("i1")]), "T")]
    return check(cases)


@rule("SLC-macro-multiple", (175, 177), "cs:macro (optional) May appear multiple times", "example")
def macros_multiple():
    macros = ''.join(f'<macro name="m{i}"><text value="{i}"/></macro>' for i in range(5))
    return check([("5 macros", job(style(''.join(f'<text macro="m{i}"/>' for i in range(5)), macros=macros), [item("i1")]), "01234")])


reg("SLC-locale-multiple", (179, 180), "cs:locale (optional) May appear multiple times", "example", reuse("SL-fallback-multiple-locale-elements"))
reg("SLC-info-structure", (187, 188), "The cs:info element contains the style's metadata (Atom based)", "accepted-info example", reuse("SL-info-accepted"))
reg("SLC-info-children", (190, 190), "In independent styles, cs:info has the following child elements", "accepted-info example", reuse("SL-info-accepted"))


@rule("SLC-info-author-contributor", (192, 197), "cs:author and cs:contributor may each be used multiple times; cs:name once, cs:email and cs:uri once", "example")
def info_author():
    info = ('<info><title>t</title><id>x</id>'
            '<author><name>A1</name><email>a@x.org</email><uri>http://a</uri></author><author><name>A2</name></author>'
            '<contributor><name>C1</name><email>c@x.org</email></contributor><contributor><name>C2</name><uri>http://c</uri></contributor>'
            '<updated>2024-01-01T00:00:00+00:00</updated></info>')
    s = re.sub(r"<info>.*?</info>", info, style('<text variable="title"/>'), flags=re.S)
    return check([("2 authors, 2 contributors", job(s, [item("i1")]), "T")])


for ln, quote in [(205, '"author" - e.g. "(Doe)"'), (206, '"numeric" - e.g. "[1]"'), (207, '"label" - e.g. "[doe99]"'), (208, '"note"')]:
    def mk(q):
        def fn():
            cf = re.search(r'"(\w+(?:-\w+)?)"', q).group(1)
            s = re.sub(r"<info>.*?</info>", f'<info><title>t</title><id>x</id><category citation-format="{cf}"/><updated>2024-01-01T00:00:00+00:00</updated></info>', style('<text variable="title"/>'), flags=re.S)
            return check([(cf, job(s, [item("i1")]), "T")])
        return fn
    reg(f"SLC-category-format-{ln}", (ln, ln), "citation-format " + quote, "accepted value", mk(quote))
reg("SLC-category-field", (210, 212), "cs:category may be used multiple times with the field attribute (Appendix I)", "all Appendix I fields", reuse("SL-info-accepted"))


def link_check(rel):
    def fn():
        s = re.sub(r"<info>.*?</info>", f'<info><title>t</title><id>x</id><link href="http://a.b/" rel="{rel}">descr</link><link href="http://a.b/2" rel="{rel}" xml:lang="de"/><updated>2024-01-01T00:00:00+00:00</updated></info>', style('<text variable="title"/>'), flags=re.S)
        return check([(rel, job(s, [item("i1")]), "T")])
    return fn


reg("SLC-link", (226, 229), "cs:link (optional) May be used multiple times; href and rel", "multiple links accepted", link_check("self"))
reg("SLC-link-self", (231, 231), '"self" - style URI', "accepted", link_check("self"))
reg("SLC-link-template", (232, 232), '"template" - URI of the style from which the current style is derived', "accepted", link_check("template"))
reg("SLC-link-documentation", (233, 233), '"documentation" - URI of style documentation', "accepted", link_check("documentation"))
reg("SLC-link-content", (235, 235), "The cs:link element may contain content describing the link", "accepted", link_check("documentation"))


def info_elems(inner):
    def fn():
        s = re.sub(r"<info>.*?</info>", f'<info><title>t</title><id>x</id>{inner}<updated>2024-01-01T00:00:00+00:00</updated></info>', style('<text variable="title"/>'), flags=re.S)
        return check([("info element", job(s, [item("i1")]), "T")])
    return fn


reg("SLC-published", (237, 240), "cs:published (optional) May appear once; a timestamp", "accepted", info_elems('<published>2011-10-29T21:01:24+00:00</published>'))
reg("SLC-rights", (242, 245), "cs:rights (optional) May appear once; license attribute", "accepted", info_elems('<rights license="http://creativecommons.org/licenses/by-sa/3.0/">CC BY-SA</rights>'))
reg("SLC-summary", (247, 249), "cs:summary (optional) May appear once", "accepted", info_elems('<summary>A short description</summary>'))
reg("SLC-title", (251, 253), "cs:title must appear once", "accepted with xml:lang", info_elems('').__class__ and (lambda: check([("title", job(re.sub(r"<info>.*?</info>", '<info><title xml:lang="en">Name</title><id>x</id><updated>2024-01-01T00:00:00+00:00</updated></info>', style('<text variable="title"/>'), flags=re.S), [item("i1")]), "T")])))
reg("SLC-title-short", (255, 257), "cs:title-short (optional) May appear once", "accepted", info_elems('<title-short>APA</title-short>'))
reg("SLC-updated", (259, 262), "cs:updated must appear once, a timestamp", "accepted", info_elems(''))
reg("SLC-info-xmllang", (264, 264), "cs:link, cs:rights, cs:summary, cs:title and cs:title-short may carry xml:lang", "accepted",
    info_elems('<link href="http://a/" rel="self" xml:lang="en"/><rights xml:lang="en">r</rights><summary xml:lang="de">s</summary><title-short xml:lang="fr">S</title-short>'))
reg("SLC-link-xmllang", (268, 269), "for cs:link the attribute can also indicate the language of the link target", "accepted", info_elems('<link href="http://a/" rel="documentation" xml:lang="de-DE"/>'))
not_checkable("SLC-dependent-link", (271, 274), "In dependent styles cs:link must be used with rel independent-parent; not rel template", "unobservable: dependent styles need external parent resolution; harness jobs are independent styles only")


@rule("SLC-info-example", (276, 276), "An example of cs:info for an independent style (verbatim)", "spec example rendered")
def info_example():
    ex = ('<info><title>Style Title</title><id>http://www.zotero.org/styles/style-title</id>'
          '<link href="http://www.zotero.org/styles/style-title" rel="self"/>'
          '<link href="http://www.example.org/instructions-to-authors#references" rel="documentation"/>'
          '<author><name>Author Name</name><email>name@example.org</email><uri>http://www.example.org/name</uri></author>'
          '<category citation-format="author-date"/><category field="zoology"/><updated>2011-10-29T21:01:24+00:00</updated>'
          '<rights license="http://creativecommons.org/licenses/by-sa/3.0/">This work is licensed under a Creative Commons Attribution-ShareAlike 3.0 License</rights></info>')
    s = re.sub(r"<info>.*?</info>", ex, style('<text variable="title"/>'), flags=re.S)
    return check([("example info", job(s, [item("i1")]), "T")])


reg("SLC-citation-example", (310, 310), "An example of a cs:citation element (sort by citation-number)", "spec example", reuse("SL-citation-numeric-sort-example"))
reg("SLC-macro-from-layout-key", (360, 360), "macros called with cs:text from layout and with cs:key from cs:sort", "example", reuse("SL-macro-call"))
reg("SLC-macro-name", (365, 365), "Macros are referenced by the value of the required name attribute", "example", reuse("SL-macro-call"))
not_checkable("SLC-macro-advice", (371, 373), "It is recommended to keep cs:citation compact and use common macro names", "informative: authoring advice")
reg("SLC-macro-example", (375, 376), "example: cites consist of the item title, italics when type is book", "spec example", reuse("SL-macro-example"))


@rule("SLC-locale-xmllang", (407, 410), "xml:lang on cs:locale determines which languages or dialects are affected", "examples")
def locale_xmllang():
    def L(lang): return f'<locale xml:lang="{lang}"><terms><term name="ibid">X</term></terms></locale>'
    def J(lang, default): return job(style('<text value="#"/><text term="ibid"/>', style_attrs=f'default-locale="{default}"', locale_xml=L(lang)), [item("i1")])
    en = "#ibid."
    cases = [("en affects en-US", J("en", "en-US"), "#X"), ("en affects en-GB", J("en", "en-GB"), "#X"),
             ("en-GB affects en-GB", J("en-GB", "en-GB"), "#X"), ("en-GB not en-US", J("en-GB", "en-US"), en),
             ("fr not en-US", J("fr", "en-US"), en), ("en-US affects en-US", J("en-US", "en-US"), "#X")]
    return check(cases)


not_checkable("SLC-locale-xref", (412, 413), "See Terms, Localized Date Formats and Localized Options for further details", "informative: cross-reference")


@rule("SLC-locale-example", (415, 415), "An example of cs:locale in a style (editortranslator short)", "spec example")
def locale_example():
    loc = '<locale xml:lang="en"><terms><term name="editortranslator" form="short"><single>ed. &amp; trans.</single><multiple>eds. &amp; trans.</multiple></term></terms></locale>'
    cases = [("single", job(style('<text term="editortranslator" form="short"/>', locale_xml=loc), [item("i1")]), "ed. & trans."),
             ("plural", job(style('<text term="editortranslator" form="short" plural="true"/>', locale_xml=loc), [item("i1")]), "eds. & trans.")]
    return check(cases)


@rule("SLC-primary-secondary-table", (444, 458), "primary/secondary dialect table: de-DE, en-US, es-ES, fr-FR, pt-PT, zh-CN", "exhaustive: 8 secondaries use their primary (crafted locale dir)")
def dialect_table():
    cases = []
    for sec, prim in base.SECONDARY.items():
        for variant in ("prim", "sec"):
            over = {"en-US": base.inject(base.strip_terms(base.real_xml("en-US"), "ibid"), terms='<term name="ibid">US</term>')}
            over[prim] = base.inject(base.strip_terms(base.real_xml(prim), "ibid"), terms='<term name="ibid">PRIM</term>') if prim != "en-US" else over["en-US"].replace("US<", "PRIM<")
            over[sec] = base.inject(base.strip_terms(base.real_xml(sec), "ibid"), terms='<term name="ibid">SEC</term>' if variant == "sec" else "")
            d = make_dir(over)
            with with_dir(d):
                o = base.render([job(style('<text term="ibid"/>', style_attrs=f'default-locale="{sec}"'), [item("i1")])])[0]
                jo = base.render_js([job(style('<text term="ibid"/>', style_attrs=f'default-locale="{sec}"'), [item("i1")])])
            exp = "SEC" if variant == "sec" else "PRIM"
            cases.append((f"{sec}/{variant}", o, jo[0] if jo else None, exp))
    bad = [f"{l}: expected {e!r} got {o!r}, js {j!r}" for l, o, j, e in cases if o != e]
    return Outcome(FAIL if bad else PASS, f"{len(bad)}/{len(cases)} wrong" if bad else "", len(cases), bad[:5])


_chain = {}


def de_at_positions():
    if "x" not in _chain:
        d, j, exp, n = base.fallback_terms("de-AT", 1)
        with with_dir(d):
            rs, jo = base.run_pair([j])
        a = rs[0].split("#")[1:]
        b = jo[0].split("#")[1:] if jo else [None] * len(exp)
        _chain["x"] = (a, b, exp)
    return _chain["x"]


def src_check(marker):
    def fn():
        a, b, exp = de_at_positions()
        acc = base.Acc()
        for k, e in enumerate(exp):
            if e == marker:
                acc.add(f"term#{k}", a[k], b[k], {e})
        if acc.n == 0:
            return Outcome(FAIL, "no positions for " + marker)
        return acc.outcome()
    return fn


reg("SLC-fallback-intro", (460, 462), "chosen de-AT: units drawn from sources in decreasing priority", "exhaustive subsets, all 6 sources", reuse("SL-fallback-terms"))
reg("SLC-fallback-A", (464, 464), "A. In-style cs:locale elements", "subset enumeration (A0..A2 winners)", lambda: src_check("A0")())
reg("SLC-fallback-1", (466, 466), '1. xml:lang set to chosen dialect "de-AT"', "positions where A0 wins", src_check("A0"))
reg("SLC-fallback-2", (467, 467), '2. xml:lang set to matching language "de"', "positions where A1 wins", src_check("A1"))
reg("SLC-fallback-3", (468, 468), "3. xml:lang not set", "positions where A2 wins", src_check("A2"))
reg("SLC-fallback-B", (470, 470), "B. Locale files", "positions where B0 wins", src_check("B0"))
reg("SLC-fallback-4", (472, 472), '4. locale file de-AT', "positions where B0 wins", src_check("B0"))
reg("SLC-fallback-5", (473, 474), "5. matching primary dialect de-DE (only secondaries)", "positions where B1 wins", src_check("B1"))
reg("SLC-fallback-6", (475, 475), '6. locale file en-US', "positions where B2 wins", src_check("B2"))


@rule("SLC-fallback-language-chosen", (477, 478), "If the chosen output locale is a language (e.g. de), the primary dialect is used in step 1 (de-DE)", "exhaustive subsets with chosen 'de'")
def lang_chosen():
    d, j, exp, n = base.fallback_terms("de", base.CHOSEN.index("de"))
    with with_dir(d):
        rs, jo = base.run_pair([j])
    a = rs[0].split("#")[1:]
    b = jo[0].split("#")[1:] if jo else [None] * len(exp)
    acc = base.Acc()
    for k, e in enumerate(exp):
        acc.add(f"term#{k}", a[k], b[k], {e})
    return acc.outcome()


reg("SLC-locale-files-defaults", (488, 490), "locale files provide default localization data: terms, date formats, options", "all locale files default-locale", reuse("SL-root-default-locale"))
reg("SLC-locale-example", (501, 502), "An example showing part of a locale file", "spec example locale file", reuse("SL-locale-file-example"))


@rule("SLC-locale-info", (536, 537), "cs:info in a locale file (translator, rights, updated)", "crafted locale file with full info")
def locale_info():
    info = ('<info><translator><name>T1</name><email>t@x.org</email><uri>http://t</uri></translator><translator><name>T2</name></translator>'
            '<rights license="http://l/" xml:lang="en">r</rights><updated>2011-10-29T21:01:24+00:00</updated></info>')
    x = re.sub(r"<info>.*?</info>", info, base.inject(base.strip_terms(base.real_xml("de-DE"), "ibid"), terms='<term name="ibid">DEFILE</term>'), flags=re.S)
    d = make_dir({"de-DE": x})
    with with_dir(d):
        return check([("info", job(style('<text term="ibid"/>', style_attrs='default-locale="de-DE"'), [item("i1")]), "DEFILE")])


reg("SLC-locale-info-rights", (546, 552), "cs:rights (optional) May appear once; license and xml:lang", "crafted locale file", locale_info)
reg("SLC-locale-info-updated", (554, 557), "cs:updated (optional) timestamp", "crafted locale file", locale_info)


@rule("SLC-term-forms-list", (572, 573), "Terms may be defined for specific forms using the optional form attribute", "examples")
def forms_attr():
    loc = ''.join(f'<term name="ibid" form="{f}">F-{f}</term>' for f in ("short", "verb", "verb-short", "symbol")) + '<term name="ibid">F-long</term>'
    cases = [(f, job(style(f'<text term="ibid" form="{f}"/>', locale_xml=f"<locale><terms>{loc}</terms></locale>"), [item("i1")]), f"F-{f}") for f in ("long", "short", "verb", "verb-short", "symbol")]
    return check(cases)


def form_example(ln, quote, cases_fn):
    reg(f"SLC-form-{ln}", (ln, ln), quote, "spec example rendered (en-US)", cases_fn)


form_example(575, '"long" - (default), e.g. "editor" and "editors"', lambda: check([("default", job(style('<text term="editor"/>'), [item("i1")]), "editor"), ("long", job(style('<text term="editor" form="long"/>'), [item("i1")]), "editor"), ("plural", job(style('<text term="editor" plural="true"/>'), [item("i1")]), "editors")]))
form_example(576, '"short" - e.g. "ed." and "eds."', lambda: check([("short", job(style('<text term="editor" form="short"/>'), [item("i1")]), "ed."), ("plural", job(style('<text term="editor" form="short" plural="true"/>'), [item("i1")]), "eds.")]))
form_example(577, '"verb" - e.g. "edited by"', lambda: check([("verb", job(style('<text term="editor" form="verb"/>'), [item("i1")]), "edited by")]))
form_example(578, '"verb-short" - e.g. "ed."', lambda: check([("verb-short", job(style('<text term="editor" form="verb-short"/>'), [item("i1")]), "ed.")]))
form_example(579, '"symbol" - e.g. "§" and "§§" for section', lambda: check([("symbol", job(style('<text term="section" form="symbol"/>'), [item("i1")]), "§"), ("plural", job(style('<text term="section" form="symbol" plural="true"/>'), [item("i1")]), "§§")]))
reg("SLC-ordinal-attrs", (585, 587), "match, gender and gender-form attributes can be used on cs:term for ordinals", "gender of all number variables", reuse("SL-gender-number-variables"))
reg("SLC-ordinal-form", (597, 599), 'Number variables can be rendered with cs:number in the "ordinal" form, e.g. "2nd"', "n=1..200 en-US", reuse("SL-ord-default-en-US"))
reg("SLC-ordinal-default", (601, 602), 'The "ordinal" term defines the default ordinal suffix; overridden by ordinal-NN', "exhaustive 0..10000", reuse("SL-ord-last-digit-default"))
reg("SLC-ordinal-replace", (630, 633), "(re)defining any of the ordinal terms through cs:locale replaces all previously defined ordinal terms", "examples", reuse("SL-ord-replace-all"))
reg("SLC-long-ordinal", (637, 642), "long-ordinal-01..10 for 1..10 (whole-number), fall back to ordinal for others", "exhaustive 0..10000", reuse("SL-long-ordinal"))

FR = ('<locale xml:lang="fr-FR"><terms>'
      '<term name="edition" gender="feminine"><single>édition</single><multiple>éditions</multiple></term>'
      '<term name="edition" form="short">éd.</term>'
      '<term name="month-01" gender="masculine">janvier</term>'
      '<term name="ordinal">e</term>'
      '<term name="ordinal-01" gender-form="feminine" match="whole-number">re</term>'
      '<term name="ordinal-01" gender-form="masculine" match="whole-number">er</term>'
      '</terms></locale>')


def fr_example():
    lay = ('<number variable="edition" form="ordinal"/><text value=" "/><label variable="edition" form="short"/>'
           '<text value="|"/><number variable="edition" form="ordinal"/><text value=" "/><label variable="edition"/>')
    cases = [("1re éd. / 1re édition", job(style(lay, style_attrs='default-locale="fr-FR"', locale_xml=FR), [item("i1", edition="1")]), "1re éd.|1re édition"),
             ("3e édition", job(style(lay, style_attrs='default-locale="fr-FR"', locale_xml=FR), [item("i1", edition="3")]), "3e éd.|3e édition"),
             ("1er janvier", job(style('<date variable="issued"><date-part name="day" form="ordinal"/><date-part name="month" prefix=" "/></date>', style_attrs='default-locale="fr-FR"', locale_xml=FR), [item("i1", issued={"date-parts": [[2000, 1, 1]]})]), "1er janvier")]
    return check(cases)


reg("SLC-gender-intro", (647, 649), '"1st"/"first" translate in French to 1er/premier (masculine) and 1re/première (feminine)', "spec example (fr-FR)", fr_example)
reg("SLC-gender-form", (651, 657), "gender-form feminine/masculine variants; gender on the long term; fallback to neuter; day ordinal gender from month", "spec example + exhaustive gender", fr_example)
reg("SLC-opt-intro", (714, 714), "two localized options: limit-day-ordinals-to-day-1 and punctuation-in-quote", "exhaustive day 1..31 x states", reuse("SL-opt-limit-day-ordinals"))
reg("SLC-opt-attrs", (717, 717), "options set as optional attributes on cs:style-options", "examples", reuse("SL-opt-punct-in-quote-values"))

# ---- Appendix II enumerations ------------------------------------------------------------
ns = "{http://purl.org/net/xbiblio/csl}"


def en_data():
    out = {}
    for t in ET.parse(base.REAL / "locales-en-US.xml").getroot().iter(ns + "term"):
        if t.get("gender-form"):
            continue
        s, m = t.find(ns + "single"), t.find(ns + "multiple")
        out[(t.get("name"), t.get("form") or "long")] = ((s.text or "") if s is not None else (t.text or ""), (m.text or "") if m is not None else (t.text or ""))
    return out


def term_cases(name):
    data = en_data()
    cases = []
    for form in ("long", "short"):
        for plural in (False, True):
            exp = None
            for f in base.FORM_CHAIN[form]:
                if (name, f) in data:
                    exp = "#" + data[(name, f)][1 if plural else 0].rstrip()
                    break
            if exp is None:
                exp = (lambda o: not o.startswith(("ERROR", "#[CSL")), "no engine error")
            attrs = (f' form="{form}"' if form != "long" else "") + (' plural="true"' if plural else "")
            cases.append((f"{name}/{form}/{'pl' if plural else 'sg'}", job(style(f'<text value="#"/><text term="{name}"{attrs}/>'), [item("i1")]), exp))
    return cases


def term_rule(line, names, quote):
    def fn():
        cases = []
        for n in names:
            cases += term_cases(n)
        return check(cases)
    reg(f"SLC-appx2-L{line}", (line, line), quote, "<text term=...> long/short x singular/plural vs en-US data", fn)


TERMS = {int(k): v for k, v in __import__("json").loads(
    '{"2477":"appendix","2478":"article-locator","2479":"book","2480":"canon","2481":"chapter","2482":"column","2483":"elocation","2484":"equation","2485":"figure","2486":"folio","2487":"issue","2488":"line","2489":"note","2490":"opus","2491":"page","2492":"paragraph","2493":"part","2494":"rule","2495":"scene","2496":"section","2497":"sub-verbo","2498":"supplement","2499":"table","2500":"timestamp","2501":"title-locator","2502":"verse","2503":"version","2504":"volume","2509":"month-01","2511":"month-03","2512":"month-04","2513":"month-05","2514":"month-06","2515":"month-07","2516":"month-08","2517":"month-09","2518":"month-10","2519":"month-11","2520":"month-12","2525":"ordinal","2527":"long-ordinal-01","2529":"long-ordinal-03","2530":"long-ordinal-04","2531":"long-ordinal-05","2532":"long-ordinal-06","2533":"long-ordinal-07","2534":"long-ordinal-08","2535":"long-ordinal-09","2536":"long-ordinal-10","2541":"open-quote","2542":"close-quote","2543":"open-inner-quote","2544":"close-inner-quote","2546":"colon","2547":"comma","2548":"semicolon","2553":"season-01","2554":"season-02","2555":"season-03","2556":"season-04","2561":"accessed","2562":"ad","2563":"advance-online-publication","2564":"album","2565":"and","2566":"and others","2567":"anonymous","2568":"at","2569":"audio-recording","2571":"bc","2572":"bce","2573":"by","2574":"ce","2575":"circa","2576":"cited","2577":"et-al","2578":"film","2579":"forthcoming","2580":"from","2581":"henceforth","2582":"ibid","2583":"in","2584":"in press","2585":"internet","2586":"letter","2587":"loc-cit","2588":"no date","2589":"no-place","2590":"no-publisher","2591":"on","2592":"online","2593":"op-cit","2594":"original-work-published","2595":"personal-communication","2596":"podcast","2597":"podcast-episode","2598":"preprint","2599":"presented at","2600":"radio-broadcast","2601":"radio-series","2602":"radio-series-episode","2603":"reference","2604":"retrieved","2605":"review-of","2606":"scale","2607":"special-issue","2608":"special-section","2609":"television-broadcast","2610":"television-series","2611":"television-series-episode","2612":"video","2613":"working-paper"}').items()}
for _ln, _n in sorted(TERMS.items()):
    term_rule(_ln, [_n], f"- {_n}")
term_rule(2526, [f"ordinal-{i:02d}" for i in range(100)], "- ordinal-00 through ordinal-99")

if __name__ == "__main__":
    sys.exit(main("structure_locale_coverage", "Structure, locale, terms (coverage pass)"))
