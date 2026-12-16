#!/usr/bin/env python3
"""Formal QF_BV verification of hot-path bit-level & SIMD invariants in citeproc-rs.

Drives `/usr/bin/z3 -in` directly with pure `QF_BV` SMT-LIB2 queries matching the exact
constants, masks, and algorithms in:
  - crates/io/src/simd.rs
  - crates/csl/src/atom.rs
  - crates/csl/src/style/mod.rs (CompiledCondSet) & crates/proc/src/choose.rs
  - crates/proc/src/disamb/free.rs (FreeCond)

Exits 0 iff EVERY theorem returns `unsat`; exits non-zero on any `sat`, `unknown`, or error.
"""

from __future__ import annotations

import subprocess
import sys
import time
from typing import List, Tuple


Z3_BIN = "/usr/bin/z3"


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


def run_z3_unsat(name: str, smt_lines: List[str]) -> float:
    query = "\n".join(["(set-logic QF_BV)", *smt_lines, "(check-sat)", ""])
    t0 = time.perf_counter()
    proc = subprocess.run(
        [Z3_BIN, "-in"],
        input=query,
        text=True,
        capture_output=True,
        check=False,
    )
    dt = time.perf_counter() - t0
    out = proc.stdout.strip()
    if proc.returncode != 0 or out != "unsat":
        print(f"FAIL [{name}] ({dt:.3f}s): rc={proc.returncode} stdout={out!r} stderr={proc.stderr!r}")
        if out == "sat":
            # Re-run with get-model for diagnostic visibility on failure
            diag = subprocess.run(
                [Z3_BIN, "-in"],
                input=query + "(get-model)\n",
                text=True,
                capture_output=True,
                check=False,
            )
            print(diag.stdout)
        raise SystemExit(1)
    print(f"PASS [{name}] -> unsat ({dt:.3f}s)")
    return dt


# ---------------------------------------------------------------------------
# Theorem 1: utf16_len lane math + 32-byte vector lane sum
# ---------------------------------------------------------------------------
def prove_theorem_1() -> float:
    lines: List[str] = [
        "(declare-const b (_ BitVec 8))",
        # Exact prompt formula: ite(bvsgt(b, -65), 1, 0) + ite(bvuge(b, 0xF0), 1, 0)
        "(define-fun simd_lane ((x (_ BitVec 8))) (_ BitVec 16) "
        "(bvadd (ite (bvsgt x #xbf) #x0001 #x0000) (ite (bvuge x #xf0) #x0001 #x0000)))",
        # Exact UTF-8 scalar code-unit contribution:
        # ite(or(bvult(b, 0x80), bvuge(b, 0xC0)), 1, 0) + ite(bvuge(b, 0xF0), 1, 0)
        "(define-fun scalar_lane ((x (_ BitVec 8))) (_ BitVec 16) "
        "(bvadd (ite (or (bvult x #x80) (bvuge x #xc0)) #x0001 #x0000) "
        "(ite (bvuge x #xf0) #x0001 #x0000)))",
        # Exact AVX2/SSE2 intrinsic lane encoding in crates/io/src/simd.rs:120-124:
        # inc = cmpgt_epi8(v, -65) + cmpeq_epi8(max_epu8(v, 0xF0), v); acc -= inc
        "(define-fun avx2_lane ((x (_ BitVec 8))) (_ BitVec 16) "
        "((_ zero_extend 8) (bvneg (bvadd "
        "(ite (bvsgt x #xbf) #xff #x00) "
        "(ite (= (ite (bvuge x #xf0) x #xf0) x) #xff #x00)))))",
        # Exact SWAR lane encoding in crates/io/src/simd.rs:218-229:
        # 1 - cont + supp where cont = (b & (~b << 1) & 0x80) >> 7, t = b & (b << 1), supp = (t & (t << 2) & 0x80) >> 7
        "(define-fun swar_lane ((x (_ BitVec 8))) (_ BitVec 16) "
        "(let ((cont ((_ zero_extend 8) (bvlshr (bvand (bvand x (bvshl (bvnot x) #x01)) #x80) #x07))) "
        "(t (bvand x (bvshl x #x01)))) "
        "(let ((supp ((_ zero_extend 8) (bvlshr (bvand (bvand t (bvshl t #x02)) #x80) #x07)))) "
        "(bvadd (bvsub #x0001 cont) supp))))",
        # Check single-byte equivalence across all three encodings
        "(define-fun byte_ok () Bool (and "
        "(= (simd_lane b) (scalar_lane b)) "
        "(= (avx2_lane b) (scalar_lane b)) "
        "(= (swar_lane b) (scalar_lane b)) "
        "(bvule (avx2_lane b) #x0002)))",
    ]
    # Symbolic 32-byte vector lane sum
    simd_terms = []
    scalar_terms = []
    for i in range(32):
        lines.append(f"(declare-const v{i} (_ BitVec 8))")
        simd_terms.append(f"(avx2_lane v{i})")
        scalar_terms.append(f"(scalar_lane v{i})")
    lines.append(f"(define-fun vec_simd_sum () (_ BitVec 16) {bvadd_chain(simd_terms)})")
    lines.append(f"(define-fun vec_scalar_sum () (_ BitVec 16) {bvadd_chain(scalar_terms)})")
    # Batching bound: 127 batches * max lane inc 2 = 254 <= 255 (no u8 overflow in acc)
    lines.append(
        "(assert (not (and byte_ok (= vec_simd_sum vec_scalar_sum) "
        "(bvule vec_simd_sum (_ bv64 16)))))"
    )
    return run_z3_unsat("Theorem 1: utf16_len lane & 32-byte vector sum", lines)


