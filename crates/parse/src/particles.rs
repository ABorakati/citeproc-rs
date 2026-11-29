// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2026 Zinc Contributors

//! Name particle and suffix parsing, plus the full `CSL.ParticleList` table,
//! ported from `citeproc-js/src/util_name_particles.js`, `src/load.js`, and
//! `src/util_names_render.js`.

/// Classification of a known name particle from `citeproc-js`'s `CSL.ParticleList`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParticleClassification {
    /// Always a dropping particle (`[[[0, n], null]]`).
    AlwaysDropping(u8),
    /// Always a non-dropping particle (`[[null, [0, n]]]`).
    AlwaysNonDropping(u8),
    /// Either non-dropping (preferred) or dropping (`[[null, [0, n]], [[0, n], null]]`).
    EitherNonDroppingBest(u8),
    /// Either dropping (preferred) or non-dropping (`[[[0, n], null], [null, [0, n]]]`).
    EitherDroppingBest(u8),
    /// Two-word particle that is either non-dropping(2) or dropping(1)+non-dropping(1)
    /// (e.g., `"de la"`, `"de las"`).
    NonDropping2OrDropping1NonDropping1,
}

/// Complete `CSL.ParticleList` table ported verbatim from `citeproc-js/src/util_name_particles.js`.
pub const PARTICLE_LIST: &[(&str, ParticleClassification)] = {
    use ParticleClassification::*;
    &[
        ("'s", AlwaysNonDropping(1)),
        ("'s-", AlwaysNonDropping(1)),
        ("'t", AlwaysNonDropping(1)),
        ("a", AlwaysNonDropping(1)),
        ("aan 't", AlwaysNonDropping(2)),
        ("aan de", AlwaysNonDropping(2)),
        ("aan den", AlwaysNonDropping(2)),
        ("aan der", AlwaysNonDropping(2)),
        ("aan het", AlwaysNonDropping(2)),
        ("aan t", AlwaysNonDropping(2)),
        ("aan", AlwaysNonDropping(1)),
        ("ad-", EitherNonDroppingBest(1)),
        ("adh-", EitherNonDroppingBest(1)),
        ("af", EitherNonDroppingBest(1)),
        ("al", EitherNonDroppingBest(1)),
        ("al-", EitherNonDroppingBest(1)),
        ("am de", AlwaysNonDropping(2)),
        ("am", AlwaysNonDropping(1)),
        ("an-", EitherNonDroppingBest(1)),
        ("ar-", EitherNonDroppingBest(1)),
        ("as-", EitherNonDroppingBest(1)),
        ("ash-", EitherNonDroppingBest(1)),
        ("at-", EitherNonDroppingBest(1)),
        ("ath-", EitherNonDroppingBest(1)),
        ("auf dem", EitherDroppingBest(2)),
        ("auf den", EitherDroppingBest(2)),
        ("auf der", EitherDroppingBest(2)),
        ("auf ter", AlwaysNonDropping(2)),
        ("auf", EitherDroppingBest(1)),
        ("aus 'm", EitherDroppingBest(2)),
        ("aus dem", EitherDroppingBest(2)),
        ("aus den", EitherDroppingBest(2)),
        ("aus der", EitherDroppingBest(2)),
        ("aus m", EitherDroppingBest(2)),
        ("aus", EitherDroppingBest(1)),
        ("aus'm", EitherDroppingBest(2)),
        ("az-", EitherNonDroppingBest(1)),
        ("aš-", EitherNonDroppingBest(1)),
        ("aḍ-", EitherNonDroppingBest(1)),
        ("aḏ-", EitherNonDroppingBest(1)),
        ("aṣ-", EitherNonDroppingBest(1)),
        ("aṭ-", EitherNonDroppingBest(1)),
        ("aṯ-", EitherNonDroppingBest(1)),
        ("aẓ-", EitherNonDroppingBest(1)),
        ("ben", AlwaysNonDropping(1)),
        ("bij 't", AlwaysNonDropping(2)),
        ("bij de", AlwaysNonDropping(2)),
        ("bij den", AlwaysNonDropping(2)),
        ("bij het", AlwaysNonDropping(2)),
        ("bij t", AlwaysNonDropping(2)),
        ("bij", AlwaysNonDropping(1)),
        ("bin", AlwaysNonDropping(1)),
        ("boven d", AlwaysNonDropping(2)),
        ("boven d'", AlwaysNonDropping(2)),
        ("d", AlwaysNonDropping(1)),
        ("d'", EitherNonDroppingBest(1)),
        ("da", EitherNonDroppingBest(1)),
        ("dal", AlwaysNonDropping(1)),
        ("dal'", AlwaysNonDropping(1)),
        ("dall'", AlwaysNonDropping(1)),
        ("dalla", AlwaysNonDropping(1)),
        ("das", EitherNonDroppingBest(1)),
        ("de die le", AlwaysNonDropping(3)),
        ("de die", AlwaysNonDropping(2)),
        ("de l", AlwaysNonDropping(2)),
        ("de l'", AlwaysNonDropping(2)),
        ("de la", NonDropping2OrDropping1NonDropping1),
        ("de las", NonDropping2OrDropping1NonDropping1),
        ("de le", AlwaysNonDropping(2)),
        ("de li", EitherNonDroppingBest(2)),
        ("de van der", AlwaysNonDropping(3)),
        ("de", EitherNonDroppingBest(1)),
        ("de'", EitherNonDroppingBest(1)),
        ("deca", AlwaysNonDropping(1)),
        ("degli", EitherNonDroppingBest(1)),
        ("dei", EitherNonDroppingBest(1)),
        ("del", EitherNonDroppingBest(1)),
        ("dela", AlwaysDropping(1)),
        ("dell'", EitherNonDroppingBest(1)),
        ("della", EitherNonDroppingBest(1)),
        ("delle", EitherNonDroppingBest(1)),
        ("dello", EitherNonDroppingBest(1)),
        ("den", EitherNonDroppingBest(1)),
        ("der", EitherNonDroppingBest(1)),
        ("des", EitherNonDroppingBest(1)),
        ("di", EitherNonDroppingBest(1)),
        ("die le", AlwaysNonDropping(2)),
        ("do", AlwaysNonDropping(1)),
        ("don", AlwaysNonDropping(1)),
        ("dos", EitherNonDroppingBest(1)),
        ("du", EitherNonDroppingBest(1)),
        ("ed-", EitherNonDroppingBest(1)),
        ("edh-", EitherNonDroppingBest(1)),
        ("el", EitherNonDroppingBest(1)),
        ("el-", EitherNonDroppingBest(1)),
        ("en-", EitherNonDroppingBest(1)),
        ("er-", EitherNonDroppingBest(1)),
        ("es-", EitherNonDroppingBest(1)),
        ("esh-", EitherNonDroppingBest(1)),
        ("et-", EitherNonDroppingBest(1)),
        ("eth-", EitherNonDroppingBest(1)),
        ("ez-", EitherNonDroppingBest(1)),
        ("eš-", EitherNonDroppingBest(1)),
        ("eḍ-", EitherNonDroppingBest(1)),
        ("eḏ-", EitherNonDroppingBest(1)),
        ("eṣ-", EitherNonDroppingBest(1)),
        ("eṭ-", EitherNonDroppingBest(1)),
        ("eṯ-", EitherNonDroppingBest(1)),
        ("eẓ-", EitherNonDroppingBest(1)),
        ("het", AlwaysNonDropping(1)),
        ("i", AlwaysNonDropping(1)),
        ("il", AlwaysDropping(1)),
        ("im", AlwaysNonDropping(1)),
        ("in 't", AlwaysNonDropping(2)),
        ("in de", AlwaysNonDropping(2)),
        ("in den", AlwaysNonDropping(2)),
        ("in der", EitherNonDroppingBest(2)),
        ("in het", AlwaysNonDropping(2)),
        ("in t", AlwaysNonDropping(2)),
        ("in", AlwaysNonDropping(1)),
        ("l", AlwaysNonDropping(1)),
        ("l'", AlwaysNonDropping(1)),
        ("la", AlwaysNonDropping(1)),
        ("las", AlwaysNonDropping(1)),
        ("le", AlwaysNonDropping(1)),
        ("les", EitherNonDroppingBest(1)),
        ("lo", EitherNonDroppingBest(1)),
        ("los", AlwaysNonDropping(1)),
        ("lou", AlwaysNonDropping(1)),
        ("of", AlwaysNonDropping(1)),
        ("onder 't", AlwaysNonDropping(2)),
        ("onder de", AlwaysNonDropping(2)),
        ("onder den", AlwaysNonDropping(2)),
        ("onder het", AlwaysNonDropping(2)),
        ("onder t", AlwaysNonDropping(2)),
        ("onder", AlwaysNonDropping(1)),
        ("op 't", AlwaysNonDropping(2)),
        ("op de", EitherNonDroppingBest(2)),
        ("op den", AlwaysNonDropping(2)),
        ("op der", AlwaysNonDropping(2)),
        ("op gen", AlwaysNonDropping(2)),
        ("op het", AlwaysNonDropping(2)),
        ("op t", AlwaysNonDropping(2)),
        ("op ten", AlwaysNonDropping(2)),
        ("op", AlwaysNonDropping(1)),
        ("over 't", AlwaysNonDropping(2)),
        ("over de", AlwaysNonDropping(2)),
        ("over den", AlwaysNonDropping(2)),
        ("over het", AlwaysNonDropping(2)),
        ("over t", AlwaysNonDropping(2)),
        ("over", AlwaysNonDropping(1)),
        ("s", AlwaysNonDropping(1)),
        ("s'", AlwaysNonDropping(1)),
        ("sen", AlwaysDropping(1)),
        ("t", AlwaysNonDropping(1)),
        ("te", AlwaysNonDropping(1)),
        ("ten", AlwaysNonDropping(1)),
        ("ter", AlwaysNonDropping(1)),
        ("tho", AlwaysNonDropping(1)),
        ("thoe", AlwaysNonDropping(1)),
        ("thor", AlwaysNonDropping(1)),
        ("to", AlwaysNonDropping(1)),
        ("toe", AlwaysNonDropping(1)),
        ("tot", AlwaysNonDropping(1)),
        ("uijt 't", AlwaysNonDropping(2)),
        ("uijt de", AlwaysNonDropping(2)),
        ("uijt den", AlwaysNonDropping(2)),
        ("uijt te de", AlwaysNonDropping(3)),
        ("uijt ten", AlwaysNonDropping(2)),
        ("uijt", AlwaysNonDropping(1)),
        ("uit 't", AlwaysNonDropping(2)),
        ("uit de", AlwaysNonDropping(2)),
        ("uit den", AlwaysNonDropping(2)),
        ("uit het", AlwaysNonDropping(2)),
        ("uit t", AlwaysNonDropping(2)),
        ("uit te de", AlwaysNonDropping(3)),
        ("uit ten", AlwaysNonDropping(2)),
        ("uit", AlwaysNonDropping(1)),
        ("unter", AlwaysNonDropping(1)),
        ("v", AlwaysNonDropping(1)),
        ("v.", AlwaysNonDropping(1)),
        ("v.d.", AlwaysNonDropping(1)),
        ("van 't", AlwaysNonDropping(2)),
        ("van de l", AlwaysNonDropping(3)),
        ("van de l'", AlwaysNonDropping(3)),
        ("van de", AlwaysNonDropping(2)),
        ("van den", AlwaysNonDropping(2)),
        ("van der", AlwaysNonDropping(2)),
        ("van gen", AlwaysNonDropping(2)),
        ("van het", AlwaysNonDropping(2)),
        ("van la", AlwaysNonDropping(2)),
        ("van t", AlwaysNonDropping(2)),
        ("van ter", AlwaysNonDropping(2)),
        ("van van de", AlwaysNonDropping(3)),
        ("van", EitherNonDroppingBest(1)),
        ("vander", AlwaysNonDropping(1)),
        ("vd", AlwaysNonDropping(1)),
        ("ver", AlwaysNonDropping(1)),
        ("vom und zum", AlwaysDropping(3)),
        ("vom", EitherNonDroppingBest(1)),
        ("von 't", AlwaysNonDropping(2)),
        ("von dem", EitherDroppingBest(2)),
        ("von den", EitherDroppingBest(2)),
        ("von der", EitherDroppingBest(2)),
        ("von t", AlwaysNonDropping(2)),
        ("von und zu", EitherDroppingBest(3)),
        ("von zu", EitherDroppingBest(2)),
        ("von", EitherDroppingBest(1)),
        ("voor 't", AlwaysNonDropping(2)),
        ("voor de", AlwaysNonDropping(2)),
        ("voor den", AlwaysNonDropping(2)),
        ("voor in 't", AlwaysNonDropping(3)),
        ("voor in t", AlwaysNonDropping(3)),
        ("voor", AlwaysNonDropping(1)),
        ("vor der", EitherDroppingBest(2)),
        ("vor", EitherDroppingBest(1)),
        ("z", AlwaysDropping(1)),
        ("ze", AlwaysDropping(1)),
        ("zu", EitherDroppingBest(1)),
        ("zum", EitherNonDroppingBest(1)),
        ("zur", EitherNonDroppingBest(1)),
    ]
};

