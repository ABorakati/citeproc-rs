// Ported from ICU4X `icu_locale_core` (parser) and `icu_locale_fallback`
// (script-priority fallback), under the Unicode License v3.

//! BCP-47 locale identifiers: parsing as ICU4X does, and its data fallback.

use crate::tables::{LIKELY_LANGUAGE, LIKELY_LANGUAGE_REGION, PARENTS};

/// What the collator reads of a locale identifier. Subtags are normalized.
#[derive(Clone, Default)]
pub(crate) struct Locale {
    pub id: DataLocale,
    /// The value of the `-u-co-` keyword, if it is one subtag.
    pub collation: Option<String>,
    /// The same of `-u-kf-`.
    pub case_first: Option<String>,
}

/// The parts of a locale that select data.
#[derive(Clone, PartialEq)]
pub(crate) struct DataLocale {
    /// `"und"` when unknown.
    pub language: String,
    pub script: Option<String>,
    pub region: Option<String>,
    pub variant: Option<String>,
}

impl Default for DataLocale {
    fn default() -> Self {
        DataLocale {
            language: "und".to_owned(),
            script: None,
            region: None,
            variant: None,
        }
    }
}

impl DataLocale {
    pub fn to_text(&self) -> String {
        let mut out = self.language.clone();
        for part in [&self.script, &self.region, &self.variant] {
            if let Some(part) = part {
                out.push('-');
                out.push_str(part);
            }
        }
        out
    }

    pub fn is_unknown(&self) -> bool {
        self.language == "und"
            && self.script.is_none()
            && self.region.is_none()
            && self.variant.is_none()
    }
}

fn alphabetic(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_alphabetic())
}

fn alphanumeric(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn digits(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_digit())
}

fn is_language(s: &str) -> bool {
    (2..=3).contains(&s.len()) && alphabetic(s)
}

fn is_script(s: &str) -> bool {
    s.len() == 4 && alphabetic(s)
}

fn is_region(s: &str) -> bool {
    (s.len() == 2 && alphabetic(s)) || (s.len() == 3 && digits(s))
}

fn is_variant(s: &str) -> bool {
    (4..=8).contains(&s.len())
        && alphanumeric(s)
        && (s.len() != 4 || s.as_bytes()[0].is_ascii_digit())
}

fn is_subtag(s: &str) -> bool {
    (2..=8).contains(&s.len()) && alphanumeric(s)
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Locale,
    /// The language of a `-t-` extension.
    Partial,
}

struct Subtags<'a> {
    items: Vec<&'a str>,
    next: usize,
}

impl<'a> Subtags<'a> {
    fn peek(&self) -> Option<&'a str> {
        self.items.get(self.next).copied()
    }

    fn take(&mut self) -> Option<&'a str> {
        let item = self.peek()?;
        self.next += 1;
        Some(item)
    }
}

/// Parses language, script, region and variants. `text` is lowercase.
fn parse_id(subtags: &mut Subtags<'_>, mode: Mode) -> Option<DataLocale> {
    let language = subtags.take()?;
    if !is_language(language) {
        return None;
    }
    let mut script = None;
    let mut region = None;
    let mut variants: Vec<&str> = Vec::new();
    // 0: a script may follow; 1: a region may; 2: only variants.
    let mut position = 0;
    while let Some(subtag) = subtags.peek() {
        if subtag.len() == 1 {
            break;
        }
        if position == 0 && is_script(subtag) {
            let mut title = subtag[..1].to_ascii_uppercase();
            title.push_str(&subtag[1..]);
            script = Some(title);
            position = 1;
        } else if position < 2 && is_region(subtag) {
            region = Some(subtag.to_ascii_uppercase());
            position = 2;
        } else if is_variant(subtag) {
            match variants.binary_search(&subtag) {
                Err(index) => variants.insert(index, subtag),
                Ok(_) => {
                    if position == 2 {
                        return None;
                    }
                }
            }
            position = 2;
        } else if mode == Mode::Partial {
            break;
        } else {
            return None;
        }
        subtags.take();
    }
    Some(DataLocale {
        language: language.to_owned(),
        script,
        region,
        variant: variants.first().map(|v| (*v).to_owned()),
    })
}

