#!/usr/bin/env python3
"""Executable / SMT model of the CSL 1.0.2 "Disambiguation" section.

What this script does
---------------------
1. `--table`   print the spec's given-name expansion ladder for every
               (givenname-disambiguation-rule x primary x form x initialize-with x initialize)
               combination (80 rows).  The Rust test
               `crates/proc/src/disamb/spec_tests.rs::spec_given_name_ladder_exhaustive`
               checks the real `SingleNameDisambIter` against the same table.
2. (default)   Z3 theorems about the model (all must be `unsat`, i.e. valid; witnesses must be `sat`):
     T1  the ladder is a chain of refinements: if two persons are told apart by the family name
         alone (form=short), initials tell them apart too, and full given names too
         (specification: "Each name is progressively transformed until it is disambiguated").
         Witnesses: initials can fail where full names succeed (so the 2nd step is needed), and the
         family name can fail where initials succeed.
     T2  year-suffix letters ("z", "aa", "ab", ..., "az", "ba") are a shortlex-ordered bijection
         N+ -> {a..z}+ for strings up to 4 letters, and `to_bijective_base_26`'s loop
         (`crates/io/src/utils.rs`) unrolled 5 times inverts it.
     T3  cascade monotonicity: each step only ever *adds* information to a cite's rendering
         (initials -> full name, +1 name, +title, +suffix), so two cites that are distinct before a
         step are distinct after it (modelled as: rendering_{k+1} determines rendering_k).
     T4  year-suffix assignment in bibliography order gives pairwise distinct suffixes inside an
         ambiguous group and leaves singletons unsuffixed (so step 4 "is always successful").
3. `--rust`    run the Rust conformance suites:
                 cargo test -p citeproc-proc --lib disamb::names::spec_tests
                 cargo test -p citeproc --lib disamb_spec_tests
4. `--citeproc-js CITEPROC_COMMONJS.js`  differential test of random scenarios (own generator,
               fixed seed) through (a) citeproc-rs (`disamb_spec_tests::replay`) and (b) citeproc-js
               (node), grouped by style options.  Informational unless `--strict`.  The reference
               build used for the report was npm `citeproc@2.4.63` (= citeproc_commonjs.js 1.4.61), the
               build docs/citeproc-js-differences.md measures against.

Exit status is non-zero iff a theorem fails, or (with --rust) a Rust suite fails, or (with
--strict) the differential finds a mismatch.
"""
import argparse
import itertools
import json
import os
import random
import re
import subprocess
import sys
import tempfile

import z3

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

# ---------------------------------------------------------------------------------------------
# spec model: given-name ladder

RULES = ["all-names", "all-names-with-initials", "primary-name", "primary-name-with-initials", "by-cite"]


def spec_ladder(rule, primary, form_short, iw, initialize):
    """Levels a name is progressively rendered at *after* its starting rendering.

    Spec ("Expansion of Individual Names"):
      1. initialize-with set and initialize true:  (a) short -> long gives initials,
         (b) initialize=false gives full given names.
      2. initialize-with not set: short -> long gives full given names.
    Rules: all-names/by-cite: every name; *-with-initials: only step 1(a), and no attempt when
    initialize-with is unset or initialize="false"; primary-*: only the primary name.
    (citeproc-js deviates, deliberately copied by citeproc-rs: *-with-initials does expand then,
    iff the initials of the family name's bearers differ; by-cite without add-names only ever
    expands the first name.  See docs/citeproc-js-differences.md.)
    """
    all_names = rule in ("all-names", "all-names-with-initials", "by-cite")
    with_initials = rule.endswith("with-initials")
    if not (all_names or primary):
        return []
    init_active = iw and initialize
    if with_initials:
        return ["initials"] if (init_active and form_short) else []
    steps = []
    if form_short and init_active:
        steps.append("initials")
    already_full = (not form_short) and (not init_active)
    if not already_full:
        steps.append("full")
    return steps


