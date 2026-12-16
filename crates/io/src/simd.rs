// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! Compact SIMD and SWAR hot-path string kernels for `citeproc-io`.
//!
//! All `unsafe` SIMD intrinsics in this crate are isolated in this module with
//! `#[cfg(not(miri))]` safe fallbacks, runtime AVX2 detection, baseline `x86_64` SSE2,
//! `aarch64` NEON, and `#[cfg(debug_assertions)]` scalar equivalence checks:
//! 1. 306-byte hierarchical superscript bitmap (`citeproc_js_superscript`)
//! 2. UTF-16 code-unit length (`utf16_len`)
//! 3. HTML and RTF text escaping (`escape_html*_into`, `escape_rtf*_into`)
//! 4. French orthography prefilter (`french_orthography_needs_edit`)
//! 5. Clean-ASCII ingest validator (`is_clean_ascii_ingest_bytes`)
//! 6. Flip-flopper tag/quote trigger scan (`scan_tag_or_quote_flags`)

use crate::unicode::sup_sub::lookup_decomposition;
use std::convert::TryInto;

trait EscapeDest {
    fn push_str(&mut self, s: &str);
}

impl EscapeDest for crate::String {
    #[inline(always)]
    fn push_str(&mut self, s: &str) {
        crate::String::push_str(self, s);
    }
}

impl EscapeDest for std::string::String {
    #[inline(always)]
    fn push_str(&mut self, s: &str) {
        std::string::String::push_str(self, s);
    }
}

// ---------------------------------------------------------------------------
// 1. Hierarchical superscript bitmap (50 + 256 = 306 bytes)
// ---------------------------------------------------------------------------

const SUPERSCRIPT_PAGE_SLOT: [u8; 50] = [
    1, 0, 2, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0,
    0, 5, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 7,
];

const SUPERSCRIPT_PAGES: [[u64; 4]; 8] = [
    [0, 0, 0, 0],
    [0, 0, 0x060C_0400_0000_0000, 0],
    [0, 0, 0x01FF_0000_0000_0000, 0x0000_001F_0000_0003],
    [0, 0, 0, 0x0000_0060_0000_0000],
    [0xF7FF_7000_0000_0000, 0x0000_0003_FFFF_BFFF, 0, 0],
    [0, 0xFFF3_0000_0000_0000, 0, 0],
    [0x0000_0005_0000_0000, 0, 0, 0],
    [0, 0, 0x0000_0000_FFFC_0000, 0],
];

/// O(1) lookup matching `citeproc-js`'s `CSL.SUPERSCRIPTS_REGEXP`.
#[inline]
pub fn citeproc_js_superscript(c: char) -> Option<&'static str> {
    let cp = c as u32;
    if !(0xAA..=0x319F).contains(&cp) {
        return None;
    }
    let slot = SUPERSCRIPT_PAGE_SLOT[(cp >> 8) as usize] as usize;
    ((SUPERSCRIPT_PAGES[slot][((cp >> 6) & 3) as usize] >> (cp & 63)) & 1 != 0)
        .then(|| lookup_decomposition(c))
}

// ---------------------------------------------------------------------------
// 2. UTF-16 code-unit length
// ---------------------------------------------------------------------------

