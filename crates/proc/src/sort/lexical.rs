#[cfg(test)]
mod tests {
    use citeproc_unicode::LocaleCollator;
    use std::cmp::Ordering;

    #[test]
    fn test_lexical_d_wander() {
        let collator = LocaleCollator::new("en-US");
        // With UCA ignore_punctuation (matching citeproc-js Intl.Collator), apostrophes are
        // shifted, so "d'Wander" ("dwander") sorts after "de'Wander" ("dewander"), and leading
        // apostrophes on particles ("'t Horvath") sort under "t".
        assert_eq!(collator.compare("d'Wander", "de'Wander"), Ordering::Greater);
        assert_eq!(collator.compare("d'Wander", "Klabdaggit"), Ordering::Less);
        assert_eq!(collator.compare("Klabdaggit", "'t Horvath"), Ordering::Less);
        assert_eq!(collator.compare("'t Horvath", "Vooz"), Ordering::Less);
    }

    #[test]
    fn test_natural_numbers() {
        let collator = LocaleCollator::new("en-US");
        assert_eq!(collator.compare("Article 3", "Article 20"), Ordering::Less);
    }

    #[test]
    fn test_locale_specific_collation() {
        let sv = LocaleCollator::new("sv-SE");
        assert_eq!(sv.compare("z", "å"), Ordering::Less);
        assert_eq!(sv.compare("å", "ä"), Ordering::Less);
        assert_eq!(sv.compare("ä", "ö"), Ordering::Less);

        let de = LocaleCollator::new("de-DE");
        assert_eq!(de.compare("Muller", "Müller"), Ordering::Less);
        assert_eq!(de.compare("Müller", "Muster"), Ordering::Less);
    }
}
