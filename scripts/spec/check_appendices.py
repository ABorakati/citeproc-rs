#!/usr/bin/env python3
"""CSL 1.0.2 spec checks for Appendix I (categories), Appendix III (types) and
Appendix IV (variables), plus the cs:category rules in the info section.

The spec lists are parsed from specification.rst (override the path with CSL_SPEC_RST),
so nothing is copied by hand. The Rust enums are read from crates/csl/src.

Exit status is 0 only when there are no FAILs.
"""
from __future__ import annotations

import os
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import harness as h  # noqa: E402
from harness import rule, not_checkable, job, render, render_js, main, Outcome  # noqa: E402
from harness import PASS, FAIL, JS_PARITY  # noqa: E402

SRC = h.REPO / "crates/csl/src"
# The pinned spec text ($CSL_SPEC_RST, or downloaded and hash-checked by spec_coverage.py).
from spec_coverage import spec_lines  # noqa: E402
LINES = spec_lines()


# ---------------------------------------------------------------------------
# Spec parsing
# ---------------------------------------------------------------------------
def unesc(s: str) -> str:
    """reStructuredText escapes such as ``legal\\_case`` -> ``legal_case``."""
    return s.replace("\\", "")


def heading(title: str, start: int = 0, end: int | None = None) -> int:
    end = len(LINES) if end is None else end
    for i in range(start, end):
        if LINES[i].strip() == title:
            return i
    raise RuntimeError(f"spec heading not found: {title!r}")


def line_containing(sub: str, start: int, end: int) -> int:
    for i in range(start, end):
        if sub in LINES[i]:
            return i
    raise RuntimeError(f"spec text not found: {sub!r}")


APPX_I = heading("Appendix I - Categories")
APPX_II = heading("Appendix II - Terms", APPX_I)
APPX_III = heading("Appendix III - Types", APPX_II)
APPX_IV = heading("Appendix IV - Variables", APPX_III)
APPX_V = heading("Appendix V - Page Range Formats", APPX_IV)
LOCATORS_H = heading("Locators", APPX_II, APPX_III)
MONTHS_H = heading("Months", LOCATORS_H)

NAME_RE = re.compile(r"^([A-Za-z][A-Za-z_\\\-]*)$")
NORMATIVE_RE = re.compile(
    r"\b(must|should|Must|Should|Do not|Use ``|Use |Deprecated|Assigned by|assigned by|May be assigned)\b")

# Category list (Appendix I): "-  name" optionally followed by " - description".
CATEGORIES = []
for i in range(APPX_I + 1, APPX_II):
    m = re.match(r"^-\s+([a-z][a-z_\\\-]*)(?:\s+-\s.*)?$", LINES[i])
    if m:
        CATEGORIES.append((unesc(m.group(1)), i + 1))

# citation-format values in the cs:info section (the cs:category description).
CAT_FORMAT_LINE = line_containing("citation-format`` attribute set to one of", 0, APPX_I)
CITATION_FORMATS = []
for i in range(CAT_FORMAT_LINE, CAT_FORMAT_LINE + 12):
    m = re.match(r'^\s*-\s+"([a-z\-]+)"', LINES[i])
    if m:
        CITATION_FORMATS.append((m.group(1), i + 1))
CAT_ONCE_LINE = line_containing("once to describe how in-text citations", 0, APPX_I)

# Item types (Appendix III): an unindented name line, then an indented description.
TYPES = []  # (name, line, description lines)
_TYPE_RE = re.compile(r"^([a-z][a-z_\\\-]*)$")
for i in range(APPX_III + 1, APPX_IV):
    m = _TYPE_RE.match(LINES[i])
    if not m:
        continue
    desc, j = [], i + 1
    while j < APPX_IV and not _TYPE_RE.match(LINES[j]):
        if LINES[j].strip():
            desc.append(LINES[j].strip())
        j += 1
    TYPES.append((unesc(m.group(1)), i + 1, desc))

# Locator labels (Appendix II, "Locators" term list).
LOCATORS = []
for i in range(LOCATORS_H + 1, MONTHS_H):
    m = re.match(r"^-\s+([a-z][a-z\-]*)$", LINES[i])
    if m:
        LOCATORS.append((m.group(1), i + 1))


