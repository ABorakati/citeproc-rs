#!/usr/bin/env python3
"""Formal check of FreeCond's position/locator rules (crates/proc/src/disamb/free.rs)
against a ground-truth model of CSL cite positions.

GROUND TRUTH (what a cite *is*):
  facts  first        first cite of the item
         adj          ibid-eligible: immediately preceding cite (same citation) or the sole cite of the
                      previous citation is the same item  (CSL 1.0.2 `position`, a)/b))
         pl / cl      preceding cite / current cite has a locator
         same         both have a locator and it is identical
         near         distance (in notes) to the last cite of this item <= near-note-distance
         lt           locator type of the current cite (one of 16 modelled types, or "other"), only if cl
  derived position (citeproc-js src/api_cite.js:601-633, CSL 1.0.2 spec `position`):
         first | subsequent | ibid | ibid-with-locator
  tests  (citeproc-js src/attributes.js:122-180, POSITION_MAP in src/load.js:594-606):
         first            pos == first
         subsequent       pos >= subsequent
         ibid             pos >= ibid
         ibid-with-locator pos == ibid-with-locator
         near-note        pos >= subsequent AND near            (attributes.js:127-132)
         far-note (JS)    pos == subsequent EXACTLY AND NOT near (attributes.js:133-138)
                          => an ibid cite is never far-note.  The repo follows this: Position::matches
                          has no (Ibid*, FarNote) arm and db.rs assigns Ibid (not FarNote) to a far ibid.
         far-note (doc)   CSL-M docs: "true if the cite is more than near-note-distance from the last
                          preceding reference to the item" -> pos >= subsequent AND NOT near. Informational.

The script then asks, for the CODE's tables (parsed from free.rs, so drift is caught):
  a. soundness   every combination is_incompatible() rejects is infeasible       (Z3 + enumeration)
  b. completeness (report only) infeasible combinations is_incompatible() accepts (enumeration)
  c. every imply() rule is valid under the model                                   (Z3 + enumeration)
  d. Position::from(FreeCond) (ref_context.rs) gives a Position whose Position::matches() agrees
     with every position literal the FreeCond specifies
  e. Position::matches() (csl/src/style/mod.rs) agrees with the JS model for every Position that
     db.rs cite_positions() can assign.

Default mode: informational "[current]" report of the code as it is, then PASS/FAIL gating on the
FIXED tables (current tables with the recommended patch FIX_* below applied; the patch is idempotent so
this script keeps passing once free.rs has been fixed).  `--current` gates on the code as it is.
"""

from __future__ import annotations

import itertools
import re
import sys
from pathlib import Path

try:
    import z3  # type: ignore
except Exception:  # pragma: no cover
    z3 = None

ROOT = Path(__file__).resolve().parent.parent
FREE_RS = Path(sys.argv[sys.argv.index("--free-rs") + 1]) if "--free-rs" in sys.argv else ROOT / "crates/proc/src/disamb/free.rs"
REFCTX_RS = Path(sys.argv[sys.argv.index("--ref-context-rs") + 1]) if "--ref-context-rs" in sys.argv else ROOT / "crates/proc/src/disamb/ref_context.rs"
STYLE_RS = ROOT / "crates/csl/src/style/mod.rs"

