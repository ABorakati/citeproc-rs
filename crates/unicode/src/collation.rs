// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! Locale-aware Unicode Collation Algorithm (UCA) sorting via ICU4X 2.x, plus
//! BCE/CE sort-year key encoding.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use icu_collator::options::{AlternateHandling, CollatorOptions, MaxVariable, Strength};
use icu_collator::preferences::CollationNumericOrdering;
use icu_collator::{Collator, CollatorBorrowed, CollatorPreferences};
use icu_locale::Locale;

const MAX_COLLATOR_CACHE_ENTRIES: usize = 128;

type CollatorCache = HashMap<(String, CollationOptions), Arc<CollatorBorrowed<'static>>>;

static COLLATOR_CACHE: OnceLock<Mutex<CollatorCache>> = OnceLock::new();

/// Comparison strength for [`LocaleCollator`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CollationStrength {
    /// Base letters only (case- and accent-insensitive except where a locale
    /// tailors accented characters as primary differences, e.g. Swedish `å/ä/ö`
    /// or Spanish `ñ`). Corresponds to ECMA-402 `sensitivity: "base"`.
    Primary,
    /// Base letters and diacritics (case-insensitive). Distinguishes e.g.
    /// German `a < ä` and French `e < é` while keeping `A == a`.
    /// Corresponds to ECMA-402 `sensitivity: "accent"`.
    #[default]
    Secondary,
    /// Base letters, diacritics, and case. Corresponds to ECMA-402
    /// `sensitivity: "variant"`.
    Tertiary,
}

impl From<CollationStrength> for Strength {
    fn from(s: CollationStrength) -> Self {
        match s {
            CollationStrength::Primary => Strength::Primary,
            CollationStrength::Secondary => Strength::Secondary,
            CollationStrength::Tertiary => Strength::Tertiary,
        }
    }
}

/// Configuration options for [`LocaleCollator`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CollationOptions {
    /// Whether digit runs compare numerically (`"2" < "10"`), matching
    /// `citeproc-js` / `Intl.Collator({ numeric: true })`.
    pub numeric: bool,
    /// Whether punctuation and spaces are shifted to quaternary level,
    /// matching `citeproc-js` / `Intl.Collator({ ignorePunctuation: true })`.
    pub ignore_punctuation: bool,
    /// Collation comparison strength.
    pub strength: CollationStrength,
}

impl Default for CollationOptions {
    fn default() -> Self {
        Self {
            numeric: true,
            ignore_punctuation: true,
            strength: CollationStrength::Secondary,
        }
    }
}

impl CollationOptions {
    /// Exact `citeproc-js` `Intl.Collator` options (`sensitivity: "base"`,
    /// `ignorePunctuation: true`, `numeric: true`).
    pub const fn citeproc_js() -> Self {
        Self {
            numeric: true,
            ignore_punctuation: true,
            strength: CollationStrength::Primary,
        }
    }
}

const INLINE_SORT_KEY_CAP: usize = 24;

/// A binary UCA sort key with an 8-byte big-endian comparison prefix and an
/// inline 24-byte buffer so short keys require zero heap allocation.
///
/// For any two strings `a` and `b` compared under the same [`LocaleCollator`]
/// at [`CollationStrength::Primary`], [`CollationStrength::Secondary`], or
/// [`CollationStrength::Tertiary`], `collator.sort_key(a).cmp(&collator.sort_key(b))`
/// matches `collator.compare(a, b)`.
#[derive(Clone, Debug)]
pub struct CollationSortKey {
    prefix_u64: u64,
    storage: SortKeyStorage,
}

#[derive(Clone, Debug)]
enum SortKeyStorage {
    Small {
        buf: [u8; INLINE_SORT_KEY_CAP],
        len: u8,
    },
    Heap(Vec<u8>),
}

