#!/usr/bin/env python3
"""Coverage pass for options_sorting: spec statements not cited by check_options_sorting.py."""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from harness import (FAIL, JS_PARITY, PASS, Outcome, job, main, not_checkable, render, render_js, rule, style)  # noqa: E402

_V = "unobservable here: verified by scripts/formal_csl_disambiguation.py (Z3 + differential vs citeproc-js)"


def cases_out(cases):
    rs = [o.split("\n")[-1] if "citation" in c[1]["mode"] else o for o, c in zip(render([c[1] for c in cases]), cases)]
    jo = render_js([c[1] for c in cases])
    jo = jo and [o.split("\n")[-1] if "citation" in c[1]["mode"] else o for o, c in zip(jo, cases)]
    bad, par = [], []
    for i, (lab, _, exp) in enumerate(cases):
        if rs[i] == exp:
            continue
        line = f"{lab}: expected {exp!r}, got {rs[i]!r}" + (f", js {jo[i]!r}" if jo else "")
        (par if jo is not None and jo[i] == rs[i] else bad).append(line)
    n = len(cases)
    if bad:
        return Outcome(FAIL, f"{len(bad)}/{n} differ", n, bad[:5])
    if par:
        return Outcome(JS_PARITY, f"{len(par)}/{n} follow citeproc-js", n, par[:5])
    return Outcome(PASS, "", n)


def book(i, fam, given, y=2000, **kw):
    d = {"id": i, "type": "book", "title": "T" + i, "author": [{"family": fam, "given": given}] if fam else [],
         "issued": {"date-parts": [[y]]}}
    d.update(kw)
    return d


# ---- options placement (1574-1579) ----
def placement():
    items = [{"id": "a", "type": "book", "title": "T",
              "author": [{"family": "Doe", "given": "John"}, {"family": "Roe", "given": "Jane"}]}]
    lay = '<names variable="author"><name form="short"/></names>'
    cases = []
    for lab, kw in (("style", dict(style_attrs='et-al-min="2" et-al-use-first="1"')),
                    ("citation", dict(citation_attrs='et-al-min="2" et-al-use-first="1"'))):
        cases.append((lab + " cite", job(style(lay, lay, **kw), items), "Doe et al."))
    cases.append(("style bib", job(style(lay, lay, style_attrs='et-al-min="2" et-al-use-first="1"'), items,
                                   mode="bibliography"), "Doe et al."))
    cases.append(("bibliography only", job(style(lay, lay, bibliography_attrs='et-al-min="2" et-al-use-first="1"'), items,
                                           mode="bibliography"), "Doe et al."))
    cases.append(("bibliography only leaves cites", job(style(lay, lay, bibliography_attrs='et-al-min="2" et-al-use-first="1"'),
                                                        items), "Doe, Roe"))
    cases.append(("citation only leaves bib", job(style(lay, lay, citation_attrs='et-al-min="2" et-al-use-first="1"'), items,
                                                  mode="bibliography"), "Doe, Roe"))
    # locale option (on cs:locale): limit-day-ordinals-to-day-1 is parsed; check locale element accepted
    cases.append(("locale options accepted", job(style(lay, lay, locale_xml='<locale><style-options punctuation-in-quote="true"/></locale>'),
                                                 items), "Doe, Roe"))
    return cases


for rid, ln in (("place.citation-bib-style", (1574, 1575)), ("place.global-and-inheritable", (1576, 1577)),
                ("place.locale-options", (1578, 1579))):
    rule(rid, ln, "options set on cs:citation / cs:bibliography / cs:style (inheritable name options on all three); locale options on cs:locale",
         "examples")(lambda: cases_out(placement()))

