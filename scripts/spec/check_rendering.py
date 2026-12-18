#!/usr/bin/env python3
"""CSL 1.0.2 spec rules: cs:layout, cs:text, cs:group, cs:choose (specification.rst L726-772, L1426-1567).

Run:  CITEPROC_PARITY_BIN=... CITEPROC_JS=... python3 scripts/spec/check_rendering.py
"""
from __future__ import annotations

import html as htmllib
import itertools
import random
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from harness import (FAIL, JS_PARITY, NOT_CHECKABLE, PASS, Outcome, expect_all, job, main,  # noqa: E402
                     not_checkable, render, render_js, rule, style)

SEP = '<text value="#"/>'


# ---------------------------------------------------------------------------
# Generic helpers
# ---------------------------------------------------------------------------
def outcome(n: int, bad: list[str], parity: list[str], what: str = "cases") -> Outcome:
    import os
    if os.environ.get("RENDER_DUMP"):
        with open(os.environ["RENDER_DUMP"], "a") as fh:
            for x in bad:
                fh.write("BAD " + x + "\n")
            for x in parity:
                fh.write("PAR " + x + "\n")
            fh.write(f"---- end outcome n={n}\n")
    if bad:
        return Outcome(FAIL, f"{len(bad)}/{n} {what} differ from the spec", n, bad[:5])
    if parity:
        return Outcome(JS_PARITY, f"{len(parity)}/{n} {what} follow citeproc-js, not the spec", n, parity[:5])
    return Outcome(PASS, "", n)


def cite_items(items):
    return [{"id": it["id"]} for it in items]


def pack_check(cases, items, cite=None, chunk=2500, **skw) -> Outcome:
    """cases: (label, layout_fragment, expected_output). Many fragments are packed into one layout
    separated by '#'; the packed item is cited once (optionally with cite fields)."""
    bad, parity = [], []
    cite = cite or [{"id": items[0]["id"]}]

    def run(part, fn):
        layout = "".join(c[1] + SEP for c in part)
        j = job(style(layout, **skw), items, clusters=[{"id": "c1", "noteIndex": 0, "items": cite}])
        out = fn([j])[0]
        parts = out.split("#")
        return parts[:-1] if len(parts) == len(part) + 1 else [out[:100]] * len(part)

    for s in range(0, len(cases), chunk):
        part = cases[s:s + chunk]
        got = run(part, render)
        mism = [(c, g) for c, g in zip(part, got) if g != c[2]]
        if not mism:
            continue
        jsg = run([m[0] for m in mism], render_js) if render_js([job(style("<text value='x'/>"), items[:1])]) else None
        for k, (c, g) in enumerate(mism):
            line = f"{c[0]}: expected {c[2]!r}, got {g!r}" + (f", js {jsg[k]!r}" if jsg else "")
            (parity if jsg and jsg[k] == g else bad).append(line)
    return outcome(len(cases), bad, parity)


def cite_check(frag, items, expected, labels=None, cite=None, **skw) -> Outcome:
    """One style, one cite per item (layout delimiter '#'); `expected` is the list of outputs."""
    n = len(cite) if cite else len(items)
    items = list({it["id"]: it for it in items}.values())
    labels = labels or [str(i) for i in range(n)]
    j = job(style(frag, layout_attrs='delimiter="#"', **skw), items,
            clusters=[{"id": "c1", "noteIndex": 0, "items": cite or cite_items(items)}])
    out = render([j])[0]
    got = out.split("#")
    if len(got) != n:
        got = [out[:100]] * n
    mism = [i for i in range(n) if got[i] != expected[i]]
    if not mism:
        return outcome(n, [], [])
    jo = render_js([j])
    jg = jo[0].split("#") if jo else None
    if jg is not None and len(jg) != n:
        jg = None
    bad, parity = [], []
    for i in mism:
        line = f"{labels[i]}: expected {expected[i]!r}, got {got[i]!r}" + (f", js {jg[i]!r}" if jg else "")
        (parity if jg and jg[i] == got[i] else bad).append(line)
    return outcome(n, bad, parity)


def matrix_check(frag_for, values, items, exp_fn, labels_item=None, chunk=1200, cite=None, **skw) -> Outcome:
    """Each cite renders all `values` as 'Y,N,...,' (frag_for(v) gives a Y/N fragment)."""
    bad, parity, n = [], [], 0
    nc = len(cite) if cite else len(items)
    items = list({it["id"]: it for it in items}.values())
    for s in range(0, len(values), chunk):
        vs = values[s:s + chunk]
        layout = "".join(frag_for(v) + '<text value=","/>' for v in vs)
        j = job(style(layout, layout_attrs='delimiter="#"', **skw), items,
                clusters=[{"id": "c1", "noteIndex": 0, "items": cite or cite_items(items)}])
        out = render([j])[0]
        got = out.split("#")
        jo = render_js([j])
        jg = jo[0].split("#") if jo else None
        if len(got) != nc:
            got = [out[:100]] * nc
        for ii in range(nc):
            gl = got[ii].split(",")[:-1] if "," in got[ii] else [got[ii]] * len(vs)
            jl = jg[ii].split(",")[:-1] if jg and len(jg) == nc and "," in jg[ii] else None
            for k, v in enumerate(vs):
                n += 1
                exp = exp_fn(ii, v)
                g = gl[k] if k < len(gl) else "?"
                if g != exp:
                    nm = labels_item[ii] if labels_item else ii
                    line = f"item {nm} test {v!r}: expected {exp!r}, got {g!r}" + (
                        f", js {jl[k]!r}" if jl and k < len(jl) else "")
                    (parity if jl and k < len(jl) and jl[k] == g else bad).append(line)
    return outcome(n, bad, parity)


def invalid_check(cases) -> Outcome:
    """cases (label, style_xml): the processor must reject the style (an ERROR result)."""
    it = [{"id": "i1", "type": "book", "title": "T"}]
    jobs = [job(s, it) for _, s in cases]
    rs, js = render(jobs), render_js(jobs)
    bad, parity = [], []
    for i, (label, _) in enumerate(cases):
        if rs[i].startswith("ERROR"):
            continue
        line = f"{label}: style accepted, output {rs[i]!r}" + (f", js {js[i]!r}" if js else "")
        (parity if js and not js[i].startswith("ERROR") else bad).append(line)
    return outcome(len(cases), bad, parity, "styles")


def tags_stripped(s: str) -> str:
    return htmllib.unescape(re.sub(r"<[^>]+>", "", s))


# ---------------------------------------------------------------------------
# cs:layout  (L729-743)
# ---------------------------------------------------------------------------
ITEMS3 = [{"id": f"i{n}", "type": "book", "title": f"T{n}"} for n in (1, 2, 3, 4)]


@rule("layout-required", 729, "cs:layout is a required child element of cs:citation and cs:bibliography", "example")
def _():
    cit = ('<?xml version="1.0" encoding="utf-8"?><style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" '
           'version="1.0"><info><title>x</title><id>x</id><updated>2024-01-01T00:00:00+00:00</updated></info>{}</style>')
    return invalid_check([
        ("citation without layout", cit.format("<citation/>")),
        ("bibliography without layout",
         cit.format('<citation><layout><text variable="title"/></layout></citation><bibliography/>')),
    ])


@rule("layout-nonempty", 730, "It must contain one or more of the other rendering elements", "example")
def _():
    return invalid_check([
        ("empty citation layout", style("")),
        ("empty bibliography layout", style('<text variable="title"/>', "")),
    ])