/// Look up a particle string in `CSL.ParticleList` (case-insensitive, trimmed).
pub fn lookup_particle(particle: &str) -> Option<ParticleClassification> {
    let key = particle.trim().to_lowercase();
    for &(entry, class) in PARTICLE_LIST {
        if entry == key {
            return Some(class);
        }
    }
    None
}

/// Parsed name fields after extracting dropping particles, non-dropping particles,
/// and suffixes from `family` and `given`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedParticles {
    /// Family name after stripping any parsed leading non-dropping particles (or outer quotes).
    pub family: String,
    /// Given name after stripping any parsed suffix and trailing dropping particles.
    pub given: Option<String>,
    /// Dropping particle (e.g., `"de"`, `"von und zum"`, `"d'"`).
    pub dropping_particle: Option<String>,
    /// Non-dropping particle (e.g., `"van der"`, `"de la"`, `"al-"`, `"d'"`, `"l'"`).
    pub non_dropping_particle: Option<String>,
    /// Name suffix (e.g., `"Jr."`, `"III"`).
    pub suffix: Option<String>,
    /// `true` when the suffix was introduced with `,!` (forcing a comma before suffix in CSL).
    pub comma_suffix: bool,
}

/// Check if the first non-delimiter character of a candidate particle token is lowercase,
/// matching `util_name_particles.js:268-269`:
/// `firstChar = m1.replace(/^[-\'\u02bb\u2019\s]*(.).*$/, "$1");`
/// `hasParticle = firstChar.toUpperCase() !== firstChar;`
fn starts_with_lowercase_letter(token: &str) -> bool {
    for ch in token.chars() {
        if matches!(ch, '-' | '\'' | '\u{02bb}' | '\u{2019}') || ch.is_whitespace() {
            continue;
        }
        return ch.to_uppercase().ne(std::iter::once(ch));
    }
    false
}

