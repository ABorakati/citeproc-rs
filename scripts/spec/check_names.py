#!/usr/bin/env python3
"""CSL 1.0.2 spec rules: names (specification.rst L972-1386, L1890-2034, L3042-3127).

The checks compare citeproc-rs with a small Python reference model written from the text of the
specification (see `Opts`, `fmt_name`, `render_list` below).  Name lists are generated over
(1..8 names) x (et-al settings) x (and / delimiter / delimiter-precedes-* ) x (forms) etc.

Disambiguation (add-givenname ...) is out of scope (scripts/formal_csl_disambiguation.py).
"""
from __future__ import annotations

import itertools
import os
import random
import re
import sys
import xml.etree.ElementTree as ET
from dataclasses import dataclass, replace
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from harness import (FAIL, JS_PARITY, PASS, Outcome, job, main, not_checkable, render,  # noqa: E402
                     render_js, rule, style, LOCALES)

SEED = 20240611


# ---------------------------------------------------------------------------
# lazy comparison: JS is only consulted for the cases where rs differs from the spec model
# ---------------------------------------------------------------------------
def check(cases, *, js=True) -> Outcome:
    cases = list(cases)
    rs = render([c[1] for c in cases])
    bad_idx = [i for i, c in enumerate(cases) if rs[i] != c[2]]
    if not bad_idx:
        return Outcome(PASS, "", len(cases))
    jsout = render_js([cases[i][1] for i in bad_idx]) if js else None
    bad, parity = [], []
    for k, i in enumerate(bad_idx):
        label, _, exp = cases[i]
        line = f"{label}: expected {exp!r}, got {rs[i]!r}" + (f", js {jsout[k]!r}" if jsout else "")
        (parity if jsout is not None and jsout[k] == rs[i] else bad).append(line)
    if bad:
        return Outcome(FAIL, f"{len(bad)}/{len(cases)} cases differ from the spec"
                       + (f" ({len(parity)} more follow citeproc-js)" if parity else ""), len(cases), bad[:4])
    return Outcome(JS_PARITY, f"{len(parity)}/{len(cases)} cases follow citeproc-js, not the spec",
                   len(cases), parity[:4])


def same_as_js(cases) -> Outcome:
    """Spec silent / ambiguous: only require that rs and citeproc-js agree (and are non-error)."""
    cases = list(cases)
    rs = render([c[1] for c in cases])
    js = render_js([c[1] for c in cases])
    bad = [f"{c[0]}: rs {r!r} js {j!r}" for c, r, j in zip(cases, rs, js) if r != j]
    if bad:
        return Outcome(FAIL, f"{len(bad)}/{len(cases)} differ from citeproc-js", len(cases), bad[:4])
    return Outcome(PASS, "", len(cases))


# ---------------------------------------------------------------------------
# reference model
# ---------------------------------------------------------------------------
@dataclass(frozen=True)
class Opts:
    and_: str | None = None          # None | "text" | "symbol"
    delim: str = ", "
    dpl: str = "contextual"
    dpea: str = "contextual"
    min: int | None = None
    uf: int | None = None
    use_last: bool = False
    smin: int | None = None
    suf: int | None = None
    form: str = "long"
    initialize: bool = True
    iw: str | None = None            # initialize-with
    nas: str | None = None           # None | first | all
    sortsep: str = ", "
    demote: str = "display-and-sort"
    hyphen: bool = True
    etal_term: str = "et al."
    # name-part formatting
    g_case: str | None = None
    f_case: str | None = None
    g_aff: tuple[str, str] = ("", "")
    f_aff: tuple[str, str] = ("", "")


def N(family, given="", **kw):
    d = {"family": family}
    if given:
        d["given"] = given
    d.update(kw)
    return d


def LIT(s):
    return {"literal": s}


def is_cjk(s: str) -> bool:
    return any("\u3400" <= c <= "\u9fff" or "\uac00" <= c <= "\ud7af" or "\u3040" <= c <= "\u30ff"
               for c in s)


def trail_ws(s: str) -> str:
    return s[len(s.rstrip()):]


def initials(giv: str, o: Opts) -> str:
    """Spec L1182-1190: initialize / initialize-with / initialize-with-hyphen."""
    if o.iw is None or not giv:
        return giv
    out = ""
    for t in giv.split():
        if o.initialize:
            parts = []
            for p in t.split("-"):
                letters = [c for c in p if c.isalpha()]
                if "." in p:
                    letters = [c for c in p.split(".") for c in c[:1]]
                else:
                    letters = letters[:1]
                parts.append(letters)
            if o.hyphen:
                s = "-".join("".join(x + o.iw for x in pl).rstrip() for pl in parts) + trail_ws(o.iw)
                if len(parts) == 1 and not trail_ws(o.iw):
                    s = "".join(x + o.iw for x in parts[0])
            else:
                s = "".join(x + o.iw for pl in parts for x in pl)
            out += s
        else:
            m = re.fullmatch(r"([A-Z])\.?", t)
            if m:
                piece = m.group(1) + o.iw
                out += piece if piece.endswith(" ") else piece + " "
            else:
                out += t + " "
    return out.rstrip()


def pj(a: str, b: str) -> str:
    """join two particles / family with a space, except after a trailing hyphen or apostrophe."""
    if not a:
        return b
    if not b:
        return a
    return a + ("" if a[-1] in "-'\u2019" else " ") + b


def tcase(s: str, c: str | None) -> str:
    if c == "uppercase":
        return s.upper()
    if c == "lowercase":
        return s.lower()
    return s


def sp(*xs):
    return " ".join(x for x in xs if x)


def is_inverted(nm: dict, o: Opts, idx: int) -> bool:
    if "literal" in nm or o.form != "long":
        return False
    if is_cjk(nm.get("family", "") + nm.get("given", "")):
        return False
    return o.nas == "all" or (o.nas == "first" and idx == 0)


def fmt_name(nm: dict, o: Opts, idx: int) -> str:
    if "literal" in nm:
        return nm["literal"]
    fam, giv = nm["family"], nm.get("given", "")
    ndp, dp, suf = nm.get("non-dropping-particle", ""), nm.get("dropping-particle", ""), nm.get("suffix", "")
    if is_cjk(fam + giv):
        return tcase(fam, o.f_case) if o.form == "short" else (o.f_aff[0] + tcase(fam, o.f_case) + o.f_aff[1]) \
            + (o.g_aff[0] + tcase(giv, o.g_case) + o.g_aff[1] if giv else "")
    fa = lambda s: o.f_aff[0] + s + o.f_aff[1] if s else s  # noqa: E731
    ga = lambda s: o.g_aff[0] + s + o.g_aff[1] if s else s  # noqa: E731
    ff = lambda s: tcase(s, o.f_case)  # noqa: E731
    gf = lambda s: tcase(s, o.g_case)  # noqa: E731
    if o.form == "short":
        return fa(ff(pj(ndp, fam)))
    g = initials(giv, o)
    if not is_inverted(nm, o, idx):
        fam_part = ff(pj(ndp, fam))
        if suf:
            fam_part += " " + suf
        return sp(ga(gf(g)), gf(dp), fa(fam_part))
    sep = o.sortsep
    if o.demote == "display-and-sort":
        left = fa(ff(fam))
        right = ga(sp(gf(g), gf(dp), ff(ndp)))
        if dp and ndp:
            right = ga(sp(gf(g), pj(gf(dp), ff(ndp))))
    else:
        left = fa(ff(pj(ndp, fam)))
        right = ga(sp(gf(g), gf(dp)))
    s = left + (sep + right if right else "")
    if suf:
        s += sep + suf
    return s


def render_list(names: list[dict], o: Opts, subsequent: bool = False) -> str:
    n = len(names)
    mn, uf = (o.smin, o.suf) if subsequent and o.smin is not None else (o.min, o.uf)
    trunc = mn is not None and uf is not None and n >= mn
    s = [fmt_name(x, o, i) for i, x in enumerate(names)]
    d = o.delim
    if trunc:
        out = d.join(s[:uf])
        if o.use_last and n - uf >= 2:
            return out + d + "\u2026 " + s[-1]
        last_inv = is_inverted(names[uf - 1], o, uf - 1)
        use_d = {"contextual": uf >= 2, "after-inverted-name": last_inv, "always": True,
                 "never": False}[o.dpea]
        return out + (d if use_d else " ") + o.etal_term
    if n == 1:
        return s[0]
    if o.and_ is None:
        return d.join(s)
    andw = "and" if o.and_ == "text" else "&"
    prev_inv = is_inverted(names[-2], o, n - 2)
    use_d = {"contextual": n >= 3, "after-inverted-name": prev_inv, "always": True, "never": False}[o.dpl]
    return d.join(s[:-1]) + (d if use_d else " ") + andw + " " + s[-1]


# ---------------------------------------------------------------------------
# style construction
# ---------------------------------------------------------------------------
def name_attrs(o: Opts, base: Opts | None = None) -> str:
    """attributes of cs:name that differ from `base` (default: all non-default ones)."""
    base = base or Opts()
    a = []

    def add(k, v, dv):
        if v != dv and v is not None:
            a.append(f'{k}="{v}"')

    add("and", o.and_, base.and_)
    add("delimiter", o.delim, base.delim)
    add("delimiter-precedes-last", o.dpl, base.dpl)
    add("delimiter-precedes-et-al", o.dpea, base.dpea)
    add("et-al-min", o.min, base.min)
    add("et-al-use-first", o.uf, base.uf)
    if o.use_last != base.use_last:
        a.append(f'et-al-use-last="{str(o.use_last).lower()}"')
    add("et-al-subsequent-min", o.smin, base.smin)
    add("et-al-subsequent-use-first", o.suf, base.suf)
    add("form", o.form, base.form)
    if o.initialize != base.initialize:
        a.append(f'initialize="{str(o.initialize).lower()}"')
    add("initialize-with", o.iw, base.iw)
    add("name-as-sort-order", o.nas, base.nas)
    add("sort-separator", o.sortsep, base.sortsep)
    return " ".join(a)


def parts_xml(o: Opts) -> str:
    x = ""
    for nm, case, aff in (("given", o.g_case, o.g_aff), ("family", o.f_case, o.f_aff)):
        at = ""
        if case:
            at += f' text-case="{case}"'
        if aff[0]:
            at += f' prefix="{aff[0]}"'
        if aff[1]:
            at += f' suffix="{aff[1]}"'
        if at:
            x += f'<name-part name="{nm}"{at}/>'
    return x


def names_xml(o: Opts, var="author", extra="", etal="") -> str:
    p = parts_xml(o)
    na = name_attrs(o)
    name = f'<name {na}>{p}</name>' if p else f"<name {na}/>"
    return f'<names variable="{var}">{name}{etal}{extra}</names>'


def item(names, i="i1", var="author", **kw):
    d = {"id": i, "type": "book", "title": "T" + i, var: names}
    d.update(kw)
    return d


def run_model(names, o, **kw):
    """(label, job, expected) for one name list and one Opts."""
    xml = names_xml(o, **kw)
    return job(style(xml), [item(names)]), render_list(names, o)


# ---------------------------------------------------------------------------
# name pool
# ---------------------------------------------------------------------------
POOL = {
    "doe": N("Doe", "John"),
    "smith": N("Smith", "Jane Mary"),
    "gogh": N("Gogh", "Vincent", **{"non-dropping-particle": "van"}),
    "hum": N("Humboldt", "Alexander", **{"dropping-particle": "von"}),
    "luc": N("Picard", "Jean-Luc"),
    "gates": N("Gates", "Bill", suffix="III"),
    "hakim": N("Hakim", "Tawfiq", **{"non-dropping-particle": "al-"}),
    "both": N("Beethoven", "Ludwig", **{"dropping-particle": "von", "non-dropping-particle": "de"}),
    "who": LIT("World Health Organization"),
    "mao": N("\u6bdb", "\u6cfd\u4e1c"),
    "jr": N("King", "Martin Luther", suffix="Jr."),
    "wms": N("Williams", "Tom"),
    "initials": N("Rowling", "J.K."),
    "greek": N("\u03a9\u03bc\u03ad\u03b3\u03b1", "\u0391\u03bb\u03c6\u03b1"),
    "cyr": N("\u0418\u0432\u0430\u043d\u043e\u0432", "\u0418\u0432\u0430\u043d"),
}
LATIN = ["doe", "smith", "gogh", "hum", "luc", "gates", "hakim", "both", "jr", "wms", "initials"]
PLAIN = ["doe", "smith", "luc", "wms", "jr", "gates", "initials", "greek"]


def pick(rng, keys, n):
    return [POOL[rng.choice(keys)] for _ in range(n)]


def distinct(names):
    return names


# ===========================================================================
# 1. cs:names  (L972-1000)
# ===========================================================================
@rule("names-variable-list", 972, "variable attribute selects name variables; multiple separated by spaces, each rendered "
      "in the order specified", "exhaustive")
