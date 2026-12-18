#!/usr/bin/env python3
"""Coverage pass for rendering (cs:layout/text/group/choose): remaining statement units."""
from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from harness import expect_all, job, main, not_checkable, rule, style  # noqa: E402

A = {"id": "A", "type": "book", "title": "TA", "issued": {"date-parts": [[2005]]}}
B = {"id": "B", "type": "book", "title": "TB"}
C = {"id": "C", "type": "book", "title": "TC"}

not_checkable("rendering-intro", (722, 724),
              "Rendering elements specify which, and in what order, pieces of bibliographic metadata are included",
              "informative: introductory description of rendering elements; behaviour is covered by the element rules")


@rule("text-title-example", (764, 764), 'An example of cs:text rendering the "title" variable', "example")
def _():
    return expect_all([("title", job(style('<text variable="title"/>'), [A]), "TA")])


@rule("group-retrieved-example", (1448, 1449),
      'can result in "retrieved from https://doi.org/10.1128/AEM.02591-07", but doesn\'t generate output when URL is empty',
      "example")
def _():
    st = style('<group delimiter=" "><text term="retrieved"/><text term="from"/><text variable="URL"/></group><text value="."/>')
    a = {"id": "a", "type": "webpage", "title": "T", "URL": "https://doi.org/10.1128/AEM.02591-07"}
    b = {"id": "b", "type": "webpage", "title": "T"}
    return expect_all([("URL", job(st, [a]), "retrieved from https://doi.org/10.1128/AEM.02591-07."),
                       ("no URL", job(st, [b]), ".")])


@rule("choose-issued-example", (1462, 1464),
      'renders the "issued" date variable when it exists, and the "no date" term when it doesn\'t', "example")
def _():
    st = style('<choose><if variable="issued"><date variable="issued" form="numeric"/></if>'
               '<else><text term="no date"/></else></choose>')
    return expect_all([("with date", job(st, [A]), "2005"), ("without", job(st, [B]), "no date")])


# --- positions: cheap re-checks of the spec sentences (full proof: scripts/formal_csl_positions.py) ---
POS = ('<choose><if position="ibid-with-locator"><text value="IL"/></if><else-if position="ibid"><text value="I"/></else-if>'
       '<else-if position="subsequent"><text value="S"/></else-if><else><text value="F"/></else></choose>'
       '<choose><if position="near-note"><text value="+N"/></if></choose>')


def pos_job(clusters, items=(A, B, C), near=None):
    st = style(POS, cls="note", citation_attrs=f'near-note-distance="{near}"' if near else "")
    cl = [{"id": f"c{i}", "noteIndex": i + 1, "items": c} for i, c in enumerate(clusters)]
    return job(st, list(items), clusters=cl)


def pos_check(label, clusters, expected, **kw):
    return (label, pos_job(clusters, **kw), "\n".join(expected))


@rule("position-first", (1512, 1512), 'position "first": cites that are the first to reference an item', "example")
def _():
    return expect_all([pos_check("first", [[{"id": "A"}, {"id": "B"}]], ["F"]) if False else
                       ("first", pos_job([[{"id": "A"}], [{"id": "B"}]]), "F\nF")])


@rule("position-subsequent-ibid-intro", (1513, 1515),
      'cites referencing previously cited items have the "subsequent" position; may also be ibid / ibid-with-locator',
      "example")
def _():
    return expect_all([("subsequent not adjacent", pos_job([[{"id": "A"}], [{"id": "B"}], [{"id": "A"}]]), "F\nF\nS+N"),
                       ("ibid adjacent", pos_job([[{"id": "A"}], [{"id": "A"}]]), "F\nI+N")])


@rule("position-ibid-same-citation", (1517, 1518),
      "a) the current cite immediately follows another cite, within the same citation, that references the same item", "example")
def _():
    return expect_all([("same citation", pos_job([[{"id": "A"}, {"id": "A"}]]), "F, I+N".replace(", ", "")),
                       ("not immediate", pos_job([[{"id": "A"}, {"id": "B"}, {"id": "A"}]]), "FFS+N")])


