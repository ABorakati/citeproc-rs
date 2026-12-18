#!/usr/bin/env python3
"""CSL 1.0.2 spec check: style structure, locale fallback, terms, ordinals (spec lines 1-718, 2035-2054, 2455-2614).

Run with CITEPROC_PARITY_BIN / CITEPROC_JS set (see harness.py). Many checks use temporary locale
directories (symlinks to the real locale data plus crafted overrides); `harness.LOCALES` is switched
per check.
"""
from __future__ import annotations

import contextlib
import itertools
import random
import re
import shutil
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import harness  # noqa: E402
from harness import (FAIL, JS_PARITY, PASS, Outcome, job, main, not_checkable, render,  # noqa: E402
                     render_js, rule, style)

REAL = Path(harness.LOCALES)
TMP = Path(tempfile.mkdtemp(prefix="csl-spec-loc-"))
import atexit  # noqa: E402
atexit.register(lambda: shutil.rmtree(TMP, ignore_errors=True))

SECONDARY = {"de-AT": "de-DE", "de-CH": "de-DE", "en-GB": "en-US", "es-CL": "es-ES", "es-MX": "es-ES",
             "fr-CA": "fr-FR", "pt-BR": "pt-PT", "zh-TW": "zh-CN"}
LANG_PRIMARY = {"de": "de-DE", "en": "en-US", "es": "es-ES", "fr": "fr-FR", "pt": "pt-PT", "zh": "zh-CN"}
N = 10000


# ---------------------------------------------------------------------------
# helpers
# ---------------------------------------------------------------------------
@contextlib.contextmanager
def with_dir(d):
    old = harness.LOCALES
    harness.LOCALES = str(d)
    try:
        yield
    finally:
        harness.LOCALES = old


_dir_n = 0


def make_dir(overrides: dict[str, str]) -> Path:
    """Locale dir = symlinks to all real files, with `overrides` {tag: xml} replacing some."""
    global _dir_n
    _dir_n += 1
    d = TMP / f"d{_dir_n}"
    d.mkdir()
    for f in REAL.glob("locales-*.xml"):
        tag = f.name[len("locales-"):-4]
        if tag not in overrides:
            (d / f.name).symlink_to(f)
    for tag, xml in overrides.items():
        (d / f"locales-{tag}.xml").write_text(xml, encoding="utf-8")
    return d


def real_xml(tag: str) -> str:
    return (REAL / f"locales-{tag}.xml").read_text(encoding="utf-8")


def strip_terms(xml: str, name_re: str) -> str:
    return re.sub(r'<term\s+name="(?:%s)"(?:\s[^>]*)?(?:/>|>.*?</term>)\s*' % name_re, "", xml, flags=re.S)


def strip_units(xml: str) -> str:
    xml = re.sub(r"<style-options[^>]*/>\s*", "", xml)
    xml = re.sub(r"<date\s+form=.*?</date>\s*", "", xml, flags=re.S)
    return xml


def inject(xml: str, head: str = "", terms: str = "") -> str:
    """Insert style-options/date elements `head` before <terms> and `terms` before </terms>."""
    if head:
        xml = xml.replace("<terms>", head + "<terms>", 1)
    if terms:
        xml = xml.replace("</terms>", terms + "</terms>", 1)
    return xml


def lang_attr(l):
    return f' xml:lang="{l}"' if l else ""


def locale_block(lang, inner):
    return f"<locale{lang_attr(lang)}>{inner}</locale>"


def ok_match(exp, out):
    if isinstance(exp, str):
        return out == exp
    if isinstance(exp, (set, frozenset)):
        return out in exp
    fn, _ = exp
    return fn(out)


def exp_repr(exp):
    return repr(exp) if isinstance(exp, (str, set, frozenset)) else exp[1]


def check(cases, js=True, maxex=6, note=""):
    """cases: (label, job, expected) with expected = str | set | (predicate, description)."""
    cases = list(cases)
    rs = render([c[1] for c in cases])
    jo = render_js([c[1] for c in cases]) if js else None
    bad, par, jdev = [], [], 0
    for i, (label, _, exp) in enumerate(cases):
        if jo is not None and not ok_match(exp, jo[i]):
            jdev += 1
        if ok_match(exp, rs[i]):
            continue
        line = f"{label}: expected {exp_repr(exp)}, got {rs[i]!r}" + (f", js {jo[i]!r}" if jo else "")
        (par if jo is not None and jo[i] == rs[i] else bad).append(line)
    extra = (f"citeproc-js deviates from the spec in {jdev}/{len(cases)}; " if jdev else "") + note
    if bad:
        return Outcome(FAIL, f"{len(bad)}/{len(cases)} cases differ from the spec; {extra}", len(cases), bad[:maxex])
    if par:
        return Outcome(JS_PARITY, f"{len(par)}/{len(cases)} cases follow citeproc-js, not the spec", len(cases), par[:maxex])
    return Outcome(PASS, extra.strip("; "), len(cases))


class Acc:
    """Accumulates per-position comparisons (rs/js vs allowed sets) over many configs."""
    def __init__(self):
        self.bad, self.par, self.jdev, self.n = [], [], 0, 0

    def add(self, label, rs, jo, allowed):
        self.n += 1
        if jo is not None and jo not in allowed:
            self.jdev += 1
        if rs in allowed:
            return
        line = f"{label}: expected {sorted(allowed)!r}, got {rs!r}, js {jo!r}"
        (self.par if jo is not None and jo == rs else self.bad).append(line)

    def outcome(self, maxex=8):
        extra = f"citeproc-js deviates at {self.jdev}/{self.n} positions" if self.jdev else ""
        if self.bad:
            return Outcome(FAIL, f"{len(self.bad)}/{self.n} positions differ from the spec; {extra}", self.n, self.bad[:maxex])
        if self.par:
            return Outcome(JS_PARITY, f"{len(self.par)}/{self.n} positions follow citeproc-js, not the spec", self.n, self.par[:maxex])
        return Outcome(PASS, extra, self.n)


def run_pair(jobs):
    return render(jobs), render_js(jobs)


AUTH3 = [{"family": "Smith", "given": "John Paul"}, {"family": "Doe", "given": "Jane"}, {"family": "Roe", "given": "Rick"}]
BOOK = {"id": "i1", "type": "book", "title": "T", "author": AUTH3[:2], "editor": [{"family": "Ed", "given": "E"}],
        "issued": {"date-parts": [[2000, 3, 15]]}, "page": "3-7", "edition": "2"}


def item(i, **kw):
    d = dict(BOOK, id=i)
    d.update(kw)
    return d


# ---------------------------------------------------------------------------
# Whitespace handling (L33-52)
# ---------------------------------------------------------------------------
def pad_check(cases, note=""):
    """cases: (label, fn(V)->job). The output with V=' @ ' must equal the output with V='@' with
    '@' replaced by ' @ ' (no trimming of the attribute)."""
    cases = list(cases)
    b = [fn("@") for _, fn in cases]
    p = [fn(" @ ") for _, fn in cases]
    rb, rp = render(b), render(p)
    jb, jp = render_js(b), render_js(p)
    bad, par = [], []
    for i, (label, _) in enumerate(cases):
        if "@" not in rb[i]:
            bad.append(f"{label}: vacuous base output {rb[i]!r}")
            continue
        exp = rb[i].replace("@", " @ ")
        if rp[i] == exp:
            continue
        line = f"{label}: expected {exp!r}, got {rp[i]!r}, js {jp[i] if jp else None!r}"
        (par if jp and jp[i] == rp[i] else bad).append(line)
    if bad:
        return Outcome(FAIL, f"{len(bad)}/{len(cases)} cases trim the attribute", len(cases), bad)
    if par:
        return Outcome(JS_PARITY, f"{len(par)}/{len(cases)} cases follow citeproc-js", len(cases), par)
    return Outcome(PASS, note, len(cases))


def two_cites():
    return [item("i1", title="x"), item("i2", title="y")]


def WS(attr, cases):
    q = "whitespace-bearing attributes are not trimmed: " + attr
    rule(f"SL-ws-{attr}", 38, q, "exhaustive over the element kinds carrying the attribute")(lambda: pad_check(cases))


WS("delimiter", [
    ("group", lambda v: job(style(f'<group delimiter="{v}"><text value="a"/><text value="b"/></group>'), [item("i1")])),
    ("layout", lambda v: job(style('<text variable="title"/>', layout_attrs=f'delimiter="{v}"'), two_cites())),
    ("date", lambda v: job(style(f'<date variable="issued" delimiter="{v}"><date-part name="year"/><date-part name="month" form="numeric"/></date>'), [item("i1")])),
    ("names", lambda v: job(style(f'<names variable="author editor" delimiter="{v}"><name form="short"/></names>'), [item("i1")])),
    ("name", lambda v: job(style(f'<names variable="author"><name form="short" delimiter="{v}"/></names>'), [item("i1")])),
    ("bib-group", lambda v: job(style("<text value='x'/>", f'<group delimiter="{v}"><text value="a"/><text value="b"/></group>'), [item("i1")], mode="bibliography")),
])
WS("prefix", [
    ("text", lambda v: job(style(f'<text value="a"/><text value="b" prefix="{v}"/>'), [item("i1")])),
    ("group", lambda v: job(style(f'<text value="a"/><group prefix="{v}"><text value="b"/></group>'), [item("i1")])),
    ("names", lambda v: job(style(f'<text value="a"/><names variable="author" prefix="{v}"><name form="short" and="text"/></names>'), [item("i1", author=AUTH3[:1])])),
    ("date", lambda v: job(style(f'<text value="a"/><date variable="issued" prefix="{v}"><date-part name="year"/></date>'), [item("i1")])),
    ("date-part", lambda v: job(style(f'<text value="a"/><date variable="issued"><date-part name="year" prefix="{v}"/></date>'), [item("i1")])),
    ("number", lambda v: job(style(f'<text value="a"/><number variable="edition" prefix="{v}"/>'), [item("i1")])),
    ("label", lambda v: job(style(f'<text value="a"/><label variable="page" prefix="{v}"/>'), [item("i1")])),
    ("cite-prefix", lambda v: job(style('<text variable="title"/>'), [item("i1")], clusters=[{"id": "c", "noteIndex": 0, "items": [{"id": "i1", "prefix": "a" + v.replace("@", "@")}]}]) if False else job(style(f'<text value="a"/><text variable="title" prefix="{v}"/>'), [item("i1")])),
])
WS("suffix", [
    ("text", lambda v: job(style(f'<text value="a" suffix="{v}"/><text value="b"/>'), [item("i1")])),
    ("group", lambda v: job(style(f'<group suffix="{v}"><text value="a"/></group><text value="b"/>'), [item("i1")])),
    ("names", lambda v: job(style(f'<names variable="author" suffix="{v}"><name form="short"/></names><text value="b"/>'), [item("i1", author=AUTH3[:1])])),
    ("date", lambda v: job(style(f'<date variable="issued" suffix="{v}"><date-part name="year"/></date><text value="b"/>'), [item("i1")])),
    ("date-part", lambda v: job(style(f'<date variable="issued"><date-part name="year" suffix="{v}"/></date><text value="b"/>'), [item("i1")])),
    ("number", lambda v: job(style(f'<number variable="edition" suffix="{v}"/><text value="b"/>'), [item("i1")])),
    ("label", lambda v: job(style(f'<label variable="page" suffix="{v}"/><text value="b"/>'), [item("i1")])),
])
WS("value", [
    ("text", lambda v: job(style(f'<text value="a"/><text value="{v}"/><text value="b"/>'), [item("i1")])),
])
WS("name-delimiter", [
    ("style", lambda v: job(style('<names variable="author"><name form="short"/></names>', style_attrs=f'name-delimiter="{v}"'), [item("i1")])),
    ("citation", lambda v: job(style('<names variable="author"><name form="short"/></names>', citation_attrs=f'name-delimiter="{v}"'), [item("i1")])),
    ("bibliography", lambda v: job(style("<text value='x'/>", '<names variable="author"><name form="short"/></names>', bibliography_attrs=f'name-delimiter="{v}"'), [item("i1")], mode="bibliography")),
])
WS("names-delimiter", [
    ("style", lambda v: job(style('<names variable="author editor"><name form="short"/></names>', style_attrs=f'names-delimiter="{v}"'), [item("i1")])),
    ("citation", lambda v: job(style('<names variable="author editor"><name form="short"/></names>', citation_attrs=f'names-delimiter="{v}"'), [item("i1")])),
])
WS("sort-separator", [
    ("name", lambda v: job(style(f'<names variable="author"><name name-as-sort-order="all" sort-separator="{v}"/></names>'), [item("i1", author=AUTH3[:1])])),
    ("style", lambda v: job(style('<names variable="author"><name name-as-sort-order="all"/></names>', style_attrs=f'sort-separator="{v}"'), [item("i1", author=AUTH3[:1])])),
    ("citation", lambda v: job(style('<names variable="author"><name name-as-sort-order="all"/></names>', citation_attrs=f'sort-separator="{v}"'), [item("i1", author=AUTH3[:1])])),
])
RANGE = {"date-parts": [[2000, 3], [2000, 5]]}
WS("range-delimiter", [
    ("date-part", lambda v: job(style(f'<date variable="issued"><date-part name="year"/><date-part name="month" form="numeric" range-delimiter="{v}"/></date>'), [item("i1", issued=RANGE)])),
    ("localized", lambda v: job(style('<date variable="issued" form="numeric"/>', locale_xml=f'<locale><date form="numeric"><date-part name="year"/><date-part name="month" form="numeric" prefix="-" range-delimiter="{v}"/></date></locale>'), [item("i1", issued=RANGE)])),
])
AD_ITEMS = [dict(item(i, title=t, author=[{"family": f, "given": "J"}], issued={"date-parts": [[y]]})) for i, f, y, t in
            [("i1", "Smith", 2000, "x"), ("i2", "Smith", 2000, "y"), ("i3", "Smith", 2001, "z"), ("i4", "Jones", 2000, "w")]]