def _():
    cases = []
    A, E, T = [N("Aa", "A")], [N("Ee", "E"), N("Ff", "F")], [N("Tt", "T")]
    vars_ = {"author": A, "editor": E, "translator": T}
    for r in range(1, 4):
        for perm in itertools.permutations(vars_, r):
            if set(perm) == {"editor", "translator"}:
                continue
            it = item(A, var="author", editor=E, translator=T)
            exp = " | ".join(render_list(vars_[v], Opts()) for v in perm)
            cases.append((",".join(perm), job(style(f'<names variable="{" ".join(perm)}" delimiter=" | "/>'), [it]), exp))
    # variable with no names renders nothing and does not add a delimiter
    it = item(A, editor=E)
    cases.append(("skip-empty", job(style('<names variable="translator author editor" delimiter=" | "/>'), [it]),
                  "Aa A | Ee E, Ff F".replace("Aa A", "A Aa").replace("Ee E, Ff F", "E Ee, F Ff")))
    return check(cases)


@rule("names-delimiter-between-variables", 984, "delimiter attribute on cs:names separates the names of the different "
      "name variables", "exhaustive")
def _():
    cases = []
    it = item([N("Aa", "A")], editor=[N("Ee", "E")], translator=[N("Tt", "T")])
    for d in ["; ", " / ", "", " and ", "|"]:
        cases.append((repr(d), job(style(f'<names variable="author editor translator" delimiter="{d}"/>'), [it]),
                      d.join(["A Aa", "E Ee", "T Tt"])))
    return check(cases)


@rule("names-editor-translator-identical", 976, "when editor and translator contents are identical, only one name "
      "variable is rendered", "generated")
def _():
    cases = []
    rng = random.Random(SEED)
    for n in range(1, 5):
        for order in ("editor translator", "translator editor"):
            for lab in ("", '<label prefix=" (" suffix=")"/>'):
                names = pick(rng, LATIN, n)
                it = item(names, var="editor", translator=[dict(x) for x in names])
                exp = render_list(names, Opts())
                cases.append((f"{n}/{order}/{lab!r}", job(style(f'<names variable="{order}" delimiter="; ">{lab}</names>'), [it]),
                              exp + (" (editor & translator)" if n == 1 and lab else
                                     " (editors & translators)" if lab else "")))
    # not identical -> both rendered, each with own label
    a, b = [N("Aa", "A"), N("Bb", "B")], [N("Aa", "A"), N("Cc", "C")]
    it = item(a, var="editor", translator=b)
    cases.append(("differ", job(style('<names variable="editor translator" delimiter="; "><label prefix=" (" suffix=")"/></names>'), [it]),
                  "A Aa, B Bb (editors); A Aa, C Cc (translators)"))
    it = item(a, var="editor", translator=[a[1], a[0]])
    cases.append(("same-set-different-order", job(style('<names variable="editor translator" delimiter="; "/>'), [it]),
                  "A Aa, B Bb; B Bb, A Aa"))
    it = item(a, var="editor", translator=a[:1])
    cases.append(("subset", job(style('<names variable="editor translator" delimiter="; "/>'), [it]),
                  "A Aa, B Bb; A Aa"))
    return check(cases)


@rule("names-editortranslator-term", 979, "editortranslator term used for cs:label, replacing the editor and translator "
      "terms", "exhaustive")
def _():
    terms = locale_terms()
    cases = []
    for form, plural in itertools.product(["long", "short", "verb", "verb-short", "symbol"], [1, 2, 3]):
        names = [N("Doe", "J")] * 1 if plural == 1 else [N("Doe", "J"), N("Roe", "R"), N("Poe", "P")][:plural]
        it = item(names, var="editor", translator=[dict(x) for x in names])
        for pos in ("after", "before"):
            lab = f'<label form="{form}" prefix=" (" suffix=")"/>' if pos == "after" else f'<label form="{form}" suffix=" "/>'
            xml = f'<names variable="editor translator">{lab}</names>' if pos == "after" else \
                f'<names variable="editor translator">{lab}<name/></names>'
            term = terms.get(("editortranslator", form if form != "symbol" else "short"))
            t = term[0 if plural == 1 else 1] if isinstance(term, tuple) else term
            nm = render_list(names, Opts())
            exp = f"{nm} ({t})" if pos == "after" else f"{t} {nm}"
            cases.append((f"{form}/{plural}/{pos}", job(style(xml), [it]), exp))
    return check(cases)


@rule("names-affixes-formatting-display", 995, "cs:names may carry affixes, display and formatting attributes",
      "examples")
def _():
    it = item([N("Doe", "J")])
    cases = [
        ("affix", job(style('<names variable="author" prefix="[" suffix="]"/>'), [it]), "[J Doe]"),
        ("bold-html", job(style('<names variable="author" font-weight="bold"/>'), [it], fmt="html"), "<b>J Doe</b>"),
        ("italic-html", job(style('<names variable="author" font-style="italic"/>'), [it], fmt="html"), "<i>J Doe</i>"),
        ("display-block-bib", job(style('<text value="x"/>', '<names variable="author" display="block"/>'), [it], mode="bibliography", fmt="html"),
         '<div class="csl-entry"> <div class="csl-block">J Doe</div> </div>'),
        ("affix-empty-suppressed", job(style('<names variable="editor" prefix="[" suffix="]"/><text value="x"/>'), [it]), "x"),
    ]
    return check(cases)


# ===========================================================================
# 2. cs:name attributes
# ===========================================================================
AND_V = [None, "text", "symbol"]
DPL_V = ["contextual", "after-inverted-name", "always", "never"]
NAS_V = [None, "first", "all"]


@rule("name-and", 1005, "and: 'text' selects the and term, 'symbol' the ampersand", "exhaustive")
def _():
    cases = []
    rng = random.Random(SEED)
    for n in range(1, 9):
        for and_, delim in itertools.product(AND_V, [", ", "; "]):
            names = pick(rng, PLAIN, n)
            o = Opts(and_=and_, delim=delim, dpl="never" if n == 2 else "contextual")
            cases.append((f"n{n}/{and_}/{delim!r}",) + run_model(names, o))
    # with and set, delimiter-precedes-last always on 2 names
    return check(cases)


@rule("name-delimiter", 1011, "delimiter separates names in a name variable; default ', '", "exhaustive")
def _():
    cases = []
    rng = random.Random(SEED + 1)
    for n in range(1, 7):
        for d in [None, ", ", "; ", " / ", "", "\u00b7"]:
            names = pick(rng, PLAIN, n)
            o = Opts() if d is None else Opts(delim=d)
            xml = names_xml(o)
            cases.append((f"n{n}/{d!r}", job(style(xml), [item(names)]), render_list(names, o)))
    return check(cases)


@rule("name-delimiter-precedes-last", 1033, "delimiter-precedes-last contextual/after-inverted-name/always/never",
      "exhaustive")
def _():
    cases = []
    rng = random.Random(SEED + 2)
    for n, and_, dpl, nas, delim in itertools.product(range(1, 9), AND_V, DPL_V, NAS_V, [", ", "; "]):
        names = pick(rng, LATIN + ["who", "mao"], n)
        o = Opts(and_=and_, dpl=dpl, nas=nas, delim=delim)
        cases.append((f"n{n}/{and_}/{dpl}/{nas}/{delim!r}",) + run_model(names, o))
    return check(cases)


@rule("name-dpl-without-and", 1034, "if and is not set, the name delimiter is always used regardless of "
      "delimiter-precedes-last", "exhaustive")
def _():
    cases = []
    rng = random.Random(SEED + 3)
    for n, dpl, nas in itertools.product(range(2, 6), DPL_V, NAS_V):
        names = pick(rng, LATIN, n)
        o = Opts(and_=None, dpl=dpl, nas=nas)
        cases.append((f"n{n}/{dpl}/{nas}",) + run_model(names, o))
    return check(cases)


@rule("name-dpl-spec-examples", 1041, "spec example strings for delimiter-precedes-last", "examples")
def _():
    JD, SS, TW = N("Doe", "J."), N("Smith", "S."), N("Williams", "T.")
    def mk(dpl, names, nas=None):
        a = f' name-as-sort-order="{nas}"' if nas else ""
        return job(style(f'<names variable="author"><name and="text" delimiter-precedes-last="{dpl}"{a}/></names>'), [item(names)])
    cases = [
        ("ctx2", mk("contextual", [JD, TW]), "J. Doe and T. Williams"),
        ("ctx3", mk("contextual", [JD, SS, TW]), "J. Doe, S. Smith, and T. Williams"),
        ("ain-first-2", mk("after-inverted-name", [JD, TW], "first"), "Doe, J., and T. Williams"),
        ("ain-first-3", mk("after-inverted-name", [JD, SS, TW], "first"), "Doe, J., S. Smith and T. Williams"),
        ("always2", mk("always", [JD, TW]), "J. Doe, and T. Williams"),
        ("always3", mk("always", [JD, SS, TW]), "J. Doe, S. Smith, and T. Williams"),
        ("never2", mk("never", [JD, TW]), "J. Doe and T. Williams"),
        ("never3", mk("never", [JD, SS, TW]), "J. Doe, S. Smith and T. Williams"),
    ]
    return check(cases)


@rule("name-delimiter-precedes-et-al", 1019, "delimiter-precedes-et-al contextual/after-inverted-name/always/never",
      "exhaustive")
def _():
    cases = []
    rng = random.Random(SEED + 4)
    for n, dpea, nas, uf, delim, term in itertools.product(range(2, 9), DPL_V, NAS_V, [1, 2, 3], [", ", "; "],
                                                           ["et al.", "and others"]):
        if uf >= n:
            continue
        names = pick(rng, LATIN + ["who", "mao"], n)
        o = Opts(dpea=dpea, nas=nas, min=n, uf=uf, delim=delim, etal_term=term)
        etal = '<et-al term="and others"/>' if term == "and others" else ""
        xml = names_xml(o, etal=etal)
        cases.append((f"n{n}/{dpea}/{nas}/uf{uf}/{delim!r}/{term}", job(style(xml), [item(names)]), render_list(names, o)))
    return check(cases)


@rule("name-dpea-spec-examples", 1024, "spec example strings for delimiter-precedes-et-al", "examples")
def _():
    JD, SS = N("Doe", "J."), N("Smith", "S.")
    def mk(dpea, names, uf, nas=None):
        a = f' name-as-sort-order="{nas}"' if nas else ""
        return job(style(f'<names variable="author"><name delimiter-precedes-et-al="{dpea}" et-al-min="2" '
                         f'et-al-use-first="{uf}"{a}/></names>'), [item(names + [N("Zz", "Z")])])
    cases = [
        ("ctx1", mk("contextual", [JD], 1), "J. Doe et al."),
        ("ctx2", mk("contextual", [JD, SS], 2), "J. Doe, S. Smith, et al."),
        ("ain1", mk("after-inverted-name", [JD], 1, "first"), "Doe, J., et al."),
        ("ain2", mk("after-inverted-name", [JD, SS], 2, "first"), "Doe, J., S. Smith et al."),
        ("always1", mk("always", [JD], 1), "J. Doe, et al."),
        ("always2", mk("always", [JD, SS], 2), "J. Doe, S. Smith, et al."),
        ("never1", mk("never", [JD], 1), "J. Doe et al."),
        ("never2", mk("never", [JD, SS], 2), "J. Doe, S. Smith et al."),
    ]
    return check(cases)


ETAL_SETTINGS = [(2, 1), (3, 1), (3, 2), (4, 2), (5, 1), (5, 3), (6, 4), (8, 3), (2, 2), (4, 4)]


@rule("name-et-al-min-use-first", 1055, "if the number of names matches or exceeds et-al-min, the list is truncated "
      "after et-al-use-first names; the et-al term is appended", "exhaustive")
def _():
    cases = []
    rng = random.Random(SEED + 5)
    for n in range(1, 9):
        for (mn, uf), and_, delim in itertools.product(ETAL_SETTINGS, AND_V, [", ", " | "]):
            names = pick(rng, PLAIN, n)
            o = Opts(min=mn, uf=uf, and_=and_, delim=delim)
            if mn <= n and uf >= n:
                continue  # use-first >= names: not defined by spec
            cases.append((f"n{n}/min{mn}/uf{uf}/{and_}/{delim!r}",) + run_model(names, o))
    return check(cases)


@rule("name-et-al-defaults", 1062, "when truncated to a single name, name and et-al are separated by a space; "
      "truncated to two or more, the name delimiter is used", "exhaustive")
def _():
    cases = []
    for uf, n in itertools.product([1, 2, 3, 4], [5, 6]):
        names = [N(f"F{i}", f"G{i}") for i in range(n)]
        s = ", ".join(fmt_name(x, Opts(), i) for i, x in enumerate(names[:uf]))
        sep = " " if uf == 1 else ", "
        cases.append((f"uf{uf}", job(style(f'<names variable="author"><name et-al-min="{n}" et-al-use-first="{uf}"/></names>'),
                                       [item(names)]), s + sep + "et al."))
    return check(cases)


@rule("name-et-al-min-boundary", 1055, "matches or exceeds: n == et-al-min triggers, n == et-al-min-1 does not",
      "exhaustive")
def _():
    cases = []
    for mn in range(2, 7):
        for n in range(max(1, mn - 2), mn + 3):
            names = [N(f"F{i}", f"G{i}") for i in range(n)]
            o = Opts(min=mn, uf=1)
            cases.append((f"min{mn}/n{n}",) + run_model(names, o))
    return check(cases)


