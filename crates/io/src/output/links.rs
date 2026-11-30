use crate::String;
use csl::{Affixes, Variable};
use url::Url;

#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
pub enum Link {
    /// handles a full valid url only
    Url { url: Url, trailing_slash: bool },
    /// e.g. a DOI that only puts the full url in a link.
    /// The url is an optional addition, if we are rendering anchors.
    Id { url: Url, id: String },
    // TODO: allow internal linking (e.g. first-reference-note-number)
    // Href(String),
}

impl Link {
    fn url(url: Url, orig: &str) -> Self {
        Self::Url {
            url,
            trailing_slash: orig.ends_with("/"),
        }
    }
}

fn trim_affixes(
    affixes: &Affixes,
    trim_end_https: fn(&str) -> Option<(&str, &'static str)>,
) -> Option<(Affixes, &'static str)> {
    let prefix = &affixes.prefix[..];
    let (trimmed, matched_url_prefix) = trim_end_https(prefix)?;
    Some((
        Affixes {
            prefix: trimmed.into(),
            suffix: affixes.suffix.clone(),
        },
        matched_url_prefix,
    ))
}

/// Returns a parsed link, and (if necessary) rewritten Affixes with e.g. https://doi.org/ removed
///
/// The affixes returned will be None if it was not necessary to rewrite them.
pub fn try_link_affixed(
    var: Variable,
    value: &str,
    affixes: Option<&Affixes>,
) -> Result<Option<(Link, Option<Affixes>)>, url::ParseError> {
    match var {
        Variable::DOI => Doi::parse(value, affixes).map(Some),
        Variable::PMID => Pmid::parse(value, affixes).map(Some),
        Variable::PMCID => Pmcid::parse(value, affixes).map(Some),
        Variable::URL => Url::parse(value).map(|url| Some((Link::url(url, value), None))),
        _ => return Ok(None),
    }
}

/// Same as [try_link_affixed], but logs any url parsing error.
pub fn try_link_affixed_opt(
    var: Variable,
    value: &str,
    affixes: Option<&Affixes>,
) -> Option<(Link, Option<Affixes>)> {
    match try_link_affixed(var, value, affixes) {
        Ok(pair) => pair,
        Err(e) => {
            warn!("invalid url due to {}: {}", e, value);
            None
        }
    }
}

/// Returns `true` only for safe linkable URL schemes (`http`, `https`, `ftp`, `mailto`).
pub fn is_safe_url_scheme(scheme: &str) -> bool {
    matches!(
        scheme.to_ascii_lowercase().as_str(),
        "http" | "https" | "ftp" | "mailto"
    )
}

trait LinkId {
    const LOWER: &'static str;
    const UPPER: &'static str;
    const CANONICAL_HTTPS: &'static str;
    fn trim_start(s: &str) -> &str;
    fn trim_end_https(s: &str) -> Option<(&str, &'static str)>;
    fn parse(
        s: &str,
        affixes: Option<&Affixes>,
    ) -> Result<(Link, Option<Affixes>), url::ParseError> {
        let trimmed_id = Self::trim_start(s);
        let url = Url::parse(Self::CANONICAL_HTTPS)?;
        let url = url.join(trimmed_id)?;
        if !is_safe_url_scheme(url.scheme()) {
            return Err(url::ParseError::RelativeUrlWithoutBase);
        }

        // If we do strip `https://...` / `http://...` out of the affixes, then something like this
        // would break if we turned off link_anchors:
        //
        //   <text prefix="&lt;https://doi.org/" variable="doi" suffix="&gt;" />
        //
        // So we carry the matched URL prefix in `Link::Id.id` for non-anchor output while keeping
        // `Link::Id.url` canonical HTTPS for anchor `href` generation. Preserving the exact matched
        // prefix (e.g. `http://doi.org/` vs `https://doi.org/`) matches citeproc-js when
        // `link_anchors == false`.
        let overridden_pair = affixes.and_then(|a| trim_affixes(a, Self::trim_end_https));
        let (id, overridden) = match overridden_pair {
            Some((overridden, matched_prefix)) => {
                let mut id = String::new();
                id.push_str(matched_prefix);
                id.push_str(trimmed_id);
                (id, Some(overridden))
            }
            None => (trimmed_id.into(), None),
        };
        Ok((Link::Id { url, id }, overridden))
    }
}

macro_rules! linkid {
    (
        $vis:vis $name:ident,
        LOWER = $lower:literal,
        UPPER = $upper:literal,
        CANONICAL_HTTPS = $https:literal,
        OTHER_HTTP = [$($http:literal,)*]
    ) => {
        $vis struct $name;
        impl LinkId for $name {
            const LOWER: &'static str = $lower;
            const UPPER: &'static str = $upper;
            const CANONICAL_HTTPS: &'static str = $https;

            fn trim_start(s: &str) -> &str {
                // at most, strip one of these, once
                s.strip_prefix(Self::CANONICAL_HTTPS)
                    .or(s.strip_prefix(Self::LOWER))
                    .or(s.strip_prefix(Self::UPPER))
                    $(.or(s.strip_prefix($http)))*
                    .unwrap_or(s)
            }

            fn trim_end_https(s: &str) -> Option<(&str, &'static str)> {
                s.strip_suffix(Self::CANONICAL_HTTPS)
                    .map(|p| (p, Self::CANONICAL_HTTPS))
                $(.or_else(|| s.strip_suffix($http).map(|p| (p, $http))))*
            }
        }
    };
}

linkid!(
    pub Doi,
    LOWER = "doi:",
    UPPER =  "DOI:",
    CANONICAL_HTTPS = "https://doi.org/",
    OTHER_HTTP = [
        "http://doi.org/",
    ]
);

linkid!(
    pub Pmid,
    LOWER = "pmid:",
    UPPER = "PMID:",
    CANONICAL_HTTPS = "https://www.ncbi.nlm.nih.gov/pubmed/",
    OTHER_HTTP = [
        "http://www.ncbi.nlm.nih.gov/pubmed/",
        // These days all your pmid links get redirected to links like these
        // So probably at some point we should update the CANONICAL_HTTPS link
        "http://pubmed.ncbi.nlm.nih.gov/",
        "https://pubmed.ncbi.nlm.nih.gov/",
    ]
);

linkid!(
    pub Pmcid,
    LOWER = "pmcid:",
    UPPER = "PMCID:",
    CANONICAL_HTTPS = "https://www.ncbi.nlm.nih.gov/pmc/articles/",
    OTHER_HTTP = [
        "http://www.ncbi.nlm.nih.gov/pmc/articles/",
        // in case you're using PMC Labs
        "https://www.ncbi.nlm.nih.gov/labs/pmc/articles/",
        "http://www.ncbi.nlm.nih.gov/labs/pmc/articles/",
    ]
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::markup::Markup;
    use crate::output::OutputFormat;

    #[test]
    fn http_doi_prefix_preserved_when_link_anchors_false() {
        let aff = Affixes {
            prefix: "DOI: http://doi.org/".into(),
            suffix: "".into(),
        };
        let (link, overridden) =
            try_link_affixed_opt(Variable::DOI, "10.1000/zinc.0002", Some(&aff)).unwrap();
        assert_eq!(
            overridden,
            Some(Affixes {
                prefix: "DOI: ".into(),
                suffix: "".into(),
            })
        );
        // link_anchors = false preserves http://doi.org/
        let fmt_no_anchors = Markup::test_html();
        assert_eq!(
            fmt_no_anchors.output(
                fmt_no_anchors.affixed(fmt_no_anchors.link(link.clone()), overridden.as_ref()),
                false
            ),
            "DOI: http://doi.org/10.1000/zinc.0002"
        );
        // link_anchors = true still uses canonical https://doi.org/
        let fmt_anchors = Markup::html();
        assert_eq!(
            fmt_anchors.output(
                fmt_anchors.affixed(fmt_anchors.link(link), overridden.as_ref()),
                false
            ),
            r#"DOI: <a href="https://doi.org/10.1000/zinc.0002">https://doi.org/10.1000/zinc.0002</a>"#
        );
    }
}
