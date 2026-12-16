//! Comprehensive multi-archetype CSL style test suite.
//!
//! Exercises all major CSL style families end-to-end across:
//! 1. Author-date (`year-suffix`, `add-names`, `primary-name-with-initials`, `collapse="year-suffix"`)
//! 2. Author-date + `subsequent-author-substitute` + `by-cite` givenname disambiguation
//! 3. Footnote note + `ibid` / `ibid-with-locator` / `subsequent` + `disambiguate="true"` + SAS + chapter note reset
//! 4. Legal note + `first-reference-note-number` + `near-note` / `far-note` + `disambiguate="true"`
//! 5. Author-title (MLA-like) without years + `disambiguate="true"` + `by-cite` + SAS
//! 6. Numeric + range collapse (`collapse="citation-number"`) + appearance order
//! 7. Numeric + `second-field-align="flush"` + alphabetical sort + `max_offset`
//! 8. Alphanumeric label (`citation-label`) + `disambiguate-add-year-suffix`
//! 9. `subsequent-author-substitute` rules matrix (`complete-all`, `complete-each`, `partial-each`,
//!    `partial-first`, empty SAS, and `<substitute>` non-name blocks)
//! 10. Non-English locales (`de-DE`, `fr-FR`) with locale terms, collation, and orthography
//!
//! For every archetype, an incremental `Processor` running a 6-step editing sequence (locator edit,
//! cluster insertion, colliding reference addition, title edit, author edit breaking/forming SAS
//! chains, and cluster removal) is asserted to produce **byte-for-byte identical** clusters,
//! bibliography entries, and `max_offset` to a freshly constructed cold `Processor` at every step.

use std::str::FromStr;

use crate::prelude::*;
use crate::ClusterProperties;
use citeproc_io::{DateOrRange, Name, PersonName};
use csl::variables::*;
use csl::{CslType, LocatorType};
use csl::FnvHashMap;
use std::sync::Arc;

// ---------------------------------------------------------------------------
// Representative inline CSL style definitions (one per major CSL archetype)
// ---------------------------------------------------------------------------

const STYLE_AUTHOR_DATE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info>
    <title>Test Author-Date (APA-like)</title>
    <id>http://example.org/styles/test-author-date</id>
    <updated>2026-01-01T00:00:00+00:00</updated>
  </info>
  <macro name="author-short">
    <names variable="author">
      <name form="short" and="symbol" delimiter=", " initialize-with=". "/>
      <substitute>
        <names variable="editor"/>
        <text variable="title" form="short"/>
      </substitute>
    </names>
  </macro>
  <macro name="author-bib">
    <names variable="author">
      <name name-as-sort-order="all" and="symbol" sort-separator=", " initialize-with=". " delimiter=", " delimiter-precedes-last="always"/>
      <substitute>
        <names variable="editor"/>
        <text variable="title"/>
      </substitute>
    </names>
  </macro>
  <macro name="issued-year">
    <date variable="issued">
      <date-part name="year"/>
    </date>
  </macro>
  <citation et-al-min="3" et-al-use-first="1" disambiguate-add-names="true" disambiguate-add-givenname="true" disambiguate-add-year-suffix="true" givenname-disambiguation-rule="primary-name-with-initials" collapse="year-suffix">
    <sort>
      <key macro="author-short"/>
      <key macro="issued-year"/>
    </sort>
    <layout prefix="(" suffix=")" delimiter="; ">
      <group delimiter=", ">
        <text macro="author-short"/>
        <text macro="issued-year"/>
        <group delimiter=" ">
          <label variable="locator" form="short"/>
          <text variable="locator"/>
        </group>
      </group>
    </layout>
  </citation>
  <bibliography hanging-indent="true" et-al-min="8" et-al-use-first="6">
    <sort>
      <key macro="author-bib"/>
      <key macro="issued-year"/>
      <key variable="title"/>
    </sort>
    <layout suffix=".">
      <group delimiter=". ">
        <text macro="author-bib"/>
        <text macro="issued-year" prefix="(" suffix=")"/>
        <text variable="title"/>
        <text variable="container-title" font-style="italic"/>
      </group>
    </layout>
  </bibliography>
</style>"#;

const STYLE_AUTHOR_DATE_SAS: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info>
    <title>Test Author-Date + SAS + ByCite (Chicago A-D-like)</title>
    <id>http://example.org/styles/test-author-date-sas</id>
    <updated>2026-01-01T00:00:00+00:00</updated>
  </info>
  <macro name="author-short">
    <names variable="author">
      <name form="short" and="text" delimiter=", " initialize-with=". "/>
      <substitute>
        <names variable="editor"/>
        <text variable="title" form="short"/>
      </substitute>
    </names>
  </macro>
  <macro name="author-bib">
    <names variable="author">
      <name name-as-sort-order="first" and="text" sort-separator=", " delimiter=", " delimiter-precedes-last="always"/>
      <substitute>
        <names variable="editor"/>
        <text variable="title"/>
      </substitute>
    </names>
  </macro>
  <macro name="issued-year">
    <date variable="issued">
      <date-part name="year"/>
    </date>
  </macro>
  <citation et-al-min="4" et-al-use-first="1" disambiguate-add-names="true" disambiguate-add-givenname="true" disambiguate-add-year-suffix="true" givenname-disambiguation-rule="by-cite">
    <layout prefix="(" suffix=")" delimiter="; ">
      <group delimiter=", ">
        <group delimiter=" ">
          <text macro="author-short"/>
          <text macro="issued-year"/>
        </group>
        <text variable="locator"/>
      </group>
    </layout>
  </citation>
  <bibliography subsequent-author-substitute="———" subsequent-author-substitute-rule="complete-all">
    <sort>
      <key macro="author-bib"/>
      <key macro="issued-year"/>
      <key variable="title"/>
    </sort>
    <layout suffix=".">
      <group delimiter=". ">
        <text macro="author-bib"/>
        <text macro="issued-year"/>
        <text variable="title"/>
      </group>
    </layout>
  </bibliography>
</style>"#;

const STYLE_NOTE_IBID_SAS: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
  <info>
    <title>Test Note + Ibid + Disambiguate + SAS (Chicago Note-Bib-like)</title>
    <id>http://example.org/styles/test-note-ibid-sas</id>
    <updated>2026-01-01T00:00:00+00:00</updated>
  </info>
  <macro name="author-full">
    <names variable="author">
      <name and="text" delimiter=", "/>
      <substitute>
        <names variable="editor"/>
        <text variable="title"/>
      </substitute>
    </names>
  </macro>
  <macro name="author-short">
    <names variable="author">
      <name form="short" and="text" delimiter=", "/>
      <substitute>
        <names variable="editor"/>
        <text variable="title" form="short"/>
      </substitute>
    </names>
  </macro>
  <macro name="author-bib">
    <names variable="author">
      <name name-as-sort-order="first" and="text" sort-separator=", " delimiter=", "/>
      <substitute>
        <names variable="editor"/>
        <text variable="title"/>
      </substitute>
    </names>
  </macro>
  <macro name="issued-year">
    <date variable="issued">
      <date-part name="year"/>
    </date>
  </macro>
  <citation et-al-min="4" et-al-use-first="1" disambiguate-add-names="true" disambiguate-add-givenname="true" givenname-disambiguation-rule="by-cite">
    <layout suffix="." delimiter="; ">
      <choose>
        <if position="ibid-with-locator">
          <group delimiter=", ">
            <text term="ibid" text-case="capitalize-first"/>
            <text variable="locator"/>
          </group>
        </if>
        <else-if position="ibid">
          <text term="ibid" text-case="capitalize-first"/>
        </else-if>
        <else-if position="subsequent">
          <group delimiter=", ">
            <text macro="author-short"/>
            <choose>
              <if disambiguate="true">
                <text variable="title" form="short" quotes="true"/>
              </if>
            </choose>
            <text variable="locator"/>
          </group>
        </else-if>
        <else>
          <group delimiter=", ">
            <text macro="author-full"/>
            <text variable="title" quotes="true"/>
            <text variable="container-title" font-style="italic"/>
            <text macro="issued-year" prefix="(" suffix=")"/>
            <text variable="locator"/>
          </group>
        </else>
      </choose>
    </layout>
  </citation>
  <bibliography subsequent-author-substitute="———" subsequent-author-substitute-rule="complete-all">
    <sort>
      <key macro="author-bib"/>
      <key variable="title"/>
    </sort>
    <layout suffix=".">
      <group delimiter=". ">
        <text macro="author-bib"/>
        <text variable="title" quotes="true"/>
        <choose>
          <if disambiguate="true">
            <text variable="container-title" font-style="italic"/>
          </if>
        </choose>
        <text macro="issued-year"/>
      </group>
    </layout>
  </bibliography>
</style>"#;

const STYLE_LEGAL_FRNN: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
  <info>
    <title>Test Legal Note + FRNN + Near-Note (OSCOLA-like)</title>
    <id>http://example.org/styles/test-legal-frnn</id>
    <updated>2026-01-01T00:00:00+00:00</updated>
  </info>
  <macro name="author-full">
    <names variable="author">
      <name and="text" delimiter=", "/>
      <substitute>
        <text variable="title"/>
      </substitute>
    </names>
  </macro>
  <macro name="author-short">
    <names variable="author">
      <name form="short" and="text" delimiter=", "/>
      <substitute>
        <text variable="title" form="short"/>
      </substitute>
    </names>
  </macro>
  <macro name="issued-year">
    <date variable="issued">
      <date-part name="year"/>
    </date>
  </macro>
  <citation near-note-distance="3" disambiguate-add-givenname="true" givenname-disambiguation-rule="by-cite">
    <layout suffix="." delimiter="; ">
      <choose>
        <if position="ibid-with-locator">
          <group delimiter=" ">
            <text term="ibid"/>
            <text variable="locator"/>
          </group>
        </if>
        <else-if position="ibid">
          <text term="ibid"/>
        </else-if>
        <else-if position="near-note">
          <group delimiter=" ">
            <text macro="author-short"/>
            <choose>
              <if disambiguate="true">
                <text variable="title" form="short" prefix=", "/>
              </if>
            </choose>
            <text variable="first-reference-note-number" prefix="(n " suffix=")"/>
            <text variable="locator"/>
          </group>
        </else-if>
        <else-if position="subsequent">
          <group delimiter=", ">
            <text macro="author-short"/>
            <text variable="title" form="short"/>
            <text variable="first-reference-note-number" prefix="(n " suffix=")"/>
            <text variable="locator"/>
          </group>
        </else-if>
        <else>
          <group delimiter=", ">
            <text macro="author-full"/>
            <text variable="title"/>
            <text macro="issued-year" prefix="(" suffix=")"/>
            <text variable="locator"/>
          </group>
        </else>
      </choose>
    </layout>
  </citation>
  <bibliography>
    <sort>
      <key macro="author-short"/>
      <key variable="title"/>
    </sort>
    <layout suffix=".">
      <group delimiter=", ">
        <text macro="author-full"/>
        <text variable="title"/>
        <text macro="issued-year" prefix="(" suffix=")"/>
      </group>
    </layout>
  </bibliography>
