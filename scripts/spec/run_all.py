#!/usr/bin/env python3
"""Run every CSL spec check and write docs/csl-spec-rules/README.md.

It runs these:
  * formal proofs: scripts/formal_z3_proofs.py, scripts/formal_csl_positions.py --current,
    and scripts/formal_csl_disambiguation.py (these need z3-solver)
  * schema validation: scripts/validate_csl_schema.py --no-fixtures (this needs java)
  * executable spec rules: scripts/spec/check_*.py (these need the citeproc-parity binary,
    and they compare against citeproc-js when CITEPROC_JS is set)
  * spec coverage: scripts/spec/spec_coverage.py

It exits 1 when any rule FAILs, when a formal or schema step fails, or when a spec
statement is not accounted for. Use --skip-formal and --skip-schema to leave those steps out.
"""
from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
import time
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
PY = sys.executable

AREAS = [
    ("structure_locale", "Style and locale structure, whitespace, file types"),
    ("rendering", "cs:layout, cs:text, cs:group, cs:choose"),
    ("dates", "cs:date, date-parts, ranges, AD/BC, seasons, approximate dates"),
    ("numbers_labels_pages", "cs:number, cs:label, range delimiters, page ranges"),
    ("names", "cs:names, cs:name, name-parts, et-al, substitute, particles"),
    ("options_sorting", "Citation/bibliography/global options, cite grouping/collapsing, sorting"),
    ("formatting", "Formatting, affixes, delimiter, display, quotes, strip-periods, text-case"),
    ("appendices", "Appendices I-IV: categories, terms, types, variables"),
]
FORMAL = [
    ("Z3: SIMD kernels and variable bitmasks", ["scripts/formal_z3_proofs.py"]),
    ("Cite positions vs FreeCond (spec as logic)", ["scripts/formal_csl_positions.py", "--current"]),
    ("Disambiguation steps (spec as logic + differential)", ["scripts/formal_csl_disambiguation.py"]),
]
SCHEMA = ("RELAX NG schema: styles and locales", ["scripts/validate_csl_schema.py", "--no-fixtures"])


def run(cmd: list[str]) -> tuple[int, str, float]:
    t = time.time()
    p = subprocess.run([PY, *cmd], cwd=REPO, capture_output=True, text=True)
    return p.returncode, p.stdout + p.stderr, time.time() - t


