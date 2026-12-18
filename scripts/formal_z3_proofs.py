#!/usr/bin/env python3
"""Formal Z3 verification of hot-path bit-level & SIMD invariants in citeproc-rs.

Drives `z3 -in` (found via $Z3_BIN or PATH) with SMT-LIB2 queries (QF_BV, plus QF_LIA for
the final summation step of Theorem 6) mirroring the algorithms and constants in:
  - crates/io/src/simd.rs
  - crates/csl/src/atom.rs
  - crates/csl/src/style/mod.rs (CompiledCondSet, CslType::bit_mask), crates/csl/src/variables.rs
    (bit_index) & crates/proc/src/choose.rs (eval_condset)
  - crates/proc/src/disamb/free.rs (FreeCond::invert only)

Exits 0 iff EVERY theorem returns `unsat` (valid) and every static check passes; exits
non-zero on any `sat`, `unknown`, timeout, or error.  The single deliberate `sat` query
(Theorem 1 tightness witness) is a *witness* that must be sat, and it is reported as such.

What is modelled
----------------
 1. utf16_len: per-byte lane encodings (scalar, AVX2/SSE2 `cmpgt + max/cmpeq`, NEON
    `(0 - lead) - supp` with 0xFF masks, SWAR) agree; 32-byte vector sum; 127 u8 batches of
    increments <= 2 never wrap (and 128 CAN wrap, so the batch size is tight).
 2. escape_html stop mask: the exact `stop = special | (ws & (((ws|non_ascii)>>1) | lookahead))`
    for the 16-lane SSE2 window and the 32-lane AVX2 window, for both a non-final window
    (lookahead from the next byte) and the final window (`i + W >= len` => lookahead = 0),
    compared against a ground truth written from `handle_html_stop`: positions that can emit are
    `& < >`, non-ASCII, or an ASCII js-space followed by an ASCII js-space or non-ASCII byte;
    a trailing js-space with no successor emits nothing.  Per-byte RTF/HTML class checks are
    kept as sanity checks (several compare a definition with an identical one and are NOT
    evidence: html_avx2_special vs html_scalar_special, rtf_neon_esc vs rtf_scalar_esc).
 3. french_orthography_needs_edit (SSE2 len 16..48, AVX2 len 32..80) and
    is_clean_ascii_ingest_bytes (SSE2 16..64, AVX2 32..96, symbolic `check_french`):
    WHOLE-FUNCTION equivalence SIMD == scalar, including the `prev_space` carry, the 0xC2
    fallback `french_orthography_needs_edit_scalar(&bytes[i.saturating_sub(1)..])`, and the
    AVX2 -> SSE2 / scalar tail handoff.
 4. scan_tag_or_quote_flags: whole-function equivalence SIMD == scalar for SSE2 (len 16..80:
    the `len <= 32` head+tail branch and the loop+tail branch) and AVX2 (len 32..128: 32-byte
    loop + SSE2/scalar tail).
 5. csl::Atom: inline/interned tag disjointness and round trips.
 6. CompiledCondSet: the real formula in choose.rs::eval_condset
        total = has_type + var_cond_count
        hits  = type_hit + sum_w count_ones(var_mask[w] & var_bits[w])
        All: hits == total, Any: hits > 0, None: hits == 0, Nand: hits < total
    is proven equal to the CSL semantics (the `type` attribute is ONE "any of these types" test;
    each variable is ONE test) in two machine-checked steps (E1: per-byte popcount lemma in
    QF_BV; E2: 33-term bounded sum in QF_LIA), plus static injectivity checks of
    Variable/NumberVariable/NameVariable/DateVariable::bit_index and CslType::bit_mask parsed
    from the Rust sources.  (A direct 256-bit popcount query times out in Z3.)
 7. FreeCond::invert involution (only; FreeCond bug checks live elsewhere).

Assumptions / not modelled
--------------------------
 - `&str` inputs are valid UTF-8; SIMD escape windows begin at a char boundary.  The stop-mask
   theorem is about which window positions *may* stop, not about what handle_html_stop emits
   there (multi-byte js-space / superscript handling is not modelled).
 - NEON/aarch64 paths are modelled only at lane level (utf16_len); `neon_bitmask16` is assumed to
   be a correct 0x00/0xFF-lane -> bit mask conversion, and the NEON escape/ingest/scan loops are
   assumed equal to the x86 ones (they are not re-modelled whole-function).
 - Intrinsics (movemask, cmpeq, subs_epu8, ...) are assumed to behave per Intel's spec; bounded
   lengths are checked exhaustively per length, not inductively: lengths beyond the stated
   ranges rely on the loops being uniform (loop body proven for several consecutive iterations).
 - RTF escape: only per-byte class checks (no whole-function model).
 - CompiledCondSet: relies on `var_cond_count == popcount(var_mask)` (from_conds increments only
   when a bit is newly set), on bit_index/bit_mask being injective (checked statically below),
   on `has_variable <=> var_bits bit` consistency (guarded only by `debug_assert_eq!` in
   eval_condset), and on `type_bit` being one-hot or zero; slow conds bypass the fast path.
 - CompiledCondSet decomposition of count_ones over u64 words into 8 independent byte terms is
   argued by construction, not machine-checked (the direct 256-bit query times out).
 - Atom: id < 2^32 and inline payload bytes beyond `len` are zeroed by the constructor.
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from typing import Callable, List, Tuple

REPO_ROOT = Path(__file__).resolve().parent.parent
Z3_TIMEOUT_S = 120


def find_z3() -> str:
    cand = os.environ.get("Z3_BIN") or shutil.which("z3")
    if not cand or not (os.path.isfile(cand) and os.access(cand, os.X_OK)):
        print(
            "ERROR: z3 not found. Install z3, put it on PATH, or set Z3_BIN=/path/to/z3 "
            f"(looked at: {cand!r}).",
            file=sys.stderr,
        )
        raise SystemExit(2)
    return cand


Z3_BIN = find_z3()


def bv8(val: int) -> str:
    return f"#x{val & 0xFF:02x}"


def bv32(val: int) -> str:
    return f"#x{val & 0xFFFF_FFFF:08x}"


def bv64(val: int) -> str:
    return f"#x{val & 0xFFFF_FFFF_FFFF_FFFF:016x}"


def bvadd_chain(terms: List[str]) -> str:
    acc = terms[0]
    for t in terms[1:]:
        acc = f"(bvadd {acc} {t})"
    return acc


def bvor_chain(terms: List[str]) -> str:
    acc = terms[0]
    for t in terms[1:]:
        acc = f"(bvor {acc} {t})"
    return acc


def OR(xs: List[str]) -> str:
    return "false" if not xs else (xs[0] if len(xs) == 1 else f"(or {' '.join(xs)})")


def AND(xs: List[str]) -> str:
    return "true" if not xs else (xs[0] if len(xs) == 1 else f"(and {' '.join(xs)})")


def _z3(query: str, want_model: bool = False) -> Tuple[int, str, str]:
    if want_model:
        query += "(get-model)\n"
    proc = subprocess.run(
        [Z3_BIN, "-in", f"-T:{Z3_TIMEOUT_S}"],
        input=query,
        text=True,
        capture_output=True,
        check=False,
    )
    return proc.returncode, proc.stdout.strip(), proc.stderr.strip()


def _query(logic: str, smt_lines: List[str]) -> str:
    return "\n".join([f"(set-logic {logic})", *smt_lines, "(check-sat)", ""])


def _fail(name: str, dt: float, rc: int, out: str, err: str, query: str) -> None:
    print(f"FAIL [{name}] ({dt:.3f}s): rc={rc} stdout={out.splitlines()[:1]!r} stderr={err!r}")
    if out.startswith("sat"):
        print(_z3(query, want_model=True)[1][:4000])
    raise SystemExit(1)


def run_z3_unsat(name: str, smt_lines: List[str], logic: str = "QF_BV") -> float:
    query = _query(logic, smt_lines)
    t0 = time.perf_counter()
    rc, out, err = _z3(query)
    dt = time.perf_counter() - t0
    if rc != 0 or out != "unsat":
        _fail(name, dt, rc, out, err, query)
    print(f"PASS [{name}] -> unsat ({dt:.3f}s)")
    return dt


def run_z3_family(name: str, items: List[Tuple[str, List[str]]], logic: str = "QF_BV") -> float:
    """Every (label, lines) item must be unsat.  Reported as a single theorem line."""
    t0 = time.perf_counter()

    def one(item: Tuple[str, List[str]]) -> Tuple[str, int, str, str, str]:
        label, lines = item
        q = _query(logic, lines)
        rc, out, err = _z3(q)
        return label, rc, out, err, q

    with ThreadPoolExecutor(max_workers=os.cpu_count() or 4) as ex:
        results = list(ex.map(one, items))
    dt = time.perf_counter() - t0
    for label, rc, out, err, q in results:
        if rc != 0 or out != "unsat":
            _fail(f"{name} :: {label}", dt, rc, out, err, q)
    print(f"PASS [{name}] -> unsat x{len(items)} ({dt:.3f}s)")
    return dt


def run_z3_witness(name: str, smt_lines: List[str]) -> float:
    """Expected `sat` (a tightness witness).  Not finding one is a failure of the script's claim."""
    query = _query("QF_BV", smt_lines)
    t0 = time.perf_counter()
    rc, out, err = _z3(query)
    dt = time.perf_counter() - t0
    if rc != 0 or out != "sat":
        print(f"FAIL [{name}] ({dt:.3f}s): expected sat witness, got rc={rc} stdout={out!r} stderr={err!r}")
        raise SystemExit(1)
    print(f"PASS [{name}] -> sat as expected (witness) ({dt:.3f}s)")
    return dt


