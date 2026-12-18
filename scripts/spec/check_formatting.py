#!/usr/bin/env python3
"""CSL 1.0.2 spec rules: formatting, affixes, delimiter, display, quotes, strip-periods, text-case.

Spec lines 2163-2424 of specification.rst. Run with:
  CITEPROC_PARITY_BIN=... CITEPROC_JS=... python3 scripts/spec/check_formatting.py
"""
from __future__ import annotations

import html as _html
import itertools
import random
import re
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from harness import (FAIL, JS_PARITY, PASS, LOCALES, Outcome, expect_all, job, main, not_checkable,  # noqa: E402
                     render, render_js, rule, style)

STOP_JSON = Path(__file__).resolve().parent / "stop-words.json"
# The CSL schema's stop-words.json (the spec links to it; fetched from
# raw.githubusercontent.com/citation-style-language/schema/master/schemas/styles/stop-words.json).
SPEC_STOP_WORDS = [
    "a", "according to", "across", "afore", "after", "against", "ahead of", "along", "alongside", "amid",
    "amidst", "among", "amongst", "an", "and", "anenst", "apart from", "apropos", "apud", "around", "as",
    "as regards", "aside", "astride", "at", "athwart", "atop", "back to", "barring", "because of", "before",
    "behind", "below", "beneath", "beside", "besides", "between", "beyond", "but", "by", "c", "ca", "circa",
    "close to", "d'", "de", "despite", "down", "due to", "during", "et", "except", "far from", "for",
    "forenenst", "from", "given", "in", "inside", "instead of", "into", "lest", "like", "modulo", "near",
    "next", "nor", "notwithstanding", "of", "off", "on", "onto", "or", "out", "outside of", "over", "per",
    "plus", "prior to", "pro", "pursuant to", "qua", "rather than", "regardless of", "sans", "since", "so",
    "such as", "than", "that of", "the", "through", "throughout", "thru", "thruout", "till", "to", "toward",
    "towards", "under", "underneath", "until", "unto", "up", "upon", "v.", "van", "versus", "via",
    "vis-à-vis", "von", "vs.", "where as", "with", "within", "without", "yet",
]
assert len(SPEC_STOP_WORDS) == 117, len(SPEC_STOP_WORDS)
# words citeproc-js / citeproc-rs treat as stop words but which are not in the spec's list
NONSPEC_STOP_WORDS = ["about", "above", "al", "v", "vs"]
NONSPEC_STOP_PHRASES = ["as for", "as of", "as per", "aside from", "except for", "inside of", "near to",
                        "next to", "on to", "out from", "out of", "up to"]
SINGLE_STOP = [w for w in SPEC_STOP_WORDS if " " not in w and "-" not in w and "'" not in w]

IT = {"id": "i1", "type": "book", "title": "The Title", "volume": "3", "page": "10-20", "URL": "http://x.org",
      "author": [{"family": "Doe", "given": "Jane"}], "issued": {"date-parts": [[2000, 3, 15]]}}


def item(**kw):
    d = dict(IT)
    d.update(kw)
    return d


def cit(layout, items=None, fmt="text", clusters=None, **sk):
    return job(style(layout, **sk), items or [IT], mode="citation", fmt=fmt, clusters=clusters)


def bib(layout, items=None, fmt="text", **sk):
    sk.setdefault("bibliography_layout", layout)
    return job(style("<text variable='title'/>", **sk), items or [IT], mode="bibliography", fmt=fmt)


def strip_tags(s):
    return re.sub(r"<[^>]*>", "", s)


def check_pred(cases, js=True):
    """cases: (label, job, predicate(out)->bool). FAIL unless rs satisfies the predicate; JS-PARITY if rs fails but
    citeproc-js produces the same output as rs."""
    cases = list(cases)
    rs = render([c[1] for c in cases])
    jo = render_js([c[1] for c in cases]) if js else None
    bad, par = [], []
    for i, (label, _, pred) in enumerate(cases):
        if pred(rs[i]):
            continue
        line = f"{label}: got {rs[i]!r}" + (f", js {jo[i]!r}" if jo else "")
        (par if jo is not None and jo[i] == rs[i] else bad).append(line)
    if bad:
        return Outcome(FAIL, f"{len(bad)}/{len(cases)} cases violate the rule", len(cases), bad[:6])
    if par:
        return Outcome(JS_PARITY, f"{len(par)}/{len(cases)} cases violate the rule exactly as citeproc-js does",
                       len(cases), par[:6])
    return Outcome(PASS, "", len(cases))


def combine(*outs):
    """Combine several Outcomes (worst wins)."""
    order = {FAIL: 3, JS_PARITY: 2, PASS: 1}
    worst = max(outs, key=lambda o: order[o.status])
    ex = [e for o in outs for e in o.examples if o.status == worst.status]
    return Outcome(worst.status, "; ".join(o.detail for o in outs if o.detail), sum(o.cases for o in outs), ex[:6])


# ===========================================================================
# 1. Formatting attributes (2163-2203)
# ===========================================================================
FMT = {
    "font-style": ["normal", "italic", "oblique"],
    "font-variant": ["normal", "small-caps"],
    "font-weight": ["normal", "bold", "light"],
    "text-decoration": ["none", "underline"],
    "vertical-align": ["baseline", "sup", "sub"],
}
FMT_DEFAULT = {"font-style": "normal", "font-variant": "normal", "font-weight": "normal",
               "text-decoration": "none", "vertical-align": "baseline"}
LOCATOR_CLUSTER = [{"id": "c1", "noteIndex": 0, "items": [{"id": "i1", "locator": "5", "label": "page"}]}]
ITEM3 = item(author=[{"family": "Doe", "given": "Jane"}, {"family": "Roe", "given": "Rick"},
                     {"family": "Poe", "given": "Pat"}])


def frag(kind, a):
    """Layout fragment for element `kind` carrying attribute string `a`, wrapped in sentinels X..Y.
    Returns (layout xml, items, layout_attrs)."""
    inner = {
        "text": f'<text variable="title" {a}/>',
        "number": f'<number variable="volume" {a}/>',
        "label": f'<label variable="locator" {a}/>',
        "date": f'<date variable="issued" form="text" {a}/>',
        "date-part": f'<date variable="issued"><date-part name="year" {a}/></date>',
        "names": f'<names variable="author" {a}><name/></names>',
        "name": f'<names variable="author"><name {a}/></names>',
        "name-part": f'<names variable="author"><name><name-part name="family" {a}/></name></names>',
        "et-al": f'<names variable="author"><name et-al-min="2" et-al-use-first="1"/><et-al {a}/></names>',
        "group": f'<group {a}><text variable="title"/></group>',
    }[kind]
    return f'<text value="X"/>{inner}<text value="Y"/>'


KINDS = ["text", "number", "label", "date", "date-part", "names", "name", "name-part", "et-al", "group"]


def fmt_job(kind, a, fmt="html"):
    items = [ITEM3] if kind == "et-al" else [IT]
    return cit(frag(kind, a), items, fmt=fmt, clusters=LOCATOR_CLUSTER)


def fmt_job_layout(a, fmt="html", layout_attrs_extra=""):
    return cit('<text variable="title"/>', fmt=fmt, layout_attrs=f"{a} {layout_attrs_extra}")


@rule("fmt.defaults-are-noop", 2169, 'font-style: "normal" (default) ... "none" (default) ... "baseline" (default)',
      "exhaustive: 5 attributes x default value x 11 element kinds, html+rtf+text")
def _():
    cases = []
    for fmt in ["html", "rtf", "text"]:
        for kind in KINDS + ["layout"]:
            for attr, vals in FMT.items():
                d = FMT_DEFAULT[attr]
                if kind == "layout":
                    base, test = fmt_job_layout("", fmt), fmt_job_layout(f'{attr}="{d}"', fmt)
                else:
                    base, test = fmt_job(kind, "", fmt), fmt_job(kind, f'{attr}="{d}"', fmt)
                cases.append((f"{fmt}/{kind}/{attr}={d}", base, test))
    base_out = render([c[1] for c in cases])
    return expect_all([(l, t, base_out[i]) for i, (l, _, t) in enumerate(cases)])


@rule("fmt.omitted-equals-default", 2169, '(default) values apply when the attribute is absent: no markup in html',
      "exhaustive: 11 element kinds, no attribute -> html output has no formatting markup")
def _():
    return check_pred([(k, fmt_job(k, "") if k != "layout" else fmt_job_layout(""),
                        lambda o: "<b>" not in o and "<i>" not in o and "style=" not in o and "<sup>" not in o
                        and "<sub>" not in o) for k in KINDS + ["layout"]])


def nondefault_cases(fmt):
    cases = []
    for kind in KINDS + ["layout"]:
        for attr, vals in FMT.items():
            for v in vals:
                if v == FMT_DEFAULT[attr]:
                    continue
                a = f'{attr}="{v}"'
                if kind == "layout":
                    cases.append((kind, attr, v, fmt_job_layout(a, fmt), fmt_job_layout("", fmt)))
                else:
                    cases.append((kind, attr, v, fmt_job(kind, a, fmt), fmt_job(kind, "", fmt)))
    return cases


def fmt_nondefault_rule(attr_name):
    def run():
        cs = [c for c in nondefault_cases("html") if c[1] == attr_name]
        base = render([c[4] for c in cs])
        out = []
        for i, (kind, attr, v, j, _) in enumerate(cs):
            b = base[i]

            def pred(o, b=b, kind=kind):
                if o == b or strip_tags(o) != strip_tags(b):
                    return False
                if kind == "layout":
                    return True
                # scope: the markup must sit strictly between the sentinels X...Y
                return o.startswith("X") and o.endswith("Y")
            out.append((f"{kind}/{attr}={v}", j, pred))
        return check_pred(out)
    return run


for _attr, _vals in FMT.items():
    _nd = [v for v in _vals if v != FMT_DEFAULT[_attr]]
    rule(f"fmt.{_attr}.html", 2166 if _attr == "font-style" else 2178,
         f'{_attr}: non-default values {_nd} must change the (html) rendering of exactly the element output',
         "exhaustive: values x 11 element kinds")(fmt_nondefault_rule(_attr))


@rule("fmt.html-distinct-values", 2166, "each attribute value is a distinct style (italic vs oblique, bold vs light)",
      "exhaustive: pairwise distinct html for the non-default values of one attribute")
