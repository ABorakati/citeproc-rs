//! Exhaustive and Miri-compatible parity verification for `citeproc-io` SIMD/SWAR kernels
//! and `Markup` ingest/escaping entry points.

use std::borrow::Cow;

use citeproc_io::output::markup::Markup;
use citeproc_io::output::OutputFormat;
use citeproc_io::simd::{
    citeproc_js_superscript, escape_html_into, escape_html_std_into, escape_rtf_into,
    escape_rtf_std_into, french_orthography_needs_edit, is_clean_ascii_ingest_bytes,
    scan_tag_or_quote_flags, utf16_len,
};
use citeproc_io::{french_orthography, IngestOptions, SmartString};
use csl::DisplayMode;

struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn next_usize(&mut self, upper: usize) -> usize {
        if upper == 0 {
            return 0;
        }
        (self.next_u64() % (upper as u64)) as usize
    }
}

struct Scratch {
    align_buf: String,
    pad_buf: String,
    html_exp: String,
    html_std: String,
    html_smart: SmartString,
    rtf_exp: String,
    rtf_std: String,
    rtf_smart: SmartString,
    fr_exp: String,
}

impl Scratch {
    fn new() -> Self {
        Self {
            align_buf: String::with_capacity(256),
            pad_buf: String::with_capacity(256),
            html_exp: String::with_capacity(512),
            html_std: String::with_capacity(512),
            html_smart: SmartString::new(),
            rtf_exp: String::with_capacity(512),
            rtf_std: String::with_capacity(512),
            rtf_smart: SmartString::new(),
            fr_exp: String::with_capacity(256),
        }
    }
}

// ---------------------------------------------------------------------------
// Independent scalar reference functions (zero `unsafe`, zero `core::fmt`)
// ---------------------------------------------------------------------------

fn ref_utf16_len(s: &str) -> usize {
    let mut n = 0usize;
    for c in s.chars() {
        n += c.len_utf16();
    }
    n
}

#[inline]
fn ref_is_ascii_js_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r')
}

fn ref_is_js_space(c: char) -> bool {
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

fn ref_escape_html_into(s: &str, out: &mut String) {
    out.clear();
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b < 0x80 {
            match b {
                b'&' => {
                    out.push_str("&#38;");
                    i += 1;
                }
                b'<' => {
                    out.push_str("&#60;");
                    i += 1;
                }
                b'>' => {
                    out.push_str("&#62;");
                    i += 1;
                }
                _ if ref_is_ascii_js_space(b) => {
                    let next_i = i + 1;
                    if next_i < bytes.len() {
                        if bytes[next_i] < 0x80 {
                            if ref_is_ascii_js_space(bytes[next_i]) {
                                out.push_str("\u{00A0} ");
                                i = next_i + 1;
                                continue;
                            }
                        } else if let Some(nc) = s[next_i..].chars().next() {
                            if ref_is_js_space(nc) {
                                out.push_str("\u{00A0} ");
                                i = next_i + nc.len_utf8();
                                continue;
                            }
                        }
                    }
                    out.push(b as char);
                    i = next_i;
                }
                _ => {
                    out.push(b as char);
                    i += 1;
                }
            }
        } else {
            let c = s[i..].chars().next().unwrap();
            let next_i = i + c.len_utf8();
            if ref_is_js_space(c) {
                if let Some(nc) = s[next_i..].chars().next() {
                    if ref_is_js_space(nc) {
                        out.push_str("\u{00A0} ");
                        i = next_i + nc.len_utf8();
                        continue;
                    }
                }
            } else if let Some(sup) = citeproc_js_superscript(c) {
                out.push_str("<sup>");
                out.push_str(sup);
                out.push_str("</sup>");
                i = next_i;
                continue;
            }
            out.push(c);
            i = next_i;
        }
    }
}