</style>"#;

const STYLE_AUTHOR_TITLE_MLA: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info>
    <title>Test Author-Title + Disambiguate + SAS (MLA-like)</title>
    <id>http://example.org/styles/test-author-title-mla</id>
    <updated>2026-01-01T00:00:00+00:00</updated>
  </info>
  <macro name="author-short">
    <names variable="author">
      <name form="short" and="text" delimiter=", "/>
      <substitute>
        <text variable="title" form="short"/>
      </substitute>
    </names>
  </macro>
  <macro name="author-bib">
    <names variable="author">
      <name name-as-sort-order="first" and="text" sort-separator=", " delimiter=", "/>
      <substitute>
        <text variable="title"/>
      </substitute>
    </names>
  </macro>
  <citation et-al-min="3" et-al-use-first="1" disambiguate-add-names="true" disambiguate-add-givenname="true" givenname-disambiguation-rule="by-cite">
    <layout prefix="(" suffix=")" delimiter="; ">
      <group delimiter=" ">
        <group delimiter=", ">
          <text macro="author-short"/>
          <choose>
            <if disambiguate="true">
              <text variable="title" form="short" quotes="true"/>
            </if>
          </choose>
        </group>
        <text variable="locator"/>
      </group>
    </layout>
  </citation>
  <bibliography subsequent-author-substitute="---" subsequent-author-substitute-rule="complete-all">
    <sort>
      <key macro="author-bib"/>
      <key variable="title"/>
    </sort>
    <layout suffix=".">
      <group delimiter=". ">
        <text macro="author-bib"/>
        <text variable="title" quotes="true"/>
        <date variable="issued">
          <date-part name="year"/>
        </date>
      </group>
    </layout>
  </bibliography>
</style>"#;

const STYLE_NUMERIC_APPEARANCE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info>
    <title>Test Numeric + Collapse (Vancouver-like)</title>
    <id>http://example.org/styles/test-numeric-appearance</id>
    <updated>2026-01-01T00:00:00+00:00</updated>
  </info>
  <citation collapse="citation-number">
    <sort>
      <key variable="citation-number"/>
    </sort>
    <layout prefix="(" suffix=")" delimiter=",">
      <group delimiter=" ">
        <text variable="citation-number"/>
        <text variable="locator" prefix="p. "/>
      </group>
    </layout>
  </citation>
  <bibliography>
    <layout suffix=".">
      <text variable="citation-number" suffix=". "/>
      <group delimiter=". ">
        <names variable="author">
          <name name-as-sort-order="all" sort-separator=" " initialize-with="" delimiter=", "/>
        </names>
        <text variable="title"/>
        <date variable="issued">
          <date-part name="year"/>
        </date>
      </group>
    </layout>
  </bibliography>
</style>"#;

const STYLE_NUMERIC_SFA_ALPHA: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info>
    <title>Test Numeric + Second-Field-Align + Alpha Sort (IEEE/Springer-like)</title>
    <id>http://example.org/styles/test-numeric-sfa-alpha</id>
    <updated>2026-01-01T00:00:00+00:00</updated>
  </info>
  <macro name="author-bib">
    <names variable="author">
      <name name-as-sort-order="first" and="text" sort-separator=", " initialize-with=". " delimiter=", "/>
    </names>
  </macro>
  <citation collapse="citation-number">
    <sort>
      <key variable="citation-number"/>
    </sort>
    <layout prefix="[" suffix="]" delimiter=", ">
      <group delimiter=", ">
        <text variable="citation-number"/>
        <text variable="locator" prefix="p. "/>
      </group>
    </layout>
  </citation>
  <bibliography second-field-align="flush">
    <sort>
      <key macro="author-bib"/>
      <key variable="title"/>
    </sort>
    <layout suffix=".">
      <text variable="citation-number" prefix="[" suffix="]"/>
      <group delimiter=", ">
        <text macro="author-bib"/>
        <text variable="title" quotes="true"/>
        <date variable="issued">
          <date-part name="year"/>
        </date>
      </group>
    </layout>
  </bibliography>
</style>"#;

const STYLE_ALPHA_LABEL: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info>
    <title>Test Alphanumeric Citation-Label (DIN/Alpha-like)</title>
    <id>http://example.org/styles/test-alpha-label</id>
    <updated>2026-01-01T00:00:00+00:00</updated>
  </info>
  <citation disambiguate-add-year-suffix="true">
    <layout prefix="[" suffix="]" delimiter="; ">
      <group delimiter=", ">
        <text variable="citation-label"/>
        <text variable="locator" prefix="p. "/>
      </group>
    </layout>
  </citation>
  <bibliography second-field-align="flush">
    <sort>
      <key variable="citation-label"/>
      <key variable="title"/>
    </sort>
    <layout suffix=".">
      <text variable="citation-label" prefix="[" suffix="]"/>
      <group delimiter=". ">
        <names variable="author">
          <name name-as-sort-order="first" sort-separator=", " delimiter=", "/>
        </names>
        <text variable="title"/>
        <date variable="issued">
          <date-part name="year"/>
        </date>
      </group>
    </layout>
  </bibliography>
</style>"#;

const STYLE_GERMAN_LOCALE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0" default-locale="de-DE">
  <info>
    <title>Test German Locale Note Style</title>
    <id>http://example.org/styles/test-german-locale</id>
    <updated>2026-01-01T00:00:00+00:00</updated>
  </info>
  <macro name="author">
    <names variable="author">
      <name form="short" and="text" delimiter=", "/>
    </names>
  </macro>
  <citation et-al-min="3" et-al-use-first="1" disambiguate-add-year-suffix="true">
    <layout suffix="." delimiter="; ">
      <choose>
        <if position="ibid-with-locator">
          <group delimiter=", ">
            <text term="ibid" text-case="capitalize-first"/>
            <group delimiter=" ">
              <label variable="locator" form="short"/>
              <text variable="locator"/>
            </group>
          </group>
        </if>
        <else-if position="ibid">
          <text term="ibid" text-case="capitalize-first"/>
        </else-if>
        <else>
          <group delimiter=", ">
            <group delimiter=" ">
              <text macro="author"/>
              <date variable="issued">
                <date-part name="year"/>
              </date>
            </group>
            <group delimiter=" ">
              <label variable="locator" form="short"/>
              <text variable="locator"/>
            </group>
          </group>
        </else>
      </choose>
    </layout>
  </citation>
  <bibliography>
    <sort>
      <key macro="author"/>
      <key variable="title"/>
    </sort>
    <layout suffix=".">
      <group delimiter=": ">
        <names variable="author">
          <name name-as-sort-order="all" and="text" sort-separator=", " delimiter=", "/>
        </names>
        <text variable="title"/>
      </group>
    </layout>
  </bibliography>
</style>"#;

const STYLE_FRENCH_LOCALE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0" default-locale="fr-FR">
  <info>
    <title>Test French Locale Note Style</title>
    <id>http://example.org/styles/test-french-locale</id>
    <updated>2026-01-01T00:00:00+00:00</updated>
  </info>
  <macro name="author">
    <names variable="author">
      <name and="text" delimiter=", "/>
    </names>
  </macro>
  <citation et-al-min="3" et-al-use-first="1">
    <layout suffix="." delimiter=" ; ">
      <choose>
        <if position="ibid-with-locator">
          <group delimiter=", ">
            <text term="ibid" font-style="italic" text-case="capitalize-first"/>
            <group delimiter=" ">
              <label variable="locator" form="short"/>
              <text variable="locator"/>
            </group>
          </group>
        </if>
        <else-if position="ibid">
          <text term="ibid" font-style="italic" text-case="capitalize-first"/>
        </else-if>
        <else>
          <group delimiter=", ">
            <text macro="author"/>
            <text variable="title" quotes="true"/>
            <group delimiter=" ">
              <label variable="locator" form="short"/>
              <text variable="locator"/>
            </group>
          </group>
        </else>
      </choose>
    </layout>
  </citation>
  <bibliography>
    <sort>
      <key macro="author"/>
      <key variable="title"/>
    </sort>
    <layout suffix=".">
      <group delimiter=", ">
        <text macro="author"/>
        <text variable="title" quotes="true"/>
      </group>
    </layout>
  </bibliography>
</style>"#;

fn style_sas_with_rule(sas: &str, rule: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info>
    <title>Test SAS Rule {rule}</title>
    <id>http://example.org/styles/test-sas-{rule}</id>
    <updated>2026-01-01T00:00:00+00:00</updated>
  </info>
  <macro name="author-bib">
    <names variable="author">
      <name name-as-sort-order="first" and="text" sort-separator=", " delimiter=", "/>
      <substitute>
        <names variable="editor"/>
        <text variable="title"/>
      </substitute>
    </names>
  </macro>
  <citation>
    <layout prefix="(" suffix=")" delimiter="; ">
      <group delimiter=" ">
        <names variable="author">
          <name form="short"/>
          <substitute>
            <names variable="editor"/>
            <text variable="title" form="short"/>
          </substitute>
        </names>
        <date variable="issued"><date-part name="year"/></date>
      </group>
    </layout>
  </citation>
  <bibliography subsequent-author-substitute="{sas}" subsequent-author-substitute-rule="{rule}">
    <sort>
      <key macro="author-bib"/>
      <key variable="issued"/>
      <key variable="title"/>
    </sort>
    <layout suffix=".">
      <group delimiter=". ">
        <text macro="author-bib"/>
        <date variable="issued"><date-part name="year"/></date>
        <text variable="title"/>
      </group>
    </layout>
  </bibliography>
</style>"#
    )
}

// ---------------------------------------------------------------------------
// Fixture builders & cold-vs-incremental equivalence verifier
// ---------------------------------------------------------------------------

fn person(family: &str, given: &str) -> Name {
    Name::Person(PersonName {
        family: Some(family.into()),
        given: Some(given.into()),
        is_latin_cyrillic: true,
        ..Default::default()
    })
}

fn make_ref(
    id: &str,
    authors: Vec<Name>,
    year: u32,
    title: &str,
    short_title: &str,
    journal: &str,
) -> Reference {
    let mut r = Reference::empty(Atom::from(id), CslType::ArticleJournal);
    if !authors.is_empty() {
        r.name.insert(NameVariable::Author, authors);
    }
    r.ordinary.insert(Variable::Title, title.into());
    r.ordinary.insert(Variable::TitleShort, short_title.into());
    r.ordinary.insert(Variable::ContainerTitle, journal.into());
    r.date.insert(
        DateVariable::Issued,
        DateOrRange::from_str(&format!("{year}-05-15")).unwrap(),
    );
    r
}