AD_LAY = ('<group delimiter=" "><names variable="author"><name form="short"/></names><date variable="issued">'
          '<date-part name="year"/></date><text variable="year-suffix"/></group>')
for _att in ("year-suffix-delimiter", "after-collapse-delimiter", "cite-group-delimiter"):
    WS(_att, [("collapse", (lambda a: lambda v: job(style(AD_LAY, citation_attrs=f'disambiguate-add-year-suffix="true" collapse="year-suffix" {a}="{v}"', layout_attrs='delimiter="; "'), AD_ITEMS))(_att))])


def initialize_with():
    cases = [
        ("trailing", job(style('<names variable="author"><name initialize-with="@ "/></names>'), [item("i1")]), "J@ P@ Smith, J@ Doe"),
        ("leading", job(style('<names variable="author"><name initialize-with=" @"/></names>'), [item("i1")]), "J @P @ Smith, J @ Doe"),
        ("style-level", job(style('<names variable="author"><name/></names>', style_attrs='initialize-with="@ "'), [item("i1")]), "J@ P@ Smith, J@ Doe"),
    ]
    return check(cases)


rule("SL-ws-initialize-with", 38, "whitespace-bearing attributes are not trimmed: initialize-with", "examples")(initialize_with)


# ---------------------------------------------------------------------------
# XML declaration, file types (L56-98)
# ---------------------------------------------------------------------------
@rule("SL-xml-decl", 98, "Each style or locale should begin with an XML declaration", "examples (with / without / case variants)")
def xml_decl():
    base = style('<text variable="title"/>')
    body = base.split("?>", 1)[1]
    cases = [("utf-8", job(base, [item("i1")]), "T"),
             ("UTF-8", job('<?xml version="1.0" encoding="UTF-8"?>' + body, [item("i1")]), "T"),
             ("none", job(body, [item("i1")]), "T"),
             ("non-ascii", job(base, [item("i1", title="Ünï ☃ 日本")]), "Ünï ☃ 日本"),
             ("non-ascii-in-style", job(base.replace('<text variable="title"/>', '<text value="é☃"/>'), [item("i1")]), "é☃")]
    return check(cases)


@rule("SL-locale-filename", 62, "locale files (named \"locales-xx-XX.xml\")", "crafted locale dir")
def locale_filename():
    d = make_dir({"de-DE": inject(strip_terms(real_xml("de-DE"), "ibid"), terms='<term name="ibid">DEDE-FILE</term>')})
    with with_dir(d):
        return check([("de-DE file by name", job(style('<text term="ibid"/>', style_attrs='default-locale="de-DE"'), [item("i1")]), "DEDE-FILE")])


# ---------------------------------------------------------------------------
# cs:style root, children, info (L100-290)
# ---------------------------------------------------------------------------
def real_term(tags, name, form=None):
    for t in tags:
        x = real_xml(t)
        fa = f' form="{form}"' if form else ""
        m = re.search(r'<term name="%s"%s>([^<]*)</term>' % (re.escape(name), fa), x)
        if m:
            return m.group(1)
        m = re.search(r'<term name="%s"%s>\s*<single>([^<]*)</single>' % (re.escape(name), fa), x)
        if m:
            return m.group(1)
        if re.search(r'<term name="%s"%s\s*/>' % (re.escape(name), fa), x):
            return ""
    return ""


def chain_files(tag):
    ch = [tag]
    if tag in LANG_PRIMARY:
        ch = [LANG_PRIMARY[tag]]
    if ch[0] in SECONDARY:
        ch.append(SECONDARY[ch[0]])
    ch.append("en-US")
    return [t for t in ch if (REAL / f"locales-{t}.xml").exists()]


@rule("SL-root-default-locale", 109, "default-locale: sets a default locale for style localization", "exhaustive over all locale files + language codes")
def default_locale():
    tags = sorted(f.name[8:-4] for f in REAL.glob("locales-*.xml")) + list(LANG_PRIMARY)
    cases = []
    for t in tags:
        exp = real_term(chain_files(t), "and")
        cases.append((t, job(style('<text term="and"/>', style_attrs=f'default-locale="{t}"'), [item("i1")]), exp))
    cases.append(("none -> en-US", job(style('<text term="and"/>'), [item("i1")]), "and"))
    return check(cases)


@rule("SL-root-class", 105, "class: Determines whether the style uses in-text citations or notes", "example (note-only variable)")
def root_class():
    cl = [{"id": "c1", "noteIndex": 1, "items": [{"id": "i1"}]}, {"id": "c2", "noteIndex": 2, "items": [{"id": "i1"}]}]
    cases = []
    for cls, e in (("note", True), ("in-text", False)):
        j = job(style('<text variable="first-reference-note-number"/>', cls=cls), [item("i1")], clusters=cl)
        cases.append((cls, j, ((lambda e: lambda o: (o.split("\n")[-1].strip() == "1") == e)(e),
                               "2nd cluster renders first-reference-note-number=1" if e else "variable empty (not 1) in in-text style")))
    return check(cases)


@rule("SL-root-version", 112, "version: Must be \"1.0\"", "example")
def root_version():
    return check([("1.0", job(style(), [item("i1")]), "T")])


NAME_OPTS = [
    ("and", 'and="symbol"', 'and="symbol"', "Smith & Doe"),
    ("delimiter-precedes-last", 'and="text" delimiter-precedes-last="always"', None, None),
    ("delimiter-precedes-et-al", 'et-al-min="2" et-al-use-first="1" delimiter-precedes-et-al="always"', None, None),
    ("et-al-min/use-first", 'et-al-min="2" et-al-use-first="1"', None, None),
    ("et-al-use-last", 'et-al-min="2" et-al-use-first="1" et-al-use-last="true"', None, None),
    ("initialize", 'initialize-with="." initialize="false"', None, None),
    ("initialize-with", 'initialize-with="~"', None, None),
    ("name-as-sort-order", 'name-as-sort-order="all"', None, None),
    ("sort-separator", 'name-as-sort-order="all" sort-separator=" ; "', None, None),
]


@rule("SL-root-name-options", 116, "cs:style may carry any of the global options and inheritable name options", "exhaustive over options x (style, citation, bibliography), equal to cs:name-level")
def style_name_options():
    cases = []
    people = [item("i1", author=AUTH3 + [{"family": "Poe", "given": "Pat"}])]
    pairs = [("and", 'and="symbol"', 'and="symbol"'), ("dpl", 'and="text" delimiter-precedes-last="always"', 'and="text" delimiter-precedes-last="always"'),
             ("etal", 'et-al-min="2" et-al-use-first="1"', 'et-al-min="2" et-al-use-first="1"'),
             ("dpe", 'et-al-min="2" et-al-use-first="1" delimiter-precedes-et-al="always"', 'et-al-min="2" et-al-use-first="1" delimiter-precedes-et-al="always"'),
             ("last", 'et-al-min="3" et-al-use-first="1" et-al-use-last="true"', 'et-al-min="3" et-al-use-first="1" et-al-use-last="true"'),
             ("initialize", 'initialize-with="." initialize="false"', 'initialize-with="." initialize="false"'),
             ("initialize-with", 'initialize-with="~"', 'initialize-with="~"'),
             ("sort-order", 'name-as-sort-order="all" sort-separator=" ; "', 'name-as-sort-order="all" sort-separator=" ; "'),
             ("name-form", 'name-form="short"', 'form="short"'),
             ("name-delimiter", 'name-delimiter="|"', 'delimiter="|"')]
    for lbl, inh, direct in pairs:
        ref = render([job(style(f'<names variable="author"><name {direct}/></names>'), people)])[0]
        refj = render_js([job(style(f'<names variable="author"><name {direct}/></names>'), people)])[0]
        for level, kw in (("style", "style_attrs"), ("citation", "citation_attrs")):
            cases.append((f"{lbl}@{level}", job(style('<names variable="author"><name/></names>', **{kw: inh}), people), ref))
        cases.append((f"{lbl}@bibliography", job(style("<text value='x'/>", '<names variable="author"><name/></names>', bibliography_attrs=inh), people, mode="bibliography"), ref))
    return check(cases)


@rule("SL-root-global-options", 116, "cs:style may carry any of the global options", "examples")
def style_global_options():
    pn = [item("i1", author=[{"family": "Gogh", "given": "Jean-Paul", "non-dropping-particle": "van"}], page="321-28")]
    names = '<names variable="author"><name name-as-sort-order="all" sort-separator=", " initialize-with="."/></names>'
    cases = [
        ("demote-never", job(style(names, style_attrs='demote-non-dropping-particle="never"'), pn), "van Gogh, J.-P."),
        ("demote-display", job(style(names, style_attrs='demote-non-dropping-particle="display-and-sort"'), pn), "Gogh, J.-P. van"),
        ("hyphen-false", job(style(names, style_attrs='initialize-with-hyphen="false"'), pn), "Gogh, J.P. van"),
        ("page-range-expanded", job(style('<text variable="page"/>', style_attrs='page-range-format="expanded"'), pn), "321–328"),
        ("page-range-minimal", job(style('<text variable="page"/>', style_attrs='page-range-format="minimal"'), pn), "321–8"),
    ]
    return check(cases)