/// Returns the number of UTF-16 code units in `s` (`s.encode_utf16().count()`).
#[inline]
pub fn utf16_len(s: &str) -> usize {
    let bytes = s.as_bytes();
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    {
        if bytes.len() >= 32 && std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: Runtime check confirmed AVX2 support on x86_64.
            let res = unsafe { utf16_len_avx2(bytes) };
            #[cfg(debug_assertions)]
            debug_assert_eq!(res, s.encode_utf16().count());
            return res;
        }
        if bytes.len() >= 16 {
            // SAFETY: SSE2 is guaranteed baseline on x86_64.
            let res = unsafe { utf16_len_sse2(bytes) };
            #[cfg(debug_assertions)]
            debug_assert_eq!(res, s.encode_utf16().count());
            return res;
        }
    }
    #[cfg(all(target_arch = "aarch64", not(miri)))]
    if bytes.len() >= 16 {
        // SAFETY: NEON is guaranteed baseline on AArch64.
        let res = unsafe { utf16_len_neon(bytes) };
        #[cfg(debug_assertions)]
        debug_assert_eq!(res, s.encode_utf16().count());
        return res;
    }
    utf16_len_swar(bytes)
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[target_feature(enable = "avx2")]
unsafe fn utf16_len_avx2(bytes: &[u8]) -> usize {
    use core::arch::x86_64::*;
    let (len, ptr) = (bytes.len(), bytes.as_ptr());
    let (m65, f0, zero) = (
        _mm256_set1_epi8(-65i8),
        _mm256_set1_epi8(0xF0u8 as i8),
        _mm256_setzero_si256(),
    );
    let (mut total, mut acc, mut batch, mut i) = (zero, zero, 0usize, 0usize);
    while i + 32 <= len {
        // SAFETY: `i + 32 <= len` keeps the unaligned 32-byte load in bounds of `bytes`.
        let v = unsafe { _mm256_loadu_si256(ptr.add(i) as *const __m256i) };
        let inc = _mm256_add_epi8(
            _mm256_cmpgt_epi8(v, m65),
            _mm256_cmpeq_epi8(_mm256_max_epu8(v, f0), v),
        );
        acc = _mm256_sub_epi8(acc, inc);
        i += 32;
        batch += 1;
        if batch == 127 {
            total = _mm256_add_epi64(total, _mm256_sad_epu8(acc, zero));
            acc = zero;
            batch = 0;
        }
    }
    if batch > 0 {
        total = _mm256_add_epi64(total, _mm256_sad_epu8(acc, zero));
    }
    let s128 = _mm_add_epi64(
        _mm256_castsi256_si128(total),
        _mm256_extracti128_si256::<1>(total),
    );
    (_mm_cvtsi128_si64(_mm_add_epi64(s128, _mm_unpackhi_epi64(s128, s128))) as u64 as usize)
        + utf16_len_swar(&bytes[i..])
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
unsafe fn utf16_len_sse2(bytes: &[u8]) -> usize {
    use core::arch::x86_64::*;
    let (len, ptr) = (bytes.len(), bytes.as_ptr());
    let (m65, f0, zero) = (
        _mm_set1_epi8(-65i8),
        _mm_set1_epi8(0xF0u8 as i8),
        _mm_setzero_si128(),
    );
    let (mut total, mut acc, mut batch, mut i) = (zero, zero, 0usize, 0usize);
    while i + 16 <= len {
        // SAFETY: `i + 16 <= len` keeps the unaligned 16-byte load in bounds of `bytes`.
        let v = unsafe { _mm_loadu_si128(ptr.add(i) as *const __m128i) };
        let inc = _mm_add_epi8(
            _mm_cmpgt_epi8(v, m65),
            _mm_cmpeq_epi8(_mm_max_epu8(v, f0), v),
        );
        acc = _mm_sub_epi8(acc, inc);
        i += 16;
        batch += 1;
        if batch == 127 {
            total = _mm_add_epi64(total, _mm_sad_epu8(acc, zero));
            acc = zero;
            batch = 0;
        }
    }
    if batch > 0 {
        total = _mm_add_epi64(total, _mm_sad_epu8(acc, zero));
    }
    (_mm_cvtsi128_si64(_mm_add_epi64(total, _mm_unpackhi_epi64(total, total))) as u64 as usize)
        + utf16_len_swar(&bytes[i..])
}

#[cfg(all(target_arch = "aarch64", not(miri)))]
unsafe fn utf16_len_neon(bytes: &[u8]) -> usize {
    use core::arch::aarch64::*;
    let (len, ptr) = (bytes.len(), bytes.as_ptr());
    let m65 = vdupq_n_s8(-65);
    let f0 = vdupq_n_u8(0xF0);
    let mut total: usize = 0;
    let mut acc = vdupq_n_u8(0);
    let mut batch = 0usize;
    let mut i = 0usize;
    while i + 16 <= len {
        // SAFETY: `i + 16 <= len` keeps the 16-byte load in bounds of `bytes`.
        let v = unsafe { vld1q_u8(ptr.add(i)) };
        let lead = vcgtq_s8(vreinterpretq_s8_u8(v), m65);
        let supp = vcgeq_u8(v, f0);
        // Each byte contributes (0, 1, or 2): (v > -65 ? 1 : 0) + (v >= 0xF0 ? 1 : 0).
        let inc = vsubq_u8(vsubq_u8(vdupq_n_u8(0), lead), supp);
        acc = vaddq_u8(acc, inc);
        i += 16;
        batch += 1;
        if batch == 127 {
            total += vaddvq_u16(vpaddlq_u8(acc)) as usize;
            acc = vdupq_n_u8(0);
            batch = 0;
        }
    }
    if batch > 0 {
        total += vaddvq_u16(vpaddlq_u8(acc)) as usize;
    }
    total + utf16_len_swar(&bytes[i..])
}

#[inline]
fn utf16_len_swar(bytes: &[u8]) -> usize {
    let (mut cont, mut supp) = (0usize, 0usize);
    let mut chunks = bytes.chunks_exact(8);
    for chunk in &mut chunks {
        let w = u64::from_ne_bytes(chunk.try_into().unwrap());
        if (w & 0x8080_8080_8080_8080) == 0 {
            continue;
        }
        let t = w & (w << 1);
        cont += (w & (!w << 1) & 0x8080_8080_8080_8080).count_ones() as usize;
        supp += (t & (t << 2) & 0x8080_8080_8080_8080).count_ones() as usize;
    }
    for &b in chunks.remainder() {
        if (b as i8) <= -65 {
            cont += 1;
        } else if b >= 0xF0 {
            supp += 1;
        }
    }
    bytes.len() - cont + supp
}

// ---------------------------------------------------------------------------
// 3. HTML & RTF text escaping
// ---------------------------------------------------------------------------

#[inline(always)]
fn is_ascii_js_space(b: u8) -> bool {
    b == b' ' || b.wrapping_sub(9) <= 4
}

#[inline(always)]
fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{0B}'
            | '\u{0C}'
            | '\r'
            | ' '
            | '\u{A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

#[inline(always)]
fn push_esc<D: EscapeDest>(
    s: &str,
    plain: &mut usize,
    i: usize,
    next: usize,
    esc: &str,
    out: &mut D,
) -> usize {
    if *plain < i {
        out.push_str(&s[*plain..i]);
    }
    out.push_str(esc);
    *plain = next;
    next
}

#[inline]
pub fn escape_html_into(s: &str, out: &mut crate::String) {
    escape_html_impl(s, out);
}

#[inline]
pub fn escape_html_std_into(s: &str, out: &mut std::string::String) {
    escape_html_impl(s, out);
}

#[inline]
fn escape_html_impl<D: EscapeDest>(s: &str, out: &mut D) {
    if s.is_empty() {
        return;
    }
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    {
        if s.len() >= 32 && std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: Runtime check confirmed AVX2 support on x86_64.
            unsafe { escape_html_avx2(s, out) };
            return;
        }
        if s.len() >= 16 {
            // SAFETY: SSE2 is guaranteed baseline on x86_64.
            unsafe { escape_html_sse2_from(s, 0, 0, out) };
            return;
        }
    }
    #[cfg(all(target_arch = "aarch64", not(miri)))]
    if s.len() >= 16 {
        // SAFETY: NEON is guaranteed baseline on AArch64.
        unsafe { escape_html_neon(s, out) };
        return;
    }
    escape_html_scalar_from(s, 0, 0, out);
}

#[inline(always)]
fn handle_html_stop<D: EscapeDest>(s: &str, i: &mut usize, plain: &mut usize, out: &mut D) {
    let bytes = s.as_bytes();
    let len = bytes.len();
    match bytes[*i] {
        b'&' => *i = push_esc(s, plain, *i, *i + 1, "&#38;", out),
        b'<' => *i = push_esc(s, plain, *i, *i + 1, "&#60;", out),
        b'>' => *i = push_esc(s, plain, *i, *i + 1, "&#62;", out),
        b if b < 0x80 && is_ascii_js_space(b) => {
            let n = *i + 1;
            let nl = if n >= len {
                None
            } else if bytes[n] < 0x80 {
                is_ascii_js_space(bytes[n]).then_some(1)
            } else {
                s[n..]
                    .chars()
                    .next()
                    .filter(|&c| is_js_space(c))
                    .map(char::len_utf8)
            };
            *i = nl.map_or(n, |k| push_esc(s, plain, *i, n + k, "\u{A0} ", out));
        }
        b if b < 0x80 => *i += 1,
        _ => {
            while *i < len && bytes[*i] >= 0x80 {
                let c = s[*i..].chars().next().unwrap();
                let next_i = *i + c.len_utf8();
                if is_js_space(c) {
                    if let Some(nc) = s[next_i..].chars().next().filter(|&nc| is_js_space(nc)) {
                        *i = push_esc(s, plain, *i, next_i + nc.len_utf8(), "\u{A0} ", out);
                        continue;
                    }
                } else if let Some(sup) = citeproc_js_superscript(c) {
                    if *plain < *i {
                        out.push_str(&s[*plain..*i]);
                    }
                    out.push_str("<sup>");
                    out.push_str(sup);
                    out.push_str("</sup>");
                    *plain = next_i;
                }
                *i = next_i;
            }
        }
    }
}

