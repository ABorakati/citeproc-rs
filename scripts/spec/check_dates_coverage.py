#!/usr/bin/env python3
"""Coverage pass for the dates area: spec list items quoting default/example values."""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from check_dates import *  # noqa: F401,F403
from check_dates import Part, mk, date_el, cj, expect_all, rule, main, not_checkable, RULES
import check_dates as _cd

# only the rules defined here belong to this report
RULES[:] = []


def _ex(part, dt, exp, **kw):
    return expect_all([("ex", mk(date_el("", [part]), cj([dt])), exp)])


@rule("cov.date-part.affixes-on-parts", (808, 808), "cs:date-part elements (affixes may be applied)",
      "example: prefix+suffix on each non-localized part, delimiter-free")
def _():
    parts = [Part("day", prefix="<", suffix=">"), Part("month", prefix="(", suffix=")"), Part("year", prefix="[", suffix="]")]
    p2 = [Part("day", prefix="&lt;", suffix="&gt;"), Part("month", prefix="(", suffix=")"), Part("year", prefix="[", suffix="]")]
    return expect_all([("aff", mk(date_el("", p2), cj([(2008, 5, 3)])), "<3>(May)[2008]")])


@rule("cov.day.numeric-default", (824, 824), 'day "numeric" - (default), e.g. "1"', "example: default == explicit numeric == '1'")
def _():
    return expect_all([("default", mk(date_el("", [Part("day")]), cj([(2000, 1, 1)])), "1"),
                       ("explicit", mk(date_el("", [Part("day", "numeric")]), cj([(2000, 1, 1)])), "1")])


@rule("cov.day.leading-zeros", (825, 825), 'day "numeric-leading-zeros" - e.g. "01"', "example")
def _():
    return _ex(Part("day", "numeric-leading-zeros"), (2000, 1, 1), "01")


@rule("cov.day.ordinal", (826, 826), 'day "ordinal" - e.g. "1st"', "example")
def _():
    return _ex(Part("day", "ordinal"), (2000, 1, 1), "1st")


@rule("cov.month.long-default", (840, 840), 'month "long" - (default), e.g. "January"', "example: default == explicit long")
def _():
    return expect_all([("default", mk(date_el("", [Part("month")]), cj([(2000, 1, 1)])), "January"),
                       ("explicit", mk(date_el("", [Part("month", "long")]), cj([(2000, 1, 1)])), "January")])


@rule("cov.month.short", (841, 841), 'month "short" - e.g. "Jan."', "example")
def _():
    return _ex(Part("month", "short"), (2000, 1, 1), "Jan.")


@rule("cov.month.numeric", (842, 842), 'month "numeric" - e.g. "1"', "example")
def _():
    return _ex(Part("month", "numeric"), (2000, 1, 1), "1")


@rule("cov.month.leading-zeros", (843, 843), 'month "numeric-leading-zeros" - e.g. "01"', "example")
def _():
    return _ex(Part("month", "numeric-leading-zeros"), (2000, 1, 1), "01")


@rule("cov.year.long-default", (848, 848), 'year "long" - (default), e.g. "2005"', "example: default == explicit long")
def _():
    return expect_all([("default", mk(date_el("", [Part("year")]), cj([(2005, 1, 1)])), "2005"),
                       ("explicit", mk(date_el("", [Part("year", "long")]), cj([(2005, 1, 1)])), "2005")])


if __name__ == "__main__":
    sys.exit(main("dates_coverage", "cs:date / cs:date-part (coverage pass)"))