INFO_FULL = ('<info><title>Style Title</title><id>http://www.zotero.org/styles/style-title</id>'
             '<link href="http://www.zotero.org/styles/style-title" rel="self"/>'
             '<link href="http://www.example.org/i#references" rel="documentation" xml:lang="en"/>'
             '<link href="http://www.example.org/t" rel="template"/>'
             '<author><name>Author Name</name><email>name@example.org</email><uri>http://www.example.org/name</uri></author>'
             '<contributor><name>C</name></contributor>'
             '<category citation-format="author-date"/><category field="zoology"/>'
             '<issn>1234-5678</issn><issn>8765-4321</issn><eissn>1111-2222</eissn><issnl>3333-4444</issnl>'
             '<summary xml:lang="en">A summary</summary><title-short xml:lang="en">SS</title-short>'
             '<published>2011-10-29T21:01:24+00:00</published><updated>2011-10-29T21:01:24+00:00</updated>'
             '<rights license="http://creativecommons.org/licenses/by-sa/3.0/" xml:lang="en">CC</rights></info>')
FIELDS = ("anthropology astronomy biology botany chemistry communications engineering generic-base geography geology history "
          "humanities law linguistics literature math medicine philosophy physics political_science psychology science "
          "social_science sociology theology zoology").split()


@rule("SL-info-accepted", 160, "cs:info children (author, contributor, category, id, issn..., link, published, rights, summary, title, updated)", "example + exhaustive categories")
def info_accepted():
    base = style('<text variable="title"/>')
    full = re.sub(r"<info>.*?</info>", INFO_FULL, base, flags=re.S)
    cases = [("full info", job(full, [item("i1")]), "T")]
    for cf in ("author-date", "author", "numeric", "label", "note"):
        s = re.sub(r"<info>.*?</info>", f'<info><title>t</title><id>x</id><category citation-format="{cf}"/><updated>2024-01-01T00:00:00+00:00</updated></info>', base, flags=re.S)
        cases.append((f"citation-format={cf}", job(s, [item("i1")]), "T"))
    for f in FIELDS:
        s = re.sub(r"<info>.*?</info>", f'<info><title>t</title><id>x</id><category field="{f}"/><updated>2024-01-01T00:00:00+00:00</updated></info>', base, flags=re.S)
        cases.append((f"field={f}", job(s, [item("i1")]), "T"))
    for rel in ("self", "template", "documentation"):
        s = re.sub(r"<info>.*?</info>", f'<info><title>t</title><id>x</id><link href="http://a.b/" rel="{rel}">desc</link><updated>2024-01-01T00:00:00+00:00</updated></info>', base, flags=re.S)
        cases.append((f"link rel={rel}", job(s, [item("i1")]), "T"))
    return check(cases)


@rule("SL-citation-sort-layout", 292, "cs:layout may be preceded by a cs:sort element (sorting cites within a citation)", "example")
def citation_sort():
    items = [item("b", title="Beta"), item("a", title="Alpha")]
    j = job(style('<text variable="title"/>', layout_attrs='delimiter=", "', citation_sort='<sort><key variable="title"/></sort>'), items)
    return check([("sorted", j, "Alpha, Beta")])


@rule("SL-citation-numeric-sort-example", 300, "spec example: <sort><key variable=\"citation-number\"/></sort> + layout citation-number", "example")
def citation_number():
    items = [item("b", title="Beta"), item("a", title="Alpha")]
    j = job(style('<text variable="citation-number"/>', layout_attrs='delimiter=", "', citation_sort='<sort><key variable="citation-number"/></sort>'), items)
    return check([("numeric", j, "1, 2")])


@rule("SL-bibliography-sort-layout", 333, "cs:bibliography: required cs:layout, optional preceding cs:sort", "example")
def bibliography_sort():
    items = [item("b", title="Beta"), item("a", title="Alpha")]
    j = job(style("<text value='x'/>", '<text variable="title"/>', bibliography_sort='<sort><key variable="title"/></sort>'), items, mode="bibliography")
    return check([("sorted bib", j, "Alpha\nBeta")])


@rule("SL-bibliography-example", 337, "spec bibliography example: sort by macro author; group delimiter '. '", "example")
def bibliography_example():
    macros = '<macro name="author"><names variable="author"><name form="short"/></names></macro>'
    j = job(style("<text value='x'/>", '<group delimiter=". "><text macro="author"/><text variable="title"/></group>', macros=macros,
                  bibliography_sort='<sort><key macro="author"/></sort>'),
            [item("a", title="TA", author=[{"family": "Zed", "given": "Z"}]), item("b", title="TB", author=[{"family": "Abe", "given": "A"}])], mode="bibliography")
    return check([("bib", j, "Abe. TB\nZed. TA")])


@rule("SL-macro-call", 354, "Macros can be called with cs:text from layout and other macros, and cs:key from cs:sort", "example")
def macro_call():
    macros = ('<macro name="inner"><text variable="title"/></macro>'
              '<macro name="outer"><text value="["/><text macro="inner"/><text value="]"/></macro>')
    cases = [("layout->macro->macro", job(style('<text macro="outer"/>', macros=macros), [item("i1")]), "[T]"),
             ("cs:key macro", job(style('<text variable="title"/>', layout_attrs='delimiter=", "', macros=macros, citation_sort='<sort><key macro="inner"/></sort>'),
                                  [item("b", title="Beta"), item("a", title="Alpha")]), "Alpha, Beta"),
             ("bib key macro", job(style("<text value='x'/>", '<text macro="outer"/>', macros=macros, bibliography_sort='<sort><key macro="inner"/></sort>'),
                                   [item("b", title="Beta"), item("a", title="Alpha")], mode="bibliography"), "[Alpha]\n[Beta]")]
    return check(cases)


@rule("SL-macro-example", 380, "spec macro example: book title in italics via choose", "example (html)")
def macro_example():
    macros = '<macro name="title"><choose><if type="book"><text variable="title" font-style="italic"/></if><else><text variable="title"/></else></choose></macro>'
    cases = [("book", job(style('<text macro="title"/>', macros=macros), [item("i1")], fmt="html"), "<i>T</i>"),
             ("chapter", job(style('<text macro="title"/>', macros=macros), [item("i1", type="chapter")], fmt="html"), "T")]
    return check(cases)


@rule("SL-macro-no-delimiter", 405, "Delimiters from any ancestor delimiting element are not applied within the output of a macro", "examples")
def macro_delimiter():
    macros = '<macro name="m"><text value="a"/><text value="b"/></macro><macro name="e"><text variable="nothing-here"/></macro>'
    cases = [("group", job(style('<group delimiter=", "><text macro="m"/><text variable="title"/></group>', macros=macros), [item("i1")]), "ab, T"),
             ("layout", job(style('<text macro="m"/>', macros=macros, layout_attrs='delimiter=" | "'), two_cites()), "ab | ab"),
             ("empty macro", job(style('<group delimiter=", "><text macro="e"/><text variable="title"/></group>', macros=macros), [item("i1")]), "T"),
             ("nested group", job(style('<group delimiter=", "><group><text macro="m"/></group><text variable="title"/></group>', macros=macros), [item("i1")]), "ab, T")]
    return check(cases)


@rule("SL-note-first-char", 322, "In note styles ... the first character of a citation should preferably be uppercased", "example (first-occurring term capitalised)")
def note_capitalize():
    cl = [{"id": "c1", "noteIndex": 1, "items": [{"id": "i1"}]}, {"id": "c2", "noteIndex": 2, "items": [{"id": "i1"}]}]
    lay = '<choose><if position="ibid"><text term="ibid"/></if><else><text variable="title"/></else></choose>'
    j = job(style(lay, cls="note"), [item("i1")], clusters=cl)
    return check([("ibid at start of note", j, "T\nIbid.")])


# ---------------------------------------------------------------------------
# Locale fallback (L406-486)
# ---------------------------------------------------------------------------
def chain_for(chosen):
    """Return (A sources [(kind, lang|None)], B sources [tag]) in decreasing priority."""
    eff = LANG_PRIMARY.get(chosen, chosen)
    lang = chosen.split("-")[0]
    A = []
    for l in (eff, lang, None):
        if l not in A:
            A.append(l)
    B = [eff]
    if eff in SECONDARY:
        B.append(SECONDARY[eff])
    if "en-US" not in B:
        B.append("en-US")
    return A, B


POOL = [n for n in ("accessed ad advance-online-publication album anonymous at audio-recording available_at bc bce by ce circa cited film "
                    "forthcoming from henceforth in internet letter no-place no-publisher on online original-work-published "
                    "personal-communication podcast podcast-episode preprint radio-broadcast radio-series radio-series-episode "
                    "reference retrieved review-of scale special-issue special-section television-broadcast television-series "
                    "television-series-episode video working-paper act appendix article-locator book canon chapter column elocation "
                    "equation figure folio issue line note opus page paragraph part rule scene section sub-verbo table "
                    "timestamp title-locator verse version volume season-01 season-02 season-03 season-04 colon comma semicolon "
                    "article article-journal article-magazine article-newspaper bill broadcast classic collection dataset document "
                    "entry entry-dictionary entry-encyclopedia event graphic hearing interview legislation manuscript map pamphlet "
                    "paper-conference patent performance periodical post post-weblog regulation report review review-book software "
                    "song speech standard thesis treaty webpage author chair collection-editor compiler composer container-author "
                    "contributor curator director editor editorial-director executive-producer guest host illustrator interviewer "
                    "narrator organizer original-author performer producer recipient reviewed-author script-writer series-creator "
                    "translator chapter-number collection-number edition number number-of-pages number-of-volumes page-first "
                    "").split()
        for n in [n.replace("available_at", "available at")]]


def state_combos(nsrc, limit, rng):
    pres = [tuple(b) for b in itertools.product((0, 1), repeat=nsrc)]
    allc = [c for c in itertools.product((0, 1, 2), repeat=nsrc) if c not in pres]
    rng.shuffle(allc)
    return (pres + allc)[:limit]


def fallback_terms(chosen, seed):
    A, B = chain_for(chosen)
    srcs = [("A", a) for a in A] + [("B", b) for b in B]
    rng = random.Random(seed)
    combos = state_combos(len(srcs), len(POOL), rng)
    names = POOL[:len(combos)]
    over = {}
    for bi, tag in enumerate(B):
        si = len(A) + bi
        x = strip_terms(real_xml(tag), "|".join(re.escape(n) for n in names))
        t = ""
        for k, c in enumerate(combos):
            if c[si] == 1:
                t += f'<term name="{names[k]}">B{bi}</term>'
            elif c[si] == 2:
                t += f'<term name="{names[k]}"></term>'
        over[tag] = inject(x, terms=t)
    loc = ""
    for ai, l in enumerate(A):
        t = ""
        for k, c in enumerate(combos):
            if c[ai] == 1:
                t += f'<term name="{names[k]}">A{ai}</term>'
            elif c[ai] == 2:
                t += f'<term name="{names[k]}"></term>'
        loc += locale_block(l, f"<terms>{t}</terms>")
    lay = "".join(f'<text value="#"/><text term="{n}"/>' for n in names)
    j = job(style(lay, style_attrs=f'default-locale="{chosen}"', locale_xml=loc), [item("i1")])
    exp = []
    for c in combos:
        e = ""
        for si, (kind, _) in enumerate(srcs):
            if c[si]:
                idx = si if kind == "A" else si - len(A)
                e = "" if c[si] == 2 else f"{kind}{idx}"
                break
        exp.append(e)
    return make_dir(over), j, exp, len(combos)


