#!/usr/bin/env python3
"""CSL 1.0.2 spec rules: citation-specific options (cite grouping/collapsing, near-note-distance),
bibliography-specific options, and sorting (spec lines 1568-1753, 1754-1889, 2055-2152)."""
import random
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from harness import (FAIL, JS_PARITY, PASS, Outcome, expect_all, job, main, not_checkable,  # noqa: E402
                     render, render_js, rule, style)

EN = "\u2013"  # en dash used for collapsed ranges


def jclean(x):
    return x


def A(*fams, given=None):
    return [{"family": f, "given": (given[i] if given else "G")} for i, f in enumerate(fams)]


def it(i, title=None, authors=None, year=None, **kw):
    d = {"id": i, "type": "book", "title": title or f"T{i}"}
    if authors:
        d["author"] = A(*authors) if isinstance(authors[0], str) else authors
    if year is not None:
        d["issued"] = {"date-parts": [[year]]}
    d.update(kw)
    return d


def cl(ids, note=0, cid="c1", extra=None):
    items = []
    for x in ids:
        o = {"id": x} if isinstance(x, str) else dict(x)
        items.append(o)
    return {"id": cid, "noteIndex": note, "items": items}


def last(out):
    return out.split("\n")[-1]


def run_cases(cases, pick_last=True, js=True):
    """cases: (label, job, expected). Like expect_all but compares the last output line."""
    cases = list(cases)
    rs = [last(o) if pick_last else o for o in render([c[1] for c in cases])]
    jo = render_js([c[1] for c in cases]) if js else None
    if jo is not None:
        jo = [last(o) if pick_last else o for o in jo]
    bad, par = [], []
    for i, (label, _, exp) in enumerate(cases):
        if rs[i] == exp:
            continue
        line = f"{label}: expected {exp!r}, got {rs[i]!r}" + (f", js {jo[i]!r}" if jo else "")
        (par if jo is not None and jo[i] == rs[i] else bad).append(line)
    if bad:
        return Outcome(FAIL, f"{len(bad)}/{len(cases)} cases differ from the spec", len(cases), bad[:5])
    if par:
        return Outcome(JS_PARITY, f"{len(par)}/{len(cases)} cases follow citeproc-js, not the spec",
                       len(cases), par[:5])
    return Outcome(PASS, "", len(cases))



def reject_check(labelled_jobs):
    """Invalid input must be rejected (engine error). If rs accepts but citeproc-js also accepts: JS-PARITY."""
    jobs = [j for _, j in labelled_jobs]
    rs = render(jobs)
    jo = render_js(jobs)
    bad, par = [], []
    for i, (lab, _) in enumerate(labelled_jobs):
        if rs[i].startswith("ERROR"):
            continue
        line = f"{lab}: accepted (rs output {rs[i][:50]!r})"
        (par if jo is not None and not jo[i].startswith("ERROR") else bad).append(line)
    n = len(jobs)
    if bad:
        return Outcome(FAIL, f"{len(bad)}/{n} invalid inputs accepted by rs and rejected by js", n, bad[:5])
    if par:
        return Outcome(JS_PARITY, f"{len(par)}/{n} invalid inputs accepted by rs and citeproc-js alike", n, par[:5])
    return Outcome(PASS, "", n)


# ---------------------------------------------------------------------------
# Part 0: disambiguation options, verified elsewhere
# ---------------------------------------------------------------------------
_V = "verified in scripts/formal_csl_disambiguation.py"
not_checkable("disamb.intro", 1580, "A cite is ambiguous when it matches multiple bibliographic entries", _V)
not_checkable("disamb.order", 1582, "Four methods ... always tried in the following order", _V)
not_checkable("disamb.add-givenname", 1595, "disambiguate-add-givenname ... ambiguous names are expanded", _V)
not_checkable("disamb.givenname-rule", 1607, "givenname-disambiguation-rule specifies (a)(b)(c)", _V)
not_checkable("disamb.expansion-steps", 1614, "The steps for expanding individual names", _V)
not_checkable("disamb.rule-values", 1627, "all-names / all-names-with-initials / primary-name / primary-name-with-initials / by-cite", _V)
not_checkable("disamb.add-names", 1647, "disambiguate-add-names ... names hidden by et-al are added one by one", _V)
not_checkable("disamb.both", 1650, "If both add-givenname and add-names are true, given name expansion is applied first", _V)
not_checkable("disamb.bib-entries", 1656, "disambiguation methods (1) and (2) also act on ... bibliographic entries", _V)
not_checkable("disamb.condition", 1661, "disambiguate condition [Method (3)]", _V)
not_checkable("disamb.add-year-suffix", 1664, "disambiguate-add-year-suffix ... always successful; suffix a..z,aa..", _V)
not_checkable("disamb.uncited", 1678, "processor should include (invisible) cites for uncited bibliography entries", _V)

# ---------------------------------------------------------------------------
# Part 1: cite grouping and collapsing
# ---------------------------------------------------------------------------
NAMES = ('<names variable="author"><name form="short" et-al-min="3" et-al-use-first="1"/>'
         '<substitute><names variable="editor"><name form="short" et-al-min="3" et-al-use-first="1"/>'
         '</names></substitute></names>')
DATE = '<date variable="issued"><date-part name="year"/></date>'
AD = f'<group delimiter=" ">{NAMES}{DATE}</group>'


def ad_style(citation_attrs="", delim="; ", sort="", suffix=False, layout=AD, bib=None):
    ca = citation_attrs
    if suffix:
        ca += ' disambiguate-add-year-suffix="true"'
    bl = bib
    battrs = ""
    bsort = ""
    if suffix and bib is None:
        bl = '<text variable="title"/>'
        bsort = '<sort><key variable="title"/></sort>'
    return style(layout, bl, citation_attrs=ca, citation_sort=sort, bibliography_sort=bsort,
                 layout_attrs=f'prefix="(" suffix=")" delimiter="{delim}"')


def doe(i, y, **kw):
    return it(i, authors=["Doe"], year=y, **kw)


def run_one(st, items, ids=None, clusters=None):
    return job(st, items, clusters=clusters or [cl(ids or [x["id"] for x in items])])


TITLE_SORT = '<sort><key variable="title"/></sort>'


def retitle(items, sortmode):
    """With sortmode 'title' the cs:sort key (title) keeps the given order, so cites are 'sorted' (citeproc-js only groups
    sorted cites) while the order stays what the test describes."""
    if sortmode:
        for k, x in enumerate(items):
            x["title"] = f"T{k:02d}"
    return items


def grouped_rule(rid, line, quote, method):
    """Register fn(sortmode) twice: with a (order-preserving) cs:sort, and without any cs:sort."""
    def deco(fn):
        rule(rid, line, quote, method + " [cs:sort present]")(lambda: fn(TITLE_SORT))
        rule(rid + ".nosort", line, quote, method + " [no cs:sort]")(lambda: fn(""))
        return fn
    return deco


@rule("group.example", 1693, "(Doe 1999; Smith 2002; Doe 2006; Doe et al. 2007) becomes (Doe 1999; Doe 2006; Smith 2002; Doe et al. 2007)",
      "example")
def _():
    items = [doe("a", 1999), it("b", authors=["Smith"], year=2002), doe("c", 2006),
             it("d", authors=["Doe", "Roe", "Poe"], year=2007)]
    srt = '<sort><key variable="issued"/></sort>'
    st = ad_style('cite-group-delimiter=", "', sort=srt)
    exp = "(Doe 1999, Doe 2006; Smith 2002; Doe et al. 2007)"
    sh = [items[2], items[3], items[0], items[1]]
    return run_cases([
        ("sorted+grouped", run_one(st, sh), exp),
        ("pre-sorted", run_one(st, items), exp),
    ])


@grouped_rule("group.activation", 1700, "Cite grouping can be activated by setting cite-group-delimiter or collapse", "exhaustive attrs")
def _(sm):
    items = retitle([doe("a", 1999), it("b", authors=["Smith"], year=2002), doe("c", 2006)], sm)
    cases = []
    cases.append(("no attribute", run_one(ad_style("", sort=sm), items), "(Doe 1999; Smith 2002; Doe 2006)"))
    cases.append(("cite-group-delimiter", run_one(ad_style('cite-group-delimiter=", "', sort=sm), items),
                  "(Doe 1999, Doe 2006; Smith 2002)"))
    for c in ("year", "year-suffix", "year-suffix-ranged"):
        cases.append((f"collapse={c}", run_one(ad_style(f'collapse="{c}"', sort=sm), items),
                      "(Doe 1999, 2006; Smith 2002)"))
    return run_cases(cases)


@rule("group.cgd-default", 1705, "cite-group-delimiter ... Defaults to \", \"", "example")
def _():
    items = [doe("a", 1999), doe("b", 2001)]
    return run_cases([
        ("collapse year, default cgd", run_one(ad_style('collapse="year"', delim="; "), items), "(Doe 1999, 2001)"),
        ("cgd only (no collapse)", run_one(ad_style('cite-group-delimiter="XX"', delim="; "), items),
         "(Doe 1999XXDoe 2001)"),
    ])