/// The `-u-` extension. Returns the region of its `sd` keyword.
fn parse_unicode(subtags: &mut Subtags<'_>, out: &mut Locale) -> Option<Option<String>> {
    let mut any = false;
    while let Some(subtag) = subtags.peek() {
        if !((3..=8).contains(&subtag.len()) && alphanumeric(subtag)) {
            break;
        }
        any = true;
        subtags.take();
    }
    let mut keywords: Vec<(&str, Vec<&str>)> = Vec::new();
    while let Some(key) = subtags.peek() {
        if key.len() != 2 {
            break;
        }
        let bytes = key.as_bytes();
        if !(bytes[0].is_ascii_alphanumeric() && bytes[1].is_ascii_alphabetic()) {
            return None;
        }
        subtags.take();
        let mut values = Vec::new();
        while let Some(value) = subtags.peek() {
            if value.len() == 2 || !is_subtag(value) {
                break;
            }
            if value != "true" {
                values.push(value);
            }
            subtags.take();
        }
        // The first of two equal keys wins.
        if !keywords.iter().any(|(k, _)| *k == key) {
            keywords.push((key, values));
        }
    }
    if !any && keywords.is_empty() {
        return None;
    }
    let mut subdivision_region = None;
    for (key, values) in keywords {
        // Each of these takes exactly one subtag, and ignores more or none.
        let [value] = values[..] else {
            continue;
        };
        match key {
            "co" => out.collation = Some(value.to_owned()),
            "kf" => out.case_first = Some(value.to_owned()),
            "sd" => subdivision_region = region_of_subdivision(value),
            _ => {}
        }
    }
    Some(subdivision_region)
}

fn region_of_subdivision(value: &str) -> Option<String> {
    let length = match value.as_bytes().first() {
        Some(b) if b.is_ascii_alphabetic() => 2,
        Some(b) if b.is_ascii_digit() => 3,
        _ => return None,
    };
    if value.len() <= length || value.len() > length + 4 || !is_region(&value[..length]) {
        return None;
    }
    Some(value[..length].to_ascii_uppercase())
}

/// The `-t-` extension, which is only checked.
fn parse_transform(subtags: &mut Subtags<'_>) -> Option<()> {
    let mut any = false;
    if subtags.peek().is_some_and(is_language) {
        parse_id(subtags, Mode::Partial)?;
        any = true;
    }
    // `Some(true)` once the current key has a value.
    let mut key: Option<bool> = None;
    while let Some(subtag) = subtags.peek() {
        if let Some(has_value) = key {
            if (3..=8).contains(&subtag.len()) && alphanumeric(subtag) {
                key = Some(true);
            } else {
                if !has_value {
                    return None;
                }
                key = None;
                any = true;
                continue;
            }
        } else if subtag.len() == 2
            && subtag.as_bytes()[0].is_ascii_alphabetic()
            && subtag.as_bytes()[1].is_ascii_digit()
        {
            key = Some(false);
        } else {
            break;
        }
        subtags.take();
    }
    if let Some(has_value) = key {
        if !has_value {
            return None;
        }
        any = true;
    }
    if any {
        Some(())
    } else {
        None
    }
}

fn parse_extensions(subtags: &mut Subtags<'_>, out: &mut Locale) -> Option<Option<String>> {
    let mut subdivision_region = None;
    let mut seen: Vec<&str> = Vec::new();
    while let Some(singleton) = subtags.take() {
        if singleton.len() != 1 || !alphanumeric(singleton) || seen.contains(&singleton) {
            return None;
        }
        match singleton {
            "u" => subdivision_region = parse_unicode(subtags, out)?,
            "t" => parse_transform(subtags)?,
            "x" => {
                let mut any = false;
                while let Some(subtag) = subtags.take() {
                    // Unlike elsewhere, one character is enough.
                    if !((1..=8).contains(&subtag.len()) && alphanumeric(subtag)) {
                        return None;
                    }
                    any = true;
                }
                if !any {
                    return None;
                }
                return Some(subdivision_region);
            }
            _ => {
                let mut any = false;
                // Subtags of a fitting length that aren't alphanumeric are
                // skipped, as ICU4X does.
                while let Some(subtag) = subtags.peek() {
                    if !(2..=8).contains(&subtag.len()) {
                        break;
                    }
                    any |= alphanumeric(subtag);
                    subtags.take();
                }
                if !any {
                    return None;
                }
            }
        }
        seen.push(singleton);
    }
    Some(subdivision_region)
}

