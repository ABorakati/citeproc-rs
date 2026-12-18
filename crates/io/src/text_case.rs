use crate::output::queue::{Blob, Content, Decor};
use crate::output::micro_html::MicroNode;
use crate::output::FormatCmd;
use crate::output::LocalizedQuotes;
use crate::{lazy, IngestOptions, SmartCow, String};
use citeproc_unicode::casemap::{
    is_english_locale, transform_chunks, CaseChunk, TextCaseMode, TextCaseOptions,
};
use csl::TextCase;

fn to_casemap_mode(tc: TextCase) -> Option<TextCaseMode> {
    match tc {
        TextCase::Lowercase => Some(TextCaseMode::Lowercase),
        TextCase::Uppercase => Some(TextCaseMode::Uppercase),
        TextCase::CapitalizeFirst => Some(TextCaseMode::CapitalizeFirst),
        TextCase::CapitalizeAll => Some(TextCaseMode::CapitalizeAll),
        TextCase::Sentence => Some(TextCaseMode::Sentence),
        TextCase::Title => Some(TextCaseMode::Title),
        TextCase::None => None,
    }
}

fn is_protected_micro_cmd(cmd: FormatCmd) -> bool {
    matches!(
        cmd,
        FormatCmd::VerticalAlignmentSuperscript
            | FormatCmd::VerticalAlignmentSubscript
            | FormatCmd::FontVariantSmallCaps
    )
}

fn collect_micro_chunks<'a>(
    micros: &'a [MicroNode],
    protected: bool,
    quote_depth: usize,
    chunks: &mut Vec<CaseChunk<'a>>,
    writable: &mut Vec<bool>,
) {
    for micro in micros {
        match micro {
            MicroNode::Text(txt) => {
                if protected {
                    chunks.push(CaseChunk::Protected(txt.as_str()));
                    writable.push(false);
                } else {
                    chunks.push(CaseChunk::Text(txt.as_str()));
                    writable.push(true);
                }
            }
            MicroNode::NoCase(children) | MicroNode::NoDecor(children) => {
                collect_micro_chunks(children, true, quote_depth, chunks, writable);
            }
            MicroNode::Formatted(children, cmd) => {
                let child_protected = protected || is_protected_micro_cmd(*cmd);
                collect_micro_chunks(children, child_protected, quote_depth, chunks, writable);
            }
            MicroNode::Quoted { children, .. } => {
                if protected {
                    collect_micro_chunks(children, true, quote_depth, chunks, writable);
                } else {
                    let (open, close) = if quote_depth % 2 == 0 {
                        ("\u{201C}", "\u{201D}")
                    } else {
                        ("\u{2018}", "\u{2019}")
                    };
                    chunks.push(CaseChunk::Text(open));
                    writable.push(false);
                    collect_micro_chunks(children, false, quote_depth + 1, chunks, writable);
                    chunks.push(CaseChunk::Text(close));
                    writable.push(false);
                }
            }
        }
    }
}

fn write_back_micro_chunks(
    micros: &mut [MicroNode],
    protected: bool,
    iter: &mut impl Iterator<Item = std::string::String>,
) -> bool {
    let mut seen_word = false;
    for micro in micros {
        match micro {
            MicroNode::Text(txt) => {
                if !protected {
                    if let Some(updated) = iter.next() {
                        *txt = updated.into();
                    }
                }
                seen_word = seen_word || string_contains_word(txt.as_str());
            }
            MicroNode::NoCase(children) | MicroNode::NoDecor(children) => {
                seen_word = write_back_micro_chunks(children, true, iter) || seen_word;
            }
            MicroNode::Formatted(children, cmd) => {
                let child_protected = protected || is_protected_micro_cmd(*cmd);
                seen_word =
                    write_back_micro_chunks(children, child_protected, iter) || seen_word;
            }
            MicroNode::Quoted { children, .. } => {
                seen_word = write_back_micro_chunks(children, protected, iter) || seen_word;
            }
        }
    }
    seen_word
}

/// Whether the decorations of a blob protect its text from text-case (small caps, super- and
/// subscript, `nocase` and `nodecor` spans).
fn blob_protects(blob: &Blob) -> bool {
    blob.decorations.iter().any(|d| match d {
        Decor::NoCase | Decor::NoDecor => true,
        Decor::Tag(cmd) | Decor::Format(cmd) => is_protected_micro_cmd(*cmd),
        _ => false,
    })
}