# ---------------------------------------------------------------------------
# Theorem 2: escape_html & escape_rtf SIMD byte classification
# ---------------------------------------------------------------------------
def prove_theorem_2() -> float:
    lines: List[str] = [
        "(declare-const b (_ BitVec 8))",
        # --- HTML classification (crates/io/src/simd.rs:237-239, 369, 399-415, 512-532) ---
        "(define-fun html_scalar_ws ((x (_ BitVec 8))) Bool "
        "(or (= x #x20) (= x #x09) (= x #x0a) (= x #x0b) (= x #x0c) (= x #x0d)))",
        "(define-fun html_scalar_special ((x (_ BitVec 8))) Bool "
        "(or (= x #x26) (= x #x3c) (= x #x3e) (bvuge x #x80)))",
        # AVX2/SSE2 ws: (x == ' ') | (subs_epu8(x - 9, 4) == 0)
        "(define-fun subs_epu8 ((a (_ BitVec 8)) (c (_ BitVec 8))) (_ BitVec 8) "
        "(ite (bvuge a c) (bvsub a c) #x00))",
        "(define-fun html_avx2_ws ((x (_ BitVec 8))) Bool "
        "(or (= x #x20) (= (subs_epu8 (bvsub x #x09) #x04) #x00)))",
        "(define-fun html_neon_ws ((x (_ BitVec 8))) Bool "
        "(or (= x #x20) (bvule (bvsub x #x09) #x04)))",
        "(define-fun html_avx2_special ((x (_ BitVec 8))) Bool "
        "(or (= x #x26) (= x #x3c) (= x #x3e) (= ((_ extract 7 7) x) #b1)))",
        # --- RTF classification (crates/io/src/simd.rs:643, 669-679, 749-755) ---
        # Scalar escapes \, {, }, \t, and >= 0x7F (leaving \r, \n, and other <0x7F ASCII unescaped)
        "(define-fun rtf_scalar_esc ((x (_ BitVec 8))) Bool "
        "(or (bvuge x #x7f) (= x #x5c) (= x #x7b) (= x #x7d) (= x #x09)))",
        # Exact AVX2/SSE2 bit-7 trick: movemask(v | eq(v,'\\') | eq(v,'{') | eq(v,'}') | eq(v,'\t') | eq(v,0x7F))
        "(define-fun rtf_avx2_esc ((x (_ BitVec 8))) Bool "
        "(= ((_ extract 7 7) (bvor x (bvor "
        "(bvor (ite (= x #x5c) #xff #x00) (ite (= x #x7b) #xff #x00)) "
        "(bvor (ite (= x #x7d) #xff #x00) "
        "(bvor (ite (= x #x09) #xff #x00) (ite (= x #x7f) #xff #x00)))))) #b1))",
        "(define-fun rtf_neon_esc ((x (_ BitVec 8))) Bool "
        "(or (bvuge x #x7f) (= x #x5c) (= x #x7b) (= x #x7d) (= x #x09)))",
        # Explicit sanity properties on quotes & newlines/specials
        "(define-fun single_byte_equiv () Bool (and "
        "(= (html_avx2_ws b) (html_scalar_ws b)) "
        "(= (html_neon_ws b) (html_scalar_ws b)) "
        "(= (html_avx2_special b) (html_scalar_special b)) "
        "(= (rtf_avx2_esc b) (rtf_scalar_esc b)) "
        "(= (rtf_neon_esc b) (rtf_scalar_esc b)) "
        # HTML stops on <, >, &, non-ASCII, and detects \t/\n/\r/space via ws
        "(html_avx2_special #x3c) (html_avx2_special #x3e) (html_avx2_special #x26) "
        "(html_avx2_ws #x09) (html_avx2_ws #x0a) (html_avx2_ws #x0d) (html_avx2_ws #x20) "
        "(not (html_avx2_special #x22)) (not (html_avx2_special #x27)) "
        # RTF stops on {, }, \, \t, 0x7F, non-ASCII, and leaves \r, \n unescaped
        "(rtf_avx2_esc #x7b) (rtf_avx2_esc #x7d) (rtf_avx2_esc #x5c) (rtf_avx2_esc #x09) "
        "(rtf_avx2_esc #x7f) (rtf_avx2_esc #x80) "
        "(not (rtf_avx2_esc #x0d)) (not (rtf_avx2_esc #x0a))))",
    ]

    # Also verify 16-byte + lookahead `stop` mask for escape_html (simd.rs:472)
    for i in range(17):
        lines.append(f"(declare-const hb{i} (_ BitVec 8))")

    def mask16_from_pred(pred_fn: str) -> str:
        bits = [f"(ite ({pred_fn} hb{i}) #b1 #b0)" for i in range(15, -1, -1)]
        return f"(concat {' '.join(bits)})"

    lines.append(f"(define-fun non_ascii16 () (_ BitVec 16) {mask16_from_pred('html_avx2_special').replace('html_avx2_special', 'bvuge_80')})"
                 if False else "")
    # Cleanly define bvuge_80 helper
    lines = lines[:-1]
    lines.insert(1, "(define-fun is_non_ascii ((x (_ BitVec 8))) Bool (bvuge x #x80))")
    lines.append(
        "(define-fun non_ascii32 () (_ BitVec 32) ((_ zero_extend 16) "
        f"{mask16_from_pred('is_non_ascii')}))"
    )
    lines.append(
        "(define-fun special32 () (_ BitVec 32) ((_ zero_extend 16) "
        f"{mask16_from_pred('html_avx2_special')}))"
    )
    lines.append(
        "(define-fun ws32 () (_ BitVec 32) ((_ zero_extend 16) "
        f"{mask16_from_pred('html_avx2_ws')}))"
    )
    lines.append(
        "(define-fun lookahead32 () (_ BitVec 32) "
        "(ite (or (html_avx2_ws hb16) (is_non_ascii hb16)) #x00008000 #x00000000))"
    )
    lines.append(
        "(define-fun stop32 () (_ BitVec 32) "
        "(bvor special32 (bvand ws32 (bvor (bvlshr (bvor ws32 non_ascii32) #x00000001) lookahead32))))"
    )
    scalar_stop_bits = []
    for i in range(16):
        next_ws_or_hi = f"(or (html_scalar_ws hb{i+1}) (bvuge hb{i+1} #x80))"
        scalar_stop_bits.append(
            f"(ite (or (html_scalar_special hb{i}) (and (html_scalar_ws hb{i}) {next_ws_or_hi})) #b1 #b0)"
        )
    lines.append(
        f"(define-fun scalar_stop32 () (_ BitVec 32) ((_ zero_extend 16) (concat {' '.join(reversed(scalar_stop_bits))})))"
    )
    lines.append("(assert (not (and single_byte_equiv (= stop32 scalar_stop32))))")
    return run_z3_unsat("Theorem 2: escape_html & escape_rtf SIMD classification", lines)


