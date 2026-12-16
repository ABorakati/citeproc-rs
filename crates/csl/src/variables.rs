// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Copyright © 2018 Corporation for Digital Scholarship

use std::str::FromStr;

use super::attr::{EnumGetAttribute, EnumParseError, EnumProperty, GetAttribute};
use super::error::*;
use super::version::Features;
use super::IsIndependent;
use super::Style;

#[derive(Debug, Eq, Copy, Clone, PartialEq, Hash)]
pub enum AnyVariable {
    Ordinary(Variable),
    Name(NameVariable),
    Date(DateVariable),
    Number(NumberVariable),
}

impl EnumProperty for AnyVariable {}

impl AnyVariable {
    /// Returns `(word_index, bit_mask)` into a `[u64; 4]` variable bitset:
    /// - `Variable` -> word 0 (`0..64`)
    /// - `NumberVariable` -> word 1 bits `0..32`
    /// - `NameVariable` -> word 1 bits `32..64`
    /// - `DateVariable` -> word 2 (`0..64`)
    pub const fn bit_index(self) -> (usize, u64) {
        match self {
            AnyVariable::Ordinary(v) => v.bit_index(),
            AnyVariable::Number(v) => v.bit_index(),
            AnyVariable::Name(v) => v.bit_index(),
            AnyVariable::Date(v) => v.bit_index(),
        }
    }
}

impl FromStr for AnyVariable {
    type Err = EnumParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        use self::AnyVariable::*;
        if let Ok(v) = Variable::from_str(s) {
            return Ok(Ordinary(v));
        } else if let Ok(v) = NameVariable::from_str(s) {
            return Ok(Name(v));
        } else if let Ok(v) = DateVariable::from_str(s) {
            return Ok(Date(v));
        } else if let Ok(v) = NumberVariable::from_str(s) {
            return Ok(Number(v));
        }
        Err(EnumParseError::VariantNotFound)
    }
}

impl EnumGetAttribute for Variable {}
impl EnumGetAttribute for NameVariable {}
impl EnumGetAttribute for NumberVariable {}
impl EnumGetAttribute for DateVariable {}

impl GetAttribute for AnyVariable {
    fn get_attr(s: &str, features: &Features) -> Result<Self, UnknownAttributeValue> {
        use self::AnyVariable::*;
        if let Ok(v) = Variable::get_attr(s, features) {
            return Ok(Ordinary(v));
        } else if let Ok(v) = NameVariable::get_attr(s, features) {
            return Ok(Name(v));
        } else if let Ok(v) = DateVariable::get_attr(s, features) {
            return Ok(Date(v));
        } else if let Ok(v) = NumberVariable::get_attr(s, features) {
            return Ok(Number(v));
        }
        Err(UnknownAttributeValue::new(s))
    }
}

/// Contrary to the CSL-M spec's declaration that number variables in a regular `<text variable>`
/// "should fail validation", that is perfectly valid, because "number variables are a subset of the
/// standard variables":
/// [Spec](https://docs.citationstyles.org/en/stable/specification.html#number-variables)

#[derive(Debug, Eq, Copy, Clone, PartialEq, Hash)]
pub enum StandardVariable {
    Ordinary(Variable),
    Number(NumberVariable),
}

impl From<&StandardVariable> for AnyVariable {
    fn from(sv: &StandardVariable) -> Self {
        match sv {
            StandardVariable::Number(n) => AnyVariable::Number(*n),
            StandardVariable::Ordinary(o) => AnyVariable::Ordinary(*o),
        }
    }
}

impl IsIndependent for StandardVariable {
    fn is_independent(&self) -> bool {
        match self {
            StandardVariable::Number(n) => n.is_independent(),
            StandardVariable::Ordinary(o) => o.is_independent(),
        }
    }
}

impl GetAttribute for StandardVariable {
    fn get_attr(s: &str, features: &Features) -> Result<Self, UnknownAttributeValue> {
        use self::StandardVariable::*;
        if let Ok(v) = Variable::get_attr(s, features) {
            return Ok(Ordinary(v));
        } else if let Ok(v) = NumberVariable::get_attr(s, features) {
            return Ok(Number(v));
        }
        Err(UnknownAttributeValue::new(s))
    }
}

impl IsIndependent for AnyVariable {
    fn is_independent(&self) -> bool {
        match self {
            AnyVariable::Ordinary(ov) => ov.is_independent(),
            AnyVariable::Number(nv) => nv.is_independent(),
            _ => false,
        }
    }
}