# ----------------------------------------------------------------------------------------------
# RECOMMENDED PATCH to free.rs (applied to the parsed tables to form the "fixed" tables).
# ----------------------------------------------------------------------------------------------
# INCOMPAT entries to delete: feasible combinations (see report):
#   IBID|NEAR_NOTE, IBID_WITH_LOCATOR|NEAR_NOTE : an ordinary ibid is near-note (same note / prev note
#     with near-note-distance >= 1).  Only IBID|FAR_NOTE-style combos are infeasible (JS model).
#   IBID|IBID_WITH_LOCATOR_FALSE|LOCATOR : "ibid, p. 5" after "ibid p. 5" (same locator) is ibid,
#     NOT ibid-with-locator, while having a locator (spec: "if the current cite has the same locator,
#     the position of the current cite is 'ibid'").
FIX_REMOVE_INCOMPAT = [
    {"IBID", "NEAR_NOTE"},
    {"IBID_WITH_LOCATOR", "NEAR_NOTE"},
    {"IBID", "IBID_WITH_LOCATOR_FALSE", "LOCATOR"},
]
# completeness: near-note and far-note are mutually exclusive (far = NOT near) -- sound, cheap, safe.
FIX_ADD_INCOMPAT: list[set[str]] = [{"NEAR_NOTE", "FAR_NOTE"}]
# imply(): optional extra *valid* rule (ibid-with-locator needs a current locator).
FIX_ADD_IMPLY = [("IBID_WITH_LOCATOR", ["LOCATOR"])]
# Position::from(FreeCond) must keep the NEAR_NOTE bit once IBID*|NEAR_NOTE is allowed.
# Ordered; first match wins.  (names that must ALL be present) -> Position
FIX_FROM = [
    (["IBID_WITH_LOCATOR", "NEAR_NOTE"], "IbidWithLocatorNear"),
    (["IBID_WITH_LOCATOR"], "IbidWithLocator"),
    (["IBID", "NEAR_NOTE"], "IbidNear"),
    (["IBID"], "Ibid"),
    (["NEAR_NOTE"], "NearNote"),
    (["FAR_NOTE"], "FarNote"),
    (["SUBSEQUENT"], "Subsequent"),
    (["FIRST_FALSE"], "Subsequent"),
]

LT_NAMES = ["BOOK", "CHAPTER", "COLUMN", "FIGURE", "FOLIO", "ISSUE", "LINE", "NOTE", "OPUS",
            "PAGE", "PARAGRAPH", "PART", "SECTION", "SUBVERBO", "VERSE", "VOLUME"]

# ----------------------------------------------------------------------------------------------
# Parsing free.rs
# ----------------------------------------------------------------------------------------------


def strip_comments(src: str) -> str:
    return re.sub(r"//[^\n]*", "", src)


def rust_int(expr: str, env: dict[str, int]) -> int:
    e = re.sub(r"(?<=[0-9A-Fa-f])_(?=[0-9A-Fa-f])", "", expr.replace("!", "~")).replace("u64::MAX", str(2**64 - 1))
    e = re.sub(r"(\d)u64", r"\1", e)
    return eval(e, {"__builtins__": {}}, env) & (2**64 - 1)


class Code:
    def __init__(self, free_src: str):
        src = strip_comments(free_src)
        self.src = src
        self.bit: dict[str, int] = {}
        for m in re.finditer(r"pub const (\w+): Self = Self\(([^;]*?)\);", src):
            self.bit[m.group(1)] = rust_int(m.group(2), {})
        self.all_bits = 0
        for n, v in self.bit.items():
            self.all_bits |= v
        # masks (LT_BITS may or may not exist)
        env: dict[str, int] = {}
        m = re.search(r"const LT_BITS: u64 = ([^;]*);", src)
        if m:
            env["LT_BITS"] = rust_int(m.group(1), env)
        masks = {}
        for name in ("LT_MASK_TRUE", "LT_MASK_FALSE", "FC_MASK_TRUE", "FC_MASK_FALSE"):
            m = re.search(rf"const {name}: FreeCond =\s*FreeCond::from_bits_truncate\((.*?)\);", src, re.S)
            assert m, f"cannot parse {name}"
            masks[name] = rust_int(m.group(1), env) & self.all_bits
        self.__dict__.update(masks)
        # INCOMPAT
        m = re.search(r"const INCOMPAT: &\[FreeCond\] = &\[(.*?)\n        \];", src, re.S)
        assert m, "cannot parse INCOMPAT"
        self.incompat: list[frozenset[str]] = []
        for piece in m.group(1).split(","):
            names = re.findall(r"FreeCond::(\w+)", piece)
            if names:
                self.incompat.append(frozenset(names))
        # is_incompatible body structure we model by hand: verify the text still has these rules
        body = re.search(r"pub fn is_incompatible\(self\) -> bool \{(.*?)\n    \}\n", src, re.S).group(1)
        self.body_ok = {
            "pair rule": "self.intersects(self.invert())" in body,
            "LT_true & LOCATOR_FALSE": "self.intersects(LT_MASK_TRUE) && self.contains(FreeCond::LOCATOR_FALSE)" in body,
            "LT one-hot": "(self & LT_MASK_TRUE).bits().count_ones() > 1" in body,
            "INCOMPAT loop": "self.contains(x)" in body,
        }
        # imply
        im = re.search(r"fn imply\(mut self\) -> Self \{(.*?)\n    \}\n", src, re.S).group(1)
        self.imply_loop_live = bool(re.search(r"\bloop\s*\{", im)) and "break" in im
        self.imply_dead_loop = bool(re.search(r"let prev = self;\s*while self != prev", im))
        self.imply_rules: list[tuple[str, list[str]]] = []  # (antecedent bit name | "LT_ANY", consequents)
        for m in re.finditer(r"if self & FreeCond::(\w+) != FreeCond::empty\(\) \{(.*?)\n            \}", im, re.S):
            cons = re.findall(r"FreeCond::(\w+)", m.group(2))
            self.imply_rules.append((m.group(1), cons))
        for m in re.finditer(r"if self\.intersects\(LT_MASK_TRUE\) \{(.*?)\}", im, re.S):
            self.imply_rules.append(("LT_ANY", re.findall(r"FreeCond::(\w+)", m.group(1))))