fn corpus_refs() -> Vec<Reference> {
    vec![
        // Three works by Alice Smith (two in 2020 -> year-suffix / disambiguate + 3-entry SAS chain)
        make_ref(
            "smith-a-2020-1",
            vec![person("Smith", "Alice")],
            2020,
            "Alpha Cohort Analysis",
            "Alpha",
            "Journal A",
        ),
        make_ref(
            "smith-a-2020-2",
            vec![person("Smith", "Alice")],
            2020,
            "Beta Cohort Analysis",
            "Beta",
            "Journal B",
        ),
        make_ref(
            "smith-a-2021",
            vec![person("Smith", "Alice")],
            2021,
            "Gamma Follow-Up",
            "Gamma",
            "Journal C",
        ),
        // Different given name with same surname & year -> givenname disambiguation
        make_ref(
            "smith-b-2020",
            vec![person("Smith", "Benjamin")],
            2020,
            "Delta Outcomes",
            "Delta",
            "Journal D",
        ),
        // Multi-author et-al collision -> disambiguate-add-names
        make_ref(
            "smith-etal-1",
            vec![
                person("Smith", "Alice"),
                person("Jones", "Claire"),
                person("Adams", "David"),
                person("Baker", "Eve"),
            ],
            2022,
            "Multi-Author Study One",
            "Multi One",
            "Journal E",
        ),
        make_ref(
            "smith-etal-2",
            vec![
                person("Smith", "Alice"),
                person("Miller", "Frank"),
                person("Adams", "David"),
                person("Baker", "Eve"),
            ],
            2022,
            "Multi-Author Study Two",
            "Multi Two",
            "Journal F",
        ),
        // Distinct non-colliding references
        make_ref(
            "garcia-2019",
            vec![person("Garcia", "Elena"), person("Lopez", "Marco")],
            2019,
            "Observational Synthesis",
            "Synthesis",
            "Journal G",
        ),
        make_ref(
            "zimmer-2018",
            vec![person("Zimmer", "Otto")],
            2018,
            "Longitudinal Design",
            "Design",
            "Journal H",
        ),
        // Anonymous work (exercises <substitute> in citations & SAS)
        make_ref(
            "anon-2021",
            vec![],
            2021,
            "Editorial Consensus Statement",
            "Consensus",
            "Journal I",
        ),
    ]
}

#[derive(Clone)]
struct DocClusterSpec {
    id: String,
    cites: Vec<Cite<Markup>>,
    note_num: Option<u32>,
}

fn cite_with_page(ref_id: &str, page: &str) -> Cite<Markup> {
    let mut c = Cite::basic(ref_id);
    c.locators = Some(Locators::Single(Locator {
        loc_type: LocatorType::Page,
        locator: NumberLike::Str(page.into()),
    }));
    c
}

/// Simulates a real editor/host client that maintains rendered clusters and bibliography entries
/// strictly by applying incremental `UpdateSummary` deltas returned by `Processor::batched_updates`.
#[derive(Default)]
struct ClientRenderState {
    rendered_clusters: FnvHashMap<ClusterId, Arc<SmartString>>,
    rendered_bib: FnvHashMap<Atom, Arc<SmartString>>,
    bib_order: Vec<Atom>,
}

impl ClientRenderState {
    fn apply(&mut self, summary: UpdateSummary) {
        for (cid, text) in summary.clusters {
            self.rendered_clusters.insert(cid, text);
        }
        if let Some(bib) = summary.bibliography {
            for (id, val) in bib.updated_entries {
                let normalized = if val.is_empty() {
                    Arc::new(SmartString::from(
                        "[CSL STYLE ERROR: reference with no printed form.]",
                    ))
                } else {
                    val
                };
                self.rendered_bib.insert(id, normalized);
            }
            if let Some(order) = bib.entry_ids {
                self.bib_order = order;
                let keep: std::collections::HashSet<&Atom> = self.bib_order.iter().collect();
                self.rendered_bib.retain(|k, _| keep.contains(k));
            }
        }
    }

    fn remove_cluster(&mut self, cid: ClusterId) {
        self.rendered_clusters.remove(&cid);
    }

    fn assert_matches_cold(&self, label: &str, inc: &Processor, cold: &Processor, clusters: &[DocClusterSpec]) {
        let cold_clusters = cold.all_clusters_str();
        assert_eq!(
            self.rendered_clusters.len(),
            cold_clusters.len(),
            "{}: client delta cluster count mismatch",
            label
        );
        for spec in clusters {
            let cid = inc.cluster_id(&spec.id);
            let client_val = self.rendered_clusters.get(&cid).unwrap_or_else(|| {
                panic!(
                    "{}: missing cluster {} ({:?}) in client delta state",
                    label, spec.id, cid
                )
            });
            let cold_val = cold_clusters.get(spec.id.as_str()).unwrap_or_else(|| {
                panic!("{}: missing cluster {} in cold build", label, spec.id)
            });
            assert_eq!(
                client_val, cold_val,
                "{}: client delta cluster {} diverged from fresh cold build",
                label, spec.id
            );
        }

        let cold_bib = cold.get_bibliography();
        assert_eq!(
            self.bib_order.len(),
            cold_bib.len(),
            "{}: client delta bibliography length mismatch",
            label
        );
        for (idx, (client_id, cold_entry)) in self.bib_order.iter().zip(cold_bib.iter()).enumerate() {
            assert_eq!(
                client_id, &cold_entry.id,
                "{}: client delta bibliography entry {} id/order diverged",
                label, idx
            );
            let client_val = self.rendered_bib.get(client_id).unwrap_or_else(|| {
                panic!(
                    "{}: missing bibliography entry {} in client delta map",
                    label, client_id
                )
            });
            assert_eq!(
                client_val, &cold_entry.value,
                "{}: client delta bibliography entry {} diverged from fresh cold build",
                label, cold_entry.id
            );
        }
    }
}

fn build_cold(
    style_xml: &str,
    format: SupportedFormat,
    refs: &[Reference],
    clusters: &[DocClusterSpec],
) -> Processor {
    let mut p = Processor::new(InitOptions {
        style: style_xml,
        format,
        ..Default::default()
    })
    .unwrap();
    p.reset_references(refs.to_vec());
    let mut order = Vec::with_capacity(clusters.len());
    for spec in clusters {
        let cid = p.cluster_id(&spec.id);
        p.insert_cluster(Cluster::new(cid, spec.cites.clone(), None));
        match spec.note_num {
            Some(n) => order.push(ClusterPosition::note(cid, n)),
            None => order.push(ClusterPosition::in_text(cid)),
        }
    }
    p.set_cluster_order(&order).unwrap();
    let _ = p.batched_updates();
    p
}

fn build_with_client(
    style_xml: &str,
    format: SupportedFormat,
    refs: &[Reference],
    clusters: &[DocClusterSpec],
) -> (Processor, ClientRenderState) {
    let mut p = Processor::new(InitOptions {
        style: style_xml,
        format,
        ..Default::default()
    })
    .unwrap();
    p.reset_references(refs.to_vec());
    let mut order = Vec::with_capacity(clusters.len());
    for spec in clusters {
        let cid = p.cluster_id(&spec.id);
        p.insert_cluster(Cluster::new(cid, spec.cites.clone(), None));
        match spec.note_num {
            Some(n) => order.push(ClusterPosition::note(cid, n)),
            None => order.push(ClusterPosition::in_text(cid)),
        }
    }
    p.set_cluster_order(&order).unwrap();
    let mut client = ClientRenderState::default();
    client.apply(p.batched_updates());
    (p, client)
}

fn assert_matches_cold(
    label: &str,
    style_xml: &str,
    format: SupportedFormat,
    inc: &Processor,
    client: &ClientRenderState,
    refs: &[Reference],
    clusters: &[DocClusterSpec],
) {
    let cold = build_cold(style_xml, format, refs, clusters);

    client.assert_matches_cold(label, inc, &cold, clusters);

    let inc_clusters = inc.all_clusters_str();
    let cold_clusters = cold.all_clusters_str();
    assert_eq!(
        inc_clusters.len(),
        cold_clusters.len(),
        "{}: cluster count mismatch",
        label
    );
    for (id, cold_val) in &cold_clusters {
        let inc_val = inc_clusters.get(id).unwrap_or_else(|| {
            panic!("{}: missing cluster {} in incremental processor", label, id)
        });
        assert_eq!(
            inc_val, cold_val,
            "{}: cluster {} diverged from fresh cold build",
            label, id
        );
    }

    let inc_bib = inc.get_bibliography();
    let cold_bib = cold.get_bibliography();
    assert_eq!(
        inc_bib.len(),
        cold_bib.len(),
        "{}: bibliography length mismatch",
        label
    );
    for (idx, (i_entry, c_entry)) in inc_bib.iter().zip(cold_bib.iter()).enumerate() {
        assert_eq!(
            i_entry.id, c_entry.id,
            "{}: bibliography entry {} id/order diverged",
            label, idx
        );
        assert_eq!(
            i_entry.value, c_entry.value,
            "{}: bibliography entry {} diverged from fresh cold build",
            label, c_entry.id
        );
    }

    assert_eq!(
        inc.get_bibliography_meta().map(|m| m.max_offset),
        cold.get_bibliography_meta().map(|m| m.max_offset),
        "{}: bibliography max_offset diverged",
        label
    );
}

fn initial_clusters(is_note: bool) -> Vec<DocClusterSpec> {
    let note = |n: u32| if is_note { Some(n) } else { None };
    vec![
        DocClusterSpec {
            id: "c1".into(),
            cites: vec![Cite::basic("smith-a-2020-1"), Cite::basic("smith-a-2020-2")],
            note_num: note(1),
        },
        // Immediate repeat -> ibid in note styles
        DocClusterSpec {
            id: "c2".into(),
            cites: vec![Cite::basic("smith-a-2020-1")],
            note_num: note(2),
        },
        // Immediate repeat with locator -> ibid-with-locator
        DocClusterSpec {
            id: "c3".into(),
            cites: vec![cite_with_page("smith-a-2020-1", "42")],
            note_num: note(3),
        },
        DocClusterSpec {
            id: "c4".into(),
            cites: vec![
                Cite::basic("smith-a-2021"),
                Cite::basic("smith-b-2020"),
                Cite::basic("garcia-2019"),
            ],
            note_num: note(4),
        },
        DocClusterSpec {
            id: "c5".into(),
            cites: vec![Cite::basic("smith-etal-1"), Cite::basic("smith-etal-2")],
            note_num: note(5),
        },
        // Subsequent / near-note back-reference
        DocClusterSpec {
            id: "c6".into(),
            cites: vec![cite_with_page("smith-a-2020-2", "19")],
            note_num: note(6),
        },
        DocClusterSpec {
            id: "c7".into(),
            cites: vec![Cite::basic("zimmer-2018"), Cite::basic("anon-2021")],
            note_num: note(7),
        },
        // Far-note back-reference (distance > 3 from note 1)
        DocClusterSpec {
            id: "c8".into(),
            cites: vec![cite_with_page("smith-a-2020-1", "88")],
            note_num: note(8),
        },
    ]
}

