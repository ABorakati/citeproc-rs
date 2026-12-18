#!/usr/bin/env python3
"""CSL 1.0.2 spec rules: cs:number, cs:label, range delimiters, number variables, page ranges.

Covers specification.rst lines 935-971 (cs:number), 1387-1425 (cs:label), 2153-2162 (range
delimiters), 2956-3020 (Appendix IV number variables) and 3128-3197 (Appendix V page-range formats).

Reference implementations below are written from the spec text, not from citeproc-rs or citeproc-js.
Run: CITEPROC_PARITY_BIN=... CITEPROC_JS=... python3 scripts/spec/check_numbers_labels_pages.py
"""
from __future__ import annotations

import random
import re
import sys
from array import array
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import harness as H  # noqa: E402
from harness import FAIL, JS_PARITY, PASS, Outcome, main, not_checkable, rule, style  # noqa: E402

LOCALE_EN = Path(H.LOCALES) / "locales-en-US.xml"
JS_CAP = 20000          # max mismatching cases re-run through citeproc-js per rule
CHUNK = 200_000         # cluster count per citeproc-rs process
BASE_ITEM = {"type": "book", "title": "T"}
EN_DASH = "\u2013"


# ---------------------------------------------------------------------------
# Locale terms (en-US), read from the locale file the engines use
# ---------------------------------------------------------------------------
_EN_XML = LOCALE_EN.read_text(encoding="utf-8")


def term(name: str, form: str | None = None):
    """(singular, plural) of an en-US term, or None when the locale has no such term."""
    attr = f'name="{name}"' + (f' form="{form}"' if form and form != "long" else "")
    m = re.search(rf"<term {re.escape(attr)}>(.*?)</term>", _EN_XML, re.S)
    if not m:
        return None
    inner = m.group(1)
    s = re.search(r"<single>(.*?)</single>", inner, re.S)
    p = re.search(r"<multiple>(.*?)</multiple>", inner, re.S)
    if s and p:
        return s.group(1).strip(), p.group(1).strip()
    t = inner.strip()
    return t, t