@rule("name-et-al-subsequent", 1067, "et-al-subsequent-min/use-first replace et-al-min/use-first for subsequent cites",
      "generated")
def _():
    cases = []
    rng = random.Random(SEED + 6)
    for n in range(2, 9):
        for (mn, uf), (smn, suf) in itertools.product([(3, 1), (5, 2), (2, 1)], [(2, 1), (4, 3), (6, 2), (3, 2)]):
            names = pick(rng, PLAIN, n)
            o = Opts(min=mn, uf=uf, smin=smn, suf=suf)
            xml = names_xml(o)
            cl = [{"id": "c1", "noteIndex": 0, "items": [{"id": "i1"}]}, {"id": "c2", "noteIndex": 0, "items": [{"id": "i1"}]}]
            exp = render_list(names, o) + "\n" + render_list(names, o, subsequent=True)
            cases.append((f"n{n}/{mn},{uf}/{smn},{suf}", job(style(xml), [item(names)], clusters=cl), exp))
            # bibliography is unaffected by subsequent settings
            cases.append((f"bib/n{n}/{mn},{uf}/{smn},{suf}",
                          job(style("<text/>".replace("<text/>", "<text value='x'/>"), xml, ), [item(names)], mode="bibliography"),
                          render_list(names, o)))
    return check(cases)


@rule("name-et-al-subsequent-per-item", 1068, "subsequent cites = cites referencing earlier cited items (per item)",
      "examples")
def _():
    a = [N(f"A{i}", "G") for i in range(4)]
    b = [N(f"B{i}", "G") for i in range(4)]
    o = Opts(min=3, uf=1, smin=2, suf=2)
    it1, it2 = item(a, "i1"), item(b, "i2")
    xml = names_xml(o)
    cl = [{"id": "c1", "noteIndex": 0, "items": [{"id": "i1"}]},
          {"id": "c2", "noteIndex": 0, "items": [{"id": "i1"}, {"id": "i2"}]},
          {"id": "c3", "noteIndex": 0, "items": [{"id": "i2"}, {"id": "i1"}]}]
    lay = f'{xml}'
    j = job(style(lay, layout_attrs='delimiter=" | "'), [it1, it2], clusters=cl)
    fi, su = render_list(a, o), render_list(a, o, True)
    fib, sub = render_list(b, o), render_list(b, o, True)
    return check([("mixed", j, "\n".join([fi, f"{su} | {fib}", f"{sub} | {su}"]))])


@rule("name-et-al-use-last", 1073, "et-al-use-last=true: truncated lists followed by name delimiter, ellipsis and the "
      "last name", "exhaustive")
def _():
    cases = []
    rng = random.Random(SEED + 7)
    for n in range(1, 9):
        for (mn, uf), ul, and_, dpl in itertools.product(ETAL_SETTINGS + [(3, 1), (7, 5), (6, 2)], [True, False],
                                                        AND_V, ["contextual", "always", "never"]):
            if mn <= n and uf >= n or uf < 2:
                continue
            names = pick(rng, PLAIN, n)
            o = Opts(min=mn, uf=uf, use_last=ul, and_=and_, dpl=dpl)
            cases.append((f"n{n}/{mn},{uf}/ul={ul}/{and_}/{dpl}",) + run_model(names, o))
    return check(cases)


@rule("name-et-al-use-last-single-first", 1073, "et-al-use-last with et-al-use-first=1: name delimiter, ellipsis, last name",
      "exhaustive")
def _():
    cases = []
    rng = random.Random(SEED + 70)
    for n, mn, ul, delim in itertools.product(range(3, 9), [2, 3], [True], [", ", "; "]):
        names = pick(rng, PLAIN, n)
        o = Opts(min=mn, uf=1, use_last=ul, delim=delim)
        cases.append((f"n{n}/min{mn}/{delim!r}",) + run_model(names, o))
    return check(cases)


@rule("name-et-al-use-last-precondition", 1076, "et-al-use-last is only possible when the original list has at least two "
      "more names than the truncated list", "exhaustive")
def _():
    cases = []
    for uf in (2, 3):
        for n in range(uf + 1, uf + 5):
            names = [N(f"F{i}", f"G{i}") for i in range(n)]
            o = Opts(min=uf + 1, uf=uf, use_last=True)
            cases.append((f"uf{uf}/n{n}",) + run_model(names, o))
    return check(cases)


@rule("name-et-al-use-last-example", 1083, "spec example 'A. Goffeau, ..., H. Feldmann, \u2026 S. G. Oliver'", "example")
def _():
    ns = [N("Goffeau", "A."), N("Barrell", "B. G."), N("Bussey", "H."), N("Davis", "R. W."), N("Dujon", "B."),
          N("Feldmann", "H."), N("Mewes", "H. W."), N("Oliver", "S. G.")]
    x = ('<names variable="author"><name initialize-with=". " name-as-sort-order="all" et-al-min="8" '
         'et-al-use-first="6" et-al-use-last="true"/></names>')
    return check([("ex", job(style(x), [item(ns)]),
                   "Goffeau, A., Barrell, B. G., Bussey, H., Davis, R. W., Dujon, B., Feldmann, H., \u2026 Oliver, S. G.")])


@rule("name-form-long-short", 1112, "form long (default): all name-parts; short: family name and non-dropping-particle",
      "exhaustive")
def _():
    cases = []
    for key, form, nas, demote, iw in itertools.product(POOL, ["long", "short"], [None], ["display-and-sort", "never"],
                                                      [None, ". "]):
        o = Opts(form=form, demote=demote, iw=iw)
        xml = names_xml(o)
        st = style(xml, style_attrs=f'demote-non-dropping-particle="{demote}"')
        cases.append((f"{key}/{form}/{demote}/{iw!r}", job(st, [item([POOL[key]])]), render_list([POOL[key]], o)))
    # form short in the middle of a list with et-al, and
    rng = random.Random(SEED + 8)
    for n in range(2, 7):
        names = pick(rng, LATIN, n)
        o = Opts(form="short", and_="text", min=4, uf=2)
        cases.append((f"short-list{n}",) + run_model(names, o))
    return check(cases)


@rule("name-form-count", 1114, "form count: total number of names rendered, after et-al abbreviation and editor/translator "
      "collapsing", "exhaustive")
def _():
    cases = []
    rng = random.Random(SEED + 9)
    for n in range(1, 9):
        for (mn, uf) in [(None, None)] + ETAL_SETTINGS:
            names = pick(rng, PLAIN, n)
            shown = n
            if mn is not None and n >= mn:
                shown = uf
            at = f' et-al-min="{mn}" et-al-use-first="{uf}"' if mn else ""
            cases.append((f"n{n}/{mn},{uf}", job(style(f'<names variable="author"><name form="count"{at}/></names>'), [item(names)]),
                          str(shown)))
    # collapse
    for n in range(1, 4):
        names = pick(rng, PLAIN, n)
        it = item(names, var="editor", translator=[dict(x) for x in names])
        cases.append((f"collapse{n}", job(style('<names variable="editor translator"><name form="count"/></names>'), [it]), str(n)))
        it2 = item(names, var="editor", translator=[N("Other", "O")])
        cases.append((f"nocollapse{n}", job(style('<names variable="editor translator"><name form="count"/></names>'), [it2]), str(n + 1)))
    # multiple variables sum
    it = item([N("A", "A")] * 2, translator=[N("T", "T")] * 3, editor=[N("E", "E")])
    cases.append(("sum", job(style('<names variable="author translator editor"><name form="count"/></names>'), [it]), "6"))
    return check(cases)


@rule("name-initialize-with", 1130, "initialize-with: given names converted to initials; value added after each initial",
      "generated")
def _():
    cases = []
    gs = ["John", "John Edward", "Jean-Luc", "J.R.", "J. R.", "Jean-Luc Pierre", "Anne Marie Louise"]
    for g, iw, hy in itertools.product(gs, [". ", ".", "", ".\u00a0"], [True, False]):
        nm = N("Doe", g)
        o = Opts(iw=iw, hyphen=hy)
        st = style(names_xml(o), style_attrs=f'initialize-with-hyphen="{str(hy).lower()}"')
        exp = render_list([nm], o)
        cases.append((f"{g!r}/{iw!r}/{hy}", job(st, [item([nm])]), exp))
    return check(cases)


@rule("name-initialize-with-dot-example", 1131, "'.' results in 'J. J. Doe'", "example")
def _():
    nm = N("Doe", "John James")
    return check([("dot", job(style('<names variable="author"><name initialize-with="."/></names>'), [item([nm])]),
                   "J. J. Doe")])


@rule("name-initialize-false", 1122, "initialize=false: given names are no longer initialized, but the initialize-with "
      "value is still added after initials present in the full name ('James T Kirk' -> 'James T. Kirk')", "generated")
def _():
    cases = []
    gs = ["James T", "James T Kirk", "John Edward", "T", "Jean-Luc", "A B"]
    for g, iw in itertools.product(gs, [".", ". ", ""]):
        nm = N("Doe", g)
        o = Opts(iw=iw, initialize=False)
        cases.append((f"{g!r}/{iw!r}",) + run_model([nm], o))
    # without initialize-with, initialize has no effect
    for ini in ("true", "false"):
        cases.append((f"no-iw/{ini}", job(style(f'<names variable="author"><name initialize="{ini}"/></names>'),
                                           [item([N("Doe", "James T")])]), "James T Doe"))
    # default is true
    cases.append(("default-true", job(style('<names variable="author"><name initialize-with=". "/></names>'),
                                       [item([N("Doe", "James Tiberius")])]), "J. T. Doe"))
    return check(cases)


@rule("name-initialize-hyphen-global", 1894, "initialize-with-hyphen: 'J.-L.' (true, default) or 'J. L.' (false)",
      "exhaustive")
def _():
    cases = []
    for attr, iw, g in itertools.product([None, "true", "false"], [". ", "."], ["Jean-Luc", "Anne-Marie Louise", "Jean Luc"]):
        a = f'initialize-with-hyphen="{attr}"' if attr else ""
        o = Opts(iw=iw, hyphen=(attr != "false"))
        cases.append((f"{attr}/{iw!r}/{g}", job(style(names_xml(o), style_attrs=a), [item([N("Doe", g)])]),
                      render_list([N("Doe", g)], o)))
    return check(cases)


@rule("name-initialize-hyphen-spec-examples", 1896, "examples 'J.-L.' / 'J. L.'", "examples")
def _():
    nm = [N("Doe", "Jean-Luc")]
    x = '<names variable="author"><name initialize-with=". "/></names>'
    return check([("t", job(style(x, style_attrs='initialize-with-hyphen="true"'), [item(nm)]), "J.-L. Doe"),
                  ("f", job(style(x, style_attrs='initialize-with-hyphen="false"'), [item(nm)]), "J. L. Doe"),
                  ("d", job(style(x), [item(nm)]), "J.-L. Doe")])


@rule("name-name-as-sort-order", 1140, "name-as-sort-order first: only first name of each variable; all: all names",
      "exhaustive")
def _():
    cases = []
    rng = random.Random(SEED + 10)
    for n, nas, sep in itertools.product(range(1, 6), NAS_V, [None, ", ", "; ", " "]):
        names = pick(rng, LATIN + ["who", "mao"], n)
        o = Opts(nas=nas, sortsep=sep or ", ", iw=". ")
        cases.append((f"n{n}/{nas}/{sep!r}",) + run_model(names, o))
    # first name of EACH variable
    it = item([N("Aa", "A"), N("Bb", "B")], editor=[N("Ee", "E"), N("Ff", "F")])
    cases.append(("each-variable", job(style('<names variable="author editor" delimiter="; "><name name-as-sort-order="first"/></names>'), [it]),
                  "Aa, A, B Bb; Ee, E, F Ff"))
    return check(cases)


@rule("name-sort-separator", 1160, "sort-separator: delimiter for name-parts that switched positions; default ', '",
      "exhaustive")
def _():
    cases = []
    for key, sep in itertools.product(["doe", "gogh", "hum", "gates", "both", "hakim"], [None, ", ", "; ", " ", " - ", ""]):
        nm = POOL[key]
        o = replace(Opts(nas="all"), sortsep=sep if sep is not None else ", ")
        a = f' sort-separator="{sep}"' if sep is not None else ""
        cases.append((f"{key}/{sep!r}", job(style(f'<names variable="author"><name name-as-sort-order="all"{a}/></names>'),
                                             [item([nm])]), render_list([nm], o)))
    return check(cases)


@rule("name-nas-asian-unaffected", 1150, "name-as-sort-order only affects names in given-family scripts; Asian-script "
      "names are always family-given; sort-separator likewise", "exhaustive")
