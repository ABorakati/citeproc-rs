// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2026 Zinc Contributors

//! Bundled Citation Style Language (CSL) locale XML files and primary dialect resolution.
//!
//! This crate is pure Rust, has zero external runtime dependencies, and is compatible with
//! `wasm32-unknown-unknown`.

/// The US English CSL locale XML, always embedded regardless of feature flags.
pub const EN_US_XML: &str = include_str!("../data/locales-en-US.xml");

#[cfg(feature = "bundled")]
const AVAILABLE_LOCALES: &[&str] = &[
    "af-ZA",
    "ar",
    "bal-PK",
    "bg-BG",
    "brh-PK",
    "ca-AD",
    "cs-CZ",
    "cy-GB",
    "da-DK",
    "de-AT",
    "de-CH",
    "de-DE",
    "el-GR",
    "en-GB",
    "en-US",
    "es-CL",
    "es-ES",
    "es-MX",
    "et-EE",
    "eu",
    "fa-IR",
    "fi-FI",
    "fr-CA",
    "fr-FR",
    "gl-ES",
    "he-IL",
    "hi-IN",
    "hr-HR",
    "hu-HU",
    "hy-AM",
    "id-ID",
    "is-IS",
    "it-IT",
    "ja-JP",
    "km-KH",
    "ko-KR",
    "la",
    "lij-IT",
    "lt-LT",
    "lv-LV",
    "mn-MN",
    "ms-MY",
    "nb-NO",
    "nl-NL",
    "nn-NO",
    "pa-PK",
    "pl-PL",
    "pt-BR",
    "pt-PT",
    "ro-RO",
    "ru-RU",
    "sk-SK",
    "sl-SI",
    "sr-Cyrl-RS",
    "sr-Latn-RS",
    "sv-SE",
    "th-TH",
    "tl-PH",
    "tr-TR",
    "uk-UA",
    "vi-VN",
    "zh-CN",
    "zh-TW",
];

#[cfg(not(feature = "bundled"))]
const AVAILABLE_LOCALES: &[&str] = &["en-US"];

/// Returns a sorted list of all locale tags bundled in this build.
pub fn available_locales() -> &'static [&'static str] {
    AVAILABLE_LOCALES
}

/// Maps a language tag (or primary language subtag) to its primary CSL dialect tag,
/// following `CSL.LANG_BASES` from citeproc-js (`src/load.js`).
///
/// Accepts tags with `-` or `_` separators and performs case-insensitive ASCII matching on the
/// primary subtag (e.g., `"de"`, `"DE"`, `"de-XX"`, `"en_gb"`). Returns `None` for unknown
/// or empty language tags.
pub fn lang_base(lang: &str) -> Option<&'static str> {
    let trimmed = lang.trim();
    if trimmed.is_empty() {
        return None;
    }
    let primary = trimmed
        .split(|c| c == '-' || c == '_')
        .next()
        .unwrap_or("");
    if primary.is_empty() || !primary.is_ascii() {
        return None;
    }

    let mut buf = [0u8; 8];
    if primary.len() > buf.len() {
        return None;
    }
    for (dst, src) in buf.iter_mut().zip(primary.as_bytes().iter()) {
        *dst = src.to_ascii_lowercase();
    }
    let key = core::str::from_utf8(&buf[..primary.len()]).ok()?;

    // Port of CSL.LANG_BASES from citeproc-js/src/load.js (normalized to BCP-47 hyphen),
    // with `sr` mapped to bundled `sr-Cyrl-RS` plus all additional bundled CSL locales.
    match key {
        "af" => Some("af-ZA"),
        "ar" => Some("ar"),
        "bal" => Some("bal-PK"),
        "bg" => Some("bg-BG"),
        "brh" => Some("brh-PK"),
        "ca" => Some("ca-AD"),
        "cs" => Some("cs-CZ"),
        "cy" => Some("cy-GB"),
        "da" => Some("da-DK"),
        "de" => Some("de-DE"),
        "el" => Some("el-GR"),
        "en" => Some("en-US"),
        "es" => Some("es-ES"),
        "et" => Some("et-EE"),
        "eu" => Some("eu"),
        "fa" => Some("fa-IR"),
        "fi" => Some("fi-FI"),
        "fr" => Some("fr-FR"),
        "gl" => Some("gl-ES"),
        "he" => Some("he-IL"),
        "hi" => Some("hi-IN"),
        "hr" => Some("hr-HR"),
        "hu" => Some("hu-HU"),
        "hy" => Some("hy-AM"),
        "id" => Some("id-ID"),
        "is" => Some("is-IS"),
        "it" => Some("it-IT"),
        "ja" => Some("ja-JP"),
        "km" => Some("km-KH"),
        "ko" => Some("ko-KR"),
        "la" => Some("la"),
        "lij" => Some("lij-IT"),
        "lt" => Some("lt-LT"),
        "lv" => Some("lv-LV"),
        "mn" => Some("mn-MN"),
        "ms" => Some("ms-MY"),
        "nb" => Some("nb-NO"),
        "nl" => Some("nl-NL"),
        "nn" => Some("nn-NO"),
        "pa" => Some("pa-PK"),
        "pl" => Some("pl-PL"),
        "pt" => Some("pt-PT"),
        "ro" => Some("ro-RO"),
        "ru" => Some("ru-RU"),
        "sk" => Some("sk-SK"),
        "sl" => Some("sl-SI"),
        "sr" => Some("sr-Cyrl-RS"),
        "sv" => Some("sv-SE"),
        "th" => Some("th-TH"),
        "tl" => Some("tl-PH"),
        "tr" => Some("tr-TR"),
        "uk" => Some("uk-UA"),
        "vi" => Some("vi-VN"),
        "zh" => Some("zh-CN"),
        _ => None,
    }
}