@grouped_rule("group.cgd-example", 1706, "cite-group-delimiter \",\" with collapse year: (Doe 1999,2001; Jones 2000)", "example")
def _(sm):
    items = retitle([doe("a", 1999), it("b", authors=["Jones"], year=2000), doe("c", 2001)], sm)
    return run_cases([("spec", run_one(ad_style('collapse="year" cite-group-delimiter=","', sort=sm), items),
                       "(Doe 1999,2001; Jones 2000)")])


@grouped_rule("group.names-only", 1696, "The comparison is limited to the output of the (first) cs:names element", "example")
def _(sm):
    lay = ('<group delimiter=" "><names variable="author"><name form="short"/></names>'
           '<names variable="editor"><name form="short"/></names>' + DATE + '</group>')
    items = retitle([it("a", authors=["Doe"], year=1999, editor=A("Ed1")), it("b", authors=["Smith"], year=2000, editor=A("Ed1")),
                     it("c", authors=["Doe"], year=2001, editor=A("Ed2"))], sm)
    st = ad_style('cite-group-delimiter=", "', layout=lay, sort=sm)
    return run_cases([("first names element decides", run_one(st, items), "(Doe Ed1 1999, Doe Ed2 2001; Smith Ed1 2000)")])


@grouped_rule("group.substitute", 1697, "...but includes output rendered through cs:substitute", "example")
def _(sm):
    items = retitle([it("a", authors=["Doe"], year=1999), it("b", year=2000, editor=A("Smith")),
                     it("c", year=2001, editor=A("Doe")), it("d", authors=["Smith"], year=2002)], sm)
    st = ad_style('cite-group-delimiter=", "', sort=sm)
    return run_cases([("substituted editor groups with author", run_one(st, items),
                       "(Doe 1999, Doe 2001; Smith 2000, Smith 2002)")])


@grouped_rule("group.order", 1699, "Grouped cites maintain their relative order, moved to the original location of the first cite of the group",
      "generated, fixed seed, vs python reference")
def _(sm):
    rnd = random.Random(1568)
    authorsets = {"Doe": ["Doe"], "Smith": ["Smith"], "Roe": ["Roe"], "Doe et al.": ["Doe", "Xxx", "Yyy"],
                  "Smith et al.": ["Smith", "Xxx", "Yyy"]}
    cases = []
    for n in range(40):
        k = rnd.randint(2, 8)
        items, exp_cites = [], []
        for i in range(k):
            lab = rnd.choice(list(authorsets))
            y = rnd.randint(1990, 2020)
            items.append(it(f"i{i}", authors=authorsets[lab], year=y))
            exp_cites.append((lab, y))
        retitle(items, sm)
        order, groups = [], {}
        for lab, y in exp_cites:
            if lab not in groups:
                groups[lab] = []
                order.append(lab)
            groups[lab].append(y)
        parts = [", ".join(f"{lab} {y}" for y in groups[lab]) for lab in order]
        exp = "(" + "; ".join(parts) + ")"
        cases.append((f"gen{n}", run_one(ad_style('cite-group-delimiter=", "', sort=sm), items), exp))
    return run_cases(cases)


@rule("group.after-sort", 1698, "Cite grouping takes places after cite sorting and disambiguation", "generated, python reference")
def _():
    rnd = random.Random(1699)
    cases = []
    for n in range(30):
        k = rnd.randint(2, 7)
        recs = [(rnd.choice(["Doe", "Smith", "Roe"]), 1990 + 3 * i + rnd.randint(0, 2)) for i in range(k)]
        recs = list({(a, y): 1 for a, y in recs}.keys())
        rnd.shuffle(recs)
        items = [it(f"i{i}", authors=[a], year=y) for i, (a, y) in enumerate(recs)]
        srecs = sorted(recs, key=lambda r: r[1])
        order, groups = [], {}
        for a, y in srecs:
            if a not in groups:
                groups[a] = []
                order.append(a)
            groups[a].append(y)
        exp = "(" + "; ".join(", ".join(f"{a} {y}" for y in groups[a]) for a in order) + ")"
        st = ad_style('cite-group-delimiter=", "', sort='<sort><key variable="issued"/></sort>')
        cases.append((f"gen{n}", run_one(st, items), exp))
    items = [doe("a", 2000, title="Alpha"), it("s", authors=["Smith"], year=2001), doe("b", 2000, title="Beta")]
    st = ad_style('cite-group-delimiter=", "', suffix=True, sort='<sort><key variable="issued"/></sort>')
    cases.append(("suffix then group", run_one(st, items), "(Doe 2000a, Doe 2000b; Smith 2001)"))
    return run_cases(cases)


@grouped_rule("collapse.year", 1717, "year: suppressing the output of cs:names for subsequent cites in the group", "examples")
def _(sm):
    items = retitle([doe("a", 2000), doe("b", 2001), it("c", authors=["Smith"], year=2001)], sm)
    st = ad_style('collapse="year"', delim=", ", sort=sm)
    it2 = retitle([doe("a", 2000), it("c", authors=["Smith"], year=2001), doe("b", 2001)], sm)
    return run_cases([
        ("year", run_one(st, items), "(Doe 2000, 2001, Smith 2001)"),
        ("year, nonadjacent same name regroups", run_one(st, it2), "(Doe 2000, 2001, Smith 2001)"),
    ])


@rule("collapse.year-suffix", 1720, "year-suffix: also suppresses repeating years within the cite group (Doe 2000a, b)", "examples")
def _():
    items = [doe("a", 2000, title="A1"), doe("b", 2000, title="B1"), doe("c", 2000, title="C1")]
    cases = []
    for coll, exp in (("year", "(Doe 2000a, 2000b, 2000c)"), ("year-suffix", "(Doe 2000a, b, c)"),
                      ("year-suffix-ranged", f"(Doe 2000a{EN}c)")):
        cases.append((coll, run_one(ad_style(f'collapse="{coll}"', delim=", ", suffix=True), items), exp))
    return run_cases(cases)


@rule("collapse.year-suffix-ranged", 1724, "year-suffix-ranged: (Doe 2000a--c,e) instead of (Doe 2000a, b, c, e)", "example")
def _():
    items = [doe(x, 2000, title=x.upper()) for x in "abcde"]
    cl2 = [cl([x["id"] for x in items], cid="c1"), cl(["a", "b", "c", "e"], cid="c2", note=0)]
    cases = []
    st = ad_style('collapse="year-suffix-ranged"', delim=", ", suffix=True)
    cases.append(("ranged a-c,e", job(st, items, clusters=cl2), f"(Doe 2000a{EN}c, e)"))
    st = ad_style('collapse="year-suffix-ranged" year-suffix-delimiter=","', delim=", ", suffix=True)
    cases.append(("ranged, ysd ','", job(st, items, clusters=cl2), f"(Doe 2000a{EN}c,e)"))
    st = ad_style('collapse="year-suffix"', delim=", ", suffix=True)
    cases.append(("year-suffix a,b,c,e", job(st, items, clusters=cl2), "(Doe 2000a, b, c, e)"))
    # two consecutive suffixes are not a range
    cases.append(("ranged a,b", job(ad_style('collapse="year-suffix-ranged"', delim=", ", suffix=True), items,
                                    clusters=[cl([x["id"] for x in items], cid="c1"), cl(["a", "b"], cid="c2")]),
                  "(Doe 2000a, b)"))
    return run_cases(cases)


@rule("collapse.fallback-no-suffix", 1728, "year-suffix(-ranged) fall back to year when disambiguate-add-year-suffix is false", "examples")
def _():
    items = [doe("a", 2000), doe("b", 2001), doe("c", 2001, title="C"), doe("d", 2003)]
    cases = []
    for coll in ("year", "year-suffix", "year-suffix-ranged"):
        cases.append((coll, run_one(ad_style(f'collapse="{coll}"', delim="; "), items),
                      "(Doe 2000, 2001, 2001, 2003)"))
    return run_cases(cases)


@rule("collapse.locator", 1730, "...or when a cite has a locator: (Doe 2000a-c, 2000d, p. 5, 2000e,f)", "example (spec example verbatim)")
def _():
    items = [doe(x, 2000, title=x.upper()) for x in "abcdef"]
    lay = AD + '<text variable="locator" prefix=", p. "/>'
    base = [cl([x["id"] for x in items], cid="c1")]
    cit = [cl(["a", "b", "c", {"id": "d", "locator": "5", "label": "page"}, "e", "f"], cid="c2")]
    st = ad_style('collapse="year-suffix-ranged" year-suffix-delimiter=","', delim=", ", suffix=True,
                  layout=f'<group delimiter=" ">{NAMES}{DATE}</group><group prefix=", p. "><text variable="locator"/></group>')
    cases = [("ranged+locator", job(st, items, clusters=base + cit), f"(Doe 2000a{EN}c, 2000d, p. 5, 2000e,f)")]
    return run_cases(cases)