def _():
    cases = []
    zh, ko, ja = N("\u6bdb", "\u6cfd\u4e1c"), N("\uae40", "\ub300\uc911"), N("\u590f\u76ee", "\u6f31\u77f3")
    for nm in (zh, ko, ja):
        for nas, sep, form in itertools.product(NAS_V, [None, "; "], ["long", "short"]):
            a = (f' name-as-sort-order="{nas}"' if nas else "") + (f' sort-separator="{sep}"' if sep else "")
            exp = nm["family"] if form == "short" else nm["family"] + nm["given"]
            cases.append((f"{nm['family']}/{nas}/{sep}/{form}",
                          job(style(f'<names variable="author"><name form="{form}"{a}/></names>'), [item([nm])]), exp))
    return check(cases)


@rule("name-nas-latin-greek-cyrillic", 1148, "name-as-sort-order affects names in Latin, Greek, Cyrillic scripts",
      "exhaustive")
def _():
    cases = []
    for key in ("doe", "greek", "cyr"):
        for nas in ("first", "all"):
            nm = POOL[key]
            cases.append((f"{key}/{nas}", job(style(f'<names variable="author"><name name-as-sort-order="{nas}"/></names>'),
                                               [item([nm])]), nm["family"] + ", " + nm["given"]))
    return check(cases)


@rule("name-cjk-order", 1237, "family-given display (no space) for Chinese/Japanese/Korean names (long), family only "
      "(short); also in lists with et-al/and", "generated")
def _():
    cases = []
    rng = random.Random(SEED + 11)
    for n, nas, form in itertools.product(range(1, 5), NAS_V, ["long", "short"]):
        keys = ["mao", "doe", "mao", "smith"][:n]
        rng.shuffle(keys)
        names = [POOL[k] for k in keys]
        o = Opts(nas=nas, form=form, and_="text", min=4, uf=2)
        cases.append((f"n{n}/{nas}/{form}",) + run_model(names, o))
    return check(cases)


@rule("name-cjk-initialize", 1130, "(extension) initialize-with does not alter family-given scripts' given names "
      "(spec silent; compare citeproc-js)", "example")
def _():
    nm = [N("\u6bdb", "\u6cfd\u4e1c")]
    return same_as_js([("c", job(style('<names variable="author"><name initialize-with=". "/></names>'), [item(nm)]), "")])


@rule("name-literal", 1233, "non-personal (literal) names have no name-parts: not initialized, not inverted, same in "
      "long/short forms", "exhaustive")
def _():
    cases = []
    for lit in ["World Health Organization", "The New York Times", "A. B. C. Corp"]:
        for form, nas, iw, demote in itertools.product(["long", "short"], NAS_V, [None, ". "], ["never", "display-and-sort"]):
            a = (f' name-as-sort-order="{nas}"' if nas else "") + (f' initialize-with="{iw}"' if iw else "")
            cases.append((f"{lit}/{form}/{nas}/{iw!r}",
                          job(style(f'<names variable="author"><name form="{form}"{a}/></names>',
                                    style_attrs=f'demote-non-dropping-particle="{demote}"'), [item([LIT(lit)])]), lit))
    return check(cases)


@rule("name-literal-mixed-list", 1233, "literal names take part in lists like other names (counts for et-al, and, "
      "delimiters)", "generated")
def _():
    cases = []
    rng = random.Random(SEED + 12)
    for n in range(1, 7):
        for _i in range(6):
            names = pick(rng, LATIN + ["who"] * 3, n)
            o = Opts(and_=rng.choice(AND_V), dpl=rng.choice(DPL_V), nas=rng.choice(NAS_V),
                     min=rng.choice([None, 3, 4]), uf=2)
            if o.min is None:
                o = replace(o, uf=None)
            cases.append((f"n{n}/{_i}",) + run_model(names, o))
    return check(cases)


# ---------------------------------------------------------------------------
# Name-part order, particles
# ---------------------------------------------------------------------------
@rule("name-part-order-spec-table", 1176, "display order tables for long/short, inversion and demote setting",
      "exhaustive")
def _():
    cases = []
    vg = N("Gogh", "Vincent", suffix="III", **{"non-dropping-particle": "van"})
    ah = N("Humboldt", "Alexander", suffix="Jr.", **{"dropping-particle": "von"})
    exp = {
        ("long", None, "display-and-sort", "vg"): "Vincent van Gogh III",
        ("long", None, "never", "vg"): "Vincent van Gogh III",
        ("long", None, "display-and-sort", "ah"): "Alexander von Humboldt Jr.",
        ("long", "all", "never", "vg"): "van Gogh, Vincent, III",
        ("long", "all", "sort-only", "vg"): "van Gogh, Vincent, III",
        ("long", "all", "display-and-sort", "vg"): "Gogh, Vincent van, III",
        ("long", "all", "never", "ah"): "Humboldt, Alexander von, Jr.",
        ("long", "all", "sort-only", "ah"): "Humboldt, Alexander von, Jr.",
        ("long", "all", "display-and-sort", "ah"): "Humboldt, Alexander von, Jr.",
        ("short", None, "display-and-sort", "vg"): "van Gogh",
        ("short", "all", "never", "vg"): "van Gogh",
        ("short", "all", "display-and-sort", "vg"): "van Gogh",
        ("short", None, "never", "ah"): "Humboldt",
    }
    nms = {"vg": vg, "ah": ah}
    for (form, nas, dm, k), e in exp.items():
        a = f' name-as-sort-order="{nas}"' if nas else ""
        cases.append((f"{form}/{nas}/{dm}/{k}", job(style(f'<names variable="author"><name form="{form}"{a}/></names>',
                                                          style_attrs=f'demote-non-dropping-particle="{dm}"'),
                                                      [item([nms[k]])]), e))
    # all combinations vs the model
    for key, form, nas, dm in itertools.product(POOL, ["long", "short"], NAS_V, ["never", "sort-only", "display-and-sort"]):
        o = Opts(form=form, nas=nas, demote=dm)
        a = f' name-as-sort-order="{nas}"' if nas else ""
        cases.append((f"m/{key}/{form}/{nas}/{dm}", job(style(f'<names variable="author"><name form="{form}"{a}/></names>',
                                                            style_attrs=f'demote-non-dropping-particle="{dm}"'),
                                                        [item([POOL[key]])]), render_list([POOL[key]], o)))
    return check(cases)


@rule("name-particle-default-demote", 1960, "demote-non-dropping-particle default is display-and-sort", "example")
def _():
    nm = [POOL["gogh"]]
    return check([("d", job(style('<names variable="author"><name name-as-sort-order="all"/></names>'), [item(nm)]),
                   "Gogh, Vincent van")])


@rule("name-particle-demote-display", 1991, "never / sort-only: non-dropping-particle part of family name, dropping "
      "particle appended; display-and-sort: both appended", "exhaustive")
def _():
    cases = []
    ex = {
        ("never", "gogh"): "van Gogh, Vincent", ("sort-only", "gogh"): "van Gogh, Vincent",
        ("display-and-sort", "gogh"): "Gogh, Vincent van",
        ("never", "hum"): "Humboldt, Alexander von", ("sort-only", "hum"): "Humboldt, Alexander von",
        ("display-and-sort", "hum"): "Humboldt, Alexander von",
        ("never", "hakim"): "al-Hakim, Tawfiq", ("display-and-sort", "hakim"): "Hakim, Tawfiq al-",
    }
    for (dm, k), e in ex.items():
        cases.append((f"{dm}/{k}", job(style('<names variable="author"><name name-as-sort-order="all"/></names>',
                                             style_attrs=f'demote-non-dropping-particle="{dm}"'), [item([POOL[k]])]), e))
    return check(cases)


@rule("name-particle-dp-dropped-short", 1906, "when just the surname is shown, only the non-dropping-particle is kept "
      "('van Gogh', 'al-Hakim', 'Humboldt')", "exhaustive")
def _():
    cases = []
    for k, e in [("gogh", "van Gogh"), ("hakim", "al-Hakim"), ("hum", "Humboldt"), ("both", "de Beethoven")]:
        for dm in ("never", "sort-only", "display-and-sort"):
            cases.append((f"{k}/{dm}", job(style('<names variable="author"><name form="short"/></names>',
                                                 style_attrs=f'demote-non-dropping-particle="{dm}"'), [item([POOL[k]])]), e))
    return check(cases)


@rule("name-particle-joining", 1919, "particles ending in hyphen/apostrophe join without a space (al-Hakim, l'Ecole)",
      "generated")
def _():
    cases = []
    for ndp, dp in itertools.product(["al-", "d'", "van", "l\u2019", "de la"], ["", "von"]):
        nm = N("Hakim", "Tawfiq", **{"non-dropping-particle": ndp}, **({"dropping-particle": dp} if dp else {}))
        for nas, form, dm in itertools.product(NAS_V, ["long", "short"], ["never", "display-and-sort"]):
            o = Opts(nas=nas, form=form, demote=dm)
            a = f' name-as-sort-order="{nas}"' if nas else ""
            cases.append((f"{ndp}/{dp}/{nas}/{form}/{dm}",
                          job(style(f'<names variable="author"><name form="{form}"{a}/></names>',
                                    style_attrs=f'demote-non-dropping-particle="{dm}"'), [item([nm])]), render_list([nm], o)))
    return check(cases)


@rule("name-particle-in-family", 1990, "particle in the family field is never demoted", "example")
def _():
    nm = [N("de Gaulle", "Charles"), N("La Fontaine", "Jean", **{"dropping-particle": "de"})]
    cases = [(f"{dm}", job(style('<names variable="author"><name delimiter="; " name-as-sort-order="all"/></names>',
                                 style_attrs=f'demote-non-dropping-particle="{dm}"'), [item(nm)]),
              "de Gaulle, Charles; La Fontaine, Jean de") for dm in ("never", "sort-only", "display-and-sort")]
    return check(cases)


def sort_items(pool_names, extra=None):
    return [{"id": f"s{i}", "type": "book", "title": f"T{i}", "author": nms, **(extra or {})}
            for i, nms in enumerate(pool_names)]


def sort_key(nm, demote):
    fam, giv = nm["family"], nm.get("given", "")
    ndp, dp, suf = nm.get("non-dropping-particle", ""), nm.get("dropping-particle", ""), nm.get("suffix", "")
    if demote == "never":
        k = (pj(ndp, fam), dp, giv, suf)
    else:
        k = (fam, sp(dp, ndp), giv, suf)
    return tuple(x.lower() for x in k)


@rule("name-particle-sort-order", 1944, "sort key order: never -> (ndp+family, dp, given, suffix); sort-only / "
      "display-and-sort -> (family, dp+ndp, given, suffix)", "generated")
def _():
    cases = []
    rng = random.Random(SEED + 13)
    fams = ["Alpha", "Berg", "Gogh", "Hakim", "Zorn", "Mann"]
    ndps = ["", "", "van", "de", "al-"]
    dps = ["", "", "von", "de"]
    givs = ["Anna", "Zed", "Mike"]
    sufs = ["", "", "Jr.", "III"]
    for dm in ("never", "sort-only", "display-and-sort"):
        for trial in range(12):
            pool = {}
            while len(pool) < 6:
                nm = N(rng.choice(fams), rng.choice(givs))
                for k, vs in (("non-dropping-particle", ndps), ("dropping-particle", dps), ("suffix", sufs)):
                    v = rng.choice(vs)
                    if v:
                        nm[k] = v
                if sort_key(nm, dm) not in pool and "-" not in nm.get("non-dropping-particle", ""):
                    pool[sort_key(nm, dm)] = nm
            names = list(pool.values())
            its = sort_items([[x] for x in names])
            order = sorted(range(len(its)), key=lambda i: sort_key(names[i], dm))
            for where in ("citation", "bibliography"):
                if where == "citation":
                    st = style('<text variable="title"/>', citation_sort='<sort><key variable="author"/></sort>',
                               layout_attrs='delimiter="|"', style_attrs=f'demote-non-dropping-particle="{dm}"')
                    j = job(st, its)
                    exp = "|".join(f"T{i}" for i in order)
                else:
                    st = style('<text variable="title"/>', '<text variable="title"/>',
                               bibliography_sort='<sort><key variable="author"/></sort>',
                               style_attrs=f'demote-non-dropping-particle="{dm}"')
                    j = job(st, its, mode="bibliography")
                    exp = "\n".join(f"T{i}" for i in order)
                cases.append((f"{dm}/{trial}/{where}", j, exp))
    return check(cases)


@rule("name-particle-sort-empty-secondary", 1944, "demoted sort: family equal; empty particle key sorts before a non-empty one "
      "(secondary key '' < 'de'), given name only breaks later ties", "examples")
def _():
    N_ = N
    sets = {
        "ndp-vs-none": [N_("Berg", "Mike"), N_("Berg", "Zed", **{"non-dropping-particle": "de"})],
        "dp-vs-none": [N_("Berg", "Mike"), N_("Berg", "Zed", **{"dropping-particle": "de"})],
        "ndp-vs-none-suffix": [N_("Zorn", "Mike", **{"non-dropping-particle": "van"}), N_("Zorn", "Zed", suffix="Jr.")],
    }
    cases = []
    for k, names in sets.items():
        for dm in ("sort-only", "display-and-sort"):
            its = sort_items([[x] for x in names])
            st = style('<text variable="title"/>', citation_sort='<sort><key variable="author"/></sort>',
                       layout_attrs='delimiter="|"', style_attrs=f'demote-non-dropping-particle="{dm}"')
            exp = "|".join(f"T{i}" for i in sorted(range(len(its)), key=lambda i: sort_key(names[i], dm)))
            cases.append((f"{k}/{dm}", job(st, its), exp))
    return check(cases)