fn sync_order(p: &mut Processor, clusters: &[DocClusterSpec]) {
    let order: Vec<ClusterPosition> = clusters
        .iter()
        .map(|spec| {
            let cid = p.cluster_id(&spec.id);
            match spec.note_num {
                Some(n) => ClusterPosition::note(cid, n),
                None => ClusterPosition::in_text(cid),
            }
        })
        .collect();
    p.set_cluster_order(&order).unwrap();
}

/// Runs the full 6-step incremental-edit lifecycle against a fresh cold build at every step.
fn verify_incremental_lifecycle(
    archetype: &str,
    style_xml: &str,
    is_note: bool,
    format: SupportedFormat,
) {
    let mut refs = corpus_refs();
    let mut clusters = initial_clusters(is_note);

    let (mut inc, mut client) = build_with_client(style_xml, format, &refs, &clusters);
    assert_matches_cold(
        &format!("{archetype} [{format:?}] initial"),
        style_xml,
        format,
        &inc,
        &client,
        &refs,
        &clusters,
    );

    // Step 1: Locator edit on existing cluster
    clusters[5].cites = vec![cite_with_page("smith-a-2020-2", "101-105")];
    let cid = inc.cluster_id(&clusters[5].id);
    inc.insert_cluster(Cluster::new(cid, clusters[5].cites.clone(), None));
    client.apply(inc.batched_updates());
    assert_matches_cold(
        &format!("{archetype} [{format:?}] step1-locator"),
        style_xml,
        format,
        &inc,
        &client,
        &refs,
        &clusters,
    );

    // Step 2: Insert a new cluster reusing an existing reference (shifts ibid/near-note/frnn)
    let inserted = DocClusterSpec {
        id: "c_ins".into(),
        cites: vec![cite_with_page("garcia-2019", "7")],
        note_num: if is_note { Some(2) } else { None },
    };
    clusters.insert(1, inserted.clone());
    if is_note {
        for (idx, c) in clusters.iter_mut().enumerate() {
            c.note_num = Some((idx + 1) as u32);
        }
    }
    let cid_ins = inc.cluster_id(&inserted.id);
    inc.insert_cluster(Cluster::new(cid_ins, inserted.cites, None));
    sync_order(&mut inc, &clusters);
    client.apply(inc.batched_updates());
    assert_matches_cold(
        &format!("{archetype} [{format:?}] step2-insert-cluster"),
        style_xml,
        format,
        &inc,
        &client,
        &refs,
        &clusters,
    );

    // Step 3: Add a brand-new colliding reference (3rd Alice Smith 2020 -> new suffix/SAS/disamb)
    let colliding = make_ref(
        "smith-a-2020-3",
        vec![person("Smith", "Alice")],
        2020,
        "Aardvark Early Paper",
        "Aardvark",
        "Journal Z",
    );
    refs.push(colliding.clone());
    inc.insert_reference(colliding);
    let c_new = DocClusterSpec {
        id: "c_new".into(),
        cites: vec![Cite::basic("smith-a-2020-3")],
        note_num: if is_note {
            Some((clusters.len() + 1) as u32)
        } else {
            None
        },
    };
    clusters.push(c_new.clone());
    let cid_new = inc.cluster_id(&c_new.id);
    inc.insert_cluster(Cluster::new(cid_new, c_new.cites, None));
    sync_order(&mut inc, &clusters);
    client.apply(inc.batched_updates());
    assert_matches_cold(
        &format!("{archetype} [{format:?}] step3-add-colliding-ref"),
        style_xml,
        format,
        &inc,
        &client,
        &refs,
        &clusters,
    );

    // Step 4: Edit title of existing reference (updates short title & bibliography)
    let mut edited_title = refs[1].clone();
    edited_title
        .ordinary
        .insert(Variable::Title, "Revised Beta Cohort Study".into());
    edited_title
        .ordinary
        .insert(Variable::TitleShort, "Revised Beta".into());
    refs[1] = edited_title.clone();
    inc.insert_reference(edited_title);
    client.apply(inc.batched_updates());
    assert_matches_cold(
        &format!("{archetype} [{format:?}] step4-edit-title"),
        style_xml,
        format,
        &inc,
        &client,
        &refs,
        &clusters,
    );

    // Step 5: Edit author of middle entry in Smith SAS chain (breaks SAS & reorders bibliography!)
    let mut edited_author = refs[1].clone();
    edited_author
        .name
        .insert(NameVariable::Author, vec![person("Patel", "Priya")]);
    refs[1] = edited_author.clone();
    inc.insert_reference(edited_author);
    client.apply(inc.batched_updates());
    assert_matches_cold(
        &format!("{archetype} [{format:?}] step5-edit-author-break-sas"),
        style_xml,
        format,
        &inc,
        &client,
        &refs,
        &clusters,
    );

    // Step 6: Remove a cluster in the middle (re-computes ibid/frnn/first-cite/citation-number)
    let removed = clusters.remove(2);
    if is_note {
        for (idx, c) in clusters.iter_mut().enumerate() {
            c.note_num = Some((idx + 1) as u32);
        }
    }
    let removed_cid = inc.cluster_id(&removed.id);
    inc.remove_cluster_str(&removed.id);
    client.remove_cluster(removed_cid);
    sync_order(&mut inc, &clusters);
    client.apply(inc.batched_updates());
    assert_matches_cold(
        &format!("{archetype} [{format:?}] step6-remove-cluster"),
        style_xml,
        format,
        &inc,
        &client,
        &refs,
        &clusters,
    );
}

// ---------------------------------------------------------------------------
// Per-archetype semantic & incremental regression tests
// ---------------------------------------------------------------------------

#[test]
fn archetype_author_date_disambiguation_and_incremental() {
    let refs = corpus_refs();
    let clusters = initial_clusters(false);
    let p = build_cold(STYLE_AUTHOR_DATE, SupportedFormat::Plain, &refs, &clusters);

    // Year-suffix collapsing on Alice Smith 2020a, b
    let c1 = p.get_cluster_str("c1").unwrap();
    assert!(
        c1.contains("2020a") && c1.contains("b"),
        "expected collapsed year suffixes in c1, got: {}",
        c1
    );
    // Givenname disambiguation between Alice Smith and Benjamin Smith
    let c4 = p.get_cluster_str("c4").unwrap();
    assert!(
        c4.contains("B. Smith") || c4.contains("Benjamin Smith"),
        "expected givenname disambiguation in c4, got: {}",
        c4
    );
    // Et-al add-names disambiguation on Smith, Jones vs Smith, Miller
    let c5 = p.get_cluster_str("c5").unwrap();
    assert!(
        c5.contains("Jones") && c5.contains("Miller"),
        "expected add-names disambiguation in c5, got: {}",
        c5
    );

    for fmt in [SupportedFormat::Html, SupportedFormat::Rtf, SupportedFormat::Plain] {
        verify_incremental_lifecycle("author-date", STYLE_AUTHOR_DATE, false, fmt);
    }
}

#[test]
fn archetype_author_date_sas_by_cite_and_incremental() {
    let refs = corpus_refs();
    let clusters = initial_clusters(false);
    let p = build_cold(STYLE_AUTHOR_DATE_SAS, SupportedFormat::Plain, &refs, &clusters);

    let bib = p.get_bibliography();
    let sas_count = bib.iter().filter(|e| e.value.contains("———")).count();
    assert!(
        sas_count >= 2,
        "expected at least 2 subsequent-author-substitute entries for 3 Alice Smith works, got {}: {:?}",
        sas_count,
        bib.iter().map(|e| (&e.id, &e.value)).collect::<Vec<_>>()
    );

    for fmt in [SupportedFormat::Html, SupportedFormat::Rtf, SupportedFormat::Plain] {
        verify_incremental_lifecycle("author-date-sas", STYLE_AUTHOR_DATE_SAS, false, fmt);
    }
}

#[test]
fn archetype_note_ibid_disambiguate_sas_and_chapter_reset() {
    let refs = corpus_refs();
    let clusters = initial_clusters(true);
    let p = build_cold(STYLE_NOTE_IBID_SAS, SupportedFormat::Plain, &refs, &clusters);

    // c2 cites smith-a-2020-1 after multi-cite c1 -> subsequent, then c3 cites smith-a-2020-1 with page 42 -> Ibid., 42.
    let c3 = p.get_cluster_str("c3").unwrap();
    assert!(
        c3.contains("Ibid.") && c3.contains("42"),
        "expected Ibid. with locator in c3, got: {}",
        c3
    );
    // c6 is subsequent for smith-a-2020-2 (ambiguous with smith-a-2020-1 / smith-a-2021) -> disambiguate="true" adds short title
    let c6 = p.get_cluster_str("c6").unwrap();
    assert!(
        c6.contains("Beta"),
        "expected disambiguate=\"true\" short title in c6, got: {}",
        c6
    );
    // Bibliography mirrors `disambiguate="true"` and applies SAS
    let bib = p.get_bibliography();
    assert!(
        bib.iter().any(|e| e.value.contains("———")),
        "expected SAS in Chicago-like note bibliography"
    );

    // Non-monotonic chapter note reset via `Engine`: note 1 in chapter 2 must reset to `Position::First`
    let mut engine = Engine::new(STYLE_NOTE_IBID_SAS, Some("en-US"), false, None).unwrap();
    engine.set_output_format(OutputFormatKind::Plain);
    engine.update_items(refs.clone());
    let rebuilt = engine
        .rebuild_processor_state(
            vec![
                ClusterInput {
                    citation_id: Some("ch1_n1".into()),
                    citation_items: vec![CiteInput::new("garcia-2019")],
                    properties: ClusterProperties {
                        note_index: 1,
                        ..Default::default()
                    },
                },
                ClusterInput {
                    citation_id: Some("ch1_n2".into()),
                    citation_items: vec![CiteInput::new("garcia-2019")],
                    properties: ClusterProperties {
                        note_index: 2,
                        ..Default::default()
                    },
                },
                // Chapter 2 resets note numbering back to 1
                ClusterInput {
                    citation_id: Some("ch2_n1".into()),
                    citation_items: vec![CiteInput::new("garcia-2019")],
                    properties: ClusterProperties {
                        note_index: 1,
                        ..Default::default()
                    },
                },
            ],
            None,
        )
        .unwrap();
    assert_eq!(
        rebuilt[1].2, "Ibid.",
        "second note in ch1 should be Ibid., got: {}",
        rebuilt[1].2
    );
    assert!(
        rebuilt[2].2.contains("Observational Synthesis"),
        "chapter note reset should render full first-position citation again, got: {}",
        rebuilt[2].2
    );

    for fmt in [SupportedFormat::Html, SupportedFormat::Rtf, SupportedFormat::Plain] {
        verify_incremental_lifecycle("note-ibid-sas", STYLE_NOTE_IBID_SAS, true, fmt);
    }
}