def bytes_decl(n: int) -> List[str]:
    return [f"(declare-const b{i} (_ BitVec 8))" for i in range(n)]


def eq(i: int, c: int) -> str:
    return f"(= b{i} (_ bv{c} 8))"


def inset(i: int, cs: List[int]) -> str:
    return OR([eq(i, c) for c in cs])


def hi(i: int) -> str:
    return f"(bvuge b{i} #x80)"


SP, C2, BB, AB = 0x20, 0xC2, 0xBB, 0xAB
PUNCT = [0x3A, 0x3B, 0x3F, 0x21]  # : ; ? !
TRIG = [0x3C, 0x27, 0x22]  # < ' "


# ---------------------------------------------------------------------------
# Theorem 1: utf16_len lane math, 32-byte vector sum, u8 accumulator no-wrap
# ---------------------------------------------------------------------------
def prove_theorem_1() -> float:
    lines: List[str] = [
        "(declare-const b (_ BitVec 8))",
        # Exact formula: ite(bvsgt(b, -65), 1, 0) + ite(bvuge(b, 0xF0), 1, 0)
        "(define-fun simd_lane ((x (_ BitVec 8))) (_ BitVec 16) "
        "(bvadd (ite (bvsgt x #xbf) #x0001 #x0000) (ite (bvuge x #xf0) #x0001 #x0000)))",
        # Exact UTF-8 scalar code-unit contribution (per byte)
        "(define-fun scalar_lane ((x (_ BitVec 8))) (_ BitVec 16) "
        "(bvadd (ite (or (bvult x #x80) (bvuge x #xc0)) #x0001 #x0000) "
        "(ite (bvuge x #xf0) #x0001 #x0000)))",
        # AVX2/SSE2 lane encoding: inc = cmpgt_epi8(v, -65) + cmpeq_epi8(max_epu8(v, 0xF0), v); acc -= inc
        "(define-fun avx2_lane ((x (_ BitVec 8))) (_ BitVec 16) "
        "((_ zero_extend 8) (bvneg (bvadd "
        "(ite (bvsgt x #xbf) #xff #x00) "
        "(ite (= (ite (bvuge x #xf0) x #xf0) x) #xff #x00)))))",
        # NEON lane encoding (utf16_len_neon): lead = vcgtq_s8(v, -65), supp = vcgeq_u8(v, 0xF0),
        # inc = (0 - lead) - supp, acc += inc   (all u8, masks are 0x00/0xFF)
        "(define-fun neon_inc ((x (_ BitVec 8))) (_ BitVec 8) "
        "(bvsub (bvsub #x00 (ite (bvsgt x #xbf) #xff #x00)) (ite (bvuge x #xf0) #xff #x00)))",
        "(define-fun neon_lane ((x (_ BitVec 8))) (_ BitVec 16) ((_ zero_extend 8) (neon_inc x)))",
        # SWAR lane encoding: 1 - cont + supp
        "(define-fun swar_lane ((x (_ BitVec 8))) (_ BitVec 16) "
        "(let ((cont ((_ zero_extend 8) (bvlshr (bvand (bvand x (bvshl (bvnot x) #x01)) #x80) #x07))) "
        "(t (bvand x (bvshl x #x01)))) "
        "(let ((supp ((_ zero_extend 8) (bvlshr (bvand (bvand t (bvshl t #x02)) #x80) #x07)))) "
        "(bvadd (bvsub #x0001 cont) supp))))",
        "(declare-const acc_in (_ BitVec 8))",
        "(define-fun byte_ok () Bool (and "
        "(= (simd_lane b) (scalar_lane b)) "
        "(= (avx2_lane b) (scalar_lane b)) "
        "(= (neon_lane b) (scalar_lane b)) "
        "(= (swar_lane b) (scalar_lane b)) "
        "(bvule (avx2_lane b) #x0002) (bvule (neon_inc b) #x02) "
        # NEON accumulation step acc += inc equals adding the scalar contribution (mod 256)
        "(= (bvadd acc_in (neon_inc b)) (bvadd acc_in ((_ extract 7 0) (scalar_lane b))))))",
    ]
    simd_terms, neon_terms, scalar_terms = [], [], []
    for i in range(32):
        lines.append(f"(declare-const v{i} (_ BitVec 8))")
        simd_terms.append(f"(avx2_lane v{i})")
        neon_terms.append(f"(neon_lane v{i})")
        scalar_terms.append(f"(scalar_lane v{i})")
    lines.append(f"(define-fun vec_simd_sum () (_ BitVec 16) {bvadd_chain(simd_terms)})")
    lines.append(f"(define-fun vec_neon_sum () (_ BitVec 16) {bvadd_chain(neon_terms)})")
    lines.append(f"(define-fun vec_scalar_sum () (_ BitVec 16) {bvadd_chain(scalar_terms)})")
    lines.append(
        "(assert (not (and byte_ok (= vec_simd_sum vec_scalar_sum) (= vec_neon_sum vec_scalar_sum) "
        "(bvule vec_simd_sum (_ bv64 16)))))"
    )
    t = run_z3_unsat("Theorem 1a: utf16_len per-byte lanes (AVX2/NEON/SWAR) & 32-byte vector sum", lines)

    # 1b: the u8 accumulator receives one increment (<= 2 per byte lane) per batch, flushed
    # every 127 batches: the mod-256 sum equals the exact sum.
    def acc_decls(n: int) -> List[str]:
        d = [f"(declare-const x{i} (_ BitVec 8))" for i in range(n)]
        d += [f"(assert (bvule x{i} #x02))" for i in range(n)]
        return d

    def sums(n: int) -> Tuple[str, str]:
        s8 = f"((_ zero_extend 8) {bvadd_chain([f'x{i}' for i in range(n)])})"
        s16 = bvadd_chain([f"((_ zero_extend 8) x{i})" for i in range(n)])
        return s8, s16

    s8, s16 = sums(127)
    t += run_z3_unsat(
        "Theorem 1b: 127 u8 batch increments (each <= 2) sum mod 256 == exact sum (max 254)",
        acc_decls(127) + [f"(assert (not (= {s8} {s16})))"],
    )
    s8, s16 = sums(128)
    t += run_z3_witness(
        "Theorem 1c (tightness): 128 batches CAN wrap the u8 accumulator",
        acc_decls(128) + [f"(assert (not (= {s8} {s16})))"],
    )
    return t