impl IsIndependent for Variable {
    fn is_independent(&self) -> bool {
        match self {
            // Variable::CitationLabel is not independent, it just implies a YearSuffix
            // which is, and that is handled in FreeCondWalker::text_variable()
            Variable::YearSuffix | Variable::Hereinafter => true,
            _ => false,
        }
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Variable {
    /// Not sure where this is from, but it appears sometimes.
    JournalAbbreviation,
    /// abstract of the item (e.g. the abstract of a journal article)
    Abstract,
    /// reader’s notes about the item content
    Annote,
    /// archive storing the item
    Archive,
    /// storage location within an archive (e.g. a box and folder number)
    /// technically the spec says use an underscore, but that's probably a typo.
    ArchiveLocation,
    /// geographic location of the archive,
    ArchivePlace,
    /// issuing or judicial authority (e.g. “USPTO” for a patent, “Fairfax Circuit Court” for a legal case)
    Authority,
    /// label identifying the item in in-text citations of label styles (e.g. “Ferr78”). May be assigned by the CSL processor based on item metadata.
    CitationLabel,
    /// title of the collection holding the item (e.g. the series title for a book)
    CollectionTitle,
    /// Not technically part of the spec, but https://forums.zotero.org/discussion/75366/accommodating-both-full-series-names-and-series-abbreviations
    CollectionTitleShort,
    /// title of the container holding the item (e.g. the book title for a book chapter, the journal title for a journal article)
    ContainerTitle,
    /// short/abbreviated form of “container-title” (also accessible through the “short” form of the “container-title” variable)
    ContainerTitleShort,
    /// physical (e.g. size) or temporal (e.g. running time) dimensions of the item
    Dimensions,
    /// Digital Object Identifier (e.g. “10.1128/AEM.02591-07”)
    DOI,
    /// name of the related event (e.g. the conference name when citing a conference paper)
    Event,
    /// geographic location of the related event (e.g. “Amsterdam, the Netherlands”)
    EventPlace,

    /// class, type or genre of the item (e.g. “adventure” for an adventure movie, “PhD dissertation” for a PhD thesis)
    Genre,
    /// International Standard Book Number
    ISBN,
    /// International Standard Serial Number
    ISSN,
    /// geographic scope of relevance (e.g. “US” for a US patent)
    Jurisdiction,
    /// keyword(s) or tag(s) attached to the item
    Keyword,
    /// medium description (e.g. “CD”, “DVD”, etc.)
    Medium,
    /// (short) inline note giving additional item details (e.g. a concise summary or commentary)
    Note,
    /// original publisher, for items that have been republished by a different publisher
    OriginalPublisher,
    /// geographic location of the original publisher (e.g. “London, UK”)
    OriginalPublisherPlace,
    /// title of the original version (e.g. “Война и мир”, the untranslated Russian title of “War and Peace”)
    OriginalTitle,
    /// PubMed Central reference number
    PMCID,
    /// PubMed reference number
    PMID,
    /// publisher
    Publisher,
    /// geographic location of the publisher
    PublisherPlace,
    /// resources related to the procedural history of a legal case
    References,
    /// title of the item reviewed by the current item
    ReviewedTitle,
    /// scale of e.g. a map
    Scale,
    /// from whence the item originates (e.g. a library catalog or database)
    Source,
    /// (publication) status of the item (e.g. “forthcoming”)
    Status,
    /// primary title of the item
    Title,
    /// short/abbreviated form of “title” (also accessible through the “short” form of the “title” variable)
    TitleShort,
    ///  URL (e.g. “https://aem.asm.org/cgi/content/full/74/9/2766”)
    URL,
    /// disambiguating year suffix in author-date styles (e.g. “a” in “Doe, 1999a”)
    YearSuffix,

    // These are in the CSL 1.0.2 / CSL-JSON spec
    CitationKey,
    EventTitle,
    PartTitle,
    ReviewedGenre,
    ArchiveCollection,
    VolumeTitle,
    VolumeTitleShort,

    /// CSL-M / citeproc-js extensions
    // Intercept Hereinafter at CiteContext, as it isn't known at Reference-time.
    // Global-per-document config should be its own thing separate from references.
    // TODO: delete any noRef="true" and replace with serde directives not to read from
    // CSL-JSON.
    Hereinafter,

    /// CSL-M: committee
    Committee,

    /// CSL-M: document-name
    DocumentName,

    /// CSL-M: gazette-flag
    GazetteFlag,

    /// CSL-M: admin-flag
    AdminFlag,

    /// CSL-M / citeproc-js multilingual & legal variables
    Country,
    CourtClass,
    LanguageName,
    LanguageNameOriginal,
    LocatorRevision,
    TitleMain,
    TitleSub,
    AltContainerTitle,
    AltTitle,
    License,

    // TODO: should not be accessible in condition blocks
    Language,
}

impl Variable {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Variable::JournalAbbreviation => "journal-abbreviation",
            Variable::Abstract => "abstract",
            Variable::Annote => "annote",
            Variable::Archive => "archive",
            Variable::ArchiveLocation => "archive-location",
            Variable::ArchivePlace => "archive-place",
            Variable::Authority => "authority",
            Variable::CitationLabel => "citation-label",
            Variable::CollectionTitle => "collection-title",
            Variable::CollectionTitleShort => "collection-title-short",
            Variable::ContainerTitle => "container-title",
            Variable::ContainerTitleShort => "container-title-short",
            Variable::Dimensions => "dimensions",
            Variable::DOI => "doi",
            Variable::Event => "event",
            Variable::EventPlace => "event-place",
            Variable::Genre => "genre",
            Variable::ISBN => "isbn",
            Variable::ISSN => "issn",
            Variable::Jurisdiction => "jurisdiction",
            Variable::Keyword => "keyword",
            Variable::Medium => "medium",
            Variable::Note => "note",
            Variable::OriginalPublisher => "original-publisher",
            Variable::OriginalPublisherPlace => "original-publisher-place",
            Variable::OriginalTitle => "original-title",
            Variable::PMCID => "pmcid",
            Variable::PMID => "pmid",
            Variable::Publisher => "publisher",
            Variable::PublisherPlace => "publisher-place",
            Variable::References => "references",
            Variable::ReviewedTitle => "reviewed-title",
            Variable::Scale => "scale",
            Variable::Source => "source",
            Variable::Status => "status",
            Variable::Title => "title",
            Variable::TitleShort => "title-short",
            Variable::URL => "url",
            Variable::YearSuffix => "year-suffix",
            Variable::CitationKey => "citation-key",
            Variable::EventTitle => "event-title",
            Variable::PartTitle => "part-title",
            Variable::ReviewedGenre => "reviewed-genre",
            Variable::ArchiveCollection => "archive_collection",
            Variable::VolumeTitle => "volume-title",
            Variable::VolumeTitleShort => "volume-title-short",
            Variable::Hereinafter => "hereinafter",
            Variable::Committee => "committee",
            Variable::DocumentName => "document-name",
            Variable::GazetteFlag => "gazette-flag",
            Variable::AdminFlag => "admin-flag",
            Variable::Country => "country",
            Variable::CourtClass => "court-class",
            Variable::LanguageName => "language-name",
            Variable::LanguageNameOriginal => "language-name-original",
            Variable::LocatorRevision => "locator-revision",
            Variable::TitleMain => "title-main",
            Variable::TitleSub => "title-sub",
            Variable::AltContainerTitle => "alt-container-title",
            Variable::AltTitle => "alt-title",
            Variable::License => "license",
            Variable::Language => "language",
        }
    }
}