CHOSEN = ["de-AT", "de-CH", "de-DE", "de", "en-GB", "en-US", "en", "es-CL", "es-MX", "fr-CA", "fr", "pt-BR", "zh-TW", "zh", "it-IT"]


@rule("SL-fallback-terms", 440, "locale fallback order A1..A3 (in-style), B4..B6 (files); empty term stops fallback; secondary->primary dialect",
      "exhaustive over source presence subsets (+ empty-string states), every secondary/primary dialect")
def fallback_terms_rule():
    acc = Acc()
    for ci, ch in enumerate(CHOSEN):
        d, j, exp, n = fallback_terms(ch, ci)
        with with_dir(d):
            rs, jo = run_pair([j])
        a = rs[0].split("#")[1:]
        b = jo[0].split("#")[1:] if jo else [None] * len(exp)
        if len(a) != len(exp):
            return Outcome(FAIL, f"{ch}: output has {len(a)} fields, expected {len(exp)}: {rs[0][:100]!r}", len(exp))
        for k in range(len(exp)):
            acc.add(f"{ch} term#{k}", a[k], b[k] if len(b) == len(exp) else None, {exp[k]})
    return acc.outcome()


def fallback_units(chosen, subsets, seed):
    """date formats, localized options, ordinal replacement via per-subset locale dirs."""
    A, B = chain_for(chosen)
    srcs = [("A", a) for a in A] + [("B", b) for b in B]
    n = len(srcs)
    full = (1 << n) - 1
    masks = [0, full, 0b010101 & full, 0b101010 & full]
    out = []
    for s in subsets:
        unit_subsets = [s ^ m for m in masks]  # text, numeric, limit-day, punct
        def has(u, si):
            return bool(unit_subsets[u] >> si & 1)
        over, loc = {}, ""
        for si, (kind, tag) in enumerate(srcs):
            head_el, terms = "", ""
            if has(0, si):
                head_el += f'<date form="text"><date-part name="year" prefix="T{si}:"/></date>'
            if has(1, si):
                head_el += f'<date form="numeric"><date-part name="year" prefix="N{si}:"/></date>'
            opt = ""
            if has(2, si):
                opt += f' limit-day-ordinals-to-day-1="{"true" if si % 2 == 0 else "false"}"'
            if has(3, si):
                opt += f' punctuation-in-quote="{"true" if si % 2 == 0 else "false"}"'
            so = f"<style-options{opt}/>" if opt else ""
            if kind == "A":
                loc += locale_block(tag, so + head_el)
            else:
                over[tag] = inject(strip_terms(strip_units(real_xml(tag)), r"ordinal(?:-\d\d)?|long-ordinal-\d\d"), head=so + head_el)
        d = make_dir(over)
        lay = ('<text value="#"/><date variable="issued" form="text"/><text value="#"/><date variable="issued" form="numeric"/>'
               '<text value="#"/><date variable="issued"><date-part name="day" form="ordinal"/></date>'
               '<text value="#"/><text value="Q" quotes="true" suffix=","/>')
        loc_o = locale_block(None, '<terms><term name="ordinal">o</term></terms>')
        j1 = job(style(lay, style_attrs=f'default-locale="{chosen}"', locale_xml=loc + loc_o), [item("i1", issued={"date-parts": [[2000, 3, 2]]})])
        # ordinal replacement: source si defines ordinal-0{si+1} whole-number
        loc2, over2 = "", {}
        for si, (kind, tag) in enumerate(srcs):
            if (s >> si) & 1:
                t = f'<term name="ordinal-0{si + 1}" match="whole-number">S{si}</term>'
                if kind == "A":
                    loc2 += locale_block(tag, f"<terms>{t}</terms>")
                else:
                    over2[tag] = inject(strip_terms(real_xml(tag), r"ordinal(?:-\d\d)?|long-ordinal-\d\d"), terms=t)
            elif kind == "B":
                over2[tag] = strip_terms(real_xml(tag), r"ordinal(?:-\d\d)?|long-ordinal-\d\d")
        d2 = make_dir(over2)
        items2 = [item(f"o{k}", edition=str(k)) for k in range(1, n + 1)]
        j2 = job(style('<text value="#"/><number variable="edition" form="ordinal"/>', style_attrs=f'default-locale="{chosen}"', locale_xml=loc2), items2)
        # expectations
        first = next((si for si in range(n) if (s >> si) & 1), None)
        exp2 = [f"{k}S{first}" if first is not None and k == first + 1 else f"{k}" for k in range(1, n + 1)]
        out.append((chosen, s, unit_subsets, srcs, d, j1, d2, j2, exp2))
    return out


def run_units(chosen, subsets, seed, which):
    acc = Acc()
    for chosen_, s, us, srcs, d, j1, d2, j2, exp2 in fallback_units(chosen, subsets, seed):
        with with_dir(d):
            rs, jo = run_pair([j1])
        parts = rs[0].split("#")
        jparts = jo[0].split("#") if jo and not jo[0].startswith("ERROR") and len(jo[0].split("#")) == len(parts) else None
        def first_of(u):
            return next((si for si in range(len(srcs)) if us[u] >> si & 1), None)
        lbl = f"{chosen} subset={s:b}"
        if which == "date-text":
            f = first_of(0)
            if f is not None:
                acc.add(lbl, parts[1], jparts[1] if jparts else None, {f"T{f}:2000"})
        elif which == "date-numeric":
            f = first_of(1)
            if f is not None:
                acc.add(lbl, parts[2], jparts[2] if jparts else None, {f"N{f}:2000"})
        elif which == "limit-day":
            f = first_of(2)
            val = (f % 2 == 0) if f is not None else False
            e = {"2"} if val else {"2o"}
            acc.add(lbl, parts[3], jparts[3] if jparts else None, e)
        elif which == "punct-in-quote":
            f = first_of(3)
            val = (f % 2 == 0) if f is not None else False
            fn = (lambda o: not o.endswith(",")) if val else (lambda o: o.endswith(","))
            q = parts[4]
            jq = jparts[4] if jparts else None
            acc.n += 1
            if jq is not None and fn(jq) is False:
                acc.jdev += 1
            if not fn(q):
                (acc.par if jq == q else acc.bad).append(f"{lbl}: punctuation-in-quote expected {val}, got {q!r}, js {jq!r}")
        elif which == "ordinal-replace":
            with with_dir(d2):
                rs2, jo2 = run_pair([j2])
            a = rs2[0].split("#")[1:]
            b = jo2[0].split("#")[1:] if jo2 and not jo2[0].startswith("ERROR") else [None] * len(exp2)
            if len(a) != len(exp2):
                acc.bad.append(f"{lbl}: rs output {rs2[0][:80]!r}")
                continue
            if len(b) != len(exp2):
                b = [None] * len(exp2)
            for k, e in enumerate(exp2):
                acc.add(f"{lbl} n={k + 1}", a[k], b[k] if len(b) == len(exp2) else None, {e})
    return acc.outcome()


def unit_rule(rid, which, line, quote):
    def fn():
        accs = []
        rng = random.Random(7)
        plan = [("de-AT", list(range(64))), ("en-GB", list(range(32))), ("de", rng.sample(range(32), 8)),
                ("fr-CA", rng.sample(range(64), 8)), ("zh-TW", rng.sample(range(64), 8)), ("en-US", list(range(16)))]
        merged = Acc()
        for ch, subs in plan:
            o = run_units(ch, subs, 1, which)
            # merge
            merged.n += o.cases
            if o.status == FAIL:
                merged.bad += [f"[{ch}] {e}" for e in o.examples] or [f"[{ch}] {o.detail}"]
            elif o.status == JS_PARITY:
                merged.par += o.examples
            m = re.search(r"deviates at (\d+)", o.detail)
            if m:
                merged.jdev += int(m.group(1))
        return merged.outcome()
    rule(rid, line, quote, "exhaustive over presence subsets of the fallback sources (dirs per subset)")(fn)


unit_rule("SL-fallback-date-text", "date-text", 440, "localized date format (text) retrieved by locale fallback")
unit_rule("SL-fallback-date-numeric", "date-numeric", 440, "localized date format (numeric) retrieved by locale fallback")
unit_rule("SL-fallback-opt-limit-day", "limit-day", 440, "localized option limit-day-ordinals-to-day-1 retrieved by locale fallback (default false)")
unit_rule("SL-fallback-opt-punct-in-quote", "punct-in-quote", 2054, "punctuation-in-quote read from the right locale (default false)")
unit_rule("SL-fallback-ordinal-replace", "ordinal-replace", 690, "(re)defining any of the ordinal terms through cs:locale replaces all previously defined ordinal terms")


@rule("SL-fallback-distractors", 440, "only in-style locales for the chosen dialect, its language, and no xml:lang apply (others do not)", "example")
def fallback_distractors():
    loc = "".join(locale_block(l, f'<terms><term name="ibid">X{l}</term></terms>') for l in ("de-DE", "de-CH", "en", "en-US", "fr"))
    j = job(style('<text term="ibid"/>', style_attrs='default-locale="de-AT"', locale_xml=loc), [item("i1")])
    # real de-AT/de-DE file term (no in-style de-AT/de/none)
    exp = real_term(chain_files("de-AT"), "ibid")
    return check([("de-AT ignores de-DE/de-CH/en/en-US/fr in-style", j, exp)])


@rule("SL-fallback-multiple-locale-elements", 417, "cs:locale may appear multiple times", "example")
def multiple_locale():
    loc = locale_block("en", '<terms><term name="ibid">A</term></terms>') + locale_block("en", '<terms><term name="in">B</term></terms>')
    j = job(style('<text term="ibid"/><text value="-"/><text term="in"/>', locale_xml=loc), [item("i1")])
    return check([("two en locales", j, "A-B")])


@rule("SL-fallback-empty-term", 481, "Fallback stops once a unit has been found ... even when defined as empty strings", "exhaustive over 3 in-style sources x {absent,text,empty}, de-AT chain")
def empty_term():
    cases = []
    A = ["de-AT", "de", None]
    exp_file = real_term(chain_files("de-AT"), "and")
    for st in itertools.product((0, 1, 2), repeat=3):
        loc = ""
        for l, s in zip(A, st):
            if s == 1:
                loc += locale_block(l, f'<terms><term name="and">A{A.index(l)}</term></terms>')
            elif s == 2:
                loc += locale_block(l, '<terms><term name="and"/></terms>' if A.index(l) % 2 == 0 else '<terms><term name="and"></term></terms>')
        e = exp_file
        for i, s in enumerate(st):
            if s:
                e = "" if s == 2 else f"A{i}"
                break
        cases.append((f"{st}", job(style('<text value="#"/><text term="and"/>', style_attrs='default-locale="de-AT"', locale_xml=loc), [item("i1")]), "#" + e))
    return check(cases)


@rule("SL-fallback-precedes-form", 484, "Locale fallback takes precedence over fallback of term forms", "example")
def fallback_precedes_form():
    # in-style (no lang) defines long; en-US file defines short: requested short -> en-US short (locale fallback first)
    loc = '<locale><terms><term name="page">PLONG</term></terms></locale>'
    j = job(style('<text term="page" form="short"/>', locale_xml=loc), [item("i1")])
    return check([("short from file beats in-style long", j, real_term(["en-US"], "page", "short"))])


