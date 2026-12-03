use crate::String;
use csl::{Affixes, Variable};
use url::Url;

#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
pub enum Link {
    /// handles a full valid url only
    Url { url: Url, trailing_slash: bool },
    /// A DOI as citeproc-js wraps it when `wrap_url_and_doi` is on: `url` is the `href` of the
    /// `@DOI` decoration and `text` the text inside the anchor (`try_link_doi_wrapped`).
    Doi { url: Url, text: String },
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

/// `CSL.Util.encodeDoiForUrl` (citeproc_commonjs.js:17806-17810): percent-encode controls, space
/// and the characters `" # % < > ? [ \ ] ^ ` { | }` with `encodeURIComponent`.
pub fn encode_doi_for_url(doi: &str) -> std::string::String {
    let mut out = std::string::String::with_capacity(doi.len());
    for c in doi.chars() {
        let n = c as u32;
        if n <= 0x20
            || matches!(c, '"' | '#' | '%' | '<' | '>' | '?' | '[' | '\\' | ']' | '^' | '`' | '{' | '|' | '}')
            || (0x7f..=0x9f).contains(&n)
        {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{:02X}", b));
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn is_http_url(s: &str) -> bool {
    s.starts_with("http://") || s.starts_with("https://")
}

const DOI_ORG: &str = "https://doi.org/";

/// The text of a `cs:text variable="DOI"` has a `https://doi.org/` prefix: the test of
/// `/^.*https:\/\/doi\.org\/$/` on `this.strings.prefix` (citeproc_commonjs.js:15710, :15727).
fn has_doi_org_prefix(affixes: Option<&Affixes>) -> bool {
    affixes.map_or(false, |a| a.prefix.ends_with(DOI_ORG) && !a.prefix.contains('\n'))
}

/// The value of a DOI when citeproc-js does not wrap it (`wrap_url_and_doi` off, the default and
/// what Zotero uses): the value as given, except that a bare DOI under a `https://doi.org/`
/// prefix is percent-encoded (citeproc_commonjs.js:15709-15713, :15776).
pub fn doi_plain_value<'a>(value: &'a str, affixes: Option<&Affixes>) -> std::borrow::Cow<'a, str> {
    if !is_http_url(value) && has_doi_org_prefix(affixes) {
        std::borrow::Cow::Owned(encode_doi_for_url(value))
    } else {
        std::borrow::Cow::Borrowed(value)
    }
}

/// `decodeURIComponent`; `None` on a malformed sequence (JS throws a URIError there).
fn decode_uri_component(s: &str) -> Option<std::string::String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    std::string::String::from_utf8(out).ok()
}

/// A DOI as citeproc-js wraps it with `wrap_url_and_doi` on (citeproc_commonjs.js:15715-15755,
/// with the `@DOI/true` formatters, e.g. :22357-22363): returns the link and the affixes with
/// a `https://doi.org/` prefix removed (it moves into the anchor text).
pub fn try_link_doi_wrapped(
    value: &str,
    affixes: Option<&Affixes>,
) -> Option<(Link, Option<Affixes>)> {
    // citeproc-js percent-encodes the value at :15711 and again at :15743, and the `@DOI/true`
    // formatter encodes the anchor text a third time for the `href` (:22360), so a `%` it wrote
    // itself becomes `%25`. Here the value is encoded once (`encoded` tracks that).
    let prefix_matches = has_doi_org_prefix(affixes);
    let mut v = value.to_string();
    let mut encoded = false;
    // :15709-15713
    if !is_http_url(&v) && prefix_matches {
        v = encode_doi_for_url(&v);
        encoded = true;
    }
    let mut lead = "";
    let mut new_affixes = None;
    if prefix_matches {
        // :15727-15741
        if let Some(rest) = v
            .strip_prefix("https://doi.org/")
            .or_else(|| v.strip_prefix("http://doi.org/"))
        {
            // a malformed escape is a URIError in citeproc-js; keep the value
            v = decode_uri_component(rest).unwrap_or_else(|| rest.to_string());
            encoded = false;
        }
        lead = if is_http_url(&v) { "" } else { DOI_ORG };
        let a = affixes?;
        new_affixes = Some(Affixes {
            prefix: a.prefix[..a.prefix.len() - DOI_ORG.len()].into(),
            suffix: a.suffix.clone(),
        });
    }
    // :15742-15744
    if !is_http_url(&v) && !encoded {
        v = encode_doi_for_url(&v);
    }
    if v.is_empty() {
        return None;
    }
    let text = format!("{}{}", lead, v);
    // `@DOI/true`: the text is the `href` when it is a URL, else `https://doi.org/` + the DOI
    let href = if is_http_url(&text) {
        text.clone()
    } else {
        format!("{}{}", DOI_ORG, text)
    };
    let url = Url::parse(&href).ok()?;
    if !is_safe_url_scheme(url.scheme()) {
        return None;
    }
    Some((Link::Doi { url, text: text.into() }, new_affixes))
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

    fn doi_prefix() -> Affixes {
        Affixes {
            prefix: "DOI: https://doi.org/".into(),
            suffix: "".into(),
        }
    }

    // pinned to Zotero's citeproc.js (d569d42f): `wrap_url_and_doi` off keeps the value as given
    #[test]
    fn plain_doi_is_kept_as_given() {
        let aff = doi_prefix();
        assert_eq!(
            doi_plain_value("https://doi.org/10.1007/x", Some(&aff)),
            "https://doi.org/10.1007/x"
        );
        assert_eq!(doi_plain_value("doi:10.1/x", Some(&aff)), "doi:10.1/x");
        assert_eq!(doi_plain_value("10.1/a b<c>", Some(&aff)), "10.1/a%20b%3Cc%3E");
        // no doi.org prefix: no encoding
        assert_eq!(doi_plain_value("10.1/a b", None), "10.1/a b");
    }

    #[test]
    fn wrapped_doi_moves_prefix_into_the_link() {
        let aff = doi_prefix();
        let (link, af) = try_link_doi_wrapped("https://doi.org/10.1/a%3Cb", Some(&aff)).unwrap();
        assert_eq!(af.unwrap().prefix, "DOI: ");
        match link {
            Link::Doi { url, text } => {
                assert_eq!(url.as_str(), "https://doi.org/10.1/a%3Cb");
                assert_eq!(text, "https://doi.org/10.1/a%3Cb");
            }
            _ => unreachable!(),
        }
        // another protocol and domain in the value stays as it is
        let (link, _) = try_link_doi_wrapped("https://example.org/x", Some(&aff)).unwrap();
        match link {
            Link::Doi { text, .. } => assert_eq!(text, "https://example.org/x"),
            _ => unreachable!(),
        }
    }
}