impl AsRef<str> for Variable {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl FromStr for Variable {
    type Err = EnumParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "journalAbbreviation" | "journal-abbreviation" => Ok(Variable::JournalAbbreviation),
            "abstract" => Ok(Variable::Abstract),
            "annote" => Ok(Variable::Annote),
            "archive" => Ok(Variable::Archive),
            "archive_location" | "archive-location" => Ok(Variable::ArchiveLocation),
            "archive-place" => Ok(Variable::ArchivePlace),
            "authority" => Ok(Variable::Authority),
            "citation-label" => Ok(Variable::CitationLabel),
            "collection-title" => Ok(Variable::CollectionTitle),
            "collection-title-short" => Ok(Variable::CollectionTitleShort),
            "container-title" => Ok(Variable::ContainerTitle),
            "container-title-short" => Ok(Variable::ContainerTitleShort),
            "dimensions" => Ok(Variable::Dimensions),
            "DOI" | "doi" => Ok(Variable::DOI),
            "event" => Ok(Variable::Event),
            "event-place" => Ok(Variable::EventPlace),
            "genre" => Ok(Variable::Genre),
            "ISBN" | "isbn" => Ok(Variable::ISBN),
            "ISSN" | "issn" => Ok(Variable::ISSN),
            "jurisdiction" => Ok(Variable::Jurisdiction),
            "keyword" => Ok(Variable::Keyword),
            "medium" => Ok(Variable::Medium),
            "note" => Ok(Variable::Note),
            "original-publisher" => Ok(Variable::OriginalPublisher),
            "original-publisher-place" => Ok(Variable::OriginalPublisherPlace),
            "original-title" => Ok(Variable::OriginalTitle),
            "PMCID" | "pmcid" => Ok(Variable::PMCID),
            "PMID" | "pmid" => Ok(Variable::PMID),
            "publisher" => Ok(Variable::Publisher),
            "publisher-place" => Ok(Variable::PublisherPlace),
            "references" => Ok(Variable::References),
            "reviewed-title" => Ok(Variable::ReviewedTitle),
            "scale" => Ok(Variable::Scale),
            "source" => Ok(Variable::Source),
            "status" => Ok(Variable::Status),
            "title" => Ok(Variable::Title),
            "title-short" | "shortTitle" => Ok(Variable::TitleShort),
            "URL" | "url" => Ok(Variable::URL),
            "year-suffix" => Ok(Variable::YearSuffix),
            "citation-key" => Ok(Variable::CitationKey),
            "event-title" => Ok(Variable::EventTitle),
            "part-title" => Ok(Variable::PartTitle),
            "reviewed-genre" => Ok(Variable::ReviewedGenre),
            "archive-collection" | "archive_collection" => Ok(Variable::ArchiveCollection),
            "volume-title" => Ok(Variable::VolumeTitle),
            "volume-title-short" => Ok(Variable::VolumeTitleShort),
            "hereinafter" => Ok(Variable::Hereinafter),
            "committee" => Ok(Variable::Committee),
            "document-name" => Ok(Variable::DocumentName),
            "gazette-flag" => Ok(Variable::GazetteFlag),
            "admin-flag" => Ok(Variable::AdminFlag),
            "country" => Ok(Variable::Country),
            "court-class" => Ok(Variable::CourtClass),
            "language-name" => Ok(Variable::LanguageName),
            "language-name-original" => Ok(Variable::LanguageNameOriginal),
            "locator-revision" => Ok(Variable::LocatorRevision),
            "title-main" => Ok(Variable::TitleMain),
            "title-sub" => Ok(Variable::TitleSub),
            "alt-container-title" => Ok(Variable::AltContainerTitle),
            "alt-title" => Ok(Variable::AltTitle),
            "license" => Ok(Variable::License),
            "language" => Ok(Variable::Language),
            _ => Err(EnumParseError::VariantNotFound),
        }
    }
}

