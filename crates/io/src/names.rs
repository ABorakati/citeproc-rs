// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2018 Corporation for Digital Scholarship

use crate::csl_json::RelaxedBool;
use crate::{lazy, String};

#[derive(Default, Debug, Deserialize, Clone)]
#[serde(rename_all = "kebab-case")]
struct PersonNameInput {
    pub family: Option<String>,
    pub given: Option<String>,
    pub non_dropping_particle: Option<String>,
    pub dropping_particle: Option<String>,
    pub suffix: Option<String>,
    #[serde(default, deserialize_with = "RelaxedBool::deserialize_bool")]
    pub static_particles: bool,
    #[serde(default, deserialize_with = "RelaxedBool::deserialize_bool")]
    pub comma_suffix: bool,
    #[serde(default, deserialize_with = "RelaxedBool::deserialize_option_bool")]
    pub parse_names: Option<bool>,
}

// kebab-case here is the same as Strum's "kebab_case",
// but with a more accurate name
#[derive(Default, Debug, Deserialize, Serialize, Clone)]
#[serde(rename_all = "kebab-case")]
#[serde(from = "PersonNameInput")]
pub struct PersonName {
    pub family: Option<String>,
    pub given: Option<String>,
    pub non_dropping_particle: Option<String>,
    pub dropping_particle: Option<String>,
    pub suffix: Option<String>,
    #[serde(default)]
    pub static_particles: bool,
    #[serde(default)]
    pub comma_suffix: bool,
    #[serde(default, skip_serializing)]
    pub is_latin_cyrillic: bool,
    /// Set for CSL-JSON `{ "literal": ... }` names, which are stored as a lone family name.
    /// citeproc-js renders them as institutions (`CSL.NameOutput._renderInstitutionName`):
    /// name-part affixes and `<name>` affixes do not apply, only the font keys and `text-case`.
    #[serde(default, skip_serializing)]
    pub is_literal: bool,
}

/// Equality and hashing ignore `is_literal`: a literal name and a lone family name with the same
/// text are the same author for subsequent-author-substitute and disambiguation, as in
/// citeproc-js (`sort_ChicagoYearSuffix1`).
impl PartialEq for PersonName {
    fn eq(&self, other: &Self) -> bool {
        self.family == other.family
            && self.given == other.given
            && self.non_dropping_particle == other.non_dropping_particle
            && self.dropping_particle == other.dropping_particle
            && self.suffix == other.suffix
            && self.static_particles == other.static_particles
            && self.comma_suffix == other.comma_suffix
            && self.is_latin_cyrillic == other.is_latin_cyrillic
    }
}

impl Eq for PersonName {}

impl std::hash::Hash for PersonName {
    #[inline]
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        let mask: u8 = ((self.family.is_some() as u8) << 0)
            | ((self.given.is_some() as u8) << 1)
            | ((self.non_dropping_particle.is_some() as u8) << 2)
            | ((self.dropping_particle.is_some() as u8) << 3)
            | ((self.suffix.is_some() as u8) << 4)
            | ((self.static_particles as u8) << 5)
            | ((self.comma_suffix as u8) << 6)
            | ((self.is_latin_cyrillic as u8) << 7);
        state.write_u8(mask);
        if let Some(s) = &self.family {
            state.write(s.as_bytes());
            state.write_u8(0xff);
        }
        if let Some(s) = &self.given {
            state.write(s.as_bytes());
            state.write_u8(0xff);
        }
        if let Some(s) = &self.non_dropping_particle {
            state.write(s.as_bytes());
            state.write_u8(0xff);
        }
        if let Some(s) = &self.dropping_particle {
            state.write(s.as_bytes());
            state.write_u8(0xff);
        }
        if let Some(s) = &self.suffix {
            state.write(s.as_bytes());
            state.write_u8(0xff);
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged, rename_all = "kebab-case")]
enum NameInput {
    // Put literal first, because PersonName's properties are all Options and derived
    // Deserialize impls run in order.
    Literal {
        // the untagged macro uses the field names on Literal { literal } instead of the discriminant, so don't change that
        literal: String,
    },
    Person(PersonNameInput),
    // TODO: represent an institution in CSL-M?
}

