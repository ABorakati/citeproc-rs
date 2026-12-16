// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! Compact hot-path string primitives for `citeproc-io`:
//! 1. 306-byte hierarchical superscript bitmap (`citeproc_js_superscript`)
//! 2. UTF-16 code-unit length (`utf16_len`)
//! 3. HTML and RTF text escaping (`escape_html*_into`, `escape_rtf*_into`)
//! 4. French orthography prefilter (`french_orthography_needs_edit`)

use crate::unicode::sup_sub::lookup_decomposition;
use std::convert::TryInto;

trait EscapeDest {
    fn push_str(&mut self, s: &str);
}
impl EscapeDest for crate::String {
    #[inline(always)]
    fn push_str(&mut self, s: &str) { crate::String::push_str(self, s); }
}
impl EscapeDest for std::string::String {
    #[inline(always)]
    fn push_str(&mut self, s: &str) { std::string::String::push_str(self, s); }
}

// 1. Hierarchical superscript bitmap (50 + 256 = 306 bytes)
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
pub(crate) fn citeproc_js_superscript(c: char) -> Option<&'static str> {
    let cp = c as u32;
    if !(0xAA..=0x319F).contains(&cp) {
        return None;
    }
    let slot = SUPERSCRIPT_PAGE_SLOT[(cp >> 8) as usize] as usize;
    ((SUPERSCRIPT_PAGES[slot][((cp >> 6) & 3) as usize] >> (cp & 63)) & 1 != 0)
        .then(|| lookup_decomposition(c))
}

// 2. UTF-16 code-unit length
/// Returns the number of UTF-16 code units in `s` (`s.encode_utf16().count()`).
#[inline]
pub fn utf16_len(s: &str) -> usize {
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    if s.len() >= 32 && std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: Runtime check confirmed AVX2 support.
        return unsafe { utf16_len_avx2(s.as_bytes()) };
    }
    utf16_len_swar(s.as_bytes())
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[target_feature(enable = "avx2")]
unsafe fn utf16_len_avx2(bytes: &[u8]) -> usize {
    use core::arch::x86_64::*;
    let (len, ptr) = (bytes.len(), bytes.as_ptr());
    let (m65, f0, zero) = (_mm256_set1_epi8(-65i8), _mm256_set1_epi8(0xF0u8 as i8), _mm256_setzero_si256());
    let (mut total, mut acc, mut batch, mut i) = (zero, zero, 0usize, 0usize);
    while i + 32 <= len {
        // SAFETY: `i + 32 <= len` ensures unaligned 32-byte load is within `bytes`.
        let v = unsafe { _mm256_loadu_si256(ptr.add(i) as *const __m256i) };
        let inc = _mm256_add_epi8(_mm256_cmpgt_epi8(v, m65), _mm256_cmpeq_epi8(_mm256_max_epu8(v, f0), v));
        acc = _mm256_sub_epi8(acc, inc);
        i += 32;
        batch += 1;
        if batch == 127 {
            total = _mm256_add_epi64(total, _mm256_sad_epu8(acc, zero));
            acc = zero;
            batch = 0;
        }
    }
    if batch > 0 { total = _mm256_add_epi64(total, _mm256_sad_epu8(acc, zero)); }
    let s128 = _mm_add_epi64(_mm256_castsi256_si128(total), _mm256_extracti128_si256::<1>(total));
    (_mm_cvtsi128_si64(_mm_add_epi64(s128, _mm_unpackhi_epi64(s128, s128))) as u64 as usize)
        + utf16_len_swar(&bytes[i..])
}

#[inline]
fn utf16_len_swar(bytes: &[u8]) -> usize {
    let (mut cont, mut supp) = (0usize, 0usize);
    let mut chunks = bytes.chunks_exact(8);
    for chunk in &mut chunks {
        let w = u64::from_ne_bytes(chunk.try_into().unwrap());
        if (w & 0x8080_8080_8080_8080) == 0 { continue; }
        let t = w & (w << 1);
        cont += (w & (!w << 1) & 0x8080_8080_8080_8080).count_ones() as usize;
        supp += (t & (t << 2) & 0x8080_8080_8080_8080).count_ones() as usize;
    }
    for &b in chunks.remainder() {
        if (b as i8) <= -65 { cont += 1; } else if b >= 0xF0 { supp += 1; }
    }
    bytes.len() - cont + supp
}