impl EnumProperty for Variable {
    fn get_str(&self, prop: &str) -> Option<&'static str> {
        match (self, prop) {
            (Variable::Hereinafter, "noRef") => Some("true"),
            _ => None,
        }
    }
}

impl Variable {
    pub const fn bit_index(self) -> (usize, u64) {
        let idx = match self {
            Variable::JournalAbbreviation => 0,
            Variable::Abstract => 1,
            Variable::Annote => 2,
            Variable::Archive => 3,
            Variable::ArchiveLocation => 4,
            Variable::ArchivePlace => 5,
            Variable::Authority => 6,
            Variable::CitationLabel => 7,
            Variable::CollectionTitle => 8,
            Variable::CollectionTitleShort => 9,
            Variable::ContainerTitle => 10,
            Variable::ContainerTitleShort => 11,
            Variable::Dimensions => 12,
            Variable::DOI => 13,
            Variable::Event => 14,
            Variable::EventPlace => 15,
            Variable::Genre => 16,
            Variable::ISBN => 17,
            Variable::ISSN => 18,
            Variable::Jurisdiction => 19,
            Variable::Keyword => 20,
            Variable::Medium => 21,
            Variable::Note => 22,
            Variable::OriginalPublisher => 23,
            Variable::OriginalPublisherPlace => 24,
            Variable::OriginalTitle => 25,
            Variable::PMCID => 26,
            Variable::PMID => 27,
            Variable::Publisher => 28,
            Variable::PublisherPlace => 29,
            Variable::References => 30,
            Variable::ReviewedTitle => 31,
            Variable::Scale => 32,
            Variable::Source => 33,
            Variable::Status => 34,
            Variable::Title => 35,
            Variable::TitleShort => 36,
            Variable::URL => 37,
            Variable::YearSuffix => 38,
            Variable::CitationKey => 39,
            Variable::EventTitle => 40,
            Variable::PartTitle => 41,
            Variable::ReviewedGenre => 42,
            Variable::ArchiveCollection => 43,
            Variable::VolumeTitle => 44,
            Variable::VolumeTitleShort => 45,
            Variable::Hereinafter => 46,
            Variable::Committee => 47,
            Variable::DocumentName => 48,
            Variable::GazetteFlag => 49,
            Variable::AdminFlag => 50,
            Variable::Country => 51,
            Variable::CourtClass => 52,
            Variable::LanguageName => 53,
            Variable::LanguageNameOriginal => 54,
            Variable::LocatorRevision => 55,
            Variable::TitleMain => 56,
            Variable::TitleSub => 57,
            Variable::AltContainerTitle => 58,
            Variable::AltTitle => 59,
            Variable::License => 60,
            Variable::Language => 61,
        };
        (0, 1u64 << idx)
    }
    pub fn should_replace_hyphens(self) -> bool {
        false
    }
    pub fn hyperlink(self, value: &str) -> Option<&str> {
        match self {
            Variable::URL => Some(value),
            Variable::DOI => Some(value),
            Variable::PMCID => Some(value),
            Variable::PMID => Some(value),
            _ => None,
        }
    }
}