# ---- disambiguation: order and activation ----
for rid, ln, q in (("disamb.method1", (1590, 1590), "1. Expand names (adding initials or full given names)"),
                   ("disamb.method2", (1591, 1591), "2. Show more names"),
                   ("disamb.method3", (1592, 1592), "3. Render the cite with the disambiguate attribute of cs:choose conditions testing true"),
                   ("disamb.method4", (1593, 1593), "4. Add a year-suffix"),
                   ("disamb.activation", (1597, 1597), "The four disambiguation methods can be individually activated"),
                   ("disamb.rule-all-names", (1631, 1635), "all-names: dual purpose, all ambiguous names in all cites"),
                   ("disamb.rule-all-names-initials", (1637, 1639), "all-names-with-initials"),
                   ("disamb.rule-primary-name", (1641, 1642), "primary-name"),
                   ("disamb.rule-primary-initials", (1644, 1645), "primary-name-with-initials"),
                   ("disamb.rules-heading", (1628, 1629), "Given Name Disambiguation Rules: allowed values")):
    not_checkable(rid, ln, q, _V)


# ---- name expansion steps (1620-1626) ----
def expansion():
    def j(name_attrs, form):
        st = style('<names variable="author"><name form="%s" %s/></names>' % (form, name_attrs))
        return job(st, [book("a", "Doe", "John")])
    return [("short", j('initialize-with=". "', "short"), "Doe"),
            ("1(a) long with initialize-with", j('initialize-with=". "', "long"), "J. Doe"),
            ("1(b) initialize=false", j('initialize-with=". " initialize="false"', "long"), "John Doe"),
            ("2 no initialize-with", j("", "long"), "John Doe"),
            ("1 default initialize=true", j('initialize-with=". " initialize="true"', "long"), "J. Doe")]


rule("disamb.expand-1", (1620, 1620), "If initialize-with is set and initialize has its default of true", "examples")(lambda: cases_out(expansion()))
rule("disamb.expand-1a", (1622, 1622), "(a) rendering with form long instead of short: Doe becomes J. Doe", "examples")(lambda: cases_out(expansion()))
rule("disamb.expand-1b", (1624, 1624), "(b) initialize false: J. Doe becomes John Doe", "examples")(lambda: cases_out(expansion()))
rule("disamb.expand-2", (1626, 1626), "(2) initialize-with not set: form long gives John Doe", "examples")(lambda: cases_out(expansion()))


# ---- collapse intro (1702-1704) ----
def collapse_intro():
    cases = []
    items = [{"id": f"i{k}", "type": "book", "title": f"T{k}"} for k in range(1, 6)]
    st = style('<text variable="citation-number"/>', citation_attrs='collapse="citation-number"',
               layout_attrs='prefix="[" suffix="]" delimiter=", "')
    cases.append(("numeric range", job(st, items, clusters=[{"id": "c0", "noteIndex": 0, "items": [{"id": f"i{k}"} for k in range(1, 6)]}, {"id": "c", "noteIndex": 0, "items": [{"id": f"i{k}"} for k in (1, 2, 3, 5)]}]),
                  "[1\u20133, 5]"))
    lay = ('<group delimiter=" "><names variable="author"><name form="short"/></names>'
           '<date variable="issued"><date-part name="year"/></date></group>')
    st2 = style(lay, citation_attrs='collapse="year"', layout_attrs='prefix="(" suffix=")" delimiter="; "')
    cases.append(("author-date group", job(st2, [book("a", "Doe", "J", 2000), book("b", "Doe", "J", 2001)]), "(Doe 2000, 2001)"))
    return cases


rule("collapse.intro", (1702, 1704), "cite groups (author-date) and numeric cite ranges can be collapsed via collapse; delimiters customised",
     "examples")(lambda: cases_out(collapse_intro()))

# ---- subsequent-author-substitute examples (1818-1879) ----
NM = ('<names variable="author"><name and="symbol" delimiter=", " delimiter-precedes-last="never" form="short" '
      'et-al-min="4" et-al-use-first="2" delimiter-precedes-et-al="never"/></names>')
LOC = '<locale><terms><term name="et-al">et al</term></terms></locale>'