not_checkable("position-or", (1520, 1520), "or", "informative: connective between conditions a) and b)")


@rule("position-ibid-previous-citation", (1522, 1523),
      "b) the current cite is the first cite in the citation, and the previous citation consists of a single cite referencing the same item",
      "example")
def _():
    return expect_all([("prev single", pos_job([[{"id": "A"}], [{"id": "A"}, {"id": "B"}]]), "F\nI+NF"),
                       ("prev multiple", pos_job([[{"id": "A"}, {"id": "B"}], [{"id": "A"}]]), "FF\nS+N")])


@rule("position-locator-determines", (1525, 1526),
      "If either requirement is met, the presence of locators determines which position is assigned", "example")
def _():
    return expect_all([("locators decide", pos_job([[{"id": "A"}], [{"id": "A", "locator": "5"}]]), "F\nIL+N")])


@rule("position-preceding-no-locator", (1528, 1530),
      "Preceding cite has no locator: current has locator -> ibid-with-locator; otherwise ibid", "example")
def _():
    return expect_all([("cur locator", pos_job([[{"id": "A"}], [{"id": "A", "locator": "5"}]]), "F\nIL+N"),
                       ("cur none", pos_job([[{"id": "A"}], [{"id": "A"}]]), "F\nI+N")])


@rule("position-preceding-locator", (1531, 1534),
      "Preceding cite has a locator: same locator -> ibid; different -> ibid-with-locator; none -> subsequent only", "example")
def _():
    p = {"id": "A", "locator": "5"}
    return expect_all([("same", pos_job([[p], [dict(p)]]), "F\nI+N"),
                       ("differs", pos_job([[p], [{"id": "A", "locator": "6"}]]), "F\nIL+N"),
                       ("lacks", pos_job([[p], [{"id": "A"}]]), "F\nS+N")])


@rule("position-near-note", (1536, 1540),
      "near-note: following another cite of the same item, both in notes, distance within near-note-distance", "example")
def _():
    fill = [[{"id": "B"}]]
    return expect_all([
        ("within default 5", pos_job([[{"id": "A"}], [{"id": "B"}], [{"id": "A"}]]), "F\nF\nS+N"),
        ("beyond distance 1", pos_job([[{"id": "A"}], [{"id": "B"}], [{"id": "C"}], [{"id": "A"}]], near=1), "F\nF\nF\nS"),
        ("within distance 2", pos_job([[{"id": "A"}], [{"id": "B"}], [{"id": "A"}]], near=2), "F\nF\nS+N"),
    ])


@rule("variable-nonempty-example", (1551, 1551), "Variables) contain non-empty values", "example")
def _():
    f = '<choose><if variable="title"><text value="Y"/></if><else><text value="N"/></else></choose>'
    return expect_all([("present", job(style(f), [B]), "Y"),
                       ("absent", job(style(f), [{"id": "z", "type": "book"}]), "N")])


@rule("match-any", (1561, 1562), 'match "any": true when any condition tests true for any given test value', "example")
def _():
    f = '<choose><if type="article book" variable="container-title" match="any"><text value="Y"/></if><else><text value="N"/></else></choose>'
    g = '<choose><if type="article chapter" variable="container-title" match="any"><text value="Y"/></if><else><text value="N"/></else></choose>'
    return expect_all([("one type true", job(style(f), [B]), "Y"), ("none true", job(style(g), [B]), "N")])


@rule("match-none", (1563, 1564), 'match "none": true when none of the conditions tests true for any given test value', "example")
def _():
    f = '<choose><if type="article chapter" variable="container-title" match="none"><text value="Y"/></if><else><text value="N"/></else></choose>'
    g = '<choose><if type="article book" variable="container-title" match="none"><text value="Y"/></if><else><text value="N"/></else></choose>'
    return expect_all([("none true", job(style(f), [B]), "Y"), ("one true", job(style(g), [B]), "N")])


sys.exit(main("rendering_coverage", "cs:layout/text/group/choose (coverage pass)"))