impl IsIndependent for NumberVariable {
    fn is_independent(&self) -> bool {
        match self {
            NumberVariable::Locator
            | NumberVariable::LocatorExtra
            | NumberVariable::FirstReferenceNoteNumber
            | NumberVariable::FirstContainerReferenceNoteNumber => true,
            _ => false,
        }
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NumberVariable {
    ChapterNumber,
    CollectionNumber,
    Edition,
    Issue,
    Number,
    NumberOfPages,
    NumberOfVolumes,
    Volume,

    /// Locator, Page and PageFirst, FRRN, and CiteNumber: These are technically meant to be standard variables in CSL 1.0.1, but the spec
    /// requires us to treat them as numerics for `<label plural="contextual">` anyway.
    ///
    /// a cite-specific pinpointer within the item (e.g. a page number within a book, or a volume in a multi-volume work). Must be accompanied in the input data by a label indicating the locator type (see the Locators term list), which determines which term is rendered by cs:label when the “locator” variable is selected.
    Locator,

    /// range of pages the item (e.g. a journal article) covers in a container (e.g. a journal issue)
    Page,
    /// first page of the range of pages the item (e.g. a journal article) covers in a container (e.g. a journal issue)
    PageFirst,

    /// number of a preceding note containing the first reference to the item. Assigned by the CSL processor. The variable holds no value for non-note-based styles, or when the item hasn’t been cited in any preceding notes.
    FirstReferenceNoteNumber,

    /// CSL-M: first reference note number of the container
    FirstContainerReferenceNoteNumber,

    /// index (starting at 1) of the cited reference in the bibliography (generated by the CSL processor)
    CitationNumber,

    /// call number (to locate the item in a library) — numeric in citeproc-js
    CallNumber,
    /// division — numeric in citeproc-js
    Division,
    /// CSL-M locator-extra — numeric in citeproc-js
    LocatorExtra,
    /// container section holding the item — numeric in citeproc-js
    Section,
    /// version of the item (e.g. “2.0.9” for a software program) — numeric in CSL 1.0.2 & citeproc-js
    Version,

    /// CSL 1.0.2 numeric variables
    PartNumber,
    PrintingNumber,
    SupplementNumber,

    PublicationNumber,
    Supplement,
    Authority,

    // From CSL-JSON schema / locale terms
    Part,
    Printing,
}

impl NumberVariable {
    pub const fn as_str(&self) -> &'static str {
        match self {
            NumberVariable::ChapterNumber => "chapter-number",
            NumberVariable::CollectionNumber => "collection-number",
            NumberVariable::Edition => "edition",
            NumberVariable::Issue => "issue",
            NumberVariable::Number => "number",
            NumberVariable::NumberOfPages => "number-of-pages",
            NumberVariable::NumberOfVolumes => "number-of-volumes",
            NumberVariable::Volume => "volume",
            NumberVariable::Locator => "locator",
            NumberVariable::Page => "page",
            NumberVariable::PageFirst => "page-first",
            NumberVariable::FirstReferenceNoteNumber => "first-reference-note-number",
            NumberVariable::FirstContainerReferenceNoteNumber => "first-container-reference-note-number",
            NumberVariable::CitationNumber => "citation-number",
            NumberVariable::CallNumber => "call-number",
            NumberVariable::Division => "division",
            NumberVariable::LocatorExtra => "locator-extra",
            NumberVariable::Section => "section",
            NumberVariable::Version => "version",
            NumberVariable::PartNumber => "part-number",
            NumberVariable::PrintingNumber => "printing-number",
            NumberVariable::SupplementNumber => "supplement-number",
            NumberVariable::PublicationNumber => "publication-number",
            NumberVariable::Supplement => "supplement",
            NumberVariable::Authority => "authority",
            NumberVariable::Part => "part",
            NumberVariable::Printing => "printing",
        }
    }
}

impl AsRef<str> for NumberVariable {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl FromStr for NumberVariable {
    type Err = EnumParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "chapter-number" => Ok(NumberVariable::ChapterNumber),
            "collection-number" => Ok(NumberVariable::CollectionNumber),
            "edition" => Ok(NumberVariable::Edition),
            "issue" => Ok(NumberVariable::Issue),
            "number" => Ok(NumberVariable::Number),
            "number-of-pages" => Ok(NumberVariable::NumberOfPages),
            "number-of-volumes" => Ok(NumberVariable::NumberOfVolumes),
            "volume" => Ok(NumberVariable::Volume),
            "locator" => Ok(NumberVariable::Locator),
            "page" => Ok(NumberVariable::Page),
            "page-first" => Ok(NumberVariable::PageFirst),
            "first-reference-note-number" => Ok(NumberVariable::FirstReferenceNoteNumber),
            "first-container-reference-note-number" => Ok(NumberVariable::FirstContainerReferenceNoteNumber),
            "citation-number" => Ok(NumberVariable::CitationNumber),
            "call-number" => Ok(NumberVariable::CallNumber),
            "division" => Ok(NumberVariable::Division),
            "locator-extra" => Ok(NumberVariable::LocatorExtra),
            "section" => Ok(NumberVariable::Section),
            "version" => Ok(NumberVariable::Version),
            "part-number" => Ok(NumberVariable::PartNumber),
            "printing-number" => Ok(NumberVariable::PrintingNumber),
            "supplement-number" => Ok(NumberVariable::SupplementNumber),
            "publication-number" => Ok(NumberVariable::PublicationNumber),
            "supplement" => Ok(NumberVariable::Supplement),
            "authority" => Ok(NumberVariable::Authority),
            "part" => Ok(NumberVariable::Part),
            "printing" => Ok(NumberVariable::Printing),
            _ => Err(EnumParseError::VariantNotFound),
        }
    }
}