def load_vars(title: str, nxt: str):
    """Variables of one Appendix IV subsection: list of (name, line, description lines)."""
    s = heading(title, APPX_IV, APPX_V)
    e = APPX_V if nxt.startswith("Appendix V") else heading(nxt, s, APPX_V)
    out = []
    for i in range(s + 1, e):
        m = NAME_RE.match(LINES[i])
        if not m:
            continue
        desc, j = [], i + 1
        while j < e and not NAME_RE.match(LINES[j]):
            if LINES[j].strip():
                desc.append(LINES[j].strip())
            j += 1
        out.append((unesc(m.group(1)), i + 1, desc))
    return out


STD_DEF = load_vars("Standard Variables", "Number Variables")
NUM_DEF = load_vars("Number Variables", "Date Variables")
DATE_DEF = load_vars("Date Variables", "Name Variables")
NAME_DEF = load_vars("Name Variables", "Appendix V - Page Range Formats")
STD_N = [n for n, _, _ in STD_DEF]
NUM_N = [n for n, _, _ in NUM_DEF]
DATE_N = [n for n, _, _ in DATE_DEF]
NAME_N = [n for n, _, _ in NAME_DEF]
TYPE_N = [n for n, _, _ in TYPES]
CAT_N = [n for n, _ in CATEGORIES]
LOC_N = [n for n, _ in LOCATORS]


# ---------------------------------------------------------------------------
# Rust source parsing
# ---------------------------------------------------------------------------
def read_src(rel: str) -> str:
    return (SRC / rel).read_text(encoding="utf-8")


def fromstr_map(rel: str, typename: str) -> list[tuple[str, str]]:
    """(accepted string, variant) pairs from `impl FromStr for <typename>`."""
    src = read_src(rel)
    m = re.search(rf"impl FromStr for {typename} \{{(.*?)\n\}}", src, re.S)
    if not m:
        raise RuntimeError(f"no FromStr for {typename} in {rel}")
    out = []
    arm_re = re.compile(r'((?:"[^"]+"\s*\|\s*)*"[^"]+")\s*=>\s*Ok\(\s*\w+::(\w+)\s*\)')
    for arm in arm_re.finditer(m.group(1)):
        for k in re.findall(r'"([^"]+)"', arm.group(1)):
            out.append((k, arm.group(2)))
    return out


def enum_variants(rel: str, typename: str) -> list[str]:
    src = read_src(rel)
    m = re.search(rf"pub enum {typename} \{{(.*?)\n\}}", src, re.S)
    return re.findall(r"^\s+(\w+)(?:\(.*?\))?,\s*$", m.group(1), re.M)


def as_str_arms(rel: str, typename: str) -> list[tuple[str, str]]:
    return re.findall(rf"\b{typename}::(\w+) => \"([^\"]+)\"", read_src(rel))


RS_ENUMS = {
    # name: (source file, FromStr type, spec list, label)
    "Category": ("terms.rs", "Category", CAT_N),
    "CslType": ("style/mod.rs", "CslType", TYPE_N),
    "Variable": ("variables.rs", "Variable", STD_N),
    "NumberVariable": ("variables.rs", "NumberVariable", NUM_N),
    "DateVariable": ("variables.rs", "DateVariable", DATE_N),
    "NameVariable": ("variables.rs", "NameVariable", NAME_N),
}


def norm(s: str) -> str:
    return s.replace("_", "-")


def coverage(rs_keys: list[str], spec_list: list[str]) -> tuple[list[str], list[str], list[str]]:
    """Compare the names accepted by the listed Rust enums with the spec list.

    Returns (spec names not accepted exactly, accepted names that are not in the spec and not
    an alias of a spec name, accepted aliases of spec names). Aliases are matched ignoring case
    and treating "_" and "-" alike, so "doi" is an alias of "DOI".
    """
    rs = []
    for k in rs_keys:
        rs += [s for s, _ in fromstr_map(*RS_ENUMS[k][:2])]
    spec_set = set(spec_list)
    spec_norm = {norm(s).lower() for s in spec_list}
    missing = [s for s in spec_list if s not in rs]
    aliases = sorted({k for k in rs if k not in spec_set and norm(k).lower() in spec_norm})
    extras = sorted({k for k in rs if k not in spec_set and norm(k).lower() not in spec_norm})
    return missing, extras, aliases