#[test]
fn archetype_legal_frnn_near_note_and_incremental() {
    let refs = corpus_refs();
    let clusters = initial_clusters(true);
    let p = build_cold(STYLE_LEGAL_FRNN, SupportedFormat::Plain, &refs, &clusters);

    // c8 references smith-a-2020-1 first cited in note 1 -> "(n 1)" + far-note short title
    let c8 = p.get_cluster_str("c8").unwrap();
    assert!(
        c8.contains("(n 1)") && c8.contains("Alpha") && c8.contains("88"),
        "expected FRNN (n 1) and short title in far-note c8, got: {}",
        c8
    );
    // c3 is immediately after c2 (same ref) with locator -> Ibid. 42.
    let c3 = p.get_cluster_str("c3").unwrap();
    assert!(
        c3.to_lowercase().contains("ibid") && c3.contains("42"),
        "expected ibid + locator in c3, got: {}",
        c3
    );

    for fmt in [SupportedFormat::Html, SupportedFormat::Rtf, SupportedFormat::Plain] {
        verify_incremental_lifecycle("legal-frnn", STYLE_LEGAL_FRNN, true, fmt);
    }
}

#[test]
fn archetype_author_title_mla_and_incremental() {
    let refs = corpus_refs();
    let clusters = initial_clusters(false);
    let p = build_cold(STYLE_AUTHOR_TITLE_MLA, SupportedFormat::Plain, &refs, &clusters);

    // MLA has no year in citations: Alice Smith's 3 works must disambiguate with short titles
    let c1 = p.get_cluster_str("c1").unwrap();
    assert!(
        c1.contains("Alpha") && c1.contains("Beta"),
        "expected MLA disambiguate=\"true\" short titles in c1, got: {}",
        c1
    );
    // Bibliography applies "---" SAS across Alice Smith's 3 entries
    let bib = p.get_bibliography();
    assert!(
        bib.iter().filter(|e| e.value.starts_with("---")).count() >= 2,
        "expected --- SAS in MLA bibliography"
    );

    for fmt in [SupportedFormat::Html, SupportedFormat::Rtf, SupportedFormat::Plain] {
        verify_incremental_lifecycle("author-title-mla", STYLE_AUTHOR_TITLE_MLA, false, fmt);
    }
}

#[test]
fn archetype_numeric_appearance_collapse_and_incremental() {
    let refs = corpus_refs();
    let clusters = initial_clusters(false);
    let p = build_cold(
        STYLE_NUMERIC_APPEARANCE,
        SupportedFormat::Plain,
        &refs,
        &clusters,
    );

    // c4 cites 3 newly appearing refs (numbers 3, 4, 5) -> collapses to "(3–5)"
    let c4 = p.get_cluster_str("c4").unwrap();
    assert_eq!(c4.as_str(), "(3–5)", "expected numeric range collapse in c4");

    for fmt in [SupportedFormat::Html, SupportedFormat::Rtf, SupportedFormat::Plain] {
        verify_incremental_lifecycle(
            "numeric-appearance",
            STYLE_NUMERIC_APPEARANCE,
            false,
            fmt,
        );
    }
}

#[test]
fn archetype_numeric_sfa_alpha_and_incremental() {
    let refs = corpus_refs();
    let clusters = initial_clusters(false);
    let p = build_cold(
        STYLE_NUMERIC_SFA_ALPHA,
        SupportedFormat::Html,
        &refs,
        &clusters,
    );

    let bib = p.get_bibliography();
    assert!(
        bib[0].value.contains("csl-left-margin") && bib[0].value.contains("csl-right-inline"),
        "expected second-field-align divs in HTML bibliography, got: {}",
        bib[0].value
    );
    assert!(
        p.get_bibliography_meta().unwrap().max_offset >= 3,
        "expected non-zero max_offset for [N] left margin"
    );

    for fmt in [SupportedFormat::Html, SupportedFormat::Rtf, SupportedFormat::Plain] {
        verify_incremental_lifecycle("numeric-sfa-alpha", STYLE_NUMERIC_SFA_ALPHA, false, fmt);
    }
}

#[test]
fn archetype_alpha_citation_label_and_incremental() {
    let refs = corpus_refs();
    let clusters = initial_clusters(false);
    let p = build_cold(STYLE_ALPHA_LABEL, SupportedFormat::Plain, &refs, &clusters);

    let c1 = p.get_cluster_str("c1").unwrap();
    assert!(
        c1.contains("Smit20a") && c1.contains("Smit20b"),
        "expected alphanumeric trigraph labels with year suffixes in c1, got: {}",
        c1
    );

    for fmt in [SupportedFormat::Html, SupportedFormat::Rtf, SupportedFormat::Plain] {
        verify_incremental_lifecycle("alpha-label", STYLE_ALPHA_LABEL, false, fmt);
    }
}

#[test]
fn archetype_sas_rules_matrix_and_incremental() {
    // Exercise all 4 SAS rules + empty SAS + consecutive non-name (<substitute>) entries
    let mut refs = vec![
        make_ref(
            "m1",
            vec![person("Author", "Alice"), person("Coauthor", "Bob")],
            2019,
            "First Shared Work",
            "First",
            "J",
        ),
        make_ref(
            "m2",
            vec![person("Author", "Alice"), person("Coauthor", "Bob")],
            2020,
            "Second Shared Work",
            "Second",
            "J",
        ),
        make_ref(
            "m3",
            vec![person("Author", "Alice"), person("Different", "Cara")],
            2021,
            "Partial Match Work",
            "Partial",
            "J",
        ),
        // Two consecutive anonymous entries with the same substituted title -> tests IR::Substitute SAS
        make_ref("sub1", vec![], 2020, "Zebra Report", "Zebra", "J"),
        make_ref("sub2", vec![], 2021, "Zebra Report", "Zebra", "J"),
        make_ref("sub3", vec![], 2022, "Zebra Report", "Zebra", "J"),
    ];
    let clusters: Vec<DocClusterSpec> = refs
        .iter()
        .enumerate()
        .map(|(i, r)| DocClusterSpec {
            id: format!("k{i}"),
            cites: vec![Cite::basic(&r.id)],
            note_num: None,
        })
        .collect();

    for (sas, rule) in [
        ("———", "complete-all"),
        ("———", "complete-each"),
        ("———", "partial-each"),
        ("———", "partial-first"),
        ("", "complete-all"),
    ] {
        let style = style_sas_with_rule(sas, rule);
        let (mut inc, mut client) = build_with_client(&style, SupportedFormat::Html, &refs, &clusters);
        let bib = inc.get_bibliography();

        // Check expected SAS semantics
        let m2 = bib.iter().find(|e| e.id == Atom::from("m2")).unwrap();
        let m3 = bib.iter().find(|e| e.id == Atom::from("m3")).unwrap();
        let sub3 = bib.iter().find(|e| e.id == Atom::from("sub3")).unwrap();
        match rule {
            "complete-all" if !sas.is_empty() => {
                assert!(m2.value.contains("———"), "complete-all m2: {}", m2.value);
                assert!(!m3.value.contains("———"), "complete-all m3 should not sub: {}", m3.value);
                assert!(sub3.value.contains("———"), "complete-all 3rd substitute sub3: {}", sub3.value);
            }
            "complete-each" => {
                assert_eq!(m2.value.matches("———").count(), 2, "complete-each m2: {}", m2.value);
                assert!(!m3.value.contains("———"), "complete-each m3: {}", m3.value);
            }
            "partial-each" | "partial-first" => {
                assert!(
                    m3.value.contains("———") && m3.value.contains("Different"),
                    "{} m3: {}",
                    rule,
                    m3.value
                );
            }
            "complete-all" => {
                assert!(!m2.value.contains("Author"), "empty SAS should strip author in m2: {}", m2.value);
            }
            _ => unreachable!(),
        }

        // Now incrementally break the chain by changing m2's author, then restore it
        let orig_m2 = refs[1].clone();
        let mut mod_m2 = orig_m2.clone();
        mod_m2
            .name
            .insert(NameVariable::Author, vec![person("Middle", "Mina")]);
        refs[1] = mod_m2.clone();
        inc.insert_reference(mod_m2);
        client.apply(inc.batched_updates());
        assert_matches_cold(
            &format!("sas-{rule}-({sas})-break"),
            &style,
            SupportedFormat::Html,
            &inc,
            &client,
            &refs,
            &clusters,
        );

        refs[1] = orig_m2.clone();
        inc.insert_reference(orig_m2);
        client.apply(inc.batched_updates());
        assert_matches_cold(
            &format!("sas-{rule}-({sas})-restore"),
            &style,
            SupportedFormat::Html,
            &inc,
            &client,
            &refs,
            &clusters,
        );
    }
}