@rule("collapse.ysd", 1738, "year-suffix-delimiter: with delimiter \"; \" and ysd \",\" -> (Doe 1999a,b; Jones 2000)", "example")
def _():
    items = [doe("a", 1999, title="A"), doe("b", 1999, title="B"), it("j", authors=["Jones"], year=2000)]
    st = ad_style('collapse="year-suffix" year-suffix-delimiter=","', delim="; ", suffix=True)
    st2 = ad_style('collapse="year-suffix"', delim="; ", suffix=True)
    return run_cases([("spec", run_one(st, items), "(Doe 1999a,b; Jones 2000)"),
                      ("default = layout delimiter", run_one(st2, items), "(Doe 1999a; b; Jones 2000)")])


@rule("collapse.acd", 1745, "after-collapse-delimiter: (Doe 1999, 2001; Jones 2000, Brown 2001)", "example")
def _():
    items = [doe("a", 1999), doe("b", 2001), it("j", authors=["Jones"], year=2000), it("k", authors=["Brown"], year=2001)]
    st = ad_style('collapse="year" after-collapse-delimiter="; "', delim=", ")
    st2 = ad_style('collapse="year"', delim=", ")
    return run_cases([("spec", run_one(st, items), "(Doe 1999, 2001; Jones 2000, Brown 2001)"),
                      ("default = layout delimiter", run_one(st2, items), "(Doe 1999, 2001, Jones 2000, Brown 2001)")])


NUM = '<text variable="citation-number"/>'


def num_style(attrs="", sort=""):
    return style(NUM, citation_attrs=attrs, citation_sort=sort, layout_attrs='prefix="[" suffix="]" delimiter=", "')


def ref_collapse(nums):
    out, i = [], 0
    while i < len(nums):
        j = i
        while j + 1 < len(nums) and nums[j + 1] == nums[j] + 1:
            j += 1
        if j - i >= 2:
            out.append(f"{nums[i]}{EN}{nums[j]}")
            i = j + 1
        else:
            out.append(str(nums[i]))
            i += 1
    return "[" + ", ".join(out) + "]"


def num_jobs(attrs, seqs, sort="", N=12):
    items = [it(f"i{k}", f"T{k}") for k in range(1, N + 1)]
    st = num_style(attrs, sort)
    res = []
    for s in seqs:
        res.append(job(st, items, clusters=[cl([f"i{k}" for k in range(1, N + 1)], cid="c1"),
                                            cl([f"i{k}" for k in s], cid="c2")]))
    return res


@rule("collapse.cnum-example", 1710, "citation-number: from [1, 2, 3, 5] to [1--3, 5]; only increasing ranges ([3, 2, 1] no)", "examples")
def _():
    seqs = {"1,2,3,5": [1, 2, 3, 5], "3,2,1": [3, 2, 1], "1,2": [1, 2], "1,2,3": [1, 2, 3], "1,3,5": [1, 3, 5],
            "5,4,3,2": [5, 4, 3, 2], "1,2,3,4,5,7,8,9": [1, 2, 3, 4, 5, 7, 8, 9], "7,8,10,11,12": [7, 8, 10, 11, 12]}
    exp = {"1,2,3,5": f"[1{EN}3, 5]", "3,2,1": "[3, 2, 1]", "1,2": "[1, 2]", "1,2,3": f"[1{EN}3]",
           "1,3,5": "[1, 3, 5]", "5,4,3,2": "[5, 4, 3, 2]", "1,2,3,4,5,7,8,9": f"[1{EN}5, 7{EN}9]",
           "7,8,10,11,12": f"[7, 8, 10{EN}12]"}
    keys = list(seqs)
    js_ = num_jobs('collapse="citation-number"', [seqs[k] for k in keys])
    cases = [(k, j, exp[k]) for k, j in zip(keys, js_)]
    # without collapse nothing collapses
    nj = num_jobs("", [[1, 2, 3, 5]])
    cases.append(("no collapse", nj[0], "[1, 2, 3, 5]"))
    return run_cases(cases)


@rule("collapse.cnum-generated", 1710, "citation-number ranges of 3+ consecutive increasing numbers (after sorting)",
      "generated, python reference")
def _():
    rnd = random.Random(1710)
    seqs, srt = [], []
    for n in range(60):
        k = rnd.randint(1, 9)
        pop = rnd.sample(range(1, 13), k)
        if rnd.random() < 0.7:
            pop = sorted(pop)
            if rnd.random() < 0.4:  # bias toward runs
                st_ = rnd.randint(1, 8)
                pop = sorted(set(pop) | set(range(st_, st_ + rnd.randint(2, 4))))
        seqs.append(pop)
    cases = []
    for s, j in zip(seqs, num_jobs('collapse="citation-number"', seqs)):
        cases.append((str(s), j, ref_collapse(s)))
    # sorted by citation-number: collapse after sort
    srt_attr = '<sort><key variable="citation-number"/></sort>'
    for s, j in zip(seqs[:30], num_jobs('collapse="citation-number"', seqs[:30], sort=srt_attr)):
        cases.append(("sorted " + str(s), j, ref_collapse(sorted(s))))
    srt_desc = '<sort><key variable="citation-number" sort="descending"/></sort>'
    for s, j in zip(seqs[:20], num_jobs('collapse="citation-number"', seqs[:20], sort=srt_desc)):
        cases.append(("desc " + str(s), j, ref_collapse(sorted(s, reverse=True))))
    return run_cases(cases)


@rule("collapse.activates-grouping", 1712, "collapse: Activates cite grouping and collapsing", "see group.activation")
def _():
    return Outcome(PASS, "covered by group.activation", 0)


# ---------------------------------------------------------------------------
# near-note-distance
# ---------------------------------------------------------------------------
@rule("near-note.default-5", 1752, "near-note-distance default value is \"5\" (and the attribute value is honoured)",
      "exhaustive gaps 1..12 x distances {default,1,2,3,5,10}")
def _():
    cases = []
    LAY = ('<choose><if position="near-note"><text value="NEAR"/></if><else><text variable="title"/></else></choose>')
    for dist in (None, 1, 2, 3, 5, 10):
        attr = "" if dist is None else f'near-note-distance="{dist}"'
        st = style(LAY, cls="note", citation_attrs=attr)
        for gap in range(1, 13):
            items = [it("a", "A")] + [it(f"f{i}", f"F{i}") for i in range(1, gap)]
            cls = [cl(["a"], note=1, cid="n1")]
            for i in range(1, gap):
                cls.append(cl([f"f{i}"], note=1 + i, cid=f"n{1+i}"))
            cls.append(cl(["a"], note=gap + 1, cid="nz"))
            d = 5 if dist is None else dist
            exp = "NEAR" if gap <= d else "A"
            if gap == 1:
                exp = "NEAR" if True else exp  # adjacent note: ibid-ish; position near-note also true
            cases.append((f"dist={dist} gap={gap}", job(st, items, clusters=cls), exp))
    return run_cases(cases)


# ---------------------------------------------------------------------------
# Part 2: bibliography-specific options
# ---------------------------------------------------------------------------
BIBNAMES = ('<names variable="author"><name and="symbol" delimiter=", " delimiter-precedes-last="never" form="short" '
            'et-al-min="4" et-al-use-first="2" delimiter-precedes-et-al="never"/></names>')


def sas_items():
    spec = [(["Doe"], 1999), (["Doe"], 2000), (["Doe", "Johnson", "Williams"], 2001), (["Doe", "Smith"], 2002),
            (["Doe", "Stevens", "Miller"], 2003), (["Doe", "Stevens", "Miller"], 2004),
            (["Doe", "Williams", "Xx", "Yy"], 2005), (["Doe", "Williams", "Xx", "Yy"], 2006)]
    return [it(f"e{i}", authors=a, year=y) for i, (a, y) in enumerate(spec)]


ETAL_NOPERIOD = '<locale><terms><term name="et-al">et al</term></terms></locale>'


def sas_style(rule_attr, sub="---", names=BIBNAMES, extra=""):
    attrs = f'subsequent-author-substitute="{sub}"' + (f' subsequent-author-substitute-rule="{rule_attr}"' if rule_attr else "")
    return style("<text variable=\"title\"/>", f'{names}<text value=". "/><date variable="issued"><date-part name="year"/></date><text value="."/>{extra}',
                 bibliography_attrs=attrs, locale_xml=ETAL_NOPERIOD)


SAS_EXPECT = {
    "complete-all": ["Doe. 1999.", "---. 2000.", "Doe, Johnson & Williams. 2001.", "Doe & Smith. 2002.",
                     "Doe, Stevens & Miller. 2003.", "---. 2004.", "Doe, Williams et al. 2005.", "---. 2006."],
    "complete-each": ["Doe. 1999.", "---. 2000.", "Doe, Johnson & Williams. 2001.", "Doe & Smith. 2002.",
                      "Doe, Stevens & Miller. 2003.", "---, --- & ---. 2004.", "Doe, Williams et al. 2005.",
                      "---, --- et al. 2006."],
    "partial-each": ["Doe. 1999.", "---. 2000.", "Doe, Johnson & Williams. 2001.", "--- & Smith. 2002.",
                     "Doe, Stevens & Miller. 2003.", "---, --- & ---. 2004.", "Doe, Williams et al. 2005.",
                     "---, --- et al. 2006."],
    "partial-first": ["Doe. 1999.", "---. 2000.", "Doe, Johnson & Williams. 2001.", "--- & Smith. 2002.",
                      "Doe, Stevens & Miller. 2003.", "---, Stevens & Miller. 2004.", "Doe, Williams et al. 2005.",
                      "---, Williams et al. 2006."],
}


