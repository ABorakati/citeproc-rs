#!/usr/bin/env python3
"""Validate CSL style and locale XML files against the official CSL RELAX NG schemas.

Groups validated:
  1. repo styles:    every git-tracked *.csl file. CSL-M styles (version "1.1mlz1" or a
                     cs:features element) are routed to the CSL-M schema; everything else
                     to the CSL 1.0.x schema.
  2. repo locales:   every git-tracked locales-*.xml file, against the CSL 1.0.x schema.
  3. fixture styles: the CSL section embedded in each processor-tests/humans/*.txt fixture
                     (informational by default; --strict-fixtures gates on them).

Schemas (both pinned to a commit):
  CSL 1.0.2   github.com/citation-style-language/schema tag v1.0.2, entry schemas/styles/csl.rnc
  CSL-M       github.com/Juris-M/schema, entry csl-mlz.rnc (extends csl.rnc for CSL-M)
Both entry points cover style and locale roots. Schematron rules (csl.sch) are not run.

Validator: jing (RELAX NG compact syntax). Default is the jing jar tracked in
crates/citeproc/tests/data/test-suite/jing/. Override with JING_JAR.

EXPECTED_INVALID lists repo files that are deliberately non-conformant test inputs or
known gaps. A listed file must stay invalid: if it validates, the run fails and the entry
must be removed. A non-listed file that is invalid fails the run.

Exit status: 0 when every repo style and locale is valid or listed as expected-invalid
(and, with --strict-fixtures, every fixture style is valid); 1 otherwise; 2 on setup errors.

Environment overrides:
  CSL_SCHEMA_DIR       existing CSL 1.0.2 schema checkout (commit must match the pin)
  CSL_MLZ_SCHEMA_DIR   existing Juris-M schema checkout (commit must match the pin)
  CSL_SCHEMA_CACHE     where schemas are cloned (default: ~/.cache/citeproc-rs/)
  JING_JAR             path to a jing jar
"""

import argparse
import concurrent.futures
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from collections import Counter
from pathlib import Path

CSL_REPO = "https://github.com/citation-style-language/schema"
CSL_COMMIT = "506040022f6c37846343edd36658b23e85b5b8ff"  # tag v1.0.2
CSL_ENTRY = Path("schemas/styles/csl.rnc")

MLZ_REPO = "https://github.com/Juris-M/schema"
MLZ_COMMIT = "2feff12d4210abf11c28079090e043d37280ce0c"
MLZ_ENTRY = Path("csl-mlz.rnc")

REPO = Path(__file__).resolve().parent.parent
DEFAULT_JING = REPO / "crates/citeproc/tests/data/test-suite/jing/jing-20131210.jar"
FIXTURE_DIR = REPO / "crates/citeproc/tests/data/test-suite/processor-tests/humans"
FIXTURE_CSL_RE = re.compile(r"^>>=+ CSL =+>>[ \t]*\n(.*?)^<<=+ CSL =+<<", re.M | re.S)
STYLE_VERSION_RE = re.compile(r"<style\b[^>]*?\sversion=\"([^\"]*)\"", re.S)
FEATURES_RE = re.compile(r"<(?:cs:)?features\b")
DIAG_RE = re.compile(r"^(.*?):(\d+):(\d+): (error|fatal|warning): (.*)$")
MAX_ERRORS_SHOWN = 15

# Repo-relative path -> reason. Only deliberate test inputs or known gaps belong here.
EXPECTED_INVALID = {
    # Test-only variable name "author-x", not a CSL variable; used to test whitespace handling.
    "crates/citeproc/tests/data/zinc-whitespace/display/indent-a-groupsuffix.csl":
        "deliberate test input: uses test-only variable author-x",
    "crates/citeproc/tests/data/zinc-whitespace/display/indent-f-italicinner.csl":
        "deliberate test input: uses test-only variable author-x",
    "crates/citeproc/tests/data/zinc-whitespace/display/indent-g-italicgroup.csl":
        "deliberate test input: uses test-only variable author-x",
    "crates/citeproc/tests/data/zinc-whitespace/display/indent-h-layoutsuffix.csl":
        "deliberate test input: uses test-only variable author-x",
    "crates/citeproc/tests/data/zinc-whitespace/display/indent-k-nestedboth.csl":
        "deliberate test input: uses test-only variable author-x",
    "crates/citeproc/tests/data/zinc-whitespace/display/indent-n-nonlast.csl":
        "deliberate test input: uses test-only variable author-x",
    # CSL-M (routed to csl-mlz.rnc). Minimal test style in the tests data directory with no cs:info block.
    "crates/citeproc/tests/data/styles/year-suffix.csl":
        "deliberate test input: minimal CSL-M style without cs:info (fails CSL-M schema)",
    # CSL-M. Declares version 1.0 but uses cs:features and strip-periods on cs:name; test input for disambiguation.
    "crates/proc/tests/data/aglc.csl":
        "deliberate test input: CSL-M features and strip-periods on cs:name, plus unknown variable names (fails CSL-M schema)",
    # CSL-M. Illustrative example at repo root, not a complete style; NOT a test input (judgement call).
    "example.csl":
        "illustrative example, not a test input: incomplete info block and unknown variable (fails CSL-M schema)",
}


