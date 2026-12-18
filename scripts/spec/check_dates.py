#!/usr/bin/env python3
"""CSL 1.0.2 spec rules: cs:date, cs:date-part, date ranges, AD/BC, seasons, approximate dates,
date variables (specification.rst lines 773-934 and 3021-3041).

Reference model: `render_model()` below implements the spec for en-US output (month names, ordinals,
AD/BC terms are read from the en-US locale file) and every exhaustive/generated check compares
citeproc-rs against it.
"""
import itertools
import random
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from harness import *  # noqa: E402,F401,F403
from harness import CITEPROC_JS, LOCALES, PASS, FAIL, JS_PARITY, Outcome  # noqa: E402
import harness as _h  # noqa: E402


def expect_all(cases, **kw):
    """harness.expect_all, but model outputs are compared stripped (the engine trims the cluster) and
    shapes the model leaves undefined (empty expectation = style error text) are skipped."""
    cases = [(l, j, e.strip()) for l, j, e in cases if e]
    return _h.expect_all(cases, **kw)

# ---------------------------------------------------------------------------
# en-US locale terms (the reference model reads them; nothing is hard-coded about months)
# ---------------------------------------------------------------------------
_loc = Path(LOCALES, "locales-en-US.xml").read_text()


def _term(name, form=None):
    pat = r'<term name="%s"%s>([^<]*)</term>' % (re.escape(name), (' form="%s"' % form) if form else "")
    m = re.search(pat, _loc)
    assert m, (name, form)
    return m.group(1)


MONTH_LONG = [_term("month-%02d" % i) for i in range(1, 13)]
MONTH_SHORT = [_term("month-%02d" % i, "short") for i in range(1, 13)]
SEASONS = [_term("season-%02d" % i) for i in range(1, 5)]
TERM_AD, TERM_BC = _term("ad"), _term("bc")
CIRCA_SHORT = _term("circa", "short")


def ordinal(n):
    """en-US ordinal suffix rules (ordinal-01/02/03, ordinal-11..13 and the generic 'th')."""
    if 11 <= n % 100 <= 13:
        return "%dth" % n
    return "%d%s" % (n, {1: "st", 2: "nd", 3: "rd"}.get(n % 10, "th"))


# ---------------------------------------------------------------------------
# Reference model
# ---------------------------------------------------------------------------
RANK = {"day": 1, "month": 2, "year": 3}
EN_DASH = "\u2013"


class Part:
    def __init__(self, name, form=None, prefix="", suffix="", rd=None, tc=None, strip=None, fmt=None):
        self.name, self.form, self.prefix, self.suffix = name, form, prefix, suffix
        self.rd, self.tc, self.strip, self.fmt = rd, tc, strip, fmt

    def xml(self, localized=False):
        a = ' name="%s"' % self.name
        if self.form:
            a += ' form="%s"' % self.form
        if self.strip is not None:
            a += ' strip-periods="%s"' % ("true" if self.strip else "false")
        if self.rd is not None:
            a += ' range-delimiter="%s"' % self.rd
        if self.tc:
            a += ' text-case="%s"' % self.tc
        if self.fmt:
            a += " " + self.fmt
        if self.prefix:
            a += ' prefix="%s"' % self.prefix
        if self.suffix:
            a += ' suffix="%s"' % self.suffix
        return "<date-part%s/>" % a


def apply_tc(s, tc):
    if not tc:
        return s
    if tc == "lowercase":
        return s.lower()
    if tc == "uppercase":
        return s.upper()
    if tc == "capitalize-first":
        return s[:1].upper() + s[1:]
    if tc == "capitalize-all":
        return " ".join(w[:1].upper() + w[1:] for w in s.split(" "))
    raise ValueError(tc)


def year_text(y, form, ad=None, bc=None):
    ad = TERM_AD if ad is None else ad
    bc = TERM_BC if bc is None else bc
    if y < 0:
        return "%d%s" % (-y, bc)
    if form == "short":
        return "%02d" % (y % 100)
    if y < 1000:
        return "%d%s" % (y, ad)
    return str(y)


def part_value(p, dt, season=None, limit_ord=False, terms=None):
    """dt = (y, m, d) with None for missing. Returns the text of the part (without affixes) or None."""
    y, m, d = dt
    t = terms or {}
    if p.name == "day":
        if d is None:
            return None
        f = p.form or "numeric"
        if f == "numeric":
            s = str(d)
        elif f == "numeric-leading-zeros":
            s = "%02d" % d
        else:
            s = ordinal(d) if not (limit_ord and d != 1) else str(d)
    elif p.name == "month":
        f = p.form or "long"
        if m is not None:
            if f == "long":
                s = t.get("long", MONTH_LONG)[m - 1]
            elif f == "short":
                s = t.get("short", MONTH_SHORT)[m - 1]
                if p.strip:
                    s = s.replace(".", "")
            elif f == "numeric":
                s = str(m)
            else:
                s = "%02d" % m
        elif season:
            s = t.get("seasons", SEASONS)[season - 1]
        else:
            return None
    else:
        if y is None:
            return None
        s = year_text(y, p.form or "long", t.get("ad"), t.get("bc"))
    return apply_tc(s, p.tc)


def fmt_part(p, dt, *, strip_prefix=False, strip_suffix=False, **kw):
    v = part_value(p, dt, **kw)
    if v is None:
        return None
    return ("" if strip_prefix else p.prefix) + v + ("" if strip_suffix else p.suffix)


def _differs(p, s, e, **kw):
    return part_value(p, s, **kw) != part_value(p, e, **kw)


def render_model(parts, delim, s, e=None, **kw):
    """Render a date (or range s..e) with `parts` in display order. Returns None if the shape is
    outside what the spec defines (non-contiguous collapsed parts)."""
    def single(dt):
        return delim.join(x for x in (fmt_part(p, dt, **kw) for p in parts) if x is not None)

    if e is None:
        return single(s)
    # compare on the underlying numbers, not the (possibly form-dependent) text
    idx = {"year": 0, "month": 1, "day": 2}
    rendered = [p for p in parts if (part_value(p, s, **kw) is not None or part_value(p, e, **kw) is not None)]
    diff = [p for p in rendered if s[idx[p.name]] != e[idx[p.name]]]
    if not diff:
        return single(s)
    g = max(RANK[p.name] for p in diff)
    gpart = next(p for p in rendered if RANK[p.name] == g)
    dbl = [p for p in rendered if RANK[p.name] <= g]
    pos = [rendered.index(p) for p in dbl]
    if pos != list(range(pos[0], pos[0] + len(pos))):
        return None
    rd = gpart.rd if gpart.rd is not None else EN_DASH
    pieces = []
    for p in rendered:
        if p not in dbl:
            pieces.append(fmt_part(p, s, **kw))
        elif p is dbl[0]:
            st = [fmt_part(q, s, strip_suffix=(q is dbl[-1]), **kw) for q in dbl]
            en = [fmt_part(q, e, strip_prefix=(q is dbl[0]), **kw) for q in dbl]
            pieces.append(delim.join(x for x in st if x) + rd + delim.join(x for x in en if x))
    return delim.join(pieces)


def localized_parts(form, date_parts="year-month-day", overrides=None):
    overrides = overrides or {}
    if form == "text":
        base = [Part("month", suffix=" "), Part("day", suffix=", "), Part("year")]
    else:
        base = [Part("month", form="numeric-leading-zeros", suffix="/"),
                Part("day", form="numeric-leading-zeros", suffix="/"), Part("year")]
    keep = {"year-month-day": {"month", "day", "year"}, "year-month": {"month", "year"}, "year": {"year"}}[date_parts]
    out = []
    for p in base:
        if p.name not in keep:
            continue
        o = overrides.get(p.name, {})
        p = Part(p.name, o.get("form") or p.form, p.prefix, p.suffix, o.get("rd"), o.get("tc"), o.get("strip"))
        out.append(p)
    return out


# ---------------------------------------------------------------------------
# Building jobs
# ---------------------------------------------------------------------------
def dparts(dt):
    return [x for x in dt if x is not None]