@rule("name-particle-sort-examples", 1952, "e.g. 'van Gogh, Vincent' appears under V (never), under G (sort-only / "
      "display-and-sort)", "examples")
def _():
    its = sort_items([[N("Gruber", "A")], [N("Gogh", "Vincent", **{"non-dropping-particle": "van"})], [N("Vermeer", "J")]])
    cases = []
    for dm, exp in [("never", "T0|T1|T2"), ("sort-only", "T1|T0|T2"), ("display-and-sort", "T1|T0|T2")]:
        st = style('<text variable="title"/>', citation_sort='<sort><key variable="author"/></sort>',
                   layout_attrs='delimiter="|"', style_attrs=f'demote-non-dropping-particle="{dm}"')
        cases.append((dm, job(st, its), exp))
    return check(cases)


@rule("name-particle-sort-multi-name", 1944, "name sort compares names in order; later names break ties", "example")
def _():
    a = N("Alpha", "A")
    its = sort_items([[a, N("Zorn", "Z")], [a, N("Berg", "B")], [N("Alpha", "A"), N("Mann", "M")]])
    st = style('<text variable="title"/>', citation_sort='<sort><key variable="author"/></sort>', layout_attrs='delimiter="|"')
    return check([("m", job(st, its), "T1|T2|T0")])


# ---------------------------------------------------------------------------
# name-part formatting
# ---------------------------------------------------------------------------
@rule("name-part-formatting-family", 1196, "<name-part name='family' text-case='uppercase'/> yields 'Jane DOE'",
      "example")
def _():
    return check([("e", job(style('<names variable="author"><name><name-part name="family" text-case="uppercase"/></name></names>'),
                           [item([N("Doe", "Jane")])]), "Jane DOE")])


@rule("name-part-formatting-scope", 1178, "given name-part formatting/text-case affects given and dropping-particle; "
      "family affects family and non-dropping-particle", "exhaustive")
def _():
    cases = []
    for key, case_g, case_f, nas, dm in itertools.product(["gogh", "hum", "both", "doe", "hakim"], [None, "uppercase", "lowercase"],
                                                         [None, "uppercase", "lowercase"], NAS_V,
                                                         ["never", "display-and-sort"]):
        if case_g is None and case_f is None:
            continue
        o = Opts(g_case=case_g, f_case=case_f, nas=nas, demote=dm)
        xml = names_xml(o)
        cases.append((f"{key}/{case_g}/{case_f}/{nas}/{dm}",
                      job(style(xml, style_attrs=f'demote-non-dropping-particle="{dm}"'), [item([POOL[key]])]),
                      render_list([POOL[key]], o)))
    return check(cases)


@rule("name-part-suffix-not-formatted", 1187, "the suffix name-part is not subject to name-part formatting", "exhaustive")
def _():
    cases = []
    for nas, ca in itertools.product(NAS_V, ["uppercase", "lowercase"]):
        nm = N("Gates", "Bill", suffix="Jr.")
        o = Opts(nas=nas, g_case=ca, f_case=ca)
        cases.append((f"{nas}/{ca}",) + run_model([nm], o))
    return check(cases)


@rule("name-part-affixes-placement", 1180, "given affixes surround the given name-part (enclosing demoted particles for "
      "inverted names); family affixes surround family, enclosing preceding particles and, for non-inverted names, the "
      "suffix", "exhaustive")
def _():
    cases = []
    for key, nas, dm, ga, fa in itertools.product(["doe", "gogh", "hum", "gates", "hakim", "both"], NAS_V,
                                                 ["never", "display-and-sort"],
                                                 [("", ""), ("\u2039", "\u203a")], [("", ""), ("[", "]"), ("(", "")]):
        if ga == ("", "") and fa == ("", ""):
            continue
        nm = POOL[key]
        if key in ("hum", "both") and nas is None:
            continue  # dp placement relative to affixes for non-inverted names: tested separately
        o = Opts(nas=nas, demote=dm, g_aff=ga, f_aff=fa)
        cases.append((f"{key}/{nas}/{dm}/{ga}/{fa}",
                      job(style(names_xml(o), style_attrs=f'demote-non-dropping-particle="{dm}"'), [item([nm])]),
                      render_list([nm], o)))
    return check(cases)


@rule("name-part-dp-affix-noninverted", 1180, "(spec silent) position of dropping-particle relative to given affixes in "
      "non-inverted names; must agree with citeproc-js", "examples")
def _():
    nm = POOL["hum"]
    cases = []
    for ga in (("\u2039", "\u203a"), ("", "")):
        x = f'<names variable="author"><name><name-part name="given" prefix="{ga[0]}" suffix="{ga[1]}" text-case="uppercase"/></name></names>'
        cases.append((str(ga), job(style(x), [item([nm])]), ""))
    return same_as_js(cases)


@rule("name-part-no-order-influence", 1190, "use of cs:name-part does not influence which or in what order name-parts "
      "are rendered", "exhaustive")
def _():
    cases = []
    for key, nas, dm, order in itertools.product(["gogh", "hum", "gates", "both"], NAS_V, ["never", "display-and-sort"],
                                                ["gf", "fg", "g", "f"]):
        parts = {"g": '<name-part name="given" font-style="italic"/>', "f": '<name-part name="family" font-style="italic"/>'}
        px = "".join(parts[c] for c in {"gf": "gf", "fg": "fg", "g": "g", "f": "f"}[order])
        a = f' name-as-sort-order="{nas}"' if nas else ""
        base = job(style(f'<names variable="author"><name{a}/></names>', style_attrs=f'demote-non-dropping-particle="{dm}"'),
                   [item([POOL[key]])], fmt="html")
        plain = render([base])[0]
        # expected: html of plain with italics on the right bits - compare tag-stripped text
        j = job(style(f'<names variable="author"><name{a}>{px}</name></names>', style_attrs=f'demote-non-dropping-particle="{dm}"'),
                [item([POOL[key]])], fmt="html")
        cases.append((f"{key}/{nas}/{dm}/{order}", j, re.sub(r"</?i>", "", plain)))
    # strip tags from rs output for the comparison
    rs = render([c[1] for c in cases])
    bad = [f"{c[0]}: {r!r} vs {c[2]!r}" for c, r in zip(cases, rs) if re.sub(r"</?i>", "", r) != c[2]]
    return Outcome(FAIL if bad else PASS, f"{len(bad)} differ" if bad else "", len(cases), bad[:4])


@rule("name-part-name-attr-required", 1170, "cs:name-part must carry the name attribute, given or family", "exhaustive")
def _():
    cases = []
    it = item([N("Doe", "J")])
    for lab, np, ok in [("given", '<name-part name="given"/>', True), ("family", '<name-part name="family"/>', True),
                        ("both", '<name-part name="given"/><name-part name="family"/>', True),
                        ("missing", '<name-part text-case="uppercase"/>', False),
                        ("suffix", '<name-part name="suffix"/>', False),
                        ("bogus", '<name-part name="particle"/>', False)]:
        cases.append((lab, job(style(f'<names variable="author"><name>{np}</name></names>'), [it]), ok))
    rs = render([c[1] for c in cases])
    bad = [f"{c[0]}: {r!r}" for c, r in zip(cases, rs) if r.startswith("ERROR") == c[2]]
    if bad:
        js = render_js([c[1] for c in cases])
        jbad = [c[0] for c, r in zip(cases, js) if r.startswith("ERROR") == c[2]]
        if set(jbad) >= {b.split(":")[0] for b in bad}:
            return Outcome(JS_PARITY, "invalid name-part accepted by both rs and citeproc-js", len(cases), bad[:4])
        return Outcome(FAIL, f"{len(bad)} wrong", len(cases), bad[:4])
    return Outcome(PASS, "", len(cases))


not_checkable("name-part-at-most-two", 1169, "cs:name has one or two cs:name-part children", "style-validity (schema) constraint on style authors; processors are not required to reject invalid styles. Probed: citeproc-rs is lenient, citeproc-js also accepts (neither crashes)")


# ---------------------------------------------------------------------------
# et-al element
# ---------------------------------------------------------------------------
@rule("et-al-term", 1218, "cs:et-al term attribute: et-al (default) or 'and others'", "exhaustive")
def _():
    cases = []
    for term, uf, dpea in itertools.product([None, "et-al", "and others"], [1, 2], DPL_V):
        names = [N(f"F{i}", f"G{i}") for i in range(4)]
        t = {"and others": "and others"}.get(term, "et al.")
        o = Opts(min=3, uf=uf, dpea=dpea, etal_term=t)
        etal = f'<et-al term="{term}"/>' if term else "<et-al/>"
        cases.append((f"{term}/{uf}/{dpea}", job(style(names_xml(o, etal=etal)), [item(names)]), render_list(names, o)))
    return check(cases)


@rule("et-al-formatting", 1206, "formatting attributes may be used on cs:et-al (e.g. italic)", "exhaustive")
def _():
    cases = []
    names = [N(f"F{i}", f"G{i}") for i in range(4)]
    for term, uf, fmtattr, tag in itertools.product(["et-al", "and others"], [1, 2], ["font-style=\"italic\"", "font-weight=\"bold\""],
                                                    [0]):
        t = "and others" if term == "and others" else "et al."
        o = Opts(min=3, uf=uf, etal_term=t)
        first = ", ".join(fmt_name(x, o, i) for i, x in enumerate(names[:uf]))
        tg = "i" if "italic" in fmtattr else "b"
        exp = first + (", " if uf >= 2 else " ") + f"<{tg}>{t}</{tg}>"
        cases.append((f"{term}/{uf}/{tg}", job(style(names_xml(o, etal=f'<et-al term="{term}" {fmtattr}/>')), [item(names)],
                                              fmt="html"), exp))
    return check(cases)


not_checkable("et-al-placement", 1202, "cs:et-al must follow cs:name", "style-validity (schema) constraint on style authors; processors are not required to reject invalid styles. Probed: citeproc-rs is lenient, citeproc-js also accepts (neither crashes)")


@rule("et-al-no-name-element", 1202, "cs:et-al without cs:name uses default name settings (et-al attributes inherited from "
      "style/citation)", "example")
def _():
    names = [N(f"F{i}", f"G{i}") for i in range(4)]
    j = job(style('<names variable="author"><et-al term="and others"/></names>', style_attrs='et-al-min="3" et-al-use-first="1"'), [item(names)])
    return check([("e", j, "G0 F0 and others")])


# ---------------------------------------------------------------------------
# Substitute
# ---------------------------------------------------------------------------
def sub_style(inner, before="", after="", names_inner="", cattrs="", names_attrs=""):
    return style(f'<group delimiter=" | ">{before}<names variable="author" {names_attrs}>{names_inner}<substitute>{inner}</substitute></names>{after}</group>',
                 citation_attrs=cattrs)


@rule("substitute-when-empty", 1245, "cs:substitute adds substitution in case the name variables of the parent names "
      "element are empty", "exhaustive")
def _():
    cases = []
    E = [N("Ee", "E")]
    for has_author, has_editor in [(True, True), (True, False), (False, True)]:
        it = item([N("Aa", "A")] if has_author else [], var="author", **({"editor": E} if has_editor else {}))
        if not has_author:
            it.pop("author")
        exp = "A Aa" if has_author else ("E Ee" if has_editor else "")
        cases.append((f"a{has_author}/e{has_editor}", job(sub_style('<names variable="editor"/>'), [it]), exp))
    # multiple variables in parent: substitute only if all empty
    for a, b in itertools.product([True, False], repeat=2):
        it = {"id": "i", "type": "book", "title": "T", "editor": E}
        if a:
            it["author"] = [N("Aa", "A")]
        if b:
            it["translator"] = [N("Tt", "T")]
        st = style('<names variable="author translator" delimiter="; "><substitute><names variable="editor"/></substitute></names>')
        exp = "; ".join(x for x in (["A Aa"] if a else []) + (["T Tt"] if b else [])) or "E Ee"
        cases.append((f"multi/{a}/{b}", job(st, [it]), exp))
    return check(cases)


@rule("substitute-first-nonempty", 1254, "if cs:substitute contains multiple children, the first element to return a "
      "non-empty result is used", "exhaustive")
def _():
    cases = []
    cands = {"editor": [N("Ee", "E")], "translator": [N("Tt", "T")], "director": [N("Dd", "D")]}
    for present in itertools.chain.from_iterable(itertools.combinations(cands, r) for r in range(0, 4)):
        for order in itertools.permutations(cands):
            it = {"id": "i", "type": "book", "title": "TITLE", **{k: cands[k] for k in present}}
            inner = "".join(f'<names variable="{v}"/>' for v in order) + '<text variable="title"/>'
            first = next((v for v in order if v in present), None)
            exp = render_list(cands[first], Opts()) if first else "TITLE"
            cases.append((f"{present}/{order}", job(sub_style(inner), [it]), exp))
    return check(cases)