impl CollationSortKey {
    #[inline]
    fn from_inline(buf: [u8; INLINE_SORT_KEY_CAP], len: usize) -> Self {
        debug_assert!(len <= INLINE_SORT_KEY_CAP);
        debug_assert!(!buf[..len].contains(&0));
        let prefix_u64 = u64::from_be_bytes([
            buf[0], buf[1], buf[2], buf[3], buf[4], buf[5], buf[6], buf[7],
        ]);
        Self {
            prefix_u64,
            storage: SortKeyStorage::Small {
                buf,
                len: len as u8,
            },
        }
    }

    fn from_vec(vec: Vec<u8>) -> Self {
        debug_assert!(!vec.contains(&0));
        if vec.len() <= INLINE_SORT_KEY_CAP {
            let mut buf = [0u8; INLINE_SORT_KEY_CAP];
            buf[..vec.len()].copy_from_slice(&vec);
            return Self::from_inline(buf, vec.len());
        }
        let prefix_u64 = u64::from_be_bytes([
            vec[0], vec[1], vec[2], vec[3], vec[4], vec[5], vec[6], vec[7],
        ]);
        Self {
            prefix_u64,
            storage: SortKeyStorage::Heap(vec),
        }
    }

    /// Returns the big-endian 64-bit prefix of the sort key (zero-padded on
    /// the right if shorter than 8 bytes).
    #[inline]
    pub fn prefix_u64(&self) -> u64 {
        self.prefix_u64
    }

    /// Returns the raw UCA sort-key bytes.
    #[inline]
    pub fn as_bytes(&self) -> &[u8] {
        match &self.storage {
            SortKeyStorage::Small { buf, len } => &buf[..usize::from(*len)],
            SortKeyStorage::Heap(vec) => vec.as_slice(),
        }
    }

    /// Returns the length of the sort key in bytes.
    #[inline]
    pub fn len(&self) -> usize {
        match &self.storage {
            SortKeyStorage::Small { len, .. } => usize::from(*len),
            SortKeyStorage::Heap(vec) => vec.len(),
        }
    }

    /// Returns `true` if the sort key has zero bytes.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl AsRef<[u8]> for CollationSortKey {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl Hash for CollationSortKey {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_bytes().hash(state);
    }
}

impl PartialEq for CollationSortKey {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.prefix_u64 == other.prefix_u64 && self.as_bytes() == other.as_bytes()
    }
}

impl Eq for CollationSortKey {}

impl PartialOrd for CollationSortKey {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for CollationSortKey {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        match self.prefix_u64.cmp(&other.prefix_u64) {
            Ordering::Equal => {
                let len_a = self.len();
                let len_b = other.len();
                if len_a <= 8 && len_b <= 8 {
                    len_a.cmp(&len_b)
                } else {
                    self.as_bytes()[8.min(len_a)..].cmp(&other.as_bytes()[8.min(len_b)..])
                }
            }
            non_eq => non_eq,
        }
    }
}

/// A pre-built, reusable locale-aware UCA collator.
///
/// Construct once per sort operation via [`LocaleCollator::new`] or
/// [`LocaleCollator::with_options`] and reuse across all comparisons.
///
/// Never panics on malformed or unknown BCP-47 locale tags; falls back cleanly
/// to the root (`und`) collation.
#[derive(Clone)]
pub struct LocaleCollator {
    inner: Arc<CollatorBorrowed<'static>>,
}

impl std::fmt::Debug for LocaleCollator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocaleCollator").finish_non_exhaustive()
    }
}

impl LocaleCollator {
    /// Construct a [`LocaleCollator`] for the given BCP-47 locale tag (e.g.
    /// `"en-US"`, `"de-DE"`, `"sv-SE"`, `"fr_FR"`) using default options
    /// (`numeric: true`, `ignore_punctuation: true`,
    /// `strength: CollationStrength::Secondary`).
    ///
    /// Invalid or unrecognized locale tags fall back cleanly without panicking.
    pub fn new(locale: &str) -> Self {
        Self::with_options(locale, CollationOptions::default())
    }