#[test]
fn archetype_non_english_locales_german_and_french() {
    let refs = vec![
        make_ref(
            "de1",
            vec![
                person("Müller", "Anna"),
                person("Böhm", "Karl"),
                person("Über", "Lukas"),
            ],
            2021,
            "Studie eins",
            "Studie 1",
            "Zeitschrift",
        ),
        make_ref(
            "de2",
            vec![person("Mueller", "Bernd"), person("Schäfer", "Eva")],
            2022,
            "Studie zwei",
            "Studie 2",
            "Zeitschrift",
        ),
    ];
    let clusters = vec![
        DocClusterSpec {
            id: "n1".into(),
            cites: vec![Cite::basic("de1")],
            note_num: Some(1),
        },
        DocClusterSpec {
            id: "n2".into(),
            cites: vec![cite_with_page("de1", "15")],
            note_num: Some(2),
        },
        DocClusterSpec {
            id: "n3".into(),
            cites: vec![Cite::basic("de2")],
            note_num: Some(3),
        },
    ];

    // German locale: "u. a.", "Ebd.", "S.", "und"
    let p_de = build_cold(STYLE_GERMAN_LOCALE, SupportedFormat::Plain, &refs, &clusters);
    let n1_de = p_de.get_cluster_str("n1").unwrap();
    let n2_de = p_de.get_cluster_str("n2").unwrap();
    let n3_de = p_de.get_cluster_str("n3").unwrap();
    assert!(
        n1_de.contains("u.\u{00a0}a.") || n1_de.contains("u. a."),
        "expected German et-al in n1: {}",
        n1_de
    );
    assert!(
        n2_de.contains("Ebd.") && n2_de.contains("S. 15"),
        "expected German ibid+page in n2: {}",
        n2_de
    );
    assert!(n3_de.contains("und"), "expected German 'und' in n3: {}", n3_de);

    // French locale: guillemets « ... » and "et" / "et al."
    let p_fr = build_cold(STYLE_FRENCH_LOCALE, SupportedFormat::Plain, &refs, &clusters);
    let n1_fr = p_fr.get_cluster_str("n1").unwrap();
    let n2_fr = p_fr.get_cluster_str("n2").unwrap();
    assert!(
        n1_fr.contains('«') && n1_fr.contains('»'),
        "expected French guillemets in n1: {}",
        n1_fr
    );
    assert!(
        n2_fr.contains("Ibid.") && n2_fr.contains("p."),
        "expected French ibid+locator in n2: {}",
        n2_fr
    );

    // Incremental equivalence for both non-English styles
    verify_incremental_lifecycle("german-locale", STYLE_GERMAN_LOCALE, true, SupportedFormat::Html);
    verify_incremental_lifecycle("french-locale", STYLE_FRENCH_LOCALE, true, SupportedFormat::Html);
}

#[test]
fn scale_parallel_threshold_multi_archetype_incremental_parity() {
    // 80 references across 40 clusters (> 32 Rayon pre-warm threshold in `Processor::compute_inner`
    // and `prewarm_bibliography`) to verify parallel pre-warming + SAS + disamb_group_flagged +
    // incremental edits match fresh cold builds across every major style archetype.
    let surnames = [
        "Smith", "Johnson", "Williams", "Brown", "Jones", "Garcia", "Miller", "Davis",
        "Rodriguez", "Martinez", "Wilson", "Anderson", "Taylor", "Thomas", "Moore", "Jackson",
    ];
    let givens = ["Alice", "Benjamin", "Claire", "Daniel", "Elena", "Frank", "Grace", "Henry"];

    let mut refs: Vec<Reference> = (0..80)
        .map(|i| {
            let s = surnames[i % surnames.len()];
            let g = givens[(i / 4) % givens.len()];
            let yr = 2018 + (i as u32 % 4);
            let mut authors = vec![person(s, g)];
            if i % 3 == 0 {
                authors.push(person(surnames[(i + 5) % surnames.len()], givens[(i + 2) % givens.len()]));
                authors.push(person(surnames[(i + 9) % surnames.len()], givens[(i + 4) % givens.len()]));
                authors.push(person(surnames[(i + 11) % surnames.len()], givens[(i + 6) % givens.len()]));
            }
            make_ref(
                &format!("r-{i:03}"),
                authors,
                yr,
                &format!("Large Cohort Evaluation {i}"),
                &format!("Eval {i}"),
                "Journal of Benchmarks",
            )
        })
        .collect();

    let archetypes: &[(&str, &str, bool)] = &[
        ("scale-author-date", STYLE_AUTHOR_DATE, false),
        ("scale-author-date-sas", STYLE_AUTHOR_DATE_SAS, false),
        ("scale-note-ibid-sas", STYLE_NOTE_IBID_SAS, true),
        ("scale-legal-frnn", STYLE_LEGAL_FRNN, true),
        ("scale-author-title-mla", STYLE_AUTHOR_TITLE_MLA, false),
        ("scale-numeric-sfa", STYLE_NUMERIC_SFA_ALPHA, false),
    ];

    for &(name, style_xml, is_note) in archetypes {
        let mut clusters: Vec<DocClusterSpec> = (0..40)
            .map(|c| DocClusterSpec {
                id: format!("cl-{c:02}"),
                cites: vec![
                    Cite::basic(&refs[c * 2].id),
                    Cite::basic(&refs[c * 2 + 1].id),
                ],
                note_num: if is_note { Some((c + 1) as u32) } else { None },
            })
            .collect();
        // Add 4 subsequent / ibid clusters
        for k in 0..4 {
            clusters.push(DocClusterSpec {
                id: format!("sub-{k}"),
                cites: vec![cite_with_page(&refs[k * 3].id, &format!("{}", 20 + k))],
                note_num: if is_note { Some((41 + k) as u32) } else { None },
            });
        }

        let (mut inc, mut client) =
            build_with_client(style_xml, SupportedFormat::Html, &refs, &clusters);
        assert_matches_cold(
            &format!("{name}-initial"),
            style_xml,
            SupportedFormat::Html,
            &inc,
            &client,
            &refs,
            &clusters,
        );

        // Warm locator edit
        clusters[10].cites[0] = cite_with_page(&refs[20].id, "55-60");
        let cid10 = inc.cluster_id(&clusters[10].id);
        inc.insert_cluster(Cluster::new(cid10, clusters[10].cites.clone(), None));
        client.apply(inc.batched_updates());
        assert_matches_cold(
            &format!("{name}-locator"),
            style_xml,
            SupportedFormat::Html,
            &inc,
            &client,
            &refs,
            &clusters,
        );

        // Warm title + author edit
        let saved = refs[20].clone();
        let mut modified = saved.clone();
        modified.ordinary.insert(Variable::Title, "Modified Study Title".into());
        modified.name.insert(NameVariable::Author, vec![person("Zeta", "Zoe")]);
        refs[20] = modified.clone();
        inc.insert_reference(modified);
        client.apply(inc.batched_updates());
        assert_matches_cold(
            &format!("{name}-ref-edit"),
            style_xml,
            SupportedFormat::Html,
            &inc,
            &client,
            &refs,
            &clusters,
        );

        // Restore ref for next archetype
        refs[20] = saved;
    }
}

#[test]
fn incremental_survives_repeated_edit_cycles() {
    // Perform 24 sequential warm edits across both author-date+SAS and note+ibid+SAS styles to
    // verify repeated `IrStore` revision cycles do not corrupt incremental `batched_updates()`
    // deltas or cached bibliography/cluster state.
    for &(name, style_xml, is_note) in &[
        ("sweep-author-date-sas", STYLE_AUTHOR_DATE_SAS, false),
        ("sweep-note-ibid-sas", STYLE_NOTE_IBID_SAS, true),
    ] {
        let mut refs = corpus_refs();
        let mut clusters = initial_clusters(is_note);
        let (mut inc, mut client) =
            build_with_client(style_xml, SupportedFormat::Html, &refs, &clusters);
        assert_matches_cold(
            &format!("{name}-init"),
            style_xml,
            SupportedFormat::Html,
            &inc,
            &client,
            &refs,
            &clusters,
        );

        for step in 1..=24usize {
            match step % 4 {
                1 => {
                    // Locator edit on an existing cluster
                    let idx = step % clusters.len();
                    let target_ref = clusters[idx].cites[0].ref_id.clone();
                    clusters[idx].cites[0] = cite_with_page(&target_ref, &format!("{}", 10 + step));
                    let cid = inc.cluster_id(&clusters[idx].id);
                    inc.insert_cluster(Cluster::new(cid, clusters[idx].cites.clone(), None));
                }
                2 => {
                    // Edit title of a reference
                    let r_idx = (step / 2) % refs.len();
                    refs[r_idx]
                        .ordinary
                        .insert(Variable::Title, format!("Sweep Title Iteration {step}").into());
                    refs[r_idx]
                        .ordinary
                        .insert(Variable::TitleShort, format!("Sweep {step}").into());
                    inc.insert_reference(refs[r_idx].clone());
                }
                3 => {
                    // Toggle author on smith-a-2020-2 to repeatedly break & reform SAS chains
                    let new_author = if (step / 4) % 2 == 0 {
                        person("Patel", "Priya")
                    } else {
                        person("Smith", "Alice")
                    };
                    refs[1]
                        .name
                        .insert(NameVariable::Author, vec![new_author]);
                    inc.insert_reference(refs[1].clone());
                }
                0 => {
                    // Insert or remove a temporary cluster (reorders notes / ibid positions)
                    if let Some(pos) = clusters.iter().position(|c| c.id == "c_sweep_tmp") {
                        let removed = clusters.remove(pos);
                        let cid = inc.cluster_id(&removed.id);
                        inc.remove_cluster_str(&removed.id);
                        client.remove_cluster(cid);
                    } else {
                        let tmp = DocClusterSpec {
                            id: "c_sweep_tmp".into(),
                            cites: vec![cite_with_page("smith-a-2020-1", &format!("s{step}"))],
                            note_num: if is_note { Some(2) } else { None },
                        };
                        clusters.insert(1, tmp.clone());
                        let cid = inc.cluster_id(&tmp.id);
                        inc.insert_cluster(Cluster::new(cid, tmp.cites, None));
                    }
                    if is_note {
                        for (i, c) in clusters.iter_mut().enumerate() {
                            c.note_num = Some((i + 1) as u32);
                        }
                    }
                    sync_order(&mut inc, &clusters);
                }
                _ => unreachable!(),
            }

            client.apply(inc.batched_updates());
            assert_matches_cold(
                &format!("{name}-step-{step}"),
                style_xml,
                SupportedFormat::Html,
                &inc,
                &client,
                &refs,
                &clusters,
            );
        }
    }
}