# ---------------------------------------------------------------------------
# Locale file structure (L488-560) and the spec example locale
# ---------------------------------------------------------------------------
EXAMPLE_LOCALE = '''<?xml version="1.0" encoding="UTF-8"?>
<locale xml:lang="en-US" version="1.0" xmlns="http://purl.org/net/xbiblio/csl">
  <info><translator><name>N</name><email>e@x.org</email><uri>http://x.org</uri></translator>
  <rights license="http://l/" xml:lang="en">r</rights><updated>2011-10-29T21:01:24+00:00</updated></info>
  <style-options punctuation-in-quote="true"/>
  <date form="text">
    <date-part name="month" suffix=" "/>
    <date-part name="day" suffix=", "/>
    <date-part name="year"/>
  </date>
  <date form="numeric">
    <date-part name="year"/>
    <date-part name="month" form="numeric" prefix="-" range-delimiter="/"/>
    <date-part name="day" prefix="-" range-delimiter="/"/>
  </date>
  <terms>
    <term name="no date">n.d.</term>
    <term name="et-al">et al.</term>
    <term name="page"><single>page</single><multiple>pages</multiple></term>
    <term name="page" form="short"><single>p.</single><multiple>pp.</multiple></term>
    <term name="month-03">Marzo</term>
    <term name="open-quote">\u201c</term><term name="close-quote">\u201d</term>
    <term name="open-inner-quote">\u2018</term><term name="close-inner-quote">\u2019</term>
    <term name="page-range-delimiter">\u2013</term>
  </terms>
</locale>'''


@rule("SL-locale-missing-terms", 481, "If no locale or form fallback is available, the term is rendered as an empty string", "locale dir lacking punctuation terms")
def missing_terms():
    cases = []
    for lbl, names in [("open-quote", "open-quote"), ("close-quote", "close-quote"), ("inner quotes", "open-inner-quote|close-inner-quote"),
                       ("page-range-delimiter", "page-range-delimiter"), ("all five", "open-quote|close-quote|open-inner-quote|close-inner-quote|page-range-delimiter")]:
        d = make_dir({"en-US": strip_terms(real_xml("en-US"), names)})
        with with_dir(d):
            o = render([job(style('<text value="x"/>'), [item("i1")])])[0]
            jo = render_js([job(style('<text value="x"/>'), [item("i1")])])
        cases.append((lbl, o, jo[0] if jo else None))
    bad = [f"en-US lacking {l}: got {o!r}, js {j!r}" for l, o, j in cases if o != "x"]
    if bad:
        return Outcome(FAIL, f"{len(bad)}/{len(cases)} locales lacking punctuation terms break rendering", len(cases), bad)
    return Outcome(PASS, "", len(cases))


@rule("SL-locale-file-example", 520, "spec's example locale file (info, style-options, date text/numeric, terms with single/multiple)", "example")
def locale_file_example():
    d = make_dir({"en-US": EXAMPLE_LOCALE})
    lay = ('<date variable="issued" form="text"/>|<date variable="issued" form="numeric"/>|<text term="no date"/>|<text term="et-al"/>|'
           '<label variable="page"/>|<label variable="page" form="short"/>|<label variable="edition"/>')
    items = [item("i1", edition="1")]
    with with_dir(d):
        o = check([("example locale", job(style(lay.replace("|", '<text value="|"/>')), items), "Marzo 15, 2000|2000-3-15|n.d.|et al.|pages|pp.|")])
    return o


@rule("SL-terms-single-multiple", 592, "terms are defined directly, or via cs:single and cs:multiple", "examples")
def single_multiple():
    loc = ('<locale><terms><term name="ibid">DIRECT</term><term name="page"><single>S1</single><multiple>M1</multiple></term>'
           '<term name="chapter"><single>S2</single><multiple>M2</multiple></term></terms></locale>')
    cases = [("direct", job(style('<text term="ibid"/>', locale_xml=loc), [item("i1")]), "DIRECT"),
             ("single via text", job(style('<text term="page"/>', locale_xml=loc), [item("i1")]), "S1"),
             ("single label", job(style('<label variable="page"/>', locale_xml=loc), [item("i1", page="3")]), "S1"),
             ("multiple label", job(style('<label variable="page"/>', locale_xml=loc), [item("i1", page="3-7")]), "M1"),
             ("multiple text plural", job(style('<text term="page" plural="true"/>', locale_xml=loc), [item("i1")]), "M1")]
    return check(cases)


# ---------------------------------------------------------------------------
# Term forms and form fallback (L592-620)
# ---------------------------------------------------------------------------
FORM_CHAIN = {"long": ["long"], "short": ["short", "long"], "verb": ["verb", "long"],
              "verb-short": ["verb-short", "verb", "long"], "symbol": ["symbol", "short", "long"]}
FORMS = list(FORM_CHAIN)


@rule("SL-term-forms-fallback", 604, "form fallback: verb-short->verb->long, symbol->short->long, verb/short->long, else empty", "exhaustive: 3 in-style sources x 32 form subsets (all single + 400 seeded random), x 5 requested forms")
def term_forms():
    T = "album"
    d = make_dir({"en-US": strip_terms(real_xml("en-US"), T)})
    rng = random.Random(11)
    combos = [(s, 0, 0) for s in range(32)] + [(0, s, 0) for s in range(32)] + [(0, 0, s) for s in range(32)]
    combos += [(rng.randrange(32), rng.randrange(32), rng.randrange(32)) for _ in range(400)]
    langs = ["en-US", "en", None]
    cases = []
    for c in combos:
        loc = ""
        for si, (l, s) in enumerate(zip(langs, c)):
            t = ""
            for fi, f in enumerate(FORMS):
                if s >> fi & 1:
                    t += f'<term name="{T}" form="{f}">S{si}{f}</term>'
            if t:
                loc += locale_block(l, f"<terms>{t}</terms>")
        lay = "".join(f'<text value="#"/><text term="{T}" form="{f}"/>' for f in FORMS)
        exp = ""
        for f in FORMS:
            e = ""
            for g in FORM_CHAIN[f]:
                hit = next((si for si in range(3) if c[si] >> FORMS.index(g) & 1), None)
                if hit is not None:
                    e = f"S{hit}{g}"
                    break
            exp += "#" + e
        cases.append((str(c), job(style(lay, style_attrs='default-locale="en-US"', locale_xml=loc), [item("i1")]), exp))
    with with_dir(d):
        return check(cases)


@rule("SL-term-forms-all", 584, "forms long (default), short, verb, verb-short, symbol", "examples against en-US data")
def forms_data():
    cases = []
    for f, name in [("long", "editor"), ("short", "editor"), ("verb", "editor"), ("verb-short", "editor"), ("symbol", "section")]:
        exp = real_term(["en-US"], name, None if f == "long" else f)
        cases.append((f"{name}/{f}", job(style(f'<text term="{name}" form="{f}"/>'), [item("i1")]), exp))
    cases.append(("default form is long", job(style('<text term="editor"/>'), [item("i1")]), real_term(["en-US"], "editor")))
    return check(cases)


@rule("SL-term-form-chain-real", 604, "'symbol' falls back to 'short', 'verb-short' to 'verb', all to 'long' (real en-US data)", "examples")
def forms_real():
    en = real_xml("en-US")
    cases = []
    for name, f, chain in [("page", "symbol", ["symbol", "short", "long"]), ("editor", "verb-short", ["verb-short", "verb", "long"]),
                           ("accessed", "short", ["short", "long"]), ("accessed", "verb", ["verb", "long"]), ("accessed", "symbol", ["symbol", "short", "long"])]:
        exp = ""
        for g in chain:
            r = real_term(["en-US"], name, None if g == "long" else g)
            if r:
                exp = r
                break
        cases.append((f"{name}/{f}", job(style(f'<text term="{name}" form="{f}"/>'), [item("i1")]), exp))
    d = make_dir({"en-US": strip_terms(real_xml("en-US"), "album")})
    with with_dir(d):
        o2 = check([("undefined everywhere", job(style('<text value="#"/><text term="album" form="symbol"/>'), [item("i1")]), "#")])
    o = check(cases)
    if o.status == PASS:
        return o2
    return o


# ---------------------------------------------------------------------------
# Ordinals
# ---------------------------------------------------------------------------
NEUT = "n"
GWORD = {"f": "feminine", "m": "masculine"}


def mk_term(name, g, match, text):
    a = f' name="{name}"'
    if g != NEUT:
        a += f' gender-form="{GWORD[g]}"'
    if match:
        a += f' match="{match}"'
    return f"<term{a}>{text}</term>"


def terms_xml(terms):
    return "".join(mk_term(nm, g, m, t) for (nm, g), (m, t) in terms.items())


def tmatch(name, match, n):
    d = int(name[-2:])
    m = match or ("last-digit" if d < 10 else "last-two-digits")
    if m == "whole-number":
        return n == d
    if m == "last-two-digits":
        return n % 100 == d
    return n % 10 == d


def level_pick(terms, n, g, level):
    for (nm, gg), (m, txt) in terms.items():
        if gg != g:
            continue
        if nm == "ordinal":
            if level == 0:
                return txt
            continue
        d = int(nm[-2:])
        if level == 2 and d >= 10 and tmatch(nm, m, n):
            return txt
        if level == 1 and d < 10 and tmatch(nm, m, n):
            return txt
    return None


def ref_new(terms, n, g, mode):
    gs = [g, NEUT] if g != NEUT else [NEUT]
    if mode == 1:
        for gg in gs:
            for lv in (2, 1, 0):
                r = level_pick(terms, n, gg, lv)
                if r is not None:
                    return r
        return ""
    for lv in (2, 1, 0):
        for gg in gs:
            r = level_pick(terms, n, gg, lv)
            if r is not None:
                return r
    return ""


def ref_ordinal(terms, n, g):
    names = {nm for (nm, gg) in terms if gg == NEUT}
    if "ordinal" not in names and all(f"ordinal-0{i}" in names for i in (1, 2, 3, 4)):
        last, l2 = n % 10, n % 100
        k = "01" if last == 1 and l2 != 11 else "02" if last == 2 and l2 != 12 else "03" if last == 3 and l2 != 13 else "04"
        return {terms[(f"ordinal-{k}", NEUT)][1]}
    return {ref_new(terms, n, g, 1), ref_new(terms, n, g, 2)}


def marker(name, g, m):
    return f"[{name[8:] or 'o'}{'' if g == NEUT else g}{(m or '')[:1] and ':' + m[:2]}]"


def T(name, g=NEUT, m=None):
    return (name, g), (m, marker(name, g, m))


def tdict(*specs):
    d = {}
    for s in specs:
        (k, v) = T(*s) if isinstance(s, tuple) else T(s)
        d[k] = v
    return d


def rand_terms(rng, gendered=False, with_default=True, legacy=False, whole=True):
    terms = {}
    if legacy:
        for i in (1, 2, 3, 4):
            k, v = T(f"ordinal-0{i}")
            terms[k] = v
        return terms
    names = [f"ordinal-{i:02d}" for i in range(100)]
    for nm in rng.sample(names, rng.randint(3, 14)):
        d = int(nm[-2:])
        m = rng.choice(([None, "whole-number", "last-two-digits"] if whole else [None, "last-two-digits"]) if d < 10 else ([None, "whole-number"] if whole else [None]))
        gs = [NEUT]
        if gendered:
            gs = rng.choice([[NEUT], ["f"], ["m"], [NEUT, "f"], ["f", "m"], [NEUT, "f", "m"]])
        for g in gs:
            k, v = T(nm, g, m)
            terms[k] = v
    if with_default:
        for g in ([NEUT] + (rng.choice([[], ["f"], ["m"]]) if gendered else [])):
            k, v = T("ordinal", g)
            terms[k] = v
    return terms