# ---------------------------------------------------------------------------
# Style and job helpers
# ---------------------------------------------------------------------------
def mkstyle(cit_layout: str, info_extra: str = "", bib_layout: str | None = None,
            cls: str = "in-text", cit_attrs: str = "") -> str:
    bib = f"<bibliography><layout>{bib_layout}</layout></bibliography>" if bib_layout is not None else ""
    return ('<?xml version="1.0" encoding="utf-8"?>'
            f'<style xmlns="http://purl.org/net/xbiblio/csl" class="{cls}" version="1.0">'
            "<info><title>spec check</title><id>spec-check</id>"
            f"<updated>2024-01-01T00:00:00+00:00</updated>{info_extra}</info>"
            f"<citation {cit_attrs}><layout>{cit_layout}</layout></citation>{bib}</style>")


# Shared case-evaluation with JS-PARITY classification.
# A case is (label, job, expectation text, predicate on output, meta dict).
_CACHE: dict[str, tuple[list, list, list | None]] = {}


def render_js_safe(jobs: list[dict]) -> list[str] | None:
    """Like harness.render_js, but ignores the citeproc-js console warnings that share stdout
    (e.g. "term key is in uppercase form: DOI"), which would otherwise break the JSON parse."""
    if not h.CITEPROC_JS:
        return None
    import json
    import subprocess
    inp = "".join(json.dumps(j) + "\n" for j in jobs)
    p = subprocess.run(["node", str(h.JS_RUNNER), h.CITEPROC_JS, h.LOCALES],
                       input=inp, capture_output=True, text=True, timeout=600)
    by_id = {}
    for line in p.stdout.splitlines():
        if line.startswith("{"):
            r = json.loads(line)
            by_id[r["id"]] = r
    out = []
    for j in jobs:
        r = by_id.get(j["id"])
        if r is None:
            out.append("ERROR: no result from citeproc-js")
        else:
            out.append(r["output"] if r.get("ok") else f"ERROR: {r.get('error')}")
    return out


def run_group(key: str, builder):
    if key not in _CACHE:
        cases = builder()
        jobs = [c[1] for c in cases]
        rs = render(jobs)
        js = render_js_safe(jobs)
        _CACHE[key] = (cases, rs, js)
    return _CACHE[key]


def judge(key: str, builder, select=lambda meta: True) -> Outcome:
    cases, rs, js = run_group(key, builder)
    bad, parity, n = [], [], 0
    for i, (label, _, exp, pred, meta) in enumerate(cases):
        if not select(meta):
            continue
        n += 1
        if pred(rs[i]):
            continue
        line = f"{label}: expected {exp}, got {rs[i]!r}" + (f", js {js[i]!r}" if js is not None else "")
        if js is not None and pred(js[i]):
            bad.append(line)  # citeproc-js follows the spec, rs does not
        elif js is not None and js[i] == rs[i]:
            parity.append(line)  # both deviate the same way
        else:
            bad.append(line)
    if bad:
        return Outcome(FAIL, f"{len(bad)}/{n} cases differ from the spec", n, bad[:5])
    if parity:
        return Outcome(JS_PARITY, f"{len(parity)}/{n} cases follow citeproc-js, not the spec", n, parity[:5])
    return Outcome(PASS, "", n)


def eq(exp: str):
    return lambda out: out == exp


def contains(tok: str):
    return lambda out: tok in out


def absent(tok: str):
    return lambda out: tok not in out


# ---------------------------------------------------------------------------
# Appendix I: categories
# ---------------------------------------------------------------------------
@rule("appI.category.field-values", CATEGORIES[0][1],
      "cs:category may be used multiple times with the field attribute, set to one of the discipline categories",
      "exhaustive")
def _cat_field():
    def build():
        cases = []
        for name, ln in CATEGORIES:
            st = mkstyle('<text value="SENT"/>', f'<category field="{name}"/>')
            cases.append((f"field={name}", job(st, [{"id": "I", "type": "book", "title": "T"}]),
                          "SENT", eq("SENT"), {"line": ln}))
        return cases
    return judge("cat-field", build)


@rule("appI.category.citation-format-values", CITATION_FORMATS[0][1],
      'cs:category citation-format is set to one of "author-date", "author", "numeric", "label", "note"',
      "exhaustive")
def _cat_format():
    def build():
        cases = []
        for name, ln in CITATION_FORMATS:
            st = mkstyle('<text value="SENT"/>', f'<category citation-format="{name}"/>')
            cases.append((f"citation-format={name}", job(st, [{"id": "I", "type": "book", "title": "T"}]),
                          "SENT", eq("SENT"), {"line": ln}))
        return cases
    return judge("cat-format", build)