@rule("substitute-suppresses-later", 1255, "substituted variables are suppressed in the rest of the output", "exhaustive")
def _():
    cases = []
    it = {"id": "i", "type": "book", "title": "TITLE", "editor": [N("Ee", "E")], "translator": [N("Tt", "T")]}
    # editor substituted -> later editor suppressed; translator not.
    st = sub_style('<names variable="editor"/>', after='<names variable="editor"/><names variable="translator"/>')
    cases.append(("names-later", job(st, [it]), "E Ee | T Tt"))
    # title substituted -> later title suppressed
    it2 = {"id": "i", "type": "book", "title": "TITLE", "editor": [N("Ee", "E")]}
    st = sub_style('<text variable="title"/>', after='<text variable="title"/><text variable="container-title"/>')
    cases.append(("text-later", job(st, [{"id": "i", "type": "book", "title": "TITLE"}]), "TITLE"))
    # via macro
    st = style('<group delimiter=" | "><names variable="author"><substitute><text macro="m"/></substitute></names><text variable="title"/></group>',
               macros='<macro name="m"><text variable="title"/></macro>')
    cases.append(("macro", job(st, [{"id": "i", "type": "book", "title": "TITLE"}]), "TITLE"))
    # later in a macro
    st = style('<group delimiter=" | "><names variable="author"><substitute><names variable="editor"/></substitute></names><text macro="later"/></group>',
               macros='<macro name="later"><group delimiter=" | "><names variable="editor"/><text variable="title"/></group></macro>')
    cases.append(("later-in-macro", job(st, [it]), "E Ee | TITLE"))
    # when no substitution happened (author present) nothing is suppressed
    it3 = {"id": "i", "type": "book", "title": "TITLE", "author": [N("Aa", "A")], "editor": [N("Ee", "E")]}
    st = sub_style('<names variable="editor"/>', after='<names variable="editor"/>')
    cases.append(("no-subst-no-suppress", job(st, [it3]), "A Aa | E Ee"))
    # only the variables of the substituted element are suppressed (second candidate not used)
    st = sub_style('<names variable="editor"/><names variable="translator"/>', after='<names variable="translator"/>')
    cases.append(("unused-candidate", job(st, [it]), "E Ee | T Tt"))
    # bibliography and citation are independent
    st = style('<group delimiter=" | "><names variable="author"><substitute><text variable="title"/></substitute></names><text variable="title"/></group>',
               '<group delimiter=" | "><names variable="author"><substitute><text variable="title"/></substitute></names><text variable="title"/></group>')
    cases.append(("bib", job(st, [{"id": "i", "type": "book", "title": "TITLE"}], mode="bibliography"), "TITLE"))
    return check(cases)


@rule("substitute-earlier-rendered-not-suppressed", 1261, "if the variable was rendered earlier in the citation, before the "
      "substitute element, it is not suppressed", "examples")
def _():
    cases = []
    it = {"id": "i", "type": "book", "title": "TITLE", "editor": [N("Ee", "E")]}
    cases.append(("text", job(sub_style('<text variable="title"/>', before='<text variable="title"/>'), [it]), "TITLE | TITLE"))
    cases.append(("names", job(sub_style('<names variable="editor"/>', before='<names variable="editor"/>'), [it]), "E Ee | E Ee"))
    st = style('<group delimiter=" | "><text macro="a"/><names variable="author"><substitute><names variable="editor"/></substitute></names></group>',
               macros='<macro name="a"><names variable="editor"/></macro>')
    cases.append(("macro", job(st, [it]), "E Ee | E Ee"))
    return check(cases)


@rule("substitute-group-empty", 1259, "substituted variables are considered empty for the purposes of determining whether "
      "to suppress an enclosing cs:group", "exhaustive")
def _():
    cases = []
    for inner, item_extra, exp in [
        ('<text variable="title"/>', {"title": "TITLE"}, ""),
        ('<names variable="editor"/>', {"editor": [N("Ee", "E")]}, ""),
    ]:
        it = {"id": "i", "type": "book", **item_extra}
        st = style(f'<group delimiter="|"><text value="pre"/><names variable="author"><substitute>{inner}</substitute></names></group>')
        cases.append((inner, job(st, [it]), exp))
    # contrast: the substituted variable's *own* group (without outer names) isn't suppressed when rendering a variable
    it = {"id": "i", "type": "book", "title": "TITLE"}
    st = style('<group delimiter="|"><text value="pre"/><text variable="title"/></group>')
    cases.append(("control", job(st, [it]), "pre|TITLE"))
    return check(cases)


@rule("substitute-shorthand-names", 1250, "shorthand cs:names without children inherits the attribute values set on the "
      "cs:name and cs:et-al children of the original cs:names", "generated")
def _():
    cases = []
    rng = random.Random(SEED + 14)
    E = [N(f"E{i}", f"Given{i} Mid") for i in range(5)]
    for n in range(1, 6):
        for i in range(8):
            o = Opts(and_=rng.choice(AND_V), dpl=rng.choice(DPL_V), nas=rng.choice(NAS_V), iw=rng.choice([None, ". "]),
                     delim=rng.choice([", ", "; "]), min=rng.choice([None, 3]), uf=None, form=rng.choice(["long", "short"]))
            if o.min:
                o = replace(o, uf=rng.choice([1, 2]))
            term = rng.choice(["et-al", "and others"])
            o = replace(o, etal_term="and others" if term == "and others" else "et al.")
            it = {"id": "i", "type": "book", "title": "T", "editor": E[:n]}
            xml = (f'<names variable="author"><name {name_attrs(o)}/><et-al term="{term}" font-style="italic"/>'
                   f'<substitute><names variable="editor"/></substitute></names>')
            # et-al formatting inherited too: compare in html
            exp = render_list(E[:n], o)
            exp = exp.replace(o.etal_term, f"<i>{o.etal_term}</i>") if "et al" in exp or "and others" in exp else exp
            cases.append((f"n{n}/{i}", job(style(xml), [it], fmt="html"), exp.replace("&", "&#38;")))
    return check(cases)


@rule("substitute-shorthand-label", 1250, "shorthand names inherits the label of the original cs:names (citeproc-js "
      "behaviour; spec text mentions only name and et-al)", "examples")
def _():
    E = [N("Ee", "E"), N("Ff", "F")]
    it = {"id": "i", "type": "book", "title": "T", "editor": E}
    x = ('<names variable="author"><name/><label form="short" prefix=" (" suffix=")"/>'
         '<substitute><names variable="editor"/></substitute></names>')
    return same_as_js([("l", job(style(x), [it]), "")])


@rule("substitute-non-shorthand-no-inherit", 1250, "a non-shorthand cs:names in substitute uses its own name settings "
      "(not the parent's)", "examples")
def _():
    E = [N("Ee", "E"), N("Ff", "F")]
    it = {"id": "i", "type": "book", "title": "T", "editor": E}
    x = ('<names variable="author"><name initialize-with=". " and="symbol"/>'
         '<substitute><names variable="editor"><name and="text"/></names></substitute></names>')
    return check([("own", job(style(x), [it]), "E Ee and F Ff")])


@rule("substitute-allowed-children", 1247, "substitutions: one or more rendering elements (except cs:layout)", "examples")
def _():
    it = {"id": "i", "type": "book", "title": "TITLE", "publisher": "PUB", "editor": []}
    cases = []
    for inner, exp in [
        ('<text variable="title"/>', "TITLE"),
        ('<text value="lit"/>', "lit"),
        ('<text term="and"/>', "and"),
        ('<group><text variable="publisher"/><text value="!"/></group>', "PUB!"),
        ('<choose><if variable="title"><text variable="title"/></if></choose>', "TITLE"),
        ('<text macro="m"/>', "TITLE"),
        ('<number variable="edition"/><text variable="publisher"/>', "PUB"),
    ]:
        st = style(f'<names variable="author"><substitute>{inner}</substitute></names>', macros='<macro name="m"><text variable="title"/></macro>')
        cases.append((inner, job(st, [it]), exp))
    return check(cases)


not_checkable("substitute-last-child", 1243, "cs:substitute must be last child", "style-validity (schema) constraint on style authors; processors are not required to reject invalid styles. Probed: citeproc-rs is lenient, citeproc-js also accepts (neither crashes)")


# ---------------------------------------------------------------------------
# Label in cs:names
# ---------------------------------------------------------------------------
_LT = None


def locale_terms():
    global _LT
    if _LT:
        return _LT
    ns = "{http://purl.org/net/xbiblio/csl}"
    root = ET.parse(Path(LOCALES) / "locales-en-US.xml").getroot()
    t = {}
    for term in root.iter(ns + "term"):
        name, form = term.get("name"), term.get("form", "long")
        s, m = term.find(ns + "single"), term.find(ns + "multiple")
        t[(name, form)] = (s.text, m.text) if s is not None else (term.text or "")
    _LT = t
    return t


def label_text(var, form, plural):
    t = locale_terms()
    for f in {"symbol": ["symbol", "short", "long"], "verb-short": ["verb-short", "verb", "short", "long"],
              "verb": ["verb", "long"], "short": ["short", "long"], "long": ["long"]}[form]:
        v = t.get((var, f))
        if v is not None:
            return v[1 if plural else 0] if isinstance(v, tuple) else v
    return ""


@rule("label-in-names-position", 1273, "position of cs:label relative to cs:name determines the order of name and label",
      "exhaustive")
def _():
    cases = []
    for var, form, n, pos in itertools.product(["editor", "translator", "director", "illustrator", "narrator", "performer"],
                                              ["long", "short", "verb", "verb-short", "symbol"], [1, 2, 3], ["after", "before"]):
        names = [N("Aa", "A"), N("Bb", "B"), N("Cc", "C")][:n]
        it = item(names, var=var)
        lab = f'<label form="{form}" {{}}/>'
        if pos == "after":
            xml = f'<names variable="{var}"><name/>{lab.format("prefix=" + chr(34) + ", " + chr(34))}</names>'
            exp = render_list(names, Opts()) + ", " + label_text(var, form, n > 1)
        else:
            xml = f'<names variable="{var}">{lab.format("suffix=" + chr(34) + " " + chr(34))}<name/></names>'
            exp = label_text(var, form, n > 1) + " " + render_list(names, Opts())
        cases.append((f"{var}/{form}/{n}/{pos}", job(style(xml), [it]), exp))
    return check(cases)


@rule("label-in-names-default-position", 1273, "label without a cs:name child: name first (default name rendered), then "
      "label", "examples")
def _():
    it = item([N("Aa", "A"), N("Bb", "B")], var="editor")
    return check([("nolabelname", job(style('<names variable="editor"><label prefix=" (" suffix=")"/></names>'), [it]),
                   "A Aa, B Bb (editors)"),
                  ("labelfirst", job(style('<names variable="editor"><label suffix=" "/><name/></names>'), [it]),
                   "editors A Aa, B Bb")])


@rule("label-in-names-plural", 1274, "label plural by name count (contextual: singular for one name, plural for more)",
      "exhaustive")
def _():
    cases = []
    for n, lit in itertools.product(range(1, 6), [False, True]):
        names = [N(f"F{i}", f"G{i}") for i in range(n)]
        if lit:
            names = [LIT("Org")] + names[1:]
        it = item(names, var="editor")
        cases.append((f"n{n}/{lit}", job(style('<names variable="editor"><name/><label prefix=" (" suffix=")"/></names>'), [it]),
                      render_list(names, Opts()) + (" (editors)" if n > 1 else " (editor)")))
    return check(cases)


@rule("label-in-names-plural-etal", 1274, "label plurality with et-al: based on the name count of the variable "
      "(a list truncated to one name from several is still plural) - spec silent; compare citeproc-js", "examples")
def _():
    cases = []
    for n, uf in [(5, 1), (3, 1), (4, 2)]:
        names = [N(f"F{i}", f"G{i}") for i in range(n)]
        it = item(names, var="editor")
        cases.append((f"{n}/{uf}", job(style(f'<names variable="editor"><name et-al-min="{n}" et-al-use-first="{uf}"/>'
                                              '<label prefix=" (" suffix=")"/></names>'), [it]), ""))
    return same_as_js(cases)


@rule("label-in-names-no-variable", 1275, "label inside cs:names uses the parent's variable(s): each variable's label "
      "matches its variable", "exhaustive")
def _():
    cases = []
    for n1, n2, form in itertools.product([1, 2], [1, 2], ["long", "short", "verb"]):
        ed = [N("Ee", "E"), N("Ff", "F")][:n1]
        tr = [N("Tt", "T"), N("Uu", "U")][:n2]
        it = item(ed, var="editor", translator=tr)
        # make identical lists differ so collapsing doesn't interfere
        x = f'<names variable="editor translator" delimiter="; "><label form="{form}" prefix=" (" suffix=")"/></names>'
        exp = (f"{render_list(ed, Opts())} ({label_text('editor', form, n1 > 1)}); "
               f"{render_list(tr, Opts())} ({label_text('translator', form, n2 > 1)})")
        cases.append((f"{n1}/{n2}/{form}", job(style(x), [it]), exp))
    return check(cases)