def run(cmd, cwd=None):
    return subprocess.run(cmd, cwd=cwd, check=True, capture_output=True, text=True)


def git_head(path: Path) -> str:
    return run(["git", "rev-parse", "HEAD"], cwd=path).stdout.strip()


def ensure_checkout(repo_url, commit, entry, override_env, cache_name) -> Path:
    """Return a checkout of repo_url at commit containing entry, cloning it if needed."""
    override = os.environ.get(override_env)
    if override:
        path = Path(override).resolve()
        if git_head(path) != commit:
            sys.exit(f"{override_env} is at {git_head(path)}, expected pinned {commit}")
        return path

    cache_root = Path(os.environ.get("CSL_SCHEMA_CACHE", Path.home() / ".cache" / "citeproc-rs"))
    path = cache_root / f"{cache_name}-{commit[:12]}"
    if path.exists():
        if (path / entry).exists() and git_head(path) == commit:
            return path
        shutil.rmtree(path)
    cache_root.mkdir(parents=True, exist_ok=True)
    run(["git", "clone", "-q", repo_url, str(path)])
    run(["git", "checkout", "-q", "--detach", commit], cwd=path)
    if git_head(path) != commit:
        shutil.rmtree(path)
        sys.exit(f"{repo_url} checkout did not reach {commit}")
    return path


def find_jing() -> Path:
    jar = Path(os.environ.get("JING_JAR", DEFAULT_JING))
    if not jar.exists():
        sys.exit(f"jing jar not found: {jar}")
    return jar


def tracked(*patterns):
    out = run(["git", "ls-files", "--", *patterns], cwd=REPO).stdout.split("\n")
    return sorted(REPO / p for p in out if p)


def is_csl_m(path: Path) -> bool:
    text = path.read_text(encoding="utf-8", errors="replace")
    m = STYLE_VERSION_RE.search(text[:4000])
    version = m.group(1) if m else ""
    return version.startswith("1.1mlz") or bool(FEATURES_RE.search(text))


def validate_one(jar: Path, schema: Path, target: Path):
    """Return (valid, [(line, col, kind, message), ...]) for one file."""
    proc = subprocess.run(
        ["java", "-jar", str(jar), "-c", str(schema), str(target)],
        capture_output=True,
        text=True,
    )
    errors = []
    for line in (proc.stdout + proc.stderr).splitlines():
        if line.startswith("Picked up "):
            continue
        m = DIAG_RE.match(line)
        if m and m.group(4) in ("error", "fatal"):
            errors.append((int(m.group(2)), int(m.group(3)), m.group(4), m.group(5)))
        elif proc.returncode != 0 and not m:
            errors.append((0, 0, "error", line.strip() or "unparsed jing output"))
    valid = proc.returncode == 0 and not errors
    if proc.returncode not in (0, 1):
        errors.append((0, 0, "error", f"jing exited {proc.returncode}"))
        valid = False
    return valid, errors


def validate_files(jar, jobs):
    """jobs: list of (target, schema). Return {target: (valid, errors)}."""
    workers = max(1, os.cpu_count() or 1)
    with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
        futures = {pool.submit(validate_one, jar, schema, target): target for target, schema in jobs}
        return {futures[fut]: fut.result() for fut in concurrent.futures.as_completed(futures)}


def rel(path: Path, base: Path) -> str:
    return str(path.relative_to(base)) if path.is_relative_to(base) else str(path)


def report_repo_group(label, files, results, schemas_used, expected):
    """Print results for a repo group. Return the number of failures."""
    failures = 0
    seen = set()
    print(f"== {label}: {len(files)} files")
    for f in files:
        key = rel(f, REPO)
        seen.add(key)
        valid, errs = results[f]
        route = schemas_used[f]
        tag = f"[{route}]"
        if key in expected:
            if valid:
                print(f"  STALE {tag} {key}: validates now, remove from EXPECTED_INVALID")
                failures += 1
            else:
                print(f"  expected-invalid {tag} {key}: {expected[key]} ({len(errs)} error(s))")
            continue
        if valid:
            print(f"  PASS {tag} {key}")
            continue
        failures += 1
        print(f"  FAIL {tag} {key} ({len(errs)} error(s))")
        for line, col, kind, msg in errs[:MAX_ERRORS_SHOWN]:
            loc = f"{line}:{col}" if line else "-"
            print(f"      {loc} {kind}: {msg}")
        if len(errs) > MAX_ERRORS_SHOWN:
            print(f"      ... {len(errs) - MAX_ERRORS_SHOWN} more")
    for key in sorted(set(expected) - seen):
        print(f"  STALE {key}: not a tracked file, remove from EXPECTED_INVALID")
        failures += 1
    return failures