/// Looks up an exact bundled locale XML by normalized lowercase tag (e.g. `"en-us"`, `"sr-cyrl-rs"`).
fn exact_locale_xml(normalized_lower: &str) -> Option<&'static str> {
    #[cfg(not(feature = "bundled"))]
    {
        if normalized_lower == "en-us" {
            return Some(EN_US_XML);
        }
        None
    }

    #[cfg(feature = "bundled")]
    match normalized_lower {
        "af-za" => Some(include_str!("../data/locales-af-ZA.xml")),
        "ar" => Some(include_str!("../data/locales-ar.xml")),
        "bal-pk" => Some(include_str!("../data/locales-bal-PK.xml")),
        "bg-bg" => Some(include_str!("../data/locales-bg-BG.xml")),
        "brh-pk" => Some(include_str!("../data/locales-brh-PK.xml")),
        "ca-ad" => Some(include_str!("../data/locales-ca-AD.xml")),
        "cs-cz" => Some(include_str!("../data/locales-cs-CZ.xml")),
        "cy-gb" => Some(include_str!("../data/locales-cy-GB.xml")),
        "da-dk" => Some(include_str!("../data/locales-da-DK.xml")),
        "de-at" => Some(include_str!("../data/locales-de-AT.xml")),
        "de-ch" => Some(include_str!("../data/locales-de-CH.xml")),
        "de-de" => Some(include_str!("../data/locales-de-DE.xml")),
        "el-gr" => Some(include_str!("../data/locales-el-GR.xml")),
        "en-gb" => Some(include_str!("../data/locales-en-GB.xml")),
        "en-us" => Some(EN_US_XML),
        "es-cl" => Some(include_str!("../data/locales-es-CL.xml")),
        "es-es" => Some(include_str!("../data/locales-es-ES.xml")),
        "es-mx" => Some(include_str!("../data/locales-es-MX.xml")),
        "et-ee" => Some(include_str!("../data/locales-et-EE.xml")),
        "eu" => Some(include_str!("../data/locales-eu.xml")),
        "fa-ir" => Some(include_str!("../data/locales-fa-IR.xml")),
        "fi-fi" => Some(include_str!("../data/locales-fi-FI.xml")),
        "fr-ca" => Some(include_str!("../data/locales-fr-CA.xml")),
        "fr-fr" => Some(include_str!("../data/locales-fr-FR.xml")),
        "gl-es" => Some(include_str!("../data/locales-gl-ES.xml")),
        "he-il" => Some(include_str!("../data/locales-he-IL.xml")),
        "hi-in" => Some(include_str!("../data/locales-hi-IN.xml")),
        "hr-hr" => Some(include_str!("../data/locales-hr-HR.xml")),
        "hu-hu" => Some(include_str!("../data/locales-hu-HU.xml")),
        "hy-am" => Some(include_str!("../data/locales-hy-AM.xml")),
        "id-id" => Some(include_str!("../data/locales-id-ID.xml")),
        "is-is" => Some(include_str!("../data/locales-is-IS.xml")),
        "it-it" => Some(include_str!("../data/locales-it-IT.xml")),
        "ja-jp" => Some(include_str!("../data/locales-ja-JP.xml")),
        "km-kh" => Some(include_str!("../data/locales-km-KH.xml")),
        "ko-kr" => Some(include_str!("../data/locales-ko-KR.xml")),
        "la" => Some(include_str!("../data/locales-la.xml")),
        "lij-it" => Some(include_str!("../data/locales-lij-IT.xml")),
        "lt-lt" => Some(include_str!("../data/locales-lt-LT.xml")),
        "lv-lv" => Some(include_str!("../data/locales-lv-LV.xml")),
        "mn-mn" => Some(include_str!("../data/locales-mn-MN.xml")),
        "ms-my" => Some(include_str!("../data/locales-ms-MY.xml")),
        "nb-no" => Some(include_str!("../data/locales-nb-NO.xml")),
        "nl-nl" => Some(include_str!("../data/locales-nl-NL.xml")),
        "nn-no" => Some(include_str!("../data/locales-nn-NO.xml")),
        "pa-pk" => Some(include_str!("../data/locales-pa-PK.xml")),
        "pl-pl" => Some(include_str!("../data/locales-pl-PL.xml")),
        "pt-br" => Some(include_str!("../data/locales-pt-BR.xml")),
        "pt-pt" => Some(include_str!("../data/locales-pt-PT.xml")),
        "ro-ro" => Some(include_str!("../data/locales-ro-RO.xml")),
        "ru-ru" => Some(include_str!("../data/locales-ru-RU.xml")),
        "sk-sk" => Some(include_str!("../data/locales-sk-SK.xml")),
        "sl-si" => Some(include_str!("../data/locales-sl-SI.xml")),
        "sr-rs" | "sr-cyrl-rs" => Some(include_str!("../data/locales-sr-Cyrl-RS.xml")),
        "sr-latn-rs" => Some(include_str!("../data/locales-sr-Latn-RS.xml")),
        "sv-se" => Some(include_str!("../data/locales-sv-SE.xml")),
        "th-th" => Some(include_str!("../data/locales-th-TH.xml")),
        "tl-ph" => Some(include_str!("../data/locales-tl-PH.xml")),
        "tr-tr" => Some(include_str!("../data/locales-tr-TR.xml")),
        "uk-ua" => Some(include_str!("../data/locales-uk-UA.xml")),
        "vi-vn" => Some(include_str!("../data/locales-vi-VN.xml")),
        "zh-cn" => Some(include_str!("../data/locales-zh-CN.xml")),
        "zh-tw" => Some(include_str!("../data/locales-zh-TW.xml")),
        _ => None,
    }
}