def sas_job(rule_attr, **kw):
    return job(sas_style(rule_attr, **kw), sas_items(), mode="bibliography")


@rule("sas.example-each-rule", 1810, "spec example list for each subsequent-author-substitute-rule (2005/2006 typo in the spec's last line)",
      "example, all four rules")
def _():
    cases = [(r, sas_job(r), "\n".join(SAS_EXPECT[r])) for r in SAS_EXPECT]
    return run_cases(cases, pick_last=False)


@rule("sas.default-complete-all", 1790, "complete-all - (default)", "example")
def _():
    return run_cases([("default rule", sas_job(None), "\n".join(SAS_EXPECT["complete-all"]))], pick_last=False)


@rule("sas.no-attr-no-substitution", 1779, "If set, the value of this attribute replaces names ...", "example")
def _():
    st = style("<text variable=\"title\"/>", BIBNAMES + '<text value=". "/>' + DATE, locale_xml=ETAL_NOPERIOD)
    exp = "\n".join(["Doe. 1999", "Doe. 2000", "Doe, Johnson & Williams. 2001", "Doe & Smith. 2002",
                     "Doe, Stevens & Miller. 2003", "Doe, Stevens & Miller. 2004", "Doe, Williams et al. 2005",
                     "Doe, Williams et al. 2006"])
    return run_cases([("none", job(st, sas_items(), mode="bibliography"), exp)], pick_last=False)


@rule("sas.value-any-string", 1779, "the value of this attribute replaces names (arbitrary string, incl. empty)", "examples")
def _():
    cases = []
    for sub in ("\u2014\u2014\u2014", "XX", "", "&amp;"):
        exp2 = {"": ". 2000.", "&amp;": "&. 2000."}.get(sub, f"{sub}. 2000.")
        j = sas_job("complete-all", sub=sub)
        j["items"] = j["items"][:2]
        cases.append((f"sub={sub!r}", j, "Doe. 1999.\n" + exp2))
    out = run_cases([(l, j, e) for l, j, e in cases], pick_last=False)
    return out


@rule("sas.affixes-kept", 1792, "replaces the entire name list ... except for the affixes set on the cs:names element", "examples x rules")
def _():
    nm = BIBNAMES.replace('<names variable="author">', '<names variable="author" prefix="[" suffix="]">')
    items = sas_items()[:2]
    cases = []
    for r in ("complete-all", "complete-each", "partial-each", "partial-first"):
        cases.append((r, job(sas_style(r, names=nm), items, mode="bibliography"), "[Doe]. 1999.\n[---]. 2000."))
    return run_cases(cases, pick_last=False)


@rule("sas.first-names-only", 1785, "Substitution is limited to the names of the first cs:names element rendered", "example")
def _():
    lay = (BIBNAMES + '<text value=" / "/><names variable="editor"><name form="short"/></names>'
           '<text value=". "/>' + DATE)
    items = [it("a", authors=["Doe"], year=1999, editor=A("Ed")), it("b", authors=["Doe"], year=2000, editor=A("Ed"))]
    cases = []
    for r in ("complete-all", "complete-each", "partial-each", "partial-first"):
        st = style("<text variable=\"title\"/>", lay,
                   bibliography_attrs=f'subsequent-author-substitute="---" subsequent-author-substitute-rule="{r}"')
        cases.append((r, job(st, items, mode="bibliography"), "Doe / Ed. 1999\n--- / Ed. 2000"))
    return run_cases(cases, pick_last=False)


@rule("sas.no-match", 1795, "complete-all: when ALL names match ... (no substitution on partial match / different order)", "examples")
def _():
    items = [it("a", authors=["Doe", "Roe"], year=1999), it("b", authors=["Roe", "Doe"], year=2000),
             it("c", authors=["Roe", "Doe"], year=2001), it("d", authors=["Smith"], year=2002),
             it("e", authors=["Doe"], year=2003)]
    cases = []
    ex = {"complete-all": ["Doe & Roe. 1999.", "Roe & Doe. 2000.", "---. 2001.", "Smith. 2002.", "Doe. 2003."],
          "complete-each": ["Doe & Roe. 1999.", "Roe & Doe. 2000.", "--- & ---. 2001.", "Smith. 2002.", "Doe. 2003."],
          "partial-each": ["Doe & Roe. 1999.", "Roe & Doe. 2000.", "--- & ---. 2001.", "Smith. 2002.", "Doe. 2003."],
          "partial-first": ["Doe & Roe. 1999.", "Roe & Doe. 2000.", "--- & Doe. 2001.", "Smith. 2002.", "Doe. 2003."]}
    for r, e in ex.items():
        cases.append((r, job(sas_style(r), items, mode="bibliography"), "\n".join(e)))
    return run_cases(cases, pick_last=False)


@rule("sas.partial-each-prefix", 1803, "partial-each: Matching starts with the first name, and continues up to the first mismatch",
      "generated, python reference")
def _():
    rnd = random.Random(1803)
    pool = ["Aaa", "Bbb", "Ccc", "Ddd"]
    cases = []
    for r in ("complete-each", "partial-each", "partial-first"):
        for n in range(15):
            ents = []
            for _ in range(rnd.randint(2, 5)):
                ents.append([rnd.choice(pool) for _ in range(rnd.randint(1, 2))])
            # remove equal-name duplicates inside one entry
            ents = [e if len(set(e)) == len(e) else e[:1] for e in ents]
            items = [it(f"e{i}", authors=e, year=2000 + i) for i, e in enumerate(ents)]
            names_el = ('<names variable="author"><name and="symbol" delimiter=", " delimiter-precedes-last="never" form="short"/></names>')
            st = sas_style(r, names=names_el)
            exp = []
            for i, e in enumerate(ents):
                shown = list(e)
                if i > 0:
                    p = ents[i - 1]
                    if r == "complete-each":
                        if e == p:
                            shown = ["---"] * len(e)
                    else:
                        m = 0
                        while m < len(e) and m < len(p) and e[m] == p[m]:
                            m += 1
                        if r == "partial-first":
                            m = min(m, 1)
                        for q in range(m):
                            shown[q] = "---"
                s = shown[0] if len(shown) == 1 else f"{shown[0]} & {shown[1]}"
                exp.append(f"{s}. {2000 + i}.")
            cases.append((f"{r} {ents}", job(st, items, mode="bibliography"), "\n".join(exp)))
    return run_cases(cases, pick_last=False)


@rule("sas.invalid-rule", 1789, "Allowed values of subsequent-author-substitute-rule", "negative example")
def _():
    return reject_check([("bogus", sas_job("bogus-rule")), ("case", sas_job("Complete-All")), ("empty", sas_job(""))])


# ---------------------------------------------------------------------------
# whitespace options
# ---------------------------------------------------------------------------
BIBLAY = '<text variable="citation-number" suffix=". "/><names variable="author"><name form="short"/></names><text variable="title" prefix=" "/>'


def bib_job(attrs, fmt="html", n=2, lay=BIBLAY):
    items = [it(f"i{i}", f"T{i}", authors=["Doe"], year=2000 + i) for i in range(n)]
    return job(style("<text variable=\"title\"/>", lay, bibliography_attrs=attrs), items, mode="bibliography", fmt=fmt)


@rule("ws.second-field-align", 1766, "second-field-align flush|margin: first field in left-margin div, rest in right-inline",
      "exhaustive values x formats")
def _():
    cases = []
    exp_html = ('<div class="csl-entry"><div class="csl-left-margin">1. </div><div class="csl-right-inline">Doe T0</div></div>\n'
                '<div class="csl-entry"><div class="csl-left-margin">2. </div><div class="csl-right-inline">Doe T1</div></div>')
    for v in ("flush", "margin"):
        out = render([bib_job(f'second-field-align="{v}"')])[0]
        norm = re.sub(r"> <", "><", out)
        norm = re.sub(r'<div class="csl-entry"> ', '<div class="csl-entry">', norm)
        norm = norm.replace(" </div>\n", "</div>\n")
        if norm.endswith(" </div>"):
            norm = norm[:-7] + "</div>"
        cases.append((v, norm, exp_html, out))
    # absent: no split
    out = render([bib_job("")])[0]
    nosplit = "csl-left-margin" not in out
    bad = [f"{v}: got {o!r}" for v, n_, e, o in cases if n_ != e]
    if not nosplit:
        bad.append(f"absent attr still splits: {out!r}")
    if bad:
        return Outcome(FAIL, f"{len(bad)} deviations", 3, bad)
    return Outcome(PASS, "", 3)