fn blob_is_link(blob: &Blob) -> bool {
    blob.decorations.iter().any(|d| matches!(d, Decor::Link(_)))
}

fn collect_blob_chunks<'a>(
    blobs: &'a [Blob],
    protected: bool,
    quote_depth: usize,
    chunks: &mut Vec<CaseChunk<'a>>,
    writable: &mut Vec<bool>,
) {
    for blob in blobs {
        let quoted = blob
            .decorations
            .iter()
            .any(|d| matches!(d, Decor::Quotes { .. } | Decor::TextQuote { .. }));
        if blob_is_link(blob) {
            // Links are never case-transformed, and count as non-empty protected content.
            chunks.push(CaseChunk::Protected("link"));
            writable.push(false);
            continue;
        }
        let child_protected = protected || blob_protects(blob);
        let mut depth = quote_depth;
        if quoted && !child_protected {
            let (open, _) = if quote_depth % 2 == 0 {
                ("\u{201C}", "\u{201D}")
            } else {
                ("\u{2018}", "\u{2019}")
            };
            chunks.push(CaseChunk::Text(open));
            writable.push(false);
            depth += 1;
        }
        match &blob.content {
            Content::Text(txt) => {
                if child_protected {
                    chunks.push(CaseChunk::Protected(txt.as_str()));
                    writable.push(false);
                } else {
                    chunks.push(CaseChunk::Text(txt.as_str()));
                    writable.push(true);
                }
            }
            Content::Blobs(kids) => collect_blob_chunks(kids, child_protected, depth, chunks, writable),
        }
        if quoted && !child_protected {
            let (_, close) = if quote_depth % 2 == 0 {
                ("\u{201C}", "\u{201D}")
            } else {
                ("\u{2018}", "\u{2019}")
            };
            chunks.push(CaseChunk::Text(close));
            writable.push(false);
        }
    }
}

fn write_back_blob_chunks(
    blobs: &mut [Blob],
    protected: bool,
    iter: &mut impl Iterator<Item = std::string::String>,
) -> bool {
    let mut seen_word = false;
    for blob in blobs {
        if blob_is_link(blob) {
            continue;
        }
        let child_protected = protected || blob_protects(blob);
        match &mut blob.content {
            Content::Text(txt) => {
                if !child_protected {
                    if let Some(updated) = iter.next() {
                        *txt = updated.into();
                    }
                }
                seen_word = seen_word || string_contains_word(txt.as_str());
            }
            Content::Blobs(kids) => {
                seen_word = write_back_blob_chunks(kids, child_protected, iter) || seen_word;
            }
        }
    }
    seen_word
}

fn string_contains_word(s: &str) -> bool {
    s.chars().any(|ch| ch.is_alphanumeric())
}

impl IngestOptions {
    fn effective_casemap_mode(&self) -> Option<TextCaseMode> {
        let mode = to_casemap_mode(self.text_case)?;
        match mode {
            TextCaseMode::Title => {
                let allowed = match self.locale.as_deref() {
                    Some(loc) => is_english_locale(Some(loc)),
                    None => self.is_english,
                };
                if allowed {
                    Some(mode)
                } else {
                    None
                }
            }
            _ => Some(mode),
        }
    }