/// Match one leading particle candidate from `family`, mirroring `CSL.PARTICLE_FAMILY_REGEXP`:
/// `/^([^ ]+(?:\-|\u02bb|\u2019| |\') *)(.+)$/`
///
/// Splits at the first delimiter (`-`, `'`, `\u{2019}`, `\u{02bb}`, or `' '`) occurring
/// after at least one non-space character, consuming any spaces immediately following that
/// delimiter, provided the remaining tail is non-empty.
fn split_one_family_particle(s: &str) -> Option<(&str, &str)> {
    let mut chars = s.char_indices();
    let (_, first_ch) = chars.next()?;
    if first_ch == ' ' {
        return None;
    }

    for (idx, ch) in chars {
        if matches!(ch, '-' | '\'' | '\u{02bb}' | '\u{2019}' | ' ') {
            let mut end = idx + ch.len_utf8();
            while s[end..].starts_with(' ') {
                end += 1;
            }
            if end < s.len() {
                return Some((&s[..end], &s[end..]));
            }
            return None;
        }
    }
    None
}

/// Trim particle string while preserving a trailing space after `'` or `’` if one was
/// originally present (`util_name_particles.js:303-310`, `trimLast`).
fn trim_last_particle(s: &str) -> String {
    let had_trailing_space = s.ends_with(' ');
    let trimmed = s.trim();
    if had_trailing_space && (trimmed.ends_with('\'') || trimmed.ends_with('\u{2019}')) {
        format!("{trimmed} ")
    } else {
        trimmed.to_string()
    }
}