// 3. HTML & RTF text escaping
#[inline(always)]
fn is_ascii_js_space(b: u8) -> bool { b == b' ' || b.wrapping_sub(9) <= 4 }

#[inline(always)]
fn is_js_space(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}'
        | '\u{2000}'..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}')
}

#[inline(always)]
fn push_esc<D: EscapeDest>(s: &str, plain: &mut usize, i: usize, next: usize, esc: &str, out: &mut D) -> usize {
    if *plain < i { out.push_str(&s[*plain..i]); }
    out.push_str(esc);
    *plain = next;
    next
}

#[inline] pub fn escape_html_into(s: &str, out: &mut crate::String) { escape_html_impl(s, out); }
#[inline] pub fn escape_html_std_into(s: &str, out: &mut std::string::String) { escape_html_impl(s, out); }

#[inline]
fn escape_html_impl<D: EscapeDest>(s: &str, out: &mut D) {
    if s.is_empty() { return; }
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    if s.len() >= 32 && std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: Runtime check confirmed AVX2 support.
        unsafe { escape_html_avx2(s, out) };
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
            let nl = if n >= len { None } else if bytes[n] < 0x80 {
                is_ascii_js_space(bytes[n]).then_some(1)
            } else {
                s[n..].chars().next().filter(|&c| is_js_space(c)).map(char::len_utf8)
            };
            *i = nl.map_or(n, |k| push_esc(s, plain, *i, n + k, "\u{A0} ", out));
        }
        b if b < 0x80 => *i += 1,
        _ => while *i < len && bytes[*i] >= 0x80 {
            let c = s[*i..].chars().next().unwrap();
            let next_i = *i + c.len_utf8();
            if is_js_space(c) {
                if let Some(nc) = s[next_i..].chars().next().filter(|&nc| is_js_space(nc)) {
                    *i = push_esc(s, plain, *i, next_i + nc.len_utf8(), "\u{A0} ", out);
                    continue;
                }
            } else if let Some(sup) = citeproc_js_superscript(c) {
                if *plain < *i { out.push_str(&s[*plain..*i]); }
                out.push_str("<sup>"); out.push_str(sup); out.push_str("</sup>");
                *plain = next_i;
            }
            *i = next_i;
        },
    }
}