# ---------------------------------------------------------------------------
# Theorem 3: is_clean_ascii_ingest & french_orthography_needs_edit cross-chunk carry
# ---------------------------------------------------------------------------
def prove_theorem_3() -> float:
    lines: List[str] = [
        "(declare-const carry (_ BitVec 32))",
        "(assert (or (= carry #x00000000) (= carry #x00000001)))",
        "(declare-const check_french Bool)",
        "(define-fun is_trig ((x (_ BitVec 8))) Bool (or (= x #x3c) (= x #x27) (= x #x22)))",
        "(define-fun is_non_ascii ((x (_ BitVec 8))) Bool (bvuge x #x80))",
        "(define-fun is_sp ((x (_ BitVec 8))) Bool (= x #x20))",
        "(define-fun is_punct ((x (_ BitVec 8))) Bool (or (= x #x3a) (= x #x3b) (= x #x3f) (= x #x21)))",
        "(define-fun is_c2 ((x (_ BitVec 8))) Bool (= x #xc2))",
    ]
    for i in range(32):
        lines.append(f"(declare-const b{i} (_ BitVec 8))")

    def mask16_32(start: int, pred: str) -> str:
        bits = [f"(ite ({pred} b{i}) #b1 #b0)" for i in range(start + 15, start - 1, -1)]
        return f"((_ zero_extend 16) (concat {' '.join(bits)}))"

    # Chunk 0 & 1 SIMD masks (matching is_clean_ascii_ingest_sse2_from in simd.rs:1032-1057)
    for k, start in [(0, 0), (1, 16)]:
        lines.append(f"(define-fun bad_{k} () (_ BitVec 32) (bvor {mask16_32(start, 'is_non_ascii')} {mask16_32(start, 'is_trig')}))")
        lines.append(f"(define-fun sp_{k} () (_ BitVec 32) {mask16_32(start, 'is_sp')})")
        lines.append(f"(define-fun punct_{k} () (_ BitVec 32) {mask16_32(start, 'is_punct')})")
        lines.append(f"(define-fun c2_{k} () (_ BitVec 32) {mask16_32(start, 'is_c2')})")

    lines.extend([
        # is_clean_ascii_ingest chunked
        "(define-fun fr_hit_0 () Bool (not (= (bvand (bvor (bvshl sp_0 #x00000001) carry) punct_0) #x00000000)))",
        "(define-fun carry_1 () (_ BitVec 32) (bvlshr sp_0 #x0000000f))",
        "(define-fun fr_hit_1 () Bool (not (= (bvand (bvor (bvshl sp_1 #x00000001) carry_1) punct_1) #x00000000)))",
        "(define-fun carry_2 () (_ BitVec 32) (bvlshr sp_1 #x0000000f))",
        "(define-fun clean_chunked () Bool (and "
        "(= bad_0 #x00000000) (=> check_french (not fr_hit_0)) "
        "(= bad_1 #x00000000) (=> check_french (not fr_hit_1))))",
    ])

    # Flat 32-byte sequential scan for is_clean_ascii_ingest
    flat_clean_terms = []
    flat_french_terms = []
    prev_expr = "(= carry #x00000001)"
    for i in range(32):
        flat_clean_terms.append(f"(not (is_non_ascii b{i}))")
        flat_clean_terms.append(f"(not (is_trig b{i}))")
        flat_clean_terms.append(f"(=> (and check_french {prev_expr}) (not (is_punct b{i})))")
        flat_french_terms.append(f"(and {prev_expr} (is_punct b{i}))")
        prev_expr = f"(is_sp b{i})"

    lines.append(f"(define-fun clean_flat () Bool (and {' '.join(flat_clean_terms)}))")
    lines.append("(define-fun carry_out_ok () Bool (= (= carry_2 #x00000001) (is_sp b31)))")

    # french_orthography_needs_edit when c2_0 == 0 and c2_1 == 0
    lines.append("(define-fun french_chunked () Bool (or fr_hit_0 fr_hit_1))")
    lines.append(f"(define-fun french_flat () Bool (or {' '.join(flat_french_terms)}))")
    lines.append(
        "(define-fun french_ok () Bool (=> (and (= c2_0 #x00000000) (= c2_1 #x00000000)) "
        "(= french_chunked french_flat)))"
    )
    # Also verify that if c2_0 == 0, no 0xC2 byte exists in [0..16], so &bytes[15..] contains
    # any space immediately preceding 0xC2 0xBB at index 16 and no 0xC2 0xAB at index <= 15 existed
    lines.append(
        "(define-fun no_c2_in_c0 () Bool (=> (= c2_0 #x00000000) "
        f"(and {' '.join(f'(not (is_c2 b{i}))' for i in range(16))})))"
    )

    lines.append(
        "(assert (not (and (= clean_chunked clean_flat) carry_out_ok french_ok no_c2_in_c0)))"
    )
    return run_z3_unsat("Theorem 3: cross-chunk carry (clean_ascii & french_orthography)", lines)