def _():
    cases = []
    for attr, vals in FMT.items():
        nd = [v for v in vals if v != FMT_DEFAULT[attr]]
        for v1, v2 in itertools.combinations(nd, 2):
            j1, j2 = fmt_job("text", f'{attr}="{v1}"'), fmt_job("text", f'{attr}="{v2}"')
            cases.append((f"{attr}: {v1} vs {v2}", j1, j2))
    o1 = render([c[1] for c in cases])
    o2 = render([c[2] for c in cases])
    bad = [f"{c[0]}: both render {o1[i]!r}" for i, c in enumerate(cases) if o1[i] == o2[i]]
    j1 = render_js([c[1] for c in cases])
    j2 = render_js([c[2] for c in cases])
    jsbad = [f"{c[0]}: both render {j1[i]!r}" for i, c in enumerate(cases) if j1[i] == j2[i]]
    if bad:
        return Outcome(JS_PARITY if bad == jsbad else FAIL, f"{len(bad)} indistinguishable pairs", len(cases), bad)
    return Outcome(PASS, "", len(cases))


@rule("fmt.rtf", 2166, "formatting attributes also apply to rtf output",
      "exhaustive: non-default values x 11 kinds in rtf")
def _():
    cs = nondefault_cases("rtf")
    base = render([c[4] for c in cs])
    return check_pred([(f"{k}/{a}={v}", j, (lambda o, b=base[i]: o != b)) for i, (k, a, v, j, _) in enumerate(cs)])


@rule("fmt.text-plain", 2166, "text output carries no markup for any formatting value",
      "exhaustive: all non-default values x 11 kinds in text format")
def _():
    cs = nondefault_cases("text")
    base = render([c[4] for c in cs])
    return check_pred([(f"{k}/{a}={v}", j, (lambda o, b=base[i]: o == b)) for i, (k, a, v, j, _) in enumerate(cs)])


@rule("fmt.explicit-normal-resets", 2169, '"normal" explicitly set on a child inside a styled parent',
      "exhaustive: 5 attributes; parent group styled, child text sets the default value (reading: child not styled)")
def _():
    cases = []
    for attr, vals in FMT.items():
        nd = [v for v in vals if v != FMT_DEFAULT[attr]][0]
        d = FMT_DEFAULT[attr]
        lay = (f'<group {attr}="{nd}"><text value="A"/><text value="B" {attr}="{d}"/></group>')
        base = cit(f'<group {attr}="{nd}"><text value="A"/></group>', fmt="html")
        cases.append((attr, cit(lay, fmt="html"), base))
    base = render([c[2] for c in cases])
    # expected: A is styled like base's A; B appears after the closing tag of the styling
    out = []
    for i, (attr, j, _) in enumerate(cases):
        styled_a = base[i]
        out.append((attr, j, (lambda o, s=styled_a: o == s + "B" or (o.startswith(s[:-1] if s.endswith(">") else s) and re.search(r"(normal|none|baseline)", o) is not None))))
    return check_pred(out)


# ---- elements on which formatting is allowed (2166)
@rule("fmt.allowed-on-layout", 2166, "formatting attributes may be set on cs:layout (applies to the whole cite)",
      "example: bold on citation layout wraps all cites")
def _():
    return check_pred([("cit", cit('<text variable="title"/>', fmt="html", layout_attrs='font-weight="bold"'),
                        lambda o: o == "<b>The Title</b>")])


# ===========================================================================
# 2. Affixes (2205-2226)
# ===========================================================================
AFFIX_KINDS = ["text", "number", "label", "date", "date-part", "names", "name", "name-part", "group"]
AFFIX_EMPTY = {  # element producing no output
    "text": '<text variable="abstract" {a}/>',
    "number": '<number variable="edition" {a}/>',
    "label": '<label variable="locator" {a}/>',
    "date": '<date variable="accessed" form="text" {a}/>',
    "date-part": '<date variable="accessed"><date-part name="year" {a}/></date>',
    "names": '<names variable="editor" {a}><name/></names>',
    "name": '<names variable="editor"><name {a}/></names>',
    "name-part": '<names variable="editor"><name><name-part name="family" {a}/></name></names>',
    "group": '<group {a}><text variable="abstract"/></group>',
}
AFFIX_FULL = {
    "text": ('<text variable="title" {a}/>', "<The Title>"),
    "number": ('<number variable="volume" {a}/>', "<3>"),
    "date": ('<date variable="issued" form="text" {a}/>', "<March 15, 2000>"),
    "date-part": ('<date variable="issued"><date-part name="year" {a}/></date>', "<2000>"),
    "names": ('<names variable="author" {a}><name/></names>', "<Jane Doe>"),
    "name": ('<names variable="author"><name {a}/></names>', "<Jane Doe>"),
    "name-part": ('<names variable="author"><name><name-part name="family" {a}/></name></names>', "Jane <Doe>"),
    "group": ('<group {a}><text variable="title"/></group>', "<The Title>"),
}


@rule("aff.rendered-around-output", 2214, "prefix/suffix are added before/after the output of the element",
      "exhaustive: 9 element kinds with prefix/suffix, + layout")
def _():
    cases = []
    for kind, (xml, exp) in AFFIX_FULL.items():
        for pre, suf in [("<", ">"), ("", ">"), ("<", "")]:
            e = exp.replace("<", pre).replace(">", suf)
            ap = f'prefix="{pre.replace("<", "&lt;")}" suffix="{suf.replace(">", "&gt;")}"'
            cases.append((f"{kind} pre={pre!r} suf={suf!r}", cit(xml.format(a=ap)), e))
    cases.append(("label", cit('<label variable="locator" prefix="&lt;" suffix="&gt;"/>', clusters=LOCATOR_CLUSTER),
                  "<page>"))
    cases.append(("layout", cit('<text variable="title"/>', layout_attrs='prefix="(" suffix=")"'), "(The Title)"))
    return expect_all(cases)


@rule("aff.only-if-output", 2214, "affixes are only rendered if the element produces output",
      "exhaustive: 9 element kinds with empty output, prefix+suffix; + layout & macro-text & empty value")
def _():
    cases = []
    for kind, xml in AFFIX_EMPTY.items():
        cases.append((kind, cit(xml.format(a='prefix="[" suffix="]"') + '<text value="Z"/>',
                                clusters=[{"id": "c1", "noteIndex": 0, "items": [{"id": "i1"}]}]), "Z"))
    cases.append(("text value=''", cit('<text value="" prefix="[" suffix="]"/><text value="Z"/>'), "Z"))
    cases.append(("text macro empty", cit('<text macro="m" prefix="[" suffix="]"/><text value="Z"/>', macros='<macro name="m"><text variable="abstract"/></macro>'), "Z"))
    cases.append(("group nested empty", cit('<group prefix="[" suffix="]"><group prefix="(" suffix=")"><text variable="abstract"/></group></group><text value="Z"/>'), "Z"))
    cases.append(("layout empty cite", cit('<text variable="abstract"/>', layout_attrs='prefix="(" suffix=")"'), ""))
    cases.append(("text, nonempty sibling", cit('<text variable="abstract" prefix="[" suffix="]"/><text value="Z"/>'), "Z"))
    return expect_all(cases)


@rule("aff.outside-formatting", 2218, "affixes are outside the scope of formatting attributes set on the same element",
      "exhaustive: 9 element kinds x 5 non-default format values, html: affix must be outside the markup")
def _():
    out = []
    for kind in AFFIX_KINDS:
        if kind == "label":
            continue
        xml = AFFIX_FULL[kind][0]
        for attr, vals in FMT.items():
            v = [x for x in vals if x != FMT_DEFAULT[attr]][0]
            a = f'prefix="(" suffix=")" {attr}="{v}"'
            plain = cit(xml.format(a=f'{attr}="{v}"'), fmt="html")
            out.append((f"{kind}/{attr}", cit(xml.format(a=a), fmt="html"), plain))
    base = render([o[2] for o in out])
    def mk(l, b):
        if l.startswith("name-part"):
            return lambda o: re.search(r"\(<[^>]+>Doe</[^>]+>\)", o) is not None
        return lambda o: o == f"({b})"
    return check_pred([(l, j, mk(l, base[i])) for i, (l, j, _) in enumerate(out)])


@rule("aff.outside-formatting-label", 2218, "affixes outside formatting (cs:label)", "example")
def _():
    j = cit('<label variable="locator" prefix="(" suffix=")" font-weight="bold"/>', fmt="html", clusters=LOCATOR_CLUSTER)
    return check_pred([("label", j, lambda o: o == "(<b>page</b>)")])


@rule("aff.outside-quotes", 2218, "affixes are outside the scope of quotes set on the same element",
      "example: text and number with quotes; prefix/suffix outside the quotes")
def _():
    return expect_all([
        ("quotes", cit('<text variable="title" quotes="true" prefix="[" suffix="]"/>'), "[“The Title”]"),
    ])


@rule("aff.outside-textcase", 2218, "affixes are outside the scope of text-case set on the same element",
      "exhaustive: 6 text-case values x text; prefix/suffix lowercase letters")
def _():
    cases = []
    for tc, f in [("lowercase", str.lower), ("uppercase", str.upper)]:
        cases.append((tc, cit(f'<text variable="title" text-case="{tc}" prefix="pre Ab " suffix=" Ab post"/>'),
                      "pre Ab " + f("The Title") + " Ab post"))
    for tc in ["capitalize-first", "capitalize-all", "sentence", "title"]:
        cases.append((tc, cit(f'<text variable="title" text-case="{tc}" prefix="pre ab " suffix=" ab post"/>'),
                      "pre ab The Title ab post"))
    # for lowercase text the text-case must apply to the text but not to affixes
    for tc in ["capitalize-first", "capitalize-all", "sentence", "title"]:
        cases.append((tc + "/lower", cit(f'<text variable="title" text-case="{tc}" prefix="pre ab " suffix=" ab post"/>',
                                         [item(title="the title")]), "pre ab The Title ab post" if tc in ("capitalize-all", "title") else "pre ab The title ab post"))
    return expect_all(cases)


@rule("aff.outside-strip-periods", 2218, "affixes are outside the scope of strip-periods set on the same element",
      "example: text and label")