#[test]
fn warm_bulk_warm_style_format_and_extend_references_parity() {
    // Exercises warm -> bulk -> warm cycles above the Rayon >= 32 parallel pre-warm threshold for:
    // 1. `set_output_format` (Html -> Rtf -> Plain -> Html)
    // 2. `set_style_text` (Author-Date -> Author-Date+SAS -> Numeric+SFA -> Author-Date)
    // 3. `extend_references` (>= 32 new refs added in one batch)
    let surnames = [
        "Smith", "Johnson", "Williams", "Brown", "Jones", "Garcia", "Miller", "Davis",
        "Rodriguez", "Martinez", "Wilson", "Anderson",
    ];
    let givens = ["Alice", "Benjamin", "Claire", "Daniel", "Elena", "Frank"];

    let make_batch = |start: usize, count: usize| -> Vec<Reference> {
        (start..start + count)
            .map(|i| {
                let s = surnames[i % surnames.len()];
                let g = givens[(i / 3) % givens.len()];
                let yr = 2019 + (i as u32 % 4);
                let mut authors = vec![person(s, g)];
                if i % 4 == 0 {
                    authors.push(person(surnames[(i + 3) % surnames.len()], givens[(i + 1) % givens.len()]));
                    authors.push(person(surnames[(i + 7) % surnames.len()], givens[(i + 2) % givens.len()]));
                }
                make_ref(
                    &format!("wbw-{i:03}"),
                    authors,
                    yr,
                    &format!("Warm Bulk Warm Study {i}"),
                    &format!("WBW {i}"),
                    "Journal of Parallel Parity",
                )
            })
            .collect()
    };

    let mut refs = make_batch(0, 40);
    let mut clusters: Vec<DocClusterSpec> = (0..36)
        .map(|c| DocClusterSpec {
            id: format!("wbw-c-{c:02}"),
            cites: vec![Cite::basic(&refs[c].id)],
            note_num: None,
        })
        .collect();

    let mut current_style = STYLE_AUTHOR_DATE;
    let mut current_format = SupportedFormat::Html;
    let (mut inc, mut client) = build_with_client(current_style, current_format, &refs, &clusters);
    assert_matches_cold(
        "wbw-initial",
        current_style,
        current_format,
        &inc,
        &client,
        &refs,
        &clusters,
    );

    // Warm edit before bulk operations
    clusters[4].cites[0] = cite_with_page(&refs[4].id, "12-15");
    let cid4 = inc.cluster_id(&clusters[4].id);
    inc.insert_cluster(Cluster::new(cid4, clusters[4].cites.clone(), None));
    client.apply(inc.batched_updates());
    assert_matches_cold(
        "wbw-warm-before-format",
        current_style,
        current_format,
        &inc,
        &client,
        &refs,
        &clusters,
    );

    // Bulk op 1: `set_output_format` across Html -> Rtf -> Plain -> Html (triggers mark_bulk_dirty)
    for fmt in [SupportedFormat::Rtf, SupportedFormat::Plain, SupportedFormat::Html] {
        current_format = fmt;
        inc.set_output_format(fmt, FormatOptions::default());
        client.apply(inc.batched_updates());
        assert_matches_cold(
            &format!("wbw-set-output-format-{fmt:?}"),
            current_style,
            current_format,
            &inc,
            &client,
            &refs,
            &clusters,
        );
    }

    // Warm edit after `set_output_format`
    refs[5]
        .ordinary
        .insert(Variable::Title, "Post-Format Edited Title".into());
    inc.insert_reference(refs[5].clone());
    client.apply(inc.batched_updates());
    assert_matches_cold(
        "wbw-warm-after-format",
        current_style,
        current_format,
        &inc,
        &client,
        &refs,
        &clusters,
    );

    // Bulk op 2: `set_style_text` across multiple archetypes (triggers mark_bulk_dirty)
    for &(label, style_xml) in &[
        ("author-date-sas", STYLE_AUTHOR_DATE_SAS),
        ("numeric-sfa-alpha", STYLE_NUMERIC_SFA_ALPHA),
        ("author-date", STYLE_AUTHOR_DATE),
    ] {
        current_style = style_xml;
        inc.set_style_text(style_xml).unwrap();
        client.apply(inc.batched_updates());
        assert_matches_cold(
            &format!("wbw-set-style-{label}"),
            current_style,
            current_format,
            &inc,
            &client,
            &refs,
            &clusters,
        );
    }

    // Warm edit after `set_style_text`
    clusters[8].cites[0] = cite_with_page(&refs[8].id, "77");
    let cid8 = inc.cluster_id(&clusters[8].id);
    inc.insert_cluster(Cluster::new(cid8, clusters[8].cites.clone(), None));
    client.apply(inc.batched_updates());
    assert_matches_cold(
        "wbw-warm-after-style",
        current_style,
        current_format,
        &inc,
        &client,
        &refs,
        &clusters,
    );

    // Bulk op 3: `extend_references` with 36 new references (>= 32 threshold -> mark_bulk_dirty)
    let extra_refs = make_batch(40, 36);
    refs.extend(extra_refs.clone());
    inc.extend_references(extra_refs.clone());
    for (idx, r) in extra_refs.iter().enumerate() {
        let spec = DocClusterSpec {
            id: format!("wbw-ext-{idx:02}"),
            cites: vec![Cite::basic(&r.id)],
            note_num: None,
        };
        let cid = inc.cluster_id(&spec.id);
        inc.insert_cluster(Cluster::new(cid, spec.cites.clone(), None));
        clusters.push(spec);
    }
    sync_order(&mut inc, &clusters);
    client.apply(inc.batched_updates());
    assert_matches_cold(
        "wbw-extend-references-36",
        current_style,
        current_format,
        &inc,
        &client,
        &refs,
        &clusters,
    );

    // Final warm edit after bulk `extend_references`
    let mut edited = refs[42].clone();
    edited
        .name
        .insert(NameVariable::Author, vec![person("Smith", "Alice")]);
    edited.ordinary.insert(Variable::Title, "Aardvark Colliding Title".into());
    refs[42] = edited.clone();
    inc.insert_reference(edited);
    client.apply(inc.batched_updates());
    assert_matches_cold(
        "wbw-warm-after-extend",
        current_style,
        current_format,
        &inc,
        &client,
        &refs,
        &clusters,
    );
}

#[test]
fn concurrent_and_incremental_flat_store_matches_cold_oracle() {
    let surnames = ["Smith", "Brown", "Jones", "Garcia", "Miller"];
    let givens = ["Alice", "Benjamin", "Claire", "Daniel", "Elena"];

    for &(arch_name, style_xml, is_note) in &[
        ("apa", STYLE_AUTHOR_DATE, false),
        ("vancouver", STYLE_NUMERIC_APPEARANCE, false),
        ("chicago-ibid", STYLE_NOTE_IBID_SAS, true),
    ] {
        let mut refs = corpus_refs();
        for i in refs.len()..25 {
            let s = surnames[i % surnames.len()];
            let g = givens[(i / 2) % givens.len()];
            let yr = 2020 + (i as u32 % 4);
            let mut authors = vec![person(s, g)];
            if i % 3 == 0 {
                authors.push(person(
                    surnames[(i + 1) % surnames.len()],
                    givens[(i + 2) % givens.len()],
                ));
            }
            refs.push(make_ref(
                &format!("flat-ref-{i:02}"),
                authors,
                yr,
                &format!("Flat Store Corpus Paper {i}"),
                &format!("Flat {i}"),
                "Journal of Incremental Parity",
            ));
        }

        let mut clusters: Vec<DocClusterSpec> = Vec::with_capacity(30);
        for c in 0..30usize {
            let note_num = if is_note { Some((c + 1) as u32) } else { None };
            let cites = match c % 5 {
                0 => vec![
                    Cite::basic(&refs[c % refs.len()].id),
                    Cite::basic(&refs[(c + 1) % refs.len()].id),
                ],
                1 => {
                    // Immediate repeat on previous primary ref to exercise ibid / back-ref
                    let prev_idx = (c - 1) % refs.len();
                    vec![cite_with_page(&refs[prev_idx].id, &format!("{}", 20 + c))]
                }
                2 => {
                    let prev_idx = (c - 2) % refs.len();
                    vec![Cite::basic(&refs[prev_idx].id)]
                }
                _ => vec![Cite::basic(&refs[c % refs.len()].id)],
            };
            clusters.push(DocClusterSpec {
                id: format!("flat-c-{c:02}"),
                cites,
                note_num,
            });
        }

        let mut cold_shared_proc = Processor::new(InitOptions {
            style: style_xml,
            format: SupportedFormat::Html,
            ..Default::default()
        })
        .unwrap();
        cold_shared_proc.reset_references(refs.clone());
        for spec in &clusters {
            let cid = cold_shared_proc.cluster_id(&spec.id);
            cold_shared_proc.insert_cluster(Cluster::new(cid, spec.cites.clone(), None));
        }
        sync_order(&mut cold_shared_proc, &clusters);

        // Concurrent cold reads from 4 OS threads on a shared Arc<Processor>
        let shared = Arc::new(cold_shared_proc);
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let p = Arc::clone(&shared);
                let specs = clusters.clone();
                std::thread::spawn(move || {
                    let all_map = p.all_clusters();
                    assert_eq!(all_map.len(), specs.len());
                    let mut by_str: Vec<(String, String)> = p
                        .all_clusters_str()
                        .into_iter()
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect();
                    by_str.sort_by(|a, b| a.0.cmp(&b.0));

                    let mut per_id = Vec::with_capacity(specs.len());
                    for spec in &specs {
                        let cid = p.cluster_id(&spec.id);
                        let got = p.get_cluster(cid).unwrap().to_string();
                        assert_eq!(all_map.get(&cid).map(|s| s.as_str()), Some(got.as_str()));
                        per_id.push((spec.id.clone(), got));
                    }

                    let bib: Vec<(String, String)> = p
                        .get_bibliography()
                        .into_iter()
                        .map(|e| (e.id.to_string(), e.value.to_string()))
                        .collect();

                    (by_str, per_id, bib)
                })
            })
            .collect();

        let thread_results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let cold_oracle = build_cold(style_xml, SupportedFormat::Html, &refs, &clusters);
        let mut expected_str: Vec<(String, String)> = cold_oracle
            .all_clusters_str()
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        expected_str.sort_by(|a, b| a.0.cmp(&b.0));
        let expected_bib: Vec<(String, String)> = cold_oracle
            .get_bibliography()
            .into_iter()
            .map(|e| (e.id.to_string(), e.value.to_string()))
            .collect();

        for (tid, (by_str, per_id, bib)) in thread_results.iter().enumerate() {
            assert_eq!(
                by_str, &expected_str,
                "{arch_name}: concurrent thread {tid} all_clusters_str mismatch"
            );
            assert_eq!(
                bib, &expected_bib,
                "{arch_name}: concurrent thread {tid} bibliography mismatch"
            );
            for (cid_str, val) in per_id {
                assert_eq!(
                    val.as_str(),
                    cold_oracle.get_cluster_str(cid_str).unwrap().as_str(),
                    "{arch_name}: concurrent thread {tid} get_cluster({cid_str}) mismatch"
                );
            }
        }

        let mut inc = Arc::try_unwrap(shared)
            .ok()
            .expect("all concurrent Arc<Processor> handles dropped");
        let mut client = ClientRenderState::default();
        client.apply(inc.batched_updates());
        assert_matches_cold(
            &format!("{arch_name}-post-concurrent"),
            style_xml,
            SupportedFormat::Html,
            &inc,
            &client,
            &refs,
            &clusters,
        );

        // Step 1: Warm single-citation locator/cluster edit
        clusters[14].cites = vec![cite_with_page(&refs[14].id, "215-218")];
        let cid14 = inc.cluster_id(&clusters[14].id);
        inc.insert_cluster(Cluster::new(cid14, clusters[14].cites.clone(), None));
        client.apply(inc.batched_updates());
        assert_eq!(inc.all_clusters().len(), clusters.len());
        assert_matches_cold(
            &format!("{arch_name}-step1-warm-locator"),
            style_xml,
            SupportedFormat::Html,
            &inc,
            &client,
            &refs,
            &clusters,
        );

        // Step 2: Non-author reference metadata edit (title + short title + journal)
        refs[12]
            .ordinary
            .insert(Variable::Title, "Revised Non-Author Metadata Title".into());
        refs[12]
            .ordinary
            .insert(Variable::TitleShort, "Revised Meta".into());
        refs[12]
            .ordinary
            .insert(Variable::ContainerTitle, "Updated Metadata Journal".into());
        inc.insert_reference(refs[12].clone());
        client.apply(inc.batched_updates());
        assert_eq!(inc.all_clusters().len(), clusters.len());
        assert_matches_cold(
            &format!("{arch_name}-step2-nonauthor-ref"),
            style_xml,
            SupportedFormat::Html,
            &inc,
            &client,
            &refs,
            &clusters,
        );

        // Step 3: Disambiguating author/year reference edit
        refs[10]
            .name
            .insert(NameVariable::Author, vec![person("Smith", "Zoe")]);
        refs[10]
            .date
            .insert(DateVariable::Issued, DateOrRange::from_str("2020-05-15").unwrap());
        inc.insert_reference(refs[10].clone());
        client.apply(inc.batched_updates());
        assert_eq!(inc.all_clusters().len(), clusters.len());
        assert_matches_cold(
            &format!("{arch_name}-step3-disamb-author-year"),
            style_xml,
            SupportedFormat::Html,
            &inc,
            &client,
            &refs,
            &clusters,
        );

        // Step 4: Position-0 cluster insertion triggering full note/citation-number renumbering
        let pos0 = DocClusterSpec {
            id: "flat-c-pos0".into(),
            cites: vec![Cite::basic(&refs[21].id)],
            note_num: if is_note { Some(1) } else { None },
        };
        let pos0_cid = inc.cluster_id(&pos0.id);
        inc.insert_cluster(Cluster::new(pos0_cid, pos0.cites.clone(), None));
        clusters.insert(0, pos0);
        if is_note {
            for (idx, spec) in clusters.iter_mut().enumerate() {
                spec.note_num = Some((idx + 1) as u32);
            }
        }
        sync_order(&mut inc, &clusters);
        client.apply(inc.batched_updates());
        assert_eq!(inc.all_clusters().len(), clusters.len());
        assert_matches_cold(
            &format!("{arch_name}-step4-pos0-insert"),
            style_xml,
            SupportedFormat::Html,
            &inc,
            &client,
            &refs,
            &clusters,
        );

        // Step 5: Cluster deletion & cluster reordering
        let removed = clusters.remove(6);
        let removed_cid = inc.cluster_id(&removed.id);
        inc.remove_cluster(removed_cid);
        client.remove_cluster(removed_cid);
        clusters.swap(3, 18);
        if is_note {
            for (idx, spec) in clusters.iter_mut().enumerate() {
                spec.note_num = Some((idx + 1) as u32);
            }
        }
        sync_order(&mut inc, &clusters);
        client.apply(inc.batched_updates());
        assert_eq!(inc.all_clusters().len(), clusters.len());
        assert_matches_cold(
            &format!("{arch_name}-step5-delete-and-reorder"),
            style_xml,
            SupportedFormat::Html,
            &inc,
            &client,
            &refs,
            &clusters,
        );

        // Step 6: Non-mutating preview_citation_cluster and preview_reference calls
        let preview_replace_cid = inc.cluster_id(&clusters[2].id);
        let preview_rendered = inc
            .preview_citation_cluster(
                PreviewCluster::new(vec![cite_with_page(&refs[0].id, "99")], None),
                PreviewPosition::ReplaceCluster(preview_replace_cid),
                Some(SupportedFormat::Html),
            )
            .unwrap();
        assert!(!preview_rendered.is_empty());

        let mut mark_positions = Vec::with_capacity(clusters.len() + 1);
        for (idx, spec) in clusters.iter().enumerate() {
            if idx == 1 {
                mark_positions.push(ClusterPosition {
                    id: None,
                    note: if is_note { Some(2) } else { None },
                });
            }
            let cid = inc.cluster_id(&spec.id);
            let shifted_note = if is_note {
                Some((if idx >= 1 { idx + 2 } else { idx + 1 }) as u32)
            } else {
                None
            };
            mark_positions.push(ClusterPosition {
                id: Some(cid),
                note: shifted_note,
            });
        }
        let mark_zero_rendered = inc
            .preview_citation_cluster(
                PreviewCluster::new(
                    vec![cite_with_page(&refs[3].id, "77"), Cite::basic(&refs[18].id)],
                    None,
                ),
                PreviewPosition::MarkWithZero(&mark_positions),
                Some(SupportedFormat::Html),
            )
            .unwrap();
        assert!(!mark_zero_rendered.is_empty());

        let standalone_preview = make_ref(
            "temp-preview-ref",
            vec![person("Preview", "Author")],
            2025,
            "Ephemeral Preview Entry",
            "Ephemeral",
            "Journal Preview",
        );
        let preview_bib_html = inc.preview_reference(standalone_preview, Some(SupportedFormat::Html));
        assert!(preview_bib_html.contains("Ephemeral Preview Entry"));

        let post_preview_delta = inc.batched_updates();
        assert!(
            post_preview_delta.clusters.is_empty(),
            "{arch_name}: previews leaked cluster changes into batched_updates: {:?}",
            post_preview_delta.clusters
        );
        client.apply(post_preview_delta);
        assert_eq!(inc.all_clusters().len(), clusters.len());
        assert_matches_cold(
            &format!("{arch_name}-step6-post-preview"),
            style_xml,
            SupportedFormat::Html,
            &inc,
            &client,
            &refs,
            &clusters,
        );
    }
}