    /// Construct a [`LocaleCollator`] for the given BCP-47 locale tag with
    /// explicit [`CollationOptions`].
    ///
    /// Invalid or unrecognized locale tags fall back cleanly without panicking.
    pub fn with_options(locale: &str, options: CollationOptions) -> Self {
        let parsed = parse_locale_fallback(locale);
        let cache_key = (parsed.to_string(), options);
        let cache_lock = COLLATOR_CACHE.get_or_init(|| Mutex::new(HashMap::new()));

        {
            let guard = cache_lock.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(cached) = guard.get(&cache_key) {
                return Self {
                    inner: Arc::clone(cached),
                };
            }
        }

        let icu_opts = to_icu_options(options);
        let prefs = to_icu_prefs(&parsed, options);

        let built = Arc::new(
            Collator::try_new(prefs, icu_opts)
                .or_else(|_| {
                    let fallback = Locale::UNKNOWN;
                    Collator::try_new(to_icu_prefs(&fallback, options), icu_opts)
                })
                .or_else(|_| {
                    Collator::try_new(CollatorPreferences::default(), CollatorOptions::default())
                })
                .expect("ICU4X compiled root collation data must be present"),
        );

        let mut guard = cache_lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.get(&cache_key) {
            return Self {
                inner: Arc::clone(existing),
            };
        }
        if guard.len() >= MAX_COLLATOR_CACHE_ENTRIES {
            guard.clear();
        }
        guard.insert(cache_key, Arc::clone(&built));

        Self { inner: built }
    }

    /// Compare two strings according to this collator's locale and options.
    #[inline]
    pub fn compare(&self, a: &str, b: &str) -> Ordering {
        self.inner.compare(a, b)
    }

    /// Compute a reusable UCA binary sort key for `s` according to this
    /// collator's locale and options.
    ///
    /// Keys of at most 24 bytes are stored inline without heap allocation.
    #[inline]
    pub fn sort_key(&self, s: &str) -> CollationSortKey {
        let mut buf = [0u8; INLINE_SORT_KEY_CAP];
        match self.inner.write_sort_key_to(s, &mut buf[..]) {
            Ok(len) => CollationSortKey::from_inline(buf, len),
            Err(_) => {
                let mut vec = Vec::with_capacity(s.len().saturating_mul(2).max(32));
                let Ok(()) = self.inner.write_sort_key_to(s, &mut vec);
                CollationSortKey::from_vec(vec)
            }
        }
    }

    /// Append the raw UCA sort-key bytes for `s` to `out`.
    #[inline]
    pub fn write_sort_key_bytes(&self, s: &str, out: &mut Vec<u8>) {
        let Ok(()) = self.inner.write_sort_key_to(s, out);
    }

    /// Convenience helper to sort a slice of strings in place using this
    /// collator.
    pub fn sort_strs<S: AsRef<str>>(&self, slice: &mut [S]) {
        slice.sort_by(|a, b| self.compare(a.as_ref(), b.as_ref()));
    }
}

fn to_icu_options(options: CollationOptions) -> CollatorOptions {
    let mut icu_opts = CollatorOptions::default();
    icu_opts.strength = Some(options.strength.into());
    if options.ignore_punctuation {
        icu_opts.alternate_handling = Some(AlternateHandling::Shifted);
        icu_opts.max_variable = Some(MaxVariable::Punctuation);
    } else {
        icu_opts.alternate_handling = Some(AlternateHandling::NonIgnorable);
    }
    icu_opts
}

fn to_icu_prefs(locale: &Locale, options: CollationOptions) -> CollatorPreferences {
    let mut prefs = CollatorPreferences::from(locale);
    prefs.numeric_ordering = Some(if options.numeric {
        CollationNumericOrdering::True
    } else {
        CollationNumericOrdering::False
    });
    prefs
}

/// Parse a BCP-47 locale string leniently (accepting `_` separators, trimming
/// whitespace, falling back to primary subtag or `und`). Never panics.
pub(crate) fn parse_locale_fallback(raw: &str) -> Locale {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Locale::UNKNOWN;
    }

    let normalized = if trimmed.contains('_') {
        trimmed.replace('_', "-")
    } else {
        trimmed.to_owned()
    };

    if let Ok(loc) = Locale::try_from_str(&normalized) {
        return loc;
    }

    // Try just the primary language subtag before '-', '_', or whitespace.
    if let Some(primary) = normalized.split(['-', ' ', '\t']).next() {
        if !primary.is_empty() {
            if let Ok(loc) = Locale::try_from_str(primary) {
                return loc;
            }
        }
    }

    Locale::UNKNOWN
}