def parse_from_chain(refctx_src: str):
    src = strip_comments(refctx_src)
    m = re.search(r"impl From<FreeCond> for Position \{(.*?)\n\}\n", src, re.S)
    chain = []
    for cm in re.finditer(r"(?:if|else if) ([^{]*?)\{\s*Position::(\w+)\s*\}", m.group(1), re.S):
        clauses = cm.group(1).split("||")
        for c in clauses:
            names = re.findall(r"FreeCond::(\w+)", c)
            chain.append((names, cm.group(2)))
    return chain


def parse_matches(style_src: str):
    src = strip_comments(style_src)
    m = re.search(r"pub fn matches\(self, in_cond: Self\) -> bool \{(.*?)\n    \}\n", src, re.S).group(1)
    arms = set()
    for am in re.finditer(r"\((\w+), (\w+)\) => true", m):
        arms.add((am.group(1), am.group(2)))
    return arms


# ----------------------------------------------------------------------------------------------
# Ground-truth model
# ----------------------------------------------------------------------------------------------
TESTS = ["FIRST", "SUBSEQUENT", "IBID", "IBID_WITH_LOCATOR", "NEAR_NOTE", "FAR_NOTE", "LOCATOR"]


class PyOps:
    And = staticmethod(lambda *a: all(a))
    Or = staticmethod(lambda *a: any(a))
    Not = staticmethod(lambda a: not a)


class Z3Ops:
    And = staticmethod(lambda *a: z3.And(*a))
    Or = staticmethod(lambda *a: z3.Or(*a))
    Not = staticmethod(lambda a: z3.Not(a))


def truths(f: dict, ops, far_variant: str) -> dict:
    """f: first, adj, pl, cl, same, near, lt{name: bool}.  Returns truth of each test/LT/free literal."""
    A, O, N = ops.And, ops.Or, ops.Not
    first, adj, pl, cl, same, near = (f[k] for k in ("first", "adj", "pl", "cl", "same", "near"))
    ibidwl = A(adj, O(A(N(pl), cl), A(pl, cl, N(same))))
    ibid_only = A(adj, O(A(N(pl), N(cl)), A(pl, cl, same)))
    notfirst = N(first)
    sub_only = A(notfirst, N(ibidwl), N(ibid_only))
    t = {
        "FIRST": first,
        "SUBSEQUENT": notfirst,
        "IBID": O(ibidwl, ibid_only),
        "IBID_WITH_LOCATOR": ibidwl,
        "NEAR_NOTE": A(notfirst, near),
        "FAR_NOTE": A(sub_only, N(near)) if far_variant == "js" else A(notfirst, N(near)),
        "LOCATOR": cl,
    }
    for n in LT_NAMES:
        t["LT_" + n] = f["lt"][n]
    t["YEAR_SUFFIX"] = f["ys"]
    t["DISAMBIGUATE"] = f["dis"]
    return t