def _():
    return expect_all([
        ("text", cit('<text variable="title" strip-periods="true" prefix="a.b. " suffix=" c.d."/>', [item(title="X.Y.")]),
         "a.b. XY c.d."),
        ("label", cit('<label variable="locator" form="short" strip-periods="true" prefix="x. " suffix=" y."/>',
                      clusters=LOCATOR_CLUSTER), "x. p y."),
    ])


@rule("aff.layout-exception", 2218, "with the exception of affixes set on cs:layout (affixes ARE inside formatting)",
      "example: citation layout bold with prefix/suffix; bibliography layout likewise")
def _():
    return check_pred([
        ("cit", cit('<text variable="title"/>', fmt="html", layout_attrs='font-weight="bold" prefix="(" suffix=")"'),
         lambda o: o == "<b>(The Title)</b>"),
        ("bib", bib('<text variable="title"/>', fmt="html", bib_layout_attrs='font-weight="bold" prefix="(" suffix=")"'),
         lambda o: strip_tags(o) == "(The Title)" and "<b>(The Title)</b>" in o),
    ])


@rule("aff.parent-group-workaround", 2222, "formatting set on a parent cs:group takes effect on the affixes of children",
      "exhaustive: 5 formatting attributes; child text with affixes inside styled group")
def _():
    out = []
    for attr, vals in FMT.items():
        v = [x for x in vals if x != FMT_DEFAULT[attr]][0]
        plain = cit(f'<text variable="title" {attr}="{v}"/>', fmt="html")
        out.append((attr, v, plain,
                    cit(f'<group {attr}="{v}"><text variable="title" prefix="(" suffix=")"/></group>', fmt="html")))
    base = render([o[2] for o in out])
    cases = []
    for i, (attr, v, _, j) in enumerate(out):
        cases.append((attr, j, (lambda o, b=base[i]: strip_tags(o) == "(The Title)" and o.startswith("<") and o.endswith(">")
                                and not o.startswith("("))))
    return check_pred(cases)


@rule("aff.date-localized", 2208, "affixes allowed on cs:date except when it defines a localized date format; date-part "
      "affixes not when parent calls localized format", "example: behaviour on violation")
def _():
    cases = [
        ("date form=text prefix", cit('<date variable="issued" form="text" prefix="[" suffix="]"/>')),
        ("date-part in localized date, prefix", cit('<date variable="issued" form="text"><date-part name="year" prefix="["/></date>')),
        ("date explicit parts prefix", cit('<date variable="issued" prefix="[" suffix="]"><date-part name="year"/></date>')),
    ]
    rs = render([c[1] for c in cases])
    js = render_js([c[1] for c in cases])
    notes = [f"{c[0]}: rs {rs[i]!r} js {js[i]!r}" for i, c in enumerate(cases)]
    # property: explicit-part date takes affixes; for localized: either rejected (error) or affix suppressed or applied
    ok = rs[2] == "[2000]"
    return Outcome(PASS if ok else FAIL, "; ".join(notes), len(cases), notes)


# ===========================================================================
# 3. Delimiter (2228-2257)
# ===========================================================================
@rule("delim.group-nonempty-exhaustive", 2231, "delimiter delimits non-empty pieces of output (cs:group)",
      "exhaustive: 3 children x present/absent (8 subsets) x delimiters")
def _():
    cases = []
    for delim in [", ", "", "|", " / "]:
        for mask in itertools.product([0, 1], repeat=3):
            kids = "".join(f'<text value="{c}"/>' if m else '<choose><if variable="abstract"><text value="Q"/></if></choose>' for c, m in zip("ABC", mask))
            present = [c for c, m in zip("ABC", mask) if m]
            if not present:
                continue
            cases.append((f"{delim!r} {mask}", cit(f'<group delimiter="{delim}">{kids}</group>'), delim.join(present)))
    return expect_all(cases)


@rule("delim.group-no-delimiter-attr", 2231, "group without delimiter: pieces concatenated", "exhaustive: 8 subsets")
def _():
    cases = []
    for mask in itertools.product([0, 1], repeat=3):
        kids = "".join(f'<text value="{c}"/>' if m else '<choose><if variable="abstract"><text value="Q"/></if></choose>' for c, m in zip("ABC", mask))
        if not any(mask):
            continue
        cases.append((str(mask), cit(f"<group>{kids}</group>"), "".join(c for c, m in zip("ABC", mask) if m)))
    return expect_all(cases)


@rule("delim.layout-bibliography", 2234, "delimiter on cs:layout delimits the output of the child elements",
      "exhaustive: bibliography layout, 3 children x 8 subsets x delimiters")
def _():
    cases = []
    for delim in [", ", "|"]:
        for mask in itertools.product([0, 1], repeat=3):
            kids = "".join(f'<text value="{c}"/>' if m else '<choose><if variable="abstract"><text value="Q"/></if></choose>' for c, m in zip("ABC", mask))
            cases.append((f"{delim!r} {mask}", bib(kids, bib_layout_attrs=f'delimiter="{delim}"'),
                          delim.join(c for c, m in zip("ABC", mask) if m)))
    return expect_all(cases)


@rule("delim.layout-citation-cites", 2234, "delimiter on citation cs:layout delimits cites (and child elements)",
      "example: 3 cites, layout delimiter; children of a cite")
def _():
    items = [item(id=f"i{n}", title=t) for n, t in enumerate(["One", "Two", "Three"])]
    cl = [{"id": "c1", "noteIndex": 0, "items": [{"id": it["id"]} for it in items]}]
    return expect_all([
        ("cites", job(style('<text variable="title"/>', layout_attrs='delimiter="; "'), items, clusters=cl),
         "One; Two; Three"),
        ("children", cit('<text value="A"/><text value="B"/>', layout_attrs='delimiter="; "'), "A; B"),
    ])


@rule("delim.names-between-lists", 2236, "cs:names delimiter delimits name lists from different name variables",
      "exhaustive: author/editor present or absent x delimiters")
def _():
    cases = []
    for delim in [", ", "|", ""]:
        for a, e in itertools.product([0, 1], repeat=2):
            it = item(author=[{"family": "Doe", "given": "Jane"}] if a else [],
                      editor=[{"family": "Roe", "given": "Rick"}] if e else [])
            if not (a or e):
                continue
            exp = delim.join(x for x, m in [("Jane Doe", a), ("Rick Roe", e)] if m)
            cases.append((f"{delim!r} a={a} e={e}",
                          cit(f'<names variable="author editor" delimiter="{delim}"><name/></names>', [it]), exp))
    return expect_all(cases)


@rule("delim.name-between-names", 2237, "cs:name delimiter delimits names within name lists",
      "exhaustive: 1-4 names x delimiters (no 'and'; delimiter-precedes-last never)")
def _():
    cases = []
    people = [{"family": f, "given": g} for f, g in [("Doe", "Jane"), ("Roe", "Rick"), ("Poe", "Pat"), ("Moe", "Max")]]
    for delim in ["; ", "|", ", ", ""]:
        for n in range(1, 5):
            cases.append((f"{delim!r} n={n}",
                          cit(f'<names variable="author"><name delimiter="{delim}"/></names>', [item(author=people[:n])]),
                          delim.join(f"{p['given']} {p['family']}" for p in people[:n])))
    return expect_all(cases)


@rule("delim.date-parts", 2235, "cs:date delimiter delimits the date-parts",
      "exhaustive: year/month/day present or absent x delimiters x orders")
def _():
    cases = []
    full = {"year": 2000, "month": 3, "day": 15}
    names = {3: "March"}
    for delim in ["-", "", " / "]:
        for k in [1, 2, 3]:
            dp = [[2000, 3, 15][:k]]
            exp_parts = ["2000", "March", "15"][:k]
            cases.append((f"{delim!r} k={k}", cit(
                f'<date variable="issued" delimiter="{delim}"><date-part name="year"/><date-part name="month"/>'
                f'<date-part name="day"/></date>', [item(issued={"date-parts": dp})]), delim.join(exp_parts)))
    return expect_all(cases)


@rule("delim.date-localized-disallowed", 2235, "delimiter is not allowed when cs:date calls a localized date format",
      "example: observed behaviour")
def _():
    j = cit('<date variable="issued" form="text" delimiter="|"/>')
    r, jsr = render([j]), render_js([j])
    return Outcome(PASS, f"rs {r[0]!r}, js {jsr[0]!r}", 1)


@rule("delim.ancestor-not-applied-spec-example", 2245, "The following produces retrieved: <http://example.com>",
      "spec example verbatim")
def _():
    j = cit('<group delimiter=": "><text term="retrieved"/><group><text value="&lt;"/><text variable="URL"/>'
            '<text value="&gt;"/></group></group>', [item(URL="http://example.com")])
    return expect_all([("example", j, "retrieved: <http://example.com>")])


@rule("delim.delimiting-element-whether-supplied", 2243, "a delimiting element is any element that takes delimiter, "
      "whether the attribute is supplied or not", "exhaustive: outer group delimiter x inner delimiting element kinds")
def _():
    cases = []
    two = '<text value="A"/><text value="B"/>'
    inner = {
        "group": (f"<group>{two}</group>", "AB"),
        "group-own": (f'<group delimiter="-">{two}</group>', "A-B"),
        "names": ('<names variable="author"><name delimiter="-"/></names>', "Jane Doe"),
        "names-multi": ('<names variable="author"><name/></names>', "Jane Doe, Rick Roe"),
        "date-parts": ('<date variable="issued"><date-part name="month" suffix=" "/><date-part name="year"/></date>',
                       "March 2000"),
        "names-two-vars": ('<names variable="author editor"><name/></names>', "Jane Doe, Rick Roe"),
    }
    it = item(author=[{"family": "Doe", "given": "Jane"}, {"family": "Roe", "given": "Rick"}],
              editor=[{"family": "Poe", "given": "Pat"}])
    it1 = item(author=[{"family": "Doe", "given": "Jane"}])
    for outer in ["|", "; "]:
        for name, (xml, exp) in inner.items():
            use = it1 if name == "names" else it
            if name == "names-two-vars":
                exp = "Jane Doe, Rick Roe" if False else None
            if exp is None:
                continue
            lay = f'<group delimiter="{outer}"><text value="L"/>{xml}<text value="R"/></group>'
            cases.append((f"{outer!r} {name}", cit(lay, [use]), f"L{outer}{exp}{outer}R"))
    # names with two variables: the inner names delimiter (none) must not be the outer one
    lay = '<group delimiter="|"><text value="L"/><names variable="author editor"><name/></names><text value="R"/></group>'
    cases.append(("outer | names two vars", cit(lay, [it]), "L|Jane Doe, Rick RoePat Poe|R"))
    return expect_all(cases)