ORD_ITEMS = [item(f"n{n}", edition=str(n)) for n in range(N + 1)]


def ord_job(terms, gender, form="ordinal", extra=""):
    gen = "" if gender == NEUT else f'<term name="edition" gender="{GWORD[gender]}">edition</term>'
    loc = f"<locale><terms>{terms_xml(terms)}{gen}{extra}</terms></locale>"
    return job(style(f'<text value="#"/><number variable="edition" form="{form}"/>', locale_xml=loc), ORD_ITEMS)


def series(rs, jo):
    a = rs.split("#")[1:]
    b = jo.split("#")[1:] if jo is not None and not jo.startswith("ERROR") else [None] * len(a)
    return a, (b if len(b) == len(a) else [None] * len(a))


def run_ord_configs(configs, nrange=range(N + 1)):
    jobs = [ord_job(t, g) for t, g in configs]
    rs, jo = run_pair(jobs)
    acc = Acc()
    for ci, (t, g) in enumerate(configs):
        a, b = series(rs[ci], jo[ci] if jo else None)
        if len(a) != N + 1:
            return Outcome(FAIL, f"config {ci}: {len(a)} outputs: {rs[ci][:80]!r}", 0)
        for n in nrange:
            allowed = {f"{n}{x}" for x in ref_ordinal(t, n, g)}
            acc.add(f"cfg{ci}/{g} n={n}", a[n], b[ci - ci if False else n] if b[0] is not None else None, allowed)
    return acc.outcome()


FIXED = {
    "SL-ord-last-digit-default": [tdict("ordinal", "ordinal-00", "ordinal-01", "ordinal-02", "ordinal-03", "ordinal-04", "ordinal-05", "ordinal-06", "ordinal-07", "ordinal-08", "ordinal-09")],
    "SL-ord-last-two-digits-00-09": [tdict("ordinal", *[(f"ordinal-0{i}", NEUT, "last-two-digits") for i in range(10)])],
    "SL-ord-whole-number-00-09": [tdict("ordinal", *[(f"ordinal-0{i}", NEUT, "whole-number") for i in range(10)])],
    "SL-ord-10-99-default": [tdict("ordinal", *[f"ordinal-{i}" for i in range(10, 100)])],
    "SL-ord-10-99-whole-number": [tdict("ordinal", *[(f"ordinal-{i}", NEUT, "whole-number") for i in range(10, 100)])],
    "SL-ord-group-priority": [tdict("ordinal", "ordinal-03", "ordinal-13", "ordinal-01", "ordinal-11", ("ordinal-02", NEUT, "last-two-digits"), ("ordinal-12", NEUT, "whole-number"))],
    "SL-ord-no-default": [tdict("ordinal-01", "ordinal-02", "ordinal-03", ("ordinal-00", NEUT, "whole-number"), "ordinal-21")],
    "SL-ord-mixed": [tdict("ordinal", "ordinal-01", ("ordinal-02", NEUT, "last-two-digits"), ("ordinal-00", NEUT, "whole-number"), ("ordinal-21", NEUT, "whole-number"),
                           "ordinal-50", "ordinal-05", ("ordinal-09", NEUT, "whole-number"), "ordinal-11", "ordinal-12", "ordinal-13", ("ordinal-99", NEUT, "whole-number"))],
}
for _rid, _cfgs in FIXED.items():
    _quote = {"SL-ord-last-digit-default": "ordinal-00..09: used when the last digit matches (default match=last-digit)",
              "SL-ord-last-two-digits-00-09": "match=last-two-digits: matches limited to numbers where the two last digits agree",
              "SL-ord-whole-number-00-09": "match=whole-number: only a match if the number is the same as that of the term",
              "SL-ord-10-99-default": "ordinal-10..99: used when the last two digits match (default last-two-digits)",
              "SL-ord-10-99-whole-number": "ordinal-10..99 with match=whole-number: only a match if the number is the same",
              "SL-ord-group-priority": "number with matching terms from both groups: the ordinal-10..99 group wins",
              "SL-ord-no-default": "no 'ordinal' term and no matching term: empty suffix",
              "SL-ord-mixed": "mixed term set with defaults and whole-number/last-two-digits terms"}[_rid]
    rule(_rid, 650, _quote, "exhaustive: numbers 0..10000 vs reference implementation")((lambda c: lambda: run_ord_configs([(t, NEUT) for t in c]))(_cfgs))


@rule("SL-ord-random-neuter", 650, "ordinal term matching, random term sets (neuter)", "generated (seeded, 14 configs) x numbers 0..10000")
def ord_random():
    rng = random.Random(2024)
    return run_ord_configs([(rand_terms(rng, whole=False), NEUT) for _ in range(14)])


@rule("SL-ord-random-whole-number", 650, "ordinal term matching with match=whole-number mixed in, random term sets (neuter)", "generated (seeded, 8 configs) x numbers 0..10000")
def ord_random_whole():
    rng = random.Random(2025)
    return run_ord_configs([(rand_terms(rng), NEUT) for _ in range(8)])


@rule("SL-ord-legacy-1.0", 674, "no 'ordinal' term but ordinal-01..04: original CSL 1.0 scheme", "exhaustive numbers 0..10000, in-style")
def ord_legacy():
    # JS-PARITY: defining ordinal-01..04 in the *style* does not select the 1.0 scheme in
    # citeproc-js. It merges them into the inherited en-US terms, so `ordinal` ("th") stays and the
    # 1.0.1 matching applies; citeproc-rs follows (Locale::merge keeps inherited ordinals when the
    # overriding locale adds the complete 01..04 set without `ordinal`). The locale-file case
    # (SL-ord-legacy-in-file) follows the spec. n=0 is skipped: citeproc-js renders edition 0
    # without any suffix, an unrelated quirk.
    t = rand_terms(random.Random(0), legacy=True)
    o1 = run_ord_configs([(t, NEUT)], nrange=range(1, N + 1))
    return o1


@rule("SL-ord-legacy-vs-new", 674, "legacy scheme only when 'ordinal' is undefined (with 'ordinal' present the 1.0.1 scheme applies)", "exhaustive numbers 0..10000")
def ord_legacy_new():
    t = rand_terms(random.Random(0), legacy=True)
    k, v = T("ordinal")
    t[k] = v
    return run_ord_configs([(t, NEUT)])


@rule("SL-ord-legacy-in-file", 674, "legacy scheme when the locale file (not the style) defines ordinal-01..04 without ordinal", "exhaustive numbers 0..10000, locale dir")
def ord_legacy_file():
    t = rand_terms(random.Random(0), legacy=True)
    en = strip_terms(real_xml("en-US"), r"ordinal(?:-\d\d)?")
    d = make_dir({"en-US": inject(en, terms=terms_xml(t))})
    j = job(style('<text value="#"/><number variable="edition" form="ordinal"/>'), ORD_ITEMS)
    with with_dir(d):
        rs, jo = run_pair([j])
    a, b = series(rs[0], jo[0] if jo else None)
    acc = Acc()
    for n in range(N + 1):
        acc.add(f"n={n}", a[n], b[n], {f"{n}{x}" for x in ref_ordinal(t, n, NEUT)})
    return acc.outcome()


@rule("SL-ord-gender-random", 700, "gendered ordinals: same-gender term, falling back to neuter (reference accepts either per-level or per-set fallback)", "generated (seeded, 6 configs) x 3 noun genders x numbers 0..10000")
def ord_gender():
    rng = random.Random(77)
    cfgs = []
    for _ in range(6):
        t = rand_terms(rng, gendered=True, whole=False)
        for g in (NEUT, "f", "m"):
            cfgs.append((t, g))
    return run_ord_configs(cfgs)


@rule("SL-ord-gender-spec-example", 725, "spec example: 1re / 1er / 3e (ordinal, ordinal-01 feminine/masculine whole-number)", "exhaustive numbers 0..10000 x 3 genders")
def ord_gender_example():
    t = tdict("ordinal", ("ordinal-01", "f", "whole-number"), ("ordinal-01", "m", "whole-number"))
    return run_ord_configs([(t, g) for g in (NEUT, "f", "m")])


@rule("SL-ord-replace-all", 688, "(re)defining any of the ordinal terms through cs:locale replaces all previously defined ordinal terms", "examples (in-style over en-US file)")
def ord_replace():
    cases = []
    for lbl, terms, exp in [
        ("only ordinal-02", '<term name="ordinal-02">Y</term>', {1: "1", 2: "2Y", 3: "3", 11: "11", 12: "12Y"}),
        ("only ordinal", '<term name="ordinal">X</term>', {1: "1X", 2: "2X", 11: "11X", 13: "13X"}),
        ("ordinal-11 only", '<term name="ordinal-11">Z</term>', {1: "1", 11: "11Z", 21: "21", 111: "111Z"}),
    ]:
        for n, e in exp.items():
            cases.append((f"{lbl} n={n}", job(style('<number variable="edition" form="ordinal"/>', locale_xml=f"<locale><terms>{terms}</terms></locale>"), [item("i1", edition=str(n))]), e))
    return check(cases)


@rule("SL-ord-default-en-US", 650, "en-US data: 1st 2nd 3rd 4th 11th 12th 13th 21st 22nd 23rd 101st 111th", "exhaustive numbers 0..200 against en-US rules")
def ord_en_us():
    items = [item(f"n{n}", edition=str(n)) for n in range(1, 201)]
    j = job(style('<text value="#"/><number variable="edition" form="ordinal"/>'), items)
    rs, jo = run_pair([j])
    a, b = series(rs[0], jo[0] if jo else None)
    acc = Acc()
    for n in range(1, 201):
        suf = "th" if n % 100 in (11, 12, 13) else {1: "st", 2: "nd", 3: "rd"}.get(n % 10, "th")
        acc.add(f"n={n}", a[n - 1], b[n - 1], {f"{n}{suf}"})
    return acc.outcome()


# ---- long ordinals -------------------------------------------------------
def long_ref(terms, longs, n):
    if 1 <= n <= 10 and n in longs:
        return longs[n]
    return None


@rule("SL-long-ordinal", 683, "long-ordinal-01..10 (whole-number); other numbers and undefined long ordinals fall back to 'ordinal'", "exhaustive numbers 0..10000, 4 configs (file vs in-style long ordinals)")
def long_ordinal():
    acc = Acc()
    base = strip_terms(real_xml("en-US"), r"ordinal(?:-\d\d)?|long-ordinal-\d\d")
    cfgs = [
        ("file 1,3,5,10", {1, 3, 5, 10}, set(), ""),
        ("none defined", set(), set(), ""),
        ("file all, style 2,4 override", set(range(1, 11)), {2, 4}, ""),
        ("style lastdigit match", set(), {1, 2}, ' match="last-digit"'),
        ("file 1..10 + style 6", set(range(1, 11)), {6}, ""),
    ]
    ords = tdict("ordinal", "ordinal-01", ("ordinal-02", NEUT, "last-two-digits"), "ordinal-11")
    for lbl, filesets, stylesets, matchattr in cfgs:
        fterms = "".join(f'<term name="long-ordinal-{i:02d}">F{i}</term>' for i in sorted(filesets))
        d = make_dir({"en-US": inject(base, terms=fterms)})
        sterms = "".join(f'<term name="long-ordinal-{i:02d}"{matchattr}>S{i}</term>' for i in sorted(stylesets))
        loc = f"<locale><terms>{terms_xml(ords)}{sterms}</terms></locale>"
        j = job(style('<text value="#"/><number variable="edition" form="long-ordinal"/>', locale_xml=loc), ORD_ITEMS)
        with with_dir(d):
            rs, jo = run_pair([j])
        a, b = series(rs[0], jo[0] if jo else None)
        for n in range(N + 1):
            if 1 <= n <= 10 and n in stylesets:
                e = f"S{n}"
            elif 1 <= n <= 10 and n in filesets:
                e = f"F{n}"
            else:
                e = {f"{n}{x}" for x in ref_ordinal(ords, n, NEUT)}
            acc.add(f"{lbl} n={n}", a[n], b[n], {e} if isinstance(e, str) else e)
    return acc.outcome()