@rule("appI.category.citation-format-once", CAT_ONCE_LINE + 1,
      "cs:category may be used once to describe how in-text citations are rendered", "example")
def _cat_once():
    def build():
        info = ('<category citation-format="author-date"/>'
                '<category citation-format="numeric"/>')
        st = mkstyle('<text value="SENT"/>', info)
        return [("two citation-format categories", job(st, [{"id": "I", "type": "book", "title": "T"}]),
                 "rejected (ERROR)", lambda out: out.startswith("ERROR"), {})]
    return judge("cat-once", build)


@rule("appI.category.unknown-format-rejected", CAT_FORMAT_LINE + 1,
      'citation-format is "set to one of the following values"', "example")
def _cat_unknown():
    def build():
        st = mkstyle('<text value="SENT"/>', '<category citation-format="bogus"/>')
        return [("citation-format=bogus", job(st, [{"id": "I", "type": "book", "title": "T"}]),
                 "rejected (ERROR)", lambda out: out.startswith("ERROR"), {})]
    return judge("cat-unknown", build)


@rule("appI.category.enum-coverage", APPX_I + 1,
      "Appendix I list: the discipline categories (Category enum in crates/csl/src/terms.rs)", "static")
def _cat_enum():
    missing, extras, aliases = coverage(["Category"], CAT_N)
    rs_variants = enum_variants("terms.rs", "Category")
    detail = []
    if missing:
        detail.append(f"missing {missing}")
    if extras:
        detail.append(f"extra {extras}")
    if aliases:
        detail.append(f"aliases {aliases}")
    status = FAIL if missing else PASS
    if not missing and len(rs_variants) != len(CAT_N):
        status = FAIL
        detail.append(f"enum has {len(rs_variants)} variants, spec lists {len(CAT_N)}")
    return Outcome(status, "; ".join(detail) or f"all {len(CAT_N)} categories accepted", len(CAT_N))


@rule("appI.category.as-str-roundtrip", APPX_I + 1,
      "category names round-trip (as_str and FromStr agree)", "static")
def _cat_roundtrip():
    return _roundtrip("Category", "terms.rs", "Category")


# Generic guidance sentences in Appendix I are advisory.
not_checkable("appI.generic-base.guidance", next(l for n, l in CATEGORIES if n == "generic-base"),
              "generic-base - used for generic styles like Harvard and APA",
              "Advisory: which styles should use a category; a processor has no output contract for it.")
not_checkable("appI.category.field-discipline-meaning", APPX_I + 1,
              "Appendix I list of discipline categories",
              "Advisory: the spec gives no rendering behaviour for the field attribute beyond the list itself.")


# ---------------------------------------------------------------------------
# Appendix III: types
# ---------------------------------------------------------------------------
@rule("appIII.if-type.exhaustive", TYPES[0][1],
      "every listed item type is recognised; <if type=T> matches exactly the items of type T", "exhaustive")
def _if_type():
    def build():
        cases = []
        for t in TYPE_N:
            for u in TYPE_N:
                st = mkstyle('<text value="X"/><choose>'
                             f'<if type="{t}"><text value="SENT"/></if></choose>')
                exp = "X" + ("SENT" if t == u else "")
                cases.append((f"<if type={t}> vs item {u}",
                              job(st, [{"id": "I", "type": u, "title": "T"}]),
                              exp, eq(exp), {"t": t, "u": u}))
        return cases
    return judge("types", build)


@rule("appIII.enum-coverage", APPX_III + 1,
      "Appendix III list of item types (CslType enum in crates/csl/src/style/mod.rs)", "static")
def _types_enum():
    missing, extras, aliases = coverage(["CslType"], TYPE_N)
    variants = enum_variants("style/mod.rs", "CslType")
    all_list = re.findall(r"CslType::(\w+)", re.search(
        r"pub const ALL: &'static \[CslType\] = &\[(.*?)\];", read_src("style/mod.rs"), re.S).group(1))
    detail = []
    status = PASS
    if missing:
        status = FAIL
        detail.append(f"missing from FromStr: {missing}")
    if set(all_list) != set(variants) or len(all_list) != len(variants):
        status = FAIL
        detail.append("CslType::ALL does not list every variant once")
    if extras:
        detail.append(f"extensions beyond spec (CSL-M, documented in source): {extras}")
    if aliases:
        detail.append(f"underscore/hyphen aliases: {aliases}")
    return Outcome(status, "; ".join(detail) or f"all {len(TYPE_N)} spec types accepted", len(TYPE_N))