fn ref_push_rtf_u16(c: char, out: &mut String) {
    let mut utf16 = [0u16; 2];
    for &unit in c.encode_utf16(&mut utf16).iter() {
        out.push_str("\\uc0\\u");
        let mut buf = [0u8; 5];
        let mut pos = 5usize;
        let mut n = unit;
        loop {
            pos -= 1;
            buf[pos] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        out.push_str(core::str::from_utf8(&buf[pos..]).unwrap());
        out.push_str("{}");
    }
}

fn ref_escape_rtf_into(s: &str, out: &mut String) {
    out.clear();
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b < 0x7F {
            match b {
                b'\\' => out.push_str("\\\\"),
                b'{' => out.push_str("\\{"),
                b'}' => out.push_str("\\}"),
                b'\t' => out.push_str("\\tab{}"),
                _ => out.push(b as char),
            }
            i += 1;
        } else {
            let c = s[i..].chars().next().unwrap();
            i += c.len_utf8();
            if let Some(sup) = citeproc_js_superscript(c) {
                out.push_str("\\super ");
                for sc in sup.chars() {
                    if (sc as u32) >= 0x7F {
                        ref_push_rtf_u16(sc, out);
                    } else {
                        out.push(sc);
                    }
                }
                out.push_str("\\nosupersub{}");
            } else {
                ref_push_rtf_u16(c, out);
            }
        }
    }
}

fn ref_french_orthography_needs_edit(s: &str) -> bool {
    let bytes = s.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if matches!(b, b':' | b';' | b'?' | b'!') && i > 0 && bytes[i - 1] == b' ' {
            return true;
        }
        if b == 0xC2 && i + 1 < bytes.len() {
            if (bytes[i + 1] == 0xBB && i > 0 && bytes[i - 1] == b' ')
                || (bytes[i + 1] == 0xAB && i + 2 < bytes.len() && bytes[i + 2] == b' ')
            {
                return true;
            }
        }
    }
    false
}

fn ref_french_orthography_into(s: &str, out: &mut String) {
    out.clear();
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b' ' && i + 1 < bytes.len() {
            if matches!(bytes[i + 1], b':' | b';' | b'?' | b'!') {
                out.push('\u{202F}');
                out.push(bytes[i + 1] as char);
                i += 2;
                continue;
            }
            if i + 2 < bytes.len() && bytes[i + 1] == 0xC2 && bytes[i + 2] == 0xBB {
                out.push('\u{202F}');
                out.push('\u{00BB}');
                i += 3;
                continue;
            }
        }
        if i + 2 < bytes.len() && bytes[i] == 0xC2 && bytes[i + 1] == 0xAB && bytes[i + 2] == b' '
        {
            out.push('\u{00AB}');
            out.push('\u{202F}');
            i += 3;
            continue;
        }
        let c = s[i..].chars().next().unwrap();
        out.push(c);
        i += c.len_utf8();
    }
}