/// Extract leading non-dropping particles from `family`.
fn extract_family_particles(family: &str) -> (String, Option<String>) {
    let mut current = family;
    let mut particles = String::new();

    while let Some((head, tail)) = split_one_family_particle(current) {
        if !starts_with_lowercase_letter(head) {
            break;
        }
        particles.push_str(head);
        current = tail;
    }

    if particles.is_empty() {
        (family.to_string(), None)
    } else {
        let ndp = trim_last_particle(&particles);
        let ndp_opt = if ndp.is_empty() { None } else { Some(ndp) };
        (current.to_string(), ndp_opt)
    }
}

/// Match one trailing particle candidate from `given`, mirroring reversed `CSL.PARTICLE_GIVEN_REGEXP`:
/// splits off the last space-delimited token (with its leading spaces) as long as a
/// non-empty prefix remains before the space.
fn split_one_given_particle(s: &str) -> Option<(&str, &str)> {
    if s.is_empty() || s.ends_with(' ') {
        return None;
    }
    // Find the last ASCII space `' '`.
    let last_space = s.rfind(' ')?;
    let mut space_start = last_space;
    while space_start > 0 && s.as_bytes()[space_start - 1] == b' ' {
        space_start -= 1;
    }
    if space_start == 0 {
        return None;
    }
    Some((&s[..space_start], &s[space_start..]))
}