@rule("appIII.as-str-roundtrip", APPX_III + 1,
      "item type names round-trip (CslType as_str and FromStr agree)", "static")
def _types_roundtrip():
    return _roundtrip("CslType", "style/mod.rs", "CslType")


# Per-type descriptions are guidance on which type to choose and how fields are interpreted.
for _name, _ln, _desc in TYPES:
    _normative = [d for d in _desc if NORMATIVE_RE.search(d)]
    if _normative:
        not_checkable(f"appIII.{_name}.guidance", _ln, _normative[0].lstrip("| ").rstrip("; ")[:160],
                      "Guidance on choosing the type and interpreting fields; the spec defines no "
                      "rendering contract for it, so the output depends on the style.")


# ---------------------------------------------------------------------------
# Appendix IV: variables (matrix over element x variable)
# ---------------------------------------------------------------------------
ELEMENTS = {
    "text": (set(STD_N) | set(NUM_N), lambda v: f'<text variable="{v}"/>'),
    "number": (set(NUM_N), lambda v: f'<number variable="{v}"/>'),
    "date": (set(DATE_N), lambda v: f'<date variable="{v}"><date-part name="year"/></date>'),
    "names": (set(NAME_N), lambda v: f'<names variable="{v}"><name/></names>'),
}
# Assigned by the processor (or by cs:cite), so not supplied in CSL-JSON; see the dedicated rules.
PROCESSOR_ASSIGNED = {"citation-number", "first-reference-note-number", "locator", "year-suffix",
                      "page-first"}
MATRIX_VARS = []
for _v in STD_N + NUM_N + DATE_N + NAME_N:
    if _v not in PROCESSOR_ASSIGNED and _v not in MATRIX_VARS:
        MATRIX_VARS.append(_v)


def token(v: str) -> str:
    """A value that can be recognised in the output, unique per variable."""
    idx = MATRIX_VARS.index(v) + 1
    if v in DATE_N:
        return str(1700 + idx)
    if v in NUM_N:
        return str(4000 + idx)
    if v in NAME_N:
        return f"Zn{idx}q"
    return f"Zv{idx}q"


def item_value(v: str):
    idx = MATRIX_VARS.index(v) + 1
    if v in DATE_N:
        return {"date-parts": [[1700 + idx]]}
    if v in NAME_N:
        return [{"family": f"Zn{idx}q", "given": "G"}]
    if v in NUM_N:
        return str(4000 + idx)
    return f"Zv{idx}q"


MATRIX_ITEM = {"id": "I", "type": "book"}
MATRIX_ITEM.update({v: item_value(v) for v in MATRIX_VARS})


def _matrix():
    cases = []
    for elem, (valid_set, xml) in ELEMENTS.items():
        for v in MATRIX_VARS:
            valid = v in valid_set
            tok = token(v)
            st = mkstyle(xml(v))
            if valid:
                cases.append((f"<{elem} variable={v}>", job(st, [MATRIX_ITEM]),
                              f"contains {tok}", contains(tok),
                              {"elem": elem, "var": v, "valid": True}))
            else:
                cases.append((f"<{elem} variable={v}>", job(st, [MATRIX_ITEM]),
                              f"omits {tok} (wrong element)", absent(tok),
                              {"elem": elem, "var": v, "valid": False}))
    return cases


def _mx(select):
    return judge("matrix", _matrix, select)


@rule("appIV.standard.text-renders", STD_DEF[0][1],
      "text variable: attribute value must be one of the standard variables", "exhaustive")
def _std_text():
    return _mx(lambda m: m["elem"] == "text" and m["var"] in STD_N)


@rule("appIV.number.text-renders", NUM_DEF[0][1],
      "Number variables are a subset of the standard variables (usable with text variable=)", "exhaustive")
def _num_text():
    return _mx(lambda m: m["elem"] == "text" and m["var"] in NUM_N)


@rule("appIV.number.number-element", NUM_DEF[0][1],
      "cs:number outputs the number variable selected with the required variable attribute", "exhaustive")
def _num_el():
    return _mx(lambda m: m["elem"] == "number" and m["valid"])


@rule("appIV.date.date-element", DATE_DEF[0][1],
      "cs:date outputs the date selected from the list of date variables", "exhaustive")