def table():
    rows = []
    for rule, primary, short, iw, init in itertools.product(RULES, [True, False], [True, False], [False, True], [True, False]):
        rows.append(dict(rule=rule, primary=primary, form="short" if short else "long",
                         initialize_with=iw, initialize=init,
                         steps=spec_ladder(rule, primary, short, iw, init)))
    return rows


# ---------------------------------------------------------------------------------------------
# Z3 theorems

failures = []


def prove(name, solver, expect):
    r = solver.check()
    ok = str(r) == expect
    print(f"  [{'ok' if ok else 'FAIL'}] {name}: {r} (expected {expect})")
    if not ok:
        failures.append(name)


def t1_ladder_refinement():
    print("T1 ladder is a chain of refinements")
    fam = [z3.Int(f"fam{i}") for i in range(2)]
    g1 = [z3.Int(f"g1_{i}") for i in range(2)]
    g2 = [z3.Int(f"g2_{i}") for i in range(2)]  # -1 = no second given name

    def dom(s):
        for i in range(2):
            s.add(fam[i] >= 0, fam[i] < 3, g1[i] >= 0, g1[i] < 6, g2[i] >= -1, g2[i] < 6)

    def short(i):
        return fam[i]

    def ini(i):  # initial of a word w is w mod 3 (several words share an initial); -1 stays -1
        return (g1[i] % 3, z3.If(g2[i] < 0, -1, g2[i] % 3))

    def initials_eq():
        a, b = ini(0), ini(1)
        return z3.And(fam[0] == fam[1], a[0] == b[0], a[1] == b[1])

    def full_eq():
        return z3.And(fam[0] == fam[1], g1[0] == g1[1], g2[0] == g2[1])

    s = z3.Solver(); dom(s)
    s.add(full_eq(), z3.Not(initials_eq()))
    prove("full-name equal  => initials equal", s, "unsat")
    s = z3.Solver(); dom(s)
    s.add(initials_eq(), short(0) != short(1))
    prove("initials equal   => family equal", s, "unsat")
    s = z3.Solver(); dom(s)
    s.add(initials_eq(), z3.Not(full_eq()))
    prove("witness: initials may fail where full names succeed (step 1b needed)", s, "sat")
    s = z3.Solver(); dom(s)
    s.add(short(0) == short(1), z3.Not(initials_eq()))
    prove("witness: family may fail where initials succeed (step 1a needed)", s, "sat")


def bij_value(digits):
    n = 0
    for d in digits:
        n = n * 26 + d
    return n