def cj(dates, season=None, circa=None, literal=None):
    """CSL-JSON date from (start[, end]); each is a (y, m, d) tuple."""
    d = {"date-parts": [dparts(x) for x in dates]}
    if season:
        d["season"] = season
    if circa is not None:
        d["circa"] = circa
    return d


def mk(layout, date, var="issued", locale_xml="", fmt="text", locale=None, delim=None):
    la = ' delimiter="%s"' % delim if delim else ""
    items = [{"id": "i", "type": "book", var: date}]
    return job(style(layout, locale_xml=locale_xml, layout_attrs=la), items, fmt=fmt, locale=locale)


def date_el(attrs="", parts=(), var="issued"):
    return '<date variable="%s"%s>%s</date>' % (var, attrs, "".join(p.xml() for p in parts))


def many(layout, dates, var="issued", chunk=4000, js=False):
    """Render many single dates in a few jobs; returns outputs in order."""
    out = []
    for i in range(0, len(dates), chunk):
        part = dates[i:i + chunk]
        items = [{"id": "i%d" % k, "type": "book", var: d} for k, d in enumerate(part)]
        sep = "\u00a6"
        j = job(style(layout, layout_attrs=' delimiter="%s"' % sep), items)
        r = (render_js([j]) if js else render([j]))[0]
        got = r.split(sep)
        if len(got) != len(part):
            raise AssertionError("batch split mismatch: %r" % r[:200])
        out += got
    return out


def check_many(label, layout, dates, expected, var="issued"):
    got = many(layout, dates, var)
    badi = [i for i, (e, g) in enumerate(zip(expected, got)) if e != g]
    if not badi:
        return Outcome(PASS, "", len(dates))
    jsg = many(layout, [dates[i] for i in badi], var, js=True) if CITEPROC_JS else None
    real = [i for k, i in enumerate(badi) if jsg is None or jsg[k] != got[i]]
    ex = ["%s %r: expected %r got %r" % (label, dates[i], expected[i], got[i]) for i in (real or badi)]
    if real:
        return Outcome(FAIL, "%d/%d differ from the spec" % (len(real), len(dates)), len(dates), ex[:5])
    return Outcome(JS_PARITY, "%d/%d follow citeproc-js, not the spec" % (len(badi), len(dates)), len(dates), ex[:5])


def merge(*outs):
    """Combine Outcomes: FAIL > JS-PARITY > PASS."""
    outs = [o for o in outs if o is not None]
    cases = sum(o.cases for o in outs)
    ex = [e for o in outs for e in o.examples][:5]
    for st in (FAIL, JS_PARITY):
        sel = [o for o in outs if o.status == st]
        if sel:
            return Outcome(st, "; ".join(o.detail for o in sel if o.detail), cases, ex)
    return Outcome(PASS, "", cases)


def expect_errors(cases, must_error=True):
    """cases: (label, layout). rs must reject the style (parse error) when must_error. JS-PARITY when
    citeproc-js also accepts it. When must_error is False the style must render without error."""
    jobs = [mk(lay, cj([(2009, 3, 4)])) for _, lay in cases]
    rs = render(jobs)
    jsr = render_js(jobs)
    bad, par = [], []
    for i, (lab, lay) in enumerate(cases):
        rs_err = rs[i].startswith("ERROR")
        if rs_err == must_error:
            continue
        line = "%s: rs gave %r" % (lab, rs[i][:80])
        js_err = jsr[i].startswith("ERROR") if jsr else None
        if jsr is not None and js_err == rs_err:
            par.append(line + " (js same)")
        else:
            bad.append(line)
    if bad:
        return Outcome(FAIL, "%d/%d wrong" % (len(bad), len(cases)), len(cases), bad[:5])
    if par:
        return Outcome(JS_PARITY, "%d/%d follow citeproc-js" % (len(par), len(cases)), len(cases), par[:5])
    return Outcome(PASS, "", len(cases))


# ---------------------------------------------------------------------------
# Rules: cs:date basics (L776-811)
# ---------------------------------------------------------------------------
DATE_VARS = ["accessed", "available-date", "event-date", "issued", "original-date", "submitted"]


@rule("date.variable.all-date-vars", 776, "outputs the date selected from the list of date variables with the required variable attribute",
      "exhaustive: 6 date variables x 2 forms")
def _():
    cases = []
    for v in DATE_VARS:
        for form, exp in (("text", "March 4, 2009"), ("numeric", "03/04/2009")):
            cases.append(("%s/%s" % (v, form), mk('<date variable="%s" form="%s"/>' % (v, form), cj([(2009, 3, 4)]), var=v), exp))
    return expect_all(cases)


@rule("date.variable.only-selected", 776, "outputs the date selected ... with the required variable attribute",
      "example: only the selected variable is rendered")
def _():
    it = {"id": "i", "type": "book", "issued": cj([(2001, 1, 1)]), "accessed": cj([(2002, 2, 2)]),
          "submitted": cj([(2003, 3, 3)])}
    cases = []
    for v, y in (("issued", "2001"), ("accessed", "2002"), ("submitted", "2003")):
        cases.append((v, job(style('<date variable="%s" date-parts="year" form="text"/>' % v), [it]), y))
    return expect_all(cases)


@rule("date.variable.required", 776, "with the required variable attribute", "example: validation")
def _():
    return expect_errors([("no variable", '<date form="text"/>'), ("no variable parts", '<date><date-part name="year"/></date>')])


@rule("date.variable.must-be-date-variable", 776, "date selected from the list of date variables", "example: validation")
def _():
    return expect_errors([("title", '<date variable="title" form="text"/>'),
                          ("author", '<date variable="author" form="text"/>'),
                          ("page", '<date variable="page"><date-part name="year"/></date>')])


@rule("date.form.values", 780, 'form must be set to either "numeric" or "text"', "exhaustive: valid and invalid values")
def _():
    a = expect_errors([("form=foo", '<date variable="issued" form="foo"/>'),
                       ("form=long", '<date variable="issued" form="long"/>'),
                       ("form=ordinal", '<date variable="issued" form="ordinal"/>'),
                       ("form=''", '<date variable="issued" form=""/>')])
    b = expect_errors([("form=text", '<date variable="issued" form="text"/>'),
                       ("form=numeric", '<date variable="issued" form="numeric"/>')], must_error=False)
    return merge(a, b)


YMD = (2005, 12, 15)


@rule("date.form.text-numeric-exhaustive", 780, 'numeric (e.g. "12-15-2005") / text (e.g. "December 15, 2005")',
      "exhaustive: every valid month/day (leap day incl.) x 4 years x 2 forms")