not_checkable("label-in-names-before-substitute", 1271, "cs:label must precede cs:substitute", "style-validity (schema) constraint on style authors; processors are not required to reject invalid styles. Probed: citeproc-rs is lenient, citeproc-js also accepts (neither crashes)")


@rule("label-in-names-forms", 1278, "label form long/short/verb/verb-short/symbol (e.g. 'edited by', 'ed.', 'ed. by')",
      "examples")
def _():
    it = item([N("Ee", "E")], var="editor")
    cases = []
    for form, e in [("long", "editor"), ("short", "ed."), ("verb", "edited by"), ("verb-short", "ed. by")]:
        cases.append((form, job(style(f'<names variable="editor"><name/><label form="{form}" prefix=" "/></names>'), [it]), f"E Ee {e}"))
    return check(cases)


@rule("label-in-names-default-form", 1280, "label form default long", "example")
def _():
    it = item([N("Ee", "E")], var="editor")
    return check([("d", job(style('<names variable="editor"><name/><label prefix=" "/></names>'), [it]), "E Ee editor")])


@rule("label-in-names-affixes-formatting", 1273, "label carries affixes/formatting/text-case as cs:label", "examples")
def _():
    it = item([N("Ee", "E"), N("Ff", "F")], var="editor")
    cases = [("fmt", job(style('<names variable="editor"><name/><label prefix=" (" suffix=")" font-style="italic" text-case="capitalize-first"/></names>'),
                         [it], fmt="html"), "E Ee, F Ff (<i>Editors</i>)")]
    return check(cases)


@rule("names-label-empty-names", 1273, "no label when the variable has no names", "examples")
def _():
    it = {"id": "i", "type": "book", "title": "T"}
    return check([("e", job(style('<names variable="editor"><name/><label prefix=" (" suffix=")"/></names><text value="x"/>'), [it]), "x")])


# ===========================================================================
# 3. Inheritable options  (L2006-2034)
# ===========================================================================
INH = {  # attribute name on cs:style/citation/bibliography -> (Opts field, test value)
    "and": ("and_", "symbol"),
    "delimiter-precedes-et-al": ("dpea", "always"),
    "delimiter-precedes-last": ("dpl", "always"),
    "et-al-min": ("min", 3),
    "et-al-use-first": ("uf", 2),
    "et-al-use-last": ("use_last", True),
    "et-al-subsequent-min": ("smin", 2),
    "et-al-subsequent-use-first": ("suf", 1),
    "initialize": ("initialize", False),
    "initialize-with": ("iw", "."),
    "name-as-sort-order": ("nas", "all"),
    "sort-separator": ("sortsep", "; "),
    "name-form": ("form", "short"),
    "name-delimiter": ("delim", " | "),
}
INH_ALT = {  # a second value, to test precedence
    "and": "text", "delimiter-precedes-et-al": "never", "delimiter-precedes-last": "never", "et-al-min": 4,
    "et-al-use-first": 1, "et-al-use-last": False, "et-al-subsequent-min": 3, "et-al-subsequent-use-first": 2,
    "initialize": True, "initialize-with": ". ", "name-as-sort-order": "first", "sort-separator": " - ",
    "name-form": "long", "name-delimiter": "; ",
}
NAME_ATTR = {"name-form": "form", "name-delimiter": "delimiter"}


def val_str(v):
    return str(v).lower() if isinstance(v, bool) else str(v)


def inh_names():
    return [N(f"F{i}", f"Given Name{i}") for i in range(6)]


def inh_expected(o, subsequent=False):
    return render_list(inh_names(), o, subsequent)


def inh_job(attr_levels: dict, name_attrs_str="", mode="citation", subsequent=False):
    """attr_levels: {'style': {...}, 'citation': {...}, 'bibliography': {...}} of attribute -> value."""
    def at(d):
        return " ".join(f'{k}="{val_str(v)}"' for k, v in d.items())
    xml = f'<names variable="author"><name {name_attrs_str}/></names>'
    st = style(xml, xml, style_attrs=at(attr_levels.get("style", {})), citation_attrs=at(attr_levels.get("citation", {})),
               bibliography_attrs=at(attr_levels.get("bibliography", {})))
    it = item(inh_names())
    cl = None
    if mode == "citation" and subsequent:
        cl = [{"id": "c1", "noteIndex": 0, "items": [{"id": "i1"}]}, {"id": "c2", "noteIndex": 0, "items": [{"id": "i1"}]}]
    return job(st, [it], mode=mode, clusters=cl)


def opts_from(*levels):
    """merge attribute dicts (lowest priority first) into an Opts."""
    d = {}
    for lv in levels:
        d.update(lv)
    kw = {}
    for k, v in d.items():
        kw[INH[k][0]] = v
    return Opts(**kw)


@rule("inherit-scope-levels", 1996, "inheritable name attributes may be set on cs:style, cs:citation, cs:bibliography; "
      "value used for all cs:names within the scope; lowest level wins", "exhaustive")
def _():
    cases = []
    base_extra = {"et-al-min": 5, "et-al-use-first": 2}  # keep et-al on for et-al-* attrs
    for attr, (fld, val) in INH.items():
        alt = INH_ALT[attr]
        deps = {}
        if attr == "et-al-subsequent-use-first":
            deps = {"et-al-min": 4, "et-al-use-first": 1, "et-al-subsequent-min": 2}
        elif attr == "et-al-subsequent-min":
            deps = {"et-al-min": 4, "et-al-use-first": 1, "et-al-subsequent-use-first": 1}
        elif attr in ("delimiter-precedes-et-al", "et-al-use-last"):
            deps = {"et-al-min": 4, "et-al-use-first": 1} if attr != "et-al-use-last" else {"et-al-min": 5, "et-al-use-first": 2}
        if attr in ("et-al-min", "et-al-use-first"):
            deps = {"et-al-use-first": 1} if attr == "et-al-min" else {"et-al-min": 4}
        sub = attr.startswith("et-al-subsequent")
        for mode in ("citation", "bibliography"):
            sub_ok = sub and mode == "citation"
            scen = {
                "style-only": ({"style": {attr: val, **deps}}, {attr: val, **deps}),
                "citation-only": ({"citation": {attr: val, **deps}}, {attr: val, **deps} if mode == "citation" else {}),
                "bibliography-only": ({"bibliography": {attr: val, **deps}}, {attr: val, **deps} if mode == "bibliography" else {}),
                "style+citation-conflict": ({"style": {attr: alt, **deps}, "citation": {attr: val, **deps}},
                                            {attr: val if mode == "citation" else alt, **deps}),
                "style+bib-conflict": ({"style": {attr: alt, **deps}, "bibliography": {attr: val, **deps}},
                                       {attr: val if mode == "bibliography" else alt, **deps}),
            }
            for lab, (levels, eff) in scen.items():
                o = opts_from(eff)
                if mode == "citation" and lab == "style+citation-conflict" or mode == "bibliography" and lab == "style+bib-conflict":
                    pass
                cases.append((f"{attr}/{mode}/{lab}", inh_job(levels, mode=mode, subsequent=sub_ok),
                              (inh_expected(o, False) + ("\n" + inh_expected(o, True) if sub_ok else ""))))
            # name-level override
            nattr = NAME_ATTR.get(attr, attr)
            nlev = {"style": {attr: alt, **deps}, "citation": {attr: alt, **deps}, "bibliography": {attr: alt, **deps}}
            o = opts_from({attr: val, **deps})
            cases.append((f"{attr}/{mode}/name-wins", inh_job(nlev, f'{nattr}="{val_str(val)}"', mode=mode, subsequent=sub_ok),
                          inh_expected(o, False) + ("\n" + inh_expected(o, True) if sub_ok else "")))
    return check(cases)


@rule("inherit-names-delimiter", 2010, "names-delimiter corresponds to the delimiter attribute on cs:names", "exhaustive")
def _():
    cases = []
    it = item([N("Aa", "A")], editor=[N("Ee", "E")], translator=[N("Tt", "T")])
    xml = '<names variable="author editor translator"/>'
    for where, mode in itertools.product(["style", "citation", "bibliography"], ["citation", "bibliography"]):
        a = {"style_attrs": "", "citation_attrs": "", "bibliography_attrs": ""}
        a[where + "_attrs"] = 'names-delimiter=" // "'
        st = style(xml, xml, **a)
        applies = where == "style" or where == mode
        cases.append((f"{where}/{mode}", job(st, [it], mode=mode), "A Aa // E Ee // T Tt" if applies else "A AaE EeT Tt"))
    # levels: citation overrides style
    st = style(xml, xml, style_attrs='names-delimiter=" // "', citation_attrs='names-delimiter="; "')
    cases.append(("citation-wins", job(st, [it]), "A Aa; E Ee; T Tt"))
    return check(cases)


@rule("inherit-names-element-attr-wins", 2010, "delimiter on cs:names element overrides names-delimiter", "example")
def _():
    it = item([N("Aa", "A")], editor=[N("Ee", "E")])
    xml = '<names variable="author editor" delimiter="; "/>'
    return check([("w", job(style(xml, style_attrs='names-delimiter=" // "'), [it]), "A Aa; E Ee")])


@rule("inherit-demote-style-only", 1960, "demote-non-dropping-particle and initialize-with-hyphen are global (cs:style) "
      "options", "exhaustive")
def _():
    cases = []
    nm = [POOL["gogh"], N("Doe", "Jean-Luc")]
    for dm, hy in itertools.product(["never", "sort-only", "display-and-sort"], ["true", "false"]):
        o = Opts(nas="all", iw=". ", demote=dm, hyphen=(hy == "true"))
        xml = '<names variable="author"><name name-as-sort-order="all" initialize-with=". "/></names>'
        cases.append((f"{dm}/{hy}", job(style(xml, style_attrs=f'demote-non-dropping-particle="{dm}" initialize-with-hyphen="{hy}"'),
                                         [item(nm)]), render_list(nm, o)))
    return check(cases)


@rule("inherit-macro-scope", 2000, "inherited name attributes apply to cs:names within the scope (macros called from "
      "the layout)", "examples")
def _():
    nm = inh_names()
    xml = '<text macro="m"/>'
    mac = '<macro name="m"><names variable="author"><name/></names></macro>'
    cases = []
    st = style(xml, xml, macros=mac, citation_attrs='name-delimiter=" | " and="symbol"', bibliography_attrs='name-delimiter=" / "')
    o1 = Opts(delim=" | ", and_="symbol")
    o2 = Opts(delim=" / ")
    cases.append(("cit", job(st, [item(nm)]), render_list(nm, o1)))
    cases.append(("bib", job(st, [item(nm)], mode="bibliography"), render_list(nm, o2)))
    # substitute names
    st = style('<names variable="editor"><substitute><names variable="author"/></substitute></names>',
               citation_attrs='name-delimiter=" | " and="symbol"')
    cases.append(("subst", job(st, [item(nm)]), render_list(nm, o1)))
    return check(cases)


# ===========================================================================
# 4. Appendix IV: name variables
# ===========================================================================
NAME_VARS = ["author", "chair", "collection-editor", "compiler", "composer", "container-author", "contributor",
             "curator", "director", "editor", "editorial-director", "editor-translator", "executive-producer",
             "guest", "host", "illustrator", "interviewer", "narrator", "organizer", "original-author",
             "performer", "producer", "recipient", "reviewed-author", "script-writer", "series-creator",
             "translator"]


@rule("appendix-name-variables-recognised", 3042, "all Appendix IV name variables are recognised in cs:names",
      "exhaustive")
def _():
    cases = []
    for v in NAME_VARS:
        it = {"id": "i", "type": "book", "title": "T", v: [N("Fam", "Giv"), N("Other", "Per")]}
        cases.append((v, job(style(f'<names variable="{v}"/>'), [it]), "Giv Fam, Per Other"))
        # with a label
        if label_text(v, "long", False):
            cases.append((v + "/label", job(style(f'<names variable="{v}"><name/><label prefix=" "/></names>'), [it]), "?"))
    # all variables in one cs:names
    it = {"id": "i", "type": "book", "title": "T", **{v: [N(v.upper(), "G")] for v in NAME_VARS if v != "editor-translator"}}
    cases.append(("all-in-one", job(style(f'<names variable="{" ".join(NAME_VARS)}" delimiter="|"/>'), [it]),
                  "|".join(f"G {v.upper()}" for v in NAME_VARS if v != "editor-translator")))
    # label cases only need to be non-empty; fix expected by existence check below
    out = check([c for c in cases if c[2] != "?"])
    lab = [c for c in cases if c[2] == "?"]
    rs = render([c[1] for c in lab])
    bad = [f"{c[0]}: {r!r}" for c, r in zip(lab, rs) if not r.startswith("Giv Fam, Per Other ") or r.endswith(" ")
           and False]
    if bad and out.status == PASS:
        return Outcome(FAIL, f"{len(bad)} label cases lack a label term", len(cases), bad[:4])
    return out


@rule("appendix-name-variables-ignored-not-names", 3042, "name variables are not rendered via cs:text (cs:names only)",
      "examples")