def t2_year_suffix_letters():
    print("T2 year-suffix letters: shortlex bijection N+ -> {a..z}+ (<= 4 letters)")
    L = 4
    # strings of exactly length k, digits 1..26 (a=1 ... z=26)
    def string(prefix, k):
        ds = [z3.Int(f"{prefix}{i}") for i in range(k)]
        return ds, [z3.And(d >= 1, d <= 26) for d in ds]

    for k1 in range(1, L + 1):
        for k2 in range(k1, L + 1):
            a, ca = string("a", k1)
            b, cb = string("b", k2)
            na, nb = bij_value(a), bij_value(b)
            s = z3.Solver(); s.add(*ca, *cb)
            if k1 == k2:
                # same length: equal value <=> equal digits; and numeric order == lexicographic order
                s.add(na == nb, z3.Or(*[x != y for x, y in zip(a, b)]))
                prove(f"injective on length {k1}", s, "unsat")
                lex_lt = z3.Or(*[z3.And(*[a[j] == b[j] for j in range(i)], a[i] < b[i]) for i in range(k1)])
                s = z3.Solver(); s.add(*ca, *cb)
                s.add(z3.Not((na < nb) == lex_lt))
                prove(f"order = lexicographic on length {k1}", s, "unsat")
            else:
                # shorter strings come first, and values never collide across lengths
                s.add(na >= nb)
                prove(f"length {k1} < length {k2} numerically", s, "unsat")
    # contiguity: lengths 1..k cover exactly 1..S_k (no gaps) => "z" is followed by "aa"
    for k in range(1, L + 1):
        a, ca = string("c", k)
        lo = sum(26 ** i for i in range(1, k))  # values of shorter strings: 1..lo
        s = z3.Solver(); s.add(*ca)
        s.add(z3.Or(bij_value(a) < lo + 1, bij_value(a) > lo + 26 ** k))
        prove(f"length {k} occupies exactly {lo + 1}..{lo + 26 ** k}", s, "unsat")
    # Rust: while n>0 { n-=1; push (n%26); n/=26 }  (most significant digit last pushed -> insert(0))
    n = z3.Int("n")
    cur = n
    digits = []  # least significant first
    conds = []
    for _ in range(5):
        pos = cur > 0
        d = z3.If(pos, (cur - 1) % 26 + 1, 0)
        nxt = z3.If(pos, (cur - 1) / 26, 0)
        digits.append((pos, d))
        cur = nxt
    value = 0
    mult = 1
    for pos, d in digits:
        value = value + d * mult
        mult = z3.If(pos, mult * 26, mult)
    s = z3.Solver()
    s.add(n >= 1, n <= 26 + 26 ** 2 + 26 ** 3 + 26 ** 4 + 26 ** 5)
    s.add(value != n)
    prove("to_bijective_base_26 inverts the digit expansion for n <= 26+..+26^5", s, "unsat")


def t3_cascade_monotone():
    print("T3 cascade steps only add information")
    # rendering after step k is a record whose first components are the rendering after step k-1;
    # an ambiguity check compares whole records, so equality after k+1 implies equality after k.
    S = z3.IntSort()
    names_lvl = [z3.Int(f"nl{i}") for i in range(2)]   # 0 short / 1 initials / 2 full
    names_cnt = [z3.Int(f"nc{i}") for i in range(2)]   # number of names shown
    title = [z3.Int(f"t{i}") for i in range(2)]        # title text shown by disambiguate="true" (0 = none)
    suffix = [z3.Int(f"s{i}") for i in range(2)]       # year suffix (0 = none)
    steps = [
        ("expand names", lambda i: (names_lvl[i],)),
        ("+ names", lambda i: (names_lvl[i], names_cnt[i])),
        ("+ disambiguate=true", lambda i: (names_lvl[i], names_cnt[i], title[i])),
        ("+ year-suffix", lambda i: (names_lvl[i], names_cnt[i], title[i], suffix[i])),
    ]
    for (n1, r1), (n2, r2) in zip(steps, steps[1:]):
        s = z3.Solver()
        eq2 = z3.And(*[a == b for a, b in zip(r2(0), r2(1))])
        eq1 = z3.And(*[a == b for a, b in zip(r1(0), r1(1))])
        # distinct before => distinct after  <=>  not(eq2 and not eq1)... i.e. eq after => eq before
        s.add(eq2, z3.Not(eq1))
        prove(f"distinct after '{n1}' stays distinct after '{n2}'", s, "unsat")


def t4_year_suffix_assignment():
    print("T4 year-suffix assignment")
    n = 4
    bib_rank = [z3.Int(f"rank{i}") for i in range(n)]
    group = [z3.Int(f"grp{i}") for i in range(n)]  # equal group id == identical cite text
    s = z3.Solver()
    s.add(z3.Distinct(*bib_rank))
    # suffix(i) = 1 + number of group members with smaller bibliography rank, 0 if group is a singleton
    def size(i):
        return z3.Sum([z3.If(group[j] == group[i], 1, 0) for j in range(n)])

    def suf(i):
        below = z3.Sum([z3.If(z3.And(group[j] == group[i], bib_rank[j] < bib_rank[i]), 1, 0) for j in range(n)])
        return z3.If(size(i) == 1, 0, below + 1)

    i, j = 0, 1
    s.add(group[i] == group[j])
    s.add(suf(i) == suf(j))
    prove("identical cites get different suffixes", s, "unsat")
    s = z3.Solver()
    s.add(z3.Distinct(*bib_rank))
    s.add(size(0) > 1, suf(0) < 1)
    prove("every cite in an ambiguous group gets a suffix >= 1 ('a')", s, "unsat")
    s = z3.Solver()
    s.add(z3.Distinct(*bib_rank))
    s.add(size(0) > 1, suf(0) == 1, z3.Or(*[z3.And(group[j] == group[0], bib_rank[j] < bib_rank[0]) for j in range(1, n)]))
    prove("the first cite in bibliography order gets 'a'", s, "unsat")