#[derive(Debug, Eq, PartialEq, Hash, Deserialize, Serialize, Clone)]
#[serde(from = "NameInput")]
pub enum Name {
    // Put literal first, because PersonName's properties are all Options and derived
    // Deserialize impls run in order.
    Literal {
        // the untagged macro uses the field names on Literal { literal } instead of the discriminant, so don't change that
        literal: String,
        #[serde(skip_serializing)]
        is_latin_cyrillic: bool,
    },
    Person(PersonName),
    // TODO: represent an institution in CSL-M?
}

impl PersonName {
    /// Construct a `PersonName` from raw `family` and `given` strings, running
    /// standard CSL particle/suffix parsing and script detection.
    pub fn from_family_given(family: impl Into<String>, given: impl Into<String>) -> Self {
        let family = family.into();
        let given = given.into();
        PersonNameInput {
            family: if family.is_empty() {
                None
            } else {
                Some(family)
            },
            given: if given.is_empty() { None } else { Some(given) },
            ..Default::default()
        }
        .into()
    }
}

impl Name {
    /// Construct a literal `Name` matching CSL-JSON `{ "literal": ... }` normalization.
    pub fn from_literal(literal: impl Into<String>) -> Self {
        NameInput::Literal {
            literal: literal.into(),
        }
        .into()
    }
}

impl From<NameInput> for Name {
    fn from(input: NameInput) -> Self {
        match input {
            // Normalise literal names into lone family names.
            //
            // There is no special case for literal names in
            // CSL, so this just helps do the formatting
            // uniformly. They can still be created by using
            // the Rust API directly, so this has to be
            // removed at some point.
            NameInput::Literal { literal } => Name::Person(PersonName {
                is_latin_cyrillic: citeproc_unicode::has_romanesque_char(&literal),
                family: Some(literal),
                is_literal: true,
                ..Default::default()
            }),
            NameInput::Person(pn) => Name::Person(pn.into()),
        }
    }
}

impl From<PersonNameInput> for PersonName {
    fn from(input: PersonNameInput) -> Self {
        let is_latin_cyrillic = pn_is_latin_cyrillic(&input);

        let PersonNameInput {
            family,
            given,
            non_dropping_particle,
            dropping_particle,
            suffix,
            static_particles,
            comma_suffix,
            parse_names,
        } = input;

        let mut pn = PersonName {
            family,
            given,
            non_dropping_particle,
            dropping_particle,
            suffix,
            static_particles,
            comma_suffix,
            is_latin_cyrillic,
            is_literal: false,
        };

        if pn.static_particles || parse_names == Some(false) {
            if let Some(s) = pn.family.as_mut() {
                replace_apostrophes_mut(s, false);
            }
            if let Some(s) = pn.given.as_mut() {
                replace_apostrophes_mut(s, false);
            }
            if let Some(s) = pn.non_dropping_particle.as_mut() {
                replace_apostrophes_mut(s, false);
            }
            if let Some(s) = pn.dropping_particle.as_mut() {
                replace_apostrophes_mut(s, false);
            }
            return pn;
        }

        // Per citeproc-js (`util_names_render.js:844`), particle/suffix parsing only runs when
        // `given` is present (so lone family/institutional names are not split into particles).
        let has_given = pn
            .given
            .as_deref()
            .is_some_and(|g| !g.trim().is_empty());

        if has_given {
            // Preserve outer-quoted `given` without particle/suffix extraction.
            let given_is_quoted = pn
                .given
                .as_deref()
                .is_some_and(|g| g.len() >= 2 && g.starts_with('"') && g.ends_with('"'));
            let given_for_parse = if given_is_quoted {
                None
            } else {
                pn.given.as_deref()
            };

            let had_family = pn.family.is_some();
            let raw_family = pn
                .family
                .as_deref()
                .map(str::trim_start)
                .unwrap_or("");

            let parsed = citeproc_parse::particles::parse_name_particles(
                raw_family,
                given_for_parse,
                pn.dropping_particle.as_deref(),
                pn.non_dropping_particle.as_deref(),
                pn.suffix.as_deref(),
            );

            if had_family {
                pn.family = Some(parsed.family.into());
            }
            if !given_is_quoted {
                pn.given = parsed.given.map(Into::into);
            }
            pn.dropping_particle = parsed.dropping_particle.map(Into::into);
            pn.non_dropping_particle = parsed.non_dropping_particle.map(Into::into);
            pn.suffix = parsed.suffix.map(Into::into);
            pn.comma_suffix = pn.comma_suffix || parsed.comma_suffix;
        }

        if let Some(s) = pn.family.as_mut() {
            replace_apostrophes_mut(s, true);
        }
        if let Some(s) = pn.given.as_mut() {
            replace_apostrophes_mut(s, true);
        }
        if let Some(s) = pn.non_dropping_particle.as_mut() {
            replace_apostrophes_mut(s, true);
        }
        if let Some(s) = pn.dropping_particle.as_mut() {
            replace_apostrophes_mut(s, true);
        }

        pn
    }
}

