#!/usr/bin/env python3
"""Coverage pass for the formatting area (spec lines 2163-2424)."""
from __future__ import annotations

import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from harness import Outcome, FAIL, JS_PARITY, PASS, job, main, not_checkable, render, render_js, rule, style, expect_all  # noqa: E402

IT = {"id": "i1", "type": "book", "title": "The Title", "volume": "3",
      "author": [{"family": "Doe", "given": "Jane"}], "issued": {"date-parts": [[2000, 3, 15]]}}


def cit(layout, items=None, fmt="html", **sk):
    return job(style(layout, **sk), items or [IT], fmt=fmt)


def pred_cases(cases):
    """(label, job, pred) -> FAIL / JS-PARITY / PASS."""
    rs = render([c[1] for c in cases])
    jo = render_js([c[1] for c in cases])
    bad, par = [], []
    for i, (l, _, p) in enumerate(cases):
        if p(rs[i]):
            continue
        line = f"{l}: got {rs[i]!r}, js {jo[i]!r}" if jo else f"{l}: got {rs[i]!r}"
        (par if jo and jo[i] == rs[i] else bad).append(line)
    if bad:
        return Outcome(FAIL, f"{len(bad)}/{len(cases)} violate", len(cases), bad[:5])
    if par:
        return Outcome(JS_PARITY, f"{len(par)}/{len(cases)} violate exactly as citeproc-js", len(cases), par[:5])
    return Outcome(PASS, "", len(cases))


def strip_tags(s):
    return re.sub(r"<[^>]*>", "", s)


def value_rule(attr, value, line, default):
    def run():
        base = render([cit('<text variable="title"/>')])[0]
        out = render([cit(f'<text variable="title" {attr}="{value}"/>')])[0]
        if default:
            # explicit default must render the same visible text with no active style
            return pred_cases([(f"{attr}={value}", cit(f'<text variable="title" {attr}="{value}"/>'),
                                lambda o: strip_tags(o) == "The Title" and not re.search(
                                    r"<(i|b|sup|sub)>|italic|oblique|small-caps|bold|lighter|underline|vertical-align:(super|sub)", o))])
        return pred_cases([(f"{attr}={value}", cit(f'<text variable="title" {attr}="{value}"/>'),
                            lambda o: o != base and strip_tags(o) == "The Title")])
    return run


for (attr, val, line, default) in [
    ("font-style", "normal", 2173, True), ("font-style", "italic", 2174, False), ("font-style", "oblique", 2175, False),
    ("font-variant", "normal", 2180, True), ("font-variant", "small-caps", 2181, False),
    ("font-weight", "normal", 2186, True), ("font-weight", "bold", 2187, False), ("font-weight", "light", 2188, False),
    ("text-decoration", "none", 2193, True), ("text-decoration", "underline", 2194, False),
    ("vertical-align", "baseline", 2199, True), ("vertical-align", "sup", 2200, False), ("vertical-align", "sub", 2201, False),
]:
    rule(f"cov.fmt.{attr}.{val}", (line, line), f'{attr} "{val}"' + (" (default)" if default else ""),
         "example: explicit value renders (default: no active style; non-default: html markup differs)")(
        value_rule(attr, val, line, default))


def attr_header_rule(attr, line):
    def run():
        vals = {"font-style": ["italic"], "font-variant": ["small-caps"], "font-weight": ["bold"],
                "text-decoration": ["underline"], "vertical-align": ["sup"]}[attr]
        return pred_cases([(attr, cit(f'<text variable="title" {attr}="{vals[0]}"/>'),
                            lambda o: strip_tags(o) == "The Title" and o != "The Title")])
    return run


for attr, l1, l2 in [("font-style", 2170, 2171), ("font-weight", 2183, 2184), ("text-decoration", 2190, 2191),
                     ("vertical-align", 2196, 2197)]:
    rule(f"cov.fmt.{attr}.header", (l1, l2), f"{attr} sets the style, with values", "example: a non-default value applies")(
        attr_header_rule(attr, l1))

KIND = {
    "et-al": '<names variable="author"><name et-al-min="1" et-al-use-first="1"/><et-al {a}/></names>',
    "group": '<group {a}><text variable="title"/></group>',
    "label": '<label variable="locator" {a}/>',
    "name": '<names variable="author"><name {a}/></names>',
    "name-part": '<names variable="author"><name><name-part name="family" {a}/></name></names>',
    "names": '<names variable="author" {a}><name/></names>',
    "number": '<number variable="volume" {a}/>',
    "text": '<text variable="title" {a}/>',
}
CL = [{"id": "c1", "noteIndex": 0, "items": [{"id": "i1", "locator": "5", "label": "page"}]}]
IT3 = dict(IT, author=[{"family": "Doe", "given": "Jane"}, {"family": "Roe", "given": "Rick"}])