# ---------------------------------------------------------------------------------------------
# Rust suites

def run_rust():
    ok = True
    for args in (["cargo", "test", "-p", "citeproc-proc", "--lib", "disamb::names::spec_tests"],
                 ["cargo", "test", "-p", "citeproc", "--lib", "disamb_spec_tests"]):
        print("$", " ".join(args))
        r = subprocess.run(args, cwd=REPO)
        ok &= r.returncode == 0
    return ok


# ---------------------------------------------------------------------------------------------
# differential test against citeproc-js

GIVENS = ["John", "Jane", "Jack", "Mary", "John Paul", "Jim Peter"]


def make_style(c):
    cit = ""
    if c["add_names"]:
        cit += ' disambiguate-add-names="true"'
    if c["add_given"]:
        cit += ' disambiguate-add-givenname="true"'
    if c["rule"]:
        cit += f' givenname-disambiguation-rule="{c["rule"]}"'
    if c["ys"]:
        cit += ' disambiguate-add-year-suffix="true"'
    if c["et"]:
        cit += f' et-al-min="{c["et"]}" et-al-use-first="1"'
    name = f'<name form="{c["form"]}" delimiter=", "'
    if c["iw"]:
        name += ' initialize-with="."'
    if not c["init"]:
        name += ' initialize="false"'
    name += "/>"
    return ('<?xml version="1.0" encoding="utf-8"?><style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" '
            'version="1.0"><info><title>t</title><id>t</id><updated>2020-01-01T00:00:00+00:00</updated></info>'
            f'<citation{cit}><layout delimiter="; "><group delimiter=" "><names variable="author">{name}</names>'
            '<date variable="issued"><date-part name="year"/></date></group></layout></citation>'
            '<bibliography><sort><key variable="title"/></sort><layout><text variable="title"/></layout></bibliography></style>')


def gen_cases(n, seed):
    rnd = random.Random(seed)
    cases = []
    for _ in range(n):
        cfg = dict(add_names=rnd.random() < .5, add_given=rnd.random() < .6,
                   rule=rnd.choice([None] + RULES), ys=rnd.random() < .5,
                   et=rnd.choice([0, 0, 2, 3]), form=rnd.choice(["short", "long"]),
                   iw=rnd.random() < .7, init=rnd.random() < .75)
        titles = list("abcdefgh"); rnd.shuffle(titles)
        items = []
        for i in range(rnd.randint(2, 5)):
            authors = [{"family": rnd.choice(["Doe", "Roe"]), "given": rnd.choice(GIVENS)} for _ in range(rnd.randint(1, 3))]
            items.append({"id": f"i{i}", "type": "article-journal", "title": f"Title {titles[i]}", "author": authors,
                          "issued": {"date-parts": [[2000 + rnd.randint(0, 1)]]}})
        cases.append({"cfg": cfg, "style": make_style(cfg), "items": items})
    return cases


def category(cfg):
    keys = []
    if cfg["add_names"]:
        keys.append("add-names")
    if cfg["add_given"]:
        keys.append("add-givenname/" + (cfg["rule"] or "by-cite(default)"))
    if cfg["form"] == "short":
        keys.append("form=short")
    if not cfg["iw"]:
        keys.append("no-initialize-with")
    if not cfg["init"]:
        keys.append("initialize=false")
    return " ".join(keys) or "(no names options)"