/// Extract trailing dropping particles from `given` (e.g., `"Jean de"` -> `("Jean", Some("de"))`,
/// `"George von und zum"` -> `("George", Some("von und zum"))`,
/// `"François Hédelin d'"` -> `("François Hédelin", Some("d'"))`).
fn extract_given_particles(given: &str) -> (String, Option<String>) {
    let mut current = given;
    let mut collected: Vec<&str> = Vec::new();

    while let Some((prefix, tail)) = split_one_given_particle(current) {
        if !starts_with_lowercase_letter(tail) {
            break;
        }
        collected.push(tail);
        current = prefix;
    }

    if collected.is_empty() {
        (given.to_string(), None)
    } else {
        collected.reverse();
        let joined: String = collected.concat();
        let dp = joined.trim().to_string();
        let dp_opt = if dp.is_empty() { None } else { Some(dp) };
        (current.to_string(), dp_opt)
    }
}

/// Parse an embedded suffix (or `, et al.`) from `given`, matching `util_name_particles.js:311-332`:
/// matches `/(\s*,!*\s*)/`.
///
/// Returns `(updated_given, parsed_suffix, comma_suffix, et_al_dropping_particle)`.
fn parse_given_suffix(
    given: &str,
    has_existing_dropping: bool,
) -> (String, Option<String>, bool, Option<String>) {
    let Some(comma_pos) = given.find(',') else {
        return (given.to_string(), None, false, None);
    };

    // Expand backward over whitespace (`\s*`).
    let mut match_start = comma_pos;
    while match_start > 0 {
        if let Some(prev_ch) = given[..match_start].chars().next_back() {
            if prev_ch.is_whitespace() {
                match_start -= prev_ch.len_utf8();
                continue;
            }
        }
        break;
    }

    // Expand forward over `,!*` and trailing `\s*`.
    let mut i = comma_pos + 1;
    let mut bang_count = 0usize;
    while i < given.len() && given.as_bytes()[i] == b'!' {
        bang_count += 1;
        i += 1;
    }
    let mut match_end = i;
    while match_end < given.len() {
        if let Some(next_ch) = given[match_end..].chars().next() {
            if next_ch.is_whitespace() {
                match_end += next_ch.len_utf8();
                continue;
            }
        }
        break;
    }

    let new_given = given[..match_start].to_string();
    let possible_suffix = &given[match_end..];
    // `citeproc-js` hack (`util_name_particles.js:318`): `, et al.` -> dropping particle.
    if possible_suffix.replace('.', "") == "et al" && !has_existing_dropping {
        return (new_given, None, false, Some(possible_suffix.to_string()));
    }

    // `possible_comma.length === 2` means `,!` (comma + single exclamation mark).
    let comma_suffix = bang_count == 1;
    let suffix = if possible_suffix.is_empty() {
        None
    } else {
        Some(possible_suffix.to_string())
    };
    (new_given, suffix, comma_suffix, None)
}

