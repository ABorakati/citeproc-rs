"""Shared harness for the CSL 1.0.2 spec-rule checks in scripts/spec/.

Each area module (scripts/spec/check_<area>.py) declares rules with `@rule(...)`. A rule
function builds CSL jobs, runs them through citeproc-rs (the `citeproc-parity` binary) and,
optionally, citeproc-js, and asserts what the specification says the output must be.

Every rule records:
  - the spec line and a short quote of the normative sentence,
  - how it is checked (exhaustive / generated / example / smt / static),
  - its outcome: PASS, FAIL (citeproc-rs violates the spec), JS-PARITY (citeproc-rs deliberately
    follows citeproc-js where citeproc-js departs from the spec; a documented difference), or
    NOT-CHECKABLE (the rule is not a decidable property of the output, with a reason).

Environment:
  CITEPROC_PARITY_BIN  citeproc-parity binary (default: target/release/citeproc-parity)
  CITEPROC_JS          path to citeproc_commonjs.js; when unset, JS comparisons are skipped
  CSL_LOCALES_DIR      locale directory (default: crates/locales/data)
"""
from __future__ import annotations

import json
import os
import subprocess
import sys
import traceback
from dataclasses import dataclass, field
from pathlib import Path
from typing import Callable, Iterable

REPO = Path(__file__).resolve().parents[2]
BIN = os.environ.get("CITEPROC_PARITY_BIN", str(REPO / "target/release/citeproc-parity"))
CITEPROC_JS = os.environ.get("CITEPROC_JS")
LOCALES = os.environ.get("CSL_LOCALES_DIR", str(REPO / "crates/locales/data"))
JS_RUNNER = REPO / "scripts/spec/js_runner.cjs"

PASS, FAIL, JS_PARITY, NOT_CHECKABLE = "PASS", "FAIL", "JS-PARITY", "NOT-CHECKABLE"


# ---------------------------------------------------------------------------
# Running jobs
# ---------------------------------------------------------------------------
_counter = 0


def job(style: str, items: list[dict], mode: str = "citation", clusters: list[dict] | None = None,
        fmt: str = "text", locale: str | None = None, uncited: list[str] | None = None) -> dict:
    """Build one job. `clusters` defaults to one cluster citing every item in order."""
    global _counter
    _counter += 1
    if clusters is None and mode == "citation":
        clusters = [{"id": "c1", "noteIndex": 0, "items": [{"id": it["id"]} for it in items]}]
    j = {"id": f"job{_counter}", "style": style, "items": items, "mode": mode, "format": fmt}
    if clusters is not None:
        j["clusters"] = clusters
    if locale:
        j["locale"] = locale
    if uncited is not None:
        j["uncited"] = uncited
    return j


def _run(cmd: list[str], jobs: list[dict]) -> list[dict]:
    if not jobs:
        return []
    inp = "".join(json.dumps(j) + "\n" for j in jobs)
    p = subprocess.run(cmd, input=inp, capture_output=True, text=True, timeout=600)
    out = []
    for l in p.stdout.splitlines():
        # citeproc-js prints "citeproc-js warning: ..." lines to stdout; skip anything that is not a JSON object.
        if l.startswith("{"):
            try:
                out.append(json.loads(l))
            except json.JSONDecodeError:
                pass
    by_id = {r["id"]: r for r in out}
    return [by_id.get(j["id"], {"id": j["id"], "ok": False, "error": p.stderr[-500:]}) for j in jobs]


def run_rs(jobs: list[dict]) -> list[dict]:
    return _run([BIN, "--locales-dir", LOCALES], jobs)


def run_js(jobs: list[dict]) -> list[dict] | None:
    if not CITEPROC_JS:
        return None
    return _run(["node", str(JS_RUNNER), CITEPROC_JS, LOCALES], jobs)


def render(jobs: list[dict]) -> list[str]:
    """Run through citeproc-rs and return outputs; an engine error becomes 'ERROR: ...'."""
    return [r["output"] if r.get("ok") else f"ERROR: {r.get('error')}" for r in run_rs(jobs)]


def render_js(jobs: list[dict]) -> list[str] | None:
    res = run_js(jobs)
    if res is None:
        return None
    return [r["output"] if r.get("ok") else f"ERROR: {r.get('error')}" for r in res]


# ---------------------------------------------------------------------------
# Building styles
# ---------------------------------------------------------------------------
def style(citation_layout: str = '<text variable="title"/>', bibliography_layout: str | None = None,
          *, cls: str = "in-text", style_attrs: str = "", citation_attrs: str = "",
          bibliography_attrs: str = "", macros: str = "", locale_xml: str = "",
          citation_sort: str = "", bibliography_sort: str = "", layout_attrs: str = "",
          bib_layout_attrs: str = "") -> str:
    """A minimal valid CSL 1.0.2 style."""
    bib = ""
    if bibliography_layout is not None:
        bib = (f"<bibliography {bibliography_attrs}>{bibliography_sort}"
               f"<layout {bib_layout_attrs}>{bibliography_layout}</layout></bibliography>")
    return (
        '<?xml version="1.0" encoding="utf-8"?>'
        f'<style xmlns="http://purl.org/net/xbiblio/csl" class="{cls}" version="1.0" {style_attrs}>'
        "<info><title>spec check</title><id>spec-check</id><updated>2024-01-01T00:00:00+00:00</updated></info>"
        f"{locale_xml}{macros}"
        f"<citation {citation_attrs}>{citation_sort}<layout {layout_attrs}>{citation_layout}</layout></citation>"
        f"{bib}</style>"
    )