impl EnumProperty for NumberVariable {}

impl NumberVariable {
    pub const fn bit_index(self) -> (usize, u64) {
        let idx = match self {
            NumberVariable::ChapterNumber => 0,
            NumberVariable::CollectionNumber => 1,
            NumberVariable::Edition => 2,
            NumberVariable::Issue => 3,
            NumberVariable::Number => 4,
            NumberVariable::NumberOfPages => 5,
            NumberVariable::NumberOfVolumes => 6,
            NumberVariable::Volume => 7,
            NumberVariable::Locator => 8,
            NumberVariable::Page => 9,
            NumberVariable::PageFirst => 10,
            NumberVariable::FirstReferenceNoteNumber => 11,
            NumberVariable::FirstContainerReferenceNoteNumber => 12,
            NumberVariable::CitationNumber => 13,
            NumberVariable::CallNumber => 14,
            NumberVariable::Division => 15,
            NumberVariable::LocatorExtra => 16,
            NumberVariable::Section => 17,
            NumberVariable::Version => 18,
            NumberVariable::PartNumber => 19,
            NumberVariable::PrintingNumber => 20,
            NumberVariable::SupplementNumber => 21,
            NumberVariable::PublicationNumber => 22,
            NumberVariable::Supplement => 23,
            NumberVariable::Authority => 24,
            NumberVariable::Part => 25,
            NumberVariable::Printing => 26,
        };
        (1, 1u64 << idx)
    }
    pub fn should_replace_hyphens(self, style: &Style) -> bool {
        match self {
            NumberVariable::Locator => true,
            NumberVariable::Page => style.page_range_format.is_some(),
            _ => false,
        }
    }
    pub fn is_quantity(self) -> bool {
        match self {
            NumberVariable::NumberOfVolumes => true,
            NumberVariable::NumberOfPages => true,
            _ => false,
        }
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, PartialOrd)]
#[non_exhaustive]
pub enum NameVariable {
    /// author
    Author,
    /// editor of the collection holding the item (e.g. the series editor for a book)
    CollectionEditor,
    /// composer (e.g. of a musical score)
    Composer,
    /// author of the container holding the item (e.g. the book author for a book chapter)
    ContainerAuthor,
    /// director (e.g. of a film)
    Director,
    /// editor
    Editor,
    /// managing editor (“Directeur de la Publication” in French)
    EditorialDirector,
    /// illustrator (e.g. of a children’s book)
    Illustrator,
    /// interviewer (e.g. of an interview)
    Interviewer,
    /// ?
    OriginalAuthor,
    /// recipient (e.g. of a letter)
    Recipient,
    /// author of the item reviewed by the current item
    ReviewedAuthor,
    /// translator
    Translator,