# ---------------------------------------------------------------------------
# Theorem 2: escape_html stop masks (SSE2 16 lanes, AVX2 32 lanes, final window) & RTF classes
# ---------------------------------------------------------------------------
def html_defs() -> List[str]:
    return [
        # is_ascii_js_space: b == ' ' || b.wrapping_sub(9) <= 4, written as an explicit enumeration
        "(define-fun js_space ((x (_ BitVec 8))) Bool "
        "(or (= x #x20) (= x #x09) (= x #x0a) (= x #x0b) (= x #x0c) (= x #x0d)))",
        "(define-fun special ((x (_ BitVec 8))) Bool (or (= x #x26) (= x #x3c) (= x #x3e) (bvuge x #x80)))",
        "(define-fun subs_epu8 ((a (_ BitVec 8)) (c (_ BitVec 8))) (_ BitVec 8) "
        "(ite (bvuge a c) (bvsub a c) #x00))",
        # SSE2/AVX2: (x == ' ') | (subs_epu8(x - 9, 4) == 0)
        "(define-fun ws_x86 ((x (_ BitVec 8))) Bool (or (= x #x20) (= (subs_epu8 (bvsub x #x09) #x04) #x00)))",
        # NEON: (x == ' ') | ((x - 9) <= 4)
        "(define-fun ws_neon ((x (_ BitVec 8))) Bool (or (= x #x20) (bvule (bvsub x #x09) #x04)))",
    ]