def _date_el():
    return _mx(lambda m: m["elem"] == "date" and m["valid"])


@rule("appIV.name.names-element", NAME_DEF[0][1],
      "cs:names outputs the contents of one or more name variables", "exhaustive")
def _name_el():
    return _mx(lambda m: m["elem"] == "names" and m["valid"])


@rule("appIV.wrong-element.text", STD_DEF[0][1],
      "text variable must be a standard variable (not a number, date or name variable)", "exhaustive")
def _wrong_text():
    return _mx(lambda m: m["elem"] == "text" and not m["valid"])


@rule("appIV.wrong-element.number", NUM_DEF[0][1],
      "cs:number renders a number variable: other variables must not be rendered", "exhaustive")
def _wrong_number():
    return _mx(lambda m: m["elem"] == "number" and not m["valid"])


@rule("appIV.wrong-element.date", DATE_DEF[0][1],
      "cs:date renders a date variable: other variables must not be rendered", "exhaustive")
def _wrong_date():
    return _mx(lambda m: m["elem"] == "date" and not m["valid"])


@rule("appIV.wrong-element.names", NAME_DEF[0][1],
      "cs:names renders name variables: other variables must not be rendered", "exhaustive")
def _wrong_names():
    return _mx(lambda m: m["elem"] == "names" and not m["valid"])


@rule("appIV.enum-coverage.variable", STD_DEF[0][1],
      "Standard Variables list (Variable enum in crates/csl/src/variables.rs)", "static")
def _enum_var():
    return _enum_outcome(["Variable", "NumberVariable"], STD_N + NUM_N, std=True)


@rule("appIV.enum-coverage.number", NUM_DEF[0][1],
      "Number Variables list (NumberVariable enum)", "static")
def _enum_num():
    return _enum_outcome(["NumberVariable"], NUM_N)


@rule("appIV.enum-coverage.date", DATE_DEF[0][1],
      "Date Variables list (DateVariable enum)", "static")
def _enum_date():
    return _enum_outcome(["DateVariable"], DATE_N)


@rule("appIV.enum-coverage.name", NAME_DEF[0][1],
      "Name Variables list (NameVariable enum)", "static")
def _enum_name():
    return _enum_outcome(["NameVariable"], NAME_N)


def _enum_outcome(keys: list[str], spec_list: list[str], std: bool = False) -> Outcome:
    missing, extras, aliases = coverage(keys, spec_list)
    detail = []
    status = PASS
    if missing:
        status = FAIL
        detail.append(f"missing {missing}")
    if std:
        # Standard variables may be spelt with either enum; note where citeproc-rs files a
        # spec-standard name under NumberVariable (rendering is checked by the matrix rules).
        only_num = [s for s in STD_N if s in {x for x, _ in fromstr_map(*RS_ENUMS["NumberVariable"][:2])}
                    and s not in {x for x, _ in fromstr_map(*RS_ENUMS["Variable"][:2])}]
        if only_num:
            detail.append(f"spec-standard but filed as number variable in rs: {only_num}")
    if extras:
        detail.append(f"extensions beyond spec: {extras}")
    if aliases:
        detail.append(f"aliases: {aliases}")
    return Outcome(status, "; ".join(detail) or f"all {len(spec_list)} spec names accepted", len(spec_list))


@rule("appIV.as-str-roundtrip", STD_DEF[0][1],
      "variable names round-trip (as_str and FromStr agree)", "static")
def _var_roundtrip():
    return _roundtrip("Variable", "variables.rs", "Variable", extra=[
        ("NumberVariable", "variables.rs", "NumberVariable"),
        ("DateVariable", "variables.rs", "DateVariable"),
        ("NameVariable", "variables.rs", "NameVariable")])


def _roundtrip(key: str, rel: str, typename: str, extra=()) -> Outcome:
    bad, n = [], 0
    specs = [(rel, typename)] + [(r, t) for _, r, t in extra]
    for r, t in specs:
        pairs = dict()
        for k, variant in fromstr_map(r, t):
            pairs.setdefault(k, variant)
        for variant, s in as_str_arms(r, t):
            n += 1
            if pairs.get(s) != variant:
                bad.append(f"{t}::{variant} as_str {s!r} parses to {pairs.get(s)!r}")
    if bad:
        return Outcome(FAIL, f"{len(bad)} arms do not round-trip", n, bad[:5])
    return Outcome(PASS, "", n)