@rule("ws.second-field-align-invalid", 1766, "second-field-align allowed values: flush, margin", "negative example")
def _():
    return reject_check([("bogus", bib_job('second-field-align="bogus"')), ("case", bib_job('second-field-align="Flush"'))])


@rule("ws.values-validated", 1758, "hanging-indent boolean; line-spacing positive integer; entry-spacing non-negative integer",
      "exhaustive over a value grid (accepted vs rejected)")
def _():
    grid = [("hanging-indent", "true", True), ("hanging-indent", "false", True), ("hanging-indent", "yes", False),
            ("hanging-indent", "1", False),
            ("line-spacing", "1", True), ("line-spacing", "2", True), ("line-spacing", "10", True),
            ("line-spacing", "0", False), ("line-spacing", "-1", False), ("line-spacing", "abc", False),
            ("line-spacing", "1.5", False),
            ("entry-spacing", "0", True), ("entry-spacing", "1", True), ("entry-spacing", "3", True),
            ("entry-spacing", "-1", False), ("entry-spacing", "abc", False)]
    outs = render([bib_job(f'{a}="{v}"', fmt="text") for a, v, _ in grid])
    bad = [f'{a}="{v}": expected {"accept" if ok else "reject"}, got {o[:40]!r}'
           for (a, v, ok), o in zip(grid, outs) if o.startswith("ERROR") == ok]
    if bad:
        return Outcome(FAIL, f"{len(bad)}/{len(grid)} differ", len(grid), bad)
    return Outcome(PASS, "", len(grid))


@rule("ws.attrs-dont-change-entry-text", 1758, "hanging-indent/line-spacing/entry-spacing are layout metadata (entry text unchanged)",
      "example")
def _():
    base = render([bib_job("", fmt="text")])[0]
    outs = render([bib_job(a, fmt="text") for a in ('hanging-indent="true"', 'line-spacing="2"', 'entry-spacing="0"',
                                                    'hanging-indent="true" line-spacing="3" entry-spacing="2"')])
    bad = [o for o in outs if o != base]
    return Outcome(FAIL if bad else PASS, f"differs: {bad[:1]}" if bad else "", 5)


def _src_default(pattern, path="crates/csl/src/lib.rs"):
    root = Path(__file__).resolve().parents[2]
    return re.search(pattern, (root / path).read_text()) is not None


@rule("ws.defaults", 1758, "defaults: hanging-indent false, line-spacing 1, entry-spacing 1 (static check of the parser)",
      "static source check (bibliography params are not in the parity output)")
def _():
    root = Path(__file__).resolve().parents[2]
    src = (root / "crates/csl/src/lib.rs").read_text()
    chk = {
        "hanging-indent false": re.search(r'attribute_default_val\(node, "hanging-indent", info, false\)', src),
        "line-spacing 1": re.search(r'attribute_int\(node, "line-spacing", 1\)', src),
        "entry-spacing 1": re.search(r'attribute_int\(node, "entry-spacing", 1\)', src),
        "near-note-distance 5": re.search(r'"near-note-distance"\)\?\.unwrap_or\(5\)', src),
    }
    bad = [k for k, v in chk.items() if not v]
    return Outcome(FAIL if bad else PASS, f"not found in source: {bad}" if bad else "", len(chk))


not_checkable("ws.hanging-indent-effect", 1758, "bibliographic entries are rendered with hanging-indents",
              "the parity output is entry text only; hanging-indent is exposed as bibliography params (crates/citeproc/src/engine.rs tests assert it) and has no HTML markup")
not_checkable("ws.second-field-align-margin-vs-flush", 1767, "flush: first field flush with margin; margin: first field in margin, later lines aligned with margin",
              "the visual difference is carried by bibliography params (second_field_align), not by entry text; both give the same csl-left-margin/csl-right-inline markup")
not_checkable("ws.line-spacing", 1778, "line-spacing specifies vertical line distance", "visual layout metadata, not in entry text")
not_checkable("ws.entry-spacing", 1783, "entry-spacing specifies vertical distance between entries", "visual layout metadata, not in entry text")
not_checkable("sas.exact-method", 1782, "The exact method of substitution depends on the rule attribute", "covered by sas.* rules")


# ---------------------------------------------------------------------------
# Part 3: sorting
# ---------------------------------------------------------------------------
FAMS = ["Alda", "Bren", "Cole", "Dion", "Elan", "Finn", "Gwen", "Hale"]
GIVS = ["Ivan", "Jade", "Kurt", "Lena", "Mara", "Nils", "Omar", "Pera"]
WORDS = ["Kite", "Lamp", "Moss", "Nest", "Opal", "Pine"]
LETTERS = "abcdefghijklmnopqrstuvwxyz"

SORT_MACROS = (
    '<macro name="m_auth"><names variable="author"><name/><substitute><names variable="editor"><name/></names></substitute></names></macro>'
    '<macro name="m_etal"><names variable="author"><name et-al-min="3" et-al-use-first="1"/>'
    '<substitute><names variable="editor"><name/></names></substitute></names></macro>'
    '<macro name="m_short"><names variable="author"><name form="short"/></names></macro>'
    '<macro name="m_count"><names variable="author"><name form="count"/></names></macro>'
    '<macro name="m_label"><names variable="editor translator"><name/><label prefix=" (" suffix=")"/></names></macro>'
    '<macro name="m_title"><text variable="title"/></macro>'
    '<macro name="m_cont"><group delimiter=" "><text variable="container-title"/><text variable="title"/></group></macro>'
    '<macro name="m_vol"><number variable="volume"/></macro>'
    '<macro name="m_year"><date variable="issued"><date-part name="year"/></date></macro>'
    '<macro name="m_ym"><date variable="issued"><date-part name="year"/><date-part name="month" form="numeric"/></date></macro>'
    '<macro name="m_loc"><date variable="issued" form="numeric" date-parts="year"/></macro>'
    '<macro name="m_full"><date variable="issued"><date-part name="year"/><date-part name="month" form="numeric"/>'
    '<date-part name="day"/></date></macro>'
)
ID = '<text variable="call-number"/>'


def rnd_name_list(rnd, maxn=4):
    n = rnd.randint(1, maxn)
    return [{"family": rnd.choice(FAMS), "given": rnd.choice(GIVS)} for _ in range(n)]


def rnd_date(rnd, years=(1999, 2000, 2001, 2002)):
    y = rnd.choice(years)
    g = rnd.choice([1, 1, 2, 2, 3, 3, 3])
    m = rnd.randint(1, 12)
    d = rnd.randint(1, 28)
    parts = [y, m, d][:g]
    if rnd.random() < 0.2:
        y2 = y + rnd.randint(0, 2)
        m2, d2 = rnd.randint(1, 12), rnd.randint(1, 28)
        p2 = [y2, m2, d2][:g]
        if p2 > parts:
            return [parts, p2]
    return [parts]


def date_key(dp):
    """spec: YYYYMMDD with zeros; start then end; ranges after singles with the same start."""
    s = tuple(dp[0]) + (0,) * (3 - len(dp[0]))
    if len(dp) > 1:
        e = tuple(dp[1]) + (0,) * (3 - len(dp[1]))
        return s + (1,) + e
    return s + (0, 0, 0, 0)


def gen_items(rnd, n, **opt):
    titles = set()
    out = []
    for i in range(n):
        while True:
            t = "".join(rnd.choice(LETTERS) for _ in range(4))
            t = "".join(c.upper() if rnd.random() < 0.4 else c for c in t)
            if t.lower() not in titles:
                titles.add(t.lower())
                break
        x = {"id": f"i{i}", "type": "book", "title": t, "call-number": f"n{i:02d}"}
        if rnd.random() < 0.85:
            x["author"] = rnd_name_list(rnd)
        elif rnd.random() < 0.7:
            x["editor"] = rnd_name_list(rnd, 2)
        if rnd.random() < 0.2 and "author" in x:
            x["editor"] = rnd_name_list(rnd, 2)
        if rnd.random() < 0.85:
            x["issued"] = {"date-parts": rnd_date(rnd, opt.get("years", (1999, 2000, 2001, 2002)))}
        if rnd.random() < 0.8:
            v = rnd.choice([1, 2, 9, 10, 11, 100, 25, 3])
            x["volume"] = rnd.choice([v, str(v)])
        if rnd.random() < 0.6:
            x["container-title"] = rnd.choice(WORDS)
        out.append(x)
    return out


def trunc(names, mn, uf, ul):
    if mn is None or len(names) < mn:
        return names
    if ul and len(names) - uf >= 2:
        return names[:uf] + [names[-1]]
    return names[:uf]


def names_of(x):
    if x.get("author"):
        return x["author"]
    return x.get("editor") or []