    /// CSL 1.0.2: editor-translator / editortranslator
    EditorTranslator,

    /// CSL-M: authority as a name variable
    Authority,

    /// The dummy name variable is always empty. Use it to force all name variables called through
    /// a cs:names node to render through cs:substitute, and so suppress whichever is chosen for
    /// rendering to be suppressed through the remainder of the current cite.
    Dummy,

    // From CSL 1.0.2 / CSL-JSON schema / citeproc-js
    Curator,
    ScriptWriter,
    Performer,
    Producer,
    ExecutiveProducer,
    Guest,
    Narrator,
    Chair,
    Compiler,
    Contributor,
    SeriesCreator,
    Organizer,
    Host,
    Commenter,
    AltTranslator,
}

impl NameVariable {
    pub const fn as_str(&self) -> &'static str {
        match self {
            NameVariable::Author => "author",
            NameVariable::CollectionEditor => "collection-editor",
            NameVariable::Composer => "composer",
            NameVariable::ContainerAuthor => "container-author",
            NameVariable::Director => "director",
            NameVariable::Editor => "editor",
            NameVariable::EditorialDirector => "editorial-director",
            NameVariable::Illustrator => "illustrator",
            NameVariable::Interviewer => "interviewer",
            NameVariable::OriginalAuthor => "original-author",
            NameVariable::Recipient => "recipient",
            NameVariable::ReviewedAuthor => "reviewed-author",
            NameVariable::Translator => "translator",
            NameVariable::EditorTranslator => "editor-translator",
            NameVariable::Authority => "authority",
            NameVariable::Dummy => "dummy",
            NameVariable::Curator => "curator",
            NameVariable::ScriptWriter => "script-writer",
            NameVariable::Performer => "performer",
            NameVariable::Producer => "producer",
            NameVariable::ExecutiveProducer => "executive-producer",
            NameVariable::Guest => "guest",
            NameVariable::Narrator => "narrator",
            NameVariable::Chair => "chair",
            NameVariable::Compiler => "compiler",
            NameVariable::Contributor => "contributor",
            NameVariable::SeriesCreator => "series-creator",
            NameVariable::Organizer => "organizer",
            NameVariable::Host => "host",
            NameVariable::Commenter => "commenter",
            NameVariable::AltTranslator => "alt-translator",
        }
    }
}

impl AsRef<str> for NameVariable {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl FromStr for NameVariable {
    type Err = EnumParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "author" => Ok(NameVariable::Author),
            "collection-editor" => Ok(NameVariable::CollectionEditor),
            "composer" => Ok(NameVariable::Composer),
            "container-author" => Ok(NameVariable::ContainerAuthor),
            "director" => Ok(NameVariable::Director),
            "editor" => Ok(NameVariable::Editor),
            "editorial-director" => Ok(NameVariable::EditorialDirector),
            "illustrator" => Ok(NameVariable::Illustrator),
            "interviewer" => Ok(NameVariable::Interviewer),
            "original-author" => Ok(NameVariable::OriginalAuthor),
            "recipient" => Ok(NameVariable::Recipient),
            "reviewed-author" => Ok(NameVariable::ReviewedAuthor),
            "translator" => Ok(NameVariable::Translator),
            "editortranslator" | "editor-translator" => Ok(NameVariable::EditorTranslator),
            "authority" => Ok(NameVariable::Authority),
            "dummy" => Ok(NameVariable::Dummy),
            "curator" => Ok(NameVariable::Curator),
            "script-writer" => Ok(NameVariable::ScriptWriter),
            "performer" => Ok(NameVariable::Performer),
            "producer" => Ok(NameVariable::Producer),
            "executive-producer" => Ok(NameVariable::ExecutiveProducer),
            "guest" => Ok(NameVariable::Guest),
            "narrator" => Ok(NameVariable::Narrator),
            "chair" => Ok(NameVariable::Chair),
            "compiler" => Ok(NameVariable::Compiler),
            "contributor" => Ok(NameVariable::Contributor),
            "series-creator" => Ok(NameVariable::SeriesCreator),
            "organizer" => Ok(NameVariable::Organizer),
            "host" => Ok(NameVariable::Host),
            "commenter" => Ok(NameVariable::Commenter),
            "alt-translator" => Ok(NameVariable::AltTranslator),
            _ => Err(EnumParseError::VariantNotFound),
        }
    }
}