def normalise(msg: str) -> str:
    """Key an error by its first clause, with quoted names and values collapsed."""
    head = re.split(r"; | must be ", msg, maxsplit=1)[0]
    head = re.sub(r'"[^"]*"', '"…"', head)
    return re.sub(r"\s+", " ", head).strip()


def extract_fixture_styles(out_dir: Path):
    """Write each fixture's embedded CSL to out_dir; return (paths, fixtures without CSL)."""
    paths, empty = [], []
    for txt in sorted(FIXTURE_DIR.glob("*.txt")):
        m = FIXTURE_CSL_RE.search(txt.read_text(encoding="utf-8", errors="replace"))
        if not m:
            empty.append(txt.name)
            continue
        target = out_dir / f"{txt.stem}.csl"
        target.write_text(m.group(1), encoding="utf-8")
        paths.append(target)
    return paths, empty


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--strict-fixtures", action="store_true",
                    help="fail the run if any fixture-embedded style is invalid")
    ap.add_argument("--no-fixtures", action="store_true", help="skip the fixture group")
    args = ap.parse_args()
    started = time.monotonic()

    if shutil.which("java") is None:
        sys.exit("java not found on PATH (needed to run jing)")
    jar = find_jing()
    csl_dir = ensure_checkout(CSL_REPO, CSL_COMMIT, CSL_ENTRY, "CSL_SCHEMA_DIR", "csl-schema")
    mlz_dir = ensure_checkout(MLZ_REPO, MLZ_COMMIT, MLZ_ENTRY, "CSL_MLZ_SCHEMA_DIR", "juris-m-schema")
    schemas = {"csl": csl_dir / CSL_ENTRY, "mlz": mlz_dir / MLZ_ENTRY}
    print(f"schema CSL 1.0.2: {CSL_REPO} v1.0.2 @ {CSL_COMMIT} ({CSL_ENTRY})")
    print(f"schema CSL-M:     {MLZ_REPO} @ {MLZ_COMMIT} ({MLZ_ENTRY})")
    print(f"validator: {jar}")

    styles = tracked("*.csl")
    locales = tracked("*locales-*.xml")
    style_route = {f: ("mlz" if is_csl_m(f) else "csl") for f in styles}
    locale_route = {f: "csl" for f in locales}

    style_results = validate_files(jar, [(f, schemas[style_route[f]]) for f in styles])
    locale_results = validate_files(jar, [(f, schemas[locale_route[f]]) for f in locales])

    failures = 0
    failures += report_repo_group("repo styles", styles, style_results, style_route, EXPECTED_INVALID)
    failures += report_repo_group("repo locales", locales, locale_results, locale_route, {})

    fixture_invalid = []
    fixture_count = 0
    if not args.no_fixtures:
        with tempfile.TemporaryDirectory(prefix="csl-fixture-styles-") as tmp:
            paths, empty = extract_fixture_styles(Path(tmp))
            fixture_count = len(paths)
            routes = {p: ("mlz" if is_csl_m(p) else "csl") for p in paths}
            results = validate_files(jar, [(p, schemas[routes[p]]) for p in paths])
            fixture_invalid = [p for p in paths if not results[p][0]]
            print(f"== fixture-embedded styles (informational unless --strict-fixtures): "
                  f"{len(paths)} files, {len(paths) - len(fixture_invalid)} valid, "
                  f"{len(fixture_invalid)} invalid")
            print(f"  {len(empty)} fixture(s) have no embedded CSL section")
            sig = Counter()
            examples = {}
            for f in fixture_invalid:
                lines = f.read_text(encoding="utf-8", errors="replace").splitlines()
                for line, _, _, msg in results[f][1]:
                    key = normalise(msg)
                    sig[key] += 1
                    if line and len(examples.setdefault(key, [])) < 3:
                        examples[key].append(f"{f.stem}:{line}: {lines[line - 1].strip()[:120]}")
            print("  error types (count of errors, top 15), with examples:")
            for key, n in sig.most_common(15):
                print(f"    {n:5d}  {key}")
                for ex in examples.get(key, []):
                    print(f"             e.g. {ex}")

    styles_mlz = [f for f in styles if style_route[f] == "mlz"]
    print()
    print("SUMMARY")
    print(f"  repo styles:    {len(styles)} total, {len(styles_mlz)} CSL-M")
    print(f"  repo locales:   {len(locales)} total")
    print(f"  expected-invalid allowlist: {len(EXPECTED_INVALID)} entries")
    if not args.no_fixtures:
        print(f"  fixture styles: {fixture_count} total, {len(fixture_invalid)} invalid (informational)")
    if args.strict_fixtures and fixture_invalid:
        failures += len(fixture_invalid)
    print(f"  failures: {failures}")
    print(f"  run time: {time.monotonic() - started:.1f}s")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