# key spec: dict(kind='var'|'macro', name, dir, ov=(min,uf,ul) or None)
def key_xml(k):
    ov = ""
    if k.get("ov"):
        mn, uf, ul = k["ov"]
        ov = f' names-min="{mn}" names-use-first="{uf}"' + (' names-use-last="true"' if ul else "")
    d = "" if k.get("dir", "asc") == "asc" else ' sort="descending"'
    if k["kind"] == "var":
        return f'<key variable="{k["name"]}"{d}{ov}/>'
    return f'<key macro="{k["name"]}"{d}{ov}/>'


MACRO_ETAL = (3, 1, False)


def key_val(k, x):
    """Reference sort key value (None = empty) following the spec text."""
    kind, nm = k["kind"], k["name"]
    if kind == "var":
        if nm == "title":
            return re.sub(r"<[^>]+>", "", x["title"]).lower()
        if nm == "author":
            return tuple((n["family"].lower(), n["given"].lower()) for n in x["author"]) if x.get("author") else None
        if nm == "editor":
            return tuple((n["family"].lower(), n["given"].lower()) for n in x["editor"]) if x.get("editor") else None
        if nm in ("issued", "accessed"):
            return date_key(x[nm]["date-parts"]) if nm in x else None
        if nm == "volume":
            return (int(x["volume"]) if str(x["volume"]).isdigit() else str(x["volume"]).lower()) if "volume" in x else None
        if nm == "container-title":
            return x.get("container-title", "").lower() or None
        if nm == "call-number":
            return x["call-number"]
        raise KeyError(nm)
    # macros
    if nm in ("m_auth", "m_etal", "m_short", "m_count"):
        names = names_of(x) if nm in ("m_auth", "m_etal") else (x.get("author") or [])
        if not names:
            return None
        if nm == "m_count":
            return len(names)
        base = MACRO_ETAL if nm == "m_etal" else (None, 1, False)
        mn, uf, ul = base
        if k.get("ov"):
            mn, uf, ul = k["ov"]
        names = trunc(names, mn, uf, ul)
        if nm == "m_short":
            return tuple((n["family"].lower(),) for n in names)
        return tuple((n["family"].lower(), n["given"].lower()) for n in names)
    if nm == "m_title":
        return re.sub(r"<[^>]+>", "", x["title"]).lower()
    if nm == "m_cont":
        return " ".join(p for p in (x.get("container-title", ""), re.sub(r"<[^>]+>", "", x["title"])) if p).lower()
    if nm == "m_vol":
        return key_val(K("var", "volume"), x)
    if nm in ("m_year", "m_loc"):
        if "issued" not in x:
            return None
        s = date_key(x["issued"]["date-parts"])  # (sy,sm,sd,rangeflag,ey,em,ed); a range renders both ends
        return (s[0], s[3], s[4] if s[3] else 0)
    if nm == "m_ym":
        if "issued" not in x:
            return None
        s = date_key(x["issued"]["date-parts"])
        return (s[0], s[1], s[3], s[4] if s[3] else 0, s[5] if s[3] else 0)
    if nm == "m_full":
        return date_key(x["issued"]["date-parts"]) if "issued" in x else None
    if nm == "m_label":
        # editor/translator with labels, labels excluded from the key
        for v in ("editor", "translator"):
            if x.get(v):
                return tuple((n["family"].lower(), n["given"].lower()) for n in x[v])
        return None
    raise KeyError(nm)


def ref_sort(items, keys):
    cur = list(items)
    for k in reversed(keys):
        vals = [(key_val(k, x), x) for x in cur]
        full = [(v, x) for v, x in vals if v is not None]
        empt = [x for v, x in vals if v is None]
        full.sort(key=lambda t: t[0], reverse=(k.get("dir", "asc") == "desc"))
        cur = [x for _, x in full] + empt
    return cur


def sort_style(keys, mode):
    srt = "<sort>" + "".join(key_xml(k) for k in keys) + "</sort>"
    if mode == "citation":
        return style(ID, citation_sort=srt, macros=SORT_MACROS, layout_attrs='delimiter=", "')
    return style(ID, ID, bibliography_sort=srt, macros=SORT_MACROS)


def sort_jobs(keys, items, mode):
    """returns job; expected: call-number list."""
    if mode == "citation":
        return job(sort_style(keys, mode), items)
    return job(sort_style(keys, mode), items, mode="bibliography")


def run_sort_cases(cfgs, modes=("citation", "bibliography"), label=""):
    """cfgs: list of (label, keys, items). Compares full order to the reference."""
    cases = []
    for lab, keys, items in cfgs:
        exp = [x["call-number"] for x in ref_sort(items, keys)]
        for m in modes:
            e = (", ".join(exp) if m == "citation" else "\n".join(exp))
            cases.append((f"{m} {lab}", sort_jobs(keys, items, m), e))
    return run_cases(cases, pick_last=False)


def K(kind, name, dir="asc", ov=None):
    return {"kind": kind, "name": name, "dir": dir, "ov": ov}


TK = K("var", "title")


@rule("sort.cited-order", 2055, "In the absence of cs:sort, cites and bibliographic entries appear in the order in which they are cited",
      "examples")
def _():
    items = [it(f"i{k}", f"T{k}", call_number=None) for k in range(6)]
    for x in items:
        x["call-number"] = "n" + x["id"][1:]
        x.pop("call_number", None)
    st_c = style(ID, macros=SORT_MACROS, layout_attrs='delimiter=", "')
    st_b = style(ID, ID)
    cls = [cl(["i3", "i1"], cid="c1"), cl(["i5", "i0", "i3"], cid="c2", note=0)]
    cases = [("citation cluster order", job(st_c, items, clusters=[cl(["i4", "i2", "i0", "i1"])]), "n4, n2, n0, n1"),
             ("bib cited order", job(st_b, items, mode="bibliography", clusters=cls), "n3\nn1\nn5\nn0")]
    return run_cases(cases, pick_last=False)


@rule("sort.variable-title", 2066, "Sorting is case-insensitive; sort key of a variable is its string value without rich text markup",
      "generated, python reference")
def _():
    rnd = random.Random(2066)
    cfgs = []
    for n in range(12):
        items = gen_items(rnd, 10)
        cfgs.append((f"asc{n}", [K("var", "title")], items))
        cfgs.append((f"desc{n}", [K("var", "title", "desc")], items))
    # markup: <i> and <b> must not take part in the key
    items = []
    for i, t in enumerate(["<i>Zebra</i>", "Apple", "<b>mango</b>", "banana", "<i>Cherry</i> pie", "Date"]):
        items.append({"id": f"i{i}", "type": "book", "title": t, "call-number": f"n{i:02d}"})
    cfgs.append(("markup", [K("var", "title")], items))
    cfgs.append(("markup-macro", [K("macro", "m_title")], items))
    return run_sort_cases(cfgs)


@rule("sort.direction", 2062, "sort=ascending (default) | descending", "exhaustive: attribute values x var/macro keys")
def _():
    rnd = random.Random(2062)
    cfgs = []
    for nm, kind in (("title", "var"), ("issued", "var"), ("volume", "var"), ("author", "var"), ("m_auth", "macro"),
                     ("m_title", "macro"), ("m_vol", "macro"), ("m_year", "macro")):
        for d in ("asc", "desc"):
            items = gen_items(rnd, 10)
            cfgs.append((f"{kind}:{nm} {d}", [K(kind, nm, d), TK], items))
    out = run_sort_cases(cfgs)
    # explicit sort="ascending" equals default
    items = gen_items(rnd, 8)
    js = job(style(ID, citation_sort='<sort><key variable="title" sort="ascending"/></sort>', layout_attrs='delimiter=", "'), items)
    exp = ", ".join(x["call-number"] for x in ref_sort(items, [TK]))
    o2 = run_cases([("explicit ascending", js, exp)], pick_last=False)
    return out if out.status != PASS else o2


@rule("sort.invalid-values", 2062, "sort attribute / cs:sort must contain cs:key / key must name a variable or macro",
      "negative examples")
def _():
    items = gen_items(random.Random(1), 3)
    jobs = []
    jobs.append(("sort=up", job(style(ID, citation_sort='<sort><key variable="title" sort="up"/></sort>'), items)))
    jobs.append(("empty cs:sort", job(style(ID, citation_sort="<sort></sort>"), items)))
    jobs.append(("unknown macro", job(style(ID, citation_sort='<sort><key macro="nosuch"/></sort>'), items)))
    jobs.append(("unknown variable", job(style(ID, citation_sort='<sort><key variable="nosuchvar"/></sort>'), items)))
    jobs.append(("key without variable/macro", job(style(ID, citation_sort="<sort><key/></sort>"), items)))
    return reject_check(jobs)


@rule("sort.multi-key", 2073, "Sort keys are evaluated in sequence: primary, secondary, tertiary on ties", "generated, python reference")
def _():
    rnd = random.Random(2073)
    pool = [("var", "title"), ("var", "issued"), ("var", "volume"), ("var", "author"), ("macro", "m_auth"),
            ("macro", "m_short"), ("macro", "m_count"), ("macro", "m_year"), ("macro", "m_vol"), ("macro", "m_cont")]
    cfgs = []
    for n in range(60):
        nk = rnd.randint(2, 3)
        ks = [K(*rnd.choice(pool), rnd.choice(["asc", "desc"])) for _ in range(nk)] + [TK]
        cfgs.append((f"cfg{n}", ks, gen_items(rnd, 12)))
    return run_sort_cases(cfgs)