def pair(a, b, rule_):
    items = [{"id": "x", "type": "book", "title": "x", "author": [{"family": f, "given": "G"} for f in a], "issued": {"date-parts": [[2001]]}},
             {"id": "y", "type": "book", "title": "y", "author": [{"family": f, "given": "G"} for f in b], "issued": {"date-parts": [[2002]]}}]
    st = style('<text variable="title"/>',
               NM + '<text value=". "/><date variable="issued"><date-part name="year"/></date><text value="."/>',
               bibliography_attrs=f'subsequent-author-substitute="---" subsequent-author-substitute-rule="{rule_}"', locale_xml=LOC)
    return job(st, items, mode="bibliography")


SMM = ["Doe", "Stevens", "Miller"]
DWE = ["Doe", "Williams", "Xx", "Yy"]
EXP = {  # (entry 2004 after identical 2003, entry 2006 after identical 2005)
    "complete-all": ("Doe, Stevens & Miller. 2001.\n---. 2002.", "Doe, Williams et al. 2001.\n---. 2002."),
    "complete-each": ("Doe, Stevens & Miller. 2001.\n---, --- & ---. 2002.", "Doe, Williams et al. 2001.\n---, --- et al. 2002."),
    "partial-each": ("Doe, Stevens & Miller. 2001.\n---, --- & ---. 2002.", "Doe, Williams et al. 2001.\n---, --- et al. 2002."),
    "partial-first": ("Doe, Stevens & Miller. 2001.\n---, Stevens & Miller. 2002.", "Doe, Williams et al. 2001.\n---, Williams et al. 2002."),
}


def sas(r):
    return cases_out([(f"{r} stevens", pair(SMM, SMM, r), EXP[r][0]), (f"{r} williams", pair(DWE, DWE, r), EXP[r][1])])


rule("sas.partial-first-def", (1818, 1819), "partial-first: as partial-each, but substitution limited to the first name", "examples")(lambda: sas("partial-first"))
rule("sas.example-intro", (1821, 1821), "For example, take the following bibliographic entries", "examples (entries rendered, no substitution)")(
    lambda: cases_out([("plain", job(style('<text variable="title"/>', NM + '<text value=". "/><date variable="issued"><date-part name="year"/></date><text value="."/>',
                                          locale_xml=LOC),
                                    [{"id": "x", "type": "book", "title": "x", "author": [{"family": f, "given": "G"} for f in SMM],
                                      "issued": {"date-parts": [[2003]]}}], mode="bibliography"), "Doe, Stevens & Miller. 2003.")]))
rule("sas.complete-all-example", (1834, 1835), "complete-all example", "examples")(lambda: sas("complete-all"))
rule("sas.complete-each-example", (1848, 1849), "complete-each example", "examples")(lambda: sas("complete-each"))
rule("sas.partial-each-example", (1862, 1863), "partial-each example", "examples")(lambda: sas("partial-each"))
rule("sas.partial-first-example", (1876, 1877), "partial-first example", "examples")(lambda: sas("partial-first"))
for ln in (1771, 1823, 1837, 1851, 1865, 1879):
    not_checkable(f"lit.block-{ln}", (ln, ln), "literal block marker '::' introducing an example",
                  "informative: reStructuredText literal-block marker; the example content is checked by the neighbouring rules")

# ---- names-use-first etc. overriding subsequent variants (2069-2070) ----
not_checkable("sort.names-override-subsequent", (2069, 2070),
              "names-use-first/-use-last override et-al-use-first / et-al-subsequent-use-first ... (corresponding et-al-min/et-al-subsequent-min)",
              "unobservable: sort keys are computed once per item, independent of cite position, so the subsequent-cite et-al variants cannot be distinguished; the et-al-min/use-first/use-last overrides are checked in check_options_sorting.py")

sys.exit(main("options_sorting_coverage", "Citation/bibliography options and sorting (coverage pass)"))