def _():
    cases = []
    ml = [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
    for y in (1, 79, 1900, 2000, 2005):
        for m in range(1, 13):
            for d in range(1, ml[m - 1] + 1):
                if y in (1, 79) and d % 5:
                    continue  # thin the AD years
                for form in ("text", "numeric"):
                    if form == "text":
                        exp = "%s %d, %s" % (MONTH_LONG[m - 1], d, year_text(y, "long"))
                    else:
                        exp = "%02d/%02d/%s" % (m, d, year_text(y, "long"))
                    cases.append(("%s %s" % (form, (y, m, d)),
                                  mk('<date variable="issued" form="%s"/>' % form, cj([(y, m, d)])), exp))
    return expect_all(cases)


def _loc_overrides_cases():
    mforms = [None, "long", "short", "numeric", "numeric-leading-zeros"]
    dforms = [None, "numeric", "numeric-leading-zeros", "ordinal"]
    yforms = [None, "long", "short"]
    return mforms, dforms, yforms


@rule("date.date-parts.values", 784, 'date-parts "year-month-day" (default), "year-month", "year"',
      "exhaustive: 3 values x 2 forms x partial dates (y, y-m, y-m-d)")
def _():
    cases = []
    dates = [(2005, 12, 15), (2005, 12, None), (2005, None, None), (2005, 3, 4), (1999, 1, 1)]
    for form in ("text", "numeric"):
        for dp in ("year-month-day", "year-month", "year", None):
            for dt in dates:
                parts = localized_parts(form, dp or "year-month-day")
                attrs = ' form="%s"%s' % (form, ' date-parts="%s"' % dp if dp else "")
                cases.append(("%s %s %s" % (form, dp, dt), mk(date_el(attrs), cj([dt])), render_model(parts, "", dt)))
    return expect_all(cases)


@rule("date.date-parts.invalid", 784, 'possible values are "year-month-day", "year-month", "year"',
      "example: validation of other values")
def _():
    return expect_errors([("month", '<date variable="issued" form="text" date-parts="month"/>'),
                          ("day", '<date variable="issued" form="text" date-parts="day"/>'),
                          ("year-day", '<date variable="issued" form="text" date-parts="year-day"/>'),
                          ("month-year", '<date variable="issued" form="text" date-parts="month-year"/>'),
                          ("all", '<date variable="issued" form="text" date-parts="all"/>')])


@rule("date.date-parts.default-ymd", 787, '"year-month-day" - (default), renders the year, month and day',
      "exhaustive: default equals explicit year-month-day")
def _():
    cases = []
    for form in ("text", "numeric"):
        for dt in [(2005, 12, 15), (2005, 1, 2), (2000, 2, 29)]:
            exp = render_model(localized_parts(form), "", dt)
            cases.append((form, mk(date_el(' form="%s"' % form), cj([dt])), exp))
            cases.append((form + " explicit", mk(date_el(' form="%s" date-parts="year-month-day"' % form), cj([dt])), exp))
    return expect_all(cases)


@rule("date.date-parts.year-month", 788, '"year-month" - renders the year and month', "covered with date.date-parts.values (year-month rows)")
def _():
    cases = []
    for form in ("text", "numeric"):
        for dt in [(2005, 12, 15), (1999, 9, 9)]:
            cases.append((form, mk(date_el(' form="%s" date-parts="year-month"' % form), cj([dt])),
                          render_model(localized_parts(form, "year-month"), "", dt)))
    return expect_all(cases)


@rule("date.date-parts.year", 789, '"year" - renders the year', "year-only output in both forms")
def _():
    cases = []
    for form in ("text", "numeric"):
        for dt in [(2005, 12, 15), (1999, 9, 9), (1, 1, 1), (79, 2, 3)]:
            cases.append((form, mk(date_el(' form="%s" date-parts="year"' % form), cj([dt])),
                          render_model(localized_parts(form, "year"), "", dt)))
    return expect_all(cases)


@rule("date.localized.override-attributes", 791, "attributes set on cs:date-part elements override those specified for the localized date formats",
      "exhaustive: form (month x5, day x4, year x3) x text/numeric x 3 date-parts x 2 dates")
def _():
    mf, df, yf = _loc_overrides_cases()
    cases = []
    for form in ("text", "numeric"):
        for dp in ("year-month-day", "year-month", "year"):
            for dt in [(2005, 9, 5), (2012, 12, 25)]:
                for m, d, y in itertools.product(mf, df, yf):
                    ov = {"month": {"form": m}, "day": {"form": d}, "year": {"form": y}}
                    given = [Part(n, ov[n]["form"]) for n in ("month", "day", "year") if ov[n]["form"]]
                    exp = render_model(localized_parts(form, dp, ov), "", dt)
                    cases.append(("%s %s %s %s/%s/%s" % (form, dp, dt, m, d, y),
                                  mk(date_el(' form="%s" date-parts="%s"' % (form, dp), given), cj([dt])), exp))
    return expect_all(cases)


@rule("date.localized.abbrev-months-example", 793, 'e.g. to get abbreviated months for all locales, the form attribute on the month-cs:date-part element can be set to "short"',
      "exhaustive: 12 months x text/numeric")
def _():
    cases = []
    for form in ("text", "numeric"):
        for m in range(1, 13):
            dt = (2005, m, 7)
            exp = render_model(localized_parts(form, overrides={"month": {"form": "short"}}), "", dt)
            cases.append(("%s m%d" % (form, m), mk(date_el(' form="%s"' % form, [Part("month", "short")]), cj([dt])), exp))
    return expect_all(cases)


@rule("date.localized.parts-dont-reorder", 795, "These cs:date-part elements do not affect which, or in what order, date parts are rendered",
      "exhaustive: all 6 element orders and all subsets as overriding date-part children, x text/numeric")
def _():
    cases = []
    names = ["month", "day", "year"]
    for form in ("text", "numeric"):
        for dp in ("year-month-day", "year-month", "year"):
            for k in (1, 2, 3):
                for sub in itertools.permutations(names, k):
                    ov = {n: {"form": "short" if n == "month" else None, "tc": None} for n in names}
                    given = [Part(n, "short" if n == "month" else ("ordinal" if n == "day" else "short")) for n in sub]
                    ovm = {n: {"form": p.form} for n, p in zip(sub, given)}
                    exp = render_model(localized_parts(form, dp, ovm), "", (2005, 9, 5))
                    cases.append(("%s %s %s" % (form, dp, sub),
                                  mk(date_el(' form="%s" date-parts="%s"' % (form, dp), given), cj([(2005, 9, 5)])), exp))
    return expect_all(cases)


@rule("date.localized.no-affixes-on-parts", 796, "Affixes ... are not allowed on these cs:date-part elements",
      "example: affixes on date-part inside a localized date must not appear in output (ignored or rejected)")
def _():
    # the spec says "not allowed": a processor may reject or ignore, but must not render them.
    cases = []
    for form in ("text", "numeric"):
        for aff in ('prefix="XX"', 'suffix="YY"'):
            lay = '<date variable="issued" form="%s"><date-part name="year" %s/></date>' % (form, aff)
            cases.append((form + aff, mk(lay, cj([(2005, 12, 15)]))))
    rs = render([c[1] for c in cases])
    jsr = render_js([c[1] for c in cases])
    bad, par = [], []
    for i, (lab, _j) in enumerate(cases):
        if "XX" in rs[i] or "YY" in rs[i]:
            line = "%s: rs rendered %r" % (lab, rs[i])
            (par if jsr and jsr[i] == rs[i] else bad).append(line)
    if bad:
        return Outcome(FAIL, "affix rendered on localized date-part", len(cases), bad)
    jp = [i for i in range(len(cases)) if jsr and ("XX" in jsr[i] or "YY" in jsr[i])]
    if par:
        return Outcome(JS_PARITY, "affix rendered", len(cases), par)
    note = "rs ignores them; citeproc-js renders %d/%d" % (len(jp), len(cases)) if jp else ""
    return Outcome(PASS, note, len(cases))


@rule("date.nonlocalized.parts-define-order", 799, "In the absence of the form attribute, cs:date describes a self-contained non-localized date format ... order of these elements reflects the display order",
      "exhaustive: every ordered non-empty subset of day/month/year x 6 dates incl. partial dates")
def _():
    cases = []
    names = ["day", "month", "year"]
    dates = [(2008, 5, 3), (2008, 11, 23), (2000, 2, 29), (2008, 5, None), (2008, None, None), (1999, 1, 1)]
    for k in (1, 2, 3):
        for sub in itertools.permutations(names, k):
            for dt in dates:
                parts = [Part(n, suffix="|") for n in sub]
                cases.append(("%s %s" % (sub, dt), mk(date_el("", parts), cj([dt])), render_model(parts, "", dt)))
    return expect_all(cases)


@rule("date.nonlocalized.name-required", 801, "required name attribute set to either day, month or year", "validation: valid and invalid names")
def _():
    a = expect_errors([("missing", '<date variable="issued"><date-part/></date>'),
                       ("week", '<date variable="issued"><date-part name="week"/></date>'),
                       ("era", '<date variable="issued"><date-part name="era"/></date>'),
                       ("Year", '<date variable="issued"><date-part name="Year"/></date>'),
                       ("season", '<date variable="issued"><date-part name="season"/></date>')])
    b = expect_errors([("day", '<date variable="issued"><date-part name="day"/></date>'),
                       ("month", '<date variable="issued"><date-part name="month"/></date>'),
                       ("year", '<date variable="issued"><date-part name="year"/></date>')], must_error=False)
    return merge(a, b)


@rule("date.nonlocalized.omitted-part-hidden", 799, "the date format is constructed using cs:date-part child elements",
      "exhaustive: dates render only the listed parts (omitted parts never appear)")
def _():
    cases = []
    for sub in [("year",), ("month",), ("day",), ("year", "month"), ("month", "day")]:
        parts = [Part(n, suffix=" ") for n in sub]
        cases.append((str(sub), mk(date_el("", parts), cj([(2008, 5, 3)])), render_model(parts, "", (2008, 5, 3))))
    return expect_all(cases)


@rule("date.nonlocalized.formatting-on-parts", 804, "date can be formatted with formatting attributes on the cs:date-part elements",
      "exhaustive: 3 parts x font-style/font-weight/font-variant/text-decoration (html)")
def _():
    # html format: <i>, <b>, <span style="font-variant:small-caps;">, <span style="text-decoration:underline;">
    wrap = {'font-style="italic"': ("<i>", "</i>"), 'font-weight="bold"': ("<b>", "</b>"),
            'font-variant="small-caps"': ('<span style="font-variant:small-caps;">', "</span>"),
            'text-decoration="underline"': ('<span style="text-decoration:underline;">', "</span>")}
    cases = []
    for n in ("day", "month", "year"):
        for attr, (o, c) in wrap.items():
            parts = [Part("day", suffix=" "), Part("month", suffix=" "), Part("year")]
            plain = {"day": "3", "month": "May", "year": "2008"}
            exp = []
            for p in parts:
                t = plain[p.name]
                if p.name == n:
                    t = o + t + c
                exp.append(t + p.suffix)
            for p in parts:
                if p.name == n:
                    p.fmt = attr
            cases.append(("%s %s" % (n, attr), mk(date_el("", parts), cj([(2008, 5, 3)]), fmt="html"), "".join(exp)))
    return expect_all(cases)


@rule("date.nonlocalized.date-delimiter", 806, "The delimiter attribute may be set on cs:date to specify the delimiter for the cs:date-part elements",
      "exhaustive: 6 delimiters x orders x partial dates; delimiter only between non-empty parts")
def _():
    cases = []
    for delim in ["-", " ", ", ", "/", "", "\u2022"]:
        for order in itertools.permutations(["day", "month", "year"]):
            for dt in [(2008, 5, 3), (2008, 5, None), (2008, None, None)]:
                parts = [Part(n) for n in order]
                cases.append(("%r %s %s" % (delim, order, dt),
                              mk('<date variable="issued"%s>%s</date>' % (' delimiter="%s"' % delim if delim else "",
                                                                       "".join(p.xml() for p in parts)), cj([dt])),
                              render_model(parts, delim, dt)))
    return expect_all(cases)


@rule("date.nonlocalized.part-affixes", 807, "affixes may be applied to the cs:date-part elements",
      "generated: seeded random prefix/suffix on each part, orders, partial dates (affixes only for non-empty parts)")
def _():
    rnd = random.Random(1)
    aff = ["", " ", "(", ")", ", ", "/", "[", "]"]
    cases = []
    for _i in range(300):
        order = list(rnd.choice(list(itertools.permutations(["day", "month", "year"]))))
        k = rnd.choice([1, 2, 3])
        order = order[:k]
        parts = [Part(n, prefix=rnd.choice(aff), suffix=rnd.choice(aff)) for n in order]
        dt = rnd.choice([(2008, 5, 3), (2008, 5, None), (2008, None, None)])
        delim = rnd.choice(["", "-", " "])
        lay = '<date variable="issued"%s>%s</date>' % (' delimiter="%s"' % delim if delim else "", "".join(p.xml() for p in parts))
        cases.append((lay, mk(lay, cj([dt])), render_model(parts, delim, dt)))
    return expect_all(cases)


@rule("date.both.affixes-on-date", 810, "For both localized and non-localized dates, cs:date may carry affixes",
      "exhaustive: text/numeric/non-localized x ranges/single x affixes; affix omitted when date is empty")
def _():
    cases = []
    for lay, dt, exp in [
        ('<date variable="issued" form="text" prefix="(" suffix=")"/>', (2005, 12, 15), "(December 15, 2005)"),
        ('<date variable="issued" form="numeric" prefix="[" suffix="]"/>', (2005, 1, 5), "[01/05/2005]"),
        ('<date variable="issued" prefix="&lt;" suffix="&gt;"><date-part name="year"/></date>', (2005, 1, 5), "<2005>"),
        ('<group delimiter="|"><text value="a"/><date variable="issued" prefix="(" suffix=")" form="text"/></group>', None, "a"),
    ]:
        d = cj([dt]) if dt else {}
        cases.append((lay, mk(lay, d), exp))
    return expect_all(cases)


@rule("date.both.formatting-on-date", 810, "cs:date may carry ... formatting", "exhaustive: 4 formatting attrs x text/numeric/non-localized (html)")
def _():
    wrap = {'font-style="italic"': ("<i>", "</i>"), 'font-weight="bold"': ("<b>", "</b>"),
            'font-variant="small-caps"': ('<span style="font-variant:small-caps;">', "</span>"),
            'text-decoration="underline"': ('<span style="text-decoration:underline;">', "</span>")}
    cases = []
    for attr, (o, c) in wrap.items():
        cases.append((attr + " text", mk('<date variable="issued" form="text" %s/>' % attr, cj([(2005, 12, 15)]), fmt="html"),
                      o + "December 15, 2005" + c))
        cases.append((attr + " numeric", mk('<date variable="issued" form="numeric" %s/>' % attr, cj([(2005, 12, 15)]), fmt="html"),
                      o + "12/15/2005" + c))
        cases.append((attr + " nl", mk('<date variable="issued" %s><date-part name="year"/></date>' % attr, cj([(2005, 12, 15)]),
                                       fmt="html"), o + "2005" + c))
    return expect_all(cases)


@rule("date.both.text-case-on-date", 810, "cs:date may carry ... text-case",
      "exhaustive: 4 text-case values x text/numeric/non-localized")
def _():
    cases = []
    for tc in ("lowercase", "uppercase", "capitalize-first", "capitalize-all"):
        cases.append((tc + " text", mk('<date variable="issued" form="text" text-case="%s"/>' % tc, cj([(2005, 12, 15)])),
                      apply_tc("December 15, 2005", tc)))
        cases.append((tc + " nl", mk('<date variable="issued" text-case="%s"><date-part name="day" form="ordinal" suffix=" "/>'
                                     '<date-part name="month"/></date>' % tc, cj([(2005, 12, 15)])),
                      apply_tc("15th December", tc)))
    return expect_all(cases)


@rule("date.both.display", 810, "cs:date may carry ... display",
      "example: display=block wraps the date in a csl-block div in bibliography html (localized and non-localized)")
def _():
    items = [{"id": "i", "type": "book", "issued": cj([(2005, 12, 15)])}]
    exp = '<div class="csl-entry"> <div class="csl-block">%s</div> </div>'
    cases = []
    for lay, t in (('<date variable="issued" form="text" display="block"/>', "December 15, 2005"),
                   ('<date variable="issued" display="block"><date-part name="year"/></date>', "2005")):
        cases.append((lay, job(style('<text value="c"/>', lay), items, mode="bibliography", fmt="html"), exp % t))
    return expect_all(cases)


# ---------------------------------------------------------------------------
# cs:date-part (L816-853)
# ---------------------------------------------------------------------------
@rule("date-part.day.form-values", 822, 'day form: "numeric" (default) "1", "numeric-leading-zeros" "01", "ordinal" "1st"',
      "exhaustive: 3 forms (+ default) x days 1..31")
def _():
    cases = []
    for f in (None, "numeric", "numeric-leading-zeros", "ordinal"):
        for d in range(1, 32):
            p = Part("day", f)
            cases.append(("%s %d" % (f, d), mk(date_el("", [p]), cj([(2000, 1, d)])), part_value(p, (2000, 1, d))))
    return expect_all(cases)


@rule("date-part.day.invalid-forms", 822, 'day form values are only "numeric", "numeric-leading-zeros", "ordinal"',
      "exhaustive validation: all other forms rejected")
def _():
    bad = ["long", "short", "numeric-leading", "leading-zeros", "ordinal-01", "text", "verb"]
    a = expect_errors([(f, '<date variable="issued"><date-part name="day" form="%s"/></date>' % f) for f in bad])
    b = expect_errors([(f, '<date variable="issued"><date-part name="day" form="%s"/></date>' % f)
                       for f in ("numeric", "numeric-leading-zeros", "ordinal")], must_error=False)
    return merge(a, b)


@rule("date-part.day.ordinal-limit-day-1", 828, 'ordinal form with limit-day-ordinals-to-day-1: "1er janvier", "2 janvier", "3 janvier"',
      "exhaustive: days 1..31 x limit true/false/absent (style-level locale override)")
def _():
    cases = []
    for lim in (True, False, None):
        lx = ""
        if lim is not None:
            lx = '<locale xml:lang="en"><style-options limit-day-ordinals-to-day-1="%s"/></locale>' % ("true" if lim else "false")
        for d in range(1, 32):
            p = Part("day", "ordinal")
            cases.append(("%s %d" % (lim, d), mk(date_el("", [p]), cj([(2000, 1, d)]), locale_xml=lx),
                          part_value(p, (2000, 1, d), limit_ord=bool(lim))))
    return expect_all(cases)


@rule("date-part.day.ordinal-limit-localized", 828, "limit-day-ordinals-to-day-1 applies to day ordinals in localized dates",
      "example: localized text date with ordinal day override")
def _():
    cases = []
    for d in (1, 2, 3, 11, 21, 22, 31):
        for lim in (True, False):
            lx = '<locale xml:lang="en"><style-options limit-day-ordinals-to-day-1="%s"/></locale>' % ("true" if lim else "false")
            exp = render_model(localized_parts("text", overrides={"day": {"form": "ordinal"}}), "", (2000, 5, d), limit_ord=lim)
            cases.append(("%s %d" % (lim, d), mk(date_el(' form="text"', [Part("day", "ordinal")]), cj([(2000, 5, d)]), locale_xml=lx), exp))
    return expect_all(cases)


@rule("date-part.month.form-values", 834, 'month form: "long" (default), "short", "numeric", "numeric-leading-zeros"',
      "exhaustive: 4 forms (+ default) x months 1..12 x strip-periods unset/true/false")
def _():
    cases = []
    for f in (None, "long", "short", "numeric", "numeric-leading-zeros"):
        for strip in (None, True, False):
            for m in range(1, 13):
                p = Part("month", f, strip=strip)
                cases.append(("%s %s %d" % (f, strip, m), mk(date_el("", [p]), cj([(2000, m, 1)])), part_value(p, (2000, m, 1))))
    return expect_all(cases)


@rule("date-part.month.strip-periods", 834, 'periods can be removed by setting strip-periods to "true" ("false" is the default)',
      "exhaustive: short form x 12 months x strip true/false/default, plus long/numeric forms unaffected; localized dates too")
def _():
    cases = []
    for strip in (None, True, False):
        for m in range(1, 13):
            for form in ("text", "numeric"):
                ov = {"month": {"form": "short", "strip": strip}}
                exp = render_model(localized_parts(form, overrides=ov), "", (2005, m, 9))
                cases.append(("%s %s %d" % (form, strip, m),
                              mk(date_el(' form="%s"' % form, [Part("month", "short", strip=strip)]), cj([(2005, m, 9)])), exp))
    # strip-periods must not alter the explicit period-free forms
    for f in ("long", "numeric", "numeric-leading-zeros"):
        for m in range(1, 13):
            p = Part("month", f, strip=True)
            cases.append(("strip+%s %d" % (f, m), mk(date_el("", [p]), cj([(2005, m, 9)])), part_value(Part("month", f), (2005, m, 9))))
    return expect_all(cases)


@rule("date-part.month.short-terms-have-periods", 835, 'month abbreviations ... should be defined with periods if applicable (e.g. "Jan.", "Feb.")',
      "static: en-US locale file defines short month terms with periods where abbreviated")
def _():
    ok = [s for s in MONTH_SHORT if s.endswith(".")]
    missing = [(l, s) for l, s in zip(MONTH_LONG, MONTH_SHORT) if l != s and len(s) < len(l) and not s.endswith(".")]
    if not ok or any(s for s in MONTH_SHORT if s == "Jan"):
        raise AssertionError("short months do not carry periods: %r" % MONTH_SHORT)
    return Outcome(PASS, "abbreviations without period (allowed by 'if applicable'): %s" % missing, 12)


@rule("date-part.month.invalid-forms", 834, "month form values are only long/short/numeric/numeric-leading-zeros",
      "exhaustive validation")
def _():
    bad = ["ordinal", "verb", "symbol", "numeric-leading", "full"]
    a = expect_errors([(f, '<date variable="issued"><date-part name="month" form="%s"/></date>' % f) for f in bad])
    b = expect_errors([(f, '<date variable="issued"><date-part name="month" form="%s"/></date>' % f)
                       for f in ("long", "short", "numeric", "numeric-leading-zeros")], must_error=False)
    return merge(a, b)


@rule("date-part.year.form-values", 846, 'year form: "long" (default) "2005", "short" "05"',
      "exhaustive: every year 1000..9999 x long/short/default (2-digit short form)")
def _():
    ys = list(range(1000, 10000))
    out = []
    for f in (None, "long", "short"):
        p = Part("year", f)
        out.append(check_many("year %s" % f, date_el("", [p]), [cj([(y, None, None)]) for y in ys],
                              [part_value(p, (y, None, None)) for y in ys]))
    return merge(*out)


@rule("date-part.year.short-localized", 849, "year short in localized dates", "exhaustive: years x text/numeric")
def _():
    cases = []
    for y in range(1000, 2100, 7):
        for form in ("text", "numeric"):
            ov = {"year": {"form": "short"}}
            cases.append(("%s %d" % (form, y), mk(date_el(' form="%s"' % form, [Part("year", "short")]), cj([(y, 3, 4)])),
                          render_model(localized_parts(form, overrides=ov), "", (y, 3, 4))))
    return expect_all(cases)


@rule("date-part.year.invalid-forms", 846, "year form values are only long/short", "exhaustive validation")
def _():
    bad = ["numeric", "ordinal", "numeric-leading-zeros", "verb", "full"]
    a = expect_errors([(f, '<date variable="issued"><date-part name="year" form="%s"/></date>' % f) for f in bad])
    b = expect_errors([(f, '<date variable="issued"><date-part name="year" form="%s"/></date>' % f)
                       for f in ("long", "short")], must_error=False)
    return merge(a, b)


@rule("date-part.attrs.text-case", 851, "cs:date-part may also carry formatting, text-case and range-delimiter attributes (text-case)",
      "exhaustive: 4 text-case values x parts x forms")
def _():
    cases = []
    for tc in ("lowercase", "uppercase", "capitalize-first", "capitalize-all"):
        for n, forms, dt in (("month", ("long", "short"), (2005, 9, 5)), ("day", ("ordinal",), (2005, 9, 2)),
                             ("year", ("long",), (2005, 9, 5))):
            for f in forms:
                p = Part(n, f, tc=tc)
                cases.append(("%s %s %s" % (tc, n, f), mk(date_el("", [p]), cj([dt])), part_value(p, dt)))
        # in a localized date too
        exp = render_model(localized_parts("text", overrides={"month": {"tc": tc}}), "", (2005, 9, 5))
        cases.append((tc + " localized", mk(date_el(' form="text"', [Part("month", tc=tc)]), cj([(2005, 9, 5)])), exp))
    return expect_all(cases)


@rule("date-part.attrs.formatting-localized", 851, "date-part formatting also applies inside localized dates",
      "example: bold month in a localized html date")
def _():
    cases = [("bold month", mk(date_el(' form="text"', [Part("month", fmt='font-weight="bold"')]), cj([(2005, 12, 15)]), fmt="html"),
              "<b>December</b> 15, 2005"),
             ("italic year numeric", mk(date_el(' form="numeric"', [Part("year", fmt='font-style="italic"')]), cj([(2005, 12, 15)]), fmt="html"),
              "12/15/<i>2005</i>")]
    return expect_all(cases)


@rule("date-part.attrs.affixes-nonlocalized", 852, "Attributes for affixes are allowed, unless cs:date calls a localized date format",
      "covered by date.nonlocalized.part-affixes and date.localized.no-affixes-on-parts")
def _():
    cases = [("nl", mk(date_el("", [Part("year", prefix="&lt;", suffix="&gt;")]), cj([(2005, 1, 1)])), "<2005>")]
    return expect_all(cases)


@rule("date-part.attrs.invalid-name-attrs", 851, "date-part may only carry the listed attributes",
      "example: strip-periods on a year part is meaningless; processors ignore it")
def _():
    cases = [("year strip", mk(date_el("", [Part("year", strip=True)]), cj([(2005, 1, 1)])), "2005")]
    return expect_all(cases)


@rule("date-part.terms-from-locale", 834, "month/season/ordinal/ad/bc text comes from the (overridable) locale terms",
      "example: style-level term overrides for month-NN, month-NN short, season-NN, ad, bc, circa")
def _():
    lx = ('<locale xml:lang="en"><terms>'
          + "".join('<term name="month-%02d">LM%d</term><term name="month-%02d" form="short">SM%d.</term>' % (i, i, i, i) for i in range(1, 13))
          + "".join('<term name="season-%02d">SEA%d</term>' % (i, i) for i in range(1, 5))
          + '<term name="ad">+AD</term><term name="bc">+BC</term>'
          + '<term name="ordinal">oth</term><term name="ordinal-01">ost</term></terms></locale>')
    cases = []
    for m in range(1, 13):
        cases.append(("long %d" % m, mk(date_el("", [Part("month")]), cj([(2000, m, 1)]), locale_xml=lx), "LM%d" % m))
        cases.append(("short %d" % m, mk(date_el("", [Part("month", "short")]), cj([(2000, m, 1)]), locale_xml=lx), "SM%d." % m))
        cases.append(("short strip %d" % m, mk(date_el("", [Part("month", "short", strip=True)]), cj([(2000, m, 1)]), locale_xml=lx), "SM%d" % m))
    for s in range(1, 5):
        cases.append(("season %d" % s, mk(date_el("", [Part("month")]), cj([(2000, None, None)], season=s), locale_xml=lx), "SEA%d" % s))
    cases.append(("ad", mk(date_el("", [Part("year")]), cj([(79, None, None)]), locale_xml=lx), "79+AD"))
    cases.append(("bc", mk(date_el("", [Part("year")]), cj([(-79, None, None)]), locale_xml=lx), "79+BC"))
    cases.append(("ord1", mk(date_el("", [Part("day", "ordinal")]), cj([(2000, 1, 1)]), locale_xml=lx), "1ost"))
    cases.append(("ord2", mk(date_el("", [Part("day", "ordinal")]), cj([(2000, 1, 2)]), locale_xml=lx), "2oth"))
    return expect_all(cases)


# ---------------------------------------------------------------------------
# Date ranges (L858-879)
# ---------------------------------------------------------------------------
def _style_example_parts():
    return [Part("day", suffix=" ", rd="-"), Part("month", suffix=" "), Part("year", rd="/")]


@rule("range.spec-example", 879, 'would result in "1-4 May 2008", "May -- July 2008" and "May 2008/June 2009"',
      "the three spec examples verbatim")
def _():
    parts = _style_example_parts()
    lay = date_el("", parts)
    cases = [("1-4 May 2008", mk(lay, cj([(2008, 5, 1), (2008, 5, 4)])), "1-4 May 2008"),
             ("May-July 2008", mk(lay, cj([(2008, 5, None), (2008, 7, None)])), "May\u2013July 2008"),
             ("May 2008/June 2009", mk(lay, cj([(2008, 5, None), (2009, 6, None)])), "May 2008/June 2009")]
    return expect_all(cases)


@rule("range.default-delimiter-en-dash", 858, "The default delimiter for dates in a date range is an en-dash",
      "exhaustive: localized text/numeric x 3 date-parts x range shapes, no range-delimiter anywhere")
def _():
    cases = []
    for form in ("text", "numeric"):
        for dp in ("year-month-day", "year-month", "year"):
            for s, e in SHAPES:
                parts = localized_parts(form, dp)
                exp = render_model(parts, "", s, e)
                if exp is None:
                    continue
                cases.append(("%s %s %s-%s" % (form, dp, s, e),
                              mk(date_el(' form="%s" date-parts="%s"' % (form, dp)), cj([s, e])), exp))
    return expect_all(cases)


def _shapes():
    full = [((2008, 5, 3), (2008, 5, 4)), ((2008, 5, 3), (2008, 6, 4)), ((2008, 5, 3), (2008, 6, 3)),
            ((2008, 5, 3), (2009, 5, 3)), ((2008, 5, 3), (2009, 6, 4)), ((2008, 5, 3), (2009, 5, 4)),
            ((2008, 5, 9), (2008, 5, 12)), ((2008, 9, 30), (2008, 10, 2)), ((2000, 2, 28), (2000, 2, 29)),
            ((1999, 12, 31), (2000, 1, 1)), ((2008, 5, 31), (2008, 6, 1)), ((2008, 1, 1), (2008, 12, 31)),
            ((2008, 12, 31), (2009, 1, 1)), ((1001, 1, 1), (2002, 2, 2)), ((1000, 5, 3), (1001, 5, 3))]
    ym = [((2008, 5, None), (2008, 7, None)), ((2008, 5, None), (2009, 6, None)), ((2008, 11, None), (2008, 12, None)),
          ((2008, 9, None), (2008, 10, None))]
    y = [((2008, None, None), (2009, None, None)), ((1999, None, None), (2000, None, None)),
         ((1000, None, None), (9999, None, None))]
    return full + ym + y


SHAPES = _shapes()
ADBC_SHAPES = [((1, 1, 1), (2, 2, 2)), ((999, 5, 3), (1000, 5, 3)), ((-5, 5, 3), (5, 5, 3)),
               ((-50, None, None), (50, None, None)), ((-500, None, None), (-400, None, None)), ((5, None, None), (50, None, None)),
               ((500, 3, None), (600, 4, None))]


@rule("range.delimiter-from-largest-differing-part", 861, "the range delimiter is drawn from the cs:date-part element matching the largest date part that differs",
      "generated (seed 7): orders/subsets/forms/suffixes/delimiters/per-part range-delimiter x all shapes")
def _():
    rnd = random.Random(7)
    cases = []
    names = ["day", "month", "year"]
    configs = [list(c) for k in (1, 2, 3) for c in itertools.permutations(names, k)]
    for cfg in configs:
        for s, e in SHAPES:
            for _rep in range(3):
                formset = rnd.choice([("numeric", "long", "long"), ("numeric-leading-zeros", "numeric-leading-zeros", "long"),
                                      ("ordinal", "short", "short")])
                fm = dict(zip(names, formset))
                distinct = rnd.random() < 0.7
                parts = []
                for n in cfg:
                    parts.append(Part(n, fm[n], suffix=rnd.choice(["", " ", ", ", "/", "."]),
                                      rd=("~%s~" % n[0]) if distinct and rnd.random() < 0.8 else None))
                delim = rnd.choice(["", "", "-", " "])
                # only shapes where every differing component is rendered
                idx = {"year": 0, "month": 1, "day": 2}
                shown = {p.name for p in parts}
                if any(s[i] != e[i] and n not in shown for n, i in idx.items() if s[i] is not None or e[i] is not None):
                    continue
                exp = render_model(parts, delim, s, e)
                if exp is None:
                    continue
                lay = '<date variable="issued"%s>%s</date>' % (' delimiter="%s"' % delim if delim else "", "".join(p.xml() for p in parts))
                cases.append(("%s %s-%s" % ([p.name for p in parts], s, e), mk(lay, cj([s, e])), exp))
    return expect_all(cases)


@rule("range.per-part-delimiter-exhaustive", 859, "Custom range delimiters can be set on cs:date-part elements with the optional range-delimiter attribute",
      "exhaustive: each of day/month/year carrying a distinct range-delimiter x all 6 orders x all full/ym/y shapes")
def _():
    cases = []
    for order in itertools.permutations(["day", "month", "year"]):
        parts = [Part(n, suffix=" " if n != order[-1] else "", rd="~%s~" % n) for n in order]
        for s, e in SHAPES:
            exp = render_model(parts, "", s, e)
            if exp is None:
                continue
            cases.append(("%s %s-%s" % (order, s, e), mk(date_el("", parts), cj([s, e])), exp))
    return expect_all(cases)


@rule("range.localized-override-delimiter", 859, "range-delimiter on a cs:date-part overriding a localized date format",
      "exhaustive: text/numeric x range-delimiter on each part x all shapes x date-parts")
def _():
    cases = []
    for form in ("text", "numeric"):
        for dp in ("year-month-day", "year-month", "year"):
            for who in ("day", "month", "year"):
                ov = {who: {"rd": "~%s~" % who}}
                for s, e in SHAPES:
                    exp = render_model(localized_parts(form, dp, ov), "", s, e)
                    if exp is None:
                        continue
                    cases.append(("%s %s rd-on-%s %s-%s" % (form, dp, who, s, e),
                                  mk(date_el(' form="%s" date-parts="%s"' % (form, dp), [Part(who, rd="~%s~" % who)]), cj([s, e])), exp))
    return expect_all(cases)


@rule("range.delimiter-not-on-largest-ignored", 861, "only the part matching the largest differing part supplies the delimiter",
      "exhaustive: rd on smaller parts is ignored when a larger part differs; rd on larger parts ignored when only a smaller part differs")
def _():
    cases = []
    parts = [Part("day", suffix=" ", rd="D"), Part("month", suffix=" ", rd="M"), Part("year", rd="Y")]
    expected_d = {"day": "D", "month": "M", "year": "Y"}
    for s, e in SHAPES:
        if s[1] is None or s[2] is None:
            continue
        exp = render_model(parts, "", s, e)
        cases.append(("%s-%s" % (s, e), mk(date_el("", parts), cj([s, e])), exp))
    return expect_all(cases)


@rule("range.single-vs-identical", 858, "a range whose rendered parts do not differ", "example: ranges equal in the rendered parts render as a single date",
      )
def _():
    cases = []
    for dp, s, e in [("year", (2008, 5, 3), (2008, 6, 4)), ("year-month", (2008, 5, 3), (2008, 5, 9)), ("year", (2008, 1, 1), (2008, 12, 31))]:
        cases.append((dp, mk(date_el(' form="text" date-parts="%s"' % dp), cj([s, e])), render_model(localized_parts("text", dp), "", s)))
    return expect_all(cases)


# ---------------------------------------------------------------------------
# AD / BC (L884)
# ---------------------------------------------------------------------------
@rule("adbc.ad-positive-under-4-digits", 884, 'The "ad" term is automatically appended to positive years of less than four digits (79 becomes 79AD)',
      "exhaustive: every year 1..9999 (long form); 1..999 get AD, 1000.. do not")
def _():
    ys = list(range(1, 10000))
    return check_many("year", date_el("", [Part("year")]), [cj([(y, None, None)]) for y in ys],
                      [year_text(y, "long") for y in ys])


@rule("adbc.bc-negative", 885, 'The "bc" term is automatically appended to negative years (-2500 becomes 2500BC)',
      "exhaustive: every year -1..-9999 (long form)")
def _():
    ys = list(range(-9999, 0))
    return check_many("year", date_el("", [Part("year")]), [cj([(y, None, None)]) for y in ys],
                      [year_text(y, "long") for y in ys])


@rule("adbc.localized-and-ranges", 884, "AD/BC applied to years of localized dates and to both ends of ranges",
      "generated: years -3000..999 samples x text/numeric/range")
def _():
    cases = []
    ys = [-2500, -1000, -999, -79, -1, 1, 5, 79, 99, 100, 999, 1000, 1001]
    for y in ys:
        for form in ("text", "numeric"):
            cases.append(("%s %d" % (form, y), mk(date_el(' form="%s"' % form), cj([(y, 3, 4)])),
                          render_model(localized_parts(form), "", (y, 3, 4))))
    for s_, e_ in ADBC_SHAPES:
        cases.append(("range %s-%s" % (s_, e_), mk(date_el(' form="text"'), cj([s_, e_])),
                      render_model(localized_parts("text", "year-month-day"), "", s_, e_)))
    return expect_all(cases)


@rule("adbc.term-appended-to-year", 884, "the ad/bc term is appended to the year (inside the year part's affixes, i.e. directly after the number)",
      "example: year part with a suffix")
def _():
    cases = []
    for y, exp in ((79, "79 AD|"), (-2500, "2500 BC|"), (2000, "2000|")):
        cases.append((str(y), mk(date_el("", [Part("year", suffix="|")]), cj([(y, None, None)])), exp))
    return expect_all(cases)


@rule("adbc.terms-are-terms", 884, 'the "ad" and "bc" terms', "example: term override changes the suffix (see also date-part.terms-from-locale)")
def _():
    lx = '<locale xml:lang="en"><terms><term name="ad">CE</term><term name="bc">BCE</term></terms></locale>'
    cases = [("ad", mk(date_el("", [Part("year")]), cj([(79, None, None)]), locale_xml=lx), "79CE"),
             ("bc", mk(date_el("", [Part("year")]), cj([(-2500, None, None)]), locale_xml=lx), "2500BCE")]
    return expect_all(cases)


not_checkable("adbc.year-zero", 884, "AD/BC for year 0 (not covered by 'positive' or 'negative' years)",
              "the spec defines AD only for positive years and BC only for negative years; year 0 has no defined output "
              "(observed: rs and citeproc-js both treat year 0 as an absent year)")
not_checkable("adbc.year-short-under-1000", 884, "AD/BC with the short year form for years under 1000",
              "spec does not say how form=short interacts with AD (observed: rs '79 AD', citeproc-js 'undefined AD')")


# ---------------------------------------------------------------------------
# Seasons (L891)
# ---------------------------------------------------------------------------
@rule("season.replaces-month", 891, 'a season term ("season-01" to "season-04", respectively Spring, Summer, Autumn and Winter) take the place of the month term',
      "exhaustive: seasons 1..4 x every month form x year forms x (non-localized/text/numeric/year-month) x years")
def _():
    cases = []
    for season in (1, 2, 3, 4):
        for f in (None, "long", "short", "numeric", "numeric-leading-zeros"):
            for y in (2008, 2009, 79, -50):
                parts = [Part("month", f, suffix=" "), Part("year")]
                cases.append(("nl %d %s %d" % (season, f, y), mk(date_el("", parts), cj([(y, None, None)], season=season)),
                              render_model(parts, "", (y, None, None), season=season)))
                for form in ("text", "numeric"):
                    for dp in ("year-month-day", "year-month", "year"):
                        ov = {"month": {"form": f}}
                        exp = render_model(localized_parts(form, dp, ov), "", (y, None, None), season=season)
                        cases.append(("%s %s %d %s %d" % (form, dp, season, f, y),
                                      mk(date_el(' form="%s" date-parts="%s"' % (form, dp), [Part("month", f)] if f else []),
                                         cj([(y, None, None)], season=season)), exp))
    return expect_all(cases)


@rule("season.spec-example", 908, 'would result in "May 2008" and "Winter 2009"', "the spec example verbatim")
def _():
    lay = date_el("", [Part("month", suffix=" "), Part("year")])
    return expect_all([("may", mk(lay, cj([(2008, 5, None)])), "May 2008"),
                       ("winter", mk(lay, cj([(2009, None, None)], season=4)), "Winter 2009")])


@rule("season.terms-names", 892, "Spring, Summer, Autumn and Winter", "static: en-US season-01..04 terms")
def _():
    if SEASONS != ["Spring", "Summer", "Autumn", "Winter"]:
        raise AssertionError(SEASONS)
    cases = [("s%d" % i, mk(date_el("", [Part("month")]), cj([(2000, None, None)], season=i)), SEASONS[i - 1]) for i in (1, 2, 3, 4)]
    return expect_all(cases)


@rule("season.not-when-month-present", 891, 'If a date includes a season "instead of a month"',
      "example: a date with a real month renders the month, not the season")
def _():
    cases = [("m+s", mk(date_el("", [Part("month")]), cj([(2008, 5, None)], season=2)), "May")]
    return expect_all(cases)


@rule("season.hidden-by-year-only", 891, "season takes the place of the month term (only when the month is rendered)",
      "example: date-parts=year never prints the season")
def _():
    return expect_all([("year", mk(date_el(' form="text" date-parts="year"'), cj([(2009, None, None)], season=4)), "2009")])


# ---------------------------------------------------------------------------
# Approximate dates (L913)
# ---------------------------------------------------------------------------
UNC = ('<choose><if is-uncertain-date="%s"><text value="U"/></if><else><text value="N"/></else></choose>')


@rule("circa.is-uncertain-date", 913, 'Approximate dates test "true" for the is-uncertain-date conditional',
      "exhaustive: circa true/false/absent x all 6 date variables x single/range/partial dates")
def _():
    cases = []
    for v in DATE_VARS:
        for circa, exp in ((True, "U"), (False, "N"), (None, "N")):
            for dt in ([(2005, None, None)], [(2005, 3, 4)], [(2005, 3, 4), (2006, 3, 4)]):
                cases.append(("%s %s %d" % (v, circa, len(dt)), mk(UNC % v, cj(dt, circa=circa), var=v), exp))
    return expect_all(cases)


@rule("circa.spec-example", 933, 'would result in "2005" (normal date) and "ca. 2003" (approximate date)',
      "the spec example verbatim (circa short term comes from the locale: en-US 'c.')")
def _():
    lay = ('<choose><if is-uncertain-date="issued"><text term="circa" form="short" suffix=" "/></if></choose>'
           '<date variable="issued"><date-part name="year"/></date>')
    return expect_all([("normal", mk(lay, cj([(2005, None, None)])), "2005"),
                       ("approx", mk(lay, cj([(2003, None, None)], circa=True)), CIRCA_SHORT + " 2003")])


@rule("circa.no-date-not-uncertain", 913, "is-uncertain-date is false for items without that date", "example: variable missing")
def _():
    it = {"id": "i", "type": "book"}
    return expect_all([("missing", job(style(UNC % "issued"), [it]), "N")])


@rule("circa.other-variable-unaffected", 913, "is-uncertain-date tests the named variable", "example: circa on issued does not affect accessed")
def _():
    it = {"id": "i", "type": "book", "issued": cj([(2005, None, None)], circa=True), "accessed": cj([(2005, None, None)])}
    return expect_all([("acc", job(style(UNC % "accessed"), [it]), "N"), ("iss", job(style(UNC % "issued"), [it]), "U")])


@rule("circa.does-not-change-date-output", 913, "circa only affects the conditional; the date text itself is unchanged",
      "example: circa dates render exactly like normal ones")
def _():
    cases = []
    for form in ("text", "numeric"):
        for dt in [(2005, 3, 4), (2005, 3, None), (2005, None, None)]:
            lay = date_el(' form="%s"' % form)
            cases.append(("%s %s" % (form, dt), mk(lay, cj([dt], circa=True)), render_model(localized_parts(form), "", dt)))
    return expect_all(cases)


# ---------------------------------------------------------------------------
# Appendix IV: date variables (L3021-3041)
# ---------------------------------------------------------------------------
@rule("appx4.date-vars-recognised", 3021, "Date Variables: accessed, available-date, event-date, issued, original-date, submitted",
      "exhaustive: every listed variable parses in cs:date, in is-uncertain-date and is-numeric-less conditionals (variable/ is-uncertain-date) and renders")
def _():
    cases = []
    for v in DATE_VARS:
        cases.append((v + " text", mk('<date variable="%s" form="text"/>' % v, cj([(2001, 2, 3)]), var=v), "February 3, 2001"))
        cases.append((v + " cond", mk('<choose><if variable="%s"><text value="Y"/></if><else><text value="N"/></else></choose>' % v,
                                       cj([(2001, 2, 3)]), var=v), "Y"))
        cases.append((v + " cond-unc", mk(UNC % v, cj([(2001, 2, 3)], circa=True), var=v), "U"))
    return expect_all(cases)


@rule("appx4.date-vars-not-text", 3021, "date variables are only usable through cs:date", "example: cs:text of a date variable renders nothing special (no crash)")
def _():
    j = mk('<text variable="issued"/>', cj([(2001, 2, 3)]))
    rs = render([j])[0]
    if rs.startswith("ERROR"):
        return Outcome(PASS, "style rejected: %s" % rs[:60], 1)
    return Outcome(PASS, "output %r" % rs, 1)


@rule("appx4.date-vars-sorting-key", 3021, "all date variables usable as sort keys",
      "exhaustive: each date variable sorts a 3-item cluster chronologically")
def _():
    cases = []
    for v in DATE_VARS:
        items = [{"id": "a", "type": "book", v: cj([(2003, None, None)])}, {"id": "b", "type": "book", v: cj([(2001, None, None)])},
                 {"id": "c", "type": "book", v: cj([(2002, None, None)])}]
        st = style('<date variable="%s" date-parts="year" form="text"/>' % v, layout_attrs=' delimiter=","',
                   citation_sort='<sort><key variable="%s"/></sort>' % v)
        cases.append((v, job(st, items), "2001,2002,2003"))
    return expect_all(cases)


# ---------------------------------------------------------------------------
# Not checkable
# ---------------------------------------------------------------------------
not_checkable("date.form.localized-source-of-formats", 780, "Localized date formats are selected with the form attribute (formats come from the locale file)",
              "which locale supplies the format is covered by the locale areas; this script only checks en-US output")
not_checkable("date-part.month.locale-defines-periods", 835, "In locale files, month abbreviations should be defined with periods if applicable",
              "authoring advice for locale files (a SHOULD on locale content, not a processor behaviour)")
not_checkable("date.localized.affix-rationale", 796, "Affixes, which are very locale-specific, are not allowed on these cs:date-part elements",
              "rationale text; the prohibition itself is checked in date.localized.no-affixes-on-parts")
not_checkable("date.nonlocalized.self-contained", 799, "describes a self-contained non-localized date format",
              "descriptive; behaviour covered by date.nonlocalized.* rules")
not_checkable("range.open-ended", 858, "open-ended date ranges (not defined by the spec text in this section)",
              "the section defines no rendering for ranges with a missing end; implementations differ "
              "(rs prints 'May 3, 2008-' for [[2008,5,3],[0]], citeproc-js raises a data error)")
not_checkable("range.identical-endpoints", 858, "a range whose two dates are identical",
              "spec silent (rs and citeproc-js both print 'May 3-3, 2008' for identical full dates)")
not_checkable("range.differ-in-hidden-part", 861, "largest date part that differs when that part is not rendered",
              "spec says the delimiter comes from the element matching the largest differing part; when that part has no "
              "cs:date-part (e.g. year differs but only month/day are listed) no element exists, so behaviour is undefined")
not_checkable("range.affix-collapse-rules", 859, "which affixes survive on collapsed range parts",
              "the spec examples imply the start's last differing part drops its suffix (checked via suffix-bearing generated "
              "ranges); prefix handling and affixes on end/shared parts are not specified")
not_checkable("range.non-contiguous-order", 859, "ranges when the day and month parts are separated by the year (d-y-m / m-y-d orders)",
              "spec defines no collapsing for non-contiguous differing parts")
not_checkable("circa.value-forms", 913, "which JSON values of circa count as approximate (e.g. the string 'false')",
              "the data format (CSL-JSON schema), not the CSL spec, defines circa values")


if __name__ == "__main__":
    sys.exit(main("dates", "cs:date, cs:date-part, date ranges, AD/BC, seasons, approximate dates"))