#[inline]
fn escape_html_scalar_from<D: EscapeDest>(s: &str, mut i: usize, mut plain: usize, out: &mut D) {
    let bytes = s.as_bytes();
    while i < bytes.len() {
        let b = bytes[i];
        if b < 0x80 && !matches!(b, b'&' | b'<' | b'>') && !is_ascii_js_space(b) { i += 1; continue; }
        handle_html_stop(s, &mut i, &mut plain, out);
    }
    if plain < bytes.len() { out.push_str(&s[plain..]); }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[target_feature(enable = "avx2")]
unsafe fn escape_html_avx2<D: EscapeDest>(s: &str, out: &mut D) {
    use core::arch::x86_64::*;
    let (bytes, len, ptr, mut i, mut plain) = (s.as_bytes(), s.len(), s.as_ptr(), 0usize, 0usize);
    let (eq_amp, eq_lt, eq_gt) = (_mm256_set1_epi8(b'&' as i8), _mm256_set1_epi8(b'<' as i8), _mm256_set1_epi8(b'>' as i8));
    let (eq_sp, nine, four, zero) = (_mm256_set1_epi8(b' ' as i8), _mm256_set1_epi8(9), _mm256_set1_epi8(4), _mm256_setzero_si256());
    while i + 32 <= len {
        // SAFETY: `i + 32 <= len`, and `i` is always maintained on a valid UTF-8 char boundary.
        let v = unsafe { _mm256_loadu_si256(ptr.add(i) as *const __m256i) };
        let non_ascii = _mm256_movemask_epi8(v) as u32;
        let special = (_mm256_movemask_epi8(_mm256_or_si256(_mm256_cmpeq_epi8(v, eq_amp),
            _mm256_or_si256(_mm256_cmpeq_epi8(v, eq_lt), _mm256_cmpeq_epi8(v, eq_gt)))) as u32) | non_ascii;
        let ws = _mm256_movemask_epi8(_mm256_or_si256(_mm256_cmpeq_epi8(v, eq_sp),
            _mm256_cmpeq_epi8(_mm256_subs_epu8(_mm256_sub_epi8(v, nine), four), zero))) as u32;
        let lookahead = if i + 32 < len && (is_ascii_js_space(bytes[i + 32]) || bytes[i + 32] >= 0x80) { 1u32 << 31 } else { 0 };
        let stop = special | (ws & (((ws | non_ascii) >> 1) | lookahead));
        if stop == 0 { i += 32; continue; }
        i += stop.trailing_zeros() as usize;
        handle_html_stop(s, &mut i, &mut plain, out);
    }
    escape_html_scalar_from(s, i, plain, out);
}

#[inline] pub fn escape_rtf_into(s: &str, out: &mut crate::String) { escape_rtf_impl(s, out); }
#[inline] pub fn escape_rtf_std_into(s: &str, out: &mut std::string::String) { escape_rtf_impl(s, out); }

#[inline]
fn escape_rtf_impl<D: EscapeDest>(s: &str, out: &mut D) {
    if s.is_empty() { return; }
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    if s.len() >= 32 && std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: Runtime check confirmed AVX2 support.
        unsafe { escape_rtf_avx2(s, out) };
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
        loop { pos -= 1; buf[pos] = b'0' + (n % 10) as u8; n /= 10; if n == 0 { break; } }
        buf[pos - 6..pos].copy_from_slice(b"\\uc0\\u");
        // SAFETY: `buf[pos - 6..16]` contains only ASCII bytes.
        out.push_str(unsafe { core::str::from_utf8_unchecked(&buf[pos - 6..16]) });
    }
}

#[inline(always)]
fn handle_rtf_stop<D: EscapeDest>(s: &str, i: &mut usize, plain: &mut usize, out: &mut D) {
    let bytes = s.as_bytes();
    if *plain < *i { out.push_str(&s[*plain..*i]); }
    if bytes[*i] < 0x7f {
        out.push_str(match bytes[*i] { b'\\' => "\\\\", b'{' => "\\{", b'}' => "\\}", b'\t' => "\\tab{}", _ => unreachable!() });
        *i += 1;
    } else {
        while *i < bytes.len() && bytes[*i] >= 0x7f {
            let c = s[*i..].chars().next().unwrap();
            *i += c.len_utf8();
            if let Some(sup) = citeproc_js_superscript(c) {
                out.push_str("\\super ");
                for sc in sup.chars() {
                    if (sc as u32) >= 0x7f { push_rtf_unicode_escape(sc, out); }
                    // SAFETY: `(sc as u32) < 0x7f` is a single ASCII byte.
                    else { out.push_str(unsafe { core::str::from_utf8_unchecked(&[sc as u8]) }); }
                }
                out.push_str("\\nosupersub{}");
            } else { push_rtf_unicode_escape(c, out); }
        }
    }
    *plain = *i;
}

