#!/usr/bin/env python3
"""Coverage pass for the numbers/labels/pages area: rules for statement units that the main
check_numbers_labels_pages.py does not already cite by exact line range.

Units are the ones listed in the coverage gap file for this area (see GAPS_BRIEF.md).
"""
from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import harness as H  # noqa: E402
import check_numbers_labels_pages as base  # noqa: E402  (reference helpers and check functions)

# The base module registered its rules on import; this file's rules are the only ones to run here.
H.RULES.clear()

from harness import Outcome, PASS, main, rule, style  # noqa: E402
from check_numbers_labels_pages import EN_DASH, label_exp, render_number_ref, run_list  # noqa: E402


@rule("NUM.form-values-listed", (953, 954),
      "Extracted numbers can be formatted via the optional form attribute, with values: numeric, ordinal, long-ordinal, roman",
      "example")
def _form_values():
    out = Outcome(PASS, "", 0)
    for form in ("numeric", "ordinal", "long-ordinal", "roman"):
        xml = style(f'<number variable="number" form="{form}"/>')
        vals = ["2", "11", "1-3", "2 & 4"]
        r = run_list(xml, [({"number": v}, {}) for v in vals],
                     [render_number_ref(v, form) for v in vals], f"form={form}")
        if r.status != PASS:
            return r
        out.cases += r.cases
    return out


@rule("LAB.form-selects-term-form", (1405, 1406),
      'form: Selects the form of the term, with allowed values: "long", "short", "symbol"',
      "example")
def _lab_form_values():
    outs = []
    for form, exp in zip(("long", "short", "symbol"), ["section", "sec.", "\u00a7"]):
        xml = style(f'<label variable="section" form="{form}"/>')
        outs.append(run_list(xml, [({"section": "2"}, {})], [exp], f"form={form}"))
    return base._merge(*outs)


@rule("LAB.form-short-page-p-pp", 1409,
      '"short" - e.g. "p."/"pp." for the "page" term', "example")
def _lab_short():
    xml = style('<label variable="page" form="short"/>')
    return run_list(xml, [({"page": "5"}, {}), ({"page": "5-7"}, {})], ["p.", "pp."], "short page")


@rule("LAB.form-symbol-section", 1410,
      '"symbol" - e.g. "\u00a7"/"\u00a7\u00a7" for the "section" term', "example")
def _lab_symbol():
    xml = style('<label variable="section" form="symbol"/>')
    return run_list(xml, [({"section": "5"}, {}), ({"section": "5-7"}, {})],
                    ["\u00a7", "\u00a7\u00a7"], "symbol section")


@rule("LAB.plural-attribute-values", (1412, 1413),
      "plural: Sets pluralization of the term, with allowed values: contextual, always, never",
      "example")
def _lab_plural_values():
    outs = []
    cases = [("contextual", "5", "page"), ("contextual", "5-7", "pages"),
             ("always", "1", "pages"), ("never", "1-3", "page")]
    for mode, val, exp in cases:
        xml = style(f'<label variable="page" plural="{mode}"/>')
        outs.append(run_list(xml, [({"page": val}, {})], [exp], f"plural={mode} page={val}"))
    return base._merge(*outs)


@rule("RNG.page-range-format-set-enables-en-dash", 2161,
      "page-range-format attribute is set on cs:style (see Page Ranges)",
      "exhaustive")
def _rng_format_set():
    pairs = [(a, b) for a in range(1, 61) for b in range(a + 1, 61)]
    specs_on = [({"page": f"{a}-{b}"}, {}) for a, b in pairs]
    on = run_list(base._pr_style("expanded"), specs_on,
                  [f"{a}{EN_DASH}{b}" for a, b in pairs], "format set")
    specs_off = [({"page": f"{a}-{b}"}, {}) for a, b in pairs]
    off = run_list(style('<text variable="page"/>'), specs_off,
                   [f"{a}-{b}" for a, b in pairs], "format unset")
    return base._merge(on, off)


@rule("PR.chicago-15.description", (3136, 3137),
      "chicago-15: Page ranges are abbreviated according to the Chicago Manual of Style (15th ed and earlier) rules (see 15th ed, section 9.64)",
      "example")
def _pr_ch15_desc():
    return base._pr_ch15_examples()


@rule("PR.chicago-16.description", (3162, 3163),
      "chicago-16: Page ranges are abbreviated according to the Chicago Manual of Style (16th ed and later) rules (see 16th ed, section 9.61)",
      "example")
def _pr_ch16_desc():
    return base._pr_ch16_examples()


if __name__ == "__main__":
    sys.exit(main("numbers_labels_pages_coverage", "cs:number, cs:label, range delimiters and page ranges (coverage pass)"))