@rule("layout-delimiter-cites", 732, "delimiter attribute may be used to specify a delimiter for cites within a citation",
      "exhaustive: delimiters x cite counts x affixes")
def _():
    cases = []
    delims = ["", ", ", "; ", " ", "|", "-", " and ", "&amp;", "--"]
    pre = [("", ""), ("(", ")")]
    for d, (p, s), n in itertools.product(delims, pre, (1, 2, 3, 4)):
        attrs = f'delimiter="{d}"' + (f' prefix="{p}" suffix="{s}"' if p else "")
        items = ITEMS3[:n]
        dd = htmllib.unescape(d)
        exp = p + dd.join(f"T{k + 1}" for k in range(n)) + s
        cases.append((f"delim={d!r} affix={p!r} n={n}", job(style('<text variable="title"/>', layout_attrs=attrs), items), exp))
    return expect_all(cases)


@rule("layout-delimiter-example", 733, 'a citation like "(1, 2)" can be achieved with the example layout', "example")
def _():
    st = style('<text variable="citation-number"/>', '<text variable="title"/>', layout_attrs='prefix="(" suffix=")" delimiter=", "')
    return expect_all([("(1, 2)", job(st, ITEMS3[:2]), "(1, 2)")])


@rule("layout-affixes-citation", 731, "cs:layout may carry affixes attributes (citation)", "exhaustive: prefix x suffix")
def _():
    cases = []
    for p, s in itertools.product(["", "[", "<<"], ["", "]", ">>"]):
        attrs = (f'prefix="{p.replace("<", "&lt;")}" ' if p else "") + (f'suffix="{s.replace(">", "&gt;")}"' if s else "")
        cases.append((f"{p!r}{s!r}", job(style('<text variable="title"/>', layout_attrs=attrs), ITEMS3[:1], fmt="text"), f"{p}T1{s}"))
    return expect_all(cases)


@rule("layout-affixes-bibliography", 731, "cs:layout may carry affixes attributes (bibliography layout, per entry)", "exhaustive")
def _():
    cases = []
    for p, s in itertools.product(["", "[", "<<"], ["", "]", ">>"]):
        attrs = (f'prefix="{p.replace("<", "&lt;")}" ' if p else "") + (f'suffix="{s.replace(">", "&gt;")}"' if s else "")
        st = style('<text variable="title"/>', '<text variable="title"/>', bib_layout_attrs=attrs)
        cases.append((f"{p!r}{s!r}", job(st, ITEMS3[:2], mode="bibliography"), f"{p}T1{s}\n{p}T2{s}"))
    return expect_all(cases)


@rule("layout-formatting", 731, "cs:layout may carry formatting attributes (citation and bibliography)", "exhaustive: formats x attrs")
def _():
    attrs = {'font-weight="bold"': "<b>", 'font-style="italic"': "<i>", 'vertical-align="sup"': "<sup>",
             'font-variant="small-caps"': "small-caps", 'text-decoration="underline"': "underline"}
    jobs, labels = [], []
    for a, mode, fmt in itertools.product(attrs, ("citation", "bibliography"), ("html", "rtf", "text")):
        st = style('<text variable="title"/>', '<text variable="title"/>', layout_attrs=a, bib_layout_attrs=a)
        jobs.append(job(st, ITEMS3[:1], mode=mode, fmt=fmt))
        labels.append((a, mode, fmt))
    outs, jsouts = render(jobs), render_js(jobs)
    bad, par = [], []
    for k, (a, mode, fmt) in enumerate(labels):
        o = outs[k]
        if fmt == "text":
            ok = o == "T1"
        elif fmt == "html":
            ok = attrs[a] in o and tags_stripped(o) == "T1"
        else:
            ok = o != "T1" and "T1" in o
        if not ok:
            line = f"{a} {mode} {fmt}: got {o!r}" + (f", js {jsouts[k]!r}" if jsouts else "")
            (par if jsouts and jsouts[k] == o else bad).append(line)
    return outcome(len(labels), bad, par)


# ---------------------------------------------------------------------------
# cs:text  (L747-772)
# ---------------------------------------------------------------------------
TEXTVARS = ["collection-title", "publisher", "publisher-place", "event-title", "event-place", "genre", "medium",
            "archive", "archive-place", "authority", "jurisdiction", "source", "status", "DOI", "URL", "note",
            "abstract", "call-number", "ISBN", "original-title", "part-title", "volume-title", "reviewed-title",
            "scale", "dimensions", "license", "references", "annote", "language", "keyword"]


@rule("text-must-carry-selector", 747, "It must carry one of the following attributes: variable, macro, term, value", "example")
def _():
    return invalid_check([("text with no selector", style("<text/>")),
                          ("text with only prefix", style('<text prefix="x"/>'))])


@rule("text-variable-standard", 750, "variable: Attribute value must be one of the standard variables", "example")
def _():
    return invalid_check([("unknown variable", style('<text variable="bogus-variable"/>'))])


@rule("text-variable-long-default", 751, 'variable renders its text; form "long" (default)', "exhaustive: variables x form omitted/long")
def _():
    it = {"id": "i1", "type": "book", "title": "TitleL", "title-short": "TitleS", "container-title": "CtL",
          "container-title-short": "CtS", **{v: f"v-{v}" for v in TEXTVARS}}
    cases = []
    for v in ["title", "container-title"] + TEXTVARS:
        exp = {"title": "TitleL", "container-title": "CtL"}.get(v, f"v-{v}")
        cases.append((f"{v} default", f'<text variable="{v}"/>', exp))
        cases.append((f"{v} long", f'<text variable="{v}" form="long"/>', exp))
    return pack_check(cases, [it])


@rule("text-variable-short-form", 751, 'form "short" selects the short form of a variable (title-short, container-title-short)',
      "exhaustive")
def _():
    it = {"id": "i1", "type": "book", "title": "TitleL", "title-short": "TitleS", "container-title": "CtL",
          "container-title-short": "CtS"}
    cases = [("title short", '<text variable="title" form="short"/>', "TitleS"),
             ("container-title short", '<text variable="container-title" form="short"/>', "CtS"),
             ("title long still long", '<text variable="title"/>', "TitleL"),
             ("title-short var direct", '<text variable="title-short"/>', "TitleS"),
             ("container-title-short var direct", '<text variable="container-title-short"/>', "CtS")]
    return pack_check(cases, [it])


@rule("text-variable-short-fallback", 753, "If the short form is selected but unavailable, the long form is rendered instead",
      "exhaustive: all variables x short unavailable")
def _():
    it = {"id": "i1", "type": "book", "title": "TitleL", "container-title": "CtL",
          **{v: f"v-{v}" for v in TEXTVARS}}
    cases = [("title short->long", '<text variable="title" form="short"/>', "TitleL"),
             ("container-title short->long", '<text variable="container-title" form="short"/>', "CtL")]
    for v in TEXTVARS:
        cases.append((f"{v} short->long", f'<text variable="{v}" form="short"/>', f"v-{v}"))
    out = pack_check(cases, [it])
    # also: short present but long absent
    it2 = {"id": "i1", "type": "book", "title-short": "TitleS", "container-title-short": "CtS"}
    o2 = pack_check([("title short only", '<text variable="title" form="short"/>', "TitleS"),
                     ("container short only", '<text variable="container-title" form="short"/>', "CtS")], [it2])
    for o in (o2,):
        if o.status == FAIL and out.status != FAIL:
            out = o
        elif o.status == JS_PARITY and out.status == PASS:
            out = o
    out.cases += o2.cases
    return out