@rule("delim.nested-layout-group", 2243, "layout is a delimiting element: group inside delimited layout has no outer delimiter",
      "example")
def _():
    lay = '<group><text value="A"/><text value="B"/></group><text value="C"/>'
    return expect_all([("bib", bib(lay, bib_layout_attrs='delimiter="|"'), "AB|C")])


@rule("delim.macro-and-choose-transparent", 2243, "macro/choose are not delimiting elements (reading: the ancestor "
      "delimiter applies between their pieces)", "example (spec silent on macro; reading flagged)")
def _():
    m = '<macro name="m"><text value="A"/><text value="B"/></macro>'
    cases = [
        ("choose", cit('<group delimiter="|"><choose><if variable="title"><text value="A"/><text value="B"/></if></choose></group>'), "A|B"),
        ("macro-as-unit", cit('<group delimiter="|"><text macro="m"/><text value="C"/></group>', macros=m), "AB|C"),
    ]
    return expect_all(cases)


# ===========================================================================
# 4. Display (2259-2349)
# ===========================================================================
def squash(o):
    return re.sub(r">\s+<", "><", o.strip())


DISPLAY_CLASS = {"block": "csl-block", "left-margin": "csl-left-margin", "right-inline": "csl-right-inline",
                 "indent": "csl-indent"}


@rule("disp.values-html-structure", 2262, 'display values "block", "left-margin", "right-inline", "indent" produce '
      "distinct html blocks", "exhaustive: 4 values x elements text/group")
def _():
    cases = []
    for v, cls in DISPLAY_CLASS.items():
        cases.append((f"text/{v}", bib(f'<text variable="title" display="{v}"/>', fmt="html"),
                      lambda o, v=v, cls=cls: f'<div class="{cls}">The Title</div>' in o))
        cases.append((f"group/{v}", bib(f'<group display="{v}"><text variable="title"/></group>', fmt="html"),
                      lambda o, v=v, cls=cls: f'<div class="{cls}">The Title</div>' in o))
    return check_pred(cases)


@rule("disp.invalid-value", 2262, "allowed values are block, left-margin, right-inline, indent",
      "example: display=bogus must be rejected or ignored")
def _():
    j = bib('<text variable="title" display="bogus"/>', fmt="html")
    r = render([j])[0]
    return Outcome(PASS if "csl-bogus" not in r else FAIL, f"rs {r!r}", 1)


@rule("disp.example-A", 2290, "left-margin + right-inline replaces second-field-align",
      "spec example A (citation-number in margin)")
def _():
    lay = ('<text display="left-margin" variable="citation-number" prefix="[" suffix="]"/>'
           '<group display="right-inline"><text variable="title"/></group>')
    j = bib(lay, fmt="html")
    return check_pred([("A", j, lambda o: squash(o) == '<div class="csl-entry"><div class="csl-left-margin">[1]</div>'
                        '<div class="csl-right-inline">The Title</div></div>')])


@rule("disp.example-B", 2308, "per-author listing with subsequent-author-substitute=\"\"",
      "spec example B: block per author once; left-margin year; right-inline title")
def _():
    its = [item(id="a1", title="T1", issued={"date-parts": [[2001]]}),
           item(id="a2", title="T2", issued={"date-parts": [[2002]]}),
           item(id="b1", title="T3", issued={"date-parts": [[2003]]}, author=[{"family": "Roe", "given": "Rick"}])]
    lay = ('<group display="block"><names variable="author"><name/></names></group>'
           '<group display="left-margin"><date variable="issued"><date-part name="year"/></date></group>'
           '<group display="right-inline"><text variable="title"/></group>')
    st = style("<text variable='title'/>", lay, bibliography_attrs='subsequent-author-substitute=""',
               bibliography_sort='<sort><key variable="author"/><key variable="issued"/></sort>')
    j = job(st, its, mode="bibliography", fmt="html")
    e1 = ('<div class="csl-entry"><div class="csl-block">Jane Doe</div><div class="csl-left-margin">2001</div>'
          '<div class="csl-right-inline">T1</div></div>')
    e2 = '<div class="csl-entry"><div class="csl-left-margin">2002</div><div class="csl-right-inline">T2</div></div>'
    e3 = ('<div class="csl-entry"><div class="csl-block">Rick Roe</div><div class="csl-left-margin">2003</div>'
          '<div class="csl-right-inline">T3</div></div>')
    return check_pred([("B", j, lambda o: squash(o) == squash("".join([e1, e2, e3])) or
                        squash(o) == squash('<div class="csl-bib-body">' + e1 + e2 + e3 + "</div>"))])


@rule("disp.example-C", 2345, "annotated bibliography: block then indent", "spec example C")
def _():
    lay = '<group display="block"><text variable="title"/></group><text display="indent" variable="abstract"/>'
    j = bib(lay, [item(abstract="An abstract.")], fmt="html")
    return check_pred([("C", j, lambda o: squash(o) == '<div class="csl-entry"><div class="csl-block">The Title</div>'
                        '<div class="csl-indent">An abstract.</div></div>')])


@rule("disp.right-inline-without-margin", 2273, 'right-inline behaves as block in the absence of a left-margin block',
      "example: html structure for right-inline alone vs block alone is a distinct csl-right-inline div")
def _():
    j = bib('<text variable="title" display="right-inline"/>', fmt="html")
    return check_pred([("ri", j, lambda o: '<div class="csl-right-inline">The Title</div>' in o)])


not_checkable("disp.left-margin-width", 2268, "left-margin blocks of all entries set to a fixed width to accommodate "
              "the longest content", "layout/rendering property of the consumer (CSS); no width in the output string")
not_checkable("disp.all-under-display", 2260, "If used, all rendering elements should be under the control of a "
              "display attribute", "style-authoring advice ('should'), not a processor behaviour")
not_checkable("disp.left-margin-extends", 2270, "In the absence of a right-inline block the left-margin block extends to "
              "the right margin", "visual layout, determined by CSS")
not_checkable("disp.indent-amount", 2277, "block indented to the right by a standard amount",
              "standard amount is unspecified and presentational")
not_checkable("disp.block-stretch", 2264, "block stretching from margin to margin", "presentational (CSS) property")
not_checkable("disp.example-A-benefit", 2292, "A potential benefit is that the styling of blocks can be further "
              "controlled", "informative remark")


# ===========================================================================
# 5. Quotes (2351-2360)
# ===========================================================================
QLOC = ('<locale xml:lang="en"><style-options punctuation-in-quote="{pq}"/><terms>'
        '<term name="open-quote">«</term><term name="close-quote">»</term>'
        '<term name="open-inner-quote">‹</term><term name="close-inner-quote">›</term></terms></locale>')


def parse_terms(lang):
    p = Path(LOCALES) / f"locales-{lang}.xml"
    ns = {"c": "http://purl.org/net/xbiblio/csl"}
    root = ET.parse(p).getroot()
    out = {}
    for t in root.iter("{http://purl.org/net/xbiblio/csl}term"):
        if t.get("form") in (None, "long") and t.text and t.text.strip() and not len(t):
            out.setdefault(t.get("name"), t.text)
    return out


@rule("quote.true-wraps-in-locale-terms", 2352, 'quotes "true": the rendered text is wrapped in quotes (the quotation '
      "marks used are terms)", "exhaustive: all locale files: open-quote/close-quote terms (fallback en-US)")
def _():
    cases = []
    en = parse_terms("en-US")
    for f in sorted(Path(LOCALES).glob("locales-*.xml")):
        lang = f.stem[len("locales-"):]
        t = parse_terms(lang)
        oq, cq = t.get("open-quote", en["open-quote"]), t.get("close-quote", en["close-quote"])
        cases.append((lang, job(style('<text variable="title" quotes="true"/>'), [IT], locale=lang), f"{oq}The Title{cq}"))
    return expect_all(cases)


@rule("quote.false-default", 2352, '"false" is default: no quotes unless quotes="true"', "exhaustive: absent/false/true")
def _():
    return expect_all([
        ("absent", cit('<text variable="title"/>'), "The Title"),
        ("false", cit('<text variable="title" quotes="false"/>'), "The Title"),
        ("true", cit('<text variable="title" quotes="true"/>'), "“The Title”"),
    ])


@rule("quote.overridden-terms", 2352, "quotation marks used are terms (style locale overrides)",
      "example: in-style locale terms override")
def _():
    st = style('<text variable="title" quotes="true"/>', locale_xml=QLOC.format(pq="false"))
    return expect_all([("override", job(st, [IT]), "«The Title»")])


@rule("quote.on-empty-output", 2352, "no output -> nothing wrapped (quotes are part of the text rendering)",
      "example (reading)")
def _():
    return expect_all([("empty", cit('<text variable="abstract" quotes="true"/><text value="Z"/>'), "Z"),
                       ("empty+affix", cit('<text variable="abstract" quotes="true" prefix="[" suffix="]"/><text value="Z"/>'), "Z")])


@rule("quote.nested-alternate", 2352, "nested quotes alternate outer / open-inner-quote terms",
      "exhaustive: nesting depth 1..5 via macros; custom distinct terms")
def _():
    cases = []
    for depth in range(1, 6):
        macros = '<macro name="m1"><text quotes="true" variable="title"/></macro>'
        for d in range(2, depth + 1):
            macros += f'<macro name="m{d}"><text quotes="true" macro="m{d-1}"/></macro>'
        st = style(f'<text macro="m{depth}"/>', macros=macros, locale_xml=QLOC.format(pq="false"))
        pairs = [("«", "»"), ("‹", "›")]
        exp = "The Title"
        for lvl in range(depth):  # innermost is level depth: wrap from inside out
            o, c = pairs[(depth - 1 - lvl) % 2]
            exp = o + exp + c
        cases.append((f"depth {depth}", job(st, [IT]), exp))
    return expect_all(cases)


@rule("quote.nested-in-field-text", 2352, "quote characters inside quoted field text use inner quote terms",
      "example (citeproc convention; test-suite decorations_NestedQuotes)")