# Locator labels: cs:label variable="locator" selects the term; the locator value follows.
@rule("appIV.locator.label-selects-term", LOCATORS[0][1],
      "locator: must be accompanied by a label that determines which term cs:label renders", "exhaustive")
def _locator():
    def build():
        cases = []
        st = mkstyle('<group delimiter=" "><label variable="locator" form="long"/>'
                     '<text variable="locator"/></group>')
        for lab, ln in LOCATORS:
            j = job(st, [{"id": "A", "type": "book", "title": "T"}],
                    clusters=[{"id": "c1", "noteIndex": 0,
                               "items": [{"id": "A", "label": lab, "locator": "ZLOC"}]}])
            cases.append((f"label={lab}", j, "<term> ZLOC",
                          lambda out: out.endswith(" ZLOC") and out[:-5].strip() != "", {"line": ln}))
        return cases
    return judge("locator", build)


@rule("appIV.locator.cluster-value", LOCATORS_H,
      "locator is selected in cluster items (locator attribute with a label)", "example")
def _locator_value():
    st = mkstyle('<text variable="locator"/>')
    j = job(st, [{"id": "A", "type": "book", "title": "T"}],
            clusters=[{"id": "c1", "noteIndex": 0, "items": [{"id": "A", "label": "page", "locator": "ZLOC"}]}])
    return _single("locator-value", j, "contains ZLOC", contains("ZLOC"))


def _single(key: str, j: dict, exp: str, pred) -> Outcome:
    def build():
        return [(key, j, exp, pred, {})]
    return judge("single-" + key, build)


@rule("appIV.year-suffix.disambiguation", STD_DEF[[n for n, _, _ in STD_DEF].index("year-suffix")][1],
      "year-suffix: disambiguating year suffix in author-date styles, assigned by the processor", "example")
def _year_suffix():
    st = mkstyle('<names variable="author"><name form="short"/></names>'
                 '<date variable="issued"><date-part name="year"/></date><text variable="year-suffix"/>',
                 cit_attrs='disambiguate-add-year-suffix="true"')
    items = [{"id": "A", "type": "book", "title": "Ta", "author": [{"family": "Zdoe", "given": "J"}],
              "issued": {"date-parts": [[2000]]}},
             {"id": "B", "type": "book", "title": "Tb", "author": [{"family": "Zdoe", "given": "J"}],
              "issued": {"date-parts": [[2000]]}}]
    j = job(st, items, clusters=[{"id": "c1", "noteIndex": 0, "items": [{"id": "A"}, {"id": "B"}]}])
    return _single("year-suffix", j, "contains 2000a and 2000b",
                   lambda out: "2000a" in out and "2000b" in out)


@rule("appIV.page-first.derived", STD_DEF[[n for n, _, _ in STD_DEF].index("page-first")][1] if False
      else NUM_DEF[[n for n, _, _ in NUM_DEF].index("page-first")][1],
      "page-first: first page of the range of pages the item covers (derived from page)", "example")
def _page_first():
    st = mkstyle('<text variable="page-first"/>')
    j = job(st, [{"id": "P", "type": "book", "title": "T", "page": "4055-4060"}])
    return _single("page-first", j, "first page of 4055-4060 (4055)", eq("4055"))


@rule("appIV.citation-number.bibliography", heading("Standard Variables", APPX_IV, APPX_V),
      "citation-number: index (starting at 1) of the cited reference in the bibliography", "example")
def _citation_number():
    st = mkstyle('<text value="P"/>', bib_layout='<text value="P"/><text variable="citation-number"/>')
    items = [{"id": "A", "type": "book", "title": "Ta"}, {"id": "B", "type": "book", "title": "Tb"},
             {"id": "C", "type": "book", "title": "Tc"}]
    j = job(st, items, mode="bibliography",
            clusters=[{"id": "c1", "noteIndex": 0, "items": [{"id": "A"}, {"id": "B"}, {"id": "C"}]}])
    want = [f"P{i}" for i in range(1, 4)]
    return _single("citation-number", j, f"lines {want}", lambda out: out.split("\n") == want)


@rule("appIV.first-reference-note-number", heading("Standard Variables", APPX_IV, APPX_V),
      "first-reference-note-number: number of the preceding note with the first reference; empty otherwise",
      "example")