@rule("text-variable-short-fallback-absent", 753, "short form requested, neither short nor long available: nothing rendered",
      "example")
def _():
    it = {"id": "i1", "type": "book", "title": "x"}
    return pack_check([("nothing", '<text variable="container-title" form="short" prefix="("/>', "")], [it])


@rule("text-macro", 755, "macro: renders the text output of a macro", "example: plain, nested, reused, macro in group")
def _():
    macros = ('<macro name="m1"><text variable="title"/></macro>'
              '<macro name="m2"><text value="["/><text macro="m1"/><text value="]"/></macro>'
              '<macro name="m3"><group delimiter="-"><text macro="m1"/><text macro="m2"/></group></macro>')
    it = {"id": "i1", "type": "book", "title": "T"}
    cases = [("m1", '<text macro="m1"/>', "T"), ("m2 nested", '<text macro="m2"/>', "[T]"),
             ("m3 deeper", '<text macro="m3"/>', "T-[T]"), ("reuse", '<text macro="m1"/><text macro="m1"/>', "TT"),
             ("affixes on call", '<text macro="m1" prefix="(" suffix=")"/>', "(T)")]
    return pack_check(cases, [it], macros=macros)


@rule("text-macro-must-exist", 755, "Attribute value must match the name of a cs:macro element", "example")
def _():
    return invalid_check([("undefined macro", style('<text macro="nope"/>'))])


@rule("text-term-must-be-term", 757, "term: Attribute value must be one of the terms listed in Appendix II", "example")
def _():
    return invalid_check([("unknown term", style('<text term="bogus-term"/>'))])


@rule("text-term-form-plural", 757, "term: plural (false default / true) x form (long default, short, verb, verb-short, symbol)",
      "exhaustive: 3 plural settings x 6 form settings, with all variants defined in the style locale")
def _():
    terms = ""
    forms = ["long", "short", "verb", "verb-short", "symbol"]
    for f in forms:
        fa = "" if f == "long" else f' form="{f}"'
        terms += f'<term name="page"{fa}><single>S-{f}</single><multiple>M-{f}</multiple></term>'
    loc = f'<locale xml:lang="en"><terms>{terms}</terms></locale>'
    cases = []
    for pl, f in itertools.product([None, "false", "true"], [None] + forms):
        a = (f' plural="{pl}"' if pl else "") + (f' form="{f}"' if f else "")
        exp = ("M-" if pl == "true" else "S-") + (f or "long")
        cases.append((f"plural={pl} form={f}", f'<text term="page"{a}/>', exp))
    it = {"id": "i1", "type": "book", "title": "T"}
    return pack_check(cases, [it], locale_xml=loc)


@rule("text-term-plural-numeric-bool", 759, 'plural "false" is the default singular', "example")
def _():
    it = {"id": "i1", "type": "book", "title": "T"}
    return pack_check([("and term", '<text term="and"/>', "and"), ("and plural false", '<text term="and" plural="false"/>', "and"),
                       ("page plural", '<text term="page" plural="true"/>', "pages"),
                       ("page single", '<text term="page"/>', "page")], [it])


@rule("text-value", 762, "value: renders the attribute value itself", "exhaustive over a set of value strings x formats")
def _():
    vals = ["x", "hello world", "a & b", "1 < 2", 'say "hi"', "it's", "ü é ñ 日本", "a  b", "(1)", "[x]", "#hash", "100%",
            "a.b.", "x/y", "A-B", "ca. 2003", "&amp;lit"]
    jobs, exps = [], []
    it = {"id": "i1", "type": "book", "title": "T"}
    for v in vals:
        xv = v.replace("&", "&amp;").replace("<", "&lt;").replace('"', "&quot;")
        jobs.append(job(style(f'<text value="{xv}"/>'), [it]))
        exps.append(v)
    outs, js = render(jobs), render_js(jobs)
    bad, par = [], []
    for k, v in enumerate(vals):
        if outs[k] != v:
            line = f"{v!r}: got {outs[k]!r}" + (f", js {js[k]!r}" if js else "")
            (par if js and js[k] == outs[k] else bad).append(line)
    # html: renders the value (after un-escaping HTML entities)
    jobs = [job(style(f'<text value="{v.replace("&", "&amp;").replace("<", "&lt;").replace(chr(34), "&quot;")}"/>'), [it], fmt="html")
            for v in vals]
    outs, js = render(jobs), render_js(jobs)
    for k, v in enumerate(vals):
        if htmllib.unescape(outs[k]) != v:
            line = f"html {v!r}: got {outs[k]!r}" + (f", js {js[k]!r}" if js else "")
            (par if js and js[k] == outs[k] else bad).append(line)
    return outcome(2 * len(vals), bad, par)


@rule("text-attributes-accepted", 770, "cs:text may also carry affixes, display, formatting, quotes, strip-periods and text-case",
      "example: each attribute accepted and applied")
def _():
    it = {"id": "i1", "type": "book", "title": "a title"}
    cases = [
        ("prefix/suffix", '<text variable="title" prefix="(" suffix=")"/>', "(a title)"),
        ("affixes suppressed when empty", '<text variable="container-title" prefix="(" suffix=")"/>', ""),
        ("quotes", '<text variable="title" quotes="true"/>', "\u201ca title\u201d"),
        ("text-case uppercase", '<text variable="title" text-case="uppercase"/>', "A TITLE"),
        ("strip-periods", '<text value="A.B.C." strip-periods="true"/>', "ABC"),
        ("display block (text fmt)", '<text variable="title" display="block"/>', "a title"),
        ("font-weight (text fmt)", '<text variable="title" font-weight="bold"/>', "a title"),
        ("font-style (text fmt)", '<text variable="title" font-style="italic"/>', "a title"),
        ("font-variant (text fmt)", '<text variable="title" font-variant="small-caps"/>', "a title"),
        ("text-decoration (text fmt)", '<text variable="title" text-decoration="underline"/>', "a title"),
        ("vertical-align (text fmt)", '<text variable="title" vertical-align="sup"/>', "a title"),
    ]
    out = pack_check(cases, [it])
    jh = job(style('<text variable="title"/>', '<text variable="title" font-weight="bold"/><text variable="title" display="block"/>'),
             [it], fmt="html", mode="bibliography")
    o = render([jh])[0]
    if "<b>a title</b>" not in o or "csl-block" not in o:
        js = render_js([jh])
        st = FAIL if not js or js[0] != o else JS_PARITY
        return Outcome(st, f"html formatting/display not applied: {o!r}", out.cases + 1)
    return out


# ---------------------------------------------------------------------------
# cs:group  (L1429-1458): executable model + exhaustive comparison
# ---------------------------------------------------------------------------
GROUP_ITEM = {"id": "i1", "type": "book", "title": "P", "volume": "2", "issued": {"date-parts": [[2000]]},
              "author": [{"literal": "A"}]}
GMACROS = ('<macro name="mp"><text variable="title" prefix="m"/></macro>'
           '<macro name="ma"><text variable="container-title" prefix="m"/></macro>'
           '<macro name="mt"><text term="and" prefix="m"/></macro>')