    fn casemap_options(&self) -> TextCaseOptions<'_> {
        TextCaseOptions::new()
            .with_optional_locale(self.locale.as_deref())
            .with_gate_non_english(false)
    }

    pub fn plain<'s>(&self, s: &'s str) -> SmartCow<'s> {
        if self.replace_hyphens && self.strip_periods {
            let cow = lazy::lazy_replace_char(s, '-', "\u{2013}");
            // For whatever reason you can't borrow from SmartCow with the original lifetime, only
            // a scoped one.
            SmartCow::Owned(lazy::lazy_replace_char(&cow, '.', "").into_owned())
        } else if self.replace_hyphens {
            lazy::lazy_replace_char(s, '-', "\u{2013}")
        } else if self.strip_periods {
            lazy::lazy_replace_char(s, '.', "")
        } else {
            SmartCow::Borrowed(s)
        }
    }

    pub fn apply_text_case_inner(
        &self,
        inlines: &mut [Blob],
        seen_one: bool,
        _is_uppercase: bool,
    ) -> bool {
        let Some(mode) = self.effective_casemap_mode() else {
            return seen_one || any_blobs(string_contains_word, false, inlines);
        };
        let opts = self.casemap_options();
        let transformed = {
            let mut chunks = Vec::new();
            let mut writable = Vec::new();
            if seen_one {
                chunks.push(CaseChunk::Protected("x"));
                writable.push(false);
            }
            collect_blob_chunks(inlines, false, 0, &mut chunks, &mut writable);
            let out = transform_chunks(&chunks, mode, &opts);
            out.into_iter()
                .zip(writable.into_iter())
                .filter_map(|(s, w)| if w { Some(s) } else { None })
                .collect::<Vec<_>>()
        };
        let mut iter = transformed.into_iter();
        let found_word = write_back_blob_chunks(inlines, false, &mut iter);
        seen_one || found_word
    }

    pub fn apply_text_case_micro(&self, micros: &mut [MicroNode]) {
        if self.text_case == TextCase::None {
            return;
        }
        let is_uppercase = self.is_uppercase_micro(micros);
        self.apply_text_case_micro_inner(micros, false, is_uppercase);
    }

    pub fn apply_text_case_micro_inner(
        &self,
        micros: &mut [MicroNode],
        seen_one: bool,
        _is_uppercase: bool,
    ) -> bool {
        let Some(mode) = self.effective_casemap_mode() else {
            return seen_one || any_micros(string_contains_word, false, micros);
        };
        let opts = self.casemap_options();
        let transformed = {
            let mut chunks = Vec::new();
            let mut writable = Vec::new();
            if seen_one {
                chunks.push(CaseChunk::Protected("x"));
                writable.push(false);
            }
            collect_micro_chunks(micros, false, 0, &mut chunks, &mut writable);
            let out = transform_chunks(&chunks, mode, &opts);
            out.into_iter()
                .zip(writable.into_iter())
                .filter_map(|(s, w)| if w { Some(s) } else { None })
                .collect::<Vec<_>>()
        };
        let mut iter = transformed.into_iter();
        let found_word = write_back_micro_chunks(micros, false, &mut iter);
        seen_one || found_word
    }

    pub fn is_uppercase(&self, inlines: &[Blob]) -> bool {
        any_blobs(any_lowercase, true, inlines)
    }

    fn is_uppercase_micro(&self, micros: &[MicroNode]) -> bool {
        any_micros(any_lowercase, true, micros)
    }

    pub fn transform_case(
        &self,
        s: String,
        seen_one: bool,
        is_last: bool,
        _entire_is_uppercase: bool,
    ) -> String {
        let Some(mode) = self.effective_casemap_mode() else {
            return s;
        };
        let opts = self.casemap_options();
        let mut chunks = Vec::with_capacity(3);
        let text_idx = if seen_one {
            chunks.push(CaseChunk::Protected("x"));
            1
        } else {
            0
        };
        chunks.push(CaseChunk::Text(s.as_str()));
        if !is_last {
            chunks.push(CaseChunk::Protected("x"));
        }
        let mut out = transform_chunks(&chunks, mode, &opts);
        out.swap_remove(text_idx).into()
    }

    pub fn default_with_quotes(quotes: LocalizedQuotes) -> Self {
        IngestOptions {
            quotes,
            ..Default::default()
        }
    }
}

fn any_lowercase(s: &str) -> bool {
    s.chars().any(|c| c.is_lowercase())
}

fn any_blobs<F: Fn(&str) -> bool + Copy>(f: F, invert: bool, blobs: &[Blob]) -> bool {
    blobs.iter().any(|b| match &b.content {
        _ if blob_is_link(b) => false,
        Content::Text(txt) => f(txt.as_ref()),
        Content::Blobs(kids) => any_blobs(f, invert, kids) ^ invert,
    }) ^ invert
}