def fmt_on(kinds):
    def run():
        cases = []
        for k in kinds:
            if k == "layout":
                j = cit('<text variable="title"/>', layout_attrs='font-weight="bold"')
            else:
                j = job(style(KIND[k].format(a='font-weight="bold"')), [IT3], fmt="html", clusters=CL)
            cases.append((k, j, lambda o: "<b>" in o))
        return pred_cases(cases)
    return run


rule("cov.fmt.elements-a", (2167, 2167), "cs:et-al, cs:group, cs:label, cs:layout, cs:name accept formatting",
     "exhaustive: bold on each element yields <b>")(fmt_on(["et-al", "group", "label", "layout", "name"]))
rule("cov.fmt.elements-b", (2168, 2168), "cs:name-part, cs:names, cs:number, cs:text accept formatting",
     "exhaustive: bold on each element yields <b>")(fmt_on(["name-part", "names", "number", "text"]))


@rule("cov.aff.elements-b", (2209, 2209), "prefix/suffix on cs:group, cs:label, cs:layout, cs:name, cs:name-part",
      "exhaustive: prefix/suffix rendered on each element")
def _():
    cases = []
    for k in ["group", "label", "name", "name-part"]:
        j = job(style(KIND[k].format(a='prefix="[" suffix="]"'), ), [IT3], fmt="text", clusters=CL)
        cases.append((k, j, lambda o: "[" in o and "]" in o))
    cases.append(("layout", cit('<text variable="title"/>', fmt="text", layout_attrs='prefix="[" suffix="]"'),
                  lambda o: o == "[The Title]"))
    return pred_cases(cases)


not_checkable("cov.disp.examples-header", (2263, 2263), "**Examples**", "informative: heading for the display examples")
not_checkable("cov.disp.output-intro", (2310, 2310), "The output of this example would look like:",
              "informative: introduces the illustrative table of example B")


@rule("cov.disp.example-B-table", (2312, 2324), "table: Author1 block, then year/title rows per publication",
      "example: two authors x two items with example B layout; html blocks in the table's order")
def _():
    its = []
    for a, (n, fam) in enumerate([(1, "Alpha"), (2, "Beta")]):
        for k in range(2):
            its.append({"id": f"{fam}{k}", "type": "book", "title": f"title{a*2+k+1}",
                        "author": [{"family": fam}], "issued": {"date-parts": [[2000 + a * 2 + k + 1]]}})
    lay = ('<group display="block"><names variable="author"><name/></names></group>'
           '<group display="left-margin"><date variable="issued"><date-part name="year"/></date></group>'
           '<group display="right-inline"><text variable="title"/></group>')
    st = style("<text variable='title'/>", lay, bibliography_attrs='subsequent-author-substitute=""',
               bibliography_sort='<sort><key variable="author"/><key variable="issued"/></sort>')
    j = job(st, its, mode="bibliography", fmt="html")
    def p(o):
        o = re.sub(r">\s+<", "><", o)
        names = [m for m in re.findall(r'csl-block">([^<]*)<', o)]
        rows = re.findall(r'csl-left-margin">([^<]*)<.*?csl-right-inline">([^<]*)<', o)
        return names == ["Alpha", "Beta"] and rows == [("2001", "title1"), ("2002", "title2"), ("2003", "title3"), ("2004", "title4")]
    return pred_cases([("table", j, p)])


@rule("cov.case.title-value", (2371, 2371), '"title": renders text in title case', "example: English title lowercased words capitalized")
def _():
    return expect_all([("title", cit('<text variable="title" text-case="title"/>',
                                     [dict(IT, title="a tale of two cities")], fmt="text"), "A Tale of Two Cities")])


@rule("cov.case.title-english-only", (2412, 2412), "title case conversion only affects English-language items",
      "example: language de untouched, en converted")
def _():
    lay = '<text variable="title" text-case="title"/>'
    return expect_all([
        ("de", cit(lay, [dict(IT, title="a tale of two cities", language="de")], fmt="text"), "a tale of two cities"),
        ("en", cit(lay, [dict(IT, title="a tale of two cities", language="en")], fmt="text"), "A Tale of Two Cities"),
    ])


if __name__ == "__main__":
    sys.exit(main("formatting_coverage", "formatting (coverage pass)"))