#[inline]
fn escape_html_scalar_from<D: EscapeDest>(s: &str, mut i: usize, mut plain: usize, out: &mut D) {
    let bytes = s.as_bytes();
    while i < bytes.len() {
        let b = bytes[i];
        if b < 0x80 && !matches!(b, b'&' | b'<' | b'>') && !is_ascii_js_space(b) {
            i += 1;
            continue;
        }
        handle_html_stop(s, &mut i, &mut plain, out);
    }
    if plain < bytes.len() {
        out.push_str(&s[plain..]);
    }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[target_feature(enable = "avx2")]
unsafe fn escape_html_avx2<D: EscapeDest>(s: &str, out: &mut D) {
    use core::arch::x86_64::*;
    let (bytes, len, ptr, mut i, mut plain) = (s.as_bytes(), s.len(), s.as_ptr(), 0usize, 0usize);
    let (eq_amp, eq_lt, eq_gt) = (
        _mm256_set1_epi8(b'&' as i8),
        _mm256_set1_epi8(b'<' as i8),
        _mm256_set1_epi8(b'>' as i8),
    );
    let (eq_sp, nine, four, zero) = (
        _mm256_set1_epi8(b' ' as i8),
        _mm256_set1_epi8(9),
        _mm256_set1_epi8(4),
        _mm256_setzero_si256(),
    );
    while i + 32 <= len {
        // SAFETY: `i + 32 <= len`, and `i` is always maintained on a valid UTF-8 char boundary.
        let v = unsafe { _mm256_loadu_si256(ptr.add(i) as *const __m256i) };
        let non_ascii = _mm256_movemask_epi8(v) as u32;
        let special = (_mm256_movemask_epi8(_mm256_or_si256(
            _mm256_cmpeq_epi8(v, eq_amp),
            _mm256_or_si256(_mm256_cmpeq_epi8(v, eq_lt), _mm256_cmpeq_epi8(v, eq_gt)),
        )) as u32)
            | non_ascii;
        let ws = _mm256_movemask_epi8(_mm256_or_si256(
            _mm256_cmpeq_epi8(v, eq_sp),
            _mm256_cmpeq_epi8(_mm256_subs_epu8(_mm256_sub_epi8(v, nine), four), zero),
        )) as u32;
        let lookahead =
            if i + 32 < len && (is_ascii_js_space(bytes[i + 32]) || bytes[i + 32] >= 0x80) {
                1u32 << 31
            } else {
                0
            };
        let stop = special | (ws & (((ws | non_ascii) >> 1) | lookahead));
        if stop == 0 {
            i += 32;
            continue;
        }
        i += stop.trailing_zeros() as usize;
        handle_html_stop(s, &mut i, &mut plain, out);
    }
    if i + 16 <= len {
        // SAFETY: SSE2 is baseline on x86_64 and `i` is a valid UTF-8 char boundary.
        unsafe { escape_html_sse2_from(s, i, plain, out) };
    } else {
        escape_html_scalar_from(s, i, plain, out);
    }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
unsafe fn escape_html_sse2_from<D: EscapeDest>(
    s: &str,
    mut i: usize,
    mut plain: usize,
    out: &mut D,
) {
    use core::arch::x86_64::*;
    let (bytes, len, ptr) = (s.as_bytes(), s.len(), s.as_ptr());
    let (eq_amp, eq_lt, eq_gt) = (
        _mm_set1_epi8(b'&' as i8),
        _mm_set1_epi8(b'<' as i8),
        _mm_set1_epi8(b'>' as i8),
    );
    let (eq_sp, nine, four, zero) = (
        _mm_set1_epi8(b' ' as i8),
        _mm_set1_epi8(9),
        _mm_set1_epi8(4),
        _mm_setzero_si128(),
    );
    while i + 16 <= len {
        // SAFETY: `i + 16 <= len`, and `i` is always maintained on a valid UTF-8 char boundary.
        let v = unsafe { _mm_loadu_si128(ptr.add(i) as *const __m128i) };
        let non_ascii = (_mm_movemask_epi8(v) as u32) & 0xFFFF;
        let special = ((_mm_movemask_epi8(_mm_or_si128(
            _mm_cmpeq_epi8(v, eq_amp),
            _mm_or_si128(_mm_cmpeq_epi8(v, eq_lt), _mm_cmpeq_epi8(v, eq_gt)),
        )) as u32)
            & 0xFFFF)
            | non_ascii;
        let ws = (_mm_movemask_epi8(_mm_or_si128(
            _mm_cmpeq_epi8(v, eq_sp),
            _mm_cmpeq_epi8(_mm_subs_epu8(_mm_sub_epi8(v, nine), four), zero),
        )) as u32)
            & 0xFFFF;
        let lookahead =
            if i + 16 < len && (is_ascii_js_space(bytes[i + 16]) || bytes[i + 16] >= 0x80) {
                1u32 << 15
            } else {
                0
            };
        let stop = special | (ws & (((ws | non_ascii) >> 1) | lookahead));
        if stop == 0 {
            i += 16;
            continue;
        }
        i += stop.trailing_zeros() as usize;
        handle_html_stop(s, &mut i, &mut plain, out);
    }
    escape_html_scalar_from(s, i, plain, out);
}

#[cfg(all(target_arch = "aarch64", not(miri)))]
unsafe fn neon_bitmask16(v: core::arch::aarch64::uint8x16_t) -> u16 {
    use core::arch::aarch64::*;
    const MASK: [u8; 16] = [
        0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40,
        0x80,
    ];
    // SAFETY: `MASK` is a static 16-byte array.
    let weights = unsafe { vld1q_u8(MASK.as_ptr()) };
    let bits = vandq_u8(v, weights);
    let lo = vaddv_u8(vget_low_u8(bits)) as u16;
    let hi = vaddv_u8(vget_high_u8(bits)) as u16;
    lo | (hi << 8)
}

#[cfg(all(target_arch = "aarch64", not(miri)))]
unsafe fn escape_html_neon<D: EscapeDest>(s: &str, out: &mut D) {
    use core::arch::aarch64::*;
    let (bytes, len, ptr, mut i, mut plain) = (s.as_bytes(), s.len(), s.as_ptr(), 0usize, 0usize);
    let (eq_amp, eq_lt, eq_gt, hi_bit) = (
        vdupq_n_u8(b'&'),
        vdupq_n_u8(b'<'),
        vdupq_n_u8(b'>'),
        vdupq_n_u8(0x80),
    );
    let (eq_sp, nine, four) = (vdupq_n_u8(b' '), vdupq_n_u8(9), vdupq_n_u8(4));
    while i + 16 <= len {
        // SAFETY: `i + 16 <= len`, and `i` is always maintained on a valid UTF-8 char boundary.
        let v = unsafe { vld1q_u8(ptr.add(i)) };
        let non_ascii_v = vcgeq_u8(v, hi_bit);
        let special_v = vorrq_u8(
            non_ascii_v,
            vorrq_u8(vceqq_u8(v, eq_amp), vorrq_u8(vceqq_u8(v, eq_lt), vceqq_u8(v, eq_gt))),
        );
        let ws_v = vorrq_u8(vceqq_u8(v, eq_sp), vcleq_u8(vsubq_u8(v, nine), four));
        // SAFETY: NEON helper converts 0x00/0xFF lane mask into a 16-bit mask.
        let (non_ascii, special, ws) = unsafe {
            (
                neon_bitmask16(non_ascii_v) as u32,
                neon_bitmask16(special_v) as u32,
                neon_bitmask16(ws_v) as u32,
            )
        };
        let lookahead =
            if i + 16 < len && (is_ascii_js_space(bytes[i + 16]) || bytes[i + 16] >= 0x80) {
                1u32 << 15
            } else {
                0
            };
        let stop = special | (ws & (((ws | non_ascii) >> 1) | lookahead));
        if stop == 0 {
            i += 16;
            continue;
        }
        i += stop.trailing_zeros() as usize;
        handle_html_stop(s, &mut i, &mut plain, out);
    }
    escape_html_scalar_from(s, i, plain, out);
}

#[inline]
pub fn escape_rtf_into(s: &str, out: &mut crate::String) {
    escape_rtf_impl(s, out);
}

#[inline]
pub fn escape_rtf_std_into(s: &str, out: &mut std::string::String) {
    escape_rtf_impl(s, out);
}

#[inline]
fn escape_rtf_impl<D: EscapeDest>(s: &str, out: &mut D) {
    if s.is_empty() {
        return;
    }
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    {
        if s.len() >= 32 && std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: Runtime check confirmed AVX2 support on x86_64.
            unsafe { escape_rtf_avx2(s, out) };
            return;
        }
        if s.len() >= 16 {
            // SAFETY: SSE2 is guaranteed baseline on x86_64.
            unsafe { escape_rtf_sse2_from(s, 0, 0, out) };
            return;
        }
    }
    #[cfg(all(target_arch = "aarch64", not(miri)))]
    if s.len() >= 16 {
        // SAFETY: NEON is guaranteed baseline on AArch64.
        unsafe { escape_rtf_neon(s, out) };
        return;
    }
    escape_rtf_scalar_from(s, 0, 0, out);
}

#[inline]
fn push_rtf_unicode_escape<D: EscapeDest>(c: char, out: &mut D) {
    let mut utf16 = [0u16; 2];
    for &unit in c.encode_utf16(&mut utf16).iter() {
        let (mut buf, mut n, mut pos) = ([0u8; 16], unit, 14usize);
        buf[14..16].copy_from_slice(b"{}");
        loop {
            pos -= 1;
            buf[pos] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        buf[pos - 6..pos].copy_from_slice(b"\\uc0\\u");
        // SAFETY: `buf[pos - 6..16]` contains only ASCII bytes.
        out.push_str(unsafe { core::str::from_utf8_unchecked(&buf[pos - 6..16]) });
    }
}

#[inline(always)]
fn handle_rtf_stop<D: EscapeDest>(s: &str, i: &mut usize, plain: &mut usize, out: &mut D) {
    let bytes = s.as_bytes();
    if *plain < *i {
        out.push_str(&s[*plain..*i]);
    }
    if bytes[*i] < 0x7f {
        out.push_str(match bytes[*i] {
            b'\\' => "\\\\",
            b'{' => "\\{",
            b'}' => "\\}",
            b'\t' => "\\tab{}",
            _ => unreachable!(),
        });
        *i += 1;
    } else {
        while *i < bytes.len() && bytes[*i] >= 0x7f {
            let c = s[*i..].chars().next().unwrap();
            *i += c.len_utf8();
            if let Some(sup) = citeproc_js_superscript(c) {
                out.push_str("\\super ");
                for sc in sup.chars() {
                    if (sc as u32) >= 0x7f {
                        push_rtf_unicode_escape(sc, out);
                    } else {
                        // SAFETY: `(sc as u32) < 0x7f` is a single ASCII byte.
                        out.push_str(unsafe { core::str::from_utf8_unchecked(&[sc as u8]) });
                    }
                }
                out.push_str("\\nosupersub{}");
            } else {
                push_rtf_unicode_escape(c, out);
            }
        }
    }
    *plain = *i;
}

#[inline]
fn escape_rtf_scalar_from<D: EscapeDest>(s: &str, mut i: usize, mut plain: usize, out: &mut D) {
    let bytes = s.as_bytes();
    while i < bytes.len() {
        let b = bytes[i];
        if b < 0x7f && !matches!(b, b'\\' | b'{' | b'}' | b'\t') {
            i += 1;
            continue;
        }
        handle_rtf_stop(s, &mut i, &mut plain, out);
    }
    if plain < bytes.len() {
        out.push_str(&s[plain..]);
    }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[target_feature(enable = "avx2")]
unsafe fn escape_rtf_avx2<D: EscapeDest>(s: &str, out: &mut D) {
    use core::arch::x86_64::*;
    let (len, ptr, mut i, mut plain) = (s.len(), s.as_ptr(), 0usize, 0usize);
    let (bs, lb, rb, tab, del) = (
        _mm256_set1_epi8(b'\\' as i8),
        _mm256_set1_epi8(b'{' as i8),
        _mm256_set1_epi8(b'}' as i8),
        _mm256_set1_epi8(b'\t' as i8),
        _mm256_set1_epi8(0x7Fi8),
    );
    while i + 32 <= len {
        // SAFETY: `i + 32 <= len`, and `i` is always maintained on a valid UTF-8 char boundary.
        let v = unsafe { _mm256_loadu_si256(ptr.add(i) as *const __m256i) };
        let m = _mm256_or_si256(
            v,
            _mm256_or_si256(
                _mm256_or_si256(_mm256_cmpeq_epi8(v, bs), _mm256_cmpeq_epi8(v, lb)),
                _mm256_or_si256(
                    _mm256_cmpeq_epi8(v, rb),
                    _mm256_or_si256(_mm256_cmpeq_epi8(v, tab), _mm256_cmpeq_epi8(v, del)),
                ),
            ),
        );
        let mask = _mm256_movemask_epi8(m) as u32;
        if mask == 0 {
            i += 32;
            continue;
        }
        i += mask.trailing_zeros() as usize;
        handle_rtf_stop(s, &mut i, &mut plain, out);
    }
    if i + 16 <= len {
        // SAFETY: SSE2 is baseline on x86_64 and `i` is a valid UTF-8 char boundary.
        unsafe { escape_rtf_sse2_from(s, i, plain, out) };
    } else {
        escape_rtf_scalar_from(s, i, plain, out);
    }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
unsafe fn escape_rtf_sse2_from<D: EscapeDest>(
    s: &str,
    mut i: usize,
    mut plain: usize,
    out: &mut D,
) {
    use core::arch::x86_64::*;
    let (len, ptr) = (s.len(), s.as_ptr());
    let (bs, lb, rb, tab, del) = (
        _mm_set1_epi8(b'\\' as i8),
        _mm_set1_epi8(b'{' as i8),
        _mm_set1_epi8(b'}' as i8),
        _mm_set1_epi8(b'\t' as i8),
        _mm_set1_epi8(0x7Fi8),
    );
    while i + 16 <= len {
        // SAFETY: `i + 16 <= len`, and `i` is always maintained on a valid UTF-8 char boundary.
        let v = unsafe { _mm_loadu_si128(ptr.add(i) as *const __m128i) };
        let m = _mm_or_si128(
            v,
            _mm_or_si128(
                _mm_or_si128(_mm_cmpeq_epi8(v, bs), _mm_cmpeq_epi8(v, lb)),
                _mm_or_si128(
                    _mm_cmpeq_epi8(v, rb),
                    _mm_or_si128(_mm_cmpeq_epi8(v, tab), _mm_cmpeq_epi8(v, del)),
                ),
            ),
        );
        let mask = (_mm_movemask_epi8(m) as u32) & 0xFFFF;
        if mask == 0 {
            i += 16;
            continue;
        }
        i += mask.trailing_zeros() as usize;
        handle_rtf_stop(s, &mut i, &mut plain, out);
    }
    escape_rtf_scalar_from(s, i, plain, out);
}

#[cfg(all(target_arch = "aarch64", not(miri)))]
unsafe fn escape_rtf_neon<D: EscapeDest>(s: &str, out: &mut D) {
    use core::arch::aarch64::*;
    let (len, ptr, mut i, mut plain) = (s.len(), s.as_ptr(), 0usize, 0usize);
    let (bs, lb, rb, tab, del) = (
        vdupq_n_u8(b'\\'),
        vdupq_n_u8(b'{'),
        vdupq_n_u8(b'}'),
        vdupq_n_u8(b'\t'),
        vdupq_n_u8(0x7F),
    );
    while i + 16 <= len {
        // SAFETY: `i + 16 <= len`, and `i` is always maintained on a valid UTF-8 char boundary.
        let v = unsafe { vld1q_u8(ptr.add(i)) };
        let m = vorrq_u8(
            vcgeq_u8(v, del),
            vorrq_u8(
                vorrq_u8(vceqq_u8(v, bs), vceqq_u8(v, lb)),
                vorrq_u8(vceqq_u8(v, rb), vceqq_u8(v, tab)),
            ),
        );
        // SAFETY: NEON helper converts 0x00/0xFF lane mask into a 16-bit mask.
        let mask = unsafe { neon_bitmask16(m) } as u32;
        if mask == 0 {
            i += 16;
            continue;
        }
        i += mask.trailing_zeros() as usize;
        handle_rtf_stop(s, &mut i, &mut plain, out);
    }
    escape_rtf_scalar_from(s, i, plain, out);
}

// ---------------------------------------------------------------------------
// 4. French orthography prefilter
// ---------------------------------------------------------------------------

#[inline]
fn french_orthography_needs_edit_scalar(bytes: &[u8]) -> bool {
    let len = bytes.len();
    if len < 2 {
        return false;
    }
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b':' | b';' | b'?' | b'!' if i > 0 && bytes[i - 1] == b' ' => return true,
            0xC2 if i + 1 < len => {
                let next = bytes[i + 1];
                if (next == 0xBB && i > 0 && bytes[i - 1] == b' ')
                    || (next == 0xAB && i + 2 < len && bytes[i + 2] == b' ')
                {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Fast prefilter for [`crate::output::micro_html::french_orthography`].
#[inline]
pub fn french_orthography_needs_edit(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() < 2 {
        return false;
    }
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    {
        let res = if bytes.len() >= 32 && std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: Runtime check confirmed AVX2 support on x86_64.
            unsafe { french_orthography_needs_edit_avx2(bytes) }
        } else if bytes.len() >= 16 {
            // SAFETY: SSE2 is guaranteed baseline on x86_64.
            unsafe { french_orthography_needs_edit_sse2(bytes) }
        } else {
            french_orthography_needs_edit_scalar(bytes)
        };
        #[cfg(debug_assertions)]
        debug_assert_eq!(res, french_orthography_needs_edit_scalar(bytes));
        return res;
    }
    #[cfg(not(all(target_arch = "x86_64", not(miri))))]
    french_orthography_needs_edit_scalar(bytes)
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[target_feature(enable = "avx2")]
unsafe fn french_orthography_needs_edit_avx2(bytes: &[u8]) -> bool {
    use core::arch::x86_64::*;
    let (len, ptr) = (bytes.len(), bytes.as_ptr());
    let (eq_sp, eq_colon, eq_semi, eq_q, eq_bang, eq_c2) = (
        _mm256_set1_epi8(b' ' as i8),
        _mm256_set1_epi8(b':' as i8),
        _mm256_set1_epi8(b';' as i8),
        _mm256_set1_epi8(b'?' as i8),
        _mm256_set1_epi8(b'!' as i8),
        _mm256_set1_epi8(0xC2u8 as i8),
    );
    let mut prev_space = 0u32;
    let mut i = 0usize;
    while i + 32 <= len {
        // SAFETY: `i + 32 <= len` keeps the unaligned 32-byte load in bounds of `bytes`.
        let v = unsafe { _mm256_loadu_si256(ptr.add(i) as *const __m256i) };
        let c2_mask = _mm256_movemask_epi8(_mm256_cmpeq_epi8(v, eq_c2)) as u32;
        if c2_mask != 0 {
            return french_orthography_needs_edit_scalar(&bytes[i.saturating_sub(1)..]);
        }
        let sp_mask = _mm256_movemask_epi8(_mm256_cmpeq_epi8(v, eq_sp)) as u32;
        let punct = _mm256_or_si256(
            _mm256_or_si256(_mm256_cmpeq_epi8(v, eq_colon), _mm256_cmpeq_epi8(v, eq_semi)),
            _mm256_or_si256(_mm256_cmpeq_epi8(v, eq_q), _mm256_cmpeq_epi8(v, eq_bang)),
        );
        let punct_mask = _mm256_movemask_epi8(punct) as u32;
        if (((sp_mask << 1) | prev_space) & punct_mask) != 0 {
            return true;
        }
        prev_space = sp_mask >> 31;
        i += 32;
    }
    french_orthography_needs_edit_scalar(&bytes[i.saturating_sub(1)..])
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
unsafe fn french_orthography_needs_edit_sse2(bytes: &[u8]) -> bool {
    use core::arch::x86_64::*;
    let (len, ptr) = (bytes.len(), bytes.as_ptr());
    let (eq_sp, eq_colon, eq_semi, eq_q, eq_bang, eq_c2) = (
        _mm_set1_epi8(b' ' as i8),
        _mm_set1_epi8(b':' as i8),
        _mm_set1_epi8(b';' as i8),
        _mm_set1_epi8(b'?' as i8),
        _mm_set1_epi8(b'!' as i8),
        _mm_set1_epi8(0xC2u8 as i8),
    );
    let mut prev_space = 0u32;
    let mut i = 0usize;
    while i + 16 <= len {
        // SAFETY: `i + 16 <= len` keeps the unaligned 16-byte load in bounds of `bytes`.
        let v = unsafe { _mm_loadu_si128(ptr.add(i) as *const __m128i) };
        let c2_mask = (_mm_movemask_epi8(_mm_cmpeq_epi8(v, eq_c2)) as u32) & 0xFFFF;
        if c2_mask != 0 {
            return french_orthography_needs_edit_scalar(&bytes[i.saturating_sub(1)..]);
        }
        let sp_mask = (_mm_movemask_epi8(_mm_cmpeq_epi8(v, eq_sp)) as u32) & 0xFFFF;
        let punct = _mm_or_si128(
            _mm_or_si128(_mm_cmpeq_epi8(v, eq_colon), _mm_cmpeq_epi8(v, eq_semi)),
            _mm_or_si128(_mm_cmpeq_epi8(v, eq_q), _mm_cmpeq_epi8(v, eq_bang)),
        );
        let punct_mask = (_mm_movemask_epi8(punct) as u32) & 0xFFFF;
        if (((sp_mask << 1) | prev_space) & punct_mask) != 0 {
            return true;
        }
        prev_space = sp_mask >> 15;
        i += 16;
    }
    french_orthography_needs_edit_scalar(&bytes[i.saturating_sub(1)..])
}

// ---------------------------------------------------------------------------
// 5. Clean-ASCII ingest validator (`is_clean_ascii_for_ingest`)
// ---------------------------------------------------------------------------

#[inline]
fn is_clean_ascii_ingest_bytes_scalar_from(
    bytes: &[u8],
    check_french: bool,
    mut prev_space: bool,
) -> bool {
    for &b in bytes {
        if b >= 0x80 || matches!(b, b'<' | b'\'' | b'"') {
            return false;
        }
        if check_french && prev_space && matches!(b, b':' | b';' | b'?' | b'!') {
            return false;
        }
        prev_space = b == b' ';
    }
    true
}

/// Returns `true` iff every byte in `bytes` is ASCII `< 0x80`, is not `<`, `'`, or `"`,
/// and (when `check_french == true`) has no `' '` immediately followed by `:`, `;`, `?`, or `!`.
#[inline]
pub fn is_clean_ascii_ingest_bytes(bytes: &[u8], check_french: bool) -> bool {
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    {
        let res = if bytes.len() >= 32 && std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: Runtime check confirmed AVX2 support on x86_64.
            unsafe { is_clean_ascii_ingest_avx2(bytes, check_french) }
        } else if bytes.len() >= 16 {
            // SAFETY: SSE2 is guaranteed baseline on x86_64.
            unsafe { is_clean_ascii_ingest_sse2(bytes, check_french) }
        } else {
            is_clean_ascii_ingest_bytes_scalar_from(bytes, check_french, false)
        };
        #[cfg(debug_assertions)]
        debug_assert_eq!(
            res,
            is_clean_ascii_ingest_bytes_scalar_from(bytes, check_french, false)
        );
        return res;
    }
    #[cfg(all(target_arch = "aarch64", not(miri)))]
    if bytes.len() >= 16 {
        // SAFETY: NEON is guaranteed baseline on AArch64.
        let res = unsafe { is_clean_ascii_ingest_neon(bytes, check_french) };
        #[cfg(debug_assertions)]
        debug_assert_eq!(
            res,
            is_clean_ascii_ingest_bytes_scalar_from(bytes, check_french, false)
        );
        return res;
    }
    #[cfg(not(all(target_arch = "x86_64", not(miri))))]
    is_clean_ascii_ingest_bytes_scalar_from(bytes, check_french, false)
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[target_feature(enable = "avx2")]
unsafe fn is_clean_ascii_ingest_avx2(bytes: &[u8], check_french: bool) -> bool {
    use core::arch::x86_64::*;
    let (len, ptr) = (bytes.len(), bytes.as_ptr());
    let (eq_lt, eq_sq, eq_dq) = (
        _mm256_set1_epi8(b'<' as i8),
        _mm256_set1_epi8(b'\'' as i8),
        _mm256_set1_epi8(b'"' as i8),
    );
    let (eq_sp, eq_colon, eq_semi, eq_q, eq_bang) = (
        _mm256_set1_epi8(b' ' as i8),
        _mm256_set1_epi8(b':' as i8),
        _mm256_set1_epi8(b';' as i8),
        _mm256_set1_epi8(b'?' as i8),
        _mm256_set1_epi8(b'!' as i8),
    );
    let mut prev_space = 0u32;
    let mut i = 0usize;
    while i + 32 <= len {
        // SAFETY: `i + 32 <= len` keeps the unaligned 32-byte load in bounds of `bytes`.
        let v = unsafe { _mm256_loadu_si256(ptr.add(i) as *const __m256i) };
        let trig = _mm256_or_si256(
            _mm256_cmpeq_epi8(v, eq_lt),
            _mm256_or_si256(_mm256_cmpeq_epi8(v, eq_sq), _mm256_cmpeq_epi8(v, eq_dq)),
        );
        let bad = (_mm256_movemask_epi8(v) as u32) | (_mm256_movemask_epi8(trig) as u32);
        if bad != 0 {
            return false;
        }
        if check_french {
            let sp_mask = _mm256_movemask_epi8(_mm256_cmpeq_epi8(v, eq_sp)) as u32;
            let punct = _mm256_or_si256(
                _mm256_or_si256(_mm256_cmpeq_epi8(v, eq_colon), _mm256_cmpeq_epi8(v, eq_semi)),
                _mm256_or_si256(_mm256_cmpeq_epi8(v, eq_q), _mm256_cmpeq_epi8(v, eq_bang)),
            );
            let punct_mask = _mm256_movemask_epi8(punct) as u32;
            if (((sp_mask << 1) | prev_space) & punct_mask) != 0 {
                return false;
            }
            prev_space = sp_mask >> 31;
        }
        i += 32;
    }
    if i + 16 <= len {
        // SAFETY: SSE2 is baseline on x86_64.
        unsafe { is_clean_ascii_ingest_sse2_from(&bytes[i..], check_french, prev_space) }
    } else {
        is_clean_ascii_ingest_bytes_scalar_from(&bytes[i..], check_french, prev_space != 0)
    }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[inline]
unsafe fn is_clean_ascii_ingest_sse2(bytes: &[u8], check_french: bool) -> bool {
    unsafe { is_clean_ascii_ingest_sse2_from(bytes, check_french, 0) }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
unsafe fn is_clean_ascii_ingest_sse2_from(
    bytes: &[u8],
    check_french: bool,
    mut prev_space: u32,
) -> bool {
    use core::arch::x86_64::*;
    let (len, ptr) = (bytes.len(), bytes.as_ptr());
    let (eq_lt, eq_sq, eq_dq) = (
        _mm_set1_epi8(b'<' as i8),
        _mm_set1_epi8(b'\'' as i8),
        _mm_set1_epi8(b'"' as i8),
    );
    let (eq_sp, eq_colon, eq_semi, eq_q, eq_bang) = (
        _mm_set1_epi8(b' ' as i8),
        _mm_set1_epi8(b':' as i8),
        _mm_set1_epi8(b';' as i8),
        _mm_set1_epi8(b'?' as i8),
        _mm_set1_epi8(b'!' as i8),
    );
    let mut i = 0usize;
    while i + 16 <= len {
        // SAFETY: `i + 16 <= len` keeps the unaligned 16-byte load in bounds of `bytes`.
        let v = unsafe { _mm_loadu_si128(ptr.add(i) as *const __m128i) };
        let trig = _mm_or_si128(
            _mm_cmpeq_epi8(v, eq_lt),
            _mm_or_si128(_mm_cmpeq_epi8(v, eq_sq), _mm_cmpeq_epi8(v, eq_dq)),
        );
        let bad = ((_mm_movemask_epi8(v) as u32) | (_mm_movemask_epi8(trig) as u32)) & 0xFFFF;
        if bad != 0 {
            return false;
        }
        if check_french {
            let sp_mask = (_mm_movemask_epi8(_mm_cmpeq_epi8(v, eq_sp)) as u32) & 0xFFFF;
            let punct = _mm_or_si128(
                _mm_or_si128(_mm_cmpeq_epi8(v, eq_colon), _mm_cmpeq_epi8(v, eq_semi)),
                _mm_or_si128(_mm_cmpeq_epi8(v, eq_q), _mm_cmpeq_epi8(v, eq_bang)),
            );
            let punct_mask = (_mm_movemask_epi8(punct) as u32) & 0xFFFF;
            if (((sp_mask << 1) | prev_space) & punct_mask) != 0 {
                return false;
            }
            prev_space = sp_mask >> 15;
        }
        i += 16;
    }
    is_clean_ascii_ingest_bytes_scalar_from(&bytes[i..], check_french, prev_space != 0)
}

#[cfg(all(target_arch = "aarch64", not(miri)))]
unsafe fn is_clean_ascii_ingest_neon(bytes: &[u8], check_french: bool) -> bool {
    use core::arch::aarch64::*;
    let (len, ptr) = (bytes.len(), bytes.as_ptr());
    let (hi_bit, eq_lt, eq_sq, eq_dq) = (
        vdupq_n_u8(0x80),
        vdupq_n_u8(b'<'),
        vdupq_n_u8(b'\''),
        vdupq_n_u8(b'"'),
    );
    let (eq_sp, eq_colon, eq_semi, eq_q, eq_bang) = (
        vdupq_n_u8(b' '),
        vdupq_n_u8(b':'),
        vdupq_n_u8(b';'),
        vdupq_n_u8(b'?'),
        vdupq_n_u8(b'!'),
    );
    let mut prev_space = 0u32;
    let mut i = 0usize;
    while i + 16 <= len {
        // SAFETY: `i + 16 <= len` keeps the 16-byte load in bounds of `bytes`.
        let v = unsafe { vld1q_u8(ptr.add(i)) };
        let bad_v = vorrq_u8(
            vcgeq_u8(v, hi_bit),
            vorrq_u8(
                vceqq_u8(v, eq_lt),
                vorrq_u8(vceqq_u8(v, eq_sq), vceqq_u8(v, eq_dq)),
            ),
        );
        if vmaxvq_u8(bad_v) != 0 {
            return false;
        }
        if check_french {
            let sp_v = vceqq_u8(v, eq_sp);
            let punct_v = vorrq_u8(
                vorrq_u8(vceqq_u8(v, eq_colon), vceqq_u8(v, eq_semi)),
                vorrq_u8(vceqq_u8(v, eq_q), vceqq_u8(v, eq_bang)),
            );
            // SAFETY: NEON helper converts 0x00/0xFF lane mask into a 16-bit mask.
            let (sp_mask, punct_mask) =
                unsafe { (neon_bitmask16(sp_v) as u32, neon_bitmask16(punct_v) as u32) };
            if (((sp_mask << 1) | prev_space) & punct_mask) != 0 {
                return false;
            }
            prev_space = sp_mask >> 15;
        }
        i += 16;
    }
    is_clean_ascii_ingest_bytes_scalar_from(&bytes[i..], check_french, prev_space != 0)
}

// ---------------------------------------------------------------------------
// 6. Flip-flopper tag/quote trigger scan (`may_contain_tag_or_quote`)
// ---------------------------------------------------------------------------

#[inline]
fn scan_tag_or_quote_flags_scalar(bytes: &[u8]) -> (bool, bool) {
    let mut has_trigger = false;
    let mut has_non_ascii = false;
    for &b in bytes {
        if b == b'<' || b == b'"' || b == b'\'' {
            has_trigger = true;
        }
        if b >= 0x80 {
            has_non_ascii = true;
        }
    }
    (has_trigger, has_non_ascii)
}

/// Scans `bytes` for `(has_ascii_tag_or_quote, has_non_ascii)` where:
/// - `has_ascii_tag_or_quote` is `true` iff any byte is `<`, `'`, or `"`
/// - `has_non_ascii` is `true` iff any byte is `>= 0x80`.
#[inline]
pub fn scan_tag_or_quote_flags(bytes: &[u8]) -> (bool, bool) {
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    {
        let res = if bytes.len() >= 32 && std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: Runtime check confirmed AVX2 support on x86_64.
            unsafe { scan_tag_or_quote_flags_avx2(bytes) }
        } else if bytes.len() >= 16 {
            // SAFETY: SSE2 is guaranteed baseline on x86_64.
            unsafe { scan_tag_or_quote_flags_sse2(bytes) }
        } else {
            scan_tag_or_quote_flags_scalar(bytes)
        };
        #[cfg(debug_assertions)]
        debug_assert_eq!(res, scan_tag_or_quote_flags_scalar(bytes));
        return res;
    }
    #[cfg(all(target_arch = "aarch64", not(miri)))]
    if bytes.len() >= 16 {
        // SAFETY: NEON is guaranteed baseline on AArch64.
        let res = unsafe { scan_tag_or_quote_flags_neon(bytes) };
        #[cfg(debug_assertions)]
        debug_assert_eq!(res, scan_tag_or_quote_flags_scalar(bytes));
        return res;
    }
    #[cfg(not(all(target_arch = "x86_64", not(miri))))]
    scan_tag_or_quote_flags_scalar(bytes)
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[target_feature(enable = "avx2")]
unsafe fn scan_tag_or_quote_flags_avx2(bytes: &[u8]) -> (bool, bool) {
    use core::arch::x86_64::*;
    let (len, ptr) = (bytes.len(), bytes.as_ptr());
    let (eq_lt, eq_sq, eq_dq) = (
        _mm256_set1_epi8(b'<' as i8),
        _mm256_set1_epi8(b'\'' as i8),
        _mm256_set1_epi8(b'"' as i8),
    );
    let mut trig_acc = _mm256_setzero_si256();
    let mut hi_acc = _mm256_setzero_si256();
    let mut i = 0usize;
    while i + 32 <= len {
        // SAFETY: `i + 32 <= len` keeps the unaligned 32-byte load in bounds of `bytes`.
        let v = unsafe { _mm256_loadu_si256(ptr.add(i) as *const __m256i) };
        let trig = _mm256_or_si256(
            _mm256_cmpeq_epi8(v, eq_lt),
            _mm256_or_si256(_mm256_cmpeq_epi8(v, eq_sq), _mm256_cmpeq_epi8(v, eq_dq)),
        );
        trig_acc = _mm256_or_si256(trig_acc, trig);
        hi_acc = _mm256_or_si256(hi_acc, v);
        i += 32;
    }
    let mut has_trigger = _mm256_movemask_epi8(trig_acc) != 0;
    let mut has_non_ascii = _mm256_movemask_epi8(hi_acc) != 0;
    if i < len {
        let (t, h) = if i + 16 <= len {
            // SAFETY: SSE2 is baseline on x86_64.
            unsafe { scan_tag_or_quote_flags_sse2(&bytes[i..]) }
        } else {
            scan_tag_or_quote_flags_scalar(&bytes[i..])
        };
        has_trigger |= t;
        has_non_ascii |= h;
    }
    (has_trigger, has_non_ascii)
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
unsafe fn scan_tag_or_quote_flags_sse2(bytes: &[u8]) -> (bool, bool) {
    use core::arch::x86_64::*;
    let (len, ptr) = (bytes.len(), bytes.as_ptr());
    let (eq_lt, eq_sq, eq_dq) = (
        _mm_set1_epi8(b'<' as i8),
        _mm_set1_epi8(b'\'' as i8),
        _mm_set1_epi8(b'"' as i8),
    );
    let (trig_acc, hi_acc) = if len <= 32 {
        // SAFETY: `len >= 16` guarantees `[0..16]` and `[len-16..len]` are both in bounds.
        let v0 = unsafe { _mm_loadu_si128(ptr as *const __m128i) };
        // SAFETY: `len >= 16` guarantees `len - 16 + 16 == len`.
        let v1 = unsafe { _mm_loadu_si128(ptr.add(len - 16) as *const __m128i) };
        let t0 = _mm_or_si128(
            _mm_cmpeq_epi8(v0, eq_lt),
            _mm_or_si128(_mm_cmpeq_epi8(v0, eq_sq), _mm_cmpeq_epi8(v0, eq_dq)),
        );
        let t1 = _mm_or_si128(
            _mm_cmpeq_epi8(v1, eq_lt),
            _mm_or_si128(_mm_cmpeq_epi8(v1, eq_sq), _mm_cmpeq_epi8(v1, eq_dq)),
        );
        (_mm_or_si128(t0, t1), _mm_or_si128(v0, v1))
    } else {
        let mut t_acc = _mm_setzero_si128();
        let mut h_acc = _mm_setzero_si128();
        let mut i = 0usize;
        while i + 16 <= len {
            // SAFETY: `i + 16 <= len` keeps the unaligned 16-byte load in bounds of `bytes`.
            let v = unsafe { _mm_loadu_si128(ptr.add(i) as *const __m128i) };
            let trig = _mm_or_si128(
                _mm_cmpeq_epi8(v, eq_lt),
                _mm_or_si128(_mm_cmpeq_epi8(v, eq_sq), _mm_cmpeq_epi8(v, eq_dq)),
            );
            t_acc = _mm_or_si128(t_acc, trig);
            h_acc = _mm_or_si128(h_acc, v);
            i += 16;
        }
        // SAFETY: `len >= 16`, so `[len-16..len]` covers the remaining tail cleanly.
        let vt = unsafe { _mm_loadu_si128(ptr.add(len - 16) as *const __m128i) };
        let trig_t = _mm_or_si128(
            _mm_cmpeq_epi8(vt, eq_lt),
            _mm_or_si128(_mm_cmpeq_epi8(vt, eq_sq), _mm_cmpeq_epi8(vt, eq_dq)),
        );
        (_mm_or_si128(t_acc, trig_t), _mm_or_si128(h_acc, vt))
    };
    (
        _mm_movemask_epi8(trig_acc) != 0,
        _mm_movemask_epi8(hi_acc) != 0,
    )
}

#[cfg(all(target_arch = "aarch64", not(miri)))]
unsafe fn scan_tag_or_quote_flags_neon(bytes: &[u8]) -> (bool, bool) {
    use core::arch::aarch64::*;
    let (len, ptr) = (bytes.len(), bytes.as_ptr());
    let (hi_bit, eq_lt, eq_sq, eq_dq) = (
        vdupq_n_u8(0x80),
        vdupq_n_u8(b'<'),
        vdupq_n_u8(b'\''),
        vdupq_n_u8(b'"'),
    );
    let mut trig_acc = vdupq_n_u8(0);
    let mut max_v = vdupq_n_u8(0);
    let mut i = 0usize;
    while i + 16 <= len {
        // SAFETY: `i + 16 <= len` keeps the 16-byte load in bounds of `bytes`.
        let v = unsafe { vld1q_u8(ptr.add(i)) };
        let trig = vorrq_u8(
            vceqq_u8(v, eq_lt),
            vorrq_u8(vceqq_u8(v, eq_sq), vceqq_u8(v, eq_dq)),
        );
        trig_acc = vorrq_u8(trig_acc, trig);
        max_v = vmaxq_u8(max_v, v);
        i += 16;
    }
    // SAFETY: `len >= 16` guarantees `[len-16..len]` covers the tail cleanly.
    let vt = unsafe { vld1q_u8(ptr.add(len - 16)) };
    let trig_t = vorrq_u8(
        vceqq_u8(vt, eq_lt),
        vorrq_u8(vceqq_u8(vt, eq_sq), vceqq_u8(vt, eq_dq)),
    );
    trig_acc = vorrq_u8(trig_acc, trig_t);
    max_v = vmaxq_u8(max_v, vt);
    let _ = hi_bit;
    (vmaxvq_u8(trig_acc) != 0, vmaxvq_u8(max_v) >= 0x80)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_simd_primitives_and_boundaries() {
        assert_eq!(citeproc_js_superscript('ª'), Some("a"));
        assert_eq!(citeproc_js_superscript('™'), Some("TM"));
        assert_eq!(citeproc_js_superscript('₂'), None);

        for pad in [0usize, 1, 7, 8, 14, 15, 16, 17, 30, 31, 32, 33, 63, 64, 65] {
            for multi in ["", "é", "€", "💩", "\u{1F980}a\u{00E9}"] {
                let s = format!("{}{multi}{}", "x".repeat(pad), "y".repeat(20));
                let want = s.encode_utf16().count();
                assert_eq!(utf16_len(&s), want);
                assert_eq!(utf16_len_swar(s.as_bytes()), want);
            }

            for tok in [
                "", "&", "<", ">", "  ", " \u{a0}", "\u{a0} ", "\\", "{", "}", "\t", "\u{7f}", "²",
                "💩",
            ] {
                let s = format!("{}{tok}{}", "a".repeat(pad), "b".repeat(pad.min(35)));
                let (mut wh, mut gh, mut sh) = (
                    std::string::String::new(),
                    std::string::String::new(),
                    crate::String::new(),
                );
                escape_html_scalar_from(&s, 0, 0, &mut wh);
                escape_html_std_into(&s, &mut gh);
                escape_html_into(&s, &mut sh);
                assert_eq!(gh, wh, "html std pad={pad} tok={tok:?}");
                assert_eq!(sh.as_str(), wh, "html smart pad={pad} tok={tok:?}");

                let (mut wr, mut gr, mut sr) = (
                    std::string::String::new(),
                    std::string::String::new(),
                    crate::String::new(),
                );
                escape_rtf_scalar_from(&s, 0, 0, &mut wr);
                escape_rtf_std_into(&s, &mut gr);
                escape_rtf_into(&s, &mut sr);
                assert_eq!(gr, wr, "rtf std pad={pad} tok={tok:?}");
                assert_eq!(sr.as_str(), wr, "rtf smart pad={pad} tok={tok:?}");
            }

            for pat in [" :", " ;", " ?", " !", " \u{bb}", "\u{ab} "] {
                let s = format!("{}{pat}{}", "x".repeat(pad), "y".repeat(20));
                assert!(french_orthography_needs_edit(&s));
            }

            for bad_pat in [
                "<", "'", "\"", "é", " :", " ;", " ?", " !",
            ] {
                let s = format!("{}{bad_pat}{}", "m".repeat(pad), "n".repeat(pad.min(20)));
                assert_eq!(
                    is_clean_ascii_ingest_bytes(s.as_bytes(), true),
                    is_clean_ascii_ingest_bytes_scalar_from(s.as_bytes(), true, false),
                    "clean_ascii(french) pad={pad} tok={bad_pat:?}"
                );
                assert_eq!(
                    is_clean_ascii_ingest_bytes(s.as_bytes(), false),
                    is_clean_ascii_ingest_bytes_scalar_from(s.as_bytes(), false, false),
                    "clean_ascii(num) pad={pad} tok={bad_pat:?}"
                );
                assert_eq!(
                    scan_tag_or_quote_flags(s.as_bytes()),
                    scan_tag_or_quote_flags_scalar(s.as_bytes()),
                    "tag_flags pad={pad} tok={bad_pat:?}"
                );
            }

            let clean = "a".repeat(pad);
            assert!(is_clean_ascii_ingest_bytes(clean.as_bytes(), true));
            assert_eq!(scan_tag_or_quote_flags(clean.as_bytes()), (false, false));
        }

        // Cross-chunk boundaries at 15->16 (SSE2) and 31->32 (AVX2) for French spacing `' :'`
        for boundary in [15usize, 16, 31, 32] {
            let mut s = "x".repeat(boundary);
            s.push_str(" :");
            s.push_str(&"y".repeat(20));
            assert!(!is_clean_ascii_ingest_bytes(s.as_bytes(), true));
            assert!(is_clean_ascii_ingest_bytes(s.as_bytes(), false));
            assert!(french_orthography_needs_edit(&s));
        }

        let emoji_run = "💩".repeat(if cfg!(miri) { 130 } else { 1050 });
        assert_eq!(utf16_len(&emoji_run), emoji_run.encode_utf16().count());
        assert!(!french_orthography_needs_edit("«x»: y; z? w! a\u{202f}: b"));
        assert!(!french_orthography_needs_edit(" \u{a0}"));
    }
}