fn ref_is_clean_ascii_ingest_bytes(bytes: &[u8], check_french: bool) -> bool {
    let mut prev_space = false;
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

fn ref_scan_tag_or_quote_flags(bytes: &[u8]) -> (bool, bool) {
    let mut trig = false;
    let mut non_ascii = false;
    for &b in bytes {
        if matches!(b, b'<' | b'\'' | b'"') {
            trig = true;
        }
        if b >= 0x80 {
            non_ascii = true;
        }
    }
    (trig, non_ascii)
}

fn verify_all_simd_apis_on_str(s: &str, sc: &mut Scratch, ctx: &str, case_idx: usize) {
    assert_eq!(
        utf16_len(s),
        ref_utf16_len(s),
        "utf16_len mismatch ({ctx} #{case_idx})"
    );

    ref_escape_html_into(s, &mut sc.html_exp);
    sc.html_std.clear();
    sc.html_std.push_str("PRE:");
    sc.html_smart.clear();
    sc.html_smart.push_str("PRE:");
    escape_html_std_into(s, &mut sc.html_std);
    escape_html_into(s, &mut sc.html_smart);
    assert_eq!(
        &sc.html_std[4..],
        sc.html_exp.as_str(),
        "escape_html_std_into mismatch ({ctx} #{case_idx})"
    );
    assert_eq!(
        &sc.html_smart.as_str()[4..],
        sc.html_exp.as_str(),
        "escape_html_into mismatch ({ctx} #{case_idx})"
    );

    ref_escape_rtf_into(s, &mut sc.rtf_exp);
    sc.rtf_std.clear();
    sc.rtf_std.push_str("PRE:");
    sc.rtf_smart.clear();
    sc.rtf_smart.push_str("PRE:");
    escape_rtf_std_into(s, &mut sc.rtf_std);
    escape_rtf_into(s, &mut sc.rtf_smart);
    assert_eq!(
        &sc.rtf_std[4..],
        sc.rtf_exp.as_str(),
        "escape_rtf_std_into mismatch ({ctx} #{case_idx})"
    );
    assert_eq!(
        &sc.rtf_smart.as_str()[4..],
        sc.rtf_exp.as_str(),
        "escape_rtf_into mismatch ({ctx} #{case_idx})"
    );

    let needs_fr = french_orthography_needs_edit(s);
    assert_eq!(
        needs_fr,
        ref_french_orthography_needs_edit(s),
        "french_orthography_needs_edit mismatch ({ctx} #{case_idx})"
    );
    let fr = french_orthography(s);
    assert_eq!(
        matches!(fr, Cow::Borrowed(_)),
        !needs_fr,
        "french_orthography Cow::Borrowed disagree ({ctx} #{case_idx})"
    );
    ref_french_orthography_into(s, &mut sc.fr_exp);
    assert_eq!(
        fr.as_ref(),
        sc.fr_exp.as_str(),
        "french_orthography output mismatch ({ctx} #{case_idx})"
    );

    let bytes = s.as_bytes();
    assert_eq!(
        is_clean_ascii_ingest_bytes(bytes, true),
        ref_is_clean_ascii_ingest_bytes(bytes, true),
        "is_clean_ascii_ingest_bytes(true) mismatch ({ctx} #{case_idx})"
    );
    assert_eq!(
        is_clean_ascii_ingest_bytes(bytes, false),
        ref_is_clean_ascii_ingest_bytes(bytes, false),
        "is_clean_ascii_ingest_bytes(false) mismatch ({ctx} #{case_idx})"
    );
    assert_eq!(
        scan_tag_or_quote_flags(bytes),
        ref_scan_tag_or_quote_flags(bytes),
        "scan_tag_or_quote_flags mismatch ({ctx} #{case_idx})"
    );
}

/// Fast byte-slice scan check for sweeping large length/alignment grids under Miri.
#[cfg(miri)]
fn verify_scan_kernels_on_str(s: &str, ctx: &str, case_idx: usize) {
    assert_eq!(
        utf16_len(s),
        ref_utf16_len(s),
        "utf16_len mismatch ({ctx} #{case_idx})"
    );
    assert_eq!(
        french_orthography_needs_edit(s),
        ref_french_orthography_needs_edit(s),
        "french_orthography_needs_edit mismatch ({ctx} #{case_idx})"
    );
    let bytes = s.as_bytes();
    assert_eq!(
        is_clean_ascii_ingest_bytes(bytes, true),
        ref_is_clean_ascii_ingest_bytes(bytes, true),
        "is_clean_ascii_ingest_bytes(true) mismatch ({ctx} #{case_idx})"
    );
    assert_eq!(
        is_clean_ascii_ingest_bytes(bytes, false),
        ref_is_clean_ascii_ingest_bytes(bytes, false),
        "is_clean_ascii_ingest_bytes(false) mismatch ({ctx} #{case_idx})"
    );
    assert_eq!(
        scan_tag_or_quote_flags(bytes),
        ref_scan_tag_or_quote_flags(bytes),
        "scan_tag_or_quote_flags mismatch ({ctx} #{case_idx})"
    );
}

fn check_at_align(align_pad: usize, payload: &str, sc: &mut Scratch, ctx: &str, case_idx: usize) {
    sc.align_buf.clear();
    for _ in 0..align_pad {
        sc.align_buf.push('x');
    }
    sc.align_buf.push_str(payload);
    let mut ptr_buf = std::mem::take(&mut sc.align_buf);
    verify_all_simd_apis_on_str(&ptr_buf[align_pad..], sc, ctx, case_idx);
    ptr_buf.clear();
    sc.align_buf = ptr_buf;
}

fn fill_padded(buf: &mut String, prefix_len: usize, tok: &str, total_len: usize) {
    buf.clear();
    while buf.len() < prefix_len {
        buf.push('a');
    }
    buf.push_str(tok);
    while buf.len() < total_len {
        buf.push('b');
    }
}

#[test]
fn exhaustive_ascii_and_multibyte_alignments_and_lengths() {
    let mut tokens: Vec<String> = (0u8..=0x7F).map(|b| String::from(b as char)).collect();
    for extra in [
        "é",
        "£",
        "€",
        "—",
        "😀",
        "💩",
        "²",
        "™",
        "ª",
        "ᵉ",
        "  ",
        "\t\n",
        "\r\u{00A0}",
        "\u{00A0} ",
        "\u{202F}",
        "« ",
        " »",
        " :",
        " ;",
        " ?",
        " !",
    ] {
        tokens.push(extra.to_owned());
    }

    let mut sc = Scratch::new();

    #[cfg(miri)]
    {
        // Every alignment offset 0..=64
        let payload = "a b:c<d>e&f\"g'h\\i{j}k\té€😀";
        for align in 0..=64usize {
            sc.align_buf.clear();
            for _ in 0..align {
                sc.align_buf.push('x');
            }
            sc.align_buf.push_str(payload);
            verify_scan_kernels_on_str(&sc.align_buf[align..], "miri-align-scan", align);
            if align % 8 == 0 || align == 64 {
                check_at_align(align, payload, &mut sc, "miri-align-full", align);
            }
        }
        // Every buffer length 0..=160
        let mut s = String::with_capacity(160);
        for len in 0..=160usize {
            s.clear();
            for i in 0..len {
                s.push(match i % 17 {
                    0 => ' ',
                    5 => ':',
                    11 => '<',
                    15 => '\\',
                    _ => b'a'.wrapping_add((i % 26) as u8) as char,
                });
            }
            verify_scan_kernels_on_str(&s, "miri-len-scan", len);
            if matches!(len, 0 | 1 | 15 | 16 | 17 | 31 | 32 | 33 | 64 | 160) {
                check_at_align(len % 65, &s, &mut sc, "miri-len-full", len);
            }
        }
        // Every ASCII byte 0x00..=0x7F packed in 8x16-byte slices + individual special/multi-byte chars
        for chunk_idx in 0..8usize {
            let mut chunk = String::with_capacity(16);
            for b in (chunk_idx * 16)..((chunk_idx + 1) * 16) {
                chunk.push(b as u8 as char);
            }
            check_at_align(chunk_idx * 7, &chunk, &mut sc, "miri-ascii-pack", chunk_idx);
        }
        for (idx, tok) in tokens[128..].iter().enumerate() {
            let mut pad_buf = std::mem::take(&mut sc.pad_buf);
            fill_padded(&mut pad_buf, 15, tok, 33);
            check_at_align(idx % 65, &pad_buf, &mut sc, "miri-special-tok", idx);
            sc.pad_buf = pad_buf;
        }
        for b in [0x00u8, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x20, b'"', b'&', b'\'', b'<', b'>', b'\\', b'{', b'}', 0x7F] {
            let single = [b];
            let s_single = core::str::from_utf8(&single).unwrap();
            check_at_align((b as usize) % 65, s_single, &mut sc, "miri-ascii-special", b as usize);
        }
    }

    #[cfg(not(miri))]
    {
        let mut base = String::with_capacity(200);
        for i in 0..160usize {
            base.push(match i % 19 {
                0 => ' ',
                1 => ':',
                7 => '&',
                11 => '<',
                13 => '\\',
                17 => '\t',
                _ => b'a'.wrapping_add((i % 26) as u8) as char,
            });
        }
        for align in 0..=64usize {
            for len in 0..=160usize {
                check_at_align(align, &base[..len], &mut sc, "grid-align-len", align * 200 + len);
            }
        }

        for (t_idx, tok) in tokens.iter().enumerate() {
            for align in 0..=64usize {
                check_at_align(align, tok, &mut sc, "tok-bare", t_idx * 100 + align);
            }
            for total_len in [1usize, 7, 8, 15, 16, 17, 31, 32, 33, 63, 64, 65, 127, 128, 159, 160] {
                let align = total_len % 65;
                let mut pad_buf = std::mem::take(&mut sc.pad_buf);
                fill_padded(&mut pad_buf, 0, tok, total_len);
                check_at_align(align, &pad_buf, &mut sc, "tok-front", t_idx);
                fill_padded(&mut pad_buf, total_len / 2, tok, total_len);
                check_at_align((align + 7) % 65, &pad_buf, &mut sc, "tok-mid", t_idx);
                fill_padded(&mut pad_buf, total_len.saturating_sub(tok.len()), tok, total_len);
                check_at_align((align + 15) % 65, &pad_buf, &mut sc, "tok-tail", t_idx);
                sc.pad_buf = pad_buf;
            }
        }

        for mb in ["é", "£", "€", "—", "😀"] {
            for align in [0usize, 1, 15, 16, 31, 32, 64] {
                for len in 0..=160usize {
                    let mut pad_buf = std::mem::take(&mut sc.pad_buf);
                    fill_padded(&mut pad_buf, len / 2, mb, len);
                    check_at_align(align, &pad_buf, &mut sc, "multibyte-all-lengths", len);
                    sc.pad_buf = pad_buf;
                }
            }
        }
    }
}

#[test]
fn french_orthography_and_ingest_chunk_boundaries() {
    let french_pats = [
        " :", " ;", " ?", " !", " \u{00BB}", "\u{00AB} ",
        ":", ";", "?", "!", "\u{00BB}", "\u{00AB}", "x:", " \u{00A0}:", "\u{202F}:",
    ];
    let mut sc = Scratch::new();

    #[cfg(miri)]
    {
        for (bi, &b) in [15usize, 16, 17, 31, 32, 33].iter().enumerate() {
            for (pi, pat) in french_pats.iter().enumerate() {
                let mut pad_buf = std::mem::take(&mut sc.pad_buf);
                fill_padded(&mut pad_buf, b, pat, b + pat.len() + 3);
                if pi < 6 {
                    check_at_align((bi + pi) % 65, &pad_buf, &mut sc, "miri-french-full", bi * 32 + pi);
                } else {
                    verify_scan_kernels_on_str(&pad_buf, "miri-french-ctrl", bi * 32 + pi);
                }
                sc.pad_buf = pad_buf;
            }
        }
        for &len in &[16usize, 17, 24, 31, 32, 33] {
            for &pos in &[0usize, 15, 16, len - 1] {
                if pos < len {
                    for &ch in &["<", "'", "\"", "€", "😀"] {
                        let mut pad_buf = std::mem::take(&mut sc.pad_buf);
                        fill_padded(&mut pad_buf, pos, ch, len);
                        verify_scan_kernels_on_str(&pad_buf, "miri-scan-pos", len * 64 + pos);
                        sc.pad_buf = pad_buf;
                    }
                }
            }
        }
    }

    #[cfg(not(miri))]
    {
        let boundaries = [0usize, 1, 14, 15, 16, 17, 30, 31, 32, 33, 47, 48, 49, 63, 64, 65];
        for &b in &boundaries {
            for pat in &french_pats {
                for tail in [0usize, 1, 15, 16, 32] {
                    let mut pad_buf = std::mem::take(&mut sc.pad_buf);
                    fill_padded(&mut pad_buf, b, pat, b + pat.len() + tail);
                    for align in 0..=64usize {
                        check_at_align(align, &pad_buf, &mut sc, "french-boundary", b * 100 + align);
                    }
                    sc.pad_buf = pad_buf;
                }
            }
        }

        for len in 0..=36usize {
            for pos in 0..len {
                for &ch in &["<", "'", "\"", "é", "€", "😀"] {
                    let mut pad_buf = std::mem::take(&mut sc.pad_buf);
                    fill_padded(&mut pad_buf, pos, ch, len);
                    verify_all_simd_apis_on_str(&pad_buf, &mut sc, "single-pos-scan", len * 64 + pos);
                    sc.pad_buf = pad_buf;
                }
            }
        }

        for len in [15usize, 16, 17, 31, 32, 33, 64, 65] {
            for pos in 0..len.saturating_sub(1) {
                for &punct in &[":", ";", "?", "!"] {
                    let mut pad_buf = std::mem::take(&mut sc.pad_buf);
                    pad_buf.clear();
                    for _ in 0..pos {
                        pad_buf.push('z');
                    }
                    pad_buf.push(' ');
                    pad_buf.push_str(punct);
                    while pad_buf.len() < len {
                        pad_buf.push('w');
                    }
                    verify_all_simd_apis_on_str(&pad_buf, &mut sc, "ingest-space-punct", len * 100 + pos);
                    sc.pad_buf = pad_buf;
                }
            }
        }
    }
}

#[test]
fn randomized_splitmix64_valid_utf8_parity() {
    let alphabet: &[&str] = &[
        "a", "B", "0", " ", "\t", "\n", "\r", "\x0B", "\x0C", "<", ">", "&", "\"", "'", "\\", "{",
        "}", ":", ";", "?", "!", ".", ",", "\x7F", "\u{00A0}", "é", "£", "\u{00AB}", "\u{00BB}",
        "\u{202F}", "²", "™", "€", "—", "😀", "💩",
    ];

    let mut rng = SplitMix64::new(0x5EED_C17E_2026_1216);
    #[cfg(miri)]
    let iters = 500usize;
    #[cfg(not(miri))]
    let iters = 25_000usize;

    let fmts = [Markup::html(), Markup::rtf(), Markup::plain()];
    let mut sc = Scratch::new();
    let mut s = String::with_capacity(168);

    for iter in 0..iters {
        #[cfg(miri)]
        let max_len = if iter % 5 == 0 { 161 } else { 40 };
        #[cfg(not(miri))]
        let max_len = 161usize;

        let target_bytes = rng.next_usize(max_len);
        let align = rng.next_usize(65);
        s.clear();
        while s.len() < target_bytes {
            let tok = alphabet[rng.next_usize(alphabet.len())];
            if s.len() + tok.len() > 160 && !s.is_empty() {
                break;
            }
            s.push_str(tok);
        }
        check_at_align(align, &s, &mut sc, "splitmix64", iter);

        #[cfg(miri)]
        let run_markup = iter % 50 == 0;
        #[cfg(not(miri))]
        let run_markup = iter % 25 == 0;

        if run_markup {
            let opts = IngestOptions {
                is_number: iter % 2 == 0,
                not_serious: iter % 3 == 0,
                ..Default::default()
            };
            #[cfg(not(miri))]
            for fmt in &fmts {
                let build = fmt.ingest(&s, &opts);
                let _rendered = fmt.output(build.clone(), iter % 4 == 0);
                let lm = fmt.with_display(build, Some(DisplayMode::LeftMargin), true);
                let (_bib_out, offset, _tail) = fmt.output_bib_entry(lm, false);
                if matches!(fmt, Markup::Plain(_)) {
                    assert!(offset <= ref_utf16_len(&s) + 64);
                }
            }
            #[cfg(miri)]
            {
                // Always exercise Markup::ingest across Html/Rtf/Plain (even on slow-path inputs),
                // and exercise full render_tree + output_bib_entry (Queue::render + u16len) within
                // inline SmartString bounds so upstream smartstring-1.0.1 BoxedString::from(String)
                // Stacked Borrows UB (>23-byte slack capacity read) is not triggered.
                let plain = &fmts[2];
                let short = if s.len() <= 6 {
                    s.as_str()
                } else {
                    "ab c:d\"e"
                };
                let build_short = plain.ingest(short, &opts);
                let _rendered_short = plain.output(build_short.clone(), iter % 4 == 0);
                let lm_short = plain.with_display(build_short, Some(DisplayMode::LeftMargin), true);
                let (_bib_out, offset, _tail) = plain.output_bib_entry(lm_short, false);
                assert!(offset <= ref_utf16_len(short) + 16);

                let clean = "CleanAsciiStringForFastPathEscaping0123456789";
                for fmt in &fmts {
                    let build = fmt.ingest(clean, &IngestOptions::default());
                    let rendered = fmt.output(build, false);
                    assert_eq!(rendered.as_str(), clean);
                }
            }
        }
    }
}

#[test]
fn utf16_len_batch_flush_boundary() {
    #[cfg(miri)]
    let count = 140usize;
    #[cfg(not(miri))]
    let count = 4200usize; // > 127 * 32 bytes to exercise AVX2 & SSE2 batch==127 flush

    let mut sc = Scratch::new();
    let emojis = "😀".repeat(count);
    assert_eq!(utf16_len(&emojis), count * 2);
    check_at_align(13, &emojis[..128.min(emojis.len())], &mut sc, "emoji-prefix", 0);

    let mixed = format!("{}é€😀{}", "a".repeat(count), "b".repeat(17));
    assert_eq!(utf16_len(&mixed), ref_utf16_len(&mixed));
}
