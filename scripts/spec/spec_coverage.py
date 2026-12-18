#!/usr/bin/env python3
"""Spec coverage: is every statement in the CSL 1.0.2 specification accounted for?

The specification is split into statement units: prose paragraphs, list items and
definition-list entries, with headings, code samples and XML examples left out. A unit is
*accounted for* when a rule in docs/csl-spec-rules/*.md cites a spec line inside it.
That rule may be PASS, FAIL, JS-PARITY or NOT-CHECKABLE, and a NOT-CHECKABLE rule still
carries its reason. Units with no rule must be listed in scripts/spec/coverage_exempt.json
with a reason, such as "introductory prose" or "rationale". Otherwise the script exits 1.

The spec is pinned to the commit below and checked by hash. The script uses $CSL_SPEC_RST
if that is set, otherwise it downloads and caches the file under target/.
"""
from __future__ import annotations

import hashlib
import json
import os
import re
import sys
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
SPEC_COMMIT = "7b7263b8ae1f5d9bb2c31f5838fb5ea41ee7b940"
SPEC_SHA256 = "325c775b7e529da89d3cd0d234ce198b5ec29664490ffbe2a7a15d4297125d76"
SPEC_URL = (f"https://raw.githubusercontent.com/citation-style-language/documentation/"
            f"{SPEC_COMMIT}/specification.rst")
DOCS = REPO / "docs/csl-spec-rules"
EXEMPT = REPO / "scripts/spec/coverage_exempt.json"
# Scope of the normative text: from "Whitespace Handling" up to Appendix VI (links only).
FIRST, LAST = 63, 3197
UNDERLINE = re.compile(r"([=\-~^\"'`#*+])\1{3,}")


def spec_lines() -> list[str]:
    path = os.environ.get("CSL_SPEC_RST")
    if path:
        data = Path(path).read_bytes()
    else:
        cache = REPO / "target/csl-spec" / f"specification-{SPEC_COMMIT[:12]}.rst"
        if not cache.exists():
            cache.parent.mkdir(parents=True, exist_ok=True)
            cache.write_bytes(urllib.request.urlopen(SPEC_URL, timeout=60).read())
        data = cache.read_bytes()
    if hashlib.sha256(data).hexdigest() != SPEC_SHA256:
        sys.exit(f"specification.rst does not match pinned sha256 (commit {SPEC_COMMIT})")
    return data.decode().split("\n")


def units(L: list[str]) -> list[tuple[int, int, str]]:
    """Return (first_line, last_line, text) statement units, 1-based line numbers."""
    out, i, n = [], FIRST - 1, min(LAST, len(L))
    in_code_indent = None
    start = None
    buf: list[str] = []

    def flush(end):
        nonlocal start, buf
        if start is not None and buf:
            text = " ".join(s.strip() for s in buf)
            if text and not text.startswith("<") and not text.startswith(".. "):
                out.append((start, end, text))
        start, buf = None, []

    while i < n:
        line = L[i]
        s = line.strip()
        indent = len(line) - len(line.lstrip())
        # code block body: indented more than the line that ended with '::' / '.. code::'
        if in_code_indent is not None:
            if s == "" or indent > in_code_indent:
                i += 1
                continue
            in_code_indent = None
        # headings: text line followed by underline
        if i + 1 < len(L) and s and UNDERLINE.fullmatch(L[i + 1].strip()) and not UNDERLINE.fullmatch(s):
            flush(i)
            i += 2
            continue
        if UNDERLINE.fullmatch(s):
            flush(i)
            i += 1
            continue
        if s == "":
            flush(i)
            i += 1
            continue
        if s.startswith(".. "):
            flush(i)
            if s.startswith(".. code") or s.startswith(".. sourcecode"):
                in_code_indent = indent
            i += 1
            continue
        # a new list item or definition term starts a new unit
        if re.match(r"^([-*]|\d+\.|#\.)\s", s) or (s.startswith("``") and indent <= 0 and buf):
            flush(i)
        if start is None:
            start = i + 1
        buf.append(line)
        if s.endswith("::"):
            flush(i + 1)
            in_code_indent = indent
        i += 1
    flush(n)
    return out


WORD = re.compile(r"[a-z0-9][a-z0-9-]+")