#[test]
fn warm_author_date_year_and_metadata_edits_match_cold_oracle() {
    let other_surnames = ["Brown", "Jones", "Miller", "Tanaka", "Muller"];
    let givens = [
        "Alice",
        "Aaron",
        "Beatrice",
        "Chidi",
        "S A",
        "Jean-Luc",
        "Fiona M.",
    ];

    for &(arch_name, style_xml) in &[
        ("apa-like", STYLE_AUTHOR_DATE),
        ("chicago-sas-like", STYLE_AUTHOR_DATE_SAS),
    ] {
        let mut refs: Vec<Reference> = Vec::with_capacity(30);
        // 20 colliding Smith works across 2020/2021 so bucket & matched_refs exceed 16 entries.
        for i in 0..20usize {
            let given = if i < 6 { "Alice" } else { givens[i % givens.len()] };
            let yr = if i < 3 || (i >= 10 && i < 14) {
                2020
            } else {
                2021
            };
            refs.push(make_ref(
                &format!("smith-{i:02}"),
                vec![person("Smith", given)],
                yr,
                &format!("Smith Study {i}"),
                &format!("Study {i}"),
                "Journal of Incremental Citations",
            ));
        }
        // Plus 10 distinct-surname entries.
        for j in 0..10usize {
            refs.push(make_ref(
                &format!("other-{j:02}"),
                vec![person(
                    other_surnames[j % other_surnames.len()],
                    givens[j % givens.len()],
                )],
                2015 + (j as u32 % 5),
                &format!("Other Study {j}"),
                &format!("Other {j}"),
                "Journal of Distinct Authors",
            ));
        }

        let mut clusters = vec![
            DocClusterSpec {
                id: "c-smith-multi".into(),
                cites: vec![
                    Cite::basic("smith-00"),
                    Cite::basic("smith-01"),
                    cite_with_page("smith-02", "12-15"),
                    Cite::basic("smith-03"),
                ],
                note_num: None,
            },
            DocClusterSpec {
                id: "c-smith-02-page".into(),
                cites: vec![cite_with_page("smith-02", "42")],
                note_num: None,
            },
            DocClusterSpec {
                id: "c-smith-colliders".into(),
                cites: vec![
                    Cite::basic("smith-04"),
                    Cite::basic("smith-06"),
                    Cite::basic("smith-08"),
                ],
                note_num: None,
            },
        ];
        for (idx, r) in refs.iter().enumerate() {
            clusters.push(DocClusterSpec {
                id: format!("c-single-{idx:02}"),
                cites: vec![Cite::basic(&r.id)],
                note_num: None,
            });
        }

        let mut inc = Processor::new(InitOptions {
            style: style_xml,
            format: SupportedFormat::Html,
            ..Default::default()
        })
        .unwrap();
        inc.reset_references(refs.clone());
        for spec in &clusters {
            let cid = inc.cluster_id(&spec.id);
            inc.insert_cluster(Cluster::new(cid, spec.cites.clone(), None));
        }
        sync_order(&mut inc, &clusters);
        let mut client = ClientRenderState::default();
        client.apply(inc.batched_updates());
        assert_matches_cold(
            &format!("{arch_name}-cold"),
            style_xml,
            SupportedFormat::Html,
            &inc,
            &client,
            &refs,
            &clusters,
        );

        // Toggle year (2020 -> 2021) + title on `smith-02`, shifting both year-suffix groups & SAS neighbors.
        refs[2].ordinary.insert(Variable::Title, "Alt Year Title A".into());
        refs[2]
            .date
            .insert(DateVariable::Issued, DateOrRange::from_str("2021-03").unwrap());
        inc.insert_reference(refs[2].clone());
        client.apply(inc.batched_updates());
        assert_matches_cold(
            &format!("{arch_name}-toggle-year-2021"),
            style_xml,
            SupportedFormat::Html,
            &inc,
            &client,
            &refs,
            &clusters,
        );

        // Flip back to 2020 + original title (mimics warm benchmark alternation).
        refs[2].ordinary.insert(Variable::Title, "Smith Study 2".into());
        refs[2]
            .date
            .insert(DateVariable::Issued, DateOrRange::from_str("2020-03").unwrap());
        inc.insert_reference(refs[2].clone());
        client.apply(inc.batched_updates());
        assert_matches_cold(
            &format!("{arch_name}-toggle-year-back-2020"),
            style_xml,
            SupportedFormat::Html,
            &inc,
            &client,
            &refs,
            &clusters,
        );

        // Mutate surname (`Smith` -> `Zedler`), testing SavedGlobalNames / SavedFirstEdges miss + rebuild.
        refs[2]
            .name
            .insert(NameVariable::Author, vec![person("Zedler", "Alice")]);
        refs[2].ordinary.insert(Variable::Title, "Zedler Renamed Study".into());
        inc.insert_reference(refs[2].clone());
        client.apply(inc.batched_updates());
        assert_matches_cold(
            &format!("{arch_name}-surname-rename"),
            style_xml,
            SupportedFormat::Html,
            &inc,
            &client,
            &refs,
            &clusters,
        );
    }
}