def py_worlds(far_variant: str):
    """All concrete worlds: dict test-name -> bool (deduplicated)."""
    seen = {}
    bools = (False, True)
    for first, adj, pl, cl, same, near, ys, dis in itertools.product(bools, repeat=8):
        if first and (adj or near or pl or same):
            continue
        if not adj and (pl or same):
            continue
        if same and not (pl and cl):
            continue
        lts = [None] + LT_NAMES if cl else [None]  # None == "other / unmodelled locator type"
        for lt in lts:
            if lt is not None and not cl:
                continue
            f = dict(first=first, adj=adj, pl=pl, cl=cl, same=same, near=near, ys=ys, dis=dis,
                     lt={n: (n == lt) for n in LT_NAMES})
            t = truths(f, PyOps, far_variant)
            seen[tuple(sorted(t.items()))] = t
    return list(seen.values())


def z3_world(far_variant: str):
    B = z3.Bool
    f = dict(first=B("first"), adj=B("adj"), pl=B("pl"), cl=B("cl"), same=B("same"), near=B("near"),
             ys=B("ys"), dis=B("dis"), lt={n: B("lt_" + n) for n in LT_NAMES})
    cons = [
        z3.Implies(f["first"], z3.And(z3.Not(f["adj"]), z3.Not(f["near"]), z3.Not(f["pl"]), z3.Not(f["same"]))),
        z3.Implies(z3.Not(f["adj"]), z3.And(z3.Not(f["pl"]), z3.Not(f["same"]))),
        z3.Implies(f["same"], z3.And(f["pl"], f["cl"])),
        z3.AtMost(*f["lt"].values(), 1),
    ] + [z3.Implies(v, f["cl"]) for v in f["lt"].values()]
    return f, cons, truths(f, Z3Ops, far_variant)


# ----------------------------------------------------------------------------------------------
# Tables -> semantics
# ----------------------------------------------------------------------------------------------


def lit(name: str):
    """bit name -> (test name, polarity)."""
    if name.endswith("_FALSE"):
        return name[:-6], False
    return name, True


class Tables:
    def __init__(self, code: Code, incompat, imply_rules, lt_true: int, lt_false: int, label: str):
        self.code, self.incompat, self.imply_rules, self.label = code, incompat, imply_rules, label
        self.lt_true, self.lt_false = lt_true, lt_false
        self._em = [sum(code.bit[n] for n in e) for e in incompat]
        self.mask = {n: v for n, v in code.bit.items()}

    def m(self, names) -> int:
        r = 0
        for n in names:
            r |= self.mask[n]
        return r

    def invert(self, x: int) -> int:
        c = self.code
        return (((x & c.FC_MASK_TRUE) << 1) | ((x & c.FC_MASK_FALSE) >> 1)) & c.all_bits

    def is_incompatible(self, x: int) -> bool:
        if x & self.invert(x):
            return True
        if (x & self.lt_true) and (x & self.mask["LOCATOR_FALSE"]):
            return True
        if bin(x & self.lt_true).count("1") > 1:
            return True
        return any((x & em) == em for em in self._em)

    def lt_true_names(self):
        return [n for n, v in self.mask.items() if v & self.lt_true and not n.endswith("_FALSE")]


def make_tables(code: Code, fixed: bool) -> Tables:
    incompat = list(code.incompat)
    imply_rules = list(code.imply_rules)
    lt_true, lt_false = code.LT_MASK_TRUE, code.LT_MASK_FALSE
    if fixed:
        incompat = [e for e in incompat if e not in [frozenset(r) for r in FIX_REMOVE_INCOMPAT]]
        for e in FIX_ADD_INCOMPAT:
            if frozenset(e) not in incompat:
                incompat.append(frozenset(e))
        for a, cons in FIX_ADD_IMPLY:
            if not any(x[0] == a and set(cons) <= set(x[1]) for x in imply_rules):
                imply_rules.append((a, cons))
        # bits 16..=47 only (DISAMBIGUATE must not be a locator-type bit)
        lt_bits = ((1 << 48) - 1) & ~((1 << 16) - 1)
        lt_true &= lt_bits
        lt_false &= lt_bits
    return Tables(code, incompat, imply_rules, lt_true, lt_false, "fixed" if fixed else "current")