def html_stop_query(W: int, final: bool) -> List[str]:
    d = html_defs() + bytes_decl(W + 1)

    def mask(pred: str) -> str:
        return "(concat " + " ".join(f"(ite ({pred} b{i}) #b1 #b0)" for i in reversed(range(W))) + ")"

    z = f"(_ bv0 {W})"
    top = f"(bvshl (_ bv1 {W}) (_ bv{W - 1} {W}))"
    # code: `if i + W < len && (is_ascii_js_space(bytes[i+W]) || bytes[i+W] >= 0x80) {1<<(W-1)} else {0}`
    # final window (i + W >= len): no byte b{W} exists -> 0.
    look = z if final else f"(ite (or (ws_x86 b{W}) (bvuge b{W} #x80)) {top} {z})"
    na = mask("is_na")
    d.append("(define-fun is_na ((x (_ BitVec 8))) Bool (bvuge x #x80))")
    d.append(f"(define-fun m_special () (_ BitVec {W}) {mask('special')})")
    d.append(f"(define-fun m_ws () (_ BitVec {W}) {mask('ws_x86')})")
    d.append(f"(define-fun m_na () (_ BitVec {W}) {na})")
    d.append(f"(define-fun m_look () (_ BitVec {W}) {look})")
    stop = (
        f"(bvor m_special (bvand m_ws (bvor (bvlshr (bvor m_ws m_na) (_ bv1 {W})) m_look)))"
    )
    # Ground truth from handle_html_stop: a position can emit iff it is & < > or non-ASCII, or an
    # ASCII js-space followed by (ASCII js-space | non-ASCII byte).  Final window: the last lane
    # has no successor (n >= len) so a trailing js-space emits nothing.
    bits = []
    for i in range(W):
        if i + 1 < W or not final:
            nxt = f"(or (js_space b{i + 1}) (bvuge b{i + 1} #x80))"
        else:
            nxt = "false"
        bits.append(f"(ite (or (special b{i}) (and (js_space b{i}) {nxt})) #b1 #b0)")
    truth = "(concat " + " ".join(reversed(bits)) + ")"
    d.append(f"(assert (not (= {stop} {truth})))")
    return d


def prove_theorem_2() -> float:
    lines: List[str] = [
        "(declare-const b (_ BitVec 8))",
        *html_defs(),
        # HTML special set (scalar) vs AVX2 definition (identical text; sanity only)
        "(define-fun html_avx2_special ((x (_ BitVec 8))) Bool "
        "(or (= x #x26) (= x #x3c) (= x #x3e) (= ((_ extract 7 7) x) #b1)))",
        # RTF (simd.rs ~643-755): scalar escapes \, {, }, \t, and >= 0x7F
        "(define-fun rtf_scalar_esc ((x (_ BitVec 8))) Bool "
        "(or (bvuge x #x7f) (= x #x5c) (= x #x7b) (= x #x7d) (= x #x09)))",
        # Bit-7 trick: movemask(v | eq(v,'\\') | eq(v,'{') | eq(v,'}') | eq(v,'\t') | eq(v,0x7F))
        "(define-fun rtf_avx2_esc ((x (_ BitVec 8))) Bool "
        "(= ((_ extract 7 7) (bvor x (bvor "
        "(bvor (ite (= x #x5c) #xff #x00) (ite (= x #x7b) #xff #x00)) "
        "(bvor (ite (= x #x7d) #xff #x00) "
        "(bvor (ite (= x #x09) #xff #x00) (ite (= x #x7f) #xff #x00)))))) #b1))",
        "(assert (not (and "
        "(= (ws_x86 b) (js_space b)) (= (ws_neon b) (js_space b)) "
        "(= (html_avx2_special b) (special b)) "  # tautological-style check, not evidence
        "(= (rtf_avx2_esc b) (rtf_scalar_esc b)) "  # real check: bit-7 trick vs scalar set
        "(special #x3c) (special #x3e) (special #x26) (not (special #x22)) (not (special #x27)) "
        "(rtf_avx2_esc #x7b) (rtf_avx2_esc #x7d) (rtf_avx2_esc #x5c) (rtf_avx2_esc #x09) "
        "(rtf_avx2_esc #x7f) (rtf_avx2_esc #x80) (not (rtf_avx2_esc #x0d)) (not (rtf_avx2_esc #x0a)))))",
    ]
    t = run_z3_unsat("Theorem 2a: per-byte HTML ws/special & RTF escape classes", lines)
    items = [
        (f"{W}-lane {'final window (lookahead=0)' if final else 'non-final window (lookahead from next byte)'}",
         html_stop_query(W, final))
        for W in (16, 32)
        for final in (False, True)
    ]
    t += run_z3_family(
        "Theorem 2b: escape_html stop mask (SSE2 16 / AVX2 32 lanes, final & non-final) == handle_html_stop ground truth",
        items,
    )
    return t


# ---------------------------------------------------------------------------
# Theorem 3: french_orthography_needs_edit & is_clean_ascii_ingest_bytes, whole function
# ---------------------------------------------------------------------------
def french_scalar(s: int, n: int) -> str:
    """french_orthography_needs_edit_scalar(&bytes[s..n])"""
    if n - s < 2:
        return "false"
    terms = []
    for i in range(s, n):
        if i > s:
            terms.append(f"(and {inset(i, PUNCT)} {eq(i - 1, SP)})")
        if i + 1 < n:
            alts = []
            if i > s:
                alts.append(f"(and {eq(i + 1, BB)} {eq(i - 1, SP)})")
            if i + 2 < n:
                alts.append(f"(and {eq(i + 1, AB)} {eq(i + 2, SP)})")
            if alts:
                terms.append(f"(and {eq(i, C2)} {OR(alts)})")
    return OR(terms)


