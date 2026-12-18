#!/usr/bin/env python3
"""Coverage pass for the appendices area: one rule per statement unit in Appendix I
(categories), Appendix III (item types) and Appendix IV (variables), with exact unit ranges.

Units come from spec_coverage.py (the same splitter that decides what is covered). Every check is
batched once and cached, so the whole file costs one citeproc-rs run and one citeproc-js run.

  category unit   -> <category field=NAME> renders the value (exact match)
  type unit       -> <if type=NAME> matches items of type NAME and no other type (exhaustive pairs)
  variable unit   -> rendered by the element that the spec's section allows, and not by the others
                     (text/number/date/names matrix); processor-assigned variables get targeted checks
  anything else   -> not_checkable("informative: ...") (prose that falls in the appendix range)
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import harness as h  # noqa: E402
from harness import rule, not_checkable, job, render, main, Outcome  # noqa: E402
from harness import PASS, FAIL, JS_PARITY  # noqa: E402
import spec_coverage as cv  # noqa: E402

LINES = cv.spec_lines()
UNITS = cv.units(LINES)


def unesc(s: str) -> str:
    return s.replace("\\", "")


def find_heading(title: str) -> int:
    for i, l in enumerate(LINES):
        if l.strip() == title:
            return i + 1
    raise RuntimeError(title)


APPX_I = find_heading("Appendix I - Categories")
APPX_II = find_heading("Appendix II - Terms")
APPX_III = find_heading("Appendix III - Types")
APPX_IV = find_heading("Appendix IV - Variables")
APPX_V = find_heading("Appendix V - Page Range Formats")
NUM_H = find_heading("Number Variables")
DATE_H = find_heading("Date Variables")
NAME_H = find_heading("Name Variables")
STD_H = find_heading("Standard Variables")

# ---------------------------------------------------------------------------
# Lists, taken from the units themselves
# ---------------------------------------------------------------------------
CAT_NAMES, TYPE_NAMES = [], []
SECTION_OF: dict[str, str] = {}  # variable name -> "std" | "num" | "date" | "name"
for a, b, t in UNITS:
    if APPX_I <= a < APPX_II:
        m = re.match(r"^-\s+([a-z][a-z_\\\-]*)", t)
        if m:
            CAT_NAMES.append(unesc(m.group(1)))
    elif APPX_III <= a < APPX_IV:
        m = re.match(r"^([a-z][a-z_\\\-]*)(?=\s)", t)
        if m and not t.startswith("Appendix"):
            TYPE_NAMES.append(unesc(m.group(1)))
    elif APPX_IV <= a < APPX_V:
        m = re.match(r"^([A-Za-z][A-Za-z_\\\-]*)(?=\s)", t)
        if m:
            name = unesc(m.group(1))
            sec = "std" if a < NUM_H else "num" if a < DATE_H else "date" if a < NAME_H else "name"
            SECTION_OF.setdefault(name, sec)

VALID_ELEMENTS = {  # element -> sections it may render (spec: text=standard, number=number, ...)
    "text": {"std", "num"}, "number": {"num"}, "date": {"date"}, "names": {"name"},
}
# variables whose value the processor assigns: targeted checks below, not the input matrix
PROCESSOR_ASSIGNED = {"citation-number", "first-reference-note-number", "locator", "year-suffix",
                      "page-first"}
MATRIX_VARS = [v for v in SECTION_OF if v not in PROCESSOR_ASSIGNED]


def token(v: str) -> str:
    idx = MATRIX_VARS.index(v) + 1
    sec = SECTION_OF[v]
    if sec == "date":
        return str(1700 + idx)
    if sec == "num":
        return str(4000 + idx)
    if sec == "name":
        return f"Zn{idx}q"
    return f"Zv{idx}q"


def item_value(v: str):
    tok = token(v)
    sec = SECTION_OF[v]
    if sec == "date":
        return {"date-parts": [[int(tok)]]}
    if sec == "name":
        return [{"family": tok, "given": "G"}]
    return tok


MATRIX_ITEM = {"id": "I", "type": "book"}
MATRIX_ITEM.update({v: item_value(v) for v in MATRIX_VARS})
MATRIX_ITEM["page"] = token("page") if "page" in SECTION_OF else "4000"


def mkstyle(cit: str, info: str = "", bib: str | None = None, cls: str = "in-text",
            cit_attrs: str = "") -> str:
    b = f"<bibliography><layout>{bib}</layout></bibliography>" if bib is not None else ""
    return ('<?xml version="1.0" encoding="utf-8"?>'
            f'<style xmlns="http://purl.org/net/xbiblio/csl" class="{cls}" version="1.0">'
            "<info><title>spec check</title><id>spec-check</id>"
            f"<updated>2024-01-01T00:00:00+00:00</updated>{info}</info>"
            f"<citation {cit_attrs}><layout>{cit}</layout></citation>{b}</style>")


# ---------------------------------------------------------------------------
# Case batch (built once, rendered once per engine)
# ---------------------------------------------------------------------------
CASES: list[dict] = []  # {"label", "job", "exp", "pred", "unit"}
_RESULTS = None


def add_case(unit_key: str, label: str, j: dict, exp: str, pred) -> None:
    CASES.append({"unit": unit_key, "label": label, "job": j, "exp": exp, "pred": pred})


def build_cases() -> None:
    # categories
    for n in CAT_NAMES:
        st = mkstyle('<text value="SENT"/>', f'<category field="{n}"/>')
        add_case(f"cat:{n}", f"field={n}", job(st, [{"id": "I", "type": "book", "title": "T"}]),
                 "SENT", lambda o: o == "SENT")
    # types: every (T, U) pair
    for t in TYPE_NAMES:
        for u in TYPE_NAMES:
            st = mkstyle('<text value="X"/><choose>'
                         f'<if type="{t}"><text value="SENT"/></if></choose>')
            exp = "X" + ("SENT" if t == u else "")
            add_case(f"type:{t}", f"<if type={t}> vs {u}",
                     job(st, [{"id": "I", "type": u, "title": "T"}]), exp, lambda o, e=exp: o == e)
    # variables: every element against every matrix variable
    elems = {"text": '<text variable="{v}"/>', "number": '<number variable="{v}"/>',
             "date": '<date variable="{v}"><date-part name="year"/></date>',
             "names": '<names variable="{v}"><name/></names>'}
    for v in MATRIX_VARS:
        for el, tmpl in elems.items():
            st = mkstyle(tmpl.format(v=v))
            tok = token(v)
            ok = SECTION_OF[v] in VALID_ELEMENTS[el]
            if ok:
                add_case(f"var:{v}", f"<{el} variable={v}>", job(st, [MATRIX_ITEM]),
                         f"contains {tok}", lambda o, t=tok: t in o)
            else:
                add_case(f"var:{v}", f"<{el} variable={v}> (wrong element)", job(st, [MATRIX_ITEM]),
                         f"omits {tok}", lambda o, t=tok: t not in o)
    # processor-assigned variables
    bib_items = [{"id": "A", "type": "book", "title": "Ta"}, {"id": "B", "type": "book", "title": "Tb"},
                 {"id": "C", "type": "book", "title": "Tc"}]
    bst = mkstyle('<text value="P"/>', bib='<text value="P"/><text variable="citation-number"/>')
    want = ["P1", "P2", "P3"]
    add_case("cn", "citation-number lines", job(bst, bib_items, mode="bibliography",
             clusters=[{"id": "c1", "noteIndex": 0, "items": [{"id": "A"}, {"id": "B"}, {"id": "C"}]}]),
             repr(want), lambda o: o.split("\n") == want)
    note_items = [{"id": "A", "type": "book", "title": "Ta"}, {"id": "B", "type": "book", "title": "Tb"}]
    layout = '<text value="P"/><text variable="first-reference-note-number"/>'
    add_case("fr", "first-reference note style",
             job(mkstyle(layout, cls="note"), note_items, clusters=[
                 {"id": "c1", "noteIndex": 1, "items": [{"id": "A"}]},
                 {"id": "c2", "noteIndex": 2, "items": [{"id": "B"}]},
                 {"id": "c3", "noteIndex": 3, "items": [{"id": "A"}]}]),
             "P\nP\nP1", lambda o: o == "P\nP\nP1")
    add_case("fr", "first-reference in-text style",
             job(mkstyle(layout), note_items, clusters=[
                 {"id": "c1", "noteIndex": 0, "items": [{"id": "A"}]},
                 {"id": "c2", "noteIndex": 0, "items": [{"id": "A"}]}]),
             "P\nP", lambda o: o == "P\nP")
    add_case("page-first", "page-first derived",
             job(mkstyle('<text variable="page-first"/>'),
                 [{"id": "P", "type": "book", "title": "T", "page": "4055-4060"}]),
             "4055", lambda o: o == "4055")
    ys = mkstyle('<names variable="author"><name form="short"/></names>'
                 '<date variable="issued"><date-part name="year"/></date><text variable="year-suffix"/>',
                 cit_attrs='disambiguate-add-year-suffix="true"')
    who = [{"family": "Zdoe", "given": "J"}]
    add_case("year-suffix", "disambiguation",
             job(ys, [{"id": "A", "type": "book", "title": "Ta", "author": who, "issued": {"date-parts": [[2000]]}},
                      {"id": "B", "type": "book", "title": "Tb", "author": who, "issued": {"date-parts": [[2000]]}}],
                 clusters=[{"id": "c1", "noteIndex": 0, "items": [{"id": "A"}, {"id": "B"}]}]),
             "2000a and 2000b", lambda o: "2000a" in o and "2000b" in o)
    for lab in ["act", "appendix", "article-locator", "book", "canon", "chapter", "column", "elocation",
                "equation", "figure", "folio", "issue", "line", "note", "opus", "page", "paragraph", "part",
                "rule", "scene", "section", "sub-verbo", "supplement", "table", "timestamp",
                "title-locator", "verse", "version", "volume"]:
        st = mkstyle('<group delimiter=" "><label variable="locator" form="long"/><text variable="locator"/></group>')
        add_case("locator", f"label={lab}",
                 job(st, [{"id": "A", "type": "book", "title": "T"}],
                     clusters=[{"id": "c1", "noteIndex": 0, "items": [{"id": "A", "label": lab, "locator": "ZLOC"}]}]),
                 "<term> ZLOC", lambda o: o.endswith(" ZLOC") and o[:-5].strip() != "")


# ---------------------------------------------------------------------------
# Running the batch
# ---------------------------------------------------------------------------
def render_js_safe(jobs):
    if not h.CITEPROC_JS:
        return None
    inp = "".join(json.dumps(j) + "\n" for j in jobs)
    p = subprocess.run(["node", str(h.JS_RUNNER), h.CITEPROC_JS, h.LOCALES],
                       input=inp, capture_output=True, text=True, timeout=900)
    by_id = {}
    for line in p.stdout.splitlines():
        if line.startswith("{"):  # citeproc-js also prints warnings on stdout; skip those
            r = json.loads(line)
            by_id[r["id"]] = r
    out = []
    for j in jobs:
        r = by_id.get(j["id"])
        out.append("ERROR: no result" if r is None else (r["output"] if r.get("ok") else f"ERROR: {r.get('error')}"))
    return out


def results():
    global _RESULTS
    if _RESULTS is None:
        if not CASES:
            build_cases()
        jobs = [c["job"] for c in CASES]
        rs = render(jobs)
        js = render_js_safe(jobs)
        bad, parity = {}, {}
        for i, c in enumerate(CASES):
            if c["pred"](rs[i]):
                continue
            line = f"{c['label']}: expected {c['exp']}, got {rs[i]!r}" + (f", js {js[i]!r}" if js else "")
            if js is not None and c["pred"](js[i]):
                bad.setdefault(c["unit"], []).append(line)
            elif js is not None and js[i] == rs[i]:
                parity.setdefault(c["unit"], []).append(line)
            else:
                bad.setdefault(c["unit"], []).append(line)
        _RESULTS = (bad, parity)
    return _RESULTS


def unit_outcome(unit_key: str | list[str]) -> Outcome:
    keys = [unit_key] if isinstance(unit_key, str) else unit_key
    bad, parity = results()
    n = sum(1 for c in CASES if c["unit"] in keys)
    nb = [l for k in keys for l in bad.get(k, [])]
    np_ = [l for k in keys for l in parity.get(k, [])]
    if nb:
        return Outcome(FAIL, f"{len(nb)}/{n} cases differ from the spec", n, nb[:3])
    if np_:
        return Outcome(JS_PARITY, f"{len(np_)}/{n} cases follow citeproc-js, not the spec", n, np_[:3])
    return Outcome(PASS, "", n)


# ---------------------------------------------------------------------------
# One rule per unit, with the exact unit range
# ---------------------------------------------------------------------------
def _register(rid: str, a: int, b: int, quote: str, method: str, unit_key):
    @rule(rid, (a, b), quote, method)
    def _fn():
        return unit_outcome(unit_key)
    return _fn


def _informative(rid: str, a: int, b: int, quote: str):
    not_checkable(rid, (a, b), quote,
                  "informative: introductory or cross-referencing prose in the appendix; "
                  "no processor output is defined for it.")


for a, b, text in UNITS:
    # Appendix II (terms) belongs to another area; this pass covers I, III and IV only.
    if not ((APPX_I <= a < APPX_II) or (APPX_III <= a < APPX_V)):
        continue
    quote = text[:140]
    m_cat = re.match(r"^-\s+([a-z][a-z_\\\-]*)", text) if APPX_I <= a < APPX_II else None
    m_type = re.match(r"^([a-z][a-z_\\\-]*)(?=\s)", text) if APPX_III <= a < APPX_IV else None
    m_var = re.match(r"^([A-Za-z][A-Za-z_\\\-]*)(?=\s)", text) if APPX_IV <= a < APPX_V else None
    if m_cat and unesc(m_cat.group(1)) in CAT_NAMES:
        n = unesc(m_cat.group(1))
        _register(f"cov.appI.category.{n}", a, b, quote, "exhaustive: <category field> renders", f"cat:{n}")
    elif m_type and unesc(m_type.group(1)) in TYPE_NAMES:
        n = unesc(m_type.group(1))
        _register(f"cov.appIII.type.{n}", a, b, quote,
                  "exhaustive: <if type> pairs against all item types", f"type:{n}")
    elif m_var and unesc(m_var.group(1)) in SECTION_OF:
        n = unesc(m_var.group(1))
        if n == "citation-number":
            keys = ["cn"]
        elif n == "first-reference-note-number":
            keys = ["fr"]
        elif n == "page-first":
            keys = ["page-first"]
        elif n == "year-suffix":
            keys = ["year-suffix"]
        elif n == "locator":
            keys = ["locator"]
        else:
            keys = [f"var:{n}"]
        _register(f"cov.appIV.variable.{n}", a, b, quote,
                  "exhaustive: element matrix (text/number/date/names); processor-assigned: targeted", keys)
    else:
        _informative(f"cov.appendix.prose.L{a}", a, b, quote)


if __name__ == "__main__":
    sys.exit(main("appendices_coverage", "Appendices I, III and IV (coverage pass)"))