/// Parse non-dropping particles, dropping particles, and suffixes from CSL name fields.
///
/// Ported from `citeproc-js/src/util_name_particles.js` and `util_names_render.js`:
/// - Quoted-literal escape on `family` (e.g., `"\"van Gogh\""`) strips the outer quotes
///   and disables particle/suffix parsing.
/// - Preserves any already-populated `existing_dropping`, `existing_non_dropping`, or
///   `existing_suffix` fields without overwriting them.
/// - Extracts leading lowercase particles from `family` into `non_dropping_particle`
///   (supporting spaces, hyphens `al-`/`el-`, apostrophes `d'`/`l'`/`'t`/`'s-`, and okina `ʻ`).
/// - Extracts `, suffix` / `,! suffix` from `given` into `suffix` / `comma_suffix`.
/// - Extracts trailing lowercase particles from `given` into `dropping_particle`
///   (e.g., `"Jean de"` -> `given: Some("Jean")`, `dropping_particle: Some("de")`).
pub fn parse_name_particles(
    family: &str,
    given: Option<&str>,
    existing_dropping: Option<&str>,
    existing_non_dropping: Option<&str>,
    existing_suffix: Option<&str>,
) -> ParsedParticles {
    let existing_dp = existing_dropping
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let existing_ndp = existing_non_dropping
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let existing_suf = existing_suffix
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    // Quoted-literal escape (`util_names_render.js:833-840`, `citeprocjs_ParseParticleAsName.txt`).
    if family.len() >= 2 && family.starts_with('"') && family.ends_with('"') {
        return ParsedParticles {
            family: family[1..family.len() - 1].to_string(),
            given: given.map(str::to_string),
            dropping_particle: existing_dp,
            non_dropping_particle: existing_ndp,
            suffix: existing_suf,
            comma_suffix: false,
        };
    }

    // 1. Extract leading non-dropping particle(s) from `family` unless already provided.
    let (parsed_family, non_dropping_particle) = if existing_ndp.is_some() {
        (family.to_string(), existing_ndp)
    } else {
        extract_family_particles(family)
    };

    // 2. Process `given` (suffix first, then trailing dropping particle(s)).
    let mut dropping_particle = existing_dp;
    let mut suffix = existing_suf;
    let mut comma_suffix = false;

    let parsed_given = given.map(|g| {
        // Step 2a: parse suffix from `given` if no existing suffix.
        let after_suffix = if suffix.is_none() && !g.is_empty() {
            let (new_g, parsed_suf, is_comma_suf, et_al_dp) =
                parse_given_suffix(g, dropping_particle.is_some());
            suffix = parsed_suf;
            comma_suffix = is_comma_suf;
            if let Some(dp) = et_al_dp {
                dropping_particle = Some(dp);
            }
            new_g
        } else {
            g.to_string()
        };

        // Step 2b: extract trailing dropping particle(s) from `given` unless already set.
        if dropping_particle.is_none() && !after_suffix.is_empty() {
            let (new_g, parsed_dp) = extract_given_particles(&after_suffix);
            dropping_particle = parsed_dp;
            new_g
        } else {
            after_suffix
        }
    });

    ParsedParticles {
        family: parsed_family,
        given: parsed_given,
        dropping_particle,
        non_dropping_particle,
        suffix,
        comma_suffix,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_family_non_dropping_particles() {
        // Multi-word particles
        let p = parse_name_particles("van der Waals", Some("Johannes"), None, None, None);
        assert_eq!(p.family, "Waals");
        assert_eq!(p.given.as_deref(), Some("Johannes"));
        assert_eq!(p.non_dropping_particle.as_deref(), Some("van der"));
        assert_eq!(p.dropping_particle, None);

        let p = parse_name_particles("de la Fontaine", Some("Jean"), None, None, None);
        assert_eq!(p.family, "Fontaine");
        assert_eq!(p.non_dropping_particle.as_deref(), Some("de la"));

        // `name_ParticleParse1.txt` ITEM-2
        let p = parse_name_particles("von und zum Jones", Some("Ralph"), None, None, None);
        assert_eq!(p.family, "Jones");
        assert_eq!(p.non_dropping_particle.as_deref(), Some("von und zum"));
        assert_eq!(p.dropping_particle, None);

        let p = parse_name_particles("von und zu Guttenberg", Some("Karl"), None, None, None);
        assert_eq!(p.family, "Guttenberg");
        assert_eq!(p.non_dropping_particle.as_deref(), Some("von und zu"));
    }

    #[test]
    fn test_apostrophe_and_hyphen_particles() {
        // `name_ParsedNonDroppingParticleWithApostrophe.txt`
        let p = parse_name_particles("d'Aubignac", Some("François Hédelin"), None, None, None);
        assert_eq!(p.family, "Aubignac");
        assert_eq!(p.non_dropping_particle.as_deref(), Some("d'"));

        let p = parse_name_particles("l'Étranger", Some("Albert"), None, None, None);
        assert_eq!(p.family, "Étranger");
        assert_eq!(p.non_dropping_particle.as_deref(), Some("l'"));

        // Trailing space after apostrophe preserved (`trimLast`)
        let p = parse_name_particles("d' Aubignac", Some("François"), None, None, None);
        assert_eq!(p.family, "Aubignac");
        assert_eq!(p.non_dropping_particle.as_deref(), Some("d' "));

        // `name_HyphenatedNonDroppingParticle1.txt`
        let p = parse_name_particles("al-One", Some("Alan"), None, None, None);
        assert_eq!(p.family, "One");
        assert_eq!(p.non_dropping_particle.as_deref(), Some("al-"));

        let p = parse_name_particles("el-Sadat", Some("Anwar"), None, None, None);
        assert_eq!(p.family, "Sadat");
        assert_eq!(p.non_dropping_particle.as_deref(), Some("el-"));

        // Leading apostrophe Dutch particles
        let p = parse_name_particles("'t Hooft", Some("Gerard"), None, None, None);
        assert_eq!(p.family, "Hooft");
        assert_eq!(p.non_dropping_particle.as_deref(), Some("'t"));

        let p = parse_name_particles("'s-Gravenhage", Some("Jan"), None, None, None);
        assert_eq!(p.family, "Gravenhage");
        assert_eq!(p.non_dropping_particle.as_deref(), Some("'s-"));

        // Combined space + apostrophe
        let p = parse_name_particles("de l'Hôpital", Some("Guillaume"), None, None, None);
        assert_eq!(p.family, "Hôpital");
        assert_eq!(p.non_dropping_particle.as_deref(), Some("de l'"));

        // Uppercase apostrophe/hyphenated surnames are NOT split
        let p = parse_name_particles("O'Brien", Some("Conan"), None, None, None);
        assert_eq!(p.family, "O'Brien");
        assert_eq!(p.non_dropping_particle, None);

        let p = parse_name_particles("Smith-Jones", Some("Alex"), None, None, None);
        assert_eq!(p.family, "Smith-Jones");
        assert_eq!(p.non_dropping_particle, None);
    }

    #[test]
    fn test_given_trailing_dropping_particles() {
        let p = parse_name_particles("Doe", Some("Jean de"), None, None, None);
        assert_eq!(p.family, "Doe");
        assert_eq!(p.given.as_deref(), Some("Jean"));
        assert_eq!(p.dropping_particle.as_deref(), Some("de"));

        // `name_ParticleParse1.txt` ITEM-1
        let p = parse_name_particles("Smith", Some("George von und zum"), None, None, None);
        assert_eq!(p.family, "Smith");
        assert_eq!(p.given.as_deref(), Some("George"));
        assert_eq!(p.dropping_particle.as_deref(), Some("von und zum"));

        // `name_ParsedDroppingParticleWithApostrophe.txt`
        let p = parse_name_particles("Aubignac", Some("François Hédelin d'"), None, None, None);
        assert_eq!(p.family, "Aubignac");
        assert_eq!(p.given.as_deref(), Some("François Hédelin"));
        assert_eq!(p.dropping_particle.as_deref(), Some("d'"));

        // Hyphenated lowercase given names must NOT strip `-ho`/`-yeon`/`-de` into dropping_particle
        let p = parse_name_particles("Lee", Some("Joon-ho"), None, None, None);
        assert_eq!(p.family, "Lee");
        assert_eq!(p.given.as_deref(), Some("Joon-ho"));
        assert_eq!(p.dropping_particle, None);
        assert_eq!(p.non_dropping_particle, None);

        let p = parse_name_particles("Park", Some("Seo-yeon"), None, None, None);
        assert_eq!(p.family, "Park");
        assert_eq!(p.given.as_deref(), Some("Seo-yeon"));
        assert_eq!(p.dropping_particle, None);

        let p = parse_name_particles("Smith", Some("Jean-de"), None, None, None);
        assert_eq!(p.given.as_deref(), Some("Jean-de"));
        assert_eq!(p.dropping_particle, None);

        // Space-delimited particle after a hyphenated given name IS extracted
        let p = parse_name_particles("Doe", Some("Anne-Marie de"), None, None, None);
        assert_eq!(p.given.as_deref(), Some("Anne-Marie"));
        assert_eq!(p.dropping_particle.as_deref(), Some("de"));
    }

    #[test]
    fn test_quoted_literal_escape_and_existing_fields() {
        // `citeprocjs_ParseParticleAsName.txt`
        let p = parse_name_particles("\"van Gogh\"", Some("Vincent"), None, None, None);
        assert_eq!(p.family, "van Gogh");
        assert_eq!(p.given.as_deref(), Some("Vincent"));
        assert_eq!(p.non_dropping_particle, None);
        assert_eq!(p.dropping_particle, None);

        let p = parse_name_particles("\"van den Doe\"", Some("John"), None, None, None);
        assert_eq!(p.family, "van den Doe");
        assert_eq!(p.non_dropping_particle, None);

        // Existing particles / suffix are preserved, not overwritten
        let p = parse_name_particles(
            "van Gogh",
            Some("Vincent de, Jr."),
            Some("existing-dp"),
            Some("existing-ndp"),
            Some("III"),
        );
        assert_eq!(p.family, "van Gogh");
        assert_eq!(p.given.as_deref(), Some("Vincent de, Jr."));
        assert_eq!(p.dropping_particle.as_deref(), Some("existing-dp"));
        assert_eq!(p.non_dropping_particle.as_deref(), Some("existing-ndp"));
        assert_eq!(p.suffix.as_deref(), Some("III"));
    }

    #[test]
    fn test_suffix_and_comma_suffix_parsing() {
        let p = parse_name_particles("Smith", Some("John, Jr."), None, None, None);
        assert_eq!(p.given.as_deref(), Some("John"));
        assert_eq!(p.suffix.as_deref(), Some("Jr."));
        assert!(!p.comma_suffix);

        let p = parse_name_particles("Smith", Some("John,! Jr."), None, None, None);
        assert_eq!(p.given.as_deref(), Some("John"));
        assert_eq!(p.suffix.as_deref(), Some("Jr."));
        assert!(p.comma_suffix);

        // Both dropping particle and suffix in `given`
        let p = parse_name_particles("Doe", Some("Jean de,! III"), None, None, None);
        assert_eq!(p.given.as_deref(), Some("Jean"));
        assert_eq!(p.dropping_particle.as_deref(), Some("de"));
        assert_eq!(p.suffix.as_deref(), Some("III"));
        assert!(p.comma_suffix);

        // `et al.` in given moves to dropping_particle (`util_name_particles.js:318`)
        let p = parse_name_particles("Smith", Some("John, et al."), None, None, None);
        assert_eq!(p.given.as_deref(), Some("John"));
        assert_eq!(p.dropping_particle.as_deref(), Some("et al."));
        assert_eq!(p.suffix, None);

        // Multi-hyphen surname with leading Arabic particle, curly apostrophe, and family-only
        let p = parse_name_particles("al-Mansur-Zadeh", Some("Ali"), None, None, None);
        assert_eq!(p.family, "Mansur-Zadeh");
        assert_eq!(p.non_dropping_particle.as_deref(), Some("al-"));

        let p = parse_name_particles("d\u{2019}Aubignac", Some("François"), None, None, None);
        assert_eq!(p.family, "Aubignac");
        assert_eq!(p.non_dropping_particle.as_deref(), Some("d\u{2019}"));

        let p = parse_name_particles("van Gogh", None, None, None, None);
        assert_eq!(p.family, "Gogh");
        assert_eq!(p.non_dropping_particle.as_deref(), Some("van"));
        assert_eq!(p.given, None);
    }

    #[test]
    fn test_particle_table_lookup() {
        assert_eq!(
            lookup_particle("van der"),
            Some(ParticleClassification::AlwaysNonDropping(2))
        );
        assert_eq!(
            lookup_particle("de la"),
            Some(ParticleClassification::NonDropping2OrDropping1NonDropping1)
        );
        assert_eq!(
            lookup_particle("von und zu"),
            Some(ParticleClassification::EitherDroppingBest(3))
        );
        assert_eq!(
            lookup_particle("al-"),
            Some(ParticleClassification::EitherNonDroppingBest(1))
        );
        assert_eq!(
            lookup_particle("d'"),
            Some(ParticleClassification::EitherNonDroppingBest(1))
        );
        assert_eq!(
            lookup_particle("l'"),
            Some(ParticleClassification::AlwaysNonDropping(1))
        );
        assert_eq!(lookup_particle("Smith"), None);
        assert!(PARTICLE_LIST.len() > 200);
    }

    #[test]
    fn test_edge_cases_never_panic() {
        let p = parse_name_particles("", None, None, None, None);
        assert_eq!(p.family, "");
        assert_eq!(p.given, None);

        let p = parse_name_particles("\"\"", Some(""), None, None, None);
        assert_eq!(p.family, "");

        let p = parse_name_particles("van", Some("de"), None, None, None);
        assert_eq!(p.family, "van");
        assert_eq!(p.given.as_deref(), Some("de"));
        assert_eq!(p.non_dropping_particle, None);
        assert_eq!(p.dropping_particle, None);
    }
}