# ---------------------------------------------------------------------------
# Reference: number extraction and forms (spec 942-969)
# ---------------------------------------------------------------------------
_TOK = r"[A-Za-z]*[0-9]+[A-Za-z]*"          # "2", "2nd", "D2", "2b", "L2d"
_SEP = r"\s*(?:-|&|,)\s*"
_NUMERIC_RE = re.compile(rf"^{_TOK}(?:{_SEP}{_TOK})*$")   # is-numeric (spec 1491-1498)
_SPLIT_RE = re.compile(rf"({_SEP})")
WORDS = ["first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth"]
_ROMAN = [(1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"),
          (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")]


def ordinal_en(n: int) -> str:
    """en-US ordinal suffixes (ordinal-01..03 / 11..13 / default 'th')."""
    if n % 100 in (11, 12, 13):
        return f"{n}th"
    suf = {1: "st", 2: "nd", 3: "rd"}.get(n % 10, "th")
    return f"{n}{suf}"


def roman(n: int) -> str:
    out = []
    for v, s in _ROMAN:
        while n >= v:
            out.append(s)
            n -= v
    return "".join(out)


def is_numeric(v: str) -> bool:
    return bool(_NUMERIC_RE.match(v))


def _tok_ref(tok: str, form: str) -> str:
    if not tok.isdigit():          # numbers with prefixes/suffixes are never transformed
        return tok
    n = int(tok)
    if form == "numeric":
        return tok
    if form == "ordinal":
        return ordinal_en(n)
    if form == "long-ordinal":
        return WORDS[n - 1] if 1 <= n <= 10 else ordinal_en(n)
    if form == "roman":
        return roman(n)
    raise ValueError(form)


def render_number_ref(v: str, form: str) -> str:
    """Spec 942-969: non-numeric content as is; numeric content gets separator normalisation and
    per-number form transformation. Hyphen spacing is spec'd as "2-4"."""
    if not is_numeric(v):
        return v
    parts = _SPLIT_RE.split(v)
    out = []
    for i, p in enumerate(parts):
        if i % 2:
            out.append({"-": "-", "&": " & ", ",": ", "}[p.strip()])
        else:
            out.append(_tok_ref(p, form))
    return "".join(out)


# ---------------------------------------------------------------------------
# Reference: label plurality (spec 1415-1421) and term selection
# ---------------------------------------------------------------------------
def plural_of(plural_var: str, value: str, mode: str | None) -> bool:
    if mode == "always":
        return True
    if mode == "never":
        return False
    if plural_var in ("number-of-pages", "number-of-volumes") and re.fullmatch(r"\d+", value):
        return int(value) > 1
    return len(re.findall(r"\d+", value)) > 1          # "multiple numbers": "1-3", "1 & 3", "1, 3"


def label_exp(term_name: str, plural_var: str, value: str, form: str | None, mode: str | None):
    t = term(term_name, form)
    if t is None:
        return None
    return t[1] if plural_of(plural_var, value, mode) else t[0]


# ---------------------------------------------------------------------------
# Reference: page-range formats (Appendix V, spec 3131-3197)
# ---------------------------------------------------------------------------
def _cp(sa: str, sb: str) -> int:
    p = 0
    for x, y in zip(sa, sb):
        if x != y:
            break
        p += 1
    return p


def _chg(a: int, b: int) -> str:
    """'changed part': the digits of b after the common leading digits with a."""
    sa, sb = str(a), str(b)
    return sb[_cp(sa, sb):]


def _last(a: int, b: int, minimum: int) -> str:
    sb = str(b)
    k = max(minimum, len(_chg(a, b)))
    return sb[len(sb) - k:]


def exp_full(a, b):            # less than 100; 100 or multiple of 100; expanded
    return str(b)


def exp_changed(a, b):         # 101-109 (in multiples of 100): changed part only
    # Interpretation: the table describes same-length numbers; when the digit counts differ
    # (e.g. 130-1003) no abbreviation is defined, so the full second number is used.
    if len(str(a)) != len(str(b)):
        return str(b)
    return _chg(a, b)


def exp_two_or_more(a, b):     # 110-199 (in multiples of 100) / "everything else": two digits or as needed
    if len(str(a)) != len(str(b)):
        return str(b)
    return _last(a, b, 2)


def is_four_digit_three_changed(a, b) -> bool:
    return len(str(a)) == 4 and len(str(b)) == 4 and len(_chg(a, b)) == 3


def ref_chicago15(a, b):
    if a < 100 or a % 100 == 0:
        return exp_full(a, b)
    if is_four_digit_three_changed(a, b):
        return exp_full(a, b)
    if 1 <= a % 100 <= 9:
        return exp_changed(a, b)
    return exp_two_or_more(a, b)


def ref_chicago16(a, b):
    if a < 100 or a % 100 == 0:
        return exp_full(a, b)
    if 1 <= a % 100 <= 9:
        return exp_changed(a, b)
    return exp_two_or_more(a, b)


def ref_minimal(a, b):
    # Interpretation: digits are only "repeated" positionally, so a second number with a different
    # digit count (e.g. 1-10, 130-1003) is left in full.
    sa, sb = str(a), str(b)
    if len(sa) != len(sb):
        return sb
    k = max(1, len(sb) - _cp(sa, sb))
    return sb[len(sb) - k:]


def ref_minimal_two(a, b):
    sa, sb = str(a), str(b)
    if len(sa) != len(sb):
        return sb
    k = max(min(2, len(sb)), len(sb) - _cp(sa, sb))
    return sb[len(sb) - k:]


def ref_expanded(a, b):
    return exp_full(a, b)


# Pairs: exhaustive 1 <= a < b <= 2000, plus larger ranges (spec gives no upper bound).
_A = array("I")
_B = array("I")
for _a in range(1, 2000):
    for _b in range(_a + 1, 2001):
        _A.append(_a)
        _B.append(_b)
_N_EXH = len(_A)
for _a in list(range(10000, 10101)) + list(range(100000, 100501)):
    for _b in range(_a + 1, _a + 201):
        _A.append(_a)
        _B.append(_b)
N_PAIRS = len(_A)


def _pr_style(fmt: str) -> str:
    return style('<text variable="page"/>', style_attrs=f'page-range-format="{fmt}"')


def _pr_spec(k: int):
    return ({"page": f"{_A[k]}-{_B[k]}"}, {})


# ---------------------------------------------------------------------------
# Running machinery
# ---------------------------------------------------------------------------
def _build(style_xml: str, specs, prefix: str, fmt: str = "text") -> dict:
    items, clusters = [], []
    for k, (item, cite) in enumerate(specs):
        iid = f"{prefix}{k}"
        it = dict(BASE_ITEM)
        it.update(item)
        it["id"] = iid
        items.append(it)
        clusters.append({"id": f"c{k}", "noteIndex": 0, "items": [dict(cite, id=iid)]})
    return {"id": f"{prefix}job", "style": style_xml, "items": items, "mode": "citation",
            "format": fmt, "clusters": clusters}


def _lines(out: str, n: int) -> list[str]:
    if out.startswith("ERROR:"):
        return [out] * n
    ls = out.split("\n")
    if len(ls) < n:
        ls += ["<missing>"] * (n - len(ls))
    return ls[:n]


def _rs_lines(style_xml: str, n: int, spec_at) -> list[str]:
    ranges = [(s, min(s + CHUNK, n)) for s in range(0, n, CHUNK)]

    def one(r):
        s, e = r
        specs = [spec_at(k) for k in range(s, e)]
        j = _build(style_xml, specs, f"r{s}_")
        return _lines(H.render([j])[0], e - s)

    res: list[str] = []
    with ThreadPoolExecutor(max_workers=4) as ex:
        for part in ex.map(one, ranges):
            res.extend(part)
    return res


def _js_lines(style_xml: str, specs) -> list[str] | None:
    if not H.CITEPROC_JS:
        return None
    out: list[str] = []
    for s in range(0, len(specs), CHUNK):
        chunk = specs[s:s + CHUNK]
        j = _build(style_xml, chunk, f"j{s}_")
        out.extend(_lines(H.render_js([j])[0], len(chunk)))
    return out


def _judge(style_xml: str, rs: list[str], idxs, spec_at, exp_at, what: str) -> Outcome:
    idxs = list(idxs)
    mism = [k for k in idxs if rs[k] != exp_at(k)]
    if not mism:
        return Outcome(PASS, "", len(idxs))
    sub = mism[:JS_CAP]
    js = _js_lines(style_xml, [spec_at(k) for k in sub])
    bad, par = [], []
    for j, k in enumerate(mism):
        jv = js[j] if (js is not None and j < len(js)) else None
        msg = f"{what} {spec_at(k)}: expected {exp_at(k)!r}, got {rs[k]!r}"
        if jv is not None and jv == rs[k]:
            par.append(msg + f", js {jv!r}")
        else:
            bad.append(msg + (f", js {jv!r}" if jv is not None else " (js not run)"))
    if bad:
        return Outcome(FAIL, f"{len(bad)}/{len(idxs)} cases differ from the spec", len(idxs), bad[:5])
    return Outcome(JS_PARITY, f"{len(par)}/{len(idxs)} cases follow citeproc-js, not the spec",
                   len(idxs), par[:5])


def run_list(style_xml: str, specs: list, exps: list, what: str) -> Outcome:
    rs = _rs_lines(style_xml, len(specs), lambda k: specs[k])
    return _judge(style_xml, rs, range(len(specs)), lambda k: specs[k], lambda k: exps[k], what)


def run_job(style_xml: str, job_obj: dict, exps: list[str], what: str) -> Outcome:
    """One pre-built job whose clusters map 1:1 to output lines (for shared-item rules)."""
    rs = _lines(H.render([job_obj])[0], len(exps))
    js = None
    mism = [k for k in range(len(exps)) if rs[k] != exps[k]]
    if mism and H.CITEPROC_JS:
        js = _lines(H.render_js([job_obj])[0], len(exps))
    bad, par = [], []
    for k in mism:
        jv = js[k] if js else None
        msg = f"{what} cluster {k}: expected {exps[k]!r}, got {rs[k]!r}"
        if jv is not None and jv == rs[k]:
            par.append(msg + f", js {jv!r}")
        else:
            bad.append(msg + (f", js {jv!r}" if jv is not None else " (js not run)"))
    if bad:
        return Outcome(FAIL, f"{len(bad)}/{len(exps)} clusters differ from the spec", len(exps), bad[:5])
    if par:
        return Outcome(JS_PARITY, f"{len(par)}/{len(exps)} clusters follow citeproc-js", len(exps), par[:5])
    return Outcome(PASS, "", len(exps))


MAX_CASES = 20000       # per rule: larger populations are sampled with a fixed seed


def sample_idx(idxs, seed: int = 20240601):
    """Deterministic sample of at most MAX_CASES indices; returns (chosen, population size)."""
    idxs = list(idxs)
    if len(idxs) <= MAX_CASES:
        return idxs, len(idxs)
    rng = random.Random(seed)
    return sorted(rng.sample(idxs, MAX_CASES)), len(idxs)


def pr_check(fmt: str, pred, exp_at_pair, what: str) -> Outcome:
    """Sample pairs satisfying pred (at most MAX_CASES), render them through citeproc-rs, compare."""
    pop = [k for k in range(N_PAIRS) if pred(_A[k], _B[k])]
    chosen, total = sample_idx(pop)
    style_xml = _pr_style(fmt)
    specs = [_pr_spec(k) for k in chosen]
    rs = _rs_lines(style_xml, len(chosen), lambda i: specs[i])
    exps = [f"{_A[k]}{EN_DASH}{exp_at_pair(_A[k], _B[k])}" for k in chosen]
    o = _judge(style_xml, rs, range(len(chosen)), lambda i: specs[i], lambda i: exps[i], what)
    o.detail = f"sampled {len(chosen)} of {total}; " + o.detail if o.detail else f"sampled {len(chosen)} of {total}"
    return o


def pr_examples(fmt: str, rows, what: str) -> Outcome:
    specs = [({"page": f"{a}-{b}"}, {}) for a, b, _ in rows]
    exps = [e for _, _, e in rows]
    return run_list(_pr_style(fmt), specs, exps, what)


# ---------------------------------------------------------------------------
# cs:number (spec 935-971)
# ---------------------------------------------------------------------------
NUMBER_VARS_RENDERABLE = ["chapter-number", "collection-number", "edition", "issue", "number",
                          "number-of-pages", "number-of-volumes", "page", "page-first", "part-number",
                          "printing-number", "section", "supplement-number", "version", "volume"]


@rule("NUM.render-selected-variable", 937,
      "The cs:number rendering element outputs the number variable selected with the required variable attribute",
      "exhaustive")
def _num_render():
    # one style per variable/form combination
    total = Outcome(PASS, "", 0)
    for form in ("numeric", "ordinal", "long-ordinal", "roman"):
        for v in NUMBER_VARS_RENDERABLE:
            xml = style(f'<number variable="{v}" form="{form}"/>')
            r = run_list(xml, [({v: "5"}, {})], [render_number_ref("5", form)], f"{v}/{form}")
            if r.status != PASS:
                return r
            total.cases += 1
    return total


@rule("NUM.non-numeric-rendered-as-is", 944,
      'Variable content is rendered "as is" when the variable contains any non-numeric content',
      "exhaustive")
def _num_as_is():
    values = ["Special edition", "2nd edition", "2 - 4 edition", "second", "II", "A-2 B", "2 and 4",
              "2a 3", "1st-2nd edition", "Ibid."]
    specs, exps = [], []
    for form in ("numeric", "ordinal", "long-ordinal", "roman"):
        xml_by = None
        for v in values:
            specs.append(({"number": v}, {}))
            exps.append(v)
    xs = style('<number variable="number" form="ordinal"/>')
    out = Outcome(PASS, "", 0)
    for form in ("numeric", "ordinal", "long-ordinal", "roman"):
        xml = style(f'<number variable="number" form="{form}"/>')
        r = run_list(xml, [({"number": v}, {}) for v in values], values,
                     f"non-numeric/{form}")
        if r.status != PASS:
            return r
        out.cases += r.cases
    return out


@rule("NUM.numeric-content-extracted", 942,
      "If a number variable is rendered with cs:number and only contains numeric content ... the number(s) are extracted",
      "exhaustive")
def _num_extract_plain():
    xml = style('<number variable="number"/>')
    vals = [str(i) for i in range(0, 1000)]
    return run_list(xml, [({"number": v}, {}) for v in vals], vals, "numeric round-trip")


def _pairs(seps):
    for a in range(1, 31):
        for b in range(1, 31):
            if a == b:
                continue
            for s in seps:
                yield a, b, s


@rule("NUM.hyphen-spaces-stripped", 948,
      'numbers separated by a hyphen are stripped of intervening spaces ("2 - 4" becomes "2-4")',
      "exhaustive")
def _num_hyphen():
    seps = ["-", " -", "- ", " - "]
    cases = list(_pairs(seps))
    specs = [({"number": f"{a}{s}{b}"}, {}) for a, b, s in cases]
    exps = [f"{a}-{b}" for a, b, s in cases]
    xml = style('<number variable="number"/>')
    r1 = run_list(xml, specs, exps, "hyphen/numeric")
    xml2 = style('<number variable="number" form="ordinal"/>')
    exps2 = [f"{ordinal_en(a)}-{ordinal_en(b)}" for a, b, s in cases]
    r2 = run_list(xml2, specs, exps2, "hyphen/ordinal")
    return _merge(r1, r2)


@rule("NUM.comma-one-space-after", 949,
      'Numbers separated by a comma receive one space after the comma ("2,3" and "2 , 3" become "2, 3")',
      "exhaustive")
def _num_comma():
    seps = [",", " ,", ", ", " , "]
    cases = list(_pairs(seps))
    xml = style('<number variable="number"/>')
    return run_list(xml, [({"number": f"{a}{s}{b}"}, {}) for a, b, s in cases],
                    [f"{a}, {b}" for a, b, s in cases], "comma")


@rule("NUM.ampersand-one-space-each-side", 950,
      'numbers separated by an ampersand receive one space before and one after the ampersand ("2&3" becomes "2 & 3")',
      "exhaustive")
def _num_amp():
    seps = ["&", " &", "& ", " & "]
    cases = list(_pairs(seps))
    xml = style('<number variable="number"/>')
    return run_list(xml, [({"number": f"{a}{s}{b}"}, {}) for a, b, s in cases],
                    [f"{a} & {b}" for a, b, s in cases], "ampersand")


@rule("NUM.form-numeric-default", 956,
      '"numeric" - (default), e.g. "1", "2", "3"', "exhaustive")
def _num_form_default():
    xml = style('<number variable="number"/>')
    vals = [str(i) for i in range(1, 1000)]
    return run_list(xml, [({"number": v}, {}) for v in vals], vals, "default form")


@rule("NUM.form-ordinal-en-suffixes", 957,
      '"ordinal" - e.g. "1st", "2nd", "3rd". Ordinal suffixes are defined with terms', "exhaustive")
def _num_ordinal():
    xml = style('<number variable="number" form="ordinal"/>')
    vals = [str(i) for i in range(1, 1001)]
    return run_list(xml, [({"number": v}, {}) for v in vals], [ordinal_en(int(v)) for v in vals],
                    "ordinal")


@rule("NUM.form-long-ordinal-1-to-10", 959,
      '"long-ordinal" - e.g. "first", "second", "third". Long ordinals are defined with the terms "long-ordinal-01" to "long-ordinal-10"',
      "exhaustive")
def _num_long_ordinal():
    xml = style('<number variable="number" form="long-ordinal"/>')
    vals = [str(i) for i in range(1, 1001)]
    return run_list(xml, [({"number": v}, {}) for v in vals],
                    [render_number_ref(v, "long-ordinal") for v in vals], "long-ordinal")


@rule("NUM.long-ordinal-fallback-to-ordinal", 961,
      'For other numbers "long-ordinal" falls back to "ordinal"', "exhaustive")
def _num_long_fallback():
    xml = style('<number variable="number" form="long-ordinal"/>')
    vals = [str(i) for i in range(11, 1001)]
    return run_list(xml, [({"number": v}, {}) for v in vals], [ordinal_en(int(v)) for v in vals],
                    "long-ordinal fallback")


@rule("NUM.form-roman-1-to-3999", 963, '"roman" - e.g. "i", "ii", "iii"', "exhaustive")
def _num_roman():
    xml = style('<number variable="number" form="roman"/>')
    vals = [str(i) for i in range(1, 4000)]
    return run_list(xml, [({"number": v}, {}) for v in vals], [roman(int(v)) for v in vals], "roman")


@rule("NUM.affixed-numbers-never-transformed", 965,
      'Numbers with prefixes or suffixes are never ordinalized or rendered in roman numerals (e.g. "2E" remains "2E")',
      "exhaustive")
def _num_affix():
    specs, exps = [], []
    for pre in ("", "D", "L", "A"):
        for n in range(1, 31):
            for suf in ("", "E", "b", "nd", "a"):
                if not pre and not suf:
                    continue
                val = f"{pre}{n}{suf}"
                specs.append(val)
    out = Outcome(PASS, "", 0)
    for form in ("numeric", "ordinal", "long-ordinal", "roman"):
        xml = style(f'<number variable="number" form="{form}"/>')
        r = run_list(xml, [({"number": v}, {}) for v in specs], specs, f"affixed/{form}")
        if r.status != PASS:
            return r
        out.cases += r.cases
    return out


@rule("NUM.numbers-without-affixes-transformed-individually", 966,
      'Numbers without affixes are individually transformed ("2, 3" can become "2nd, 3rd", "second, third" or "ii, iii")',
      "generated")
def _num_individual():
    rng = random.Random(1)
    vals = []
    for _ in range(400):
        k = rng.choice([2, 3])
        nums = [rng.randint(1, 60) for _ in range(k)]
        seps = [rng.choice([", ", ",", " , ", " & ", "&", " &"]) for _ in range(k - 1)]
        v = str(nums[0])
        for s, n in zip(seps, nums[1:]):
            v += s + str(n)
        vals.append(v)
    out = Outcome(PASS, "", 0)
    for form in ("numeric", "ordinal", "long-ordinal", "roman"):
        xml = style(f'<number variable="number" form="{form}"/>')
        r = run_list(xml, [({"number": v}, {}) for v in vals],
                     [render_number_ref(v, form) for v in vals], f"individual/{form}")
        if r.status != PASS:
            return r
        out.cases += r.cases
    return out


@rule("NUM.is-numeric-definition", 1492,
      'Tests whether the given variables contain numeric content. Content is considered numeric if it solely consists of numbers ... "2nd" tests "true" whereas "second" and "2nd edition" test "false"',
      "exhaustive")
def _num_is_numeric():
    values = ["2nd", "second", "2nd edition", "D2", "2b", "L2d", "2, 3", "2-4", "2 & 4", "Special edition",
              "2 - 4", "2 and 4", "12", "3 & 4 edition"] + [str(i) for i in range(0, 60)]
    xml = style('<choose><if is-numeric="edition"><text term="section" form="short"/></if>'
                '<else><text term="volume" form="short"/></else></choose>')
    exps = []
    for v in values:
        exps.append(term("section", "short")[0] if is_numeric(v) else term("volume", "short")[0])
    return run_list(xml, [({"edition": v}, {}) for v in values], exps, "is-numeric")


not_checkable("NUM.affixes-formatting-attributes", 969,
              "cs:number may carry affixes, display, formatting and text-case attributes",
              "Presentation attributes passed through to the output; they are covered by the affixes, "
              "formatting and text-case rule areas, not by the number-form rules.")


# ---------------------------------------------------------------------------
# cs:label (spec 1387-1425)
# ---------------------------------------------------------------------------
LABEL_VARS = ["page", "volume", "issue", "edition", "section", "number", "version", "chapter-number",
              "page-first", "number-of-pages", "number-of-volumes"]


def _merge(*outs: Outcome) -> Outcome:
    for o in outs:
        if o.status == FAIL:
            return o
    for o in outs:
        if o.status == JS_PARITY:
            return o
    return Outcome(PASS, "", sum(o.cases for o in outs))


@rule("LAB.renders-term-matching-variable", 1390,
      "The cs:label rendering element outputs the term matching the variable selected with the required variable attribute",
      "exhaustive")
def _lab_matching():
    outs = []
    for var in LABEL_VARS:
        for value in ("5", "1-3"):
            xml = style(f'<label variable="{var}"/>')
            outs.append(run_list(xml, [({var: value}, {})],
                                 [label_exp(var, var, value, None, None)], f"label {var}={value}"))
    return _merge(*outs)


@rule("LAB.term-only-if-variable-nonempty", 1392,
      'The term is only rendered if the selected variable is non-empty',
      "exhaustive")
def _lab_empty():
    specs, exps = [], []
    for var in LABEL_VARS + ["locator"]:
        if var == "locator":
            specs.append(({}, {"label": "page"}))
        else:
            specs.append(({}, {}))
        exps.append("")
    xml_by_var = []
    outs = []
    for var in LABEL_VARS:
        xml = style(f'<label variable="{var}"/>')
        outs.append(run_list(xml, [({}, {})], [""], f"empty {var}"))
    xml = style('<label variable="locator"/>')
    outs.append(run_list(xml, [({}, {"label": "page"})], [""], "empty locator"))
    return _merge(*outs)


@rule("LAB.group-example-page-pages", 1402,
      'can result in "page 3" or "pages 5-7"', "example")
def _lab_example():
    xml = style('<group delimiter=" "><label variable="page"/><text variable="page"/></group>')
    specs = [({"page": "3"}, {}), ({"page": "5-7"}, {})]
    # An empty group is not included: an empty citation is reported as an engine error by both engines.
    return run_list(xml, specs, ["page 3", "pages 5-7"], "group example")


@rule("LAB.form-long-short-symbol", 1408,
      'Selects the form of the term: "long" - e.g. "page"/"pages"; "short" - e.g. "p."/"pp."; "symbol" - e.g. "§"/"§§" for the "section" term',
      "exhaustive")
def _lab_forms():
    outs = []
    for var, forms in (("page", [None, "long", "short"]), ("volume", [None, "short"]),
                       ("section", [None, "long", "short", "symbol"]), ("number", [None, "short"]),
                       ("edition", [None, "short"]), ("number-of-pages", [None, "short"])):
        for form in forms:
            for value in ("5", "1-3"):
                attrs = f'variable="{var}"' + (f' form="{form}"' if form else "")
                outs.append(run_list(style(f"<label {attrs}/>"), [({var: value}, {})],
                                     [label_exp(var, var, value, form, None)],
                                     f"label {attrs} value={value}"))
    return _merge(*outs)


@rule("LAB.plural-contextual-default-multiple-numbers", 1415,
      'contextual - (default), the term plurality matches that of the variable content. Content is considered plural when it contains multiple numbers (e.g. "page 1", "pages 1-3", "volume 2", "volumes 2 & 4")',
      "exhaustive")
def _lab_contextual():
    values = [str(i) for i in range(0, 60)]
    seps = ["-", " - ", " & ", "&", ", ", ",", " , "]
    for a in range(1, 31):
        for b in range(1, 31):
            if a < b:
                for s in seps:
                    values.append(f"{a}{s}{b}")
    outs = []
    for var in ("page", "volume", "section"):
        xml = style(f'<label variable="{var}"/>')
        outs.append(run_list(xml, [({var: v}, {}) for v in values],
                             [label_exp(var, var, v, None, None) for v in values],
                             f"contextual {var}"))
        xml2 = style(f'<label variable="{var}" plural="contextual"/>')
        outs.append(run_list(xml2, [({var: v}, {}) for v in values],
                             [label_exp(var, var, v, None, "contextual") for v in values],
                             f"explicit contextual {var}"))
    return _merge(*outs)


@rule("LAB.number-of-pages-volumes-plural-above-one", 1418,
      'or, in the case of the "number-of-pages" and "number-of-volumes" variables, when the number is higher than 1 ("1 volume" and "3 volumes")',
      "exhaustive")
def _lab_pages_volumes():
    values = [str(i) for i in range(0, 61)]
    outs = []
    for var in ("number-of-pages", "number-of-volumes"):
        xml = style(f'<label variable="{var}"/>')
        outs.append(run_list(xml, [({var: v}, {}) for v in values],
                             [label_exp(var, var, v, None, None) for v in values], var))
    return _merge(*outs)


@rule("LAB.plural-always", 1420, 'always - always use the plural form, e.g. "pages 1" and "pages 1-3"',
      "exhaustive")
def _lab_always():
    outs = []
    for var in ("page", "volume", "number-of-pages", "section"):
        for v in ("1", "1-3", "5"):
            xml = style(f'<label variable="{var}" plural="always"/>')
            outs.append(run_list(xml, [({var: v}, {})], [label_exp(var, var, v, None, "always")],
                                 f"always {var}={v}"))
    return _merge(*outs)


@rule("LAB.plural-never", 1421, 'never - always use the singular form, e.g. "page 1" and "page 1-3"',
      "exhaustive")
def _lab_never():
    outs = []
    for var in ("page", "volume", "number-of-pages", "section"):
        for v in ("1", "1-3", "5 & 7"):
            xml = style(f'<label variable="{var}" plural="never"/>')
            outs.append(run_list(xml, [({var: v}, {})], [label_exp(var, var, v, None, "never")],
                                 f"never {var}={v}"))
    return _merge(*outs)


# Locator labels (spec 2473-2520 term list; spec 2984 "determines which term is rendered by cs:label")
LOCATOR_LABELS = ["act", "appendix", "article-locator", "book", "canon", "chapter", "column", "elocation",
                  "equation", "figure", "folio", "issue", "line", "note", "opus", "page", "paragraph",
                  "part", "rule", "scene", "section", "sub-verbo", "supplement", "table", "timestamp",
                  "title-locator", "verse", "version", "volume"]


@rule("LAB.locator-term-from-cite-label", 2984,
      "Must be accompanied in the input data by a label indicating the locator type (see the Locators term list), which determines which term is rendered by cs:label when the locator variable is selected.",
      "exhaustive")
def _lab_locator():
    specs, exps, skipped = [], [], 0
    xml_cases = []
    for lab in LOCATOR_LABELS:
        for form in (None, "short", "symbol"):
            for mode in (None, "always", "never"):
                for v in ("1", "1-3"):
                    exp = label_exp(lab, "locator", v, form, mode)
                    if exp is None:
                        skipped += 1
                        continue
                    attrs = 'variable="locator"' + (f' form="{form}"' if form else "") \
                        + (f' plural="{mode}"' if mode else "")
                    xml_cases.append((attrs, lab, v, exp))
    outs = []
    by_attr: dict[str, list] = {}
    for attrs, lab, v, exp in xml_cases:
        by_attr.setdefault(attrs, []).append((lab, v, exp))
    for attrs, rows in by_attr.items():
        xml = style(f"<label {attrs}/>")
        outs.append(run_list(xml, [({}, {"label": lab, "locator": v}) for lab, v, _ in rows],
                             [e for _, _, e in rows], f"locator label {attrs}"))
    o = _merge(*outs) if outs else Outcome(PASS, "", 0)
    if o.status == PASS:
        o.detail = f"{skipped} label/form combinations skipped: no such en-US term"
    return o


not_checkable("LAB.form-fallback", 1408,
              "Form selection: long/short/symbol with term fallback",
              "The spec text in this section defines the three forms but does not state a fallback when a "
              "form is missing for a term; the fallback rule sits in the Locale Fallback section outside the "
              "assigned lines, so there is no normative output to compare against.")
not_checkable("LAB.affix-formatting-attributes", 1423,
              "cs:label may also carry affixes, formatting, text-case and strip-periods attributes",
              "Presentation attributes passed through to the output; covered by the affixes/formatting/text-case "
              "rule areas, not by the label term rule.")
not_checkable("LAB.variable-must-be-locator-page-or-number", 1392,
              "variable must be set to \"locator\", \"page\", or one of the number variables",
              "Schema constraint on the variable attribute; the processor's handling of an invalid variable is "
              "not specified by the spec text.")
not_checkable("LAB.number-variables-without-matching-term", 1392,
              "Number variables such as collection-number, part-number, printing-number, supplement-number",
              "The spec says cs:label outputs 'the term matching the variable' but names no term for these "
              "variables; there is no decidable expected string.")


# ---------------------------------------------------------------------------
# Range delimiters (spec 2153-2162)
# ---------------------------------------------------------------------------
@rule("RNG.citation-number-collapse-en-dash", 2156,
      'Collapsed ranges for the "citation-number" ... variables are delimited by an en-dash (e.g. "(1 |--| 3, 5)")',
      "example")
def _rng_citnum():
    items = [{"id": k, "type": "book", "title": t} for k, t in
             zip("abcdef", "ABCDEF")]
    xml = style('<text variable="citation-number"/>',
                bibliography_layout='<text variable="title"/>',
                bibliography_sort='<sort><key variable="title"/></sort>',
                citation_attrs='collapse="citation-number"',
                layout_attrs='prefix="(" suffix=")" delimiter=", "')
    clusters = [
        {"id": "c1", "noteIndex": 0, "items": [{"id": "a"}, {"id": "b"}, {"id": "c"}, {"id": "e"}]},
        {"id": "c2", "noteIndex": 0, "items": [{"id": k} for k in "abcdef"]},
        {"id": "c3", "noteIndex": 0, "items": [{"id": "a"}, {"id": "c"}]},
    ]
    j = {"id": "citnum", "style": xml, "items": items, "mode": "citation", "format": "text",
         "clusters": clusters}
    return run_job(xml, j, [f"(1{EN_DASH}3, 5)", f"(1{EN_DASH}6)", "(1, 3)"], "collapse citation-number")


@rule("RNG.year-suffix-collapse-en-dash", 2156,
      'Collapsed ranges for the "citation-number" and "year-suffix" variables are delimited by an en-dash (e.g. "(Doe 2000a |--| c,e)"); tested with collapse="year-suffix-ranged" (spec 1721-1725)',
      "example")
def _rng_yearsuffix():
    items = [{"id": f"y{k}", "type": "book", "title": f"T{k}",
              "author": [{"family": "Doe", "given": "J"}], "issued": {"date-parts": [[2000]]}}
             for k in range(5)]
    xml = style('<group delimiter=" "><names variable="author"><name form="short"/></names>'
                '<date variable="issued"><date-part name="year"/></date></group>',
                citation_attrs='collapse="year-suffix-ranged" disambiguate-add-year-suffix="true"',
                layout_attrs='prefix="(" suffix=")" delimiter=", "')
    clusters = [
        {"id": "c1", "noteIndex": 0, "items": [{"id": f"y{k}"} for k in (0, 1, 2, 3)]},
        {"id": "c2", "noteIndex": 0, "items": [{"id": f"y{k}"} for k in (0, 1, 2)]},
    ]
    j = {"id": "ysfx", "style": xml, "items": items, "mode": "citation", "format": "text",
         "clusters": clusters}
    # only cited items are disambiguated, so the four cited items get a-d
    return run_job(xml, j, [f"(Doe 2000a{EN_DASH}d)", f"(Doe 2000a{EN_DASH}c)"], "collapse year-suffix-ranged")


@rule("RNG.locator-hyphens-to-en-dash", 2159,
      'The "locator" variable is always rendered with an en-dash replacing any hyphens.', "exhaustive")
def _rng_locator():
    xml = style('<text variable="locator"/>')
    specs, exps = [], []
    for a in range(1, 61):
        for b in range(a + 1, 61):
            v = f"{a}-{b}"
            specs.append(({}, {"label": "page", "locator": v}))
            exps.append(v.replace("-", EN_DASH))
    for v in ("1-3-5", "10-20-30-40", "1\u20133", "7"):
        specs.append(({}, {"label": "page", "locator": v}))
        exps.append(v.replace("-", EN_DASH))
    return run_list(xml, specs, exps, "locator")


@rule("RNG.page-hyphen-kept-without-format", 2160,
      'For the "page" variable, this replacement is only performed if the page-range-format attribute is set on cs:style',
      "exhaustive")
def _rng_page_no_format():
    xml = style('<text variable="page"/>')
    specs, exps = [], []
    for a in range(1, 61):
        for b in range(a + 1, 61):
            specs.append(({"page": f"{a}-{b}"}, {}))
            exps.append(f"{a}-{b}")
    return run_list(xml, specs, exps, "page without format")


@rule("RNG.page-en-dash-with-format", 2160,
      'For the "page" variable, this replacement is only performed if the page-range-format attribute is set on cs:style',
      "exhaustive")
def _rng_page_with_format():
    xml = _pr_style("expanded")
    specs, exps = [], []
    for a in range(1, 61):
        for b in range(a + 1, 61):
            specs.append(({"page": f"{a}-{b}"}, {}))
            exps.append(f"{a}{EN_DASH}{b}")
    return run_list(xml, specs, exps, "page with format")


# ---------------------------------------------------------------------------
# Appendix IV: number variables (spec 2956-3020)
# ---------------------------------------------------------------------------
VARS = [  # (name, line of the name, quote of its description line)
    ("chapter-number", 2961, "Chapter number (e.g. chapter number in a book; track number on an album)"),
    ("citation-number", 2964, "Index (starting at 1) of the cited reference in the bibliography (generated by the CSL processor)"),
    ("collection-number", 2967, "Number identifying the collection holding the item (e.g. the series number for a book)"),
    ("edition", 2970, "(Container) edition holding the item (e.g. \"3\" when citing a chapter in the third edition of a book)"),
    ("first-reference-note-number", 2973, "Number of a preceding note containing the first reference to the item; Assigned by the CSL processor"),
    ("issue", 2978, "Issue number of the item or container holding the item (e.g. \"5\" when citing a journal article from journal volume 2, issue 5)"),
    ("locator", 2982, "A cite-specific pinpointer within the item (e.g. a page number within a book, or a volume in a multi-volume work)"),
    ("number", 2986, "Number identifying the item (e.g. a report number)"),
    ("number-of-pages", 2989, "Total number of pages of the cited item"),
    ("number-of-volumes", 2992, "Total number of volumes, used when citing multi-volume books and such"),
    ("page", 2995, "Range of pages the item (e.g. a journal article) covers in a container (e.g. a journal issue)"),
    ("page-first", 2998, "First page of the range of pages the item (e.g. a journal article) covers in a container (e.g. a journal issue)"),
    ("part-number", 3001, "Number of the specific part of the item being cited (e.g. part 2 of a journal article)"),
    ("printing-number", 3005, "Printing number of the item or container holding the item"),
    ("section", 3008, "Section of the item or container holding the item (e.g. \"§2.0.1\" for a law; \"politics\" for a newspaper article)"),
    ("supplement-number", 3011, "Supplement number of the item or container holding the item (e.g. for secondary legal items that are regularly updated between editions)"),
    ("version", 3014, "Version of the item (e.g. \"2.0.9\" for a software program)"),
    ("volume", 3017, "Volume number of the item (e.g. \"2\" when citing volume 2 of a book) or the container holding the item"),
]

not_checkable("VAR.subset-of-standard-variables", 2959,
              "Number variables are a subset of the Standard Variables.",
              "Taxonomy statement about the spec's own variable lists; no rendered output to compare.")


def _mk_render_var(var: str):
    def fn():
        if var == "locator":
            xml = style('<number variable="locator"/>')
            return run_list(xml, [({}, {"label": "page", "locator": "5"})], ["5"], "locator renders")
        xml = style(f'<number variable="{var}"/>')
        return run_list(xml, [({var: "5"}, {})], ["5"], f"{var} renders")
    return fn


for _name, _line, _desc in VARS:
    if _name in ("citation-number", "first-reference-note-number"):
        continue  # generated by the processor; checked by the dedicated rules below
    rule(f"VAR.{_name}.renders-value", _line, f"{_name}: {_desc}", "example")(_mk_render_var(_name))
    not_checkable(f"VAR.{_name}.meaning", _line, _desc,
                  "Describes what the input data represents; only the render path is decidable (see "
                  f"VAR.{_name}.renders-value).")


@rule("VAR.citation-number.bibliography-index", 2964,
      "citation-number: Index (starting at 1) of the cited reference in the bibliography (generated by the CSL processor)",
      "exhaustive")
def _var_citnum():
    titles = ["A", "B", "C", "D", "E"]
    import itertools
    items = [{"id": f"t{k}", "type": "book", "title": t} for k, t in enumerate(titles)]
    perms = list(itertools.permutations(range(5)))
    clusters = [{"id": f"c{i}", "noteIndex": 0, "items": [{"id": f"t{k}"}]} for i, p in enumerate(perms)
                for k in p[:1]]
    # one cluster per permutation position: cite each item once per permutation, in that order
    clusters = []
    exps = []
    for i, p in enumerate(perms):
        for k in p:
            clusters.append({"id": f"c{len(clusters)}", "noteIndex": 0, "items": [{"id": f"t{k}"}]})
            exps.append(str(k + 1))   # bibliography sort is by title: A=1 .. E=5
    xml = style('<text variable="citation-number"/>',
                bibliography_layout='<text variable="title"/>',
                bibliography_sort='<sort><key variable="title"/></sort>')
    j = {"id": "citnum-perm", "style": xml, "items": items, "mode": "citation", "format": "text",
         "clusters": clusters}
    return run_job(xml, j, exps, "citation-number index")


@rule("VAR.first-reference-note-number.note-based", 2973,
      "first-reference-note-number: Number of a preceding note containing the first reference to the item; Assigned by the CSL processor; Empty in non-note-based styles or when the item hasn't been cited in any preceding notes",
      "example")
def _var_frnn():
    # The title anchors each citation so that an empty variable does not produce an empty citation,
    # which both engines report as an error ("reference with no printed form").
    items = [{"id": "A", "type": "book", "title": "A"}, {"id": "B", "type": "book", "title": "B"}]
    layout = '<text variable="title"/><text variable="first-reference-note-number" prefix=" "/>'
    clusters = [
        {"id": "n1", "noteIndex": 1, "items": [{"id": "A"}]},
        {"id": "n2", "noteIndex": 2, "items": [{"id": "B"}]},
        {"id": "n3", "noteIndex": 3, "items": [{"id": "A"}]},
        {"id": "n4", "noteIndex": 4, "items": [{"id": "B"}]},
        {"id": "n5", "noteIndex": 5, "items": [{"id": "A"}]},
    ]
    xml = style(layout, cls="note")
    j = {"id": "frnn-note", "style": xml, "items": items, "mode": "citation", "format": "text",
         "clusters": clusters}
    o1 = run_job(xml, j, ["A", "B", "A 1", "B 2", "A 1"], "first-ref note style")
    xml_in = style(layout, cls="in-text")
    j2 = {"id": "frnn-intext", "style": xml_in, "items": items, "mode": "citation", "format": "text",
          "clusters": clusters}
    o2 = run_job(xml_in, j2, ["A", "B", "A", "B", "A"], "first-ref in-text style")
    return _merge(o1, o2)


@rule("VAR.page-first.first-page-of-range", 2998,
      "page-first: First page of the range of pages the item covers in a container", "exhaustive")
def _var_page_first():
    pairs = [(a, b) for a in range(1, 301) for b in range(a + 1, 301)]
    idx, total = sample_idx(range(len(pairs)))
    xml = style('<text variable="page-first"/>')
    specs = [({"page": f"{pairs[k][0]}-{pairs[k][1]}"}, {}) for k in idx]
    exps = [str(pairs[k][0]) for k in idx]
    o = run_list(xml, specs, exps, "page-first range")
    o.detail = f"sampled {len(idx)} of {total}; " + o.detail if o.detail else f"sampled {len(idx)} of {total}"
    return o


# ---------------------------------------------------------------------------
# Appendix V: page-range formats (spec 3131-3197)
# ---------------------------------------------------------------------------
not_checkable("PR.intro-lead-in", 3131,
              "The page abbreviation rules for the different values of the page-range-format attribute on cs:style are:",
              "Introductory sentence; each format's rule is checked by the rules below.")
not_checkable("PR.chicago-16-future-alias", 3134,
              'Alias for "chicago-15"; will change to be an alias for "chicago-16" in CSL v1.1.',
              "Describes a future CSL version (1.1); the 1.0.2 processor behaviour is 'chicago-15'.")
not_checkable("PR.unknown-format-value", 3131,
              "page-range-format values other than the listed ones",
              "The spec lists only chicago, chicago-15, chicago-16, expanded, minimal and minimal-two; behaviour "
              "for an unlisted value is undefined.")


@rule("PR.chicago-alias-of-chicago-15", 3133,
      'Alias for "chicago-15"; will change to be an alias for "chicago-16" in CSL v1.1.', "exhaustive")
def _pr_chicago_alias():
    return pr_check("chicago", lambda a, b: True, ref_chicago15, "chicago alias")


_CH15_ROWS = {
    "less-than-100": (3142, lambda a, b: a < 100, exp_full),
    "multiple-of-100": (3144, lambda a, b: a >= 100 and a % 100 == 0, exp_full),
    "101-109": (3148, lambda a, b: a >= 100 and 1 <= a % 100 <= 9 and not is_four_digit_three_changed(a, b),
                exp_changed),
    "110-199": (3151, lambda a, b: a >= 100 and 10 <= a % 100 <= 99 and not is_four_digit_three_changed(a, b),
                exp_two_or_more),
    "4-digits": (3156, lambda a, b: is_four_digit_three_changed(a, b), exp_full),
}
_CH15_QUOTES = {
    "less-than-100": "Less than 100 | Use all digits",
    "multiple-of-100": "100 or multiple of 100 | Use all digits",
    "101-109": "101 through 109 (in multiples of 100) | Use changed part only, omitting unneeded zeros",
    "110-199": "110 through 199 (in multiples of 100) | Use two digits, or more as needed",
    "4-digits": "4 digits | If numbers are four digits long and three digits change, use all digits",
}
for _key, (_line, _pred, _exp) in _CH15_ROWS.items():
    def _mk_ch15(pred=_pred, exp=_exp, key=_key):
        def fn():
            return pr_check("chicago-15", pred, exp, f"chicago-15 {key}")
        return fn
    rule(f"PR.chicago-15.{_key}", _line, _CH15_QUOTES[_key], "exhaustive")(_mk_ch15())


@rule("PR.chicago-15.spec-table-examples", 3142,
      "chicago-15 table examples: 3-10; 71-72; 100-104; 600-613; 1100-1123; 107-8; 505-17; 1002-6; 321-25; 415-532; 11564-68; 13792-803; 1496-1504; 2787-2816",
      "example")
def _pr_ch15_examples():
    rows = [(3, 10, "3\u201310"), (71, 72, "71\u201372"), (100, 104, "100\u2013104"), (600, 613, "600\u2013613"),
            (1100, 1123, "1100\u20131123"), (107, 108, "107\u20138"), (505, 517, "505\u201317"),
            (1002, 1006, "1002\u20136"), (321, 325, "321\u201325"), (415, 532, "415\u2013532"),
            (11564, 11568, "11564\u201368"), (13792, 13803, "13792\u2013803"),
            (1496, 1504, "1496\u20131504"), (2787, 2816, "2787\u20132816")]
    return pr_examples("chicago-15", rows, "chicago-15 example")


_CH16_ROWS = {
    "less-than-100": (3168, lambda a, b: a < 100, exp_full, "Less than 100 | Use all digits"),
    "multiple-of-100": (3172, lambda a, b: a >= 100 and a % 100 == 0, exp_full,
                        "100 or multiple of 100 | Use all digits"),
    "101-109-201-209": (3176, lambda a, b: a >= 100 and 1 <= a % 100 <= 9, exp_changed,
                        "101 through 109, 201 through 209, etc. (for each multiple of 100) | Use changed part only, omitting unneeded zeros"),
    "everything-else": (3180, lambda a, b: a >= 100 and 10 <= a % 100 <= 99, exp_two_or_more,
                        "Everything else | Use two digits, unless more digits are needed to show the changed part"),
}
for _key, (_line, _pred, _exp, _q) in _CH16_ROWS.items():
    def _mk_ch16(pred=_pred, exp=_exp, key=_key):
        def fn():
            return pr_check("chicago-16", pred, exp, f"chicago-16 {key}")
        return fn
    rule(f"PR.chicago-16.{_key}", _line, _q, "exhaustive")(_mk_ch16())


@rule("PR.chicago-16.spec-table-examples", 3166,
      "chicago-16 table examples: 3-10; 71-72; 92-113; 100-104; 600-613; 1100-1123; 107-8; 505-17; 1002-6; 321-25; 415-532; 1087-89; 1496-500; 11564-68; 13792-803; 12991-3001",
      "example")
def _pr_ch16_examples():
    rows = [(3, 10, "3\u201310"), (71, 72, "71\u201372"), (92, 113, "92\u2013113"), (100, 104, "100\u2013104"),
            (600, 613, "600\u2013613"), (1100, 1123, "1100\u20131123"), (107, 108, "107\u20138"),
            (505, 517, "505\u201317"), (1002, 1006, "1002\u20136"), (321, 325, "321\u201325"),
            (415, 532, "415\u2013532"), (1087, 1089, "1087\u201389"), (1496, 1500, "1496\u2013500"),
            (11564, 11568, "11564\u201368"), (13792, 13803, "13792\u2013803"), (12991, 13001, "12991\u20133001")]
    return pr_examples("chicago-16", rows, "chicago-16 example")


@rule("PR.expanded-full-range", 3189,
      "Abbreviated page ranges are expanded to their non-abbreviated form: 42-45, 321-328, 2787-2816",
      "exhaustive")
def _pr_expanded():
    return pr_check("expanded", lambda a, b: True, ref_expanded, "expanded")


@rule("PR.expanded-expands-abbreviated-input", 3189,
      "Abbreviated page ranges are expanded to their non-abbreviated form", "exhaustive")
def _pr_expanded_input():
    specs, exps = [], []
    for a in range(1, 301):
        for b in range(a + 1, 301):
            sa, sb = str(a), str(b)
            if len(sa) != len(sb):
                continue
            abbr = ref_minimal(a, b)
            specs.append(({"page": f"{a}-{abbr}"}, {}))
            exps.append(f"{a}{EN_DASH}{b}")
    idx, total = sample_idx(range(len(specs)))
    o = run_list(_pr_style("expanded"), [specs[k] for k in idx], [exps[k] for k in idx],
                 "expanded from abbreviated input")
    o.detail = f"sampled {len(idx)} of {total}; " + o.detail if o.detail else f"sampled {len(idx)} of {total}"
    return o


@rule("PR.minimal-drops-repeated-digits", 3192,
      'All digits repeated in the second number are left out: 42-5, 321-8, 2787-816', "exhaustive")
def _pr_minimal():
    return pr_check("minimal", lambda a, b: True, ref_minimal, "minimal")


@rule("PR.minimal-spec-examples", 3192,
      "minimal examples: 42-5, 321-8, 2787-816", "example")
def _pr_minimal_examples():
    rows = [(42, 45, "42\u20135"), (321, 328, "321\u20138"), (2787, 2816, "2787\u2013816")]
    return pr_examples("minimal", rows, "minimal example")


@rule("PR.minimal-two-keeps-two-digits", 3195,
      'As "minimal", but at least two digits are kept in the second number when it has two or more digits long.',
      "exhaustive")
def _pr_minimal_two():
    return pr_check("minimal-two", lambda a, b: True, ref_minimal_two, "minimal-two")


@rule("PR.minimal-two-spec-examples", 3195,
      "minimal-two example: 321-28 (page-range-format values section)", "example")
def _pr_minimal_two_examples():
    rows = [(321, 328, "321\u201328"), (2787, 2816, "2787\u2013816")]
    return pr_examples("minimal-two", rows, "minimal-two example")


@rule("PR.chicago-15-rows-larger-numbers", 3140,
      "Chicago 15 rules applied to 5- and 6-digit page numbers (10000-10100, 100000-100500)", "exhaustive")
def _pr_large_check():
    outs = []
    for fmt, ref in (("chicago-15", ref_chicago15), ("chicago-16", ref_chicago16),
                     ("minimal", ref_minimal), ("minimal-two", ref_minimal_two), ("expanded", ref_expanded)):
        outs.append(pr_check(fmt, lambda a, b: a >= 10000, ref, f"{fmt} large"))
    return _merge(*outs)


if __name__ == "__main__":
    sys.exit(main("numbers_labels_pages", "cs:number, cs:label, range delimiters, number variables and page ranges"))