@rule("sort.empty-last", 2079, "Items with an empty sort key value are placed at the end, both for ascending and descending sorts",
      "generated + exhaustive over keys x directions")
def _():
    rnd = random.Random(2079)
    cfgs = []
    for nm, kind in (("title", "var"), ("issued", "var"), ("volume", "var"), ("author", "var"), ("container-title", "var"),
                     ("m_auth", "macro"), ("m_cont", "macro"), ("m_vol", "macro"), ("m_year", "macro"), ("m_count", "macro")):
        for d in ("asc", "desc"):
            items = gen_items(rnd, 12)
            # force several empties
            for x in items[:4]:
                for f in ("issued", "volume", "author", "editor", "container-title"):
                    if rnd.random() < 0.5:
                        x.pop(f, None)
            cfgs.append((f"{kind}:{nm} {d}", [K(kind, nm, d), TK], items))
    return run_sort_cases(cfgs)


@rule("sort.names-var", 2095, "name variables via variable=: name list string, form long, name-as-sort-order all (family, given)",
      "generated, python reference")
def _():
    rnd = random.Random(2095)
    cfgs = []
    for n in range(20):
        for d in ("asc", "desc"):
            cfgs.append((f"author {d} {n}", [K("var", "author", d), TK], gen_items(rnd, 12)))
    # given-name decides when families tie; multiple names compared in order
    items = [{"id": f"i{i}", "type": "book", "title": f"T{i}", "call-number": f"n{i}",
              "author": a} for i, a in enumerate([
        [{"family": "Alda", "given": "Mara"}], [{"family": "Alda", "given": "Ivan"}],
        [{"family": "Alda", "given": "Ivan"}, {"family": "Bren", "given": "Kurt"}],
        [{"family": "Alda", "given": "Ivan"}, {"family": "Bren", "given": "Jade"}], [{"family": "Bren", "given": "Ivan"}]])]
    cfgs.append(("given/multi", [K("var", "author")], items))
    return run_sort_cases(cfgs)


@rule("sort.names-var-no-etal-no-substitute", 2150, "variable key is not subject to et-al abbreviation or substitution (macro advantages 1+2)",
      "examples")
def _():
    # style-level et-al would truncate rendering; a variable key must use the whole list
    items = [{"id": "i0", "type": "book", "title": "A", "call-number": "n0", "author": [{"family": "Bren", "given": "Ivan"}, {"family": "Alda", "given": "Ivan"}, {"family": "Alda", "given": "Jade"}]},
             {"id": "i1", "type": "book", "title": "B", "call-number": "n1", "author": [{"family": "Bren", "given": "Ivan"}, {"family": "Alda", "given": "Ivan"}, {"family": "Elan", "given": "Jade"}]},
             {"id": "i2", "type": "book", "title": "C", "call-number": "n2", "editor": [{"family": "Aaaa", "given": "Ivan"}]}]
    cases = []
    for mode in ("citation", "bibliography"):
        st = (style(ID, citation_sort='<sort><key variable="author"/></sort>', style_attrs='', macros=SORT_MACROS,
                    layout_attrs='delimiter=", "') if mode == "citation" else
              style(ID, ID, bibliography_sort='<sort><key variable="author"/></sort>', macros=SORT_MACROS))
        st = st.replace('<citation ', '<citation et-al-min="2" et-al-use-first="1" ').replace('<bibliography ', '<bibliography et-al-min="2" et-al-use-first="1" ')
        # author-less editor item (no substitution for a variable key) sorts last
        e = "n0, n1, n2" if mode == "citation" else "n0\nn1\nn2"
        cases.append((mode, job(st, items, mode=mode if mode == "bibliography" else "citation"), e))
    return run_cases(cases, pick_last=False)


@rule("sort.names-macro", 2120, "macro keys: substitution, form=short (surname only), form=count, labels excluded, et-al terms excluded",
      "generated, python reference")
def _():
    rnd = random.Random(2120)
    cfgs = []
    for nm in ("m_auth", "m_etal", "m_short", "m_count", "m_label"):
        for d in ("asc", "desc"):
            for n in range(6):
                items = gen_items(rnd, 12)
                for x in items:
                    if nm == "m_label" and rnd.random() < 0.7:
                        x["translator"] = rnd_name_list(rnd, 2)
                cfgs.append((f"{nm} {d} {n}", [K("macro", nm, d), TK], items))
    return run_sort_cases(cfgs)


@rule("sort.names-macro-label-excluded", 2118, "When sorting by name variables in a macro, cs:label elements are excluded from the key",
      "example")
def _():
    # equal names, labels differ ("ed." vs "trans."): without label the tie falls to the title key
    nm = [{"family": "Alda", "given": "Ivan"}, {"family": "Bren", "given": "Kurt"}]
    items = [{"id": "i0", "type": "book", "title": "Zzzz", "call-number": "n0", "editor": nm},
             {"id": "i1", "type": "book", "title": "Aaaa", "call-number": "n1", "translator": nm}]
    cfgs = [("label tie", [K("macro", "m_label"), TK], items)]
    return run_sort_cases(cfgs)


@rule("sort.names-override", 2063, "names-min / names-use-first / names-use-last override et-al settings for keys (all combos)",
      "exhaustive over (min, use-first) grid + generated, python reference")
def _():
    rnd = random.Random(2063)
    cfgs = []
    for mn in (2, 3, 4):
        for uf in (1, 2, 3):
            if uf >= mn:
                continue
            for macro in ("m_auth", "m_etal", "m_short"):
                items = gen_items(rnd, 12)
                for x in items:
                    if rnd.random() < 0.7:
                        x["author"] = rnd_name_list(rnd, 5)
                cfgs.append((f"{macro} min={mn} uf={uf}", [K("macro", macro, "asc", (mn, uf, False)), TK], items))
    return run_sort_cases(cfgs)


@rule("sort.names-override-spec-example", 2092, "example key macro=author names-min=3 names-use-first=3, then issued descending",
      "spec example, generated")
def _():
    rnd = random.Random(2092)
    cfgs = []
    for n in range(10):
        items = gen_items(rnd, 12)
        for x in items:
            if rnd.random() < 0.6:
                x["author"] = rnd_name_list(rnd, 5)
        cfgs.append((f"ex{n}", [K("macro", "m_etal", "asc", (3, 3, False)), K("var", "issued", "desc"), TK], items))
    return run_sort_cases(cfgs)


@rule("sort.names-use-last", 2063, "names-use-last overrides et-al-use-last", "generated, python reference")
def _():
    rnd = random.Random(2064)
    cfgs = []
    for n in range(12):
        items = gen_items(rnd, 12)
        for x in items:
            x["author"] = rnd_name_list(rnd, 6)
        cfgs.append((f"ul{n}", [K("macro", "m_auth", "asc", (3, 1, True)), TK], items))
        cfgs.append((f"ul2-{n}", [K("macro", "m_auth", "asc", (4, 2, True)), TK], items))
    return run_sort_cases(cfgs)


@rule("sort.dates-var", 2102, "dates via variable=: YYYYMMDD with zeros for missing parts; less specific before more specific; ranges after singles",
      "generated, python reference")
def _():
    rnd = random.Random(2102)
    cfgs = []
    for n in range(30):
        for d in ("asc", "desc"):
            cfgs.append((f"issued {d} {n}", [K("var", "issued", d), TK], gen_items(rnd, 14)))
    # spec examples verbatim
    def mk(dps):
        return [{"id": f"i{i}", "type": "book", "title": f"T{i}", "call-number": f"n{i}", "issued": {"date-parts": dp}}
                for i, dp in enumerate(dps)]
    ex1 = mk([[[2000, 5, 1]], [[2000, 5]], [[2000]]])
    ex2 = mk([[[2002, 3], [2009]], [[2000], [2005]], [[2002], [2003]], [[2000], [2001]]])
    ex3 = mk([[[2000], [2002]], [[2000]]])
    for nm, e in (("2000,May2000,May1", ex1), ("ranges", ex2), ("range after single", ex3)):
        cfgs.append((nm, [K("var", "issued")], e))
    return run_sort_cases(cfgs)


@rule("sort.dates-var-examples-order", 2105, "explicit orders from the spec text", "spec examples")
def _():
    def mk(dps):
        return [{"id": f"i{i}", "type": "book", "title": f"T{i}", "call-number": f"n{i}", "issued": {"date-parts": dp}}
                for i, dp in enumerate(dps)]
    cases = []
    # '2000, May 2000, May 1st 2000'
    it1 = mk([[[2000, 5, 1]], [[2000]], [[2000, 5]]])
    cases.append(("specificity", job(sort_style([K("var", "issued")], "citation"), it1), "n1, n2, n0"))
    # '2000-2001, 2000-2005, 2002-2003, 2002-2009'
    it2 = mk([[[2002], [2009]], [[2000], [2005]], [[2002], [2003]], [[2000], [2001]]])
    cases.append(("ranges", job(sort_style([K("var", "issued")], "citation"), it2), "n3, n1, n2, n0"))
    it3 = mk([[[2000], [2002]], [[2000]]])
    cases.append(("range after single", job(sort_style([K("var", "issued")], "citation"), it3), "n1, n0"))
    return run_cases(cases, pick_last=False)