def differential(js_path, n, strict):
    node = subprocess.run(["which", "node"], capture_output=True, text=True).stdout.strip()
    if not node:
        print("node not found; skipping differential test")
        return True
    cases = gen_cases(n, 20240601)
    with tempfile.TemporaryDirectory() as d:
        inp, rs_out, js_script = (os.path.join(d, x) for x in ("in.jsonl", "rs.jsonl", "js.js"))
        with open(inp, "w") as f:
            for c in cases:
                f.write(json.dumps({"style": c["style"], "items": c["items"]}) + "\n")
        env = dict(os.environ, DISAMB_SPEC_REPLAY=inp, DISAMB_SPEC_REPLAY_OUT=rs_out)
        r = subprocess.run(["cargo", "test", "-p", "citeproc", "--lib", "disamb_spec_tests::replay", "--", "--ignored"],
                           cwd=REPO, env=env, capture_output=True, text=True)
        if r.returncode != 0:
            print(r.stdout[-2000:], r.stderr[-2000:])
            return False
        locale = os.path.join(REPO, "crates/locales/data/locales-en-US.xml")
        with open(js_script, "w") as f:
            f.write(f"""const CSL=require({json.dumps(os.path.abspath(js_path))});const fs=require('fs');
const loc=fs.readFileSync({json.dumps(locale)},'utf8');
for(const l of fs.readFileSync({json.dumps(inp)},'utf8').split('\\n').filter(Boolean)){{const c=JSON.parse(l);const lib={{}};
for(const i of c.items)lib[i.id]=i;let got;try{{const e=new CSL.Engine({{retrieveLocale:()=>loc,retrieveItem:id=>lib[id]}},c.style,'en-US',true);
e.setOutputFormat('text');e.updateItems(c.items.map(i=>i.id));
const r=e.processCitationCluster({{citationID:'c0',citationItems:c.items.map(i=>({{id:i.id}})),properties:{{noteIndex:0}}}},[],[]);
got=r[1][0][1].split('; ');}}catch(x){{got='ERR '+x}}console.log(JSON.stringify({{js:got}}));}}
""")
        js = [json.loads(l)["js"] for l in subprocess.run([node, js_script], capture_output=True, text=True).stdout.splitlines()]
        rs = [json.loads(l)["rs"] for l in open(rs_out)]
    diffs = {}
    for c, a, b in zip(cases, rs, js):
        if a != b:
            diffs.setdefault(category(c["cfg"]), []).append((c, a, b))
    total = sum(len(v) for v in diffs.values())
    print(f"differential: {len(cases)} scenarios, {total} citeproc-rs != citeproc-js")
    for k, v in sorted(diffs.items(), key=lambda kv: -len(kv[1])):
        c, a, b = v[0]
        print(f"  {len(v):4d}  {k}\n        e.g. rs={a}\n             js={b}")
    return not (strict and total)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--table", action="store_true")
    ap.add_argument("--rust", action="store_true", help="also run the Rust conformance suites")
    ap.add_argument("--citeproc-js", metavar="PATH", help="citeproc_commonjs.js for the differential test")
    ap.add_argument("--cases", type=int, default=400)
    ap.add_argument("--strict", action="store_true")
    a = ap.parse_args()
    if a.table:
        for row in table():
            print(json.dumps(row))
        return 0
    t1_ladder_refinement(); t2_year_suffix_letters(); t3_cascade_monotone(); t4_year_suffix_assignment()
    ok = not failures
    if a.rust:
        ok &= run_rust()
    if a.citeproc_js:
        ok &= differential(a.citeproc_js, a.cases, a.strict)
    print("ALL THEOREMS VALID" if not failures else f"FAILED: {failures}")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