# leaf: name -> (xml, text, calls_variable, nonempty_variable)
LEAF = {
    "Vp": ('<text variable="title"/>', "P", True, True),
    "Va": ('<text variable="container-title"/>', "", True, False),
    "T": ('<text term="and"/>', "and", False, False),
    "V": ('<text value="v"/>', "v", False, False),
    "Mp": ('<text macro="mp"/>', "mP", True, True),
    "Ma": ('<text macro="ma"/>', "", True, False),
    "Mt": ('<text macro="mt"/>', "mand", True, True),
    "Np": ('<number variable="volume"/>', "2", True, True),
    "Na": ('<number variable="issue"/>', "", True, False),
    "Dp": ('<date variable="issued"><date-part name="year"/></date>', "2000", True, True),
    "Da": ('<date variable="accessed"><date-part name="year"/></date>', "", True, False),
    "Ap": ('<names variable="author"><name/></names>', "A", True, True),
    "Aa": ('<names variable="editor"><name/></names>', "", True, False),
}
GDELIM, GPRE, GSUF = "|", "(", ")"


def g_xml(t):
    if isinstance(t, str):
        return LEAF[t][0]
    return f'<group delimiter="{GDELIM}" prefix="{GPRE}" suffix="{GSUF}">' + "".join(g_xml(c) for c in t) + "</group>"


def g_eval(t):
    """Executable model of L1433-1458. Returns (text, calls_variable, nonempty_variable)."""
    if isinstance(t, str):
        _, txt, calls, ne = LEAF[t]
        return txt, calls, ne
    res = [g_eval(c) for c in t]
    calls = any(r[1] for r in res)
    nonempty = any(r[2] for r in res)
    if calls and not nonempty:
        return "", True, False  # suppressed; to the parent it is an empty variable
    parts = [r[0] for r in res if r[0] != ""]
    txt = GPRE + GDELIM.join(parts) + GSUF if parts else ""
    return txt, True, txt != ""  # a non-empty nested group acts as a non-empty variable


def g_trees(leaves, maxlen):
    return [list(c) for n in range(1, maxlen + 1) for c in itertools.product(leaves, repeat=n)]


def g_run(trees, chunk=1500) -> Outcome:
    cases = [(g_xml(t), g_eval(t)[0]) for t in trees]
    bad, parity = [], []
    it = GROUP_ITEM
    jsok = bool(render_js([job(style("<text value='x'/>"), [it])]))

    def run(part, fn):
        layout = "".join(x + SEP for x, _ in part)
        j = job(style(layout, macros=GMACROS), [it])
        out = fn([j])[0]
        parts = out.split("#")
        return parts[:-1] if len(parts) == len(part) + 1 else [out[:100]] * len(part)

    for s in range(0, len(cases), chunk):
        part = cases[s:s + chunk]
        got = run(part, render)
        mism = [(c, g) for c, g in zip(part, got) if g != c[1]]
        if not mism:
            continue
        jg = run([m[0] for m in mism], render_js) if jsok else None
        for k, (c, g) in enumerate(mism):
            line = f"{c[0]}: expected {c[1]!r}, got {g!r}" + (f", js {jg[k]!r}" if jg else "")
            (parity if jg and jg[k] == g else bad).append(line)
    return outcome(len(cases), bad, parity, "trees")


def g_pretty(t):
    return t if isinstance(t, str) else "[" + " ".join(g_pretty(c) for c in t) + "]"


def _shorten(o: Outcome):
    # make examples readable: use the tree notation not the XML
    return o


@rule("group-implicit-conditional-depth1", 1433,
      "group is suppressed if (a) at least one element calls a variable and (b) all called variables are empty",
      "exhaustive: all groups of 1-3 children over {var present, var absent, term, value, macro present/absent/term-only}")
def _():
    leaves = ["Vp", "Va", "T", "V", "Mp", "Ma", "Mt"]
    return g_run(g_trees(leaves, 3))


@rule("group-implicit-conditional-elements", 1433,
      "any rendering element calling a variable counts (text, number, date, names), present or absent",
      "exhaustive: all groups of 1-3 children over 10 leaf kinds, plus depth 2 over those leaves")
def _():
    leaves = ["Vp", "Va", "T", "V", "Np", "Na", "Dp", "Da", "Ap", "Aa"]
    l1 = g_trees(leaves, 3)
    pool = leaves + [[x] for x in leaves]
    l2 = [list(c) for n in (1, 2) for c in itertools.product(pool, repeat=n)]
    return g_run(l1 + l2)


@rule("group-nested-inner-first", 1451,
      "inner group is evaluated first: a non-empty nested group is treated as a non-empty variable (depth<=3)",
      "exhaustive: depth-2 (all children over leaves + depth-1 groups, len<=2) and depth-3 (len<=2, restricted pools) + 4000 seeded random")
def _():
    leaves = ["Vp", "Va", "T", "V", "Mp", "Ma", "Mt"]
    l1_small = g_trees(leaves, 2)  # 56
    p2 = leaves + l1_small
    l2 = [list(c) for n in (1, 2) for c in itertools.product(p2, repeat=n)]
    l2_small = [[c] for c in p2]
    p3 = leaves + l1_small + l2_small
    l3 = [list(c) for n in (1, 2) for c in itertools.product(p3, repeat=n)]
    rnd = random.Random(20240601)
    allp = leaves + l1_small + l2_small + l2[:3000:7]

    def rtree(depth):
        n = rnd.randint(1, 3)
        out = []
        for _ in range(n):
            if depth > 0 and rnd.random() < 0.5:
                out.append(rtree(depth - 1))
            else:
                out.append(rnd.choice(leaves))
        return out

    rand = [rtree(3) for _ in range(4000)]
    return g_run(l2 + l3 + rand)


@rule("group-macro-child", 1455,
      "a non-empty child cs:macro is treated as a non-empty variable for suppression of the outer group; a macro calling only empty variables is an empty variable",
      "exhaustive: covered by Mp/Ma/Mt in the tree enumerations plus explicit examples")
def _():
    t = [["Mp", "T"], ["Ma", "T"], ["Mt", "Va"], ["Ma", "Va"], ["Ma", "V", "T"], ["Mp", "Ma", "V"], ["Mt"], ["Ma"]]
    return g_run(t)


@rule("group-delimiter", 1431, "cs:group may carry delimiter to separate its child elements (non-empty children only)",
      "exhaustive: 6 delimiters x all 81 patterns of {variable present, variable absent, value} x 4 children")
def _():
    cases = []
    kid = {"P": '<text variable="title"/>', "A": '<text variable="container-title"/>', "V": '<text value="v"/>'}
    txt = {"P": "T", "V": "v"}
    for d in ["", ", ", " ", "|", "; ", "-"]:
        for pat in itertools.product("PAV", repeat=4):
            kids = "".join(kid[p] for p in pat)
            called = any(p in "PA" for p in pat)
            nonempty = "P" in pat
            exp = "" if called and not nonempty else "(" + d.join(txt[p] for p in pat if p in txt) + ")"
            cases.append((f"d={d!r} {''.join(pat)}", f'<group delimiter="{d}" prefix="(" suffix=")">{kids}</group>', exp))
    it = {"id": "i1", "type": "book", "title": "T"}
    return pack_check(cases, [it])


@rule("group-affixes-whole", 1431, "affixes/formatting on a group are applied to the output of the group as a whole; not output when suppressed",
      "example")
def _():
    it = {"id": "i1", "type": "book", "title": "P", "URL": "u"}
    cases = [("affixes on nonempty", '<group prefix="(" suffix=")" delimiter=", "><text variable="title"/><text variable="URL"/></group>', "(P, u)"),
             ("affixes on suppressed", '<group prefix="(" suffix=")"><text variable="container-title"/></group>', ""),
             ("affixes group w/ term only", '<group prefix="(" suffix=")"><text term="and"/></group>', "(and)")]
    return pack_check(cases, [it])