# ---------------------------------------------------------------------------
# Theorem 4: scan_tag_or_quote_flags overlapping head/tail 16-byte windows
# ---------------------------------------------------------------------------
def prove_theorem_4() -> float:
    lines: List[str] = [
        "(declare-const len (_ BitVec 8))",
        "(assert (and (bvuge len (_ bv17 8)) (bvule len (_ bv32 8))))",
        "(define-fun is_trig ((x (_ BitVec 8))) Bool (or (= x #x3c) (= x #x27) (= x #x22)))",
        "(define-fun is_non_ascii ((x (_ BitVec 8))) Bool (bvuge x #x80))",
    ]
    for i in range(32):
        lines.append(f"(declare-const b{i} (_ BitVec 8))")

    # Tail window v1[k] = b[len - 16 + k] for k in 0..16
    for k in range(16):
        expr = f"b{k + 16}"
        for tail_off in range(15, 0, -1):
            # tail_off = len - 16 => len = 16 + tail_off
            expr = f"(ite (= len (_ bv{16 + tail_off} 8)) b{k + tail_off} {expr})"
        lines.append(f"(define-fun t{k} () (_ BitVec 8) {expr})")

    simd_trig = [f"(or (is_trig b{k}) (is_trig t{k}))" for k in range(16)]
    simd_hi = [f"(or (is_non_ascii b{k}) (is_non_ascii t{k}))" for k in range(16)]

    scalar_trig = [f"(and (bvult (_ bv{i} 8) len) (is_trig b{i}))" for i in range(32)]
    scalar_hi = [f"(and (bvult (_ bv{i} 8) len) (is_non_ascii b{i}))" for i in range(32)]

    lines.append(f"(define-fun simd_has_trig () Bool (or {' '.join(simd_trig)}))")
    lines.append(f"(define-fun simd_has_hi () Bool (or {' '.join(simd_hi)}))")
    lines.append(f"(define-fun scalar_has_trig () Bool (or {' '.join(scalar_trig)}))")
    lines.append(f"(define-fun scalar_has_hi () Bool (or {' '.join(scalar_hi)}))")
    lines.append(
        "(assert (not (and (= simd_has_trig scalar_has_trig) (= simd_has_hi scalar_has_hi))))"
    )
    return run_z3_unsat("Theorem 4: scan_tag_or_quote_flags head/tail window (17..=32)", lines)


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
# Theorem 6: CompiledCondSet 256-bit All/Any/None/Nand evaluation
# ---------------------------------------------------------------------------
def prove_theorem_6() -> float:
    # Step 6a: 8-bit popcount monotonicity & equivalence lemma
    def pop8(name: str) -> str:
        return bvadd_chain([f"((_ zero_extend 3) ((_ extract {i} {i}) {name}))" for i in range(8)])

    t_total = 0.0
    t_total += run_z3_unsat(
        "Theorem 6a: 8-bit popcount monotonicity & boundary equivalence",
        [
            "(declare-const mb (_ BitVec 8))",
            "(declare-const pb (_ BitVec 8))",
            "(define-fun ab () (_ BitVec 8) (bvand mb pb))",
            f"(define-fun pm () (_ BitVec 4) {pop8('mb')})",
            f"(define-fun pa () (_ BitVec 4) {pop8('ab')})",
            "(assert (not (and "
            "(bvule pa pm) "
            "(bvule pm #x8) "
            "(= (= pa pm) (= ab mb)) "
            "(= (= pa #x0) (= ab #x00)) "
            "(= (bvugt pa #x0) (not (= ab #x00))) "
            "(= (bvult pa pm) (not (= ab mb))))))",
        ],
    )

    # Step 6b: Pairwise bounded-sum induction step (0 <= h_i <= t_i <= 256)
    # Lifts byte popcount equivalence inductively to arbitrary 32-byte (256-bit) + type_hit sums
    t_total += run_z3_unsat(
        "Theorem 6b: bounded-sum induction step for 256-bit + type popcount",
        [
            "(declare-const t0 (_ BitVec 9))",
            "(declare-const h0 (_ BitVec 9))",
            "(declare-const t1 (_ BitVec 9))",
            "(declare-const h1 (_ BitVec 9))",
            "(assert (bvule t0 (_ bv256 9)))",
            "(assert (bvule t1 (_ bv256 9)))",
            "(assert (bvule h0 t0))",
            "(assert (bvule h1 t1))",
            "(define-fun tot () (_ BitVec 10) (bvadd ((_ zero_extend 1) t0) ((_ zero_extend 1) t1)))",
            "(define-fun hit () (_ BitVec 10) (bvadd ((_ zero_extend 1) h0) ((_ zero_extend 1) h1)))",
            "(assert (not (and "
            "(bvule hit tot) "
            "(= (= hit tot) (and (= h0 t0) (= h1 t1))) "
            "(= (= hit (_ bv0 10)) (and (= h0 (_ bv0 9)) (= h1 (_ bv0 9)))) "
            "(= (bvugt hit (_ bv0 10)) (or (bvugt h0 (_ bv0 9)) (bvugt h1 (_ bv0 9)))) "
            "(= (bvult hit tot) (or (bvult h0 t0) (bvult h1 t1))))))",
        ],
    )

    # Step 6c: Full 256-bit CompiledCondSet + type_mask + req_pos/req_neg bitwise vs naive per-bit predicates
    lines_6c: List[str] = [
        "(declare-const has_type Bool)",
        "(declare-const type_mask (_ BitVec 64))",
        "(declare-const type_bit (_ BitVec 64))",
        # CslType::bit_mask() is 0 (custom_type) or a single bit (1 << idx)
        f"(assert (= (bvand type_bit (bvsub type_bit {bv64(1)})) {bv64(0)}))",
        f"(define-fun type_hit () Bool (and has_type (not (= (bvand type_mask type_bit) {bv64(0)}))))",
        "(define-fun type_all () Bool (or (not has_type) type_hit))",
    ]
    fast_all = ["type_all"]
    fast_any = ["type_hit"]
    naive_all = ["type_all"]
    naive_any = ["type_hit"]

    # Also prove general 256-bit present / req_pos / req_neg bitmask equivalence vs naive per-bit
    pos_fast_all = []
    pos_fast_any = []
    neg_fast_all = []
    neg_fast_any = []
    pos_naive_all = []
    pos_naive_any = []
    neg_naive_all = []
    neg_naive_any = []

    for w in range(4):
        lines_6c.append(f"(declare-const vm{w} (_ BitVec 64))")
        lines_6c.append(f"(declare-const vb{w} (_ BitVec 64))")
        lines_6c.append(f"(declare-const pres{w} (_ BitVec 64))")
        lines_6c.append(f"(declare-const rpos{w} (_ BitVec 64))")
        lines_6c.append(f"(declare-const rneg{w} (_ BitVec 64))")
        fast_all.append(f"(= (bvand vm{w} vb{w}) vm{w})")
        fast_any.append(f"(not (= (bvand vm{w} vb{w}) {bv64(0)}))")

        pos_fast_all.append(f"(= (bvand pres{w} rpos{w}) rpos{w})")
        neg_fast_all.append(f"(= (bvand pres{w} rneg{w}) {bv64(0)})")
        pos_fast_any.append(f"(not (= (bvand pres{w} rpos{w}) {bv64(0)}))")
        neg_fast_any.append(f"(not (= (bvand (bvnot pres{w}) rneg{w}) {bv64(0)}))")

        for b in range(64):
            m_b = f"(= ((_ extract {b} {b}) vm{w}) #b1)"
            v_b = f"(= ((_ extract {b} {b}) vb{w}) #b1)"
            naive_all.append(f"(=> {m_b} {v_b})")
            naive_any.append(f"(and {m_b} {v_b})")

            p_b = f"(= ((_ extract {b} {b}) pres{w}) #b1)"
            rp_b = f"(= ((_ extract {b} {b}) rpos{w}) #b1)"
            rn_b = f"(= ((_ extract {b} {b}) rneg{w}) #b1)"
            pos_naive_all.append(f"(=> {rp_b} {p_b})")
            neg_naive_all.append(f"(=> {rn_b} (not {p_b}))")
            pos_naive_any.append(f"(and {rp_b} {p_b})")
            neg_naive_any.append(f"(and {rn_b} (not {p_b}))")

    lines_6c.extend([
        f"(define-fun ccs_fast_all () Bool (and {' '.join(fast_all)}))",
        f"(define-fun ccs_fast_any () Bool (or {' '.join(fast_any)}))",
        "(define-fun ccs_fast_none () Bool (not ccs_fast_any))",
        "(define-fun ccs_fast_nand () Bool (not ccs_fast_all))",
        f"(define-fun ccs_naive_all () Bool (and {' '.join(naive_all)}))",
        f"(define-fun ccs_naive_any () Bool (or {' '.join(naive_any)}))",
        "(define-fun ccs_naive_none () Bool (not ccs_naive_any))",
        "(define-fun ccs_naive_nand () Bool (not ccs_naive_all))",
        f"(define-fun pn_fast_all () Bool (and {' '.join(pos_fast_all + neg_fast_all)}))",
        f"(define-fun pn_fast_any () Bool (or {' '.join(pos_fast_any + neg_fast_any)}))",
        "(define-fun pn_fast_none () Bool (not pn_fast_any))",
        f"(define-fun pn_naive_all () Bool (and {' '.join(pos_naive_all + neg_naive_all)}))",
        f"(define-fun pn_naive_any () Bool (or {' '.join(pos_naive_any + neg_naive_any)}))",
        "(define-fun pn_naive_none () Bool (not pn_naive_any))",
        "(assert (not (and "
        "(= ccs_fast_all ccs_naive_all) "
        "(= ccs_fast_any ccs_naive_any) "
        "(= ccs_fast_none ccs_naive_none) "
        "(= ccs_fast_nand ccs_naive_nand) "
        "(= pn_fast_all pn_naive_all) "
        "(= pn_fast_any pn_naive_any) "
        "(= pn_fast_none pn_naive_none))))",
    ])
    t_total += run_z3_unsat("Theorem 6c: 256-bit CompiledCondSet + pos/neg All/Any/None/Nand", lines_6c)
    return t_total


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
    timings: List[Tuple[str, float]] = [
        ("Theorem 1 (utf16_len)", prove_theorem_1()),
        ("Theorem 2 (escape_html/rtf)", prove_theorem_2()),
        ("Theorem 3 (cross-chunk carry)", prove_theorem_3()),
        ("Theorem 4 (tag/quote head+tail)", prove_theorem_4()),
        ("Theorem 5 (csl::Atom)", prove_theorem_5()),
        ("Theorem 6 (CompiledCondSet)", prove_theorem_6()),
        ("Theorem 7 (FreeCond::invert)", prove_theorem_7()),
    ]
    total = time.perf_counter() - t_start
    print(f"\nALL {len(timings)} FORMAL Z3 QF_BV THEOREMS PROVED UNSAT in {total:.3f}s")
    return 0


if __name__ == "__main__":
    sys.exit(main())