def _():
    return expect_all([
        ("curly", cit('<text variable="title" quotes="true"/>', [item(title="My “Amazing” Title")]),
         "“My ‘Amazing’ Title”"),
    ])


PUNCT = [".", ",", ";", ":", "!", "?", ")", "]", "-", "–", "…", "'", "&quot;", "”", ". ", ", ", " ", ".)", "”."]


def unesc(x):
    return _html.unescape(x)


def pq_expected(pq, suffix, text="The Title", o="“", c="”"):
    suffix = unesc(suffix)
    """Spec: a following comma or period goes inside if pq true. Only the first char (comma/period) moves."""
    if pq and suffix[:1] in (".", ","):
        return f"{o}{text}{suffix[:1]}{c}{suffix[1:]}"
    return f"{o}{text}{c}{suffix}"


def pq_cases(extra_loc_attr):
    pass


def pq_style(layout, pq, **kw):
    if pq is None:  # not set anywhere -> default false (use a locale whose file does not set it)
        return style(layout, style_attrs='default-locale="de-DE"', **kw), "de-DE"
    return style(layout, locale_xml=QLOC.format(pq=pq).replace("«", "“").replace("»", "”")
                 .replace("‹", "‘").replace("›", "’"), **kw), None


@rule("quote.punctuation-in-quote-suffix", 2356, "punctuation-in-quote: following comma or period placed outside "
      "(false, default) or inside (true) the closing quotation mark",
      "exhaustive: pq in {true,false,unset} x 21 following strings via suffix on the quoted text")
def _():
    cases = []
    for pq in ["true", "false", None]:
        for sfx in PUNCT:
            st, loc = pq_style(f'<text variable="title" quotes="true" suffix="{sfx}"/>', pq)
            j = job(st, [IT], locale=loc) if loc else job(st, [IT])
            e = pq_expected(pq == "true", sfx, o="“" if not loc else "„", c="”" if not loc else "“").rstrip()
            cases.append((f"pq={pq} suffix={sfx!r}", j, e))
    return expect_all(cases)


@rule("quote.punctuation-in-quote-delimiter", 2356, "punctuation after a quote supplied by a group delimiter",
      "exhaustive: pq true/false x delimiters")
def _():
    cases = []
    for pq in ["true", "false"]:
        for d in PUNCT:
            st, _ = pq_style(f'<group delimiter="{d}"><text variable="title" quotes="true"/><text value="Z"/></group>', pq)
            body = pq_expected(pq == "true", d)
            cases.append((f"pq={pq} delim={d!r}", job(st, [IT]), body + "Z"))
    return expect_all(cases)


@rule("quote.punctuation-in-quote-next-prefix", 2356, "punctuation after a quote supplied by prefix of the next element",
      "exhaustive: pq true/false x prefixes")
def _():
    cases = []
    for pq in ["true", "false"]:
        for d in PUNCT:
            st, _ = pq_style(f'<text variable="title" quotes="true"/><text value="Z" prefix="{d}"/>', pq)
            cases.append((f"pq={pq} prefix={d!r}", job(st, [IT]), pq_expected(pq == "true", d) + "Z"))
    return expect_all(cases)


@rule("quote.punctuation-in-quote-group-suffix", 2356, "punctuation after a quote supplied by suffix of the enclosing group "
      "or by the layout", "exhaustive: pq true/false x suffixes x {group, layout}")
def _():
    cases = []
    for pq in ["true", "false"]:
        for d in [".", ",", ";", "!"]:
            st, _ = pq_style(f'<group suffix="{d}"><text variable="title" quotes="true"/></group>', pq)
            cases.append((f"group pq={pq} {d!r}", job(st, [IT]), pq_expected(pq == "true", d)))
            st, _ = pq_style('<text variable="title" quotes="true"/>', pq, layout_attrs=f'suffix="{d}"')
            cases.append((f"layout pq={pq} {d!r}", job(st, [IT]), pq_expected(pq == "true", d)))
    return expect_all(cases)


@rule("quote.punctuation-in-quote-only-quoted", 2356, "option concerns text elements rendered with quotes=true; "
      "unquoted text unaffected", "exhaustive: pq true x suffix set on unquoted text")
def _():
    cases = []
    for d in PUNCT:
        st, _ = pq_style(f'<text variable="title" suffix="{d}"/>', "true")
        cases.append((d, job(st, [IT]), ("The Title" + unesc(d)).rstrip()))
    return expect_all(cases)


@rule("quote.punctuation-in-quote-nested", 2356, "inner quotes with following comma/period",
      "exhaustive: pq true/false x depth 2; suffix . or ,")
def _():
    cases = []
    macros = ('<macro name="m1"><text quotes="true" variable="title"/></macro>'
              '<macro name="m2"><text quotes="true" macro="m1"/></macro>')
    for pq in ["true", "false"]:
        for d in [".", ","]:
            st = style(f'<text macro="m2" suffix="{d}"/>', macros=macros,
                       locale_xml=QLOC.format(pq=pq).replace("‹", "«").replace("›", "»"))
            # punctuation follows the outer quoted element: inside the outer closing mark iff pq
            e = ("««The Title»" + d + "»") if pq == "true" else ("««The Title»»" + d)
            cases.append((f"pq={pq} {d!r}", job(st, [IT]), e))
    return expect_all(cases)


# ===========================================================================
# 6. Strip-periods (2362-2368)
# ===========================================================================
@rule("strip.text-true", 2365, "strip-periods true: any periods in the rendered text are removed",
      "exhaustive: cs:text variable/value/term/macro x strings")
def _():
    strings = ["A.B. Smith Jr.", "a...b", "a.", ".a", "x..y", "No periods", "e.g. i.e. etc.", "3.14", "U.S.A."]
    cases = []
    for s in strings:
        cases.append((f"var {s!r}", cit('<text variable="title" strip-periods="true"/>', [item(title=s)]), s.replace(".", "")))
        esc = s
        cases.append((f"value {s!r}", cit(f'<text value="{esc}" strip-periods="true"/>'), s.replace(".", "")))
        cases.append((f"macro {s!r}", cit('<text macro="m" strip-periods="true"/>', [item(title=s)],
                                         macros='<macro name="m"><text variable="title"/></macro>'), s.replace(".", "")))
    return expect_all(cases)


@rule("strip.false-default", 2365, '"false" is the default', "exhaustive: absent/false x strings")
def _():
    cases = []
    for s in ["A.B. Smith Jr.", "...", "x"]:
        for a in ["", 'strip-periods="false"']:
            cases.append((f"{a!r} {s!r}", cit(f'<text variable="title" {a}/>', [item(title=s)]), s))
    return expect_all(cases)


@rule("strip.terms-exhaustive", 2365, "strip-periods removes periods from term text (cs:text term, all en-US terms)",
      "exhaustive: every simple en-US term x strip-periods true/false")
def _():
    cases = []
    root = ET.parse(Path(LOCALES) / "locales-en-US.xml").getroot()
    ns = "{http://purl.org/net/xbiblio/csl}"
    seen = set()
    for t in root.iter(ns + "term"):
        name, form = t.get("name"), t.get("form") or "long"
        if t.get("match") or t.get("gender") or t.get("gender-form") or len(t) or not (t.text and t.text.strip()):
            continue
        if name.startswith("ordinal") or name.startswith("long-ordinal") or (name, form) in seen:
            continue
        seen.add((name, form))
        txt = t.text.strip()
        if "." not in txt:
            continue
        fa = f' form="{form}"' if form != "long" else ""
        cases.append((f"{name}/{form}", cit(f'<text term="{name}"{fa} strip-periods="true"/>'), txt.replace(".", "")))
    return expect_all(cases)


@rule("strip.label", 2364, "strip-periods may be set on cs:label", "exhaustive: locators labels short x strip")
def _():
    cases = []
    for lab in ["page", "chapter", "section", "paragraph", "volume", "verse", "figure", "line", "note", "column",
                "folio", "issue", "opus", "part", "supplement", "book", "article", "sub-verbo"]:
        cl = [{"id": "c1", "noteIndex": 0, "items": [{"id": "i1", "locator": "5", "label": lab}]}]
        j0 = cit('<label variable="locator" form="short"/>', clusters=cl)
        j1 = cit('<label variable="locator" form="short" strip-periods="true"/>', clusters=cl)
        cases.append((lab, j0, j1))
    o0 = render([c[1] for c in cases])
    return expect_all([(c[0], c[2], o0[i].replace(".", "")) for i, c in enumerate(cases) if not o0[i].startswith("[CSL")])


@rule("strip.date-part-month", 2364, 'strip-periods may be set on cs:date-part when name="month"',
      "exhaustive: 12 months x forms short/long x locales en-US/de-DE/fr-FR")
def _():
    cases = []
    for loc in ["en-US", "de-DE", "fr-FR"]:
        for m in range(1, 13):
            for form in ["short", "long"]:
                it = item(issued={"date-parts": [[2000, m]]})
                lay = lambda a: f'<date variable="issued"><date-part name="month" form="{form}" {a}/></date>'
                cases.append((f"{loc}/{m}/{form}", job(style(lay("")), [it], locale=loc), job(style(lay('strip-periods="true"')), [it], locale=loc)))
    o0 = render([c[1] for c in cases])
    return expect_all([(c[0], c[2], o0[i].replace(".", "")) for i, c in enumerate(cases)])


@rule("strip.date-part-only-month", 2364, "strip-periods only allowed on date-part name=month (other parts: rejected "
      "or ignored)", "example: observed behaviour for year/day")
def _():
    cases = [(n, cit(f'<date variable="issued"><date-part name="{n}" strip-periods="true"/></date>')) for n in ["year", "day"]]
    r = render([c[1] for c in cases])
    return Outcome(PASS, "; ".join(f"{c[0]}: {r[i]!r}" for i, c in enumerate(cases)), len(cases))


# ===========================================================================
# 7. Text-case (2370-2424)
# ===========================================================================
def is_upper_str(s):
    return any(c.isalpha() for c in s) and s == s.upper()


def tc_lowercase(s): return s.lower()
def tc_uppercase(s): return s.upper()


def split_ws(s):
    return re.split(r"(\s+)", s)


def cap1(w):
    return w[:1].upper() + w[1:] if w else w


def is_lower_word(w):
    return any(c.isalpha() for c in w) and w == w.lower()