@rule("group-spec-example", 1437, "retrieved from URL example: renders only when URL non-empty", "example")
def _():
    st = style('<group delimiter=" "><text term="retrieved"/><text term="from"/><text variable="URL"/></group>')
    a = {"id": "i1", "type": "webpage", "title": "T", "URL": "https://doi.org/10.1128/AEM.02591-07"}
    b = {"id": "i2", "type": "webpage", "title": "T"}
    return expect_all([("with URL", job(st, [a]), "retrieved from https://doi.org/10.1128/AEM.02591-07"),
                       ("no URL", job(st, [b]), "[CSL STYLE ERROR: reference with no printed form.]")])


@rule("group-must-contain-one", 1429, "cs:group must contain one or more rendering elements (not cs:layout)", "example")
def _():
    return invalid_check([("empty group", style("<group/>")),
                          ("layout inside group", style('<group><layout><text variable="title"/></layout></group>'))])


not_checkable("group-label-descriptive", 1435,
              "This accommodates descriptive cs:text and cs:label elements",
              "whether a cs:label counts as calling a variable is not stated; informative sentence only")


# ---------------------------------------------------------------------------
# cs:choose  (L1477-1566)
# ---------------------------------------------------------------------------
CITEM = {"id": "i1", "type": "book", "title": "T", "author": [{"family": "Doe", "given": "J"}],
         "volume": "2", "issue": "3-4", "edition": "second",
         "issued": {"date-parts": [[2000]], "circa": True},
         "accessed": {"date-parts": [[2001]], "circa": True},
         "original-date": {"date-parts": [[1990]]}}
CCITE = [{"id": "i1", "locator": "5", "label": "page"}]
POOL = {  # condition attribute -> (true tokens, false tokens)
    "type": (["book", "book"], ["article", "chapter"]),
    "variable": (["title", "author"], ["container-title", "publisher"]),
    "is-numeric": (["volume", "issue"], ["edition", "number"]),
    "is-uncertain-date": (["issued", "accessed"], ["original-date", "event-date"]),
    "locator": (["page", "page"], ["chapter", "sub-verbo"]),
}
CONDS = list(POOL)
CASES_TYPE_ALL: list = []
YN = '<text value="Y"/></if><else><text value="N"/></else></choose>'


def choose_frag(attrs: str) -> str:
    return f"<choose><if {attrs}>{YN}"


@rule("choose-conditions-matchmodes", 1485,
      "all subsets of {type,variable,is-numeric,is-uncertain-date,locator} x 1-2 values per attribute x truth of each value x match all/any/none/default",
      "exhaustive: 67224 cases against a Python reference")
def _():
    cases, cases_type_all = [], []
    for r in range(1, len(CONDS) + 1):
        for sub in itertools.combinations(CONDS, r):
            for counts in itertools.product((1, 2), repeat=r):
                nvals = sum(counts)
                for truth in itertools.product((True, False), repeat=nvals):
                    attrs, k = [], 0
                    for c, n in zip(sub, counts):
                        toks = []
                        for i in range(n):
                            t, f = POOL[c]
                            toks.append(t[i] if truth[k] else f[i])
                            k += 1
                        attrs.append(f'{c}="{" ".join(toks)}"')
                    for mode in (None, "all", "any", "none"):
                        a = " ".join(attrs) + (f' match="{mode}"' if mode else "")
                        if mode in (None, "all"):
                            exp = all(truth)
                        elif mode == "any":
                            exp = any(truth)
                        else:
                            exp = not any(truth)
                        tm = any(c == "type" and n == 2 for c, n in zip(sub, counts))
                        (cases_type_all if tm and mode in (None, "all") else cases).append((a, choose_frag(a), "Y" if exp else "N"))
    CASES_TYPE_ALL.extend(cases_type_all)
    return pack_check(cases, [CITEM], cite=CCITE, chunk=3500)


@rule("choose-type-two-values-match-all", 1559,
      'match="all"/default: element tests true when all conditions test true for ALL given test values (type="book chapter" for a book is false)',
      "exhaustive: the type-with-two-values x match all/default cases of the condition-subset enumeration")
def _():
    if not CASES_TYPE_ALL:
        raise AssertionError("run choose-conditions-matchmodes first")
    return pack_check(CASES_TYPE_ALL, [CITEM], cite=CCITE, chunk=3500)


def branch(truth, mode):
    t = {"all": ("book", "article"), "any": ("article book", "article chapter"), "none": ("article chapter", "article book")}[mode]
    return f'type="{t[0] if truth else t[1]}"' + ('' if mode == "all" else f' match="{mode}"')


@rule("choose-first-true-branch-wins", 1477,
      "cs:if, then cs:else-if..., then optional cs:else: the first branch testing true is rendered",
      "exhaustive: 0-3 else-ifs x else present/absent x truth x per-branch match mode")
def _():
    cases = []
    for n_elif in range(0, 4):
        nb = 1 + n_elif
        for modes in itertools.product(("all", "any", "none"), repeat=nb):
            for truths in itertools.product((True, False), repeat=nb):
                for has_else in (False, True):
                    xml = "<choose>"
                    for i in range(nb):
                        tag = "if" if i == 0 else "else-if"
                        xml += f'<{tag} {branch(truths[i], modes[i])}><text value="{i + 1}"/></{tag}>'
                    if has_else:
                        xml += '<else><text value="E"/></else>'
                    xml += "</choose>"
                    first = next((i for i in range(nb) if truths[i]), None)
                    exp = str(first + 1) if first is not None else ("E" if has_else else "")
                    cases.append((f"{modes} {truths} else={has_else}", xml, exp))
    return pack_check(cases, [CITEM], cite=CCITE)


@rule("choose-else-rendered-only-when-none-true", 1477, "else renders only if no preceding if/else-if is true", "covered by first-true-branch-wins")
def _():
    return pack_check([("else", '<choose><if type="article"><text value="A"/></if><else><text value="E"/></else></choose>', "E"),
                       ("if wins over else", '<choose><if type="book"><text value="A"/></if><else><text value="E"/></else></choose>', "A"),
                       ("later true else-if not run after earlier true",
                        '<choose><if type="book"><text value="1"/></if><else-if type="book"><text value="2"/></else-if></choose>', "1")],
                      [CITEM])


@rule("choose-structure-invalid", 1477,
      "cs:choose requires a cs:if child; else-if only after if; else last; cs:else non-empty; if/else-if carry one or more conditions",
      "example")
def _():
    t = '<text value="x"/>'
    return invalid_check([
        ("choose without if", style(f"<choose><else>{t}</else></choose>")),
        ("empty choose", style("<choose/>")),
        ("else-if before if", style(f'<choose><else-if type="book">{t}</else-if></choose>')),
        ("empty else", style(f'<choose><if type="book">{t}</if><else/></choose>')),
        ("else before else-if", style(f'<choose><if type="book">{t}</if><else>{t}</else><else-if type="book">{t}</else-if></choose>')),
        ("if without condition", style(f"<choose><if>{t}</if></choose>")),
        ("else-if without condition", style(f'<choose><if type="book">{t}</if><else-if>{t}</else-if></choose>')),
        ("two elses", style(f'<choose><if type="book">{t}</if><else>{t}</else><else>{t}</else></choose>')),
    ])