def imply_closure(T: Tables, x: int) -> int:
    """Closure semantics (assumes imply() has a live fixpoint loop)."""
    while True:
        prev = x
        for ante, cons in T.imply_rules:
            if ante == "LT_ANY":
                fire = bool(x & T.lt_true)
            else:
                fire = bool(x & T.mask[ante])
            if fire:
                for c in cons:
                    x |= T.mask[c]
        if x == prev:
            return x


# ----------------------------------------------------------------------------------------------
# Reduced bit domain for exhaustive enumeration
# ----------------------------------------------------------------------------------------------
REDUCED = ["FIRST", "SUBSEQUENT", "IBID", "IBID_WITH_LOCATOR", "NEAR_NOTE", "FAR_NOTE", "LOCATOR",
           "LT_BOOK", "LT_PAGE", "DISAMBIGUATE"]


def world_lits(T: Tables, w: dict) -> int:
    x = 0
    for n in REDUCED:
        x |= T.mask[n] if w[n] else T.mask[n + "_FALSE"]
    return x


def consistent_masks(T: Tables, worlds):
    cons = set()
    for w in worlds:
        full = world_lits(T, w)
        bits = [b for b in (1 << i for i in range(64)) if full & b]
        sub = full
        while True:
            cons.add(sub)
            if sub == 0:
                break
            sub = (sub - 1) & full
    return cons


def reduced_universe(T: Tables):
    bits = []
    for n in REDUCED:
        bits += [T.mask[n], T.mask[n + "_FALSE"]]
    out = []
    for sel in range(1 << len(bits)):
        x = 0
        for i, b in enumerate(bits):
            if sel >> i & 1:
                x |= b
        out.append(x)
    return out, bits


def names_of(T: Tables, x: int) -> str:
    ns = sorted((n for n, v in T.mask.items() if x & v and v & (v - 1) == 0), key=lambda n: T.mask[n])
    return " | ".join(ns) or "(empty)"


# ----------------------------------------------------------------------------------------------
# Checks
# ----------------------------------------------------------------------------------------------


def check_soundness_enum(T: Tables, worlds, cons, universe, bits):
    rejected = [x for x in universe if x in cons and T.is_incompatible(x)]
    rs = set(rejected)
    minimal = [x for x in rejected if not any((x & ~b) in rs for b in bits if x & b)]
    return minimal


def check_completeness_enum(T: Tables, cons, universe, bits):
    accepted_bad = [x for x in universe if x not in cons and not T.is_incompatible(x)]
    s = set(accepted_bad)
    return [x for x in accepted_bad if not any((x & ~b) in s for b in bits if x & b)]


def z3_incompat_term(T: Tables, S: dict):
    """S: bit-name -> z3 Bool ('this bit is set in the combination')."""
    O, A, N = z3.Or, z3.And, z3.Not
    terms = []
    all_names = list(T.mask)
    for n in all_names:  # pair rule
        if not n.endswith("_FALSE") and n + "_FALSE" in T.mask:
            terms.append(A(S[n], S[n + "_FALSE"]))
    lt_t = [S[n] for n in T.lt_true_names()]
    if lt_t:
        terms.append(A(O(*lt_t), S["LOCATOR_FALSE"]))
        for a, b in itertools.combinations(lt_t, 2):
            terms.append(A(a, b))
    for e in T.incompat:
        terms.append(A(*[S[n] for n in e]))
    return O(*terms)


def z3_soundness(T: Tables, far_variant: str):
    f, wcons, tr = z3_world(far_variant)
    S = {n: z3.Bool("set_" + n) for n in T.mask}
    s = z3.Solver()
    s.add(wcons)
    for n in T.mask:
        t, pol = lit(n)
        truth = tr[t]
        s.add(z3.Implies(S[n], truth if pol else z3.Not(truth)))
    s.add(z3_incompat_term(T, S))
    r = s.check()
    if r == z3.sat:
        mdl = s.model()
        x = 0
        for n in T.mask:
            if z3.is_true(mdl.eval(S[n], model_completion=True)):
                x |= T.mask[n]
        # greedily minimise
        for n in sorted(T.mask, key=lambda n: -T.mask[n]):
            if x & T.mask[n] and T.is_incompatible(x & ~T.mask[n]):
                x &= ~T.mask[n]
        # minimise by dropping any bit while still rejected
        changed = True
        while changed:
            changed = False
            for n in T.mask:
                if x & T.mask[n] and T.is_incompatible(x & ~T.mask[n]):
                    x &= ~T.mask[n]
                    changed = True
        return "sat", x
    return str(r), None