#[test]
fn parse_particles() {
    impl PersonNameInput {
        fn parse_particles(self) -> PersonName {
            self.into()
        }
    }

    env_logger::init();

    let mut hi: String = " hi ".into();
    hi.trim_in_place();
    assert_eq!(&hi, "hi");

    let init = PersonNameInput {
        given: Some("Schnitzel".into()),
        family: Some("von Crumb".into()),
        ..Default::default()
    };
    assert_eq!(
        init.parse_particles(),
        PersonName {
            given: Some("Schnitzel".into()),
            non_dropping_particle: Some("von".into()),
            family: Some("Crumb".into()),
            is_latin_cyrillic: true,
            ..Default::default()
        }
    );

    let init = PersonNameInput {
        given: Some("Eric".into()),
        family: Some("van der Vlist".into()),
        ..Default::default()
    };
    assert_eq!(
        init.parse_particles(),
        PersonName {
            given: Some("Eric".into()),
            non_dropping_particle: Some("van der".into()),
            family: Some("Vlist".into()),
            is_latin_cyrillic: true,
            ..Default::default()
        }
    );

    let init = PersonNameInput {
        given: Some("Eric".into()),
        family: Some("del Familyname".into()),
        ..Default::default()
    };
    assert_eq!(
        init.parse_particles(),
        PersonName {
            given: Some("Eric".into()),
            non_dropping_particle: Some("del".into()),
            family: Some("Familyname".into()),
            is_latin_cyrillic: true,
            ..Default::default()
        }
    );

    let init = PersonNameInput {
        given: Some("Givenname d'".into()),
        family: Some("Familyname".into()),
        ..Default::default()
    };
    assert_eq!(
        init.parse_particles(),
        PersonName {
            given: Some("Givenname".into()),
            dropping_particle: Some("d\u{2019}".into()),
            family: Some("Familyname".into()),
            is_latin_cyrillic: true,
            ..Default::default()
        }
    );

    let init = PersonNameInput {
        given: Some("Givenname de".into()),
        family: Some("Familyname".into()),
        ..Default::default()
    };
    assert_eq!(
        init.parse_particles(),
        PersonName {
            given: Some("Givenname".into()),
            dropping_particle: Some("de".into()),
            family: Some("Familyname".into()),
            is_latin_cyrillic: true,
            ..Default::default()
        }
    );

    let init = PersonNameInput {
        family: Some("Aubignac".into()),
        given: Some("François Hédelin d’".into()),
        ..Default::default()
    };
    assert_eq!(
        init.parse_particles(),
        PersonName {
            given: Some("François Hédelin".into()),
            dropping_particle: Some("d\u{2019}".into()),
            family: Some("Aubignac".into()),
            is_latin_cyrillic: true,
            ..Default::default()
        }
    );

    let init = PersonNameInput {
        family: Some("d’Aubignac".into()),
        given: Some("François Hédelin".into()),
        ..Default::default()
    };
    assert_eq!(
        init.parse_particles(),
        PersonName {
            given: Some("François Hédelin".into()),
            non_dropping_particle: Some("d\u{2019}".into()),
            family: Some("Aubignac".into()),
            is_latin_cyrillic: true,
            ..Default::default()
        }
    );

    let init = PersonNameInput {
        given: Some("Dick".into()),
        family: Some("\"Van Dyke\"".into()),
        ..Default::default()
    };
    assert_eq!(
        init.parse_particles(),
        PersonName {
            given: Some("Dick".into()),
            family: Some("Van Dyke".into()),
            is_latin_cyrillic: true,
            ..Default::default()
        }
    );
    let init = PersonNameInput {
        family: Some("강".into()),
        given: Some("소라".into()),
        ..Default::default()
    };
    assert_eq!(
        init.parse_particles(),
        PersonName {
            family: Some("강".into()),
            given: Some("소라".into()),
            is_latin_cyrillic: false,
            ..Default::default()
        }
    );
}