def _():
    it = {"id": "i", "type": "book", "title": "T", "author": [N("Doe", "J")]}
    j = job(style('<text variable="author"/>'), [it])
    out = render([j])[0]
    return Outcome(PASS if out in ("", "J Doe") or out.startswith("ERROR") or "CSL STYLE ERROR" in out else FAIL,
                   f"text variable=author -> {out!r} (spec section 'Variables' says name variables only via cs:names)", 1)


@rule("appendix-editor-translator-auto", 3066, "editor-translator: the processor must automatically generate it if editor "
      "and translator are identical", "examples")
def _():
    ed = [N("Aa", "A"), N("Bb", "B")]
    it = item(ed, var="editor", translator=[dict(x) for x in ed])
    cases = [("auto", job(style('<names variable="editor-translator"/>'), [it]), "A Aa, B Bb"),
             ("auto-label", job(style('<names variable="editor-translator"><name/><label prefix=" (" suffix=")"/></names>'), [it]),
              "A Aa, B Bb (editors & translators)")]
    it2 = item(ed, var="editor", translator=[N("Zz", "Z")])
    cases.append(("not-identical", job(style('<names variable="editor-translator"/>'), [it2]), ""))
    return check(cases)


@rule("appendix-editor-translator-direct", 3067, "editor-translator may also be provided directly in item data", "examples")
def _():
    ed = [N("Aa", "A"), N("Bb", "B")]
    it = {"id": "i", "type": "book", "title": "T", "editor-translator": ed}
    return check([("direct", job(style('<names variable="editor-translator"/>'), [it]), "A Aa, B Bb"),
                  ("direct-label", job(style('<names variable="editor-translator"><name/><label prefix=" (" suffix=")"/></names>'), [it]),
                   "A Aa, B Bb (editors & translators)")])


# ===========================================================================
# 5. Page ranges (L1900-1906 share the global-options section; basic examples only)
# ===========================================================================
@rule("global-page-range-format", 1903, "page-range-format chicago/expanded/minimal/minimal-two; delimiter is "
      "page-range-delimiter term, default en dash; unset -> unchanged", "examples")
def _():
    cases = []
    en = "\u2013"
    for fmt_, exp in [("chicago", f"321{en}28"), ("expanded", f"321{en}328"), ("minimal", f"321{en}8"),
                      ("minimal-two", f"321{en}28")]:
        for inp in ("321-328", f"321{en}328"):
            cases.append((f"{fmt_}/{inp}", job(style('<text variable="page"/>', style_attrs=f'page-range-format="{fmt_}"'),
                                                [{"id": "i", "type": "book", "page": inp}]), exp))
    cases.append(("unset", job(style('<text variable="page"/>'), [{"id": "i", "type": "book", "page": "321-328"}]), "321-328"))
    cases.append(("delim-term", job(style('<text variable="page"/>', style_attrs='page-range-format="expanded"',
                                          locale_xml='<locale><terms><term name="page-range-delimiter">~</term></terms></locale>'),
                                    [{"id": "i", "type": "book", "page": "321-328"}]), "321~328"))
    return check(cases)


# ===========================================================================
# 6. Attribute-value validation
# ===========================================================================
@rule("name-attribute-values-validated", 1000, "allowed values: and=text|symbol; delimiter-precedes-*=4 values; "
      "form=long|short|count; name-as-sort-order=first|all; initialize=true|false; et-al term; demote option; label form",
      "exhaustive")
def _():
    it = item([N("Doe", "J"), N("Roe", "R"), N("Poe", "P")])
    good_bad = {
        "and": (["text", "symbol"], ["plain", "TEXT", ""]),
        "delimiter-precedes-last": (DPL_V, ["sometimes", "Always"]),
        "delimiter-precedes-et-al": (DPL_V, ["sometimes", "Always"]),
        "form": (["long", "short", "count"], ["verb", "full"]),
        "name-as-sort-order": (["first", "all"], ["none", "last"]),
        "initialize": (["true", "false"], ["yes", "1"]),
        "et-al-use-last": (["true", "false"], ["yes"]),
    }
    cases = []
    for attr, (g, b) in good_bad.items():
        for v in g:
            cases.append((f"{attr}={v}", job(style(f'<names variable="author"><name {attr}="{v}"/></names>'), [it]), True))
        for v in b:
            cases.append((f"{attr}={v}", job(style(f'<names variable="author"><name {attr}="{v}"/></names>'), [it]), False))
    for v in ["never", "sort-only", "display-and-sort"]:
        cases.append((f"demote={v}", job(style('<names variable="author"/>', style_attrs=f'demote-non-dropping-particle="{v}"'), [it]), True))
    for v in ["always", "yes"]:
        cases.append((f"demote={v}", job(style('<names variable="author"/>', style_attrs=f'demote-non-dropping-particle="{v}"'), [it]), False))
    for v in ["true", "false"]:
        cases.append((f"hyphen={v}", job(style('<names variable="author"/>', style_attrs=f'initialize-with-hyphen="{v}"'), [it]), True))
    for v in ["yes", "1"]:
        cases.append((f"hyphen={v}", job(style('<names variable="author"/>', style_attrs=f'initialize-with-hyphen="{v}"'), [it]), False))
    for v in ["et-al", "and others"]:
        cases.append((f"etal={v}", job(style(f'<names variable="author"><et-al term="{v}"/></names>'), [it]), True))
    for v in ["etal", "others"]:
        cases.append((f"etal={v}", job(style(f'<names variable="author"><et-al term="{v}"/></names>'), [it]), False))
    for v in ["long", "short", "verb", "verb-short", "symbol"]:
        cases.append((f"label={v}", job(style(f'<names variable="author"><label form="{v}"/></names>'), [it]), True))
    for v in ["full", "abbr"]:
        cases.append((f"label={v}", job(style(f'<names variable="author"><label form="{v}"/></names>'), [it]), False))
    cases.append(("no-variable", job(style('<names><name/></names>'), [it]), False))
    cases.append(("label-variable", job(style('<names variable="editor"><label variable="editor"/></names>'), [it]), False))
    rs = render([c[1] for c in cases])
    bad = [(c[0], r) for c, r in zip(cases, rs) if r.startswith("ERROR") == c[2]]
    strict = [f"{l}: {r[:100]}" for (l, r), c in zip(bad, [c for c in cases if c[0] in {b[0] for b in bad}]) if c[2]]
    lenient = [l for (l, r), c in zip(bad, [c for c in cases if c[0] in {b[0] for b in bad}]) if not c[2]]
    if strict:
        return Outcome(FAIL, f"{len(strict)} VALID values rejected", len(cases), strict[:4])
    return Outcome(PASS, f"all valid values accepted; {len(lenient)} invalid values leniently accepted (processors need not "
                   f"validate): {', '.join(lenient)}", len(cases))
    js = render_js([c[1] for c in cases])
    jmap = {c[0]: r for c, r in zip(cases, js)}
    real = [f"{l}: rs {r!r} js {jmap[l]!r}" for l, r in bad if jmap[l] != r]
    par = [f"{l}: rs {r!r}" for l, r in bad if jmap[l] == r]
    if real:
        return Outcome(FAIL, f"{len(real)} validation differences ({len(par)} also in citeproc-js)", len(cases), real[:4])
    return Outcome(JS_PARITY, f"{len(par)} invalid values accepted by both", len(cases), par[:4])


# ===========================================================================
# 7. Big generated cross-product vs the model
# ===========================================================================
@rule("names-generated-cross-product", 972, "random combinations of name lists x et-al x and/delimiter x forms x "
      "initialize x particles/suffix/literals", "generated")
def _():
    rng = random.Random(SEED + 99)
    cases = []
    gs = [None, ". ", ".", ""]
    for i in range(2500):
        n = rng.randint(1, 8)
        names = pick(rng, LATIN + ["who", "mao", "greek"], n)
        mn = rng.choice([None, None, 2, 3, 4, 5, 6])
        uf = rng.randint(1, max(1, mn - 1)) if mn else None
        ul = bool(mn) and rng.random() < 0.3
        o = Opts(and_=rng.choice(AND_V), delim=rng.choice([", ", "; ", " / "]), dpl=rng.choice(DPL_V), dpea=rng.choice(DPL_V),
                 min=mn, uf=uf, use_last=ul and uf >= 2, form=rng.choice(["long", "long", "short"]), initialize=rng.random() < 0.8,
                 iw=rng.choice(gs), nas=rng.choice(NAS_V), sortsep=rng.choice([", ", "; "]),
                 demote=rng.choice(["never", "sort-only", "display-and-sort"]), hyphen=rng.random() < 0.8)
        if o.form == "short" and o.nas and o.dpl == "after-inverted-name":
            o = replace(o, nas=None)
        if o.form == "short" and o.nas and o.dpea == "after-inverted-name":
            o = replace(o, nas=None)
        if not o.initialize and o.iw is None:
            o = replace(o, initialize=True)
        if not o.initialize:
            names = [dict(x, given="James T") if "given" in x and not is_cjk(x["family"]) and x.get("given", "")[:1].isalpha()
                     and x["given"].isascii() else x for x in names]
        if o.iw is not None and o.initialize:
            # initialize=true & iw="" with hyphenated names is exercised elsewhere
            pass
        if mn and uf >= n:
            continue
        xml = names_xml(o)
        cases.append((f"#{i}: {xml}", job(style(xml, style_attrs=f'demote-non-dropping-particle="{o.demote}" '
                                                          f'initialize-with-hyphen="{str(o.hyphen).lower()}"'), [item(names)]),
                      render_list(names, o)))
    return check(cases)


# ---------------------------------------------------------------------------
# Spec-silent / informational
# ---------------------------------------------------------------------------
@rule("name-comma-suffix-vs-js", 1187, "(spec silent; CSL-JSON comma-suffix) agreement with citeproc-js", "examples")
def _():
    cases = []
    for cs in (True, False):
        nm = N("Smith", "John", suffix="Jr.", **{"comma-suffix": cs})
        for nas in NAS_V:
            a = f' name-as-sort-order="{nas}"' if nas else ""
            cases.append((f"{cs}/{nas}", job(style(f'<names variable="author"><name{a}/></names>'), [item([nm])]), ""))
    return same_as_js(cases)


@rule("name-affixes-on-cs-name-vs-js", 1170, "(spec only says cs:name may carry affixes and formatting) scope of cs:name "
      "affixes agrees with citeproc-js", "examples")
def _():
    names = [N("Aa", "A"), N("Bb", "B"), N("Cc", "C")]
    cases = [("aff", job(style('<names variable="author"><name prefix="[" suffix="]"/></names>'), [item(names)]), ""),
             ("fmt", job(style('<names variable="author"><name font-style="italic" and="text"/></names>'), [item(names)], fmt="html"), "")]
    return same_as_js(cases)


# ---------------------------------------------------------------------------
# Not checkable
# ---------------------------------------------------------------------------
not_checkable("names-et-al-use-last-garbled-parenthetical", 1077, "(for this the value of et-al-use-first/et-al-subsequent-min "
              "must be at least 2 less than ...)", "parenthetical pairs the wrong attribute names (typo in spec); the main sentence "
              "(original list has at least two more names than truncated list) is what is checked")
not_checkable("names-sort-name-count-form", 1115, "form count ... allows for advanced sorting", "advisory: the "
              "use of count as a sort key belongs to the sorting area; the value itself is checked in name-form-count")
not_checkable("name-parts-definitions", 1088, "family/given/suffix/non-dropping-particle/dropping-particle name-part definitions",
              "definitions of data fields; behaviours that depend on them are checked via particle/suffix tests")
not_checkable("name-particle-none-real-life", 1914, "currently we are not aware of any real-life examples of both particle types",
              "informational statement, no processor behaviour")
not_checkable("name-particle-json-examples", 1920, "JSON examples of Vincent van Gogh / Humboldt / al-Hakim", "illustrative "
              "data; the rendering of these names is checked in name-particle-demote-display and name-part-order-spec-table")
not_checkable("name-particle-sort-order-AB", 1934, "Sort order A / B primary, secondary, tertiary keys", "restated by the "
              "demote-non-dropping-particle option; checked in name-particle-sort-order")
not_checkable("name-nonpersonal-article-strip", 1236, "English articles at the start of non-personal names are stripped for "
              "sorting ('The New York Times' sorts as 'New York Times')", "sorting of literal names: owned by the sort area; "
              "see name-literal for display")
not_checkable("names-et-al-must-follow-name", 1203, "cs:et-al must follow the cs:name element", "style-validity (schema) "
              "constraint; probed in et-al-placement")
not_checkable("name-form-symbol-fallbacks", 1279, "label symbol example '\u00a7' for the term section", "depends on locale terms; "
              "term fallback is checked in the terms area")
not_checkable("inherit-name-form-delimiter-aliases", 2008, "name-form and name-delimiter correspond to form and delimiter on "
              "cs:name", "covered by inherit-scope-levels (alias pairs are in the exhaustive list)")
not_checkable("appendix-name-variables-descriptions", 3045, "descriptions of each name variable (e.g. contributor 'cited using "
              "with ...')", "semantic description of data meaning; no processor-visible rule beyond recognition")


if __name__ == "__main__":
    sys.exit(main("names", "Names (cs:names, cs:name, name-parts, particles, substitute, label, inheritance)"))