@rule("choose-disambiguate-true-only", 1485, 'disambiguate: "true" (the only allowed value)', "example")
def _():
    return invalid_check([("disambiguate=false", style('<choose><if disambiguate="false"><text value="x"/></if></choose>'))])


not_checkable("choose-disambiguate-behaviour", 1485,
              "element content is only rendered if it disambiguates two otherwise identical citations",
              "disambiguation behaviour is the subject of scripts/formal_csl_disambiguation.py and the disambiguation spec area")
not_checkable("choose-disambiguate-single-value", 1553,
              "With the exception of disambiguate, all conditions allow for multiple test values",
              "covered by the multi-value tests of the other conditions; disambiguate takes only the value true")


@rule("choose-match-invalid-value", 1556, 'match allowed values: "all", "any", "none"', "example")
def _():
    return invalid_check([("match=bogus", style('<choose><if type="book" match="some"><text value="x"/></if></choose>'))])


@rule("choose-match-default-all", 1559, '"all" is the default', "exhaustive: part of choose-conditions-matchmodes (mode None), spot check")
def _():
    return pack_check([("default, both true", '<choose><if type="book" variable="title"><text value="Y"/></if><else><text value="N"/></else></choose>', "Y"),
                       ("default, one false", '<choose><if type="book" variable="publisher"><text value="Y"/></if><else><text value="N"/></else></choose>', "N"),
                       ("default multi-values one false", '<choose><if type="book article"><text value="Y"/></if><else><text value="N"/></else></choose>', "N")],
                      [CITEM])


# --- is-numeric ------------------------------------------------------------
NUM_TOKEN = r"[A-Za-z]*\d+[A-Za-z]*"
NUM_RE = re.compile(rf"^{NUM_TOKEN}(\s*[-,&]\s*{NUM_TOKEN})*$")


def is_numeric_ref(s) -> bool:
    if isinstance(s, int):
        return True
    return bool(NUM_RE.match(s))


def numeric_strings():
    toks1 = ["2", "12", "D2", "2b", "L2d", "2nd", "a1", "ab2cd", "second", "iv", "A", "edition", "2nd edition", ""]
    seps = ["-", ",", "&", ", ", " - ", " & ", "-", " ,", "", " ", "/", ";", " and "]
    out = ["2nd", "second", "2nd edition", "D2", "2b", "L2d", "2, 3", "2-4", "2 & 4", "2,3", "2&4", "2 -4", "2- 4",
           "0", "007", "1st", "3rd", "22nd", "1-2-3", "1,2,3", "1 & 2 & 3", "1, 2 & 3", "L2d-L3e",
           " ", "-", ",", "&", "2-", "-2", "2,", ",2", "2 2", "2b3", "b2b2", "abc", "2a 2", "page 2", "2 pages"]
    for a in toks1:
        out.append(a)
    for a, b in itertools.product(toks1[:11], repeat=2):
        for s in seps:
            out.append(a + s + b)
    t3 = ["2", "D2", "2b", "second"]
    s3 = ["-", ", ", " & ", ","]
    for a, b, c in itertools.product(t3, repeat=3):
        for s1, s2 in itertools.product(s3, repeat=2):
            out.append(a + s1 + b + s2 + c)
    seen, res = set(), []
    for s in out:
        if s not in seen:
            seen.add(s)
            res.append(s)
    return res


SPEC_NUMERIC_EXAMPLES = [("2nd", True), ("second", False), ("2nd edition", False), ("D2", True), ("2b", True), ("L2d", True),
                         ("2, 3", True), ("2-4", True), ("2 & 4", True)]


def _numeric_check(strs, expect_true: bool):
    items = [{"id": f"n{i}", "type": "book", "title": "T", "number": s} for i, s in enumerate(strs)]
    frag = '<choose><if is-numeric="number"><text value="Y"/></if><else><text value="N"/></else></choose>'
    return cite_check(frag, items, ["Y" if expect_true else "N"] * len(strs), [repr(s) for s in strs])


@rule("choose-is-numeric-spec-examples", 1493,
      'numeric examples verbatim: "D2","2b","L2d","2, 3","2-4","2 & 4" true; "2nd" true; "second","2nd edition" false', "example")
def _():
    items = [{"id": f"n{i}", "type": "book", "title": "T", "number": s} for i, (s, _) in enumerate(SPEC_NUMERIC_EXAMPLES)]
    frag = '<choose><if is-numeric="number"><text value="Y"/></if><else><text value="N"/></else></choose>'
    return cite_check(frag, items, ["Y" if e else "N" for _, e in SPEC_NUMERIC_EXAMPLES], [s for s, _ in SPEC_NUMERIC_EXAMPLES])


def _num_groups():
    strs = numeric_strings()
    yes = [s for s in strs if is_numeric_ref(s)]
    no = [s for s in strs if not is_numeric_ref(s)]
    comma_issue = [s for s in yes if re.search(r",(?!\s)|\s,", s)]
    yes_main = [s for s in yes if s not in set(comma_issue)]
    return yes_main, comma_issue, no


@rule("choose-is-numeric-accepts", 1493,
      "numbers with letter prefixes/suffixes separated by hyphen or ampersand or comma+space, with or without spaces, are numeric",
      "generated: all reference-numeric strings except comma without following space / space before comma, plus integers")
def _():
    yes_main, _, _ = _num_groups()
    o = _numeric_check(yes_main, True)
    items = [{"id": f"k{i}", "type": "book", "title": "T", "number": v} for i, v in enumerate([2, 15, 0])]
    frag = '<choose><if is-numeric="number"><text value="Y"/></if><else><text value="N"/></else></choose>'
    o2 = cite_check(frag, items, ["Y"] * 3, ["int 2", "int 15", "int 0"])
    return outcome(o.cases + o2.cases, [x for q in (o, o2) if q.status == FAIL for x in q.examples],
                   [x for q in (o, o2) if q.status == JS_PARITY for x in q.examples])


@rule("choose-is-numeric-comma-spacing", 1494,
      'numbers "may be separated by a comma ... with or without spaces": "2,3" and "2 ,3" are numeric',
      "generated: reference-numeric strings whose comma separator has no following space or has a preceding space")
def _():
    _, comma_issue, _ = _num_groups()
    return _numeric_check(comma_issue, True)


@rule("choose-is-numeric-rejects", 1493,
      "content is numeric only if it solely consists of numbers (with letter prefix/suffix) and the listed separators; anything else false",
      "generated: strings the reference says are not numeric (words, roman numerals, other separators, dangling separators, digit-letter-digit)")
def _():
    _, _, no = _num_groups()
    return _numeric_check(no, False)


@rule("choose-is-numeric-variables", 1491, "is-numeric tests the given variables (number variables, locator, text variables), empty/absent are not numeric",
      "exhaustive: number variables x {numeric, non-numeric, absent, empty}")
def _():
    nvars = ["chapter-number", "collection-number", "edition", "issue", "number", "number-of-pages", "number-of-volumes",
             "page", "part-number", "printing-number", "section", "supplement-number", "version", "volume"]
    vals = [("2", True), ("D2-4", True), ("second", False), ("2nd edition", False), (None, False), ("", False)]
    bad, par, n = [], [], 0
    for v in nvars:
        items = []
        for i, (val, _) in enumerate(vals):
            it = {"id": f"i{i}", "type": "book", "title": "T"}
            if val is not None:
                it[v] = val
            items.append(it)
        frag = f'<choose><if is-numeric="{v}"><text value="Y"/></if><else><text value="N"/></else></choose>'
        o = cite_check(frag, items, ["Y" if e else "N" for _, e in vals], [f"{v}={x!r}" for x, _ in vals])
        n += o.cases
        if o.status == FAIL:
            bad += o.examples
        elif o.status == JS_PARITY:
            par += o.examples
    return outcome(n, bad, par)


