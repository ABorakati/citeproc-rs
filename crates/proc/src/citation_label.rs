use citeproc_io::{Name, PersonName, Reference};
use csl::{DateVariable, NameVariable, Variable};

/// Name variable lookup order matching `CSL.NAME_VARIABLES` in citeproc-js (`load.js`).
const NAME_VARIABLES: &[NameVariable] = &[
    NameVariable::Author,
    NameVariable::Chair,
    NameVariable::CollectionEditor,
    NameVariable::Compiler,
    NameVariable::Composer,
    NameVariable::ContainerAuthor,
    NameVariable::Contributor,
    NameVariable::Curator,
    NameVariable::Director,
    NameVariable::Editor,
    NameVariable::EditorTranslator,
    NameVariable::EditorialDirector,
    NameVariable::ExecutiveProducer,
    NameVariable::Guest,
    NameVariable::Host,
    NameVariable::Illustrator,
    NameVariable::Interviewer,
    NameVariable::Narrator,
    NameVariable::Organizer,
    NameVariable::OriginalAuthor,
    NameVariable::Performer,
    NameVariable::Producer,
    NameVariable::Recipient,
    NameVariable::ReviewedAuthor,
    NameVariable::ScriptWriter,
    NameVariable::SeriesCreator,
    NameVariable::Translator,
    NameVariable::Commenter,
];

/// Default skip-words list matching `CSL.SKIP_WORDS` in citeproc-js (`load.js`).
const SKIP_WORDS: &[&str] = &[
    "about", "above", "across", "afore", "after", "against", "al", "along", "alongside",
    "amid", "amidst", "among", "amongst", "anenst", "apropos", "apud", "around", "as",
    "aside", "astride", "at", "athwart", "atop", "barring", "before", "behind", "below",
    "beneath", "beside", "besides", "between", "beyond", "but", "by", "circa", "despite",
    "down", "during", "et", "except", "for", "forenenst", "from", "given", "in", "inside",
    "into", "lest", "like", "modulo", "near", "next", "notwithstanding", "of", "off", "on",
    "onto", "out", "over", "per", "plus", "pro", "qua", "sans", "since", "than", "through",
    " thru", "throughout", "thruout", "till", "to", "toward", "towards", "under",
    "underneath", "until", "unto", "up", "upon", "versus", "vs.", "v.", "vs", "v", "via",
    "vis-à-vis", "with", "within", "without", "or", "yet", "so", "and", "nor", "a", "an",
    "the", "de", "d'", "von", "van", "c", "ca",
];

/// Matches the negated character class of `CSL.ROMANESQUE_NOT_REGEXP` in citeproc-js (`load.js`).
#[inline]
fn is_romanesque(c: char) -> bool {
    citeproc_unicode::is_romanesque_core(c)
}