FALLBACK_BACK = 1  # the `- 1` in `i.saturating_sub(1)`


def french_simd(n: int, w: int) -> str:
    """french_orthography_needs_edit_{sse2 (w=16), avx2 (w=32)} on bytes[0..n]."""

    def go(i: int, prev_space: str) -> str:
        # Rust: `french_orthography_needs_edit_scalar(&bytes[i.saturating_sub(1)..])`
        fallback = french_scalar(max(i - FALLBACK_BACK, 0), n)
        if i + w > n:
            return fallback
        c2 = OR([eq(j, C2) for j in range(i, i + w)])
        hits = []
        for j in range(i, i + w):
            before = prev_space if j == i else eq(j - 1, SP)
            hits.append(f"(and {inset(j, PUNCT)} {before})")
        nxt = go(i + w, eq(i + w - 1, SP))
        return f"(ite {c2} {fallback} (or {OR(hits)} {nxt}))"

    return go(0, "false")


def ingest_scalar(s: int, n: int, prev: str) -> str:
    conds = []
    for i in range(s, n):
        conds.append(f"(not {hi(i)})")
        conds.append(f"(not {inset(i, TRIG)})")
        p = prev if i == s else eq(i - 1, SP)
        conds.append(f"(not (and cf {p} {inset(i, PUNCT)}))")
    return AND(conds)


def ingest_chunks(i: int, n: int, w: int, prev: str, tail: Callable[[int, str], str]) -> str:
    if i + w > n:
        return tail(i, prev)
    bad = OR([f"(or {hi(j)} {inset(j, TRIG)})" for j in range(i, i + w)])
    hit = OR([f"(and {inset(j, PUNCT)} {prev if j == i else eq(j - 1, SP)})" for j in range(i, i + w)])
    # prev_space = sp_mask >> (w-1), only updated when check_french
    nxt = ingest_chunks(i + w, n, w, f"(and cf {eq(i + w - 1, SP)})", tail)
    return f"(and (not {bad}) (not (and cf {hit})) {nxt})"


def ingest_sse2(n: int, start: int = 0, prev: str = "false") -> str:
    return ingest_chunks(start, n, 16, prev, lambda i, p: ingest_scalar(i, n, p))


def ingest_avx2(n: int) -> str:
    def tail(i: int, p: str) -> str:
        return ingest_sse2(n, i, p) if i + 16 <= n else ingest_scalar(i, n, p)

    return ingest_chunks(0, n, 32, "false", tail)


def prove_theorem_3() -> float:
    t = 0.0
    items = []
    for n in range(16, 49):
        items.append((f"french SSE2 n={n}",
                      bytes_decl(n) + [f"(assert (not (= {french_simd(n, 16)} {french_scalar(0, n)})))"]))
    t += run_z3_family("Theorem 3a: french_orthography_needs_edit SSE2 == scalar, len 16..48 (incl. 0xC2 fallback)", items)
    items = []
    for n in range(32, 81):
        items.append((f"french AVX2 n={n}",
                      bytes_decl(n) + [f"(assert (not (= {french_simd(n, 32)} {french_scalar(0, n)})))"]))
    t += run_z3_family("Theorem 3b: french_orthography_needs_edit AVX2 == scalar, len 32..80 (incl. 0xC2 fallback)", items)
    for name, f, rng in [("SSE2", ingest_sse2, range(16, 65)), ("AVX2", ingest_avx2, range(32, 97))]:
        items = [
            (f"ingest {name} n={n}",
             bytes_decl(n) + ["(declare-const cf Bool)",
                              f"(assert (not (= {f(n)} {ingest_scalar(0, n, 'false')})))"])
            for n in rng
        ]
        t += run_z3_family(
            f"Theorem 3{'c' if name == 'SSE2' else 'd'}: is_clean_ascii_ingest_bytes {name} == scalar, "
            f"len {rng.start}..{rng.stop - 1}, symbolic check_french (prev_space carry & tail handoff)",
            items,
        )
    return t


# ---------------------------------------------------------------------------
# Theorem 4: scan_tag_or_quote_flags, whole function
# ---------------------------------------------------------------------------
def scan_scalar(lo: int, n: int) -> Tuple[str, str]:
    return (OR([inset(i, TRIG) for i in range(lo, n)]), OR([hi(i) for i in range(lo, n)]))


def scan_sse2(off: int, n: int) -> Tuple[str, str]:
    L = n - off
    if L <= 32:  # head [0..16) + tail [len-16..len)
        idx = list(range(off, off + 16)) + list(range(n - 16, n))
    else:  # 16-byte loop + overlapping tail window
        idx, i = [], 0
        while i + 16 <= L:
            idx += range(off + i, off + i + 16)
            i += 16
        idx += range(n - 16, n)
    return (OR([inset(i, TRIG) for i in idx]), OR([hi(i) for i in idx]))


def scan_avx2(n: int) -> Tuple[str, str]:
    i, idx = 0, []
    while i + 32 <= n:
        idx += range(i, i + 32)
        i += 32
    t, h = OR([inset(j, TRIG) for j in idx]), OR([hi(j) for j in idx])
    if i < n:
        tt, hh = scan_sse2(i, n) if i + 16 <= n else scan_scalar(i, n)
        t, h = f"(or {t} {tt})", f"(or {h} {hh})"
    return t, h


def prove_theorem_4() -> float:
    t = 0.0
    for name, f, rng in [("SSE2", lambda n: scan_sse2(0, n), range(16, 81)), ("AVX2", scan_avx2, range(32, 129))]:
        items = []
        for n in rng:
            (t1, h1), (t2, h2) = f(n), scan_scalar(0, n)
            items.append((f"scan {name} n={n}",
                          bytes_decl(n) + [f"(assert (not (and (= {t1} {t2}) (= {h1} {h2}))))"]))
        t += run_z3_family(
            f"Theorem 4{'a' if name == 'SSE2' else 'b'}: scan_tag_or_quote_flags {name} == scalar, "
            f"len {rng.start}..{rng.stop - 1}",
            items,
        )
    return t