/// Normalizes an ASCII language tag (e.g. `"en_gb"` -> `"en-gb"`) into a stack buffer.
/// Returns `None` if empty, non-ASCII, or longer than the buffer.
fn normalize_tag_lower<'a>(lang: &str, buf: &'a mut [u8; 32]) -> Option<&'a str> {
    let trimmed = lang.trim();
    if trimmed.is_empty() || !trimmed.is_ascii() || trimmed.len() > buf.len() {
        return None;
    }
    for (dst, &b) in buf.iter_mut().zip(trimmed.as_bytes()) {
        *dst = if b == b'_' {
            b'-'
        } else {
            b.to_ascii_lowercase()
        };
    }
    core::str::from_utf8(&buf[..trimmed.len()]).ok()
}

/// Returns the bundled CSL locale XML for `lang`, if available.
///
/// Lookup performs case-insensitive normalization of `-` and `_` separators (e.g. `"en_gb"`
/// matches `"en-GB"`). If an exact match is not found, it falls back via [`lang_base`] to the
/// primary dialect (e.g. `"de"` -> `"de-DE"`, `"fr-BE"` -> `"fr-FR"`, `"zh"` -> `"zh-CN"`).
///
/// Returns `None` for unknown tags (or when a non-`en-US` locale is requested while the
/// `bundled` feature is disabled). Never panics.
pub fn locale_xml(lang: &str) -> Option<&'static str> {
    let mut buf = [0u8; 32];
    let normalized = normalize_tag_lower(lang, &mut buf)?;
    if let Some(xml) = exact_locale_xml(normalized) {
        return Some(xml);
    }
    let base = lang_base(normalized)?;
    let mut base_buf = [0u8; 32];
    let base_norm = normalize_tag_lower(base, &mut base_buf)?;
    exact_locale_xml(base_norm)
}