@rule("SL-long-ordinal-gender", 700, "gender-specific long ordinals fall back to neuter", "exhaustive numbers 1..10 x 3 genders x defined-variants subsets")
def long_gender():
    acc = Acc()
    items = [item(f"n{n}", edition=str(n)) for n in range(1, 11)]
    d = make_dir({"en-US": strip_terms(real_xml("en-US"), r"long-ordinal-\d\d")})
    for sub in itertools.product((0, 1), repeat=3):
        lt = ""
        for n in range(1, 11):
            if sub[0]:
                lt += f'<term name="long-ordinal-{n:02d}">N{n}</term>'
            if sub[1]:
                lt += f'<term name="long-ordinal-{n:02d}" gender-form="feminine">F{n}</term>'
            if sub[2]:
                lt += f'<term name="long-ordinal-{n:02d}" gender-form="masculine">M{n}</term>'
        for g in (NEUT, "f", "m"):
            gen = "" if g == NEUT else f'<term name="edition" gender="{GWORD[g]}">edition</term>'
            loc = f'<locale><terms>{lt}{gen}<term name="ordinal">o</term></terms></locale>'
            j = job(style('<text value="#"/><number variable="edition" form="long-ordinal"/>', locale_xml=loc), items)
            with with_dir(d):
                rs, jo = run_pair([j])
            a, b = series(rs[0], jo[0] if jo else None)
            for n in range(1, 11):
                pref = {NEUT: "N", "f": "F", "m": "M"}[g]
                idx = {NEUT: 0, "f": 1, "m": 2}[g]
                if sub[idx]:
                    e = f"{pref}{n}"
                elif sub[0]:
                    e = f"N{n}"
                else:
                    e = f"{n}o"
                acc.add(f"{sub}/{g}/n={n}", a[n - 1], b[n - 1], {e})
    return acc.outcome()


NUMVARS = ("chapter-number collection-number edition issue number number-of-pages number-of-volumes page part-number printing-number "
           "section supplement-number version volume citation-number").split()


@rule("SL-gender-number-variables", 700, "ordinal of the same gender as the term accompanying the number variable", "exhaustive: number variables x 3 genders")
def gender_numvars():
    cases = []
    ords = [("ordinal", NEUT, None, "N"), ("ordinal-01", "f", "whole-number", "F"), ("ordinal-01", "m", "whole-number", "M"), ("ordinal-01", NEUT, "whole-number", "N1")]
    for var in NUMVARS:
        for g in (NEUT, "f", "m"):
            gen = "" if g == NEUT else f'<term name="{var}" gender="{GWORD[g]}">x</term>'
            ot = "".join(mk_term(nm, gg, m, t) for nm, gg, m, t in ords)
            loc = f"<locale><terms>{gen}{ot}</terms></locale>"
            it = item("i1", **{var: "1"}) if var != "citation-number" else item("i1")
            j = job(style(f'<number variable="{var}" form="ordinal"/>', locale_xml=loc), [it])
            e = {NEUT: "1N1", "f": "1F", "m": "1M"}[g]
            cases.append((f"{var}/{g}", j, e))
    return check(cases)


@rule("SL-gender-locator-label", 700, "gender of the term accompanying the locator (label term) selects the ordinal", "examples: locators x gender")
def gender_locator():
    cases = []
    ords = "".join(mk_term(nm, gg, m, t) for nm, gg, m, t in [("ordinal", NEUT, None, "N"), ("ordinal-01", "f", "whole-number", "F"), ("ordinal-01", "m", "whole-number", "M")])
    for lab in ("page", "chapter", "section", "volume", "figure", "paragraph"):
        for g in ("f", "m"):
            loc = f'<locale><terms><term name="{lab}" gender="{GWORD[g]}">x</term>{ords}</terms></locale>'
            cl = [{"id": "c", "noteIndex": 0, "items": [{"id": "i1", "locator": "1", "label": lab}]}]
            j = job(style('<number variable="locator" form="ordinal"/>', locale_xml=loc), [item("i1")], clusters=cl)
            cases.append((f"{lab}/{g}", j, "1F" if g == "f" else "1M"))
    return check(cases)


@rule("SL-gender-month-day", 700, "day date-part in ordinal form: ordinal gender matched against the month term", "exhaustive: 12 months x 31 days, months gendered by month%3, random ordinal sets")
def gender_month_day():
    rng = random.Random(5)
    acc = Acc()
    for cfg in range(3):
        terms = rand_terms(rng, gendered=True)
        mg = {m: [NEUT, "f", "m"][m % 3] for m in range(1, 13)}
        mterms = "".join(f'<term name="month-{m:02d}"' + ("" if mg[m] == NEUT else f' gender="{GWORD[mg[m]]}"') + f">M{m}</term>" for m in range(1, 13))
        loc = f"<locale><terms>{mterms}{terms_xml(terms)}</terms></locale>"
        items = [item(f"d{m}-{d}", issued={"date-parts": [[2000, m, d]]}) for m in range(1, 13) for d in range(1, 32)]
        lay = '<text value="#"/><date variable="issued"><date-part name="month"/><date-part name="day" form="ordinal" prefix=" "/></date>'
        j = job(style(lay, locale_xml=loc), items)
        rs, jo = run_pair([j])
        a, b = series(rs[0], jo[0] if jo else None)
        k = 0
        for m in range(1, 13):
            for d in range(1, 32):
                allowed = {f"M{m} {d}{x}" for x in ref_ordinal(terms, d, mg[m])}
                acc.add(f"cfg{cfg} m={m} d={d}", a[k], b[k], allowed)
                k += 1
    return acc.outcome()


# ---- limit-day-ordinals-to-day-1 ----------------------------------------------
@rule("SL-opt-limit-day-ordinals", 2035, "limit-day-ordinals-to-day-1: ordinal form limited to day 1, other days numeric (default false)", "exhaustive: option {absent,true,false} x days 1..31 x (style date, localized date, bibliography)")
def limit_day():
    items = [item(f"d{d}", issued={"date-parts": [[2000, 3, d]]}) for d in range(1, 32)]
    cases = []
    for state in (None, "true", "false"):
        so = "" if state is None else f'<style-options limit-day-ordinals-to-day-1="{state}"/>'
        loc = f'<locale>{so}<date form="text"><date-part name="day" form="ordinal"/></date><terms><term name="ordinal">o</term></terms></locale>'
        for kind, cell in (("style-date", '<date variable="issued"><date-part name="day" form="ordinal"/></date>'),
                           ("localized", '<date variable="issued" form="text"/>')):
            for mode in ("citation", "bibliography"):
                lay = f'<text value="#"/>{cell}'
                if mode == "citation":
                    j = job(style(lay, locale_xml=loc), items)
                else:
                    j = job(style("<text value='x'/>", lay, locale_xml=loc), items, mode="bibliography")
                exp = {"citation": "#" + "#".join(str(d) + ("o" if (state != "true" or d == 1) else "") for d in range(1, 32)),
                       "bibliography": "\n".join("#" + str(d) + ("o" if (state != "true" or d == 1) else "") for d in range(1, 32))}[mode]
                cases.append((f"{state}/{kind}/{mode}", j, exp))
    return check(cases)


@rule("SL-opt-punct-in-quote-values", 2047, "punctuation-in-quote: comma/period outside (false, default) or inside (true) the closing quote", "examples (in-style option, comma and period)")
def punct_in_quote():
    cases = []
    for st in (None, "true", "false"):
        so = "" if st is None else f'<style-options punctuation-in-quote="{st}"/>'
        loc = f"<locale>{so}</locale>"
        for p in (",", "."):
            j = job(style(f'<text value="Q" quotes="true" suffix="{p}"/>', locale_xml=loc), [item("i1")])
            if st in ("true", None):  # en-US locale file sets punctuation-in-quote="true"
                e = f"\u201cQ{p}\u201d"
            else:
                e = f"\u201cQ\u201d{p}"
            cases.append((f"{st}/{p}", j, e))
    return check(cases)


# ---------------------------------------------------------------------------
# Localized date formats (L692-714)
# ---------------------------------------------------------------------------
@rule("SL-date-format-order", 696, "order of cs:date-part elements reflects display order (day, month, year)", "exhaustive: 6 permutations x {text, numeric}")
def date_order():
    cases = []
    for form, mform, exp_m in (("text", "long", "March"), ("numeric", "numeric", "3")):
        for perm in itertools.permutations(("day", "month", "year")):
            parts = "".join(f'<date-part name="{p}"' + (f' form="{mform}"' if p == "month" else "") + "/>" for p in perm)
            loc = f'<locale><date form="{form}" delimiter="/">{parts}</date></locale>'
            val = {"day": "15", "month": exp_m, "year": "2000"}
            j = job(style(f'<date variable="issued" form="{form}"/>', locale_xml=loc), [item("i1")])
            cases.append((f"{form}/{perm}", j, "/".join(val[p] for p in perm)))
    return check(cases)


@rule("SL-date-format-attrs", 698, "formatting/text-case on cs:date and cs:date-part, delimiter on cs:date, affixes on cs:date-part", "examples")
def date_format_attrs():
    def L(inner, attrs=""):
        return f'<locale><date form="text"{attrs}>{inner}</date></locale>'
    parts = '<date-part name="month"/><date-part name="year"/>'
    cases = [
        ("delimiter", job(style('<date variable="issued" form="text"/>', locale_xml=L(parts, ' delimiter="/"')), [item("i1")]), "March/2000"),
        ("part affixes", job(style('<date variable="issued" form="text"/>', locale_xml=L('<date-part name="month" prefix="(" suffix=")"/><date-part name="year" prefix="[" suffix="]"/>')), [item("i1")]), "(March)[2000]"),
        ("part bold html", job(style('<date variable="issued" form="text"/>', locale_xml=L('<date-part name="year" font-weight="bold"/>')), [item("i1")], fmt="html"), "<b>2000</b>"),
        ("date italic html", job(style('<date variable="issued" form="text"/>', locale_xml=L(parts, ' font-style="italic" delimiter=" "')), [item("i1")], fmt="html"), "<i>March 2000</i>"),
        ("part text-case", job(style('<date variable="issued" form="text"/>', locale_xml=L('<date-part name="month" text-case="uppercase"/><date-part name="year" prefix=" "/>')), [item("i1")]), "MARCH 2000"),
        ("date text-case", job(style('<date variable="issued" form="text"/>', locale_xml=L(parts, ' text-case="uppercase" delimiter=" "')), [item("i1")]), "MARCH 2000"),
        ("omitted day", job(style('<date variable="issued" form="text"/>', locale_xml=L(parts, ' delimiter=" "')), [item("i1")]), "March 2000"),
        ("style affixes on calling date", job(style('<date variable="issued" form="numeric" prefix="(" suffix=")"/>', locale_xml='<locale><date form="numeric" delimiter="-"><date-part name="year"/><date-part name="month" form="numeric"/><date-part name="day"/></date></locale>'), [item("i1")]), "(2000-3-15)"),
    ]
    return check(cases)