def rule_valid_z3(ante: str, cons: list[str], far_variant: str, T: Tables):
    """Is (ante true) -> (each cons literal true) valid?  Returns None if valid else offending cons."""
    f, wcons, tr = z3_world(far_variant)
    bad = []
    for c in cons:
        s = z3.Solver()
        s.add(wcons)
        ta, pa = lit(ante)
        tc, pc = lit(c)
        a = tr[ta] if pa else z3.Not(tr[ta])
        cc = tr[tc] if pc else z3.Not(tr[tc])
        s.add(a, z3.Not(cc))
        if s.check() == z3.sat:
            bad.append(c)
    return bad


def rule_valid_enum(ante: str, cons: list[str], worlds):
    bad = set()
    ta, pa = lit(ante)
    for w in worlds:
        if w[ta] == pa:
            for c in cons:
                tc, pc = lit(c)
                if w[tc] != pc:
                    bad.add(c)
    return sorted(bad)


def expand_rules(T: Tables):
    """-> list of (ante bit, [consequent bits]) with LT_ANY expanded to each LT_x bit."""
    out = []
    lt_names = T.lt_true_names()
    for ante, cons in T.imply_rules:
        if ante == "LT_ANY":
            for n in lt_names:
                out.append((n, cons))
        else:
            out.append((ante, cons))
    return out


# --- Position::from / matches ---------------------------------------------------------------

POS_COND = {  # which Position the Position::matches(self, in_cond) condition names
    "FIRST": "First", "SUBSEQUENT": "Subsequent", "IBID": "Ibid", "IBID_WITH_LOCATOR": "IbidWithLocator",
    "NEAR_NOTE": "NearNote", "FAR_NOTE": "FarNote",
}


def position_from(chain, x: int, mask: dict[str, int]) -> str:
    for names, pos in chain:
        if all(x & mask[n] for n in names):
            return pos
    return "First"


def matches(arms, p: str, c: str) -> bool:
    return p == c or (p, c) in arms


def check_from(T: Tables, chain, arms, worlds, label_far: str):
    """For every combination consistent with some world, every specified position literal must evaluate
    (via Position::matches(Position::from(fc), cond)) to the literal's polarity."""
    cons = consistent_masks(T, worlds)
    bad = []
    pos_bits = [n for n in POS_COND]
    for x in cons:
        p = position_from(chain, x, T.mask)
        for n in pos_bits:
            for name, pol in ((n, True), (n + "_FALSE", False)):
                if x & T.mask[name] and matches(arms, p, POS_COND[n]) != pol:
                    bad.append((x, p, name))
    # minimise by smallest popcount
    bad.sort(key=lambda t: bin(t[0]).count("1"))
    seen, out = set(), []
    for x, p, name in bad:
        key = (p, name)
        if key not in seen:
            seen.add(key)
            out.append((x, p, name))
    return out


def check_matches_vs_js(arms):
    """Positions db.rs cite_positions() assigns -> (pos truth, near) and the JS tests."""
    assigned = {  # Position -> (kind, near)   kind in first/sub/ibid/ibidwl
        "First": ("first", False), "NearNote": ("sub", True), "FarNote": ("sub", False),
        "Ibid": ("ibid", False), "IbidNear": ("ibid", True),
        "IbidWithLocator": ("ibidwl", False), "IbidWithLocatorNear": ("ibidwl", True),
    }
    rank = {"first": 0, "sub": 1, "ibid": 2, "ibidwl": 3}
    bad = []
    for p, (kind, near) in assigned.items():
        r = rank[kind]
        expect = {
            "First": kind == "first", "Subsequent": r >= 1, "Ibid": r >= 2, "IbidWithLocator": r == 3,
            "NearNote": r >= 1 and near, "FarNote": kind == "sub" and not near,
        }
        for c, e in expect.items():
            if matches(arms, p, c) != e:
                bad.append((p, c, e))
    return bad