/// Returns the bundled CSL locale XML for `lang`, falling back to [`EN_US_XML`] if `lang`
/// cannot be resolved to a bundled locale. Never panics.
pub fn locale_xml_or_default(lang: &str) -> &'static str {
    locale_xml(lang).unwrap_or(EN_US_XML)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn en_us_always_available() {
        assert!(!EN_US_XML.is_empty());
        assert!(EN_US_XML.contains("<locale"));
        assert!(EN_US_XML.contains("xml:lang=\"en-US\""));
        assert_eq!(locale_xml("en-US"), Some(EN_US_XML));
        assert_eq!(locale_xml("en_us"), Some(EN_US_XML));
        assert_eq!(locale_xml("EN-us"), Some(EN_US_XML));
        assert_eq!(locale_xml("en"), Some(EN_US_XML));
        assert_eq!(locale_xml_or_default("unknown-XX"), EN_US_XML);
    }

    #[test]
    fn lang_base_matches_citeproc_js() {
        let expected = [
            ("af", "af-ZA"),
            ("ar", "ar"),
            ("bal", "bal-PK"),
            ("bg", "bg-BG"),
            ("brh", "brh-PK"),
            ("ca", "ca-AD"),
            ("cs", "cs-CZ"),
            ("cy", "cy-GB"),
            ("da", "da-DK"),
            ("de", "de-DE"),
            ("el", "el-GR"),
            ("en", "en-US"),
            ("es", "es-ES"),
            ("et", "et-EE"),
            ("eu", "eu"),
            ("fa", "fa-IR"),
            ("fi", "fi-FI"),
            ("fr", "fr-FR"),
            ("gl", "gl-ES"),
            ("he", "he-IL"),
            ("hi", "hi-IN"),
            ("hr", "hr-HR"),
            ("hu", "hu-HU"),
            ("hy", "hy-AM"),
            ("id", "id-ID"),
            ("is", "is-IS"),
            ("it", "it-IT"),
            ("ja", "ja-JP"),
            ("km", "km-KH"),
            ("ko", "ko-KR"),
            ("la", "la"),
            ("lij", "lij-IT"),
            ("lt", "lt-LT"),
            ("lv", "lv-LV"),
            ("mn", "mn-MN"),
            ("ms", "ms-MY"),
            ("nb", "nb-NO"),
            ("nl", "nl-NL"),
            ("nn", "nn-NO"),
            ("pa", "pa-PK"),
            ("pl", "pl-PL"),
            ("pt", "pt-PT"),
            ("ro", "ro-RO"),
            ("ru", "ru-RU"),
            ("sk", "sk-SK"),
            ("sl", "sl-SI"),
            ("sr", "sr-Cyrl-RS"),
            ("sv", "sv-SE"),
            ("th", "th-TH"),
            ("tl", "tl-PH"),
            ("tr", "tr-TR"),
            ("uk", "uk-UA"),
            ("vi", "vi-VN"),
            ("zh", "zh-CN"),
        ];
        assert_eq!(expected.len(), 54);
        for (input, base) in expected {
            assert_eq!(lang_base(input), Some(base), "failed for {input}");
            assert_eq!(
                lang_base(&input.to_ascii_uppercase()),
                Some(base),
                "failed uppercase for {input}"
            );
        }
        assert_eq!(lang_base("de-AT"), Some("de-DE"));
        assert_eq!(lang_base("en_GB"), Some("en-US"));
        assert_eq!(lang_base(""), None);
        assert_eq!(lang_base("   "), None);
        assert_eq!(lang_base("xx"), None);
        assert_eq!(lang_base("tlh-KL"), None);
        assert_eq!(lang_base("verylonglanguagecode"), None);
        assert_eq!(lang_base("ü-DE"), None);
    }

    #[test]
    fn unknown_and_malformed_inputs_never_panic() {
        assert_eq!(locale_xml(""), None);
        assert_eq!(locale_xml("   "), None);
        assert_eq!(locale_xml("xx"), None);
        assert_eq!(locale_xml("xx-YY"), None);
        assert_eq!(locale_xml("tlh"), None);
        assert_eq!(locale_xml("éé-FR"), None);
        assert_eq!(
            locale_xml("very-long-invalid-locale-tag-exceeding-buffer-limit"),
            None
        );

        assert_eq!(locale_xml_or_default(""), EN_US_XML);
        assert_eq!(locale_xml_or_default("xx-YY"), EN_US_XML);
        assert_eq!(locale_xml_or_default("éé"), EN_US_XML);
    }

    #[cfg(feature = "bundled")]
    #[test]
    fn bundled_resolution_and_dialects() {
        assert_eq!(locale_xml("de"), locale_xml("de-DE"));
        assert_eq!(locale_xml("fr"), locale_xml("fr-FR"));
        assert_eq!(locale_xml("zh"), locale_xml("zh-CN"));
        assert_eq!(locale_xml("en_gb"), locale_xml("en-GB"));
        assert_eq!(locale_xml("DE_at"), locale_xml("de-AT"));
        assert_eq!(locale_xml("sr"), locale_xml("sr-Cyrl-RS"));
        assert_eq!(locale_xml("sr-RS"), locale_xml("sr-Cyrl-RS"));
        assert_eq!(locale_xml("sr_cyrl_rs"), locale_xml("sr-Cyrl-RS"));
        assert_eq!(locale_xml("sr-LATN-rs"), locale_xml("sr-Latn-RS"));
        assert_eq!(locale_xml("bal"), locale_xml("bal-PK"));
        assert_eq!(locale_xml("brh"), locale_xml("brh-PK"));
        assert_eq!(locale_xml("cy"), locale_xml("cy-GB"));
        assert_eq!(locale_xml("gl"), locale_xml("gl-ES"));
        assert_eq!(locale_xml("hi"), locale_xml("hi-IN"));
        assert_eq!(locale_xml("hy"), locale_xml("hy-AM"));
        assert_eq!(locale_xml("id"), locale_xml("id-ID"));
        assert_eq!(locale_xml("la"), locale_xml("la"));
        assert_eq!(locale_xml("lij"), locale_xml("lij-IT"));
        assert_eq!(locale_xml("ms"), locale_xml("ms-MY"));
        assert_eq!(locale_xml("pa"), locale_xml("pa-PK"));
        assert_eq!(locale_xml("tl"), locale_xml("tl-PH"));
        assert_eq!(locale_xml("fr-BE"), locale_xml("fr-FR"));
        assert_eq!(locale_xml("en-AU"), Some(EN_US_XML));
        assert_ne!(locale_xml("en-GB"), Some(EN_US_XML));
        assert_ne!(locale_xml("de-AT"), locale_xml("de-DE"));
        assert_ne!(locale_xml("zh-TW"), locale_xml("zh-CN"));
    }

    #[cfg(feature = "bundled")]
    #[test]
    fn all_63_bundled_locales_are_valid_xml() {
        let locales = available_locales();
        assert_eq!(locales.len(), 63);

        // Verify strictly sorted and unique
        for pair in locales.windows(2) {
            assert!(
                pair[0] < pair[1],
                "locales not strictly sorted: {} vs {}",
                pair[0],
                pair[1]
            );
        }

        for &tag in locales {
            let xml = locale_xml(tag).unwrap_or_else(|| panic!("missing locale {tag}"));
            assert!(!xml.is_empty(), "empty XML for {tag}");
            assert!(
                xml.contains("<locale"),
                "missing <locale tag in {tag}"
            );
            assert!(
                xml.contains("</locale>"),
                "missing </locale> closing tag in {tag}"
            );
            assert!(
                xml.contains("http://purl.org/net/xbiblio/csl"),
                "missing CSL namespace in {tag}"
            );
            let expected_lang_attr = format!("xml:lang=\"{tag}\"");
            assert!(
                xml.contains(&expected_lang_attr),
                "missing {expected_lang_attr} in {tag}"
            );
            assert_eq!(locale_xml_or_default(tag), xml);
        }
    }

    #[cfg(not(feature = "bundled"))]
    #[test]
    fn non_bundled_only_has_en_us() {
        assert_eq!(available_locales(), &["en-US"]);
        assert_eq!(locale_xml("en-US"), Some(EN_US_XML));
        assert_eq!(locale_xml("en"), Some(EN_US_XML));
        assert_eq!(locale_xml("de-DE"), None);
        assert_eq!(locale_xml("de"), None);
        assert_eq!(locale_xml_or_default("de-DE"), EN_US_XML);
    }
}