# ---------------------------------------------------------------------------
# Rule registry
# ---------------------------------------------------------------------------
@dataclass
class Rule:
    rid: str
    line: int | tuple[int, int]  # a spec line, or an inclusive (first, last) range

    @property
    def line_str(self) -> str:
        return f"{self.line[0]}-{self.line[1]}" if isinstance(self.line, tuple) else str(self.line)
    quote: str
    method: str
    fn: Callable[[], "Outcome"] | None
    reason: str = ""


@dataclass
class Outcome:
    status: str
    detail: str = ""
    cases: int = 0
    examples: list[str] = field(default_factory=list)


RULES: list[Rule] = []


def rule(rid: str, line: int | tuple[int, int], quote: str, method: str):
    """Register a checkable rule. The function returns an Outcome (or raises AssertionError)."""
    def deco(fn):
        RULES.append(Rule(rid, line, quote, method, fn))
        return fn
    return deco


def not_checkable(rid: str, line: int | tuple[int, int], quote: str, reason: str):
    RULES.append(Rule(rid, line, quote, "-", None, reason))


def expect_all(cases: Iterable[tuple[str, dict, str]], *, js: bool = True) -> Outcome:
    """Check many (label, job, expected_output) cases in one batch.

    If citeproc-rs differs from the expected (spec) output, the rule FAILs, unless citeproc-js
    produces the same output as citeproc-rs; then it is JS-PARITY (a deliberate difference).
    """
    cases = list(cases)
    rs = render([c[1] for c in cases])
    jsout = render_js([c[1] for c in cases]) if js else None
    bad, parity = [], []
    for i, (label, _, exp) in enumerate(cases):
        if rs[i] == exp:
            continue
        line = f"{label}: expected {exp!r}, got {rs[i]!r}" + (f", js {jsout[i]!r}" if jsout else "")
        if jsout is not None and jsout[i] == rs[i]:
            parity.append(line)
        else:
            bad.append(line)
    if bad:
        return Outcome(FAIL, f"{len(bad)}/{len(cases)} cases differ from the spec", len(cases), bad[:5])
    if parity:
        return Outcome(JS_PARITY, f"{len(parity)}/{len(cases)} cases follow citeproc-js, not the spec",
                       len(cases), parity[:5])
    return Outcome(PASS, "", len(cases))


def main(area: str, title: str):
    """Run every registered rule, print a table, write docs/csl-spec-rules/<area>.md."""
    import argparse
    ap = argparse.ArgumentParser()
    ap.add_argument("--only", help="run rules whose id starts with this")
    ap.add_argument("--no-doc", action="store_true", help="don't write the markdown report")
    args = ap.parse_args()
    if not Path(BIN).exists():
        sys.exit(f"citeproc-parity not found at {BIN}; run `cargo build --release -p citeproc-parity` "
                 "or set CITEPROC_PARITY_BIN")
    rows, counts = [], {}
    for r in RULES:
        if args.only and not r.rid.startswith(args.only):
            continue
        if r.fn is None:
            o = Outcome(NOT_CHECKABLE, r.reason)
        else:
            try:
                o = r.fn()
            except AssertionError as e:
                o = Outcome(FAIL, str(e))
            except Exception:
                o = Outcome(FAIL, "harness error: " + traceback.format_exc(limit=3).strip().splitlines()[-1])
        counts[o.status] = counts.get(o.status, 0) + 1
        print(f"{o.status:14} {r.rid:28} L{r.line_str:<9} {o.cases or '':>6} {o.detail}")
        for ex in o.examples:
            print(f"{'':16}- {ex}")
        rows.append((r, o))
    print("\nSUMMARY " + ", ".join(f"{k}={v}" for k, v in sorted(counts.items())))
    if not args.no_doc and not args.only:
        doc = REPO / "docs/csl-spec-rules" / f"{area}.md"
        doc.parent.mkdir(parents=True, exist_ok=True)
        lines = [f"# CSL 1.0.2 rules: {title}", "",
                 f"Generated by `python3 scripts/spec/check_{area}.py`. Line numbers refer to "
                 "`specification.rst` in citation-style-language/documentation.", "",
                 "| Rule | Spec line | Rule (quoted) | Method | Cases | Result | Notes |",
                 "|---|---|---|---|---|---|---|"]
        for r, o in rows:
            note = (o.detail + ("; e.g. " + o.examples[0] if o.examples else "")).replace("|", "\\|")
            q = r.quote.replace("|", "\\|")
            lines.append(f"| {r.rid} | {r.line_str} | {q} | {r.method} | {o.cases or ''} | {o.status} | {note} |")
        doc.write_text("\n".join(lines) + "\n")
    return 1 if counts.get(FAIL) else 0