/// Encode a signed astronomical/historical year into a fixed-format sort key
/// so that both plain lexicographic and UCA (including numeric-aware) sorting
/// order BCE (negative) years strictly before CE (non-negative) years in
/// chronological order.
///
/// - Negative years (`year < 0`) encode as `N{offset:010}` where
///   `offset = (year as i64) + (i32::MAX as i64 + 1)`, mapping `i32::MIN..=-1`
///   monotonically to `0..=2_147_483_647`.
/// - Non-negative years (`year >= 0`) encode as `P{year:010}` (e.g. `2026` ->
///   `"P0000002026"`), covering the full `0..=i32::MAX` range in fixed width.
///
/// Since `'N' < 'P'` in both ASCII and every UCA locale, all negative years
/// sort before all non-negative years, and within each half earlier years sort
/// before later years.
pub fn encode_sort_year(year: i32) -> String {
    if year < 0 {
        const NEG_OFFSET: i64 = (i32::MAX as i64) + 1; // 2_147_483_648
        let encoded = (year as i64) + NEG_OFFSET;
        format!("N{encoded:010}")
    } else {
        format!("P{year:010}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_basic_and_case_insensitive() {
        let c = LocaleCollator::new("en-US");
        assert_eq!(c.compare("Aaa", "ABC"), Ordering::Less);
        assert_eq!(c.compare("apple", "Apple"), Ordering::Equal);
        assert_eq!(c.compare("Aalto", "Álvarez"), Ordering::Less);
    }

    #[test]
    fn english_numeric_ordering() {
        let numeric = LocaleCollator::new("en-US");
        assert_eq!(numeric.compare("item 2", "item 10"), Ordering::Less);
        assert_eq!(numeric.compare("Chapter 1", "Chapter 2"), Ordering::Less);
        assert_eq!(numeric.compare("Chapter 2", "Chapter 10"), Ordering::Less);
        assert_eq!(numeric.compare("2", "10"), Ordering::Less);

        let non_numeric = LocaleCollator::with_options(
            "en-US",
            CollationOptions {
                numeric: false,
                ..Default::default()
            },
        );
        assert_eq!(non_numeric.compare("item 10", "item 2"), Ordering::Less);
    }

    #[test]
    fn ignore_punctuation_matches_citeproc_js() {
        let c = LocaleCollator::new("en-US");
        let mut items = vec![
            "Simple “title” here C",
            "Simple title, here A",
            "“Simple title here B”",
        ];
        c.sort_strs(&mut items);
        assert_eq!(
            items,
            vec![
                "Simple title, here A",
                "“Simple title here B”",
                "Simple “title” here C",
            ]
        );

        // Leading apostrophe on Dutch name particle ('t Horvath sorts under 't')
        let mut names = vec!["Vooz", "’t Horvath", "Klabdaggit", "d’Wander"];
        c.sort_strs(&mut names);
        assert_eq!(names, vec!["d’Wander", "Klabdaggit", "’t Horvath", "Vooz"]);
    }

    #[test]
    fn swedish_collation_order() {
        let c = LocaleCollator::new("sv-SE");
        let mut words = vec!["ö", "ä", "å", "z", "a"];
        c.sort_strs(&mut words);
        assert_eq!(words, vec!["a", "z", "å", "ä", "ö"]);
    }

    #[test]
    fn german_collation_order() {
        let c = LocaleCollator::new("de-DE");
        assert_eq!(c.compare("Aachen", "Ähren"), Ordering::Less);
        assert_eq!(c.compare("Ähren", "Berlin"), Ordering::Less);
        assert_eq!(c.compare("Muller", "Müller"), Ordering::Less);
        assert_eq!(c.compare("Müller", "Muster"), Ordering::Less);
        assert_eq!(c.compare("Masse", "Maße"), Ordering::Less);

        // Phonebook collation tailoring (ä == ae)
        let phonebook = LocaleCollator::new("de-DE-u-co-phonebk");
        assert_eq!(phonebook.compare("Adler", "Ähren"), Ordering::Less);
        assert_eq!(phonebook.compare("Ähren", "Ahorn"), Ordering::Less);
    }

    #[test]
    fn spanish_collation_order() {
        let c = LocaleCollator::new("es-ES");
        // In Spanish, ñ is a distinct primary letter between n and o:
        // cana < canto < caña < caos, and nino < niño < nube.
        let mut words = vec!["caos", "canto", "caña", "cana", "niño", "nino", "nube"];
        c.sort_strs(&mut words);
        assert_eq!(
            words,
            vec!["cana", "canto", "caña", "caos", "nino", "niño", "nube"]
        );
    }

    #[test]
    fn citeproc_js_primary_strength_options() {
        let c = LocaleCollator::with_options("en-US", CollationOptions::citeproc_js());
        assert_eq!(c.compare("resume", "résumé"), Ordering::Equal);
        assert_eq!(c.compare("item 2", "item 10"), Ordering::Less);
        assert_eq!(c.compare("[alpha]", "alpha"), Ordering::Equal);
    }

    #[test]
    fn french_collation_order() {
        let c = LocaleCollator::new("fr-FR");
        assert_eq!(c.compare("cote", "coté"), Ordering::Less);
        assert_eq!(c.compare("coté", "côte"), Ordering::Less);
        assert_eq!(c.compare("côte", "côté"), Ordering::Less);

        // Canadian French uses backward secondary weight for accents.
        let ca = LocaleCollator::new("fr-CA");
        assert_eq!(ca.compare("cote", "côte"), Ordering::Less);
        assert_eq!(ca.compare("côte", "coté"), Ordering::Less);
        assert_eq!(ca.compare("coté", "côté"), Ordering::Less);
    }

    #[test]
    fn invalid_and_empty_locales_never_panic() {
        for tag in [
            "",
            "   ",
            "not-a-valid-locale-tag!!!",
            "original-one hello",
            "xx-ZZ",
            "en_US",
            "sv_SE",
        ] {
            let c = LocaleCollator::new(tag);
            assert_eq!(c.compare("alpha", "beta"), Ordering::Less);
        }
    }

    #[test]
    fn encode_sort_year_orders_bce_and_ce_correctly() {
        let years = [
            i32::MIN,
            -10_000,
            -500,
            -44,
            -1,
            0,
            1,
            44,
            1999,
            2026,
            999_999_999,
            i32::MAX,
        ];
        let encoded: Vec<String> = years.iter().map(|&y| encode_sort_year(y)).collect();

        // Check format for non-negative years matches P{year:010}
        assert_eq!(encode_sort_year(0), "P0000000000");
        assert_eq!(encode_sort_year(2026), "P0000002026");
        assert_eq!(encode_sort_year(i32::MAX), "P2147483647");
        assert!(encode_sort_year(-44).starts_with('N'));

        // Strictly increasing under plain lexicographic order
        for pair in encoded.windows(2) {
            assert!(
                pair[0] < pair[1],
                "lexicographic: expected {} < {}",
                pair[0],
                pair[1]
            );
        }

        // Strictly increasing under UCA numeric-aware collation across locales
        for locale in ["en-US", "de-DE", "sv-SE", "es-ES", "fr-FR"] {
            let collator = LocaleCollator::new(locale);
            for pair in encoded.windows(2) {
                assert_eq!(
                    collator.compare(&pair[0], &pair[1]),
                    Ordering::Less,
                    "UCA ({locale}): expected {} < {}",
                    pair[0],
                    pair[1]
                );
            }
        }
    }

    #[test]
    fn collator_cache_reuses_arc_across_normalized_tags() {
        let a = LocaleCollator::new("en-US");
        let b = LocaleCollator::new("en_US");
        let c = LocaleCollator::new("  en-us ");
        let cloned = a.clone();
        assert!(Arc::ptr_eq(&a.inner, &b.inner));
        assert!(Arc::ptr_eq(&a.inner, &c.inner));
        assert!(Arc::ptr_eq(&a.inner, &cloned.inner));

        let primary = LocaleCollator::with_options("en-US", CollationOptions::citeproc_js());
        assert!(!Arc::ptr_eq(&a.inner, &primary.inner));
    }

    #[test]
    fn sort_key_matches_compare_across_locales_and_options() {
        let corpus = [
            "", "-", " ", "A-B", "AB", "2", "10", "02", "item 2", "item 10",
            "a", "A", "ä", "å", "ö", "ñ", "é", "e\u{0301}", "cote", "coté", "côte", "côté",
            "Masse", "Maße", "aaaaaaaaaa1", "aaaaaaaaaa2", "aaaaaaaaaa10",
            "This is a very long shared prefix that exceeds 24 bytes easily A",
            "This is a very long shared prefix that exceeds 24 bytes easily a",
            "This is a very long shared prefix that exceeds 24 bytes easily ä",
        ];
        let configs = [
            ("en-US", CollationOptions::citeproc_js()),
            ("en-US", CollationOptions::default()),
            ("en-US", CollationOptions { numeric: false, ignore_punctuation: false, strength: CollationStrength::Tertiary }),
            ("de-DE", CollationOptions::default()),
            ("sv-SE", CollationOptions::citeproc_js()),
            ("es-ES", CollationOptions::citeproc_js()),
            ("fr-CA", CollationOptions::default()),
        ];

        for (locale, opts) in configs {
            let collator = LocaleCollator::with_options(locale, opts);
            let keys: Vec<CollationSortKey> = corpus.iter().map(|s| collator.sort_key(s)).collect();

            for (s, key) in corpus.iter().zip(&keys) {
                let bytes = key.as_bytes();
                assert!(!bytes.contains(&0));
                let mut buf = Vec::new();
                collator.write_sort_key_bytes(s, &mut buf);
                assert_eq!(bytes, buf.as_slice());
                let mut expected_prefix = [0u8; 8];
                let n = bytes.len().min(8);
                expected_prefix[..n].copy_from_slice(&bytes[..n]);
                assert_eq!(key.prefix_u64(), u64::from_be_bytes(expected_prefix));
                assert_eq!(key.len(), bytes.len());
                assert_eq!(key.is_empty(), bytes.is_empty());
            }

            for (i, a) in corpus.iter().enumerate() {
                for (j, b) in corpus.iter().enumerate() {
                    let expected = collator.compare(a, b);
                    assert_eq!(keys[i].cmp(&keys[j]), expected, "({a:?}, {b:?}) {locale}");
                    assert_eq!(keys[i] == keys[j], expected == Ordering::Equal);
                }
            }
        }
    }

    #[test]
    fn sort_key_inline_vs_heap_and_shifted_punctuation_parity() {
        let c_shifted = LocaleCollator::with_options("en-US", CollationOptions::citeproc_js());
        assert_eq!(c_shifted.sort_key("A-B"), c_shifted.sort_key("AB"));
        assert_eq!(c_shifted.sort_key(""), c_shifted.sort_key("-"));
        assert_eq!(c_shifted.sort_key("2").cmp(&c_shifted.sort_key("10")), Ordering::Less);

        let mut saw_small = false;
        let mut saw_heap = false;
        for len in 0..=40 {
            let k = c_shifted.sort_key(&"a".repeat(len));
            match &k.storage {
                SortKeyStorage::Small { len: inline_len, .. } => {
                    assert!(k.len() <= INLINE_SORT_KEY_CAP);
                    assert_eq!(usize::from(*inline_len), k.len());
                    saw_small = true;
                }
                SortKeyStorage::Heap(v) => {
                    assert!(v.len() > INLINE_SORT_KEY_CAP);
                    saw_heap = true;
                }
            }
        }
        assert!(saw_small && saw_heap);

        let mut out = vec![0xAA];
        c_shifted.write_sort_key_bytes("abc", &mut out);
        assert_eq!(out[0], 0xAA);
        assert_eq!(&out[1..], c_shifted.sort_key("abc").as_bytes());
    }
}