/// https://users.rust-lang.org/t/trim-string-in-place/15809/8
pub trait TrimInPlace {
    fn trim_in_place(self: &'_ mut Self);
    // Returns number of bytes trimmed, if any
    fn trim_start_in_place(self: &'_ mut Self) -> usize;
    // Returns number of bytes trimmed, if any
    fn trim_end_in_place(self: &'_ mut Self) -> usize;
}
impl TrimInPlace for String {
    fn trim_in_place(self: &'_ mut Self) {
        let (start, len): (*const u8, usize) = {
            let self_trimmed: &str = self.trim();
            (self_trimmed.as_ptr(), self_trimmed.len())
        };
        if len == self.len() {
            return;
        }
        // Safety: src and dst here are both valid for len * size_of::<u8>() bytes.
        // Logic-wise, this copy allows copying between overlapping regions.
        // It's essentially libc's memmove.
        unsafe {
            core::ptr::copy(start, self.as_bytes_mut().as_mut_ptr(), len);
        }
        self.truncate(len);
    }
    fn trim_start_in_place(self: &'_ mut Self) -> usize {
        let old_len = self.len();
        let (start, new_len): (*const u8, usize) = {
            let self_trimmed: &str = self.trim_start();
            (self_trimmed.as_ptr(), self_trimmed.len())
        };
        if new_len == self.len() {
            return 0;
        }
        // See trim_in_place's unsafe block
        unsafe {
            core::ptr::copy(start, self.as_bytes_mut().as_mut_ptr(), new_len);
        }
        self.truncate(new_len);
        return old_len - new_len;
    }
    fn trim_end_in_place(self: &'_ mut Self) -> usize {
        // Nothing special here.
        let old_len = self.len();
        let new_len = self.trim_end().len();
        self.truncate(new_len);
        return old_len - new_len;
    }
}

fn replace_apostrophes_mut(s: &mut String, strip_outer_quotes: bool) {
    let trim_quoted = if strip_outer_quotes
        && s.len() >= 2
        && s.starts_with('"')
        && s.ends_with('"')
    {
        &s[1..s.len() - 1]
    } else {
        s.as_str()
    };
    let replaced = lazy::lazy_replace_char(trim_quoted, '\'', "\u{2019}");
    if trim_quoted.len() == s.len() && replaced.is_borrowed() {
        return;
    }
    *s = replaced.into_owned();
}

/// Match `citeproc-js` `CSL.NameOutput.prototype._isRomanesque`:
/// a personal name is Romanesque when its family name contains at least one
/// `CSL.ROMANESQUE_REGEXP` character (Latin, Cyrillic, Greek, Arabic, Hebrew [excluding Vav],
/// and Thai — excluding Devanagari and CJK). When `family` is absent/blank, fall back to `given`.
fn pn_is_latin_cyrillic(pn: &PersonNameInput) -> bool {
    if let Some(family) = pn.family.as_deref().filter(|s| !s.trim().is_empty()) {
        citeproc_unicode::has_romanesque_char(family)
    } else if let Some(given) = pn.given.as_deref().filter(|s| !s.trim().is_empty()) {
        citeproc_unicode::has_romanesque_char(given)
    } else {
        true
    }
}

#[test]
fn test_is_latin() {
    // Non-Romanesque: Korean, Japanese, Chinese, Devanagari
    for (family, given) in [
        ("강", "소라"),
        ("山田", "太郎"),
        ("张", "伟"),
        ("शर्मा", "अमित"),
        ("वर्मा", "प्रिया"),
    ] {
        let pn = PersonNameInput {
            family: Some(family.into()),
            given: Some(given.into()),
            ..Default::default()
        };
        assert!(
            !pn_is_latin_cyrillic(&pn),
            "expected non-Romanesque for {family} / {given}"
        );
    }

    // Romanesque: Latin, Arabic (incl. harakat), Hebrew (incl. vav-initial), Thai, Greek, Cyrillic
    for (family, given) in [
        ("Kang", "So-ra"),
        ("الحسن", "محمد"),
        ("الحسن", "مُحَمَّد"),
        ("الرازي", "أبو بكر"),
        ("כהן", "דוד"),
        ("לוי", "שרה"),
        ("וייס", "ויקטור"),
        ("สุขสม", "สมชาย"),
        ("Ράις", "Μυρτώ"),
        ("Иванов", "Иван"),
        ("Nguyễn", "Văn Minh"),
    ] {
        let pn = PersonNameInput {
            family: Some(family.into()),
            given: Some(given.into()),
            ..Default::default()
        };
        assert!(
            pn_is_latin_cyrillic(&pn),
            "expected Romanesque for {family} / {given}"
        );
    }
}

#[test]
fn test_particle_edge_cases() {
    // Existing suffix should not suppress non-dropping particle parsing on family.
    let pn: PersonName = PersonNameInput {
        family: Some("van der Waals".into()),
        given: Some("Johannes".into()),
        suffix: Some("Jr.".into()),
        ..Default::default()
    }
    .into();
    assert_eq!(pn.non_dropping_particle.as_deref(), Some("van der"));
    assert_eq!(pn.family.as_deref(), Some("Waals"));
    assert_eq!(pn.suffix.as_deref(), Some("Jr."));

    // Comma-forced suffix `,!` and hyphenated Arabic particle `al-`
    let pn2 = PersonName::from_family_given("al-Mansur", "Ahmad,! III");
    assert_eq!(pn2.non_dropping_particle.as_deref(), Some("al-"));
    assert_eq!(pn2.family.as_deref(), Some("Mansur"));
    assert_eq!(pn2.given.as_deref(), Some("Ahmad"));
    assert_eq!(pn2.suffix.as_deref(), Some("III"));
    assert!(pn2.comma_suffix);

    // Hyphenated lowercase given names must remain intact (not split into dropping_particle)
    let pn3 = PersonName::from_family_given("Lee", "Joon-ho");
    assert_eq!(pn3.family.as_deref(), Some("Lee"));
    assert_eq!(pn3.given.as_deref(), Some("Joon-ho"));
    assert_eq!(pn3.dropping_particle, None);
    assert_eq!(pn3.non_dropping_particle, None);

    let pn4 = PersonName::from_family_given("Park", "Seo-yeon");
    assert_eq!(pn4.family.as_deref(), Some("Park"));
    assert_eq!(pn4.given.as_deref(), Some("Seo-yeon"));
    assert_eq!(pn4.dropping_particle, None);
}

#[test]
fn test_parse_names_false_family_only_and_quote_handling() {
    // `parse-names: false` (bool, int 0, string "false") skips particle & suffix parsing
    let pn_bool: PersonName = serde_json::from_str(
        r#"{"family": "van der Waals", "given": "Johannes, Jr.", "parse-names": false}"#,
    )
    .unwrap();
    assert_eq!(pn_bool.family.as_deref(), Some("van der Waals"));
    assert_eq!(pn_bool.given.as_deref(), Some("Johannes, Jr."));
    assert_eq!(pn_bool.non_dropping_particle, None);
    assert_eq!(pn_bool.suffix, None);

    let pn_int: PersonName = serde_json::from_str(
        r#"{"family": "von Neumann", "given": "John", "parse-names": 0}"#,
    )
    .unwrap();
    assert_eq!(pn_int.family.as_deref(), Some("von Neumann"));
    assert_eq!(pn_int.non_dropping_particle, None);

    let pn_str: PersonName = serde_json::from_str(
        r#"{"family": "de Gaulle", "given": "Charles", "parse-names": "false"}"#,
    )
    .unwrap();
    assert_eq!(pn_str.family.as_deref(), Some("de Gaulle"));
    assert_eq!(pn_str.non_dropping_particle, None);

    // Family-only name (given is None) does NOT extract particles
    let fam_only: PersonName = PersonNameInput {
        family: Some("van der Corporation".into()),
        given: None,
        ..Default::default()
    }
    .into();
    assert_eq!(fam_only.family.as_deref(), Some("van der Corporation"));
    assert_eq!(fam_only.non_dropping_particle, None);

    // Unbalanced quote is NOT stripped
    let unbalanced: PersonName = PersonNameInput {
        family: Some("\"Unbalanced".into()),
        given: Some("Jane".into()),
        ..Default::default()
    }
    .into();
    assert_eq!(unbalanced.family.as_deref(), Some("\"Unbalanced"));

    // static_particles == true preserves outer quotes
    let static_quoted: PersonName = PersonNameInput {
        family: Some("\"van Dyke\"".into()),
        given: Some("Dick".into()),
        static_particles: true,
        ..Default::default()
    }
    .into();
    assert_eq!(static_quoted.family.as_deref(), Some("\"van Dyke\""));
    assert_eq!(static_quoted.non_dropping_particle, None);
}