fn any_micros<F: Fn(&str) -> bool + Copy>(f: F, invert: bool, micros: &[MicroNode]) -> bool {
    micros.iter().any(|m| match m {
        MicroNode::Text(txt) => f(txt.as_ref()),
        MicroNode::Formatted(children, _)
        | MicroNode::Quoted { children, .. }
        | MicroNode::NoDecor(children)
        | MicroNode::NoCase(children) => any_micros(f, invert, children) ^ invert,
    }) ^ invert
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::markup::Markup;
    use crate::output::OutputFormat;

    #[test]
    fn test_any_micros() {
        fn parse(x: &str) -> Vec<MicroNode> {
            MicroNode::parse(x, &Default::default())
        }
        fn upper(x: &str) -> bool {
            any_micros(any_lowercase, true, &parse(x))
        }
        assert_eq!(upper("Hello, <sup>superscript</sup>"), false);
        assert_eq!(upper("HELLOSUPERSCRIPT"), true);
        assert_eq!(upper("HELLO, <sup>SUPERSCRIPT</sup>"), true);
    }

    #[test]
    fn test_title_case_with_quotes_and_nocase() {
        let fmt = Markup::test_html();
        let opts = IngestOptions {
            text_case: TextCase::Title,
            is_english: true,
            ..Default::default()
        };
        let built = fmt.ingest(
            "from \"distance\" to \"friction\": substituting metaphors and redirecting intercultural research for",
            &opts,
        );
        assert_eq!(
            fmt.output(built, false),
            "From “Distance” to “Friction”: Substituting Metaphors and Redirecting Intercultural Research For"
        );

        let built_nocase = fmt.ingest(
            "The <span class=\"nocase\">Mirror</span> of the <span class=\"nocase\">Universe</span>",
            &opts,
        );
        assert_eq!(
            fmt.output(built_nocase, false),
            "The Mirror of the Universe"
        );
    }

    #[test]
    fn test_greek_and_locale_unicode_case() {
        let opts_en = IngestOptions {
            text_case: TextCase::Title,
            is_english: true,
            ..Default::default()
        };
        assert_eq!(
            opts_en.transform_case("β-carotine and α-tocopherol".into(), false, true, false),
            "β-Carotine and α-Tocopherol"
        );

        let opts_tr_upper = IngestOptions {
            text_case: TextCase::Uppercase,
            locale: Some(csl::Atom::from("tr")),
            ..Default::default()
        };
        assert_eq!(
            opts_tr_upper.transform_case("istanbul".into(), false, true, false),
            "İSTANBUL"
        );

        let opts_tr_lower = IngestOptions {
            text_case: TextCase::Lowercase,
            locale: Some(csl::Atom::from("tr")),
            ..Default::default()
        };
        assert_eq!(
            opts_tr_lower.transform_case("ISTANBUL".into(), false, true, false),
            "ıstanbul"
        );
    }

    #[test]
    fn test_sentence_case_matches_citeproc_js_on_acronyms() {
        let fmt = Markup::test_html();
        let opts = IngestOptions {
            text_case: TextCase::Sentence,
            is_english: true,
            ..Default::default()
        };
        let built = fmt.ingest("DNA Gamma forenenst UK résumé", &opts);
        assert_eq!(fmt.output(built, false), "DNA gamma forenenst uk résumé");
        let title = IngestOptions {
            text_case: TextCase::Title,
            is_english: true,
            ..Default::default()
        };
        let built = fmt.ingest("Alpha model x-ray at et de x-ray", &title);
        assert_eq!(fmt.output(built, false), "Alpha Model X-Ray at et de x-Ray");
    }

    #[test]
    fn test_sentence_case_preserves_nocase() {
        let fmt = Markup::test_html();
        let opts = IngestOptions {
            text_case: TextCase::Sentence,
            is_english: true,
            ..Default::default()
        };
        let built = fmt.ingest(
            "This is a Pen that is a <span class=\"nocase\">Smith</span> Pencil",
            &opts,
        );
        assert_eq!(
            fmt.output(built, false),
            "This is a pen that is a Smith pencil"
        );

        // Sentence case must also run in non-English locales (unlike Title case)
        let opts_de = IngestOptions {
            text_case: TextCase::Sentence,
            is_english: false,
            locale: Some(csl::Atom::from("de-DE")),
            ..Default::default()
        };
        let built_de = fmt.ingest("Der Mann und die Frau", &opts_de);
        assert_eq!(fmt.output(built_de, false), "Der mann und die frau");

        // Title case remains gated to English
        let opts_de_title = IngestOptions {
            text_case: TextCase::Title,
            is_english: false,
            locale: Some(csl::Atom::from("de-DE")),
            ..Default::default()
        };
        let built_de_title = fmt.ingest("der mann und die frau", &opts_de_title);
        assert_eq!(fmt.output(built_de_title, false), "der mann und die frau");
    }
}