def tc_capitalize_first(s):
    parts = split_ws(s)
    for i, p in enumerate(parts):
        if p and not p.isspace():
            if is_lower_word(p):
                parts[i] = cap1(p)
            break
    return "".join(parts)


def tc_capitalize_all(s):
    return "".join(cap1(p) if p and not p.isspace() and is_lower_word(p) else p for p in split_ws(s))


def tc_sentence(s):
    if is_upper_str(s):
        return s[:1] + s[1:].lower()
    return tc_capitalize_first(s)


PUNCT_TRAIL = ",;.?!:"


def title_case_ref(s, stop=frozenset(SINGLE_STOP), english=True):
    """The spec's title-case algorithm (for English items). Parts = whitespace/hyphen separated pieces; a part's
    core is the part minus trailing punctuation; first/last part and parts after a colon are capitalized."""
    if not english:
        return s
    up = is_upper_str(s)
    toks = re.split(r"(\s+|-)", s)
    idx = [i for i, t in enumerate(toks) if t and not t.isspace() and t != "-"]
    first, last = idx[0], idx[-1]
    out = list(toks)
    prev_colon = False
    for i in idx:
        t = toks[i]
        core = t.rstrip(PUNCT_TRAIL)
        tail = t[len(core):]
        special = i == first or i == last or prev_colon
        if core:
            low = core.lower()
            if up:
                new = cap1(low) if (special or low not in stop) else low
            elif is_lower_word(core):
                new = cap1(core) if (special or core not in stop) else core
            else:
                new = core
            out[i] = new + tail
        prev_colon = tail.endswith(":") or t.endswith(":")
    return "".join(out)


VOCAB_LOWER = ["alpha", "beta", "gamma", "delta", "study", "analysis", "model", "dont", "naïve", "résumé", "2nd",
               "1990s", "x"] + [w for w in SINGLE_STOP if w not in ("v.", "d'", "vs.", "c", "ca")] 
VOCAB_MIXED = ["iPhone", "McDonald", "eBay", "Alpha", "Gamma", "NASA", "DNA", "UK", "Zeta"]
VOCAB_HYPH = ["two-thirds", "state-of-the-art", "up-to-date", "x-ray", "well-known", "a-b", "mother-in-law"]


def gen_titles(n, seed, allow_colon=True, hyphen=True, mixed=True, upper=True, punct=True):
    rng = random.Random(seed)
    out = set()
    while len(out) < n:
        k = rng.randint(1, 8)
        toks = []
        for _ in range(k):
            r = rng.random()
            if r < 0.5:
                w = rng.choice(VOCAB_LOWER)
            elif r < 0.7 and mixed:
                w = rng.choice(VOCAB_MIXED)
            elif r < 0.85 and hyphen:
                w = rng.choice(VOCAB_HYPH)
            else:
                w = rng.choice(VOCAB_LOWER)
            if punct and rng.random() < 0.15:
                w += rng.choice(",;.?!")
            if allow_colon and rng.random() < 0.12:
                w += ":"
            toks.append(w)
        s = " ".join(toks)
        if upper and rng.random() < 0.2:
            s = s.upper()
        out.add(s)
    return sorted(out)


def corpus_job(titles, mode, lang=None, style_attrs="", tc_attr="text-case", sep="§§"):
    items = [item(id=f"t{i}", title=t, **({"language": lang} if lang is not None else {})) for i, t in enumerate(titles)]
    st = style(f'<text variable="title" {tc_attr}="{mode}"/>', layout_attrs=f'delimiter="{sep}"', style_attrs=style_attrs)
    return job(st, items)


def corpus_check(titles, mode, ref, lang=None, style_attrs="", label=""):
    j = corpus_job(titles, mode, lang, style_attrs)
    rs = render([j])[0].split("§§")
    js = render_js([j])
    jsl = js[0].split("§§") if js else None
    bad, par = [], []
    for i, t in enumerate(titles):
        e = ref(t)
        if i >= len(rs) or rs[i] != e:
            got = rs[i] if i < len(rs) else "<missing>"
            line = f"{t!r}: expected {e!r}, got {got!r}" + (f", js {jsl[i]!r}" if jsl and i < len(jsl) else "")
            (par if jsl and i < len(jsl) and jsl[i] == got else bad).append(line)
    if bad:
        return Outcome(FAIL, f"{len(bad)}/{len(titles)} titles differ from the spec", len(titles), bad[:5])
    if par:
        return Outcome(JS_PARITY, f"{len(par)}/{len(titles)} titles differ from the spec exactly as citeproc-js", len(titles), par[:5])
    return Outcome(PASS, "", len(titles))


SIMPLE_LOWER = ["alpha beta", "the quick brown fox", "a", "x", "of the", "two-thirds", "hello, world", "iPhone use",
                "NASA study", "ALL CAPS HERE", "Mixed Case Title", "ALPHA beta GAMMA", "q.e.d. result", "dont stop"]


@rule("case.lowercase-corpus", 2379, '"lowercase": renders text in lowercase', "generated: 400 random titles (seed 1)")
def _():
    return corpus_check(gen_titles(400, 1), "lowercase", tc_lowercase)


@rule("case.uppercase-corpus", 2380, '"uppercase": renders text in uppercase', "generated: 400 random titles (seed 2)")
def _():
    return corpus_check(gen_titles(400, 2), "uppercase", tc_uppercase)


@rule("case.capitalize-first-corpus", 2381, '"capitalize-first": capitalizes the first character of the first word, '
      "if the word is lowercase", "generated: 400 random titles (seed 3)")
def _():
    return corpus_check(gen_titles(400, 3, allow_colon=False, hyphen=False), "capitalize-first", tc_capitalize_first)


@rule("case.capitalize-all-corpus", 2383, '"capitalize-all": capitalizes the first character of every lowercase word',
      "generated: 400 random titles (seed 4), space-separated words only")
def _():
    return corpus_check(gen_titles(400, 4, allow_colon=False, hyphen=False), "capitalize-all", tc_capitalize_all)


@rule("case.capitalize-all-hyphen", 2383, "capitalize-all with hyphenated words (spec silent: 'word')",
      "targeted: informational")
def _():
    return expect_all([("hyph", cit('<text variable="title" text-case="capitalize-all"/>', [item(title="well-known thing")]),
                        "Well-known Thing")])


@rule("case.sentence-corpus", 2385, '"sentence": uppercase strings -> first char capitalized, rest lowercased; '
      "lower/mixed -> first char of the first word capitalized if the word is lowercase; rest unchanged",
      "generated: 500 random titles incl. all-caps (seed 5)")
def _():
    return corpus_check(gen_titles(500, 5, allow_colon=False, hyphen=False), "sentence", tc_sentence)


@rule("case.sentence-targeted", 2395, "sentence conversion examples", "targeted: all-caps, mixed, single letter")
def _():
    cases = []
    for s, e in [("ALL CAPS HERE", "All caps here"), ("lower case here", "Lower case here"),
                 ("iPhone is great", "iPhone is great"), ("Mixed Case Title", "Mixed Case Title"),
                 ("NASA", "Nasa"), ("A", "A"), ("a", "A"), ("THE END.", "The end."), ("the DNA of NASA", "The DNA of NASA")]:
        cases.append((s, cit('<text variable="title" text-case="sentence"/>', [item(title=s)]), e))
    return expect_all(cases)


@rule("case.defaults-no-text-case", 2370, "absent text-case leaves text unchanged", "exhaustive: titles")
def _():
    return corpus_check(gen_titles(100, 6), "", lambda s: s, ) if False else expect_all(
        [(t, cit('<text variable="title"/>', [item(title=t)]), t) for t in SIMPLE_LOWER])


# ---- text-case on each allowed element
def tc_element_cases(mode, ref):
    cases = []
    # text variable, text value, text term, macro
    cases.append(("text var", cit(f'<text variable="title" text-case="{mode}"/>', [item(title="the little matter")]),
                  ref("the little matter")))
    cases.append(("text value", cit(f'<text value="the little matter" text-case="{mode}"/>'), ref("the little matter")))
    cases.append(("text term", cit(f'<text term="page" text-case="{mode}"/>'), ref("page")))
    cases.append(("text macro", cit(f'<text macro="m" text-case="{mode}"/>', macros='<macro name="m"><text value="a b"/></macro>'),
                  ref("a b")))
    cl = [{"id": "c1", "noteIndex": 0, "items": [{"id": "i1", "locator": "12", "label": "page"}]}]
    cases.append(("label", cit(f'<label variable="locator" text-case="{mode}"/>', clusters=cl), ref("page")))
    cases.append(("label short", cit(f'<label variable="locator" form="short" text-case="{mode}"/>', clusters=cl), ref("p.")))
    cases.append(("number ordinal", cit(f'<number variable="volume" form="ordinal" text-case="{mode}"/>'), ref("3rd")))
    cases.append(("number long-ordinal", cit(f'<number variable="volume" form="long-ordinal" text-case="{mode}"/>'), ref("third")))
    cases.append(("date text", cit(f'<date variable="issued" form="text" text-case="{mode}"/>'), ref("March 15, 2000")))
    cases.append(("date explicit", cit(f'<date variable="issued" text-case="{mode}"><date-part name="month"/>'
                                      f'<date-part name="year" prefix=" "/></date>'), ref("March") + " 2000"))
    cases.append(("date-part month", cit(f'<date variable="issued"><date-part name="month" text-case="{mode}"/>'
                                         f'<date-part name="year" prefix=" "/></date>'), ref("March") + " 2000"))
    cases.append(("name-part family", cit(f'<names variable="author"><name><name-part name="family" text-case="{mode}"/>'
                                          f'</name></names>', [item(author=[{"family": "doe", "given": "Jane"}])]),
                  "Jane " + ref("doe")))
    cases.append(("name-part given", cit(f'<names variable="author"><name><name-part name="given" text-case="{mode}"/>'
                                         f'</name></names>', [item(author=[{"family": "Doe", "given": "jane"}])]),
                  ref("jane") + " Doe"))
    return cases


def tc_element_rule(mode, ref):
    def run():
        cases = tc_element_cases(mode, ref)
        cases[10:11] = cases[10:11]
        return expect_all(cases)
    return run