@rule("choose-is-numeric-text-variable", 1491, "is-numeric applies to any variable listed in Appendix IV (e.g. title)", "example")
def _():
    vals = [("2", True), ("2nd", True), ("second", False), ("2nd edition", False)]
    items = [{"id": f"i{i}", "type": "book", "title": v} for i, (v, _) in enumerate(vals)]
    frag = '<choose><if is-numeric="title"><text value="Y"/></if><else><text value="N"/></else></choose>'
    return cite_check(frag, items, ["Y" if e else "N" for _, e in vals], [v for v, _ in vals])


def _locator_numeric(strs, expect):
    cite = [{"id": "i1", "locator": x, "label": "page"} for x in strs]
    frag = '<choose><if is-numeric="locator"><text value="Y"/></if><else><text value="N"/></else></choose>'
    return cite_check(frag, [{"id": "i1", "type": "book", "title": "T"}], ["Y" if expect else "N"] * len(strs), strs, cite=cite)


@rule("choose-is-numeric-locator", 1491, "is-numeric on the locator variable (numeric locators)", "generated")
def _():
    return _locator_numeric(["5", "5-7", "5, 7", "5 & 7", "5a", "p5", "12-14, 20"], True)


@rule("choose-is-numeric-locator-rejects", 1491, "is-numeric on the locator variable: non-numeric locators", "generated")
def _():
    return _locator_numeric(["xii", "ch. 5", "ii-iv", "see 5"], False)


# --- is-uncertain-date -----------------------------------------------------
@rule("choose-is-uncertain-date", 1499, "is-uncertain-date tests whether the given date variables contain approximate dates",
      "exhaustive: 6 date variables x 7 date shapes")
def _():
    dvars = ["issued", "accessed", "original-date", "event-date", "submitted", "available-date"]
    shapes = [("absent", None, False), ("plain", {"date-parts": [[2003]]}, False), ("circa", {"date-parts": [[2003]], "circa": True}, True),
              ("circa false", {"date-parts": [[2003]], "circa": False}, False),
              ("circa range", {"date-parts": [[2003], [2005]], "circa": True}, True),
              ("circa full", {"date-parts": [[2003, 5, 7]], "circa": True}, True),
              ("range plain", {"date-parts": [[2003], [2005]]}, False)]
    items = []
    for i, (_, d, _) in enumerate(shapes):
        it = {"id": f"i{i}", "type": "book", "title": "T"}
        if d is not None:
            for v in dvars:
                it[v] = d
        items.append(it)
    return matrix_check(lambda v: f'<choose><if is-uncertain-date="{v}"><text value="Y"/></if><else><text value="N"/></else></choose>',
                        dvars, items, lambda ii, v: "Y" if shapes[ii][2] else "N", [s[0] for s in shapes])


@rule("choose-is-uncertain-date-nondate", 1499, "is-uncertain-date on a non-date or absent variable is false", "example")
def _():
    it = {"id": "i1", "type": "book", "title": "T", "issued": {"date-parts": [[2003]], "circa": True}}
    cases = [(f"{v}", f'<choose><if is-uncertain-date="{v}"><text value="Y"/></if><else><text value="N"/></else></choose>', "N")
             for v in ("title", "author", "volume", "accessed")]
    return pack_check(cases, [it])


# --- locator ---------------------------------------------------------------
LOCATORS = ["act", "appendix", "article-locator", "book", "canon", "chapter", "column", "elocation", "equation", "figure",
            "folio", "issue", "line", "note", "opus", "page", "paragraph", "part", "rule", "scene", "section", "sub-verbo",
            "supplement", "table", "timestamp", "title-locator", "verse", "version", "volume"]


@rule("choose-locator-types", 1502,
      "locator tests whether the cite's locator type matches the given types; sub-verbo for 'sub verbo'",
      "exhaustive: 29 locator labels x 29 tested values (+ no-locator cite, multi-value lists)")
def _():
    cite = [{"id": "i1", "locator": "5", "label": lab} for lab in LOCATORS] + [{"id": "i1"}]
    it = {"id": "i1", "type": "book", "title": "T"}
    labels = LOCATORS + ["(no locator)"]
    items = [it] * len(cite)
    values = LOCATORS + ["bogus"]
    o1 = matrix_check(lambda v: f'<choose><if locator="{v}"><text value="Y"/></if><else><text value="N"/></else></choose>',
                      values, [it] * len(cite), lambda ii, v: "Y" if ii < len(LOCATORS) and LOCATORS[ii] == v else "N",
                      labels, cite=cite)
    # multi-value: any/all/none over pairs
    pairs = [("page", "chapter"), ("sub-verbo", "verse"), ("book", "page"), ("page", "page"), ("folio", "line")]
    vals = [(p, m) for p in pairs for m in ("any", "all", "none")]

    def frag(pm):
        (a, b), m = pm
        return f'<choose><if locator="{a} {b}" match="{m}"><text value="Y"/></if><else><text value="N"/></else></choose>'

    def exp(ii, pm):
        (a, b), m = pm
        lab = LOCATORS[ii] if ii < len(LOCATORS) else None
        ta, tb = lab == a, lab == b
        r = {"any": ta or tb, "all": ta and tb, "none": not (ta or tb)}[m]
        return "Y" if r else "N"

    o2 = matrix_check(frag, vals, [it] * len(cite), exp, labels, cite=cite)
    n = o1.cases + o2.cases
    return outcome(n, [x for o in (o1, o2) if o.status == FAIL for x in o.examples],
                   [x for o in (o1, o2) if o.status == JS_PARITY for x in o.examples])


@rule("choose-locator-default-label", 1502, "locator without an explicit label uses the default label (page)", "example")
def _():
    it = {"id": "i1", "type": "book", "title": "T"}
    cases = [("no label tests page", '<choose><if locator="page"><text value="Y"/></if><else><text value="N"/></else></choose>', "Y"),
             ("no label tests chapter", '<choose><if locator="chapter"><text value="Y"/></if><else><text value="N"/></else></choose>', "N")]
    return pack_check(cases, [it], cite=[{"id": "i1", "locator": "5"}])


@rule("choose-locator-bibliography", 1502, "locator in bibliography (no cite locator) tests false", "example")
def _():
    it = {"id": "i1", "type": "book", "title": "T"}
    st = style('<text variable="title"/>', '<choose><if locator="page"><text value="Y"/></if><else><text value="N"/></else></choose>')
    return expect_all([("bib", job(st, [it], mode="bibliography"), "N")])


# --- position ---------------------------------------------------------------
not_checkable("choose-position-semantics", 1506,
              "position: first / ibid / ibid-with-locator / subsequent / near-note and their implications (L1506-1545)",
              "checked elsewhere: scripts/formal_csl_positions.py verifies the position semantics formally (not repeated here)")


@rule("choose-position-bibliography-false", 1509, "When called within the scope of cs:bibliography, position tests false", "exhaustive: 5 positions x match modes")
def _():
    it = {"id": "i1", "type": "book", "title": "T"}
    cases = []
    for pos in ("first", "ibid", "ibid-with-locator", "subsequent", "near-note"):
        for mode, exp in (("all", "N"), ("any", "N"), ("none", "Y")):
            st = style('<text variable="title"/>',
                       f'<choose><if position="{pos}" match="{mode}"><text value="Y"/></if><else><text value="N"/></else></choose>')
            cases.append((f"{pos} {mode}", job(st, [it], mode="bibliography"), exp))
    return expect_all(cases)