# ---------------------------------------------------------------------------
# Theorem 5: csl::Atom tag disjointness & ID/inline bijection
# ---------------------------------------------------------------------------
def prove_theorem_5() -> float:
    # Exact bit layout from crates/csl/src/atom.rs:125-158:
    #   from_id(id: u32)      => ((id as u64) << 1).to_le_bytes()
    #   from_inline(len, p)   => buf[0] = ((len as u8) << 1) | 1; buf[1..=len] = payload[0..len]; rest 0
    lines: List[str] = [
        "(declare-const id1 (_ BitVec 32))",
        "(declare-const id2 (_ BitVec 32))",
        "(declare-const len1 (_ BitVec 8))",
        "(declare-const len2 (_ BitVec 8))",
        "(declare-const p1 (_ BitVec 56))",
        "(declare-const p2 (_ BitVec 56))",
        "(assert (bvule len1 #x07))",
        "(assert (bvule len2 #x07))",
        "(define-fun mask_payload ((len (_ BitVec 8)) (p (_ BitVec 56))) (_ BitVec 56) "
        "(ite (= len #x00) #x00000000000000 "
        "(ite (= len #x01) (bvand p #x000000000000ff) "
        "(ite (= len #x02) (bvand p #x0000000000ffff) "
        "(ite (= len #x03) (bvand p #x00000000ffffff) "
        "(ite (= len #x04) (bvand p #x000000ffffffff) "
        "(ite (= len #x05) (bvand p #x0000ffffffffff) "
        "(ite (= len #x06) (bvand p #x00ffffffffffff) p))))))))",
        "(define-fun enc_id ((id (_ BitVec 32))) (_ BitVec 64) "
        "(bvshl ((_ zero_extend 32) id) (_ bv1 64)))",
        "(define-fun enc_inline ((len (_ BitVec 8)) (p (_ BitVec 56))) (_ BitVec 64) "
        "(concat p (bvor (bvshl len #x01) #x01)))",
        "(define-fun e_id1 () (_ BitVec 64) (enc_id id1))",
        "(define-fun e_id2 () (_ BitVec 64) (enc_id id2))",
        "(define-fun mp1 () (_ BitVec 56) (mask_payload len1 p1))",
        "(define-fun mp2 () (_ BitVec 56) (mask_payload len2 p2))",
        "(define-fun e_in1 () (_ BitVec 64) (enc_inline len1 mp1))",
        "(define-fun e_in2 () (_ BitVec 64) (enc_inline len2 mp2))",
        "(define-fun e_in_raw () (_ BitVec 64) (enc_inline len1 p1))",
        # Round-trip decoders matching Atom::as_str (lines 150-156)
        "(define-fun dec_id ((raw (_ BitVec 64))) (_ BitVec 32) ((_ extract 31 0) (bvlshr raw (_ bv1 64))))",
        "(define-fun dec_len ((raw (_ BitVec 64))) (_ BitVec 8) (bvlshr ((_ extract 7 0) raw) #x01))",
        "(define-fun ok () Bool (and "
        # Disjointness even for arbitrary unmasked 56-bit payload
        "(not (= e_id1 e_in_raw)) "
        "(= ((_ extract 0 0) e_id1) #b0) "
        "(= ((_ extract 0 0) e_in_raw) #b1) "
        # Round-trip bijections
        "(= (dec_id e_id1) id1) "
        "(= (dec_len e_in_raw) len1) "
        "(= ((_ extract 63 8) e_in1) mp1) "
        # Empty constant Atom::empty() == [1,0,0,0,0,0,0,0]
        "(= (enc_inline #x00 #x00000000000000) #x0000000000000001) "
        # Injectivity of interned IDs & inline (len, masked_payload)
        "(= (= e_id1 e_id2) (= id1 id2)) "
        "(= (= e_in1 e_in2) (and (= len1 len2) (= mp1 mp2)))))",
        "(assert (not ok))",
    ]
    return run_z3_unsat("Theorem 5: csl::Atom tag disjointness & bijection", lines)


# ---------------------------------------------------------------------------
# Theorem 6: CompiledCondSet fast path (choose.rs::eval_condset) vs CSL semantics
# ---------------------------------------------------------------------------
def popcount_bv(x: str, width: int, out_width: int) -> str:
    return bvadd_chain([f"((_ zero_extend {out_width - 1}) ((_ extract {i} {i}) {x}))" for i in range(width)])


def parse_bit_index_tables() -> List[Tuple[str, int, List[Tuple[str, int]]]]:
    """Parse `bit_index` of Variable/NumberVariable/NameVariable/DateVariable.
    Returns [(type, word, [(variant, bit)])] with the bit offset already applied."""
    src = (REPO_ROOT / "crates/csl/src/variables.rs").read_text()
    expect = {  # type -> (word, bit offset, max bits available)
        "Variable": (0, 0, 64),
        "NumberVariable": (1, 0, 32),
        "NameVariable": (1, 32, 32),
        "DateVariable": (2, 0, 64),
    }
    out = []
    for m in re.finditer(r"impl (\w+) \{\s*pub const fn bit_index\(self\) -> \(usize, u64\) \{(.*?)\n    \}\n", src, re.S):
        ty, body = m.group(1), m.group(2)
        if ty not in expect:
            continue
        word, off, cap = expect[ty]
        arms = re.findall(rf"{ty}::(\w+)\s*=>\s*(\d+),", body)
        tail = re.search(r"\((\d), 1u64 << (\(32 \+ idx\)|idx)\)", body)
        if not tail:
            raise SystemExit(f"FAIL: cannot parse tail of {ty}::bit_index")
        got_word, got_off = int(tail.group(1)), (32 if "32" in tail.group(2) else 0)
        if (got_word, got_off) != (word, off):
            raise SystemExit(f"FAIL: {ty}::bit_index uses word {got_word}+{got_off}, expected {word}+{off}")
        if "_ =>" in body.replace("_ => Err", ""):
            raise SystemExit(f"FAIL: wildcard arm in {ty}::bit_index (unparsed variants possible)")
        out.append((ty, word, [(v, off + int(i)) for v, i in arms]))
    if {t for t, _, _ in out} != set(expect):
        raise SystemExit(f"FAIL: parsed bit_index tables for {[t for t, _, _ in out]}, expected {sorted(expect)}")
    return out