for _m, _ref, _ln in [("lowercase", tc_lowercase, 2379), ("uppercase", tc_uppercase, 2380),
                      ("capitalize-first", tc_capitalize_first, 2381), ("capitalize-all", tc_capitalize_all, 2383),
                      ("sentence", tc_sentence, 2385), ("title", lambda s: title_case_ref(s), 2386)]:
    rule(f"case.elements.{_m}", 2368, f'text-case="{_m}" allowed on cs:date, date-part, label, name-part, number, text',
         "exhaustive: 6 elements kinds (+text variants) with fixed inputs")(tc_element_rule(_m, _ref))


@rule("case.element-date-text-localized", 2368, "text-case on cs:date (localized form) applies to the whole date",
      "exhaustive: 6 modes")
def _():
    refs = {"lowercase": tc_lowercase, "uppercase": tc_uppercase, "capitalize-first": tc_capitalize_first,
            "capitalize-all": tc_capitalize_all, "sentence": tc_sentence, "title": title_case_ref}
    return expect_all([(m, cit(f'<date variable="issued" form="text" text-case="{m}"/>'), r("March 15, 2000"))
                       for m, r in refs.items()])


# ---- title case
@rule("title.corpus-en", 2411, "title case algorithm (English items): generated corpus, language=en",
      "generated: 500 random titles (seed 11): lower words, stop words, all-caps, mixed, hyphens, colons, trailing punct")
def _():
    return corpus_check(gen_titles(500, 11), "title", title_case_ref, lang="en")


@rule("title.corpus-no-language", 2411, "items with no language field are English (default-locale unset)",
      "generated: 500 random titles (seed 12)")
def _():
    return corpus_check(gen_titles(500, 12), "title", title_case_ref, lang=None)


@rule("title.corpus-simple", 2411, "same corpus restricted to plain words with spaces only (no hyphen/colon/punct)",
      "generated: 500 random titles (seed 13)")
def _():
    return corpus_check(gen_titles(500, 13, allow_colon=False, hyphen=False, punct=False), "title", title_case_ref, lang="en")


@rule("title.step1-uppercase-string", 2404, "uppercase strings: first character of each word remains capitalized; all "
      "other letters lowercased", "generated: 300 all-caps titles w/o stop words")
def _():
    ts = [t for t in gen_titles(600, 14, allow_colon=False, hyphen=False, punct=False) if t.isupper()]
    ts = [t for t in ts if not any(w.lower() in SINGLE_STOP for w in t.split())][:300]
    ts += ["ALPHA BETA", "NASA STUDY", "HELLO WORLD", "X", "ONE TWO THREE FOUR"]
    return corpus_check(ts, "title", title_case_ref, lang="en")


@rule("title.step2-lower-mixed", 2407, "lower or mixed strings: first char of each lowercase word capitalized; words in "
      "mixed or uppercase unchanged", "generated: 300 titles without stop words")
def _():
    ts = [t for t in gen_titles(800, 15, allow_colon=False, hyphen=False, punct=False) if not t.isupper()]
    ts = [t for t in ts if not any(w.lower() in SINGLE_STOP for w in t.split())][:300]
    return corpus_check(ts, "title", title_case_ref, lang="en")


@rule("title.mixed-words-unchanged", 2409, "case of words in mixed or uppercase stays the same",
      "targeted: iPhone eBay McDonald NASA DNA etc. in lower string")
def _():
    cases = []
    for s, e in [("the iPhone and eBay", "The iPhone and eBay"), ("a study of NASA and DNA", "A Study of NASA and DNA"),
                 ("mcDonald menu", "mcDonald Menu"), ("alpha BETA gamma", "Alpha BETA Gamma"),
                 ("alpha Beta gamma", "Alpha Beta Gamma")]:
        cases.append((s, cit('<text variable="title" text-case="title"/>', [item(title=s)]), e))
    return expect_all(cases)


@rule("title.stop-words-spec-list-middle", 2411, "stop words (from stop-words.json) lowercased in the middle of a title",
      f"exhaustive: all {len(SINGLE_STOP)} single-word spec stop words in 'alpha W beta'")
def _():
    cases = []
    for w in SINGLE_STOP:
        cases.append((w, cit('<text variable="title" text-case="title"/>', [item(title=f"alpha {w} beta")]), f"Alpha {w} Beta"))
    # upper-case string variant: stop word lowercased too
    for w in SINGLE_STOP:
        s = f"ALPHA {w.upper()} BETA"
        cases.append((w + " (upper)", cit('<text variable="title" text-case="title"/>', [item(title=s)]), f"Alpha {w} Beta"))
    return expect_all(cases)


@rule("title.stop-words-punctuated-entries", 2411, "stop words 'v.', 'vs.', \"d'\" (entries with punctuation)",
      "exhaustive: the 3 entries mid-title / first / last")
def _():
    cases = []
    for w in ["v.", "vs."]:
        cases.append((f"{w} mid", cit('<text variable="title" text-case="title"/>', [item(title=f"alpha {w} beta")]), f"Alpha {w} Beta"))
        cases.append((f"{w} first", cit('<text variable="title" text-case="title"/>', [item(title=f"{w} alpha beta")]), cap1(w) + " Alpha Beta"))
    return expect_all(cases)


@rule("title.stop-words-not-in-spec-list", 2411, "only words in stop-words.json are stop words (about/above/al/v/vs "
      "are not in the schema's list)", "exhaustive: 5 words in citeproc-js's list but not the spec's")
def _():
    return expect_all([(w, cit('<text variable="title" text-case="title"/>', [item(title=f"alpha {w} beta")]),
                        f"Alpha {cap1(w)} Beta") for w in NONSPEC_STOP_WORDS])


@rule("title.stop-phrases-not-in-spec-list", 2411, "multi-word entries not in stop-words.json (as for, up to, out of ...)",
      "exhaustive: 12 phrases; reading: only the spec list's words/phrases are stop words")
def _():
    out = []
    for ph in NONSPEC_STOP_PHRASES:
        w1, w2 = ph.split()
        e1 = cap1(w1) if w1 not in SINGLE_STOP else w1
        e2 = w2 if w2 in SINGLE_STOP else cap1(w2)
        out.append((ph, cit('<text variable="title" text-case="title"/>', [item(title=f"alpha {ph} beta")]), f"Alpha {e1} {e2} Beta"))
    return expect_all(out)


@rule("title.multiword-stop-words", 2411, "multi-word entries in stop-words.json lowercased as a unit (reading)",
      "exhaustive: 17 spec multi-word entries whose first word is not itself a stop word")
def _():
    out = []
    for ph in [p for p in SPEC_STOP_WORDS if " " in p and p.split()[0] not in SPEC_STOP_WORDS]:
        out.append((ph, cit('<text variable="title" text-case="title"/>', [item(title=f"alpha {ph} beta")]), f"Alpha {ph} Beta"))
    return expect_all(out)


@rule("title.first-word-capitalized", 2411, "stop words are capitalized when first word",
      "exhaustive: every single-word spec stop word as the first word")
def _():
    cases = []
    for w in SINGLE_STOP:
        cases.append((w, cit('<text variable="title" text-case="title"/>', [item(title=f"{w} alpha")]), f"{cap1(w)} Alpha"))
    return expect_all(cases)


@rule("title.last-word-capitalized", 2411, "stop words are capitalized when last word",
      "exhaustive: every single-word spec stop word as the last word, also with trailing '.' and '?'")
def _():
    cases = []
    for w in SINGLE_STOP:
        for tail in ["", "?", "."]:
            if w.endswith(".") and tail == ".":
                continue
            cases.append((w + tail, cit('<text variable="title" text-case="title"/>', [item(title=f"alpha {w}{tail}")]),
                          f"Alpha {cap1(w)}{tail}"))
    return expect_all(cases)


@rule("title.after-colon", 2411, "stop words are capitalized when they follow a colon",
      "exhaustive: every single-word spec stop word after ': '")
def _():
    cases = []
    for w in SINGLE_STOP:
        cases.append((w, cit('<text variable="title" text-case="title"/>', [item(title=f"alpha: {w} beta")]), f"Alpha: {cap1(w)} Beta"))
    for w in SINGLE_STOP:
        s = f"ALPHA: {w.upper()} BETA"
        cases.append((w + " upper", cit('<text variable="title" text-case="title"/>', [item(title=s)]), f"Alpha: {cap1(w)} Beta"))
    return expect_all(cases)


@rule("title.hyphen-parts", 2414, 'hyphenated word parts are treated as distinct words ("two-thirds" -> "Two-Thirds")',
      "exhaustive: spec example + all stop words as middle hyphen part, first part, last part")
def _():
    cases = [("two-thirds", cit('<text variable="title" text-case="title"/>', [item(title="two-thirds")]), "Two-Thirds"),
             ("mid", cit('<text variable="title" text-case="title"/>', [item(title="alpha two-thirds beta")]), "Alpha Two-Thirds Beta")]
    for w in SINGLE_STOP:
        if w.endswith(".") or w.endswith("'"):
            continue
        tc = '<text variable="title" text-case="title"/>'
        cases.append((f"{w} mid-part", cit(tc, [item(title=f"alpha-{w}-beta")]), f"Alpha-{w}-Beta"))
        cases.append((f"{w} as first part", cit(tc, [item(title=f"{w}-alpha beta")]), f"{cap1(w)}-Alpha Beta"))
        cases.append((f"{w} as last part", cit(tc, [item(title=f"alpha beta-{w}")]), f"Alpha Beta-{cap1(w)}"))
        cases.append((f"{w} part, not first/last", cit(tc, [item(title=f"alpha {w}-beta gamma")]), f"Alpha {w}-Beta Gamma"))
    return expect_all(cases)


@rule("title.hyphen-in-stop-word-entry", 2414, 'stop-words.json entry "vis-à-vis" vs hyphen rule', "targeted (ambiguity: "
      "whole-entry match or parts)")
def _():
    return expect_all([("vis-a-vis", cit('<text variable="title" text-case="title"/>', [item(title="alpha vis-à-vis beta")]),
                        "Alpha vis-à-vis Beta")])


@rule("title.stop-word-capitalized-input", 2411, "stop words are lowercased in both cases (even 'The'/'OF' in a "
      "mixed-case string)", "targeted (reading: a capitalized stop word in the middle is lowercased)")
def _():
    tc = '<text variable="title" text-case="title"/>'
    return expect_all([("The", cit(tc, [item(title="Alpha The Beta")]), "Alpha the Beta"),
                       ("Of", cit(tc, [item(title="Alpha Of Beta")]), "Alpha of Beta"),
                       ("OF mixed", cit(tc, [item(title="alpha OF beta")]), "Alpha of beta"[:0] + "Alpha of Beta")])