#[inline]
fn escape_rtf_scalar_from<D: EscapeDest>(s: &str, mut i: usize, mut plain: usize, out: &mut D) {
    let bytes = s.as_bytes();
    while i < bytes.len() {
        let b = bytes[i];
        if b < 0x7f && !matches!(b, b'\\' | b'{' | b'}' | b'\t') { i += 1; continue; }
        handle_rtf_stop(s, &mut i, &mut plain, out);
    }
    if plain < bytes.len() { out.push_str(&s[plain..]); }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[target_feature(enable = "avx2")]
unsafe fn escape_rtf_avx2<D: EscapeDest>(s: &str, out: &mut D) {
    use core::arch::x86_64::*;
    let (_bytes, len, ptr, mut i, mut plain) = (s.as_bytes(), s.len(), s.as_ptr(), 0usize, 0usize);
    let (bs, lb, rb, tab, del) = (
        _mm256_set1_epi8(b'\\' as i8), _mm256_set1_epi8(b'{' as i8),
        _mm256_set1_epi8(b'}' as i8), _mm256_set1_epi8(b'\t' as i8), _mm256_set1_epi8(0x7Fi8),
    );
    while i + 32 <= len {
        // SAFETY: `i + 32 <= len`, and `i` is always maintained on a valid UTF-8 char boundary.
        let v = unsafe { _mm256_loadu_si256(ptr.add(i) as *const __m256i) };
        let m = _mm256_or_si256(v, _mm256_or_si256(
            _mm256_or_si256(_mm256_cmpeq_epi8(v, bs), _mm256_cmpeq_epi8(v, lb)),
            _mm256_or_si256(_mm256_cmpeq_epi8(v, rb), _mm256_or_si256(_mm256_cmpeq_epi8(v, tab), _mm256_cmpeq_epi8(v, del))),
        ));
        let mask = _mm256_movemask_epi8(m) as u32;
        if mask == 0 { i += 32; continue; }
        i += mask.trailing_zeros() as usize;
        handle_rtf_stop(s, &mut i, &mut plain, out);
    }
    escape_rtf_scalar_from(s, i, plain, out);
}

// 4. French orthography prefilter
/// Fast prefilter for [`crate::output::micro_html::french_orthography`].
#[inline]
pub fn french_orthography_needs_edit(s: &str) -> bool {
    let bytes = s.as_bytes();
    let len = bytes.len();
    if len < 2 { return false; }
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b':' | b';' | b'?' | b'!' if i > 0 && bytes[i - 1] == b' ' => return true,
            0xC2 if i + 1 < len => {
                let next = bytes[i + 1];
                if (next == 0xBB && i > 0 && bytes[i - 1] == b' ')
                    || (next == 0xAB && i + 2 < len && bytes[i + 2] == b' ') { return true; }
            }
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_simd_primitives_and_boundaries() {
        assert_eq!(citeproc_js_superscript('ª'), Some("a"));
        assert_eq!(citeproc_js_superscript('™'), Some("TM"));
        assert_eq!(citeproc_js_superscript('₂'), None);
        for pad in [0usize, 1, 15, 16, 17, 30, 31, 32, 33, 63, 64] {
            for multi in ["", "é", "€", "💩", "\u{1F980}a\u{00E9}"] {
                let s = format!("{}{multi}{}", "x".repeat(pad), "y".repeat(20));
                let want = s.encode_utf16().count();
                assert_eq!(utf16_len(&s), want);
                assert_eq!(utf16_len_swar(s.as_bytes()), want);
            }
            for tok in ["&", "<", ">", "  ", " \u{a0}", "\u{a0} ", "\\", "{", "}", "\t", "\u{7f}", "²", "💩"] {
                let s = format!("{}{tok}{}", "a".repeat(pad), "b".repeat(33));
                let (mut wh, mut gh, mut sh) = (std::string::String::new(), std::string::String::new(), crate::String::new());
                escape_html_scalar_from(&s, 0, 0, &mut wh);
                escape_html_std_into(&s, &mut gh); escape_html_into(&s, &mut sh);
                assert_eq!(gh, wh); assert_eq!(sh.as_str(), wh);
                let (mut wr, mut gr, mut sr) = (std::string::String::new(), std::string::String::new(), crate::String::new());
                escape_rtf_scalar_from(&s, 0, 0, &mut wr);
                escape_rtf_std_into(&s, &mut gr); escape_rtf_into(&s, &mut sr);
                assert_eq!(gr, wr); assert_eq!(sr.as_str(), wr);
            }
            for pat in [" :", " ;", " ?", " !", " \u{bb}", "\u{ab} "] {
                assert!(french_orthography_needs_edit(&format!("{}{pat}{}", "x".repeat(pad), "y".repeat(20))));
            }
        }
        let emoji_run = "💩".repeat(if cfg!(miri) { 130 } else { 1050 });
        assert_eq!(utf16_len(&emoji_run), emoji_run.encode_utf16().count());
        assert!(!french_orthography_needs_edit("«x»: y; z? w! a\u{202f}: b"));
        assert!(!french_orthography_needs_edit(" \u{a0}"));
    }
}