# ----------------------------------------------------------------------------------------------
# Driver
# ----------------------------------------------------------------------------------------------
FAILS: list[str] = []


def report(gate: bool, name: str, ok: bool, detail: str = ""):
    tag = ("PASS" if ok else "FAIL") if gate else ("ok  " if ok else "BAD ")
    print(f"  [{tag}] {name}" + (f"\n         {detail}" if detail and not ok else ""))
    if gate and not ok:
        FAILS.append(name)


def run_suite(T: Tables, code: Code, chain, arms, gate: bool, far_variant="js", verbose=True):
    worlds = py_worlds(far_variant)
    cons = consistent_masks(T, worlds)
    universe, bits = reduced_universe(T)

    # structural/model-drift guards
    for k, v in code.body_ok.items():
        report(gate, f"is_incompatible still has modelled rule: {k}", v)
    report(gate, "imply() has a live fixpoint loop", code.imply_loop_live and not code.imply_dead_loop,
           "imply() body is `let prev = self; while self != prev {..}` (never iterates) or lacks a break-loop"
           if T.label == "current" else "")
    if T.label == "fixed":
        pass

    # a. soundness: enumeration (reduced domain) + Z3 (all 48 bits, all 16 locator types)
    mins = check_soundness_enum(T, worlds, cons, universe, bits)
    report(gate, f"(a) soundness [enumeration, {len(universe)} combos]: no feasible combination rejected",
           not mins, "; ".join(names_of(T, x) for x in mins))
    if z3:
        r, x = z3_soundness(T, far_variant)
        report(gate, "(a) soundness [Z3, full bit-width]: unsat", r == "unsat",
               f"{r}: e.g. {names_of(T, x) if x is not None else ''}")
    # b. completeness (report only)
    inc = check_completeness_enum(T, cons, universe, bits)
    print(f"  [info] (b) completeness: {len(inc)} minimal infeasible combination(s) accepted:")
    for x in inc:
        print(f"           {names_of(T, x)}")

    # c. imply rule validity
    allbad = []
    for ante, cl in expand_rules(T):
        bad_e = rule_valid_enum(ante, cl, worlds)
        bad_z = rule_valid_z3(ante, cl, far_variant, T) if z3 else bad_e
        if bad_e or bad_z:
            allbad.append(f"{ante} => {sorted(set(bad_e) | set(bad_z))}")
        elif set(bad_e) != set(bad_z):
            allbad.append(f"{ante}: enum/Z3 disagree")
    report(gate, "(c) every imply() rule valid [enumeration + Z3]", not allbad, "; ".join(allbad))
    # closure never turns a feasible combo into an incompatible one
    badc = [x for x in cons if T.is_incompatible(imply_closure(T, x)) and not T.is_incompatible(x)]
    report(gate, "(c) imply-closure of a feasible combination stays compatible", not badc,
           "; ".join(names_of(T, x) for x in badc[:3]))
    badw = [x for x in cons if (imply_closure(T, x) & ~world_closure_ok(T, x, worlds))]
    report(gate, "(c) imply-closure of a feasible combination is still feasible", not badw,
           "; ".join(names_of(T, x) for x in badw[:3]))

    # d. specific pairs
    print("  [info] (d) specific pairs, feasible under model / rejected by is_incompatible:")
    for names in (["IBID", "NEAR_NOTE"], ["IBID_WITH_LOCATOR", "NEAR_NOTE"], ["FIRST", "NEAR_NOTE"],
                  ["IBID", "FAR_NOTE"], ["IBID_WITH_LOCATOR", "FAR_NOTE"], ["FIRST", "FAR_NOTE"],
                  ["FIRST", "IBID"], ["IBID", "IBID_WITH_LOCATOR_FALSE", "LOCATOR"],
                  ["IBID", "NEAR_NOTE_FALSE", "FAR_NOTE_FALSE"]):
        x = T.m(names)
        print(f"           {' | '.join(names):52s} feasible={x in cons!s:5s} rejected={T.is_incompatible(x)}")
    # d2. the pair-specific gates
    for names in (["IBID", "NEAR_NOTE"], ["IBID_WITH_LOCATOR", "NEAR_NOTE"]):
        x = T.m(names)
        report(gate, f"(d) {'|'.join(names)} is feasible and accepted", x in cons and not T.is_incompatible(x))
    for names in (["FIRST", "NEAR_NOTE"], ["FIRST", "FAR_NOTE"], ["FIRST", "IBID"], ["FIRST", "SUBSEQUENT"],
                  ["IBID", "FAR_NOTE"], ["IBID_WITH_LOCATOR", "FAR_NOTE"]):
        x = T.m(names)
        report(gate, f"(d) {'|'.join(names)} is infeasible and rejected", x not in cons and T.is_incompatible(x))
    # e. Position::from / matches
    if T.label == "fixed":
        real = check_from(T, chain, arms, worlds, far_variant)
        print(f"  [info] ref_context.rs From<FreeCond> as it is today: "
              f"{'already handles IBID*|NEAR_NOTE' if not real else 'NOT yet patched (needs FIX_FROM ordering)'}")
    fb = check_from(T, chain if T.label == "current" else FIX_FROM, arms, worlds, far_variant)
    report(gate, "(d') Position::from(FreeCond)+matches reproduces every specified position literal",
           not fb, "; ".join(f"{names_of(T, x)} -> Position::{p} wrongly gives {n}" for x, p, n in fb[:4]))
    mb = check_matches_vs_js(arms)
    report(gate, "(e) Position::matches agrees with the citeproc-js model for all assignable Positions",
           not mb, "; ".join(f"matches({p},{c}) should be {e}" for p, c, e in mb))