# Kani proofs are not run here (minutes to hours each); they are listed so the index is complete.
KANI_MD = [
    "## Bounded model checking (Kani)",
    "",
    "Kani 0.68 checks the real Rust functions against an independent reference written from the",
    "specification, for every input in a stated bound. Not run by this script; run one with",
    "`cargo kani -p <crate> --harness <name>`. Each file also holds exhaustive `cargo test` versions.",
    "",
    "| Algorithm | File | What is proved |",
    "|---|---|---|",
    "| Cite positions | `crates/proc/src/kani_position.rs`, `kani_cite_positions.rs` |"
    " `imply()` and the incompatible list equal the spec's position lattice; an exhaustive test"
    " checks `cite_positions` against the reference on every cite sequence in its bound |",
    "| Name-part order | `crates/proc/src/kani_name_order.rs` |"
    " sort orders equal the spec's tables, and macro sort keys follow citeproc-js, for every name shape, `demote-non-dropping-particle`"
    " value and form |",
    "| Page ranges (Appendix V) | `crates/parse/src/kani_page_range.rs` |"
    " `minimal` and `minimal-two` for all pages up to 6 digits; the chicago formats are checked by an"
    " exhaustive test over every pair below 10000 (CBMC runs out of memory on them) |",
    "| Ordinal terms | `crates/csl/src/kani_ordinals.rs` |"
    " `match` defaults and the selector and fallback chain; suffix and long-ordinal choice are"
    " checked by exhaustive tests (their Kani versions exceed 15 minutes) |",
    "| Date-range delimiter | `crates/proc/src/kani_date_range.rs` |"
    " which parts repeat and whose `range-delimiter` is used, for all 16 date-part orders; the"
    " difference from the spec (citeproc-js behaviour) is proved to have an exact shape |",
    "",
]


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--skip-formal", action="store_true")
    ap.add_argument("--skip-schema", action="store_true")
    args = ap.parse_args()

    bad = False
    rows = []
    steps = ([] if args.skip_formal else FORMAL) + ([] if args.skip_schema else [SCHEMA])
    for name, cmd in steps:
        rc, out, dt = run(cmd)
        bad |= rc != 0
        rows.append((name, " ".join(cmd), "ok" if rc == 0 else f"FAILED (exit {rc})", f"{dt:.0f}s"))
        print(f"{'ok ' if rc == 0 else 'ERR'} {name} ({dt:.0f}s)")
        if rc:
            print(out[-3000:])

    totals: dict[str, int] = {}
    area_rows = []
    areas = []
    for area, title in AREAS:
        areas.append((area, title))
        if (REPO / f"scripts/spec/check_{area}_coverage.py").exists():
            areas.append((f"{area}_coverage", title + " (coverage pass)"))
    for area, title in areas:
        script = REPO / f"scripts/spec/check_{area}.py"
        if not script.exists():
            area_rows.append((area, title, "missing", {}))
            bad = True
            continue
        rc, out, dt = run([str(script.relative_to(REPO))])
        m = re.search(r"^SUMMARY (.*)$", out, re.M)
        counts = dict((k, int(v)) for k, v in (kv.split("=") for kv in m.group(1).split(", "))) if m else {}
        if not m:
            print(out[-3000:])
            bad = True
        for k, v in counts.items():
            totals[k] = totals.get(k, 0) + v
        bad |= counts.get("FAIL", 0) > 0
        area_rows.append((area, title, f"{dt:.0f}s", counts))
        print(f"{area:22} {counts}")

    rc, cov_out, _ = run(["scripts/spec/spec_coverage.py"])
    bad |= rc != 0
    cov_head = "\n".join(l for l in cov_out.splitlines() if not l.startswith("  L"))
    print(cov_head)

    K = ["PASS", "FAIL", "JS-PARITY", "NOT-CHECKABLE"]
    md = [
        "# CSL 1.0.2 specification: verified rules",
        "",
        "Generated by `python3 scripts/spec/run_all.py`. Every statement in the CSL 1.0.2 specification",
        "is either checked by a rule below or listed, with a reason, in `scripts/spec/coverage_exempt.json`.",
        "",
        "Statuses:",
        "",
        "- **PASS**: citeproc-rs follows the rule. The check is exhaustive over a finite domain where one exists,",
        "  otherwise it uses seeded generated inputs, otherwise the spec's own examples.",
        "- **FAIL**: citeproc-rs breaks the rule and citeproc-js does not behave the same way.",
        "- **JS-PARITY**: citeproc-rs breaks the rule in the same way citeproc-js 2.4.63 does. This fork targets",
        "  byte parity with citeproc-js as shipped in Zotero, so these differences are deliberate.",
        "- **NOT-CHECKABLE**: the statement has no observable contract (advice, rationale, CSS layout),",
        "  or it is verified elsewhere (see Formal proofs). The reason is given in the area table.",
        "",
        "## Formal proofs and schema",
        "",
        "| Check | Command | Result | Time |",
        "|---|---|---|---|",
        *[f"| {a} | `python3 {b}` | {c} | {d} |" for a, b, c, d in rows],
        "",
        *KANI_MD,
        "## Executable rules by area",
        "",
        "| Area | Covers | " + " | ".join(K) + " |",
        "|---|---|" + "---|" * len(K),
        *[f"| [{a}]({a}.md) | {t} | " + " | ".join(str(c.get(k, 0)) for k in K) + " |" for a, t, _, c in area_rows],
        "| **Total** | | " + " | ".join(f"**{totals.get(k, 0)}**" for k in K) + " |",
        "",
        "## Spec coverage",
        "",
        "```",
        cov_head.strip(),
        "```",
        "",
    ]
    (REPO / "docs/csl-spec-rules/README.md").write_text("\n".join(md))
    print("FAILED" if bad else "ALL OK")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