impl EnumProperty for NameVariable {}

impl NameVariable {
    pub const fn bit_index(self) -> (usize, u64) {
        let idx = match self {
            NameVariable::Author => 0,
            NameVariable::CollectionEditor => 1,
            NameVariable::Composer => 2,
            NameVariable::ContainerAuthor => 3,
            NameVariable::Director => 4,
            NameVariable::Editor => 5,
            NameVariable::EditorialDirector => 6,
            NameVariable::Illustrator => 7,
            NameVariable::Interviewer => 8,
            NameVariable::OriginalAuthor => 9,
            NameVariable::Recipient => 10,
            NameVariable::ReviewedAuthor => 11,
            NameVariable::Translator => 12,
            NameVariable::EditorTranslator => 13,
            NameVariable::Authority => 14,
            NameVariable::Dummy => 15,
            NameVariable::Curator => 16,
            NameVariable::ScriptWriter => 17,
            NameVariable::Performer => 18,
            NameVariable::Producer => 19,
            NameVariable::ExecutiveProducer => 20,
            NameVariable::Guest => 21,
            NameVariable::Narrator => 22,
            NameVariable::Chair => 23,
            NameVariable::Compiler => 24,
            NameVariable::Contributor => 25,
            NameVariable::SeriesCreator => 26,
            NameVariable::Organizer => 27,
            NameVariable::Host => 28,
            NameVariable::Commenter => 29,
            NameVariable::AltTranslator => 30,
        };
        (1, 1u64 << (32 + idx))
    }
}

impl Default for NameVariable {
    fn default() -> Self {
        NameVariable::Dummy
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DateVariable {
    /// date the item has been accessed
    Accessed,
    /// ?
    Container,
    /// date the related event took place
    EventDate,
    /// date the item was issued/published
    Issued,
    /// (issue) date of the original version
    OriginalDate,
    /// date the item (e.g. a manuscript) has been submitted for publication
    Submitted,
    /// CSL-M: locator-date
    LocatorDate,
    /// CSL-M: publication-date
    PublicationDate,
    /// CSL 1.0.2: available-date
    AvailableDate,
    /// citeproc-js / CSL-M: alt-issued
    AltIssued,
    /// citeproc-js / CSL-M: alt-event
    AltEvent,
}

impl DateVariable {
    pub const fn as_str(&self) -> &'static str {
        match self {
            DateVariable::Accessed => "accessed",
            DateVariable::Container => "container",
            DateVariable::EventDate => "event-date",
            DateVariable::Issued => "issued",
            DateVariable::OriginalDate => "original-date",
            DateVariable::Submitted => "submitted",
            DateVariable::LocatorDate => "locator-date",
            DateVariable::PublicationDate => "publication-date",
            DateVariable::AvailableDate => "available-date",
            DateVariable::AltIssued => "alt-issued",
            DateVariable::AltEvent => "alt-event",
        }
    }
}

impl AsRef<str> for DateVariable {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl FromStr for DateVariable {
    type Err = EnumParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "accessed" => Ok(DateVariable::Accessed),
            "container" => Ok(DateVariable::Container),
            "event-date" => Ok(DateVariable::EventDate),
            "issued" => Ok(DateVariable::Issued),
            "original-date" => Ok(DateVariable::OriginalDate),
            "submitted" => Ok(DateVariable::Submitted),
            "locator-date" => Ok(DateVariable::LocatorDate),
            "publication-date" => Ok(DateVariable::PublicationDate),
            "available-date" => Ok(DateVariable::AvailableDate),
            "alt-issued" => Ok(DateVariable::AltIssued),
            "alt-event" => Ok(DateVariable::AltEvent),
            _ => Err(EnumParseError::VariantNotFound),
        }
    }
}

impl EnumProperty for DateVariable {}

impl DateVariable {
    pub const fn bit_index(self) -> (usize, u64) {
        let idx = match self {
            DateVariable::Accessed => 0,
            DateVariable::Container => 1,
            DateVariable::EventDate => 2,
            DateVariable::Issued => 3,
            DateVariable::OriginalDate => 4,
            DateVariable::Submitted => 5,
            DateVariable::LocatorDate => 6,
            DateVariable::PublicationDate => 7,
            DateVariable::AvailableDate => 8,
            DateVariable::AltIssued => 9,
            DateVariable::AltEvent => 10,
        };
        (2, 1u64 << idx)
    }
}