def _first_ref():
    items = [{"id": "A", "type": "book", "title": "Ta"}, {"id": "B", "type": "book", "title": "Tb"}]
    layout = '<text value="P"/><text variable="first-reference-note-number"/>'
    note = mkstyle(layout, cls="note")
    clusters = [{"id": "c1", "noteIndex": 1, "items": [{"id": "A"}]},
                {"id": "c2", "noteIndex": 2, "items": [{"id": "B"}]},
                {"id": "c3", "noteIndex": 3, "items": [{"id": "A"}]}]
    intext = mkstyle(layout)
    intext_clusters = [{"id": "c1", "noteIndex": 0, "items": [{"id": "A"}]},
                       {"id": "c2", "noteIndex": 0, "items": [{"id": "A"}]}]

    def build():
        return [
            ("note style, A/B/A", job(note, items, clusters=clusters), "P\nP\nP1",
             eq("P\nP\nP1"), {}),
            ("in-text style, A twice", job(intext, items, clusters=intext_clusters), "P\nP",
             eq("P\nP"), {}),
        ]
    return judge("first-ref", build)


# Dedicated rules for the deprecated / legacy variable names.
@rule("appIV.title-short.deprecated-equivalent", STD_DEF[[n for n, _, _ in STD_DEF].index("title-short")][1],
      'Deprecated; use variable="title" form="short" instead', "example")
def _title_short():
    st = mkstyle('<text variable="title" form="short"/>')
    items = [{"id": "T", "type": "book", "title": "Ttl1q", "title-short": "Zts1q"},
             {"id": "U", "type": "book", "title": "Ttl2q"}]
    return _multi("title-short", st, items, ["Zts1q", "Ttl2q"])


@rule("appIV.container-title-short.deprecated-equivalent",
      STD_DEF[[n for n, _, _ in STD_DEF].index("container-title-short")][1],
      'Deprecated; use variable="container-title" form="short" instead', "example")
def _ctitle_short():
    st = mkstyle('<text variable="container-title" form="short"/>')
    items = [{"id": "T", "type": "chapter", "container-title": "Cnt1q", "container-title-short": "Zcs1q"},
             {"id": "U", "type": "chapter", "container-title": "Cnt2q"}]
    return _multi("container-title-short", st, items, ["Zcs1q", "Cnt2q"])


@rule("appIV.event.deprecated-equivalent", STD_DEF[[n for n, _, _ in STD_DEF].index("event")][1],
      "event: Deprecated legacy variant of event-title", "example")
def _event():
    st = mkstyle('<text variable="event-title"/>')
    items = [{"id": "E", "type": "speech", "event": "Zev1q"}]
    return _multi("event", st, items, ["Zev1q"])


def _multi(key: str, st: str, items: list[dict], toks: list[str]) -> Outcome:
    # Each item is its own job so the short/long fallback is checked per item.
    def build():
        return [(f"{key} {it['id']}", job(st, [it]), f"contains {t}", contains(t), {})
                for it, t in zip(items, toks)]
    return judge("multi-" + key, build)


@rule("appIV.editor-translator.generated",
      NAME_DEF[[n for n, _, _ in NAME_DEF].index("editor-translator")][1],
      "editor-translator: the processor must automatically generate it if editor and translator are identical",
      "example")
def _editor_translator():
    who = [{"family": "Zed1q", "given": "E"}]
    st = mkstyle('<names variable="editor-translator"><name/></names>')
    item = {"id": "X", "type": "book", "title": "T", "editor": who, "translator": who}
    return _single("editor-translator", job(st, [item]), "contains Zed1q", contains("Zed1q"))


# Guidance sentences in Appendix IV that have no rendering contract.
_DYNAMIC_VARS = {"title-short", "container-title-short", "event", "editor-translator", "locator",
                 "citation-number", "first-reference-note-number"}
for _defs in (STD_DEF, NUM_DEF, DATE_DEF, NAME_DEF):
    for _name, _ln, _desc in _defs:
        if _name in _DYNAMIC_VARS:
            continue
        _normative = [d for d in _desc if NORMATIVE_RE.search(d)]
        if _normative:
            not_checkable(f"appIV.{_name}.guidance", _ln, _normative[0].lstrip("| ").rstrip("; ")[:160],
                          "Guidance on what to put in the input field; the spec defines no rendering "
                          "contract for it.")


if __name__ == "__main__":
    sys.exit(main("appendices", "Appendices I, III and IV: categories, item types, variables"))