# --- type ------------------------------------------------------------------
TYPES = ["article", "article-journal", "article-magazine", "article-newspaper", "bill", "book", "broadcast", "chapter",
         "classic", "collection", "dataset", "document", "entry", "entry-dictionary", "entry-encyclopedia", "event", "figure",
         "graphic", "hearing", "interview", "legal_case", "legislation", "manuscript", "map", "motion_picture",
         "musical_score", "pamphlet", "paper-conference", "patent", "performance", "periodical", "personal_communication",
         "post", "post-weblog", "regulation", "report", "review", "review-book", "software", "song", "speech", "standard",
         "thesis", "treaty", "webpage"]


@rule("choose-type-single", 1546, "type tests whether the item matches the given types (Appendix III)",
      "exhaustive: all 45 types x all 45 tested types")
def _():
    items = [{"id": f"t{i}", "type": t, "title": "T"} for i, t in enumerate(TYPES)]
    return matrix_check(lambda v: f'<choose><if type="{v}"><text value="Y"/></if><else><text value="N"/></else></choose>',
                        TYPES, items, lambda ii, v: "Y" if TYPES[ii] == v else "N", TYPES)


MODES = ("any", "none")


def _reg(fn):
    global CHOOSE_TYPE_MULTI
    CHOOSE_TYPE_MULTI = fn
    return fn


@rule("choose-type-multi", 1553, 'type allows multiple space-separated values (e.g. "book thesis") with match all/any/none',
      "exhaustive: all item types x all unordered type pairs x match any/none")
@_reg
def _():
    items = [{"id": f"t{i}", "type": t, "title": "T"} for i, t in enumerate(TYPES)]
    vals = [(a, b, m) for a, b in itertools.combinations(TYPES, 2) for m in MODES]

    def frag(v):
        a, b, m = v
        return f'<choose><if type="{a} {b}" match="{m}"><text value="Y"/></if><else><text value="N"/></else></choose>'

    def exp(ii, v):
        a, b, m = v
        t = TYPES[ii]
        r = {"any": t in (a, b), "all": t == a and t == b, "none": t not in (a, b)}[m]
        return "Y" if r else "N"
    return matrix_check(frag, vals, items, exp, TYPES, chunk=800)


@rule("choose-type-multi-all", 1559, 'type="a b" match="all" is true only if the item matches both given types (never, for distinct types)',
      "exhaustive: all item types x all unordered type pairs x match all")
def _():
    global MODES
    MODES = ("all",)
    try:
        return CHOOSE_TYPE_MULTI()
    finally:
        MODES = ("any", "none")


# --- variable ----------------------------------------------------------------
@rule("choose-variable-nonempty", 1549, "variable tests whether the (long forms of the) variables contain non-empty values",
      "exhaustive: text/names/date/number variables x {present, empty, absent} shapes")
def _():
    specs = {
        "title": [("x", True), ("", False), (None, False)],
        "container-title": [("x", True), ("", False), (None, False)],
        "URL": [("http://x", True), ("", False), (None, False)],
        "author": [([{"family": "D", "given": "J"}], True), ([{"literal": "Org"}], True), ([], False), (None, False)],
        "editor": [([{"family": "D"}], True), ([], False), (None, False)],
        "issued": [({"date-parts": [[2000]]}, True), ({"date-parts": [[2000, 5, 3]]}, True), ({"literal": "forthcoming"}, True), (None, False)],
        "accessed": [({"date-parts": [[2000]]}, True), (None, False)],
        "volume": [("2", True), (2, True), ("", False), (None, False)],
        "page": [("1-5", True), ("", False), (None, False)],
        "edition": [("second", True), (3, True), (None, False)],
    }
    bad, par, n = [], [], 0
    for v, shapes in specs.items():
        items = []
        for i, (val, _) in enumerate(shapes):
            it = {"id": f"i{i}", "type": "book", "title": "T0"}
            if val is not None:
                it[v] = val
            elif v == "title":
                del it["title"]
            items.append(it)
        # all cites must render something: append a constant
        frag = f'<choose><if variable="{v}"><text value="Y"/></if><else><text value="N"/></else></choose>'
        o = cite_check(frag, items, ["Y" if e else "N" for _, e in shapes], [f"{v}={x!r}" for x, _ in shapes])
        n += o.cases
        if o.status == FAIL:
            bad += o.examples
        elif o.status == JS_PARITY:
            par += o.examples
    return outcome(n, bad, par)


@rule("choose-variable-default-long-form", 1549, "variable tests the default (long) forms: title-short alone does not satisfy variable=title",
      "example")
def _():
    a = {"id": "i1", "type": "book", "title-short": "S"}
    b = {"id": "i2", "type": "book", "title": "L"}
    f = lambda v: f'<choose><if variable="{v}"><text value="Y"/></if><else><text value="N"/></else></choose>'  # noqa: E731
    cases = [("title with only title-short", job(style(f("title")), [a]), "N"),
             ("title-short with only title", job(style(f("title-short")), [b]), "N"),
             ("title-short with title-short", job(style(f("title-short")), [a]), "Y"),
             ("container-title-short only",
              job(style(f("container-title")), [{"id": "i3", "type": "book", "title": "x", "container-title-short": "S"}]), "N")]
    return expect_all(cases)


@rule("choose-variable-locator-and-multi", 1549, "variable=locator tests whether the cite has a locator", "example")
def _():
    it = {"id": "i1", "type": "book", "title": "T"}
    f = '<choose><if variable="locator"><text value="Y"/></if><else><text value="N"/></else></choose>'
    cite = [{"id": "i1", "locator": "5", "label": "page"}, {"id": "i1"}]
    return cite_check(f, [it, it], ["Y", "N"], ["with", "without"], cite=cite)


# --- delimiter inside choose output (L1566) --------------------------------------
@rule("choose-delimiter-applied", 1566,
      "Delimiters from the nearest ancestor delimiting element are applied within the output of cs:choose (if / else-if / else)",
      "exhaustive: matching branch if/else-if/else x contents of 1-3 elements x empty siblings")
def _():
    cases = []
    for which in ("if", "elif", "else", "none"):
        for kids in (1, 2, 3):
            body = "".join(f'<text value="{c}"/>' for c in "bcd"[:kids])
            exp_inner = "|".join("bcd"[:kids])
            t_if = "book" if which == "if" else "article"
            t_elif = "book" if which == "elif" else "article"
            xml = (f'<choose><if type="{t_if}">{body}</if><else-if type="{t_elif}">{body}</else-if>'
                   + (f"<else>{body}</else>" if which == "else" else "") + "</choose>")
            # 'none': neither if nor else-if true and no else: choose is empty
            exp = "a|" + exp_inner + "|e" if which != "none" else "a|e"
            cases.append((f"{which} x{kids}", f'<group delimiter="|"><text value="a"/>{xml}<text value="e"/></group>', exp))
    # nested choose and macro-in-choose
    cases.append(("nested choose", '<group delimiter="|"><text value="a"/><choose><if type="book"><choose><if type="book"><text value="b"/><text value="c"/></if></choose></if></choose><text value="e"/></group>', "a|b|c|e"))
    return pack_check(cases, [CITEM])


sys.exit(main("rendering", "cs:layout, cs:text, cs:group, cs:choose"))