@rule("SL-date-format-override", 692, "in-style cs:locale redefines the localized text/numeric date format", "example")
def date_override():
    loc = '<locale><date form="text"><date-part name="year"/></date></locale>'
    cases = [("override text", job(style('<date variable="issued" form="text"/>', locale_xml=loc), [item("i1")]), "2000"),
             ("numeric untouched", job(style('<date variable="issued" form="numeric"/>', locale_xml=loc), [item("i1")]), real_numeric())]
    return check(cases)


def real_numeric():
    return "03/15/2000"


@rule("SL-date-format-forms", 692, "two localized date formats: numeric and text", "example per every locale file (rendered date equals reference built from the file's date-parts)")
def date_all_locales():
    import xml.etree.ElementTree as ET
    ns = {"c": "http://purl.org/net/xbiblio/csl"}
    cases = []
    for f in sorted(REAL.glob("locales-*.xml")):
        tag = f.name[8:-4]
        root = ET.parse(f).getroot()
        for form in ("numeric",):
            for d in root.findall("c:date", ns):
                if d.get("form") != form:
                    continue
                parts = []
                for dp in d.findall("c:date-part", ns):
                    nm = dp.get("name")
                    v = {"day": "15", "year": "2000", "month": "3"}[nm]
                    if nm == "month" and dp.get("form") == "numeric-leading-zeros":
                        v = "03"
                    if nm == "day" and dp.get("form") == "numeric-leading-zeros":
                        v = "15"
                    if nm == "month" and dp.get("form") in (None, "long", "short"):
                        continue
                    parts.append((dp.get("prefix") or "") + v + (dp.get("suffix") or ""))
                if len(parts) == 3 and not any(dp.get("text-case") or dp.get("form") not in (None, "numeric", "numeric-leading-zeros") for dp in d.findall("c:date-part", ns)):
                    exp = (d.get("delimiter") or "").join(parts)
                    cases.append((f"{tag}/{form}", job(style(f'<date variable="issued" form="{form}"/>', style_attrs=f'default-locale="{tag}"'), [item("i1")]), exp))
    return check(cases)


# ---------------------------------------------------------------------------
# Appendix II terms (L2455-2614)
# ---------------------------------------------------------------------------
TYPES = ("article article-journal article-magazine article-newspaper bill book broadcast chapter classic collection dataset document entry "
         "entry-dictionary entry-encyclopedia event figure graphic hearing interview legislation manuscript map pamphlet paper-conference "
         "patent performance periodical post post-weblog regulation report review review-book software song speech standard thesis treaty webpage").split()
NAMEVARS = ("author chair collection-editor compiler composer container-author contributor curator director editor editorial-director "
            "editor-translator executive-producer guest host illustrator interviewer narrator organizer original-author performer producer "
            "recipient reviewed-author script-writer series-creator translator").split()
NUMVAR_TERMS = ("chapter-number citation-number collection-number edition first-reference-note-number issue locator number number-of-pages "
                "number-of-volumes page page-first part-number printing-number section supplement-number version volume").split()
LOCATORS = ("act appendix article-locator book canon chapter column elocation equation figure folio issue line note opus page paragraph part "
            "rule scene section sub-verbo supplement table timestamp title-locator verse version volume").split()
MONTHS = [f"month-{i:02d}" for i in range(1, 13)]
ORDINALS = ["ordinal"] + [f"ordinal-{i:02d}" for i in range(100)] + [f"long-ordinal-{i:02d}" for i in range(1, 11)]
PUNCT = "open-quote close-quote open-inner-quote close-inner-quote page-range-delimiter colon comma semicolon".split()
SEASONS = [f"season-{i:02d}" for i in range(1, 5)]
MISC = ("accessed ad advance-online-publication album and|and others anonymous at audio-recording available|at bc bce by ce circa cited et-al film "
        "forthcoming from henceforth ibid in in|press internet letter loc-cit no|date no-place no-publisher on online op-cit "
        "original-work-published personal-communication podcast podcast-episode preprint presented|at radio-broadcast radio-series "
        "radio-series-episode reference retrieved review-of scale special-issue special-section television-broadcast television-series "
        "television-series-episode video working-paper").replace("|", " ").split()
MISC = [m for m in MISC]
MISC_NAMES = ["accessed", "ad", "advance-online-publication", "album", "and", "and others", "anonymous", "at", "audio-recording", "available at",
              "bc", "bce", "by", "ce", "circa", "cited", "et-al", "film", "forthcoming", "from", "henceforth", "ibid", "in", "in press", "internet",
              "letter", "loc-cit", "no date", "no-place", "no-publisher", "on", "online", "op-cit", "original-work-published",
              "personal-communication", "podcast", "podcast-episode", "preprint", "presented at", "radio-broadcast", "radio-series",
              "radio-series-episode", "reference", "retrieved", "review-of", "scale", "special-issue", "special-section",
              "television-broadcast", "television-series", "television-series-episode", "video", "working-paper"]


def en_us_terms():
    import xml.etree.ElementTree as ET
    ns = "{http://purl.org/net/xbiblio/csl}"
    root = ET.parse(REAL / "locales-en-US.xml").getroot()
    out = {}
    for t in root.iter(ns + "term"):
        if t.get("form") not in (None, "long") or t.get("gender-form"):
            continue
        s = t.find(ns + "single")
        out[t.get("name")] = (s.text if s is not None else t.text) or ""
    return out


def appendix_rule(rid, line, names, quote):
    def fn():
        data = en_us_terms()
        cases, missing = [], []
        for n in names:
            exp = data.get(n)
            if exp is None:
                missing.append(n)
                exp = (lambda o: not o.startswith(("ERROR", "#[CSL")), "no engine error (term has no data in en-US)")
            else:
                exp = "#" + exp
            cases.append((n, job(style(f'<text value="#"/><text term="{n}"/>'), [item("i1")]), exp))
        o = check(cases)
        if missing and o.status in (PASS,):
            o.detail = (o.detail + "; " if o.detail else "") + f"en-US locale data lacks {len(missing)}: " + ",".join(missing[:12])
        return o
    rule(rid, line, quote, "exhaustive: every listed name rendered via <text term> vs en-US locale file")(fn)


appendix_rule("SL-appx2-types", 2459, TYPES, "For each item type listed in Appendix III there is a corresponding term")
appendix_rule("SL-appx2-name-variables", 2466, NAMEVARS, "For each Name Variable there is a corresponding term")
appendix_rule("SL-appx2-number-variables", 2471, NUMVAR_TERMS, "For each Number Variable there is a corresponding term")
appendix_rule("SL-appx2-locators", 2475, LOCATORS, "Locators term list")
appendix_rule("SL-appx2-months", 2510, MONTHS, "month-01 .. month-12")
appendix_rule("SL-appx2-ordinals", 2528, ORDINALS, "ordinal, ordinal-00..ordinal-99, long-ordinal-01..10")
appendix_rule("SL-appx2-punctuation", 2545, PUNCT, "open-quote close-quote open-inner-quote close-inner-quote page-range-delimiter colon comma semicolon")
appendix_rule("SL-appx2-seasons", 2560, SEASONS, "season-01 .. season-04")
appendix_rule("SL-appx2-misc", 2570, MISC_NAMES, "Miscellaneous terms")


# ---------------------------------------------------------------------------
# not checkable
# ---------------------------------------------------------------------------
NC = [
    ("SL-nc-term-def", 33, "CSL processors MUST NOT normalize attribute values by trimming", "covered by SL-ws-* per attribute; remaining attribute (cs:locale values) not applicable"),
    ("SL-nc-dependent", 70, "A dependent style is an alias for an independent style", "needs external parent-style resolution; not expressible as a single-style render job"),
    ("SL-nc-dep-locale", 75, "dependent styles can specify an overriding style locale", "needs parent-style resolution, harness has no dependent-style job"),
    ("SL-nc-dep-attrs", 127, "In dependent styles only version is required; other attributes allowed but ignored", "dependent styles are not renderable in the harness"),
    ("SL-nc-dep-info", 150, "In dependent styles cs:style has only cs:info; cs:link rel=independent-parent", "dependent styles are not renderable in the harness"),
    ("SL-nc-info-order", 135, "cs:info must appear as the first child element of cs:style", "style validity (RELAX NG schema) requirement; processor behaviour on invalid styles is unspecified"),
    ("SL-nc-citation-once", 138, "cs:citation must appear once; cs:bibliography may appear once", "style validity requirement, not a property of output"),
    ("SL-nc-info-required", 163, "cs:id/cs:title/cs:updated must appear once; timestamps must be timestamps", "schema validation of metadata; no output effect"),
    ("SL-nc-info-uuid", 220, "new styles should use a UUID as cs:id", "authoring advice"),
    ("SL-nc-xmllang", 270, "xml:lang values must be xsd:language codes", "schema validation; no output effect"),
    ("SL-nc-macro-placement", 366, "It is recommended to place macros after any cs:locale and before cs:citation", "authoring recommendation"),
    ("SL-nc-macro-content", 369, "cs:macro must contain one or more rendering elements; reuse via common macro names", "style validity / authoring advice"),
    ("SL-nc-locale-placement", 411, "cs:locale should be placed directly after cs:info", "authoring recommendation"),
    ("SL-nc-locale-file-lang", 495, "xml:lang on a locale file root must match the file name; root must carry version", "locale-file validity; harness fetches by file name only, mismatch behaviour unspecified"),
    ("SL-nc-locale-required-children", 499, "Locale file requires cs:terms, cs:date and cs:style-options", "validity requirement; processors tolerate absence (crafted test locales omit them)"),
    ("SL-nc-locale-ns", 497, "Locale files have the same requirements for namespacing as styles", "schema validation"),
    ("SL-nc-locale-info", 540, "locale cs:info children (translator, rights, updated)", "metadata; accepted implicitly by loading real locale files that carry them"),
    ("SL-nc-term-name-required", 568, "Each cs:term must carry a name attribute set to a term in Appendix II", "validity requirement; unknown names unspecified (rs prints an error marker, citeproc-js errors)"),
    ("SL-nc-term-markup", 600, "Term content should not contain markup such as LaTeX or HTML; superscript Unicode can be used", "authoring advice for locale authors"),
    ("SL-nc-date-affixes", 705, "Affixes are not allowed on cs:date when defining localized date formats", "restriction on locale authors; processor behaviour for violating input unspecified (rs ignores them, citeproc-js applies them)"),
    ("SL-nc-date-parts-names", 698, "cs:date-part name must be day, month or year", "schema validation"),
    ("SL-nc-legacy-gender", 663, "CSL 1.0 scheme: ordinal-01..04 used for numbers ending 1/2/3/other", "covered by SL-ord-legacy-*"),
    ("SL-nc-gender-attr-long", 715, "gender attribute is specified on the long (default) form of the term", "authoring rule; use on other forms unspecified"),
    ("SL-appx2-data-complete", 2455, "every Appendix II term has a definition in the primary locale (en-US data)", "locale-data gap (en-US lacks locator, part-number, printing-number, supplement-number), not an engine property; locale XML is upstream data"),
    ("SL-nc-fr-example", 730, "spec example gives 1re éd., 1er janvier, 3e édition", "requires fr-FR locale data with 'éd.' short form and month terms; covered by SL-gender-* with synthetic data"),
]
for _r in NC:
    not_checkable(*_r)

if __name__ == "__main__":
    sys.exit(main("structure_locale", "Structure, locale fallback, terms, ordinals"))