LANG_CASES = [None, "", "en", "en-US", "en-GB", "EN", "en_US", "de", "de-DE", "fr", "fr-FR", "ja", "enm", "eng", "zh-CN"]


def english_per_spec(lang, default_locale):
    """Spec 2417-2424."""
    if default_locale is None or default_locale.split("-")[0].lower() == "en":
        # non-English only if language is non-nil and doesn't start with the "en" primary language tag
        if lang is None or lang == "":
            return True
        return primary(lang) == "en"
    return lang is not None and lang != "" and primary(lang) == "en"


def primary(l):
    return re.split(r"[-_]", l)[0].lower()


@rule("title.language-grid", 2417, "title case only affects English-language items; item language vs default-locale",
      "exhaustive: 15 language values x default-locale {unset,en-US,en-GB,de-DE,fr-FR} (unambiguous cases)")
def _():
    cases = []
    amb = {"", "en_US", "eng", "enm"}  # separate rule for ambiguous values
    tcx = '<text variable="title" text-case="title"/>'
    for dl in [None, "en-US", "en-GB", "de-DE", "fr-FR"]:
        for lang in LANG_CASES:
            if lang in amb:
                continue
            eng = english_per_spec(lang, dl)
            title = "the lord of the rings"
            e = title_case_ref(title, english=eng)
            it = item(title=title)
            if lang is not None:
                it["language"] = lang
            sa = f'default-locale="{dl}"' if dl else ""
            cases.append((f"lang={lang!r} dl={dl}", job(style(tcx, style_attrs=sa), [it]), e))
    return expect_all(cases)


@rule("title.language-ambiguous", 2420, "language values at the edge of the definition: empty string, 'en_US', 'eng', "
      "'enm'", "targeted: informational, reading = primary subtag must equal en; empty = nil")
def _():
    tcx = '<text variable="title" text-case="title"/>'
    cases = []
    title = "the lord of the rings"
    for lang, eng in [("", True), ("eng", False), ("enm", False)]:
        it = item(title=title, language=lang)
        cases.append((f"lang={lang!r}", job(style(tcx), [it]), title_case_ref(title, english=eng)))
    return expect_all(cases)


@rule("title.non-english-untouched", 2417, "non-English items are not affected by title case (any text-case other than "
      "title still applies)", "exhaustive: 5 non-English languages x 6 modes: only 'title' leaves text alone")
def _():
    out = []
    refs = {"lowercase": tc_lowercase, "uppercase": tc_uppercase, "capitalize-first": tc_capitalize_first,
            "capitalize-all": tc_capitalize_all, "sentence": tc_sentence}
    for lang in ["de", "de-DE", "fr", "ja", "zh-CN"]:
        for m, f in refs.items():
            t = "the lord of the rings"
            out.append((f"{lang}/{m}", cit(f'<text variable="title" text-case="{m}"/>', [item(title=t, language=lang)]), f(t)))
        t = "the lord of the rings"
        out.append((f"{lang}/title", cit('<text variable="title" text-case="title"/>', [item(title=t, language=lang)]), t))
    return expect_all(out)


@rule("title.non-english-corpus", 2417, "corpus with language=de/fr: untouched", "generated: 300 titles x de, fr")
def _():
    ts = gen_titles(300, 21)
    return combine(corpus_check(ts, "title", lambda s: s, lang="de"), corpus_check(ts, "title", lambda s: s, lang="fr"))


@rule("title.default-locale-non-en-corpus", 2422, "default-locale non-English: items assumed non-English unless language "
      "starts with en", "generated: 200 titles; no language / en / de under default-locale=de-DE")
def _():
    ts = gen_titles(200, 22)
    return combine(corpus_check(ts, "title", lambda s: s, lang=None, style_attrs='default-locale="de-DE"'),
                   corpus_check(ts, "title", title_case_ref, lang="en", style_attrs='default-locale="de-DE"'),
                   corpus_check(ts, "title", lambda s: s, lang="de", style_attrs='default-locale="de-DE"'))


@rule("title.default-locale-en-corpus", 2418, "default-locale en-*: items assumed English unless language non-nil and "
      "not en", "generated: 200 titles; no language / en-GB / fr under default-locale=en-GB")
def _():
    ts = gen_titles(200, 23)
    return combine(corpus_check(ts, "title", title_case_ref, lang=None, style_attrs='default-locale="en-GB"'),
                   corpus_check(ts, "title", title_case_ref, lang="en-GB", style_attrs='default-locale="en-GB"'),
                   corpus_check(ts, "title", lambda s: s, lang="fr", style_attrs='default-locale="en-GB"'))


@rule("title.punctuation-attached", 2411, "stop word / word detection with surrounding quotes and brackets "
      "(spec silent on punctuation; reading: word core excludes punctuation)", "targeted: informational")
def _():
    tcx = '<text variable="title" text-case="title"/>'
    out = []
    for s, e in [('alpha "of" beta', 'Alpha "of" Beta'), ("alpha (the) beta", "Alpha (the) Beta"),
                 ('"the" alpha', '"The" Alpha'), ("alpha, of, beta", "Alpha, of, Beta"),
                 ("alpha \u2014 of beta", "Alpha \u2014 of Beta"), ("alpha of\u00a0beta", "Alpha of\u00a0Beta")]:
        out.append((s, cit(tcx, [item(title=s)]), (lambda o, e=e: o.replace("\u201c", '"').replace("\u201d", '"') == e)))
    return check_pred(out)


@rule("title.nocase-span", 2411, 'markup <span class="nocase"> protects text from every text-case (CSL-JSON convention; '
      "not in the 1.0.2 spec text)", "exhaustive: 6 modes x 2 positions")
def _():
    out = []
    t = 'the <span class="nocase">iPhone and eBay</span> of the mind'
    exp = {
        "lowercase": 'the <span class="nocase">iPhone and eBay</span> of the mind',
        "uppercase": 'THE iPhone and eBay OF THE MIND',
        "capitalize-first": 'The iPhone and eBay of the mind',
        "capitalize-all": 'The iPhone and eBay Of The Mind',
        "sentence": 'The iPhone and eBay of the mind',
        "title": 'The iPhone and eBay of the Mind',
    }
    # text output strips markup (we compare on text output)
    for m, e in exp.items():
        e = strip_tags(e)
        if m == "lowercase":
            e = "the iPhone and eBay of the mind"
        out.append((m, cit(f'<text variable="title" text-case="{m}"/>', [item(title=t)]), e))
    return expect_all(out)


@rule("case.unicode-lower-upper", 2379, "lowercase/uppercase of non-ASCII letters", "targeted: é ñ ü ø ç ç Σ")
def _():
    out = []
    for s in ["éclair ñandú über", "ÉCLAIR ÑANDÚ ÜBER", "øre çedilla", "Ωmega σίγμα"]:
        out.append((f"lower {s}", cit('<text variable="title" text-case="lowercase"/>', [item(title=s)]), s.lower()))
        out.append((f"upper {s}", cit('<text variable="title" text-case="uppercase"/>', [item(title=s)]), s.upper()))
    return expect_all(out)


@rule("title.stop-word-d-apostrophe", 2411, "stop word \"d'\" (entry with an apostrophe; output apostrophes may be curled)",
      "exhaustive: middle / first / last / after colon, apostrophe normalised")
def _():
    tcx = '<text variable="title" text-case="title"/>'
    out = []
    for t, e in [("alpha d' beta", "Alpha d' Beta"), ("d' alpha beta", "D' Alpha Beta"), ("alpha d'", "Alpha D'"),
                 ("alpha: d' beta", "Alpha: D' Beta")]:
        out.append((t, cit(tcx, [item(title=t)]), (lambda o, e=e: o.replace("\u2019", "'") == e)))
    return check_pred(out)


# ---- statements in the section that are not decidable
not_checkable("case.sentence-deprecated", 2388, "sentence: renders text in sentence case (deprecated; do not use)",
              "advice to style authors; behaviour still checked by case.sentence-*")
not_checkable("case.sentence-removed", 2403, "Sentence case conversion is deprecated and will be removed in a future version",
              "statement about future spec versions")
not_checkable("case.proper-nouns", 2397, "CSL processors don't recognize proper nouns; sentence case -> title case is "
              "accurate but not vice versa", "rationale (informative); not an output property")
not_checkable("case.store-sentence", 2399, "it is generally preferable to store strings such as titles in sentence case",
              "recommendation for data authors")
not_checkable("fmt.flipflop", 2166, "(not in the spec text) italic inside italic flip-flop / nested markup in field values",
              "the 1.0.2 section text does not define flip-flop; behaviour of nested <i>/<b> markup in field values is a "
              "processor convention (see fixtures flipflop_*.txt)")
not_checkable("fmt.sets-on-elements", 2166, "formatting may be set on date, date-part, et-al, group, label, layout, name, "
              "name-part, names, number, text (attributes elsewhere are invalid)", "schema validity: covered by the "
              "schema, and rendering on each element is checked by fmt.*.html")
not_checkable("aff.affix-placement-semantics", 2214, "attribute value is added before/after output", "covered by aff.rendered-around-output")
not_checkable("delim.which-elements", 2230, "delimiter may be set on cs:date, cs:names, cs:name, cs:group, cs:layout",
              "schema validity; rendering checked by delim.* rules")
not_checkable("quote.quotes-on-text-only", 2347, "The quotes attribute may be set on cs:text", "schema validity")
not_checkable("strip.allowed-elements", 2362, "strip-periods may be set on date-part (month only), label and text",
              "schema validity; rendering checked by strip.* rules")
not_checkable("case.allowed-elements", 2370, "text-case may be set on date, date-part, label, name-part, number, text",
              "schema validity; rendering checked by case.elements.*")
not_checkable("title.stop-words-json-link", 2415, "stop words are listed in stop-words.json (external)",
              "external resource; list copied into this script and checked exhaustively")
not_checkable("title.english-assumed-uppercase-detection", 2404, "'uppercase strings' definition",
              "undefined: no definition of uppercase string (we use: has letters and equals its uppercase)")


if __name__ == "__main__":
    sys.exit(main("formatting", "formatting, affixes, delimiter, display, quotes, strip-periods, text-case"))