def world_closure_ok(T: Tables, x: int, worlds) -> int:
    """Bits of imply_closure(x) that hold in *some* world consistent with x; returns the union of bits that
    hold in all such worlds (so `closure & ~result` are bits not forced by x)."""
    forced = None
    for w in worlds:
        full = world_lits(T, w)
        if x & ~full == 0:
            forced = full if forced is None else forced & full
    return forced if forced is not None else (1 << 64) - 1


def main():
    current_gate = "--current" in sys.argv
    code = Code(FREE_RS.read_text())
    chain = parse_from_chain(REFCTX_RS.read_text())
    arms = parse_matches(STYLE_RS.read_text())
    cur, fix = make_tables(code, False), make_tables(code, True)
    print(f"Parsed {FREE_RS}: {len(code.incompat)} INCOMPAT entries, "
          f"{len(code.imply_rules)} imply rules; Z3 {'z3 ' + z3.get_version_string() if z3 else 'unavailable (enumeration only)'}")
    print(f"LT_MASK_TRUE covers bits: {[i for i in range(64) if code.LT_MASK_TRUE >> i & 1][:1]}.."
          f"{max(i for i in range(64) if code.LT_MASK_TRUE >> i & 1)} (model requires 16..47)")

    print("\n=== [current] free.rs as it is (informational unless --current) ===")
    run_suite(cur, code, chain, arms, gate=current_gate)

    if not current_gate:
        print("\n=== [fixed] free.rs + recommended patch (gating) ===")
        print("  patch: remove INCOMPAT", [sorted(s) for s in FIX_REMOVE_INCOMPAT])
        print("         imply +", FIX_ADD_IMPLY, "; LT masks restricted to bits 16..=47;",
              "Position::from keeps NEAR_NOTE for IBID*")
        run_suite(fix, code, chain, arms, gate=True)

    print("\n=== [info] CSL-M *documentation* reading of far-note (pos >= subsequent AND NOT near) ===")
    docw = py_worlds("doc")
    for names in (["IBID", "FAR_NOTE"], ["IBID_WITH_LOCATOR", "FAR_NOTE"]):
        x = fix.m(names)
        print(f"  {'|'.join(names):28s} feasible(doc)={x in consistent_masks(fix, docw)!s:5s} "
              f"feasible(js, repo target)={x in consistent_masks(fix, py_worlds('js'))}")

    print()
    if FAILS:
        print(f"RESULT: FAIL ({len(FAILS)}): " + "; ".join(FAILS))
        sys.exit(1)
    print("RESULT: PASS")


if __name__ == "__main__":
    main()