@rule("sort.dates-negative", 2105, "Negative years are sorted inversely, e.g. 100BC, 50BC, 50AD, 100AD", "example + generated")
def _():
    def mk(ys):
        return [{"id": f"i{i}", "type": "book", "title": f"T{i}", "call-number": f"n{i}", "issued": {"date-parts": [[y]]}}
                for i, y in enumerate(ys)]
    cases = []
    its = mk([100, -50, 50, -100])
    cases.append(("BC/AD asc", job(sort_style([K("var", "issued")], "citation"), its), "n3, n1, n2, n0"))
    cases.append(("BC/AD desc", job(sort_style([K("var", "issued", "desc")], "citation"), its), "n0, n2, n1, n3"))
    rnd = random.Random(2106)
    gen = []
    for n in range(10):
        ys = rnd.sample([-300, -100, -50, -1, 1, 50, 100, 1999], 6)
        items = mk(ys)
        exp = ", ".join(x["call-number"] for x in sorted(items, key=lambda x: x["issued"]["date-parts"][0][0]))
        cases.append((f"gen{n}", job(sort_style([K("var", "issued")], "citation"), items), exp))
    return run_cases(cases, pick_last=False)


@rule("sort.dates-season", 2107, "Seasons are ignored for sorting", "example (ties fall to the next key)")
def _():
    def mk(spec):
        out = []
        for i, (y, seas, t) in enumerate(spec):
            d = {"date-parts": [[y]]}
            if seas:
                d["season"] = seas
            out.append({"id": f"i{i}", "type": "book", "title": t, "call-number": f"n{i}", "issued": d})
        return out
    its = mk([(2000, 4, "Aaaa"), (2000, 1, "Dddd"), (2000, 3, "Bbbb"), (2000, None, "Cccc"), (1999, 2, "Eeee")])
    cases = [("season ignored", job(sort_style([K("var", "issued"), TK], "citation"), its), "n4, n0, n2, n3, n1")]
    return run_cases(cases, pick_last=False)


@rule("sort.dates-macro", 2146, "macros return only the date-parts that would be rendered (date-parts attribute / cs:date-part listing)",
      "generated, python reference")
def _():
    rnd = random.Random(2146)
    cfgs = []
    for nm in ("m_year", "m_ym", "m_loc"):
        for d in ("asc", "desc"):
            for n in range(6):
                cfgs.append((f"{nm} {d} {n}", [K("macro", nm, d), TK], gen_items(rnd, 12)))
    for n in range(4):
        cfgs.append((f"m_full {n}", [K("macro", "m_full"), TK], gen_items(rnd, 12)))
    return run_sort_cases(cfgs)


@rule("sort.numbers", 2112, "number variables are sorted as integers (not as strings); non-numeric text as text",
      "generated, python reference")
def _():
    rnd = random.Random(2112)
    cfgs = []
    for kind, nm in (("var", "volume"), ("macro", "m_vol")):
        for d in ("asc", "desc"):
            for n in range(6):
                cfgs.append((f"{nm} {d} {n}", [K(kind, nm, d), TK], gen_items(rnd, 12)))
    # string comparison would give 10 < 2 ; numerical gives 2 < 10
    its = [{"id": f"i{i}", "type": "book", "title": f"T{i}", "call-number": f"n{i}", "volume": v}
           for i, v in enumerate(["10", "2", "100", "9", "1"])]
    cfgs.append(("numeric not lexical", [K("var", "volume")], its))
    # text-only values compare as text
    its2 = [{"id": f"i{i}", "type": "book", "title": f"T{i}", "call-number": f"n{i}", "volume": v}
            for i, v in enumerate(["Beta", "alpha", "Gamma"])]
    cfgs.append(("text values", [K("var", "volume")], its2))
    return run_sort_cases(cfgs)


@rule("sort.citation-number", 2055, "citation-number as sort key (sorting cites by citation number), ascending and descending",
      "generated, python reference")
def _():
    rnd = random.Random(2155)
    cases = []
    items = [it(f"i{k}", f"T{k}") for k in range(1, 11)]
    for x in items:
        x["call-number"] = "n" + x["id"][1:]
    st = {}
    for d in ("asc", "desc"):
        dd = "" if d == "asc" else ' sort="descending"'
        st[d] = style(ID, citation_sort=f'<sort><key variable="citation-number"{dd}/></sort>', layout_attrs='delimiter=", "')
    for n in range(20):
        sub = rnd.sample(range(1, 11), rnd.randint(2, 8))
        for d in ("asc", "desc"):
            exp = sorted(sub, reverse=(d == "desc"))
            cases.append((f"{d} {sub}", job(st[d], items, clusters=[cl([f"i{k}" for k in range(1, 11)], cid="c1"),
                                                                    cl([f"i{k}" for k in sub], cid="c2")]),
                          ", ".join(f"n{k}" for k in exp)))
    return run_cases(cases)


@rule("sort.stable-ties", 2073, "items sharing all sort key values keep their cited order (keys exhausted)", "generated")
def _():
    rnd = random.Random(2074)
    cases = []
    for n in range(15):
        items = gen_items(rnd, 10)
        for x in items:
            x["volume"] = rnd.choice([1, 2])
        keys = [K("var", "volume", rnd.choice(["asc", "desc"]))]
        exp = ", ".join(x["call-number"] for x in ref_sort(items, keys))
        cases.append((f"ties{n}", job(sort_style(keys, "citation"), items), exp))
        cases.append((f"bibties{n}", job(sort_style(keys, "bibliography"), items, mode="bibliography"),
                      "\n".join(x["call-number"] for x in ref_sort(items, keys))))
    return run_cases(cases, pick_last=False)


@rule("sort.random-mix", 2073, "random mixes of up to 3 keys (var/macro/direction/overrides) incl. both citation and bibliography",
      "generated, python reference (fixed seed)")
def _():
    rnd = random.Random(20250101)
    pool = [K("var", "title"), K("var", "issued"), K("var", "volume"), K("var", "author"), K("var", "container-title"),
            K("macro", "m_auth"), K("macro", "m_etal"), K("macro", "m_short"), K("macro", "m_count"), K("macro", "m_year"),
            K("macro", "m_ym"), K("macro", "m_vol"), K("macro", "m_cont"), K("macro", "m_label"),
            K("macro", "m_auth", "asc", (2, 1, False)), K("macro", "m_etal", "asc", (4, 2, False))]
    cfgs = []
    for n in range(120):
        ks = []
        for _ in range(rnd.randint(1, 3)):
            k = dict(rnd.choice(pool))
            k["dir"] = rnd.choice(["asc", "desc"])
            ks.append(k)
        ks.append(TK)
        items = gen_items(rnd, rnd.randint(5, 14))
        for x in items:
            if rnd.random() < 0.3:
                x["translator"] = rnd_name_list(rnd, 2)
        cfgs.append((f"mix{n}", ks, items))
    return run_sort_cases(cfgs)


not_checkable("sort.where", 2057, "cs:citation and cs:bibliography may include a cs:sort child element before cs:layout",
              "document structure/schema rule; positive cases exercised by every sort.* check, element order is a schema constraint")
not_checkable("sort.key-attrs", 2063, "attributes names-min/-use-first/-use-last ... affect all names generated via macros called by cs:key",
              "behaviour covered by sort.names-override / sort.names-use-last")
not_checkable("sort.rich-text", 2090, "sort key value consists of the string value, without rich text markup", "covered by sort.variable-title (markup case)")
not_checkable("sort.macro-advantages", 2133, "four advantages in using the same macro for rendering and sorting",
              "explanatory prose; each advantage (substitution, et-al, short, count) is exercised by sort.names-macro")
not_checkable("sort.sorting-sections", 2086, "The sort key value of a variable or macro can differ from the normal rendered output",
              "introductory sentence; specifics are checked by the sort.* rules below it")
not_checkable("sort.collation", 2064, "Sorting is case-insensitive (collation details beyond case folding)",
              "the spec fixes no collation order for accents/punctuation; only ASCII case-insensitivity is checked")
not_checkable("sort.date-localized", 2146, "listing of cs:date-part elements for non-localized dates",
              "covered by sort.dates-macro (m_ym, m_full non-localized; m_loc localized)")
not_checkable("sort.numbers-mixed", 2116, "If the original variable value only consists of non-numeric text, the value is returned as a text string",
              "relative order of numeric and text values is unspecified; only all-numeric and all-text sets are checked")

sys.exit(main("options_sorting", "Citation/bibliography options and sorting"))