def words(t: str) -> set[str]:
    return set(WORD.findall(t.lower().replace("``", "")))


def rules_from_docs() -> list[tuple[str, str, str, int, int, str]]:
    """(area, rule id, status, first line, last line, quote) for every row of the rule tables."""
    out = []
    for md in sorted(DOCS.glob("*.md")):
        if md.name == "README.md":
            continue
        for row in md.read_text().splitlines():
            cells = [c.strip() for c in re.split(r"(?<!\\)\|", row)[1:-1]]
            m = re.fullmatch(r"(\d+)(?:-(\d+))?", cells[1]) if len(cells) >= 6 else None
            if m:
                a = int(m.group(1))
                out.append((md.stem, cells[0], cells[5], a, int(m.group(2) or a), cells[2]))
    return out


def attach(U, rules, window: int = 40, min_score: float = 0.6):
    """Map unit index -> rules. A rule covers every unit its cited lines fall in. Spec line
    citations are sometimes a few lines off, so a rule also covers the unit within `window`
    lines whose text best contains the rule's quote, when at least `min_score` of the quote's
    words appear in it."""
    by_unit: dict[int, list] = {}
    uw = [words(t) for _, _, t in U]
    for r in rules:
        area, rid, status, a, b, quote = r
        hit = [i for i, (ua, ub, _) in enumerate(U) if ua <= b and a <= ub]
        qw = words(quote)
        if qw:
            best, bi = 0.0, None
            for i, (ua, ub, _) in enumerate(U):
                if ub < a - window or ua > b + window:
                    continue
                sc = len(qw & uw[i]) / len(qw)
                if sc > best:
                    best, bi = sc, i
            if bi is not None and best >= min_score and bi not in hit:
                hit.append(bi)
        for i in hit:
            by_unit.setdefault(i, []).append((area, rid, status))
    return by_unit


def main() -> int:
    import argparse
    ap = argparse.ArgumentParser()
    ap.add_argument("--json", help="write a machine-readable coverage report here")
    ap.add_argument("--list", action="store_true", help="print every uncovered unit")
    args = ap.parse_args()

    L = spec_lines()
    U = units(L)
    rules = rules_from_docs()
    by_unit = attach(U, rules)
    exempt = json.loads(EXEMPT.read_text()) if EXEMPT.exists() else {}
    exempt_lines = {int(k): v for k, v in exempt.items()}

    covered, exempted, missing = [], [], []
    for i, (a, b, text) in enumerate(U):
        if by_unit.get(i):
            covered.append((a, b, text, by_unit[i]))
        elif any(a <= ln <= b for ln in exempt_lines):
            reason = next(exempt_lines[ln] for ln in exempt_lines if a <= ln <= b)
            exempted.append((a, b, text, reason))
        else:
            missing.append((a, b, text))

    unit_of = {ln: i for i, (a, b, _) in enumerate(U) for ln in range(a, b + 1)}
    stale = [ln for ln in exempt_lines if ln not in unit_of or by_unit.get(unit_of[ln])]
    orphan = [r[1] for r in rules if not any(r[1] == x[1] for v in by_unit.values() for x in v)]

    total = len(U)
    if args.json:
        Path(args.json).write_text(json.dumps({
            "spec_commit": SPEC_COMMIT, "units": total,
            "covered": [{"lines": [a, b], "rules": [r[1] for r in rules]} for a, b, _, rules in covered],
            "exempt": [{"lines": [a, b], "reason": r} for a, b, _, r in exempted],
            "missing": [{"lines": [a, b], "text": t} for a, b, t in missing],
        }, indent=1))
    print(f"spec statement units (lines {FIRST}-{LAST}): {total}")
    print(f"  covered by a rule : {len(covered)}")
    print(f"  exempt (reasoned) : {len(exempted)}")
    print(f"  NOT ACCOUNTED FOR : {len(missing)}")
    if stale:
        print(f"  stale exemptions  : {stale}")
    if orphan:
        print(f"  rules matching no statement unit (informational): {len(orphan)}")
    if args.list or missing:
        for a, b, t in missing:
            print(f"  L{a}-{b}: {t[:140]}")
    return 1 if (missing or stale) else 0


if __name__ == "__main__":
    sys.exit(main())