def check_bit_injectivity() -> float:
    t0 = time.perf_counter()
    claimed = {"Variable": 62, "NumberVariable": 27, "NameVariable": 31, "DateVariable": 11}
    used = {}  # (word, bit) -> name
    for ty, word, arms in parse_bit_index_tables():
        names = [v for v, _ in arms]
        if len(set(names)) != len(names):
            raise SystemExit(f"FAIL: duplicate variant arms in {ty}::bit_index")
        # sanity: arm count matches the enum's variant count to catch silently skipped arms
        enum_src = (REPO_ROOT / "crates/csl/src/variables.rs").read_text()
        em = re.search(rf"pub enum {ty} \{{(.*?)\n\}}", enum_src, re.S)
        variants = re.findall(r"^\s{4}([A-Z]\w*)\s*[,(]", em.group(1), re.M) if em else []
        if variants and set(variants) != set(names):
            raise SystemExit(f"FAIL: {ty}: enum variants {sorted(set(variants) ^ set(names))} differ from bit_index arms")
        if len(arms) != claimed[ty]:
            raise SystemExit(f"FAIL: {ty}: parsed {len(arms)} arms, expected {claimed[ty]}")
        lo, hi_ = (32, 63) if ty == "NameVariable" else ((0, 31) if ty == "NumberVariable" else (0, 63))
        for v, bit in arms:
            if not lo <= bit <= hi_:
                raise SystemExit(f"FAIL: {ty}::{v} bit {bit} outside [{lo},{hi_}]")
            key = (word, bit)
            if key in used:
                raise SystemExit(f"FAIL: bit_index collision: {ty}::{v} and {used[key]} share word {word} bit {bit}")
            used[key] = f"{ty}::{v}"
    ty_src = (REPO_ROOT / "crates/csl/src/style/mod.rs").read_text()
    m = re.search(r"pub const fn bit_mask\(self\) -> u64 \{(.*?)1u64 << bit", ty_src, re.S)
    arms = re.findall(r"CslType::(\w+)\s*=>\s*(\d+),", m.group(1)) if m else []
    bits = [int(b) for _, b in arms]
    if len(arms) != 48 or len(set(bits)) != 48 or not all(0 <= b < 64 for b in bits):
        raise SystemExit(f"FAIL: CslType::bit_mask: {len(arms)} arms, {len(set(bits))} distinct bits (expected 48/48)")
    dt = time.perf_counter() - t0
    print(f"PASS [Theorem 6d: bit_index injective ({len(used)} variable bits over 4 enums, words 0/1/2) "
          f"& CslType::bit_mask injective (48 distinct bits)] ({dt:.3f}s)")
    return dt


def prove_theorem_6() -> float:
    t = 0.0
    # E1 (QF_BV): per-byte popcount lemma.  count_ones(u64) is the sum of its 8 byte popcounts,
    # and (m & v) distributes over bytes, so each byte term h_i = popcnt(m_i & v_i) satisfies
    # 0 <= h_i <= t_i = popcnt(m_i) <= 8, with h_i == t_i iff m_i & v_i == m_i, h_i == 0 iff m_i & v_i == 0.
    pm, ph = popcount_bv("m", 8, 8), popcount_bv("(bvand m v)", 8, 8)
    t += run_z3_unsat(
        "Theorem 6a (E1): per-byte popcnt(m&v) <= popcnt(m) <= 8; ==popcnt(m) iff m&v==m; ==0 iff m&v==0",
        [
            "(declare-const m (_ BitVec 8))",
            "(declare-const v (_ BitVec 8))",
            f"(define-fun pm () (_ BitVec 8) {pm})",
            f"(define-fun ph () (_ BitVec 8) {ph})",
            "(assert (not (and (bvule ph pm) (bvule pm #x08) "
            "(= (= ph pm) (= (bvand m v) m)) "
            "(= (= ph #x00) (= (bvand m v) #x00)))))",
        ],
    )

    # E2 (QF_LIA): 33 terms = 1 type term + 32 bytes of var_mask & var_bits.
    n = 33
    q = []
    for i in range(n):
        q += [f"(declare-const t{i} Int)", f"(declare-const h{i} Int)",
              f"(assert (and (<= 0 h{i}) (<= h{i} t{i}) (<= t{i} 8)))"]
    T = "(+ " + " ".join(f"t{i}" for i in range(n)) + ")"
    H = "(+ " + " ".join(f"h{i}" for i in range(n)) + ")"
    claim = (
        f"(and (= (= {H} {T}) (and {' '.join(f'(= h{i} t{i})' for i in range(n))})) "
        f"(= (> {H} 0) (or {' '.join(f'(> h{i} 0)' for i in range(n))})) "
        f"(= (< {H} {T}) (or {' '.join(f'(< h{i} t{i})' for i in range(n))})))"
    )
    t += run_z3_unsat(
        "Theorem 6b (E2): sum of 33 bounded terms: hits==total iff all saturated; >0 iff any >0; <total iff some unsaturated",
        q + [f"(assert (not {claim}))"],
        logic="QF_LIA",
    )

    # 6c: glue.  type term: t_0 = has_type (0/1), h_0 = type_hit (0/1) with type_hit => has_type;
    # byte terms from E1.  So  hits/total of eval_condset  ==  sums of the E1/E2 terms, hence
    #   All  (hits == total)  <=>  every test passes   (type_hit if has_type; each masked var present)
    #   Any  (hits > 0)      <=>  some test passes
    #   None (hits == 0)     <=>  no test passes
    #   Nand (hits < total)  <=>  some test fails
    # Semantics matched: the `type` attribute is ONE "any of these types" test (type_mask & type_bit != 0,
    # type_bit one-hot or zero); each variable is ONE test.  Preconditions: var_cond_count ==
    # popcount(var_mask) (from_conds bumps it only when a bit is newly set) and bit_index/bit_mask
    # injective (checked in 6d).  6a/6b + this type-term check are the machine-checked steps; that
    # count_ones(u64) is the sum of its 8 byte popcounts, that `&` acts bytewise, and that the
    # 4 u64 words are 32 bytes is true by construction (a direct 256-bit query times out in Z3).
    lines_6c = [
        "(declare-const has_type Bool)",
        "(declare-const type_mask (_ BitVec 64))",
        "(declare-const type_bit (_ BitVec 64))",
        f"(assert (= (bvand type_bit (bvsub type_bit {bv64(1)})) {bv64(0)}))",  # one-hot or zero
        f"(define-fun type_hit () Bool (and has_type (not (= (bvand type_mask type_bit) {bv64(0)}))))",
        "(define-fun type_sem () Bool (or (not has_type) type_hit))",  # "all": absent cond passes vacuously
        "(define-fun th () (_ BitVec 4) (ite type_hit #x1 #x0))",
        "(define-fun tt () (_ BitVec 4) (ite has_type #x1 #x0))",
        "(assert (not (and (bvule th tt) (= (= th tt) type_sem) (= (= th #x0) (not type_hit)))))",
    ]
    t += run_z3_unsat("Theorem 6c: type term is a single 0/1 test: hit<=has, hit==has iff (no type cond or type matches)", lines_6c)

    t += check_bit_injectivity()
    return t