fn split(lower: &str) -> Subtags<'_> {
    Subtags {
        items: lower.split('-').collect(),
        next: 0,
    }
}

/// ICU4X `Locale::try_from_str`.
pub(crate) fn parse_locale(text: &str) -> Option<Locale> {
    let lower = text.to_ascii_lowercase();
    let mut subtags = split(&lower);
    let mut out = Locale {
        id: parse_id(&mut subtags, Mode::Locale)?,
        collation: None,
        case_first: None,
    };
    let subdivision_region = parse_extensions(&mut subtags, &mut out)?;
    if out.id.region.is_none() {
        out.id.region = subdivision_region;
    }
    Some(out)
}

fn likely_script(language: &str) -> Option<&'static str> {
    let at = LIKELY_LANGUAGE
        .binary_search_by(|entry| entry.0.cmp(language))
        .ok()?;
    Some(LIKELY_LANGUAGE[at].1)
}

fn likely_script_in(language: &str, region: &str) -> Option<&'static str> {
    let at = LIKELY_LANGUAGE_REGION
        .binary_search_by(|entry| entry.0.cmp(language).then_with(|| entry.1.cmp(region)))
        .ok()?;
    Some(LIKELY_LANGUAGE_REGION[at].2)
}

fn present(s: &str) -> Option<String> {
    if s.is_empty() {
        None
    } else {
        Some(s.to_owned())
    }
}

/// The locales that ICU4X tries, after `start` itself, until `visit` accepts
/// one.
pub(crate) fn fallback<T>(start: &DataLocale, visit: impl Fn(&DataLocale) -> Option<T>) -> Option<T> {
    if let Some(found) = visit(start) {
        return Some(found);
    }
    let mut locale = start.clone();
    let default_script = locale
        .region
        .as_deref()
        .and_then(|region| likely_script_in(&locale.language, region))
        .or_else(|| likely_script(&locale.language));
    if locale.script.as_deref() == default_script {
        locale.script = None;
    }
    let max_script: Option<String> = locale
        .script
        .clone()
        .or_else(|| default_script.map(str::to_owned));
    let mut backup_variant = None;
    let mut backup_region = None;
    loop {
        if let Some(found) = visit(&locale) {
            return Some(found);
        }
        if locale.is_unknown() {
            return None;
        }
        if locale.variant.is_some() {
            backup_variant = locale.variant.take();
            continue;
        }
        let text = locale.to_text();
        if let Ok(at) = PARENTS.binary_search_by(|entry| entry.0.cmp(&text)) {
            let (_, language, script, region) = PARENTS[at];
            locale.language = language.to_owned();
            locale.script = present(script);
            locale.region = present(region);
            locale.variant = backup_variant.take();
            continue;
        }
        let implied = likely_script(&locale.language);
        if locale.region.is_some() {
            backup_region = locale.region.take();
            locale.script = if implied != max_script.as_deref() {
                max_script.clone()
            } else {
                None
            };
            locale.variant = backup_variant.take();
        } else if locale.language != "und" {
            if locale.script.is_some() && implied == locale.script.as_deref() {
                locale.script = None;
                if backup_region.is_some() {
                    locale.region = backup_region.take();
                    locale.variant = backup_variant.take();
                }
            } else {
                locale.language = "und".to_owned();
                locale.script = max_script.clone();
                if locale.script.is_some() {
                    locale.variant = backup_variant.take();
                }
            }
        } else {
            locale.script = None;
        }
    }
}