/// Strip a leading lowercase particle prefix matching `/^([ '\u2019a-z]+\s+)/`.
fn strip_lowercase_particle_prefix(s: &str) -> &str {
    let mut saw_particle_char = false;
    let mut last_ws_end = 0usize;
    let mut chars = s.char_indices().peekable();
    while let Some((idx, c)) = chars.next() {
        let next_idx = idx + c.len_utf8();
        if c == ' ' || c == '\'' || c == '\u{2019}' || c.is_ascii_lowercase() {
            if c.is_whitespace() && saw_particle_char {
                last_ws_end = next_idx;
            }
            saw_particle_char = true;
        } else if c.is_whitespace() && saw_particle_char {
            last_ws_end = next_idx;
            // After non-space whitespace (e.g. tab/newline), stop once whitespace run ends
            while let Some(&(widx, wc)) = chars.peek() {
                if wc.is_whitespace() {
                    last_ws_end = widx + wc.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            break;
        } else {
            break;
        }
    }
    if last_ws_end > 0 {
        &s[last_ws_end..]
    } else {
        s
    }
}

/// Strip leading English article matching `/^(a\s+|the\s+|an\s+)/i`.
fn strip_leading_article(s: &str) -> &str {
    for prefix in ["the", "an", "a"] {
        if s.len() > prefix.len()
            && s.is_char_boundary(prefix.len())
            && s[..prefix.len()].eq_ignore_ascii_case(prefix)
        {
            let rest = &s[prefix.len()..];
            let trimmed = rest.trim_start();
            if trimmed.len() < rest.len() {
                return trimmed;
            }
        }
    }
    s
}

/// Take up to `max_chars` characters, capitalizing the first and lowercasing the rest.
fn slice_and_capitalize(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (i, c) in s.chars().take(max_chars).enumerate() {
        if i == 0 {
            for uc in c.to_uppercase() {
                out.push(uc);
            }
        } else {
            for lc in c.to_lowercase() {
                out.push(lc);
            }
        }
    }
    out
}

#[derive(Debug, PartialEq, Eq)]
pub struct Trigraph(Vec<Vec<ConfigCell>>);

impl Trigraph {
    pub fn parse(s: &str) -> Result<Self, ()> {
        parser::colon_separated(s)
            .map_err(|_| ())
            .and_then(|(remain, x)| {
                if remain.is_empty() {
                    Ok(Trigraph(x))
                } else {
                    Err(())
                }
            })
    }

    pub fn make_label(&self, refr: &Reference) -> String {
        let mut label = String::with_capacity(6);
        if self.0.is_empty() {
            return label;
        }

        let mut config_ix = 0usize;

        // 1. Find the first populated name variable in `CSL.NAME_VARIABLES` order.
        for var in NAME_VARIABLES {
            if let Some(names) = refr.name.get(var) {
                if !names.is_empty() {
                    let count = names.len();
                    config_ix = std::cmp::min(count, self.0.len()) - 1;
                    let author_lens = self.0[config_ix].iter().filter_map(|cell| match cell {
                        ConfigCell::Author { first_n_letters } => Some(*first_n_letters as usize),
                        _ => None,
                    });
                    for (name, max_letters) in names.iter().zip(author_lens) {
                        let raw: &str = match name {
                            Name::Person(PersonName {
                                family: Some(family),
                                ..
                            }) => strip_lowercase_particle_prefix(family),
                            Name::Literal { literal, .. } => literal,
                            Name::Person(PersonName {
                                family: None,
                                given: Some(given),
                                ..
                            }) => given,
                            _ => continue,
                        };
                        let no_art = strip_leading_article(raw);
                        let romanesque: String =
                            no_art.chars().filter(|&c| is_romanesque(c)).collect();
                        if romanesque.is_empty() {
                            break;
                        }
                        label.push_str(&slice_and_capitalize(&romanesque, max_letters));
                    }
                    break;
                }
            }
        }

        // 2. Fallback to title (filtering skip-words) when no Romanesque name label was built.
        if label.is_empty() {
            if let Some(title) = refr.ordinary.get(&Variable::Title) {
                let first_author_len = self.0[0]
                    .iter()
                    .find_map(|cell| match cell {
                        ConfigCell::Author { first_n_letters } => Some(*first_n_letters as usize),
                        _ => None,
                    })
                    .unwrap_or(4);
                let joined: String = title
                    .split_whitespace()
                    .filter(|word| !SKIP_WORDS.contains(word))
                    .collect();
                label = slice_and_capitalize(&joined, first_author_len);
            }
        }

        // 3. Append year digits (defaulting to "0000" when issued year is absent, matching citeproc-js).
        let year_str = refr
            .date
            .get(&DateVariable::Issued)
            .and_then(|d| d.single_or_first())
            .filter(|d| d.year != 0)
            .map(|d| d.year.to_string())
            .unwrap_or_else(|| "0000".to_string());

        for year_digits in self.0[config_ix].iter().filter_map(|cell| match cell {
            ConfigCell::Year { last_n_digits } => Some(*last_n_digits as usize),
            _ => None,
        }) {
            if year_digits == 0 {
                continue;
            }
            let char_count = year_str.chars().count();
            let skip = char_count.saturating_sub(year_digits);
            for c in year_str.chars().skip(skip) {
                label.push(c);
            }
        }

        label
    }
}

impl Default for Trigraph {
    fn default() -> Self {
        Trigraph::parse("Aaaa00:AaAa00:AaAA00:AAAA00")
            .expect("Trigraph ought to parse the default!")
    }
}

#[test]
fn test_write_label() {
    use citeproc_io::{Date, DateOrRange};
    let trigraph = Trigraph::default();
    use csl::CslType;
    let mut refr = Reference::empty("ref_id".into(), CslType::Book);
    refr.name.insert(
        NameVariable::Author,
        vec![Name::Person(PersonName {
            family: Some("Jobs".into()),
            ..Default::default()
        })],
    );
    refr.date.insert(
        DateVariable::Issued,
        DateOrRange::Single(Date::new(1995, 0, 0)),
    );
    assert_eq!(trigraph.make_label(&refr), "Jobs95".to_owned());
    refr.name.insert(
        NameVariable::Author,
        vec![
            Name::Person(PersonName {
                family: Some("Boris".into()),
                ..Default::default()
            }),
            Name::Person(PersonName {
                family: Some("Johnson".into()),
                ..Default::default()
            }),
        ],
    );
    assert_eq!(trigraph.make_label(&refr), "BoJo95".to_owned());
}

#[test]
fn test_citation_label_editor_legal_and_cjk() {
    use citeproc_io::{Date, DateOrRange};
    use csl::CslType;
    let trigraph = Trigraph::default();

    // Editor-only book -> [FeOs15]
    let mut editor_book = Reference::empty("ed".into(), CslType::Book);
    editor_book.name.insert(
        NameVariable::Editor,
        vec![
            Name::Person(PersonName {
                family: Some("Feynman".into()),
                given: Some("Richard".into()),
                ..Default::default()
            }),
            Name::Person(PersonName {
                family: Some("Osborn".into()),
                given: Some("Alex".into()),
                ..Default::default()
            }),
        ],
    );
    editor_book.date.insert(
        DateVariable::Issued,
        DateOrRange::Single(Date::new(2015, 0, 0)),
    );
    assert_eq!(trigraph.make_label(&editor_book), "FeOs15");

    // Authorless legal case -> [Smit01]
    let mut legal = Reference::empty("leg".into(), CslType::LegalCase);
    legal.ordinary.insert(Variable::Title, "Smith v Jones".into());
    legal.date.insert(
        DateVariable::Issued,
        DateOrRange::Single(Date::new(2001, 0, 0)),
    );
    assert_eq!(trigraph.make_label(&legal), "Smit01");

    // Authorless legislation -> [Data18]
    let mut stat = Reference::empty("stat".into(), CslType::Legislation);
    stat.ordinary
        .insert(Variable::Title, "Data Protection Act 2018".into());
    stat.date.insert(
        DateVariable::Issued,
        DateOrRange::Single(Date::new(2018, 0, 0)),
    );
    assert_eq!(trigraph.make_label(&stat), "Data18");

    // CJK author with Latin title -> falls back to title [Tele16]
    let mut cjk = Reference::empty("cjk".into(), CslType::ArticleJournal);
    cjk.name.insert(
        NameVariable::Author,
        vec![Name::Person(PersonName {
            family: Some("王".into()),
            given: Some("明".into()),
            ..Default::default()
        })],
    );
    cjk.ordinary
        .insert(Variable::Title, "Telemetry in practice".into());
    cjk.date.insert(
        DateVariable::Issued,
        DateOrRange::Single(Date::new(2016, 0, 0)),
    );
    assert_eq!(trigraph.make_label(&cjk), "Tele16");
}

#[test]
fn test_parse_trigraph() {
    assert_eq!(
        Trigraph::parse("Aaaa00:AaAa00:AaAA00:AAAA00"),
        Ok(Trigraph(vec![
            vec![
                ConfigCell::Author { first_n_letters: 4 },
                ConfigCell::Year { last_n_digits: 2 },
            ],
            vec![
                ConfigCell::Author { first_n_letters: 2 },
                ConfigCell::Author { first_n_letters: 2 },
                ConfigCell::Year { last_n_digits: 2 },
            ],
            vec![
                ConfigCell::Author { first_n_letters: 2 },
                ConfigCell::Author { first_n_letters: 1 },
                ConfigCell::Author { first_n_letters: 1 },
                ConfigCell::Year { last_n_digits: 2 },
            ],
            vec![
                ConfigCell::Author { first_n_letters: 1 },
                ConfigCell::Author { first_n_letters: 1 },
                ConfigCell::Author { first_n_letters: 1 },
                ConfigCell::Author { first_n_letters: 1 },
                ConfigCell::Year { last_n_digits: 2 },
            ],
        ]))
    )
}

#[derive(Debug, PartialEq, Eq)]
enum ConfigCell {
    Author { first_n_letters: u32 },
    Year { last_n_digits: u32 },
}

mod parser {
    use super::*;

    fn author(inp: &str) -> Result<(&str, ConfigCell), ()> {
        let rest = inp.strip_prefix('A').ok_or(())?;
        let count = rest.bytes().take_while(|&b| b == b'a').count();
        Ok((
            &rest[count..],
            ConfigCell::Author {
                first_n_letters: 1 + count as u32,
            },
        ))
    }

    fn year(inp: &str) -> Result<(&str, ConfigCell), ()> {
        let count = inp.bytes().take_while(|&b| b == b'0').count();
        if count == 0 {
            return Err(());
        }
        Ok((
            &inp[count..],
            ConfigCell::Year {
                last_n_digits: count as u32,
            },
        ))
    }

    #[test]
    fn test_author() {
        assert_eq!(
            author("Aaaa"),
            Ok(("", ConfigCell::Author { first_n_letters: 4 }))
        )
    }

    fn cells(mut inp: &str) -> Result<(&str, Vec<ConfigCell>), ()> {
        let mut out = Vec::new();
        while let Ok((rest, cell)) = author(inp).or_else(|_| year(inp)) {
            out.push(cell);
            inp = rest;
        }
        if out.is_empty() {
            Err(())
        } else {
            Ok((inp, out))
        }
    }

    pub(super) fn colon_separated(inp: &str) -> Result<(&str, Vec<Vec<ConfigCell>>), ()> {
        let (mut rest, first) = cells(inp)?;
        let mut groups = vec![first];
        while let Some(after_colon) = rest.strip_prefix(':') {
            match cells(after_colon) {
                Ok((next_rest, group)) => {
                    groups.push(group);
                    rest = next_rest;
                }
                Err(()) => break,
            }
        }
        Ok((rest, groups))
    }
}