# ---------------------------------------------------------------------------
# Theorem 7: FreeCond involutive invert()
# ---------------------------------------------------------------------------
def prove_theorem_7() -> float:
    # Exact constants from crates/proc/src/disamb/free.rs:16-99, 220-224
    valid_bits = (1 << 50) - 1  # bits 0..50
    fc_mask_true = 0x5555_5555_5555_5555 & valid_bits
    fc_mask_false = 0xAAAA_AAAA_AAAA_AAAA & valid_bits

    pair_checks = []
    for k in range(25):
        b_t = 2 * k
        b_f = 2 * k + 1
        pair_checks.append(
            f"(and (= ((_ extract {b_t} {b_t}) fc) #b1) (= ((_ extract {b_f} {b_f}) fc) #b1))"
        )

    lines: List[str] = [
        "(declare-const fc_raw (_ BitVec 64))",
        f"(define-fun VALID () (_ BitVec 64) {bv64(valid_bits)})",
        f"(define-fun FC_MASK_TRUE () (_ BitVec 64) {bv64(fc_mask_true)})",
        f"(define-fun FC_MASK_FALSE () (_ BitVec 64) {bv64(fc_mask_false)})",
        "(define-fun fc () (_ BitVec 64) (bvand fc_raw VALID))",
        "(define-fun fc_invert ((x (_ BitVec 64))) (_ BitVec 64) "
        "(bvand (bvor (bvshl (bvand x FC_MASK_TRUE) (_ bv1 64)) "
        "(bvlshr (bvand x FC_MASK_FALSE) (_ bv1 64))) VALID))",
        "(define-fun inv1 () (_ BitVec 64) (fc_invert fc))",
        "(define-fun inv2 () (_ BitVec 64) (fc_invert inv1))",
        f"(define-fun has_contradictory_pair () Bool (or {' '.join(pair_checks)}))",
        "(assert (not (and "
        "(= inv2 fc) "
        f"(=> (= (bvand fc FC_MASK_TRUE) fc) (= (bvand fc inv1) {bv64(0)})) "
        f"(=> (= (bvand fc FC_MASK_FALSE) fc) (= (bvand fc inv1) {bv64(0)})) "
        "(= (fc_invert FC_MASK_TRUE) FC_MASK_FALSE) "
        "(= (fc_invert FC_MASK_FALSE) FC_MASK_TRUE) "
        f"(= (not (= (bvand fc inv1) {bv64(0)})) has_contradictory_pair))))",
    ]
    return run_z3_unsat("Theorem 7: FreeCond involutive invert()", lines)


def main() -> int:
    t_start = time.perf_counter()
    print(f"Using z3: {Z3_BIN}")
    timings: List[Tuple[str, float]] = [
        ("Theorem 1 (utf16_len)", prove_theorem_1()),
        ("Theorem 2 (escape_html/rtf)", prove_theorem_2()),
        ("Theorem 3 (french / ingest whole-function)", prove_theorem_3()),
        ("Theorem 4 (scan_tag_or_quote_flags whole-function)", prove_theorem_4()),
        ("Theorem 5 (csl::Atom)", prove_theorem_5()),
        ("Theorem 6 (CompiledCondSet)", prove_theorem_6()),
        ("Theorem 7 (FreeCond::invert)", prove_theorem_7()),
    ]
    total = time.perf_counter() - t_start
    print()
    for name, dt in timings:
        print(f"  {name:55s} {dt:8.3f}s")
    print(f"\nALL {len(timings)} FORMAL Z3 THEOREMS PROVED in {total:.3f}s")
    return 0


if __name__ == "__main__":
    sys.exit(main())
